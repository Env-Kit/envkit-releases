//! The Debug window and the Dumps page (Electron's engine/debug/*): a localhost ingest server
//! that PHP POSTs captured signals to, the in-memory hub that keeps them per site and git branch
//! (with N+1 / slow-query flags), and the Dumps capture itself — `envkit-dumps.php`, loaded by
//! php.ini's one `auto_prepend_file` (shared with live reload through `php_prepend`), gated per
//! site by FastCGI params on the web and by `dumps-sites.json` on the console.
//!
//! The `debug_tail` / `dumps_tail` tools read the hub; the ingest server is always on, like
//! Electron's (`startDebugServer` at launch), and its `{port, token, url}` is persisted in
//! `<data>/debug/debug.json`, which the prepend's console half reads too.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::settings::config::{Config, Site};
use crate::base::paths::DataDir;

/// The prepend Electron ships as `resources/php/dumps/envkit-dumps.php`, byte for byte.
pub const DUMPS_PHP: &str = include_str!("dumps_prepend.php");
pub const DUMPS_PREPEND_FILE: &str = "envkit-dumps.php";
pub const PREFERRED_PORT: u16 = 47650;
const MAX_PER_KEY: usize = 500;
const MAX_KEYS: usize = 12;
const MAX_BODY: usize = 16 * 1024 * 1024;
/// Identical statements in one request that trip the N+1 heuristic.
pub const N_PLUS_ONE_THRESHOLD: usize = 4;
const MAX_REQUESTS: usize = 200;

pub fn dir(data: &DataDir) -> PathBuf {
    data.root().join("debug")
}
pub fn state_dir(data: &DataDir) -> PathBuf {
    dir(data).join("state")
}
pub fn config_path(data: &DataDir) -> PathBuf {
    dir(data).join("debug.json")
}
pub fn dumps_prepend_path(data: &DataDir) -> PathBuf {
    dir(data).join(DUMPS_PREPEND_FILE)
}
pub fn cli_sites_path(data: &DataDir) -> PathBuf {
    dir(data).join("dumps-sites.json")
}

fn slashes(p: &Path) -> String {
    p.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/")
}

// ---- the Dumps switch ----

pub fn php_site(s: &Site) -> bool {
    let f = s.framework();
    f != "proxy" && !crate::sites::framework::NODE_FRAMEWORKS.contains(&f.as_str())
}

/// `general.dumps` (every PHP site) or the site's own flag (dumpsEnabledFor).
pub fn dumps_enabled_for(site: &Site, cfg: &Config) -> bool {
    cfg.general.get("dumps") == Some(&Value::Bool(true)) || site.dumps
}

pub fn any_dumps_enabled(cfg: &Config) -> bool {
    cfg.general.get("dumps") == Some(&Value::Bool(true)) || cfg.sites.iter().any(|s| s.dumps)
}

/// Electron's dumpsEnableRefusal (same wording as live reload's).
pub fn enable_refusal(site: &Site, php_ini: Option<&Path>) -> Option<String> {
    if site.custom_config {
        return Some("Turn off Custom config first — the vhost is user-owned".into());
    }
    ini_refusal(php_ini?)
}

/// The php.ini half of dumpsEnableRefusal: a user's own auto_prepend_file is never overwritten.
pub fn ini_refusal(ini: &Path) -> Option<String> {
    let current = crate::base::atomic::read_to_edit(ini).ok().and_then(|t| crate::services::php_ini::get(&t, "auto_prepend_file")).unwrap_or_default();
    (!current.is_empty() && !crate::services::php_prepend::owned(&current))
        .then(|| format!("This PHP's php.ini already sets auto_prepend_file ({}); EnvKit will not overwrite it. Remove it to use Dumps.", ini.display()))
}

/// The Dumps page's site rows (dumpsStatusSites): PHP sites, each with its switch; a
/// custom_config site is flagged (it can't capture, but can still be switched off).
pub fn status_sites(cfg: &Config) -> Vec<Value> {
    cfg.sites
        .iter()
        .filter(|s| php_site(s))
        .map(|s| {
            let mut row = json!({ "name": s.name, "enabled": dumps_enabled_for(s, cfg) });
            if s.custom_config {
                row["unavailable"] = json!("custom_config");
            }
            row
        })
        .collect()
}

/// The CLI half of the gate (dumpsCliSites): PHP sites with dumps on, custom_config left out,
/// each with its root and that root's real path when a symlink makes them differ.
pub fn cli_sites(cfg: &Config) -> Vec<Value> {
    cfg.sites
        .iter()
        .filter(|s| php_site(s) && !s.custom_config && dumps_enabled_for(s, cfg))
        .map(|s| {
            let root = slashes(&s.root);
            let mut paths = vec![root.clone()];
            if let Ok(real) = std::fs::canonicalize(&s.root) {
                let real = slashes(&real);
                if real != root {
                    paths.push(real);
                }
            }
            json!({ "name": s.name, "root": root, "paths": paths })
        })
        .collect()
}

fn write_if_changed(p: &Path, body: &str) -> Result<(), String> {
    if std::fs::read_to_string(p).is_ok_and(|t| t == body) {
        return Ok(());
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    crate::base::atomic::write_atomic(p, body.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
}

/// On every apply: the prepend while dumps are on anywhere (and kept current once it exists —
/// a php.ini may still name it), and `dumps-sites.json`, removed when nothing captures.
/// Returns the prepend's path when php.ini should load it.
pub fn write_files(data: &DataDir, cfg: &Config) -> Result<Option<PathBuf>, String> {
    let prepend = dumps_prepend_path(data);
    let on = any_dumps_enabled(cfg);
    if on || prepend.exists() {
        write_if_changed(&prepend, DUMPS_PHP)?;
    }
    let sites = cli_sites(cfg);
    let list = cli_sites_path(data);
    if sites.is_empty() {
        let _ = std::fs::remove_file(&list);
    } else {
        let body = format!("{}\n", serde_json::to_string_pretty(&json!({ "sites": sites })).map_err(|e| e.to_string())?);
        write_if_changed(&list, &body)?;
    }
    Ok(on.then_some(prepend))
}

/// The persisted ingest address (debugIngest), or None before the server first ran.
pub fn ingest(data: &DataDir) -> Option<(String, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(config_path(data)).ok()?).ok()?;
    let port = v["port"].as_u64().filter(|p| *p > 0)?;
    let token = v["token"].as_str().filter(|t| !t.is_empty())?;
    Some((format!("http://127.0.0.1:{port}/ingest"), token.to_string()))
}

/// The FastCGI env of a PHP site: debugEnvVars (the ingest address and the state folder, the
/// same for every PHP site once the ingest server ran: the Debug window's collector reads them
/// whether or not Dumps is on), then dumpsEnvVars (the per-site gate, only while it captures
/// dumps). Values are raw. `share`: this is a share block, which says so to EnvKit's own prepends.
pub fn env_vars(data: &DataDir, site: &Site, cfg: &Config, share: bool) -> Vec<(&'static str, String)> {
    if share {
        // Whatever the framework setting says: PHP that answers a visitor knows it does. The app of a visitor's request can print its variables (phpinfo, an error page), so the
        // token and the ingest address stay out. A dump is caught and dropped: neither the visitor
        // nor the Dumps page gets it.
        let mut out = vec![("ENVKIT_VISITOR", "share".to_string())];
        if dumps_enabled_for(site, cfg) {
            out.push(("ENVKIT_DUMPS", "drop".into()));
            out.push(("ENVKIT_SITE_ROOT", slashes(&site.root)));
        }
        return out;
    }
    if !php_site(site) {
        return vec![];
    }
    let mut out = vec![];
    if let Some((url, token)) = ingest(data) {
        out.push(("ENVKIT_DEBUG_INGEST", url));
        out.push(("ENVKIT_DEBUG_TOKEN", token));
        out.push(("ENVKIT_DEBUG_DIR", slashes(&state_dir(data))));
    }
    if !dumps_enabled_for(site, cfg) {
        return out;
    }
    out.push(("ENVKIT_DUMPS", "1".into()));
    out.push(("ENVKIT_SITE", site.name.clone()));
    out.push(("ENVKIT_SITE_ROOT", slashes(&site.root)));
    out
}

// ---- per-site state, branch ----

/// Electron's rootKey: sha1 of the lower-cased, forward-slashed root, 16 hex characters.
pub fn root_key(root: &str) -> String {
    let mut norm = String::new();
    let mut last_sep = false;
    for c in root.chars() {
        let sep = c == '/' || c == '\\';
        if sep && last_sep {
            continue;
        }
        norm.push(if sep { '/' } else { c });
        last_sep = sep;
    }
    let norm = norm.trim_end_matches('/').to_lowercase();
    let d = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, norm.as_bytes());
    d.as_ref().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// The slow-query threshold from the site's state file (default 100 ms).
pub fn slow_ms(data: &DataDir, root: &str) -> f64 {
    std::fs::read_to_string(state_file(data, root))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["slowMs"].as_f64())
        .unwrap_or(100.0)
}

fn state_file(data: &DataDir, root: &str) -> PathBuf {
    state_dir(data).join(format!("{}.json", root_key(root)))
}

/// readDebugState: `{ site, enabled, passthrough, slowMs, captureWorkers }` from the site's
/// state file over the defaults (keys the file adds are kept); the defaults when it is missing
/// or unreadable.
pub fn read_state(data: &DataDir, root: &str, site: &str) -> Map<String, Value> {
    let mut out = default_state(site);
    out.extend(crate::base::json_store::read(&state_file(data, root)));
    out
}

fn default_state(site: &str) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("site".into(), json!(site));
    out.insert("enabled".into(), json!(false));
    out.insert("passthrough".into(), json!(false));
    out.insert("slowMs".into(), json!(100));
    out.insert("captureWorkers".into(), json!(false));
    out
}

/// writeDebugState: the patch merged over the current state (`site` always this site's name),
/// written as pretty JSON; returns the new state.
pub fn write_state(data: &DataDir, root: &str, site: &str, patch: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let file = state_file(data, root);
    crate::base::json_store::update(&file, None, |all| {
        let mut next = default_state(site);
        next.extend(std::mem::take(all));
        next.extend(patch);
        next.insert("site".into(), json!(site));
        *all = next;
    })
    .map_err(|e| format!("{}: {e}", file.display()))
}

/// The branch a site root is on, read from `.git` (a linked worktree's `.git` file too); a
/// detached HEAD is its 8-character sha, '' outside a repository.
pub fn current_branch(root: &str) -> String {
    if root.is_empty() {
        return String::new();
    }
    let dot = Path::new(root).join(".git");
    let git_dir = if dot.is_dir() {
        dot
    } else {
        let Ok(t) = std::fs::read_to_string(&dot) else { return String::new() };
        let Some(target) = t.trim().strip_prefix("gitdir:").map(str::trim) else { return String::new() };
        let p = PathBuf::from(target);
        if p.is_absolute() {
            p
        } else {
            Path::new(root).join(p)
        }
    };
    let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) else { return String::new() };
    let head = head.trim();
    match head.strip_prefix("ref:").map(str::trim).and_then(|r| r.strip_prefix("refs/heads/")) {
        Some(b) => b.trim().to_string(),
        None => head.chars().take(8).collect(),
    }
}

// ---- the hub ----

/// Electron's normalizeSql: values, placeholders and IN-lists collapsed, so one repeated
/// statement counts as one shape.
pub fn normalize_sql(sql: &str) -> String {
    use std::sync::OnceLock;
    static RE: OnceLock<Vec<regex::Regex>> = OnceLock::new();
    let re = RE.get_or_init(|| [r"'(?:[^']|'')*'", r#""(?:[^"]|"")*""#, r"\b\d+\b", r"\?(?:\s*,\s*\?)+", r"\s+"].iter().filter_map(|p| regex::Regex::new(p).ok()).collect());
    let mut s = sql.to_string();
    for (i, r) in re.iter().enumerate() {
        s = r.replace_all(&s, if i == 4 { " " } else { "?" }).into_owned();
    }
    s.trim().to_lowercase()
}

/// One statement shape within a request: (count, event ids, already flagged).
type Shape = (usize, Vec<u64>, bool);

#[derive(Default)]
struct Analyzer {
    /// requestId → normalized SQL → its shape
    requests: HashMap<String, HashMap<String, Shape>>,
    order: VecDeque<String>,
}

impl Analyzer {
    /// The event's flags, and the earlier ids of its request that just crossed the threshold.
    fn annotate(&mut self, id: u64, request_id: Option<&str>, duration: Option<f64>, sql: Option<&str>, slow_ms: f64) -> (Vec<&'static str>, Vec<u64>) {
        let mut flags = vec![];
        if duration.is_some_and(|d| d >= slow_ms) {
            flags.push("slow");
        }
        let (Some(rid), Some(sql)) = (request_id.filter(|r| !r.is_empty()), sql.filter(|s| !s.is_empty())) else { return (flags, vec![]) };
        if !self.requests.contains_key(rid) {
            self.requests.insert(rid.to_string(), HashMap::new());
            self.order.push_back(rid.to_string());
            while self.order.len() > MAX_REQUESTS {
                if let Some(old) = self.order.pop_front() {
                    self.requests.remove(&old);
                }
            }
        }
        let mut retro = vec![];
        if let Some(by_sql) = self.requests.get_mut(rid) {
            let e = by_sql.entry(normalize_sql(sql)).or_insert_with(|| (0, vec![], false));
            e.0 += 1;
            e.1.push(id);
            if e.0 >= N_PLUS_ONE_THRESHOLD {
                flags.push("n+1");
                if !e.2 {
                    e.2 = true;
                    retro = e.1[..e.1.len() - 1].to_vec();
                }
            }
        }
        (flags, retro)
    }
}

#[derive(Default)]
struct HubInner {
    /// `site::branch` → events, least-recently-written first.
    buffers: Vec<(String, Vec<Map<String, Value>>)>,
    analyzer: Analyzer,
    next_id: u64,
}

/// Told about every stored event and every event re-flagged after the fact (DebugHub.subscribe).
pub type Notify = Arc<dyn Fn(&Value) + Send + Sync>;

/// DebugHub: bounded ring buffers per (site, branch), shared by the ingest server and the tools.
#[derive(Default)]
pub struct Hub {
    inner: Mutex<HubInner>,
    notify: Mutex<Option<Notify>>,
}

fn key_of(site: &str, branch: &str) -> String {
    format!("{site}::{branch}")
}

fn id_of(e: &Map<String, Value>) -> u64 {
    e.get("id").and_then(Value::as_u64).unwrap_or(0)
}

/// JS `events.slice(-limit)`: 0 (or no number) keeps everything, a negative drops from the front.
fn tail(mut events: Vec<Map<String, Value>>, limit: i64) -> Vec<Value> {
    let n = events.len();
    let skip = match limit {
        l if l > 0 => n.saturating_sub(l as usize),
        0 => 0,
        l => (l.unsigned_abs() as usize).min(n),
    };
    events.drain(..skip);
    events.into_iter().map(Value::Object).collect()
}

impl Hub {
    fn lock(&self) -> std::sync::MutexGuard<'_, HubInner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Where stored and re-flagged events go (the daemon's event stream).
    pub fn set_notify(&self, f: Notify) {
        *self.notify.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
    }

    /// One collector event, enriched (id, ts, branch, flags) and stored. Returns its id. Earlier
    /// events of its request that it makes N+1 are sent again, then the event itself.
    pub fn push(&self, raw: Map<String, Value>, site: &str, branch: &str, slow_ms: f64) -> u64 {
        let mut sent = vec![];
        let id = self.store(raw, site, branch, slow_ms, &mut sent);
        let notify = self.notify.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(f) = notify {
            for ev in &sent {
                f(ev);
            }
        }
        id
    }

    fn store(&self, mut raw: Map<String, Value>, site: &str, branch: &str, slow_ms: f64, sent: &mut Vec<Value>) -> u64 {
        let mut g = self.lock();
        g.next_id += 1;
        let id = g.next_id;
        let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        raw.insert("site".into(), json!(site));
        raw.insert("id".into(), json!(id));
        raw.insert("ts".into(), json!(ts));
        raw.insert("branch".into(), json!(branch));
        raw.remove("flags");
        let key = key_of(site, branch);
        if raw.get("type").and_then(Value::as_str) == Some("query") {
            let rid = raw.get("requestId").and_then(Value::as_str).map(str::to_string);
            let sql = raw.get("data").and_then(|d| d.get("sql")).and_then(Value::as_str).map(str::to_string);
            let dur = raw.get("durationMs").and_then(Value::as_f64);
            let (flags, retro) = g.analyzer.annotate(id, rid.as_deref(), dur, sql.as_deref(), slow_ms);
            if !flags.is_empty() {
                raw.insert("flags".into(), json!(flags));
            }
            if !retro.is_empty() {
                let wanted: HashSet<u64> = retro.into_iter().collect();
                if let Some((_, buf)) = g.buffers.iter_mut().find(|(k, _)| *k == key) {
                    for ev in buf.iter_mut().filter(|e| wanted.contains(&id_of(e))) {
                        let mut f: Vec<Value> = ev.get("flags").and_then(Value::as_array).cloned().unwrap_or_default();
                        if !f.contains(&json!("n+1")) {
                            f.push(json!("n+1"));
                        }
                        ev.insert("flags".into(), Value::Array(f));
                        sent.push(Value::Object(ev.clone()));
                    }
                }
            }
        }
        let mut buf = match g.buffers.iter().position(|(k, _)| *k == key) {
            Some(i) => g.buffers.remove(i).1,
            None => vec![],
        };
        sent.push(Value::Object(raw.clone()));
        buf.push(raw);
        if buf.len() > MAX_PER_KEY {
            let extra = buf.len() - MAX_PER_KEY;
            buf.drain(..extra);
        }
        g.buffers.push((key, buf));
        while g.buffers.len() > MAX_KEYS {
            g.buffers.remove(0);
        }
        id
    }

    /// Recent events of one site (DebugHub.list): one branch when given, else every branch;
    /// one type when given; newest last.
    pub fn list(&self, site: &str, branch: Option<&str>, kind: Option<&str>, limit: Option<i64>) -> Vec<Value> {
        let g = self.lock();
        let prefix = format!("{site}::");
        let mut events: Vec<Map<String, Value>> = match branch {
            Some(b) => g.buffers.iter().find(|(k, _)| *k == key_of(site, b)).map(|(_, v)| v.clone()).unwrap_or_default(),
            None => {
                let mut all: Vec<_> = g.buffers.iter().filter(|(k, _)| k.starts_with(&prefix)).flat_map(|(_, v)| v.iter().cloned()).collect();
                all.sort_by_key(id_of);
                all
            }
        };
        if let Some(t) = kind {
            events.retain(|e| e.get("type").and_then(Value::as_str) == Some(t));
        }
        tail(events, limit.unwrap_or(MAX_PER_KEY as i64))
    }

    /// Across sites and branches (DebugHub.listAll), optionally one site and one type; a limit
    /// of 0 or less is nothing.
    pub fn list_all(&self, site: Option<&str>, kind: Option<&str>, limit: Option<i64>) -> Vec<Value> {
        let g = self.lock();
        let limit = limit.unwrap_or(MAX_PER_KEY as i64);
        let mut events: Vec<Map<String, Value>> =
            g.buffers.iter().filter(|(k, _)| site.is_none_or(|s| k.starts_with(&format!("{s}::")))).flat_map(|(_, v)| v.iter().cloned()).collect();
        if let Some(t) = kind {
            events.retain(|e| e.get("type").and_then(Value::as_str) == Some(t));
        }
        events.sort_by_key(id_of);
        if limit <= 0 {
            return vec![];
        }
        tail(events, limit)
    }

    /// The branches a site has events on, most recent activity first (DebugHub.branches).
    pub fn branches(&self, site: &str) -> Vec<String> {
        let g = self.lock();
        let prefix = format!("{site}::");
        let mut seen: Vec<(String, u64)> = g.buffers.iter().filter(|(k, b)| k.starts_with(&prefix) && !b.is_empty()).map(|(k, b)| (k[prefix.len()..].to_string(), b.last().map(id_of).unwrap_or(0))).collect();
        seen.sort_by_key(|s| std::cmp::Reverse(s.1));
        seen.into_iter().map(|(b, _)| b).collect()
    }

    /// Drop a site's events: one branch, or every branch (DebugHub.clear).
    pub fn clear(&self, site: &str, branch: Option<&str>) {
        let mut g = self.lock();
        match branch {
            Some(b) => {
                let key = key_of(site, b);
                g.buffers.retain(|(k, _)| *k != key);
            }
            None => {
                let prefix = format!("{site}::");
                g.buffers.retain(|(k, _)| !k.starts_with(&prefix));
            }
        }
    }

    /// Drop one type of event, of one site or of all; a stream left empty goes (clearType).
    pub fn clear_type(&self, kind: &str, site: Option<&str>) {
        let mut g = self.lock();
        let prefix = site.map(|s| format!("{s}::"));
        for (k, buf) in g.buffers.iter_mut() {
            if prefix.as_ref().is_none_or(|p| k.starts_with(p.as_str())) {
                buf.retain(|e| e.get("type").and_then(Value::as_str) != Some(kind));
            }
        }
        let prefix = prefix.unwrap_or_default();
        g.buffers.retain(|(k, b)| !b.is_empty() || !k.starts_with(&prefix));
    }
}

// ---- the ingest server ----

pub struct Server {
    pub port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn random_token() -> String {
    let mut bytes = [0u8; 24];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn tokens_equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// startDebugServer: the persisted port (else 47650) or the next free of 25, the persisted token
/// (else a new one), `debug.json` written 0600. Needs a tokio runtime.
pub fn start(data: &DataDir, hub: Arc<Hub>) -> Result<Server, String> {
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let persisted: Value = std::fs::read_to_string(config_path(data)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let token = persisted["token"].as_str().filter(|t| !t.is_empty()).map(str::to_string).unwrap_or_else(random_token);
    let preferred = persisted["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(PREFERRED_PORT);
    let listener = (preferred..preferred.saturating_add(25))
        .find_map(|p| std::net::TcpListener::bind(("127.0.0.1", p)).ok())
        .map_or_else(|| std::net::TcpListener::bind(("127.0.0.1", 0)), Ok)
        .map_err(|e| format!("debug ingest: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let listener = tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
    let url = format!("http://127.0.0.1:{port}/ingest");
    let body = serde_json::to_string_pretty(&json!({ "port": port, "token": token, "url": url })).map_err(|e| e.to_string())?;
    let file = config_path(data);
    crate::base::atomic::write_atomic(&file, body.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
    }
    let data = data.clone();
    let token = Arc::new(token);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(handle(stream, data.clone(), hub.clone(), token.clone()));
        }
    });
    Ok(Server { port, task })
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &Value) {
    let body = body.to_string();
    let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle(mut stream: tokio::net::TcpStream, data: DataDir, hub: Arc<Hub>, token: Arc<String>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await else { return };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 64 * 1024 {
            return;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let first: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
    let (method, path) = (first.first().copied().unwrap_or(""), first.get(1).copied().unwrap_or("").split('?').next().unwrap_or(""));
    let headers: HashMap<String, String> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    if method != "POST" || path != "/ingest" {
        return respond(&mut stream, "404 Not Found", &json!({ "ok": false, "error": "not found" })).await;
    }
    if !headers.get("x-envkit-token").is_some_and(|t| tokens_equal(t, &token)) {
        return respond(&mut stream, "401 Unauthorized", &json!({ "ok": false, "error": "unauthorized" })).await;
    }
    let len = headers.get("content-length").and_then(|l| l.parse::<usize>().ok()).unwrap_or(0);
    if len > MAX_BODY {
        return respond(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": "payload too large" })).await;
    }
    let mut body = buf[head_end..].to_vec();
    while body.len() < len {
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await else { return };
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    let batch: Value = match serde_json::from_slice(if body.is_empty() { b"{}" } else { &body }) {
        Ok(v) => v,
        Err(e) => return respond(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": e.to_string() })).await,
    };
    let text = |k: &str| batch.get(k).map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() })).unwrap_or_default().trim().to_string();
    let (site, root) = (text("site"), text("root"));
    if site.is_empty() {
        return respond(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "site required" })).await;
    }
    let events = batch.get("events").and_then(Value::as_array).cloned().unwrap_or_default();
    let count = events.len();
    let (branch, slow) = {
        let (d, r) = (data.clone(), root.clone());
        tokio::task::spawn_blocking(move || (current_branch(&r), slow_ms(&d, &r))).await.unwrap_or_default()
    };
    for ev in events {
        if let Value::Object(m) = ev {
            hub.push(m, &site, &branch, slow);
        }
    }
    respond(&mut stream, "200 OK", &json!({ "ok": true, "count": count })).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_as_utf8_php_ini_still_has_its_own_prepend() {
        let t = tempfile::tempdir().unwrap();
        let ini = t.path().join("php.ini");
        std::fs::write(&ini, b"; caf\xe9\nauto_prepend_file = \"C:/mine.php\"\n").unwrap();
        assert!(ini_refusal(&ini).is_some());
    }

    fn q(rid: &str, sql: &str, ms: f64) -> Map<String, Value> {
        json!({ "type": "query", "label": "q", "requestId": rid, "durationMs": ms, "data": { "sql": sql } }).as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn sql_shapes() {
        assert_eq!(normalize_sql("SELECT * FROM posts WHERE id = 1 AND n = 'x'"), normalize_sql("select *  from posts where id = 22 and n = 'yy'"));
        assert_eq!(normalize_sql("select 1 where a in (1, 2, 3)"), "select ? where a in (?)");
    }

    #[test]
    fn root_key_matches_electron() {
        // crypto.createHash('sha1').update('/srv/shop').digest('hex').slice(0, 16)
        assert_eq!(root_key("/srv/Shop/"), root_key("/srv/shop"));
        assert_eq!(root_key(r"C:\Sites\shop"), root_key("c:/sites/shop"));
        assert_eq!(root_key("/srv/shop").len(), 16);
    }

    #[test]
    fn n_plus_one_and_slow_flags_with_retro_flagging() {
        let hub = Hub::default();
        for i in 0..4 {
            hub.push(q("r1", &format!("select * from users where id = {i}"), if i == 1 { 250.0 } else { 1.0 }), "shop", "main", 100.0);
        }
        hub.push(q("r2", "select * from users where id = 9", 1.0), "shop", "main", 100.0);
        let all = hub.list("shop", None, Some("query"), None);
        assert_eq!(all.len(), 5);
        for e in &all[..4] {
            assert!(e["flags"].as_array().is_some_and(|f| f.contains(&json!("n+1"))), "{e}");
        }
        assert!(all[1]["flags"].as_array().is_some_and(|f| f.contains(&json!("slow"))));
        assert!(all[4].get("flags").is_none(), "another request is not part of it");
    }

    #[test]
    fn branches_limits_and_eviction() {
        let hub = Hub::default();
        hub.push(json!({ "type": "dump", "label": "a" }).as_object().cloned().unwrap_or_default(), "shop", "main", 100.0);
        hub.push(json!({ "type": "mail", "label": "b" }).as_object().cloned().unwrap_or_default(), "shop", "feature", 100.0);
        hub.push(json!({ "type": "dump", "label": "c" }).as_object().cloned().unwrap_or_default(), "blog", "", 100.0);
        assert_eq!(hub.list("shop", None, None, None).len(), 2);
        assert_eq!(hub.list("shop", Some("feature"), None, None)[0]["label"], "b");
        assert_eq!(hub.list("shop", Some(""), None, None).len(), 0);
        assert_eq!(hub.list("shop", None, None, Some(1))[0]["label"], "b");
        assert_eq!(hub.list_all(None, Some("dump"), None).len(), 2);
        assert_eq!(hub.list_all(Some("blog"), Some("dump"), None)[0]["site"], "blog");
        assert!(hub.list_all(None, None, Some(0)).is_empty());
        for i in 0..20 {
            hub.push(json!({ "type": "dump" }).as_object().cloned().unwrap_or_default(), &format!("s{i}"), "", 100.0);
        }
        assert!(hub.list("shop", None, None, None).is_empty(), "least-recently-written streams go first");
    }

    #[test]
    fn branches_clear_clear_type_and_notify() {
        let hub = Hub::default();
        let seen = Arc::new(Mutex::new(vec![]));
        let s2 = seen.clone();
        hub.set_notify(Arc::new(move |e: &Value| s2.lock().unwrap_or_else(|p| p.into_inner()).push(e.clone())));
        let ev = |t: &str| json!({ "type": t, "label": t }).as_object().cloned().unwrap_or_default();
        hub.push(ev("dump"), "shop", "main", 100.0);
        hub.push(ev("mail"), "shop", "feature", 100.0);
        hub.push(ev("dump"), "blog", "", 100.0);
        assert_eq!(hub.branches("shop"), ["feature", "main"]);
        hub.clear_type("dump", Some("shop"));
        assert_eq!(hub.branches("shop"), ["feature"], "a stream left empty goes");
        assert_eq!(hub.list_all(None, Some("dump"), None).len(), 1, "another site's dumps stay");
        hub.clear("shop", Some("feature"));
        assert!(hub.list("shop", None, None, None).is_empty());
        hub.clear("blog", None);
        assert!(hub.list_all(None, None, None).is_empty());
        // Re-flagged events go out again before the event that tipped them over.
        for i in 0..4 {
            hub.push(q("r9", &format!("select {i}"), 1.0), "shop", "main", 100.0);
        }
        let seen = seen.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let labels: Vec<_> = seen.iter().map(|e| (e["id"].as_u64().unwrap_or(0), e.get("flags").cloned())).collect();
        assert_eq!(seen.len(), 3 + 4 + 3, "{labels:?}");
        assert!(seen[6..9].iter().all(|e| e["flags"] == json!(["n+1"])), "{labels:?}");
        assert_eq!(seen[9]["flags"], json!(["n+1"]));
        assert_eq!(seen[9]["id"], seen[8]["id"].as_u64().unwrap_or(0) + 1);
    }

    #[test]
    fn two_state_writers_keep_each_others_values() {
        let t = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let data = DataDir::new(t.path());
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            for w in 0..2 {
                let (data, start) = (&data, &start);
                s.spawn(move || {
                    start.wait();
                    for i in 0..100 {
                        write_state(data, "/srv/shop", "shop", Map::from_iter([(format!("k{w}-{i}"), json!(i))])).unwrap_or_else(|e| panic!("{e}"));
                    }
                });
            }
        });
        assert_eq!(read_state(&data, "/srv/shop", "shop").len(), 5 + 200);
    }

    #[test]
    fn state_file_defaults_and_merge() {
        let t = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let data = DataDir::new(t.path());
        let st = read_state(&data, "/srv/shop", "shop");
        assert_eq!(Value::Object(st), json!({ "site": "shop", "enabled": false, "passthrough": false, "slowMs": 100, "captureWorkers": false }));
        let mut patch = Map::new();
        patch.insert("slowMs".into(), json!(250));
        write_state(&data, "/srv/Shop", "shop", patch).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(slow_ms(&data, "/srv/shop"), 250.0, "the same file for the same root, any case");
        let text = std::fs::read_to_string(state_dir(&data).join(format!("{}.json", root_key("/srv/shop")))).unwrap_or_default();
        assert!(text.starts_with("{\n  \"site\": \"shop\",\n  \"enabled\": false,"), "{text}");
    }

    #[test]
    fn branch_from_git_head() {
        let t = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let root = t.path().to_string_lossy().to_string();
        assert_eq!(current_branch(&root), "");
        std::fs::create_dir_all(t.path().join(".git")).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(t.path().join(".git/HEAD"), "ref: refs/heads/feature/x\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(current_branch(&root), "feature/x");
        std::fs::write(t.path().join(".git/HEAD"), "0123456789abcdef\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(current_branch(&root), "01234567");
    }

    /// php-cgi, not php: the prepend's CLI branch never reads the switch.
    #[test]
    fn drop_mode_prints_nothing() {
        let Some(php) = crate::test_engine::php_cgi() else { return };
        let t = tempfile::tempdir().unwrap();
        let (prepend, probe) = (t.path().join("prepend.php"), t.path().join("probe.php"));
        let dumper = t.path().join("vendor/symfony/var-dumper/VarDumper.php");
        std::fs::create_dir_all(dumper.parent().unwrap()).unwrap();
        std::fs::write(&prepend, DUMPS_PHP).unwrap();
        // Stands in for the project's own: prints, unless a handler was set.
        std::fs::write(&dumper, "<?php namespace Symfony\\Component\\VarDumper; class VarDumper { private static $h; static function setHandler($h) { self::$h = $h; } static function dump($v) { if (self::$h) { return call_user_func(self::$h, $v); } echo $v; } }").unwrap();
        std::fs::write(&probe, "<?php require_once __DIR__ . '/vendor/symfony/var-dumper/VarDumper.php'; echo '['; Symfony\\Component\\VarDumper\\VarDumper::dump('SECRET'); echo ']';").unwrap();
        let body = |mode: Option<&str>| {
            let mut c = std::process::Command::new(&php);
            // Quoted: a short temp path (`C:/Users/RUNNER~1`) has a `~`, an operator in ini values.
            c.args(["-n", "-d", &format!("auto_prepend_file=\"{}\"", slashes(&prepend))]);
            c.env("REDIRECT_STATUS", "1").env("REQUEST_METHOD", "GET").env("SCRIPT_FILENAME", &probe).env("ENVKIT_DUMPS_RETRY_SECONDS", "1");
            c.env_remove("ENVKIT_DUMPS").env("ENVKIT_SITE_ROOT", slashes(t.path()));
            if let Some(m) = mode {
                c.env("ENVKIT_DUMPS", m);
            }
            let out = c.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or(text)
        };
        assert_eq!(body(None), "[SECRET]", "the page prints its dump without EnvKit");
        assert_eq!(body(Some("drop")), "[]");
    }
}
