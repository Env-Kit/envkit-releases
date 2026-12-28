//! Closing the program outside EnvKit that holds a port a service needs, after the user clicked
//! "Close <name>" next to its name. Nothing here runs on its own.
//!
//! What may be closed is a list of kinds, never "whatever holds the port": web/PHP servers and
//! language runtimes (nothing to lose), and databases only through their own clean shutdown,
//! never a forced kill (XAMPP's MariaDB lost its Aria log). Docker,
//! Windows services, programs of an administrator and anything unknown stay running: ending them
//! loses more than a port, or their manager starts them again.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use envkit_platform::{Platform, PortState, Signal};
use serde::Serialize;

use crate::services::kill_competing::{is_stateless_image, service_pids};

const DATABASES: &[&str] = &["mysqld", "mariadbd", "postgres", "redis-server", "valkey-server", "mongod"];
/// The databases that have a clean stop on Windows (their shutdown event, `Signal::Term`).
const DATABASES_WINDOWS: &[&str] = &["mysqld", "mariadbd"];
const RUNTIMES: &[&str] = &["node", "bun", "deno", "php", "python", "pythonw", "python3", "ruby"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    /// Has workers under a master of the same image: the master goes, or it starts new ones.
    Server,
    Runtime,
    /// Asked to shut down, waited for, never killed.
    Database,
}

/// Why a holder is left running; the window has a sentence for each.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    /// The OS itself, or a program EnvKit can't see.
    System,
    /// EnvKit's own: Diagnose & repair handles it.
    Envkit,
    Docker,
    /// A Windows service: its manager would start it again.
    Service,
    /// Runs as administrator.
    Admin,
    /// A database with no clean stop EnvKit can ask for.
    Database,
    /// Not a server or runtime EnvKit knows: it could have unsaved work.
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Holder {
    pub pid: u32,
    pub exe: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub port: u16,
    pub holders: Vec<Holder>,
    pub closable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<Keep>,
}

/// By image alone; the caller has already ruled out EnvKit's own, services and administrators.
pub fn how(exe: &Path, windows: bool) -> Result<How, Keep> {
    let path = exe.to_string_lossy().to_lowercase().replace('\\', "/");
    let file = path.rsplit('/').next().unwrap_or_default();
    let name = file.strip_suffix(".exe").unwrap_or(file);
    if name.starts_with("com.docker") || name.starts_with("docker") || name.starts_with("vpnkit") || name.starts_with("wsl") || path.contains("/docker.app/") {
        return Err(Keep::Docker);
    }
    if DATABASES.contains(&name) {
        return if windows && !DATABASES_WINDOWS.contains(&name) { Err(Keep::Database) } else { Ok(How::Database) };
    }
    // On the lower-case, forward-slash form: a Windows path has no file name on unix.
    if is_stateless_image(Path::new(file)) {
        return Ok(How::Server);
    }
    if RUNTIMES.contains(&name) || name.starts_with("python3.") {
        return Ok(How::Runtime);
    }
    Err(Keep::Other)
}

/// The user's own program on a runtime EnvKit installed (`node server.js` typed in a terminal,
/// where EnvKit's Node.js is on PATH): its image is in EnvKit's data folder, but EnvKit did not
/// start it. What EnvKit runs itself on such a runtime (a site's dev server, a queue worker,
/// pgAdmin, mongo-express) is never one: on Windows it is in one of this daemon's jobs, elsewhere
/// it is in a process group this daemon leads a child of. A group that can't be told counts as
/// EnvKit's.
pub(crate) fn users_own_runtime(platform: &dyn Platform, pid: u32, exe: &Path) -> bool {
    if how(exe, cfg!(windows)) != Ok(How::Runtime) || platform.is_self_or_ancestor(pid) {
        return false;
    }
    match platform.process_group(pid) {
        None => cfg!(windows), // In none of this daemon's jobs.
        Some(_) if cfg!(windows) => false,
        Some(group) => platform.parent(group).is_some_and(|p| p != std::process::id()),
    }
}

/// Whether the program `exe` running as `pid` is one of EnvKit's own: its image is in EnvKit's
/// folder `root`, and it isn't the user's own program on a runtime from there. On Linux also a
/// program this daemon started: most servers there are the distribution's (`/usr/sbin/mariadbd`).
pub(crate) fn is_envkits(platform: &dyn Platform, root: &Path, pid: u32, exe: &Path) -> bool {
    (crate::services::supervisor::path_under(exe, root) && !users_own_runtime(platform, pid, exe)) || (cfg!(target_os = "linux") && started_here(platform, pid))
}

/// Whether `pid` is in the process group of a child of this daemon (`process::own_group`).
fn started_here(platform: &dyn Platform, pid: u32) -> bool {
    platform.process_group(pid).and_then(|group| platform.parent(group)) == Some(std::process::id())
}

/// The topmost process of the same image above `pid` (nginx, httpd, postgres and MySQL 8 listen
/// in a child or hand it their sockets).
fn master(platform: &dyn Platform, pid: u32, exe: &Path) -> u32 {
    let mut cur = pid;
    for _ in 0..8 {
        match platform.parent(cur) {
            Some(p) if p > 4 && p != cur && platform.process_exe(p).ok().flatten().as_deref() == Some(exe) => cur = p,
            _ => break,
        }
    }
    cur
}

struct Target {
    pid: u32,
    root: u32,
    how: How,
}

fn inspect(platform: &dyn Platform, data: &Path, port: u16, services: &HashSet<u32>) -> (Report, Vec<Target>) {
    let mut report = Report { port, holders: vec![], closable: false, keep: None };
    let pids = match platform.port_state(port) {
        PortState::Free => return (report, vec![]),
        PortState::Unknown(_) => vec![],
        PortState::InUse { pids } => pids,
    };
    let mut targets = vec![];
    let mut keep = |k: Keep| {
        report.keep.get_or_insert(k);
    };
    if pids.is_empty() {
        keep(Keep::System);
    }
    for pid in pids {
        let exe = if pid == 0 || (cfg!(windows) && pid == 4) { None } else { platform.process_exe(pid).ok().flatten() };
        let Some(exe) = exe else {
            keep(Keep::System);
            continue;
        };
        report.holders.push(Holder { pid, exe: exe.display().to_string() });
        if is_envkits(platform, data, pid, &exe) || platform.is_self_or_ancestor(pid) {
            keep(Keep::Envkit);
            continue;
        }
        let how = match how(&exe, cfg!(windows)) {
            Ok(h) => h,
            Err(k) => {
                keep(k);
                continue;
            }
        };
        let root = if how == How::Runtime { pid } else { master(platform, pid, &exe) };
        if services.contains(&pid) || services.contains(&root) {
            keep(Keep::Service);
        } else if !platform.may_signal(pid) || !platform.may_signal(root) {
            keep(Keep::Admin);
        } else if platform.is_self_or_ancestor(root) {
            keep(Keep::Envkit);
        } else {
            targets.push(Target { pid, root, how });
        }
    }
    // All of them or none: ending one of two holders frees nothing. And one program only: the
    // button names one, so two different ones (one per address) are the user's to sort out.
    let one = report.holders.windows(2).all(|w| same_exe(&w[0].exe, &w[1].exe));
    report.closable = report.keep.is_none() && !targets.is_empty() && one;
    (report, targets)
}

/// `ports.holder`: who holds `port` and whether "Close" can be offered. Changes nothing.
pub fn report(platform: &dyn Platform, data: &Path, port: u16) -> Report {
    // Without the list a service can't be told apart: then nothing is offered.
    let Some(services) = service_pids() else {
        let (mut r, _) = inspect(platform, data, port, &HashSet::new());
        r.closable = false;
        r.keep.get_or_insert(Keep::Other);
        return r;
    };
    inspect(platform, data, port, &services).0
}

/// What ending `root` on Windows ends too: its workers and the servers and runtimes it started,
/// children first. Anything else it started stays: a database (a test runner's mongod, say) must
/// never be forced, and an editor or a terminal can hold unsaved work.
fn tree(platform: &dyn Platform, data: &Path, root: u32) -> Vec<u32> {
    let mut all = vec![root];
    let mut i = 0;
    while i < all.len() {
        for c in platform.children(all[i]) {
            let Some(exe) = platform.process_exe(c).ok().flatten() else { continue };
            let ends = matches!(how(&exe, cfg!(windows)), Ok(How::Server | How::Runtime));
            if ends && !all.contains(&c) && !is_envkits(platform, data, c, &exe) && !platform.is_self_or_ancestor(c) {
                all.push(c);
            }
        }
        i += 1;
    }
    all.reverse();
    all
}

fn wait_free(platform: &dyn Platform, port: u16, max: Duration) -> bool {
    let until = Instant::now() + max;
    loop {
        if matches!(platform.port_state(port), PortState::Free) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// `ports.close`: the user clicked "Close <the program at `exe`>". The holders are read again
/// first; when the port has passed to another program since, that one is not touched. `pid` is
/// the process the button was for: another project on the same runtime is another program.
/// Blocking.
pub fn close(platform: &dyn Platform, data: &Path, port: u16, exe: &str, pid: Option<u32>) -> Result<Vec<Holder>, String> {
    let services = service_pids().ok_or("The list of Windows services couldn't be read, so nothing was closed.")?;
    let (report, targets) = inspect(platform, data, port, &services);
    if report.holders.is_empty() && report.keep.is_none() {
        return Ok(vec![]); // Closed by the user meanwhile.
    }
    let same_process = pid.is_none_or(|p| report.holders.iter().any(|h| h.pid == p));
    if !same_process || !report.holders.iter().all(|h| same_exe(&h.exe, exe)) {
        return Err(format!("Another program took port {port} meanwhile, so nothing was closed. Try again."));
    }
    if !report.closable {
        return Err(format!("EnvKit can't close the program on port {port}. Close it yourself, then try again."));
    }
    // With its start time: seconds later the number may be another process's.
    let mut roots: Vec<(u32, How, Option<u64>)> = vec![];
    for t in &targets {
        if !roots.iter().any(|(r, ..)| *r == t.root) {
            roots.push((t.root, t.how, platform.process_started(t.root)));
        }
    }
    // Every process asked to stop, with its start time.
    let mut asked: Vec<_> = roots.iter().map(|(root, _, started)| (*root, *started)).collect();
    let database = roots.iter().any(|(_, h, _)| *h == How::Database);
    for (root, how, _) in &roots {
        if *how == How::Database {
            // MySQL 8 on Windows names its event after the parent, MariaDB after the server.
            let asked = platform.signal(*root, Signal::Term).is_ok()
                || targets.iter().filter(|t| t.root == *root && t.pid != *root).any(|t| platform.signal(t.pid, Signal::Term).is_ok());
            if !asked {
                return Err(format!("The database on port {port} didn't accept a clean shutdown, and EnvKit won't force it (that can damage its data). Close it yourself, then try again."));
            }
        } else if cfg!(windows) {
            let all = tree(platform, data, *root);
            asked.extend(all.iter().filter(|p| *p != root).map(|p| (*p, platform.process_started(*p))));
            for p in all {
                let _ = platform.signal(p, Signal::Kill);
            }
        } else {
            let _ = platform.signal(*root, Signal::Term);
        }
    }
    if !wait_free(platform, port, Duration::from_secs(if database { 20 } else { 5 })) {
        if started_again(platform, port, &report.holders, &asked) {
            return Err(took_it_back(port));
        }
        // Unix: the TERM above was ignored. Never for a database.
        if !cfg!(windows) && !database {
            for (root, _, started) in &roots {
                if started.is_some() && platform.process_started(*root) == *started {
                    let _ = platform.signal(*root, Signal::Kill);
                }
            }
            if wait_free(platform, port, Duration::from_secs(3)) {
                return settled(platform, port, report.holders, &asked);
            }
            if started_again(platform, port, &report.holders, &asked) {
                return Err(took_it_back(port));
            }
        }
        return Err(format!("Port {port} is still in use. Close the program yourself, then try again."));
    }
    settled(platform, port, report.holders, &asked)
}

/// A manager (Herd, launchd, a watcher) can start it again at once.
fn settled(platform: &dyn Platform, port: u16, closed: Vec<Holder>, asked: &[(u32, Option<u64>)]) -> Result<Vec<Holder>, String> {
    std::thread::sleep(Duration::from_millis(700));
    if matches!(platform.port_state(port), PortState::Free) {
        let names: Vec<_> = closed.iter().map(|h| (h.pid, PathBuf::from(&h.exe).file_name().map(|n| n.to_string_lossy().into_owned()))).collect();
        tracing::info!("ports.close: closed {names:?} on port {port}");
        Ok(closed)
    } else if started_again(platform, port, &closed, asked) {
        Err(took_it_back(port))
    } else {
        Err(format!("It closed, but port {port} isn't free yet. Try again."))
    }
}

fn took_it_back(port: u16) -> String {
    format!("It closed, but started again and took port {port} back. Quit its app, then try again.")
}

/// Whether the program did close and its manager (launchd for a Homebrew service) started it
/// again before a look at the port found it free: every process asked to stop, given with its
/// start time, is gone, and only new ones of the same image hold the port.
fn started_again(platform: &dyn Platform, port: u16, before: &[Holder], asked: &[(u32, Option<u64>)]) -> bool {
    // The number is another process's by now. A start time that can't be read says nothing.
    let reused = |&(pid, started): &(u32, Option<u64>)| matches!((started, platform.process_started(pid)), (Some(was), Some(is)) if was != is);
    // Not `is_alive`: on Windows that is false too for a running process that may not be opened.
    let gone = |a: &(u32, Option<u64>)| matches!(platform.process_exe(a.0), Ok(None)) || reused(a);
    let PortState::InUse { pids } = platform.port_state(port) else { return false };
    let new_one = |pid: &u32| {
        let exe = platform.process_exe(*pid).ok().flatten().map(|e| e.display().to_string());
        let new = before.iter().all(|h| h.pid != *pid) || asked.iter().any(|a| a.0 == *pid && reused(a));
        new && exe.is_some_and(|e| before.iter().any(|h| same_exe(&h.exe, &e)))
    };
    asked.iter().all(gone) && !pids.is_empty() && pids.iter().all(new_one)
}

fn same_exe(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_kinds_are_closed() {
        let w = |p: &str| how(Path::new(p), true);
        assert_eq!(w(r"C:\laragon\bin\apache\httpd-2.4\bin\httpd.exe"), Ok(How::Server));
        assert_eq!(w(r"C:\Program Files\nodejs\node.exe"), Ok(How::Runtime));
        assert_eq!(w(r"C:\xampp\mysql\bin\mysqld.exe"), Ok(How::Database));
        // No clean stop to ask for on Windows, and a forced one is never used.
        assert_eq!(w(r"C:\laragon\bin\postgresql\bin\postgres.exe"), Err(Keep::Database));
        assert_eq!(w(r"C:\laragon\bin\redis\redis-server.exe"), Err(Keep::Database));
        assert_eq!(w(r"C:\Program Files\Docker\Docker\resources\com.docker.backend.exe"), Err(Keep::Docker));
        assert_eq!(w(r"C:\Windows\System32\wslrelay.exe"), Err(Keep::Docker));
        assert_eq!(w(r"C:\Windows\System32\svchost.exe"), Err(Keep::Other));
        assert_eq!(w(r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe"), Err(Keep::Other));
        let u = |p: &str| how(Path::new(p), false);
        assert_eq!(u("/opt/homebrew/opt/postgresql@16/bin/postgres"), Ok(How::Database));
        assert_eq!(u("/Users/me/Library/Application Support/Herd/bin/nginx"), Ok(How::Server));
        assert_eq!(u("/Applications/Docker.app/Contents/MacOS/com.docker.backend"), Err(Keep::Docker));
        assert_eq!(u("/usr/bin/python3.12"), Ok(How::Runtime));
    }

    /// A real program of ours on a real port: python/node aren't on every machine, so only the
    /// refusals run here (the test binary itself holds the port).
    #[test]
    fn never_closes_itself_and_never_a_program_that_was_not_named() {
        let p = envkit_platform::current();
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let data = std::env::temp_dir().join("envkit-no-such-data");
        let r = inspect(&*p, &data, port, &HashSet::new()).0;
        assert_eq!((r.closable, r.keep), (false, Some(Keep::Envkit)));
        assert!(close(&*p, &data, port, "/somebody/else", None).unwrap_err().contains("nothing was closed"));
        let me = std::env::current_exe().unwrap().display().to_string();
        assert!(close(&*p, &data, port, &me, None).is_err());
        assert!(close(&*p, &data, port, &me, Some(u32::MAX)).unwrap_err().contains("Another program took"));
        drop(l);
        assert_eq!(close(&*p, &data, port, &me, None).unwrap(), vec![]);
    }

    /// Processes that exist only here: (pid, parent, image). `ended` = what was signalled.
    struct Fake {
        procs: Vec<(u32, u32, &'static str)>,
        holders: Vec<u32>,
        ended: std::sync::Mutex<Vec<u32>>,
        protected: Vec<u32>,
        /// What EnvKit itself runs, as (pid, group).
        groups: Vec<(u32, u32)>,
        /// Holds the port as soon as anything was signalled: a manager's new process.
        successor: Option<u32>,
        ignores_term: bool,
        unkillable: Vec<u32>,
        /// Running, but may not be opened: `is_alive` says false (Windows).
        unopenable: Vec<u32>,
        /// Every process's start time.
        started: Option<u64>,
    }

    impl Platform for Fake {
        fn listeners(&self) -> Result<Vec<envkit_platform::Listener>, envkit_platform::ProbeError> {
            Ok(vec![])
        }
        fn port_state(&self, _: u16) -> PortState {
            let ended = self.ended.lock().unwrap();
            let mut pids: Vec<u32> = self.holders.iter().copied().filter(|p| !ended.contains(p)).collect();
            pids.extend(self.successor.filter(|_| !ended.is_empty()));
            if pids.is_empty() { PortState::Free } else { PortState::InUse { pids } }
        }
        fn is_alive(&self, pid: u32) -> bool {
            !self.ended.lock().unwrap().contains(&pid) && !self.unopenable.contains(&pid)
        }
        fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, envkit_platform::ProbeError> {
            if self.ended.lock().unwrap().contains(&pid) {
                return Ok(None);
            }
            Ok(self.procs.iter().find(|p| p.0 == pid).map(|p| PathBuf::from(p.2)))
        }
        fn may_signal(&self, pid: u32) -> bool {
            !self.protected.contains(&pid)
        }
        fn parent(&self, pid: u32) -> Option<u32> {
            self.procs.iter().find(|p| p.0 == pid).map(|p| p.1)
        }
        fn process_group(&self, pid: u32) -> Option<u32> {
            // Unix: every process has a group; its own when EnvKit didn't start it.
            self.groups.iter().find(|g| g.0 == pid).map(|g| g.1).or(if cfg!(windows) { None } else { Some(pid) })
        }
        fn children(&self, pid: u32) -> Vec<u32> {
            self.procs.iter().filter(|p| p.1 == pid).map(|p| p.0).collect()
        }
        fn process_started(&self, _: u32) -> Option<u64> {
            self.started
        }
        fn signal(&self, pid: u32, sig: Signal) -> Result<(), envkit_platform::ProbeError> {
            if !(self.ignores_term && matches!(sig, Signal::Term)) && !self.unkillable.contains(&pid) {
                self.ended.lock().unwrap().push(pid);
            }
            Ok(())
        }
        fn signal_group(&self, _: u32, _: Signal) -> Result<(), envkit_platform::ProbeError> {
            unreachable!()
        }
    }

    fn fake(procs: &[(u32, u32, &'static str)], holders: &[u32]) -> Fake {
        Fake { procs: procs.to_vec(), holders: holders.to_vec(), ended: Default::default(), protected: vec![], groups: vec![], successor: None, ignores_term: false, unkillable: vec![], unopenable: vec![], started: None }
    }

    #[test]
    fn a_database_the_program_started_is_never_forced() {
        let f = fake(&[(900_010, 1, "/x/node"), (900_011, 900_010, "/x/node"), (900_012, 900_010, "/x/mongod"), (900_013, 900_010, "/x/code")], &[900_010]);
        let data = Path::new("/no/data");
        assert_eq!(tree(&f, data, 900_010), vec![900_011, 900_010]);
        close(&f, data, 80, "/x/node", Some(900_010)).unwrap();
        let ended = f.ended.lock().unwrap().clone();
        assert!(ended.contains(&900_010) && !ended.contains(&900_012) && !ended.contains(&900_013), "{ended:?}");
    }

    /// launchd starts a Homebrew service again so fast that the port never looks free: the answer
    /// was "Close the program yourself", which only brings it back once more.
    #[test]
    fn a_program_its_manager_starts_again_at_once_is_named_as_such() {
        const NGINX: &str = "/x/nginx";
        let data = Path::new("/no/data");
        let mut f = fake(&[(900_090, 1, NGINX), (900_091, 1, NGINX), (900_092, 1, "/x/node")], &[900_090]);
        f.successor = Some(900_091);
        let e = close(&f, data, 6379, NGINX, Some(900_090)).unwrap_err();
        assert_eq!(e, "It closed, but started again and took port 6379 back. Quit its app, then try again.");
        assert!(!f.ended.lock().unwrap().contains(&900_091), "the new one is not touched");

        let before = [Holder { pid: 900_090, exe: NGINX.into() }];
        let asked = [(900_090, None)];
        assert!(started_again(&f, 6379, &before, &asked));
        // Another program was waiting for the port.
        f.successor = Some(900_092);
        assert!(!started_again(&f, 6379, &before, &asked));
        // The one that was asked is still there.
        let stuck = fake(&[(900_090, 1, NGINX)], &[900_090]);
        assert!(!started_again(&stuck, 6379, &before, &asked));
        // Alive, with a start time that can't be read any more: not known to be gone.
        let mut handed_over = fake(&[(900_090, 1, NGINX), (900_091, 1, NGINX)], &[900_091]);
        assert!(!started_again(&handed_over, 6379, &before, &[(900_090, Some(1))]));
        // Its number belongs to a later process by now.
        handed_over.started = Some(2);
        assert!(started_again(&handed_over, 6379, &before, &[(900_090, Some(1))]));

        // The new one got the number of the old one: only its start time tells them apart.
        let mut same_number = fake(&[(900_090, 1, NGINX)], &[900_090]);
        same_number.started = Some(2);
        assert!(started_again(&same_number, 6379, &before, &[(900_090, Some(1))]));
        // The old one itself, or one of the two times is not known.
        assert!(!started_again(&same_number, 6379, &before, &[(900_090, Some(2))]));
        assert!(!started_again(&same_number, 6379, &before, &[(900_090, None)]));
        same_number.started = None;
        assert!(!started_again(&same_number, 6379, &before, &[(900_090, Some(1))]));
    }

    /// Unix: the first try is ignored, and the manager is as fast after the forced one.
    #[test]
    fn a_program_started_again_after_the_forced_close_is_named_as_such() {
        const NGINX: &str = "/x/nginx";
        let mut f = fake(&[(900_090, 1, NGINX), (900_091, 1, NGINX)], &[900_090]);
        f.successor = Some(900_091);
        f.ignores_term = true;
        f.started = Some(1);
        let e = close(&f, Path::new("/no/data"), 80, NGINX, Some(900_090)).unwrap_err();
        assert!(e.starts_with("It closed, but started again"), "{e}");
    }

    /// A worker that was asked to stop too and stays is no restart.
    #[cfg(windows)]
    #[test]
    fn a_child_that_survives_is_not_a_restart() {
        const NODE: &str = "/x/node";
        let mut f = fake(&[(900_090, 1, NODE), (900_091, 900_090, NODE)], &[900_090]);
        f.successor = Some(900_091);
        f.unkillable = vec![900_091];
        let e = close(&f, Path::new("/no/data"), 80, NODE, Some(900_090)).unwrap_err();
        assert_eq!(e, "Port 80 is still in use. Close the program yourself, then try again.");
    }

    /// The same with a child that may not be opened: that is no sign that it ended.
    #[test]
    fn a_child_that_can_not_be_checked_is_not_a_restart() {
        const NODE: &str = "/x/node";
        let mut f = fake(&[(900_090, 1, NODE), (900_091, 900_090, NODE)], &[900_091]);
        f.ended.lock().unwrap().push(900_090);
        f.unopenable = vec![900_091];
        let before = [Holder { pid: 900_090, exe: NODE.into() }];
        assert!(!started_again(&f, 80, &before, &[(900_090, None), (900_091, None)]));
        // It was not asked to stop, so it is a new one.
        assert!(started_again(&f, 80, &before, &[(900_090, None)]));
    }

    #[test]
    fn a_port_taken_after_it_was_free_blames_a_restart_only_for_the_same_program() {
        const NGINX: &str = "/x/nginx";
        let closed = || vec![Holder { pid: 900_090, exe: NGINX.into() }];
        let mut f = fake(&[(900_091, 1, NGINX), (900_092, 1, "/x/node")], &[900_090]);
        f.ended.lock().unwrap().push(900_090);
        f.successor = Some(900_091);
        assert!(settled(&f, 80, closed(), &[(900_090, None)]).unwrap_err().starts_with("It closed, but started again"));
        f.successor = Some(900_092);
        assert_eq!(settled(&f, 80, closed(), &[(900_090, None)]).unwrap_err(), "It closed, but port 80 isn't free yet. Try again.");
    }

    /// A dev server the user started from a terminal runs on EnvKit's own Node.js (it is on PATH).
    /// It is no part of EnvKit: Close and Use port are offered.
    #[test]
    fn a_users_program_on_envkits_node_is_the_users_and_envkits_own_stays() {
        const NODE: &str = "/data/services/nodejs/22.0.0/node";
        let data = Path::new("/data");
        let none = HashSet::new();
        let users = fake(&[(900_050, 1, NODE)], &[900_050]);
        let r = inspect(&users, data, 3306, &none).0;
        assert_eq!((r.closable, r.keep), (true, None));
        assert_eq!(close(&users, data, 3306, NODE, Some(900_050)).unwrap().len(), 1);
        // A site's dev server EnvKit runs: in a group (a job on Windows) of this daemon.
        let mut ours = fake(&[(900_060, std::process::id(), "/bin/sh"), (900_061, 900_060, NODE)], &[900_061]);
        ours.groups = vec![(900_060, 900_060), (900_061, 900_060)];
        let r = inspect(&ours, data, 3306, &none).0;
        assert_eq!((r.closable, r.keep), (false, Some(Keep::Envkit)));
        assert!(close(&ours, data, 3306, NODE, Some(900_061)).is_err());
        assert!(ours.ended.lock().unwrap().is_empty());
        // Never EnvKit's servers and databases, whoever started them.
        for exe in ["/data/services/nginx/1.28.0/nginx", "/data/services/mariadb/11.4/bin/mariadbd"] {
            let f = fake(&[(900_070, 1, exe)], &[900_070]);
            assert_eq!(inspect(&f, data, 3306, &none).0.keep, Some(Keep::Envkit), "{exe}");
        }
    }

    /// On Linux nginx, PHP, MariaDB, PostgreSQL and Redis are the distribution's, outside EnvKit's
    /// folder: EnvKit's running MariaDB was "your own MySQL", so deleting a site kept its database.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_distributions_server_is_envkits_when_this_daemon_runs_it() {
        const DB: &str = "/usr/sbin/mariadbd";
        let data = Path::new("/data");
        let mut ours = fake(&[(900_080, std::process::id(), DB)], &[900_080]);
        ours.groups = vec![(900_080, 900_080)];
        assert!(is_envkits(&ours, data, 900_080, Path::new(DB)));
        assert_eq!(inspect(&ours, data, 3306, &HashSet::new()).0.keep, Some(Keep::Envkit));
        // The same program as the system's own service.
        let theirs = fake(&[(900_081, 1, DB)], &[900_081]);
        assert!(!is_envkits(&theirs, data, 900_081, Path::new(DB)));
    }

    #[test]
    fn only_the_one_program_the_button_names() {
        let data = Path::new("/no/data");
        let none = HashSet::new();
        let two = fake(&[(900_020, 1, "/x/node"), (900_021, 1, "/x/nginx")], &[900_020, 900_021]);
        let r = inspect(&two, data, 80, &none).0;
        assert_eq!((r.closable, r.keep), (false, None));
        // The same runtime, another project by now.
        let other = fake(&[(900_031, 1, "/x/node")], &[900_031]);
        assert!(close(&other, data, 80, "/x/node", Some(900_030)).unwrap_err().contains("nothing was closed"));
        assert!(other.ended.lock().unwrap().is_empty());
        let mut root = fake(&[(900_040, 1, "/x/nginx")], &[900_040]);
        root.protected.push(900_040);
        assert_eq!(inspect(&root, data, 80, &none).0.keep, Some(Keep::Admin));
    }
}
