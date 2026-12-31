//! Auto-park (Electron's orchestrator.ts "Auto-park": syncProjectsWatcher, parkFolder,
//! unparkFolder, scanAndParkExisting): with Settings → Startup → "Auto-register projects
//! folder" (`general.auto_park`) on, every project root (the projects folder and the extra
//! roots) is watched; a new direct sub-folder becomes a site after it settles (1.5 s), a removed
//! one takes its site with it (unless it was only renamed: the site then follows its folder and
//! keeps its settings, see `adopt_renamed`), and turning it on (or launching with it on) registers the folders
//! already there in one apply. None of their code runs before the user presses Start.
//!
//! Default (2026-12): off for a NEW install (a folder with a single HTML file became a site after
//! an update); the first-run onboarding offers it. An install from before keeps
//! what it had: a config.toml without the key meant "on" (Electron's defaults), so at open the
//! engine writes the resolved value once (`settle_auto_park_default`) and the key then always
//! means what the user has.
//!
//! Never registered: a hidden folder, a folder a site already uses, a root the user removed
//! (sites-ignored.json), and a folder a project creation is still making (it registers it itself
//! when the scaffold is done; Electron's create flow registers idempotently for the same race).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use envkit_platform::{folder_id, FolderId};
use serde_json::{json, Value};

use crate::settings::config::{Config, Site};
use crate::engine::Engine;
use crate::services::supervisor::Event;

/// Electron's schedulePark debounce: a folder being populated (git clone, composer) settles.
const SETTLE: Duration = Duration::from_millis(1500);

/// How long a folder has to be gone before its site goes too: a rename reports the old name
/// first, and the new one settles meanwhile.
const GONE: Duration = Duration::from_millis(2 * 1500);

/// Which folder each site had when it was last seen: its root then, and the root's id (`None`
/// where the file system has none).
type SiteFolders = HashMap<String, (PathBuf, Option<FolderId>)>;

/// `general.auto_park`: only a stored `true` is on. A config.toml without the key (it is written
/// at open, so only when that write failed or the file was edited by hand) takes `implicit`: on
/// for an install from before this default, off for a new one.
pub fn enabled(cfg: &Config, implicit: bool) -> bool {
    match cfg.general.get("auto_park") {
        None => implicit,
        Some(v) => *v == Value::Bool(true),
    }
}

/// Whether the data folder was used before this start: config.toml, sites.json or the installed
/// services' manifest is there. Checked before the config store opens (nothing has written yet).
/// The daemon is the only writer of config.toml (the window never opens it), and a data folder
/// taken over from classic EnvKit or picked with "Use existing data directory" has its
/// config.toml, so a brand-new folder is the only case without all three.
pub fn existing_install(data: &crate::base::paths::DataDir) -> bool {
    data.config_file().is_file() || data.root().join("sites.json").is_file() || crate::services::installer::manifest_path(data).is_file()
}

/// The value written once into a config.toml without `auto_park`: an existing install keeps
/// the old implicit "on", a new one starts off (the onboarding can turn it on).
pub fn default_for(existing_install: bool) -> bool {
    existing_install
}

#[derive(Default)]
pub struct Parker {
    engine: OnceLock<Weak<Engine>>,
    /// The watched roots' key and their watchers (dropping them stops the watch and its task).
    watch: Mutex<Option<(String, Vec<notify::RecommendedWatcher>)>>,
    /// Debounce: the newest schedule per folder key.
    pending: Mutex<HashMap<String, u64>>,
    gen: AtomicU64,
    /// Set while the data folder is moved (relocate): no watcher, no park or unpark. Each
    /// project folder the move deletes would otherwise remove its site, rewriting files under
    /// the old folder while it is deleted (#199).
    suspended: AtomicBool,
    /// `enabled`'s answer for a config.toml without the key (existing_install at open).
    implicit_on: AtomicBool,
    /// See [`SiteFolders`]. In memory only: a rename while EnvKit is closed is not followed.
    folders: Mutex<SiteFolders>,
    /// The watched roots (project_roots::key) and the folder each was when its watch started.
    roots: Mutex<HashMap<String, Option<FolderId>>>,
    /// Held while a site follows its folder and while one is judged gone: moving a site can take
    /// longer than GONE, and its removal must not run into the middle of it.
    moving: tokio::sync::Mutex<()>,
    /// Sites that could not follow their folder, and where it is now: said once, not at each scan.
    stuck: Mutex<HashMap<String, PathBuf>>,
    /// Held by the look of each minute: one that hangs on a dead network drive is not joined by
    /// the next one.
    looking: tokio::sync::Mutex<()>,
}

/// Which sites `note_site_folders` looks at.
enum Look {
    All,
    /// Those it has not seen at their root yet (every minute): a quiet minute touches no disk.
    New,
    /// This one.
    At(String),
}

/// Whether nothing has this name any more. Every other answer (no permission, a drive that does
/// not reply, a link whose target is away) is "not known", never "gone".
fn is_gone(path: &Path) -> bool {
    #[cfg(test)]
    tests::LOOKS.with(|n| n.set(n.get() + 1));
    matches!(std::fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// The id the site's own root had, when that is known.
fn known_id(site: &Site, folders: &SiteFolders) -> Option<FolderId> {
    folders.get(&site.name).filter(|(root, _)| *root == site.root).and_then(|(_, id)| *id)
}

/// The site whose missing root is `folder` now: the same folder under another name.
fn site_renamed_to(folder: &Path, sites: &[Site], folders: &SiteFolders) -> Option<String> {
    let id = folder_id(folder)?;
    sites.iter().find(|s| known_id(s, folders) == Some(id) && is_gone(&s.root)).map(|s| s.name.clone())
}

/// What to do about the site whose folder had an event as "gone".
#[derive(Debug, PartialEq)]
enum Gone {
    Keep,
    Moved(PathBuf),
    Remove,
}

/// Judged only on what the disk says for sure: the folder's name is not there, and the projects
/// folder is still the one that was watched (`root_then`; an unplugged drive leaves nothing, or an
/// empty mount point). Then its id is looked for under every project root.
fn judge_gone(site: &Site, dir: &Path, root_then: Option<FolderId>, park_roots: &[PathBuf], folders: &SiteFolders) -> Gone {
    if !is_gone(&site.root) {
        return Gone::Keep;
    }
    if let Some(id) = known_id(site, folders) {
        let children = park_roots.iter().filter_map(|r| std::fs::read_dir(r).ok()).flat_map(|d| d.flatten());
        if let Some(e) = children.filter(|e| !e.file_type().is_ok_and(|t| t.is_file())).find(|e| folder_id(&e.path()) == Some(id)) {
            // A hidden folder is no project folder, but the project is not gone either.
            return if e.file_name().to_string_lossy().starts_with('.') { Gone::Keep } else { Gone::Moved(e.path()) };
        }
    }
    // After the name was looked up: a drive that went in between is not the watched folder now.
    if std::fs::read_dir(dir).is_err() || folder_id(dir) != root_then {
        return Gone::Keep;
    }
    Gone::Remove
}

/// Whether `Shop` and `shop` are one folder here, as they are by default on Windows and macOS.
const FOLD: bool = cfg!(any(windows, target_os = "macos"));

fn folder_key(path: &Path, fold: bool) -> String {
    let path = path.to_string_lossy();
    if fold { path.to_lowercase() } else { path.into_owned() }
}

/// The stored and the real path (/var vs /private/var), as keys that are equal for one folder.
pub(crate) fn root_keys(root: &Path) -> Vec<String> {
    let key = |p: &Path| folder_key(p, FOLD);
    let abs = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let mut keys = vec![key(&abs)];
    match std::fs::canonicalize(root) {
        Ok(real) => keys.push(key(&real)),
        // Gone (a delete event): its parent's real path, so /var/… and /private/var/… still match.
        Err(_) => {
            if let (Some(parent), Some(name)) = (root.parent(), root.file_name()) {
                if let Ok(real) = std::fs::canonicalize(parent) {
                    keys.push(key(&real.join(name)));
                }
            }
        }
    }
    keys
}

pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    let kb = root_keys(b);
    root_keys(a).iter().any(|k| kb.contains(k))
}

/// isDirectChild: an immediate, real, non-hidden sub-folder of `dir`.
fn is_direct_child(folder: &Path, dir: &Path) -> bool {
    let Some(parent) = folder.parent() else { return false };
    if !same_folder(parent, dir) {
        return false;
    }
    let hidden = folder.file_name().map(|n| n.to_string_lossy().starts_with('.')).unwrap_or(true);
    !hidden && folder.is_dir()
}

/// Files or folders whose presence makes a sub-folder a web project: a site's entry point, a
/// package manifest, a framework marker or a git checkout.
const PROJECT_MARKERS: &[&str] = &[
    "index.php",
    "index.html",
    "index.htm",
    "composer.json",
    "package.json",
    "artisan",
    "wp-config.php",
    "wp-load.php",
    "manage.py",
    "pyproject.toml",
    "go.mod",
    "Gemfile",
    ".git",
    "public/index.php",
    "public/index.html",
    "web/index.php",
    "web/app.php",
];

/// Whether `folder` looks like a web project (one of PROJECT_MARKERS inside it).
pub(crate) fn looks_like_project(folder: &Path) -> bool {
    PROJECT_MARKERS.iter().any(|m| folder.join(m).exists())
}

/// Auto-park in an EXTRA project root (Settings → Projects folders) takes only sub-folders that
/// look like web projects. An extra root can be a folder of everything (a
/// ~/Downloads, where audio files, extracted zips and installers each became a site,
/// and on macOS every new site raised the administrator prompt for /etc/hosts). The main projects
/// folder keeps the old behaviour: a new folder there is a site, as people expect.
pub(crate) fn extra_root_refuses(folder: &Path, dir: &Path, primary: &Path) -> bool {
    !same_folder(dir, primary) && !looks_like_project(folder)
}

/// The record of a folder EnvKit found by itself. It may be anybody's code (`git clone` into the
/// projects folder), so it is only served: a Node project waits for Start (not_ready_page.rs).
fn parked_site(name: String, root: PathBuf) -> Site {
    Site { name, root, not_started: true, ..Default::default() }
}

impl Engine {
    pub(crate) fn parker_engine(&self) -> Option<Arc<Engine>> {
        self.parker.engine.get().and_then(Weak::upgrade)
    }

    /// Wires the parker to its engine (the watcher's tasks hold it weakly). Once, at open.
    pub(crate) fn init_parker(self: &Arc<Self>) {
        let _ = self.parker.engine.set(Arc::downgrade(self));
    }

    /// The project roots auto-park watches: the projects folder and the extra roots.
    fn park_roots(&self) -> Vec<PathBuf> {
        let (primary, extra) = self.project_roots();
        std::iter::once(primary).chain(extra).collect()
    }

    /// Stops the projects-folder watchers and keeps auto-park off until resume_auto_park
    /// (a data-folder move; stopProjectsWatcher in Electron's stopAllOnQuit).
    pub fn suspend_auto_park(&self) {
        self.parker.suspended.store(true, Ordering::SeqCst);
        *self.parker.watch.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.parker.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Ends suspend_auto_park (a move that failed) and reconciles the watchers.
    pub fn resume_auto_park(&self) {
        self.parker.suspended.store(false, Ordering::SeqCst);
        self.sync_projects_watcher();
    }

    /// Auto-park's setting as it applies now (`enabled` with this install's implicit default).
    pub fn auto_park_on(&self) -> bool {
        enabled(&self.config.get(), self.parker.implicit_on.load(Ordering::SeqCst))
    }

    /// At open: remembers whether this is an existing install and, when config.toml has no
    /// `auto_park`, writes `default_for` it so an update never changes it and a new install never
    /// parks before the onboarding asks. A failed write is logged; `implicit_on` still holds.
    pub(crate) fn settle_auto_park_default(&self, existing_install: bool) {
        self.parker.implicit_on.store(existing_install, Ordering::SeqCst);
        if self.config.get().general.contains_key("auto_park") {
            return;
        }
        let on = default_for(existing_install);
        if let Err(e) = self.config.update(|c| {
            c.general.insert("auto_park".into(), Value::Bool(on));
            Ok(())
        }) {
            tracing::warn!("auto-park: couldn't write its default ({on}) to config.toml: {e}");
        }
    }

    fn auto_park_suspended(&self) -> bool {
        self.parker.suspended.load(Ordering::SeqCst)
    }

    /// syncProjectsWatcher: start or stop the watchers to match `auto_park` and the roots.
    /// Turning it on (or a new root) scans what is already there. Needs a tokio runtime.
    pub fn sync_projects_watcher(&self) {
        if tokio::runtime::Handle::try_current().is_err() || self.auto_park_suspended() {
            return;
        }
        let Some(engine) = self.parker_engine() else { return };
        let want = self.auto_park_on();
        let roots = self.park_roots();
        let key = roots.iter().map(|r| crate::settings::project_roots::key(r)).collect::<Vec<_>>().join("\0");
        let mut watch = self.parker.watch.lock().unwrap_or_else(|e| e.into_inner());
        if want && watch.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        // stopProjectsWatcher: pending parks are dropped with the watchers.
        *watch = None;
        self.parker.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
        if !want {
            return;
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(PathBuf, PathBuf)>();
        let mut watchers = vec![];
        let mut watched = HashMap::new();
        for dir in &roots {
            // A projects folder that can't be made (a disconnected drive) is skipped.
            if std::fs::create_dir_all(dir).is_err() {
                continue;
            }
            let (tx, root) = (tx.clone(), dir.clone());
            let made = notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
                Ok(ev) => {
                    for p in ev.paths {
                        let _ = tx.send((p, root.clone()));
                    }
                }
                // Watch errors (a locked file being downloaded into the folder) are only logged.
                Err(e) => tracing::warn!("projects watcher: {e}"),
            });
            match made.and_then(|mut w| notify::Watcher::watch(&mut w, dir, notify::RecursiveMode::NonRecursive).map(|_| w)) {
                Ok(w) => {
                    watched.insert(crate::settings::project_roots::key(dir), folder_id(dir));
                    watchers.push(w);
                }
                Err(e) => tracing::warn!("projects watcher {}: {e}", dir.display()),
            }
        }
        drop(tx);
        *watch = Some((key, watchers));
        *self.parker.roots.lock().unwrap_or_else(|e| e.into_inner()) = watched;
        drop(watch);
        let weak = Arc::downgrade(&engine);
        tokio::spawn(async move {
            // Ends when the watchers (the senders' owners) are dropped.
            while let Some((path, root)) = rx.recv().await {
                let Some(engine) = weak.upgrade() else { break };
                engine.on_folder_event(path, root);
            }
        });
        let weak = Arc::downgrade(&engine);
        tokio::spawn(async move {
            if let Some(engine) = weak.upgrade() {
                engine.note_site_folders(Look::All).await;
            }
            for dir in roots {
                let Some(engine) = weak.upgrade() else { break };
                engine.scan_and_park(&dir).await;
            }
        });
    }

    /// One event of the projects watcher. Never waits: the new name of a renamed folder comes
    /// right behind the old one.
    fn on_folder_event(self: &Arc<Self>, folder: PathBuf, dir: PathBuf) {
        let there = folder.exists();
        self.schedule_park(folder, dir, there);
    }

    /// schedulePark: park `folder` once it has had no event for 1.5 s, or, when it is not there,
    /// look for it again after GONE. A newer event of the folder takes the place of an older one.
    fn schedule_park(self: &Arc<Self>, folder: PathBuf, dir: PathBuf, there: bool) {
        // Only direct children matter (a non-recursive watch can still report the root itself).
        if !folder.parent().is_some_and(|p| same_folder(p, &dir)) {
            return;
        }
        let key = crate::settings::project_roots::key(&folder);
        let gen = self.parker.gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.parker.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), gen);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(if there { SETTLE } else { GONE }).await;
            let Some(engine) = weak.upgrade() else { return };
            let current = {
                let mut p = engine.parker.pending.lock().unwrap_or_else(|e| e.into_inner());
                let mine = p.get(&key) == Some(&gen);
                if mine {
                    p.remove(&key);
                }
                mine
            };
            if current && there {
                engine.park_folder(&folder, &dir).await;
            } else if current {
                engine.unpark_folder(&folder, &dir).await;
            }
        });
    }

    /// The same for a site that is about to be added: one renamed while its first apply still runs
    /// (certificates, web server) is known already.
    fn note_folder_to_park(&self, name: &str, root: &Path) {
        if self.config.get().sites.iter().any(|s| s.name == name) {
            return;
        }
        let id = folder_id(root);
        self.parker.folders.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), (root.to_path_buf(), id));
    }

    /// Remembers which folder the root of each site is ([`SiteFolders`]).
    async fn note_site_folders(&self, look: Look) {
        if self.auto_park_suspended() || !self.auto_park_on() {
            return;
        }
        let sites = self.config.get().sites.clone();
        let known = {
            let mut folders = self.parker.folders.lock().unwrap_or_else(|e| e.into_inner());
            folders.retain(|name, _| sites.iter().any(|s| &s.name == name));
            folders.clone()
        };
        let seen = tokio::task::spawn_blocking(move || {
            let wanted = sites.into_iter().filter(|s| !s.root.as_os_str().is_empty()).filter(|s| match &look {
                Look::All => true,
                Look::New => known.get(&s.name).is_none_or(|(root, _)| *root != s.root),
                Look::At(name) => s.name == *name,
            });
            wanted.map(|s| (folder_id(&s.root), s)).collect::<Vec<_>>()
        })
        .await;
        let mut folders = self.parker.folders.lock().unwrap_or_else(|e| e.into_inner());
        for (id, site) in seen.unwrap_or_default() {
            // A root that can't be read now keeps the id it had: that is how a rename is told.
            if id.is_some() || folders.get(&site.name).is_none_or(|(root, _)| *root != site.root) {
                folders.insert(site.name, (site.root, id));
            }
        }
    }

    /// The look of each minute at sites that were added or moved since the last one.
    pub(crate) async fn note_new_site_folders(&self) {
        if let Ok(_one) = self.parker.looking.try_lock() {
            self.note_site_folders(Look::New).await;
        }
    }

    /// The site whose folder was renamed to `folder` follows it: name, address and settings stay.
    /// True when `folder` belongs to such a site, also when the site could not be moved (a folder
    /// nginx can't take as a path): it must not become a second site then either.
    async fn adopt_renamed(self: &Arc<Self>, folder: &Path) -> bool {
        let _moving = self.parker.moving.lock().await;
        let sites = self.config.get().sites.clone();
        let folders = self.parker.folders.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let new = folder.to_path_buf();
        let Ok(Some(name)) = tokio::task::spawn_blocking(move || site_renamed_to(&new, &sites, &folders)).await else { return false };
        self.follow_folder(&name, folder).await;
        true
    }

    /// Points site `name` at the renamed `folder`. `parker.moving` is held.
    async fn follow_folder(self: &Arc<Self>, name: &str, folder: &Path) {
        let root_of = |e: &Engine| e.config.get().sites.iter().find(|s| s.name == name).map(|s| s.root.clone());
        let Some(old) = root_of(self) else { return };
        let root = crate::settings::project_roots::absolute(folder);
        let shown = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Err(e) = self.set_site_root(name, &root.to_string_lossy()).await {
            tracing::warn!("auto-park: {name} could not follow its folder to {}: {e}", root.display());
            // Moved all the same when only its dev server didn't come back.
            if !root_of(self).is_some_and(|r| same_folder(&r, &root)) {
                let before = self.parker.stuck.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), root.clone());
                if before.as_ref() != Some(&root) {
                    self.emit(Event::Warning(json!({
                        "message": format!("{name}'s folder is now {shown}, but EnvKit couldn't switch to it: {e}"),
                        "source": "auto-park",
                        "key": "sites.parked.renameFailed",
                        "params": { "name": name, "path": shown, "error": e },
                    })));
                }
                return;
            }
        }
        self.parker.stuck.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
        tracing::info!("auto-park: {name} now uses the folder {}", root.display());
        self.bring_inner_sites(&old, &root).await;
        self.note_site_folders(Look::New).await;
        self.emit(Event::Warning(json!({
            "message": format!("{name} now uses the folder {shown}."),
            "source": "auto-park",
            "tone": "info",
            "key": "sites.parked.renamed",
            "params": { "name": name, "path": shown },
        })));
        self.parked_sites_changed().await;
    }

    /// The project folder `old` is `new` now: the sites inside it (branch sites in `.worktrees`, a
    /// part of the project) follow with it, and git is told where its branch folders are.
    async fn bring_inner_sites(&self, old: &Path, new: &Path) {
        use crate::settings::project_roots::{absolute, same_or_nested};
        let depth = absolute(old).components().count();
        let sites = self.config.get().sites.clone();
        for site in sites.iter().filter(|s| !s.root.as_os_str().is_empty() && same_or_nested(&s.root, old)) {
            // Counted, not compared: Windows may have the same folder in other letters.
            let to = new.join(absolute(&site.root).components().skip(depth).collect::<PathBuf>());
            match self.set_site_root(&site.name, &to.to_string_lossy()).await {
                Ok(_) => tracing::info!("auto-park: {} went along to {}", site.name, to.display()),
                Err(e) => tracing::warn!("auto-park: {} could not go along to {}: {e}", site.name, to.display()),
            }
        }
        let (data, new) = (self.data.clone(), new.to_path_buf());
        let _ = tokio::task::spawn_blocking(move || {
            if !new.join(".git").join("worktrees").is_dir() {
                return;
            }
            let inside = std::fs::read_dir(new.join(crate::sites::worktree::DIR)).into_iter().flatten().flatten().map(|e| e.path());
            let folders: Vec<String> = inside.filter(|p| p.join(".git").is_file()).map(|p| p.to_string_lossy().into_owned()).collect();
            let args: Vec<&str> = ["worktree", "repair"].into_iter().chain(folders.iter().map(String::as_str)).collect();
            if let Err(e) = crate::sites::git::exe(&data).and_then(|git| Some(crate::sites::git::run(&git, &new, &args)).filter(|(ok, _)| !ok).map_or(Ok(()), |(_, e)| Err(e))) {
                tracing::warn!("auto-park: git worktree repair in {}: {e}", new.display());
            }
        })
        .await;
    }

    /// The sites changed here and not through an op, which would do both: the `php` launchers know
    /// their folders, and the windows show them.
    async fn parked_sites_changed(self: &Arc<Self>) {
        self.refresh_php_shims_async().await;
        self.notify_sites();
    }

    /// Why `folder` is not parked, or None when it may be: already a site, removed by the user
    /// (still on disk), or still being made by a project creation.
    fn park_refusal(&self, folder: &Path, sites: &[Site]) -> Option<&'static str> {
        if sites.iter().any(|s| same_folder(&s.root, folder)) {
            return Some("registered");
        }
        if crate::settings::sites_ignored::contains(&self.config.ignored_roots_file(), folder) {
            return Some("ignored");
        }
        if self.create_claims(folder) {
            return Some("creating");
        }
        if self.refuse_folder_being_deleted(folder).is_err() {
            return Some("being deleted");
        }
        None
    }

    /// parkFolder: register a newly appeared projects-folder sub-folder as a site.
    async fn park_folder(self: &Arc<Self>, folder: &Path, dir: &Path) {
        if self.auto_park_suspended() || !self.auto_park_on() || !is_direct_child(folder, dir) {
            return;
        }
        // A site's folder, which may be a new one under the old name (deleted and cloned again
        // before GONE was over). The site stays as it is, a Start already pressed included: that is
        // what people want for the same project, and another one there within 3 s is rare.
        let registered = self.config.get().sites.iter().find(|s| same_folder(&s.root, folder)).map(|s| s.name.clone());
        if let Some(name) = registered {
            return self.note_site_folders(Look::At(name)).await;
        }
        if self.park_refusal(folder, &[]).is_some() {
            return;
        }
        if self.adopt_renamed(folder).await {
            return;
        }
        if extra_root_refuses(folder, dir, &self.project_roots().0) {
            tracing::debug!("auto-park skipped {}: not a web project (extra projects folder)", folder.display());
            return;
        }
        let Some(name) = crate::importing::importers::site_name_for(folder) else {
            tracing::warn!("auto-park skipped {}: Invalid project name", folder.display());
            return;
        };
        let root = crate::settings::project_roots::absolute(folder);
        self.note_folder_to_park(&name, &root);
        match self.add_site_with_its_php(parked_site(name.clone(), root.clone())).await {
            Ok(_) => {
                tracing::info!("auto-parked {name} ({})", root.display());
                self.note_site_folders(Look::New).await;
                self.parked_sites_changed().await;
            }
            // A duplicate name or hostname, or a folder mid-write: left alone; a later event or
            // "Add existing project" can still register it.
            Err(e) => tracing::warn!("auto-park skipped {}: {e}", root.display()),
        }
    }

    /// unparkFolder: the site on a projects-folder sub-folder that is really gone is removed; one
    /// whose folder only has another name follows it.
    async fn unpark_folder(self: &Arc<Self>, folder: &Path, dir: &Path) {
        let _moving = self.parker.moving.lock().await;
        if self.auto_park_suspended() || !self.auto_park_on() {
            return;
        }
        if !folder.parent().is_some_and(|p| same_folder(p, dir)) {
            return;
        }
        // No answer about the watched folder itself (its watch never started) is no proof.
        let root_then = self.parker.roots.lock().unwrap_or_else(|e| e.into_inner()).get(&crate::settings::project_roots::key(dir)).copied();
        let Some(root_then) = root_then else { return };
        let sites = self.config.get().sites.clone();
        let folders = self.parker.folders.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let (folder, dir, roots) = (folder.to_path_buf(), dir.to_path_buf(), self.park_roots());
        let judged = tokio::task::spawn_blocking(move || {
            let site = sites.iter().find(|s| same_folder(&s.root, &folder))?;
            Some((site.name.clone(), judge_gone(site, &dir, root_then, &roots, &folders)))
        })
        .await;
        let Ok(Some((name, gone))) = judged else { return };
        match gone {
            Gone::Keep => tracing::info!("auto-park: {name}'s folder can't be seen now; the site stays"),
            Gone::Moved(to) => self.follow_folder(&name, &to).await,
            Gone::Remove => match self.remove_site(&name).await {
                Ok(()) => {
                    tracing::info!("auto-unparked {name}");
                    self.parked_sites_changed().await;
                }
                Err(e) => tracing::warn!("auto-unpark of {name} failed: {e}"),
            },
        }
    }

    /// scanAndParkExisting: the folders already in `dir`, registered with one apply.
    pub(crate) async fn scan_and_park(self: &Arc<Self>, dir: &Path) {
        if self.auto_park_suspended() || !self.auto_park_on() {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        let mut folders: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| is_direct_child(p, dir)).collect();
        folders.sort();
        // Before anything new is added: a renamed folder is its old site (this can run before the
        // watcher's events have settled).
        let roots: Vec<PathBuf> = self.config.get().sites.iter().map(|s| s.root.clone()).collect();
        // Off the async threads: a folder on a network share that is off takes long to answer.
        if tokio::task::spawn_blocking(move || roots.iter().any(|r| is_gone(r))).await.unwrap_or(false) {
            let mut new = vec![];
            for folder in folders {
                // A refused folder stays refused below, where the apply lock is held.
                if self.park_refusal(&folder, &self.config.get().sites).is_none() && !self.adopt_renamed(&folder).await {
                    new.push(folder);
                }
            }
            folders = new;
        }
        let primary = self.project_roots().0;
        folders.retain(|f| !extra_root_refuses(f, dir, &primary));
        let added = {
            let _g = self.apply_lock.lock().await;
            let mut added = vec![];
            for folder in folders {
                if self.park_refusal(&folder, &self.config.get().sites).is_some() {
                    continue;
                }
                let Some(name) = crate::importing::importers::site_name_for(&folder) else { continue };
                let root = crate::settings::project_roots::absolute(&folder);
                if crate::services::render::nginx_path(&root).is_err() {
                    continue;
                }
                self.note_folder_to_park(&name, &root);
                // Invalid or duplicate: skipped, as Electron's scan does.
                if self.config.add_site(parked_site(name.clone(), root)).is_ok() {
                    added.push(name);
                }
            }
            if added.is_empty() {
                return;
            }
            let store = self.config.clone();
            let undo = added.clone();
            if let Err(e) = self
                .apply_and_reload(move || {
                    for n in &undo {
                        let _ = store.remove_site(n);
                    }
                })
                .await
            {
                tracing::warn!("auto-park of {} skipped: {e}", dir.display());
                return;
            }
            added
        };
        self.note_site_folders(Look::New).await;
        // As for a folder that appears later. After the apply lock: each takes it itself.
        for name in &added {
            self.take_php_from_file(name).await;
        }
        // The new names only: a background scan never asks for the password just to drop stale ones.
        let r = self.sync_hosts_with(false).await;
        self.warn_hosts(&r);
        tracing::info!("auto-parked {} folder(s) in {}", added.len(), dir.display());
        self.parked_sites_changed().await;
    }

    /// reloadAll's first step: folders dropped into the roots since the last scan.
    pub(crate) async fn scan_all_roots(&self) {
        let Some(engine) = self.parker_engine() else { return };
        for dir in self.park_roots() {
            engine.scan_and_park(&dir).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Linux keeps `Sites/Shop` and `Sites/shop` apart; the other two don't.
    #[test]
    fn two_folders_that_differ_in_case_are_two_on_linux() {
        assert_eq!(folder_key(Path::new("Sites/Shop"), false), "Sites/Shop");
        assert_eq!(folder_key(Path::new("Sites/Shop"), true), "sites/shop");
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("Shop"), t.path().join("shop"));
        std::fs::create_dir(&a).unwrap();
        let two = std::fs::create_dir(&b).is_ok();
        assert_eq!(same_folder(&a, &b), !two);
    }

    /// An extra projects folder (here a stand-in for ~/Downloads) parks only web projects; the
    /// main projects folder still parks any new sub-folder.
    #[test]
    fn an_extra_root_parks_only_web_projects() {
        let t = tempfile::tempdir().unwrap();
        let primary = t.path().join("projects");
        let downloads = t.path().join("Downloads");
        for d in ["projects/new-empty", "Downloads/audio-files", "Downloads/shop/public", "Downloads/blog", "Downloads/repo/.git"] {
            std::fs::create_dir_all(t.path().join(d)).unwrap();
        }
        std::fs::write(downloads.join("audio-files").join("track.mp3"), "x").unwrap();
        std::fs::write(downloads.join("shop/public/index.php"), "<?php").unwrap();
        std::fs::write(downloads.join("blog").join("wp-config.php"), "<?php").unwrap();
        assert!(!extra_root_refuses(&primary.join("new-empty"), &primary, &primary), "main folder: any sub-folder");
        assert!(extra_root_refuses(&downloads.join("audio-files"), &downloads, &primary));
        for p in ["shop", "blog", "repo"] {
            assert!(!extra_root_refuses(&downloads.join(p), &downloads, &primary), "{p}");
        }
    }

    #[test]
    fn enabled_reads_the_stored_value_and_the_implicit_default_only_when_missing() {
        let mut c = Config::default();
        assert!(enabled(&c, true), "missing on an existing install = Electron's default (on)");
        assert!(!enabled(&c, false), "missing on a new install = off");
        for implicit in [true, false] {
            c.general.insert("auto_park".into(), Value::Bool(false));
            assert!(!enabled(&c, implicit));
            c.general.insert("auto_park".into(), Value::Bool(true));
            assert!(enabled(&c, implicit));
            c.general.insert("auto_park".into(), Value::String("yes".into()));
            assert!(!enabled(&c, implicit), "Electron checks === true");
        }
    }

    #[test]
    fn a_new_data_folder_is_not_an_existing_install() {
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path());
        data.ensure().unwrap();
        assert!(!existing_install(&data), "run/logs/certs folders alone are not an install");
        assert!(!default_for(existing_install(&data)));
        for f in ["config.toml", "sites.json"] {
            let t = tempfile::tempdir().unwrap();
            std::fs::write(t.path().join(f), "").unwrap();
            assert!(existing_install(&crate::base::paths::DataDir::new(t.path())), "{f}");
        }
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path());
        let m = crate::services::installer::manifest_path(&data);
        std::fs::create_dir_all(m.parent().unwrap()).unwrap();
        std::fs::write(&m, "{}").unwrap();
        assert!(existing_install(&data), "services manifest");
        assert!(default_for(true));
    }

    thread_local! {
        /// How often this thread asked a disk whether a folder is gone.
        pub(super) static LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A site on a network share that is off: the question can take a minute, and the thread that
    /// waits for the answer must not be one the window's requests run on.
    #[tokio::test]
    async fn the_scan_asks_the_disk_on_another_thread() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        std::fs::remove_dir_all(&shop).unwrap();
        std::fs::create_dir_all(dir.join("blog")).unwrap();
        // One thread runs this whole test and the engine's async code with it.
        let before = LOOKS.get();
        e.scan_and_park(&dir).await;
        assert_eq!(LOOKS.get(), before, "the disk was asked on the runtime's own thread");
        assert!(site_list(&e).iter().any(|(n, ..)| n == "blog"));
    }

    /// An engine with auto-park on and its projects folder "watched" (no watcher: the tests send
    /// the events themselves), and one parked site `shop` with a note.
    async fn parked_shop(tmp: &Path) -> (Arc<Engine>, PathBuf, PathBuf) {
        let e = crate::test_engine::engine(tmp);
        e.config
            .update(|c| {
                c.general.insert("auto_park".into(), Value::Bool(true));
                Ok(())
            })
            .unwrap();
        let dir = e.project_roots().0;
        let shop = dir.join("shop");
        std::fs::create_dir_all(&shop).unwrap();
        e.parker.roots.lock().unwrap().insert(crate::settings::project_roots::key(&dir), folder_id(&dir));
        e.scan_and_park(&dir).await;
        e.config
            .update_site("shop", |s| {
                s.notes = Some("the till".into());
                Ok(())
            })
            .unwrap();
        (e, dir, shop)
    }

    fn site_list(e: &Engine) -> Vec<(String, PathBuf, Option<String>)> {
        e.config.get().sites.iter().map(|s| (s.name.clone(), s.root.clone(), s.notes.clone())).collect()
    }

    /// `rm -rf shop && git clone blog`: ext4, xfs and btrfs give `blog` the file number `shop` had.
    #[tokio::test]
    async fn a_reused_file_number_is_not_a_rename() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        let blog = dir.join("blog");
        std::fs::rename(&shop, &blog).unwrap();
        let sites = e.config.get().sites.clone();
        let mut folders = e.parker.folders.lock().unwrap().clone();
        assert_eq!(site_renamed_to(&blog, &sites, &folders).as_deref(), Some("shop"), "the same folder");
        folders.get_mut("shop").unwrap().1.as_mut().unwrap().born_ns += 1;
        assert_eq!(site_renamed_to(&blog, &sites, &folders), None, "same number, another creation time");
        let root = folder_id(&dir);
        assert_eq!(judge_gone(&sites[0], &dir, root, std::slice::from_ref(&dir), &folders), Gone::Remove);
        // Nor is a second folder next to a site that is still there.
        std::fs::create_dir_all(&shop).unwrap();
        let folders = e.parker.folders.lock().unwrap().clone();
        assert_eq!(site_renamed_to(&blog, &sites, &folders), None);
    }

    /// The two events of a rename, one right behind the other: the site follows, `remove_site`
    /// never ran (its note would be gone).
    #[tokio::test]
    async fn the_wait_does_not_hold_the_event_loop() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        let moved = dir.join("shop-v2");
        std::fs::rename(&shop, &moved).unwrap();
        e.on_folder_event(shop, dir.clone());
        e.on_folder_event(moved.clone(), dir);
        let follows = vec![("shop".to_string(), moved, Some("the till".to_string()))];
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while site_list(&e) != follows && std::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(GONE + SETTLE).await;
        assert_eq!(site_list(&e), follows);
    }

    /// An unplugged drive, a mount point left empty, a folder that is only hidden now: the site
    /// stays. A folder that is really gone takes it along.
    #[tokio::test]
    async fn a_missing_projects_folder_removes_nothing() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        let (before, away) = (site_list(&e), t.path().join("unplugged"));
        std::fs::rename(&dir, &away).unwrap();
        e.unpark_folder(&shop, &dir).await;
        assert_eq!(site_list(&e), before, "no projects folder");
        std::fs::create_dir_all(&dir).unwrap();
        e.unpark_folder(&shop, &dir).await;
        assert_eq!(site_list(&e), before, "another, empty folder in its place");
        std::fs::remove_dir(&dir).unwrap();
        std::fs::rename(&away, &dir).unwrap();
        e.unpark_folder(&shop, &dir).await;
        assert_eq!(site_list(&e), before, "back again");
        std::fs::rename(&shop, dir.join(".shop")).unwrap();
        e.unpark_folder(&shop, &dir).await;
        assert_eq!(site_list(&e), before, "hidden, not gone");
        std::fs::remove_dir_all(dir.join(".shop")).unwrap();
        e.parker.roots.lock().unwrap().clear();
        e.unpark_folder(&shop, &dir).await;
        assert_eq!(site_list(&e), before, "a folder that is not watched proves nothing");
        e.parker.roots.lock().unwrap().insert(crate::settings::project_roots::key(&dir), folder_id(&dir));
        e.unpark_folder(&shop, &dir).await;
        assert_eq!(site_list(&e), vec![], "deleted");
    }

    /// The auto-park messages the window got so far.
    fn messages(rx: &mut tokio::sync::broadcast::Receiver<Event>) -> Vec<Value> {
        let mut out = vec![];
        loop {
            match rx.try_recv() {
                Ok(Event::Warning(w)) if w["source"] == "auto-park" => out.push(w),
                Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(_) => return out,
            }
        }
    }

    /// Branch sites live in `<site>/.worktrees/<slug>`, and a part of a project can be a site too.
    #[tokio::test]
    async fn a_renamed_project_takes_the_sites_inside_it_along() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        let git = crate::sites::git::exe(&e.data).unwrap();
        let run = |root: &Path, args: &[&str]| {
            let (ok, out) = crate::sites::git::run(&git, root, args);
            assert!(ok, "git {args:?}: {out}");
            out
        };
        std::fs::create_dir_all(shop.join("api")).unwrap();
        std::fs::write(shop.join("index.html"), "x").unwrap();
        run(&shop, &["init", "-q"]);
        run(&shop, &["add", "index.html"]);
        run(&shop, &["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "one"]);
        run(&shop, &["worktree", "add", "-q", ".worktrees/fix", "-b", "fix"]);
        let near = dir.join("shop-2");
        std::fs::create_dir_all(&near).unwrap();
        for (name, root) in [("shop-fix", shop.join(".worktrees").join("fix")), ("shop-api", shop.join("api")), ("near", near.clone())] {
            e.config.add_site(Site { name: name.into(), root, notes: Some(name.into()), ..Default::default() }).unwrap();
        }
        let mut rx = e.subscribe();
        let moved = dir.join("shop-v2");
        std::fs::rename(&shop, &moved).unwrap();
        e.unpark_folder(&shop, &dir).await;
        let fix = moved.join(".worktrees").join("fix");
        let note = |s: &str| Some(s.to_string());
        let mut sites = site_list(&e);
        sites.sort();
        assert_eq!(sites, vec![("near".into(), near, note("near")), ("shop".into(), moved.clone(), note("the till")), ("shop-api".into(), moved.join("api"), note("shop-api")), ("shop-fix".into(), fix.clone(), note("shop-fix"))]);
        run(&fix, &["status"]);
        assert!(!run(&moved, &["worktree", "list", "--porcelain"]).contains("prunable"));
        let said = messages(&mut rx);
        assert_eq!(said.len(), 1, "one message for the whole project: {said:?}");
        assert_eq!((said[0]["key"].as_str(), said[0]["tone"].as_str()), (Some("sites.parked.renamed"), Some("info")));
    }

    /// nginx can't take a `$` in a path: the user is told, once, and the settings stay.
    #[tokio::test]
    async fn a_site_that_cannot_follow_its_folder_says_so_once() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        let (before, mut rx) = (site_list(&e), e.subscribe());
        std::fs::rename(&shop, dir.join("shop$v2")).unwrap();
        e.unpark_folder(&shop, &dir).await;
        e.park_folder(&dir.join("shop$v2"), &dir).await;
        e.scan_and_park(&dir).await;
        assert_eq!(site_list(&e), before, "no second site, nothing lost");
        let said = messages(&mut rx);
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!((said[0]["key"].as_str(), said[0]["params"]["name"].as_str(), said[0]["params"]["path"].as_str()), (Some("sites.parked.renameFailed"), Some("shop"), Some("shop$v2")));
        assert!(said[0]["params"]["error"].as_str().is_some_and(|e| !e.is_empty()) && said[0]["tone"].is_null(), "{said:?}");
        std::fs::rename(dir.join("shop$v2"), dir.join("shop-v2")).unwrap();
        e.park_folder(&dir.join("shop-v2"), &dir).await;
        assert_eq!(site_list(&e), vec![("shop".to_string(), dir.join("shop-v2"), Some("the till".to_string()))]);
        assert_eq!(messages(&mut rx).len(), 1, "and that it worked now");
    }

    #[tokio::test]
    async fn a_project_moved_to_another_projects_folder_keeps_its_site() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        let work = t.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        e.config
            .update(|c| {
                c.extra_project_dirs = vec![work.clone()];
                Ok(())
            })
            .unwrap();
        std::fs::rename(&shop, work.join("shop")).unwrap();
        e.unpark_folder(&shop, &dir).await;
        assert_eq!(site_list(&e), vec![("shop".to_string(), work.join("shop"), Some("the till".to_string()))]);
    }

    /// `shop` to `Shop`: on Windows and macOS both names are the folder, on Linux only the new one.
    #[tokio::test]
    async fn a_rename_that_only_changes_the_case_keeps_the_site() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, shop) = parked_shop(t.path()).await;
        let big = dir.join("Shop");
        std::fs::rename(&shop, &big).unwrap();
        if shop.exists() {
            e.park_folder(&shop, &dir).await;
        } else {
            e.unpark_folder(&shop, &dir).await;
        }
        e.park_folder(&big, &dir).await;
        let sites = site_list(&e);
        assert_eq!((sites.len(), sites[0].0.as_str(), sites[0].2.as_deref()), (1, "shop", Some("the till")));
        assert!(same_folder(&sites[0].1, &big), "{sites:?}");
    }

    /// "Not started" goes when the user sets the site up, and comes back when the web server
    /// refuses the config: nothing of it ran.
    #[tokio::test]
    async fn the_mark_goes_only_with_a_change_that_worked() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, _) = parked_shop(t.path()).await;
        let vite = dir.join("vite");
        std::fs::create_dir_all(&vite).unwrap();
        std::fs::write(vite.join("vite.config.js"), "").unwrap();
        std::fs::write(vite.join("package.json"), "{}").unwrap();
        let add = |name: &str, site: Site| e.config.add_site(Site { name: name.into(), not_started: true, ..site }).unwrap();
        add("vite", Site { root: vite, ..Default::default() });
        std::fs::create_dir_all(dir.join("proxy")).unwrap();
        add("proxy", Site { root: dir.join("proxy"), proxy_port: Some(4001), ..Default::default() });
        let marked = |name: &str| e.config.get().sites.iter().find(|s| s.name == name).unwrap().not_started;
        // Another site's sleep page can't be written: every config is refused.
        let blocked = e.data.root().join("generated/sleep/shop/local.html");
        std::fs::create_dir_all(&blocked).unwrap();
        e.config
            .update_site("shop", |s| {
                s.asleep = true;
                Ok(())
            })
            .unwrap();
        let start = serde_json::json!({ "enabled": true, "mode": "dev" });
        assert!(e.set_dev_server_patch("vite", start.as_object().unwrap()).await.is_err());
        assert!(marked("vite"), "Start");
        assert!(e.set_dev_server_patch("vite", serde_json::json!({ "mode": "dev" }).as_object().unwrap()).await.is_err());
        assert!(marked("vite"), "the mode in Site → Run");
        assert!(e.set_serve_mode("vite", "dev").await.is_err());
        assert!(marked("vite"), "serve mode");
        assert!(e.set_site_proxy_port("proxy", 4002).await.is_err());
        assert!(marked("proxy"), "proxy port");
        std::fs::remove_dir_all(&blocked).unwrap();
        e.set_serve_mode("vite", "dev").await.unwrap();
        e.set_site_proxy_port("proxy", 4002).await.unwrap();
        assert!(!marked("vite") && !marked("proxy"));
    }

    /// Production for every Node site: one whose build fails is named with its log and keeps
    /// running in development, also though the default is production from now on.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_build_is_reported_and_its_site_stays_in_development() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, _) = parked_shop(t.path()).await;
        for (name, scripts) in [("bad", r#"{ "build": "exit 3" }"#), ("good", "{}")] {
            let root = dir.join(name);
            std::fs::create_dir_all(root.join("node_modules")).unwrap();
            std::fs::write(root.join("vite.config.js"), "").unwrap();
            std::fs::write(root.join("package.json"), format!(r#"{{ "scripts": {scripts} }}"#)).unwrap();
            e.config.add_site(Site { name: name.into(), root, ..Default::default() }).unwrap();
        }
        let out = e.set_all_serve_mode("prod").await.unwrap();
        let mode = |list: &serde_json::Value, name: &str| list.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap()["serveMode"].clone();
        assert_eq!((mode(&out["sites"], "bad"), mode(&out["sites"], "good")), ("dev".into(), "prod".into()));
        let failed = out["buildFailed"].as_array().unwrap();
        assert_eq!((failed.len(), &failed[0]["site"]), (1, &"bad".into()));
        let log = failed[0]["log"].as_str().unwrap();
        assert!(Path::new(log).is_file(), "{log}");
        assert!(failed[0]["error"].as_str().unwrap().contains(log), "{failed:?}");
        assert_eq!(e.set_all_serve_mode("dev").await.unwrap()["buildFailed"], serde_json::json!([]));
    }

    /// A parked server project whose dev server never ran has no port to serve production on.
    #[tokio::test(flavor = "multi_thread")]
    async fn production_gives_a_server_that_never_ran_a_port() {
        let t = tempfile::tempdir().unwrap();
        let (e, dir, _) = parked_shop(t.path()).await;
        let root = dir.join("api");
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("package.json"), r#"{ "dependencies": { "express": "4" } }"#).unwrap();
        e.config.add_site(Site { root, ..parked_site("api".into(), dir.join("api")) }).unwrap();
        let api = || e.config.get().sites.iter().find(|s| s.name == "api").cloned().unwrap();
        assert!(crate::services::not_ready_page::never_started(&api()) && api().framework() == "node", "{}", api().framework());
        e.set_serve_mode("api", "prod").await.unwrap();
        assert!(!api().not_started && crate::sites::prod_serve::server_port(&api()).is_some());
    }

    #[test]
    fn direct_children_only_and_never_hidden_or_files() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        std::fs::create_dir_all(dir.join("shop/inner")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert!(is_direct_child(&dir.join("shop"), dir));
        assert!(!is_direct_child(&dir.join("shop/inner"), dir));
        assert!(!is_direct_child(&dir.join(".git"), dir));
        assert!(!is_direct_child(&dir.join("notes.txt"), dir));
        assert!(!is_direct_child(&dir.join("gone"), dir));
    }
}
