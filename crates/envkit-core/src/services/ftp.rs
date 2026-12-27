//! The FTP service (Env-Kit/envkit-releases#71): an FTP server inside the engine, for moving
//! files into sites the way WampServer's and XAMPP's FileZilla Server is used. No binary to
//! download: libunftp serves it on the engine's own runtime, with unftp-sbe-fs as the storage.
//!
//! - Off by default. `[services.ftp] enabled = true` (Service → FTP → Settings → "Start with
//!   Start all") puts it in Start all and the launch start; its own Start works either way, and
//!   Stop all stops it whenever it runs.
//! - Root: the projects folder unless `root` names another folder. A user may be kept to one
//!   folder under it (`home`, relative). unftp-sbe-fs opens the root as a cap-std directory, so
//!   no path leaves it: `..`, absolute paths and symlinks (junctions on Windows) that point out
//!   are refused by the OS-level lookup itself, not by string checks here.
//! - Users live in `<data>/ftp/users.json` (bcrypt hashes, private file), never in
//!   config.toml, so a config export or a support report never carries them. No password is
//!   written to a log: the server's own logger is discarded and `ftp.log` gets only logins (user
//!   name and address), transfers and errors.
//! - Bound to 127.0.0.1, even with LAN access on. Every IPv4 interface only when both FTP's own
//!   "Allow connections from other devices" (`allow_lan`, off by default) and LAN access
//!   (`general.lan_access`) are on: an FTP login writes into the sites, so the network has to be
//!   asked for twice. Passive data ports come from a fixed range (default 50000–50100) on the same
//!   address.
//! - FTPS (explicit, AUTH TLS) is offered with a certificate from EnvKit's local CA; plain FTP
//!   keeps working for clients that don't ask for it.

use std::io::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ops::RangeInclusive;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use unftp_core::auth::{AuthenticationError, Authenticator, Credentials, Principal, UserDetail, UserDetailError, UserDetailProvider};

/// The unit id (Services, status, logs, MCP's start_service).
pub const UNIT: &str = "ftp";
pub const LABEL: &str = "FTP";
pub const SECTION: &[&str] = &["services", "ftp"];
/// Start with no FTP user: an instruction to the user, shown in the window (not reported).
pub const NO_USERS_MESSAGE: &str = "Add an FTP user first: Services → FTP → Settings → Users.";
pub const DEFAULT_PORT: u16 = 2121;
pub const DEFAULT_PASSIVE: (u16, u16) = (50000, 50100);
/// The certificate's name under certs/sites (never a site's: site names can't start with `_`).
pub const CERT_NAME: &str = "_ftp";
/// bcrypt cost: ~50 ms a check here, enough against offline guessing of a leaked file.
const BCRYPT_COST: u32 = 10;
const MIN_PASSWORD: usize = 6;
const MAX_PASSIVE_PORTS: u32 = 2000;

/// `[services.ftp]` as the engine reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub port: u16,
    pub passive_start: u16,
    pub passive_end: u16,
    /// Empty: the projects folder.
    pub root: String,
    pub ftps: bool,
    /// "Allow connections from other devices": binds every interface, but only while LAN access
    /// is on too (`bind_ip`).
    pub allow_lan: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, port: DEFAULT_PORT, passive_start: DEFAULT_PASSIVE.0, passive_end: DEFAULT_PASSIVE.1, root: String::new(), ftps: true, allow_lan: false }
    }
}

fn port_of(v: Option<&Value>) -> Option<u16> {
    v.and_then(Value::as_u64).filter(|p| (1..=65535).contains(p)).map(|p| p as u16)
}

pub fn settings(section: Option<&Map<String, Value>>) -> Settings {
    let d = Settings::default();
    let Some(s) = section else { return d };
    Settings {
        enabled: s.get("enabled").and_then(Value::as_bool).unwrap_or(d.enabled),
        port: port_of(s.get("port")).unwrap_or(d.port),
        passive_start: port_of(s.get("passive_start")).unwrap_or(d.passive_start),
        passive_end: port_of(s.get("passive_end")).unwrap_or(d.passive_end),
        root: s.get("root").and_then(Value::as_str).unwrap_or("").trim().to_string(),
        ftps: s.get("ftps").and_then(Value::as_bool).unwrap_or(d.ftps),
        allow_lan: s.get("allow_lan").and_then(Value::as_bool).unwrap_or(d.allow_lan),
    }
}

/// A patch from the Settings tab or MCP applied onto `cur`. Numbers may come as text (a form
/// field); an invalid value is an error naming it, never a silent default.
pub fn apply_patch(cur: &Settings, patch: &Map<String, Value>) -> Result<Settings, String> {
    let mut s = cur.clone();
    let port = |k: &str, label: &str| -> Result<Option<u16>, String> {
        match patch.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => {
                let n = v.as_u64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()));
                n.filter(|p| (1..=65535).contains(p)).map(|p| Some(p as u16)).ok_or_else(|| format!("{label} must be a port number (1–65535)."))
            }
        }
    };
    let flag = |k: &str| patch.get(k).and_then(|v| v.as_bool().or_else(|| v.as_str().and_then(|t| t.parse().ok())));
    if let Some(p) = port("port", "Port")? {
        s.port = p;
    }
    if let Some(p) = port("passiveStart", "Passive ports (from)")? {
        s.passive_start = p;
    }
    if let Some(p) = port("passiveEnd", "Passive ports (to)")? {
        s.passive_end = p;
    }
    if let Some(b) = flag("enabled") {
        s.enabled = b;
    }
    if let Some(b) = flag("ftps") {
        s.ftps = b;
    }
    if let Some(b) = flag("allowLan") {
        s.allow_lan = b;
    }
    if let Some(r) = patch.get("root") {
        s.root = r.as_str().ok_or("The FTP folder must be a path.")?.trim().to_string();
        if !s.root.is_empty() && !Path::new(&s.root).is_absolute() {
            return Err("The FTP folder must be a full path (or empty for the projects folder).".into());
        }
    }
    check_ports(&s, &[])?;
    Ok(s)
}

/// The control port and the passive range: sane, apart, and clear of EnvKit's own ports
/// (`taken`: name and port of each).
pub fn check_ports(s: &Settings, taken: &[(String, u16)]) -> Result<(), String> {
    if s.passive_start > s.passive_end {
        return Err(format!("The passive port range {}–{} is backwards.", s.passive_start, s.passive_end));
    }
    if s.passive_start < 1024 {
        return Err("Passive ports must be 1024 or higher.".into());
    }
    if u32::from(s.passive_end - s.passive_start) + 1 > MAX_PASSIVE_PORTS {
        return Err(format!("Keep the passive range to {MAX_PASSIVE_PORTS} ports or fewer."));
    }
    if (s.passive_start..=s.passive_end).contains(&s.port) {
        return Err(format!("Port {} is inside the passive range {}–{}: pick a port outside it.", s.port, s.passive_start, s.passive_end));
    }
    for (name, p) in taken {
        if *p == s.port {
            return Err(format!("Port {p} is already EnvKit's {name} port. Pick another FTP port."));
        }
        if (s.passive_start..=s.passive_end).contains(p) {
            return Err(format!("The passive range {}–{} includes EnvKit's {name} port {p}. Move the range.", s.passive_start, s.passive_end));
        }
    }
    Ok(())
}

/// The section written back: only what differs from the defaults is kept, the rest of the
/// section (keys a newer build added) stays.
pub fn to_section(mut section: Map<String, Value>, s: &Settings) -> Map<String, Value> {
    let d = Settings::default();
    let mut put = |k: &str, v: Value, default: Value| {
        if v == default {
            section.remove(k);
        } else {
            section.insert(k.into(), v);
        }
    };
    put("enabled", json!(s.enabled), json!(d.enabled));
    put("port", json!(s.port), json!(d.port));
    put("passive_start", json!(s.passive_start), json!(d.passive_start));
    put("passive_end", json!(s.passive_end), json!(d.passive_end));
    put("root", json!(s.root), json!(d.root));
    put("ftps", json!(s.ftps), json!(d.ftps));
    put("allow_lan", json!(s.allow_lan), json!(d.allow_lan));
    section
}

/// The address the server binds: loopback, or every IPv4 interface when FTP's own "Allow
/// connections from other devices" AND LAN access are both on. LAN access alone never opens FTP.
pub fn bind_ip(lan_access: bool, allow_lan: bool) -> IpAddr {
    IpAddr::V4(if lan_access && allow_lan { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST })
}

// ── Users ──────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UserRec {
    pub name: String,
    /// bcrypt; never leaves this file (users() answers name and home only).
    pub hash: String,
    /// A folder under the root this user is kept to ("" = the whole root), `/`-separated.
    #[serde(default)]
    pub home: String,
}

pub fn users_path(data_root: &Path) -> PathBuf {
    data_root.join("ftp").join("users.json")
}

/// Whether the launch start leaves FTP alone: it is turned on but has no user yet. Starting it
/// would only log "Add an FTP user first" at every launch, which nobody acts on; Start in the
/// window says it (and opens the Users list). A users file that can't be read is not "no user":
/// that start runs, and its error says why.
pub fn launch_skips(users: &Path) -> bool {
    matches!(read_users(users), Ok(u) if u.is_empty())
}

/// Add, password, folder and remove run one at a time (read, change, write back): two at once
/// would each write their own copy and one change would be lost.
static USERS_LOCK: Mutex<()> = Mutex::new(());

fn users_lock() -> std::sync::MutexGuard<'static, ()> {
    USERS_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// The users in `users.json`; none when there is no file yet. A file that can't be read or
/// parsed is an error, never "no users": a change saved on top of an empty list would write
/// the users away. A copy of the unreadable file is kept next to it (`users.json.unreadable`)
/// so it can be repaired by hand.
pub fn read_users(path: &Path) -> Result<Vec<UserRec>, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("The FTP users file {} can't be read ({e}). FTP users can't be changed until it can.", path.display())),
    };
    serde_json::from_slice(&bytes).map_err(|e| {
        let backup = unreadable_copy(path);
        if !backup.exists() {
            let _ = crate::base::atomic::write_atomic_mode(&backup, &bytes, Some(0o600));
        }
        format!(
            "The FTP users file {} is damaged ({e}). FTP users can't be changed until it is fixed or removed; a copy is kept at {}.",
            path.display(),
            backup.display()
        )
    })
}

fn unreadable_copy(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".unreadable");
    path.with_file_name(name)
}

/// For logins: an unreadable file is no users (every login refused), never a crash.
pub fn load_users(path: &Path) -> Vec<UserRec> {
    read_users(path).unwrap_or_default()
}

fn save_users(path: &Path, users: &[UserRec]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(users).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic_mode(path, &bytes, Some(0o600)).map_err(|e| format!("{}: {e}", path.display()))
}

fn public_of(users: &[UserRec]) -> Value {
    json!(users.iter().map(|u| json!({ "name": u.name, "home": u.home })).collect::<Vec<_>>())
}

/// What the window and MCP see of the users: names and folders, no hashes.
pub fn users_public(path: &Path) -> Value {
    public_of(&load_users(path))
}

pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    (1..=32).contains(&name.len())
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn check_password(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!("Use a password of at least {MIN_PASSWORD} characters."));
    }
    if password.len() > 72 {
        // bcrypt reads only the first 72 bytes: a longer one would match on its prefix.
        return Err("Use a password of at most 72 characters.".into());
    }
    Ok(())
}

/// A user's folder as stored: relative, `/`-separated, no `.`/`..`/drive/root parts.
pub fn normalize_home(home: &str) -> Result<String, String> {
    let h = home.trim().replace('\\', "/");
    let h = h.trim_matches('/');
    if h.is_empty() {
        return Ok(String::new());
    }
    let p = Path::new(h);
    if p.is_absolute() || h.contains(':') || h.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err("A user's folder is a folder inside the FTP folder (like `my-site`), not a full path or one with `..`.".into());
    }
    Ok(h.to_string())
}

/// `home` under `root`, when it is a folder that really is inside it (resolved, so a link
/// that points out is refused here too).
pub fn home_dir(root: &Path, home: &str) -> Result<Option<PathBuf>, String> {
    let home = normalize_home(home)?;
    if home.is_empty() {
        return Ok(None);
    }
    let dir = root.join(&home);
    let (r, d) = (dunce_canon(root), dunce_canon(&dir));
    match (r, d) {
        (Some(r), Some(d)) if d.starts_with(&r) && d.is_dir() => Ok(Some(dir)),
        (Some(_), Some(_)) => Err(format!("`{home}` is not a folder inside the FTP folder.")),
        _ => Err(format!("The folder `{home}` doesn't exist in the FTP folder.")),
    }
}

/// `canonicalize` with an ordinary path on Windows too.
pub(crate) fn dunce_canon(p: &Path) -> Option<PathBuf> {
    let c = std::fs::canonicalize(p).ok()?;
    // `\\?\C:\x` → `C:\x`, so starts_with compares like with like.
    #[cfg(windows)]
    if let Some(s) = c.to_str().and_then(|s| s.strip_prefix(r"\\?\")).filter(|s| !s.starts_with("UNC\\")) {
        return Some(PathBuf::from(s));
    }
    Some(c)
}

pub fn add_user(path: &Path, root: &Path, name: &str, password: &str, home: &str) -> Result<Value, String> {
    let name = name.trim();
    if !valid_name(name) {
        return Err("A user name is 1–32 letters, digits, dots, dashes or underscores, starting with a letter or digit.".into());
    }
    check_password(password)?;
    let home = normalize_home(home)?;
    home_dir(root, &home)?;
    let _g = users_lock();
    let mut users = read_users(path)?;
    if users.iter().any(|u| u.name.eq_ignore_ascii_case(name)) {
        return Err(format!("There is already an FTP user named {name}."));
    }
    let hash = bcrypt::hash(password, BCRYPT_COST).map_err(|e| e.to_string())?;
    users.push(UserRec { name: name.into(), hash, home });
    save_users(path, &users)?;
    Ok(public_of(&users))
}

pub fn set_password(path: &Path, name: &str, password: &str) -> Result<Value, String> {
    check_password(password)?;
    let _g = users_lock();
    let mut users = read_users(path)?;
    let u = users.iter_mut().find(|u| u.name == name).ok_or_else(|| format!("No FTP user named {name}."))?;
    u.hash = bcrypt::hash(password, BCRYPT_COST).map_err(|e| e.to_string())?;
    save_users(path, &users)?;
    Ok(public_of(&users))
}

pub fn set_home(path: &Path, root: &Path, name: &str, home: &str) -> Result<Value, String> {
    let home = normalize_home(home)?;
    home_dir(root, &home)?;
    let _g = users_lock();
    let mut users = read_users(path)?;
    let u = users.iter_mut().find(|u| u.name == name).ok_or_else(|| format!("No FTP user named {name}."))?;
    u.home = home;
    save_users(path, &users)?;
    Ok(public_of(&users))
}

pub fn remove_user(path: &Path, name: &str) -> Result<Value, String> {
    let _g = users_lock();
    let mut users = read_users(path)?;
    let before = users.len();
    users.retain(|u| u.name != name);
    if users.len() == before {
        return Err(format!("No FTP user named {name}."));
    }
    save_users(path, &users)?;
    Ok(public_of(&users))
}

// ── Log ────────────────────────────────────────────────────────────────────────────────────

/// `<data>/logs/ftp.log`: one line per event. Never a password (nothing here sees one).
#[derive(Debug, Clone)]
pub struct Log(PathBuf);

impl Log {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }
    pub fn line(&self, msg: &str) {
        let now = time::OffsetDateTime::now_utc();
        let stamp = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}Z", now.year(), u8::from(now.month()), now.day(), now.hour(), now.minute(), now.second());
        if let Some(dir) = self.0.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.0) {
            let _ = writeln!(f, "{stamp} {}", msg.replace(['\r', '\n'], " "));
        }
    }
}

// ── Authentication ─────────────────────────────────────────────────────────────────────────

/// A logged-in user: their folder (an absolute path under the root) when kept to one.
#[derive(Debug, Clone)]
pub struct FtpUser {
    name: String,
    home: Option<PathBuf>,
}

impl std::fmt::Display for FtpUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

impl UserDetail for FtpUser {
    fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }
}

#[derive(Debug)]
struct Auth {
    users: PathBuf,
    log: Log,
}

/// A hash checked against for an unknown name, so a wrong name takes as long as a wrong
/// password (no telling which names exist by timing).
const DUMMY_HASH: &str = "$2b$10$CwTycUXWue0Thq9StjUM0uJ8.4ZbLJvqk3J1Q5Nq9ZzZb3vTqY8yW";

#[async_trait]
impl Authenticator for Auth {
    async fn authenticate(&self, username: &str, creds: &Credentials) -> Result<Principal, AuthenticationError> {
        let password = creds.password.clone().unwrap_or_default();
        let users = read_users(&self.users).unwrap_or_else(|e| {
            self.log.line(&format!("login refused: {e}"));
            Vec::new()
        });
        let user = users.into_iter().find(|u| u.name == username);
        let hash = user.as_ref().map_or(DUMMY_HASH.to_string(), |u| u.hash.clone());
        let ok = tokio::task::spawn_blocking(move || bcrypt::verify(password, &hash).unwrap_or(false)).await.unwrap_or(false);
        let who = if valid_name(username) { username.to_string() } else { "(invalid name)".into() };
        match (user, ok) {
            (Some(_), true) => Ok(Principal { username: username.to_string() }),
            (None, _) => {
                self.log.line(&format!("login refused: no user {who} (from {})", creds.source_ip));
                Err(AuthenticationError::BadUser)
            }
            (Some(_), false) => {
                self.log.line(&format!("login refused: wrong password for {who} (from {})", creds.source_ip));
                Err(AuthenticationError::BadPassword)
            }
        }
    }

    fn name(&self) -> &str {
        "envkit"
    }
}

#[derive(Debug)]
struct Users {
    users: PathBuf,
    root: PathBuf,
    log: Log,
}

#[async_trait]
impl UserDetailProvider for Users {
    type User = FtpUser;

    async fn provide_user_detail(&self, principal: &Principal) -> Result<FtpUser, UserDetailError> {
        let u = load_users(&self.users).into_iter().find(|u| u.name == principal.username).ok_or_else(|| UserDetailError::UserNotFound { username: principal.username.clone() })?;
        if !self.root.is_dir() {
            self.log.line(&format!("login refused for {}: the FTP folder {} is missing", u.name, self.root.display()));
            return Err(UserDetailError::Generic("the FTP folder is missing".into()));
        }
        let home = home_dir(&self.root, &u.home).map_err(|e| {
            self.log.line(&format!("login refused for {}: {e}", u.name));
            UserDetailError::Generic(e)
        })?;
        Ok(FtpUser { name: u.name, home })
    }
}

#[derive(Debug)]
struct Events(Log);

#[async_trait]
impl libunftp::notification::PresenceListener for Events {
    async fn receive_presence_event(&self, e: libunftp::notification::PresenceEvent, m: libunftp::notification::EventMeta) {
        let what = match e {
            libunftp::notification::PresenceEvent::LoggedIn => "logged in",
            libunftp::notification::PresenceEvent::LoggedOut => "logged out",
        };
        self.0.line(&format!("{} {what}", m.username));
    }
}

#[async_trait]
impl libunftp::notification::DataListener for Events {
    async fn receive_data_event(&self, e: libunftp::notification::DataEvent, m: libunftp::notification::EventMeta) {
        self.0.line(&format!("{}: {e:?}", m.username));
    }
}

// ── The server ─────────────────────────────────────────────────────────────────────────────

/// What a start needs, resolved by the engine.
#[derive(Debug, Clone)]
pub struct StartSpec {
    pub bind: IpAddr,
    pub port: u16,
    pub passive: RangeInclusive<u16>,
    pub root: PathBuf,
    pub users: PathBuf,
    pub log: PathBuf,
    /// FTPS certificate and key; None: plain FTP only.
    pub tls: Option<(PathBuf, PathBuf)>,
    /// An empty folder of EnvKit's, served only if the root can't be opened for a new connection
    /// (its login is refused anyway: Users checks the root first).
    pub empty: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub state: &'static str,
    pub reason: Option<String>,
    pub since: Option<u64>,
    pub port: Option<u16>,
    pub bind: Option<String>,
    pub ftps: bool,
}

/// The server's own tokio runtime. libunftp spawns every session and every data transfer as a
/// detached task, and its graceful shutdown ends only the control loops: a transfer already
/// under way would go on after Stop. Shutting this runtime down drops every task on it, so a
/// stopped server moves no more bytes. Dropped without blocking (never inside the engine's
/// async code's way).
struct ServerRt(Option<tokio::runtime::Runtime>);

impl ServerRt {
    fn new() -> Result<Self, String> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("envkit-ftp")
            .enable_all()
            .build()
            .map(|rt| Self(Some(rt)))
            .map_err(|e| format!("FTP server: {e}"))
    }
    fn handle(&self) -> Option<tokio::runtime::Handle> {
        self.0.as_ref().map(|rt| rt.handle().clone())
    }
}

impl Drop for ServerRt {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

#[derive(Default)]
struct Inner {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
    /// The runtime the listener, its sessions and their transfers run on.
    rt: Option<ServerRt>,
    /// Bumped per start: a server that ended late can't overwrite a newer one's state.
    generation: u64,
    state: Option<&'static str>,
    reason: Option<String>,
    since: Option<u64>,
    port: Option<u16>,
    bind: Option<String>,
    ftps: bool,
}

#[derive(Default)]
pub struct Runtime {
    inner: Arc<Mutex<Inner>>,
    /// One start at a time: a second Start while the first is still coming up waits for it
    /// (and then finds it running) instead of failing the port check against it.
    starting: tokio::sync::Mutex<()>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn lock(m: &Mutex<Inner>) -> std::sync::MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Runtime {
    pub fn status(&self) -> Status {
        let g = lock(&self.inner);
        Status { state: g.state.unwrap_or("stopped"), reason: g.reason.clone(), since: g.since, port: g.port, bind: g.bind.clone(), ftps: g.ftps }
    }

    pub fn running(&self) -> bool {
        self.status().state == "running"
    }

    /// Starts the server (a running one is left as it is). Fails, with the reason also kept on
    /// the status, when there is no user, the folder is missing or the port is taken.
    pub async fn start(&self, spec: StartSpec) -> Result<Status, String> {
        let _one = self.starting.lock().await;
        if self.running() {
            return Ok(self.status());
        }
        // A server that ended on its own may still have sessions on its runtime: end them.
        drop(lock(&self.inner).rt.take());
        let r = self.start_inner(spec).await;
        // No user yet is an instruction, not a failure: the unit stays as it was (Stopped).
        if let Some(e) = r.as_ref().err().filter(|e| e.as_str() != NO_USERS_MESSAGE) {
            let mut g = lock(&self.inner);
            g.state = Some("failed");
            g.reason = Some(e.clone());
            g.since = Some(now_ms());
        }
        r
    }

    async fn start_inner(&self, spec: StartSpec) -> Result<Status, String> {
        let log = Log::new(spec.log.clone());
        if read_users(&spec.users)?.is_empty() {
            return Err(NO_USERS_MESSAGE.into());
        }
        if !spec.root.is_dir() {
            return Err(format!("The FTP folder {} doesn't exist. Create it or pick another in Services → FTP → Settings.", spec.root.display()));
        }
        let addr = SocketAddr::new(spec.bind, spec.port);
        // libunftp binds inside its own task; a taken port is found here, with a message.
        match std::net::TcpListener::bind(addr) {
            Ok(l) => drop(l),
            Err(e) => {
                return Err(format!("Port {} is in use by another program ({e}). Pick another port in Services → FTP → Settings.", spec.port));
            }
        }
        std::fs::create_dir_all(&spec.empty).map_err(|e| format!("{}: {e}", spec.empty.display()))?;
        let (root, empty) = (spec.root.clone(), spec.empty.clone());
        let gen_log = log.clone();
        let storage = Box::new(move || match unftp_sbe_fs::Filesystem::new(root.clone()) {
            Ok(fs) => fs,
            Err(e) => {
                gen_log.line(&format!("can't open the FTP folder {}: {e}", root.display()));
                // Never used by a session: Users refuses every login while the root is gone.
                match unftp_sbe_fs::Filesystem::new(empty.clone()) {
                    Ok(fs) => fs,
                    // Ends the listener (the task below reports it as failed), never serves
                    // another folder.
                    Err(e) => panic!("neither the FTP folder nor {} can be opened: {e}", empty.display()),
                }
            }
        });
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let mut builder = libunftp::ServerBuilder::with_authenticator(storage, Arc::new(Auth { users: spec.users.clone(), log: log.clone() }))
            .user_detail_provider(Arc::new(Users { users: spec.users.clone(), root: spec.root.clone(), log: log.clone() }))
            .greeting("EnvKit FTP server")
            .passive_ports(spec.passive.clone())
            .idle_session_timeout(600)
            .logger(slog::Logger::root(slog::Discard, slog::o!()))
            .notify_presence(Events(log.clone()))
            .notify_data(Events(log.clone()))
            .failed_logins_policy(libunftp::options::FailedLoginsPolicy::new(5, Duration::from_secs(300), libunftp::options::FailedLoginsBlock::UserAndIP))
            .shutdown_indicator(async move {
                let _ = rx.await;
                libunftp::options::Shutdown::new().grace_period(Duration::from_secs(2))
            });
        let ftps = spec.tls.is_some();
        if let Some((crt, key)) = &spec.tls {
            // Not every FTP program resumes the TLS session on its data connection; the library would refuse those.
            builder = builder.ftps(crt.clone(), key.clone()).ftps_session_reuse(libunftp::options::FtpsSessionReuse::Optional);
        }
        let server = builder.build().map_err(|e| format!("FTP server: {e}"))?;
        let rt = ServerRt::new()?;
        let Some(handle) = rt.handle() else { return Err("FTP server: no runtime".into()) };
        let generation = {
            let mut g = lock(&self.inner);
            g.generation += 1;
            g.state = Some("starting");
            g.reason = None;
            g.generation
        };
        let inner = self.inner.clone();
        let task_log = log.clone();
        let listen = handle.spawn(server.listen(addr.to_string()));
        let task = tokio::spawn(async move {
            // On a task of its own: a panic in the server ends up here as an error, not as a
            // status stuck at running.
            let r = match listen.await {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(e) => Err(e.to_string()),
            };
            let mut g = lock(&inner);
            if g.generation != generation {
                return;
            }
            let stopping = g.state == Some("stopping");
            g.stop = None;
            // Whatever ended the listener, its sessions and transfers end with it.
            drop(g.rt.take());
            g.since = Some(now_ms());
            match r {
                Err(e) if !stopping => {
                    task_log.line(&format!("stopped with an error: {e}"));
                    g.state = Some("failed");
                    g.reason = Some(format!("The FTP server stopped: {e}"));
                }
                _ => {
                    g.state = Some("stopped");
                }
            }
        });
        {
            let mut g = lock(&self.inner);
            g.stop = Some(tx);
            g.task = Some(task);
            g.rt = Some(rt);
        }
        // Up once the port takes a connection (or the task already ended with why).
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let connect_to = if spec.bind.is_unspecified() { SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), spec.port) } else { addr };
        loop {
            let ended = {
                let g = lock(&self.inner);
                (g.generation == generation && g.state != Some("starting")).then(|| g.reason.clone())
            };
            if let Some(why) = ended {
                return Err(why.unwrap_or_else(|| "The FTP server didn't start.".into()));
            }
            if tokio::time::timeout(Duration::from_millis(500), tokio::net::TcpStream::connect(connect_to)).await.is_ok_and(|r| r.is_ok()) {
                break;
            }
            if std::time::Instant::now() > deadline {
                self.stop().await;
                return Err(format!("The FTP server didn't answer on port {} within 5 s.", spec.port));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut g = lock(&self.inner);
        g.state = Some("running");
        g.since = Some(now_ms());
        g.port = Some(spec.port);
        g.bind = Some(spec.bind.to_string());
        g.ftps = ftps;
        drop(g);
        log.line(&format!("listening on {addr} (passive ports {}–{}, folder {}{})", spec.passive.start(), spec.passive.end(), spec.root.display(), if ftps { ", FTPS offered" } else { "" }));
        Ok(self.status())
    }

    /// Stops the server and waits (up to a few seconds) for it to end, then ends every session
    /// and transfer still open. True when one ran.
    pub async fn stop(&self) -> bool {
        let (stop, task) = {
            let mut g = lock(&self.inner);
            let had = g.stop.is_some() || g.task.is_some();
            if !had {
                // A failed start's reason clears on Stop, like the other services.
                if g.state == Some("failed") {
                    g.state = Some("stopped");
                    g.reason = None;
                }
                return false;
            }
            g.state = Some("stopping");
            (g.stop.take(), g.task.take())
        };
        if let Some(tx) = stop {
            let _ = tx.send(());
        }
        if let Some(mut task) = task {
            if tokio::time::timeout(Duration::from_secs(5), &mut task).await.is_err() {
                // The runtime's shutdown below ends the listener; this ends the watcher.
                task.abort();
            }
        }
        // Drops every session and data transfer task (libunftp's shutdown leaves transfers).
        let rt = lock(&self.inner).rt.take();
        drop(rt);
        let mut g = lock(&self.inner);
        g.state = Some("stopped");
        g.reason = None;
        g.since = Some(now_ms());
        true
    }
}


// ── The engine's side ──────────────────────────────────────────────────────────────────────

impl crate::engine::Engine {
    pub(crate) fn ftp_settings_now(&self) -> Settings {
        settings(self.config.raw_section(SECTION).as_ref())
    }

    /// The folder served: `root`, else the projects folder.
    pub(crate) fn ftp_root(&self, s: &Settings) -> PathBuf {
        if s.root.is_empty() {
            crate::engine::projects_dir_of(&self.config.get(), &self.data)
        } else {
            PathBuf::from(&s.root)
        }
    }

    fn ftp_users_path(&self) -> PathBuf {
        users_path(self.data.root())
    }

    /// [`launch_skips`] for this data folder.
    pub(crate) fn ftp_launch_skips(&self) -> bool {
        launch_skips(&self.ftp_users_path())
    }

    /// EnvKit's configured ports, by name, that FTP must not take.
    fn ftp_taken_ports(&self) -> Vec<(String, u16)> {
        let cfg = self.config.get();
        let mut taken: Vec<(String, u16)> = crate::settings::config::Ports::NAMES.iter().filter_map(|n| cfg.ports.by_name(n).map(|p| (n.replace('_', " "), p))).collect();
        // The config.toml-only ports (OpenSearch, RabbitMQ, ...) and RabbitMQ's inter-node port.
        taken.extend(self.raw_used_ports());
        let (amqp, _) = crate::services::rabbitmq::ports(&self.config.raw_section(&["services", "rabbitmq"]).unwrap_or_default());
        taken.extend(crate::services::rabbitmq::dist_port(amqp).map(|p| ("RabbitMQ inter-node".to_string(), p)));
        taken
    }

    /// The Services row (status().services).
    pub(crate) fn ftp_status_json(&self) -> Value {
        let s = self.ftp_settings_now();
        let st = self.ftp.status();
        json!({
            "id": UNIT, "label": LABEL, "kind": "ftp", "installed": true, "installable": null,
            "installableVersions": [], "typedVersions": false, "binary": null, "version": null,
            // Built in: nothing to update or uninstall.
            "builtIn": true, "systemPackages": true,
            "enabled": s.enabled,
            "state": st.state, "pid": null, "ports": [st.port.unwrap_or(s.port)],
            "reason": st.reason, "restarts": 0, "since": st.since,
        })
    }

    /// The Settings tab: settings, the folder served, users (no hashes) and where to connect.
    pub fn ftp_info(&self) -> Value {
        let s = self.ftp_settings_now();
        let cfg = self.config.get();
        let st = self.ftp.status();
        let lan_open = cfg.lan_access && s.allow_lan;
        let mut hosts = vec!["127.0.0.1".to_string()];
        if lan_open {
            hosts.extend(crate::settings::lan::own_addresses().into_iter().map(|(ip, _)| ip));
        }
        json!({
            "settings": s,
            "rootResolved": self.ftp_root(&s),
            "projectsDir": crate::engine::projects_dir_of(&cfg, &self.data),
            "lanAccess": cfg.lan_access,
            // Other devices can connect: the FTP switch and LAN access are both on.
            "lanOpen": lan_open,
            "users": users_public(&self.ftp_users_path()),
            "usersError": read_users(&self.ftp_users_path()).err(),
            "hosts": hosts,
            "status": st,
        })
    }

    pub(crate) fn ftp_spec(&self) -> Result<StartSpec, String> {
        let s = self.ftp_settings_now();
        check_ports(&s, &self.ftp_taken_ports())?;
        let tls = if s.ftps { self.ftp_cert() } else { None };
        Ok(StartSpec {
            bind: bind_ip(self.config.get().lan_access, s.allow_lan),
            port: s.port,
            passive: s.passive_start..=s.passive_end,
            root: self.ftp_root(&s),
            users: self.ftp_users_path(),
            log: self.data.logs().join("ftp.log"),
            tls,
            empty: self.data.root().join("ftp").join("empty"),
        })
    }

    /// A certificate from EnvKit's local CA for localhost/127.0.0.1 (FTPS). None when the CA
    /// can't issue one: plain FTP still runs, and the log says why.
    fn ftp_cert(&self) -> Option<(PathBuf, PathBuf)> {
        let made = crate::os::ca::LocalCa::load_or_create(&self.data).and_then(|ca| ca.ensure_site_cert(&self.data, CERT_NAME, "localhost", &["127.0.0.1".to_string()]));
        match made {
            Ok(_) => Some(crate::os::ca::site_cert_paths(&self.data, CERT_NAME)),
            Err(e) => {
                Log::new(self.data.logs().join("ftp.log")).line(&format!("FTPS is off: no certificate ({e})"));
                None
            }
        }
    }

    /// What diagnose, repair and "explain" look at: the port, the folder served and ftp.log.
    /// Built in, so there is no binary, configuration file or pid file to check.
    pub(crate) fn ftp_probe(&self) -> crate::services::service_doctor::Probe {
        let s = self.ftp_settings_now();
        let st = self.ftp.status();
        crate::services::service_doctor::Probe {
            service: UNIT.to_string(),
            port: Some(st.port.unwrap_or(s.port)),
            data_dir: Some(self.ftp_root(&s)),
            own_pid: self.ftp.running().then(std::process::id),
            log_tail: crate::engine::tail_lines(&self.data.logs().join("ftp.log"), 50),
            ..Default::default()
        }
    }

    /// Services → FTP → Start (and Start all / the launch start when it is turned on).
    pub async fn ftp_start(&self) -> Result<Value, String> {
        let spec = self.ftp_spec()?;
        // The projects folder is only made with the first site: FTP may come before it. A folder
        // picked in Settings is never made here (a typo, or a drive that isn't plugged in); one
        // that can't be made is named by the start below.
        if self.ftp_settings_now().root.is_empty() && !spec.root.exists() {
            let _ = std::fs::create_dir_all(&spec.root);
        }
        self.ftp.start(spec).await?;
        Ok(self.ftp_status_json())
    }

    pub async fn ftp_stop(&self) -> Value {
        if self.ftp.stop().await {
            Log::new(self.data.logs().join("ftp.log")).line("stopped");
        }
        self.ftp_status_json()
    }

    pub async fn ftp_restart(&self) -> Result<Value, String> {
        self.ftp.stop().await;
        self.ftp_start().await
    }

    /// Saves a Settings patch; a running server restarts on it (port, range, folder, FTPS or a
    /// LAN switch only take effect at a start).
    pub async fn ftp_save(&self, patch: &Map<String, Value>) -> Result<Value, String> {
        let cur = self.ftp_settings_now();
        let next = apply_patch(&cur, patch)?;
        check_ports(&next, &self.ftp_taken_ports())?;
        if !next.root.is_empty() && !Path::new(&next.root).is_dir() {
            return Err(format!("The folder {} doesn't exist.", next.root));
        }
        let running = self.ftp.running();
        // A new port that another program holds: say so now, not at the next start.
        if next.port != cur.port || !running {
            if let Err(e) = std::net::TcpListener::bind(SocketAddr::new(bind_ip(self.config.get().lan_access, next.allow_lan), next.port)) {
                if !(running && next.port == cur.port) {
                    return Err(format!("Port {} is in use by another program ({e}).", next.port));
                }
            }
        }
        let section = to_section(self.config.raw_section(SECTION).unwrap_or_default(), &next);
        self.config.set_raw_section(SECTION, if section.is_empty() { None } else { Some(&section) }).map_err(|e| e.to_string())?;
        let restart = running && (next.port != cur.port || next.passive_start != cur.passive_start || next.passive_end != cur.passive_end || next.root != cur.root || next.ftps != cur.ftps || next.allow_lan != cur.allow_lan);
        if restart {
            self.ftp_restart().await?;
        }
        Ok(self.ftp_info())
    }

    /// After a LAN access switch: a running server whose address no longer matches the
    /// settings restarts on the new one (LAN access off closes FTP to the network too).
    pub(crate) async fn ftp_follow_lan(&self) -> Result<(), String> {
        let st = self.ftp.status();
        if st.state != "running" {
            return Ok(());
        }
        let want = bind_ip(self.config.get().lan_access, self.ftp_settings_now().allow_lan).to_string();
        if st.bind.as_deref() == Some(want.as_str()) {
            return Ok(());
        }
        self.ftp_restart().await.map(|_| ())
    }

    pub fn ftp_add_user(&self, name: &str, password: &str, home: &str) -> Result<Value, String> {
        let root = self.ftp_root(&self.ftp_settings_now());
        add_user(&self.ftp_users_path(), &root, name, password, home)
    }

    pub fn ftp_set_password(&self, name: &str, password: &str) -> Result<Value, String> {
        set_password(&self.ftp_users_path(), name, password)
    }

    pub fn ftp_set_home(&self, name: &str, home: &str) -> Result<Value, String> {
        let root = self.ftp_root(&self.ftp_settings_now());
        set_home(&self.ftp_users_path(), &root, name, home)
    }

    pub fn ftp_remove_user(&self, name: &str) -> Result<Value, String> {
        remove_user(&self.ftp_users_path(), name)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn settings_defaults_and_patch() {
        let s = settings(None);
        assert_eq!((s.enabled, s.port, s.passive_start, s.passive_end, s.ftps), (false, 2121, 50000, 50100, true));
        let p = serde_json::from_value::<Map<String, Value>>(json!({ "port": "2222", "enabled": true, "passiveStart": 40000, "passiveEnd": 40010 })).unwrap();
        let s2 = apply_patch(&s, &p).unwrap();
        assert_eq!((s2.port, s2.enabled, s2.passive_start, s2.passive_end), (2222, true, 40000, 40010));
        let sec = to_section(Map::new(), &s2);
        assert_eq!(settings(Some(&sec)), s2);
        assert!(to_section(Map::new(), &Settings::default()).is_empty());
    }

    #[test]
    fn bad_ports_refused() {
        let s = Settings::default();
        let p = |v: Value| serde_json::from_value::<Map<String, Value>>(v).unwrap();
        assert!(apply_patch(&s, &p(json!({ "port": 70000 }))).is_err());
        assert!(apply_patch(&s, &p(json!({ "port": 50050 }))).unwrap_err().contains("passive range"));
        assert!(apply_patch(&s, &p(json!({ "passiveStart": 60000, "passiveEnd": 59000 }))).is_err());
        assert!(apply_patch(&s, &p(json!({ "passiveStart": 80, "passiveEnd": 90 }))).is_err());
        assert!(apply_patch(&s, &p(json!({ "root": "relative/dir" }))).is_err());
        let taken = vec![("MySQL".to_string(), 2121u16)];
        assert!(check_ports(&s, &taken).unwrap_err().contains("MySQL"));
        let taken = vec![("Mailpit".to_string(), 50010u16)];
        assert!(check_ports(&s, &taken).unwrap_err().contains("Mailpit"));
    }

    #[test]
    fn homes_stay_inside() {
        assert_eq!(normalize_home("/site-a/").unwrap(), "site-a");
        assert_eq!(normalize_home("a\\b").unwrap(), "a/b");
        for bad in ["../x", "a/../../b", "C:/Windows", "/../etc", "a/./b"] {
            assert!(normalize_home(bad).is_err(), "{bad}");
        }
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir(t.path().join("site")).unwrap();
        assert_eq!(home_dir(t.path(), "site").unwrap(), Some(t.path().join("site")));
        assert!(home_dir(t.path(), "missing").is_err());
        assert_eq!(home_dir(t.path(), "").unwrap(), None);
    }

    #[test]
    fn the_launch_start_skips_ftp_only_with_no_user() {
        let t = tempfile::tempdir().unwrap();
        let path = users_path(t.path());
        // No users file yet, or an empty list: skipped, without an error to log.
        assert!(launch_skips(&path));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[]").unwrap();
        assert!(launch_skips(&path));
        // A user: the server starts at launch.
        add_user(&path, t.path(), "alice", "s3cret-pass", "").unwrap();
        assert!(!launch_skips(&path));
        // A file that can't be parsed is not "no user": the start runs and says why.
        std::fs::write(&path, "{not json").unwrap();
        assert!(!launch_skips(&path));
    }

    #[test]
    fn users_hashed_never_plain() {
        let t = tempfile::tempdir().unwrap();
        let path = users_path(t.path());
        add_user(&path, t.path(), "alice", "s3cret-pass", "").unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("s3cret-pass"));
        assert!(raw.contains("$2"));
        assert!(add_user(&path, t.path(), "Alice", "another-pass", "").is_err(), "names are unique, case-insensitively");
        assert!(add_user(&path, t.path(), "bob", "short", "").is_err());
        assert!(add_user(&path, t.path(), "bad name", "long-enough", "").is_err());
        let public = users_public(&path);
        assert_eq!(public, json!([{ "name": "alice", "home": "" }]));
        assert!(!public.to_string().contains("$2"));
        set_password(&path, "alice", "new-password").unwrap();
        let u = &load_users(&path)[0];
        assert!(bcrypt::verify("new-password", &u.hash).unwrap());
        remove_user(&path, "alice").unwrap();
        assert!(load_users(&path).is_empty());
    }

    #[test]
    fn dummy_hash_is_a_valid_bcrypt_hash() {
        // A malformed dummy would answer an unknown name instantly (timing tells names apart):
        // verify must run the full bcrypt and say "no", never fail to parse the hash.
        assert!(matches!(bcrypt::verify("x", DUMMY_HASH), Ok(false)));
        assert!(matches!(bcrypt::verify("", DUMMY_HASH), Ok(false)));
        // And it costs what a real user's check costs.
        let real = bcrypt::hash("some-password", BCRYPT_COST).unwrap();
        assert_eq!(&real[..7], &DUMMY_HASH[..7], "same bcrypt version and cost as stored hashes");
    }

    #[test]
    fn lan_needs_both_switches() {
        assert_eq!(bind_ip(false, false), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(bind_ip(true, false), IpAddr::V4(Ipv4Addr::LOCALHOST), "LAN access alone keeps FTP on this machine");
        assert_eq!(bind_ip(false, true), IpAddr::V4(Ipv4Addr::LOCALHOST), "FTP's switch does nothing while LAN access is off");
        assert_eq!(bind_ip(true, true), IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        let s = Settings::default();
        assert!(!s.allow_lan, "off by default");
        let p = serde_json::from_value::<Map<String, Value>>(json!({ "allowLan": true })).unwrap();
        let s2 = apply_patch(&s, &p).unwrap();
        assert!(s2.allow_lan);
        let sec = to_section(Map::new(), &s2);
        assert_eq!(sec.get("allow_lan"), Some(&json!(true)));
        assert_eq!(settings(Some(&sec)), s2);
        assert_eq!(serde_json::to_value(&s2).unwrap()["allowLan"], json!(true));
    }

    #[test]
    fn damaged_users_file_is_never_overwritten() {
        let t = tempfile::tempdir().unwrap();
        let path = users_path(t.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let damaged = b"[{\"name\":\"alice\",\"hash\":\"$2b$10$x\"" as &[u8];
        std::fs::write(&path, damaged).unwrap();
        let e = add_user(&path, t.path(), "bob", "long-enough", "").unwrap_err();
        assert!(e.contains("damaged"), "{e}");
        assert!(set_password(&path, "alice", "long-enough").is_err());
        assert!(set_home(&path, t.path(), "alice", "").is_err());
        assert!(remove_user(&path, "alice").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), damaged, "left as it was");
        assert_eq!(std::fs::read(unreadable_copy(&path)).unwrap(), damaged, "a copy kept");
        // No file at all is simply no users yet.
        let fresh = users_path(&t.path().join("other"));
        assert!(read_users(&fresh).unwrap().is_empty());
    }

    #[test]
    fn user_changes_at_once_keep_every_user() {
        let t = tempfile::tempdir().unwrap();
        let path = users_path(t.path());
        let handles: Vec<_> = (0..6)
            .map(|i| {
                let (path, root) = (path.clone(), t.path().to_path_buf());
                std::thread::spawn(move || add_user(&path, &root, &format!("user{i}"), "long-enough", "").unwrap())
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(load_users(&path).len(), 6);
    }

    /// A free port and a free passive range after it, no two servers of this program on the same
    /// ones: between the look at a port and its use another test's server could take it.
    pub(crate) fn free_ports() -> (u16, RangeInclusive<u16>) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        loop {
            // 20000 to 31999, below the ports macOS and Linux give out; each test program starts elsewhere.
            let n = std::process::id().wrapping_mul(7).wrapping_add(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) % 1500;
            let p = 20000 + n as u16 * 8;
            if (p..=p + 6).all(|q| std::net::TcpListener::bind(("127.0.0.1", q)).is_ok()) {
                return (p, p + 1..=p + 6);
            }
        }
    }

    fn spec(t: &Path) -> StartSpec {
        let root = t.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let users = users_path(t);
        if load_users(&users).is_empty() {
            add_user(&users, &root, "alice", "s3cret-pass", "").unwrap();
        }
        let (port, passive) = free_ports();
        StartSpec { bind: IpAddr::V4(Ipv4Addr::LOCALHOST), port, passive, root, users, log: t.join("ftp.log"), tls: None, empty: t.join("empty") }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn second_start_while_starting_joins_the_first() {
        let t = tempfile::tempdir().unwrap();
        let rt = Runtime::default();
        let sp = spec(t.path());
        let (a, b) = tokio::join!(rt.start(sp.clone()), rt.start(sp.clone()));
        assert!(a.is_ok(), "{a:?}");
        assert!(b.is_ok(), "the second start must not fail its port check against the first: {b:?}");
        assert_eq!(rt.status().state, "running");
        assert!(rt.stop().await);
        assert_eq!(rt.status().state, "stopped");
    }

    async fn reply(r: &mut tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>) -> String {
        use tokio::io::AsyncBufReadExt;
        let mut line = String::new();
        loop {
            line.clear();
            r.read_line(&mut line).await.unwrap();
            // Multi-line replies end with "NNN " (a space after the code).
            if line.len() >= 4 && line.as_bytes()[3] == b' ' {
                return line;
            }
            assert!(!line.is_empty(), "control connection closed");
        }
    }

    async fn cmd(w: &mut tokio::net::tcp::OwnedWriteHalf, r: &mut tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>, c: &str) -> String {
        use tokio::io::AsyncWriteExt;
        w.write_all(format!("{c}
").as_bytes()).await.unwrap();
        reply(r).await
    }

    /// Windows lets two sockets with SO_REUSEADDR listen on one port, and then a client's file goes
    /// into another session's transfer (libunftp up to 0.25).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_sessions_never_wait_on_one_data_port() {
        let t = tempfile::tempdir().unwrap();
        let rt = Runtime::default();
        let mut sp = spec(t.path());
        sp.passive = sp.port + 1..=sp.port + 1;
        rt.start(sp.clone()).await.unwrap();
        let mut open = Vec::new();
        let mut answers = Vec::new();
        for _ in 0..2 {
            let (r, mut w) = tokio::net::TcpStream::connect(("127.0.0.1", sp.port)).await.unwrap().into_split();
            let mut r = tokio::io::BufReader::new(r);
            assert!(reply(&mut r).await.starts_with("220"));
            assert!(cmd(&mut w, &mut r, "USER alice").await.starts_with("331"));
            assert!(cmd(&mut w, &mut r, "PASS s3cret-pass").await.starts_with("230"));
            answers.push(cmd(&mut w, &mut r, "PASV").await[..3].to_string());
            open.push((r, w));
        }
        assert_eq!(answers, ["227", "425"], "the only port is taken by the first session");
        rt.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_ends_transfers_under_way() {
        use tokio::io::AsyncWriteExt;
        let t = tempfile::tempdir().unwrap();
        let rt = Runtime::default();
        let sp = spec(t.path());
        rt.start(sp.clone()).await.unwrap();
        let ctl = tokio::net::TcpStream::connect(("127.0.0.1", sp.port)).await.unwrap();
        let (r, mut w) = ctl.into_split();
        let mut r = tokio::io::BufReader::new(r);
        assert!(reply(&mut r).await.starts_with("220"));
        assert!(cmd(&mut w, &mut r, "USER alice").await.starts_with("331"));
        assert!(cmd(&mut w, &mut r, "PASS s3cret-pass").await.starts_with("230"));
        assert!(cmd(&mut w, &mut r, "TYPE I").await.starts_with("200"));
        let pasv = cmd(&mut w, &mut r, "PASV").await;
        assert!(pasv.starts_with("227"), "{pasv}");
        let nums: Vec<u16> = pasv[pasv.find('(').unwrap() + 1..pasv.find(')').unwrap()].split(',').map(|n| n.trim().parse().unwrap()).collect();
        let data_port = nums[4] * 256 + nums[5];
        let mut data = tokio::net::TcpStream::connect(("127.0.0.1", data_port)).await.unwrap();
        assert!(cmd(&mut w, &mut r, "STOR big.bin").await.starts_with("150"));
        let chunk = vec![7u8; 64 * 1024];
        for _ in 0..16 {
            data.write_all(&chunk).await.unwrap();
        }
        data.flush().await.unwrap();
        let file = sp.root.join("big.bin");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0) == 0 {
            assert!(std::time::Instant::now() < deadline, "the upload never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(rt.stop().await);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let at_stop = std::fs::metadata(&file).unwrap().len();
        // The client goes on sending: none of it may land once the server is stopped.
        for _ in 0..64 {
            if data.write_all(&chunk).await.is_err() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(std::fs::metadata(&file).unwrap().len(), at_stop, "a stopped server wrote more of the upload");
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", sp.port)).await.is_err(), "the control port is closed");
    }
}
