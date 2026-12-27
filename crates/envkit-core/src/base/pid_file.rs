//! EnvKit's own pid files (`<data>/run/<unit>.pid`): `<pid> <start>`, the start being the
//! process's creation time ([`Platform::process_started`]).
//!
//! A pid alone does not name a process. After an unclean daemon end the file stays, the OS hands
//! the number to someone else, and the image is no proof either: a dev server or a custom site
//! process runs through `cmd.exe` / `/bin/sh`, a worker through the install's `php`, so the
//! recycled pid may be the user's own terminal (or, with a restricted launcher, this daemon).
//! A leftover is ended only when the pid, its creation time and its image all match.

use std::path::{Path, PathBuf};

use envkit_platform::Platform;

/// Writes `pid` with its creation time. Without one (the process is already gone, or the OS
/// won't say) only the pid is written, and such a file never proves a leftover.
pub fn write(platform: &dyn Platform, path: &Path, pid: u32) -> std::io::Result<()> {
    let text = match platform.process_started(pid) {
        Some(started) => format!("{pid} {started}"),
        None => pid.to_string(),
    };
    crate::base::atomic::write_atomic(path, text.as_bytes())
}

/// `(pid, creation time)` of a pid file's text. The time is None in a file written by an
/// earlier build, or by the service itself (php-fpm writes its own pid to the same path).
pub fn parse(text: &str) -> Option<(u32, Option<u64>)> {
    let mut parts = text.split_whitespace();
    let pid = parts.next()?.parse::<u32>().ok()?;
    let started = match parts.next() {
        Some(s) => Some(s.parse::<u64>().ok()?),
        None => None,
    };
    Some((pid, started))
}

/// The pid a pid file names, whatever its age.
pub fn read_pid(path: &Path) -> Option<u32> {
    parse(&std::fs::read_to_string(path).ok()?).map(|(pid, _)| pid)
}

/// The process a stale pid file names, when it is provably the one EnvKit started: alive, the
/// same creation time as recorded, its image one of `images`, and neither this process nor one
/// of its ancestors. None for anything else, which is then never signalled.
pub fn leftover(platform: &dyn Platform, text: &str, images: &[PathBuf]) -> Option<u32> {
    let (pid, Some(started)) = parse(text)? else { return None };
    if pid == 0 || platform.is_self_or_ancestor(pid) || !platform.is_alive(pid) {
        return None;
    }
    if platform.process_started(pid) != Some(started) {
        return None;
    }
    platform.is_ours_to_signal(pid, images).then_some(pid)
}

/// Removes every `*.pid` directly in `run`. For the daemon's start on Windows, where each
/// service is in a kill-on-close job: none of them can have outlived the daemon that wrote the
/// file, so whatever a file names now is someone else. Returns how many were removed.
pub fn clear_run_dir(run: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(run) else { return 0 };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pid") && e.file_type().is_ok_and(|t| t.is_file()))
        .filter(|e| std::fs::remove_file(e.path()).is_ok())
        .count()
}

/// Whether `image` is inside this data folder's `services` (also when the data folder is
/// reached through a link and the OS reports the real path).
fn under_services(image: &Path, services: &Path) -> bool {
    crate::services::supervisor::path_under(image, services) || std::fs::canonicalize(services).is_ok_and(|real| crate::services::supervisor::path_under(image, &real))
}

/// The processes of a supervised unit that hold its ports: its own pid and that pid's children,
/// in every state but Stopped. While it starts it already listens (it is not Running until the
/// port answers), and while it stops it still does: a port warning that only knew a Running
/// unit's pid called the starting web server a leftover, and Stop it ended it.
pub fn unit_pids(platform: &dyn Platform, status: Option<&crate::services::supervisor::ServiceStatus>) -> Vec<u32> {
    let Some(master) = status.filter(|s| s.state != crate::services::supervisor::State::Stopped).and_then(|s| s.pid) else { return vec![] };
    std::iter::once(master).chain(platform.children(master)).collect()
}

/// Whether the process holding a web port is an earlier EnvKit's leftover that the Dashboard's
/// Stop it may end: its image is one of the binaries EnvKit launches AND sits inside this data
/// folder's `services`. A manifest's binary can also be the system's (`/usr/sbin/nginx`,
/// `/usr/bin/redis-server`), and a distro's own nginx is not EnvKit's because it has that path.
/// Never this process or one of its ancestors.
pub fn web_holder_is_ours(platform: &dyn Platform, services: &Path, binaries: &[PathBuf], pid: u32, exe: Option<&Path>) -> bool {
    // A capped binary's image can't be read on Linux; its argv[0] is the path EnvKit started.
    let image = exe.map(Path::to_path_buf).or_else(|| platform.process_argv0(pid));
    image.is_some_and(|i| under_services(&i, services)) && !platform.is_self_or_ancestor(pid) && platform.is_ours_to_signal(pid, binaries)
}

/// `services.repair` with killConflicting: what holds `port` right now (the diagnosis that
/// named a pid is old, and that number may be someone else's by the time it is acted on), as
/// the processes to end, or why none is ended. All of them or none: ending one of two holders
/// frees nothing. A holder is ended only when it is EnvKit's own (image inside this data
/// folder's `services`), a stateless web/PHP server (a database is never force-killed: it gets
/// its clean stop from the service's start, or the user's), and not the unit's own process,
/// this daemon or one of its ancestors.
pub fn repair_kill_targets(platform: &dyn Platform, services: &Path, port: u16, own: &[u32]) -> Result<Vec<(u32, PathBuf)>, String> {
    let pids = match platform.port_state(port) {
        envkit_platform::PortState::Free => return Ok(vec![]),
        envkit_platform::PortState::Unknown(e) => return Err(format!("Port {port} could not be checked ({e}), so nothing was stopped.")),
        envkit_platform::PortState::InUse { pids } => pids,
    };
    if pids.iter().all(|p| *p == 0) {
        return Err(format!("Port {port} is held by a process EnvKit can't see (another user's, or the system's), so nothing was stopped."));
    }
    let mut out = vec![];
    for pid in pids.into_iter().filter(|p| *p != 0) {
        if own.contains(&pid) || own.iter().any(|o| platform.process_group(pid) == Some(*o) || platform.children(*o).contains(&pid)) {
            return Err(format!("Port {port} is held by this service's own process (PID {pid}); stop the service instead."));
        }
        let exe = platform.process_exe(pid).ok().flatten().or_else(|| platform.process_argv0(pid));
        let name = exe.as_ref().and_then(|e| e.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "a program".into());
        let ours = exe.as_ref().is_some_and(|e| under_services(e, services) && !crate::services::port_holder::users_own_runtime(platform, pid, e)) && !platform.is_self_or_ancestor(pid);
        if !ours {
            return Err(format!("{name} (PID {pid}) on port {port} is not one of EnvKit's programs, so EnvKit won't stop it. Quit it yourself, then repair again."));
        }
        // A dev server, worker or admin tool EnvKit runs itself: not a leftover, and no data server.
        if exe.as_ref().is_some_and(|e| crate::services::port_holder::how(e, cfg!(windows)) == Ok(crate::services::port_holder::How::Runtime)) {
            return Err(format!("Port {port} is held by {name} (PID {pid}), which EnvKit runs for one of your sites or tools. Stop it from its page, then repair again."));
        }
        let Some(exe) = exe.filter(|e| crate::services::kill_competing::is_stateless_image(e)) else {
            return Err(format!("{name} (PID {pid}) on port {port} is a data server, which EnvKit never force-kills (it would skip its clean shutdown and can lose data). Stop it from the Services page, or end it cleanly yourself, then repair again."));
        };
        out.push((pid, exe));
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use envkit_platform::{Listener, ProbeError, Signal};

    /// Processes as `(pid, image, creation time, parent)`, and who listens on which port (None:
    /// the port scan fails).
    pub(crate) struct Procs(pub Vec<(u32, &'static str, u64, u32)>, pub Option<Vec<(u16, Vec<u32>)>>);

    fn procs(procs: Vec<(u32, &'static str, u64, u32)>) -> Procs {
        Procs(procs, Some(vec![]))
    }

    impl Platform for Procs {
        fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
            let ports = self.1.as_ref().ok_or_else(|| ProbeError::Failed("no scan".into()))?;
            Ok(ports.iter().map(|(port, pids)| Listener { proto: envkit_platform::Proto::Tcp4, addr: std::net::Ipv4Addr::LOCALHOST.into(), port: *port, inode: 0, pids: pids.clone() }).collect())
        }
        fn children(&self, pid: u32) -> Vec<u32> {
            self.0.iter().filter(|p| p.3 == pid).map(|p| p.0).collect()
        }
        fn is_alive(&self, pid: u32) -> bool {
            self.0.iter().any(|p| p.0 == pid)
        }
        fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, ProbeError> {
            Ok(self.0.iter().find(|p| p.0 == pid).map(|p| PathBuf::from(p.1)))
        }
        fn process_started(&self, pid: u32) -> Option<u64> {
            self.0.iter().find(|p| p.0 == pid).map(|p| p.2)
        }
        fn parent(&self, pid: u32) -> Option<u32> {
            self.0.iter().find(|p| p.0 == pid).map(|p| p.3)
        }
        fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
        fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
    }

    #[test]
    fn the_file_holds_pid_and_creation_time() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("dev-shop.pid");
        let p = procs(vec![(4242, "/bin/sh", 777, 1)]);
        write(&p, &f, 4242).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "4242 777");
        assert_eq!(read_pid(&f), Some(4242));
        // A process whose creation time can't be read: the pid alone.
        write(&p, &f, 9).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "9");
        assert_eq!(parse("4242 777\n"), Some((4242, Some(777))));
        assert_eq!(parse(" 4242\r\n"), Some((4242, None)), "an earlier build's file, or php-fpm's own");
        assert_eq!(parse(""), None);
        assert_eq!(parse("abc"), None);
        assert_eq!(parse("4242 soon"), None);
    }

    /// After an unclean daemon end the pid of a dev server (image `/bin/sh`) was handed
    /// to the user's own shell; the image matched, so its whole tree was ended.
    #[test]
    fn a_recycled_pid_with_the_same_image_is_not_a_leftover() {
        let shell = [PathBuf::from("/bin/sh")];
        // The dev server EnvKit started: pid 500, created at 1000.
        let ours = procs(vec![(500, "/bin/sh", 1000, 1)]);
        assert_eq!(leftover(&ours, "500 1000", &shell), Some(500));
        // The same number, the same image, another process (the user's terminal, created later).
        let recycled = procs(vec![(500, "/bin/sh", 2000, 1)]);
        assert_eq!(leftover(&recycled, "500 1000", &shell), None);
        // A file without a creation time proves nothing, whoever has the pid now.
        assert_eq!(leftover(&ours, "500", &shell), None);
        // Gone, or another image.
        assert_eq!(leftover(&procs(vec![]), "500 1000", &shell), None);
        assert_eq!(leftover(&procs(vec![(500, "/usr/bin/zsh", 1000, 1)]), "500 1000", &shell), None);
        assert_eq!(leftover(&ours, "0 1000", &shell), None);
        assert_eq!(leftover(&ours, "garbage", &shell), None);
    }

    /// A stale `postgres.pid` equal to the new daemon's pid (the restricted launcher's
    /// image is the daemon's own) made the daemon end itself.
    #[test]
    fn this_process_and_its_ancestors_are_never_leftovers() {
        let me = std::process::id();
        let exe = [PathBuf::from("/opt/envkit/envkitd")];
        // Everything matches (pid, creation time, image), and still it is us, our parent (the
        // app) and its parent (the user's terminal).
        let p = procs(vec![(me, "/opt/envkit/envkitd", 10, 4_000_000_001), (4_000_000_001, "/opt/envkit/envkitd", 5, 4_000_000_002), (4_000_000_002, "/opt/envkit/envkitd", 1, 0)]);
        assert_eq!(leftover(&p, &format!("{me} 10"), &exe), None);
        assert_eq!(leftover(&p, "4000000001 5", &exe), None);
        assert_eq!(leftover(&p, "4000000002 1", &exe), None);
    }

    const NGINX: &str = "/data/services/nginx/1.28.0/nginx";

    /// The port warning called a distro nginx "ours" (a manifest's binary can be the system's),
    /// and Stop it ended it.
    #[test]
    fn a_web_port_holder_is_ours_only_inside_the_data_folders_services() {
        let services = Path::new("/data/services");
        // What the manifests resolve to: the installed nginx, and the system's redis and nginx.
        let binaries = [PathBuf::from(NGINX), PathBuf::from("/usr/sbin/nginx"), PathBuf::from("/usr/bin/redis-server")];
        let me = std::process::id();
        let p = procs(vec![
            (100, NGINX, 1, 1),
            (200, "/usr/sbin/nginx", 1, 1),
            (201, "/usr/bin/redis-server", 1, 1),
            (300, "/data/services/tools/other", 1, 1),
            (400, "/other/services/nginx/1.28.0/nginx", 1, 1),
            (me, NGINX, 1, 4_000_000_001),
            (4_000_000_001, NGINX, 1, 0),
        ]);
        let ours = |pid: u32| web_holder_is_ours(&p, services, &binaries, pid, p.process_exe(pid).unwrap().as_deref());
        assert!(ours(100), "EnvKit's installed nginx, left behind");
        assert!(!ours(200), "the distro's nginx, though a manifest resolves to that path");
        assert!(!ours(201), "the system's redis");
        assert!(!ours(300), "inside services, but not a binary EnvKit launches");
        assert!(!ours(400), "another data folder's install");
        assert!(!ours(me) && !ours(4_000_000_001), "this daemon and its parent");
        assert!(!ours(999), "gone");
    }

    #[test]
    fn a_units_own_processes_are_known_in_every_state_but_stopped() {
        use crate::services::supervisor::{ServiceStatus, State};
        let p = procs(vec![(100, NGINX, 1, 1), (101, NGINX, 1, 100), (102, NGINX, 1, 100), (200, NGINX, 1, 1)]);
        let status = |state: State, pid: Option<u32>| ServiceStatus { state, pid, ..ServiceStatus::stopped("nginx") };
        for state in [State::Starting, State::Running, State::Stopping] {
            assert_eq!(unit_pids(&p, Some(&status(state, Some(100)))), vec![100, 101, 102], "{state:?}");
        }
        assert!(unit_pids(&p, Some(&status(State::Stopped, Some(100)))).is_empty());
        assert!(unit_pids(&p, Some(&status(State::Backoff, None))).is_empty());
        assert!(unit_pids(&p, None).is_empty());
    }

    fn on_port(procs: Vec<(u32, &'static str, u64, u32)>, holders: Vec<u32>) -> Procs {
        Procs(procs, Some(vec![(3306, holders)]))
    }

    /// services.repair with killConflicting hard-killed whatever held the port, a foreign
    /// mysqld included.
    #[test]
    fn repair_ends_only_envkits_own_stateless_leftovers() {
        let services = Path::new("/data/services");
        let kill = |p: &Procs, own: &[u32]| repair_kill_targets(p, services, 3306, own);
        // A foreign mysqld (the user's own MySQL, XAMPP's): never.
        let e = kill(&on_port(vec![(50, "/usr/sbin/mysqld", 1, 1)], vec![50]), &[]).unwrap_err();
        assert!(e.contains("mysqld (PID 50) on port 3306 is not one of EnvKit's programs"), "{e}");
        // The user's own program on the port: the window names the fix, telemetry skips it.
        assert!(crate::app::error_report::is_benign(&e), "{e}");
        // EnvKit's own MariaDB left behind: a database is never force-killed.
        let e = kill(&on_port(vec![(60, "/data/services/mariadb/11.4/bin/mariadbd", 1, 1)], vec![60]), &[]).unwrap_err();
        assert!(e.contains("mariadbd (PID 60) on port 3306 is a data server, which EnvKit never force-kills"), "{e}");
        let e = kill(&on_port(vec![(61, "/data/services/redis/8.0/redis-server", 1, 1)], vec![61]), &[]).unwrap_err();
        assert!(e.contains("data server"), "{e}");
        // The user's own dev server on EnvKit's Node.js is not "a data server".
        // The fake has no process groups, which only on Windows says who started it.
        let node = vec![(70, "/data/services/nodejs/22.0.0/node", 1, 1)];
        let e = kill(&on_port(node, vec![70]), &[]).unwrap_err();
        assert!(!e.contains("data server"), "{e}");
        if cfg!(windows) {
            assert!(e.contains("node (PID 70) on port 3306 is not one of EnvKit's programs"), "{e}");
        }
        // EnvKit's own nginx, master and worker: both.
        let nginx = vec![(100, NGINX, 1, 1), (101, NGINX, 1, 100)];
        assert_eq!(kill(&on_port(nginx.clone(), vec![100, 101]), &[]).unwrap(), vec![(100, PathBuf::from(NGINX)), (101, PathBuf::from(NGINX))]);
        // Next to a foreign holder: none (ending one of two frees nothing).
        let mut mixed = nginx.clone();
        mixed.push((200, "/usr/sbin/nginx", 1, 1));
        assert!(kill(&on_port(mixed, vec![100, 200]), &[]).unwrap_err().contains("PID 200"));
        // The unit's own process and its worker (it started between the diagnosis and now).
        assert!(kill(&on_port(nginx.clone(), vec![100]), &[100]).unwrap_err().contains("this service's own process (PID 100)"));
        assert!(kill(&on_port(nginx.clone(), vec![101]), &[100]).unwrap_err().contains("this service's own process (PID 101)"));
        // This daemon, whatever its image.
        let me = std::process::id();
        assert!(kill(&on_port(vec![(me, NGINX, 1, 0)], vec![me]), &[]).unwrap_err().contains("not one of EnvKit's programs"));
        // The pid the diagnosis named is gone and the port is free: nothing to end.
        assert_eq!(repair_kill_targets(&procs(vec![(100, NGINX, 1, 1)]), services, 3306, &[]).unwrap(), vec![]);
        // A holder that can't be seen, a scan that fails, a holder that is gone by now.
        assert!(kill(&on_port(vec![], vec![0]), &[]).unwrap_err().contains("can't see"));
        assert!(kill(&on_port(vec![], vec![]), &[]).unwrap_err().contains("can't see"));
        assert!(repair_kill_targets(&Procs(vec![], None), services, 3306, &[]).unwrap_err().contains("could not be checked"));
        assert!(kill(&on_port(vec![], vec![77]), &[]).unwrap_err().contains("not one of EnvKit's programs"));
    }

    #[test]
    fn the_run_folder_loses_its_pid_files_and_nothing_else() {
        let d = tempfile::tempdir().unwrap();
        for f in ["nginx.pid", "dev-shop.pid", "process-shop-1.pid", "envkitd.lock", "mysqld.sock", "pid"] {
            std::fs::write(d.path().join(f), "1").unwrap();
        }
        std::fs::create_dir_all(d.path().join("nginx")).unwrap();
        std::fs::write(d.path().join("nginx").join("nginx.pid"), "1").unwrap();
        std::fs::create_dir_all(d.path().join("folder.pid")).unwrap();
        assert_eq!(clear_run_dir(d.path()), 3);
        let mut left: Vec<String> = std::fs::read_dir(d.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["envkitd.lock", "folder.pid", "mysqld.sock", "nginx", "pid"]);
        assert!(d.path().join("nginx").join("nginx.pid").exists(), "the server's own pid file in its folder stays");
        assert_eq!(clear_run_dir(&d.path().join("missing")), 0);
    }
}
