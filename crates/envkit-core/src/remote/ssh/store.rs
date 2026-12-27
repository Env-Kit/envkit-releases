//! Saved SSH sessions: `<data>/ssh/sessions.json`. Only what is not secret is in the file;
//! a saved password or key passphrase is in the credential store (secrets.rs) and the file only
//! says that one exists (`hasPassword`, `hasPassphrase`).
//!
//! The first read also brings in the servers the old Servers page knew (the ones the user named
//! for a site, extensions.rs), once, as sessions signing in with EnvKit's key.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::base::sync::Lock;

use super::snippets::{self, Scope, Snippet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum AuthKind {
    /// EnvKit's own key (ssh_keys.rs).
    #[default]
    Envkit,
    /// A private key file of the user's (an optional passphrase in the credential store).
    KeyFile,
    /// A password (in the credential store, or asked each time).
    Password,
    /// The running SSH agent (OpenSSH agent / Pageant on Windows, SSH_AUTH_SOCK elsewhere).
    Agent,
}

fn default_port() -> u16 {
    22
}
fn default_user() -> String {
    "root".into()
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub name: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_user")]
    pub user: String,
    #[serde(default)]
    pub auth: AuthKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_dir: Option<String>,
    /// The SFTP panel follows the terminal's folder.
    #[serde(default = "yes")]
    pub follow_cwd: bool,
    /// Start bash/zsh with EnvKit's prompt hook (it reports the folder; nothing on the server
    /// is written for it).
    #[serde(default = "yes")]
    pub shell_integration: bool,
    /// The server status row (CPU, RAM, network, disks) may sample this server: one short
    /// read-only command every few seconds while its tab is visible (ssh/stats.rs).
    #[serde(default = "yes")]
    pub server_stats: bool,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub has_passphrase: bool,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected: Option<u64>,
    /// Where it came from: `servers` (brought in, see `migrated_servers`), `ssh-config` (an import).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// "Let AI tools use this server": MCP's ssh_* tools may reach it (ssh/ai.rs). Off unless the
    /// user turns it on in the session editor.
    #[serde(default)]
    pub ai_allowed: bool,
    /// Its environment tag (Servers → session → Environment): a built-in id ([`BUILTIN_ENVS`])
    /// or a custom tag's id ([`SessionsFile::envs`]). Never written when unset, so a file of a
    /// user who never tags anything stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    /// Connect through this other saved session first (a jump host, `ssh -J`): a reference, so the
    /// jump host's sign-in, saved secrets and known host key are its own session's. Never written
    /// when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump_id: Option<String>,
    /// Its place in its group once the user dragged sessions there (Servers → drag a row, or
    /// Alt+↑/↓): lower first. Without one a session sorts after the placed ones, favourites first,
    /// then by name ([`display_cmp`]), as before drag-and-drop. Never written when unset, so a file
    /// nobody reordered stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    /// Its port forwards (Servers → session → Port forwarding, tunnels.rs). Never written when
    /// empty; no secret in them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tunnels: Vec<super::tunnels::Tunnel>,
}

/// The most jump hosts in front of a server (a chain longer than this is refused).
pub const MAX_JUMPS: usize = 4;

/// Why a chain of jump hosts can't be followed.
#[derive(Debug, Clone, PartialEq)]
pub enum ChainError {
    /// The jump host session (this id) is gone.
    Missing(String),
    /// The chain comes back to a session already in it.
    Cycle,
    TooDeep,
}

impl ChainError {
    pub fn message(&self) -> &'static str {
        match self {
            ChainError::Missing(_) => "The jump host session was deleted: pick another one in Edit (Connect through).",
            ChainError::Cycle => "The jump hosts form a loop (a session would connect through itself): pick another one in Edit (Connect through).",
            ChainError::TooDeep => "At most 4 jump hosts can be chained: pick a closer one in Edit (Connect through).",
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            ChainError::Missing(_) => "jumpMissing",
            ChainError::Cycle => "jumpLoop",
            ChainError::TooDeep => "jumpDepth",
        }
    }
}

/// The jump hosts in front of a server whose jump is `jump_id`, outermost first. `self_id` (the
/// server's own session) must not be one of them.
pub fn resolve_jumps(f: &SessionsFile, jump_id: &str, self_id: Option<&str>) -> Result<Vec<Session>, ChainError> {
    let mut out: Vec<Session> = Vec::new();
    let mut next = Some(jump_id.to_string());
    while let Some(id) = next {
        if self_id == Some(id.as_str()) || out.iter().any(|s| s.id == id) {
            return Err(ChainError::Cycle);
        }
        if out.len() >= MAX_JUMPS {
            return Err(ChainError::TooDeep);
        }
        let s = f.sessions.iter().find(|s| s.id == id).ok_or_else(|| ChainError::Missing(id.clone()))?;
        next = s.jump_id.clone();
        out.push(s.clone());
    }
    out.reverse();
    Ok(out)
}

/// A session and its jump hosts, outermost first (the session itself last).
pub fn resolve_chain(f: &SessionsFile, id: &str) -> Result<Vec<Session>, ChainError> {
    let s = f.sessions.iter().find(|s| s.id == id).ok_or_else(|| ChainError::Missing(id.to_string()))?;
    let mut out = match &s.jump_id {
        Some(j) => resolve_jumps(f, j, Some(id))?,
        None => Vec::new(),
    };
    out.push(s.clone());
    Ok(out)
}

/// A custom environment tag (the built-ins are [`BUILTIN_ENVS`]; their names and colors come
/// from the window). `warn`: the window marks its tabs as dangerous and asks before a snippet runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvTag {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub warn: bool,
}

/// The built-in environment tags: (id, warn). Names and colors are the window's (i18n, theme).
pub const BUILTIN_ENVS: [(&str, bool); 5] = [("local", false), ("testing", false), ("dev", false), ("staging", false), ("production", true)];

pub fn is_builtin_env(id: &str) -> bool {
    BUILTIN_ENVS.iter().any(|(b, _)| *b == id)
}

/// The most custom tags a file keeps.
pub const MAX_ENVS: usize = 50;

pub(crate) fn valid_id(i: &str) -> bool {
    !i.is_empty() && i.len() <= 40 && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_color(c: &str) -> bool {
    c.len() <= 16 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '#' || ch == '-')
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub sessions: Vec<Session>,
    /// Servers kept elsewhere before this list existed were brought in, once (extensions.rs). Kept
    /// by every build: without it, one that brings them in would add deleted ones again.
    #[serde(default)]
    pub migrated_servers: bool,
    /// Custom environment tags (the built-ins are not stored). Not written while empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub envs: Vec<EnvTag>,
    /// The section's own switches (shared by every window). Not written while all are default.
    #[serde(default, skip_serializing_if = "Prefs::is_default")]
    pub prefs: Prefs,
}

/// Servers → ⋯ switches kept with the sessions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    /// The server status row under each terminal (each session can turn it off for itself).
    #[serde(default = "yes")]
    pub server_stats: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { server_stats: true }
    }
}

impl Prefs {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The section's switches.
pub fn prefs(data_root: &Path) -> Prefs {
    load(data_root).prefs
}

/// Changes the switches given in `v` (`serverStats`); the others stay.
pub fn set_prefs(data_root: &Path, v: &Value) -> Result<Prefs, String> {
    update(data_root, |f| {
        if let Some(b) = v.get("serverStats").and_then(Value::as_bool) {
            f.prefs.server_stats = b;
        }
        Ok(f.prefs.clone())
    })
}

impl SessionsFile {
    /// Whether a session may carry this tag: a built-in or one of the file's custom tags.
    pub fn knows_env(&self, id: &str) -> bool {
        is_builtin_env(id) || self.envs.iter().any(|e| e.id == id)
    }
}

pub fn file(data_root: &Path) -> PathBuf {
    super::dir(data_root).join("sessions.json")
}

fn lock() -> &'static Mutex<()> {
    static L: Mutex<()> = Mutex::new(());
    &L
}

pub fn load(data_root: &Path) -> SessionsFile {
    std::fs::read_to_string(file(data_root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(data_root: &Path, f: &SessionsFile) -> Result<(), String> {
    let path = file(data_root);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Could not save the sessions: {e}"))?;
    }
    let mut f = f.clone();
    f.version = 1;
    let text = serde_json::to_string_pretty(&f).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic_mode(&path, text.as_bytes(), Some(0o600)).map_err(|e| format!("Could not save the sessions: {e}"))
}

/// Reads the file and changes it under the store's lock.
pub fn update<T>(data_root: &Path, f: impl FnOnce(&mut SessionsFile) -> Result<T, String>) -> Result<T, String> {
    let _g = lock().guard();
    let mut file: SessionsFile = crate::base::atomic::read_json_to_change(&file(data_root))?;
    let out = f(&mut file)?;
    save(data_root, &file)?;
    Ok(out)
}

pub fn new_id() -> String {
    format!("s{}", crate::base::broker_protocol::random_hex(8))
}

/// The session the window sent, checked and cleaned (unknown fields ignored, secrets never
/// read from it). `id` empty or missing: a new session.
pub fn from_input(v: &Value) -> Result<Session, String> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let opt = |k: &str| Some(s(k)).filter(|x| !x.is_empty());
    let host = s("host");
    if !crate::base::ssh_keys::valid_host(&host) {
        return Err("Enter a server address (a host name or an IP address).".into());
    }
    let port = match v.get("port") {
        None | Some(Value::Null) => 22,
        Some(p) => p.as_u64().or_else(|| p.as_str().and_then(|x| x.trim().parse().ok())).and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0).ok_or("Enter a port between 1 and 65535.")?,
    };
    let user = Some(s("user")).filter(|u| !u.is_empty()).unwrap_or_else(default_user);
    if !valid_user(&user) {
        return Err("That user name can't be used for SSH.".into());
    }
    let auth: AuthKind = serde_json::from_value(v.get("auth").cloned().unwrap_or(json!("envkit"))).map_err(|_| "Pick how to sign in.")?;
    let key_path = opt("keyPath");
    if auth == AuthKind::KeyFile && key_path.is_none() {
        return Err("Pick the private key file.".into());
    }
    let mut name = s("name");
    if name.is_empty() {
        name = host.clone();
    }
    if name.chars().count() > 80 {
        return Err("Use a shorter name (80 characters at most).".into());
    }
    let group = opt("group").filter(|g| g.chars().count() <= 60);
    let color = opt("color").filter(|c| valid_color(c));
    let env = opt("env").filter(|e| valid_id(e));
    let startup_dir = opt("startupDir").filter(|d| d.starts_with('/') || d.starts_with('~'));
    let id = Some(s("id")).filter(|i| valid_id(i)).unwrap_or_else(new_id);
    let jump_id = opt("jumpId").filter(|j| valid_id(j));
    let b = |k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
    Ok(Session {
        id,
        name,
        host,
        port,
        user,
        auth,
        key_path: if auth == AuthKind::KeyFile { key_path } else { None },
        group,
        color,
        favorite: b("favorite", false),
        startup_dir,
        follow_cwd: b("followCwd", true),
        shell_integration: b("shellIntegration", true),
        server_stats: b("serverStats", true),
        has_password: false,
        has_passphrase: false,
        last_connected: None,
        origin: None,
        ai_allowed: b("aiAllowed", false),
        env,
        jump_id,
        order: None,
        tunnels: super::tunnels::list_from_input(v.get("tunnels")),
    })
}

/// A login name: what OpenSSH accepts without quoting trouble (letters, digits, `._-`, and `$`
/// at the end for Samba machine accounts).
pub fn valid_user(u: &str) -> bool {
    !u.is_empty() && u.len() <= 64 && !u.starts_with('-') && u.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '$'))
}

/// Saves a session the window edited: its earlier flags that aren't edited here (secrets,
/// last connected, origin) are kept.
pub fn upsert(data_root: &Path, mut s: Session) -> Result<Session, String> {
    update(data_root, |f| {
        if s.env.as_deref().is_some_and(|e| !f.knows_env(e)) {
            s.env = None;
        }
        if let Some(j) = s.jump_id.clone() {
            if j == s.id {
                return Err("A session can't be its own jump host.".into());
            }
            match resolve_jumps(f, &j, Some(&s.id)) {
                Ok(_) => {}
                Err(ChainError::Missing(_)) => return Err("That jump host session no longer exists: pick another one.".into()),
                Err(ChainError::Cycle) => return Err("That jump host connects through this session, which would make a loop: pick another one.".into()),
                Err(ChainError::TooDeep) => return Err("At most 4 jump hosts can be chained: pick a closer one.".into()),
            }
        }
        if let Some(old) = f.sessions.iter_mut().find(|x| x.id == s.id) {
            s.has_password = old.has_password && s.auth == AuthKind::Password;
            s.has_passphrase = old.has_passphrase && s.auth == AuthKind::KeyFile;
            s.last_connected = old.last_connected;
            s.origin = old.origin.clone();
            // Its tunnels are edited on their own (ssh.saveTunnel), never by the session editor.
            s.tunnels = old.tunnels.clone();
            // Edited into another group: it goes after the placed sessions there.
            s.order = if old.group == s.group { old.order } else { None };
            *old = s.clone();
        } else {
            f.sessions.push(s.clone());
        }
        Ok(s)
    })
}

pub fn get(data_root: &Path, id: &str) -> Option<Session> {
    load(data_root).sessions.into_iter().find(|s| s.id == id)
}

pub fn remove(data_root: &Path, id: &str) -> Result<bool, String> {
    update(data_root, |f| {
        let n = f.sessions.len();
        f.sessions.retain(|s| s.id != id);
        Ok(f.sessions.len() != n)
    })
}

/// The order the window shows a group's sessions in (lib/ssh.ts `compareSessions`): placed ones
/// by their place, then the rest favourites first and by name.
pub fn display_cmp(a: &Session, b: &Session) -> std::cmp::Ordering {
    let name = |s: &Session| s.name.to_lowercase();
    match (a.order, b.order) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| name(a).cmp(&name(b))),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.favorite.cmp(&a.favorite).then_with(|| name(a).cmp(&name(b))),
    }
}

/// Servers → drag sessions (or "Move to group…", Alt+↑/↓): `ids` go into `group` (None =
/// ungrouped), in that order, just before `before_id` there, or at the end when it is missing,
/// one of the moved ones, or in another group. The target group's sessions are numbered in their
/// new order; one save. `shown`: the group's ids as the window draws them (its name sort can
/// differ from [`display_cmp`]'s in places), first in that order. Returns how many moved (ids no
/// longer here are left out).
pub fn move_sessions(data_root: &Path, ids: &[String], group: Option<&str>, before_id: Option<&str>, shown: &[String]) -> Result<usize, String> {
    let group = group.map(str::trim).filter(|g| !g.is_empty()).map(str::to_string);
    if group.as_ref().is_some_and(|g| g.chars().count() > 60) {
        return Err("Use a shorter group name (60 characters at most).".into());
    }
    update(data_root, |f| {
        let mut moving: Vec<String> = Vec::new();
        for id in ids {
            if !moving.contains(id) && f.sessions.iter().any(|s| &s.id == id) {
                moving.push(id.clone());
            }
        }
        if moving.is_empty() {
            return Err("Those sessions are no longer here.".into());
        }
        let norm = |g: &Option<String>| g.as_deref().map(str::trim).filter(|g| !g.is_empty()).map(str::to_string);
        let mut rest: Vec<&Session> = f.sessions.iter().filter(|s| norm(&s.group) == group && !moving.contains(&s.id)).collect();
        let seen = |s: &Session| shown.iter().position(|x| *x == s.id).unwrap_or(usize::MAX);
        rest.sort_by(|a, b| seen(a).cmp(&seen(b)).then_with(|| display_cmp(a, b)));
        let mut list: Vec<String> = rest.into_iter().map(|s| s.id.clone()).collect();
        let at = before_id.and_then(|b| list.iter().position(|x| x == b)).unwrap_or(list.len());
        list.splice(at..at, moving.iter().cloned());
        for s in f.sessions.iter_mut() {
            if moving.contains(&s.id) {
                s.group = group.clone();
            }
            if let Some(i) = list.iter().position(|x| x == &s.id) {
                s.order = Some(i as u32);
            }
        }
        Ok(moving.len())
    })
}

pub fn set_flags(data_root: &Path, id: &str, change: impl FnOnce(&mut Session)) -> Result<(), String> {
    update(data_root, |f| {
        if let Some(s) = f.sessions.iter_mut().find(|s| s.id == id) {
            change(s);
        }
        Ok(())
    })
}

/// A custom environment tag the window sent, checked (`id` empty or missing: a new tag).
pub fn env_from_input(v: &Value) -> Result<EnvTag, String> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let name = s("name");
    if name.is_empty() {
        return Err("Give the environment a name.".into());
    }
    if name.chars().count() > 40 {
        return Err("Use a shorter name (40 characters at most).".into());
    }
    let color = s("color");
    if !valid_color(&color) {
        return Err("Pick a color for the environment.".into());
    }
    let id = Some(s("id")).filter(|i| valid_id(i)).unwrap_or_else(|| format!("e{}", crate::base::broker_protocol::random_hex(8)));
    if is_builtin_env(&id) {
        return Err("The built-in environments can't be changed.".into());
    }
    Ok(EnvTag { id, name, color, warn: v.get("warn").and_then(Value::as_bool).unwrap_or(false) })
}

/// Adds or edits a custom environment tag.
pub fn save_env(data_root: &Path, e: EnvTag) -> Result<EnvTag, String> {
    update(data_root, |f| {
        if f.envs.iter().any(|x| x.id != e.id && x.name.eq_ignore_ascii_case(&e.name)) {
            return Err("There is already an environment with that name.".into());
        }
        if let Some(old) = f.envs.iter_mut().find(|x| x.id == e.id) {
            *old = e.clone();
        } else {
            if f.envs.len() >= MAX_ENVS {
                return Err(format!("There can be {MAX_ENVS} custom environments at most."));
            }
            f.envs.push(e.clone());
        }
        Ok(e)
    })
}

/// Deletes a custom environment tag; the sessions that had it get none. Built-ins are refused.
pub fn delete_env(data_root: &Path, id: &str) -> Result<bool, String> {
    if is_builtin_env(id) {
        return Err("The built-in environments can't be deleted.".into());
    }
    update(data_root, |f| {
        let n = f.envs.len();
        f.envs.retain(|e| e.id != id);
        for s in f.sessions.iter_mut().filter(|s| s.env.as_deref() == Some(id)) {
            s.env = None;
        }
        Ok(f.envs.len() != n)
    })
}

/// The sessions as a file to share: no passwords or passphrases (the file never has them), and
/// whether one was saved isn't said either; key files by path only. The snippets go in a
/// top-level `snippets` key (an older build reads only `sessions`): a session's own snippet names
/// its session by host, port and user (`scope.target`), since ids are not carried over.
///
/// A session's jump host goes as a reference local to the file (`ref` on every session, `jump` on
/// the one connecting through another; format 2). A file without any jump host stays format 1.
pub fn export(f: &SessionsFile, snips: &[Snippet]) -> Value {
    export_with(f, snips, &mut |_, _| {})
}

/// [`export`], with `extra` adding to each session's entry (the encrypted export's secrets:
/// `password`, `passphrase`, `keyFile {name, pem}`).
pub fn export_with(f: &SessionsFile, snips: &[Snippet], extra: &mut dyn FnMut(&Session, &mut Value)) -> Value {
    let index = |id: &str| f.sessions.iter().position(|s| s.id == id);
    let jumps = f.sessions.iter().any(|s| s.jump_id.as_deref().and_then(index).is_some());
    let list: Vec<Value> = f
        .sessions
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut v = json!({ "name": s.name, "host": s.host, "port": s.port, "user": s.user, "auth": s.auth, "group": s.group, "followCwd": s.follow_cwd, "shellIntegration": s.shell_integration });
            if let Some(k) = &s.key_path {
                v["keyPath"] = json!(k);
            }
            if !s.server_stats {
                v["serverStats"] = json!(false);
            }
            if let Some(e) = s.env.as_deref().filter(|e| f.knows_env(e)) {
                v["env"] = json!(e);
            }
            if let Some(o) = s.order {
                v["order"] = json!(o);
            }
            if !s.tunnels.is_empty() {
                v["tunnels"] = json!(s.tunnels);
            }
            if jumps {
                v["ref"] = json!(format!("r{}", i + 1));
                if let Some(j) = s.jump_id.as_deref().and_then(index) {
                    v["jump"] = json!(format!("r{}", j + 1));
                }
            }
            extra(s, &mut v);
            v
        })
        .collect();
    let mut out = json!({ "envkitSshSessions": if jumps { 2 } else { 1 }, "sessions": list });
    if !f.envs.is_empty() {
        out["envs"] = json!(f.envs);
    }
    if !snips.is_empty() {
        out["snippets"] = Value::Array(snips.iter().map(|n| export_snippet(f, n)).collect());
    }
    out
}

fn export_snippet(f: &SessionsFile, n: &Snippet) -> Value {
    let scope = match &n.scope {
        Scope::Global => json!({ "kind": "global" }),
        Scope::Group { group } => json!({ "kind": "group", "group": group }),
        // A session that is gone (it shouldn't be: deleting one removes its snippets) leaves the
        // snippet for every tab.
        Scope::Session { session_id } => match f.sessions.iter().find(|s| &s.id == session_id) {
            Some(s) => json!({ "kind": "session", "target": { "host": s.host, "port": s.port, "user": s.user } }),
            None => json!({ "kind": "global" }),
        },
    };
    let mut v = json!({ "name": n.name, "body": n.body, "scope": scope, "run": n.run });
    if let Some(d) = &n.description {
        v["description"] = json!(d);
    }
    v
}

/// Adds the snippets of an export: one with the same name and body as a snippet here is skipped;
/// a session's own snippet goes to the session here with the same host, port and user (new or
/// already there), or to every tab when there is none. (added, skipped).
fn import_snippets(data_root: &Path, list: &[Value]) -> Result<(usize, usize), String> {
    let sessions = load(data_root).sessions;
    snippets::update(data_root, |f| {
        let (mut added, mut skipped) = (0, 0);
        for v in list {
            let mut v = v.clone();
            let target = v.pointer("/scope/target").cloned();
            if let Some(o) = v.as_object_mut() {
                o.remove("id");
                if let Some(t) = &target {
                    let host = t.get("host").and_then(Value::as_str).unwrap_or_default();
                    let port = t.get("port").and_then(Value::as_u64).unwrap_or(22);
                    let user = t.get("user").and_then(Value::as_str).unwrap_or_default();
                    let scope = match sessions.iter().find(|s| s.host == host && u64::from(s.port) == port && s.user == user) {
                        Some(s) => json!({ "kind": "session", "sessionId": s.id }),
                        None => json!({ "kind": "global" }),
                    };
                    o.insert("scope".into(), scope);
                }
            }
            let n = match snippets::from_input(&v) {
                // A session id without a target came from another machine's sessions: not ours.
                Ok(n) if matches!(n.scope, Scope::Session { .. }) && target.is_none() => Snippet { scope: Scope::Global, ..n },
                Ok(n) => n,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            if f.snippets.len() >= snippets::MAX_SNIPPETS || f.snippets.iter().any(|x| x.name == n.name && x.body == n.body) {
                skipped += 1;
                continue;
            }
            f.snippets.push(n);
            added += 1;
        }
        Ok((added, skipped))
    })
}

/// What to do with a session of the file that is already here (same host, port and user).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnConflict {
    /// Keep the one here (the default).
    Skip,
    /// The file's settings (and secrets, when it has them) replace the one here; its id, AI
    /// permission and last-connected time stay, so tabs, snippets and jumps that use it still do.
    Replace,
    /// Add the file's as another session.
    Copy,
}

impl OnConflict {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "skip" => Some(Self::Skip),
            "replace" => Some(Self::Replace),
            "copy" => Some(Self::Copy),
            _ => None,
        }
    }
}

/// The biggest private key file an export carries (and an import writes).
pub const MAX_KEY_FILE: usize = 64 * 1024;

/// Whether this text is a private key (PEM / OpenSSH / PuTTY), the only file content an export
/// carries.
pub fn looks_like_private_key(text: &str) -> bool {
    text.len() <= MAX_KEY_FILE && ((text.contains("-----BEGIN") && text.contains("PRIVATE KEY")) || text.starts_with("PuTTY-User-Key-File-"))
}

/// A key file name an import may write: the file's own name with only `A-Za-z0-9._-`.
fn key_file_name(name: &str) -> String {
    // The last part of a Windows or POSIX path, whichever machine wrote it.
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = base.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')).take(60).collect();
    let clean = clean.trim_start_matches('.').to_string();
    if clean.is_empty() {
        "imported_key".into()
    } else {
        clean
    }
}

/// Writes an imported private key to `<data>/ssh/keys/<name>` (0600): the file with that name
/// when it already has these bytes, else a free name next to it. Its path.
fn write_imported_key(data_root: &Path, name: &str, pem: &str) -> Result<String, String> {
    if !looks_like_private_key(pem) {
        return Err("not a private key".into());
    }
    let dir = super::dir(data_root).join("keys");
    let base = key_file_name(name);
    for n in 1..100 {
        let path = if n == 1 { dir.join(&base) } else { dir.join(format!("{base}-{n}")) };
        match std::fs::read(&path) {
            Ok(have) if have == pem.as_bytes() => return Ok(path.to_string_lossy().to_string()),
            Ok(_) => continue,
            Err(_) if path.exists() => continue,
            Err(_) => {
                crate::base::atomic::write_atomic_mode(&path, pem.as_bytes(), Some(0o600)).map_err(|e| e.to_string())?;
                return Ok(path.to_string_lossy().to_string());
            }
        }
    }
    Err("no free key file name".into())
}

/// How many of the file's sessions are already here (same host, port and user): when the
/// window's import finds some, it asks what to do with them.
pub fn import_conflicts(data_root: &Path, file: &Value) -> usize {
    let f = load(data_root);
    file.get("sessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| from_input(v).ok())
        .filter(|s| f.sessions.iter().any(|x| x.host == s.host && x.port == s.port && x.user == s.user))
        .count()
}

/// Adds the sessions of a file [`export`] wrote (Servers → ⋯ → Export) that aren't sessions yet
/// (same host, port and user): {added, skipped}. Each one is checked like a session the window
/// sent; one that doesn't pass is skipped. It gets a new id; no secret is read from the file.
pub fn import_export(data_root: &Path, file: &Value) -> Result<Value, String> {
    import_export_with(data_root, file, OnConflict::Skip, None)
}

/// A secret to keep in the credential store: (session id, password = true / passphrase, value).
type SecretOut = (String, bool, zeroize::Zeroizing<String>);

/// Keeps one secret of a session (id, kind, value) in the credential store.
pub type SaveSecret<'a> = &'a mut dyn FnMut(&str, super::secrets::Kind, &str) -> Result<(), String>;

/// [`import_export`] with a choice for the sessions already here, and, for a decrypted export,
/// `save_secret` keeping its passwords and passphrases (its private keys go to
/// `<data>/ssh/keys`). {added, replaced?, skipped, secretsSaved?, secretsNotSaved?, …}.
pub fn import_export_with(data_root: &Path, file: &Value, mode: OnConflict, mut save_secret: Option<SaveSecret<'_>>) -> Result<Value, String> {
    let list = file
        .get("sessions")
        .and_then(Value::as_array)
        .filter(|_| file.get("envkitSshSessions").is_some())
        .ok_or("That file isn't an EnvKit SSH sessions export (envkit-ssh-sessions.json).")?;
    let with_secrets = save_secret.is_some();
    let snips = file.get("snippets").and_then(Value::as_array).filter(|l| !l.is_empty());
    // Refused before anything is added when the snippets file here can't be read.
    if snips.is_some() {
        snippets::load(data_root)?;
    }
    let mut secrets_out: Vec<SecretOut> = Vec::new();
    let mut keys_not_saved = 0usize;
    let mut out = update(data_root, |f| {
        // Custom tags first (one with the same id or name as a tag here is that tag).
        let mut env_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for v in file.get("envs").and_then(Value::as_array).into_iter().flatten() {
            let Ok(e) = env_from_input(v) else { continue };
            if let Some(have) = f.envs.iter().find(|x| x.id == e.id || x.name.eq_ignore_ascii_case(&e.name)) {
                env_map.insert(e.id.clone(), have.id.clone());
            } else if f.envs.len() < MAX_ENVS {
                env_map.insert(e.id.clone(), e.id.clone());
                f.envs.push(e);
            }
        }
        let (mut added, mut replaced, mut skipped) = (0, 0, 0);
        // A dragged order in the file comes in after the places already used here.
        let order_base = f.sessions.iter().filter_map(|s| s.order).max().map_or(0, |m| m.saturating_add(1));
        // The file's refs to the sessions here (new, or the one already there), and the new
        // (or replaced) sessions' jumps to link once every session is in.
        let mut refs: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut links: Vec<(String, String)> = Vec::new();
        let mut any_jump = false;
        for v in list {
            let mut v = v.clone();
            let file_ref = v.get("ref").and_then(Value::as_str).map(str::to_string);
            let jump_ref = v.get("jump").and_then(Value::as_str).map(str::to_string);
            let file_order = v.get("order").and_then(Value::as_u64).and_then(|o| u32::try_from(o).ok()).map(|o| o.saturating_add(order_base));
            any_jump |= jump_ref.is_some();
            let mut key_file: Option<(String, zeroize::Zeroizing<String>)> = None;
            let mut secrets: Vec<(bool, zeroize::Zeroizing<String>)> = Vec::new();
            if let Some(o) = v.as_object_mut() {
                o.remove("id");
                // A jump host id from another machine is never taken as it is, and a file never
                // lets AI tools in.
                o.remove("jumpId");
                o.remove("aiAllowed");
                for (k, is_pw) in [("password", true), ("passphrase", false)] {
                    if let Some(Value::String(x)) = o.remove(k) {
                        if with_secrets && !x.is_empty() {
                            secrets.push((is_pw, zeroize::Zeroizing::new(x)));
                        }
                    }
                }
                if let Some(k) = o.remove("keyFile") {
                    let name = k.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                    if let (true, Some(pem)) = (with_secrets, k.get("pem").and_then(Value::as_str)) {
                        key_file = Some((name, zeroize::Zeroizing::new(pem.to_string())));
                    }
                }
            }
            let mut s = match from_input(&v) {
                Ok(s) => s,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            let existing = f.sessions.iter().position(|x| x.host == s.host && x.port == s.port && x.user == s.user);
            if let (Some(i), OnConflict::Skip) = (existing, mode) {
                // Already here: its refs point at it, but it isn't re-linked.
                if let Some(r) = file_ref {
                    refs.insert(r, f.sessions[i].id.clone());
                }
                skipped += 1;
                continue;
            }
            if let Some((name, pem)) = &key_file {
                match write_imported_key(data_root, name, pem) {
                    Ok(path) => {
                        s.auth = AuthKind::KeyFile;
                        s.key_path = Some(path);
                    }
                    Err(_) => keys_not_saved += 1,
                }
            }
            s.env = s.env.as_ref().map(|e| env_map.get(e).cloned().unwrap_or_else(|| e.clone())).filter(|e| f.knows_env(e));
            let id = match existing.filter(|_| mode == OnConflict::Replace) {
                Some(i) => {
                    let have = f.sessions[i].clone();
                    let id = have.id.clone();
                    // A file without tunnels for it (an older export) keeps the ones here.
                    let tunnels = if v.get("tunnels").is_some() { s.tunnels.clone() } else { have.tunnels.clone() };
                    f.sessions[i] = Session {
                        tunnels,
                        id: id.clone(),
                        has_password: have.has_password,
                        has_passphrase: have.has_passphrase,
                        last_connected: have.last_connected,
                        origin: have.origin,
                        ai_allowed: have.ai_allowed,
                        jump_id: None,
                        order: if have.group == s.group { have.order } else { file_order },
                        ..s
                    };
                    replaced += 1;
                    id
                }
                None => {
                    let id = s.id.clone();
                    f.sessions.push(Session { origin: Some("import".into()), order: file_order, ..s });
                    added += 1;
                    id
                }
            };
            if let Some(r) = file_ref {
                refs.insert(r, id.clone());
            }
            if let Some(j) = jump_ref {
                links.push((id.clone(), j));
            }
            secrets_out.extend(secrets.into_iter().map(|(pw, x)| (id.clone(), pw, x)));
        }
        let (mut linked, mut dropped) = (0, 0);
        for (id, jump_ref) in links {
            let Some(jump) = refs.get(&jump_ref).filter(|j| **j != id).cloned() else {
                dropped += 1;
                continue;
            };
            if let Some(x) = f.sessions.iter_mut().find(|x| x.id == id) {
                x.jump_id = Some(jump);
            }
            if resolve_chain(f, &id).is_ok() {
                linked += 1;
            } else {
                if let Some(x) = f.sessions.iter_mut().find(|x| x.id == id) {
                    x.jump_id = None;
                }
                dropped += 1;
            }
        }
        let mut out = json!({ "added": added, "skipped": skipped });
        if replaced > 0 {
            out["replaced"] = json!(replaced);
        }
        if any_jump {
            out["jumpsLinked"] = json!(linked);
            out["jumpsDropped"] = json!(dropped);
        }
        Ok(out)
    })?;
    if let Some(save) = save_secret.as_mut() {
        let (mut saved, mut not_saved) = (0usize, keys_not_saved);
        for (id, is_pw, value) in &secrets_out {
            let kind = if *is_pw { super::secrets::Kind::Password } else { super::secrets::Kind::Passphrase };
            let ok = (*save)(id, kind, value).is_ok() && set_flags(data_root, id, |x| if *is_pw { x.has_password = true } else { x.has_passphrase = true }).is_ok();
            if ok {
                saved += 1;
            } else {
                not_saved += 1;
            }
        }
        out["secretsSaved"] = json!(saved);
        out["secretsNotSaved"] = json!(not_saved);
    }
    if let Some(list) = snips {
        let (a, s) = import_snippets(data_root, list)?;
        out["snippetsAdded"] = json!(a);
        out["snippetsSkipped"] = json!(s);
    }
    Ok(out)
}

// ── ~/.ssh/config ────────────────────────────────────────────────────────────

/// A `Host` block of an OpenSSH client config, as far as a session needs it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConfigHost {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    /// `ProxyJump` (or a basic `ProxyCommand ssh -W %h:%p jump`, rewritten as one): the first
    /// value given; `none` turns it off.
    pub proxy_jump: Option<String>,
    /// A `ProxyCommand` EnvKit can't run (anything but `ssh [-q] -W %h:%p [user@]host [-p N]`).
    pub proxy_unsupported: bool,
}

/// A basic `ProxyCommand ssh [-q] -W %h:%p [-l user] [user@]jump [-p N]` as the ProxyJump it
/// means; None for any other command.
pub fn proxy_command_jump(cmd: &str) -> Option<String> {
    let mut it = cmd.split_whitespace();
    let prog = it.next()?;
    let base = prog.rsplit(['/', '\\']).next().unwrap_or(prog).to_ascii_lowercase();
    if base != "ssh" && base != "ssh.exe" {
        return None;
    }
    let (mut forward, mut port, mut user, mut dest): (bool, Option<u16>, Option<String>, Option<String>) = (false, None, None, None);
    while let Some(tok) = it.next() {
        match tok {
            "-q" => {}
            "-W" => {
                if it.next()? != "%h:%p" {
                    return None;
                }
                forward = true;
            }
            "-p" => port = Some(it.next()?.parse().ok()?),
            "-l" => user = Some(it.next()?.to_string()),
            t if t.starts_with('-') => return None,
            t if dest.is_none() => dest = Some(t.to_string()),
            _ => return None,
        }
    }
    let dest = dest?;
    if !forward || dest.contains(['%', ',']) {
        return None;
    }
    let dest = match user {
        Some(u) if !dest.contains('@') => format!("{u}@{dest}"),
        _ => dest,
    };
    Some(match port {
        Some(p) => format!("{dest}:{p}"),
        None => dest,
    })
}

/// One hop of a ProxyJump value: `[ssh://][user@]host[:port]` (an IPv6 host in brackets).
pub fn parse_jump_spec(spec: &str) -> Option<(Option<String>, String, Option<u16>)> {
    let s = spec.trim();
    let s = s.strip_prefix("ssh://").unwrap_or(s);
    let (user, rest) = match s.rsplit_once('@') {
        Some((u, r)) => (Some(u.to_string()), r),
        None => (None, s),
    };
    let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse().ok()?),
            None if after.is_empty() => None,
            None => return None,
        };
        (h.to_string(), port)
    } else {
        match rest.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p.parse().ok()?)),
            None => (rest.to_string(), None),
        }
    };
    if host.is_empty() || port == Some(0) {
        return None;
    }
    Some((user, host, port))
}

/// The `Host` blocks of an ssh config naming one host each (no wildcards, no negations).
/// `Match` blocks and `Include` are skipped (EnvKit doesn't try to be OpenSSH).
pub fn parse_ssh_config(text: &str, home: &Path) -> Vec<ConfigHost> {
    let mut out: Vec<ConfigHost> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.to_ascii_lowercase(), v.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim().trim_matches('"').to_string()),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) {
                        continue;
                    }
                    out.push(ConfigHost { alias: alias.to_string(), ..Default::default() });
                    current.push(out.len() - 1);
                }
            }
            "match" => current.clear(),
            _ => {
                for &i in &current {
                    let h = &mut out[i];
                    // The first value given wins, as in OpenSSH.
                    match key.as_str() {
                        "hostname" if h.host_name.is_none() => h.host_name = Some(value.clone()),
                        "user" if h.user.is_none() => h.user = Some(value.clone()),
                        "port" if h.port.is_none() => h.port = value.parse().ok(),
                        // ProxyJump and ProxyCommand: whichever comes first is the one.
                        "proxyjump" if h.proxy_jump.is_none() && !h.proxy_unsupported => h.proxy_jump = Some(value.clone()),
                        "proxycommand" if h.proxy_jump.is_none() && !h.proxy_unsupported => {
                            if value.eq_ignore_ascii_case("none") {
                                h.proxy_jump = Some("none".into());
                            } else {
                                match proxy_command_jump(&value) {
                                    Some(j) => h.proxy_jump = Some(j),
                                    None => h.proxy_unsupported = true,
                                }
                            }
                        }
                        "identityfile" if h.identity_file.is_none() => {
                            let p = match value.strip_prefix("~/").or_else(|| value.strip_prefix("~\\")) {
                                Some(rest) => home.join(rest).to_string_lossy().to_string(),
                                None => value.clone(),
                            };
                            h.identity_file = Some(p);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    out
}

fn config_session(name: String, host: String, port: u16, user: String, identity_file: Option<&String>) -> Session {
    let (auth, key_path) = match identity_file {
        Some(k) => (AuthKind::KeyFile, Some(k.clone())),
        None => (AuthKind::Agent, None),
    };
    Session {
        id: new_id(),
        name,
        host,
        port,
        user,
        auth,
        key_path,
        group: Some("~/.ssh/config".into()),
        color: None,
        favorite: false,
        startup_dir: None,
        follow_cwd: true,
        shell_integration: true,
        server_stats: true,
        has_password: false,
        has_passphrase: false,
        last_connected: None,
        origin: Some("ssh-config".into()),
        ai_allowed: false,
        env: None,
        jump_id: None,
        order: None,
        tunnels: Vec::new(),
    }
}

/// The local OS user name, which OpenSSH uses when neither the command line nor the config
/// names one (`USER`, then `USERNAME` on Windows). `root` only when it is unknown or isn't a
/// name EnvKit accepts.
fn local_user() -> String {
    local_user_from(|k| std::env::var(k).ok())
}

fn local_user_from(var: impl Fn(&str) -> Option<String>) -> String {
    ["USER", "USERNAME"]
        .iter()
        .filter_map(|k| var(k))
        .map(|u| u.trim().to_string())
        .find(|u| valid_user(u))
        .unwrap_or_else(default_user)
}

fn effective(h: &ConfigHost) -> (String, u16, String) {
    (h.host_name.clone().unwrap_or_else(|| h.alias.clone()), h.port.unwrap_or(22), h.user.clone().unwrap_or_else(default_user))
}

/// Adds the config's hosts that aren't sessions yet: {added, skipped}, and when the config has
/// jump hosts, `jumpsLinked` / `unsupportedProxy`. Two passes: the hosts first, then each new
/// session's ProxyJump is linked to the session of that alias in the file, else a session here
/// with that host, port and user, else a new one (agent sign-in). Sessions already here are never
/// re-linked.
pub fn import_ssh_config(data_root: &Path, hosts: &[ConfigHost]) -> Result<Value, String> {
    update(data_root, |f| {
        let (mut added, mut skipped, mut linked, mut unsupported) = (0, 0, 0, 0);
        let mut alias_ids: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut new_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut pending: Vec<(String, String)> = Vec::new();
        for h in hosts {
            let (host, port, user) = effective(h);
            if !crate::base::ssh_keys::valid_host(&host) || !valid_user(&user) {
                skipped += 1;
                continue;
            }
            if let Some(have) = f.sessions.iter().find(|s| s.host == host && s.port == port && s.user == user) {
                alias_ids.entry(h.alias.clone()).or_insert_with(|| have.id.clone());
                skipped += 1;
                continue;
            }
            let s = config_session(h.alias.clone(), host, port, user, h.identity_file.as_ref());
            alias_ids.entry(h.alias.clone()).or_insert_with(|| s.id.clone());
            new_ids.insert(s.id.clone());
            if h.proxy_unsupported {
                unsupported += 1;
            } else if let Some(j) = h.proxy_jump.as_ref().filter(|j| !j.eq_ignore_ascii_case("none")) {
                pending.push((s.id.clone(), j.clone()));
            }
            f.sessions.push(s);
            added += 1;
        }
        for (id, spec) in pending {
            let mut ids: Vec<String> = Vec::new();
            for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                let Some((u, host, port)) = parse_jump_spec(part) else {
                    ids.clear();
                    break;
                };
                let alias = hosts.iter().find(|h| h.alias == host);
                // The alias's own session, unless the spec names another user or port.
                if let (Some(a), None, None) = (alias, &u, port) {
                    if let Some(i) = alias_ids.get(&a.alias) {
                        ids.push(i.clone());
                        continue;
                    }
                }
                let (bh, bp, bu) = alias.map(effective).unwrap_or_else(|| (host.clone(), 22, local_user()));
                let (jh, jp, ju) = (bh, port.unwrap_or(bp), u.unwrap_or(bu));
                if !crate::base::ssh_keys::valid_host(&jh) || !valid_user(&ju) {
                    ids.clear();
                    break;
                }
                if let Some(have) = f.sessions.iter().find(|s| s.host == jh && s.port == jp && s.user == ju) {
                    ids.push(have.id.clone());
                    continue;
                }
                let s = config_session(part.trim_start_matches("ssh://").to_string(), jh, jp, ju, alias.and_then(|a| a.identity_file.as_ref()));
                ids.push(s.id.clone());
                new_ids.insert(s.id.clone());
                f.sessions.push(s);
                added += 1;
            }
            let Some(last) = ids.last().cloned() else {
                unsupported += 1;
                continue;
            };
            // `a,b`: b goes through a (only set on a session this import added without one).
            for w in ids.windows(2) {
                if w[0] != w[1] && new_ids.contains(&w[1]) {
                    if let Some(x) = f.sessions.iter_mut().find(|x| x.id == w[1] && x.jump_id.is_none()) {
                        x.jump_id = Some(w[0].clone());
                        if resolve_chain(f, &w[1]).is_err() {
                            if let Some(x) = f.sessions.iter_mut().find(|x| x.id == w[1]) {
                                x.jump_id = None;
                            }
                        }
                    }
                }
            }
            if last == id {
                continue;
            }
            if let Some(x) = f.sessions.iter_mut().find(|x| x.id == id) {
                x.jump_id = Some(last);
            }
            if resolve_chain(f, &id).is_ok() {
                linked += 1;
            } else if let Some(x) = f.sessions.iter_mut().find(|x| x.id == id) {
                x.jump_id = None;
            }
        }
        let mut out = json!({ "added": added, "skipped": skipped });
        if linked > 0 {
            out["jumpsLinked"] = json!(linked);
        }
        if unsupported > 0 {
            out["unsupportedProxy"] = json!(unsupported);
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(v: Value) -> Session {
        from_input(&v).unwrap()
    }

    #[test]
    fn defaults_root_and_port_22() {
        let s = input(json!({ "host": "203.0.113.41" }));
        assert_eq!((s.user.as_str(), s.port, s.auth, s.name.as_str()), ("root", 22, AuthKind::Envkit, "203.0.113.41"));
        assert!(s.follow_cwd && s.shell_integration);
        assert!(s.id.starts_with('s'));
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [json!({ "host": "" }), json!({ "host": "-oProxyCommand=x" }), json!({ "host": "a b" }), json!({ "host": "h", "port": 0 }), json!({ "host": "h", "port": 70000 }), json!({ "host": "h", "user": "bad user" }), json!({ "host": "h", "auth": "keyFile" }), json!({ "host": "h", "auth": "telnet" })] {
            assert!(from_input(&bad).is_err(), "{bad}");
        }
        // Secrets are never read from the session the window sends.
        let s = input(json!({ "host": "h", "auth": "password", "password": "pw", "hasPassword": true }));
        assert!(!s.has_password);
    }

    #[test]
    fn store_round_trip_keeps_flags_on_edit() {
        let d = tempfile::tempdir().unwrap();
        let s = upsert(d.path(), input(json!({ "id": "abc", "name": "shop-prod", "host": "h1", "auth": "password", "group": "Client work" }))).unwrap();
        set_flags(d.path(), &s.id, |x| {
            x.has_password = true;
            x.last_connected = Some(42);
        })
        .unwrap();
        // An edit from the window: the saved-password flag and last-connected stay.
        upsert(d.path(), input(json!({ "id": "abc", "name": "shop", "host": "h1", "auth": "password" }))).unwrap();
        let got = get(d.path(), "abc").unwrap();
        assert_eq!((got.name.as_str(), got.has_password, got.last_connected, got.group), ("shop", true, Some(42), None));
        // Switching to key auth drops the password flag.
        upsert(d.path(), input(json!({ "id": "abc", "host": "h1", "auth": "envkit" }))).unwrap();
        assert!(!get(d.path(), "abc").unwrap().has_password);
        assert!(remove(d.path(), "abc").unwrap());
        assert!(!remove(d.path(), "abc").unwrap());
        assert!(load(d.path()).sessions.is_empty());
    }

    #[test]
    fn export_has_no_secrets() {
        let d = tempfile::tempdir().unwrap();
        let s = upsert(d.path(), input(json!({ "host": "h", "auth": "password" }))).unwrap();
        super::super::secrets::set(d.path(), &s.id, super::super::secrets::Kind::Password, "Sup3r-secret").unwrap();
        set_flags(d.path(), &s.id, |x| x.has_password = true).unwrap();
        let text = export(&load(d.path()), &[]).to_string();
        assert!(!text.contains("Sup3r-secret"));
        assert!(!text.contains("hasPassword"));
        assert!(!text.contains(&s.id));
        // And the sessions file itself never holds it.
        assert!(!std::fs::read_to_string(file(d.path())).unwrap().contains("Sup3r-secret"));
    }

    #[test]
    fn ssh_config_import() {
        let home = Path::new("/home/me");
        let text = "Host *\n  User nobody\n\nHost prod web-1 *.internal\n  HostName 203.0.113.41\n  User deploy\n  Port 2222\n  IdentityFile ~/.ssh/prod_ed25519\n  IdentityFile ~/.ssh/other\n\nHost pi\n  HostName=pi.local\n\nMatch host x\n  User ignored\n";
        let hosts = parse_ssh_config(text, home);
        assert_eq!(hosts.len(), 3);
        assert_eq!(hosts[0], ConfigHost { alias: "prod".into(), host_name: Some("203.0.113.41".into()), user: Some("deploy".into()), port: Some(2222), identity_file: Some(home.join(".ssh/prod_ed25519").to_string_lossy().to_string()), ..Default::default() });
        assert_eq!(hosts[2], ConfigHost { alias: "pi".into(), host_name: Some("pi.local".into()), ..Default::default() });
        let d = tempfile::tempdir().unwrap();
        assert_eq!(import_ssh_config(d.path(), &hosts).unwrap(), json!({ "added": 2, "skipped": 1 }));
        let f = load(d.path());
        assert_eq!(f.sessions[0].auth, AuthKind::KeyFile);
        assert_eq!(f.sessions[1].auth, AuthKind::Agent);
        assert_eq!(f.sessions[1].user, "root");
        assert_eq!(import_ssh_config(d.path(), &hosts).unwrap(), json!({ "added": 0, "skipped": 3 }));
    }

    #[test]
    fn import_of_an_export() {
        let a = tempfile::tempdir().unwrap();
        upsert(a.path(), input(json!({ "host": "203.0.113.41", "user": "deploy", "port": 2222, "name": "prod", "group": "Work" }))).unwrap();
        upsert(a.path(), input(json!({ "host": "pi.local", "auth": "keyFile", "keyPath": "C:/keys/pi" }))).unwrap();
        let file = export(&load(a.path()), &[]);
        // An exported sessions file must be importable on another computer.
        let b = tempfile::tempdir().unwrap();
        upsert(b.path(), input(json!({ "host": "pi.local" }))).unwrap();
        assert_eq!(import_export(b.path(), &file).unwrap(), json!({ "added": 1, "skipped": 1 }));
        let f = load(b.path());
        let prod = f.sessions.iter().find(|s| s.host == "203.0.113.41").unwrap();
        assert_eq!((prod.name.as_str(), prod.port, prod.user.as_str(), prod.group.as_deref(), prod.origin.as_deref()), ("prod", 2222, "deploy", Some("Work"), Some("import")));
        assert!(!prod.has_password && !prod.ai_allowed);
        assert_eq!(import_export(b.path(), &file).unwrap(), json!({ "added": 0, "skipped": 2 }));
        // A bad entry is skipped, a file that isn't an export is refused.
        assert_eq!(import_export(b.path(), &json!({ "envkitSshSessions": 1, "sessions": [{ "host": "" }] })).unwrap(), json!({ "added": 0, "skipped": 1 }));
        assert!(import_export(b.path(), &json!({ "sessions": [] })).is_err());
        assert!(import_export(b.path(), &json!([1, 2])).is_err());
    }

    #[test]
    fn tunnels_survive_edits_and_travel_in_exports() {
        let a = tempfile::tempdir().unwrap();
        let sess = upsert(a.path(), input(json!({ "id": "web", "host": "10.0.0.4" }))).unwrap();
        assert!(!std::fs::read_to_string(file(a.path())).unwrap().contains("tunnels"));
        let t = super::super::tunnels::from_input(&json!({ "kind": "local", "bindPort": 15432, "targetPort": 5432, "name": "db" })).unwrap();
        super::super::tunnels::save(a.path(), &sess.id, t.clone(), false).unwrap();
        // The same local port twice on one server is refused.
        let dup = super::super::tunnels::from_input(&json!({ "kind": "dynamic", "bindPort": 15432 })).unwrap();
        assert!(super::super::tunnels::save(a.path(), &sess.id, dup, false).unwrap_err().contains("15432"));
        // The session editor (which never sends tunnels) keeps them.
        upsert(a.path(), input(json!({ "id": "web", "host": "10.0.0.4", "name": "renamed" }))).unwrap();
        assert_eq!(get(a.path(), "web").unwrap().tunnels, vec![t.clone()]);
        let file_v = export(&load(a.path()), &[]);
        assert_eq!(file_v["sessions"][0]["tunnels"][0]["targetPort"], 5432);
        let text = file_v.to_string();
        assert!(!text.contains("password") && !text.contains("passphrase"), "{text}");
        let b = tempfile::tempdir().unwrap();
        import_export(b.path(), &file_v).unwrap();
        let got = load(b.path()).sessions.remove(0).tunnels;
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].bind_host.as_str(), got[0].bind_port, got[0].target_port), ("127.0.0.1", 15432, Some(5432)));
    }

    #[test]
    fn replacing_from_a_file_keeps_tunnels_it_does_not_mention() {
        let a = tempfile::tempdir().unwrap();
        let sess = upsert(a.path(), input(json!({ "id": "web", "host": "10.0.0.4" }))).unwrap();
        let t = super::super::tunnels::from_input(&json!({ "kind": "local", "bindPort": 15432, "targetPort": 5432 })).unwrap();
        super::super::tunnels::save(a.path(), &sess.id, t.clone(), false).unwrap();
        // An older export (no tunnels field): the tunnels here stay.
        let old = json!({ "envkitSshSessions": 1, "sessions": [{ "name": "web2", "host": "10.0.0.4" }] });
        import_export_with(a.path(), &old, OnConflict::Replace, None).unwrap();
        let got = get(a.path(), "web").unwrap();
        assert_eq!((got.name.as_str(), got.tunnels.clone()), ("web2", vec![t]));
        // A file that lists them: its list wins (here: none), non-loopback put back on 127.0.0.1.
        let empty = json!({ "envkitSshSessions": 1, "sessions": [{ "name": "web", "host": "10.0.0.4", "tunnels": [] }] });
        import_export_with(a.path(), &empty, OnConflict::Replace, None).unwrap();
        assert!(get(a.path(), "web").unwrap().tunnels.is_empty());
        let open = json!({ "envkitSshSessions": 1, "sessions": [{ "name": "web", "host": "10.0.0.4", "tunnels": [{ "kind": "dynamic", "bindHost": "0.0.0.0", "bindPort": 1080 }] }] });
        import_export_with(a.path(), &open, OnConflict::Replace, None).unwrap();
        assert_eq!(get(a.path(), "web").unwrap().tunnels[0].bind_host, "127.0.0.1");
    }

    #[test]
    fn untagged_file_stays_byte_identical() {
        let d = tempfile::tempdir().unwrap();
        upsert(d.path(), input(json!({ "id": "a", "host": "h1", "color": "teal" }))).unwrap();
        let text = std::fs::read_to_string(file(d.path())).unwrap();
        assert!(!text.contains("\"env\"") && !text.contains("\"envs\""), "{text}");
        // A file an older build wrote reads and writes back the same.
        update(d.path(), |_| Ok(())).unwrap();
        assert_eq!(std::fs::read_to_string(file(d.path())).unwrap(), text);
    }

    fn shown(root: &Path, group: Option<&str>) -> Vec<String> {
        let f = load(root);
        let mut l: Vec<&Session> = f.sessions.iter().filter(|s| s.group.as_deref() == group).collect();
        l.sort_by(|a, b| display_cmp(a, b));
        l.into_iter().map(|s| s.name.clone()).collect()
    }

    fn four(root: &Path) {
        for (id, name, group, fav) in [("a", "alpha", "Work", false), ("b", "bravo", "Work", true), ("c", "charlie", "Work", false), ("d", "delta", "Home", false)] {
            upsert(root, input(json!({ "id": id, "name": name, "host": format!("{id}.example"), "group": group, "favorite": fav }))).unwrap();
        }
    }

    #[test]
    fn move_within_a_group() {
        let d = tempfile::tempdir().unwrap();
        four(d.path());
        // Before any drag: favourites first, then by name.
        assert_eq!(shown(d.path(), Some("Work")), ["bravo", "alpha", "charlie"]);
        assert_eq!(move_sessions(d.path(), &["c".into()], Some("Work"), Some("b"), &[]).unwrap(), 1);
        assert_eq!(shown(d.path(), Some("Work")), ["charlie", "bravo", "alpha"]);
        // Down one (Alt+Down on bravo): before the one after its next.
        move_sessions(d.path(), &["b".into()], Some("Work"), None, &[]).unwrap();
        assert_eq!(shown(d.path(), Some("Work")), ["charlie", "alpha", "bravo"]);
        // The other group was not numbered.
        assert_eq!(get(d.path(), "d").unwrap().order, None);
        // A new session goes after the placed ones; editing keeps the place.
        upsert(d.path(), input(json!({ "id": "e", "name": "aardvark", "host": "e.example", "group": "Work", "favorite": true }))).unwrap();
        assert_eq!(shown(d.path(), Some("Work")), ["charlie", "alpha", "bravo", "aardvark"]);
        upsert(d.path(), input(json!({ "id": "c", "name": "charlie2", "host": "c.example", "group": "Work" }))).unwrap();
        assert_eq!(shown(d.path(), Some("Work"))[0], "charlie2");
    }

    #[test]
    fn move_across_groups_and_to_ungrouped() {
        let d = tempfile::tempdir().unwrap();
        four(d.path());
        assert_eq!(move_sessions(d.path(), &["a".into(), "c".into()], Some(" Home "), Some("d"), &[]).unwrap(), 2);
        assert_eq!(shown(d.path(), Some("Home")), ["alpha", "charlie", "delta"]);
        assert_eq!(shown(d.path(), Some("Work")), ["bravo"]);
        move_sessions(d.path(), &["d".into()], None, None, &[]).unwrap();
        assert_eq!(shown(d.path(), None), ["delta"]);
        assert_eq!(get(d.path(), "d").unwrap().group, None);
        // Edited into another group: it goes after the placed ones there.
        upsert(d.path(), input(json!({ "id": "a", "name": "alpha", "host": "a.example", "group": "Work" }))).unwrap();
        assert_eq!(get(d.path(), "a").unwrap().order, None);
        assert_eq!(shown(d.path(), Some("Work")), ["bravo", "alpha"]);
    }

    #[test]
    fn move_with_a_missing_before_or_session() {
        let d = tempfile::tempdir().unwrap();
        four(d.path());
        // beforeId gone, in another group, or one of the moved: the end of the group.
        move_sessions(d.path(), &["b".into()], Some("Work"), Some("gone"), &[]).unwrap();
        assert_eq!(shown(d.path(), Some("Work")), ["alpha", "charlie", "bravo"]);
        move_sessions(d.path(), &["a".into()], Some("Work"), Some("d"), &[]).unwrap();
        assert_eq!(shown(d.path(), Some("Work")), ["charlie", "bravo", "alpha"]);
        move_sessions(d.path(), &["c".into()], Some("Work"), Some("c"), &[]).unwrap();
        assert_eq!(shown(d.path(), Some("Work")), ["bravo", "alpha", "charlie"]);
        // Ids no longer here are left out; none left is refused, and so is a long group name.
        assert_eq!(move_sessions(d.path(), &["zz".into(), "d".into()], Some("Work"), None, &[]).unwrap(), 1);
        assert!(move_sessions(d.path(), &["zz".into()], None, None, &[]).is_err());
        assert!(move_sessions(d.path(), &["a".into()], Some(&"x".repeat(61)), None, &[]).is_err());
    }

    #[test]
    fn move_follows_the_order_the_window_showed() {
        let d = tempfile::tempdir().unwrap();
        four(d.path());
        // The window drew Work as charlie, alpha, bravo (its own name sort); bravo goes before alpha.
        move_sessions(d.path(), &["b".into()], Some("Work"), Some("a"), &["c".into(), "a".into(), "b".into()]).unwrap();
        assert_eq!(shown(d.path(), Some("Work")), ["charlie", "bravo", "alpha"]);
    }

    #[test]
    fn unmoved_file_stays_byte_identical() {
        let d = tempfile::tempdir().unwrap();
        four(d.path());
        let text = std::fs::read_to_string(file(d.path())).unwrap();
        assert!(!text.contains("\"order\""), "{text}");
        update(d.path(), |_| Ok(())).unwrap();
        assert_eq!(std::fs::read_to_string(file(d.path())).unwrap(), text);
        assert!(export(&load(d.path()), &[])["sessions"].as_array().unwrap().iter().all(|s| s.get("order").is_none()));
    }

    #[test]
    fn export_and_import_keep_the_order() {
        let a = tempfile::tempdir().unwrap();
        four(a.path());
        move_sessions(a.path(), &["c".into()], Some("Work"), Some("a"), &[]).unwrap();
        let want = shown(a.path(), Some("Work"));
        let file = export(&load(a.path()), &[]);
        let b = tempfile::tempdir().unwrap();
        // Already-placed sessions here keep their places; the file's come after them.
        upsert(b.path(), input(json!({ "id": "z", "name": "zulu", "host": "z.example", "group": "Work" }))).unwrap();
        move_sessions(b.path(), &["z".into()], Some("Work"), None, &[]).unwrap();
        import_export(b.path(), &file).unwrap();
        let mut got = shown(b.path(), Some("Work"));
        assert_eq!(got.remove(0), "zulu");
        assert_eq!(got, want);
    }

    #[test]
    fn env_tags_built_in_and_custom() {
        let d = tempfile::tempdir().unwrap();
        let s = upsert(d.path(), input(json!({ "id": "a", "host": "h1", "env": "production" }))).unwrap();
        assert_eq!(s.env.as_deref(), Some("production"));
        // An unknown tag isn't kept.
        assert_eq!(upsert(d.path(), input(json!({ "id": "b", "host": "h2", "env": "nope" }))).unwrap().env, None);
        // Custom tags: checked, unique names, built-ins can't be changed or deleted.
        assert!(env_from_input(&json!({ "name": "" , "color": "#ff0000" })).is_err());
        assert!(env_from_input(&json!({ "name": "x", "color": "red;}" })).is_err());
        assert!(env_from_input(&json!({ "id": "production", "name": "Prod", "color": "red" })).is_err());
        let qa = save_env(d.path(), env_from_input(&json!({ "name": "QA", "color": "#ff8800", "warn": true })).unwrap()).unwrap();
        assert!(qa.id.starts_with('e') && qa.warn);
        assert!(save_env(d.path(), env_from_input(&json!({ "name": "qa", "color": "red" })).unwrap()).is_err());
        let renamed = save_env(d.path(), env_from_input(&json!({ "id": qa.id, "name": "QA 2", "color": "red" })).unwrap()).unwrap();
        assert_eq!(load(d.path()).envs, vec![renamed]);
        upsert(d.path(), input(json!({ "id": "b", "host": "h2", "env": qa.id }))).unwrap();
        assert_eq!(get(d.path(), "b").unwrap().env.as_deref(), Some(qa.id.as_str()));
        // Flags set on connect keep the tag.
        set_flags(d.path(), "b", |x| x.last_connected = Some(1)).unwrap();
        assert_eq!(get(d.path(), "b").unwrap().env.as_deref(), Some(qa.id.as_str()));
        assert!(delete_env(d.path(), "production").is_err());
        assert!(delete_env(d.path(), &qa.id).unwrap());
        assert_eq!(get(d.path(), "b").unwrap().env, None);
        assert_eq!(get(d.path(), "a").unwrap().env.as_deref(), Some("production"));
        assert!(load(d.path()).envs.is_empty());
    }

    #[test]
    fn export_and_import_carry_env_tags() {
        let a = tempfile::tempdir().unwrap();
        let qa = save_env(a.path(), env_from_input(&json!({ "name": "QA", "color": "#ff8800" })).unwrap()).unwrap();
        upsert(a.path(), input(json!({ "host": "h1", "env": "production" }))).unwrap();
        upsert(a.path(), input(json!({ "host": "h2", "env": qa.id }))).unwrap();
        let file = export(&load(a.path()), &[]);
        assert_eq!(file["envs"][0]["name"], "QA");
        // The receiving side already has a "qa" tag: the import uses it.
        let b = tempfile::tempdir().unwrap();
        let mine = save_env(b.path(), env_from_input(&json!({ "name": "qa", "color": "red" })).unwrap()).unwrap();
        assert_eq!(import_export(b.path(), &file).unwrap(), json!({ "added": 2, "skipped": 0 }));
        let f = load(b.path());
        assert_eq!(f.envs.len(), 1);
        assert_eq!(f.sessions.iter().find(|s| s.host == "h1").unwrap().env.as_deref(), Some("production"));
        assert_eq!(f.sessions.iter().find(|s| s.host == "h2").unwrap().env.as_deref(), Some(mine.id.as_str()));
        // A fresh side gets the custom tag.
        let c = tempfile::tempdir().unwrap();
        import_export(c.path(), &file).unwrap();
        let f = load(c.path());
        assert_eq!(f.envs, vec![qa.clone()]);
        assert_eq!(f.sessions.iter().find(|s| s.host == "h2").unwrap().env.as_deref(), Some(qa.id.as_str()));
        // An export without tags has no envs key.
        let d = tempfile::tempdir().unwrap();
        upsert(d.path(), input(json!({ "host": "h1" }))).unwrap();
        assert!(export(&load(d.path()), &[]).get("envs").is_none());
    }

    fn snip(root: &Path, name: &str, body: &str, scope: Value) -> Snippet {
        snippets::upsert(root, snippets::from_input(&json!({ "name": name, "body": body, "scope": scope, "description": "d", "run": true })).unwrap()).unwrap()
    }

    #[test]
    fn export_and_import_carry_snippets() {
        let a = tempfile::tempdir().unwrap();
        let prod = upsert(a.path(), input(json!({ "host": "10.0.0.1", "user": "deploy", "port": 2222, "group": "Work" }))).unwrap();
        let pi = upsert(a.path(), input(json!({ "host": "pi.local" }))).unwrap();
        let gone = upsert(a.path(), input(json!({ "host": "gone.example" }))).unwrap();
        snip(a.path(), "Disk", "df -h", json!({ "kind": "global" }));
        snip(a.path(), "Logs", "tail -f {{file:app.log}}", json!({ "kind": "group", "group": "Work" }));
        snip(a.path(), "Deploy", "./deploy.sh
exit", json!({ "kind": "session", "sessionId": prod.id }));
        snip(a.path(), "Pi temp", "vcgencmd measure_temp", json!({ "kind": "session", "sessionId": pi.id }));
        snip(a.path(), "Gone", "uptime", json!({ "kind": "session", "sessionId": gone.id }));
        remove(a.path(), &gone.id).unwrap();
        let file = export(&load(a.path()), &snippets::load(a.path()).unwrap().snippets);
        assert_eq!(file["envkitSshSessions"], 1);
        let sn = file["snippets"].as_array().unwrap();
        assert_eq!(sn.len(), 5);
        assert_eq!(sn[1]["scope"], json!({ "kind": "group", "group": "Work" }));
        assert_eq!(sn[2]["scope"], json!({ "kind": "session", "target": { "host": "10.0.0.1", "port": 2222, "user": "deploy" } }));
        // A session that is no longer there: exported for every tab. No ids leave the machine.
        assert_eq!(sn[4]["scope"], json!({ "kind": "global" }));
        assert!(sn.iter().all(|v| v.get("id").is_none() && v.get("updated").is_none()));
        assert_eq!((sn[0]["description"].as_str(), sn[0]["run"].as_bool()), (Some("d"), Some(true)));

        // The other side already has pi.local (deduped session) and the "Disk" snippet.
        let b = tempfile::tempdir().unwrap();
        let my_pi = upsert(b.path(), input(json!({ "host": "pi.local" }))).unwrap();
        snip(b.path(), "Disk", "df -h", json!({ "kind": "global" }));
        let r = import_export(b.path(), &file).unwrap();
        assert_eq!(r, json!({ "added": 1, "skipped": 1, "snippetsAdded": 4, "snippetsSkipped": 1 }));
        let sessions = load(b.path()).sessions;
        let new_prod = sessions.iter().find(|s| s.host == "10.0.0.1").unwrap();
        let got = snippets::load(b.path()).unwrap().snippets;
        let scope = |name: &str| got.iter().find(|s| s.name == name).unwrap().scope.clone();
        assert_eq!(got.len(), 5);
        assert_eq!(scope("Logs"), Scope::Group { group: "Work".into() });
        assert_eq!(scope("Deploy"), Scope::Session { session_id: new_prod.id.clone() });
        assert_eq!(scope("Pi temp"), Scope::Session { session_id: my_pi.id.clone() });
        assert_eq!(scope("Gone"), Scope::Global);
        let deploy = got.iter().find(|s| s.name == "Deploy").unwrap();
        assert!(deploy.run && deploy.body == "./deploy.sh
exit" && deploy.description.as_deref() == Some("d"));
        // Again: everything is already there.
        assert_eq!(import_export(b.path(), &file).unwrap(), json!({ "added": 0, "skipped": 2, "snippetsAdded": 0, "snippetsSkipped": 5 }));
    }

    #[test]
    fn imported_session_snippet_without_a_matching_session_is_global() {
        let b = tempfile::tempdir().unwrap();
        let file = json!({ "envkitSshSessions": 1, "sessions": [], "snippets": [
            { "name": "a", "body": "ls", "scope": { "kind": "session", "target": { "host": "nowhere", "port": 22, "user": "root" } } },
            // An id from another machine, no target: not one of ours.
            { "name": "b", "body": "ls", "scope": { "kind": "session", "sessionId": "s1234" } },
            // Same name, other body: a different snippet.
            { "name": "a", "body": "ls -la" },
            { "name": "", "body": "ls" },
            "junk"
        ] });
        assert_eq!(import_export(b.path(), &file).unwrap(), json!({ "added": 0, "skipped": 0, "snippetsAdded": 3, "snippetsSkipped": 2 }));
        assert!(snippets::load(b.path()).unwrap().snippets.iter().all(|s| s.scope == Scope::Global));
    }

    #[test]
    fn exports_without_snippets_import_as_before() {
        // A file an older build wrote (no snippets key): no snippet counts, no snippets file.
        let b = tempfile::tempdir().unwrap();
        let file = json!({ "envkitSshSessions": 1, "sessions": [{ "host": "h1" }] });
        assert_eq!(import_export(b.path(), &file).unwrap(), json!({ "added": 1, "skipped": 0 }));
        assert!(!snippets::file(b.path()).exists());
        // And an export with no snippets has no snippets key, so an older build reads it as before.
        assert!(export(&load(b.path()), &[]).get("snippets").is_none());
        // A snippets file here that can't be read refuses the import before anything changes.
        std::fs::write(snippets::file(b.path()), "{ not json").unwrap();
        let with = json!({ "envkitSshSessions": 1, "sessions": [{ "host": "h2" }], "snippets": [{ "name": "a", "body": "ls" }] });
        assert!(import_export(b.path(), &with).is_err());
        assert!(load(b.path()).sessions.iter().all(|s| s.host != "h2"));
        assert_eq!(std::fs::read_to_string(snippets::file(b.path())).unwrap(), "{ not json");
    }

    #[test]
    fn jump_chains_resolve_outermost_first() {
        let d = tempfile::tempdir().unwrap();
        upsert(d.path(), input(json!({ "id": "a", "name": "bastion", "host": "bastion.example" }))).unwrap();
        upsert(d.path(), input(json!({ "id": "b", "name": "inner", "host": "10.0.0.2", "jumpId": "a" }))).unwrap();
        upsert(d.path(), input(json!({ "id": "c", "name": "db", "host": "10.0.0.3", "jumpId": "b" }))).unwrap();
        let f = load(d.path());
        let names = |v: Vec<Session>| v.into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names(resolve_chain(&f, "c").unwrap()), ["bastion", "inner", "db"]);
        assert_eq!(names(resolve_chain(&f, "a").unwrap()), ["bastion"]);
        assert_eq!(names(resolve_jumps(&f, "b", Some("c")).unwrap()), ["bastion", "inner"]);
        // The file only says jumpId where there is one.
        let text = std::fs::read_to_string(file(d.path())).unwrap();
        assert_eq!(text.matches("\"jumpId\"").count(), 2, "{text}");
    }

    #[test]
    fn jump_hosts_refuse_self_loops_missing_and_depth() {
        let d = tempfile::tempdir().unwrap();
        upsert(d.path(), input(json!({ "id": "a", "host": "h1" }))).unwrap();
        upsert(d.path(), input(json!({ "id": "b", "host": "h2", "jumpId": "a" }))).unwrap();
        // Itself, a loop (a through b through a), a session that isn't there.
        assert!(upsert(d.path(), input(json!({ "id": "a", "host": "h1", "jumpId": "a" }))).unwrap_err().contains("its own"));
        assert!(upsert(d.path(), input(json!({ "id": "a", "host": "h1", "jumpId": "b" }))).unwrap_err().contains("loop"));
        assert!(upsert(d.path(), input(json!({ "id": "x", "host": "h9", "jumpId": "nope" }))).unwrap_err().contains("no longer exists"));
        assert!(get(d.path(), "a").unwrap().jump_id.is_none());
        // Four jump hosts are fine, a fifth is not.
        for (id, j) in [("c", "b"), ("d", "c"), ("e", "d")] {
            upsert(d.path(), input(json!({ "id": id, "host": format!("{id}.example"), "jumpId": j }))).unwrap();
        }
        assert_eq!(resolve_chain(&load(d.path()), "e").unwrap().len(), 5);
        assert!(upsert(d.path(), input(json!({ "id": "f", "host": "f.example", "jumpId": "e" }))).unwrap_err().contains("At most 4"));
        // Deleting a jump host is allowed; the chain then says which one is missing.
        assert!(remove(d.path(), "a").unwrap());
        let f = load(d.path());
        assert_eq!(resolve_chain(&f, "b").unwrap_err(), ChainError::Missing("a".into()));
        assert_eq!(resolve_chain(&f, "b").unwrap_err().code(), "jumpMissing");
        // A loop written by hand in the file is caught when followed.
        update(d.path(), |f| {
            f.sessions.iter_mut().find(|s| s.id == "b").unwrap().jump_id = Some("e".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(resolve_chain(&load(d.path()), "e").unwrap_err(), ChainError::Cycle);
    }

    #[test]
    fn export_and_import_carry_jump_hosts() {
        let a = tempfile::tempdir().unwrap();
        upsert(a.path(), input(json!({ "id": "a", "name": "bastion", "host": "bastion.example", "user": "me" }))).unwrap();
        upsert(a.path(), input(json!({ "id": "b", "name": "db", "host": "10.0.0.3", "jumpId": "a" }))).unwrap();
        upsert(a.path(), input(json!({ "id": "c", "name": "web", "host": "10.0.0.4", "jumpId": "a" }))).unwrap();
        let file = export(&load(a.path()), &[]);
        assert_eq!(file["envkitSshSessions"], 2);
        assert_eq!(file["sessions"][1]["jump"], file["sessions"][0]["ref"]);
        assert!(!file.to_string().contains("jumpId"), "{file}");
        // The other side has the bastion already (deduped: the jumps point at it) and web.
        let b = tempfile::tempdir().unwrap();
        let mine = upsert(b.path(), input(json!({ "host": "bastion.example", "user": "me" }))).unwrap();
        upsert(b.path(), input(json!({ "host": "10.0.0.4" }))).unwrap();
        let r = import_export(b.path(), &file).unwrap();
        assert_eq!(r, json!({ "added": 1, "skipped": 2, "jumpsLinked": 1, "jumpsDropped": 0 }));
        let f = load(b.path());
        let db = f.sessions.iter().find(|s| s.host == "10.0.0.3").unwrap();
        assert_eq!(db.jump_id.as_deref(), Some(mine.id.as_str()));
        // The web session already here isn't re-linked.
        assert!(f.sessions.iter().find(|s| s.host == "10.0.0.4").unwrap().jump_id.is_none());
        // A jump to a ref the file doesn't have (or a bad entry) is dropped and counted.
        let c = tempfile::tempdir().unwrap();
        let odd = json!({ "envkitSshSessions": 2, "sessions": [
            { "ref": "r1", "host": "" },
            { "ref": "r2", "host": "h2", "jump": "r1" },
            { "ref": "r3", "host": "h3", "jump": "r9" },
            { "ref": "r4", "host": "h4", "jump": "r4" },
            { "ref": "r5", "host": "h5", "jumpId": "s1234" },
        ] });
        assert_eq!(import_export(c.path(), &odd).unwrap(), json!({ "added": 4, "skipped": 1, "jumpsLinked": 0, "jumpsDropped": 3 }));
        assert!(load(c.path()).sessions.iter().all(|s| s.jump_id.is_none()));
        // A file without jump hosts stays format 1, without refs.
        let d = tempfile::tempdir().unwrap();
        upsert(d.path(), input(json!({ "host": "h1" }))).unwrap();
        let plain = export(&load(d.path()), &[]);
        assert_eq!(plain["envkitSshSessions"], 1);
        assert!(plain["sessions"][0].get("ref").is_none());
    }

    #[test]
    fn proxy_lines_parse() {
        let table: [(&str, Option<&str>); 9] = [
            ("ssh -W %h:%p bastion", Some("bastion")),
            ("ssh -q -W %h:%p me@bastion -p 2200", Some("me@bastion:2200")),
            ("/usr/bin/ssh -l me -W %h:%p bastion", Some("me@bastion")),
            (r"C:\Windows\System32\OpenSSH\ssh.exe -W %h:%p bastion", Some("bastion")),
            ("ssh bastion -W %h:%p", Some("bastion")),
            ("ssh -W %h:%p -o StrictHostKeyChecking=no bastion", None),
            ("ssh bastion nc %h %p", None),
            ("nc -X 5 -x proxy:1080 %h %p", None),
            ("ssh -W %h:22 bastion", None),
        ];
        for (cmd, want) in table {
            assert_eq!(proxy_command_jump(cmd).as_deref(), want, "{cmd}");
        }
        assert_eq!(parse_jump_spec("me@bastion:2200"), Some((Some("me".into()), "bastion".into(), Some(2200))));
        assert_eq!(parse_jump_spec("ssh://bastion"), Some((None, "bastion".into(), None)));
        assert_eq!(parse_jump_spec("[fd00::1]:22"), Some((None, "fd00::1".into(), Some(22))));
        assert_eq!(parse_jump_spec("bastion:x"), None);
        assert_eq!(parse_jump_spec(""), None);

        let home = Path::new("/home/me");
        let text = "Host db\n  HostName 10.0.0.3\n  ProxyJump bastion\n  ProxyCommand ssh -W %h:%p other\n\nHost web\n  ProxyCommand ssh -W %h:%p deploy@gw -p 2200\n\nHost odd\n  ProxyCommand nc -x socks:1080 %h %p\n  ProxyJump bastion\n\nHost lan\n  ProxyJump none\n";
        let hosts = parse_ssh_config(text, home);
        let pj = |a: &str| hosts.iter().find(|h| h.alias == a).unwrap().clone();
        // The first of ProxyJump / ProxyCommand wins, as in OpenSSH.
        assert_eq!(pj("db").proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(pj("web").proxy_jump.as_deref(), Some("deploy@gw:2200"));
        assert!(pj("odd").proxy_unsupported && pj("odd").proxy_jump.is_none());
        assert_eq!(pj("lan").proxy_jump.as_deref(), Some("none"));
    }

    #[test]
    fn ssh_config_jump_hosts_link_in_two_passes() {
        let home = Path::new("/home/me");
        // db names bastion before bastion's block; web goes through a host not in the file; deep
        // goes through two; odd's ProxyCommand isn't one EnvKit runs.
        let text = "Host db\n  HostName 10.0.0.3\n  User app\n  ProxyJump bastion\n\nHost bastion\n  HostName bastion.example\n  User me\n  IdentityFile ~/.ssh/bastion\n\nHost web\n  HostName 10.0.0.4\n  ProxyJump ops@gw.example:2200\n\nHost deep\n  HostName 10.9.9.9\n  ProxyJump bastion,ops@gw.example:2200\n\nHost odd\n  HostName 10.0.0.5\n  ProxyCommand nc -x socks:1080 %h %p\n\nHost bad\n  HostName 10.0.0.6\n  ProxyJump bastion:notaport\n";
        let hosts = parse_ssh_config(text, home);
        let d = tempfile::tempdir().unwrap();
        let r = import_ssh_config(d.path(), &hosts).unwrap();
        // 6 hosts + the new gw.example session; db, web, deep linked; odd and bad not.
        assert_eq!(r, json!({ "added": 7, "skipped": 0, "jumpsLinked": 3, "unsupportedProxy": 2 }));
        let f = load(d.path());
        let by = |host: &str| f.sessions.iter().find(|s| s.host == host).unwrap().clone();
        let (bastion, gw) = (by("bastion.example"), by("gw.example"));
        assert_eq!(by("10.0.0.3").jump_id.as_deref(), Some(bastion.id.as_str()));
        assert_eq!((gw.user.as_str(), gw.port, gw.auth, gw.group.as_deref()), ("ops", 2200, AuthKind::Agent, Some("~/.ssh/config")));
        assert_eq!(by("10.0.0.4").jump_id.as_deref(), Some(gw.id.as_str()));
        // deep: through gw, which goes through bastion (gw was new and had none).
        let chain: Vec<String> = resolve_chain(&f, &by("10.9.9.9").id).unwrap().into_iter().map(|s| s.host).collect();
        assert_eq!(chain, ["bastion.example", "gw.example", "10.9.9.9"]);
        assert!(by("10.0.0.5").jump_id.is_none() && by("10.0.0.6").jump_id.is_none());
        assert_eq!(bastion.auth, AuthKind::KeyFile);

        // Re-import: nothing new, nothing re-linked (a link the user removed stays removed).
        set_flags(d.path(), &by("10.0.0.4").id, |x| x.jump_id = None).unwrap();
        let r = import_ssh_config(d.path(), &hosts).unwrap();
        assert_eq!(r, json!({ "added": 0, "skipped": 6 }));
        assert!(get(d.path(), &by("10.0.0.4").id).unwrap().jump_id.is_none());

        // A jump host already saved (same host, port, user) is the one linked.
        let e = tempfile::tempdir().unwrap();
        let mine = upsert(e.path(), input(json!({ "host": "gw.example", "user": "ops", "port": 2200, "name": "Gateway" }))).unwrap();
        let r = import_ssh_config(e.path(), &parse_ssh_config("Host web\n  HostName 10.0.0.4\n  ProxyJump ops@gw.example:2200\n", home)).unwrap();
        assert_eq!(r, json!({ "added": 1, "skipped": 0, "jumpsLinked": 1 }));
        assert_eq!(load(e.path()).sessions.iter().find(|s| s.host == "10.0.0.4").unwrap().jump_id.as_deref(), Some(mine.id.as_str()));
    }

    #[test]
    fn a_jump_host_outside_the_config_uses_the_local_user() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert_eq!(local_user_from(env(&[("USER", "jane")])), "jane");
        assert_eq!(local_user_from(env(&[("USERNAME", "Jane")])), "Jane");
        // A name EnvKit can't pass to ssh (a space) or none at all: root.
        assert_eq!(local_user_from(env(&[("USERNAME", "Jane Doe")])), "root");
        assert_eq!(local_user_from(env(&[])), "root");

        let d = tempfile::tempdir().unwrap();
        let r = import_ssh_config(d.path(), &parse_ssh_config("Host web
  HostName 10.0.0.4
  ProxyJump gw.example
", Path::new("/home/me"))).unwrap();
        assert_eq!(r, json!({ "added": 2, "skipped": 0, "jumpsLinked": 1 }));
        let gw = load(d.path()).sessions.into_iter().find(|s| s.host == "gw.example").unwrap();
        assert_eq!(gw.user, local_user());
    }

    const PEM: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----\n";

    /// A decrypted export with secrets: prod (password), pi (key file + passphrase).
    fn secret_file() -> Value {
        json!({ "envkitSshSessions": 1, "sessions": [
            { "name": "prod", "host": "10.1.1.1", "user": "deploy", "auth": "password", "password": "pw-prod", "aiAllowed": true },
            { "name": "pi", "host": "pi.local", "auth": "keyFile", "keyPath": "C:/other/id_pi", "passphrase": "pp-pi", "keyFile": { "name": "../../id_pi", "pem": PEM } },
        ] })
    }

    type Saved = Vec<(String, super::super::secrets::Kind, String)>;

    fn import_saving(root: &Path, file: &Value, mode: OnConflict, fail: bool) -> (Value, Saved) {
        let mut saved: Saved = Vec::new();
        let mut save = |id: &str, k: super::super::secrets::Kind, v: &str| {
            if fail {
                return Err("locked".to_string());
            }
            saved.push((id.to_string(), k, v.to_string()));
            Ok(())
        };
        let r = import_export_with(root, file, mode, Some(&mut save)).unwrap();
        (r, saved)
    }

    #[test]
    fn decrypted_export_keeps_secrets_and_keys() {
        use super::super::secrets::Kind;
        let d = tempfile::tempdir().unwrap();
        let (r, saved) = import_saving(d.path(), &secret_file(), OnConflict::Skip, false);
        assert_eq!(r, json!({ "added": 2, "skipped": 0, "secretsSaved": 2, "secretsNotSaved": 0 }));
        let f = load(d.path());
        let by = |h: &str| f.sessions.iter().find(|s| s.host == h).unwrap().clone();
        let (prod, pi) = (by("10.1.1.1"), by("pi.local"));
        assert!(prod.has_password && !prod.ai_allowed, "a file never lets AI tools in");
        assert!(pi.has_passphrase && !pi.has_password);
        assert_eq!(saved, vec![(prod.id.clone(), Kind::Password, "pw-prod".into()), (pi.id.clone(), Kind::Passphrase, "pp-pi".into())]);
        // The key went under <data>/ssh/keys with a clean name, 0600 (unix), and the session uses it.
        let key = PathBuf::from(pi.key_path.unwrap());
        assert_eq!(key, super::super::dir(d.path()).join("keys").join("id_pi"));
        assert_eq!(std::fs::read_to_string(&key).unwrap(), PEM);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&key).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Nothing secret is in sessions.json.
        let text = std::fs::read_to_string(file(d.path())).unwrap();
        assert!(!text.contains("pw-prod") && !text.contains("pp-pi") && !text.contains("PRIVATE KEY"));

        // A plain import never reads secrets, even when a file carries them.
        let e = tempfile::tempdir().unwrap();
        assert_eq!(import_export(e.path(), &secret_file()).unwrap(), json!({ "added": 2, "skipped": 0 }));
        let f = load(e.path());
        assert!(f.sessions.iter().all(|s| !s.has_password && !s.has_passphrase));
        assert_eq!(f.sessions[1].key_path.as_deref(), Some("C:/other/id_pi"));
        assert!(!super::super::dir(e.path()).join("keys").exists());
    }

    #[test]
    fn secrets_the_store_refuses_are_counted() {
        let d = tempfile::tempdir().unwrap();
        let mut file = secret_file();
        // A key file that isn't a private key isn't written.
        file["sessions"][1]["keyFile"]["pem"] = json!("just text");
        let (r, _) = import_saving(d.path(), &file, OnConflict::Skip, true);
        assert_eq!(r, json!({ "added": 2, "skipped": 0, "secretsSaved": 0, "secretsNotSaved": 3 }));
        let f = load(d.path());
        assert!(f.sessions.iter().all(|s| !s.has_password && !s.has_passphrase));
        assert_eq!(f.sessions[1].key_path.as_deref(), Some("C:/other/id_pi"));
    }

    #[test]
    fn conflicts_skip_replace_or_copy() {
        use super::super::secrets::Kind;
        let fresh = || {
            let d = tempfile::tempdir().unwrap();
            let mine = upsert(d.path(), input(json!({ "host": "10.1.1.1", "user": "deploy", "name": "mine", "group": "Old", "aiAllowed": true }))).unwrap();
            let snip = snippets::upsert(d.path(), snippets::from_input(&json!({ "name": "x", "body": "ls", "scope": { "kind": "session", "sessionId": mine.id } })).unwrap()).unwrap();
            (d, mine, snip)
        };
        let mut file = secret_file();
        file["sessions"][0]["group"] = json!("New");
        assert_eq!(import_conflicts(fresh().0.path(), &file), 1);

        // skip: the one here stays as it was, its secret untouched.
        let (d, mine, _) = fresh();
        let (r, saved) = import_saving(d.path(), &file, OnConflict::Skip, false);
        assert_eq!(r, json!({ "added": 1, "skipped": 1, "secretsSaved": 1, "secretsNotSaved": 0 }));
        assert_eq!(get(d.path(), &mine.id).unwrap(), mine);
        assert!(saved.iter().all(|(id, _, _)| *id != mine.id));

        // replace: the file's settings and password on the same id (snippets, AI permission stay).
        let (d, mine, snip) = fresh();
        let (r, saved) = import_saving(d.path(), &file, OnConflict::Replace, false);
        assert_eq!(r, json!({ "added": 1, "replaced": 1, "skipped": 0, "secretsSaved": 2, "secretsNotSaved": 0 }));
        let now = get(d.path(), &mine.id).unwrap();
        assert_eq!((now.name.as_str(), now.group.as_deref(), now.auth, now.ai_allowed, now.has_password), ("prod", Some("New"), AuthKind::Password, true, true));
        assert!(saved.contains(&(mine.id.clone(), Kind::Password, "pw-prod".into())));
        assert_eq!(load(d.path()).sessions.len(), 2);
        assert!(snippets::load(d.path()).unwrap().snippets.contains(&snip));

        // copy: another session next to it.
        let (d, mine, _) = fresh();
        let (r, _) = import_saving(d.path(), &file, OnConflict::Copy, false);
        assert_eq!(r, json!({ "added": 2, "skipped": 0, "secretsSaved": 2, "secretsNotSaved": 0 }));
        let f = load(d.path());
        assert_eq!(f.sessions.iter().filter(|s| s.host == "10.1.1.1").count(), 2);
        assert_eq!(get(d.path(), &mine.id).unwrap(), mine);
    }

    #[test]
    fn replace_relinks_jumps_from_the_file() {
        let d = tempfile::tempdir().unwrap();
        let db = upsert(d.path(), input(json!({ "host": "10.0.0.3", "name": "db" }))).unwrap();
        let file = json!({ "envkitSshSessions": 2, "sessions": [
            { "ref": "r1", "host": "bastion.example", "name": "bastion" },
            { "ref": "r2", "jump": "r1", "host": "10.0.0.3", "name": "db" },
        ] });
        let r = import_export_with(d.path(), &file, OnConflict::Replace, None).unwrap();
        assert_eq!(r, json!({ "added": 1, "replaced": 1, "skipped": 0, "jumpsLinked": 1, "jumpsDropped": 0 }));
        let f = load(d.path());
        let chain: Vec<String> = resolve_chain(&f, &db.id).unwrap().into_iter().map(|s| s.host).collect();
        assert_eq!(chain, ["bastion.example", "10.0.0.3"]);
    }

    #[test]
    fn export_with_adds_per_session_fields() {
        let d = tempfile::tempdir().unwrap();
        upsert(d.path(), input(json!({ "host": "a" }))).unwrap();
        let v = export_with(&load(d.path()), &[], &mut |s, v| v["password"] = json!(format!("pw-{}", s.host)));
        assert_eq!(v["sessions"][0]["password"], "pw-a");
        assert!(export(&load(d.path()), &[])["sessions"][0].get("password").is_none());
        assert_eq!(key_file_name("../../.ssh/id_ed25519"), "id_ed25519");
        assert_eq!(key_file_name("C:\\keys\\my key!.pem"), "mykey.pem");
        assert_eq!(key_file_name(".."), "imported_key");
    }

    #[test]
    fn unreadable_sessions_file_is_kept_aside() {
        let d = tempfile::tempdir().unwrap();
        let file = file(d.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{\"half\": [\"caf\xe9").unwrap();
        set_prefs(d.path(), &json!({ "serverStats": false })).unwrap();
        assert_eq!(crate::base::atomic::test_files::set_aside(&file).as_deref(), Some(b"{\"half\": [\"caf\xe9".as_slice()), "what was in it is kept");
    }
}
