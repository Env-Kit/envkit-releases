//! Linux implementation: `/proc` for sockets and processes, `kill(2)` for signals.
//! No netstat/ss/lsof parsing.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use nix::sys::signal::{kill, killpg, Signal as NixSignal};
use nix::unistd::Pid;

use crate::procnet::{parse_connections, parse_listeners, socket_inode, ParseError};
use crate::{Connection, Listener, Platform, ProbeError, Proto, Signal};

pub struct LinuxPlatform {
    proc_root: PathBuf,
}

impl LinuxPlatform {
    pub fn new() -> Self {
        Self { proc_root: PathBuf::from("/proc") }
    }

    /// Socket inode → pids, from `/proc/<pid>/fd/*`. Processes we may not
    /// inspect (other users) are skipped; their sockets just have no pid.
    fn inode_owners(&self) -> Result<HashMap<u64, Vec<u32>>, ProbeError> {
        let mut map: HashMap<u64, Vec<u32>> = HashMap::new();
        let entries = fs::read_dir(&self.proc_root)
            .map_err(|e| ProbeError::Failed(format!("read /proc: {e}")))?;
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(fds) = fs::read_dir(entry.path().join("fd")) else { continue };
            for fd in fds.flatten() {
                if let Ok(target) = fs::read_link(fd.path()) {
                    if let Some(inode) = target.to_str().and_then(socket_inode) {
                        let pids = map.entry(inode).or_default();
                        if !pids.contains(&pid) {
                            pids.push(pid);
                        }
                    }
                }
            }
        }
        Ok(map)
    }

    fn read_table<T>(&self, name: &str, v6: bool, parse: fn(&str, bool) -> Result<Vec<T>, ParseError>) -> Result<Vec<T>, ProbeError> {
        let path = self.proc_root.join("net").join(name);
        match fs::read_to_string(&path) {
            Ok(text) => parse(&text, v6).map_err(|e| ProbeError::Failed(e.to_string())),
            // No tcp6 table means IPv6 is off in this kernel: nothing listens there.
            Err(e) if v6 && e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(ProbeError::Failed(format!("read {}: {e}", path.display()))),
        }
    }
}

impl Default for LinuxPlatform {
    fn default() -> Self {
        Self::new()
    }
}

/// nginx writes its title over its command line: `nginx: master process <program> <arguments>`,
/// in one piece. Our copy with the right to use ports 80/443 hides its `exe`, so this title is all
/// that says which program it is. Our copy's path has no space.
fn titled_program(argv0: &str) -> Option<&str> {
    argv0.strip_prefix("nginx: master process ")?.split(' ').next()
}

fn to_nix(sig: Signal) -> NixSignal {
    match sig {
        Signal::Term => NixSignal::SIGTERM,
        Signal::Quit => NixSignal::SIGQUIT,
        Signal::Int => NixSignal::SIGINT,
        Signal::Hup => NixSignal::SIGHUP,
        Signal::Kill => NixSignal::SIGKILL,
    }
}

impl Platform for LinuxPlatform {
    fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
        let owners = self.inode_owners()?;
        let mut out = Vec::new();
        for (name, v6, proto) in [("tcp", false, Proto::Tcp4), ("tcp6", true, Proto::Tcp6)] {
            for raw in self.read_table(name, v6, parse_listeners)? {
                out.push(Listener {
                    proto,
                    addr: raw.addr,
                    port: raw.port,
                    inode: raw.inode,
                    pids: owners.get(&raw.inode).cloned().unwrap_or_default(),
                });
            }
        }
        Ok(out)
    }

    fn connections(&self) -> Result<Vec<Connection>, ProbeError> {
        let owners = self.inode_owners()?;
        let mut out = Vec::new();
        for (name, v6) in [("tcp", false), ("tcp6", true)] {
            for (local, remote, inode) in self.read_table(name, v6, parse_connections)? {
                out.push(Connection { local, remote, pid: owners.get(&inode).and_then(|p| p.first().copied()) });
            }
        }
        Ok(out)
    }

    fn port_has_listener(&self, port: u16) -> Result<bool, ProbeError> {
        for (name, v6) in [("tcp", false), ("tcp6", true)] {
            if self.read_table(name, v6, parse_listeners)?.iter().any(|l| l.port == port) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn all_pids(&self) -> Vec<u32> {
        fs::read_dir(&self.proc_root)
            .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
            .unwrap_or_default()
    }

    fn is_alive(&self, pid: u32) -> bool {
        // A zombie still has a /proc entry; read its state.
        match fs::read_to_string(self.proc_root.join(pid.to_string()).join("stat")) {
            Ok(stat) => stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .map(|state| state != "Z" && state != "X")
                .unwrap_or(false),
            Err(_) => false,
        }
    }

    fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, ProbeError> {
        let dir = self.proc_root.join(pid.to_string());
        if !dir.exists() {
            return Ok(None);
        }
        match fs::read_link(dir.join("exe")) {
            Ok(p) => Ok(Some(p)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ProbeError::Failed(format!("exe of {pid}: {e}"))),
        }
    }

    fn process_group(&self, pid: u32) -> Option<u32> {
        let stat = fs::read_to_string(self.proc_root.join(pid.to_string()).join("stat")).ok()?;
        // After the `(comm)` field: state ppid pgrp ...
        stat.rsplit_once(')')?.1.split_whitespace().nth(2)?.parse().ok()
    }

    fn process_started(&self, pid: u32) -> Option<u64> {
        // Field 22 of stat: the start, in clock ticks since boot (the 20th after `(comm)`). The
        // boot time keeps two boots apart, where the same pid can start on the same tick.
        let stat = fs::read_to_string(self.proc_root.join(pid.to_string()).join("stat")).ok()?;
        let ticks: u64 = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
        let boot: u64 = fs::read_to_string(self.proc_root.join("stat")).ok()?.lines().find_map(|l| l.strip_prefix("btime "))?.trim().parse().ok()?;
        Some((boot << 32) | (ticks & 0xffff_ffff))
    }

    fn parent(&self, pid: u32) -> Option<u32> {
        let stat = fs::read_to_string(self.proc_root.join(pid.to_string()).join("stat")).ok()?;
        stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
    }

    fn children(&self, pid: u32) -> Vec<u32> {
        let Ok(rd) = fs::read_dir(&self.proc_root) else { return vec![] };
        rd.flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|child| {
                let stat = fs::read_to_string(self.proc_root.join(child.to_string()).join("stat")).unwrap_or_default();
                let mut f = stat.rsplit_once(')').map(|(_, r)| r.split_whitespace()).into_iter().flatten();
                let (state, ppid) = (f.next(), f.next());
                state != Some("Z") && ppid.and_then(|p| p.parse::<u32>().ok()) == Some(pid)
            })
            .collect()
    }

    fn process_argv0(&self, pid: u32) -> Option<PathBuf> {
        let raw = fs::read(self.proc_root.join(pid.to_string()).join("cmdline")).ok()?;
        let first = String::from_utf8_lossy(raw.split(|b| *b == 0).next()?).to_string();
        let program = titled_program(&first).unwrap_or(&first);
        (!program.is_empty()).then(|| PathBuf::from(program))
    }

    fn may_signal(&self, pid: u32) -> bool {
        kill(Pid::from_raw(pid as i32), None).is_ok()
    }

    fn signal(&self, pid: u32, sig: Signal) -> Result<(), ProbeError> {
        kill(Pid::from_raw(pid as i32), to_nix(sig))
            .map_err(|e| ProbeError::Failed(format!("kill {pid}: {e}")))
    }

    fn signal_group(&self, pgid: u32, sig: Signal) -> Result<(), ProbeError> {
        killpg(Pid::from_raw(pgid as i32), to_nix(sig))
            .map_err(|e| ProbeError::Failed(format!("killpg {pgid}: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn sees_own_listener_with_our_pid() {
        let sock = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        let p = LinuxPlatform::new();
        let ls = p.listeners().unwrap();
        let mine = ls.iter().find(|l| l.port == port).expect("listener visible");
        assert!(mine.pids.contains(&std::process::id()));
        assert!(matches!(p.port_state(port), crate::PortState::InUse { .. }));
    }

    #[test]
    fn closed_port_is_free() {
        // A parallel test may bind the port we just freed, so try a few fresh ones;
        // a probe that never says Free would fail every time.
        let states: Vec<_> = (0..10)
            .map(|_| {
                let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
                LinuxPlatform::new().port_state(port)
            })
            .collect();
        assert!(states.contains(&crate::PortState::Free), "{states:?}");
    }

    #[test]
    fn children_of_this_process() {
        let mut c = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let kids = LinuxPlatform::new().children(std::process::id());
        let _ = c.kill();
        let _ = c.wait();
        assert!(kids.contains(&c.id()), "{kids:?}");
        assert!(!LinuxPlatform::new().children(std::process::id()).contains(&c.id()), "a reaped child is gone");
    }

    #[test]
    fn missing_proc_is_unknown() {
        let p = LinuxPlatform { proc_root: PathBuf::from("/nonexistent-proc") };
        assert!(matches!(p.port_state(80), crate::PortState::Unknown(_)));
    }

    #[test]
    fn own_process_is_alive_and_has_exe() {
        let p = LinuxPlatform::new();
        assert!(p.is_alive(std::process::id()));
        let exe = p.process_exe(std::process::id()).unwrap().unwrap();
        assert!(p.is_ours_to_signal(std::process::id(), &[exe]));
        assert!(!p.is_ours_to_signal(std::process::id(), &[PathBuf::from("/usr/sbin/nginx")]));
    }

    #[test]
    fn group_and_argv0_of_a_child() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("sleep").arg("5").process_group(0).spawn().unwrap();
        let p = LinuxPlatform::new();
        assert_eq!(p.process_group(child.id()), Some(child.id()));
        // Until the child has exec'd, its cmdline is the parent's (or empty).
        let mut argv0 = None;
        for _ in 0..100 {
            argv0 = p.process_argv0(child.id());
            if argv0.as_deref() == Some(std::path::Path::new("sleep")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(argv0, Some(PathBuf::from("sleep")));
        assert_eq!(p.process_group(std::process::id()), Some(nix::unistd::getpgrp().as_raw() as u32));
        child.kill().unwrap();
        child.wait().unwrap();
    }

    // The copy of nginx that may use ports 80/443: `exe` can't be read and nginx wrote its title
    // over argv, so after a crash of the daemon it was "another program" on port 80.
    #[test]
    fn the_low_ports_nginx_is_known_by_its_title() {
        let d = tempfile::tempdir().unwrap();
        let nginx = PathBuf::from("/usr/local/lib/envkit/bin/nginx");
        let process = |pid: &str, cmdline: &str| {
            std::fs::create_dir(d.path().join(pid)).unwrap();
            // Not a link: reading it fails, as for a process with file capabilities.
            std::fs::write(d.path().join(pid).join("exe"), "").unwrap();
            std::fs::write(d.path().join(pid).join("cmdline"), cmdline).unwrap();
        };
        process("70", "nginx: master process /usr/local/lib/envkit/bin/nginx -p /data/run/nginx/ -g daemon off;\0\0");
        process("71", "nginx: master process /usr/sbin/nginx -g daemon on; master_process on;\0");
        process("72", "nginx: worker process\0");
        process("73", "/usr/local/lib/envkit/bin/nginx\0-p\0/data/run/nginx/\0");
        let p = LinuxPlatform { proc_root: d.path().to_path_buf() };
        let ours = |pid| p.is_ours_to_signal(pid, std::slice::from_ref(&nginx));
        assert!(ours(70));
        assert!(!ours(71), "the distribution's own nginx");
        assert!(!ours(72));
        assert!(ours(73), "before it wrote its title");
    }

    #[test]
    fn start_time_and_parent_of_a_child() {
        let p = LinuxPlatform::new();
        let mut a = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let started = p.process_started(a.id()).expect("a live child has a start time");
        assert_eq!(p.process_started(a.id()), Some(started), "stable for one process");
        assert_eq!(p.parent(a.id()), Some(std::process::id()));
        assert!(p.is_self_or_ancestor(std::process::id()));
        assert!(p.is_self_or_ancestor(p.parent(std::process::id()).unwrap()), "the test runner that started us");
        assert!(!p.is_self_or_ancestor(a.id()), "a child is not an ancestor");
        a.kill().unwrap();
        a.wait().unwrap();
        assert_eq!(p.process_started(a.id()), None, "a reaped process has none");
    }

    #[test]
    fn reaped_child_is_gone() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let p = LinuxPlatform::new();
        assert!(!p.is_alive(pid));
        assert_eq!(p.process_exe(pid).unwrap(), None);
    }
}
