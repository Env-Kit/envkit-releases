//! Files → an FTP / FTPS server as a `Vfs` (suppaftp on tokio, rustls with ring).
//!
//! - FTPS explicit (`AUTH TLS` on 21), implicit (TLS from the first byte, 990) or plain FTP.
//!   The certificate is checked against the system's roots; one the system doesn't trust (a
//!   self-signed certificate) is accepted only when the user trusted its SHA-256 before
//!   (`store::trusted_cert`, asked like an SSH host key): the connect fails with
//!   `ConnectError::Cert` until then.
//! - Passive mode by default (EPSV on an IPv6 address); a private address in a PASV reply is
//!   replaced by the server's own (NAT).
//! - A small pool of signed-in control connections: a read or write holds one for the whole
//!   transfer (FTP has one data transfer per control connection) and gives it back when done.
//! - MLSD / MLST when the server has them, else LIST parsed (POSIX and DOS); resume with REST
//!   (downloads) and APPE (uploads); MFMT sets times where offered.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream, AsyncRustlsStream, TransferStream};
use suppaftp::types::FileType;
use suppaftp::{FtpError, Mode, Status};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::store::FtpTls;
use super::{Caps, Child, Children, Entry, Kind, Reader, RemoveOpts, Vfs, VfsError, WriteMode, Writer};
use crate::remote::ssh::rpath;
use crate::base::sync::Lock;

type Stream = AsyncRustlsFtpStream;
type Xfer = TransferStream<AsyncRustlsStream>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const OP_TIMEOUT: Duration = Duration::from_secs(60);
/// An idle connection older than this is checked with NOOP before it is used again.
const IDLE_CHECK: Duration = Duration::from_secs(20);
const MAX_IDLE: usize = 4;

/// Where and how to connect.
#[derive(Clone)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    /// Empty: anonymous.
    pub user: String,
    pub password: String,
    pub tls: FtpTls,
    pub passive: bool,
    /// The SHA-256 (hex) of a certificate the user trusted for this server.
    pub pinned: Option<String>,
    /// The roots a certificate is checked against (the system's, plus any extra).
    pub roots: Arc<rustls::RootCertStore>,
}

impl std::fmt::Debug for FtpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the password.
        f.debug_struct("FtpConfig").field("host", &self.host).field("port", &self.port).field("tls", &self.tls).finish_non_exhaustive()
    }
}

/// Why a connect failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// The server's certificate isn't trusted: its SHA-256 (`AA:BB:…`), and whether another one
    /// was trusted for this server before.
    Cert { fingerprint: String, changed: bool },
    Vfs(VfsError),
}

impl From<VfsError> for ConnectError {
    fn from(e: VfsError) -> Self {
        Self::Vfs(e)
    }
}

/// The SHA-256 of a certificate as `AA:BB:…`.
pub fn fingerprint(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, der).as_ref().iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Checks the certificate against the roots; one that fails is still accepted when it is the
/// pinned one. The fingerprint of a refused certificate is kept for the question to the user.
#[derive(Debug)]
struct PinVerifier {
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    pinned: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(&self, ee: &CertificateDer<'_>, inter: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let fp = fingerprint(ee);
        if self.pinned.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(&fp)) {
            return Ok(ServerCertVerified::assertion());
        }
        self.inner.verify_server_cert(ee, inter, name, ocsp, now).inspect_err(|_| *self.seen.guard() = Some(fp))
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(m, c, d)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// The server's words of a reply (its code left out).
fn reply_text(r: &suppaftp::types::Response) -> String {
    let t = String::from_utf8_lossy(&r.body).to_string();
    let t = t.lines().last().unwrap_or("").trim();
    let t = t.get(4..).unwrap_or(t).trim();
    t.chars().take(200).collect()
}

/// An FTP failure in the queue's and the page's words (`what`: the file or folder).
pub fn map_err(e: FtpError, what: &str) -> VfsError {
    match e {
        FtpError::ConnectionError(io) => match io.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => VfsError::io(&io, what),
            _ => VfsError::network_dropped(what),
        },
        FtpError::SecureError(m) => VfsError::Network(format!("The secure connection failed: {m}")),
        FtpError::UnexpectedResponse(r) => {
            let text = reply_text(&r);
            let said = if text.is_empty() { String::new() } else { format!(" (the server said: {text})") };
            match r.status.code() {
                530 | 332 => VfsError::Auth(format!("The server refused the sign-in{said}.")),
                550 => VfsError::NotFound(format!("{what}: no such file or folder{said}.")),
                553 | 532 | 551 => VfsError::Denied(format!("{what}: not allowed{said}.")),
                552 => VfsError::Other(format!("{what}: the server has no room for it{said}.")),
                421 | 425 | 426 | 450 => VfsError::Network(format!("{what}: the server dropped the transfer{said}.")),
                502 | 504 => VfsError::Unsupported(format!("The server doesn't support that{said}.")),
                _ => VfsError::Other(format!("{what}: the server refused it{said}.")),
            }
        }
        FtpError::BadResponse | FtpError::InvalidAddress(_) | FtpError::DataConnectionAlreadyOpen => VfsError::Other(format!("{what}: {e}.")),
    }
}

/// The folder above `p` (`/` for `/`).
fn parent_of(p: &str) -> String {
    rpath::parent(p).unwrap_or_else(|| "/".into())
}

async fn tmo<T>(what: &str, f: impl Future<Output = Result<T, VfsError>>) -> Result<T, VfsError> {
    tokio::time::timeout(OP_TIMEOUT, f).await.unwrap_or_else(|_| Err(VfsError::Network(format!("{what}: the server didn't answer in time."))))
}

/// MLSD / MLST facts (`type=file;size=3;modify=20240101120000; name`).
fn parse_mlsx(line: &str, dir: &str, name_is_path: bool) -> Option<Entry> {
    let (facts, name) = line.split_once(' ')?;
    let name = if name_is_path { rpath::base_name(name.trim()) } else { name.to_string() };
    let mut kind = None;
    let (mut size, mut mtime, mut perm) = (0u64, None, None);
    for f in facts.split(';').filter(|f| !f.is_empty()) {
        let (k, v) = f.split_once('=').unwrap_or((f, ""));
        match k.to_ascii_lowercase().as_str() {
            "type" => {
                kind = match v.to_ascii_lowercase().as_str() {
                    "file" => Some(Kind::File),
                    "dir" => Some(Kind::Dir),
                    "cdir" | "pdir" => return None,
                    t if t.starts_with("os.unix=slink") || t.starts_with("os.unix=symlink") => Some(Kind::Link),
                    _ => Some(Kind::File),
                }
            }
            "size" | "sizd" => size = v.parse().unwrap_or(0),
            "modify" => mtime = parse_mdtm(v),
            "unix.mode" => perm = u32::from_str_radix(v.trim_start_matches('0'), 8).ok().or(Some(0)).map(|m| m & 0o7777),
            _ => {}
        }
    }
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let kind = kind.unwrap_or(Kind::File);
    Some(Entry { path: rpath::join(dir, &name), name, kind, size: if kind == Kind::Dir { 0 } else { size }, mtime, perm, uid: None, gid: None, owner: None, group: None, target: None })
}

/// The `unique` fact: the same for two paths of one folder (a server may show a link to a folder
/// as the folder itself).
fn unique_of(line: &str) -> Option<String> {
    let (facts, _) = line.split_once(' ')?;
    facts.split(';').filter_map(|f| f.split_once('=')).find(|(k, v)| k.eq_ignore_ascii_case("unique") && !v.is_empty()).map(|(_, v)| v.to_string())
}

/// `YYYYMMDDHHMMSS[.sss]` (UTC) → seconds since the epoch.
pub(super) fn parse_mdtm(v: &str) -> Option<u64> {
    let d = v.get(..14)?;
    let n = |a: usize, b: usize| d.get(a..b).and_then(|s| s.parse::<i64>().ok());
    let (y, mo, da, h, mi, s) = (n(0, 4)?, n(4, 6)?, n(6, 8)?, n(8, 10)?, n(10, 12)?, n(12, 14)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&da) {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + da - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + s).ok()
}

/// Seconds since the epoch → `YYYYMMDDHHMMSS` (UTC).
pub(super) fn format_mdtm(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}{:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// A LIST line (POSIX `ls -l` or DOS) as an entry.
fn parse_list(line: &str, dir: &str) -> Option<Entry> {
    let f: suppaftp::list::File = line.parse().ok()?;
    let name = f.name().to_string();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let kind = if f.is_directory() {
        Kind::Dir
    } else if f.is_symlink() {
        Kind::Link
    } else {
        Kind::File
    };
    let mtime = f.modified().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs()).filter(|s| *s > 0);
    Some(Entry {
        path: rpath::join(dir, &name),
        name,
        kind,
        size: if kind == Kind::Dir { 0 } else { f.size() as u64 },
        mtime,
        perm: None,
        uid: f.uid(),
        gid: f.gid(),
        owner: None,
        group: None,
        target: f.symlink().map(|p| p.to_string_lossy().to_string()),
    })
}

/// LIST of a file is the file itself on many servers: a lone entry with the name of what was listed.
fn may_be_the_file_itself(all: &[Entry], path: &str) -> bool {
    matches!(all, [one] if !one.is_dir() && rpath::base_name(&one.name) == rpath::base_name(path))
}

struct Pool {
    cfg: FtpConfig,
    tls: Option<Arc<rustls::ClientConfig>>,
    seen: Arc<Mutex<Option<String>>>,
    idle: Mutex<Vec<(Stream, Instant)>>,
}

impl Pool {
    async fn open(&self) -> Result<Stream, ConnectError> {
        let r = tokio::time::timeout(CONNECT_TIMEOUT, self.open_inner()).await.unwrap_or_else(|_| Err(VfsError::Network(format!("{} didn't answer in time.", self.cfg.host)).into()));
        if let Err(ConnectError::Vfs(VfsError::Network(_))) = &r {
            if let Some(fp) = self.seen.guard().take() {
                return Err(ConnectError::Cert { changed: self.cfg.pinned.is_some(), fingerprint: fp });
            }
        }
        r
    }

    async fn open_inner(&self) -> Result<Stream, ConnectError> {
        let c = &self.cfg;
        let host = c.host.trim_start_matches('[').trim_end_matches(']');
        let tcp = tokio::net::TcpStream::connect((host, c.port)).await.map_err(|e| VfsError::Network(format!("Couldn't reach {}:{} ({e}).", c.host, c.port)))?;
        let _ = tcp.set_nodelay(true);
        let connector = || self.tls.clone().map(|t| AsyncRustlsConnector::from(suppaftp::tokio_rustls::TlsConnector::from(t)));
        let mut s = match (c.tls, connector()) {
            (FtpTls::Implicit, Some(tc)) => Stream::connect_secure_implicit_with_stream(tcp, tc, host).await.map_err(|e| map_err(e, &c.host))?,
            (FtpTls::Explicit, Some(tc)) => {
                let s = Stream::connect_with_stream(tcp).await.map_err(|e| map_err(e, &c.host))?;
                s.into_secure(tc, host).await.map_err(|e| match e {
                    FtpError::UnexpectedResponse(r) if r.status.code() >= 500 => VfsError::Unsupported("The server doesn't offer FTPS (AUTH TLS was refused). Pick plain FTP only if you trust the network.".into()),
                    e => map_err(e, &c.host),
                })?
            }
            _ => Stream::connect_with_stream(tcp).await.map_err(|e| map_err(e, &c.host))?,
        };
        let user = if c.user.is_empty() { "anonymous" } else { c.user.as_str() };
        s.login(user, c.password.as_str()).await.map_err(|e| match e {
            FtpError::UnexpectedResponse(r) if matches!(r.status.code(), 530 | 331 | 332) => VfsError::Auth(format!("The server refused the user name or password ({}).", reply_text(&r))),
            e => map_err(e, &c.host),
        })?;
        s.transfer_type(FileType::Binary).await.map_err(|e| map_err(e, &c.host))?;
        if !c.passive {
            s = s.active_mode(Duration::from_secs(30));
        } else if host.contains(':') {
            s.set_mode(Mode::ExtendedPassive);
        } else {
            s.set_mode(Mode::Passive);
            s.set_passive_nat_workaround(true);
        }
        Ok(s)
    }

    /// A signed-in connection (an idle one when it still answers).
    async fn take(&self) -> Result<Stream, VfsError> {
        loop {
            let next = self.idle.guard().pop();
            let Some((mut s, since)) = next else { break };
            if since.elapsed() < IDLE_CHECK || tokio::time::timeout(Duration::from_secs(5), s.noop()).await.is_ok_and(|r| r.is_ok()) {
                return Ok(s);
            }
        }
        self.open().await.map_err(|e| match e {
            ConnectError::Vfs(v) => v,
            ConnectError::Cert { .. } => VfsError::Auth("The server's certificate changed: open it in Files to check it.".into()),
        })
    }

    fn give(&self, s: Stream) {
        let mut idle = self.idle.guard();
        if idle.len() < MAX_IDLE {
            idle.push((s, Instant::now()));
        }
    }
}

pub struct FtpVfs {
    pool: Arc<Pool>,
    caps: Caps,
    mlsd: bool,
    mlst: bool,
    home: String,
}

impl FtpVfs {
    /// Connects and signs in once (the connection kept for the first operation); the server's
    /// features decide the caps.
    pub async fn connect(cfg: FtpConfig) -> Result<Self, ConnectError> {
        let seen = Arc::new(Mutex::new(None));
        let tls = match cfg.tls {
            FtpTls::None => None,
            _ => {
                let inner = rustls::client::WebPkiServerVerifier::builder_with_provider(cfg.roots.clone(), crate::base::http_client::tls_provider())
                    .build()
                    .map_err(|e| VfsError::Other(format!("TLS setup: {e}")))?;
                let v = PinVerifier { inner, pinned: cfg.pinned.clone(), seen: seen.clone() };
                let conf = rustls::ClientConfig::builder_with_provider(crate::base::http_client::tls_provider())
                    .with_safe_default_protocol_versions()
                    .map_err(|e| VfsError::Other(format!("TLS setup: {e}")))?
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(v))
                    .with_no_client_auth();
                Some(Arc::new(conf))
            }
        };
        let pool = Arc::new(Pool { cfg, tls, seen, idle: Mutex::default() });
        let mut s = pool.open().await?;
        let feat = s.feat().await.unwrap_or_default();
        let has = |k: &str| feat.keys().any(|f| f.eq_ignore_ascii_case(k));
        let home = s.pwd().await.ok().filter(|p| p.starts_with('/')).unwrap_or_else(|| "/".into());
        let caps = Caps { rename_dir: true, resume_up: true, resume_down: true, mtime_set: has("MFMT"), empty_dirs: true, ..Caps::default() };
        let me = Self { caps, mlsd: has("MLSD") || has("MLST"), mlst: has("MLST"), home, pool };
        me.pool.give(s);
        Ok(me)
    }

    /// The folder the server signs in to.
    pub fn home(&self) -> &str {
        &self.home
    }

    async fn list_with(&self, s: &mut Stream, path: &str) -> Result<Vec<Entry>, VfsError> {
        let lines = if self.mlsd { s.mlsd(Some(path)).await } else { s.list(Some(path)).await }.map_err(|e| map_err(e, path))?;
        Ok(lines.iter().filter_map(|l| if self.mlsd { parse_mlsx(l, path, false) } else { parse_list(l, path) }).collect())
    }

    async fn stat_with(&self, s: &mut Stream, path: &str) -> Result<Entry, VfsError> {
        let p = rpath::normalize(path);
        if p == "/" {
            return Ok(Entry { name: "/".into(), path: p, kind: Kind::Dir, size: 0, mtime: None, perm: None, uid: None, gid: None, owner: None, group: None, target: None });
        }
        if self.mlst {
            return match s.mlst(Some(&p)).await {
                Ok(line) => parse_mlsx(&line, &parent_of(&p), true).map(|mut e| {
                    e.path = p.clone();
                    e.name = rpath::base_name(&p);
                    e
                }).ok_or_else(|| VfsError::NotFound(format!("{p}: no such file or folder."))),
                Err(e) => Err(map_err(e, &p)),
            };
        }
        let parent = parent_of(&p);
        let name = rpath::base_name(&p);
        let list = self.list_with(s, &parent).await.map_err(|e| match e {
            VfsError::NotFound(_) => VfsError::NotFound(format!("{p}: no such file or folder.")),
            e => e,
        })?;
        list.into_iter().find(|e| e.name == name).ok_or_else(|| VfsError::NotFound(format!("{p}: no such file or folder.")))
    }

    async fn exists_with(&self, s: &mut Stream, path: &str) -> Result<bool, VfsError> {
        match self.stat_with(s, path).await {
            Ok(_) => Ok(true),
            Err(VfsError::NotFound(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Runs `f` on a pooled connection; the connection goes back unless the server dropped it.
    async fn with<T>(&self, what: &str, f: impl for<'a> FnOnce(&'a Self, &'a mut Stream) -> Pin<Box<dyn Future<Output = Result<T, VfsError>> + Send + 'a>>) -> Result<T, VfsError> {
        let mut s = self.pool.take().await?;
        let r = tmo(what, f(self, &mut s)).await;
        if !matches!(r, Err(VfsError::Network(_))) {
            self.pool.give(s);
        }
        r
    }

    async fn remove_tree(&self, s: &mut Stream, path: &str) -> Result<u64, VfsError> {
        let mut n = 0;
        for e in self.list_with(s, path).await? {
            n += match e.kind {
                Kind::Dir => Box::pin(self.remove_tree(s, &e.path)).await?,
                _ => {
                    s.rm(&e.path).await.map_err(|x| map_err(x, &e.path))?;
                    1
                }
            };
        }
        s.rmdir(path).await.map_err(|e| map_err(e, path))?;
        Ok(n + 1)
    }
}

type Finish = Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>>;

fn io_err(e: FtpError) -> std::io::Error {
    match e {
        FtpError::ConnectionError(io) => io,
        e => std::io::Error::other(e.to_string()),
    }
}

/// A download: the data connection, then (at its end) the server's transfer reply, and the
/// control connection back to the pool.
struct FtpReader {
    data: Option<Xfer>,
    conn: Option<Stream>,
    pool: Arc<Pool>,
    finish: Option<Finish>,
}

impl AsyncRead for FtpReader {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        loop {
            if let Some(f) = self.finish.as_mut() {
                let r = std::task::ready!(f.as_mut().poll(cx));
                self.finish = None;
                return Poll::Ready(r);
            }
            let Some(data) = self.data.as_mut() else { return Poll::Ready(Ok(())) };
            let before = buf.filled().len();
            std::task::ready!(Pin::new(data).poll_read(cx, buf))?;
            if buf.filled().len() > before || buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            // The end of the file: read the server's reply, then the connection is free.
            let (data, conn, pool) = (self.data.take(), self.conn.take(), self.pool.clone());
            self.finish = Some(Box::pin(async move {
                if let Some(d) = data {
                    d.finish().await.map_err(io_err)?;
                }
                if let Some(c) = conn {
                    pool.give(c);
                }
                Ok(())
            }));
        }
    }
}

/// An upload; `shutdown` ends it and waits for the server to confirm the file.
struct FtpWriter {
    data: Option<Xfer>,
    conn: Option<Stream>,
    pool: Arc<Pool>,
    finish: Option<Finish>,
}

impl FtpWriter {
    fn data(&mut self) -> std::io::Result<&mut Xfer> {
        self.data.as_mut().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the upload is finished"))
    }
}

impl AsyncWrite for FtpWriter {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(self.data()?).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.data.as_mut() {
            Some(d) => Pin::new(d).poll_flush(cx),
            None => Poll::Ready(Ok(())),
        }
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        if self.finish.is_none() {
            let (data, conn, pool) = (self.data.take(), self.conn.take(), self.pool.clone());
            if data.is_none() {
                return Poll::Ready(Ok(()));
            }
            self.finish = Some(Box::pin(async move {
                if let Some(d) = data {
                    d.finish().await.map_err(io_err)?;
                }
                if let Some(c) = conn {
                    pool.give(c);
                }
                Ok(())
            }));
        }
        let r = std::task::ready!(self.finish.as_mut().map(|f| f.as_mut().poll(cx)).unwrap_or(Poll::Ready(Ok(()))));
        self.finish = None;
        Poll::Ready(r)
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[async_trait]
impl Vfs for FtpVfs {
    fn caps(&self) -> Caps {
        self.caps
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>, VfsError> {
        let p = rpath::normalize(path);
        self.with(&p.clone(), |me, s| {
            Box::pin(async move {
                // A file listed by path is the file itself on many servers: a folder is checked.
                match me.stat_with(s, &p).await {
                    Ok(e) if !e.is_dir() => return Err(VfsError::Other(format!("{p} is a file."))),
                    Err(e) => return Err(e),
                    _ => {}
                }
                me.list_with(s, &p).await
            })
        })
        .await
    }

    async fn children(&self, path: &str) -> Result<Children, VfsError> {
        let p = rpath::normalize(path);
        self.with(&p.clone(), |me, s| {
            Box::pin(async move {
                if !me.mlsd {
                    let all = me.list_with(s, &p).await?;
                    if may_be_the_file_itself(&all, &p) && !me.stat_with(s, &p).await?.is_dir() {
                        return Err(VfsError::Other(format!("{p} is a file.")));
                    }
                    return Ok(all.into_iter().map(|e| Child { name: e.name, kind: e.kind, id: None }).collect::<Vec<_>>().into());
                }
                let lines = s.mlsd(Some(&p)).await.map_err(|e| map_err(e, &p))?;
                Ok(lines.iter().filter_map(|l| parse_mlsx(l, &p, false).map(|e| Child { name: e.name, kind: e.kind, id: unique_of(l) })).collect::<Vec<_>>().into())
            })
        })
        .await
    }

    /// Each listing takes a connection of its own, and servers allow a user only a few.
    fn listings_at_once(&self) -> usize {
        2
    }

    async fn stat(&self, path: &str) -> Result<Entry, VfsError> {
        let p = path.to_string();
        self.with(path, |me, s| Box::pin(async move { me.stat_with(s, &p).await })).await
    }

    async fn mkdir(&self, path: &str) -> Result<(), VfsError> {
        let p = rpath::normalize(path);
        self.with(&p.clone(), |me, s| {
            Box::pin(async move {
                if me.exists_with(s, &p).await? {
                    return Err(VfsError::Exists(format!("{}: something with that name already exists.", rpath::base_name(&p))));
                }
                if !me.exists_with(s, &parent_of(&p)).await? {
                    return Err(VfsError::NotFound(format!("{}: no such folder.", parent_of(&p))));
                }
                s.mkdir(&p).await.map_err(|e| map_err(e, &p))
            })
        })
        .await
    }

    async fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), VfsError> {
        let (f, t) = (rpath::normalize(from), rpath::normalize(to));
        self.with(&f.clone(), |me, s| {
            Box::pin(async move {
                me.stat_with(s, &f).await?;
                if let Ok(e) = me.stat_with(s, &t).await {
                    if !overwrite {
                        return Err(VfsError::Exists(format!("{}: something with that name already exists.", rpath::base_name(&t))));
                    }
                    // Not every server replaces on RNTO: the old file goes first.
                    if !e.is_dir() {
                        s.rm(&t).await.map_err(|x| map_err(x, &t))?;
                    }
                }
                s.rename(&f, &t).await.map_err(|e| map_err(e, &f))
            })
        })
        .await
    }

    async fn remove(&self, path: &str, opts: RemoveOpts) -> Result<u64, VfsError> {
        let p = rpath::normalize(path);
        if p == "/" {
            return Err(VfsError::Denied("The server's top folder can't be deleted.".into()));
        }
        self.with(&p.clone(), |me, s| {
            Box::pin(async move {
                let e = me.stat_with(s, &p).await?;
                if !e.is_dir() {
                    s.rm(&p).await.map_err(|x| map_err(x, &p))?;
                    return Ok(1);
                }
                if opts.recursive {
                    return me.remove_tree(s, &p).await;
                }
                if !me.list_with(s, &p).await?.is_empty() {
                    return Err(VfsError::Other(format!("{}: the folder isn't empty.", rpath::base_name(&p))));
                }
                s.rmdir(&p).await.map_err(|x| map_err(x, &p))?;
                Ok(1)
            })
        })
        .await
    }

    async fn open_read(&self, path: &str, offset: u64) -> Result<Reader, VfsError> {
        let p = rpath::normalize(path);
        let mut s = self.pool.take().await?;
        let r = tmo(&p, async {
            // Some servers open the data connection before they find the file missing.
            if self.stat_with(&mut s, &p).await?.is_dir() {
                return Err(VfsError::Other(format!("{} is a folder.", rpath::base_name(&p))));
            }
            if offset > 0 {
                s.resume_transfer(offset as usize).await.map_err(|e| map_err(e, &p))?;
            }
            s.retr_as_stream(&p).await.map_err(|e| map_err(e, &p))
        })
        .await;
        match r {
            Ok(data) => Ok(Box::new(FtpReader { data: Some(data), conn: Some(s), pool: self.pool.clone(), finish: None })),
            Err(e) => {
                if !matches!(e, VfsError::Network(_)) {
                    self.pool.give(s);
                }
                Err(e)
            }
        }
    }

    async fn open_write(&self, path: &str, mode: WriteMode) -> Result<Writer, VfsError> {
        let p = rpath::normalize(path);
        let mut s = self.pool.take().await?;
        let r = tmo(&p, async {
            let cur = match self.stat_with(&mut s, &p).await {
                Ok(e) if e.is_dir() => return Err(VfsError::Exists(format!("{}: a folder has that name.", rpath::base_name(&p)))),
                Ok(e) => Some(e.size),
                Err(VfsError::NotFound(_)) => None,
                Err(e) => return Err(e),
            };
            if !self.exists_with(&mut s, &parent_of(&p)).await? {
                return Err(VfsError::NotFound(format!("{}: no such folder.", parent_of(&p))));
            }
            match mode {
                WriteMode::CreateNew if cur.is_some() => Err(VfsError::Exists(format!("{}: something with that name already exists.", rpath::base_name(&p)))),
                WriteMode::Resume(off) if off > 0 => match cur {
                    // Exactly the part kept: append the rest (APPE works everywhere).
                    Some(n) if n == off => s.append_with_stream(&p).await.map_err(|e| map_err(e, &p)),
                    // More than that: write from the offset (REST + STOR) after cutting the
                    // rest away is impossible over FTP, so the file starts again.
                    Some(n) if n > off => {
                        s.resume_transfer(off as usize).await.map_err(|e| map_err(e, &p))?;
                        s.put_with_stream(&p).await.map_err(|e| map_err(e, &p))
                    }
                    _ => Err(VfsError::Other(format!("{}: the partial file is shorter than expected.", rpath::base_name(&p)))),
                },
                _ => s.put_with_stream(&p).await.map_err(|e| map_err(e, &p)),
            }
        })
        .await;
        match r {
            Ok(data) => Ok(Box::new(FtpWriter { data: Some(data), conn: Some(s), pool: self.pool.clone(), finish: None })),
            Err(e) => {
                if !matches!(e, VfsError::Network(_)) {
                    self.pool.give(s);
                }
                Err(e)
            }
        }
    }

    async fn set_mtime(&self, path: &str, mtime: u64) -> Result<(), VfsError> {
        if !self.caps.mtime_set {
            return Err(VfsError::unsupported());
        }
        let p = rpath::normalize(path);
        let cmd = format!("MFMT {} {p}", format_mdtm(mtime.min(now_secs() + 86_400 * 365 * 50)));
        self.with(&p.clone(), |_, s| Box::pin(async move { s.custom_command(cmd, &[Status::File]).await.map(|_| ()).map_err(|e| map_err(e, &p)) })).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mlsd_and_list_lines_become_entries() {
        let e = parse_mlsx("type=file;size=11;modify=20200913122640;unix.mode=0644; héllo wörld.txt", "/srv", false).unwrap();
        assert_eq!((e.name.as_str(), e.path.as_str(), e.kind, e.size, e.mtime, e.perm), ("héllo wörld.txt", "/srv/héllo wörld.txt", Kind::File, 11, Some(1_600_000_000), Some(0o644)));
        assert_eq!(parse_mlsx("type=dir;modify=20200913122640; sub", "/", false).unwrap().kind, Kind::Dir);
        assert!(parse_mlsx("type=cdir; .", "/", false).is_none());
        assert!(parse_mlsx("type=pdir; ..", "/", false).is_none());
        let e = parse_mlsx("type=file;size=3; /srv/a b.txt", "/srv", true).unwrap();
        assert_eq!(e.name, "a b.txt");
        let l = parse_list("-rw-r--r-- 1 user group 1234 Nov 5 2018 example.txt", "/x").unwrap();
        assert_eq!((l.name.as_str(), l.kind, l.size), ("example.txt", Kind::File, 1234));
        // `LIST /x/example.txt`, answered with the name or the whole path; `LIST /x`; a folder.
        assert!(may_be_the_file_itself(std::slice::from_ref(&l), "/x/example.txt"));
        let whole = parse_list("-rw-r--r-- 1 user group 1234 Nov 5 2018 /x/example.txt", "/x/example.txt").unwrap();
        assert!(may_be_the_file_itself(&[whole], "/x/example.txt"));
        assert!(!may_be_the_file_itself(std::slice::from_ref(&l), "/x") && !may_be_the_file_itself(&[l.clone(), l], "/x/example.txt") && !may_be_the_file_itself(&[], "/x"));
        let l = parse_list("drwxr-xr-x 2 user group 4096 Nov 5 2018 docs", "/x").unwrap();
        assert_eq!(l.kind, Kind::Dir);
        let l = parse_list("10-19-20  03:19PM       <DIR>          pub", "/").unwrap();
        assert_eq!((l.name.as_str(), l.kind), ("pub", Kind::Dir));
    }

    /// EnvKit's own FTP server (libunftp, ftp.rs) on free loopback ports, user alice.
    async fn server(t: &std::path::Path, tls: Option<(std::path::PathBuf, std::path::PathBuf)>) -> (crate::services::ftp::Runtime, u16) {
        let root = t.join("root");
        std::fs::create_dir_all(root.join("conf")).unwrap();
        let users = crate::services::ftp::users_path(t);
        crate::services::ftp::add_user(&users, &root, "alice", "s3cret-pass", "").unwrap();
        let (port, passive) = crate::services::ftp::tests::free_ports();
        let rt = crate::services::ftp::Runtime::default();
        let spec = crate::services::ftp::StartSpec { bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port, passive, root, users, log: t.join("ftp.log"), tls, empty: t.join("empty") };
        rt.start(spec).await.unwrap();
        (rt, port)
    }

    fn cfg(port: u16, tls: FtpTls, pinned: Option<String>) -> FtpConfig {
        FtpConfig { host: "127.0.0.1".into(), port, user: "alice".into(), password: "s3cret-pass".into(), tls, passive: true, pinned, roots: Arc::new(crate::base::http_client::trusted_roots()) }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn plain_ftp_passes_the_conformance_suite() {
        let t = tempfile::tempdir().unwrap();
        let (rt, port) = server(t.path(), None).await;
        let v = FtpVfs::connect(cfg(port, FtpTls::None, None)).await.unwrap();
        crate::remote::vfs::conformance::run(&v, "/conf").await;
        // With LIST: a file, and a folder whose only file has its name.
        let mut plain = FtpVfs::connect(cfg(port, FtpTls::None, None)).await.unwrap();
        plain.mlsd = false;
        std::fs::create_dir_all(t.path().join("root/same")).unwrap();
        std::fs::write(t.path().join("root/same/same"), "x").unwrap();
        assert!(plain.children("/same/same").await.is_err());
        assert_eq!(plain.children("/same").await.unwrap().names.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["same"]);
        // A wrong password is a sign-in error, never a network one.
        let mut bad = cfg(port, FtpTls::None, None);
        bad.password = "nope-nope".into();
        assert!(matches!(FtpVfs::connect(bad).await, Err(ConnectError::Vfs(VfsError::Auth(_)))));
        // FTPS asked of a server without TLS says so.
        assert!(matches!(FtpVfs::connect(cfg(port, FtpTls::Explicit, None)).await, Err(ConnectError::Vfs(VfsError::Unsupported(_)))));
        rt.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ftps_asks_about_a_self_signed_certificate_then_passes_the_suite() {
        let t = tempfile::tempdir().unwrap();
        let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
        let (crt, key) = (t.path().join("ftp.crt"), t.path().join("ftp.key"));
        std::fs::write(&crt, ck.cert.pem()).unwrap();
        std::fs::write(&key, ck.key_pair.serialize_pem()).unwrap();
        let (rt, port) = server(t.path(), Some((crt, key))).await;
        let fp = match FtpVfs::connect(cfg(port, FtpTls::Explicit, None)).await {
            Err(ConnectError::Cert { fingerprint, changed }) => {
                assert!(!changed);
                fingerprint
            }
            Err(e) => panic!("expected a certificate question, got {e:?}"),
            Ok(_) => panic!("a self-signed certificate was accepted without a question"),
        };
        assert_eq!(fp, fingerprint(ck.cert.der()));
        // Another pinned certificate: the question says it changed.
        assert!(matches!(FtpVfs::connect(cfg(port, FtpTls::Explicit, Some("00:11".into()))).await, Err(ConnectError::Cert { changed: true, .. })));
        // Trusted: the data connections (TLS too) pass the same check.
        let v = FtpVfs::connect(cfg(port, FtpTls::Explicit, Some(fp))).await.unwrap();
        crate::remote::vfs::conformance::run(&v, "/conf").await;
        rt.stop().await;
    }

    #[test]
    fn mdtm_times_round_trip() {
        assert_eq!(parse_mdtm("20200913122640"), Some(1_600_000_000));
        assert_eq!(parse_mdtm("19700101000000.123"), Some(0));
        assert_eq!(format_mdtm(1_600_000_000), "20200913122640");
        assert_eq!(format_mdtm(951_782_400), "20000229000000");
        assert_eq!(parse_mdtm(&format_mdtm(1_234_567_890)), Some(1_234_567_890));
        assert_eq!(parse_mdtm("2020"), None);
    }

    #[test]
    fn replies_become_the_right_errors_without_secrets() {
        let r = |code: u32, text: &str| FtpError::UnexpectedResponse(suppaftp::types::Response { status: Status::from(code), body: format!("{code} {text}\r\n").into_bytes() });
        assert!(matches!(map_err(r(550, "No such file"), "/a"), VfsError::NotFound(_)));
        assert!(matches!(map_err(r(530, "Login incorrect"), "/a"), VfsError::Auth(_)));
        assert!(matches!(map_err(r(553, "nope"), "/a"), VfsError::Denied(_)));
        assert!(map_err(r(426, "aborted"), "/a").retryable());
        assert!(map_err(FtpError::ConnectionError(std::io::ErrorKind::ConnectionReset.into()), "/a").retryable());
        let dbg = format!("{:?}", FtpConfig { host: "h".into(), port: 21, user: "u".into(), password: "hunter2-pass".into(), tls: FtpTls::Explicit, passive: true, pinned: None, roots: Arc::new(rustls::RootCertStore::empty()) });
        assert!(!dbg.contains("hunter2"), "{dbg}");
    }
}
