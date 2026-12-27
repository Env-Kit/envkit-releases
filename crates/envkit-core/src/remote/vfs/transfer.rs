//! The transfer queue (v2): copies files between any two backends (local ↔ SFTP today, FTP and
//! S3 later; remote → remote streams through EnvKit).
//!
//! - At most `concurrency` jobs run at once (3 by default, 1–8), and at most a per-connection
//!   limit on any one connection.
//! - States: queued, running, paused, done, failed, canceled, skipped.
//! - A job writes `<target>.part` and renames it when complete. Pause keeps the partial file;
//!   resume continues from its size (when both sides can seek and the source didn't change). A
//!   network error is retried 3 times with a growing wait; after that the job is failed and
//!   Retry continues it the same way. Cancel deletes the partial file.
//! - The written size is checked against the source; the source's mtime is kept where the
//!   destination can set it.
//! - Conflicts are settled before anything runs (`preflight`): overwrite, skip, rename, if newer,
//!   resume, or ask (the window asks once and sends a policy for all, or one per item).
//! - With a store file (`<data>/files/queue.json`) the queue survives a restart, every
//!   unfinished job paused. It holds connection ids and paths only, never a secret.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, Semaphore};

use super::local::LocalVfs;
use super::{Entry, Vfs, VfsError, WriteMode};
use crate::base::sync::Lock;

/// This machine's disk, always registered.
pub const LOCAL: &str = "local";
pub const DEFAULT_CONCURRENCY: usize = 3;
pub const MAX_CONCURRENCY: usize = 8;
/// Automatic retries after a network error.
pub const RETRIES: u32 = 3;
const CHUNK: usize = 256 * 1024;
/// The speed is the bytes moved over about this long.
pub const RATE_WINDOW: Duration = Duration::from_secs(5);
/// No bytes for this long: the link stalled (a dropped connection not noticed yet), no speed.
pub const STALL: Duration = Duration::from_secs(3);

/// A file on one connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub conn: String,
    pub path: String,
}

impl Endpoint {
    pub fn new(conn: impl Into<String>, path: impl Into<String>) -> Self {
        Self { conn: conn.into(), path: path.into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Queued,
    Running,
    Paused,
    Done,
    Failed,
    Canceled,
    Skipped,
}

impl State {
    pub fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Canceled | Self::Skipped)
    }
}

/// What to do when the destination exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Policy {
    Ask,
    Overwrite,
    Skip,
    Rename,
    IfNewer,
    Resume,
}

/// The pre-flight answer for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "offset", rename_all = "camelCase")]
pub enum Decision {
    /// Nothing there: write it.
    Write,
    Overwrite,
    Skip,
    /// Under a free name next to it.
    Rename,
    /// Append to the existing file from this offset.
    Resume(u64),
    /// The user decides (the conflict dialog).
    Ask,
}

/// Size and mtime of a file (either side).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub size: u64,
    pub mtime: Option<u64>,
}

impl From<&Entry> for Meta {
    fn from(e: &Entry) -> Self {
        Self { size: e.size, mtime: e.mtime }
    }
}

/// The conflict matrix: what `policy` does with `src` when `dst` is (or isn't) there.
pub fn resolve(policy: Policy, src: Meta, dst: Option<Meta>) -> Decision {
    let Some(dst) = dst else { return Decision::Write };
    match policy {
        Policy::Ask => Decision::Ask,
        Policy::Overwrite => Decision::Overwrite,
        Policy::Skip => Decision::Skip,
        Policy::Rename => Decision::Rename,
        // Only a source known to be newer replaces; an unknown time never destroys anything.
        Policy::IfNewer => match (src.mtime, dst.mtime) {
            (Some(s), Some(d)) if s > d => Decision::Overwrite,
            _ => Decision::Skip,
        },
        Policy::Resume => {
            if dst.size < src.size {
                Decision::Resume(dst.size)
            } else if dst.size == src.size {
                Decision::Skip
            } else {
                Decision::Overwrite
            }
        }
    }
}

/// Where a partial transfer continues: the size of the partial file this job wrote, when both
/// sides can seek, the source is unchanged and the partial isn't longer than the source; else 0.
pub fn resume_offset(partial: Option<u64>, src_size: u64, src_unchanged: bool, can_resume: bool) -> u64 {
    match partial {
        Some(p) if can_resume && src_unchanged && p <= src_size => p,
        _ => 0,
    }
}

/// The wait before automatic retry `attempt` (1-based): base, 2×base, 4×base.
pub fn backoff(base: Duration, attempt: u32) -> Duration {
    base.saturating_mul(1u32 << attempt.saturating_sub(1).min(8))
}

/// `<path>.part`.
pub fn part_path(path: &str) -> String {
    format!("{path}.part")
}

/// The last component of a path in either style (`/` or `\`).
pub fn base_name(path: &str) -> &str {
    let t = path.trim_end_matches(['/', '\\']);
    t.rfind(['/', '\\']).map(|i| &t[i + 1..]).unwrap_or(t)
}

/// `path` with its last component replaced by `name`.
pub fn sibling(path: &str, name: &str) -> String {
    let t = path.trim_end_matches(['/', '\\']);
    match t.rfind(['/', '\\']) {
        Some(i) => format!("{}{name}", &t[..=i]),
        None => name.to_string(),
    }
}

/// `name (n).ext` (n ≥ 2).
pub fn numbered(name: &str, n: u32) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

/// A run's speed: the bytes moved in this run (never the offset it resumed from) over the last
/// `RATE_WINDOW`, so a resumed transfer shows what the link does now.
#[derive(Debug, Default)]
pub struct Rate {
    /// (when, bytes moved in this run by then), oldest first.
    samples: VecDeque<(Instant, u64)>,
}

impl Rate {
    /// A new run starts at `now` with nothing moved.
    pub fn reset(&mut self, now: Instant) {
        self.samples.clear();
        self.samples.push_back((now, 0));
    }

    /// `moved` bytes in this run by `now`.
    pub fn record(&mut self, now: Instant, moved: u64) {
        self.samples.push_back((now, moved));
        // Keeps one sample at or before the window's start as the base.
        while self.samples.len() > 2 && self.samples.get(1).is_some_and(|(t, _)| now.saturating_duration_since(*t) >= RATE_WINDOW) {
            self.samples.pop_front();
        }
    }

    /// Bytes per second at `now` (0 until a fifth of a second has passed).
    pub fn speed(&self, now: Instant) -> u64 {
        let (Some(&(t0, b0)), Some(&(t1, b1))) = (self.samples.front(), self.samples.back()) else { return 0 };
        if self.samples.len() > 1 && now.saturating_duration_since(t1) > STALL {
            return 0;
        }
        let secs = now.saturating_duration_since(t0).as_secs_f64();
        if secs > 0.2 {
            (b1.saturating_sub(b0) as f64 / secs) as u64
        } else {
            0
        }
    }
}

/// A backend for a connection id, opened on demand (after a dropped connection, again).
#[async_trait]
pub trait Connector: Send + Sync {
    async fn open(&self) -> Result<Arc<dyn Vfs>, VfsError>;
}

struct LocalConnector;

#[async_trait]
impl Connector for LocalConnector {
    async fn open(&self) -> Result<Arc<dyn Vfs>, VfsError> {
        Ok(Arc::new(LocalVfs))
    }
}

/// One file to copy, after the pre-flight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Planned {
    pub src: Endpoint,
    pub dst: Endpoint,
    pub size: u64,
    pub mtime: Option<u64>,
    /// What is at the destination now.
    pub existing: Option<Entry>,
    pub decision: Decision,
}

/// What a job does at the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "offset", rename_all = "camelCase")]
pub enum Action {
    /// A new file: never replaces one that appeared since.
    Write,
    Overwrite,
    /// Append to the existing destination from this offset.
    Resume(u64),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inner {
    state: Option<State>,
    error: Option<String>,
    /// The failure's `VfsError::code` (NETWORK, DENIED, ...): the window words it.
    #[serde(default)]
    error_code: Option<String>,
    attempts: u32,
    /// The source as first seen (size, mtime): a change restarts from 0.
    src_seen: Option<(u64, Option<u64>)>,
    /// This job has written a partial file (so a resume may continue it).
    wrote_part: bool,
    /// The partial file, when it isn't next to the destination (that is a link).
    #[serde(default)]
    part: Option<String>,
}

const RUN: u8 = 0;
const PAUSE: u8 = 1;
const CANCEL: u8 = 2;

pub struct Job {
    pub id: String,
    /// Who it belongs to (a Servers tab id, `files`).
    pub tag: String,
    pub name: String,
    pub src: Endpoint,
    pub dst: Endpoint,
    pub action: Action,
    size: AtomicU64,
    done: AtomicU64,
    inner: Mutex<Inner>,
    /// This run's speed (bytes moved since it started or resumed).
    rate: Mutex<Rate>,
    /// Where this run started (the resumed offset).
    run_from: AtomicU64,
    signal: AtomicU8,
    wake: Notify,
    /// Bumped on every start: an older task that still waits for a slot gives up.
    gen: AtomicU64,
}

impl Job {
    pub fn state(&self) -> State {
        self.inner.guard().state.unwrap_or(State::Queued)
    }

    pub fn size(&self) -> u64 {
        self.size.load(Ordering::SeqCst)
    }

    pub fn done(&self) -> u64 {
        self.done.load(Ordering::SeqCst)
    }

    pub fn error(&self) -> Option<String> {
        self.inner.guard().error.clone()
    }

    /// The last error's `VfsError::code` (a retry in progress or the failure).
    pub fn error_code(&self) -> Option<String> {
        self.inner.guard().error_code.clone()
    }

    pub fn attempts(&self) -> u32 {
        self.inner.guard().attempts
    }

    /// Bytes per second over the last few seconds of this run (0 unless running, and 0 while it
    /// waits to retry after a dropped connection: never a fading rate).
    pub fn speed(&self) -> u64 {
        {
            let i = self.inner.guard();
            if i.state != Some(State::Running) || i.error_code.is_some() {
                return 0;
            }
        }
        self.rate.guard().speed(Instant::now())
    }

    /// A run starts writing at `offset` (0, or where a resume continues).
    fn begin_run(&self, offset: u64) {
        // A retry that got this far is connected again: its "Trying again…" note goes.
        {
            let mut i = self.inner.guard();
            i.error = None;
            i.error_code = None;
        }
        self.done.store(offset, Ordering::SeqCst);
        self.run_from.store(offset, Ordering::SeqCst);
        self.rate.guard().reset(Instant::now());
    }

    /// `n` more bytes arrived.
    fn moved(&self, n: u64) {
        let done = self.done.fetch_add(n, Ordering::SeqCst) + n;
        self.rate.guard().record(Instant::now(), done.saturating_sub(self.run_from.load(Ordering::SeqCst)));
    }

    pub fn view(&self) -> Value {
        json!({
            "id": self.id, "tag": self.tag, "name": self.name, "src": self.src, "dst": self.dst,
            "size": self.size(), "done": self.done(), "state": self.state(), "error": self.error(), "errorCode": self.error_code(),
            "attempts": self.attempts(), "speed": self.speed(),
        })
    }

    /// The partial file this job writes (not for `atomic_put` backends).
    fn part(&self) -> String {
        self.inner.guard().part.clone().unwrap_or_else(|| part_path(&self.dst.path))
    }

    fn set(&self, state: State, error: Option<String>) {
        let mut i = self.inner.guard();
        i.state = Some(state);
        i.error = error;
        i.error_code = None;
    }
}

/// A job in the store file.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    id: String,
    tag: String,
    name: String,
    src: Endpoint,
    dst: Endpoint,
    action: Action,
    size: u64,
    done: u64,
    #[serde(flatten)]
    inner: Inner,
}

type Listener = Arc<dyn Fn(&Job) + Send + Sync>;

struct Shared {
    jobs: Mutex<Vec<Arc<Job>>>,
    connectors: Mutex<HashMap<String, Arc<dyn Connector>>>,
    global: Arc<Semaphore>,
    limit: Mutex<usize>,
    per_conn: Mutex<HashMap<String, (usize, Arc<Semaphore>)>>,
    store: Option<PathBuf>,
    listener: Mutex<Option<Listener>>,
    backoff: Mutex<Duration>,
}

/// The queue. Cheap to clone (one shared state).
#[derive(Clone)]
pub struct Engine {
    s: Arc<Shared>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(None)
    }
}

/// Why a run stopped short.
enum Stop {
    Paused,
    Canceled,
    Failed(VfsError),
}

impl From<VfsError> for Stop {
    fn from(e: VfsError) -> Self {
        Stop::Failed(e)
    }
}

impl Engine {
    /// A queue; with `store`, saved there and restored from it (unfinished jobs paused).
    pub fn new(store: Option<PathBuf>) -> Self {
        let e = Self {
            s: Arc::new(Shared {
                jobs: Mutex::default(),
                connectors: Mutex::default(),
                global: Arc::new(Semaphore::new(DEFAULT_CONCURRENCY)),
                limit: Mutex::new(DEFAULT_CONCURRENCY),
                per_conn: Mutex::default(),
                store,
                listener: Mutex::default(),
                backoff: Mutex::new(Duration::from_secs(1)),
            }),
        };
        e.register(LOCAL, Arc::new(LocalConnector));
        e.restore();
        e
    }

    /// `<data>/files/queue.json`.
    pub fn store_path(data_root: &std::path::Path) -> PathBuf {
        data_root.join("files").join("queue.json")
    }

    /// Called on every state change, and while running at most every 200 ms.
    pub fn set_listener(&self, f: impl Fn(&Job) + Send + Sync + 'static) {
        *self.s.listener.guard() = Some(Arc::new(f));
    }

    /// The wait before the first automatic retry (doubles after); tests shorten it.
    pub fn set_backoff(&self, base: Duration) {
        *self.s.backoff.guard() = base;
    }

    pub fn register(&self, conn: &str, c: Arc<dyn Connector>) {
        self.s.connectors.guard().insert(conn.to_string(), c);
    }

    pub fn unregister(&self, conn: &str) {
        if conn != LOCAL {
            self.s.connectors.guard().remove(conn);
        }
    }

    /// How many jobs run at once (1–8).
    pub fn set_concurrency(&self, n: usize) {
        let n = n.clamp(1, MAX_CONCURRENCY);
        let mut cur = self.s.limit.guard();
        if n > *cur {
            self.s.global.add_permits(n - *cur);
        } else if n < *cur {
            let (sem, k) = (self.s.global.clone(), (*cur - n) as u32);
            // Takes the surplus slots as they free up, and keeps them.
            tokio::spawn(async move {
                if let Ok(p) = sem.acquire_many_owned(k).await {
                    p.forget();
                }
            });
        }
        *cur = n;
    }

    pub fn concurrency(&self) -> usize {
        *self.s.limit.guard()
    }

    /// At most `n` jobs at once on one connection (a server that allows few sessions).
    pub fn set_conn_limit(&self, conn: &str, n: usize) {
        let n = n.clamp(1, MAX_CONCURRENCY);
        self.s.per_conn.guard().insert(conn.to_string(), (n, Arc::new(Semaphore::new(n))));
    }

    pub fn jobs(&self) -> Vec<Arc<Job>> {
        self.s.jobs.guard().clone()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Job>> {
        self.s.jobs.guard().iter().find(|j| j.id == id).cloned()
    }

    /// The pre-flight: what each copy does at its destination under `policy` (an item's own
    /// policy in `per_item`, by destination path, wins). Folders are refused; a Rename gets its
    /// free name here.
    pub async fn preflight(&self, items: &[(Endpoint, Endpoint)], policy: Policy, per_item: &HashMap<String, Policy>) -> Result<Vec<Planned>, VfsError> {
        let mut out = Vec::new();
        let mut taken: Vec<String> = Vec::new();
        for (src, dst) in items {
            let sv = self.open(&src.conn).await?;
            let dv = self.open(&dst.conn).await?;
            let st = sv.stat(&src.path).await?;
            if st.is_dir() {
                return Err(VfsError::Other(format!("{} is a folder.", base_name(&src.path))));
            }
            let existing = match dv.stat(&dst.path).await {
                Ok(e) => Some(e),
                Err(VfsError::NotFound(_)) => None,
                Err(e) => return Err(e),
            };
            let p = per_item.get(&dst.path).copied().unwrap_or(policy);
            let mut decision = resolve(p, Meta::from(&st), existing.as_ref().map(Meta::from));
            // Resuming appends to the file there; an atomic backend (S3) can't.
            if matches!(decision, Decision::Resume(_)) && (!(sv.caps().resume_down && dv.caps().resume_up) || dv.caps().atomic_put) {
                decision = Decision::Overwrite;
            }
            let mut dst = dst.clone();
            if decision == Decision::Rename {
                let name = base_name(&dst.path).to_string();
                let mut free = None;
                for n in 2..1000 {
                    let c = sibling(&dst.path, &numbered(&name, n));
                    if !taken.contains(&c) && !dv.exists(&c).await? {
                        free = Some(c);
                        break;
                    }
                }
                dst.path = free.ok_or_else(|| VfsError::Other("There are too many copies already.".into()))?;
            }
            taken.push(dst.path.clone());
            out.push(Planned { src: src.clone(), dst, size: st.size, mtime: st.mtime, existing, decision });
        }
        Ok(out)
    }

    /// Queues the planned copies (skips are listed as skipped; an Ask is refused: settle it
    /// first). Their ids.
    pub fn enqueue(&self, tag: &str, plan: Vec<Planned>) -> Result<Vec<String>, VfsError> {
        if plan.iter().any(|p| p.decision == Decision::Ask) {
            return Err(VfsError::Exists("Some files exist at the destination: choose what to do with them first.".into()));
        }
        let mut ids = Vec::new();
        for p in plan {
            let action = match p.decision {
                Decision::Write | Decision::Rename => Action::Write,
                Decision::Overwrite => Action::Overwrite,
                Decision::Resume(o) => Action::Resume(o),
                Decision::Skip | Decision::Ask => {
                    let j = self.make(tag, p.src, p.dst, p.size, Action::Write);
                    j.set(State::Skipped, None);
                    ids.push(j.id.clone());
                    self.push(j, false);
                    continue;
                }
            };
            let j = self.make(tag, p.src, p.dst, p.size, action);
            ids.push(j.id.clone());
            self.push(j, true);
        }
        self.save();
        Ok(ids)
    }

    /// Queues one copy as it is (the Servers panel: its own conflict check came first).
    pub fn add(&self, tag: &str, src: Endpoint, dst: Endpoint, size: u64, action: Action) -> String {
        let j = self.make(tag, src, dst, size, action);
        let id = j.id.clone();
        self.push(j, true);
        self.save();
        id
    }

    fn make(&self, tag: &str, src: Endpoint, dst: Endpoint, size: u64, action: Action) -> Arc<Job> {
        Arc::new(Job {
            id: format!("x{}", crate::base::broker_protocol::random_hex(6)),
            tag: tag.to_string(),
            name: base_name(&src.path).to_string(),
            src,
            dst,
            action,
            size: AtomicU64::new(size),
            done: AtomicU64::new(0),
            inner: Mutex::new(Inner { state: Some(State::Queued), ..Default::default() }),
            rate: Mutex::default(),
            run_from: AtomicU64::new(0),
            signal: AtomicU8::new(RUN),
            wake: Notify::new(),
            gen: AtomicU64::new(0),
        })
    }

    fn push(&self, j: Arc<Job>, start: bool) {
        self.s.jobs.guard().push(j.clone());
        self.emit(&j);
        if start {
            self.spawn(j);
        }
    }

    fn emit(&self, j: &Job) {
        let l = self.s.listener.guard().clone();
        if let Some(l) = l {
            l(j);
        }
    }

    async fn open(&self, conn: &str) -> Result<Arc<dyn Vfs>, VfsError> {
        let c = self.s.connectors.guard().get(conn).cloned();
        match c {
            Some(c) => c.open().await,
            None => Err(VfsError::Network("Not connected: connect to the server again.".into())),
        }
    }

    fn spawn(&self, job: Arc<Job>) {
        let gen = job.gen.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        tokio::spawn(async move { me.run(job, gen).await });
    }

    async fn run(&self, job: Arc<Job>, gen: u64) {
        let Ok(_slot) = self.s.global.clone().acquire_owned().await else { return };
        let mut conns: Vec<_> = [&job.src.conn, &job.dst.conn].into_iter().filter(|c| *c != LOCAL).cloned().collect();
        conns.sort();
        conns.dedup();
        let mut _conn_slots = Vec::new();
        for c in conns {
            let sem = self.s.per_conn.guard().get(&c).map(|(_, s)| s.clone());
            if let Some(sem) = sem {
                let Ok(p) = sem.acquire_owned().await else { return };
                _conn_slots.push(p);
            }
        }
        {
            // Paused, canceled or started again while it waited.
            let i = job.inner.guard();
            if job.gen.load(Ordering::SeqCst) != gen || i.state != Some(State::Queued) {
                return;
            }
        }
        job.set(State::Running, None);
        self.emit(&job);
        loop {
            let res = self.transfer_once(&job).await;
            match res {
                Ok(()) => job.set(State::Done, None),
                Err(Stop::Paused) => job.set(State::Paused, None),
                Err(Stop::Canceled) => {
                    self.drop_partial(&job).await;
                    job.set(State::Canceled, None);
                }
                Err(Stop::Failed(e)) if e.retryable() && job.attempts() < RETRIES => {
                    let attempt = {
                        let mut i = job.inner.guard();
                        i.attempts += 1;
                        i.error = Some(format!("{} Trying again…", e.message()));
                        i.error_code = Some(e.code().to_string());
                        i.attempts
                    };
                    self.emit(&job);
                    let wait = backoff(*self.s.backoff.guard(), attempt);
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = job.wake.notified() => {}
                    }
                    if job.signal.load(Ordering::SeqCst) == RUN {
                        continue;
                    }
                    if job.signal.load(Ordering::SeqCst) == CANCEL {
                        self.drop_partial(&job).await;
                        job.set(State::Canceled, None);
                    } else {
                        job.set(State::Paused, None);
                    }
                }
                Err(Stop::Failed(e)) => {
                    job.set(State::Failed, Some(e.message().to_string()));
                    job.inner.guard().error_code = Some(e.code().to_string());
                }
            }
            break;
        }
        self.emit(&job);
        self.save();
    }

    async fn drop_partial(&self, job: &Job) {
        let wrote = job.inner.guard().wrote_part;
        if !wrote || matches!(job.action, Action::Resume(_)) {
            return;
        }
        if let Ok(v) = self.open(&job.dst.conn).await {
            if v.caps().atomic_put {
                let _ = v.drop_partial(&job.dst.path).await;
            } else {
                let _ = v.remove(&job.part(), super::RemoveOpts { recursive: false, permanent: true }).await;
            }
        }
        let mut i = job.inner.guard();
        i.wrote_part = false;
        drop(i);
        job.done.store(0, Ordering::SeqCst);
    }

    fn signalled(job: &Job) -> Option<Stop> {
        match job.signal.load(Ordering::SeqCst) {
            PAUSE => Some(Stop::Paused),
            CANCEL => Some(Stop::Canceled),
            _ => None,
        }
    }

    async fn transfer_once(&self, job: &Job) -> Result<(), Stop> {
        if let Some(s) = Self::signalled(job) {
            return Err(s);
        }
        let sv = self.open(&job.src.conn).await?;
        let dv = self.open(&job.dst.conn).await?;
        let st = sv.stat(&job.src.path).await?;
        if st.is_dir() {
            return Err(Stop::Failed(VfsError::Other(format!("{} is a folder.", job.name))));
        }
        let size = st.size;
        job.size.store(size, Ordering::SeqCst);
        let (unchanged, wrote) = {
            let mut i = job.inner.guard();
            let now = (size, st.mtime);
            let same = i.src_seen.is_none_or(|s| s == now);
            i.src_seen = Some(now);
            (same, i.wrote_part)
        };
        let can_resume = sv.caps().resume_down && dv.caps().resume_up;
        // S3: the file only shows once complete, so it is written in place; what an earlier run
        // sent waits as an unfinished upload.
        let atomic = dv.caps().atomic_put;
        // What the finished upload goes to: a link's target, the link stays.
        let replaces = job.action == Action::Overwrite && !atomic;
        let dst = if replaces { dv.upload_target(&job.dst.path).await? } else { job.dst.path.clone() };
        let (target, mut offset) = match job.action {
            Action::Resume(first) => {
                let cur = if wrote { dv.stat(&job.dst.path).await.ok().map(|e| e.size) } else { Some(first) };
                let off = resume_offset(cur, size, unchanged || !wrote, can_resume);
                (job.dst.path.clone(), off)
            }
            Action::Write | Action::Overwrite if atomic => {
                let prior = if wrote { dv.partial(&job.dst.path).await.ok().flatten() } else { None };
                (job.dst.path.clone(), resume_offset(prior, size, unchanged, can_resume))
            }
            Action::Write | Action::Overwrite => {
                let part = part_path(&dst);
                let before = job.part();
                let moved = before != part;
                if moved && wrote {
                    // The link points somewhere else since the last run.
                    let _ = dv.remove(&before, super::RemoveOpts { recursive: false, permanent: true }).await;
                }
                job.inner.guard().part = (dst != job.dst.path).then(|| part.clone());
                let wrote = wrote && !moved;
                let prior = if wrote { dv.stat(&part).await.ok().map(|e| e.size) } else { None };
                (part, resume_offset(prior, size, unchanged, can_resume))
            }
        };
        let mut resumed = None;
        if offset > 0 {
            resumed = match dv.open_write(&target, WriteMode::Resume(offset)).await {
                // A partial file as read-only as what it replaces: start over with a new one.
                Err(VfsError::Denied(_)) if replaces => None,
                w => Some(w?),
            };
            if resumed.is_none() {
                offset = 0;
            }
        }
        let mut r = sv.open_read(&job.src.path, offset).await?;
        let mut w = match resumed {
            Some(w) => w,
            None if replaces => dv.open_upload(&target, &dst).await?,
            None => dv.open_write(&target, WriteMode::Overwrite).await?,
        };
        job.inner.guard().wrote_part = true;
        job.begin_run(offset);
        self.save();
        let mut buf = vec![0u8; CHUNK];
        let mut last = Instant::now();
        let copied: Result<(), Stop> = async {
            loop {
                if let Some(s) = Self::signalled(job) {
                    return Err(s);
                }
                let n = tokio::select! {
                    n = r.read(&mut buf) => n.map_err(|e| VfsError::stream(&e, &job.name))?,
                    _ = job.wake.notified() => continue,
                };
                if n == 0 {
                    break;
                }
                w.write_all(&buf[..n]).await.map_err(|e| VfsError::stream(&e, &job.name))?;
                job.moved(n as u64);
                if last.elapsed() >= Duration::from_millis(200) {
                    last = Instant::now();
                    self.emit(job);
                }
            }
            w.shutdown().await.map_err(|e| VfsError::stream(&e, &job.name))?;
            Ok(())
        }
        .await;
        if let Err(e) = copied {
            // What was written stays for a resume (a cancel deletes it after). An atomic write is
            // only dropped: shutting it down would complete it.
            if !atomic {
                let _ = w.shutdown().await;
            }
            return Err(e);
        }
        drop(w);
        drop(r);
        let written = dv.stat(&target).await?.size;
        if written != size {
            self.drop_partial(job).await;
            return Err(Stop::Failed(VfsError::Other(format!("{}: {written} bytes arrived of {size}; try again.", job.name))));
        }
        if replaces {
            dv.finish_upload(&target, &dst).await?;
        } else if target != job.dst.path {
            dv.rename(&target, &job.dst.path, false).await?;
        }
        job.inner.guard().wrote_part = false;
        if let (Some(m), true) = (st.mtime, dv.caps().mtime_set) {
            let _ = dv.set_mtime(&dst, m).await;
        }
        Ok(())
    }

    /// Pauses a queued or running job (a running one keeps its partial file).
    pub fn pause(&self, id: &str) -> bool {
        let Some(j) = self.get(id) else { return false };
        let ok = {
            let mut i = j.inner.guard();
            match i.state {
                Some(State::Queued) => {
                    i.state = Some(State::Paused);
                    j.gen.fetch_add(1, Ordering::SeqCst);
                    true
                }
                Some(State::Running) => {
                    j.signal.store(PAUSE, Ordering::SeqCst);
                    j.wake.notify_waiters();
                    true
                }
                _ => false,
            }
        };
        if ok {
            self.emit(&j);
            self.save();
        }
        ok
    }

    /// Queues a paused job again (it continues where it stopped).
    pub fn resume(&self, id: &str) -> bool {
        self.restart(id, &[State::Paused], false)
    }

    /// Queues a failed (or canceled) job again, with fresh automatic retries.
    pub fn retry(&self, id: &str) -> bool {
        self.restart(id, &[State::Failed, State::Canceled], true)
    }

    fn restart(&self, id: &str, from: &[State], reset: bool) -> bool {
        let Some(j) = self.get(id) else { return false };
        {
            let mut i = j.inner.guard();
            if !i.state.is_some_and(|s| from.contains(&s)) {
                return false;
            }
            i.state = Some(State::Queued);
            i.error = None;
            i.error_code = None;
            if reset {
                i.attempts = 0;
            }
        }
        j.signal.store(RUN, Ordering::SeqCst);
        self.emit(&j);
        self.save();
        self.spawn(j);
        true
    }

    /// Cancels a job; its partial file is deleted.
    pub fn cancel(&self, id: &str) -> bool {
        let Some(j) = self.get(id) else { return false };
        self.cancel_job(&j)
    }

    fn cancel_job(&self, j: &Arc<Job>) -> bool {
        let state = j.state();
        match state {
            State::Running => {
                j.signal.store(CANCEL, Ordering::SeqCst);
                j.wake.notify_waiters();
                true
            }
            State::Queued | State::Paused | State::Failed => {
                j.gen.fetch_add(1, Ordering::SeqCst);
                j.set(State::Canceled, None);
                self.emit(j);
                self.save();
                let (me, j) = (self.clone(), j.clone());
                tokio::spawn(async move { me.drop_partial(&j).await });
                true
            }
            _ => false,
        }
    }

    /// Cancels every job of `tag` (a closed tab).
    pub fn cancel_tag(&self, tag: &str) {
        for j in self.jobs().into_iter().filter(|j| j.tag == tag) {
            self.cancel_job(&j);
        }
    }

    /// Drops done, canceled and skipped jobs and failed ones (their partial files deleted).
    pub fn clear_finished(&self) {
        let gone: Vec<_> = {
            let mut list = self.s.jobs.guard();
            let (gone, keep) = list.drain(..).partition(|j| j.state().finished());
            *list = keep;
            gone
        };
        for j in gone.into_iter().filter(|j| j.state() == State::Failed) {
            let me = self.clone();
            tokio::spawn(async move { me.drop_partial(&j).await });
        }
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.s.store else { return };
        let saved: Vec<Saved> = self
            .jobs()
            .iter()
            .filter(|j| !matches!(j.state(), State::Done | State::Canceled | State::Skipped))
            .map(|j| Saved { id: j.id.clone(), tag: j.tag.clone(), name: j.name.clone(), src: j.src.clone(), dst: j.dst.clone(), action: j.action, size: j.size(), done: j.done(), inner: j.inner.guard().clone() })
            .collect();
        match serde_json::to_vec_pretty(&json!({ "version": 1, "jobs": saved })) {
            Ok(bytes) => {
                if let Err(e) = crate::base::atomic::write_atomic_mode(path, &bytes, Some(0o600)) {
                    tracing::warn!("could not save the transfer queue: {e}");
                }
            }
            Err(e) => tracing::warn!("could not save the transfer queue: {e}"),
        }
    }

    fn restore(&self) {
        let Some(path) = &self.s.store else { return };
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
        let Some(list) = v.get("jobs").cloned() else { return };
        let Ok(saved) = serde_json::from_value::<Vec<Saved>>(list) else { return };
        let mut jobs = self.s.jobs.guard();
        for s in saved {
            let mut inner = s.inner;
            inner.state = Some(match inner.state {
                Some(State::Failed) => State::Failed,
                _ => State::Paused,
            });
            jobs.push(Arc::new(Job {
                id: s.id,
                tag: s.tag,
                name: s.name,
                src: s.src,
                dst: s.dst,
                action: s.action,
                size: AtomicU64::new(s.size),
                done: AtomicU64::new(s.done),
                inner: Mutex::new(inner),
                rate: Mutex::default(),
                run_from: AtomicU64::new(0),
                signal: AtomicU8::new(RUN),
                wake: Notify::new(),
                gen: AtomicU64::new(0),
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(size: u64, mtime: Option<u64>) -> Meta {
        Meta { size, mtime }
    }

    #[test]
    fn conflict_matrix() {
        let src = m(100, Some(200));
        for p in [Policy::Ask, Policy::Overwrite, Policy::Skip, Policy::Rename, Policy::IfNewer, Policy::Resume] {
            assert_eq!(resolve(p, src, None), Decision::Write, "{p:?} with nothing there");
        }
        let dst = m(40, Some(100));
        assert_eq!(resolve(Policy::Ask, src, Some(dst)), Decision::Ask);
        assert_eq!(resolve(Policy::Overwrite, src, Some(dst)), Decision::Overwrite);
        assert_eq!(resolve(Policy::Skip, src, Some(dst)), Decision::Skip);
        assert_eq!(resolve(Policy::Rename, src, Some(dst)), Decision::Rename);
        assert_eq!(resolve(Policy::IfNewer, src, Some(dst)), Decision::Overwrite);
        assert_eq!(resolve(Policy::IfNewer, src, Some(m(40, Some(200)))), Decision::Skip, "same time");
        assert_eq!(resolve(Policy::IfNewer, src, Some(m(40, Some(300)))), Decision::Skip, "older");
        assert_eq!(resolve(Policy::IfNewer, m(100, None), Some(dst)), Decision::Skip, "unknown time never replaces");
        assert_eq!(resolve(Policy::IfNewer, src, Some(m(40, None))), Decision::Skip);
        assert_eq!(resolve(Policy::Resume, src, Some(dst)), Decision::Resume(40));
        assert_eq!(resolve(Policy::Resume, src, Some(m(100, None))), Decision::Skip, "already complete");
        assert_eq!(resolve(Policy::Resume, src, Some(m(150, None))), Decision::Overwrite, "longer than the source");
        assert_eq!(resolve(Policy::Resume, src, Some(m(0, None))), Decision::Resume(0));
    }

    #[test]
    fn resume_offsets() {
        assert_eq!(resume_offset(None, 100, true, true), 0, "no partial");
        assert_eq!(resume_offset(Some(40), 100, true, true), 40);
        assert_eq!(resume_offset(Some(100), 100, true, true), 100, "complete: only verify and rename");
        assert_eq!(resume_offset(Some(140), 100, true, true), 0, "longer than the source");
        assert_eq!(resume_offset(Some(40), 100, false, true), 0, "the source changed");
        assert_eq!(resume_offset(Some(40), 100, true, false), 0, "a side can't seek");
    }

    #[test]
    fn backoff_doubles() {
        let b = Duration::from_millis(100);
        assert_eq!(backoff(b, 1), Duration::from_millis(100));
        assert_eq!(backoff(b, 2), Duration::from_millis(200));
        assert_eq!(backoff(b, 3), Duration::from_millis(400));
        assert_eq!(backoff(b, 40), Duration::from_millis(100 * 256), "capped");
    }

    #[test]
    fn speed_counts_this_runs_bytes_over_a_sliding_window() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mb = 1_000_000u64;
        let mut r = Rate::default();
        r.reset(t0);
        assert_eq!(r.speed(at(100)), 0, "too early to say");
        // 1.9 MB/s for 3 s.
        for i in 1..=15 {
            r.record(at(i * 200), 19 * mb / 50 * i);
        }
        let s = r.speed(at(3000));
        assert!((1_800_000..=2_000_000).contains(&s), "{s}");
        // Then 0.5 MB/s for 10 s: the window forgets the faster start.
        let base = 19 * mb / 50 * 15;
        for i in 1..=50 {
            r.record(at(3000 + i * 200), base + mb / 10 * i);
        }
        let s = r.speed(at(13_000));
        assert!((450_000..=560_000).contains(&s), "{s}");
        // A stall: it falls instead of keeping the last rate.
        assert!(r.speed(at(30_000)) < s / 2);
    }

    #[test]
    fn a_stalled_run_shows_no_speed() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut r = Rate::default();
        r.reset(t0);
        for i in 1..=10 {
            r.record(at(i * 100), 100_000 * i);
        }
        assert!(r.speed(at(1_000)) > 0);
        // Nothing arrived for longer than STALL: no fading rate, nothing.
        assert!(r.speed(at(1_000) + STALL / 2) > 0);
        assert_eq!(r.speed(at(1_000) + STALL + Duration::from_millis(1)), 0);
    }

    #[test]
    fn a_job_waiting_to_retry_shows_no_speed_until_its_next_run() {
        let e = Engine::default();
        let j = e.make("t", Endpoint::new(LOCAL, "/a"), Endpoint::new(LOCAL, "/b"), 10_000_000, Action::Write);
        j.set(State::Running, None);
        j.begin_run(0);
        std::thread::sleep(Duration::from_millis(300));
        j.moved(500_000);
        assert!(j.speed() > 0);
        // The connection dropped: the run loop marks the retry (still Running).
        {
            let mut i = j.inner.guard();
            i.attempts = 1;
            i.error = Some("Connection lost. Trying again…".into());
            i.error_code = Some("NETWORK".into());
        }
        assert_eq!(j.speed(), 0, "a retry has no speed");
        // The next run starts: the retry note goes, the speed comes back with new bytes.
        j.begin_run(500_000);
        assert_eq!(j.error(), None);
        assert_eq!(j.error_code(), None);
        std::thread::sleep(Duration::from_millis(300));
        j.moved(400_000);
        assert!(j.speed() > 0);
    }

    #[test]
    fn a_resumed_jobs_speed_ignores_the_offset() {
        let e = Engine::default();
        let j = e.make("t", Endpoint::new(LOCAL, "/a"), Endpoint::new(LOCAL, "/b"), 2_000_000_000, Action::Write);
        j.set(State::Running, None);
        // 1.5 GB was already there; 1.9 MB arrive in the next second.
        j.begin_run(1_500_000_000);
        std::thread::sleep(Duration::from_millis(500));
        j.moved(950_000);
        let s = j.speed();
        assert_eq!(j.done(), 1_500_950_000);
        assert!(s > 0 && s < 3_000_000, "{s} B/s: the offset counted");
        j.set(State::Paused, None);
        assert_eq!(j.speed(), 0, "only a running job has a speed");
    }

    #[test]
    fn names() {
        assert_eq!(base_name("/srv/www/a.txt"), "a.txt");
        assert_eq!(base_name(r"C:\Users\x\a.txt"), "a.txt");
        assert_eq!(sibling("/srv/a.txt", "a (2).txt"), "/srv/a (2).txt");
        assert_eq!(sibling(r"C:\x\a.txt", "b"), r"C:\x\b");
        assert_eq!(numbered("a.tar.gz", 2), "a.tar (2).gz");
        assert_eq!(numbered(".env", 3), ".env (3)");
        assert_eq!(part_path("/srv/a"), "/srv/a.part");
    }

    fn local(p: &std::path::Path) -> Endpoint {
        Endpoint::new(LOCAL, p.to_string_lossy())
    }

    async fn settle(e: &Engine, id: &str) -> State {
        for _ in 0..400 {
            let s = e.get(id).unwrap().state();
            if s.finished() || s == State::Paused {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("job {id} didn't settle");
    }

    #[tokio::test]
    async fn copies_with_preflight_policies() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("one.txt"), "one!").unwrap();
        std::fs::write(a.join("two.txt"), "two!").unwrap();
        std::fs::write(b.join("two.txt"), "old").unwrap();
        let e = Engine::default();
        let items = vec![(local(&a.join("one.txt")), local(&b.join("one.txt"))), (local(&a.join("two.txt")), local(&b.join("two.txt")))];
        let plan = e.preflight(&items, Policy::Ask, &HashMap::new()).await.unwrap();
        assert_eq!(plan[0].decision, Decision::Write);
        assert_eq!(plan[1].decision, Decision::Ask);
        assert_eq!(plan[1].existing.as_ref().unwrap().size, 3);
        assert!(e.enqueue("t", plan).is_err(), "an unsettled conflict is refused");
        // Apply to all: rename; then one item overwritten.
        let plan = e.preflight(&items, Policy::Rename, &HashMap::new()).await.unwrap();
        assert_eq!(plan[1].dst.path, b.join("two (2).txt").to_string_lossy());
        let ids = e.enqueue("t", plan).unwrap();
        for id in &ids {
            assert_eq!(settle(&e, id).await, State::Done);
        }
        assert_eq!(std::fs::read_to_string(b.join("two (2).txt")).unwrap(), "two!");
        assert_eq!(std::fs::read_to_string(b.join("two.txt")).unwrap(), "old");
        let per: HashMap<_, _> = [(b.join("two.txt").to_string_lossy().to_string(), Policy::Overwrite)].into();
        let plan = e.preflight(&items[1..], Policy::Skip, &per).await.unwrap();
        let ids = e.enqueue("t", plan).unwrap();
        assert_eq!(settle(&e, &ids[0]).await, State::Done);
        assert_eq!(std::fs::read_to_string(b.join("two.txt")).unwrap(), "two!");
        let plan = e.preflight(&items[..1], Policy::Skip, &HashMap::new()).await.unwrap();
        let ids = e.enqueue("t", plan).unwrap();
        assert_eq!(e.get(&ids[0]).unwrap().state(), State::Skipped);
        // The mtime came along, and no partial file is left.
        let (sm, dm) = (std::fs::metadata(a.join("one.txt")).unwrap().modified().unwrap(), std::fs::metadata(b.join("one.txt")).unwrap().modified().unwrap());
        assert_eq!(sm.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(), dm.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs());
        assert!(!std::fs::read_dir(&b).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".part")));
        e.clear_finished();
        assert!(e.jobs().is_empty());
    }

    #[tokio::test]
    async fn resume_policy_appends() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("src.bin"), "0123456789").unwrap();
        std::fs::write(d.path().join("dst.bin"), "0123").unwrap();
        let e = Engine::default();
        let plan = e.preflight(&[(local(&d.path().join("src.bin")), local(&d.path().join("dst.bin")))], Policy::Resume, &HashMap::new()).await.unwrap();
        assert_eq!(plan[0].decision, Decision::Resume(4));
        let ids = e.enqueue("t", plan).unwrap();
        assert_eq!(settle(&e, &ids[0]).await, State::Done);
        assert_eq!(std::fs::read_to_string(d.path().join("dst.bin")).unwrap(), "0123456789");
    }

    /// A source that fails with a network error the first `fail` times it is read.
    struct Flaky {
        fail: Mutex<u32>,
        opens: Mutex<Vec<u64>>,
    }

    #[async_trait]
    impl Vfs for Flaky {
        fn caps(&self) -> super::super::Caps {
            LocalVfs.caps()
        }
        async fn list(&self, p: &str) -> Result<Vec<Entry>, VfsError> {
            LocalVfs.list(p).await
        }
        async fn stat(&self, p: &str) -> Result<Entry, VfsError> {
            LocalVfs.stat(p).await
        }
        async fn mkdir(&self, p: &str) -> Result<(), VfsError> {
            LocalVfs.mkdir(p).await
        }
        async fn rename(&self, a: &str, b: &str, o: bool) -> Result<(), VfsError> {
            LocalVfs.rename(a, b, o).await
        }
        async fn remove(&self, p: &str, o: super::super::RemoveOpts) -> Result<u64, VfsError> {
            LocalVfs.remove(p, o).await
        }
        async fn open_read(&self, p: &str, offset: u64) -> Result<super::super::Reader, VfsError> {
            self.opens.guard().push(offset);
            let fail = {
                let mut f = self.fail.guard();
                let fail = *f > 0;
                if fail {
                    *f -= 1;
                }
                fail
            };
            if fail {
                return Err(VfsError::Network("connection reset".into()));
            }
            LocalVfs.open_read(p, offset).await
        }
        async fn open_write(&self, p: &str, m: WriteMode) -> Result<super::super::Writer, VfsError> {
            LocalVfs.open_write(p, m).await
        }
    }

    struct Fixed(Arc<dyn Vfs>);
    #[async_trait]
    impl Connector for Fixed {
        async fn open(&self) -> Result<Arc<dyn Vfs>, VfsError> {
            Ok(self.0.clone())
        }
    }

    #[tokio::test]
    async fn network_errors_retry_with_backoff_then_fail_then_retry_by_hand() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("s"), "data").unwrap();
        let flaky = Arc::new(Flaky { fail: Mutex::new(2), opens: Mutex::default() });
        let e = Engine::default();
        e.set_backoff(Duration::from_millis(5));
        e.register("flaky", Arc::new(Fixed(flaky.clone())));
        let src = Endpoint::new("flaky", d.path().join("s").to_string_lossy());
        let id = e.add("t", src.clone(), local(&d.path().join("d1")), 4, Action::Write);
        assert_eq!(settle(&e, &id).await, State::Done);
        assert_eq!(e.get(&id).unwrap().attempts(), 2);
        assert_eq!(std::fs::read_to_string(d.path().join("d1")).unwrap(), "data");

        *flaky.fail.guard() = 10;
        let id = e.add("t", src, local(&d.path().join("d2")), 4, Action::Write);
        assert_eq!(settle(&e, &id).await, State::Failed);
        assert_eq!(e.get(&id).unwrap().attempts(), RETRIES);
        assert!(e.get(&id).unwrap().error().unwrap().contains("connection reset"));
        *flaky.fail.guard() = 0;
        assert!(e.retry(&id));
        assert_eq!(settle(&e, &id).await, State::Done);
        assert_eq!(std::fs::read_to_string(d.path().join("d2")).unwrap(), "data");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_s3_upload_is_written_in_place_without_a_part_file() {
        use crate::remote::vfs::s3::{tests as s3t, S3Vfs, PART};
        let (addr, st) = s3t::fake_s3().await;
        let v = Arc::new(S3Vfs::new(s3t::cfg(&addr, "k", "s")));
        v.mkdir("/b").await.unwrap();
        let d = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..PART + 4321).map(|i| (i % 253) as u8).collect();
        std::fs::write(d.path().join("big.bin"), &data).unwrap();
        let e = Engine::default();
        e.register("s3", Arc::new(Fixed(v.clone())));
        let id = e.add("t", local(&d.path().join("big.bin")), Endpoint::new("s3", "/b/big.bin"), data.len() as u64, Action::Write);
        assert_eq!(settle(&e, &id).await, State::Done);
        {
            let s = st.lock().unwrap();
            assert_eq!(s.objects.keys().map(|k| k.1.as_str()).collect::<Vec<_>>(), vec!["big.bin"], "no .part object");
            assert_eq!(s.objects[&("b".to_string(), "big.bin".to_string())], data);
            assert!(s.uploads.is_empty());
        }
        // And back down: a ranged GET into a local .part, renamed when complete.
        let id = e.add("t", Endpoint::new("s3", "/b/big.bin"), local(&d.path().join("back.bin")), data.len() as u64, Action::Write);
        assert_eq!(settle(&e, &id).await, State::Done);
        assert_eq!(std::fs::read(d.path().join("back.bin")).unwrap(), data);
    }

    #[tokio::test]
    async fn a_missing_source_fails_without_retries() {
        let d = tempfile::tempdir().unwrap();
        let e = Engine::default();
        let id = e.add("t", local(&d.path().join("nope")), local(&d.path().join("x")), 0, Action::Write);
        assert_eq!(settle(&e, &id).await, State::Failed);
        assert_eq!(e.get(&id).unwrap().attempts(), 0);
    }

    #[tokio::test]
    async fn persistence_round_trip_restores_paused_without_secrets() {
        let d = tempfile::tempdir().unwrap();
        let store = Engine::store_path(d.path());
        let e = Engine::new(Some(store.clone()));
        // A connector that holds a secret (as an FTP or S3 one would).
        struct Secret {
            #[allow(dead_code)]
            password: String,
        }
        #[async_trait]
        impl Connector for Secret {
            async fn open(&self) -> Result<Arc<dyn Vfs>, VfsError> {
                Err(VfsError::Network("offline".into()))
            }
        }
        e.register("conn-1", Arc::new(Secret { password: "hunter2-secret".into() }));
        e.set_backoff(Duration::from_millis(1));
        let id = e.add("files", Endpoint::new("conn-1", "/srv/big.iso"), local(&d.path().join("big.iso")), 10, Action::Write);
        let paused = e.add("files", Endpoint::new("conn-1", "/srv/b"), local(&d.path().join("b")), 1, Action::Overwrite);
        e.pause(&paused);
        assert_eq!(settle(&e, &id).await, State::Failed);
        let mut text = String::new();
        for _ in 0..200 {
            text = std::fs::read_to_string(&store).unwrap();
            if text.contains("\"failed\"") && text.contains("\"paused\"") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("conn-1") && text.contains("/srv/big.iso"));

        let again = Engine::new(Some(store.clone()));
        let jobs = again.jobs();
        assert_eq!(jobs.len(), 2);
        let j = again.get(&paused).unwrap();
        assert_eq!((j.state(), j.action, j.src.path.as_str(), j.size()), (State::Paused, Action::Overwrite, "/srv/b", 1));
        assert_eq!(again.get(&id).unwrap().state(), State::Failed);
        // Done ones aren't kept.
        let ok = again.add("files", local(&d.path().join("nope")), local(&d.path().join("x")), 0, Action::Write);
        assert_eq!(settle(&again, &ok).await, State::Failed);
        assert!(again.cancel(&ok));
        assert!(!std::fs::read_to_string(&store).unwrap().contains(&ok));
    }

    #[tokio::test]
    async fn pause_resume_and_cancel_of_queued_jobs() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("s"), "x".repeat(1000)).unwrap();
        let e = Engine::default();
        e.set_concurrency(1);
        assert_eq!(e.concurrency(), 1);
        while e.s.global.available_permits() != 1 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // Hold the only slot so the jobs stay queued.
        let hold = e.s.global.clone().acquire_owned().await.unwrap();
        let a = e.add("t", local(&d.path().join("s")), local(&d.path().join("a")), 1000, Action::Write);
        let b = e.add("t", local(&d.path().join("s")), local(&d.path().join("b")), 1000, Action::Write);
        assert!(e.pause(&a));
        assert_eq!(e.get(&a).unwrap().state(), State::Paused);
        assert!(e.cancel(&b));
        assert_eq!(e.get(&b).unwrap().state(), State::Canceled);
        assert!(!e.resume(&b), "a canceled job is retried, not resumed");
        drop(hold);
        assert!(e.resume(&a));
        assert_eq!(settle(&e, &a).await, State::Done);
        assert!(!d.path().join("b").exists());
        e.set_concurrency(20);
        assert_eq!(e.concurrency(), MAX_CONCURRENCY);
    }
}
