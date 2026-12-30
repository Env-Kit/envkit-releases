//! The Files page (two panes: this machine | a server over SFTP) and its transfer queue.
//!
//! - Connections: `local`, `ssh:<session id>` for a saved SSH session opened without a
//!   terminal (ssh/headless.rs; jump hosts, saved passwords and host-key questions as in a tab),
//!   and `ftp:<id>` for a saved storage connection (store.rs, storage_conn.rs: FTP / FTPS, its
//!   password in the credential store, an untrusted certificate asked about like a host key).
//! - `files.*`: list / mkdir / rename / remove on either side, the connections, the page's prefs
//!   (concurrent transfers) and `files.watch`, a long poll the page holds while it is visible
//!   (the queue's and the connections' changes wake it; nothing runs while the page is hidden).
//! - `xfer.*`: the queue (vfs/transfer.rs, stored in `<data>/files/queue.json`): copy or move a
//!   selection between the panes with the conflicts settled first (`xfer.copy` answers the
//!   conflicts when the policy is `ask`), pause / resume / retry / cancel.
//!
//! All of them are window-only and private (ssh/mod.rs `window_only`): paths and server names
//! never reach MCP, the CLI, logs or telemetry.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::local::LocalVfs;
use super::storage_conn::StorageConn;
use super::store::{self as storage, StorageDef};
use super::search::Searches;
use super::sftp::SftpVfs;
use super::transfer::{base_name, Connector, Endpoint, Engine, Policy, State, DEFAULT_CONCURRENCY, LOCAL, MAX_CONCURRENCY};
use super::{Entry, Kind, RemoveOpts, Vfs, VfsError};
use crate::engine::Engine as Daemon;
use crate::api::ops::{Entitlement, OpDef, OpError};
use crate::remote::ssh::headless::{self, FilesConn};
use crate::remote::ssh::{files as sftp_files, manager, rpath, store};
use crate::base::sync::Lock;

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub const OPS: &[OpDef] = &[
    op("files.prefs", "Files: the page's settings ({concurrency})", false, &[]),
    op("files.setPrefs", "Files: change the page's settings (concurrency: transfers at once, 1-8)", true, &["concurrency:integer"]),
    op("files.conns", "Files: the open server connections and their state", false, &[]),
    op("files.connect", "Files: open a saved SSH session for its files (no terminal); the progress comes in files.conns", true, &["sessionId", "password?", "passphrase?", "save:boolean?", "hop:integer?"]),
    op("files.answerHostKey", "Files: trust (or refuse) the host key a connection asks about", true, &["conn", "trust:boolean", "replace:boolean?"]),
    op("files.disconnect", "Files: close a server connection", true, &["conn"]),
    op("files.watch", "Files: waits (up to 25 s) until the queue or a connection changed after since; {seq}", false, &["since:integer?"]),
    op("files.roots", "Files: this machine's home folder and drives", false, &[]),
    op("files.list", "Files: a folder's entries (local or conn; default: the home folder)", false, &["conn", "path?"]),
    op("files.search", "Files: search by name in every folder below path (conn, or tab: a Servers tab); {id}, the results come from files.searchResults", false, &["conn?", "tab?", "path", "query"]),
    op("files.searchResults", "Files: a search's results from the after-th on (waits up to 2 s for new ones): {hits, folders, unreadable, end, error}; a search nobody asks about ends", false, &["id", "after:integer?"]),
    op("files.searchCancel", "Files: end a search", false, &["id"]),
    op("files.mkdir", "Files: make a folder", true, &["conn", "dir", "name"]),
    op("files.rename", "Files: rename or move a file or folder (never over an existing one)", true, &["conn", "from", "to"]),
    op("files.remove", "Files: delete files and folders (this machine: to the Trash unless permanent); a system or home folder needs typed = its path", true, &["conn", "paths:array", "permanent:boolean?", "typed?"]),
    op("files.open", "Files: open a file of this machine in its default app (a folder in the file manager; reveal: show it there)", true, &["path", "reveal:boolean?"]),
    op("files.storage.list", "Files: the saved storage connections (FTP / FTPS); never a password", false, &[]),
    op("files.storage.save", "Files: add or change a storage connection (password: a new one to keep; forgetPassword: drop the kept one)", true, &["conn:object", "password?", "forgetPassword:boolean?"]),
    op("files.storage.remove", "Files: delete a storage connection and its kept password", true, &["id"]),
    op("files.storage.local", "Files: a storage connection to EnvKit's own MinIO or SILO", true, &["service"]),
    op("files.storage.duplicate", "Files: copy a storage connection (its kept password too)", true, &["id"]),
    op("xfer.list", "Files: the transfer queue", false, &[]),
    op("xfer.copy", "Files: copy (or move) files and folders into a folder on the other side (or the same); with policy ask, existing names come back as conflicts and nothing starts", true, &["from", "paths:array", "to", "dir", "policy?", "perItem?", "move:boolean?"]),
    op("xfer.pause", "Files: pause a transfer (the partial file stays)", true, &["id"]),
    op("xfer.resume", "Files: continue a paused transfer", true, &["id"]),
    op("xfer.retry", "Files: try a failed or cancelled transfer again", true, &["id"]),
    op("xfer.cancel", "Files: cancel a transfer (its partial file is deleted)", true, &["id"]),
    op("xfer.pauseAll", "Files: pause every queued or running transfer", true, &[]),
    op("xfer.resumeAll", "Files: continue every paused transfer", true, &[]),
    op("xfer.clear", "Files: drop finished transfers from the list", true, &[]),
];

pub fn handles(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

/// The queue's tag for the Files page's jobs.
const TAG: &str = "files";
/// At most this many files in one copy (a folder tree is walked first).
const MAX_FILES: usize = 20_000;
const WATCH_WAIT: Duration = Duration::from_secs(25);
/// How long a transfer waits for its server to sign in again.
const RECONNECT_WAIT: Duration = Duration::from_secs(60);

/// A sign-in failure only the user can fix (a password to type, a refused key).
fn needs_user(code: &str) -> bool {
    matches!(code, "needPassword" | "badPassword" | "needPassphrase" | "auth" | "hostKey")
}

/// A move across connections: each source file goes once its copy is done; the source folders
/// (deepest first) once every copy finished, if they are empty then.
struct MoveGroup {
    pending: HashSet<String>,
    src_of: HashMap<String, Endpoint>,
    dirs: Vec<Endpoint>,
}

pub struct Hub {
    root: PathBuf,
    engine: Engine,
    conns: Mutex<HashMap<String, Arc<FilesConn>>>,
    storage: Mutex<HashMap<String, Arc<StorageConn>>>,
    seq: AtomicU64,
    notify: Notify,
    moves: Mutex<Vec<MoveGroup>>,
    searches: Searches,
    me: Weak<Hub>,
}

/// The Files page's hub of one data folder.
pub fn hub(root: &Path) -> Arc<Hub> {
    static H: OnceLock<Mutex<HashMap<PathBuf, Arc<Hub>>>> = OnceLock::new();
    H.get_or_init(Mutex::default).guard().entry(root.to_path_buf()).or_insert_with(|| Hub::new(root)).clone()
}

/// A connection of the hub for the queue: the session's SFTP, the session opened again first when
/// it isn't (after a restart or a dropped connection; `Hub::ensure_open`).
struct HubConnector {
    hub: Weak<Hub>,
    conn: String,
}

#[async_trait]
impl Connector for HubConnector {
    async fn open(&self) -> Result<Arc<dyn Vfs>, VfsError> {
        let hub = self.hub.upgrade().ok_or_else(|| VfsError::Other("Files stopped.".into()))?;
        if storage::is_storage_conn(&self.conn) {
            return hub.storage_conn(&self.conn).ok_or_else(|| VfsError::NotFound("That connection no longer exists.".into()))?.ensure().await;
        }
        let c = hub.ensure_open(&self.conn).await?;
        let sftp = c.sftp().await.map_err(VfsError::Network)?;
        Ok(Arc::new(SftpVfs::with_handle(sftp, c.handle())))
    }
}

/// `<data>/files/prefs.json`.
fn prefs_path(root: &Path) -> PathBuf {
    root.join("files").join("prefs.json")
}

pub fn concurrency(root: &Path) -> usize {
    std::fs::read_to_string(prefs_path(root))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("concurrency").and_then(Value::as_u64))
        .map(|n| (n as usize).clamp(1, MAX_CONCURRENCY))
        .unwrap_or(DEFAULT_CONCURRENCY)
}

impl Hub {
    fn new(root: &Path) -> Arc<Self> {
        let hub = Arc::new_cyclic(|me: &Weak<Hub>| Self {
            root: root.to_path_buf(),
            engine: Engine::new(Some(Engine::store_path(root))),
            conns: Mutex::default(),
            storage: Mutex::default(),
            seq: AtomicU64::new(1),
            notify: Notify::new(),
            moves: Mutex::default(),
            searches: Searches::default(),
            me: me.clone(),
        });
        hub.engine.set_concurrency(concurrency(root));
        // The restored jobs' connections, so Resume finds them once the server is open again.
        let restored: HashSet<String> = hub.engine.jobs().iter().flat_map(|j| [j.src.conn.clone(), j.dst.conn.clone()]).filter(|c| c != LOCAL).collect();
        for c in restored {
            hub.register(&c);
        }
        let weak = Arc::downgrade(&hub);
        hub.engine.set_listener(move |j| {
            if let Some(h) = weak.upgrade() {
                if j.state().finished() {
                    h.settle_moves(std::slice::from_ref(&j.id));
                }
                h.bump();
            }
        });
        hub
    }

    fn register(&self, conn: &str) {
        self.engine.register(conn, Arc::new(HubConnector { hub: self.me.clone(), conn: conn.to_string() }));
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    fn bump(&self) {
        self.seq.fetch_add(1, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn conn(&self, id: &str) -> Option<Arc<FilesConn>> {
        self.conns.guard().get(id).cloned()
    }

    /// The storage connection `conn` (`ftp:<id>`), made when first used; None when it isn't saved.
    pub fn storage_conn(&self, conn: &str) -> Option<Arc<StorageConn>> {
        storage::of_conn(&self.root, conn)?;
        let weak = self.me.clone();
        let c = self.storage.guard().entry(conn.to_string()).or_insert_with(|| StorageConn::new(&self.root, conn, Arc::new(move || weak.upgrade().iter().for_each(|h| h.bump())))).clone();
        self.register(conn);
        Some(c)
    }

    /// Closes and forgets a storage connection (deleted or changed).
    fn drop_storage(&self, conn: &str) {
        if let Some(c) = self.storage.guard().remove(conn) {
            c.close();
        }
        self.searches.cancel_conn(conn);
        self.bump();
    }

    /// Waits until something changed after `since` (or the wait ran out); the current seq.
    pub async fn watch(&self, since: u64) -> u64 {
        let n = self.notify.notified();
        tokio::pin!(n);
        n.as_mut().enable();
        if self.seq() != since {
            return self.seq();
        }
        let _ = tokio::time::timeout(WATCH_WAIT, n).await;
        self.seq()
    }

    /// Opens (or reuses) the session's connection; its id.
    pub fn connect(&self, session_id: &str, secrets: manager::Secrets) -> Result<String, String> {
        let s = store::get(&self.root, session_id).ok_or("That session no longer exists.")?;
        let target = manager::Target::from_session(&s);
        let id = headless::conn_id(session_id);
        let c = {
            let mut conns = self.conns.guard();
            conns
                .entry(id.clone())
                .or_insert_with(|| {
                    let weak = self.me.clone();
                    FilesConn::new(&self.root, target.clone(), Arc::new(move || weak.upgrade().iter().for_each(|h| h.bump())))
                })
                .clone()
        };
        self.register(&id);
        c.connect(target, secrets);
        Ok(id)
    }

    /// The connection `conn` for a transfer, opened again from its saved session when it is
    /// closed, failed or gone (a restart, a dropped connection): the sign-in of files.connect
    /// (the saved password or key, the host-key check, the jump hosts). What only the user can
    /// answer (a password to type, a new host key) fails as AUTH: the page asks it, then retries.
    pub async fn ensure_open(&self, conn: &str) -> Result<Arc<FilesConn>, VfsError> {
        let sid = headless::session_of(conn).ok_or_else(|| VfsError::Network("The server isn't open in Files.".into()))?.to_string();
        let deadline = Instant::now() + RECONNECT_WAIT;
        let mut asked = false;
        loop {
            let c = self.conn(conn);
            let st = c.as_ref().map(|c| c.state()).unwrap_or_else(|| json!({ "phase": "closed" }));
            let phase = st["phase"].as_str().unwrap_or("closed");
            let reason = st["reason"].as_str().filter(|r| !r.is_empty());
            let code = st["code"].as_str().unwrap_or("");
            match (phase, c) {
                ("connected", Some(c)) => match c.sftp().await {
                    Ok(_) => return Ok(c),
                    Err(m) if asked => return Err(VfsError::Network(m)),
                    // Signed in, but its file channel is dead: start over once.
                    Err(_) => c.reset().await,
                },
                ("hostKey", _) => return Err(VfsError::Auth("The server's host key needs a check: open it in Files, then try again.".into())),
                ("connecting" | "authenticating", _) => {}
                ("failed", _) if asked => {
                    let m = reason.unwrap_or("The server didn't sign in.").to_string();
                    return Err(if needs_user(code) { VfsError::Auth(m) } else { VfsError::Network(m) });
                }
                _ if asked => return Err(VfsError::Network(reason.unwrap_or("The connection was lost.").to_string())),
                _ => {
                    self.connect(&sid, manager::Secrets::default()).map_err(VfsError::NotFound)?;
                    asked = true;
                    continue;
                }
            }
            if Instant::now() >= deadline {
                return Err(VfsError::Network("The server didn't answer in time.".into()));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn disconnect(&self, id: &str) -> bool {
        if storage::is_storage_conn(id) {
            let c = self.storage.guard().remove(id);
            c.iter().for_each(|c| c.close());
            self.searches.cancel_conn(id);
            self.bump();
            return c.is_some();
        }
        let c = self.conns.guard().remove(id);
        self.searches.cancel_conn(id);
        match c {
            Some(c) => {
                c.close().await;
                self.bump();
                true
            }
            None => false,
        }
    }

    pub fn conn_views(&self) -> Vec<Value> {
        let mut v: Vec<Value> = self.conns.guard().values().map(|c| c.view()).collect();
        let st: Vec<Arc<StorageConn>> = self.storage.guard().values().cloned().collect();
        v.extend(st.iter().filter_map(|c| c.view()));
        v.sort_by(|a, b| a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")));
        v
    }

    /// The backend of a connection (`local`, or an open session).
    pub async fn vfs(&self, conn: &str) -> Result<Arc<dyn Vfs>, OpError> {
        if conn == LOCAL {
            return Ok(Arc::new(LocalVfs));
        }
        if storage::is_storage_conn(conn) {
            return self.storage_conn(conn).and_then(|c| c.vfs()).ok_or_else(|| OpError::new("NOT_CONNECTED", "The storage isn't open in Files."));
        }
        let c = self.conn(conn).ok_or_else(|| OpError::new("NOT_CONNECTED", "The server isn't open in Files."))?;
        let sftp = c.sftp().await.map_err(|m| OpError::new("NOT_CONNECTED", m))?;
        Ok(Arc::new(SftpVfs::with_handle(sftp, c.handle())))
    }

    /// Starts a search on `v`, the backend the caller got for `conn`. A storage's backend goes on
    /// working after a disconnect, so one closed since then is refused here. Closing takes the
    /// connection away first and ends its searches after that, and this looks at the connection
    /// once the search is registered: one of the two always sees the other.
    fn start_search(&self, conn: &str, v: Arc<dyn Vfs>, path: &str, query: &str) -> Result<String, OpError> {
        let id = self.searches.start(conn, v.clone(), path, query).map_err(|m| OpError::new("BAD_PARAMS", m))?;
        let open = || self.storage.guard().get(conn).and_then(|c| c.vfs()).is_some_and(|now| Arc::ptr_eq(&now, &v));
        if storage::is_storage_conn(conn) && !open() {
            self.searches.cancel(&id);
            return Err(OpError::new("NOT_CONNECTED", "The storage isn't open in Files."));
        }
        Ok(id)
    }

    pub fn jobs(&self) -> Vec<Value> {
        self.engine.jobs().iter().filter(|j| j.tag == TAG).map(|j| j.view()).collect()
    }

    /// The finished jobs of the moves: their source files go (a done copy only), then a move's
    /// emptied source folders.
    fn settle_moves(&self, finished: &[String]) {
        let mut del_files = Vec::new();
        let mut del_dirs = Vec::new();
        {
            let mut moves = self.moves.guard();
            for g in moves.iter_mut() {
                for id in finished {
                    if g.pending.remove(id) && self.engine.get(id).is_some_and(|j| j.state() == State::Done) {
                        if let Some(src) = g.src_of.get(id) {
                            del_files.push(src.clone());
                        }
                    }
                }
            }
            moves.retain(|g| {
                if g.pending.is_empty() {
                    del_dirs.extend(g.dirs.iter().cloned());
                    false
                } else {
                    true
                }
            });
        }
        if del_files.is_empty() && del_dirs.is_empty() {
            return;
        }
        let Some(hub) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            for e in del_files {
                if let Ok(v) = hub.vfs(&e.conn).await {
                    let _ = v.remove(&e.path, RemoveOpts { recursive: false, permanent: true }).await;
                }
            }
            for e in del_dirs {
                if let Ok(v) = hub.vfs(&e.conn).await {
                    // Only an emptied folder goes: a skipped or failed file keeps it.
                    let _ = v.remove(&e.path, RemoveOpts { recursive: false, permanent: true }).await;
                }
            }
            hub.bump();
        });
    }
}

/// An entry as the window shows it (the Servers panel's shape, lib/sftp.ts).
fn entry_view(e: &Entry) -> Value {
    json!({
        "name": e.name, "kind": e.kind, "size": e.size, "mtime": e.mtime, "perm": e.perm,
        "uid": e.uid, "gid": e.gid, "owner": e.owner, "group": e.group, "target": e.target,
    })
}

/// A local folder path without a trailing separator (a drive or `/` keeps its own).
fn local_clean(p: &str) -> String {
    let t = p.trim();
    if t.len() == 2 && t.ends_with(':') {
        return format!("{t}\\");
    }
    let trimmed = t.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return t.chars().next().map(|c| c.to_string()).unwrap_or_default();
    }
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return format!("{trimmed}\\");
    }
    trimmed.to_string()
}

/// A folder this machine needs: a drive or `/` itself, or the home folder.
fn local_protected(p: &str) -> bool {
    let c = local_clean(p);
    let home = local_clean(&crate::base::paths::home_dir().to_string_lossy());
    Path::new(&c).parent().is_none() || c.eq_ignore_ascii_case(&home)
}

/// Whether `inner` is `outer` or inside it (either path style).
pub fn is_within(outer: &str, inner: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_string();
    let (o, i) = (norm(outer), norm(inner));
    i == o || i.starts_with(&format!("{o}/"))
}

/// This machine's drives (Windows) or `/`.
fn local_roots() -> Vec<Value> {
    if cfg!(windows) {
        (b'A'..=b'Z').map(|c| format!("{}:\\", c as char)).filter(|d| Path::new(d).exists()).map(|d| json!({ "name": d.trim_end_matches('\\'), "path": d })).collect()
    } else {
        vec![json!({ "name": "/", "path": "/" })]
    }
}

/// What a copy brings: the folders to make at the destination (parents first) and the files.
#[derive(Debug, Default)]
pub struct Expanded {
    pub mkdirs: Vec<String>,
    pub items: Vec<(Endpoint, Endpoint)>,
    /// The source folders (deepest last).
    pub src_dirs: Vec<String>,
    /// Links left out (never followed).
    pub links: usize,
}

/// Walks the selection: a file goes to `dir/<name>`, a folder brings its tree.
pub async fn expand(sv: &dyn Vfs, from: &str, paths: &[String], dv: &dyn Vfs, to: &str, dir: &str) -> Result<Expanded, VfsError> {
    let mut out = Expanded::default();
    let mut stack: Vec<(String, String)> = Vec::new();
    for p in paths {
        let e = sv.stat(p).await?;
        let dst = dv.join(dir, base_name(p));
        match e.kind {
            Kind::Dir => {
                if from == to && is_within(p, dir) {
                    return Err(VfsError::Other(format!("{} can't go into itself.", base_name(p))));
                }
                stack.push((p.clone(), dst));
            }
            Kind::File => out.items.push((Endpoint::new(from, p.as_str()), Endpoint::new(to, dst))),
            Kind::Link => out.links += 1,
        }
    }
    // Breadth first, so a parent folder is always made before what is in it.
    let mut i = 0;
    while i < stack.len() {
        let (src, dst) = stack[i].clone();
        i += 1;
        out.mkdirs.push(dst.clone());
        out.src_dirs.push(src.clone());
        for e in sv.list(&src).await? {
            let s = sv.join(&src, &e.name);
            let d = dv.join(&dst, &e.name);
            match e.kind {
                Kind::Dir => stack.push((s, d)),
                Kind::File => out.items.push((Endpoint::new(from, s), Endpoint::new(to, d))),
                Kind::Link => out.links += 1,
            }
            if out.items.len() > MAX_FILES {
                return Err(VfsError::Other(format!("That is more than {MAX_FILES} files: copy fewer at a time.")));
            }
        }
    }
    Ok(out)
}

fn policy_of(v: Option<&Value>) -> Policy {
    v.cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or(Policy::Ask)
}

fn s<'a>(p: &'a Value, k: &str) -> Result<&'a str, OpError> {
    p.get(k).and_then(Value::as_str).ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {k:?}")))
}

fn vfs_err(e: VfsError) -> OpError {
    OpError::new(e.code(), e.message())
}

fn failed(m: impl Into<String>) -> OpError {
    OpError::new("FAILED", m)
}

pub async fn call(engine: &Arc<Daemon>, name: &str, p: Value) -> Result<Value, OpError> {
    let root = engine.data.root().to_path_buf();
    let hub = hub(&root);
    let id = |p: &Value| s(p, "id").map(str::to_string);
    match name {
        "files.prefs" => Ok(json!({ "concurrency": concurrency(&root), "max": MAX_CONCURRENCY })),
        "files.setPrefs" => {
            let n = p.get("concurrency").and_then(Value::as_u64).ok_or_else(|| OpError::new("BAD_PARAMS", "concurrency must be a number"))?;
            let n = (n as usize).clamp(1, MAX_CONCURRENCY);
            crate::base::atomic::write_atomic_mode(&prefs_path(&root), json!({ "concurrency": n }).to_string().as_bytes(), Some(0o600)).map_err(|e| failed(e.to_string()))?;
            hub.engine.set_concurrency(n);
            Ok(json!({ "concurrency": n }))
        }
        "files.conns" => Ok(json!(hub.conn_views())),
        "files.connect" => {
            let sec = manager::Secrets {
                password: p.get("password").and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string),
                passphrase: p.get("passphrase").and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string),
                save: p.get("save").and_then(Value::as_bool).unwrap_or(false),
                hop: p.get("hop").and_then(Value::as_u64).map(|h| h.min(store::MAX_JUMPS as u64) as usize),
            };
            let sid = s(&p, "sessionId")?;
            if storage::is_storage_conn(sid) {
                let c = hub.storage_conn(sid).ok_or_else(|| OpError::new("NOT_FOUND", "That connection no longer exists."))?;
                // A failed or refused attempt starts again; an open one stays.
                if matches!(c.phase().as_str(), "failed" | "hostKey") {
                    c.close();
                }
                c.connect(sec.password, sec.save);
                return Ok(json!({ "conn": sid }));
            }
            let conn = hub.connect(sid, sec).map_err(|m| OpError::new("NOT_FOUND", m))?;
            Ok(json!({ "conn": conn }))
        }
        "files.answerHostKey" if storage::is_storage_conn(s(&p, "conn")?) => {
            let c = hub.storage_conn(s(&p, "conn")?).ok_or_else(|| OpError::new("NOT_FOUND", "That connection no longer exists."))?;
            c.answer_cert(p.get("trust").and_then(Value::as_bool).unwrap_or(false)).map_err(failed)?;
            Ok(json!({ "ok": true }))
        }
        "files.answerHostKey" => {
            let c = hub.conn(s(&p, "conn")?).ok_or_else(|| OpError::new("NOT_FOUND", "That connection is closed."))?;
            let b = |k: &str| p.get(k).and_then(Value::as_bool).unwrap_or(false);
            c.answer_host_key(b("trust"), b("replace")).map_err(failed)?;
            Ok(json!({ "ok": true }))
        }
        "files.disconnect" => Ok(json!({ "ok": hub.disconnect(s(&p, "conn")?).await })),
        "files.watch" => {
            let since = p.get("since").and_then(Value::as_u64).unwrap_or(0);
            Ok(json!({ "seq": hub.watch(since).await }))
        }
        "files.roots" => Ok(json!({ "home": crate::base::paths::home_dir().to_string_lossy(), "roots": local_roots(), "sep": std::path::MAIN_SEPARATOR.to_string() })),
        "files.list" => {
            let conn = s(&p, "conn")?;
            let path = p.get("path").and_then(Value::as_str).filter(|x| !x.is_empty());
            if conn == LOCAL {
                let path = local_clean(&path.map(str::to_string).unwrap_or_else(|| crate::base::paths::home_dir().to_string_lossy().to_string()));
                let mut entries: Vec<Entry> = LocalVfs.list(&path).await.map_err(vfs_err)?;
                entries.truncate(sftp_files::MAX_ENTRIES);
                return Ok(json!({ "path": path, "entries": entries.iter().map(entry_view).collect::<Vec<_>>(), "truncated": false, "home": crate::base::paths::home_dir().to_string_lossy() }));
            }
            if storage::is_storage_conn(conn) {
                let c = hub.storage_conn(conn).ok_or_else(|| OpError::new("NOT_FOUND", "That connection no longer exists."))?;
                let v = c.vfs().ok_or_else(|| OpError::new("NOT_CONNECTED", "The storage isn't open in Files."))?;
                let path = rpath::normalize(&path.map(str::to_string).or_else(|| c.home()).unwrap_or_else(|| "/".into()));
                let mut entries = v.list(&path).await.map_err(vfs_err)?;
                let truncated = entries.len() > sftp_files::MAX_ENTRIES;
                entries.truncate(sftp_files::MAX_ENTRIES);
                return Ok(json!({ "path": path, "entries": entries.iter().map(entry_view).collect::<Vec<_>>(), "truncated": truncated, "home": c.home() }));
            }
            let c = hub.conn(conn).ok_or_else(|| OpError::new("NOT_CONNECTED", "The server isn't open in Files."))?;
            let sftp = c.sftp().await.map_err(|m| OpError::new("NOT_CONNECTED", m))?;
            let path = path.map(str::to_string).or_else(|| c.home()).unwrap_or_else(|| ".".into());
            let mut v = sftp_files::list(&sftp, &path).await.map_err(failed)?;
            v["home"] = json!(c.home());
            Ok(v)
        }
        "files.search" => {
            let path = s(&p, "path")?;
            let (conn, v): (String, Arc<dyn Vfs>) = match p.get("tab").and_then(Value::as_str) {
                Some(id) => {
                    let t = manager::manager(&root).tab(id).map_err(|m| OpError::new("NOT_FOUND", m))?;
                    let sftp = t.sftp().await.map_err(failed)?;
                    (format!("tab:{id}"), Arc::new(SftpVfs::with_handle(sftp, t.handle())))
                }
                None => {
                    let conn = s(&p, "conn")?;
                    (conn.to_string(), hub.vfs(conn).await?)
                }
            };
            let path = if conn == LOCAL { local_clean(path) } else { rpath::normalize(path) };
            let id = hub.start_search(&conn, v, &path, s(&p, "query")?)?;
            Ok(json!({ "id": id }))
        }
        "files.searchResults" => {
            let after = p.get("after").and_then(Value::as_u64).unwrap_or(0) as usize;
            hub.searches.results(s(&p, "id")?, after).await.ok_or_else(|| OpError::new("NOT_FOUND", "That search has ended."))
        }
        "files.searchCancel" => Ok(json!({ "ok": hub.searches.cancel(s(&p, "id")?) })),
        "files.mkdir" => {
            let (conn, dir, nm) = (s(&p, "conn")?, s(&p, "dir")?, s(&p, "name")?);
            if !rpath::valid_name(nm) || nm.contains('\\') {
                return Err(failed("That name can't be used."));
            }
            let v = hub.vfs(conn).await?;
            let path = v.join(dir, nm);
            v.mkdir(&path).await.map_err(vfs_err)?;
            hub.bump();
            Ok(json!({ "path": path }))
        }
        "files.rename" => {
            let (conn, from, to) = (s(&p, "conn")?, s(&p, "from")?, s(&p, "to")?);
            let nm = base_name(to);
            if !rpath::valid_name(nm) || (conn != LOCAL && nm.contains('\\')) {
                return Err(failed("That name can't be used."));
            }
            let v = hub.vfs(conn).await?;
            v.rename(from, to, false).await.map_err(vfs_err)?;
            Ok(json!({ "path": to }))
        }
        "files.remove" => {
            let conn = s(&p, "conn")?;
            let paths: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string).collect()).unwrap_or_default();
            let permanent = p.get("permanent").and_then(Value::as_bool).unwrap_or(false);
            let typed = p.get("typed").and_then(Value::as_str);
            let mut removed = 0u64;
            let mut errors = Vec::new();
            if conn == LOCAL {
                for path in &paths {
                    if local_protected(path) && typed.map(local_clean) != Some(local_clean(path)) {
                        return Err(OpError::new("PROTECTED", "This is a drive or your home folder: type its path to delete it."));
                    }
                }
                for path in &paths {
                    match LocalVfs.remove(path, RemoveOpts { recursive: true, permanent }).await {
                        Ok(n) => removed += n,
                        Err(e) => errors.push(json!({ "path": path, "error": e.message() })),
                    }
                }
            } else if storage::is_storage_conn(conn) {
                let v = hub.vfs(conn).await?;
                for path in &paths {
                    if rpath::normalize(path) == "/" && typed.map(rpath::normalize).as_deref() != Some("/") {
                        return Err(OpError::new("PROTECTED", "This is the storage's top folder: type its path to delete it."));
                    }
                }
                for path in &paths {
                    match v.remove(path, RemoveOpts { recursive: true, permanent: true }).await {
                        Ok(n) => removed += n,
                        Err(e) => errors.push(json!({ "path": path, "error": e.message() })),
                    }
                }
            } else {
                let c = hub.conn(conn).ok_or_else(|| OpError::new("NOT_CONNECTED", "The server isn't open in Files."))?;
                let sftp = c.sftp().await.map_err(|m| OpError::new("NOT_CONNECTED", m))?;
                let home = c.home();
                for path in &paths {
                    if rpath::is_protected(&rpath::normalize(path), home.as_deref()) && typed.map(rpath::normalize) != Some(rpath::normalize(path)) {
                        return Err(OpError::new("PROTECTED", "This is a system folder or the home folder: type its path to delete it."));
                    }
                }
                for path in &paths {
                    match sftp_files::remove(&sftp, path, home.as_deref(), typed).await {
                        Ok(v) => removed += v["removed"].as_u64().unwrap_or(0),
                        Err(m) => errors.push(json!({ "path": path, "error": m })),
                    }
                }
            }
            Ok(json!({ "removed": removed, "failed": errors }))
        }
        "files.open" => {
            let path = PathBuf::from(s(&p, "path")?);
            if !path.is_absolute() || !path.exists() {
                return Err(OpError::new("NOT_FOUND", "That file is gone."));
            }
            let reveal = p.get("reveal").and_then(Value::as_bool).unwrap_or(false);
            if reveal && !path.is_dir() {
                crate::os::editor::reveal(&path).map_err(failed)?;
            } else if path.is_dir() {
                crate::os::editor::open_in_file_manager(&path).map_err(failed)?;
            } else {
                crate::os::editor::open_file(&path).map_err(failed)?;
            }
            Ok(json!({ "ok": true }))
        }
        "files.storage.list" => Ok(json!({ "connections": storage::list(&root).iter().map(StorageDef::view).collect::<Vec<_>>() })),
        "files.storage.save" => {
            let def: StorageDef = p.get("conn").cloned().and_then(|v| serde_json::from_value(v).ok()).ok_or_else(|| OpError::new("BAD_PARAMS", "conn must be a storage connection"))?;
            let forget = p.get("forgetPassword").and_then(Value::as_bool).unwrap_or(false);
            let pw = p.get("password").and_then(Value::as_str).filter(|x| !x.is_empty());
            let secret = if forget { Some("") } else { pw };
            let was = (!def.id.is_empty()).then(|| storage::get(&root, &def.id)).flatten();
            let saved = storage::save(&root, def, secret).map_err(failed)?;
            // A changed connection signs in again with what it says now.
            if let Some(w) = was {
                hub.drop_storage(&w.conn_id());
            }
            hub.bump();
            Ok(saved.view())
        }
        "files.storage.local" => {
            let svc = p.get("service").and_then(Value::as_str).unwrap_or_default();
            let section = engine.config.raw_section(&["services", svc]);
            let (name, port) = match svc {
                "minio" => ("MinIO (local)", crate::services::silo::minio_ports(&section.unwrap_or_default()).0),
                "silo" => ("SILO (local)", section.map(|s| crate::services::silo::silo_ports(&s).0).ok_or_else(|| OpError::new("FAILED", "SILO isn't installed."))?),
                _ => return Err(OpError::new("BAD_PARAMS", "service must be minio or silo")),
            };
            let preset = format!("local-{svc}");
            let was = storage::list(&root).into_iter().find(|d| d.preset == preset);
            let def: StorageDef = serde_json::from_value(json!({
                "id": was.as_ref().map(|d| d.id.clone()).unwrap_or_default(), "name": was.as_ref().map_or(name.to_string(), |d| d.name.clone()),
                "kind": "s3", "host": "127.0.0.1", "port": port, "user": crate::services::silo::ROOT_USER, "root": "",
                "preset": preset, "region": crate::services::silo::REGION, "pathStyle": true, "insecureHttp": true,
            }))
            .map_err(|e| OpError::new("FAILED", e.to_string()))?;
            let saved = storage::save(&root, def, Some(crate::services::silo::ROOT_PASSWORD)).map_err(failed)?;
            if was.is_some_and(|w| w.port != saved.port) {
                hub.drop_storage(&saved.conn_id());
            }
            hub.bump();
            Ok(saved.view())
        }
        "files.storage.remove" => {
            let id = s(&p, "id")?;
            if let Some(d) = storage::get(&root, id) {
                hub.drop_storage(&d.conn_id());
            }
            Ok(json!({ "ok": storage::remove(&root, id).map_err(failed)? }))
        }
        "files.storage.duplicate" => {
            let d = storage::duplicate(&root, s(&p, "id")?).map_err(failed)?;
            hub.bump();
            Ok(d.view())
        }
        "xfer.list" => Ok(json!(hub.jobs())),
        "xfer.copy" => {
            let (from, to, dir) = (s(&p, "from")?, s(&p, "to")?, s(&p, "dir")?);
            let paths: Vec<String> = p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string).collect()).unwrap_or_default();
            if paths.is_empty() {
                return Err(OpError::new("BAD_PARAMS", "Nothing to copy."));
            }
            let mv = p.get("move").and_then(Value::as_bool).unwrap_or(false);
            let (sv, dv) = (hub.vfs(from).await?, hub.vfs(to).await?);
            // A move on one connection is a rename into the folder.
            if mv && from == to {
                let mut moved = 0;
                let mut errors = Vec::new();
                for path in &paths {
                    let dst = dv.join(dir, base_name(path));
                    if is_within(path, dir) {
                        errors.push(json!({ "path": path, "error": format!("{} can't go into itself.", base_name(path)) }));
                        continue;
                    }
                    match sv.rename(path, &dst, false).await {
                        Ok(()) => moved += 1,
                        Err(e) => errors.push(json!({ "path": path, "error": e.message() })),
                    }
                }
                hub.bump();
                return Ok(json!({ "moved": moved, "failed": errors, "ids": [] }));
            }
            let ex = expand(&*sv, from, &paths, &*dv, to, dir).await.map_err(vfs_err)?;
            let policy = policy_of(p.get("policy"));
            let per_item: HashMap<String, Policy> = p.get("perItem").and_then(Value::as_object).map(|o| o.iter().map(|(k, v)| (k.clone(), policy_of(Some(v)))).collect()).unwrap_or_default();
            let plan = hub.engine.preflight(&ex.items, policy, &per_item).await.map_err(vfs_err)?;
            let conflicts: Vec<Value> = plan
                .iter()
                .filter(|x| x.decision == super::transfer::Decision::Ask)
                .map(|x| {
                    let e = x.existing.as_ref();
                    json!({ "name": base_name(&x.dst.path), "dst": x.dst.path, "src": x.src.path, "srcSize": x.size, "srcMtime": x.mtime, "dstSize": e.map(|e| e.size), "dstMtime": e.and_then(|e| e.mtime) })
                })
                .collect();
            if !conflicts.is_empty() {
                return Ok(json!({ "conflicts": conflicts, "files": ex.items.len(), "ids": [] }));
            }
            for d in &ex.mkdirs {
                match dv.mkdir(d).await {
                    Ok(()) | Err(VfsError::Exists(_)) => {}
                    Err(e) => return Err(vfs_err(e)),
                }
            }
            let src_of: HashMap<String, Endpoint> = plan.iter().map(|x| (x.dst.path.clone(), x.src.clone())).collect();
            let ids = hub.engine.enqueue(TAG, plan).map_err(vfs_err)?;
            let skipped = ids.iter().filter(|i| hub.engine.get(i).is_some_and(|j| j.state() == State::Skipped)).count();
            if mv {
                let mut g = MoveGroup { pending: HashSet::new(), src_of: HashMap::new(), dirs: Vec::new() };
                for i in &ids {
                    if let Some(j) = hub.engine.get(i) {
                        if j.state() == State::Skipped {
                            continue;
                        }
                        if let Some(src) = src_of.get(&j.dst.path) {
                            g.pending.insert(i.clone());
                            g.src_of.insert(i.clone(), src.clone());
                        }
                    }
                }
                g.dirs = ex.src_dirs.iter().rev().map(|d| Endpoint::new(from, d.as_str())).collect();
                hub.moves.guard().push(g);
                // Copies that finished before the group was there.
                let done: Vec<String> = ids.iter().filter(|i| hub.engine.get(i).is_some_and(|j| j.state().finished())).cloned().collect();
                hub.settle_moves(&done);
            }
            hub.bump();
            Ok(json!({ "ids": ids, "files": ex.items.len(), "skipped": skipped, "links": ex.links }))
        }
        "xfer.pause" => Ok(json!({ "ok": hub.engine.pause(&id(&p)?) })),
        "xfer.resume" => Ok(json!({ "ok": hub.engine.resume(&id(&p)?) })),
        "xfer.retry" => Ok(json!({ "ok": hub.engine.retry(&id(&p)?) })),
        "xfer.cancel" => Ok(json!({ "ok": hub.engine.cancel(&id(&p)?) })),
        "xfer.pauseAll" | "xfer.resumeAll" => {
            let pause = name == "xfer.pauseAll";
            let mut n = 0;
            for j in hub.engine.jobs().iter().filter(|j| j.tag == TAG) {
                let ok = match (pause, j.state()) {
                    (true, State::Queued | State::Running) => hub.engine.pause(&j.id),
                    (false, State::Paused) => hub.engine.resume(&j.id),
                    _ => false,
                };
                n += ok as usize;
            }
            Ok(json!({ "count": n }))
        }
        "xfer.clear" => {
            hub.engine.clear_finished();
            hub.bump();
            Ok(json!({ "ok": true }))
        }
        _ => Err(OpError::new("UNKNOWN_OP", name.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_paths_are_cleaned_and_roots_protected() {
        assert_eq!(local_clean("C:"), "C:\\");
        assert_eq!(local_clean("C:\\"), "C:\\");
        assert_eq!(local_clean("C:\\Users\\a\\"), "C:\\Users\\a");
        assert_eq!(local_clean("/home/a/"), "/home/a");
        assert_eq!(local_clean("/"), "/");
        assert!(local_protected(&crate::base::paths::home_dir().to_string_lossy()));
        assert!(local_protected(if cfg!(windows) { "C:\\" } else { "/" }));
        assert!(!local_protected(&crate::base::paths::home_dir().join("x").to_string_lossy()));
    }

    #[test]
    fn a_folder_never_goes_into_itself() {
        assert!(is_within("/srv/a", "/srv/a"));
        assert!(is_within("/srv/a", "/srv/a/b"));
        assert!(!is_within("/srv/a", "/srv/ab"));
        assert!(is_within("C:\\x", "C:\\x\\y"));
    }

    #[test]
    fn the_files_ops_are_window_only() {
        for o in OPS {
            assert!(crate::remote::ssh::window_only(o.name) && crate::remote::ssh::private_op(o.name), "{}", o.name);
            assert!(crate::api::ops::find(o.name).is_some(), "{} not in the registry", o.name);
        }
        assert!(crate::api::mcp_setup::published().all(|o| !o.name.starts_with("files.") && !o.name.starts_with("xfer.")));
    }

    /// A disconnect between getting the backend and starting the search on it.
    #[tokio::test]
    async fn a_search_does_not_start_on_a_storage_closed_since() {
        let (t, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (hub, path) = (Hub::new(t.path()), dir.path().to_string_lossy().to_string());
        let open = || {
            let (c, v) = (StorageConn::new(t.path(), "s3:x", Arc::new(|| {})), Arc::new(LocalVfs) as Arc<dyn Vfs>);
            c.set_open(v.clone());
            hub.storage.guard().insert("s3:x".into(), c);
            v
        };
        let v = open();
        assert!(hub.start_search("s3:x", v.clone(), &path, "a").is_ok());
        assert!(hub.disconnect("s3:x").await);
        assert_eq!(hub.start_search("s3:x", v.clone(), &path, "a").unwrap_err().code, "NOT_CONNECTED");
        // Opened again meanwhile: the old backend is still the closed one.
        let now = open();
        assert_eq!(hub.start_search("s3:x", v, &path, "a").unwrap_err().code, "NOT_CONNECTED");
        assert!(hub.start_search("s3:x", now, &path, "a").is_ok());
    }

    #[tokio::test]
    async fn a_local_tree_expands_parents_first_and_moves_rename() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        std::fs::create_dir_all(src.join("a").join("b")).unwrap();
        std::fs::write(src.join("a").join("one.txt"), b"1").unwrap();
        std::fs::write(src.join("a").join("b").join("two.txt"), b"22").unwrap();
        std::fs::write(src.join("top.txt"), b"t").unwrap();
        let dst = t.path().join("dst");
        std::fs::create_dir_all(&dst).unwrap();
        let paths = vec![src.join("a").to_string_lossy().to_string(), src.join("top.txt").to_string_lossy().to_string()];
        let d = dst.to_string_lossy().to_string();
        let ex = expand(&LocalVfs, LOCAL, &paths, &LocalVfs, LOCAL, &d).await.unwrap();
        assert_eq!(ex.items.len(), 3);
        assert_eq!(ex.mkdirs, vec![dst.join("a").to_string_lossy().to_string(), dst.join("a").join("b").to_string_lossy().to_string()]);
        assert_eq!(ex.src_dirs.len(), 2);
        // Into itself: refused.
        let inner = src.join("a").join("b").to_string_lossy().to_string();
        assert!(expand(&LocalVfs, LOCAL, &paths[..1], &LocalVfs, LOCAL, &inner).await.is_err());
    }
}
