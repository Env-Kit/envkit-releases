//! The always-on local site-wake listener (Electron's engine/sleep/wake-server.ts). An asleep
//! site's sleep page (served by the web server at https://<site>.<tld>) calls it to wake the
//! site and polls it for progress. Bound to 127.0.0.1 only, loopback-checked, Host-checked
//! (DNS rebinding) and gated by a per-site HMAC token rendered into that site's sleep page, so
//! one site's page can never wake another.
//!
//! Mixed content: the https sleep page fetches http://127.0.0.1:<port>. Browsers treat
//! http://127.0.0.1 as potentially trustworthy, so that fetch is allowed without TLS (Chrome
//! also sends a Private Network Access preflight, answered below).
//!
//! `<data>/wake.json` holds `{port, secret}` (0600), the same file the Electron app writes: the
//! sleep page renderer reads the token and the URL from it, so a render before the listener
//! binds (or in a process that never binds, like the CLI) still embeds them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::base::paths::DataDir;
use crate::Engine;

pub const PREFERRED_PORT: u16 = 47700;
const BODY_LIMIT: usize = 4 * 1024;
const SITE_NAME_MAX: usize = 200;
/// shared/site-sleep-rules.ts WAKE_MINUTES: "Wake for 1 hour".
pub const WAKE_MINUTES: u64 = 60;

/// The ports this process's listeners hold. migration::electron_running uses them to tell
/// this build's own listener from the Electron app's in a shared (adopted) data folder.
static LIVE_PORTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

pub fn holds_port(port: u16) -> bool {
    LIVE_PORTS.lock().map(|p| p.contains(&port)).unwrap_or(false)
}

/// getWakeConfigPath: `<data>/wake.json`.
pub fn config_path(data: &DataDir) -> PathBuf {
    data.root().join("wake.json")
}

fn read_persisted(file: &Path) -> Map<String, Value> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

/// writePersisted: `JSON.stringify(data, null, 2)`, atomic, 0600 (a truncated file would
/// regenerate the secret and break every rendered sleep page).
fn write_persisted(file: &Path, port: Option<u64>, secret: &str) -> Result<(), String> {
    let mut m = Map::new();
    if let Some(p) = port {
        m.insert("port".into(), json!(p));
    }
    m.insert("secret".into(), json!(secret));
    let text = serde_json::to_string_pretty(&Value::Object(m)).map_err(|e| e.to_string())?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    crate::base::atomic::write_atomic(file, text.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn is_secret(v: &str) -> bool {
    v.len() == 64 && v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn persisted_port(m: &Map<String, Value>) -> Option<u64> {
    m.get("port").and_then(Value::as_u64).filter(|p| *p > 0 && *p <= 65535)
}

/// The persisted HMAC secret, generated and persisted on first use (works before the
/// listener binds). A missing or malformed one is replaced, keeping the port.
pub fn secret(data: &DataDir) -> String {
    let file = config_path(data);
    let persisted = read_persisted(&file);
    if let Some(s) = persisted.get("secret").and_then(Value::as_str).filter(|s| is_secret(s)) {
        return s.to_string();
    }
    let mut bytes = [0u8; 32];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes);
    let s = hex(&bytes);
    if let Err(e) = write_persisted(&file, persisted.get("port").and_then(Value::as_u64), &s) {
        tracing::warn!("wake.json: {e}");
    }
    s
}

/// wakeTokenFor: HMAC-SHA256(secret, site) as hex (the secret's hex text is the key).
pub fn token_with(secret: &str, site: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
    hex(ring::hmac::sign(&key, site.as_bytes()).as_ref())
}

pub fn token_for(data: &DataDir, site: &str) -> String {
    token_with(&secret(data), site)
}

/// wakeEndpoint: the listener's base URL (it persists its port when it binds; a render before
/// that uses the last one).
pub fn endpoint(data: &DataDir) -> Option<String> {
    let port = persisted_port(&read_persisted(&config_path(data)))?;
    Some(format!("http://127.0.0.1:{port}"))
}

/// The constant-time compare (crypto.timingSafeEqual after the length check).
fn token_valid(secret: &str, site: &str, token: Option<&str>) -> bool {
    let Some(given) = token else { return false };
    let expected = token_with(secret, site);
    given.len() == expected.len() && given.bytes().zip(expected.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn valid_site_name(v: &str) -> bool {
    !v.is_empty() && v.chars().count() <= SITE_NAME_MAX
}

// ── wake progress ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub enum Wake {
    Waking { step: Option<String> },
    Awake,
    Failed { error: Option<String> },
}

#[derive(Clone)]
struct Entry {
    gen: u64,
    wake: Wake,
}

/// In-memory wake progress per site; the site registry is the truth for asleep/awake.
#[derive(Default)]
pub struct WakeStates {
    map: Mutex<HashMap<String, Entry>>,
    next: Mutex<u64>,
}

impl WakeStates {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// clearWakeState: forget a site's failed wake (the site was woken through any path). A wake
    /// still in progress is kept.
    pub fn clear_failed(&self, site: &str) {
        let mut m = self.lock();
        if matches!(m.get(site), Some(Entry { wake: Wake::Failed { .. }, .. })) {
            m.remove(site);
        }
    }

    fn get(&self, site: &str) -> Option<Wake> {
        self.lock().get(site).map(|e| e.wake.clone())
    }

    fn begin(&self, site: &str) -> u64 {
        let gen = {
            let mut n = self.next.lock().unwrap_or_else(|e| e.into_inner());
            *n += 1;
            *n
        };
        self.lock().insert(site.to_string(), Entry { gen, wake: Wake::Waking { step: None } });
        gen
    }

    /// Sets `wake` only while the entry is still the one `gen` started (`wakes.get(site) === entry`).
    fn set_if(&self, site: &str, gen: u64, wake: Wake) {
        let mut m = self.lock();
        if m.get(site).is_some_and(|e| e.gen == gen) {
            m.insert(site.to_string(), Entry { gen, wake });
        }
    }

    fn step(&self, site: &str, gen: u64, label: &str) {
        let mut m = self.lock();
        if let Some(e) = m.get_mut(site).filter(|e| e.gen == gen) {
            if let Wake::Waking { step } = &mut e.wake {
                *step = Some(label.to_string());
            }
        }
    }

    pub fn clear(&self) {
        self.lock().clear();
    }
}

/// statusOf: waking (with its step), then a failed wake (it may have cleared `asleep` before a
/// sync threw), then the registry's asleep/awake.
fn status_of(states: &WakeStates, site: &str, asleep: bool) -> Map<String, Value> {
    let mut m = Map::new();
    match states.get(site) {
        Some(Wake::Waking { step }) => {
            m.insert("state".into(), json!("waking"));
            if let Some(s) = step.filter(|s| !s.is_empty()) {
                m.insert("step".into(), json!(s));
            }
        }
        Some(Wake::Failed { error }) => {
            m.insert("state".into(), json!("failed"));
            if let Some(e) = error.filter(|e| !e.is_empty()) {
                m.insert("error".into(), json!(e));
            }
        }
        _ if !asleep => {
            m.insert("state".into(), json!("awake"));
        }
        _ => {
            m.insert("state".into(), json!("asleep"));
        }
    }
    m
}

// ── HTTP ──────────────────────────────────────────────────────────────────────

pub struct Server {
    pub port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
        if let Ok(mut p) = LIVE_PORTS.lock() {
            p.retain(|x| *x != self.port);
        }
    }
}

/// A wake's progress callback (the label of each phase).
pub type StepFn = Arc<dyn Fn(&str) + Send + Sync>;

/// The site's hostnames (CORS allowlist) and whether it is asleep; None = unknown site.
pub type Lookup = Arc<dyn Fn(&str) -> Option<(Vec<String>, bool)> + Send + Sync>;
/// Starts a wake; reports each step label through the callback. Err = the wake failed.
pub type WakeFn = Arc<dyn Fn(String, Option<u64>, StepFn) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send>> + Send + Sync>;

struct Ctx {
    port: u16,
    secret: String,
    states: Arc<WakeStates>,
    lookup: Lookup,
    wake: WakeFn,
}

/// startWakeServer: the persisted port, else 47700, else the next free of 25 (else an
/// ephemeral one), then `{port, secret}` persisted. `port` is a test hook. Needs a runtime.
pub fn start(data: &DataDir, states: Arc<WakeStates>, lookup: Lookup, wake: WakeFn, port: Option<u16>) -> Result<Server, String> {
    let key = secret(data);
    let file = config_path(data);
    let preferred = persisted_port(&read_persisted(&file)).and_then(|p| u16::try_from(p).ok()).unwrap_or(PREFERRED_PORT);
    let listener = match port {
        Some(p) => std::net::TcpListener::bind(("127.0.0.1", p)),
        None => (preferred..preferred.saturating_add(25)).find_map(|p| std::net::TcpListener::bind(("127.0.0.1", p)).ok()).map_or_else(|| std::net::TcpListener::bind(("127.0.0.1", 0)), Ok),
    }
    .map_err(|e| format!("site-wake listener: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let listener = tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
    write_persisted(&file, Some(u64::from(port)), &key)?;
    if let Ok(mut p) = LIVE_PORTS.lock() {
        p.push(port);
    }
    let ctx = Arc::new(Ctx { port, secret: key, states, lookup, wake });
    let task = tokio::spawn(async move {
        while let Ok((stream, peer)) = listener.accept().await {
            let ctx = ctx.clone();
            tokio::spawn(async move {
                // headersTimeout 10 s / requestTimeout 15 s.
                let _ = tokio::time::timeout(Duration::from_secs(15), handle(stream, peer, ctx)).await;
            });
        }
    });
    Ok(Server { port, task })
}

struct Response {
    status: u16,
    body: Option<Value>,
    headers: Vec<(String, String)>,
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    }
}

fn json_res(status: u16, body: Value, headers: Vec<(String, String)>) -> Response {
    Response { status, body: Some(body), headers }
}

fn err(status: u16, msg: &str, headers: Vec<(String, String)>) -> Response {
    json_res(status, json!({ "ok": false, "error": msg }), headers)
}

async fn write_response(stream: &mut tokio::net::TcpStream, r: Response) {
    let mut head = format!("HTTP/1.1 {} {}\r\n", r.status, reason(r.status));
    let body = r.body.map(|b| b.to_string()).unwrap_or_default();
    if r.status != 204 {
        head.push_str("content-type: application/json\r\ncache-control: no-store\r\n");
    }
    for (k, v) in &r.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!("content-length: {}\r\nconnection: close\r\n\r\n", body.len()));
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// URLSearchParams.get: the first value of `key`, `+` as a space, percent-decoded.
fn query_get(query: &str, key: &str) -> Option<String> {
    query.split('&').filter(|p| !p.is_empty()).find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (pct_decode(k) == key).then(|| pct_decode(v))
    })
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match h {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The hostname of an http(s) origin (`https://shop.test:8443` → `shop.test`), lowercased.
fn origin_hostname(origin: &str) -> Option<String> {
    let rest = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        format!("[{}]", v6.split(']').next().unwrap_or(""))
    } else {
        host_port.split(':').next().unwrap_or("").to_string()
    };
    (!host.is_empty()).then(|| host.to_lowercase())
}

/// corsHeaders: only for an Origin whose hostname is one of the site's own hostnames; the
/// Private Network Access header only on a preflight that asks for it.
fn cors_headers(headers: &HashMap<String, String>, lookup: &Lookup, site: Option<&str>, preflight: bool) -> Vec<(String, String)> {
    let (Some(site), Some(origin)) = (site, headers.get("origin")) else { return vec![] };
    let Some((hostnames, _)) = lookup(site) else { return vec![] };
    let Some(host) = origin_hostname(origin) else { return vec![] };
    if !hostnames.iter().any(|h| h.to_lowercase() == host) {
        return vec![];
    }
    let mut out = vec![
        ("Access-Control-Allow-Origin".to_string(), origin.clone()),
        ("Vary".to_string(), "Origin".to_string()),
        ("Access-Control-Allow-Headers".to_string(), "content-type".to_string()),
        ("Access-Control-Allow-Methods".to_string(), "GET, POST, OPTIONS".to_string()),
    ];
    if preflight && headers.get("access-control-request-private-network").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        out.push(("Access-Control-Allow-Private-Network".to_string(), "true".to_string()));
    }
    out
}

fn is_loopback(peer: &std::net::SocketAddr) -> bool {
    match peer.ip() {
        std::net::IpAddr::V4(v4) => v4 == std::net::Ipv4Addr::LOCALHOST,
        std::net::IpAddr::V6(v6) => v6 == std::net::Ipv6Addr::LOCALHOST || v6.to_ipv4_mapped() == Some(std::net::Ipv4Addr::LOCALHOST),
    }
}

async fn handle(mut stream: tokio::net::TcpStream, peer: std::net::SocketAddr, ctx: Arc<Ctx>) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await else { return };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > 32 * 1024 {
            return;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let first: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
    let method = first.first().copied().unwrap_or("").to_string();
    let target = first.get(1).copied().unwrap_or("/").to_string();
    let headers: HashMap<String, String> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    let body_start = buf[head_end..].to_vec();
    let r = respond(&mut stream, &ctx, peer, &method, &target, &headers, body_start).await;
    write_response(&mut stream, r).await;
}

async fn respond(stream: &mut tokio::net::TcpStream, ctx: &Ctx, peer: std::net::SocketAddr, method: &str, target: &str, headers: &HashMap<String, String>, body_start: Vec<u8>) -> Response {
    // Defence in depth: we bind 127.0.0.1, but never serve a non-loopback peer, and the Host
    // must name this listener (blocks DNS-rebinding pages that resolve their own name here).
    let host = headers.get("host").map(|h| h.to_lowercase()).unwrap_or_default();
    if !is_loopback(&peer) || (host != format!("127.0.0.1:{}", ctx.port) && host != format!("localhost:{}", ctx.port)) {
        return err(403, "forbidden", vec![]);
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let site_q = query_get(query, "site").filter(|s| valid_site_name(s));
    match (method, path) {
        ("OPTIONS", "/wake" | "/status") => Response { status: 204, body: None, headers: cors_headers(headers, &ctx.lookup, site_q.as_deref(), true) },
        ("POST", "/wake") => handle_wake(stream, ctx, headers, body_start).await,
        ("GET", "/status") => {
            let cors = cors_headers(headers, &ctx.lookup, site_q.as_deref(), false);
            let Some(site) = site_q else { return err(400, "site required", cors) };
            if !token_valid(&ctx.secret, &site, query_get(query, "token").as_deref()) {
                return err(403, "forbidden", cors);
            }
            let Some((_, asleep)) = (ctx.lookup)(&site) else { return err(404, "unknown site", cors) };
            json_res(200, Value::Object(status_of(&ctx.states, &site, asleep)), cors)
        }
        _ => err(404, "not found", vec![]),
    }
}

async fn read_body(stream: &mut tokio::net::TcpStream, headers: &HashMap<String, String>, mut body: Vec<u8>) -> Result<Vec<u8>, bool> {
    let declared = headers.get("content-length").and_then(|l| l.trim().parse::<usize>().ok());
    if declared.is_some_and(|d| d > BODY_LIMIT) {
        return Err(true);
    }
    let want = declared.unwrap_or(0);
    let mut chunk = [0u8; 4096];
    while body.len() < want {
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await else { return Err(false) };
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
        if body.len() > BODY_LIMIT {
            return Err(true);
        }
    }
    body.truncate(want);
    Ok(body)
}

async fn handle_wake(stream: &mut tokio::net::TcpStream, ctx: &Ctx, headers: &HashMap<String, String>, body_start: Vec<u8>) -> Response {
    let body = match read_body(stream, headers, body_start).await {
        Ok(b) => b,
        Err(true) => return err(413, "payload too large", vec![("connection".into(), "close".into())]),
        Err(false) => return err(400, "invalid JSON", vec![]),
    };
    let body = match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Object(m)) => m,
        _ => return err(400, "invalid JSON", vec![]),
    };
    let site = body.get("site").and_then(Value::as_str).filter(|s| valid_site_name(s)).map(str::to_string);
    let cors = cors_headers(headers, &ctx.lookup, site.as_deref(), false);
    let Some(site) = site else { return err(400, "site required", cors) };
    if !token_valid(&ctx.secret, &site, body.get("token").and_then(Value::as_str)) {
        return err(403, "forbidden", cors);
    }
    let Some((_, asleep)) = (ctx.lookup)(&site) else { return err(404, "unknown site", cors) };
    let minutes = match body.get("minutes") {
        None => None,
        Some(v) if v.as_f64() == Some(WAKE_MINUTES as f64) => Some(WAKE_MINUTES),
        Some(_) => return err(400, &format!("minutes must be {WAKE_MINUTES}"), cors),
    };
    // Already waking: accept without a second wake. Awake: nothing to do, unless the last wake
    // failed (it may have cleared asleep): retry it.
    let prev = ctx.states.get(&site);
    if !matches!(prev, Some(Wake::Waking { .. })) && (asleep || matches!(prev, Some(Wake::Failed { .. }))) {
        start_wake(ctx, &site, minutes);
    }
    let mut out = Map::new();
    out.insert("ok".into(), json!(true));
    out.extend(status_of(&ctx.states, &site, asleep));
    json_res(202, Value::Object(out), cors)
}

fn start_wake(ctx: &Ctx, site: &str, minutes: Option<u64>) {
    let gen = ctx.states.begin(site);
    let states = ctx.states.clone();
    let name = site.to_string();
    let on_step: StepFn = {
        let (states, name) = (states.clone(), name.clone());
        Arc::new(move |label: &str| states.step(&name, gen, label))
    };
    let fut = (ctx.wake)(name.clone(), minutes, on_step);
    tokio::spawn(async move {
        match fut.await {
            Ok(()) => states.set_if(&name, gen, Wake::Awake),
            Err(e) => {
                // warn, never error: the page shows the failure; telemetry needn't.
                tracing::warn!("wake {name} from the sleep page failed: {e}");
                states.set_if(&name, gen, Wake::Failed { error: Some(e) });
            }
        }
    });
}

/// Starts the listener for `engine` (main/index.ts: the engine's wakeSite as the handler, the
/// site's hostname + aliases and `asleep` as the lookup).
pub fn start_for(engine: &Arc<Engine>, port: Option<u16>) -> Result<Server, String> {
    let weak: Weak<Engine> = Arc::downgrade(engine);
    let lookup: Lookup = {
        let weak = weak.clone();
        Arc::new(move |name: &str| {
            let engine = weak.upgrade()?;
            let cfg = engine.config.get();
            let site = cfg.sites.iter().find(|s| s.name == name)?;
            Some((site.hostnames(&cfg.tld), site.asleep))
        })
    };
    let wake: WakeFn = Arc::new(move |name: String, minutes: Option<u64>, on_step: StepFn| {
        let weak = weak.clone();
        Box::pin(async move {
            let engine = weak.upgrade().ok_or("Wake is not available yet")?;
            engine.wake_site_steps(&name, minutes, Some(on_step)).await.map(|_| ())
        })
    });
    start(&engine.data, engine.wake_states.clone(), lookup, wake, port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn token_is_hmac_sha256_of_the_site_keyed_by_the_hex_secret() {
        // crypto.createHmac('sha256', 'a'.repeat(64)).update('shop').digest('hex')
        let s = "a".repeat(64);
        let t = token_with(&s, "shop");
        assert_eq!(t.len(), 64);
        assert_ne!(t, token_with(&s, "shop2"));
        assert!(token_valid(&s, "shop", Some(&t)));
        assert!(!token_valid(&s, "other", Some(&t)));
        assert!(!token_valid(&s, "shop", Some(&t[..63])));
        assert!(!token_valid(&s, "shop", None));
    }

    #[test]
    fn secret_is_persisted_and_kept() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let s = secret(&data);
        assert!(is_secret(&s));
        assert_eq!(secret(&data), s);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(config_path(&data)).unwrap()).unwrap();
        assert_eq!(v["secret"], s);
        // A port already there is kept when the secret is (re)made.
        std::fs::write(config_path(&data), "{\n  \"port\": 47701,\n  \"secret\": \"bad\"\n}").unwrap();
        let s2 = secret(&data);
        assert!(is_secret(&s2) && s2 != s);
        let text = std::fs::read_to_string(config_path(&data)).unwrap();
        assert!(text.starts_with("{\n  \"port\": 47701,\n  \"secret\": \""), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(config_path(&data)).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn query_decoding_and_origin_hostnames() {
        assert_eq!(query_get("site=my%20shop&token=ab", "site").as_deref(), Some("my shop"));
        assert_eq!(query_get("site=a+b", "site").as_deref(), Some("a b"));
        assert_eq!(query_get("token=x&site=s", "site").as_deref(), Some("s"));
        assert_eq!(query_get("x=1", "site"), None);
        assert_eq!(query_get("site=%zz", "site").as_deref(), Some("%zz"));
        assert_eq!(origin_hostname("https://Shop.test:8443").as_deref(), Some("shop.test"));
        assert_eq!(origin_hostname("http://a.test").as_deref(), Some("a.test"));
        assert_eq!(origin_hostname("ftp://a.test"), None);
        assert_eq!(origin_hostname("null"), None);
    }

    fn lookup_of(hosts: &'static [&'static str]) -> Lookup {
        Arc::new(move |n: &str| (n == "shop").then(|| (hosts.iter().map(|h| h.to_string()).collect(), true)))
    }

    #[test]
    fn cors_only_for_the_sites_own_hostnames_and_pna_only_on_preflight() {
        let l = lookup_of(&["shop.test", "www.shop.test"]);
        let mut h = HashMap::new();
        h.insert("origin".to_string(), "https://www.shop.test".to_string());
        h.insert("access-control-request-private-network".to_string(), "true".to_string());
        let c = cors_headers(&h, &l, Some("shop"), true);
        assert!(c.contains(&("Access-Control-Allow-Origin".into(), "https://www.shop.test".into())));
        assert!(c.contains(&("Access-Control-Allow-Private-Network".into(), "true".into())));
        assert!(!cors_headers(&h, &l, Some("shop"), false).iter().any(|(k, _)| k == "Access-Control-Allow-Private-Network"));
        h.insert("origin".to_string(), "https://evil.test".to_string());
        assert!(cors_headers(&h, &l, Some("shop"), true).is_empty());
        assert!(cors_headers(&h, &l, Some("nope"), true).is_empty());
        assert!(cors_headers(&HashMap::new(), &l, Some("shop"), true).is_empty());
    }

    #[test]
    fn status_reports_waking_failed_then_the_registry() {
        let s = WakeStates::default();
        assert_eq!(Value::Object(status_of(&s, "a", true)), json!({ "state": "asleep" }));
        assert_eq!(Value::Object(status_of(&s, "a", false)), json!({ "state": "awake" }));
        let g = s.begin("a");
        s.step("a", g, "Octane");
        assert_eq!(Value::Object(status_of(&s, "a", false)), json!({ "state": "waking", "step": "Octane" }));
        s.set_if("a", g, Wake::Failed { error: Some("boom".into()) });
        assert_eq!(Value::Object(status_of(&s, "a", false)), json!({ "state": "failed", "error": "boom" }));
        // A stale wake's result never overwrites a newer one.
        let g2 = s.begin("a");
        s.set_if("a", g, Wake::Awake);
        assert_eq!(s.get("a"), Some(Wake::Waking { step: None }));
        s.clear_failed("a");
        assert_eq!(s.get("a"), Some(Wake::Waking { step: None }));
        s.set_if("a", g2, Wake::Failed { error: None });
        s.clear_failed("a");
        assert_eq!(s.get("a"), None);
    }

    async fn http(port: u16, raw: String) -> String {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(raw.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn listener_checks_host_token_body_limit_and_wakes_once() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let states = Arc::new(WakeStates::default());
        let asleep = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let lookup: Lookup = {
            let asleep = asleep.clone();
            Arc::new(move |n: &str| (n == "shop" || n == "blog").then(|| (vec![format!("{n}.test")], asleep.load(Ordering::SeqCst))))
        };
        let (tx, rx) = tokio::sync::watch::channel(false);
        let wake: WakeFn = {
            let (asleep, calls) = (asleep.clone(), calls.clone());
            Arc::new(move |_n, _m, step| {
                let (asleep, calls, mut rx) = (asleep.clone(), calls.clone(), rx.clone());
                calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    step("Dev server");
                    let _ = rx.wait_for(|v| *v).await;
                    asleep.store(false, Ordering::SeqCst);
                    Ok(())
                })
            })
        };
        let srv = start(&data, states, lookup, wake, Some(0)).unwrap();
        let p = srv.port;
        assert_eq!(endpoint(&data), Some(format!("http://127.0.0.1:{p}")));
        let tok = token_for(&data, "shop");
        let get = |path: String, host: String| format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: https://shop.test\r\n\r\n");
        // A foreign Host (DNS rebinding) is refused without CORS headers.
        let r = http(p, get(format!("/status?site=shop&token={tok}"), "evil.test".into())).await;
        assert!(r.starts_with("HTTP/1.1 403") && !r.contains("Access-Control"), "{r}");
        // Wrong token / another site's token.
        let r = http(p, get("/status?site=shop&token=00".into(), format!("127.0.0.1:{p}"))).await;
        assert!(r.starts_with("HTTP/1.1 403") && r.contains("\"forbidden\""), "{r}");
        let other = token_for(&data, "blog");
        let r = http(p, get(format!("/status?site=shop&token={other}"), format!("localhost:{p}"))).await;
        assert!(r.starts_with("HTTP/1.1 403"), "{r}");
        let r = http(p, get(format!("/status?site=shop&token={tok}"), format!("127.0.0.1:{p}"))).await;
        assert!(r.starts_with("HTTP/1.1 200") && r.ends_with("{\"state\":\"asleep\"}") && r.contains("Access-Control-Allow-Origin: https://shop.test"), "{r}");
        // Preflight.
        let r = http(p, format!("OPTIONS /wake?site=shop HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: https://shop.test\r\nAccess-Control-Request-Private-Network: true\r\n\r\n")).await;
        assert!(r.starts_with("HTTP/1.1 204") && r.contains("Access-Control-Allow-Private-Network: true"), "{r}");
        // Body over 4 KB.
        let r = http(p, format!("POST /wake HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nContent-Length: 5000\r\n\r\n")).await;
        assert!(r.starts_with("HTTP/1.1 413") && r.contains("payload too large"), "{r}");
        let post = |body: String| format!("POST /wake?site=shop HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: https://shop.test\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        let r = http(p, post("not json".into())).await;
        assert!(r.starts_with("HTTP/1.1 400") && r.contains("invalid JSON"), "{r}");
        let r = http(p, post(json!({ "site": "shop", "token": tok, "minutes": 5 }).to_string())).await;
        assert!(r.starts_with("HTTP/1.1 400") && r.contains("minutes must be 60"), "{r}");
        let r = http(p, post(json!({ "site": "shop", "token": tok, "minutes": 60 }).to_string())).await;
        assert!(r.starts_with("HTTP/1.1 202") && r.contains("\"ok\":true,\"state\":\"waking\""), "{r}");
        // A second POST while waking starts no second wake.
        let r = http(p, post(json!({ "site": "shop", "token": tok }).to_string())).await;
        assert!(r.starts_with("HTTP/1.1 202"), "{r}");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let r = http(p, get(format!("/status?site=shop&token={tok}"), format!("127.0.0.1:{p}"))).await;
        assert!(r.ends_with("{\"state\":\"waking\",\"step\":\"Dev server\"}"), "{r}");
        tx.send(true).unwrap();
        for _ in 0..50 {
            let r = http(p, get(format!("/status?site=shop&token={tok}"), format!("127.0.0.1:{p}"))).await;
            if r.ends_with("{\"state\":\"awake\"}") {
                assert!(holds_port(p));
                // Our own listener in wake.json is not "the Electron app is running".
                assert!(!crate::app::migration::electron_running(d.path(), Duration::from_millis(500)));
                drop(srv);
                assert!(!holds_port(p));
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never awake");
    }
}
