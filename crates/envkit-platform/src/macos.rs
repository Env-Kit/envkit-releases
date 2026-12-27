//! macOS implementation: `lsof` for listening sockets (one scan for all of them, as the
//! Electron app does), libproc for process images and children, `kill(2)` for signals.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use nix::sys::signal::{kill, killpg, Signal as NixSignal};
use nix::unistd::Pid;

use crate::{Connection, Listener, Platform, ProbeError, Proto, Signal};

pub struct MacPlatform;

impl MacPlatform {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MacPlatform {
    fn default() -> Self {
        Self::new()
    }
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

/// Runs lsof with a deadline. lsof exits 1 when nothing matches, which is an answer,
/// not a failure; a missing lsof, a timeout or a signal is a failure.
fn lsof(args: &[&str]) -> Result<String, ProbeError> {
    let mut child = Command::new("/usr/sbin/lsof")
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| ProbeError::Failed(format!("lsof: {e}")))?;
    let mut out = child.stdout.take().ok_or_else(|| ProbeError::Failed("lsof: no stdout".into()))?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut s);
        s
    });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if std::time::Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ProbeError::Failed("lsof timed out".into()));
            }
            Err(e) => return Err(ProbeError::Failed(format!("lsof: {e}"))),
        }
    };
    if status.code().is_none() {
        return Err(ProbeError::Failed("lsof was killed".into()));
    }
    reader.join().map_err(|_| ProbeError::Failed("lsof reader".into()))
}

/// Parses `lsof -nP -iTCP -sTCP:LISTEN -FpfPn`: `p<pid>` starts a process, `f<fd>` a
/// file, `n<addr>:<port>` its address (`*:80`, `127.0.0.1:80`, `[::1]:80`).
pub fn parse_lsof(text: &str) -> Vec<Listener> {
    let mut by_socket: BTreeMap<(u8, IpAddr, u16), Vec<u32>> = BTreeMap::new();
    let mut pid = 0u32;
    for line in text.lines() {
        let (tag, rest) = line.split_at(line.len().min(1));
        match tag {
            "p" => pid = rest.parse().unwrap_or(0),
            "n" => {
                let Some((host, port)) = rest.rsplit_once(':') else { continue };
                let Ok(port) = port.parse::<u16>() else { continue };
                let host = host.trim_start_matches('[').trim_end_matches(']');
                let (v6, addr): (bool, IpAddr) = match host {
                    "*" => (false, IpAddr::from([0, 0, 0, 0])),
                    h => match h.split('%').next().unwrap_or(h).parse::<IpAddr>() {
                        Ok(a) => (a.is_ipv6(), a),
                        Err(_) => continue,
                    },
                };
                let pids = by_socket.entry((u8::from(v6), addr, port)).or_default();
                if pid > 0 && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
            _ => {}
        }
    }
    by_socket
        .into_iter()
        .map(|((v6, addr, port), pids)| Listener { proto: if v6 == 1 { Proto::Tcp6 } else { Proto::Tcp4 }, addr, port, inode: 0, pids })
        .collect()
}

/// libproc's record of `pid`; None when there is no such process.
fn bsdinfo(pid: u32) -> Option<libc::proc_bsdinfo> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: info is a zeroed proc_bsdinfo of exactly `size` bytes.
    let n = unsafe { libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
    (n == size).then_some(info)
}

impl Platform for MacPlatform {
    fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
        Ok(parse_lsof(&lsof(&["-nP", "-iTCP", "-sTCP:LISTEN", "-FpfPn"])?))
    }

    fn connections(&self) -> Result<Vec<Connection>, ProbeError> {
        Ok(crate::procnet::parse_lsof_connections(&lsof(&["-nP", "-iTCP", "-sTCP:ESTABLISHED", "-Fpn"])?))
    }

    fn is_alive(&self, pid: u32) -> bool {
        // kill(pid, 0) succeeds for a zombie too; ask libproc for the run state.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: info is a zeroed proc_bsdinfo of exactly `size` bytes.
        let n = unsafe { libc::proc_pidinfo(pid as i32, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
        n == size && info.pbi_status != libc::SZOMB
    }

    fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, ProbeError> {
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: buf is writable for its whole length.
        let n = unsafe { libc::proc_pidpath(pid as i32, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n > 0 {
            buf.truncate(n as usize);
            return Ok(Some(PathBuf::from(String::from_utf8_lossy(&buf).into_owned())));
        }
        if !self.is_alive(pid) {
            return Ok(None);
        }
        Err(ProbeError::Failed(format!("image of {pid}: {}", std::io::Error::last_os_error())))
    }

    fn process_started(&self, pid: u32) -> Option<u64> {
        let info = bsdinfo(pid)?;
        Some(info.pbi_start_tvsec.wrapping_mul(1_000_000).wrapping_add(info.pbi_start_tvusec))
    }

    fn parent(&self, pid: u32) -> Option<u32> {
        bsdinfo(pid).map(|i| i.pbi_ppid)
    }

    fn process_group(&self, pid: u32) -> Option<u32> {
        nix::unistd::getpgid(Some(Pid::from_raw(pid as i32))).ok().map(|p| p.as_raw() as u32)
    }

    fn all_pids(&self) -> Vec<u32> {
        // SAFETY: a null buffer asks for the count; buf then holds `bytes` bytes of pids.
        let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if n <= 0 {
            return vec![];
        }
        let mut buf = vec![0i32; n as usize + 64];
        let bytes = (buf.len() * std::mem::size_of::<i32>()) as i32;
        let n = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast(), bytes) };
        if n <= 0 {
            return vec![];
        }
        buf.truncate(n as usize);
        buf.into_iter().filter(|p| *p > 0).map(|p| p as u32).collect()
    }

    fn children(&self, pid: u32) -> Vec<u32> {
        let mut buf = vec![0i32; 1024];
        let bytes = (buf.len() * std::mem::size_of::<i32>()) as i32;
        // SAFETY: buf holds `bytes` bytes of pids.
        let n = unsafe { libc::proc_listchildpids(pid as i32, buf.as_mut_ptr().cast(), bytes) };
        if n <= 0 {
            return vec![];
        }
        buf.truncate(n as usize);
        buf.into_iter().filter(|p| *p > 0).map(|p| p as u32).filter(|p| self.is_alive(*p)).collect()
    }

    fn may_signal(&self, pid: u32) -> bool {
        kill(Pid::from_raw(pid as i32), None).is_ok()
    }

    fn signal(&self, pid: u32, sig: Signal) -> Result<(), ProbeError> {
        kill(Pid::from_raw(pid as i32), to_nix(sig)).map_err(|e| ProbeError::Failed(format!("kill {pid}: {e}")))
    }

    fn signal_group(&self, pgid: u32, sig: Signal) -> Result<(), ProbeError> {
        killpg(Pid::from_raw(pgid as i32), to_nix(sig)).map_err(|e| ProbeError::Failed(format!("killpg {pgid}: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn parses_lsof_field_output() {
        let text = "p101\nf6\nPTCP\nn*:80\nf7\nPTCP\nn127.0.0.1:8443\np102\nf6\nPTCP\nn*:80\np103\nf9\nPTCP\nn[::1]:6379\nf10\nPTCP\nn[fe80::1%lo0]:5000\n";
        let ls = parse_lsof(text);
        let on80 = ls.iter().find(|l| l.port == 80).unwrap();
        assert_eq!(on80.pids, vec![101, 102], "a socket shared by master and worker");
        assert_eq!(ls.iter().find(|l| l.port == 6379).unwrap().proto, Proto::Tcp6);
        assert_eq!(ls.iter().find(|l| l.port == 8443).unwrap().addr, IpAddr::from([127, 0, 0, 1]));
        assert!(ls.iter().any(|l| l.port == 5000));
        assert!(parse_lsof("").is_empty());
    }

    #[test]
    fn sees_own_listener_with_our_pid() {
        let sock = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        let p = MacPlatform::new();
        let ls = p.listeners().unwrap();
        let mine = ls.iter().find(|l| l.port == port).expect("listener visible");
        assert!(mine.pids.contains(&std::process::id()));
    }

    #[test]
    fn own_process_image_children_and_group() {
        use std::os::unix::process::CommandExt;
        let p = MacPlatform::new();
        assert!(p.is_alive(std::process::id()));
        let exe = p.process_exe(std::process::id()).unwrap().unwrap();
        assert!(p.is_ours_to_signal(std::process::id(), &[exe]));
        let mut child = std::process::Command::new("/bin/sleep").arg("5").process_group(0).spawn().unwrap();
        assert_eq!(p.process_group(child.id()), Some(child.id()));
        assert!(p.children(std::process::id()).contains(&child.id()));
        let started = p.process_started(child.id()).expect("a live child has a start time");
        assert_eq!(p.process_started(child.id()), Some(started));
        assert_eq!(p.parent(child.id()), Some(std::process::id()));
        assert!(p.is_self_or_ancestor(std::process::id()) && !p.is_self_or_ancestor(child.id()));
        p.signal_group(child.id(), Signal::Kill).unwrap();
        child.wait().unwrap();
        assert!(!p.is_alive(child.id()));
        assert_eq!(p.process_exe(child.id()).unwrap(), None);
    }
}
