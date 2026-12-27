//! Terminal tabs: one SSH connection each, carrying the PTY, the SFTP panel and the folder probe.
//! Tabs live in the daemon, so they outlive a reloaded or unloaded window; the window attaches
//! to one (envkitd's `ssh.attach` connection) and gets the scrollback, then live output.
//!
//! Output flow control: while a window is attached, at most `CREDIT` bytes may be unacknowledged
//! (the page acks what the terminal has drawn); then the channel isn't read and SSH's own window
//! stops the server. Nothing is dropped, and a runaway `yes` can't flood the page. With no window
//! attached, output goes on into the scrollback, whose oldest part falls off.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Notify};

use super::known_hosts::{self, Trust};
use super::osc7;
use super::ring::Scrollback;
use super::rpath;
use super::secrets::{self, Kind};
use super::store::{self, AuthKind, Session};
use super::transport::{self, ChannelMsg, ConnError, Credential, KeyLoad, SeenKey};
use super::wrapper;
use crate::base::sync::Lock;

pub const SCROLLBACK: usize = 1 << 20;
pub const CREDIT: usize = 256 * 1024;
const HOST_KEY_WAIT: Duration = Duration::from_secs(600);

/// What a tab connects to (a session's fields at connect time, or a quick connect).
#[derive(Debug, Clone)]
pub struct Target {
    pub session_id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthKind,
    pub key_path: Option<String>,
    /// Its id in an extension's own server list (extensions.rs).
    pub list_id: Option<String>,
    pub follow: bool,
    pub integration: bool,
    /// The server status row may sample this server (the session's switch).
    pub stats: bool,
    pub startup_dir: Option<String>,
    /// Its jump host's session (resolved again at every connect).
    pub jump_id: Option<String>,
}

impl Target {
    pub fn from_session(s: &Session) -> Self {
        Self {
            session_id: Some(s.id.clone()),
            name: s.name.clone(),
            host: s.host.clone(),
            port: s.port,
            user: s.user.clone(),
            auth: s.auth,
            key_path: s.key_path.clone(),
            list_id: None,
            follow: s.follow_cwd,
            integration: s.shell_integration,
            stats: s.server_stats,
            startup_dir: s.startup_dir.clone(),
            jump_id: s.jump_id.clone(),
        }
    }
}

/// One-time secrets for a connect (never kept unless `save`).
#[derive(Default, Clone)]
pub struct Secrets {
    pub password: Option<String>,
    pub passphrase: Option<String>,
    pub save: bool,
    /// Which hop of a jump chain they are for (0 = the outermost jump host); None: the server.
    pub hop: Option<usize>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secrets {{ password: {}, passphrase: {}, save: {}, hop: {:?} }}", self.password.is_some(), self.passphrase.is_some(), self.save, self.hop)
    }
}

/// What goes to an attached window.
#[derive(Debug)]
pub enum Out {
    Data(Vec<u8>),
    Event(Value),
}

enum Input {
    Data(Vec<u8>),
    Resize(u32, u32),
}

struct Live {
    handle: Arc<russh::client::Handle<transport::Client>>,
    /// The jump hosts' connections carrying the tunnel (outermost first).
    parents: Vec<Arc<russh::client::Handle<transport::Client>>>,
    sftp: tokio::sync::OnceCell<Arc<SftpSession>>,
    input: mpsc::UnboundedSender<Input>,
    hostname: Mutex<Option<String>>,
    home: Mutex<Option<String>>,
    /// The server status row's readings (stats.rs), reset with the connection.
    stats: super::stats::ConnStats,
}

struct Stream {
    ring: Scrollback,
    sink: Option<(u64, mpsc::UnboundedSender<Out>)>,
}

pub struct Tab {
    pub id: String,
    root: PathBuf,
    target: Mutex<Target>,
    state: Mutex<Value>,
    cwd: Mutex<Option<String>>,
    stream: Mutex<Stream>,
    osc7: Mutex<osc7::Parser>,
    unacked: AtomicUsize,
    credit: Notify,
    answer: Mutex<Option<oneshot::Sender<(bool, bool)>>>,
    live: Mutex<Option<Arc<Live>>>,
    size: Mutex<(u32, u32)>,
    gen: AtomicU64,
    token: String,
    key: Mutex<Option<SeenKey>>,
    /// The jump hosts' names of the current connect (outermost first).
    via: Mutex<Vec<String>>,
    /// One-time secrets typed for the hops of a jump chain while it signs in (hop session id, or
    /// "" for the server), so a prompt for one hop doesn't lose another's. Dropped once connected.
    given: Mutex<HashMap<String, Secrets>>,
    osc7_seen: AtomicBool,
    last_probe: Mutex<Option<Instant>>,
    probing: AtomicBool,
    closed: AtomicBool,
}

impl Tab {
    fn emit(&self, ev: Value) {
        let mut st = self.stream.guard();
        if let Some((_, tx)) = &st.sink {
            if tx.send(Out::Event(ev)).is_err() {
                st.sink = None;
            }
        }
    }

    /// An event for the attached window (transfers use it).
    pub fn event(&self, ev: Value) {
        self.emit(ev);
    }

    fn set_state(&self, phase: &str, extra: Value) {
        let mut v = json!({ "phase": phase });
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            for (k, x) in e {
                o.insert(k.clone(), x.clone());
            }
        }
        *self.state.guard() = v.clone();
        self.emit(json!({ "type": "state", "state": v }));
    }

    pub fn phase(&self) -> String {
        self.state.guard()["phase"].as_str().unwrap_or("").to_string()
    }

    fn set_cwd(&self, path: String) {
        let mut c = self.cwd.guard();
        if c.as_deref() == Some(path.as_str()) {
            return;
        }
        *c = Some(path.clone());
        drop(c);
        self.emit(json!({ "type": "cwd", "path": path }));
    }

    fn output(&self, data: &[u8]) {
        let found = self.osc7.guard().feed(data);
        {
            let mut st = self.stream.guard();
            st.ring.push(data);
            if let Some((_, tx)) = &st.sink {
                self.unacked.fetch_add(data.len(), Ordering::SeqCst);
                if tx.send(Out::Data(data.to_vec())).is_err() {
                    st.sink = None;
                    self.unacked.store(0, Ordering::SeqCst);
                }
            }
        }
        // The folder after the output that reported it.
        if !found.is_empty() {
            let host = self.live.guard().as_ref().and_then(|l| l.hostname.guard().clone());
            for c in found {
                if osc7::same_host(&c.host, host.as_deref()) {
                    self.osc7_seen.store(true, Ordering::SeqCst);
                    self.set_cwd(c.path);
                }
            }
        }
    }

    fn blocked(&self) -> bool {
        self.stream.guard().sink.is_some() && self.unacked.load(Ordering::SeqCst) >= CREDIT
    }

    pub fn view(&self) -> Value {
        let t = self.target.guard().clone();
        let key = self.key.guard().clone();
        let (cols, rows) = *self.size.guard();
        let mut v = json!({
            "tab": self.id, "sessionId": t.session_id, "name": t.name, "host": t.host, "port": t.port, "user": t.user,
            "auth": t.auth, "follow": t.follow, "integration": t.integration,
            "state": *self.state.guard(), "cwd": *self.cwd.guard(),
            "hostKey": key.map(|k| json!({ "kind": k.kind, "fingerprint": k.fingerprint })),
            "cols": cols, "rows": rows,
            "home": self.live.guard().as_ref().and_then(|l| l.home.guard().clone()),
            "via": *self.via.guard(),
        });
        if let Some(x) = crate::extensions::active() {
            v[x.servers.tab_key] = json!(t.list_id);
        }
        v
    }
}

/// The tabs of one data folder.
pub struct Manager {
    root: PathBuf,
    tabs: Mutex<BTreeMap<String, Arc<Tab>>>,
    attach_seq: AtomicU64,
    pub transfers: super::transfer::Transfers,
    /// Tells every window the saved sessions changed (set by the ops layer, which has the engine):
    /// a sign-in writes "Last connected" outside any op.
    on_sessions: Mutex<Option<SessionsHook>>,
}

pub type SessionsHook = Arc<dyn Fn() + Send + Sync>;

pub fn manager(root: &Path) -> Arc<Manager> {
    static M: OnceLock<Mutex<HashMap<PathBuf, Arc<Manager>>>> = OnceLock::new();
    M.get_or_init(Mutex::default).guard().entry(root.to_path_buf()).or_insert_with(|| Arc::new(Manager::new(root))).clone()
}

pub struct Attachment {
    pub tab: Arc<Tab>,
    pub gen: u64,
    pub rx: mpsc::UnboundedReceiver<Out>,
}

impl Manager {
    pub fn new(root: &Path) -> Self {
        Self { root: root.to_path_buf(), tabs: Mutex::default(), attach_seq: AtomicU64::new(1), transfers: super::transfer::Transfers::default(), on_sessions: Mutex::default() }
    }

    /// Sets the "sessions changed" hook once (the first engine to call an SSH op keeps it).
    pub fn set_sessions_hook(&self, make: impl FnOnce() -> SessionsHook) {
        let mut h = self.on_sessions.guard();
        if h.is_none() {
            *h = Some(make());
        }
    }

    /// A saved session changed outside an op (its "Last connected"): every window lists them again.
    pub fn sessions_touched(&self) {
        let hook = self.on_sessions.guard().clone();
        if let Some(f) = hook {
            f();
        }
    }

    pub fn tab(&self, id: &str) -> Result<Arc<Tab>, String> {
        self.tabs.guard().get(id).cloned().ok_or_else(|| "That terminal tab is closed.".to_string())
    }

    pub fn tabs(&self) -> Vec<Value> {
        self.tabs.guard().values().map(|t| t.view()).collect()
    }

    /// Opens a tab and starts connecting; the progress comes as state events.
    pub fn open(self: &Arc<Self>, target: Target, secrets: Secrets, cols: u32, rows: u32) -> String {
        let id = format!("t{}", crate::base::broker_protocol::random_hex(6));
        let tab = Arc::new(Tab {
            id: id.clone(),
            root: self.root.clone(),
            target: Mutex::new(target),
            state: Mutex::new(json!({ "phase": "connecting" })),
            cwd: Mutex::new(None),
            stream: Mutex::new(Stream { ring: Scrollback::new(SCROLLBACK), sink: None }),
            osc7: Mutex::new(osc7::Parser::new()),
            unacked: AtomicUsize::new(0),
            credit: Notify::new(),
            answer: Mutex::new(None),
            live: Mutex::new(None),
            size: Mutex::new((cols.clamp(2, 1000), rows.clamp(2, 500))),
            gen: AtomicU64::new(0),
            token: crate::base::broker_protocol::random_hex(8),
            key: Mutex::new(None),
            via: Mutex::new(Vec::new()),
            given: Mutex::new(HashMap::new()),
            osc7_seen: AtomicBool::new(false),
            last_probe: Mutex::new(None),
            probing: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        });
        self.tabs.guard().insert(id.clone(), tab.clone());
        tokio::spawn(run(tab, secrets));
        id
    }

    /// Connects a closed or failed tab again (a new shell: the old one is gone).
    pub fn reconnect(&self, id: &str, secrets: Secrets) -> Result<(), String> {
        let tab = self.tab(id)?;
        if tab.live.guard().is_some() || matches!(tab.phase().as_str(), "connecting" | "hostKey" | "authenticating") {
            return Err("This tab is already connected.".into());
        }
        tab.gen.fetch_add(1, Ordering::SeqCst);
        tab.osc7_seen.store(false, Ordering::SeqCst);
        *tab.osc7.guard() = osc7::Parser::new();
        tokio::spawn(run(tab, secrets));
        Ok(())
    }

    /// Closes the tab: the connection ends, its transfers stop.
    pub async fn close(&self, id: &str) -> bool {
        let Some(tab) = self.tabs.guard().remove(id) else { return false };
        tab.closed.store(true, Ordering::SeqCst);
        // A host-key question still open is answered "no".
        if let Some(a) = tab.answer.guard().take() {
            let _ = a.send((false, false));
        }
        self.transfers.cancel_tab(id);
        tab.given.guard().clear();
        let live = tab.live.guard().take();
        if let Some(live) = live {
            transport::Chain::disconnect(&live.handle, &live.parents).await;
        }
        tab.stream.guard().sink = None;
        true
    }

    pub fn answer_host_key(&self, id: &str, trust: bool, replace: bool) -> Result<(), String> {
        let tab = self.tab(id)?;
        let a = tab.answer.guard().take().ok_or("Nothing is waiting for an answer on this tab.")?;
        let _ = a.send((trust, replace));
        Ok(())
    }

    /// A window attaches: the scrollback first (one data message), then live output and events.
    /// Another window attached to the tab is detached.
    pub fn attach(&self, id: &str) -> Result<Attachment, String> {
        let tab = self.tab(id)?;
        let gen = self.attach_seq.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::unbounded_channel();
        {
            let mut st = tab.stream.guard();
            let replay = st.ring.snapshot();
            let _ = tx.send(Out::Event(json!({ "type": "tab", "tab": tab.view() })));
            if !replay.is_empty() {
                let _ = tx.send(Out::Data(replay));
            }
            st.sink = Some((gen, tx));
            tab.unacked.store(0, Ordering::SeqCst);
        }
        tab.credit.notify_one();
        Ok(Attachment { tab, gen, rx })
    }

    pub fn detach(&self, tab: &Tab, gen: u64) {
        let mut st = tab.stream.guard();
        if st.sink.as_ref().is_some_and(|(g, _)| *g == gen) {
            st.sink = None;
            tab.unacked.store(0, Ordering::SeqCst);
            drop(st);
            tab.credit.notify_one();
        }
    }
}

impl Tab {
    pub fn input(&self, data: Vec<u8>) {
        let enter = data.contains(&b'\r');
        if let Some(l) = self.live.guard().as_ref() {
            let _ = l.input.send(Input::Data(data));
        }
        if enter {
            schedule_probe(self, Duration::from_millis(700));
        }
    }

    pub fn resize(&self, cols: u32, rows: u32) {
        let (c, r) = (cols.clamp(2, 1000), rows.clamp(2, 500));
        *self.size.guard() = (c, r);
        if let Some(l) = self.live.guard().as_ref() {
            let _ = l.input.send(Input::Resize(c, r));
        }
    }

    pub fn ack(&self, bytes: usize) {
        let mut cur = self.unacked.load(Ordering::SeqCst);
        while let Err(now) = self.unacked.compare_exchange(cur, cur.saturating_sub(bytes), Ordering::SeqCst, Ordering::SeqCst) {
            cur = now;
        }
        self.credit.notify_one();
    }

    pub async fn ping(&self) -> Option<u64> {
        let h = self.live.guard().as_ref().map(|l| l.handle.clone())?;
        transport::ping(&h).await
    }

    pub fn cwd(&self) -> Option<String> {
        self.cwd.guard().clone()
    }

    pub fn home(&self) -> Option<String> {
        self.live.guard().as_ref().and_then(|l| l.home.guard().clone())
    }

    /// The tab's connection, for a command on its own exec channel (the panel's copy, the
    /// owner names); None while it isn't connected.
    pub fn handle(&self) -> Option<Arc<russh::client::Handle<transport::Client>>> {
        self.live.guard().as_ref().map(|l| l.handle.clone())
    }

    /// The tab's SFTP session (opened on first use, on the tab's connection).
    pub async fn sftp(&self) -> Result<Arc<SftpSession>, String> {
        let live = self.live.guard().clone().ok_or("The tab is not connected.")?;
        let s = live
            .sftp
            .get_or_try_init(|| async {
                let ch = live.handle.channel_open_session().await.map_err(|e| format!("The server refused a file channel ({e})."))?;
                ch.request_subsystem(true, "sftp").await.map_err(|e| format!("The server has no SFTP ({e})."))?;
                let cfg = russh_sftp::client::Config { request_timeout_secs: 30, ..Default::default() };
                let s = SftpSession::new_with_config(ch.into_stream(), cfg).await.map_err(super::transport::sftp_not_started)?;
                Ok::<_, String>(Arc::new(s))
            })
            .await?;
        if live.home.guard().is_none() {
            if let Ok(h) = s.canonicalize(".").await {
                *live.home.guard() = Some(h.to_string());
            }
        }
        Ok(s.clone())
    }

    /// The server status row's numbers (stats.rs): one short exec on the tab's connection, never
    /// the terminal's channel. `enabled`: the global switch; the session's own is read here (an
    /// edit made while connected counts). Switched off: nothing is run.
    pub async fn stats(&self, enabled: bool) -> Result<Value, String> {
        let t = self.target.guard().clone();
        let on = enabled && t.session_id.as_deref().and_then(|id| store::get(&self.root, id)).map_or(t.stats, |s| s.server_stats);
        if !on {
            return Ok(super::stats::off_answer());
        }
        let live = self.live.guard().clone().ok_or("The tab is not connected.")?;
        Ok(live.stats.sample(&live.handle).await)
    }

    /// Types `cd -- '<dir>'` into the terminal (the panel's "Open terminal here").
    pub fn cd(&self, dir: &str) {
        let line = format!("cd -- {}\r", rpath::shell_quote(dir));
        self.input(line.into_bytes());
    }
}

/// A probe for the shell's folder a little after Enter, when no OSC 7 came (at most one per
/// 2 s). Only on a Linux /proc; nothing is run when the tab doesn't follow.
fn schedule_probe(tab: &Tab, after: Duration) {
    if tab.osc7_seen.load(Ordering::SeqCst) || !tab.target.guard().follow {
        return;
    }
    if tab.last_probe.guard().is_some_and(|t| t.elapsed() < Duration::from_secs(2)) || tab.probing.swap(true, Ordering::SeqCst) {
        return;
    }
    let Some(live) = tab.live.guard().clone() else {
        tab.probing.store(false, Ordering::SeqCst);
        return;
    };
    let cmd = wrapper::cwd_probe(&tab.token);
    // The tab is reached again through the manager (no Arc here).
    let (root, id) = (tab.root.clone(), tab.id.clone());
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        let out = transport::exec_output(&live.handle, &cmd, Duration::from_secs(5)).await;
        if let Ok(tab) = manager(&root).tab(&id) {
            *tab.last_probe.guard() = Some(Instant::now());
            tab.probing.store(false, Ordering::SeqCst);
            if !tab.osc7_seen.load(Ordering::SeqCst) {
                if let Some(p) = out.as_deref().and_then(wrapper::parse_probe) {
                    tab.set_cwd(p);
                }
            }
        }
    });
}

/// Where a connect's progress and questions go: a terminal tab here, or a Files connection
/// (headless.rs). The sign-in (jump chain, secrets, host keys) is the same for both: `sign_in`.
pub(crate) trait PromptSink: Send + Sync {
    fn root(&self) -> &Path;
    /// The phase and its fields (`connecting`, `hostKey`, `authenticating`, `failed`, ...).
    fn set_state(&self, phase: &str, extra: Value);
    fn closed(&self) -> bool;
    /// Bumped by every new connect: an older one that finishes late is dropped.
    fn gen(&self) -> u64;
    /// Parks the host-key question's answer (the window answers through it).
    fn park_answer(&self, tx: oneshot::Sender<(bool, bool)>);
    /// One-time secrets typed for the hops of a jump chain while it signs in (hop session id, or
    /// "" for the server).
    fn given(&self) -> &Mutex<HashMap<String, Secrets>>;
    /// The jump hosts' names of this connect (outermost first).
    fn set_via(&self, via: Vec<String>);
}

impl PromptSink for Tab {
    fn root(&self) -> &Path {
        &self.root
    }
    fn set_state(&self, phase: &str, extra: Value) {
        Tab::set_state(self, phase, extra)
    }
    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
    fn gen(&self) -> u64 {
        self.gen.load(Ordering::SeqCst)
    }
    fn park_answer(&self, tx: oneshot::Sender<(bool, bool)>) {
        *self.answer.guard() = Some(tx);
    }
    fn given(&self) -> &Mutex<HashMap<String, Secrets>> {
        &self.given
    }
    fn set_via(&self, via: Vec<String>) {
        *self.via.guard() = via;
    }
}

/// What to do when a server refuses EnvKit's key.
fn key_hint(root: &Path) -> String {
    match crate::extensions::active() {
        Some(x) => x.servers.key_hint.to_string(),
        None => format!(" EnvKit's key may not be on this server yet: put its public half ({}) in ~/.ssh/authorized_keys there.", crate::base::ssh_keys::key_path(root).with_extension("pub").display()),
    }
}

/// How a connect to `t` signs in: the one-time secrets given, else the ones saved for its
/// session. Err((message, code)): `needPassword` / `needPassphrase` when one is missing.
pub(crate) fn credential_for(root: &Path, t: &Target, s: &Secrets) -> Result<Credential, (String, &'static str)> {
    match t.auth {
        AuthKind::Envkit => {
            crate::base::ssh_keys::ensure_key(root).map_err(|e| (e, "key"))?;
            transport::load_key(&crate::base::ssh_keys::key_path(root), None).map(Credential::Key).map_err(|e| match e {
                KeyLoad::NeedPassphrase => ("EnvKit's key could not be read.".to_string(), "key"),
                KeyLoad::Failed(m) => (m, "key"),
            })
        }
        AuthKind::KeyFile => {
            let path = t.key_path.clone().ok_or(("Pick the private key file in the session.".to_string(), "key"))?;
            let saved = match (&s.passphrase, &t.session_id) {
                (Some(p), _) => Some(p.clone()),
                (None, Some(id)) => secrets::get(root, id, Kind::Passphrase).ok().flatten(),
                _ => None,
            };
            transport::load_key(Path::new(&path), saved.as_deref()).map(Credential::Key).map_err(|e| match e {
                KeyLoad::NeedPassphrase => ((if saved.is_some() { "That passphrase didn't open the key." } else { "The key file has a passphrase." }).to_string(), "needPassphrase"),
                KeyLoad::Failed(m) => (m, "key"),
            })
        }
        AuthKind::Password => {
            let pw = match (&s.password, &t.session_id) {
                (Some(p), _) => Some(p.clone()),
                (None, Some(id)) => secrets::get(root, id, Kind::Password).ok().flatten(),
                _ => None,
            };
            pw.map(Credential::Password).ok_or(("Type the password.".to_string(), "needPassword"))
        }
        AuthKind::Agent => Ok(Credential::Agent),
    }
}

/// The hops of a connect to `t`, outermost first, `t` last: its jump hosts are read from the
/// sessions file now (an edit since the tab opened counts). Err((message, code)).
pub(crate) fn chain_of(root: &Path, t: &Target) -> Result<Vec<Target>, (String, &'static str)> {
    let Some(j) = &t.jump_id else { return Ok(vec![t.clone()]) };
    let mut hops: Vec<Target> = store::resolve_jumps(&store::load(root), j, t.session_id.as_deref()).map_err(|e| (e.message().to_string(), e.code()))?.iter().map(Target::from_session).collect();
    hops.push(t.clone());
    Ok(hops)
}

/// The hop fields of a tab state (none without a jump host).
fn hop_info(hops: &[Target], i: usize) -> Value {
    if hops.len() < 2 {
        return json!({});
    }
    json!({ "hop": i, "hopName": hops[i].name, "hopCount": hops.len() })
}

/// What a failed sign-in means for the window.
fn fail_code(e: &ConnError, auth: AuthKind) -> &'static str {
    match e {
        ConnError::HostKeyRefused => "hostKey",
        ConnError::Auth(_) if auth == AuthKind::Password => "badPassword",
        ConnError::Auth(_) => "auth",
        ConnError::Unreachable(_) => "unreachable",
        ConnError::Tunnel(_) => "tunnel",
        ConnError::Other(_) => "failed",
    }
}

/// Connects the tab and pumps its terminal until the connection or the shell ends.
async fn run(tab: Arc<Tab>, s: Secrets) {
    let gen = tab.gen.load(Ordering::SeqCst);
    let t = tab.target.guard().clone();
    let Some(conn) = sign_in(tab.clone(), &t, s).await else { return };
    *tab.key.guard() = conn.key.clone();
    let parents = conn.parents;
    let handle = Arc::new(conn.handle);
    let (cols, rows) = *tab.size.guard();
    let channel = match open_pty(&handle, &t, &tab.token, cols, rows, conn.windows.load(Ordering::SeqCst)).await {
        Ok(c) => c,
        Err(m) => {
            transport::Chain::disconnect(&handle, &parents).await;
            return tab.set_state("failed", json!({ "reason": m, "code": "failed" }));
        }
    };
    pump(tab, gen, handle, parents, conn.key, channel).await;
}

/// Signs in to `t` (through its jump hosts), the progress and the host-key questions going to
/// `sink`; then keeps what the user asked to save and the last-connected time. None: it failed
/// (the sink's state says why), or the sink was closed or reconnected meanwhile.
pub(crate) async fn sign_in(sink: Arc<dyn PromptSink>, t: &Target, s: Secrets) -> Option<transport::Chain> {
    let gen = sink.gen();
    let root = sink.root().to_path_buf();
    sink.set_state("connecting", json!({}));
    let hops = match chain_of(&root, t) {
        Ok(h) => h,
        Err((m, code)) => {
            sink.set_state("failed", json!({ "reason": m, "code": code }));
            return None;
        }
    };
    let last = hops.len() - 1;
    sink.set_via(hops[..last].iter().map(|h| h.name.clone()).collect());
    // The secrets of each hop: the ones typed now go to their hop; on a chain, the ones typed for
    // the other hops a moment ago are kept until it signs in.
    let hop_key = |i: usize| if i == last { String::new() } else { hops[i].session_id.clone().unwrap_or_default() };
    let typed_for = s.hop.unwrap_or(last).min(last);
    let mut per_hop: Vec<Secrets> = Vec::with_capacity(hops.len());
    {
        let mut given = sink.given().guard();
        let typed = s.password.is_some() || s.passphrase.is_some();
        if last > 0 && typed {
            given.insert(hop_key(typed_for), s.clone());
        }
        for i in 0..hops.len() {
            per_hop.push(if last == 0 || (i == typed_for && typed) { if i == typed_for { s.clone() } else { Secrets::default() } } else { given.get(&hop_key(i)).cloned().unwrap_or_default() });
        }
    }
    let mut chain = Vec::with_capacity(hops.len());
    for (i, h) in hops.iter().enumerate() {
        match credential_for(&root, h, &per_hop[i]) {
            Ok(cred) => chain.push(transport::Hop { host: h.host.clone(), port: h.port, user: h.user.clone(), cred, label: h.name.clone() }),
            Err((m, code)) => {
                let reason = if i < last { format!("Jump host \"{}\": {m}", h.name) } else { m };
                let mut st = json!({ "reason": reason, "code": code });
                merge(&mut st, hop_info(&hops, i));
                sink.set_state("failed", st);
                return None;
            }
        }
    }
    let decide = {
        let sink = sink.clone();
        let hops = Arc::new(hops.clone());
        move |i: usize, k: SeenKey| {
            let (sink, hops) = (sink.clone(), hops.clone());
            async move { decide_host_key(&*sink, &hops, i, k).await }
        }
    };
    // The decider sets `hostKey` while it waits for the window, then `authenticating`.
    let res = transport::connect_chain(chain, decide).await;
    if sink.closed() || sink.gen() != gen {
        if let Ok(c) = &res {
            transport::Chain::disconnect(&c.handle, &c.parents).await;
        }
        return None;
    }
    let conn = match res {
        Ok(c) => c,
        Err(he) => {
            let i = he.hop.min(last);
            let h = &hops[i];
            let mut reason = he.to_string();
            if h.auth == AuthKind::Envkit && matches!(he.err, ConnError::Auth(_)) {
                reason.push_str(&key_hint(sink.root()));
            }
            let code = if he.through { if matches!(he.err, ConnError::Unreachable(_)) { "unreachable" } else { "tunnel" } } else { fail_code(&he.err, h.auth) };
            // A refused password or passphrase isn't tried again.
            if matches!(he.err, ConnError::Auth(_)) {
                sink.given().guard().remove(&hop_key(i));
            }
            let mut st = json!({ "reason": reason, "code": code, "retry": transport::retryable(&he.err) });
            merge(&mut st, hop_info(&hops, i));
            sink.set_state("failed", st);
            return None;
        }
    };
    sink.given().guard().clear();
    // Remember: last connected, and a password / passphrase the user asked to save (under the
    // session of the hop it was typed for).
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut touched = false;
    for (i, h) in hops.iter().enumerate() {
        let Some(id) = &h.session_id else { continue };
        let sec = &per_hop[i];
        let mut saved = (false, false);
        if sec.save {
            if let Some(p) = &sec.password {
                saved.0 = secrets::set(&root, id, Kind::Password, p).is_ok();
            }
            if let Some(p) = &sec.passphrase {
                saved.1 = secrets::set(&root, id, Kind::Passphrase, p).is_ok();
            }
        }
        if i < last && !saved.0 && !saved.1 {
            continue;
        }
        let _ = store::set_flags(&root, id, |x| {
            if i == last {
                x.last_connected = Some(now);
            }
            x.has_password |= saved.0;
            x.has_passphrase |= saved.1;
        });
        touched = true;
    }
    // The sessions list shows "Last connected": tell the windows (it stayed "Never" until a reload).
    if touched {
        manager(&root).sessions_touched();
    }
    Some(conn)
}

/// The terminal of a connected tab, pumped until the connection or the shell ends.
async fn pump(tab: Arc<Tab>, gen: u64, handle: Arc<russh::client::Handle<transport::Client>>, parents: Vec<Arc<russh::client::Handle<transport::Client>>>, key: Option<SeenKey>, channel: transport::Channel<transport::Msg>) {
    let (in_tx, mut in_rx) = mpsc::unbounded_channel();
    let live = Arc::new(Live { handle: handle.clone(), parents: parents.clone(), sftp: tokio::sync::OnceCell::new(), input: in_tx, hostname: Mutex::new(None), home: Mutex::new(None), stats: Default::default() });
    *tab.live.guard() = Some(live.clone());
    tab.set_state("connected", json!({ "hostKey": key.as_ref().map(|k| json!({ "kind": k.kind, "fingerprint": k.fingerprint })) }));
    // The server's name (to tell its OSC 7 from a nested ssh's), then a first folder probe if
    // the shell hasn't reported one.
    {
        let (live, tab) = (live.clone(), tab.clone());
        tokio::spawn(async move {
            if let Some(h) = transport::exec_output(&live.handle, "hostname", Duration::from_secs(5)).await {
                let h = h.trim().to_string();
                if !h.is_empty() && h.len() < 256 {
                    *live.hostname.guard() = Some(h);
                }
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
            if tab.cwd().is_none() {
                schedule_probe(&tab, Duration::ZERO);
            }
        });
    }
    let (mut rd, wr) = channel.split();
    let mut reason = "The shell ended.".to_string();
    let mut exit: Option<u32> = None;
    loop {
        let blocked = tab.blocked();
        tokio::select! {
            m = rd.wait(), if !blocked => match m {
                Some(ChannelMsg::Data { data }) => tab.output(&data),
                Some(ChannelMsg::ExtendedData { data, .. }) => tab.output(&data),
                Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                Some(ChannelMsg::Close) | None => break,
                _ => {}
            },
            _ = tab.credit.notified(), if blocked => {}
            i = in_rx.recv() => match i {
                Some(Input::Data(b)) => {
                    if wr.data_bytes(b).await.is_err() {
                        reason = "The connection was lost.".into();
                        break;
                    }
                }
                Some(Input::Resize(c, r)) => {
                    let _ = wr.window_change(c, r, 0, 0).await;
                }
                None => break,
            },
        }
    }
    if handle.is_closed() {
        reason = "The connection was lost.".into();
    }
    if let Some(i) = parents.iter().position(|p| p.is_closed()) {
        reason = format!("The connection to the jump host \"{}\" was lost.", tab.via.guard().get(i).cloned().unwrap_or_default());
    }
    if tab.gen.load(Ordering::SeqCst) != gen {
        return;
    }
    {
        let mut l = tab.live.guard();
        if l.as_ref().is_some_and(|x| Arc::ptr_eq(x, &live)) {
            *l = None;
        }
    }
    transport::Chain::disconnect(&handle, &parents).await;
    if tab.closed.load(Ordering::SeqCst) {
        return;
    }
    tab.output(b"\r\n\x1b[2m[connection closed]\x1b[0m\r\n");
    tab.set_state("closed", json!({ "reason": reason, "exit": exit }));
}

async fn open_pty(handle: &russh::client::Handle<transport::Client>, t: &Target, token: &str, cols: u32, rows: u32, windows: bool) -> Result<transport::Channel<transport::Msg>, String> {
    let ch = handle.channel_open_session().await.map_err(|e| format!("The server refused a terminal ({e})."))?;
    ch.request_pty(true, "xterm-256color", cols, rows, 0, 0, &[]).await.map_err(|e| format!("The server refused a terminal ({e})."))?;
    // Usually accepted (sshd's default AcceptEnv LANG LC_*); the probe needs it, nothing else.
    let _ = ch.set_env(false, wrapper::TAB_ENV, token).await;
    let _ = ch.set_env(false, "LC_TERMINAL", "EnvKit").await;
    // Windows: the server's own shell (cmd or PowerShell). The wrapper scripts need /bin/sh, without
    // which the terminal closed at once.
    let cmd = if windows { None } else if t.integration { Some(wrapper::integrated_command(t.startup_dir.as_deref())) } else { wrapper::plain_command(t.startup_dir.as_deref()) };
    match cmd {
        Some(c) => ch.exec(true, c).await,
        None => ch.request_shell(true).await,
    }
    .map_err(|e| format!("The server refused to start a shell ({e})."))?;
    Ok(ch)
}

fn merge(v: &mut Value, extra: Value) {
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
}

/// Known key: yes. Unknown or changed: the window is asked (state `hostKey`) and its answer
/// waited for; a changed key is only taken with `replace` (the typed confirmation). On a chain
/// each hop is asked in turn, its key kept under its own host and port.
async fn decide_host_key(tab: &dyn PromptSink, hops: &[Target], i: usize, k: SeenKey) -> bool {
    let (host, port) = (hops[i].host.as_str(), hops[i].port);
    let files = known_hosts::files(tab.root());
    let trust = known_hosts::check(&files, host, port, &k.kind, &k.blob);
    if trust == Trust::Known {
        tab.set_state("authenticating", hop_info(hops, i));
        return true;
    }
    let (tx, rx) = oneshot::channel();
    tab.park_answer(tx);
    // Closed while this was being set up: "no".
    if tab.closed() {
        return false;
    }
    let changed = matches!(trust, Trust::Changed { .. });
    let old: Vec<String> = match &trust {
        Trust::Changed { old } => old.iter().map(|o| o.fingerprint.clone()).collect(),
        _ => vec![],
    };
    let mut st = json!({ "hostKey": { "kind": k.kind, "fingerprint": k.fingerprint, "changed": changed, "old": old, "removeHint": changed.then(|| known_hosts::remove_hint(host, port)) } });
    if hops.len() > 1 {
        merge(&mut st, hop_info(hops, i));
        merge(&mut st, json!({ "host": host, "port": port }));
    }
    tab.set_state("hostKey", st);
    let answer = tokio::time::timeout(HOST_KEY_WAIT, rx).await.ok().and_then(Result::ok);
    let Some((yes, replace)) = answer else { return false };
    if !yes || (changed && !replace) {
        return false;
    }
    if known_hosts::trust(&known_hosts::path(tab.root()), host, port, &k.kind, &k.blob, changed).is_err() {
        return false;
    }
    tab.set_state("authenticating", hop_info(hops, i));
    true
}

/// The target of a connect: a saved session, or the quick-connect fields.
pub fn target_from(root: &Path, params: &Value) -> Result<Target, String> {
    if let Some(id) = params.get("sessionId").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let s = store::get(root, id).ok_or("That session no longer exists.")?;
        return Ok(Target::from_session(&s));
    }
    let q = params.get("quick").cloned().unwrap_or(Value::Null);
    let s = store::from_input(&q)?;
    let mut t = Target::from_session(&s);
    t.session_id = None;
    t.name = q.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty()).map(str::to_string).unwrap_or_else(|| format!("{}@{}", t.user, t.host));
    t.list_id = crate::extensions::active().and_then(|x| q.get(x.servers.tab_key)).and_then(Value::as_str).filter(|i| !i.is_empty()).map(str::to_string);
    Ok(t)
}
