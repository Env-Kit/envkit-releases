//! OS layer for the EnvKit engine.
//!
//! Everything the engine asks the OS goes through [`Platform`]. Probes return
//! [`ProbeError`] when they cannot answer; callers must treat that as "unknown",
//! never as "free" or "not running" (a failed netstat read as "nothing on port
//! 80" starts a restart loop).

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

pub mod procnet;
pub mod netif;
pub mod restricted;
pub mod error_mode;
pub mod acl;
pub mod taskbar_theme;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "macos")]
pub mod macos;

#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    #[error("probe failed: {0}")]
    Failed(String),
    #[error("not supported on this platform: {0}")]
    Unsupported(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp4,
    Tcp6,
}

/// A listening TCP socket and, when the OS lets us see it, the process holding it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Listener {
    pub proto: Proto,
    pub addr: IpAddr,
    pub port: u16,
    pub inode: u64,
    /// Every pid holding the socket (a forked master/worker pair shares it).
    pub pids: Vec<u32>,
}

/// One established TCP connection as this computer lists it: its own end, the other end, and the
/// process of its own end when that can be told. A connection within the computer is in the list
/// twice, once from each end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub pid: Option<u32>,
}

/// Who is connected to the server on `port`: the process at the other end of each connection,
/// None for one that can't be told (another computer, another user's process).
pub fn clients_of(port: u16, all: &[Connection]) -> Vec<Option<u32>> {
    // A server on `::` lists a client of 127.0.0.1 as ::ffff:127.0.0.1.
    let same = |a: SocketAddr, b: SocketAddr| a.port() == b.port() && a.ip().to_canonical() == b.ip().to_canonical();
    let other_end = |c: &Connection| all.iter().find(|o| same(o.local, c.remote) && same(o.remote, c.local)).and_then(|o| o.pid);
    all.iter().filter(|c| c.local.port() == port).map(other_end).collect()
}

/// What we know about a port before binding it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortState {
    Free,
    /// Held by these pids (empty when the socket's owner is invisible to us,
    /// e.g. another user's process).
    InUse { pids: Vec<u32> },
    /// The probe failed. Never read this as free.
    Unknown(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Term,
    Quit,
    Int,
    Hup,
    Kill,
}

impl Signal {
    pub fn name(self) -> &'static str {
        match self {
            Signal::Term => "TERM",
            Signal::Quit => "QUIT",
            Signal::Int => "INT",
            Signal::Hup => "HUP",
            Signal::Kill => "KILL",
        }
    }

    pub fn parse(s: &str) -> Option<Signal> {
        match s.to_ascii_uppercase().trim_start_matches("SIG") {
            "TERM" => Some(Signal::Term),
            "QUIT" => Some(Signal::Quit),
            "INT" => Some(Signal::Int),
            "HUP" => Some(Signal::Hup),
            "KILL" => Some(Signal::Kill),
            _ => None,
        }
    }
}

pub trait Platform: Send + Sync {
    /// All listening TCP sockets with their owning pids.
    fn listeners(&self) -> Result<Vec<Listener>, ProbeError>;

    fn port_state(&self, port: u16) -> PortState {
        match self.listeners() {
            Err(e) => PortState::Unknown(e.to_string()),
            Ok(ls) => {
                let on_port: Vec<Listener> = ls.into_iter().filter(|l| l.port == port).collect();
                if on_port.is_empty() {
                    return PortState::Free;
                }
                let mut pids: Vec<u32> = on_port.into_iter().flat_map(|l| l.pids).collect();
                pids.sort_unstable();
                pids.dedup();
                PortState::InUse { pids }
            }
        }
    }

    /// Whether any socket listens on `port` (owner not needed).
    fn port_has_listener(&self, port: u16) -> Result<bool, ProbeError> {
        Ok(self.listeners()?.iter().any(|l| l.port == port))
    }

    /// All established TCP connections (see [`Connection`]).
    fn connections(&self) -> Result<Vec<Connection>, ProbeError> {
        Err(ProbeError::Unsupported("connections"))
    }

    fn is_alive(&self, pid: u32) -> bool;

    /// The executable image of `pid`. `Ok(None)` when the process is gone.
    fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, ProbeError>;

    /// Whether a process with this pid exists, including one this process may not open, where
    /// [`Platform::is_alive`] says false (Windows: an elevated process seen from a non-elevated
    /// one, such as the classic EnvKit's services, which it ran as administrator).
    fn exists(&self, pid: u32) -> bool {
        self.is_alive(pid)
    }

    /// Whether this process may end `pid`. False on Windows for an elevated process seen from a
    /// non-elevated one; true where the OS can't tell before trying.
    fn can_end(&self, _pid: u32) -> bool {
        true
    }

    /// The same question before asking a program outside EnvKit to stop, answered on unix too:
    /// false for another user's process (a web server started with sudo).
    fn may_signal(&self, pid: u32) -> bool {
        self.can_end(pid)
    }

    /// Every process id on the machine (best effort; empty when the list can't be read).
    fn all_pids(&self) -> Vec<u32> {
        vec![]
    }

    /// When `pid` started, as a number that differs for any two processes that ever had the same
    /// pid on this machine (Windows: creation time; Linux: boot time + start tick; macOS: start
    /// time). A pid alone does not name a process: the OS hands the number out again. None when
    /// it can't be read (the process is gone, or not ours to look at).
    fn process_started(&self, _pid: u32) -> Option<u64> {
        None
    }

    /// The parent of `pid`, when it can be told.
    fn parent(&self, _pid: u32) -> Option<u32> {
        None
    }

    /// Whether `pid` is this process or one it descends from (the shell, terminal or service
    /// manager that started the daemon). Never a target of a signal, whatever a pid file says.
    fn is_self_or_ancestor(&self, pid: u32) -> bool {
        let mut cur = std::process::id();
        for _ in 0..64 {
            if cur == pid {
                return true;
            }
            match self.parent(cur) {
                Some(p) if p != 0 && p != cur => cur = p,
                _ => return false,
            }
        }
        false
    }

    fn signal(&self, pid: u32, sig: Signal) -> Result<(), ProbeError>;

    /// Process group id. Readable even for processes whose /proc entries are
    /// root-owned (a binary with file capabilities is not "dumpable").
    fn process_group(&self, _pid: u32) -> Option<u32> {
        None
    }

    /// argv[0] of `pid` (also readable for non-dumpable processes).
    fn process_argv0(&self, _pid: u32) -> Option<PathBuf> {
        None
    }

    /// The processes that have the file or folder `path` open: also as their program, as a
    /// library, or as their working directory. Windows only, where that keeps it from being
    /// removed; unix removes it all the same. Empty when none is known.
    fn path_users(&self, _path: &Path) -> Vec<u32> {
        vec![]
    }

    /// Live (non-zombie) children of `pid`.
    fn children(&self, _pid: u32) -> Vec<u32> {
        vec![]
    }

    /// Signal a whole process group (children we spawn lead their own group).
    fn signal_group(&self, pgid: u32, sig: Signal) -> Result<(), ProbeError>;

    /// Called right after spawning a service that leads its own group. Unix does this
    /// at spawn (`process_group(0)`); Windows has no groups and puts the process in a
    /// job object instead, which `process_group` and `signal_group` then use.
    fn adopt(&self, _pid: u32) -> Result<(), ProbeError> {
        Ok(())
    }

    /// The process spawned as `pid` has been reaped and nothing of its group is to be ended:
    /// forget the group. Windows closes the job once it is empty (a job that still has members
    /// is kept until they are gone, so nothing is ended here); a no-op elsewhere.
    fn release(&self, _pid: u32) {}

    /// A pid is ours to signal only when its image is one of the binaries we
    /// launch. A recycled pid that now belongs to someone else is never touched
    /// (`isOursToSignal`, services/pid-ownership.ts in the Electron app).
    fn is_ours_to_signal(&self, pid: u32, our_binaries: &[PathBuf]) -> bool {
        match self.process_exe(pid) {
            // Under a binfmt emulator (an x86_64 build on arm64) exe is the emulator itself.
            Ok(Some(exe)) if !is_emulator(&exe) => our_binaries.iter().any(|b| same_file(b, &exe)),
            Ok(None) => false,
            // exe unreadable (a capped binary) or an emulator: fall back to argv[0], which we set.
            _ => self.process_argv0(pid).is_some_and(|a| our_binaries.iter().any(|b| b == &a)),
        }
    }
}

/// Binfmt interpreters that show up as `/proc/<pid>/exe` for emulated programs.
pub fn is_emulator(exe: &Path) -> bool {
    let name = exe.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name == "rosetta" || name.starts_with("qemu-") || name == "FEXInterpreter" || name.starts_with("box64")
}

fn same_file(a: &Path, b: &Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    ca == cb
}

/// Which folder a path is, whatever it is called: a rename or a move on the same volume keeps it.
/// `born_ns` (the creation time) belongs to it because ext4, xfs and btrfs give a freed file number
/// to the next new folder: `rm -rf shop && git clone blog` must not make `blog` the old `shop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderId {
    pub volume: u64,
    pub file: u64,
    pub born_ns: u128,
}

/// The [`FolderId`] of the folder at `path` (a link's target). `None` when it can't be read or the
/// file system keeps no file number or no creation time: "not known", never "another folder".
pub fn folder_id(path: &Path) -> Option<FolderId> {
    let (volume, file, born) = folder_numbers(path)?;
    let born_ns = born.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    (file != 0 && born_ns != 0).then_some(FolderId { volume, file, born_ns })
}

#[cfg(unix)]
fn folder_numbers(path: &Path) -> Option<(u64, u64, std::time::SystemTime)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok().filter(|m| m.is_dir())?;
    Some((m.dev(), m.ino(), m.created().ok()?))
}

#[cfg(windows)]
fn folder_numbers(path: &Path) -> Option<(u64, u64, std::time::SystemTime)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
    // No access asked for, everything shared: the handle never stands in the way of a rename.
    let folder = std::fs::OpenOptions::new().access_mode(0).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path).ok()?;
    let meta = folder.metadata().ok().filter(|m| m.is_dir())?;
    // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is a valid value (plain integers).
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `folder` is an open handle for the whole call and `info` is writable.
    if unsafe { GetFileInformationByHandle(folder.as_raw_handle(), &mut info) } == 0 {
        return None;
    }
    let file = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((u64::from(info.dwVolumeSerialNumber), file, meta.created().ok()?))
}

#[cfg(not(any(unix, windows)))]
fn folder_numbers(_path: &Path) -> Option<(u64, u64, std::time::SystemTime)> {
    None
}

/// The one platform instance of this process. Windows keeps each spawned group's job object in
/// the instance, so whoever adopts a process and whoever later ends or releases its group must
/// use the same one: a job adopted on a throwaway [`current`] is never found again, and its
/// handle stays open until the process ends.
pub fn shared() -> std::sync::Arc<dyn Platform> {
    static SHARED: std::sync::OnceLock<std::sync::Arc<dyn Platform>> = std::sync::OnceLock::new();
    SHARED.get_or_init(|| std::sync::Arc::from(current())).clone()
}

/// The platform this build runs on (a new instance; see [`shared`]).
pub fn current() -> Box<dyn Platform> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::LinuxPlatform::new())
    }
    #[cfg(windows)]
    {
        Box::new(windows::WindowsPlatform::new())
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(macos::MacPlatform::new())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        Box::new(unsupported::Unsupported)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported {
    use super::*;
    pub struct Unsupported;
    impl Platform for Unsupported {
        fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
            Err(ProbeError::Unsupported("listeners"))
        }
        fn is_alive(&self, _pid: u32) -> bool {
            false
        }
        fn process_exe(&self, _pid: u32) -> Result<Option<PathBuf>, ProbeError> {
            Err(ProbeError::Unsupported("process_exe"))
        }
        fn signal(&self, _pid: u32, _sig: Signal) -> Result<(), ProbeError> {
            Err(ProbeError::Unsupported("signal"))
        }
        fn signal_group(&self, _pgid: u32, _sig: Signal) -> Result<(), ProbeError> {
            Err(ProbeError::Unsupported("signal_group"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On every platform, with real sockets: the client's process is told, and a closed
    /// connection is none.
    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    fn a_connected_client_is_seen_with_its_process() {
        for (bind, to) in [("127.0.0.1:0", "127.0.0.1"), ("[::]:0", "127.0.0.1"), ("[::1]:0", "::1")] {
            // No IPv6 on this computer, or an IPv6 socket that takes no IPv4.
            let Ok(server) = std::net::TcpListener::bind(bind) else { continue };
            let port = server.local_addr().unwrap().port();
            let see = || clients_of(port, &current().connections().unwrap());
            assert_eq!(see(), vec![], "{bind}: a listener alone");
            let Ok(client) = std::net::TcpStream::connect((to, port)) else { continue };
            let held = server.accept().unwrap();
            assert_eq!(see(), vec![Some(std::process::id())], "{bind}");
            drop((client, held));
            assert_eq!(see(), vec![], "{bind}: closed");
        }
    }

    struct Fake(Result<Vec<Listener>, String>);
    impl Platform for Fake {
        fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
            self.0.clone().map_err(ProbeError::Failed)
        }
        fn is_alive(&self, _: u32) -> bool {
            true
        }
        fn process_exe(&self, _: u32) -> Result<Option<PathBuf>, ProbeError> {
            Ok(None)
        }
        fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
        fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
            Ok(())
        }
    }

    fn l(port: u16, pids: Vec<u32>) -> Listener {
        Listener { proto: Proto::Tcp4, addr: "127.0.0.1".parse().unwrap(), port, inode: 1, pids }
    }

    #[test]
    fn a_folder_keeps_its_id_when_it_is_renamed() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("shop"), t.path().join("shop-v2"));
        std::fs::create_dir(&a).unwrap();
        let Some(id) = folder_id(&a) else {
            assert_eq!(std::env::consts::OS, "linux", "NTFS and APFS have both numbers");
            return; // a file system without creation times
        };
        std::fs::rename(&a, &b).unwrap();
        assert_eq!((folder_id(&b), folder_id(&a)), (Some(id), None));
        std::fs::create_dir(&a).unwrap();
        assert_ne!(folder_id(&a), Some(id), "a new folder under the old name is another one");
        std::fs::write(t.path().join("file"), "x").unwrap();
        assert_eq!(folder_id(&t.path().join("file")), None);
    }

    #[test]
    fn failed_probe_is_unknown_never_free() {
        let p = Fake(Err("permission denied".into()));
        assert!(matches!(p.port_state(80), PortState::Unknown(_)));
    }

    #[test]
    fn port_state_collects_pids() {
        let p = Fake(Ok(vec![l(80, vec![7, 3]), l(80, vec![3]), l(443, vec![9])]));
        assert_eq!(p.port_state(80), PortState::InUse { pids: vec![3, 7] });
        assert_eq!(p.port_state(8080), PortState::Free);
    }

    #[test]
    fn invisible_owner_is_in_use_not_free() {
        let p = Fake(Ok(vec![l(5432, vec![])]));
        assert_eq!(p.port_state(5432), PortState::InUse { pids: vec![] });
    }

    #[test]
    fn signal_names_parse() {
        assert_eq!(Signal::parse("SIGQUIT"), Some(Signal::Quit));
        assert_eq!(Signal::parse("term"), Some(Signal::Term));
        assert_eq!(Signal::parse("USR9"), None);
    }

    #[test]
    fn unknown_exe_is_never_ours() {
        let p = Fake(Ok(vec![]));
        assert!(!p.is_ours_to_signal(42, &[PathBuf::from("/usr/sbin/nginx")]));
    }

    #[test]
    fn own_pid_and_its_ancestors_are_never_a_target() {
        struct Tree;
        impl Platform for Tree {
            fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
                Ok(vec![])
            }
            fn is_alive(&self, _: u32) -> bool {
                true
            }
            fn process_exe(&self, _: u32) -> Result<Option<PathBuf>, ProbeError> {
                Ok(None)
            }
            fn signal(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
                Ok(())
            }
            fn signal_group(&self, _: u32, _: Signal) -> Result<(), ProbeError> {
                Ok(())
            }
            // me → 4_000_000_001 → 4_000_000_002 → itself (a loop must end the walk).
            fn parent(&self, pid: u32) -> Option<u32> {
                match pid {
                    p if p == std::process::id() => Some(4_000_000_001),
                    4_000_000_001 => Some(4_000_000_002),
                    4_000_000_002 => Some(4_000_000_002),
                    _ => None,
                }
            }
        }
        let p = Tree;
        assert!(p.is_self_or_ancestor(std::process::id()));
        assert!(p.is_self_or_ancestor(4_000_000_001), "the parent");
        assert!(p.is_self_or_ancestor(4_000_000_002), "the grandparent");
        assert!(!p.is_self_or_ancestor(4_000_000_003));
        // Without a parent probe only this process itself is excluded.
        let f = Fake(Ok(vec![]));
        assert!(f.is_self_or_ancestor(std::process::id()));
        assert!(!f.is_self_or_ancestor(4_000_000_001));
    }

    #[test]
    fn emulators_are_recognised() {
        for e in ["/run/rosetta/rosetta", "/usr/bin/qemu-x86_64-static", "/usr/bin/FEXInterpreter", "/usr/local/bin/box64"] {
            assert!(is_emulator(Path::new(e)), "{e}");
        }
        for n in ["/usr/sbin/nginx", "/usr/sbin/php-fpm8.2", "/usr/bin/redis-server"] {
            assert!(!is_emulator(Path::new(n)), "{n}");
        }
    }
}
