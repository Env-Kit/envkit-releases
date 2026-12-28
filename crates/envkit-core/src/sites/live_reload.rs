//! Browser auto-refresh (#128; Electron's engine/live-reload). One loopback SSE server; every
//! enabled PHP site's vhost proxies `/__envkit/live-reload/` to it, so the page talks to it
//! same-origin. PHP's `auto_prepend_file` (live_reload_prepend.php) inserts the EventSource client
//! into HTML pages of enabled sites, and the page behaves as without it (one exception: where PHP has
//! no output buffer, the script needs one, and a bare `flush()` waits in it for up to 1 MB); a file
//! watcher per site sends `reload` after a save (250 ms trailing debounce). While Laravel's Vite hot
//! file exists, Vite's own HMR owns reloads and a change is swallowed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::settings::config::Site;
use crate::base::paths::DataDir;

pub const DEFAULT_PORT: u16 = 9750;
pub const PATH_PREFIX: &str = "/__envkit/live-reload/";
const TOKEN_HEADER: &str = "x-envkit-token";
const DEBOUNCE: Duration = Duration::from_millis(250);
/// A dashboard save is often several writes: trailing debounce, capped so a chatty page can't
/// hold the reload back forever.
const DB_DEBOUNCE: Duration = Duration::from_millis(400);
const DB_MAX_WAIT: Duration = Duration::from_millis(1500);
const PING: Duration = Duration::from_secs(25);
const MAX_NOTIFY_BYTES: usize = 16 * 1024;

pub const PREPEND_PHP: &str = include_str!("live_reload_prepend.php");

/// The event server's port: 9750 as in Electron; `ENVKIT_LIVE_RELOAD_PORT` moves it (tests).
pub fn port() -> u16 {
    std::env::var("ENVKIT_LIVE_RELOAD_PORT").ok().and_then(|p| p.parse().ok()).filter(|p| *p > 0).unwrap_or(DEFAULT_PORT)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub database: bool,
    /// WordPress: the dashboard's tabs are left alone (an unsaved post would be lost).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip_admin: bool,
}

/// Whether the site's kind can have auto-refresh: PHP sites served from disk. Node sites have
/// their own HMR, a proxy site isn't served from disk, a custom-config vhost is user-owned, and an
/// Octane site's pages come from long-lived workers the prepend never runs in.
pub fn supported(site: &Site) -> bool {
    let f = site.framework();
    !site.custom_config && !crate::sites::octane::enabled(site) && f != "proxy" && !crate::sites::framework::NODE_FRAMEWORKS.contains(&f.as_str())
}

/// THE rule for "this site gets auto-refresh": the watcher, sites.php, the vhost block and the
/// php.ini directive all go through it.
pub fn wanted(site: &Site) -> bool {
    site.live_reload.as_ref().is_some_and(|l| l.enabled) && !site.disabled && supported(site)
}

/// "Reload on database changes" means something only while live reload is wanted.
pub fn db_wanted(site: &Site) -> bool {
    site.live_reload.as_ref().is_some_and(|l| l.database) && wanted(site)
}

pub fn any_wanted(sites: &[Site]) -> bool {
    sites.iter().any(wanted)
}

pub fn dir(data: &DataDir) -> PathBuf {
    data.root().join("generated").join("live-reload")
}

pub fn prepend_path(data: &DataDir) -> PathBuf {
    dir(data).join("prepend.php")
}

fn php_quoted(v: &str) -> String {
    format!("'{}'", v.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Forward-slashed absolute root, plus its real path when a symlink makes them differ.
fn root_keys(root: &Path) -> Vec<String> {
    let mut keys = vec![root.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(root) {
        // Windows canonical paths carry a `\\?\` prefix PHP never reports.
        let real = PathBuf::from(real.to_string_lossy().trim_start_matches(r"\\?\"));
        if real != root {
            keys.push(real);
        }
    }
    keys.iter().map(|k| k.to_string_lossy().replace('\\', "/")).collect()
}

/// `<?php return ['<root>' => '<site name>', …];` for every site that wants live reload.
pub fn sites_php(sites: &[Site]) -> String {
    let entries: Vec<String> = sites
        .iter()
        .filter(|s| wanted(s))
        .flat_map(|s| root_keys(&s.root).into_iter().map(move |k| format!("    {} => {},", php_quoted(&k), php_quoted(&s.name))))
        .collect();
    let body = if entries.is_empty() { "[]".to_string() } else { format!("[\n{}\n]", entries.join("\n")) };
    format!("<?php\n// EnvKit browser auto-refresh: site roots → site names. Generated, do not edit.\nreturn {body};\n")
}

/// The sites whose WordPress dashboard doesn't reload.
pub fn skip_admin_php(sites: &[Site]) -> String {
    let list: String = sites.iter().filter(|s| wanted(s) && s.live_reload.as_ref().is_some_and(|l| l.skip_admin)).map(|s| format!("    {} => true,\n", php_quoted(&s.name))).collect();
    format!("<?php\n// EnvKit browser auto-refresh: sites whose WordPress dashboard is left alone. Generated, do not edit.\nreturn [\n{list}];\n")
}

/// The sites that also reload on database changes, and how to reach EnvKit.
pub fn db_php(sites: &[Site], token: &str, port: u16) -> String {
    let entries: Vec<String> = sites.iter().filter(|s| db_wanted(s)).map(|s| format!("        {} => true,", php_quoted(&s.name))).collect();
    let list = if entries.is_empty() { "[]".to_string() } else { format!("[\n{}\n    ]", entries.join("\n")) };
    format!("<?php\n// EnvKit reload on database changes. Generated, do not edit.\nreturn [\n    'port' => {port},\n    'token' => {},\n    'sites' => {list},\n];\n", php_quoted(token))
}

/// The db-change notification secret, persisted next to the files (minted once a site opts in).
pub fn token(data: &DataDir) -> String {
    let file = dir(data).join("token");
    let t = std::fs::read_to_string(&file).unwrap_or_default().trim().to_string();
    if t.len() >= 32 && t.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return t;
    }
    let mut bytes = [0u8; 24];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes);
    let t: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = std::fs::create_dir_all(dir(data));
    let _ = crate::base::atomic::write_atomic(&file, t.as_bytes());
    t
}

/// prepend.php + sites.php + skip-admin.php + db.php, on EVERY apply: prepend.php must exist whenever a php.ini
/// could still name it (an empty map makes it a no-op).
pub fn write_files(data: &DataDir, sites: &[Site]) -> Result<(), String> {
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    let write = |name: &str, body: &str| -> Result<(), String> {
        let p = d.join(name);
        if std::fs::read_to_string(&p).is_ok_and(|t| t == body) {
            return Ok(());
        }
        crate::base::atomic::write_atomic(&p, body.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))
    };
    write("prepend.php", PREPEND_PHP)?;
    write("sites.php", &sites_php(sites))?;
    write("skip-admin.php", &skip_admin_php(sites))?;
    let token = if sites.iter().any(db_wanted) { token(data) } else { String::new() };
    write("db.php", &db_php(sites, &token, port()))
}

/// Apache (liveReloadDirectives): a vhost-level ProxyPass maps the event stream before any
/// front-controller rewrite; `flushpackets=on` streams each event.
pub fn apache_directives(port: u16) -> String {
    let up = format!("http://127.0.0.1:{port}/");
    format!("  ProxyPreserveHost On\n  ProxyPass \"{PATH_PREFIX}\" \"{up}\" flushpackets=on\n  ProxyPassReverse \"{PATH_PREFIX}\" \"{up}\"")
}

/// The vhost block (Electron's liveReloadLocation): `^~` beats the `\.php$` regex; no
/// buffering and a day-long read timeout keep the stream open.
pub fn nginx_location(port: u16) -> String {
    format!(
        "        location ^~ {PATH_PREFIX} {{\n            proxy_pass http://127.0.0.1:{port}/;\n            proxy_http_version 1.1;\n            proxy_set_header Connection \"\";\n            proxy_buffering off;\n            proxy_cache off;\n            proxy_read_timeout 86400;\n        }}\n"
    )
}

pub fn port_message(port: u16) -> String {
    format!("Browser auto-refresh needs port {port} on 127.0.0.1, and another program is using it (or Windows has reserved it). Close that program, then turn auto-refresh on again.")
}

// ---- which file changes reload (watch-filter.ts) ----

const IGNORED_DIRS: &[&str] = &["vendor", "node_modules", ".git", ".worktrees", "storage", ".idea", ".vscode"];
const IGNORED_DIR_PAIRS: &[(&str, &str)] = &[("bootstrap", "cache"), ("wp-content", "cache"), ("wp-content", "uploads"), ("wp-content", "upgrade")];
const IGNORED_FILE_NAMES: &[&str] = &["php_error.log", ".ds_store"];
/// In any app folder (`core/public/hot`).
const IGNORED_FILE_PATHS: &[&str] = &["public/hot", "public/hot.envkit-local", "public/hot.envkit-dev-local"];
const IGNORED_SUFFIXES: &[&str] = &[".log", ".sqlite", ".sqlite-journal", ".sqlite-wal", ".lock", ".tmp", ".swp", "~"];
const WATCHED_EXTENSIONS: &[&str] = &[
    "php", "phtml", "html", "htm", "twig", "css", "scss", "js", "mjs", "cjs", "ts", "json", "svg", "png", "jpg", "jpeg", "gif", "webp", "ico", "woff", "woff2", "xml",
    "txt", "md", "env", "yml", "yaml",
];

fn segments(rel: &str) -> Vec<String> {
    rel.replace('\\', "/").split('/').filter(|s| !s.is_empty() && *s != ".").map(str::to_lowercase).collect()
}

fn has_ignored_dir(dirs: &[String]) -> bool {
    dirs.iter().enumerate().any(|(i, d)| {
        IGNORED_DIRS.contains(&d.as_str()) || dirs.get(i + 1).is_some_and(|n| IGNORED_DIR_PAIRS.iter().any(|(a, b)| a == d && b == n))
    })
}

/// Whether a change to `rel` (relative to the site root) reloads the page.
pub fn should_trigger(rel: &str) -> bool {
    let segs = segments(rel);
    let Some(name) = segs.last() else { return false };
    if has_ignored_dir(&segs[..segs.len() - 1]) {
        return false;
    }
    if IGNORED_FILE_NAMES.contains(&name.as_str()) || name.starts_with(".env.envkit") || IGNORED_FILE_PATHS.contains(&segs[segs.len().saturating_sub(2)..].join("/").as_str()) {
        return false;
    }
    if IGNORED_SUFFIXES.iter().any(|s| name.ends_with(s)) {
        return false;
    }
    let ext = name.rfind('.').map(|i| &name[i + 1..]).unwrap_or("");
    WATCHED_EXTENSIONS.contains(&ext)
}

/// A folder the watcher never descends into.
pub fn ignored_dir(rel: &str) -> bool {
    has_ignored_dir(&segments(rel))
}

// ---- the event server (server.ts) ----

/// Open streams per site, with when each connected (a db-change reloads only tabs that were
/// open before the write).
type Clients = Arc<Mutex<HashMap<String, Vec<(mpsc::UnboundedSender<String>, tokio::time::Instant)>>>>;

/// What the pump debounces: a saved file, or a write request the prepend reported.
enum Msg {
    File(String),
    Db(DbWrite),
}

/// What the event server needs besides its port.
#[derive(Clone)]
struct Ctx {
    clients: Clients,
    token: Arc<dyn Fn() -> String + Send + Sync>,
    pump: mpsc::UnboundedSender<Msg>,
}

struct Server {
    clients: Clients,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    fn start(port: u16, token: Arc<dyn Fn() -> String + Send + Sync>, pump: mpsc::UnboundedSender<Msg>) -> Result<Server, String> {
        let std_listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|_| port_message(port))?;
        std_listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let listener = tokio::net::TcpListener::from_std(std_listener).map_err(|e| e.to_string())?;
        let clients: Clients = Default::default();
        let ctx = Ctx { clients: clients.clone(), token, pump };
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle(stream, ctx.clone()));
            }
        });
        Ok(Server { clients, task })
    }

    fn broadcast(&self, site: &str, event: &str, data: &serde_json::Value) {
        let msg = format!("event: {event}\ndata: {data}\n\n");
        if let Ok(mut map) = self.clients.lock() {
            if let Some(list) = map.get_mut(site) {
                list.retain(|(tx, _)| tx.send(msg.clone()).is_ok());
            }
        }
    }

    /// `db-change` to the tabs that were connected when the first write came in.
    fn broadcast_db(&self, site: &str, pages: &[String], since: tokio::time::Instant) {
        let msg = format!("event: db-change\ndata: {}\n\n", serde_json::json!({ "site": site, "pages": pages }));
        if let Ok(mut map) = self.clients.lock() {
            if let Some(list) = map.get_mut(site) {
                list.retain(|(tx, at)| *at > since || tx.send(msg.clone()).is_ok());
            }
        }
    }

    fn client_count(&self, site: &str) -> usize {
        self.clients.lock().map(|m| m.get(site).map(|l| l.iter().filter(|(t, _)| !t.is_closed()).count()).unwrap_or(0)).unwrap_or(0)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
        if let Ok(mut m) = self.clients.lock() {
            m.clear(); // dropping the senders ends every open stream
        }
    }
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()).ok_or(()) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn tokens_equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn handle(mut stream: tokio::net::TcpStream, ctx: Ctx) {
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    let body_start = loop {
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf)).await else { return };
        if n == 0 {
            return;
        }
        head.extend_from_slice(&buf[..n]);
        if let Some(i) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if head.len() > MAX_NOTIFY_BYTES {
            return;
        }
    };
    let text = String::from_utf8_lossy(&head[..body_start]).into_owned();
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (first.next().unwrap_or_default().to_string(), first.next().unwrap_or_default().to_string());
    let header = |name: &str| text.split("\r\n").skip(1).find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()));
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let reply = |code: &str| format!("HTTP/1.1 {code}\r\nContent-Type: text/plain\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");

    if path == "/db-change" || path.ends_with("/live-reload/db-change") {
        // Only EnvKit's own prepend knows the token (db.php is outside every site root); the
        // prefix is reachable through every enabled vhost, a shared one included.
        let expected = (ctx.token)();
        let sent = header(TOKEN_HEADER).unwrap_or_default();
        if method != "POST" || expected.is_empty() || !tokens_equal(&sent, &expected) {
            let code = if method != "POST" { "404 Not Found" } else { "403 Forbidden" };
            let _ = stream.write_all(reply(code).as_bytes()).await;
            return;
        }
        let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        if len > MAX_NOTIFY_BYTES {
            let _ = stream.write_all(reply("413 Payload Too Large").as_bytes()).await;
            return;
        }
        let mut body = head[body_start..].to_vec();
        while body.len() < len {
            let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await else { return };
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        let _ = stream.write_all(reply("204 No Content").as_bytes()).await;
        if let Some(req) = serde_json::from_slice::<serde_json::Value>(&body[..body.len().min(len)]).ok().as_ref().and_then(DbWrite::parse) {
            let _ = ctx.pump.send(Msg::Db(req));
        }
        return;
    }
    let site = query.split('&').find_map(|kv| kv.strip_prefix("site=")).map(url_decode).filter(|s| !s.is_empty());
    let is_events = path == "/events" || path.ends_with("/live-reload/events");
    let (Some(site), true, true) = (site, method == "GET", is_events) else {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot found").await;
        return;
    };
    let hdr = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nX-Accel-Buffering: no\r\n\r\nretry: 1000\n\n";
    if stream.write_all(hdr.as_bytes()).await.is_err() {
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    if let Ok(mut m) = ctx.clients.lock() {
        m.entry(site.clone()).or_default().push((tx, tokio::time::Instant::now()));
    }
    let mut ping = tokio::time::interval(PING);
    ping.tick().await;
    let mut probe = [0u8; 64];
    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(m) => if stream.write_all(m.as_bytes()).await.is_err() { break },
                None => break,
            },
            _ = ping.tick() => if stream.write_all(b": ping\n\n").await.is_err() { break },
            r = stream.read(&mut probe) => if matches!(r, Ok(0) | Err(_)) { break },
        }
    }
    if let Ok(mut m) = ctx.clients.lock() {
        if let Some(list) = m.get_mut(&site) {
            list.retain(|(t, _)| !t.is_closed());
            if list.is_empty() {
                m.remove(&site);
            }
        }
    }
}

// ---- the watchers (manager.ts) ----

struct Watched {
    root: PathBuf,
    _watcher: notify::RecommendedWatcher,
}

#[derive(Default)]
struct State {
    server: Option<Server>,
    watched: HashMap<String, Watched>,
    /// Sites that also reload on database changes.
    database: std::collections::HashSet<String>,
    pump: Option<(mpsc::UnboundedSender<Msg>, tokio::task::JoinHandle<()>)>,
}

/// One watcher per enabled site and the event server; nothing runs while no site has the
/// feature on (the server starts with the first watched site and stops with the last).
pub struct Manager {
    state: Arc<Mutex<State>>,
    port: u16,
    data: DataDir,
    /// Set during a data-folder move: sync() keeps every watcher closed until resumed (a site
    /// list sent mid-move would otherwise reopen watches on folders being moved, #199).
    paused: std::sync::atomic::AtomicBool,
}

/// Laravel's Vite hot file: while `npm run dev` runs, Vite's HMR owns reloads.
pub fn vite_hot(root: &Path) -> bool {
    let hot = |app: &Path| app.join("public").join("hot").is_file();
    hot(root) || hot(&crate::sites::framework::laravel_app_base(root, Some(&crate::settings::config::resolve_doc_root(root, "laravel"))))
}

impl Manager {
    pub fn new(port: u16, data: DataDir) -> Self {
        Manager { state: Default::default(), port, data, paused: Default::default() }
    }

    /// The debounce task, then the server (which feeds it db-change notifications).
    fn start_server(&self, st: &mut State) -> Result<mpsc::UnboundedSender<Msg>, String> {
        if st.pump.is_none() {
            let (tx, rx) = mpsc::unbounded_channel::<Msg>();
            let task = tokio::spawn(pump(rx, self.state.clone()));
            st.pump = Some((tx, task));
        }
        let tx = st.pump.as_ref().map(|(t, _)| t.clone()).ok_or("no pump")?;
        if st.server.is_none() {
            let data = self.data.clone();
            st.server = Some(Server::start(self.port, Arc::new(move || token(&data)), tx.clone())?);
        }
        Ok(tx)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Bind the event server now, before a caller saves "enabled": a taken port fails the
    /// toggle while nothing is saved yet. The next `sync` stops it if no site wants it.
    pub fn ensure_server(&self) -> Result<(), String> {
        let mut st = self.state.lock().map_err(|e| e.to_string())?;
        self.start_server(&mut st).map(|_| ())
    }

    /// Reconcile watchers and the server with the sites that want live reload.
    /// Latch sync() closed (true) or open again (false).
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn sync(&self, sites: &[Site]) -> Result<(), String> {
        let sites = if self.paused.load(std::sync::atomic::Ordering::SeqCst) { &[][..] } else { sites };
        let desired: HashMap<String, PathBuf> = sites.iter().filter(|s| wanted(s)).map(|s| (s.name.clone(), s.root.clone())).collect();
        let mut st = self.state.lock().map_err(|e| e.to_string())?;
        st.watched.retain(|name, w| desired.get(name) == Some(&w.root));
        st.database = sites.iter().filter(|s| db_wanted(s)).map(|s| s.name.clone()).collect();
        if desired.is_empty() {
            st.server = None;
            if let Some((_, task)) = st.pump.take() {
                task.abort();
            }
            return Ok(());
        }
        let tx = self.start_server(&mut st)?;
        for (name, root) in desired {
            if st.watched.contains_key(&name) {
                continue;
            }
            match watch(&name, &root, tx.clone()) {
                Ok(w) => {
                    st.watched.insert(name, Watched { root, _watcher: w });
                }
                Err(e) => tracing::warn!("live reload: can't watch {}: {e}", root.display()),
            }
        }
        Ok(())
    }

    /// 'off' | 'watching' | 'vite' (the Site page's status line).
    pub fn status(&self, site: &Site) -> &'static str {
        let watched = self.state.lock().is_ok_and(|s| s.watched.contains_key(&site.name));
        match (watched, vite_hot(&site.root)) {
            (false, _) => "off",
            (true, true) => "vite",
            (true, false) => "watching",
        }
    }

    pub fn running(&self) -> bool {
        self.state.lock().is_ok_and(|s| s.server.is_some())
    }

    pub fn client_count(&self, site: &str) -> usize {
        self.state.lock().ok().and_then(|s| s.server.as_ref().map(|sv| sv.client_count(site))).unwrap_or(0)
    }

    pub fn stop_all(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.watched.clear();
            st.server = None;
            if let Some((_, task)) = st.pump.take() {
                task.abort();
            }
        }
    }
}

/// Writes collected for one debounced db-change broadcast.
struct PendingDb {
    /// When the first write came in: tabs connected later are not reloaded.
    since: tokio::time::Instant,
    pages: Vec<String>,
    due: tokio::time::Instant,
    deadline: tokio::time::Instant,
}

/// Trailing debounce per site: one reload after a burst of saves settles; one db-change after a
/// burst of writes (capped at 1.5 s). The Vite rule swallows file reloads only: Vite's HMR
/// knows nothing about database writes.
async fn pump(mut rx: mpsc::UnboundedReceiver<Msg>, state: Arc<Mutex<State>>) {
    let mut due: HashMap<String, tokio::time::Instant> = HashMap::new();
    let mut db: HashMap<String, PendingDb> = HashMap::new();
    loop {
        let next = due.values().copied().chain(db.values().map(|p| p.due.min(p.deadline))).min();
        let woke = tokio::select! {
            msg = rx.recv() => match msg {
                Some(Msg::File(name)) => { due.insert(name, tokio::time::Instant::now() + DEBOUNCE); false }
                Some(Msg::Db(req)) => {
                    let wanted = state.lock().is_ok_and(|st| st.database.contains(&req.site) && st.watched.contains_key(&req.site));
                    if wanted && req.should_reload() {
                        let now = tokio::time::Instant::now();
                        let p = db.entry(req.site.clone()).or_insert_with(|| PendingDb { since: now, pages: vec![], due: now, deadline: now + DB_MAX_WAIT });
                        p.due = now + DB_DEBOUNCE;
                        if let Some(page) = referer_page(&req.referer) {
                            if !p.pages.contains(&page) {
                                p.pages.push(page);
                            }
                        }
                    }
                    false
                }
                None => return,
            },
            _ = async { match next { Some(t) => tokio::time::sleep_until(t).await, None => std::future::pending().await } } => true,
        };
        if !woke {
            continue;
        }
        let now = tokio::time::Instant::now();
        let files: Vec<String> = due.iter().filter(|(_, t)| **t <= now).map(|(n, _)| n.clone()).collect();
        for n in &files {
            due.remove(n);
        }
        let writes: Vec<String> = db.iter().filter(|(_, p)| p.due <= now || p.deadline <= now).map(|(n, _)| n.clone()).collect();
        let Ok(st) = state.lock() else { continue };
        for name in files {
            let Some(w) = st.watched.get(&name) else { continue };
            if vite_hot(&w.root) {
                continue;
            }
            if let Some(server) = &st.server {
                server.broadcast(&name, "reload", &serde_json::json!({ "site": name }));
            }
        }
        for name in writes {
            let Some(p) = db.remove(&name) else { continue };
            if let (Some(server), true) = (&st.server, st.database.contains(&name)) {
                server.broadcast_db(&name, &p.pages, p.since);
            }
        }
    }
}

// ---- which write requests reload (db-change-filter.ts) ----

/// A write request the prepend reported once it finished.
#[derive(Debug, Clone, PartialEq)]
pub struct DbWrite {
    pub site: String,
    pub method: String,
    pub uri: String,
    pub status: i64,
    pub action: String,
    pub referer: String,
    /// Livewire calls of the request (None: not a Livewire request).
    pub livewire: Option<Vec<String>>,
}

const PASSIVE_WP_AJAX_ACTIONS: &[&str] = &[
    "heartbeat", "nopriv_heartbeat", "wp-remove-post-lock", "closed-postboxes", "hidden-columns", "meta-box-order", "dashboard-widgets", "get-community-events",
    "health-check-site-status-result", "wp-compression-test", "query-attachments", "query-themes", "autocomplete-user", "ajax-tag-search", "wp-link-ajax", "parse-embed",
    "parse-media-shortcode", "get-revision-diffs", "fetch-list", "logged-in", "find_posts", "menu-quick-search", "press-this-add-category",
];
const PASSIVE_LIVEWIRE_CALLS: &[&str] = &["$refresh", "$set", "$sync", "$commit", "$toggle", "__lazyLoad"];
const IGNORED_PATH_SUFFIXES: &[&str] = &["/wp-cron.php", "/wp-login.php", "/login", "/logout", "/livewire/upload-file"];
const IGNORED_PATH_SEGMENTS: &[&str] = &["/__envkit/", "/broadcasting/auth", "/_debugbar/", "/telescope/", "/horizon/", "/_ignition/", "/livewire/preview-file", "/sanctum/"];

fn text(v: &serde_json::Value, max: usize) -> String {
    v.as_str().map(|s| s.chars().take(max).collect()).unwrap_or_default()
}

impl DbWrite {
    /// The notification body, leniently (parseDbWriteRequest).
    pub fn parse(v: &serde_json::Value) -> Option<DbWrite> {
        let o = v.as_object()?;
        let get = |k: &str| o.get(k).cloned().unwrap_or(serde_json::Value::Null);
        let (site, method) = (text(&get("site"), 200), text(&get("method"), 16));
        if site.is_empty() || method.is_empty() {
            return None;
        }
        Some(DbWrite {
            site,
            method,
            uri: text(&get("uri"), 2048),
            status: get("status").as_f64().filter(|f| f.is_finite()).map(|f| f as i64).unwrap_or(0),
            action: text(&get("action"), 100),
            referer: text(&get("referer"), 2048),
            livewire: get("livewire").as_array().map(|a| a.iter().take(50).map(|m| text(m, 100)).collect()),
        })
    }

    /// Whether this write is a save worth reloading the other tabs for (shouldReloadOnDbWrite).
    pub fn should_reload(&self) -> bool {
        if !["POST", "PUT", "PATCH", "DELETE"].contains(&self.method.to_uppercase().as_str()) || self.status >= 400 {
            return false;
        }
        let (raw_path, query) = self.uri.split_once('?').unwrap_or((self.uri.as_str(), ""));
        let decoded = if raw_path.contains('%') { url_decode(&raw_path.replace('+', "%2B")) } else { raw_path.to_string() };
        let lower = decoded.to_lowercase();
        let trimmed = lower.trim_end_matches('/');
        let path = if trimmed.is_empty() { "/" } else { trimmed };
        if IGNORED_PATH_SUFFIXES.iter().any(|s| path.ends_with(s)) || IGNORED_PATH_SEGMENTS.iter().any(|s| format!("{path}/").contains(s)) {
            return false;
        }
        if path.ends_with("/admin-ajax.php") && PASSIVE_WP_AJAX_ACTIONS.contains(&self.action.to_lowercase().as_str()) {
            return false;
        }
        let rest = match path.find("/wp-json/") {
            Some(at) => Some(path[at + "/wp-json".len()..].to_string()),
            None => query.split('&').find_map(|kv| kv.strip_prefix("rest_route=")).map(|r| url_decode(r).to_lowercase()).filter(|r| !r.is_empty()),
        };
        if let Some(r) = rest {
            let autosaves = r.split('/').any(|seg| seg == "autosaves");
            if autosaves || r.starts_with("/wp-site-health/") {
                return false;
            }
        }
        if let Some(calls) = &self.livewire {
            if calls.iter().all(|m| PASSIVE_LIVEWIRE_CALLS.contains(&m.as_str())) {
                return false;
            }
        }
        true
    }
}

/// `origin + pathname` of the page a write was sent from (its tab is not reloaded).
pub fn referer_page(referer: &str) -> Option<String> {
    let (scheme, rest) = referer.split_once("://")?;
    let scheme = scheme.to_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority).to_lowercase();
    if host_port.is_empty() {
        return None;
    }
    let default = if scheme == "http" { ":80" } else { ":443" };
    let host_port = host_port.strip_suffix(default).unwrap_or(&host_port).to_string();
    let path_end = rest[end..].find(['?', '#']).map(|i| end + i).unwrap_or(rest.len());
    let path = &rest[end..path_end];
    Some(format!("{scheme}://{host_port}{}", if path.is_empty() { "/" } else { path }))
}

fn watch(name: &str, root: &Path, tx: mpsc::UnboundedSender<Msg>) -> Result<notify::RecommendedWatcher, String> {
    use notify::{RecursiveMode, Watcher};
    // FSEvents reports real paths (/private/var/… for /var/…): match either form.
    let roots: Vec<PathBuf> = std::iter::once(root.to_path_buf()).chain(std::fs::canonicalize(root).ok()).collect();
    let name_c = name.to_string();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(ev) = res else { return };
        if matches!(ev.kind, notify::EventKind::Access(_)) {
            return;
        }
        let hit = ev.paths.iter().any(|p| roots.iter().any(|r| p.strip_prefix(r).ok().is_some_and(|rel| should_trigger(&rel.to_string_lossy()))));
        if hit {
            let _ = tx.send(Msg::File(name_c.clone()));
        }
    })
    .map_err(|e| e.to_string())?;
    if cfg!(target_os = "linux") {
        // inotify needs a watch per folder: add them ourselves so vendor/ and node_modules/
        // never use up the system's watch limit.
        let mut stack = vec![root.to_path_buf()];
        let mut count = 0;
        while let Some(dir) = stack.pop() {
            count += 1;
            if count > 10_000 {
                break;
            }
            watcher.watch(&dir, RecursiveMode::NonRecursive).map_err(|e| e.to_string())?;
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if !e.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let p = e.path();
                let rel = p.strip_prefix(root).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
                if !ignored_dir(&rel) {
                    stack.push(p);
                }
            }
        }
    } else {
        watcher.watch(root, RecursiveMode::Recursive).map_err(|e| e.to_string())?;
    }
    Ok(watcher)
}

#[cfg(test)]
mod prepend_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_changes_reload() {
        for yes in ["index.php", "resources/views/home.blade.php", "public/css/app.css", ".env", "README.md"] {
            assert!(should_trigger(yes), "{yes}");
        }
        for no in ["vendor/x/a.php", "node_modules/p/i.js", "storage/logs/laravel.log", "bootstrap/cache/config.php", "wp-content/uploads/a.png", "public/hot", "public/hot.envkit-local", "public/hot.envkit-dev-local", "db.sqlite", "a.php~", ".env.envkit-local", "image.psd", "x.swp"] {
            assert!(!should_trigger(no), "{no}");
        }
        assert!(ignored_dir("vendor") && ignored_dir("wp-content/cache") && !ignored_dir("app"));
    }

    #[test]
    fn generated_php() {
        let site = Site { name: "o'brien".into(), root: PathBuf::from("/srv/a"), live_reload: Some(Setting { enabled: true, database: true, ..Default::default() }), ..Default::default() };
        let off = Site { name: "b".into(), root: PathBuf::from("/srv/b"), ..Default::default() };
        let s = sites_php(&[site.clone(), off.clone()]);
        assert!(s.contains("'/srv/a' => 'o\\'brien',") && !s.contains("/srv/b"), "{s}");
        assert!(sites_php(&[off]).contains("return [];"));
        let d = db_php(std::slice::from_ref(&site), "abc", 9750);
        assert!(d.contains("'port' => 9750,") && d.contains("'token' => 'abc',") && d.contains("'o\\'brien' => true,"), "{d}");
        assert!(PREPEND_PHP.starts_with("<?php") && PREPEND_PHP.contains("/__envkit/live-reload/events?site=") && PREPEND_PHP.contains("x-envkit-token: "));
        let node = Site { framework: Some("vite".into()), ..site.clone() };
        assert!(!wanted(&node) && wanted(&site) && db_wanted(&site));
        assert!(!wanted(&Site { disabled: true, ..site.clone() }) && !wanted(&Site { custom_config: true, ..site }));
        assert_eq!(url_decode("a%20b+c%2"), "a b c%2");
    }

    #[test]
    fn a_visitor_of_a_share_gets_no_reload_script() {
        let Some(php) = crate::test_engine::php_cgi() else { return };
        let t = tempfile::tempdir().unwrap();
        let root = t.path().canonicalize().unwrap();
        let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
        let site = Site { name: "shop".into(), root: root.clone(), live_reload: Some(Setting { enabled: true, database: false, ..Default::default() }), ..Default::default() };
        let (prepend, page) = (root.join("prepend.php"), root.join("index.php"));
        std::fs::write(&prepend, PREPEND_PHP).unwrap();
        std::fs::write(root.join("sites.php"), sites_php(&[site])).unwrap();
        std::fs::write(&page, "<html><head></head><body>home</body></html>").unwrap();
        let body = |visitor: Option<&str>| {
            let mut c = std::process::Command::new(&php);
            c.args(["-n", "-d", &format!("auto_prepend_file={}", prepend.display())]).env("REDIRECT_STATUS", "1").env("REQUEST_METHOD", "GET").env("HTTP_ACCEPT", "text/html").env("SCRIPT_FILENAME", &page).env_remove("ENVKIT_VISITOR");
            if let Some(v) = visitor {
                c.env("ENVKIT_VISITOR", v);
            }
            String::from_utf8_lossy(&c.output().unwrap().stdout).into_owned()
        };
        assert!(body(None).contains("/__envkit/live-reload/events"), "the developer's own page has it: {}", body(None));
        let visitor = body(Some("share"));
        assert!(visitor.contains("home") && !visitor.contains("<script"), "{visitor}");
    }

    fn write(method: &str, uri: &str) -> DbWrite {
        DbWrite { site: "s".into(), method: method.into(), uri: uri.into(), status: 200, action: String::new(), referer: String::new(), livewire: None }
    }

    #[test]
    fn which_writes_reload() {
        assert!(write("POST", "/wp-admin/post.php").should_reload());
        assert!(write("put", "/wp-json/wp/v2/posts/5").should_reload());
        assert!(!write("GET", "/wp-admin/post.php").should_reload());
        assert!(!DbWrite { status: 422, ..write("POST", "/save") }.should_reload(), "a failed write saved nothing");
        for no in ["/wp-login.php", "/logout/", "/wp-cron.php?doing=1", "/telescope/requests", "/_debugbar/open", "/__envkit/live-reload/db-change", "/wp-json/wp/v2/posts/5/autosaves", "/?rest_route=%2Fwp%2Fv2%2Fposts%2F5%2Fautosaves", "/wp-json/wp-site-health/v1/tests"] {
            assert!(!write("POST", no).should_reload(), "{no}");
        }
        assert!(!DbWrite { action: "Heartbeat".into(), ..write("POST", "/wp-admin/admin-ajax.php") }.should_reload());
        assert!(DbWrite { action: "save-widget".into(), ..write("POST", "/wp-admin/admin-ajax.php") }.should_reload());
        assert!(!DbWrite { livewire: Some(vec!["$refresh".into(), "$set".into()]), ..write("POST", "/livewire/update") }.should_reload());
        assert!(DbWrite { livewire: Some(vec!["$set".into(), "save".into()]), ..write("POST", "/livewire/update") }.should_reload());
        assert_eq!(referer_page("https://Shop.test:443/wp-admin/post.php?post=5#x").as_deref(), Some("https://shop.test/wp-admin/post.php"));
        assert_eq!(referer_page("http://a.test:8080").as_deref(), Some("http://a.test:8080/"));
        assert_eq!(referer_page("javascript:alert(1)"), None);
        let parsed = DbWrite::parse(&serde_json::json!({ "site": "s", "method": "POST", "uri": "/x", "status": 201, "livewire": ["save"] })).unwrap();
        assert_eq!((parsed.status, parsed.livewire), (201, Some(vec!["save".to_string()])));
        assert!(DbWrite::parse(&serde_json::json!({ "method": "POST" })).is_none() && DbWrite::parse(&serde_json::json!([1])).is_none());
    }

    async fn read_until(s: &mut tokio::net::TcpStream, want: &str, secs: u64) -> String {
        let mut got = String::new();
        let mut buf = [0u8; 1024];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
        while !got.contains(want) && tokio::time::Instant::now() < deadline {
            if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(300), s.read(&mut buf)).await {
                if n == 0 {
                    break;
                }
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        }
        got
    }

    async fn post(port: u16, token: &str, body: &str) -> String {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!("POST /db-change HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nx-envkit-token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        s.write_all(req.as_bytes()).await.unwrap();
        read_until(&mut s, "\r\n\r\n", 3).await
    }

    /// A manager listening on a free port. Another test can take a port between the probe and the
    /// bind, so a port in use is retried with a new one.
    fn started(data: &DataDir, site: &Site) -> (Manager, u16) {
        for _ in 0..10 {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let m = Manager::new(port, data.clone());
            match m.sync(std::slice::from_ref(site)) {
                Ok(()) => return (m, port),
                Err(e) if e.contains("another program is using it") => continue,
                Err(e) => panic!("{e}"),
            }
        }
        panic!("no free port for the live-reload listener");
    }

    #[tokio::test]
    async fn a_dashboard_save_reloads_the_other_tabs() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let root = d.path().join("site");
        std::fs::create_dir_all(&root).unwrap();
        let site = Site { name: "wp".into(), root, live_reload: Some(Setting { enabled: true, database: true, ..Default::default() }), ..Default::default() };
        write_files(&data, std::slice::from_ref(&site)).unwrap();
        let tok = token(&data);
        assert!(std::fs::read_to_string(dir(&data).join("db.php")).unwrap().contains(&tok));
        let (m, port) = started(&data, &site);
        let mut tab = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        tab.write_all(b"GET /events?site=wp HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        read_until(&mut tab, "retry: 1000", 3).await;
        let body = r#"{"site":"wp","method":"POST","uri":"/wp-admin/post.php","status":302,"action":"","referer":"https://wp.test/wp-admin/post.php?post=1","livewire":null}"#;
        assert!(post(port, "wrong", body).await.starts_with("HTTP/1.1 403"));
        assert!(post(port, &tok, r#"{"site":"wp","method":"POST","uri":"/wp-login.php","status":200}"#).await.starts_with("HTTP/1.1 204"));
        assert!(post(port, &tok, body).await.starts_with("HTTP/1.1 204"));
        let got = read_until(&mut tab, "event: db-change", 4).await;
        assert!(got.contains(r#"event: db-change
data: {"pages":["https://wp.test/wp-admin/post.php"],"site":"wp"}"#) || got.contains(r#"data: {"site":"wp","pages":["https://wp.test/wp-admin/post.php"]}"#), "{got}");
        // Off: the same save reloads nothing.
        let off = Site { live_reload: Some(Setting { enabled: true, database: false, ..Default::default() }), ..site };
        m.sync(std::slice::from_ref(&off)).unwrap();
        post(port, &tok, body).await;
        assert!(!read_until(&mut tab, "event: db-change", 2).await.contains("db-change"));
        m.sync(&[]).unwrap();
    }

    #[tokio::test]
    async fn events_reach_the_page_after_a_save() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().to_path_buf();
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        let site = Site { name: "app".into(), root: root.clone(), live_reload: Some(Setting { enabled: true, database: false, ..Default::default() }), ..Default::default() };
        let (m, port) = started(&DataDir::new(root.join(".envkit-test-data")), &site);
        assert_eq!(m.status(&site), "watching");
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(b"GET /events?site=app HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
        let mut got = String::new();
        let mut buf = [0u8; 1024];
        let n = s.read(&mut buf).await.unwrap();
        got.push_str(&String::from_utf8_lossy(&buf[..n]));
        assert!(got.contains("text/event-stream"), "{got}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(root.join("vendor/ignored.php"), "x").unwrap();
        std::fs::write(root.join("index.php"), "x").unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !got.contains("event: reload") && tokio::time::Instant::now() < deadline {
            if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(500), s.read(&mut buf)).await {
                got.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
        }
        assert!(got.contains("event: reload\ndata: {\"site\":\"app\"}"), "{got}");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/hot"), "http://localhost:5173").unwrap();
        assert_eq!(m.status(&site), "vite");
        m.sync(&[]).unwrap();
        assert!(!m.running());
        let mut free = false;
        for _ in 0..50 {
            if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                free = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(free, "the port is free again");
    }
}
