//! "Debug automatically when PhpStorm has breakpoints" (Electron's xdebug-breakpoints.ts, #192,
//! `general.xdebug_breakpoints`). With on-demand Xdebug on, a site whose project has enabled PHP
//! line breakpoints in `.idea/workspace.xml` gets every request debugged, no browser extension
//! or trigger needed.
//!
//! How it stays cheap, as in Electron:
//! - One flag file per site, `<data>/generated/xdebug-breakpoints/<site>.flag`, present while
//!   the project has breakpoints. The vhost (nginx `if (-f …)`, Caddy's `file` matcher) checks it
//!   per request and then sends the request to the Xdebug twin with an `XDEBUG_SESSION` cookie
//!   added, what the browser extension does. A flip needs no re-render and no reload.
//! - PhpStorm rewrites workspace.xml constantly: the `.idea` folder is watched (no polling), the
//!   writes settle for 2.5 s, mtime + size are compared before parsing, and the flag is touched
//!   only when the answer flips. A 30 s check is the safety net for missed events.
//! - Nothing runs while the setting is off: no watchers, no timers.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::Value;

use crate::settings::config::{Config, Site};
use crate::base::paths::DataDir;

/// The cookie value added to a request debugged because of breakpoints (Electron's
/// XDEBUG_BREAKPOINTS_IDEKEY).
pub const IDEKEY: &str = "PHPSTORM";
/// Writes settle this long before workspace.xml is read again.
pub const DEBOUNCE: Duration = Duration::from_millis(2500);
/// While a site is watched, its workspace.xml is looked at this often anyway (a watch can miss
/// events: a network drive, a folder swapped under it). A stat; a parse only on change.
pub const RECHECK: Duration = Duration::from_secs(30);
/// workspace.xml can be large; never read more than this.
const MAX_WORKSPACE_BYTES: u64 = 16 * 1024 * 1024;

pub fn setting_on(cfg: &Config) -> bool {
    cfg.general.get("xdebug_breakpoints") == Some(&Value::Bool(true))
}

pub fn flags_dir(data: &DataDir) -> PathBuf {
    data.root().join("generated").join("xdebug-breakpoints")
}

/// File-name-safe form of a site name (site names are slugs; this is belt and braces).
fn flag_file_name(site: &str) -> String {
    let safe: String = site.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    format!("{safe}.flag")
}

pub fn flag_path(data: &DataDir, site: &str) -> PathBuf {
    flags_dir(data).join(flag_file_name(site))
}

/// The path Caddy's `file` matcher tries, relative to [`flags_dir`].
pub fn flag_rel_path(site: &str) -> String {
    format!("/{}", flag_file_name(site))
}

pub fn workspace_xml(project_root: &Path) -> PathBuf {
    project_root.join(".idea").join("workspace.xml")
}

fn attr(attrs: &str, name: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r#"(?:^|\s){}\s*=\s*(?:"([^"]*)"|'([^']*)')"#, regex::escape(name))).ok()?;
    let c = re.captures(attrs)?;
    c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string())
}

/// The ENABLED PHP line breakpoints in a PhpStorm workspace.xml (countPhpLineBreakpoints).
/// PhpStorm keeps them under the XDebuggerManager component:
/// `<line-breakpoint enabled="true" type="php"><url>file://$PROJECT_DIR$/a.php</url>…`.
/// IntelliJ writes `enabled="true"` and leaves the attribute out for a disabled one, so only
/// that counts. JavaScript breakpoints in the same project must not route the site to Xdebug:
/// only `type="php"` counts (or, with no type, a `.php` url). A malformed file counts what it
/// can read; nothing readable is 0.
pub fn count_php_line_breakpoints(xml: &str) -> usize {
    let Ok(comments) = regex::Regex::new(r"(?s)<!--.*?-->") else { return 0 };
    let text = comments.replace_all(xml, "");
    let Ok(start) = regex::Regex::new(r#"<component\s+[^>]*name\s*=\s*["']XDebuggerManager["'][^>]*>"#) else { return 0 };
    let Some(m) = start.find(&text) else { return 0 };
    let from = m.end();
    let body = match text[from..].find("</component>") {
        Some(end) => &text[from..from + end],
        None => &text[from..],
    };
    let Ok(bp) = regex::Regex::new(r"<line-breakpoint\b([^>]*?)(/?)>") else { return 0 };
    let Ok(url_re) = regex::Regex::new(r"<url>([^<]*)</url>") else { return 0 };
    let mut count = 0;
    for c in bp.captures_iter(body) {
        let attrs = c.get(1).map(|m| m.as_str()).unwrap_or("");
        if attr(attrs, "enabled").as_deref() != Some("true") {
            continue;
        }
        match attr(attrs, "type") {
            Some(t) if t != "php" => continue,
            Some(_) => {}
            None => {
                if c.get(2).is_some_and(|m| m.as_str() == "/") {
                    continue;
                }
                let after = c.get(0).map(|m| m.end()).unwrap_or(body.len());
                let inner = match body[after..].find("</line-breakpoint>") {
                    Some(end) => &body[after..after + end],
                    None => &body[after..],
                };
                let url = url_re.captures(inner).and_then(|u| u.get(1)).map(|u| u.as_str().trim().to_lowercase()).unwrap_or_default();
                if !url.ends_with(".php") {
                    continue;
                }
            }
        }
        count += 1;
    }
    count
}

type StatKey = (u64, Option<SystemTime>);

fn stat_key(file: &Path) -> Option<StatKey> {
    let m = std::fs::metadata(file).ok().filter(|m| m.is_file())?;
    Some((m.len(), m.modified().ok()))
}

/// mtime + size → answer, so an unchanged workspace.xml is never parsed twice.
fn parse_cache() -> &'static Mutex<HashMap<PathBuf, (StatKey, bool)>> {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<PathBuf, (StatKey, bool)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Whether the project at `root` has enabled PHP line breakpoints (projectHasPhpBreakpointsSync).
pub fn project_has_breakpoints(root: &Path) -> bool {
    let file = workspace_xml(root);
    let Some(key) = stat_key(&file) else {
        parse_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(&file);
        return false;
    };
    if let Some((k, has)) = parse_cache().lock().unwrap_or_else(|e| e.into_inner()).get(&file) {
        if *k == key {
            return *has;
        }
    }
    // Read lossily, as Electron's readFile('utf8'): a stray invalid byte must not hide the rest.
    let has = key.0 <= MAX_WORKSPACE_BYTES && std::fs::read(&file).map(|b| count_php_line_breakpoints(&String::from_utf8_lossy(&b)) > 0).unwrap_or(false);
    parse_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(file, (key, has));
    has
}

/// Why breakpoint debugging does not apply to a site right now (XdebugBreakpointsBlocker);
/// None = it does. Ordered: the first reason is the one the user can act on first.
pub fn blocker(site: &Site, cfg: &Config, xdebug_available: bool) -> Option<&'static str> {
    if !crate::sites::debug::php_site(site) {
        return Some("not-php");
    }
    if !setting_on(cfg) {
        return Some("setting-off");
    }
    if cfg.general.get("xdebug").and_then(Value::as_bool) != Some(true) {
        return Some("xdebug-off");
    }
    if !xdebug_available {
        return Some("xdebug-missing");
    }
    if !matches!(cfg.web_server.as_str(), "nginx" | "caddy") {
        return Some("web-server");
    }
    if site.disabled {
        return Some("disabled");
    }
    if site.custom_config {
        return Some("custom-config");
    }
    if crate::sites::octane::enabled(site) {
        return Some("octane");
    }
    if crate::services::render::php_port_for(cfg, site) != cfg.ports.php_fpm {
        return Some("php-version");
    }
    None
}

/// Writes or removes a site's flag (writeBreakpointFlag).
pub fn set_flag(data: &DataDir, site: &str, on: bool) {
    let file = flag_path(data, site);
    if on {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&file, "PhpStorm breakpoints found: requests to this site go to the Xdebug PHP.\n") {
            tracing::warn!("{}: {e}", file.display());
        }
    } else {
        let _ = std::fs::remove_file(&file);
    }
}

/// Flag files left for sites no longer tracked (a removed site, the setting off).
pub fn prune_flags(data: &DataDir, keep: &[String]) {
    let Ok(rd) = std::fs::read_dir(flags_dir(data)) else { return };
    let keep: Vec<String> = keep.iter().map(|s| flag_file_name(s)).collect();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".flag") && !keep.contains(&name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

struct Tracked {
    root: PathBuf,
    /// The folder watched for it: `<root>/.idea`, or the root until `.idea` appears.
    watched: Option<PathBuf>,
    has: bool,
}

/// Folder → the sites watching it, and whether it is their `.idea`. Read by the task to turn a
/// raw event path into sites; never touched by the watcher's handler.
type Dirs = Arc<Mutex<HashMap<PathBuf, Vec<(String, bool)>>>>;

/// The one watcher. Its own lock is only ever taken to call watch/unwatch on it, with no other
/// lock held, and its handler takes no lock at all (it only forwards paths), so a notify call
/// that waits for notify's thread can never wait for a lock that thread needs.
type SharedWatcher = Arc<Mutex<WatcherSlot>>;

/// The watcher and the folders notify really watches. Ops are decided against the folder map
/// as it is when they run, under this mutex, so two appliers racing (one watching a folder,
/// one dropping it) always leave notify matching the map.
#[derive(Default)]
struct WatcherSlot {
    watcher: Option<notify::RecommendedWatcher>,
    active: std::collections::HashSet<PathBuf>,
}

/// A change to the watched folders, applied after every tracker lock is released.
enum Op {
    Watch(PathBuf),
    Unwatch(PathBuf),
}

/// Alive only while at least one site is tracked: ONE watcher (one inotify instance on Linux,
/// with a watch per folder) and the channel to the one task. Dropping it drops every sender
/// (the watcher's handler holds the only other one), so the task ends.
struct Runtime {
    /// Keeps the task alive even without a watcher (the 30 s check still runs).
    _tx: tokio::sync::mpsc::UnboundedSender<Vec<PathBuf>>,
    watcher: SharedWatcher,
    dirs: Dirs,
}

#[derive(Default)]
struct State {
    sites: BTreeMap<String, Tracked>,
    runtime: Option<Runtime>,
}

/// One watcher and one task for all tracked sites (XdebugBreakpointTracker). `sync` reconciles
/// the tracked set; an empty set (the setting off) stops the watcher and the task.
#[derive(Default, Clone)]
pub struct Tracker {
    state: Arc<Mutex<State>>,
    /// Tasks running now (tests: toggling must never leave more than one).
    live: Arc<std::sync::atomic::AtomicUsize>,
}

/// Counts a running task; the count drops when the task ends, however it ends.
struct LiveGuard(Arc<std::sync::atomic::AtomicUsize>);
impl Drop for LiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Runs the watch changes with no tracker lock held (see SharedWatcher). Each folder's op is
/// decided against the CURRENT map (watch only while some site still wants it, unwatch only
/// once none does) and what notify already watches, so the order appliers run in can't matter.
fn apply_ops(rt: Option<(SharedWatcher, Dirs)>, ops: Vec<Op>) {
    let Some((watcher, dirs)) = rt else { return };
    if ops.is_empty() {
        return;
    }
    let mut slot = watcher.lock().unwrap_or_else(|e| e.into_inner());
    let WatcherSlot { watcher, active } = &mut *slot;
    for op in ops {
        let dir = match op {
            Op::Watch(d) | Op::Unwatch(d) => d,
        };
        // Taken and released before any notify call (the handler never takes it anyway).
        let wanted = dirs.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&dir);
        match (wanted, active.contains(&dir)) {
            (true, false) => {
                let ok = match watcher.as_mut() {
                    Some(w) => match notify::Watcher::watch(w, &dir, notify::RecursiveMode::NonRecursive) {
                        Ok(()) => true,
                        Err(e) => {
                            tracing::warn!("xdebug breakpoints: watching {}: {e} (the 30 s check still runs)", dir.display());
                            false
                        }
                    },
                    None => false,
                };
                if ok {
                    active.insert(dir);
                }
            }
            (false, true) => {
                if let Some(w) = watcher.as_mut() {
                    let _ = notify::Watcher::unwatch(w, &dir);
                }
                active.remove(&dir);
            }
            _ => {}
        }
    }
}

impl Runtime {
    fn handles(&self) -> (SharedWatcher, Dirs) {
        (self.watcher.clone(), self.dirs.clone())
    }
}

impl Tracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Last answer for a tracked site; None when the site is not tracked.
    pub fn has_breakpoints(&self, site: &str) -> Option<bool> {
        self.lock().sites.get(site).map(|t| t.has)
    }

    pub fn tracked(&self) -> Vec<String> {
        self.lock().sites.keys().cloned().collect()
    }

    /// Watcher tasks running now.
    pub fn live_tasks(&self) -> usize {
        self.live.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Track exactly these sites (name → project root); each new one is checked before this
    /// returns, and its flag follows that answer. Flags of anything else are removed.
    pub fn sync(&self, data: &DataDir, wanted: &BTreeMap<String, PathBuf>) {
        let mut ops = vec![];
        let mut st = self.lock();
        let gone: Vec<String> = st.sites.iter().filter(|(n, t)| wanted.get(*n) != Some(&t.root)).map(|(n, _)| n.clone()).collect();
        for name in gone {
            ops.extend(unwatch(&mut st, &name));
            if let Some(t) = st.sites.remove(&name) {
                if t.has {
                    set_flag(data, &name, false);
                }
            }
        }
        let mut fresh = vec![];
        for (name, root) in wanted {
            if st.sites.contains_key(name) {
                continue;
            }
            // A flag from an earlier session must not outlive the first check's answer.
            set_flag(data, name, false);
            st.sites.insert(name.clone(), Tracked { root: root.clone(), watched: None, has: false });
            fresh.push(name.clone());
        }
        // The runtime to drop, outside the lock: dropping the watcher can wait for notify's thread
        // (not on Windows, where that thread ends the task a little later).
        let mut dropped = None;
        if st.sites.is_empty() {
            // The setting off (or nothing it applies to): no watcher, no task.
            dropped = st.runtime.take();
            ops.clear();
        } else if st.runtime.is_none() && tokio::runtime::Handle::try_current().is_ok() {
            st.runtime = Some(self.start(data.clone()));
            let names: Vec<String> = st.sites.keys().cloned().collect();
            for name in names {
                ops.extend(watch(&mut st, &name));
            }
        }
        for name in &fresh {
            ops.extend(watch(&mut st, name));
        }
        let handles = st.runtime.as_ref().map(Runtime::handles);
        drop(st);
        drop(dropped);
        apply_ops(handles, ops);
        for name in fresh {
            self.check(data, &name);
        }
        prune_flags(data, &wanted.keys().cloned().collect::<Vec<_>>());
    }

    /// Reads the site's workspace.xml (when changed) and flips its flag when the answer flips.
    /// Blocking file work: the task runs it on the blocking pool.
    fn check(&self, data: &DataDir, name: &str) {
        let (root, watched) = {
            let st = self.lock();
            let Some(t) = st.sites.get(name) else { return };
            (t.root.clone(), t.watched.clone())
        };
        // The read (and parse, when the file changed) happens here, outside the lock...
        let _ = project_has_breakpoints(&root);
        let mut st = self.lock();
        let Some(t) = st.sites.get_mut(name) else { return };
        if t.root != root {
            return;
        }
        // ...and the answer is taken again under it (a stat; the parse is cached by size and
        // time) and the flag written to match it, under it too: two checks that overlap can't
        // leave the flag on an older answer.
        let has = project_has_breakpoints(&root);
        t.has = has;
        let flagged = flag_path(data, name).is_file();
        if has != flagged {
            set_flag(data, name, has);
            tracing::info!("xdebug breakpoints: {name} {}", if has { "has PhpStorm breakpoints, requests are debugged" } else { "has no PhpStorm breakpoints, requests run normally" });
        }
        // `.idea` appeared (or went away): watch the right folder.
        let mut ops = vec![];
        if st.runtime.is_some() && watched.as_deref() != Some(watch_dir(&root).0.as_path()) {
            ops = watch(&mut st, name);
        }
        let handles = st.runtime.as_ref().map(Runtime::handles);
        drop(st);
        apply_ops(handles, ops);
    }

    /// The watcher and the task. The handler only forwards the event's paths (no lock); the
    /// task resolves them to sites, debounces (a deadline per site) and ends when the Runtime
    /// (every sender) is dropped.
    fn start(&self, data: DataDir) -> Runtime {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<PathBuf>>();
        let dirs: Dirs = Arc::default();
        let handler_tx = tx.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                let _ = handler_tx.send(ev.paths);
            }
        });
        let watcher = match watcher {
            Ok(w) => Some(w),
            Err(e) => {
                // The 30 s check still runs.
                tracing::warn!("xdebug breakpoints: no file watcher ({e}); checking every 30 s");
                None
            }
        };
        self.live.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let guard = LiveGuard(self.live.clone());
        let weak = Arc::downgrade(&self.state);
        let (live, task_dirs) = (self.live.clone(), dirs.clone());
        tokio::spawn(async move {
            let _guard = guard;
            let mut tick = tokio::time::interval(RECHECK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            let mut pending: HashMap<String, tokio::time::Instant> = HashMap::new();
            // Checks run on the blocking pool, one batch at a time.
            let run = |names: Vec<String>| {
                let (weak, live, data) = (weak.clone(), live.clone(), data.clone());
                async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        let Some(state) = weak.upgrade() else { return };
                        let tracker = Tracker { state, live };
                        for name in names {
                            tracker.check(&data, &name);
                        }
                    })
                    .await;
                }
            };
            loop {
                let next = pending.values().min().copied();
                tokio::select! {
                    msg = rx.recv() => {
                        let Some(paths) = msg else { break };
                        let at = tokio::time::Instant::now() + DEBOUNCE;
                        for site in sites_for(&task_dirs, &paths) {
                            pending.insert(site, at);
                        }
                    }
                    _ = tick.tick() => {
                        let Some(state) = weak.upgrade() else { break };
                        let names = Tracker { state, live: live.clone() }.tracked();
                        run(names).await;
                    }
                    _ = async { tokio::time::sleep_until(next.unwrap_or_else(tokio::time::Instant::now)).await }, if next.is_some() => {
                        let now = tokio::time::Instant::now();
                        let due: Vec<String> = pending.iter().filter(|(_, t)| **t <= now).map(|(n, _)| n.clone()).collect();
                        for name in &due {
                            pending.remove(name);
                        }
                        run(due).await;
                    }
                }
            }
        });
        Runtime { _tx: tx, watcher: Arc::new(Mutex::new(WatcherSlot { watcher, active: Default::default() })), dirs }
    }
}

/// The sites an event's paths concern: a `workspace.xml` (or the `.idea` folder itself) in a
/// watched `.idea`, or a `.idea` appearing in a watched project root.
fn sites_for(dirs: &Dirs, paths: &[PathBuf]) -> Vec<String> {
    let dirs = dirs.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = vec![];
    for p in paths {
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        for dir in [p.parent(), Some(p.as_path())].into_iter().flatten() {
            for (site, idea) in dirs.get(dir).map(Vec::as_slice).unwrap_or_default() {
                let relevant = if *idea { name.starts_with("workspace.xml") || dir == p.as_path() } else { name == ".idea" };
                if relevant && !out.contains(site) {
                    out.push(site.clone());
                }
            }
        }
    }
    out
}

/// The folder a site's events come from, and whether it is its `.idea`: the root until `.idea`
/// exists. On macOS it is the real path: FSEvents reports those (/private/var/… for /var/…, the
/// target of a linked projects folder), and `sites_for` looks the reported folder up.
fn watch_dir(root: &Path) -> (PathBuf, bool) {
    let idea = root.join(".idea");
    let (dir, is_idea) = if idea.is_dir() { (idea, true) } else { (root.to_path_buf(), false) };
    let dir = if cfg!(target_os = "macos") { std::fs::canonicalize(&dir).unwrap_or(dir) } else { dir };
    (dir, is_idea)
}

/// Stops watching a site's folder (other sites on the same folder keep it). Returns the watch
/// change to apply once the locks are released.
fn unwatch(st: &mut State, name: &str) -> Vec<Op> {
    let Some(dir) = st.sites.get_mut(name).and_then(|t| t.watched.take()) else { return vec![] };
    let Some(rt) = st.runtime.as_ref() else { return vec![] };
    let mut dirs = rt.dirs.lock().unwrap_or_else(|e| e.into_inner());
    let empty = dirs.get_mut(&dir).map(|v| {
        v.retain(|(s, _)| s != name);
        v.is_empty()
    });
    if empty == Some(true) {
        dirs.remove(&dir);
        return vec![Op::Unwatch(dir)];
    }
    vec![]
}

/// Watches `<root>/.idea` when it exists, else the root (for `.idea` to appear), on the one
/// shared watcher. Returns the watch changes to apply once the locks are released.
fn watch(st: &mut State, name: &str) -> Vec<Op> {
    let mut ops = unwatch(st, name);
    let Some(root) = st.sites.get(name).map(|t| t.root.clone()) else { return ops };
    let (dir, idea) = watch_dir(&root);
    let Some(rt) = st.runtime.as_ref() else { return ops };
    {
        let mut dirs = rt.dirs.lock().unwrap_or_else(|e| e.into_inner());
        if !dirs.contains_key(&dir) {
            ops.push(Op::Watch(dir.clone()));
        }
        dirs.entry(dir.clone()).or_default().push((name.to_string(), idea));
    }
    if let Some(t) = st.sites.get_mut(name) {
        t.watched = Some(dir);
    }
    ops
}

impl crate::engine::Engine {
    /// The default PHP has the Xdebug extension (what the twin loads).
    fn breakpoints_xdebug_available(&self) -> bool {
        crate::services::xdebug::default_php_bin(&self.data).map(|b| crate::services::pecl::php_root_of(&b)).as_deref().and_then(crate::services::xdebug::find_extension).is_some()
    }

    /// syncXdebugBreakpoints: watch exactly the sites breakpoint debugging applies to now (none
    /// while the setting is off), after every apply and settings change.
    pub fn sync_xdebug_breakpoints(&self) {
        let cfg = self.config.get();
        let wanted: BTreeMap<String, PathBuf> = if setting_on(&cfg) {
            let available = self.breakpoints_xdebug_available();
            cfg.sites.iter().filter(|s| blocker(s, &cfg, available).is_none()).map(|s| (s.name.clone(), s.root.clone())).collect()
        } else {
            BTreeMap::new()
        };
        self.breakpoints.sync(&self.data, &wanted);
    }

    /// A site's breakpoint-debugging state for Site → Run (siteXdebugBreakpointsState).
    pub fn xdebug_breakpoints_state(&self, site: &Site) -> Value {
        let cfg = self.config.get();
        let available = self.breakpoints_xdebug_available();
        let why = blocker(site, &cfg, available);
        let has = why != Some("not-php") && self.breakpoints.has_breakpoints(&site.name).unwrap_or_else(|| project_has_breakpoints(&site.root));
        let php_version = self.xdebug_status()["phpVersion"].as_str().unwrap_or("").to_string();
        serde_json::json!({
            "settingOn": setting_on(&cfg),
            "blocker": why,
            "hasBreakpoints": has,
            // Only what the vhost really routes: a site that is tracked and flagged right now.
            "debugging": why.is_none() && self.breakpoints.has_breakpoints(&site.name) == Some(true),
            "phpVersion": php_version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4">
  <component name="ChangeListManager"><list default="true" /></component>
  <component name="XDebuggerManager">
    <breakpoint-manager>
      <breakpoints>
        BREAKPOINTS
      </breakpoints>
    </breakpoint-manager>
  </component>
</project>"#;

    fn ws(bps: &str) -> String {
        WS.replace("BREAKPOINTS", bps)
    }

    #[test]
    fn counts_only_enabled_php_line_breakpoints() {
        let php = r#"<line-breakpoint enabled="true" type="php"><url>file://$PROJECT_DIR$/app/a.php</url><line>4</line><option name="timeStamp" value="1" /></line-breakpoint>"#;
        let disabled = r#"<line-breakpoint type="php"><url>file://$PROJECT_DIR$/b.php</url><line>2</line></line-breakpoint>"#;
        let js = r#"<line-breakpoint enabled="true" type="javascript"><url>file://$PROJECT_DIR$/app.js</url><line>1</line></line-breakpoint>"#;
        let untyped_php = r#"<line-breakpoint enabled='true'><url>file://$PROJECT_DIR$/c.PHP</url><line>9</line></line-breakpoint>"#;
        let untyped_js = r#"<line-breakpoint enabled="true"><url>file://$PROJECT_DIR$/c.ts</url><line>9</line></line-breakpoint>"#;
        assert_eq!(count_php_line_breakpoints(&ws(php)), 1);
        assert_eq!(count_php_line_breakpoints(&ws(&format!("{php}{disabled}{js}{untyped_php}{untyped_js}"))), 2);
        assert_eq!(count_php_line_breakpoints(&ws(disabled)), 0);
        assert_eq!(count_php_line_breakpoints(&ws(&format!("<!-- {php} -->"))), 0, "commented out");
        assert_eq!(count_php_line_breakpoints(&format!("<project><component name=\"Other\">{php}</component></project>")), 0, "outside XDebuggerManager");
        assert_eq!(count_php_line_breakpoints("not xml at all"), 0);
        assert_eq!(count_php_line_breakpoints(&ws(php).replace("</project>", "")), 1, "truncated file");
    }

    #[test]
    fn the_project_answer_follows_the_file_and_is_cached_by_size_and_time() {
        let t = tempfile::tempdir().unwrap();
        assert!(!project_has_breakpoints(t.path()));
        std::fs::create_dir_all(t.path().join(".idea")).unwrap();
        let file = workspace_xml(t.path());
        std::fs::write(&file, ws(r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"#)).unwrap();
        assert!(project_has_breakpoints(t.path()));
        std::fs::write(&file, ws("")).unwrap();
        assert!(!project_has_breakpoints(t.path()), "a rewrite with another size is read again");
    }

    #[test]
    fn tracking_writes_and_removes_flags() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        std::fs::create_dir_all(a.join(".idea")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(workspace_xml(&a), ws(r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"#)).unwrap();
        // A stale flag of a site that is not wanted any more, and one of a site whose project
        // has no breakpoints, are both removed.
        set_flag(&data, "old", true);
        set_flag(&data, "b", true);
        let tracker = Tracker::default();
        let wanted: BTreeMap<String, PathBuf> = [("a".to_string(), a.clone()), ("b".to_string(), b.clone())].into();
        tracker.sync(&data, &wanted);
        assert!(flag_path(&data, "a").is_file());
        assert!(!flag_path(&data, "b").exists() && !flag_path(&data, "old").exists());
        assert_eq!((tracker.has_breakpoints("a"), tracker.has_breakpoints("b"), tracker.has_breakpoints("c")), (Some(true), Some(false), None));
        // The breakpoints removed: the next check takes the flag away.
        std::fs::write(workspace_xml(&a), ws("")).unwrap();
        tracker.check(&data, "a");
        assert!(!flag_path(&data, "a").exists());
        // Untracked (setting off): nothing is left.
        std::fs::write(workspace_xml(&a), ws(r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"#)).unwrap();
        tracker.check(&data, "a");
        assert!(flag_path(&data, "a").is_file());
        tracker.sync(&data, &BTreeMap::new());
        assert!(!flag_path(&data, "a").exists() && tracker.tracked().is_empty());
        assert_eq!(flag_rel_path("my site"), "/my_site.flag");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn toggling_leaves_one_task_while_on_and_none_while_off() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let roots: Vec<PathBuf> = (0..3).map(|i| t.path().join(format!("p{i}"))).collect();
        for r in &roots {
            std::fs::create_dir_all(r.join(".idea")).unwrap();
        }
        let on: BTreeMap<String, PathBuf> = roots.iter().enumerate().map(|(i, r)| (format!("p{i}"), r.clone())).collect();
        let tracker = Tracker::default();
        // A task ends when notify's own thread has let go of the watcher, which can take a while
        // on a busy machine.
        let settled = |want: usize| {
            let tracker = &tracker;
            async move {
                for _ in 0..250 {
                    if tracker.live_tasks() == want {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                tracker.live_tasks()
            }
        };
        for _ in 0..5 {
            tracker.sync(&data, &on);
            assert_eq!(settled(1).await, 1, "one task for every tracked site");
            tracker.sync(&data, &BTreeMap::new());
            assert_eq!(settled(0).await, 0, "the setting off ends the task");
        }
        // Off: a breakpoint written now flips nothing (no watcher, no task).
        std::fs::write(workspace_xml(&roots[0]), ws(r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"#)).unwrap();
        tokio::time::sleep(DEBOUNCE + Duration::from_millis(500)).await;
        assert!(!flag_path(&data, "p0").exists() && tracker.tracked().is_empty());
        // On again: one task, and the breakpoint is seen at once.
        tracker.sync(&data, &on);
        assert!(flag_path(&data, "p0").is_file());
        assert_eq!(settled(1).await, 1);
        // A site removed from the set: its watch and flag go, the others stay.
        let fewer: BTreeMap<String, PathBuf> = on.iter().filter(|(n, _)| *n != "p0").map(|(n, r)| (n.clone(), r.clone())).collect();
        tracker.sync(&data, &fewer);
        assert!(!flag_path(&data, "p0").exists());
        assert_eq!((tracker.tracked().len(), tracker.live_tasks()), (2, 1));
    }

    /// Re-review H1: watch/unwatch used to call notify with the folder map locked while the
    /// handler took that lock on notify's own thread, which notify waits for: a deadlock that
    /// wedged the engine. Many syncs while events fire must finish.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn many_syncs_while_events_fire_never_hang() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let roots: Vec<PathBuf> = (0..8).map(|i| t.path().join(format!("s{i}"))).collect();
        for (i, r) in roots.iter().enumerate() {
            std::fs::create_dir_all(r).unwrap();
            if i % 2 == 0 {
                std::fs::create_dir_all(r.join(".idea")).unwrap();
            }
        }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (roots, stop) = (roots.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut n = 0u64;
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    for r in &roots {
                        let _ = std::fs::write(r.join("php_error.log"), n.to_string());
                        if r.join(".idea").is_dir() {
                            let _ = std::fs::write(workspace_xml(r), ws(if n.is_multiple_of(2) { r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"# } else { "" }));
                        }
                    }
                    n += 1;
                }
            })
        };
        let tracker = Tracker::default();
        let all: BTreeMap<String, PathBuf> = roots.iter().enumerate().map(|(i, r)| (format!("s{i}"), r.clone())).collect();
        let half: BTreeMap<String, PathBuf> = all.iter().take(4).map(|(n, r)| (n.clone(), r.clone())).collect();
        // A plain thread and a timed wait: a hang fails the test instead of blocking it for ever
        // (a stuck blocking-pool thread would also hold up the runtime's shutdown).
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        {
            let (tracker, data) = (tracker.clone(), data.clone());
            let handle = tokio::runtime::Handle::current();
            std::thread::spawn(move || {
                let _enter = handle.enter();
                for i in 0..40 {
                    let set = match i % 3 {
                        0 => all.clone(),
                        1 => half.clone(),
                        _ => BTreeMap::new(),
                    };
                    tracker.sync(&data, &set);
                }
                tracker.sync(&data, &all);
                let _ = done_tx.send(());
            });
        }
        let done = tokio::task::spawn_blocking(move || done_rx.recv_timeout(Duration::from_secs(60))).await.unwrap();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = writer.join();
        assert!(done.is_ok(), "sync hung while events fired (lock held across a notify call)");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!((tracker.tracked().len(), tracker.live_tasks()), (8, 1));
        tracker.sync(&data, &BTreeMap::new());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(tracker.live_tasks(), 0);
    }

    /// Review low 1: two appliers racing must leave notify matching the folder map, whatever
    /// order their ops run in.
    #[test]
    fn a_stale_op_never_leaves_notify_diverged_from_the_map() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("p");
        std::fs::create_dir_all(&dir).unwrap();
        let watcher: SharedWatcher = Arc::new(Mutex::new(WatcherSlot { watcher: notify::recommended_watcher(|_: notify::Result<notify::Event>| {}).ok(), active: Default::default() }));
        let dirs: Dirs = Arc::default();
        let active = |w: &SharedWatcher| w.lock().unwrap().active.contains(&dir);
        // Wanted: a stale Unwatch (from an applier that ran late) leaves it watched.
        dirs.lock().unwrap().insert(dir.clone(), vec![("p".into(), false)]);
        apply_ops(Some((watcher.clone(), dirs.clone())), vec![Op::Watch(dir.clone())]);
        assert!(active(&watcher));
        apply_ops(Some((watcher.clone(), dirs.clone())), vec![Op::Unwatch(dir.clone())]);
        assert!(active(&watcher), "still wanted: kept");
        // Not wanted any more: any op on the folder brings notify in line with the map, a stale
        // Watch included (it unwatches), and the Unwatch that follows changes nothing.
        dirs.lock().unwrap().clear();
        apply_ops(Some((watcher.clone(), dirs.clone())), vec![Op::Watch(dir.clone())]);
        assert!(!active(&watcher), "a stale watch of a folder nobody wants leaves it unwatched");
        apply_ops(Some((watcher.clone(), dirs.clone())), vec![Op::Unwatch(dir.clone())]);
        assert!(!active(&watcher));
        // Wanted again: a stale Unwatch watches it.
        dirs.lock().unwrap().insert(dir.clone(), vec![("p".into(), false)]);
        apply_ops(Some((watcher.clone(), dirs.clone())), vec![Op::Unwatch(dir.clone())]);
        assert!(active(&watcher), "a stale unwatch of a wanted folder leaves it watched");
    }

    /// Review low 2: the flag follows the answer taken under the lock and the file's own state,
    /// so an overlapping check can't leave it on an older answer.
    #[test]
    fn a_check_puts_the_flag_back_in_line_with_the_project() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let root = t.path().join("p");
        std::fs::create_dir_all(root.join(".idea")).unwrap();
        std::fs::write(workspace_xml(&root), ws(r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"#)).unwrap();
        let tracker = Tracker::default();
        tracker.sync(&data, &[("p".to_string(), root.clone())].into());
        assert!(flag_path(&data, "p").is_file());
        // An overlapping check that lost the race removed it: the next check restores it.
        set_flag(&data, "p", false);
        tracker.check(&data, "p");
        assert!(flag_path(&data, "p").is_file());
        // And the other way round.
        std::fs::write(workspace_xml(&root), ws("")).unwrap();
        tracker.check(&data, "p");
        assert!(!flag_path(&data, "p").exists());
        set_flag(&data, "p", true);
        tracker.check(&data, "p");
        assert!(!flag_path(&data, "p").exists());
    }

    #[test]
    fn workspace_xml_with_a_stray_invalid_byte_is_still_read() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join(".idea")).unwrap();
        let mut bytes = ws(r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"#).into_bytes();
        bytes.splice(10..10, [0xff, 0xfe]);
        std::fs::write(workspace_xml(t.path()), bytes).unwrap();
        assert!(project_has_breakpoints(t.path()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_breakpoint_added_in_phpstorm_flips_the_flag_without_a_sync() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let root = t.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let tracker = Tracker::default();
        tracker.sync(&data, &[("proj".to_string(), root.clone())].into());
        assert!(!flag_path(&data, "proj").exists());
        // PhpStorm opens the project (.idea appears) and a breakpoint is set.
        std::fs::create_dir_all(root.join(".idea")).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        std::fs::write(workspace_xml(&root), ws(r#"<line-breakpoint enabled="true" type="php"><url>a.php</url></line-breakpoint>"#)).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while !flag_path(&data, "proj").is_file() {
            assert!(std::time::Instant::now() < until, "the flag never appeared");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}
