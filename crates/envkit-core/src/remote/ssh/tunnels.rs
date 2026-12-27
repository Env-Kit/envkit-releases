//! Servers → a session → Port forwarding: SSH tunnels like `ssh -L`, `ssh -R` and `ssh -D`
//! (MobaXterm's tunnel manager), each saved with its session (no secret in them).
//!
//! A session with a running tunnel has ONE connection of its own for all of them (a
//! [`FilesConn`] without SFTP: the terminal tabs' sign-in, jump hosts, saved secrets and host-key
//! questions); it is closed when the session's last tunnel stops, and every tunnel stops when
//! the daemon quits ([`stop_all`]).
//!
//! - local (`-L`): EnvKit listens on bind:port here; each connection goes to target:port as the
//!   server sees it (a `direct-tcpip` channel, so the server resolves the name).
//! - remote (`-R`): the server listens on bind:port there (`tcpip-forward`); each connection comes
//!   back over the SSH connection and EnvKit connects it to target:port on this computer.
//! - dynamic (`-D`): a SOCKS 4/4a/5 proxy here (no sign-in, CONNECT only); each connection goes
//!   where the client asks, through the server.
//!
//! Binding to loopback is the default; anything else is what the user picked on purpose: the
//! window asks before it saves 0.0.0.0 / ::, and `ssh.saveTunnel` refuses such an address unless
//! the call says `allowNonLoopback: true`. A file (import) never brings one: its tunnels are put
//! back on 127.0.0.1.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

use super::headless::FilesConn;
use super::manager::{Secrets, Target};
use super::store;
use crate::base::sync::Lock;

type Handle = russh::client::Handle<super::transport::Client>;

/// The most tunnels one session keeps.
pub const MAX_TUNNELS: usize = 20;
const OPEN_WAIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TunnelKind {
    Local,
    Remote,
    Dynamic,
}

/// One saved tunnel. `bind_*` is where it listens (this computer for local/dynamic, the server
/// for remote); `target_*` where its connections go (none for dynamic).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    pub id: String,
    pub kind: TunnelKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default = "loopback")]
    pub bind_host: String,
    pub bind_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_port: Option<u16>,
}

fn loopback() -> String {
    "127.0.0.1".into()
}

fn new_id() -> String {
    format!("t{}", crate::base::broker_protocol::random_hex(6))
}

/// `localhost`, 127.x and ::1.
pub fn is_loopback(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn port_of(v: Option<&Value>) -> Option<u16> {
    let v = v?;
    v.as_u64().or_else(|| v.as_str().and_then(|x| x.trim().parse().ok())).and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0)
}

/// The tunnel the window sent, checked and cleaned. `id` missing: a new one.
pub fn from_input(v: &Value) -> Result<Tunnel, String> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    let kind: TunnelKind = serde_json::from_value(v.get("kind").cloned().unwrap_or(Value::Null)).map_err(|_| "Pick the kind of tunnel (local, remote or dynamic).")?;
    let mut bind_host = s("bindHost").trim_start_matches('[').trim_end_matches(']').to_string();
    if bind_host.is_empty() {
        bind_host = loopback();
    }
    if !bind_host.eq_ignore_ascii_case("localhost") && bind_host.parse::<IpAddr>().is_err() {
        return Err("Listen on an IP address (127.0.0.1 for this computer only, 0.0.0.0 for every network).".into());
    }
    let bind_port = port_of(v.get("bindPort")).ok_or("Enter the port to listen on (1 to 65535).")?;
    let (target_host, target_port) = if kind == TunnelKind::Dynamic {
        (None, None)
    } else {
        let mut h = s("targetHost").trim_start_matches('[').trim_end_matches(']').to_string();
        if h.is_empty() {
            h = loopback();
        }
        if !crate::base::ssh_keys::valid_host(&h) {
            return Err("Enter the address to forward to (a host name or an IP address).".into());
        }
        let p = port_of(v.get("targetPort")).ok_or("Enter the port to forward to (1 to 65535).")?;
        (Some(h), Some(p))
    };
    let name = Some(s("name")).filter(|n| !n.is_empty());
    if name.as_ref().is_some_and(|n| n.chars().count() > 60) {
        return Err("Use a shorter name (60 characters at most).".into());
    }
    let id = Some(s("id")).filter(|i| store::valid_id(i)).unwrap_or_else(new_id);
    Ok(Tunnel { id, kind, name, bind_host, bind_port, target_host, target_port })
}

/// A session's tunnels as a file brings them (an import): the valid ones, at most [`MAX_TUNNELS`].
/// One listening on another address than loopback is put back on 127.0.0.1 (nobody confirmed
/// opening a port to the network on this computer or the server).
pub fn list_from_input(v: Option<&Value>) -> Vec<Tunnel> {
    let mut out: Vec<Tunnel> = Vec::new();
    for t in v.and_then(Value::as_array).into_iter().flatten() {
        if out.len() >= MAX_TUNNELS {
            break;
        }
        if let Ok(mut t) = from_input(t) {
            if !is_loopback(&t.bind_host) {
                t.bind_host = loopback();
            }
            if out.iter().any(|o| o.id == t.id) {
                t.id = new_id();
            }
            out.push(t);
        }
    }
    out
}

/// Adds or replaces a tunnel of a session (a running one can't be edited). Listening on another
/// address than loopback needs `allow_non_loopback` (the window's confirm box said yes).
pub fn save(root: &Path, session_id: &str, t: Tunnel, allow_non_loopback: bool) -> Result<Tunnel, String> {
    if !allow_non_loopback && !is_loopback(&t.bind_host) {
        return Err(format!("Listening on {} opens the port to other computers. Confirm it in the window (allowNonLoopback), or use 127.0.0.1.", t.bind_host));
    }
    if tunnels(root).is_running(session_id, &t.id) {
        return Err("Stop this tunnel before you change it.".into());
    }
    store::update(root, |f| {
        let s = f.sessions.iter_mut().find(|s| s.id == session_id).ok_or("That session no longer exists.")?;
        let local_side = |x: &Tunnel| x.kind != TunnelKind::Remote;
        if let Some(o) = s.tunnels.iter().find(|o| o.id != t.id && local_side(o) == local_side(&t) && o.bind_port == t.bind_port) {
            let other = o.name.clone().unwrap_or_else(|| format!("{}", o.bind_port));
            return Err(format!("The tunnel \"{other}\" of this server already listens on port {}. Pick another port.", t.bind_port));
        }
        if let Some(o) = s.tunnels.iter_mut().find(|o| o.id == t.id) {
            *o = t.clone();
        } else {
            if s.tunnels.len() >= MAX_TUNNELS {
                return Err(format!("A server keeps at most {MAX_TUNNELS} tunnels."));
            }
            s.tunnels.push(t.clone());
        }
        Ok(t)
    })
}

/// Forgets a tunnel (stopping it first).
pub async fn delete(root: &Path, session_id: &str, tunnel_id: &str) -> Result<bool, String> {
    tunnels(root).stop(session_id, tunnel_id).await;
    store::update(root, |f| {
        let Some(s) = f.sessions.iter_mut().find(|s| s.id == session_id) else { return Ok(false) };
        let n = s.tunnels.len();
        s.tunnels.retain(|t| t.id != tunnel_id);
        Ok(s.tunnels.len() != n)
    })
}

// ---- running tunnels ----

struct Run {
    tunnel: Tunnel,
    /// `waiting` (for the sign-in), `starting`, `listening`, `failed`.
    phase: Mutex<String>,
    error: Mutex<Option<String>>,
    /// Why the last connection through it failed (it keeps listening).
    last_error: Mutex<Option<String>>,
    clients: AtomicUsize,
    served: AtomicU64,
    task: Mutex<Option<JoinHandle<()>>>,
    /// The handle a remote forward was asked on (to cancel it on stop).
    remote_on: Mutex<Option<(Arc<Handle>, super::transport::Forwards)>>,
}

impl Run {
    fn new(tunnel: Tunnel) -> Self {
        Run {
            tunnel,
            phase: Mutex::new("waiting".into()),
            error: Mutex::new(None),
            last_error: Mutex::new(None),
            clients: AtomicUsize::new(0),
            served: AtomicU64::new(0),
            task: Mutex::new(None),
            remote_on: Mutex::new(None),
        }
    }
    fn set(&self, phase: &str, error: Option<String>) {
        *self.phase.guard() = phase.into();
        *self.error.guard() = error;
    }
    fn phase(&self) -> String {
        self.phase.guard().clone()
    }
    /// `waiting` → `starting` in one step under the phase lock: true for the one caller that
    /// gets to spawn the tunnel's task (the connected callback and a start() can both try).
    fn begin(&self) -> bool {
        let mut p = self.phase.guard();
        if *p != "waiting" {
            return false;
        }
        *p = "starting".into();
        *self.error.guard() = None;
        true
    }
    fn view(&self, session_id: &str) -> Value {
        json!({
            "sessionId": session_id, "tunnelId": self.tunnel.id, "phase": self.phase(), "error": *self.error.guard(),
            "lastError": *self.last_error.guard(), "clients": self.clients.load(Ordering::SeqCst), "served": self.served.load(Ordering::SeqCst),
        })
    }
}

pub struct Tunnels {
    root: PathBuf,
    me: Weak<Tunnels>,
    conns: Mutex<HashMap<String, Arc<FilesConn>>>,
    /// Session id → tunnel id → run.
    runs: Mutex<HashMap<String, HashMap<String, Arc<Run>>>>,
    /// One start/stop at a time per session: a stop closing the session's connection can't
    /// race a start reusing it (its listener would be left on a closed connection).
    ops: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

pub fn tunnels(root: &Path) -> Arc<Tunnels> {
    static T: OnceLock<Mutex<HashMap<PathBuf, Arc<Tunnels>>>> = OnceLock::new();
    T.get_or_init(Mutex::default)
        .guard()
        .entry(root.to_path_buf())
        .or_insert_with(|| Arc::new_cyclic(|me| Tunnels { root: root.to_path_buf(), me: me.clone(), conns: Mutex::default(), runs: Mutex::default(), ops: Mutex::default() }))
        .clone()
}

/// Every tunnel of every data dir stops (the daemon quits).
pub async fn stop_all(root: &Path) {
    let t = tunnels(root);
    let _ = tokio::time::timeout(Duration::from_secs(3), t.stop_everything()).await;
}

impl Tunnels {
    fn session_lock(&self, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.ops.guard().entry(session_id.to_string()).or_default().clone()
    }

    fn is_running(&self, session_id: &str, tunnel_id: &str) -> bool {
        self.runs.guard().get(session_id).is_some_and(|m| m.contains_key(tunnel_id))
    }

    /// The connections' and running tunnels' state for the window.
    pub fn view(&self) -> Value {
        let conns: Vec<(String, Arc<FilesConn>)> = self.conns.guard().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let conns: Vec<Value> = conns.iter().map(|(sid, c)| json!({ "sessionId": sid, "state": c.state(), "via": c.view()["via"] })).collect();
        let runs: Vec<Value> = self.runs.guard().iter().flat_map(|(sid, m)| m.values().map(|r| r.view(sid)).collect::<Vec<_>>()).collect();
        json!({ "conns": conns, "runs": runs })
    }

    /// Starts a saved tunnel: its session's connection signs in (or is reused), then it listens.
    /// A failed one is started again; a running one is left as it is.
    pub async fn start(&self, session_id: &str, tunnel_id: &str, secrets: Secrets) -> Result<(), String> {
        let lock = self.session_lock(session_id);
        let _one = lock.lock().await;
        let session = store::get(&self.root, session_id).ok_or("That session no longer exists.")?;
        let tunnel = session.tunnels.iter().find(|t| t.id == tunnel_id).cloned().ok_or("That tunnel no longer exists.")?;
        {
            let mut runs = self.runs.guard();
            let m = runs.entry(session_id.to_string()).or_default();
            match m.get(tunnel_id) {
                Some(r) if r.phase() != "failed" => {}
                _ => {
                    let run = Arc::new(Run::new(tunnel));
                    if let Some(old) = m.insert(tunnel_id.to_string(), run) {
                        abort(&old);
                    }
                }
            }
        }
        let conn = {
            let mut conns = self.conns.guard();
            conns
                .entry(session_id.to_string())
                .or_insert_with(|| {
                    let me = self.me.clone();
                    let sid = session_id.to_string();
                    let changed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                        let (me, sid) = (me.clone(), sid.clone());
                        if let Ok(rt) = tokio::runtime::Handle::try_current() {
                            rt.spawn(async move {
                                if let Some(t) = me.upgrade() {
                                    t.reconcile(&sid);
                                }
                            });
                        }
                    });
                    let c = FilesConn::plain(&self.root, Target::from_session(&session), changed);
                    self.watch(session_id);
                    c
                })
                .clone()
        };
        if conn.phase() == "connected" {
            self.reconcile(session_id);
        } else {
            conn.connect(Target::from_session(&session), secrets);
        }
        Ok(())
    }

    /// Notices a connection that dropped by itself (a jump host went away) while tunnels run on it.
    fn watch(&self, session_id: &str) {
        let me = self.me.clone();
        let sid = session_id.to_string();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let Some(t) = me.upgrade() else { return };
                let Some(c) = t.conns.guard().get(&sid).cloned() else { return };
                // phase() reads a dead connection as closed, which calls reconcile.
                let _ = c.phase();
            }
        });
    }

    pub fn answer_host_key(&self, session_id: &str, trust: bool, replace: bool) -> Result<(), String> {
        let c = self.conns.guard().get(session_id).cloned().ok_or("Nothing is waiting for an answer for this server.")?;
        c.answer_host_key(trust, replace)
    }

    /// Follows the session's connection: connected → its waiting tunnels start; lost → the
    /// running ones fail with the reason.
    fn reconcile(&self, session_id: &str) {
        let Some(conn) = self.conns.guard().get(session_id).cloned() else { return };
        let runs: Vec<Arc<Run>> = self.runs.guard().get(session_id).map(|m| m.values().cloned().collect()).unwrap_or_default();
        let phase = conn.phase();
        match phase.as_str() {
            "connected" => {
                let Some(handle) = conn.handle() else { return };
                for r in runs.iter().filter(|r| r.begin()) {
                    let task = tokio::spawn(run_tunnel(r.clone(), handle.clone(), conn.clone()));
                    *r.task.guard() = Some(task);
                }
            }
            "closed" => {
                let reason = conn.state()["reason"].as_str().unwrap_or("The connection to the server was closed.").to_string();
                for r in runs.iter().filter(|r| matches!(r.phase().as_str(), "starting" | "listening")) {
                    abort(r);
                    r.set("failed", Some(reason.clone()));
                }
            }
            // `failed` (a sign-in question or error): the tunnels wait; the window shows why.
            _ => {}
        }
    }

    /// Stops a tunnel; the session's connection closes with its last one.
    pub async fn stop(&self, session_id: &str, tunnel_id: &str) {
        let lock = self.session_lock(session_id);
        let _one = lock.lock().await;
        self.stop_locked(session_id, tunnel_id).await;
    }

    /// [`Self::stop`] with the session's lock held.
    async fn stop_locked(&self, session_id: &str, tunnel_id: &str) {
        let (run, last) = {
            let mut runs = self.runs.guard();
            let Some(m) = runs.get_mut(session_id) else { return };
            let run = m.remove(tunnel_id);
            let last = m.is_empty();
            if last {
                runs.remove(session_id);
            }
            (run, last)
        };
        if let Some(r) = run {
            finish(&r).await;
        }
        if last {
            self.close_if_idle(session_id).await;
        }
    }

    /// Closes the session's connection when no tunnel of it is left (checked under the runs lock,
    /// so a tunnel added meanwhile keeps it).
    async fn close_if_idle(&self, session_id: &str) {
        let c = {
            let runs = self.runs.guard();
            if runs.get(session_id).is_some_and(|m| !m.is_empty()) {
                return;
            }
            self.conns.guard().remove(session_id)
        };
        if let Some(c) = c {
            c.close().await;
        }
    }

    /// Stops the running tunnels of a session whose saved tunnel is gone or changed (an import
    /// replaced the session's tunnels).
    pub async fn stop_unsaved(&self, session_id: &str) {
        let saved = store::get(&self.root, session_id).map(|s| s.tunnels).unwrap_or_default();
        let running: Vec<(String, Tunnel)> = self.runs.guard().get(session_id).map(|m| m.iter().map(|(k, r)| (k.clone(), r.tunnel.clone())).collect()).unwrap_or_default();
        for (id, t) in running {
            if !saved.contains(&t) {
                self.stop(session_id, &id).await;
            }
        }
    }

    /// The sessions with a running tunnel.
    pub fn running_sessions(&self) -> Vec<String> {
        self.runs.guard().keys().cloned().collect()
    }

    /// Stops every tunnel of a session (it was deleted).
    pub async fn stop_session(&self, session_id: &str) {
        let lock = self.session_lock(session_id);
        let _one = lock.lock().await;
        let ids: Vec<String> = self.runs.guard().get(session_id).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        for id in ids {
            self.stop_locked(session_id, &id).await;
        }
        self.close_if_idle(session_id).await;
    }

    async fn stop_everything(&self) {
        // One lock at a time (close_if_idle takes runs, then conns).
        let mut sids: Vec<String> = self.conns.guard().keys().cloned().collect();
        sids.extend(self.running_sessions());
        sids.sort();
        sids.dedup();
        for sid in sids {
            self.stop_session(&sid).await;
        }
    }
}

fn abort(r: &Run) {
    if let Some(t) = r.task.guard().take() {
        t.abort();
    }
    r.clients.store(0, Ordering::SeqCst);
}

/// Aborts the tunnel's tasks (its listener and every connection through it) and takes a remote
/// forward back from the server.
async fn finish(r: &Run) {
    abort(r);
    let on = r.remote_on.guard().take();
    if let Some((h, routes)) = on {
        routes.remove(u32::from(r.tunnel.bind_port));
        let _ = tokio::time::timeout(Duration::from_secs(3), h.cancel_tcpip_forward(r.tunnel.bind_host.clone(), u32::from(r.tunnel.bind_port))).await;
    }
}

/// Why listening here failed, in plain words.
pub fn bind_error(e: &std::io::Error, host: &str, port: u16) -> String {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::AddrInUse => format!("Port {port} is already in use on this computer. Pick another port, or stop the program that uses it."),
        K::PermissionDenied => format!("This computer doesn't allow listening on port {port} (ports below 1024 can need administrator rights, and Windows reserves some ports). Pick a port above 1024."),
        K::AddrNotAvailable => format!("{host} isn't an address of this computer. Use 127.0.0.1, or 0.0.0.0 for every network."),
        _ => format!("Could not listen on {host}:{port} ({e})."),
    }
}

/// Why the server didn't open the way to target, in plain words.
pub fn open_error(e: &russh::Error, host: &str, port: u16) -> String {
    use russh::ChannelOpenFailure as F;
    match e {
        russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited) => "The server refuses port forwarding (AllowTcpForwarding is off in its sshd_config).".into(),
        russh::Error::ChannelOpenFailure(F::ConnectFailed) => format!("The server could not reach {host}:{port}. Check the address and that something listens there."),
        russh::Error::ChannelOpenFailure(other) => format!("The server refused the connection to {host}:{port} ({other:?})."),
        other => format!("The connection to {host}:{port} failed ({other})."),
    }
}

fn split_host(h: &str) -> String {
    h.trim_start_matches('[').trim_end_matches(']').to_string()
}

async fn run_tunnel(r: Arc<Run>, handle: Arc<Handle>, conn: Arc<FilesConn>) {
    let t = r.tunnel.clone();
    match t.kind {
        TunnelKind::Local | TunnelKind::Dynamic => {
            let listener = match TcpListener::bind((split_host(&t.bind_host).as_str(), t.bind_port)).await {
                Ok(l) => l,
                Err(e) => return r.set("failed", Some(bind_error(&e, &t.bind_host, t.bind_port))),
            };
            r.set("listening", None);
            let mut set = JoinSet::new();
            loop {
                tokio::select! {
                    acc = listener.accept() => {
                        let (sock, peer) = match acc {
                            Ok(x) => x,
                            Err(e) => {
                                // A lasting error (too many open files) would spin: say it, wait a bit.
                                *r.last_error.guard() = Some(format!("Could not accept a connection ({e})."));
                                tokio::time::sleep(Duration::from_millis(100)).await;
                                continue;
                            }
                        };
                        let _ = sock.set_nodelay(true);
                        let (r2, h2) = (r.clone(), handle.clone());
                        set.spawn(async move {
                            r2.clients.fetch_add(1, Ordering::SeqCst);
                            r2.served.fetch_add(1, Ordering::SeqCst);
                            if let Err(m) = serve_local(&r2.tunnel, sock, peer, &h2).await {
                                *r2.last_error.guard() = Some(m);
                            }
                            r2.clients.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Some(_) = set.join_next(), if !set.is_empty() => {}
                }
            }
        }
        TunnelKind::Remote => {
            let Some(forwards) = conn.forwards() else { return r.set("failed", Some("The connection to the server was closed.".into())) };
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let port = u32::from(t.bind_port);
            forwards.add(port, tx);
            let asked = tokio::time::timeout(OPEN_WAIT, handle.tcpip_forward(t.bind_host.clone(), port)).await;
            match asked {
                Ok(Ok(_)) => {}
                Ok(Err(russh::Error::RequestDenied)) => {
                    forwards.remove(port);
                    return r.set(
                        "failed",
                        Some(format!("The server refused to listen on {}:{}. The port may be in use on the server, or remote forwarding is off there (AllowTcpForwarding in sshd_config).", t.bind_host, t.bind_port)),
                    );
                }
                Ok(Err(e)) => {
                    forwards.remove(port);
                    return r.set("failed", Some(format!("The server didn't set up the forward ({e}).")));
                }
                Err(_) => {
                    forwards.remove(port);
                    return r.set("failed", Some("The server didn't answer the forwarding request in time.".into()));
                }
            }
            *r.remote_on.guard() = Some((handle.clone(), forwards.clone()));
            r.set("listening", None);
            let mut set = JoinSet::new();
            loop {
                tokio::select! {
                    got = rx.recv() => {
                        let Some(fwd) = got else { return };
                        let r2 = r.clone();
                        set.spawn(async move {
                            r2.clients.fetch_add(1, Ordering::SeqCst);
                            r2.served.fetch_add(1, Ordering::SeqCst);
                            let host = r2.tunnel.target_host.clone().unwrap_or_else(loopback);
                            let port = r2.tunnel.target_port.unwrap_or(0);
                            match tokio::time::timeout(OPEN_WAIT, TcpStream::connect((split_host(&host).as_str(), port))).await {
                                Ok(Ok(mut tcp)) => {
                                    let _ = tcp.set_nodelay(true);
                                    let mut s = fwd.channel.into_stream();
                                    let _ = tokio::io::copy_bidirectional(&mut s, &mut tcp).await;
                                }
                                Ok(Err(e)) => *r2.last_error.guard() = Some(format!("Nothing answers on {host}:{port} on this computer ({e}).")),
                                Err(_) => *r2.last_error.guard() = Some(format!("{host}:{port} on this computer didn't answer in time.")),
                            }
                            r2.clients.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Some(_) = set.join_next(), if !set.is_empty() => {}
                }
            }
        }
    }
}

/// One connection to a local or dynamic tunnel: where it goes (SOCKS asks the client), then the
/// bytes both ways over a `direct-tcpip` channel.
async fn serve_local(t: &Tunnel, mut sock: TcpStream, peer: std::net::SocketAddr, handle: &Handle) -> Result<(), String> {
    let (host, port, socks) = match t.kind {
        TunnelKind::Dynamic => {
            let req = tokio::time::timeout(OPEN_WAIT, socks_request(&mut sock)).await.map_err(|_| "A SOCKS client didn't finish its request.".to_string())??;
            (req.host.clone(), req.port, Some(req))
        }
        _ => (t.target_host.clone().unwrap_or_else(loopback), t.target_port.unwrap_or(0), None),
    };
    let opened = tokio::time::timeout(OPEN_WAIT, handle.channel_open_direct_tcpip(split_host(&host), u32::from(port), peer.ip().to_string(), u32::from(peer.port()))).await;
    let ch = match opened {
        Ok(Ok(ch)) => ch,
        Ok(Err(e)) => {
            if let Some(s) = &socks {
                let refused = matches!(e, russh::Error::ChannelOpenFailure(russh::ChannelOpenFailure::AdministrativelyProhibited));
                let _ = sock.write_all(&s.reply(false, refused)).await;
            }
            return Err(open_error(&e, &host, port));
        }
        Err(_) => {
            if let Some(s) = &socks {
                let _ = sock.write_all(&s.reply(false, false)).await;
            }
            return Err(format!("{host}:{port} didn't answer in time through the server."));
        }
    };
    if let Some(s) = &socks {
        sock.write_all(&s.reply(true, false)).await.map_err(|e| e.to_string())?;
    }
    let mut stream = ch.into_stream();
    let _ = tokio::io::copy_bidirectional(&mut stream, &mut sock).await;
    Ok(())
}

/// A SOCKS CONNECT request: where to, and which version to answer in.
#[derive(Debug, Clone, PartialEq)]
pub struct SocksRequest {
    pub host: String,
    pub port: u16,
    pub v5: bool,
}

impl SocksRequest {
    /// The answer: success, or refused (not allowed by the server / could not connect).
    pub fn reply(&self, ok: bool, not_allowed: bool) -> Vec<u8> {
        if self.v5 {
            let code = if ok { 0 } else if not_allowed { 2 } else { 5 };
            vec![5, code, 0, 1, 0, 0, 0, 0, 0, 0]
        } else {
            vec![0, if ok { 0x5a } else { 0x5b }, 0, 0, 0, 0, 0, 0]
        }
    }
}

async fn read_until_nul<S: tokio::io::AsyncRead + Unpin>(s: &mut S) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let b = s.read_u8().await.map_err(|e| e.to_string())?;
        if b == 0 {
            return Ok(out);
        }
        if out.len() >= 255 {
            return Err("A SOCKS request was too long.".into());
        }
        out.push(b);
    }
}

/// Reads a SOCKS 4/4a/5 handshake up to its CONNECT request (SOCKS 5: "no sign-in" only; a
/// command other than CONNECT is answered "not supported" and refused).
pub async fn socks_request<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(s: &mut S) -> Result<SocksRequest, String> {
    let io = |e: std::io::Error| e.to_string();
    let ver = s.read_u8().await.map_err(io)?;
    match ver {
        5 => {
            let n = s.read_u8().await.map_err(io)?;
            let mut methods = vec![0u8; usize::from(n)];
            s.read_exact(&mut methods).await.map_err(io)?;
            if !methods.contains(&0) {
                let _ = s.write_all(&[5, 0xff]).await;
                return Err("A SOCKS client asked for a sign-in; EnvKit's SOCKS proxy has none (it only listens where you chose).".into());
            }
            s.write_all(&[5, 0]).await.map_err(io)?;
            let mut head = [0u8; 4];
            s.read_exact(&mut head).await.map_err(io)?;
            if head[0] != 5 {
                return Err("That isn't a SOCKS 5 request.".into());
            }
            let host = match head[3] {
                1 => {
                    let mut a = [0u8; 4];
                    s.read_exact(&mut a).await.map_err(io)?;
                    std::net::Ipv4Addr::from(a).to_string()
                }
                3 => {
                    let len = s.read_u8().await.map_err(io)?;
                    let mut name = vec![0u8; usize::from(len)];
                    s.read_exact(&mut name).await.map_err(io)?;
                    String::from_utf8(name).map_err(|_| "A SOCKS request named a host that isn't text.".to_string())?
                }
                4 => {
                    let mut a = [0u8; 16];
                    s.read_exact(&mut a).await.map_err(io)?;
                    std::net::Ipv6Addr::from(a).to_string()
                }
                _ => return Err("A SOCKS request had an unknown address type.".into()),
            };
            let port = s.read_u16().await.map_err(io)?;
            if head[1] != 1 {
                let _ = s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                return Err("A SOCKS client asked for something other than CONNECT (only CONNECT is supported).".into());
            }
            Ok(SocksRequest { host, port, v5: true })
        }
        4 => {
            let cmd = s.read_u8().await.map_err(io)?;
            let port = s.read_u16().await.map_err(io)?;
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await.map_err(io)?;
            let _user = read_until_nul(s).await?;
            // SOCKS 4a: 0.0.0.x (x ≠ 0) means a host name follows.
            let host = if a[0] == 0 && a[1] == 0 && a[2] == 0 && a[3] != 0 {
                String::from_utf8(read_until_nul(s).await?).map_err(|_| "A SOCKS request named a host that isn't text.".to_string())?
            } else {
                std::net::Ipv4Addr::from(a).to_string()
            };
            if cmd != 1 {
                let _ = s.write_all(&[0, 0x5b, 0, 0, 0, 0, 0, 0]).await;
                return Err("A SOCKS client asked for something other than CONNECT (only CONNECT is supported).".into());
            }
            Ok(SocksRequest { host, port, v5: false })
        }
        _ => Err("That isn't a SOCKS request (the dynamic tunnel speaks SOCKS 4 and 5).".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_checked_and_defaults_to_loopback() {
        let t = from_input(&json!({ "kind": "local", "bindPort": 8080, "targetHost": "db.internal", "targetPort": "5432" })).unwrap();
        assert_eq!((t.bind_host.as_str(), t.bind_port, t.target_host.as_deref(), t.target_port), ("127.0.0.1", 8080, Some("db.internal"), Some(5432)));
        assert!(t.id.starts_with('t'));
        let d = from_input(&json!({ "kind": "dynamic", "bindPort": 1080, "targetHost": "x", "targetPort": 1 })).unwrap();
        assert_eq!((d.target_host, d.target_port), (None, None));
        let r = from_input(&json!({ "kind": "remote", "bindHost": "0.0.0.0", "bindPort": 9000, "targetPort": 3000 })).unwrap();
        assert_eq!((r.bind_host.as_str(), r.target_host.as_deref()), ("0.0.0.0", Some("127.0.0.1")));
        assert!(from_input(&json!({ "kind": "local", "bindPort": 0, "targetPort": 1 })).is_err());
        assert!(from_input(&json!({ "kind": "local", "bindPort": 80 })).is_err());
        assert!(from_input(&json!({ "kind": "nope", "bindPort": 80 })).is_err());
        assert!(from_input(&json!({ "kind": "local", "bindHost": "my laptop", "bindPort": 80, "targetPort": 1 })).is_err());
        assert!(from_input(&json!({ "kind": "local", "bindHost": "[::1]", "bindPort": 80, "targetPort": 1 })).is_ok_and(|t| t.bind_host == "::1"));
    }

    #[test]
    fn loopback_addresses() {
        for h in ["127.0.0.1", "localhost", "::1", "[::1]", "127.0.0.2"] {
            assert!(is_loopback(h), "{h}");
        }
        for h in ["0.0.0.0", "::", "192.168.1.5"] {
            assert!(!is_loopback(h), "{h}");
        }
    }

    #[test]
    fn a_file_list_keeps_valid_tunnels_with_unique_ids() {
        let v = json!([{ "id": "a", "kind": "local", "bindPort": 1, "targetPort": 2 }, { "id": "a", "kind": "dynamic", "bindPort": 3 }, { "kind": "bad" }]);
        let l = list_from_input(Some(&v));
        assert_eq!(l.len(), 2);
        assert_ne!(l[0].id, l[1].id);
    }

    #[test]
    fn a_file_never_brings_a_tunnel_open_to_the_network() {
        let v = json!([{ "kind": "local", "bindHost": "0.0.0.0", "bindPort": 1, "targetPort": 2 }, { "kind": "remote", "bindHost": "::", "bindPort": 3, "targetPort": 4 }, { "kind": "dynamic", "bindHost": "::1", "bindPort": 5 }]);
        let l = list_from_input(Some(&v));
        assert_eq!(l.iter().map(|t| t.bind_host.as_str()).collect::<Vec<_>>(), vec!["127.0.0.1", "127.0.0.1", "::1"]);
    }

    #[test]
    fn saving_a_non_loopback_tunnel_needs_the_confirmation() {
        let d = tempfile::tempdir().unwrap();
        let sess = store::upsert(d.path(), store::from_input(&json!({ "id": "web", "host": "10.0.0.4" })).unwrap()).unwrap();
        let open = from_input(&json!({ "kind": "local", "bindHost": "0.0.0.0", "bindPort": 8080, "targetPort": 80 })).unwrap();
        let e = save(d.path(), &sess.id, open.clone(), false).unwrap_err();
        assert!(e.contains("allowNonLoopback"), "{e}");
        assert!(store::get(d.path(), &sess.id).unwrap().tunnels.is_empty());
        save(d.path(), &sess.id, open.clone(), true).unwrap();
        assert_eq!(store::get(d.path(), &sess.id).unwrap().tunnels, vec![open]);
        let lo = from_input(&json!({ "kind": "dynamic", "bindHost": "::1", "bindPort": 1080 })).unwrap();
        save(d.path(), &sess.id, lo, false).unwrap();
    }

    #[test]
    fn only_one_caller_starts_a_waiting_tunnel() {
        let t = from_input(&json!({ "kind": "dynamic", "bindPort": 1080 })).unwrap();
        for _ in 0..50 {
            let r = Arc::new(Run::new(t.clone()));
            let wins: usize = (0..8)
                .map(|_| {
                    let r = r.clone();
                    std::thread::spawn(move || r.begin())
                })
                .collect::<Vec<_>>()
                .into_iter()
                .map(|h| usize::from(h.join().unwrap()))
                .sum();
            assert_eq!(wins, 1);
            assert_eq!(r.phase(), "starting");
        }
        let r = Run::new(t);
        r.set("failed", Some("x".into()));
        assert!(!r.begin(), "a failed run is started again by start(), never by reconcile");
    }

    #[test]
    fn bind_errors_say_what_to_do() {
        let e = std::io::Error::from(std::io::ErrorKind::AddrInUse);
        assert!(bind_error(&e, "127.0.0.1", 5432).contains("already in use"));
    }

    async fn socks(bytes: &[u8]) -> (Result<SocksRequest, String>, Vec<u8>) {
        let (mut a, mut b) = tokio::io::duplex(1024);
        a.write_all(bytes).await.unwrap();
        let r = socks_request(&mut b).await;
        drop(b);
        let mut out = Vec::new();
        let _ = a.read_to_end(&mut out).await;
        (r, out)
    }

    #[tokio::test]
    async fn socks5_connect_by_name_and_by_ip() {
        let mut req = vec![5, 1, 0, 5, 1, 0, 3, 9];
        req.extend_from_slice(b"db.office");
        req.extend_from_slice(&5432u16.to_be_bytes());
        let (r, out) = socks(&req).await;
        assert_eq!(r.unwrap(), SocksRequest { host: "db.office".into(), port: 5432, v5: true });
        assert_eq!(out, vec![5, 0]);
        let (r, _) = socks(&[5, 1, 0, 5, 1, 0, 1, 10, 0, 0, 7, 0, 80]).await;
        assert_eq!(r.unwrap().host, "10.0.0.7");
    }

    #[tokio::test]
    async fn socks5_without_no_auth_or_with_bind_is_refused() {
        let (r, out) = socks(&[5, 1, 2]).await;
        assert!(r.is_err());
        assert_eq!(out, vec![5, 0xff]);
        let (r, out) = socks(&[5, 1, 0, 5, 2, 0, 1, 1, 2, 3, 4, 0, 80]).await;
        assert!(r.unwrap_err().contains("CONNECT"));
        assert_eq!(out[2..4], [5, 7]);
    }

    #[tokio::test]
    async fn socks4_and_4a() {
        let (r, _) = socks(&[4, 1, 0, 80, 192, 168, 0, 9, b'u', 0]).await;
        assert_eq!(r.unwrap(), SocksRequest { host: "192.168.0.9".into(), port: 80, v5: false });
        let mut req = vec![4, 1, 0x1f, 0x90, 0, 0, 0, 1, 0];
        req.extend_from_slice(b"app.internal\0");
        let (r, _) = socks(&req).await;
        assert_eq!(r.unwrap(), SocksRequest { host: "app.internal".into(), port: 8080, v5: false });
        assert_eq!(SocksRequest { host: String::new(), port: 0, v5: false }.reply(true, false)[1], 0x5a);
    }
}
