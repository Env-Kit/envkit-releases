//! The one place russh is used (its API changes between minors; a bump touches this file).
//! A connection: TCP + SSH with keepalive, the host key decided by the caller (trust on first
//! use, asked in the window), then one sign-in method.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use russh::client::{self, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;

use crate::base::sync::Lock;

pub use russh::client::Msg;
pub use russh::{Channel, ChannelMsg};

/// The host key a server presented.
#[derive(Debug, Clone, PartialEq)]
pub struct SeenKey {
    pub kind: String,
    pub blob: String,
    pub fingerprint: String,
}

type Decide = Arc<dyn Fn(SeenKey) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// A connection the server opened back to us for a remote forward (`ssh -R`): the channel and
/// who connected on the server's side ("address:port").
pub struct Forwarded {
    pub channel: Channel<Msg>,
    pub originator: String,
}

/// The remote forwards (`ssh -R`) a connection asked the server for: the server-side port →
/// where its channels go. A channel for a port nobody asked for is refused.
#[derive(Clone, Default)]
pub struct Forwards(Arc<Mutex<HashMap<u32, tokio::sync::mpsc::UnboundedSender<Forwarded>>>>);

impl Forwards {
    pub fn add(&self, port: u32, tx: tokio::sync::mpsc::UnboundedSender<Forwarded>) {
        self.0.guard().insert(port, tx);
    }
    pub fn remove(&self, port: u32) {
        self.0.guard().remove(&port);
    }
    fn route(&self, port: u32) -> Option<tokio::sync::mpsc::UnboundedSender<Forwarded>> {
        self.0.guard().get(&port).cloned()
    }
}

pub struct Client {
    decide: Decide,
    seen: Arc<Mutex<Option<SeenKey>>>,
    forwards: Forwards,
    windows: Arc<AtomicBool>,
}

pub fn seen_key(key: &PublicKey) -> Option<SeenKey> {
    let line = key.to_openssh().ok()?;
    let mut p = line.split_whitespace();
    let (kind, blob) = (p.next()?.to_string(), p.next()?.to_string());
    let fingerprint = crate::base::ssh_keys::fingerprint(&blob)?;
    Some(SeenKey { kind, blob, fingerprint })
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let pk = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            // A host certificate: its key is what is trusted (no CA trust in EnvKit).
            PublicKeyOrCertificate::Certificate(c) => PublicKey::from(c.public_key().clone()),
        };
        let Some(seen) = seen_key(&pk) else { return Ok(false) };
        *self.seen.guard() = Some(seen.clone());
        Ok((self.decide)(seen).await)
    }

    async fn kex_done(&mut self, _: Option<&[u8]>, _: &russh::Names, session: &mut client::Session) -> Result<(), Self::Error> {
        self.windows.store(is_windows(session.remote_sshid()), Ordering::SeqCst);
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _connected_address: &str,
        connected_port: u32,
        originator_address: &str,
        originator_port: u32,
        reply: russh::client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(tx) = self.forwards.route(connected_port) else {
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        reply.accept().await;
        let _ = tx.send(Forwarded { channel, originator: format!("{originator_address}:{originator_port}") });
        Ok(())
    }
}

/// Windows' own OpenSSH server, by the version it opens with (`SSH-2.0-OpenSSH_for_Windows_9.5`).
fn is_windows(sshid: &[u8]) -> bool {
    String::from_utf8_lossy(sshid).contains("OpenSSH_for_Windows")
}

/// How the connection signs in.
#[allow(clippy::large_enum_variant)]
pub enum Credential {
    Key(PrivateKey),
    Password(String),
    Agent,
}

/// What went wrong, in words for the window (no host, user or secret in them: the caller adds
/// what the user typed when it shows the message).
#[derive(Debug, Clone, PartialEq)]
pub enum ConnError {
    /// The host key was refused (by the user, or changed).
    HostKeyRefused,
    Unreachable(String),
    Auth(String),
    /// A jump host refused to open the way to the next server.
    Tunnel(String),
    Other(String),
}

impl std::fmt::Display for ConnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnError::HostKeyRefused => write!(f, "The server's key was not trusted, so EnvKit did not sign in."),
            ConnError::Unreachable(m) | ConnError::Auth(m) | ConnError::Tunnel(m) | ConnError::Other(m) => write!(f, "{m}"),
        }
    }
}

/// Why SFTP did not start. "sender dropped" is the library's word for a file channel that closed
/// before the first answer: the server has SFTP switched on, but its program did not run.
pub fn sftp_not_started(e: russh_sftp::client::error::Error) -> String {
    match e.to_string() {
        m if m.contains("sender dropped") || m.contains("RecvError") => "SFTP didn't start: the server closed the file channel right away. Its SFTP program is missing or not allowed for this user.".into(),
        m => format!("SFTP didn't start ({m})."),
    }
}

/// How long a server may take to open the file channel (SFTP's own requests have a limit of 30 s
/// each after that). Its keepalives can go on while it never answers this one.
pub const SFTP_OPEN_LIMIT: Duration = Duration::from_secs(30);

/// A session channel; None when the server didn't answer within `limit`. One it confirms after
/// that, or after the caller went away, is closed: a server allows a connection only a few.
pub async fn open_channel(handle: &Arc<Handle<Client>>, limit: Duration) -> Option<Result<russh::Channel<Msg>, russh::Error>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = handle.clone();
    // Ends with the connection at the latest.
    tokio::spawn(async move {
        if let Err(Ok(late)) = tx.send(handle.channel_open_session().await) {
            let _ = late.close().await;
        }
    });
    tokio::time::timeout(limit, rx).await.ok()?.ok()
}

/// An SFTP session on a channel of its own; `limit` is for opening the channel.
pub async fn open_sftp(handle: &Arc<Handle<Client>>, limit: Duration) -> Result<Arc<SftpSession>, String> {
    let ch = open_channel(handle, limit).await.ok_or("The server didn't open a file channel in time. Try again, or connect again.")?.map_err(|e| format!("The server refused a file channel ({e})."))?;
    ch.request_subsystem(true, "sftp").await.map_err(|e| format!("The server has no SFTP ({e})."))?;
    let cfg = russh_sftp::client::Config { request_timeout_secs: 30, ..Default::default() };
    let s = SftpSession::new_with_config(ch.into_stream(), cfg).await.map_err(sftp_not_started)?;
    Ok(Arc::new(s))
}

/// Network-class failures a reconnect may fix.
pub fn retryable(e: &ConnError) -> bool {
    matches!(e, ConnError::Unreachable(_))
}

fn describe(e: &russh::Error) -> ConnError {
    use russh::Error as E;
    match e {
        E::UnknownKey => ConnError::HostKeyRefused,
        E::ConnectionTimeout | E::KeepaliveTimeout | E::InactivityTimeout => ConnError::Unreachable("The server stopped answering.".into()),
        E::Disconnect | E::HUP => ConnError::Unreachable("The server closed the connection.".into()),
        E::IO(io) => ConnError::Unreachable(io_message(io)),
        E::Keys(k) => ConnError::Auth(format!("The key could not be used ({k}).")),
        other => ConnError::Other(format!("SSH error: {other}")),
    }
}

fn io_message(e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::ConnectionRefused => "Nothing answers on that port (connection refused). Check the port and that the SSH server runs.".into(),
        K::TimedOut => "The server didn't answer in time. Check the address and your network.".into(),
        K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe | K::UnexpectedEof => "The connection was cut.".into(),
        K::NotFound => "That address could not be found.".into(),
        _ => format!("Could not reach the server ({e})."),
    }
}

/// At most three handshakes at once per server (sshd's MaxStartups drops more under load);
/// sessions already signed in are not limited.
fn gate(host: &str, port: u16) -> Arc<tokio::sync::Semaphore> {
    static G: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>> = OnceLock::new();
    G.get_or_init(Mutex::default).guard().entry(format!("{host}:{port}")).or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(3))).clone()
}

pub struct Connected {
    pub handle: Handle<Client>,
    pub key: Option<SeenKey>,
    pub forwards: Forwards,
    pub windows: Arc<AtomicBool>,
}

fn config() -> client::Config {
    client::Config {
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 4,
        inactivity_timeout: None,
        nodelay: true,
        ..Default::default()
    }
}

/// The TCP connection to a server (20 s to answer).
pub async fn connect_tcp(host: &str, port: u16) -> Result<tokio::net::TcpStream, ConnError> {
    let addr = (host.trim_start_matches('[').trim_end_matches(']').to_string(), port);
    let tcp = tokio::time::timeout(Duration::from_secs(20), tokio::net::TcpStream::connect(addr))
        .await
        .map_err(|_| ConnError::Unreachable("The server didn't answer in time. Check the address and your network.".into()))?
        .map_err(|e| ConnError::Unreachable(io_message(&e)))?;
    let _ = tcp.set_nodelay(true);
    Ok(tcp)
}

/// SSH over a stream already open to `host:port` (a TCP connection, or a tunnel through a jump
/// host), then one sign-in method. `decide` answers whether the presented host key is trusted (it
/// may wait for the user; its own timeout is the caller's).
pub async fn handshake<S, F, Fut>(stream: S, host: &str, port: u16, user: &str, cred: Credential, decide: F) -> Result<Connected, ConnError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    F: Fn(SeenKey) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = bool> + Send + 'static,
{
    let seen = Arc::new(Mutex::new(None));
    let decide: Decide = Arc::new(move |k| Box::pin(decide(k)));
    let forwards = Forwards::default();
    let windows = Arc::new(AtomicBool::new(false));
    let handler = Client { decide, seen: seen.clone(), forwards: forwards.clone(), windows: windows.clone() };
    let permit = gate(host, port).acquire_owned().await.map_err(|e| ConnError::Other(e.to_string()))?;
    // A key the decider refused shows up as UnknownKey.
    let mut handle = client::connect_stream(Arc::new(config()), stream, handler).await.map_err(|e| describe(&e))?;
    let key = seen.guard().clone();
    drop(permit);
    authenticate(&mut handle, user, cred).await?;
    Ok(Connected { handle, key, forwards, windows })
}

/// Connects and signs in. `decide` answers whether the presented host key is trusted (it may
/// wait for the user).
pub async fn connect<F, Fut>(host: &str, port: u16, user: &str, cred: Credential, decide: F) -> Result<Connected, ConnError>
where
    F: Fn(SeenKey) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = bool> + Send + 'static,
{
    let tcp = connect_tcp(host, port).await?;
    handshake(tcp, host, port, user, cred, decide).await
}

/// A byte stream to `host:port` opened by the jump host's SSH server (a `direct-tcpip` channel,
/// what `ssh -J` uses). The name is resolved by the jump host, not here.
pub async fn open_tunnel(handle: &Handle<Client>, host: &str, port: u16) -> Result<russh::ChannelStream<Msg>, ConnError> {
    let target = host.trim_start_matches('[').trim_end_matches(']');
    match tokio::time::timeout(Duration::from_secs(20), handle.channel_open_direct_tcpip(target, u32::from(port), "127.0.0.1", 0)).await {
        Err(_) => Err(ConnError::Unreachable(format!("{host}:{port} didn't answer in time through the jump host."))),
        Ok(Ok(ch)) => Ok(ch.into_stream()),
        Ok(Err(e)) => Err(tunnel_error(&e, host, port)),
    }
}

fn tunnel_error(e: &russh::Error, host: &str, port: u16) -> ConnError {
    use russh::ChannelOpenFailure as F;
    match e {
        russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited) => {
            ConnError::Tunnel("The jump host does not allow forwarding (AllowTcpForwarding is off in its sshd_config).".into())
        }
        russh::Error::ChannelOpenFailure(F::ConnectFailed) => ConnError::Unreachable(format!("The jump host could not reach {host}:{port}. Check the address, the port and that the jump host can reach it.")),
        russh::Error::ChannelOpenFailure(other) => ConnError::Tunnel(format!("The jump host refused the connection to {host}:{port} ({other:?}).")),
        other => describe(other),
    }
}

/// One hop of a chain: a jump host, or the server at the end.
pub struct Hop {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub cred: Credential,
    /// The session's name (for messages).
    pub label: String,
}

/// A signed-in connection through its jump hosts. `parents` (outermost first) carry the
/// tunnel: they must live as long as `handle`.
pub struct Chain {
    pub handle: Handle<Client>,
    pub key: Option<SeenKey>,
    pub parents: Vec<Arc<Handle<Client>>>,
    /// The remote forwards asked for on `handle` (the last hop).
    pub forwards: Forwards,
    /// The server (the last hop) is Windows' own OpenSSH: no /bin/sh there.
    pub windows: Arc<AtomicBool>,
}

impl Chain {
    /// Ends the connection, then the jump hosts' (innermost first).
    pub async fn disconnect(handle: &Handle<Client>, parents: &[Arc<Handle<Client>>]) {
        let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "en").await;
        disconnect_parents(parents).await;
    }
}

pub async fn disconnect_parents(parents: &[Arc<Handle<Client>>]) {
    for p in parents.iter().rev() {
        let _ = p.disconnect(russh::Disconnect::ByApplication, "", "en").await;
    }
}

/// What went wrong on which hop.
#[derive(Debug, Clone, PartialEq)]
pub struct HopError {
    /// The hop it was about (0 = the outermost jump host).
    pub hop: usize,
    pub count: usize,
    /// That hop's name, or the jump host's when the tunnel to the hop failed (`through`).
    pub label: String,
    /// The jump host could not open the way to this hop.
    pub through: bool,
    pub err: ConnError,
}

impl std::fmt::Display for HopError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.through {
            write!(f, "Through \"{}\": {}", self.label, self.err)
        } else if self.hop + 1 < self.count {
            write!(f, "Jump host \"{}\": {}", self.label, self.err)
        } else {
            write!(f, "{}", self.err)
        }
    }
}

/// Connects hop by hop: the first over TCP, each next one through a tunnel the one before opens.
/// `decide(hop, key)` answers for each hop's host key. A single hop is a plain [`connect`].
pub async fn connect_chain<F, Fut>(hops: Vec<Hop>, decide: F) -> Result<Chain, HopError>
where
    F: Fn(usize, SeenKey) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = bool> + Send + 'static,
{
    let count = hops.len();
    let mut parents: Vec<Arc<Handle<Client>>> = Vec::new();
    let mut prev_label = String::new();
    for (i, hop) in hops.into_iter().enumerate() {
        let d = decide.clone();
        let dec = move |k: SeenKey| d(i, k);
        let res = match parents.last() {
            None => match connect_tcp(&hop.host, hop.port).await {
                Ok(tcp) => handshake(tcp, &hop.host, hop.port, &hop.user, hop.cred, dec).await.map_err(|e| (e, false)),
                Err(e) => Err((e, false)),
            },
            Some(parent) => match open_tunnel(parent, &hop.host, hop.port).await {
                Ok(stream) => handshake(stream, &hop.host, hop.port, &hop.user, hop.cred, dec).await.map_err(|e| (e, false)),
                Err(e) => Err((e, true)),
            },
        };
        match res {
            Ok(c) if i + 1 == count => return Ok(Chain { handle: c.handle, key: c.key, parents, forwards: c.forwards, windows: c.windows }),
            Ok(c) => {
                parents.push(Arc::new(c.handle));
                prev_label = hop.label;
            }
            Err((err, through)) => {
                disconnect_parents(&parents).await;
                let label = if through { prev_label } else { hop.label };
                return Err(HopError { hop: i, count, label, through, err });
            }
        }
    }
    Err(HopError { hop: 0, count: 0, label: String::new(), through: false, err: ConnError::Other("Nothing to connect to.".into()) })
}

async fn authenticate(handle: &mut Handle<Client>, user: &str, cred: Credential) -> Result<(), ConnError> {
    let refused = |what: &str, r: russh::client::AuthResult| -> Result<(), ConnError> {
        match r {
            russh::client::AuthResult::Success => Ok(()),
            russh::client::AuthResult::Failure { remaining_methods, .. } => {
                let names: Vec<String> = remaining_methods.iter().map(|m| String::from(<&str>::from(m))).collect();
                Err(ConnError::Auth(if names.is_empty() { format!("The server refused the {what}.") } else { format!("The server refused the {what} (it accepts: {}).", names.join(", ")) }))
            }
        }
    };
    match cred {
        Credential::Password(pw) => {
            let r = handle.authenticate_password(user, pw).await.map_err(|e| describe(&e))?;
            refused("password", r)
        }
        Credential::Key(key) => {
            let hash = handle.best_supported_rsa_hash().await.map_err(|e| describe(&e))?.flatten();
            let r = handle.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await.map_err(|e| describe(&e))?;
            refused("key", r)
        }
        Credential::Agent => agent_auth(handle, user).await,
    }
}

#[cfg(windows)]
async fn agent_auth(handle: &mut Handle<Client>, user: &str) -> Result<(), ConnError> {
    use russh::keys::agent::client::AgentClient;
    // The OpenSSH agent service first, then Pageant.
    if let Ok(agent) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        if let Ok(()) = agent_try(handle, user, agent).await {
            return Ok(());
        }
    }
    match AgentClient::connect_pageant().await {
        Ok(agent) => agent_try(handle, user, agent).await,
        Err(_) => Err(ConnError::Auth("No SSH agent answered (start the OpenSSH Authentication Agent service or Pageant), or none of its keys was accepted.".into())),
    }
}

#[cfg(unix)]
async fn agent_auth(handle: &mut Handle<Client>, user: &str) -> Result<(), ConnError> {
    use russh::keys::agent::client::AgentClient;
    match AgentClient::connect_env().await {
        Ok(agent) => agent_try(handle, user, agent).await,
        Err(_) => Err(ConnError::Auth("No SSH agent answered (SSH_AUTH_SOCK is not set or its agent isn't running).".into())),
    }
}

async fn agent_try<S>(handle: &mut Handle<Client>, user: &str, mut agent: russh::keys::agent::client::AgentClient<S>) -> Result<(), ConnError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let ids = agent.request_identities().await.map_err(|e| ConnError::Auth(format!("The SSH agent didn't list its keys ({e}).")))?;
    if ids.is_empty() {
        return Err(ConnError::Auth("The SSH agent has no keys loaded.".into()));
    }
    let hash = handle.best_supported_rsa_hash().await.map_err(|e| describe(&e))?.flatten();
    for id in ids {
        let key = id.public_key().into_owned();
        let h: Option<HashAlg> = if matches!(key.algorithm(), russh::keys::Algorithm::Rsa { .. }) { hash } else { None };
        if let Ok(russh::client::AuthResult::Success) = handle.authenticate_publickey_with(user, key, h, &mut agent).await {
            return Ok(());
        }
    }
    Err(ConnError::Auth("The server accepted none of the SSH agent's keys.".into()))
}

/// Loads a private key file (OpenSSH, PEM or PKCS#8). `NeedPassphrase` when it is encrypted
/// and no (or a wrong) passphrase was given.
#[derive(Debug, PartialEq)]
pub enum KeyLoad {
    NeedPassphrase,
    Failed(String),
}

pub fn load_key(path: &std::path::Path, passphrase: Option<&str>) -> Result<PrivateKey, KeyLoad> {
    let text = std::fs::read_to_string(path).map_err(|e| KeyLoad::Failed(format!("Could not read the key file ({e}).")))?;
    match russh::keys::decode_secret_key(&text, passphrase) {
        Ok(k) => Ok(k),
        Err(russh::keys::Error::KeyIsEncrypted) => Err(KeyLoad::NeedPassphrase),
        // A wrong passphrase decrypts to garbage: the check bytes don't match.
        Err(_) if passphrase.is_some() && (text.contains("ENCRYPTED") || encrypted_openssh(&text)) => Err(KeyLoad::NeedPassphrase),
        Err(e) => Err(KeyLoad::Failed(format!("The key file could not be read ({e})."))),
    }
}

/// An OpenSSH-format key whose cipher isn't `none`.
fn encrypted_openssh(text: &str) -> bool {
    use base64::Engine as _;
    let body: String = text.lines().filter(|l| !l.starts_with("-----")).collect();
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(body.trim()) else { return false };
    // "openssh-key-v1\0" then a string: the cipher name.
    let Some(rest) = raw.strip_prefix(b"openssh-key-v1\0") else { return false };
    let Some(len) = rest.get(..4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize) else { return false };
    rest.get(4..4 + len).is_some_and(|c| c != b"none")
}

/// Round-trip time of one keepalive the server answers (ms).
pub async fn ping(handle: &Handle<Client>) -> Option<u64> {
    let t = std::time::Instant::now();
    tokio::time::timeout(Duration::from_secs(10), handle.send_ping()).await.ok()?.ok()?;
    Some(t.elapsed().as_millis() as u64)
}

/// Runs one command on its own exec channel of the connection; its stdout (at most 64 KB) once it
/// exits, or after `limit`.
pub async fn exec_output(handle: &Handle<Client>, command: &str, limit: Duration) -> Option<String> {
    exec_status(handle, command, limit, 64 * 1024).await.map(|(_, out)| out)
}

/// Runs one command on its own exec channel: (its exit status when the server sent one, its
/// stdout up to `max` bytes). None when no channel opened or `limit` passed first.
pub async fn exec_status(handle: &Handle<Client>, command: &str, limit: Duration, max: usize) -> Option<(Option<u32>, String)> {
    let run = async {
        let mut ch = handle.channel_open_session().await.ok()?;
        ch.exec(true, command).await.ok()?;
        let mut out = Vec::new();
        let mut status = None;
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    if out.len() < max {
                        out.extend_from_slice(&data[..data.len().min(max - out.len())]);
                    }
                }
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Some((status, String::from_utf8_lossy(&out).to_string()))
    };
    tokio::time::timeout(limit, run).await.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_file_channel_is_said_in_words() {
        use russh_sftp::client::error::Error;
        let closed = sftp_not_started(Error::UnexpectedBehavior("sender dropped".into()));
        assert!(closed.contains("the server closed the file channel") && !closed.contains("sender"), "{closed}");
        assert_eq!(sftp_not_started(Error::Timeout), "SFTP didn't start (Timeout).");
    }

    #[test]
    fn seen_key_matches_openssh_fingerprint() {
        let key = russh::keys::PrivateKey::random(&mut rand_core(), russh::keys::Algorithm::Ed25519).unwrap();
        let s = seen_key(key.public_key()).unwrap();
        assert_eq!(s.kind, "ssh-ed25519");
        assert_eq!(s.fingerprint, key.public_key().fingerprint(HashAlg::Sha256).to_string());
    }

    fn rand_core() -> impl rand::CryptoRng {
        rand::rng()
    }

    #[test]
    fn encrypted_key_needs_passphrase() {
        let d = tempfile::tempdir().unwrap();
        let key = russh::keys::PrivateKey::random(&mut rand_core(), russh::keys::Algorithm::Ed25519).unwrap();
        let enc = key.encrypt(&mut rand_core(), "pw").unwrap();
        let p = d.path().join("id");
        std::fs::write(&p, enc.to_openssh(russh::keys::ssh_key::LineEnding::LF).unwrap().as_bytes()).unwrap();
        assert_eq!(load_key(&p, None).err(), Some(KeyLoad::NeedPassphrase));
        assert_eq!(load_key(&p, Some("wrong")).err(), Some(KeyLoad::NeedPassphrase));
        assert_eq!(load_key(&p, Some("pw")).unwrap().public_key(), key.public_key());
        assert!(matches!(load_key(&d.path().join("missing"), None), Err(KeyLoad::Failed(_))));
    }

    #[test]
    fn reachability_errors_retry() {
        assert!(retryable(&ConnError::Unreachable("x".into())));
        assert!(!retryable(&ConnError::Auth("x".into())));
        assert!(!retryable(&ConnError::HostKeyRefused));
        assert!(!retryable(&ConnError::Tunnel("x".into())));
    }

    #[test]
    fn hop_errors_name_the_hop() {
        let e = |hop, through, label: &str, err| HopError { hop, count: 3, label: label.into(), through, err };
        assert_eq!(e(0, false, "bastion", ConnError::Auth("The server refused the password.".into())).to_string(), "Jump host \"bastion\": The server refused the password.");
        assert_eq!(e(2, true, "inner", ConnError::Unreachable("The jump host could not reach db:22.".into())).to_string(), "Through \"inner\": The jump host could not reach db:22.");
        // The server at the end: its own words, as without a jump host.
        assert_eq!(e(2, false, "db", ConnError::HostKeyRefused).to_string(), ConnError::HostKeyRefused.to_string());
        assert!(retryable(&e(1, true, "x", ConnError::Unreachable("x".into())).err));
    }

    #[test]
    fn tunnel_refusals_are_explained() {
        use russh::ChannelOpenFailure as F;
        let m = tunnel_error(&russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited), "db", 22);
        assert!(matches!(&m, ConnError::Tunnel(t) if t.contains("AllowTcpForwarding")), "{m:?}");
        let m = tunnel_error(&russh::Error::ChannelOpenFailure(F::ConnectFailed), "db", 2222);
        assert!(matches!(&m, ConnError::Unreachable(t) if t.contains("db:2222")), "{m:?}");
    }
}
