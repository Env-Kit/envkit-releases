//! "Delete site completely" (Electron's site-delete.ts, #116), the pure half: what a delete
//! WOULD remove, and the folders a delete must never reach (a drive root, the home folder, a
//! projects root or the data dir, or any folder that contains one of those).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use envkit_platform::Platform;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::settings::config::Site;
use crate::settings::project_roots::same_or_nested;
use crate::base::sync::Lock;

/// Why `root` must not be deleted, or None for an ordinary project folder. The site may live
/// INSIDE a protected root, never equal or contain one.
pub fn root_blocker(root: &Path, protected: &[PathBuf], home: Option<&Path>) -> Option<&'static str> {
    let text = root.to_string_lossy();
    if text.trim().is_empty() {
        return Some("empty");
    }
    let resolved = std::path::absolute(text.trim()).unwrap_or_else(|_| root.to_path_buf());
    if resolved.parent().is_none() || crate::settings::site_root::is_disk(&resolved) {
        return Some("filesystem-root");
    }
    if home.is_some_and(|h| !h.as_os_str().is_empty() && same_or_nested(h, &resolved)) {
        return Some("home");
    }
    if protected.iter().any(|p| !p.as_os_str().is_empty() && same_or_nested(p, &resolved)) {
        return Some("protected");
    }
    if crate::settings::site_root::is_system(&resolved, home.unwrap_or(Path::new(""))) {
        return Some("system");
    }
    None
}

/// The plan: the folder, whether it may go, and the database its own config names by key
/// (never a `DATABASE_URL`: a stock Symfony `.env` names an `app` database that may be unrelated).
pub fn plan(name: &str, root: &Path, protected: &[PathBuf], home: Option<&Path>) -> Value {
    let exists = !root.as_os_str().is_empty() && root.exists();
    let databases: Vec<Value> = if exists {
        crate::sites::doctor::site_database_without_url(root).map(|(engine, db, _)| json!({ "engine": engine, "name": db })).into_iter().collect()
    } else {
        vec![]
    };
    json!({ "name": name, "root": root, "rootExists": exists, "rootBlocker": root_blocker(root, protected, home), "databases": databases })
}

/// The refusal for a blocked folder, in Electron's words.
pub fn refusal(root: &str, blocker: &str) -> String {
    let why = match blocker {
        "protected" => "it is (or contains) a projects folder or the EnvKit data folder.",
        "home" => "it is (or contains) your home folder.",
        "filesystem-root" => "it is a drive root.",
        "system" => "it is a system folder.",
        _ => "the site has no folder.",
    };
    format!("Refusing to delete \"{root}\": {why}")
}

/// The refusal for a folder with another site's files in it.
pub fn in_use_refusal(root: &str, name: &str, user: &str, user_root: &str) -> String {
    format!("Refusing to delete \"{root}\": the site \"{user}\" uses files in it ({user_root}). Remove \"{user}\" first, or delete \"{name}\" without its files.")
}

/// Paths with their links resolved, each read once.
#[derive(Default)]
pub struct RealPaths(HashMap<PathBuf, PathBuf>);

impl RealPaths {
    /// Reads `root` and the folders of `sites` now, so that later questions about them don't.
    pub fn learn(&mut self, root: &Path, sites: &[Site]) {
        std::iter::once(root).chain(sites.iter().map(|s| s.root.as_path())).filter(|p| !p.as_os_str().is_empty()).for_each(|p| {
            self.of(p);
        });
    }

    fn of(&mut self, p: &Path) -> PathBuf {
        self.0.entry(p.to_path_buf()).or_insert_with(|| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())).clone()
    }

    /// `child` is `parent` or inside it, as written or with links resolved.
    fn within(&mut self, child: &Path, parent: &Path) -> bool {
        same_or_nested(child, parent) || same_or_nested(&self.of(child), &self.of(parent))
    }

    /// The same folder, or one inside the other.
    pub fn related(&mut self, a: &Path, b: &Path) -> bool {
        self.within(a, b) || self.within(b, a)
    }
}

/// Whether a site's folder is `root` or lies in it.
pub fn holds_a_site(root: &Path, sites: &[Site], real: &mut RealPaths) -> bool {
    sites.iter().any(|s| !s.root.as_os_str().is_empty() && real.within(&s.root, root))
}

/// The folders of the `sites` that `root` lies inside.
pub fn enclosing(root: &Path, sites: &[Site], real: &mut RealPaths) -> Vec<PathBuf> {
    sites.iter().map(|s| &s.root).filter(|r| !r.as_os_str().is_empty() && real.within(root, r) && !real.within(r, root)).cloned().collect()
}

/// The site that would lose files if `root` were deleted: its folder is `root`, is inside it, or
/// holds it. `known` ([`enclosing`] when the delete began) are no obstacle: a worktree site always
/// lies in its parent site's folder.
pub fn site_using<'a>(root: &Path, sites: &'a [Site], known: &[PathBuf], real: &mut RealPaths) -> Option<&'a Site> {
    sites.iter().filter(|s| !s.root.as_os_str().is_empty()).find(|s| real.within(&s.root, root) || (real.within(root, &s.root) && !known.contains(&s.root)))
}

const ASIDE: &str = ".envkit-deleting-";

/// Milliseconds since 1970, which end a set-aside folder's name.
pub fn stamp() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// What stays in a site's place once [`empty_out`] took its files away.
#[derive(Debug, PartialEq)]
pub enum Left {
    Nothing,
    /// Only the folder, without files: a program has it (or an empty folder in it) open.
    Held(EmptyFolder),
    /// Only the folder, without files, and the OS refuses to remove it for another reason.
    Refused(String),
    /// Files that could not be moved (the first ones, at most [`NAMED_FILES`]).
    Files(Vec<PathBuf>),
}

/// How many files left behind are looked up: enough to find the program that holds them.
const NAMED_FILES: usize = 50;

/// The name a site's folder gets while it waits to be deleted.
fn aside_name(root: &Path) -> String {
    format!(".{}{ASIDE}{}", root.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), stamp())
}

/// Takes the folder out of its place without deleting anything yet, in one step whatever its
/// size: renamed to a hidden sibling, which is the folder to delete. The error when it can't be
/// (Windows: a program has something in it open), for [`empty_out`].
pub fn rename_aside(root: &Path) -> Result<PathBuf, std::io::Error> {
    let hidden = root.with_file_name(aside_name(root));
    match std::fs::rename(root, &hidden) {
        Err(_) if root.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) => Ok(hidden),
        done => done.map(|()| hidden),
    }
}

/// For a folder that can't be renamed (`refused`): its contents move over one by one and only
/// what is held stays; never those of a folder that is itself a link. Tried for a moment: a dev
/// server that was just stopped lets go of its folder a little later. Returns the folder to
/// delete and what is left in the old place; an error when nothing could be moved at all.
pub fn empty_out(root: &Path, refused: std::io::Error) -> Result<(PathBuf, Left), String> {
    if root.is_symlink() {
        return Err(refused.to_string());
    }
    let name = aside_name(root);
    let beside = root.with_file_name(&name);
    if std::fs::create_dir(&beside).is_ok() {
        let begun = std::time::Instant::now();
        let mut left = Left::Nothing;
        for wait in [0, 200, 300, 500] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            move_out(root, &beside);
            left = what_is_left(root);
            if matches!(left, Left::Nothing | Left::Refused(_)) || begun.elapsed().as_secs() >= 2 {
                break;
            }
        }
        return Ok((beside, left));
    }
    // Nothing may be made next to it (no right to change the folder around it): inside it then,
    // which leaves the folder itself.
    let inside = root.join(&name);
    std::fs::create_dir(&inside).map_err(|e| e.to_string())?;
    move_out(root, &inside);
    let mut found = Found::default();
    look(root, &inside, &mut found);
    Ok((inside, if found.files.is_empty() { Left::Refused(refused.to_string()) } else { Left::Files(found.files) }))
}

/// Moves everything that can move from `from` into `to`. A link moves or stays as a link, never
/// followed. `to` may lie in `from`, which then stays.
fn move_out(from: &Path, to: &Path) {
    let entries: Vec<_> = std::fs::read_dir(from).map(|d| d.flatten().collect()).unwrap_or_default();
    for e in entries.into_iter().filter(|e| e.path() != to) {
        let dest = to.join(e.file_name());
        let made = || std::fs::create_dir(&dest).is_ok() || dest.symlink_metadata().is_ok_and(|m| m.is_dir());
        if std::fs::rename(e.path(), &dest).is_err() && e.file_type().is_ok_and(|t| t.is_dir()) && made() {
            move_out(&e.path(), &dest);
        }
    }
    let _ = std::fs::remove_dir(from);
}

fn what_is_left(root: &Path) -> Left {
    if !root.exists() {
        return Left::Nothing;
    }
    let mut found = Found::default();
    look(root, Path::new(""), &mut found);
    if !found.files.is_empty() {
        return Left::Files(found.files);
    }
    let folder = EmptyFolder { root: root.to_path_buf(), dirs: found.dirs };
    match folder.remove() {
        Removal::Gone => Left::Nothing,
        Removal::Held => Left::Held(folder),
        Removal::Changed => Left::Files(vec![]),
        Removal::Refused(why) => Left::Refused(why),
    }
}

/// What a folder holds: its files (links count as files, and so does a folder that can't be
/// read), and its folders, the innermost first.
#[derive(Default)]
struct Found {
    files: Vec<PathBuf>,
    dirs: Vec<EmptyDir>,
}

/// Looks through `dir`, but not `skip`.
fn look(dir: &Path, skip: &Path, found: &mut Found) {
    let Ok(entries) = std::fs::read_dir(dir) else { return found.files.push(dir.to_path_buf()) };
    for e in entries.flatten().filter(|e| e.path() != skip) {
        if found.files.len() >= NAMED_FILES {
            return;
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            look(&e.path(), skip, found);
        } else {
            found.files.push(e.path());
        }
    }
    found.dirs.push(EmptyDir { path: dir.to_path_buf(), made: made(dir) });
}

/// When a folder was made, in nanoseconds: one made again in the same place is another folder.
fn made(dir: &Path) -> Option<u64> {
    let t = dir.symlink_metadata().ok()?.created().ok()?;
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_nanos() as u64)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct EmptyDir {
    path: PathBuf,
    made: Option<u64>,
}

/// A deleted site's folder that stayed without files: exactly these folders, the innermost first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmptyFolder {
    pub root: PathBuf,
    dirs: Vec<EmptyDir>,
}

#[derive(Debug, PartialEq)]
pub enum Removal {
    Gone,
    /// Still open in a program.
    Held,
    /// No longer the folder that was left: something is in it, or it was made anew.
    Changed,
    Refused(String),
}

impl EmptyFolder {
    /// The programs that keep it: those with one of its folders open.
    pub fn programs(&self, platform: &dyn Platform) -> Vec<String> {
        programs_using(platform, self.dirs.iter().map(|d| &d.path))
    }

    /// `root` as it is now.
    #[cfg(test)]
    pub fn seen(root: &Path) -> Self {
        let mut found = Found::default();
        look(root, Path::new(""), &mut found);
        EmptyFolder { root: root.to_path_buf(), dirs: found.dirs }
    }

    /// Removes the folders that were left, each only while it is empty: whatever was put there
    /// since stays, and so does a folder made anew.
    pub fn remove(&self) -> Removal {
        let mut held = false;
        for d in &self.dirs {
            match d.path.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(m) if m.is_dir() && made(&d.path) == d.made => {}
                _ => return Removal::Changed,
            }
            match std::fs::remove_dir(&d.path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) if cfg!(windows) && e.raw_os_error() == Some(SHARING_VIOLATION) => held = true,
                // Not empty because of a folder in it that is held.
                Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty && held => {}
                Err(e) if e.kind() == std::io::ErrorKind::DirectoryNotEmpty => return Removal::Changed,
                Err(e) => return Removal::Refused(e.to_string()),
            }
        }
        if held {
            Removal::Held
        } else {
            Removal::Gone
        }
    }
}

/// Windows: another program has it open.
const SHARING_VIOLATION: i32 = 32;

/// The programs that have one of `paths` open, by name ("node.exe"), each once. An empty list
/// means "not known".
pub fn programs_using<'a>(platform: &dyn Platform, paths: impl IntoIterator<Item = &'a PathBuf>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for pid in paths.into_iter().take(NAMED_FILES).flat_map(|p| platform.path_users(p)) {
        if let Some(name) = platform.process_exe(pid).ok().flatten().and_then(|exe| Some(exe.file_name()?.to_string_lossy().into_owned())) {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// Deletes a folder that was set aside: everything that can go, also when some of it can't (a
/// program still running from there). The files that stayed, none when it is gone.
pub fn delete_aside(hidden: &Path) -> Vec<PathBuf> {
    if std::fs::remove_dir_all(hidden).is_ok() || !hidden.exists() {
        return vec![];
    }
    let mut kept = vec![];
    delete_rest(hidden, &mut kept);
    kept
}

fn delete_rest(dir: &Path, kept: &mut Vec<PathBuf>) {
    let before = kept.len();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, kind) = (e.path(), e.file_type());
        if kind.as_ref().is_ok_and(|t| t.is_dir()) {
            delete_rest(&path, kept);
        } else if std::fs::remove_file(&path).is_err() && std::fs::remove_dir(&path).is_err() {
            // (A link to a folder is removed as a folder on Windows.)
            kept.push(path);
        }
    }
    if std::fs::remove_dir(dir).is_err() && kept.len() == before && dir.exists() {
        kept.push(dir.to_path_buf());
    }
}

/// [`delete_aside`], a few times over about two seconds while something stays: a dev server that
/// was just stopped lets go of its files a moment later.
pub fn delete_aside_patiently(hidden: &Path) -> Vec<PathBuf> {
    let mut kept = delete_aside(hidden);
    for wait in [300, 600, 1200] {
        if kept.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(wait));
        kept = delete_aside(hidden);
    }
    kept
}

/// Something a delete could not do: a code with its params for the window, which has the sentence
/// in the user's language, and the same in English for an AI client or a script.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    pub code: &'static str,
    pub params: Value,
    pub message: String,
}

impl Problem {
    pub fn new(code: &'static str, params: Value, message: String) -> Self {
        Problem { code, params, message }
    }

    /// The empty folder `root` stays because `programs` (none: not known) have it open.
    pub fn empty_folder(root: &Path, programs: &[String]) -> Self {
        let by = if programs.is_empty() { "a program".to_string() } else { programs.join(", ") };
        let message = format!("Only the empty folder {} is left: it is still open in {by}. EnvKit removes it once it is closed there.", root.display());
        Problem::new("emptyFolder", json!({ "path": root, "programs": programs }), message)
    }

    pub fn empty_folder_refused(root: &Path, why: &str) -> Self {
        Problem::new("emptyFolderRefused", json!({ "path": root }), format!("The empty folder {} could not be removed: {why}. Delete it by hand.", root.display()))
    }

    /// Files in `root` that could not be moved: `programs` have them open (none: not known why).
    pub fn files_held(root: &Path, programs: &[String]) -> Self {
        let message = if programs.is_empty() {
            format!("Some files in {} could not be deleted (perhaps open in a program). Delete the folder by hand.", root.display())
        } else {
            format!("Some files in {} are open in {} and were not deleted. Close them there, then delete the folder by hand.", root.display(), programs.join(", "))
        };
        Problem::new("filesHeld", json!({ "path": root, "programs": programs }), message)
    }

    pub fn files_kept(root: &Path, why: &str) -> Self {
        Problem::new("filesKept", json!({ "path": root }), format!("The files in {} were not deleted: {why}. Delete the folder by hand.", root.display()))
    }

    pub fn folder_used(root: &Path, site: &str, site_root: &Path) -> Self {
        let message = format!("The files in {} were kept: the site \"{site}\" uses them ({}).", root.display(), site_root.display());
        Problem::new("folderUsed", json!({ "path": root, "site": site }), message)
    }

    /// Files of the site `name`, already taken out of its folder, that can't be deleted yet.
    pub fn files_aside(name: &str, hidden: &Path, programs: &[String]) -> Self {
        let by = if programs.is_empty() { "still in use".to_string() } else { format!("still open in {}", programs.join(", ")) };
        let message = format!("Some files of {name} are {by} and wait in {}. EnvKit deletes them once they are closed.", hidden.display());
        Problem::new("filesAside", json!({ "name": name, "path": hidden, "programs": programs }), message)
    }
}

/// What deletes still have to remove, `<data>/site-deletes.json`: the background tries and the
/// next launch finish it. Kept because a folder outside the projects folders is found nowhere else.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pending {
    /// Folders set aside, to be deleted with everything in them.
    pub aside: Vec<PathBuf>,
    /// Empty folders a program had open.
    pub empty: Vec<EmptyFolder>,
}

impl Pending {
    pub fn load(file: &Path) -> Pending {
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Changes the file; it is there only while something is pending.
    pub fn update(file: &Path, change: impl FnOnce(&mut Pending)) {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.guard();
        let before: Pending = match crate::base::atomic::read_json_to_change(file) {
            Ok(p) => p,
            Err(e) => return tracing::warn!("{e}"),
        };
        let mut now = before.clone();
        change(&mut now);
        if now == before {
            return;
        }
        let saved = if now == Pending::default() {
            std::fs::remove_file(file)
        } else {
            serde_json::to_vec_pretty(&now).map_err(std::io::Error::other).and_then(|b| crate::base::atomic::write_atomic(file, &b))
        };
        if let Err(e) = saved {
            tracing::warn!("{}: {e}", file.display());
        }
    }
}

/// Deletes the folders of `aside` (the pending file) that a delete set aside before `launched`:
/// only a real folder with exactly such a name. Returns those that are gone.
pub fn sweep_pending(aside: &[PathBuf], launched: u128) -> Vec<PathBuf> {
    let ours = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| set_aside_before(n, launched));
    let gone = |p: &PathBuf| match p.symlink_metadata() {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(m) => m.is_dir() && delete_aside(p).is_empty(),
    };
    aside.iter().filter(|p| ours(p) && gone(p)).cloned().collect()
}

/// Deletes what a delete set aside before `launched` in one of `dirs` and a quit or a crash kept
/// from being deleted: only a real folder, directly in there, with exactly such a name.
pub fn sweep(dirs: &[PathBuf], launched: u128) {
    for dir in dirs.iter().filter(|d| !d.is_symlink()) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_str().is_some_and(|n| set_aside_before(n, launched)) {
                let done = delete_aside(&e.path()).is_empty();
                tracing::info!("site delete cut short earlier: {} {}", e.path().display(), if done { "deleted" } else { "could not be deleted" });
            }
        }
    }
}

fn set_aside_before(name: &str, launched: u128) -> bool {
    let Some((site, stamp)) = name.strip_prefix('.').and_then(|n| n.rsplit_once(ASIDE)) else { return false };
    !site.is_empty() && stamp.len() == 13 && stamp.bytes().all(|b| b.is_ascii_digit()) && stamp.parse::<u128>().is_ok_and(|s| s < launched)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Another program has the list open for a moment: the folders in it are still to be deleted.
    #[cfg(windows)]
    #[test]
    fn unreadable_for_a_moment_list_keeps_what_is_pending() {
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("site-deletes.json");
        Pending::update(&file, |p| p.aside.push("D:/first".into()));
        let held = crate::base::atomic::test_files::hold_for_a_moment(&file);
        Pending::update(&file, |p| p.aside.push("D:/second".into()));
        held.join().unwrap();
        assert_eq!(Pending::load(&file).aside, [PathBuf::from("D:/first"), PathBuf::from("D:/second")]);
    }

    /// A whole set-aside, as the engine does it in two steps.
    fn set_aside(root: &Path) -> Result<(PathBuf, Left), String> {
        rename_aside(root).map(|hidden| (hidden, Left::Nothing)).or_else(|refused| empty_out(root, refused))
    }

    #[test]
    fn blockers_and_plans() {
        let d = tempfile::tempdir().unwrap();
        let (home, projects, data) = (d.path().join("home"), d.path().join("home").join("Sites"), d.path().join("data"));
        let protected = vec![projects.clone(), data.clone()];
        let b = |p: &Path| root_blocker(p, &protected, Some(&home));
        assert_eq!(b(Path::new("")), Some("empty"));
        assert_eq!(b(Path::new(if cfg!(windows) { "C:\\" } else { "/" })), Some("filesystem-root"));
        assert_eq!(b(&home), Some("home"));
        assert_eq!(b(d.path()), Some("home"), "a folder holding home");
        assert_eq!(b(&projects), Some("protected"));
        #[cfg(windows)]
        {
            let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            assert_eq!((b(&windows), b(&windows.join("System32"))), (Some("system"), Some("system")));
        }
        #[cfg(not(windows))]
        // Not /var: on macOS the temp folder with this test's home is in it, so it answers "home".
        assert_eq!((b(Path::new("/etc")), b(Path::new("/usr/lib/x")), b(Path::new("/opt"))), (Some("system"), Some("system"), Some("system")));
        assert_eq!(b(&home.join(".ssh")), Some("system"));
        assert_eq!(b(&data.join("..").join("data")), Some("protected"));
        assert_eq!(b(&projects.join("blog")), None);
        assert_eq!(b(&d.path().join("elsewhere")), None);

        let site = projects.join("blog");
        std::fs::create_dir_all(&site).unwrap();
        std::fs::write(site.join(".env"), "DB_CONNECTION=pgsql\nDB_DATABASE=blog_db\n").unwrap();
        let p = plan("blog", &site, &protected, Some(&home));
        assert_eq!((p["rootExists"].clone(), p["rootBlocker"].clone(), p["databases"].clone()), (json!(true), Value::Null, json!([{ "engine": "postgres", "name": "blog_db" }])));
        assert_eq!(plan("gone", &projects.join("gone"), &protected, Some(&home))["databases"], json!([]));
        // A database named only by DATABASE_URL (Symfony's stock `app`) is never offered for dropping.
        let symfony = projects.join("shop");
        std::fs::create_dir_all(&symfony).unwrap();
        std::fs::write(symfony.join(".env"), "DATABASE_URL=\"postgresql://app:!ChangeMe!@127.0.0.1:5432/app?serverVersion=16\"\n").unwrap();
        std::fs::write(symfony.join(".env.local"), "DATABASE_URL=mysql://root@127.0.0.1:3306/shop\n").unwrap();
        assert_eq!(plan("shop", &symfony, &protected, Some(&home))["databases"], json!([]));
        for root in [&symfony, &site] {
            let (hidden, left) = set_aside(root).unwrap();
            assert!(left == Left::Nothing && !root.exists() && delete_aside(&hidden).is_empty());
        }
        assert!(!site.exists());
        assert_eq!(std::fs::read_dir(&projects).unwrap().count(), 0, "no hidden leftover");
        assert_eq!(refusal("/x", "home"), "Refusing to delete \"/x\": it is (or contains) your home folder.");
    }

    #[test]
    fn a_site_in_the_folder_or_around_it_is_using_it() {
        let d = tempfile::tempdir().unwrap();
        let shop = d.path().join("shop");
        std::fs::create_dir_all(shop.join("admin")).unwrap();
        let using = |root: PathBuf, known: &[PathBuf]| site_using(&shop, &[Site { name: "other".into(), root, ..Default::default() }], known, &mut RealPaths::default()).is_some();
        assert!(using(shop.clone(), &[]));
        assert!(using(shop.join("admin"), &[]));
        assert!(using(d.path().to_path_buf(), &[]));
        assert!(using(d.path().join("x").join("..").join("shop"), &[]));
        assert_eq!(using(d.path().join("SHOP"), &[]), cfg!(windows) || d.path().join("SHOP").exists());
        assert!(!using(d.path().join("shop2"), &[]) && !using(PathBuf::new(), &[]));
        // The parent site was there when the delete began; a site on the folder itself never passes.
        let sites = [Site { root: d.path().to_path_buf(), ..Default::default() }, Site { root: shop.clone(), ..Default::default() }];
        let around = enclosing(&shop, &sites, &mut RealPaths::default());
        assert_eq!(around, [d.path().to_path_buf()]);
        assert!(!using(d.path().to_path_buf(), &around));
        assert!(using(shop.clone(), &around));
        // What was read before the lock isn't read again under it.
        let mut real = RealPaths::default();
        let elsewhere = Site { root: d.path().join("elsewhere"), ..Default::default() };
        real.learn(&shop, std::slice::from_ref(&elsewhere));
        real.0.insert(elsewhere.root.clone(), real.0[&shop].join("admin"));
        assert!(site_using(&shop, &[elsewhere], &[], &mut real).is_some());
    }

    /// A file held without sharing keeps its folder from being renamed: the rest still goes.
    #[cfg(windows)]
    #[test]
    fn a_folder_held_open_keeps_only_what_is_held() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let shop = d.path().join("shop");
        for f in ["vendor/a/b.php", "storage/logs/app.log", "storage/logs/old.log", "index.php"] {
            std::fs::create_dir_all(shop.join(f).parent().unwrap()).unwrap();
            std::fs::write(shop.join(f), "x").unwrap();
        }
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(shop.join("storage/logs/app.log")).unwrap();
        let (hidden, left) = set_aside(&shop).unwrap();
        assert_eq!(left, Left::Files(vec![shop.join("storage").join("logs").join("app.log")]));
        assert!(delete_aside(&hidden).is_empty() && !hidden.exists());
        drop(held);
        assert!(shop.join("storage/logs/app.log").is_file());
        assert!(!shop.join("storage/logs/old.log").exists() && !shop.join("vendor").exists() && !shop.join("index.php").exists());
    }

    /// An empty folder that was left goes only as it was left: never with something new in it,
    /// nor one made anew in its place.
    #[test]
    fn an_empty_folder_that_was_left_goes_only_while_it_is_the_same() {
        let d = tempfile::tempdir().unwrap();
        let shop = d.path().join("shop");
        let left = |file: Option<&str>| {
            std::fs::create_dir_all(shop.join("web/src")).unwrap();
            let mut found = Found::default();
            look(&shop, Path::new(""), &mut found);
            assert!(found.files.is_empty());
            if let Some(f) = file {
                std::fs::write(shop.join(f), "new").unwrap();
            }
            EmptyFolder { root: shop.clone(), dirs: found.dirs }
        };
        assert_eq!(left(Some("web/new.php")).remove(), Removal::Changed);
        assert!(shop.join("web/new.php").is_file());
        std::fs::remove_file(shop.join("web/new.php")).unwrap();
        let folder = left(None);
        // A new folder in it is new content too.
        std::fs::create_dir(shop.join("app")).unwrap();
        assert_eq!(folder.remove(), Removal::Changed);
        assert!(shop.join("app").is_dir());
        std::fs::remove_dir(shop.join("app")).unwrap();
        let mut anew = left(None);
        for dir in &mut anew.dirs {
            dir.made = dir.made.map(|m| m - 1);
        }
        assert_eq!(anew.remove(), if made(&shop).is_some() { Removal::Changed } else { Removal::Gone });
        let folder = left(None);
        let text = serde_json::to_string(&folder).unwrap();
        assert_eq!(serde_json::from_str::<EmptyFolder>(&text).unwrap(), folder);
        assert_eq!(folder.remove(), Removal::Gone);
        assert!(!shop.exists());
        assert_eq!(folder.remove(), Removal::Gone, "already gone");
    }

    /// One file that can't be deleted doesn't keep the rest.
    #[cfg(windows)]
    #[test]
    fn what_can_go_goes_when_one_file_is_held() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let hidden = d.path().join(".shop.envkit-deleting-1766500000000");
        for f in ["a/1.js", "b/held.node", "b/2.js", "c/3.js"] {
            std::fs::create_dir_all(hidden.join(f).parent().unwrap()).unwrap();
            std::fs::write(hidden.join(f), "x").unwrap();
        }
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(hidden.join("b/held.node")).unwrap();
        assert_eq!(delete_aside(&hidden), [hidden.join("b").join("held.node")]);
        assert!(!hidden.join("a").exists() && !hidden.join("b/2.js").exists() && !hidden.join("c").exists());
        drop(held);
        assert!(delete_aside(&hidden).is_empty() && !hidden.exists());
    }

    #[test]
    fn the_pending_file_is_there_only_while_something_is_left() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("site-deletes.json");
        let (ours, other) = (d.path().join(".shop.envkit-deleting-1766500000000"), d.path().join("shop"));
        for dir in [&ours, &other] {
            std::fs::create_dir_all(dir.join("vendor")).unwrap();
        }
        Pending::update(&file, |_| {});
        assert!(!file.exists());
        Pending::update(&file, |p| p.aside = vec![ours.clone(), other.clone()]);
        let pending = Pending::load(&file);
        assert_eq!(pending.aside, [ours.clone(), other.clone()]);
        assert!(sweep_pending(&pending.aside, 1_766_500_000_000).is_empty() && ours.exists(), "set aside since the launch");
        // Only a folder with the name a delete gives, whatever the file says.
        assert_eq!(sweep_pending(&pending.aside, 1_766_500_000_001), std::slice::from_ref(&ours));
        assert!(!ours.exists() && other.join("vendor").is_dir());
        Pending::update(&file, |p| p.aside.clear());
        assert!(!file.exists());
    }

    #[test]
    fn a_folder_that_is_already_gone_is_deleted() {
        let d = tempfile::tempdir().unwrap();
        let (hidden, left) = set_aside(&d.path().join("shop")).unwrap();
        assert!(left == Left::Nothing && delete_aside(&hidden).is_empty(), "{left:?}");
    }

    /// Whether `dir` takes no new entry afterwards (an administrator is refused too on Windows,
    /// root isn't on Linux). Deleting in it stays possible.
    fn lock_folder(dir: &Path) -> bool {
        #[cfg(windows)]
        assert!(std::process::Command::new("icacls").arg(dir).args(["/deny", "*S-1-1-0:(WD,AD)"]).output().unwrap().status.success());
        #[cfg(unix)]
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
        std::fs::create_dir(dir.join("probe")).is_err()
    }

    fn unlock_folder(dir: &Path) {
        #[cfg(windows)]
        std::process::Command::new("icacls").arg(dir).args(["/remove:d", "*S-1-1-0"]).output().unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_folder_in_a_folder_that_takes_nothing_new_is_emptied() {
        let d = tempfile::tempdir().unwrap();
        let (projects, outside) = (d.path().join("projects"), d.path().join("outside"));
        let shop = projects.join("shop");
        std::fs::create_dir_all(shop.join("vendor/a")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        for f in [shop.join("vendor/a/b.php"), shop.join("index.php"), outside.join("photo.jpg")] {
            std::fs::write(f, "x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, shop.join("uploads")).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(shop.join("uploads")).arg(&outside).output().unwrap().status.success());
        if !lock_folder(&projects) {
            crate::test_tools::note("this user may write everywhere");
            return;
        }
        let aside = set_aside(&shop);
        let deleted = aside.as_ref().is_ok_and(|(hidden, _)| delete_aside(hidden).is_empty());
        // Neither the folder nor anything in it takes a new entry: nothing is deleted, and it says so.
        std::fs::write(shop.join("index.php"), "x").unwrap();
        assert!(lock_folder(&shop));
        let refused = set_aside(&shop);
        unlock_folder(&shop);
        unlock_folder(&projects);
        let (_, left) = aside.unwrap();
        assert!(matches!(&left, Left::Refused(why) if !why.is_empty()), "{left:?}");
        assert!(deleted);
        assert_eq!(std::fs::read_dir(&shop).unwrap().count(), 1, "only the index.php written after it");
        assert!(outside.join("photo.jpg").is_file(), "a link's target is never touched");
        assert!(!refused.unwrap_err().is_empty());
    }

    #[test]
    fn the_sweep_deletes_only_folders_a_delete_set_aside() {
        let d = tempfile::tempdir().unwrap();
        let (projects, linked) = (d.path().join("projects"), d.path().join("linked"));
        let ours = [".shop.envkit-deleting-1766500000000", ".my.app.envkit-deleting-1766500000001"];
        let kept = [
            "shop",
            "shop.envkit-deleting-1766500000000",
            "..envkit-deleting-1766500000000",
            ".envkit-deleting-1766500000000",
            ".shop.envkit-deleting-",
            ".shop.envkit-deleting-17665",
            ".shop.envkit-deleting-176650000000x",
            ".shop.envkit-deleting-1766500000000-old",
            // Set aside since the launch: its own delete is at work on it.
            ".shop.envkit-deleting-1766500000002",
            "shop/.shop.envkit-deleting-1766500000000",
        ];
        for f in ours.iter().chain(&kept) {
            std::fs::create_dir_all(projects.join(f)).unwrap();
            std::fs::write(projects.join(f).join("index.php"), "x").unwrap();
        }
        std::fs::write(projects.join(".file.envkit-deleting-1766500000000"), "x").unwrap();
        std::fs::create_dir_all(linked.join(ours[0])).unwrap();
        let link = |to: &Path, at: &Path| {
            #[cfg(unix)]
            std::os::unix::fs::symlink(to, at).unwrap();
            #[cfg(windows)]
            assert!(std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(at).arg(to).output().unwrap().status.success());
        };
        link(&linked, &projects.join(".link.envkit-deleting-1766500000000"));
        link(&linked, &d.path().join("link"));
        sweep(&[projects.clone(), d.path().join("link"), d.path().join("missing")], 1_766_500_000_002);
        assert!(ours.iter().all(|f| !projects.join(f).exists()));
        for f in kept {
            assert!(projects.join(f).join("index.php").is_file(), "{f}");
        }
        assert!(projects.join(".file.envkit-deleting-1766500000000").is_file());
        assert!(projects.join(".link.envkit-deleting-1766500000000").join(ours[0]).is_dir());
        // The name a delete gives is one the next launch knows.
        let (hidden, _) = set_aside(&projects.join("shop")).unwrap();
        sweep(&[projects], stamp() + 1);
        assert!(!hidden.exists());
    }
}
