//! Files of the user's that only one program needs (a PHP version's php.ini, phpMyAdmin's config):
//! one that can't be read or written stops that program, never the render every service, site and
//! other PHP version starts with. What is wrong is kept here for the window (status.warnings) and
//! for the program that needs the file; it goes to the log once, not on every render.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::base::sync::Lock;
use crate::DataDir;

/// What one render could not do with one program's files.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Problem {
    /// The first one names the problem.
    files: Vec<PathBuf>,
    /// The path and what is wrong with it.
    pub why: String,
    message: String,
    /// It could not be read: once it can, the servers get their files again ([`recovered`]).
    unreadable: bool,
}

impl Problem {
    fn new(files: Vec<PathBuf>, why: String, message: String) -> Self {
        let unreadable = files.iter().any(|f| !readable(f));
        Problem { files, why, message, unreadable }
    }

    /// `label`: `PHP 8.3.12`.
    pub fn php_ini(label: &str, ini: &Path, why: String) -> Self {
        let message = format!("{label} won't start until EnvKit can use its php.ini. The other services, sites and PHP versions go on. {why}");
        Self::new(vec![ini.to_path_buf()], why, message)
    }

    pub fn phpmyadmin(dir: &Path, why: String) -> Self {
        let message = format!("EnvKit couldn't update phpMyAdmin's settings, so they stay as they are. Everything else goes on. {why}");
        Self::new(vec![dir.join("config.inc.php"), dir.join(".user.ini")], why, message)
    }
}

/// A look without waiting for another program to let go of it. A missing file can be made.
fn readable(file: &Path) -> bool {
    match std::fs::read(file) {
        Ok(bytes) => crate::base::atomic::editable(bytes).is_ok(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

struct State {
    root: PathBuf,
    problems: Vec<Problem>,
    /// A php.ini works again, and Apache still has the vhosts from before.
    reload_due: bool,
}

/// By data folder: what the last render of each found.
static STATE: Mutex<Vec<State>> = Mutex::new(Vec::new());
/// The php.ini copies in the PHPs' own folders that could not be updated, by file.
static COPIES: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

fn with<T>(data: &DataDir, f: impl FnOnce(&mut State) -> T) -> T {
    let mut all = STATE.guard();
    let at = all.iter().position(|s| s.root == data.root()).unwrap_or_else(|| {
        all.push(State { root: data.root().to_path_buf(), problems: vec![], reload_due: false });
        all.len() - 1
    });
    f(&mut all[at])
}

/// A render is done: these are its problems, instead of the last one's.
pub(crate) fn rendered(data: &DataDir, problems: Vec<Problem>) {
    with(data, |s| {
        for p in problems.iter().filter(|p| !s.problems.iter().any(|old| old.message == p.message)) {
            tracing::warn!("{}", p.message);
        }
        s.reload_due |= s.problems.iter().any(|old| old.unreadable && !problems.iter().any(|p| p.files == old.files));
        s.problems = problems;
    });
}

/// Why the program that reads `file` must not start, from the last render.
pub(crate) fn why(data: &DataDir, file: &Path) -> Option<String> {
    with(data, |s| s.problems.iter().find(|p| p.files.iter().any(|f| f == file)).map(|p| p.why.clone()))
}

/// The copy of php.ini in a PHP's own folder, updated or not.
pub(crate) fn copy_synced<T>(copy: &Path, result: Result<T, String>) {
    let mut all = COPIES.guard();
    let before = all.iter().position(|(f, _)| f == copy).map(|i| all.remove(i));
    if let Err(why) = result {
        if before.is_none_or(|(_, w)| w != why) {
            tracing::warn!("php.ini copy in the install folder: {why}");
        }
        all.push((copy.to_path_buf(), why));
    }
}

/// For the window (status.warnings).
pub(crate) fn warnings(data: &DataDir) -> Vec<String> {
    let mut out: Vec<String> = with(data, |s| s.problems.iter().map(|p| p.message.clone()).collect());
    let services = crate::services::installer::services_dir(data);
    out.extend(COPIES.guard().iter().filter(|(f, _)| f.starts_with(&services) && f.exists()).map(|(_, why)| {
        format!("The php.ini in this PHP's own folder was left as it is, so php.exe there may use other settings than your sites. {why}")
    }));
    out.extend(crate::base::atomic::DAMAGED.guard().iter().filter(|(f, kept)| f.starts_with(data.root()) && kept.exists()).map(|(f, kept)| {
        format!("{} was damaged, so EnvKit went on without what was in it. The damaged file is kept: {}", f.display(), kept.display())
    }));
    out
}

/// The servers got the files of the last render.
pub(crate) fn reloaded(data: &DataDir) {
    with(data, |s| s.reload_due = false);
}

/// A file that could not be read can be now, or Apache still turns away a PHP that works again:
/// time for a render and a reload. Asked for once.
fn recovered(data: &DataDir) -> bool {
    with(data, |s| {
        let mut again = std::mem::take(&mut s.reload_due);
        for p in s.problems.iter_mut().filter(|p| p.unreadable) {
            if p.files.iter().all(|f| readable(f)) {
                p.unreadable = false;
                again = true;
            }
        }
        again
    })
}

const CHECK: Duration = Duration::from_secs(30);

impl crate::engine::Engine {
    /// A php.ini or phpMyAdmin file the user repaired (or a virus scanner let go of) is used again
    /// on its own. Nothing is read while there is no such file.
    pub fn spawn_side_files_watch(self: &std::sync::Arc<Self>) {
        let weak = std::sync::Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(CHECK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(engine) = weak.upgrade() else { break };
                engine.use_recovered_side_files().await;
            }
        });
    }

    pub(crate) async fn use_recovered_side_files(&self) {
        if !recovered(&self.data) {
            return;
        }
        let _g = self.apply_lock.lock().await;
        if let Err(e) = self.apply_and_reload(|| {}).await {
            tracing::warn!("a config file can be read again, but the web server didn't take the new files: {e}");
        }
    }
}
