//! The HTTP-01 challenge responder (Electron's `Http01ChallengeServer`, src/engine/acme/http01-server.ts).
//!
//! ONE listener, shared by every authorization in flight: the tokens live in a map and the socket
//! closes only when the last token is removed. Electron learned this the hard way (a site with
//! aliases bound port 80 once per identifier, the second bind failed against its own first
//! listener and the orphaned socket broke every later attempt). Here the listener is also shared
//! across orders, so two sites issuing at the same time serve from the same socket instead of
//! failing with EADDRINUSE against each other (Electron builds one listener per order).
//!
//! The listen port is 80. `ENVKIT_ACME_HTTP01_PORT` moves it, for the end-to-end test against
//! Pebble only (Let's Encrypt always connects to port 80).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

pub const ACME_CHALLENGE_PREFIX: &str = "/.well-known/acme-challenge/";

/// Electron's describeBindError: `listen EADDRINUSE … :80` alone is a dead end, so name the usual
/// culprits (EnvKit stops its own web server before issuing). Other errors pass through.
pub fn describe_bind_error(err: &std::io::Error, port: u16) -> String {
    let msg = match err.kind() {
        std::io::ErrorKind::AddrInUse => format!("listen EADDRINUSE: address already in use :::{port}"),
        std::io::ErrorKind::PermissionDenied => format!("listen EACCES: permission denied :::{port}"),
        _ => return err.to_string(),
    };
    format!(
        "Could not serve the HTTP-01 challenge on port {port} — another program is already using it. \
         EnvKit stops its own web server first, so this is something else: commonly IIS / \
         \"World Wide Web Publishing Service\", another web server (Laragon/XAMPP), Docker, or a \
         leftover nginx/apache. Free port {port} and try again, or use DNS-01 validation instead, \
         which needs no port. ({msg})"
    )
}

type Tokens = Arc<Mutex<HashMap<String, String>>>;

pub struct Http01Server {
    port: u16,
    tokens: Tokens,
    /// The accept loop while the socket is bound. Its lock also serialises "first token binds"
    /// against "last token closes".
    listener: tokio::sync::Mutex<Option<JoinHandle<()>>>,
}

/// The process-wide listener every order uses.
pub fn shared() -> &'static Http01Server {
    static SHARED: OnceLock<Http01Server> = OnceLock::new();
    SHARED.get_or_init(|| {
        let port = std::env::var("ENVKIT_ACME_HTTP01_PORT").ok().and_then(|p| p.trim().parse().ok()).unwrap_or(80);
        Http01Server::new(port)
    })
}

impl Http01Server {
    pub fn new(port: u16) -> Self {
        Self { port, tokens: Arc::default(), listener: tokio::sync::Mutex::new(None) }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token_count(&self) -> usize {
        self.tokens.lock().map(|t| t.len()).unwrap_or(0)
    }

    /// True while the socket is bound.
    pub async fn is_listening(&self) -> bool {
        self.listener.lock().await.is_some()
    }

    /// Serve `key_authorization` for `token`, binding the socket if it isn't yet. A failed bind
    /// takes the token back out, so a retry starts clean.
    pub async fn add(&self, token: &str, key_authorization: &str) -> Result<(), String> {
        let mut listener = self.listener.lock().await;
        if let Ok(mut t) = self.tokens.lock() {
            t.insert(token.to_string(), key_authorization.to_string());
        }
        if listener.is_none() {
            match bind(self.port) {
                Ok(l) => *listener = Some(tokio::spawn(accept_loop(l, self.tokens.clone()))),
                Err(e) => {
                    if let Ok(mut t) = self.tokens.lock() {
                        t.remove(token);
                    }
                    return Err(describe_bind_error(&e, self.port));
                }
            }
        }
        Ok(())
    }

    /// Stop serving `token`; the socket closes once no token is left.
    pub async fn remove(&self, token: &str) {
        let mut listener = self.listener.lock().await;
        let empty = self.tokens.lock().map(|mut t| {
            t.remove(token);
            t.is_empty()
        });
        if empty.unwrap_or(true) {
            if let Some(task) = listener.take() {
                task.abort();
                // The listener is dropped with the task: wait for that, so the port is free on return.
                let _ = task.await;
            }
        }
    }
}

/// The tokens one order put on the shared listener; `release` takes them all back out (the
/// socket closes when no other order still has tokens on it).
pub struct Lease {
    server: &'static Http01Server,
    tokens: Vec<String>,
}

impl Lease {
    pub fn new(server: &'static Http01Server) -> Self {
        Self { server, tokens: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.tokens.is_empty()
    }

    pub async fn add(&mut self, token: &str, key_authorization: &str) -> Result<(), String> {
        self.server.add(token, key_authorization).await?;
        self.tokens.push(token.to_string());
        Ok(())
    }

    pub async fn release(self) {
        for t in &self.tokens {
            self.server.remove(t).await;
        }
    }
}

/// Every interface, IPv4 and IPv6 (Node's `listen(80)`): a dual-stack `[::]` socket where the OS
/// has IPv6, plain `0.0.0.0` where it doesn't.
fn bind(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let open = |domain: Domain, addr: SocketAddr| -> std::io::Result<Socket> {
        let s = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
        if domain == Domain::IPV6 {
            s.set_only_v6(false)?;
        }
        // SO_REUSEADDR so a connection in TIME_WAIT doesn't block the next attempt — on Linux
        // only: there a port another program listens on still refuses the bind, while macOS
        // (BSD) would let this wildcard socket sit beside it and Windows would let it take over.
        #[cfg(target_os = "linux")]
        s.set_reuse_address(true)?;
        s.bind(&addr.into())?;
        s.listen(128)?;
        s.set_nonblocking(true)?;
        Ok(s)
    };
    // macOS lets a dual-stack [::] socket bind beside another program's 0.0.0.0 listener, so the
    // IPv4 wildcard is tried on its own first: a port someone holds is refused everywhere.
    drop(open(Domain::IPV4, SocketAddr::from(([0, 0, 0, 0], port)))?);
    let socket = match open(Domain::IPV6, SocketAddr::from(([0u16; 8], port))) {
        Ok(s) => s,
        // No IPv6 on this machine: the error that matters is the IPv4 one.
        Err(e) if !matches!(e.kind(), std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied) => open(Domain::IPV4, SocketAddr::from(([0, 0, 0, 0], port)))?,
        Err(e) => return Err(e),
    };
    TcpListener::from_std(socket.into())
}

async fn accept_loop(listener: TcpListener, tokens: Tokens) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let tokens = tokens.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(10), serve(stream, tokens)).await;
        });
    }
}

/// The key authorization for a request path, None for anything else (Electron answers any
/// method; a query string is part of the token, as in Node's `req.url`).
pub fn key_authorization_for(path: &str, tokens: &HashMap<String, String>) -> Option<String> {
    path.strip_prefix(ACME_CHALLENGE_PREFIX).and_then(|t| tokens.get(t)).cloned()
}

async fn serve(mut stream: TcpStream, tokens: Tokens) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 8192 {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&buf);
    let path = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("");
    let found = tokens.lock().ok().and_then(|t| key_authorization_for(path, &t));
    let response = match found {
        Some(body) => format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()),
        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
    };
    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A free port BELOW every OS's ephemeral range (Linux 32768+, macOS/Windows 49152+): the
    /// kernel never hands these out as the local port of another test's outgoing connection, which
    /// made "the port is free again" checks fail now and then with 600 tests in parallel.
    fn free_port() -> u16 {
        use std::sync::atomic::{AtomicU16, Ordering};
        static NEXT: AtomicU16 = AtomicU16::new(0);
        let start = 20000 + (std::process::id() % 6000) as u16;
        for _ in 0..12000 {
            let port = 20000 + (start - 20000 + NEXT.fetch_add(1, Ordering::Relaxed)) % 12000;
            if std::net::TcpListener::bind(("0.0.0.0", port)).is_ok() && std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                return port;
            }
        }
        panic!("no free port in 20000-31999");
    }

    /// The server's socket is gone once `remove`/`release` returns: a bind succeeds or, when another
    /// test's connection happens to use the same number as its local port (600 tests run in
    /// parallel), at least nothing listens there any more.
    fn assert_released(port: u16) {
        for _ in 0..20 {
            if std::net::TcpListener::bind(("0.0.0.0", port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err(), "port {port} is still listening");
    }

    async fn get(port: u16, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    fn leak(port: u16) -> &'static Http01Server {
        Box::leak(Box::new(Http01Server::new(port)))
    }

    #[test]
    fn paths_map_to_tokens() {
        let t = HashMap::from([("abc".to_string(), "abc.thumb".to_string())]);
        assert_eq!(key_authorization_for("/.well-known/acme-challenge/abc", &t).as_deref(), Some("abc.thumb"));
        assert_eq!(key_authorization_for("/.well-known/acme-challenge/abc?x=1", &t), None);
        assert_eq!(key_authorization_for("/.well-known/acme-challenge/", &t), None);
        assert_eq!(key_authorization_for("/abc", &t), None);
    }

    #[test]
    fn bind_errors_name_the_usual_culprits() {
        let e = describe_bind_error(&std::io::Error::from(std::io::ErrorKind::AddrInUse), 80);
        assert!(e.starts_with("Could not serve the HTTP-01 challenge on port 80 — another program is already using it. EnvKit stops its own web server first"), "{e}");
        assert!(e.ends_with("which needs no port. (listen EADDRINUSE: address already in use :::80)"), "{e}");
        let e = describe_bind_error(&std::io::Error::from(std::io::ErrorKind::PermissionDenied), 80);
        assert!(e.ends_with("(listen EACCES: permission denied :::80)"), "{e}");
        let other = std::io::Error::other("boom");
        assert_eq!(describe_bind_error(&other, 80), "boom");
    }

    #[tokio::test]
    async fn serves_tokens_and_closes_after_the_last() {
        let port = free_port();
        let srv = Http01Server::new(port);
        srv.add("t1", "t1.k").await.unwrap();
        srv.add("t2", "t2.k").await.unwrap();
        assert!(srv.is_listening().await);
        let r = get(port, "/.well-known/acme-challenge/t1").await;
        assert!(r.starts_with("HTTP/1.1 200 OK") && r.contains("Content-Type: text/plain") && r.ends_with("\r\n\r\nt1.k"), "{r}");
        assert!(get(port, "/.well-known/acme-challenge/nope").await.starts_with("HTTP/1.1 404"));
        assert!(get(port, "/").await.starts_with("HTTP/1.1 404"));
        srv.remove("t1").await;
        assert!(srv.is_listening().await, "a token is still served");
        assert!(get(port, "/.well-known/acme-challenge/t1").await.starts_with("HTTP/1.1 404"));
        assert!(get(port, "/.well-known/acme-challenge/t2").await.ends_with("t2.k"));
        srv.remove("t2").await;
        assert!(!srv.is_listening().await);
        assert_eq!(srv.token_count(), 0);
        // The port is free again the moment remove returns.
        assert_released(port);
    }

    #[tokio::test]
    async fn a_failed_bind_takes_the_token_back() {
        let port = free_port();
        let holder = std::net::TcpListener::bind(("0.0.0.0", port)).unwrap();
        let srv = Http01Server::new(port);
        let e = srv.add("t", "t.k").await.unwrap_err();
        assert!(e.contains(&format!("Could not serve the HTTP-01 challenge on port {port}")), "{e}");
        assert_eq!(srv.token_count(), 0);
        assert!(!srv.is_listening().await);
        drop(holder);
        srv.add("t", "t.k").await.expect("a retry binds once the port is free");
        srv.remove("t").await;
    }

    /// Several orders (each a lease) add and remove concurrently: one bind, the socket stays up
    /// while any lease holds a token, and closes when the last is released.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_leases_share_one_socket() {
        let port = free_port();
        let srv = leak(port);
        let mut joins = Vec::new();
        for i in 0..8 {
            joins.push(tokio::spawn(async move {
                let mut lease = Lease::new(srv);
                lease.add(&format!("a{i}"), &format!("a{i}.k")).await.unwrap();
                lease.add(&format!("b{i}"), &format!("b{i}.k")).await.unwrap();
                lease
            }));
        }
        let mut leases = Vec::new();
        for j in joins {
            leases.push(j.await.unwrap());
        }
        assert_eq!(srv.token_count(), 16);
        assert!(get(port, "/.well-known/acme-challenge/b7").await.ends_with("b7.k"));
        let last = leases.pop().unwrap();
        let mut releases = Vec::new();
        for l in leases {
            releases.push(tokio::spawn(l.release()));
        }
        for r in releases {
            r.await.unwrap();
        }
        assert!(srv.is_listening().await, "the last lease still has tokens");
        assert!(get(port, "/.well-known/acme-challenge/a7").await.ends_with("a7.k"));
        last.release().await;
        assert!(!srv.is_listening().await);
        assert_released(port);
    }
}
