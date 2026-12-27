//! Databases → ER diagram → Open in browser: a small static HTTP server that serves the bundled
//! "SQL to ER Diagram" tool (`ui/public/erd/`, MIT, embedded in this binary: a shipped
//! Tauri app keeps its renderer inside the executable, not on disk) to the user's own browser.
//!
//! - Bound to 127.0.0.1 only, started on first use. Port 47830 when it is free, so the browser's
//!   localStorage for the origin (the tool's "My diagrams", table positions) survives between
//!   uses; otherwise any free port.
//! - The schema never goes in the opened URL (a long URL breaks Windows' URL openers): it is
//!   registered under a random 128-bit token and the browser opens `/open/<token>`. That page
//!   runs `envkit-open.js` (erd_open.js), which fetches `/open/<token>/data` once (the token is
//!   spent there, not on the page, so a prefetch can't burn it), keeps the database's own entry
//!   in "My diagrams" (the in-app dialog's prepareErdStore) and moves to `/index.html#s=<payload>`.
//!   Tokens live 10 minutes, at most 32 at a time.
//! - GET and HEAD only; the Host header must be 127.0.0.1:<port> or localhost:<port> (DNS
//!   rebinding); files are looked up by exact name in the embedded table (no traversal, no
//!   listing); every answer has `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY` and
//!   `Cross-Origin-Resource-Policy: same-origin` (the tool's own CSP is a meta tag, which can't
//!   stop framing).

use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The port tried first (see the module comment).
pub const PREFERRED_PORT: u16 = 47830;
const TOKEN_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_TOKENS: usize = 32;
const MAX_HEAD: usize = 16 * 1024;
const CONN_TIMEOUT: Duration = Duration::from_secs(15);

macro_rules! erd_file {
    ($name:literal) => {
        ($name, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/public/erd/", $name)) as &[u8])
    };
}

/// The tool's files, by the path they are served at. A test checks this matches the folder.
pub const FILES: &[(&str, &[u8])] = &[
    erd_file!("index.html"),
    erd_file!("icon.svg"),
    erd_file!("LICENSE.txt"),
    erd_file!("NOTICE.txt"),
    erd_file!("assets/index-CYXPjfYM.js"),
    erd_file!("assets/index-Clp86Zec.css"),
    erd_file!("assets/straight-worker-BfkfQjBp.js"),
];

const OPEN_JS: &[u8] = include_bytes!("erd_open.js");

const OPEN_PAGE: &str = "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>ER diagram · EnvKit</title></head>\n<body style=\"font:14px system-ui,sans-serif;margin:2rem;color:#555\"><p id=\"msg\">Opening the ER diagram…</p><script src=\"/envkit-open.js\"></script></body></html>\n";

const OPEN_PAGE_CSP: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

pub struct ErdServer {
    port: u16,
    tokens: Mutex<VecDeque<(String, Instant, Value)>>,
}

static SERVER: tokio::sync::OnceCell<Arc<ErdServer>> = tokio::sync::OnceCell::const_new();

/// Registers one diagram (`{sql, dialect, key, name, theme}`) with the server (started on first
/// use) and returns the URL that opens it in a browser.
pub async fn open(data: Value) -> Result<String, String> {
    // Tests move it (ENVKIT_ERD_PORT), as every other fixed port, so a test daemon never takes
    // the real app's port.
    let preferred = std::env::var("ENVKIT_ERD_PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(PREFERRED_PORT);
    let server = SERVER.get_or_try_init(|| async { ErdServer::start(preferred).map_err(|e| format!("couldn't start the ER diagram server: {e}")) }).await?;
    let token = server.register(data)?;
    Ok(server.open_url(&token))
}

/// A listener on 127.0.0.1:`port` that nothing else holds (on any address), else on a free port.
fn bind(preferred: u16) -> std::io::Result<std::net::TcpListener> {
    if preferred != 0 && !crate::base::process::port_in_use(preferred) {
        if let Ok(l) = bind_exact(preferred) {
            return Ok(l);
        }
    }
    bind_exact(0)
}

/// Without SO_REUSEADDR (std sets it on unix): a 127.0.0.1 bind then fails on macOS while
/// another process holds the port on the wildcard address.
fn bind_exact(port: u16) -> std::io::Result<std::net::TcpListener> {
    use socket2::{Domain, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    s.bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)).into())?;
    s.listen(64)?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

impl ErdServer {
    /// Binds and starts serving on the current tokio runtime.
    pub fn start(preferred: u16) -> std::io::Result<Arc<Self>> {
        let listener = TcpListener::from_std(bind(preferred)?)?;
        let port = listener.local_addr()?.port();
        let server = Arc::new(Self { port, tokens: Mutex::new(VecDeque::new()) });
        let me = server.clone();
        tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((conn, _)) => {
                        let me = me.clone();
                        tokio::spawn(async move {
                            let _ = tokio::time::timeout(CONN_TIMEOUT, me.serve(conn)).await;
                        });
                    }
                    Err(e) => {
                        tracing::warn!("erd server accept: {e}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        });
        Ok(server)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn open_url(&self, token: &str) -> String {
        format!("http://127.0.0.1:{}/open/{token}", self.port)
    }

    /// Keeps `data` under a new token; expired tokens go, and the oldest go past MAX_TOKENS.
    pub fn register(&self, data: Value) -> Result<String, String> {
        let mut bytes = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).map_err(|_| "no random source".to_string())?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut tokens = self.tokens.lock().map_err(|_| "token store poisoned".to_string())?;
        let now = Instant::now();
        tokens.retain(|(_, at, _)| now.duration_since(*at) < TOKEN_TTL);
        while tokens.len() >= MAX_TOKENS {
            tokens.pop_front();
        }
        tokens.push_back((token.clone(), now, data));
        Ok(token)
    }

    /// The token's data, once; None when unknown, spent or older than TOKEN_TTL.
    fn take(&self, token: &str, now: Instant) -> Option<Value> {
        let mut tokens = self.tokens.lock().ok()?;
        let i = tokens.iter().position(|(t, _, _)| t == token)?;
        let (_, at, data) = tokens.remove(i)?;
        (now.duration_since(at) < TOKEN_TTL).then_some(data)
    }

    async fn serve(&self, mut conn: TcpStream) -> std::io::Result<()> {
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 2048];
        let end = loop {
            let n = conn.read(&mut chunk).await?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&chunk[..n]);
            let end = buf.windows(4).position(|w| w == b"\r\n\r\n");
            if end.unwrap_or(buf.len()) > MAX_HEAD {
                let r = Response::text(431, "Request header too large");
                conn.write_all(&r.bytes(false)).await?;
                return conn.shutdown().await;
            }
            if let Some(i) = end {
                break i;
            }
        };
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        let mut lines = head.split("\r\n");
        let mut req = lines.next().unwrap_or("").split(' ');
        let (method, target) = (req.next().unwrap_or(""), req.next().unwrap_or(""));
        let host = lines.filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case("host")).map(|(_, v)| v.trim().to_string());
        let r = self.route(method, target, host.as_deref(), Instant::now());
        conn.write_all(&r.bytes(method == "HEAD")).await?;
        conn.shutdown().await
    }

    /// One request's answer (pure apart from spending a token: unit-tested without sockets).
    pub fn route(&self, method: &str, target: &str, host: Option<&str>, now: Instant) -> Response {
        let ok_host = host.is_some_and(|h| h.eq_ignore_ascii_case(&format!("127.0.0.1:{}", self.port)) || h.eq_ignore_ascii_case(&format!("localhost:{}", self.port)));
        if !ok_host {
            return Response::text(403, "Forbidden host");
        }
        if method != "GET" && method != "HEAD" {
            let mut r = Response::text(405, "Method not allowed");
            r.extra.push(("Allow", "GET, HEAD".into()));
            return r;
        }
        let path = target.split(['?', '#']).next().unwrap_or("");
        if let Some(rest) = path.strip_prefix("/open/") {
            let (token, data) = match rest.strip_suffix("/data") {
                Some(t) => (t, true),
                None => (rest, false),
            };
            if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
                return Response::text(404, "Not found");
            }
            if !data {
                let mut r = Response::new(200, "text/html; charset=utf-8", OPEN_PAGE.as_bytes().to_vec());
                r.extra.push(("Content-Security-Policy", OPEN_PAGE_CSP.into()));
                return r.no_store();
            }
            // A HEAD (a link preview, a prefetch) never spends the token.
            if method == "HEAD" {
                return Response::new(200, "application/json", Vec::new()).no_store();
            }
            return match self.take(token, now) {
                Some(v) => Response::new(200, "application/json", serde_json::to_vec(&v).unwrap_or_default()).no_store(),
                None => Response::new(410, "application/json", br#"{"error":"This link was used already or has expired. Open the diagram again from EnvKit."}"#.to_vec()).no_store(),
            };
        }
        if path == "/envkit-open.js" {
            return Response::new(200, "text/javascript; charset=utf-8", OPEN_JS.to_vec()).no_store();
        }
        let name = if path == "/" { "index.html" } else { path.strip_prefix('/').unwrap_or("") };
        match FILES.iter().find(|(n, _)| *n == name) {
            Some((n, body)) => Response::new(200, content_type(n), body.to_vec()),
            None => Response::text(404, "Not found"),
        }
    }
}

pub fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("txt") => "text/plain; charset=utf-8",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub extra: Vec<(&'static str, String)>,
}

impl Response {
    fn new(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self { status, content_type, body, extra: Vec::new() }
    }

    fn text(status: u16, msg: &str) -> Self {
        Self::new(status, "text/plain; charset=utf-8", format!("{msg}\n").into_bytes())
    }

    fn no_store(mut self) -> Self {
        self.extra.push(("Cache-Control", "no-store".into()));
        self
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.extra.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn bytes(&self, head_only: bool) -> Vec<u8> {
        let reason = match self.status {
            200 => "OK",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            410 => "Gone",
            431 => "Request Header Fields Too Large",
            _ => "",
        };
        let mut out = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nCross-Origin-Resource-Policy: same-origin\r\nConnection: close\r\n",
            self.status,
            self.content_type,
            self.body.len()
        );
        if self.header("Cache-Control").is_none() {
            out.push_str("Cache-Control: no-cache\r\n");
        }
        for (k, v) in &self.extra {
            out.push_str(&format!("{k}: {v}\r\n"));
        }
        out.push_str("\r\n");
        let mut bytes = out.into_bytes();
        if !head_only {
            bytes.extend_from_slice(&self.body);
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use serde_json::json;

    fn server(port: u16) -> ErdServer {
        ErdServer { port, tokens: Mutex::new(VecDeque::new()) }
    }

    const H: Option<&str> = Some("127.0.0.1:5000");

    #[test]
    fn embedded_files_match_the_folder() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/public/erd");
        // Cross-built tests can run on a computer without the source tree.
        if !root.is_dir() {
            crate::test_tools::note("the source folder is not on this machine");
            return;
        }
        let mut on_disk = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    on_disk.push(p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        on_disk.sort();
        let mut embedded: Vec<String> = FILES.iter().map(|(n, _)| n.to_string()).collect();
        embedded.sort();
        assert_eq!(embedded, on_disk, "update FILES in erd_server.rs after re-vendoring the tool");
        for (n, b) in FILES {
            assert_eq!(*b, std::fs::read(root.join(n)).unwrap().as_slice(), "{n}");
        }
    }

    #[test]
    fn host_guard() {
        let s = server(5000);
        let now = Instant::now();
        for good in ["127.0.0.1:5000", "localhost:5000", "LOCALHOST:5000"] {
            assert_eq!(s.route("GET", "/index.html", Some(good), now).status, 200, "{good}");
        }
        for bad in [None, Some(""), Some("127.0.0.1"), Some("localhost"), Some("127.0.0.1:5001"), Some("evil.example:5000"), Some("evil.example"), Some("127.0.0.1:5000.evil.example"), Some("[::1]:5000")] {
            assert_eq!(s.route("GET", "/index.html", bad, now).status, 403, "{bad:?}");
        }
    }

    #[test]
    fn methods_and_traversal() {
        let s = server(5000);
        let now = Instant::now();
        for m in ["POST", "PUT", "DELETE", "OPTIONS", "TRACE", "get"] {
            let r = s.route(m, "/index.html", H, now);
            assert_eq!(r.status, 405, "{m}");
            assert_eq!(r.header("Allow"), Some("GET, HEAD"));
        }
        assert_eq!(s.route("HEAD", "/index.html", H, now).status, 200);
        for bad in [
            "/../Cargo.toml",
            "/assets/../index.html",
            "/%2e%2e/Cargo.toml",
            "/assets/%2e%2e/index.html",
            "//etc/passwd",
            "/assets/",
            "/assets",
            "/erd/index.html",
            "/index.html/",
            "\\index.html",
            "/./index.html",
            "/C:/Windows/win.ini",
            "/open/",
            "/open/../index.html",
            "/open/ABCDEF0123456789ABCDEF0123456789",
            "/open/0123/data",
            "",
            "*",
        ] {
            assert_eq!(s.route("GET", bad, H, now).status, 404, "{bad}");
        }
        assert_eq!(s.route("GET", "/", H, now).body, FILES[0].1);
        assert_eq!(s.route("GET", "/index.html?x=1", H, now).status, 200);
    }

    #[test]
    fn content_types() {
        let s = server(5000);
        let now = Instant::now();
        for (path, ct) in [
            ("/index.html", "text/html; charset=utf-8"),
            ("/assets/index-CYXPjfYM.js", "text/javascript; charset=utf-8"),
            ("/assets/straight-worker-BfkfQjBp.js", "text/javascript; charset=utf-8"),
            ("/assets/index-Clp86Zec.css", "text/css; charset=utf-8"),
            ("/icon.svg", "image/svg+xml"),
            ("/LICENSE.txt", "text/plain; charset=utf-8"),
            ("/envkit-open.js", "text/javascript; charset=utf-8"),
        ] {
            let r = s.route("GET", path, H, now);
            assert_eq!((r.status, r.content_type), (200, ct), "{path}");
            let raw = String::from_utf8_lossy(&r.bytes(true)).into_owned();
            for h in ["X-Content-Type-Options: nosniff", "X-Frame-Options: DENY", "Cross-Origin-Resource-Policy: same-origin", "Connection: close"] {
                assert!(raw.contains(&format!("{h}\r\n")), "{path}: {h}: {raw}");
            }
        }
        assert!(String::from_utf8_lossy(&s.route("GET", "/nope", H, now).bytes(true)).contains("nosniff"));
        assert!(String::from_utf8_lossy(&s.route("GET", "/x", Some("evil:1"), now).bytes(true)).contains("nosniff"));
        // The tool's own CSP meta stays in the page it serves.
        assert!(String::from_utf8_lossy(&s.route("GET", "/index.html", H, now).body).contains("Content-Security-Policy"));
    }

    #[test]
    fn tokens_are_single_use_expire_and_are_capped() {
        let s = server(5000);
        let now = Instant::now();
        let t = s.register(json!({ "sql": "CREATE TABLE a (id int);" })).unwrap();
        assert_eq!(t.len(), 32);
        assert_ne!(t, s.register(json!({})).unwrap());
        let page = s.route("GET", &format!("/open/{t}"), H, now);
        assert_eq!((page.status, page.header("Cache-Control")), (200, Some("no-store")));
        let csp = page.header("Content-Security-Policy").unwrap();
        assert!(csp.contains("script-src 'self'") && csp.contains("frame-ancestors 'none'"), "{csp}");
        assert!(String::from_utf8_lossy(&page.body).contains("/envkit-open.js"));
        // HEAD doesn't spend it; the data GET does, once.
        assert_eq!(s.route("HEAD", &format!("/open/{t}/data"), H, now).status, 200);
        let d = s.route("GET", &format!("/open/{t}/data"), H, now);
        assert_eq!((d.status, d.content_type), (200, "application/json"));
        assert_eq!(serde_json::from_slice::<Value>(&d.body).unwrap()["sql"], "CREATE TABLE a (id int);");
        assert_eq!(s.route("GET", &format!("/open/{t}/data"), H, now).status, 410);
        // Another host can't read one.
        let t2 = s.register(json!({})).unwrap();
        assert_eq!(s.route("GET", &format!("/open/{t2}/data"), Some("attacker.test:5000"), now).status, 403);
        // Expired after TOKEN_TTL.
        assert_eq!(s.route("GET", &format!("/open/{t2}/data"), H, now + TOKEN_TTL + Duration::from_secs(1)).status, 410);
        // At most MAX_TOKENS kept: the oldest go first.
        let first = s.register(json!({})).unwrap();
        for _ in 0..MAX_TOKENS {
            s.register(json!({})).unwrap();
        }
        assert_eq!(s.tokens.lock().unwrap().len(), MAX_TOKENS);
        assert_eq!(s.route("GET", &format!("/open/{first}/data"), H, Instant::now()).status, 410);
    }

    async fn raw_get(port: u16, req: &str) -> String {
        let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        c.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::new();
        c.read_to_end(&mut out).await.unwrap();
        String::from_utf8_lossy(&out).into_owned()
    }

    #[tokio::test]
    async fn serves_over_a_socket_on_loopback_only() {
        // 0: the test never takes the real preferred port.
        let s = ErdServer::start(0).unwrap();
        let p = s.port();
        assert!(crate::base::process::port_in_use(p));
        let r = raw_get(p, &format!("GET /icon.svg HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\n\r\n")).await;
        assert!(r.starts_with("HTTP/1.1 200 OK\r\n") && r.contains("Content-Type: image/svg+xml\r\n") && r.contains("<svg"), "{r}");
        let r = raw_get(p, &format!("HEAD /index.html HTTP/1.1\r\nHost: localhost:{p}\r\n\r\n")).await;
        assert!(r.starts_with("HTTP/1.1 200 OK\r\n") && r.ends_with("\r\n\r\n"), "{r}");
        let r = raw_get(p, "GET /index.html HTTP/1.1\r\nHost: rebound.example\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 403 "), "{r}");
        let r = raw_get(p, &format!("GET /index.html HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD))).await;
        assert!(r.starts_with("HTTP/1.1 431 "), "{r}");
    }

    #[test]
    fn a_held_preferred_port_falls_back() {
        // Held on the wildcard address: on macOS a plain 127.0.0.1 bind (SO_REUSEADDR) would
        // succeed and share it.
        let held = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let busy = held.local_addr().unwrap().port();
        let l = bind(busy).unwrap();
        let got = l.local_addr().unwrap();
        assert_ne!(got.port(), busy);
        assert_eq!(got.ip(), std::net::IpAddr::from(Ipv4Addr::LOCALHOST));
        // Windows may share a specific address with a wildcard holder; port_in_use covers it there.
        #[cfg(not(windows))]
        assert!(bind_exact(busy).is_err());
    }
}
