//! Search by name below a folder, for every backend of the Files page and for a Servers tab.
//!
//! The base is a walk, breadth first, over `Vfs::children`, so what is near the start folder
//! comes first. A backend that can name everything below a folder in one go offers `Vfs::below`
//! (SFTP: GNU `find` on the server); where it can't, the walk goes on. Links are named but never
//! entered, and a folder the server gives an id for (FTP's `unique`) is entered once.
//!
//! A search is bounded: results, folders, depth, time, and listings at once per connection
//! (`Vfs::listings_at_once`, shared by all searches on it). It ends when it is canceled, when its
//! connection is closed in Files, or when nobody asked for its results for `LEASE` (the window is
//! gone). A listing already sent to the server when it ends is read to its end, so no folder
//! handle stays open there; no new one starts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

use super::{Below, Child, Kind, Vfs, VfsError};
use crate::base::sync::Lock;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub results: usize,
    pub folders: usize,
    pub depth: usize,
    pub time: Duration,
}

pub const LIMITS: Limits = Limits { results: 1000, folders: 200_000, depth: 100, time: Duration::from_secs(120) };
/// A search nobody asks about for this long ends and is forgotten.
const LEASE: Duration = Duration::from_secs(15);
/// How long one `results` call waits for something new.
const WAIT: Duration = Duration::from_secs(2);
/// Results that come close together travel together.
const GATHER: Duration = Duration::from_millis(150);
/// Results per `results` call.
const PAGE: usize = 200;
const MAX_QUERY: usize = 255;
/// This many listings in a row failing on the connection means it is gone.
const LOST_AFTER: usize = 3;

/// Whether a name matches: the words typed are somewhere in it, in any case.
pub struct Matcher(String);

impl Matcher {
    pub fn new(query: &str) -> Result<Self, String> {
        let q = query.trim();
        if q.is_empty() {
            return Err("Type a name to search for.".into());
        }
        if q.chars().count() > MAX_QUERY {
            return Err("That name is too long to search for.".into());
        }
        Ok(Self(q.to_lowercase()))
    }

    pub fn matches(&self, name: &str) -> bool {
        name.to_lowercase().contains(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub name: String,
    pub path: String,
    /// The path below the start folder.
    pub rel: String,
    pub kind: Kind,
    /// A folder, or a link to one.
    pub dir: bool,
}

impl Hit {
    fn view(&self) -> Value {
        json!({ "name": self.name, "path": self.path, "rel": self.rel, "kind": self.kind, "targetDir": self.dir })
    }
}

/// Why a search ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// Everything was looked at (but for the folders counted as unreadable).
    Complete,
    Results,
    /// Too much to look through: folders, levels, or names in one folder.
    Folders,
    Time,
    Canceled,
    Failed(String),
}

impl End {
    fn code(&self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Results => "results",
            Self::Folders => "folders",
            Self::Time => "time",
            Self::Canceled => "canceled",
            Self::Failed(_) => "failed",
        }
    }
}

#[derive(Debug, Default)]
struct Found {
    hits: Vec<Hit>,
    folders: usize,
    unreadable: usize,
    end: Option<End>,
}

/// One search: what it found so far, and the switch that ends it.
pub struct Search {
    conn: String,
    limits: Limits,
    found: Mutex<Found>,
    changed: Notify,
    over: AtomicBool,
    cancel: Notify,
    asked: Mutex<Instant>,
}

impl Search {
    fn new(conn: &str, limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            conn: conn.to_string(),
            limits,
            found: Mutex::default(),
            changed: Notify::new(),
            over: AtomicBool::new(false),
            cancel: Notify::new(),
            asked: Mutex::new(Instant::now()),
        })
    }

    fn over(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.over.store(true, Ordering::SeqCst);
        // Kept for the search when it isn't waiting yet.
        self.cancel.notify_one();
    }

    fn finish(&self, end: End) {
        self.over.store(true, Ordering::SeqCst);
        self.found.guard().end = Some(end);
        self.changed.notify_waiters();
    }

    /// Adds results; false once there are as many as allowed.
    fn add(&self, hits: Vec<Hit>) -> bool {
        if hits.is_empty() {
            return true;
        }
        let mut f = self.found.guard();
        let room = self.limits.results.saturating_sub(f.hits.len());
        let fits = hits.len() <= room;
        f.hits.extend(hits.into_iter().take(room));
        drop(f);
        self.changed.notify_waiters();
        fits
    }

    /// Counts one more folder; false when that is one too many.
    fn enter(&self) -> bool {
        let mut f = self.found.guard();
        if f.folders >= self.limits.folders {
            return false;
        }
        f.folders += 1;
        true
    }

    fn unreadable(&self, n: usize) {
        self.found.guard().unreadable += n;
    }

    /// Results from the `after`th on; waits a little when there is nothing new.
    async fn results(&self, after: usize) -> Value {
        *self.asked.guard() = Instant::now();
        let news = self.changed.notified();
        tokio::pin!(news);
        news.as_mut().enable();
        let nothing = {
            let f = self.found.guard();
            f.end.is_none() && f.hits.len() <= after
        };
        if nothing {
            let _ = tokio::time::timeout(WAIT, news).await;
        }
        if !self.over() {
            tokio::time::sleep(GATHER).await;
        }
        let f = self.found.guard();
        let page: Vec<Value> = f.hits.iter().skip(after).take(PAGE).map(Hit::view).collect();
        let all = after + page.len() >= f.hits.len();
        let end = f.end.as_ref().filter(|_| all);
        json!({
            "hits": page, "folders": f.folders, "unreadable": f.unreadable,
            "end": end.map(End::code), "error": end.and_then(|e| if let End::Failed(m) = e { Some(m) } else { None }),
        })
    }
}

/// The listings under way. Dropped, they run to their end instead of being cut off.
struct Listings(JoinSet<(Folder, Result<Listed, VfsError>)>);

impl Drop for Listings {
    fn drop(&mut self) {
        self.0.detach_all();
    }
}

struct Folder {
    path: String,
    depth: usize,
}

#[derive(Default)]
struct Listed {
    hits: Vec<Hit>,
    folders: Vec<Child>,
    unknown: usize,
    cut: bool,
}

/// A name that stays inside its folder: a server may answer anything.
fn plain(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

struct Walk {
    vfs: Arc<dyn Vfs>,
    start: String,
    query: Matcher,
    gate: Arc<Semaphore>,
    search: Arc<Search>,
}

impl Walk {
    fn hit(&self, name: String, path: String, kind: Kind, dir: bool) -> Hit {
        let rel = path.strip_prefix(self.start.as_str()).unwrap_or(&path);
        // This machine's separator can be `\`, which elsewhere is part of a name.
        let rel = rel.trim_start_matches(|c| c == '/' || (self.search.conn == super::transfer::LOCAL && c == std::path::MAIN_SEPARATOR)).to_string();
        Hit { name, path, rel, kind, dir }
    }

    /// One folder: its matches and the folders in it.
    async fn list(&self, folder: &str) -> Result<Listed, VfsError> {
        let _one = self.gate.acquire().await;
        let mut out = Listed::default();
        if self.search.over() {
            return Ok(out);
        }
        let all = self.vfs.children(folder).await?;
        (out.unknown, out.cut) = (all.unknown, all.cut);
        for c in all.names {
            if !plain(&c.name) {
                continue;
            }
            if self.query.matches(&c.name) && out.hits.len() <= self.search.limits.results {
                let path = self.vfs.join(folder, &c.name);
                let dir = match c.kind {
                    Kind::Dir => true,
                    Kind::File => false,
                    // Only a link that is a result is worth asking where it leads.
                    Kind::Link => !self.search.over() && self.vfs.stat(&path).await.is_ok_and(|e| e.is_dir()),
                };
                out.hits.push(self.hit(c.name.clone(), path, c.kind, dir));
            }
            if c.kind == Kind::Dir {
                out.folders.push(c);
            }
        }
        Ok(out)
    }

    fn spawn(self: &Arc<Self>, listings: &mut Listings, f: Folder) {
        let me = self.clone();
        listings.0.spawn(async move {
            let r = me.list(&f.path).await;
            (f, r)
        });
    }

    async fn run(self: Arc<Self>) -> End {
        let s = &self.search;
        s.enter();
        let mut listings = Listings(JoinSet::new());
        self.spawn(&mut listings, Folder { path: self.start.clone(), depth: 0 });
        let first = match listings.0.join_next().await {
            Some(Ok((_, Ok(l)))) => l,
            Some(Ok((_, Err(e)))) => return End::Failed(e.message().to_string()),
            _ => return End::Failed("The folder could not be read.".into()),
        };
        s.unreadable(first.unknown);
        if !s.add(first.hits) {
            return End::Results;
        }
        let end = |cut: bool| if cut { End::Folders } else { End::Complete };
        if first.folders.is_empty() {
            return end(first.cut);
        }
        {
            let _one = self.gate.acquire().await;
            if let Some(below) = self.vfs.below(&self.start).await {
                return match self.read(below, first.folders.len()).await {
                    End::Complete => end(first.cut),
                    other => other,
                };
            }
        }
        match self.walk(first.folders).await {
            End::Complete => end(first.cut),
            other => other,
        }
    }

    /// The names a backend's `below` sends (it starts two levels down: the first is listed).
    async fn read(&self, mut below: tokio::sync::mpsc::Receiver<Below>, first: usize) -> End {
        let s = &self.search;
        for _ in 0..first {
            if !s.enter() {
                return End::Folders;
            }
        }
        let mut deep = false;
        while let Some(b) = below.recv().await {
            match b {
                Below::Names(names) => {
                    let mut hits = Vec::new();
                    let mut full = false;
                    for (rel, kind, dir) in names {
                        if rel.matches('/').count() > s.limits.depth {
                            deep = true;
                            continue;
                        }
                        let name = rel.rsplit('/').next().unwrap_or_default();
                        if self.query.matches(name) {
                            hits.push(self.hit(name.to_string(), self.vfs.join(&self.start, &rel), kind, dir));
                        }
                        if kind == Kind::Dir && !s.enter() {
                            full = true;
                            break;
                        }
                    }
                    if !s.add(hits) {
                        return End::Results;
                    }
                    if full {
                        return End::Folders;
                    }
                }
                Below::Unreadable(n) => s.unreadable(n),
                Below::End => return if deep { End::Folders } else { End::Complete },
            }
        }
        End::Failed("The server stopped the search before it was done.".into())
    }

    async fn walk(self: &Arc<Self>, folders: Vec<Child>) -> End {
        let s = &self.search;
        let mut entered = HashSet::new();
        let mut queue = VecDeque::new();
        let mut deep = false;
        let mut cut = false;
        let mut lost = 0;
        let mut push = |queue: &mut VecDeque<Folder>, parent: &str, depth: usize, folders: Vec<Child>| {
            for c in folders {
                if c.id.is_some_and(|id| !entered.insert(id)) {
                    continue;
                }
                if depth > s.limits.depth || queue.len() >= s.limits.folders {
                    deep = true;
                    continue;
                }
                queue.push_back(Folder { path: self.vfs.join(parent, &c.name), depth });
            }
        };
        push(&mut queue, &self.start, 1, folders);
        let mut listings = Listings(JoinSet::new());
        loop {
            while listings.0.len() < self.vfs.listings_at_once() {
                let Some(f) = queue.pop_front() else { break };
                if !s.enter() {
                    return End::Folders;
                }
                self.spawn(&mut listings, f);
            }
            let Some(done) = listings.0.join_next().await else { break };
            match done {
                Ok((f, Ok(l))) => {
                    lost = 0;
                    cut |= l.cut;
                    s.unreadable(l.unknown);
                    if !s.add(l.hits) {
                        return End::Results;
                    }
                    push(&mut queue, &f.path, f.depth + 1, l.folders);
                }
                Ok((_, Err(e))) => {
                    s.unreadable(1);
                    lost = if e.retryable() { lost + 1 } else { 0 };
                    if lost >= LOST_AFTER {
                        return End::Failed(e.message().to_string());
                    }
                }
                Err(_) => s.unreadable(1),
            }
        }
        if cut || deep {
            End::Folders
        } else {
            End::Complete
        }
    }
}

/// Runs a search to its end (`search` has the results as they come).
async fn run(vfs: Arc<dyn Vfs>, start: String, query: Matcher, gate: Arc<Semaphore>, search: Arc<Search>) {
    let walk = Arc::new(Walk { vfs, start, query, gate, search: search.clone() });
    let end = tokio::select! {
        biased;
        () = search.cancel.notified() => End::Canceled,
        () = tokio::time::sleep(search.limits.time) => End::Time,
        end = walk.run() => end,
    };
    search.finish(end);
}

/// The searches of one data folder.
#[derive(Default)]
pub struct Searches {
    all: Arc<Mutex<HashMap<String, Arc<Search>>>>,
    /// Listings at once, per connection.
    gates: Mutex<HashMap<String, Weak<Semaphore>>>,
}

impl Searches {
    fn gate(&self, conn: &str, at_once: usize) -> Arc<Semaphore> {
        let mut gates = self.gates.guard();
        gates.retain(|_, g| g.strong_count() > 0);
        if let Some(g) = gates.get(conn).and_then(Weak::upgrade) {
            return g;
        }
        let g = Arc::new(Semaphore::new(at_once));
        gates.insert(conn.to_string(), Arc::downgrade(&g));
        g
    }

    /// Starts a search below `start` on the connection `conn`; its id.
    pub fn start(&self, conn: &str, vfs: Arc<dyn Vfs>, start: &str, query: &str) -> Result<String, String> {
        self.start_with(conn, vfs, start, query, LIMITS, LEASE)
    }

    fn start_with(&self, conn: &str, vfs: Arc<dyn Vfs>, start: &str, query: &str, limits: Limits, lease: Duration) -> Result<String, String> {
        let query = Matcher::new(query)?;
        let gate = self.gate(conn, vfs.listings_at_once());
        let search = Search::new(conn, limits);
        let id = crate::base::broker_protocol::random_hex(8);
        self.all.guard().insert(id.clone(), search.clone());
        tokio::spawn(run(vfs, start.to_string(), query, gate, search.clone()));
        let (all, key) = (self.all.clone(), id.clone());
        tokio::spawn(async move {
            loop {
                let idle = search.asked.guard().elapsed();
                if idle >= lease {
                    break;
                }
                tokio::time::sleep(lease - idle).await;
            }
            search.cancel();
            all.guard().remove(&key);
        });
        Ok(id)
    }

    /// `{hits, folders, unreadable, end, error}`; None when there is no such search (any more).
    pub async fn results(&self, id: &str, after: usize) -> Option<Value> {
        let s = self.all.guard().get(id).cloned()?;
        Some(s.results(after).await)
    }

    pub fn cancel(&self, id: &str) -> bool {
        let s = self.all.guard().remove(id);
        s.iter().for_each(|s| s.cancel());
        s.is_some()
    }

    /// Ends the searches of a connection that is closed.
    pub fn cancel_conn(&self, conn: &str) {
        self.all.guard().values().filter(|s| s.conn == conn).for_each(|s| s.cancel());
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
