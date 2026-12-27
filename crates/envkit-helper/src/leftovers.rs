//! Windows: services an earlier EnvKit left running as administrator, and a data folder it left
//! writable by administrators only.
//!
//! The classic (Electron) EnvKit runs elevated on Windows, so its nginx, PHP, MariaDB/MySQL,
//! PostgreSQL, Redis, … run as administrator too. After the switch to this build (which runs as
//! the user), any of them still running holds its port, and the app can neither inspect nor end
//! it ("port 10080 is in use by pid 55144", 2026-11-15). And a data folder the classic app
//! created as administrator (`C:\ProgramData\envkit`, the classic installer's default for a new
//! install) lets a normal user add files but not change the ones it wrote.
//!
//! - `stop-leftovers [--pids <pid,...>] [--dry-run] (--defaults | <data dir>...)`: every process
//!   whose image is inside `<data dir>\services\`. MariaDB/MySQL get their own shutdown event
//!   (`MySQLShutdown<pid>`, `mysqld<pid>_shutdown`; the classic app's services/mysql-stop.ts and
//!   envkit-platform's `set_shutdown_event`), PostgreSQL's postmaster a fast shutdown over its
//!   signal pipe (`\\.\pipe\pgsignal_<pid>`, what `pg_ctl stop -m fast` does), both then
//!   waited for. A database that does not stop is left running and reported, never killed.
//!   Everything else (web servers, PHP, Redis, MongoDB, Mailpit, …) is ended, as both apps
//!   stop them on Windows. `--pids` (the app's request: the ones it found it can't end) narrows
//!   that to those processes and their children (PostgreSQL backends, nginx workers, MySQL 8's
//!   server under its monitor), so the app's own services are never touched. A listed pid is
//!   still only a target when its image is in the services folder: nothing outside it ever is,
//!   whatever its name or pid. `--elevated-only` (an update over the new app) narrows it to
//!   processes known to run as administrator; one whose token can't be read is skipped.
//!
//!   This verb runs as administrator on a folder a normal user can write to (the image of a
//!   target, the files next to it and every pid file are the user's to plant), so it NEVER starts
//!   a program from there: no `pg_ctl`, no `mysqladmin`. It sets an event, writes one byte to a
//!   pipe, or ends a process, and nothing else.
//! - `repair-data-dir <data dir> <user SID>` / `repair-data-dir --defaults`: makes the data
//!   folder private to that user: a protected access list (full control for the user, SYSTEM and
//!   Administrators, nothing inherited from the parent) on it and on everything in it.
//!   Only a folder that holds EnvKit's `config.toml`, never a drive or a system/profile folder,
//!   never through a junction or symlink, and only a folder that user, Administrators or SYSTEM
//!   owns.
//!   `--defaults` (the installer) repairs the default data folders that sit outside the user
//!   profiles (`C:\ProgramData\envkit`, a custom `D:\envkit`), for the user at the desktop.
//!
//! `--defaults` folders: `datadir.txt` next to this helper (the classic installer's choice), the
//! user's pointer `%LOCALAPPDATA%\envkit.datadir`, `%LOCALAPPDATA%\envkit`, `%ProgramData%\envkit`.

use std::path::{Path, PathBuf};

use crate::HelperError;

type Result<T> = std::result::Result<T, HelperError>;

/// One process, as the enumeration sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    pub image: PathBuf,
    /// Runs as administrator; `None` when its token could not be read (unknown, never assumed).
    pub elevated: Option<bool>,
}

/// How a target is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Its shutdown event (MariaDB, MySQL; both the MySQL 8 monitor and its server).
    MysqlEvent,
    /// The postmaster: a fast shutdown (SIGINT) over its signal pipe.
    PgSignal,
    /// A PostgreSQL backend: ends with its postmaster, never on its own.
    PgChild,
    /// Ended (stateless, or stopped this way by both apps anyway).
    Kill,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub proc: ProcInfo,
    pub stop: Stop,
}

/// The file name in lower case (a Windows path read with either slash, on any OS: tests).
fn lower_name(p: &Path) -> String {
    p.to_string_lossy().rsplit(['\\', '/']).next().unwrap_or_default().to_lowercase()
}

/// `image` is inside `dir` (Windows paths: case-insensitive, either slash).
pub fn is_under(image: &Path, dir: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    let (i, d) = (norm(image), norm(dir));
    let d = d.trim_end_matches('\\');
    !d.is_empty() && i.len() > d.len() + 1 && i.starts_with(d) && i.as_bytes()[d.len()] == b'\\'
}

/// PostgreSQL's signal pipe of a process (its src/port/kill.c `pgkill`, served by
/// src/backend/port/win32/signal.c).
pub fn pg_signal_pipe(pid: u32) -> String {
    format!(r"\\.\pipe\pgsignal_{pid}")
}

/// SIGINT in PostgreSQL's Windows signal numbers: the postmaster's fast shutdown
/// (`pg_ctl stop -m fast`).
pub const PG_SIGINT: u8 = 2;

/// The names a MariaDB/MySQL shutdown event of `pid` can be opened by. Named objects live in the
/// creating process's session, so a helper in another session (a service, an ssh test) reaches it
/// through `Session\<n>\`.
pub fn mysql_event_names(pid: u32, session: Option<u32>) -> Vec<String> {
    let mut out = vec![];
    for base in [format!("MySQLShutdown{pid}"), format!("mysqld{pid}_shutdown")] {
        out.push(base.clone());
        if let Some(s) = session {
            out.push(format!("Session\\{s}\\{base}"));
        }
        out.push(format!("Global\\{base}"));
    }
    out
}

/// The processes to stop under these data folders, databases first.
/// `only`: when given, just these pids and their children.
/// `elevated_only`: just processes known to run as administrator (an update over the new app:
/// its own services run as the user and its daemon takes them back). One whose elevation is
/// unknown is not a target then.
pub fn plan(procs: &[ProcInfo], roots: &[PathBuf], only: Option<&[u32]>, elevated_only: bool, me: u32) -> Vec<Target> {
    let services: Vec<PathBuf> = roots.iter().map(|r| r.join("services")).collect();
    let listed = |p: &ProcInfo| only.is_none_or(|o| o.contains(&p.pid) || o.contains(&p.ppid));
    let in_services: Vec<&ProcInfo> = procs.iter().filter(|p| p.pid != me && p.pid != 0 && services.iter().any(|s| is_under(&p.image, s))).collect();
    let ours: Vec<&ProcInfo> = in_services.iter().copied().filter(|p| listed(p) && (!elevated_only || p.elevated == Some(true))).collect();
    let mut out: Vec<Target> = ours
        .iter()
        .map(|p| {
            let name = lower_name(&p.image);
            let stop = match name.as_str() {
                "mysqld.exe" | "mariadbd.exe" => Stop::MysqlEvent,
                // The postmaster is the postgres.exe whose parent is not a postgres.exe here (a
                // backend stays a backend when its postmaster is not a target itself).
                "postgres.exe" if in_services.iter().any(|q| q.pid == p.ppid && lower_name(&q.image) == "postgres.exe") => Stop::PgChild,
                "postgres.exe" => Stop::PgSignal,
                _ => Stop::Kill,
            };
            Target { proc: (*p).clone(), stop }
        })
        .collect();
    out.sort_by_key(|t| match t.stop {
        Stop::MysqlEvent | Stop::PgSignal => 0,
        Stop::PgChild => 1,
        Stop::Kill => 2,
    });
    out
}

/// A data folder named on the command line: absolute, and EnvKit's by what is in it: the
/// installed-services manifest (`services\manifest.json`, what the daemon itself goes by) for
/// stop-leftovers; for the repair `config.toml` too, or `config.toml` in a folder named envkit…
/// (a data folder with no service installed yet).
pub fn validate_root(p: &str, repair: bool) -> Result<PathBuf> {
    let path = PathBuf::from(p.trim());
    if !path.is_absolute() || path.parent().is_none() {
        return Err(HelperError::Invalid(format!("{p:?} is not an absolute folder")));
    }
    let manifest = path.join("services").join("manifest.json").is_file();
    let named = path.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("envkit"));
    let ok = if repair { path.join("config.toml").is_file() && (manifest || named) } else { manifest };
    if !ok {
        return Err(HelperError::Invalid(format!("{} is not an EnvKit data folder", path.display())));
    }
    Ok(path)
}

/// A string SID (`S-1-5-21-…`).
pub fn validate_sid(s: &str) -> Result<()> {
    let ok = s.strip_prefix("S-1-").is_some_and(|rest| !rest.is_empty() && rest.split('-').all(|part| !part.is_empty() && part.len() <= 10 && part.bytes().all(|b| b.is_ascii_digit())));
    if ok {
        Ok(())
    } else {
        Err(HelperError::Invalid(format!("{s:?} is not a SID")))
    }
}

/// Folders a repair never touches, even when one holds a config.toml: a drive, anything in
/// `system` (Windows, the program folders), and `exact` themselves (ProgramData, Users, a
/// profile and its AppData folders, where only an EnvKit folder below is fair).
pub fn repair_refused(dir: &Path, system: &[PathBuf], exact: &[PathBuf]) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let d = norm(dir);
    dir.parent().is_none() || d.len() <= 3 || system.iter().any(|p| norm(p) == d || is_under(dir, p)) || exact.iter().any(|p| norm(p) == d)
}

/// The `--defaults` data folders, in order, without duplicates (not checked for existence).
pub fn default_roots(helper_dir: Option<&Path>, local_app_data: Option<&Path>, program_data: Option<&Path>) -> Vec<PathBuf> {
    let read = |f: PathBuf| std::fs::read_to_string(f).ok().map(|t| t.trim().to_string()).filter(|t| t.len() > 3 && !t.chars().any(|c| (c as u32) < 0x20)).map(PathBuf::from).filter(|p| p.is_absolute());
    let mut out: Vec<PathBuf> = vec![];
    if let Some(d) = helper_dir {
        out.extend(read(d.join("datadir.txt")));
    }
    if let Some(l) = local_app_data {
        out.extend(read(l.join("envkit.datadir")));
        out.push(l.join("envkit"));
    }
    if let Some(p) = program_data {
        out.push(p.join("envkit"));
    }
    let mut seen: Vec<String> = vec![];
    out.retain(|p| {
        let k = p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
        if seen.contains(&k) {
            false
        } else {
            seen.push(k);
            true
        }
    });
    out
}

/// A default folder the installer repairs: outside every user profile (`<SystemDrive>\Users\…`),
/// where the user owns what is in it anyway.
pub fn outside_profiles(dir: &Path, users_dir: &Path) -> bool {
    !is_under(dir, users_dir)
}

#[cfg(windows)]
pub use sys::*;

#[cfg(windows)]
mod sys {
    use super::*;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe, WaitNamedPipeW};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, GetExitCodeProcess, OpenEventW, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, SetEvent, TerminateProcess, EVENT_MODIFY_STATE,
        PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: a handle this module opened and nobody else closes.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32, access: u32) -> Option<Handle> {
        // SAFETY: plain OpenProcess; the handle is owned by the returned Handle.
        let h = unsafe { OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Handle(h))
    }

    fn image(h: &Handle) -> Option<PathBuf> {
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        // SAFETY: buf holds len characters.
        if unsafe { QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }

    /// Whether the process runs as administrator; `None` when its token can't be opened or
    /// read. Unknown is never taken for elevated: a process can deny everyone its token, and
    /// `--elevated-only` must not pick one up for that.
    fn token_elevated(h: &Handle) -> Option<bool> {
        // SAFETY: a token of an opened process, read into a correctly sized struct and closed.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(h.0, TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let token = Handle(token);
            let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut len = 0u32;
            let ok = GetTokenInformation(token.0, TokenElevation, (&mut elev as *mut TOKEN_ELEVATION).cast(), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
            (ok != 0).then_some(elev.TokenIsElevated != 0)
        }
    }

    pub fn alive(pid: u32) -> bool {
        let Some(h) = open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
        let mut code = 0u32;
        // SAFETY: h is an open process handle.
        unsafe { GetExitCodeProcess(h.0, &mut code) != 0 && code == STILL_ACTIVE as u32 }
    }

    /// Every process this helper can look at, with its image and whether it is elevated.
    pub fn processes() -> Vec<ProcInfo> {
        let mut pairs = vec![];
        // SAFETY: Toolhelp snapshot walked with a correctly sized entry, then closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return vec![];
            }
            let snap = Handle(snap);
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap.0, &mut e);
            while ok != 0 {
                pairs.push((e.th32ProcessID, e.th32ParentProcessID));
                ok = Process32NextW(snap.0, &mut e);
            }
        }
        pairs
            .into_iter()
            .filter_map(|(pid, ppid)| {
                let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
                Some(ProcInfo { pid, ppid, image: image(&h)?, elevated: token_elevated(&h) })
            })
            .collect()
    }

    fn terminate(pid: u32) -> bool {
        match open(pid, PROCESS_TERMINATE) {
            // SAFETY: an open process handle with terminate access.
            Some(h) => unsafe { TerminateProcess(h.0, 1) != 0 },
            None => false,
        }
    }

    /// Sets the server's shutdown event (no program is run, no credentials).
    fn mysql_shutdown_event(pid: u32) -> Option<String> {
        let mut session = 0u32;
        // SAFETY: plain out-parameter call.
        let has_session = unsafe { ProcessIdToSessionId(pid, &mut session) } != 0;
        for name in mysql_event_names(pid, has_session.then_some(session)) {
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            // SAFETY: NUL-terminated name; the handle is closed by Handle.
            let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr()) };
            if h.is_null() {
                continue;
            }
            let h = Handle(h);
            // SAFETY: an event handle with modify access.
            if unsafe { SetEvent(h.0) } != 0 {
                return Some(name);
            }
        }
        None
    }

    /// Sends PostgreSQL signal `sig` to `pid` the way `pg_ctl`/`pgkill` do on Windows: one byte
    /// written to its signal pipe, echoed back. Nothing is run. The pipe is opened with an
    /// anonymous security level (its server can't impersonate this administrator), and it must be
    /// served by `pid` itself, so a pipe of that name made by another process gets nothing.
    pub fn pg_signal(pipe: &str, pid: u32, sig: u8) -> std::result::Result<(), String> {
        use std::io::{Read, Write};
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::SECURITY_ANONYMOUS;
        const ERROR_PIPE_BUSY: i32 = 231;
        let until = Instant::now() + Duration::from_secs(3);
        let mut file = loop {
            // security_qos_flags adds SECURITY_SQOS_PRESENT.
            match std::fs::OpenOptions::new().read(true).write(true).security_qos_flags(SECURITY_ANONYMOUS).open(pipe) {
                Ok(f) => break f,
                // Its one pipe instance is answering another signal.
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < until => {
                    let wide: Vec<u16> = pipe.encode_utf16().chain(Some(0)).collect();
                    // SAFETY: NUL-terminated name.
                    unsafe { WaitNamedPipeW(wide.as_ptr(), 500) };
                }
                Err(e) => return Err(format!("no signal pipe ({e})")),
            }
        };
        let handle = file.as_raw_handle() as HANDLE;
        let mut server = 0u32;
        // SAFETY: an open pipe handle and a plain out-parameter.
        if unsafe { GetNamedPipeServerProcessId(handle, &mut server) } == 0 || server != pid {
            return Err("its signal pipe is served by another process".into());
        }
        file.write_all(&[sig]).map_err(|e| format!("signal pipe: {e}"))?;
        // The echo, waited for with a limit (a read on a pipe that never answers would hang).
        loop {
            let mut avail = 0u32;
            // SAFETY: an open pipe handle; only the byte count is asked for.
            if unsafe { PeekNamedPipe(handle, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut avail, std::ptr::null_mut()) } == 0 {
                return Err(format!("signal pipe: {}", std::io::Error::last_os_error()));
            }
            if avail > 0 {
                break;
            }
            if Instant::now() >= until {
                return Err("its signal pipe did not answer".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mut echo = [0u8; 1];
        file.read_exact(&mut echo).map_err(|e| format!("signal pipe: {e}"))?;
        if echo[0] == sig {
            Ok(())
        } else {
            Err("its signal pipe answered something else".into())
        }
    }

    fn wait_gone(pids: &[u32], limit: Duration) {
        let until = Instant::now() + limit;
        while Instant::now() < until && pids.iter().any(|p| alive(*p)) {
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn label(p: &ProcInfo) -> String {
        format!("{} (PID {})", p.image.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), p.pid)
    }

    /// Stops the targets; Ok when every one is gone, Err when some still run.
    /// `elevated_only`: just processes running as administrator (an update over the new app: its
    /// own services run as the user and its daemon takes them back).
    pub fn stop_leftovers(roots: &[PathBuf], only: Option<&[u32]>, elevated_only: bool, dry_run: bool) -> Result<String> {
        stop_leftovers_within(roots, only, elevated_only, dry_run, Duration::from_secs(30))
    }

    /// [`stop_leftovers`] with the time the databases get to shut down.
    pub fn stop_leftovers_within(roots: &[PathBuf], only: Option<&[u32]>, elevated_only: bool, dry_run: bool, db_wait: Duration) -> Result<String> {
        // SAFETY: no arguments.
        let me = unsafe { GetCurrentProcessId() };
        let targets = plan(&processes(), roots, only, elevated_only, me);
        let mut lines: Vec<String> = vec![];
        if targets.is_empty() {
            return Ok(format!("nothing to stop under {}", roots.iter().map(|r| r.display().to_string()).collect::<Vec<_>>().join(", ")));
        }
        if dry_run {
            for t in &targets {
                lines.push(format!("would stop {} [{:?}] {}{}", label(&t.proc), t.stop, t.proc.image.display(), match t.proc.elevated {
                    Some(true) => " (elevated)",
                    Some(false) => "",
                    None => " (elevation unknown)",
                }));
            }
            return Ok(lines.join("\n"));
        }
        // Databases: their own clean stop, all at once, then one wait. Only ever an event or a
        // byte on a pipe: nothing next to the server is run (this helper is elevated, the folder
        // is the user's).
        let mut db_pids: Vec<u32> = vec![];
        for t in targets.iter().filter(|t| matches!(t.stop, Stop::MysqlEvent | Stop::PgSignal)) {
            match t.stop {
                Stop::MysqlEvent => match mysql_shutdown_event(t.proc.pid) {
                    Some(ev) => lines.push(format!("asked {} to shut down ({ev})", label(&t.proc))),
                    // MySQL 8's server answers to its monitor's event, which this loop sets too.
                    None if targets.iter().any(|m| m.proc.pid == t.proc.ppid && m.stop == Stop::MysqlEvent) => {}
                    None => lines.push(format!("{}: no shutdown event to set", label(&t.proc))),
                },
                _ => match pg_signal(&pg_signal_pipe(t.proc.pid), t.proc.pid, PG_SIGINT) {
                    Ok(()) => lines.push(format!("asked {} to shut down (fast shutdown over its signal pipe)", label(&t.proc))),
                    Err(e) => lines.push(format!("{}: {e}", label(&t.proc))),
                },
            }
            db_pids.push(t.proc.pid);
        }
        db_pids.extend(targets.iter().filter(|t| t.stop == Stop::PgChild).map(|t| t.proc.pid));
        wait_gone(&db_pids, db_wait);
        // Everything else is ended.
        let kills: Vec<u32> = targets.iter().filter(|t| t.stop == Stop::Kill).map(|t| t.proc.pid).collect();
        for t in targets.iter().filter(|t| t.stop == Stop::Kill) {
            if !terminate(t.proc.pid) && alive(t.proc.pid) {
                lines.push(format!("{}: could not end it", label(&t.proc)));
            }
        }
        wait_gone(&kills, Duration::from_secs(5));
        let left: Vec<&Target> = targets.iter().filter(|t| alive(t.proc.pid)).collect();
        for t in &targets {
            if !left.iter().any(|l| l.proc.pid == t.proc.pid) {
                lines.push(format!("stopped {}", label(&t.proc)));
            }
        }
        if left.is_empty() {
            return Ok(lines.join("\n"));
        }
        // A database that did not shut down is left running: never killed (data).
        lines.push(format!("still running: {}", left.iter().map(|t| label(&t.proc)).collect::<Vec<_>>().join(", ")));
        Err(HelperError::Command(lines.join("\n")))
    }

    /// The data folder made private to `sid`: a protected access list (no inheritance from the
    /// parent) with full control for that user, SYSTEM and Administrators, on the folder and on
    /// everything in it (envkit-platform acl.rs). This helper is elevated, so it follows no link:
    /// a folder that is, or sits below, a junction, a symlink or a mount point is refused, and so
    /// is one owned by anybody but that user, Administrators or SYSTEM (the old
    /// `icacls /grant` gave Modify on whatever a junction pointed at). Every item is changed
    /// through a handle opened on the item itself; a link inside the folder is not entered.
    pub fn repair_data_dir(dir: &Path, sid: &str) -> Result<String> {
        validate_sid(sid)?;
        let env = |keys: &[&str]| keys.iter().filter_map(|k| std::env::var_os(k).map(PathBuf::from)).collect::<Vec<_>>();
        let system = env(&["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]);
        let mut exact = env(&["ProgramData", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "PUBLIC", "ALLUSERSPROFILE"]);
        exact.push(users_dir());
        if repair_refused(dir, &system, &exact) {
            return Err(HelperError::Invalid(format!("{} is not a folder EnvKit repairs", dir.display())));
        }
        let out = envkit_platform::acl::protect_tree(dir, sid, true).map_err(HelperError::Invalid)?;
        if out.failed > 0 {
            return Err(HelperError::Command(format!("{}: private to {sid}, SYSTEM and Administrators, but not all of it: {}", dir.display(), out.summary())));
        }
        Ok(format!("{}: private to {sid}, SYSTEM and Administrators ({})", dir.display(), out.summary()))
    }

    /// The user at this session's desktop (the owner of its explorer.exe), else this process's
    /// user: whom the installer repairs the data folder for.
    pub fn desktop_user_sid() -> Option<String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::Security::{TokenUser, TOKEN_USER};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut mine = 0u32;
        // SAFETY: plain out-parameter call.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut mine) };
        let explorer = processes().into_iter().find(|p| {
            let mut s = u32::MAX;
            // SAFETY: plain out-parameter call.
            lower_name(&p.image) == "explorer.exe" && unsafe { ProcessIdToSessionId(p.pid, &mut s) } != 0 && s == mine
        });
        let process = match explorer.and_then(|e| open(e.pid, PROCESS_QUERY_LIMITED_INFORMATION)) {
            Some(h) => h,
            // SAFETY: the pseudo handle needs no closing; Handle's CloseHandle on it is a no-op.
            None => Handle(unsafe { GetCurrentProcess() }),
        };
        // SAFETY: a token read into an 8-byte aligned buffer; handles and the string SID freed.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(process.0, TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let token = Handle(token);
            let mut buf = vec![0u64; 64];
            let mut len = 0u32;
            if windows_sys::Win32::Security::GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len) == 0 {
                return None;
            }
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut sid: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
                return None;
            }
            let n = (0..).take_while(|i| *sid.add(*i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
            LocalFree(sid.cast());
            Some(s)
        }
    }

    /// `<SystemDrive>\Users`, the parent of the user profiles.
    pub fn users_dir() -> PathBuf {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        PathBuf::from(format!("{drive}\\Users"))
    }

    /// The `--defaults` folders on this machine.
    pub fn machine_default_roots() -> Vec<PathBuf> {
        let helper_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        let lad = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let pd = std::env::var_os("ProgramData").map(PathBuf::from);
        default_roots(helper_dir.as_deref(), lad.as_deref(), pd.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, ppid: u32, image: &str, elevated: bool) -> ProcInfo {
        ProcInfo { pid, ppid, image: PathBuf::from(image), elevated: Some(elevated) }
    }

    #[test]
    fn only_the_services_folder_is_a_target() {
        let root = PathBuf::from(r"C:\Users\me\AppData\Local\envkit");
        let procs = vec![
            p(10, 1, r"C:\Users\me\AppData\Local\envkit\services\nginx\1.28.0\nginx.exe", true),
            p(11, 10, r"c:/users/me/appdata/local/envkit/services/nginx/1.28.0/nginx.exe", true),
            // Same names elsewhere: never.
            p(12, 1, r"C:\laragon\bin\nginx\nginx.exe", true),
            p(13, 1, r"C:\Users\me\AppData\Local\envkit-dev\services\nginx\nginx.exe", true),
            p(14, 1, r"C:\Users\me\AppData\Local\envkit\tools\x.exe", true),
            p(15, 1, r"C:\Users\me\AppData\Local\envkit\services", true),
            // Its own pid never.
            p(99, 1, r"C:\Users\me\AppData\Local\envkit\services\x.exe", true),
        ];
        let t: Vec<u32> = plan(&procs, &[root], None, false, 99).iter().map(|t| t.proc.pid).collect();
        assert_eq!(t, vec![10, 11]);
    }

    #[test]
    fn databases_get_their_own_stop_first_and_pids_narrow_it() {
        let root = PathBuf::from(r"C:\ProgramData\envkit");
        let s = r"C:\ProgramData\envkit\services";
        let procs = vec![
            p(20, 1, &format!(r"{s}\php\8.4\php-cgi.exe"), true),
            p(21, 1, &format!(r"{s}\mysql\8.4\bin\mysqld.exe"), true),
            p(22, 21, &format!(r"{s}\mysql\8.4\bin\mysqld.exe"), true),
            p(30, 5, &format!(r"{s}\postgres\18\bin\postgres.exe"), true),
            p(31, 30, &format!(r"{s}\postgres\18\bin\postgres.exe"), true),
            p(40, 1, &format!(r"{s}\mariadb\11\bin\mariadbd.exe"), false),
            p(50, 1, &format!(r"{s}\redis\8\redis-server.exe"), false),
        ];
        let all = plan(&procs, std::slice::from_ref(&root), None, false, 1);
        let kind = |pid: u32| all.iter().find(|t| t.proc.pid == pid).unwrap().stop;
        assert_eq!(kind(21), Stop::MysqlEvent);
        assert_eq!(kind(22), Stop::MysqlEvent);
        assert_eq!(kind(30), Stop::PgSignal);
        assert_eq!(kind(31), Stop::PgChild);
        assert_eq!(kind(40), Stop::MysqlEvent);
        assert_eq!(kind(20), Stop::Kill);
        assert_eq!(kind(50), Stop::Kill);
        // Databases first, kills last.
        assert_eq!(all.last().unwrap().stop, Stop::Kill);
        assert!(matches!(all[0].stop, Stop::MysqlEvent | Stop::PgSignal));
        // The postmaster and MySQL 8's monitor bring their children; nothing else comes along, and a
        // listed pid outside the services folder is still no target.
        let mut only: Vec<u32> = plan(&procs, std::slice::from_ref(&root), Some(&[30, 21, 9999]), false, 1).iter().map(|t| t.proc.pid).collect();
        only.sort_unstable();
        assert_eq!(only, vec![21, 22, 30, 31]);
        let stranger = vec![p(9999, 1, r"C:\Windows\System32\svchost.exe", true)];
        assert!(plan(&stranger, &[root], Some(&[9999]), false, 1).is_empty());
    }

    #[test]
    fn elevated_only_takes_only_processes_known_to_be_elevated() {
        let root = PathBuf::from(r"C:\ProgramData\envkit");
        let s = r"C:\ProgramData\envkit\services";
        let procs = vec![
            p(10, 1, &format!(r"{s}\nginx\1.28.0\nginx.exe"), true),
            p(11, 1, &format!(r"{s}\redis\8\redis-server.exe"), false),
            // Its token could not be read: unknown, not "elevated".
            ProcInfo { pid: 12, ppid: 1, image: PathBuf::from(format!(r"{s}\php\8.4\php-cgi.exe")), elevated: None },
            ProcInfo { pid: 13, ppid: 1, image: PathBuf::from(format!(r"{s}\postgres\18\bin\postgres.exe")), elevated: None },
            p(14, 1, &format!(r"{s}\mariadb\11\bin\mariadbd.exe"), true),
        ];
        let pids = |elevated_only: bool, only: Option<&[u32]>| {
            let mut v: Vec<u32> = plan(&procs, std::slice::from_ref(&root), only, elevated_only, 1).iter().map(|t| t.proc.pid).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(pids(true, None), vec![10, 14]);
        // Naming an unknown one does not bring it in either.
        assert_eq!(pids(true, Some(&[12, 13, 14])), vec![14]);
        // Without the flag everything in the services folder is a target, as before.
        assert_eq!(pids(false, None), vec![10, 11, 12, 13, 14]);
    }

    #[test]
    fn a_backend_is_never_taken_for_its_postmaster() {
        let root = PathBuf::from(r"C:\ProgramData\envkit");
        let s = r"C:\ProgramData\envkit\services";
        let procs = vec![
            p(30, 5, &format!(r"{s}\postgres\18\bin\postgres.exe"), false),
            p(31, 30, &format!(r"{s}\postgres\18\bin\postgres.exe"), true),
            p(32, 30, &format!(r"{s}\postgres\18\bin\postgres.exe"), true),
        ];
        // Only a backend is listed (or only the backends are elevated): it is no postmaster, so it
        // gets no shutdown signal of its own (SIGINT to a backend cancels its query).
        let listed = plan(&procs, std::slice::from_ref(&root), Some(&[31]), false, 1);
        assert_eq!(listed.iter().map(|t| (t.proc.pid, t.stop)).collect::<Vec<_>>(), vec![(31, Stop::PgChild)]);
        let elevated = plan(&procs, &[root], None, true, 1);
        assert!(elevated.iter().all(|t| t.stop == Stop::PgChild), "{elevated:?}");
        assert_eq!(elevated.len(), 2);
    }

    #[test]
    fn the_shutdown_channels_are_named_after_the_pid_alone() {
        assert_eq!(pg_signal_pipe(4242), r"\\.\pipe\pgsignal_4242");
        assert_eq!(PG_SIGINT, 2);
        assert_eq!(
            mysql_event_names(77, Some(3)),
            vec!["MySQLShutdown77", r"Session\3\MySQLShutdown77", r"Global\MySQLShutdown77", "mysqld77_shutdown", r"Session\3\mysqld77_shutdown", r"Global\mysqld77_shutdown"]
        );
        assert_eq!(mysql_event_names(77, None).len(), 4);
    }

    /// The elevated stop never starts a program, and neither does the repair (its ACL is set
    /// through the Windows API, envkit_platform::acl): this file runs no program at all, and no
    /// client tool of a database is named in it. A change
    /// that brings `pg_ctl`/`mysqladmin` back (run from the user-writable data folder, as
    /// administrator) fails here.
    #[test]
    fn nothing_from_the_data_folder_is_ever_run() {
        // The shipped code: everything above the tests (which start real processes of their own).
        let src = include_str!("leftovers.rs").split("#[cfg(test)]").next().unwrap();
        assert!(src.contains("pub fn stop_leftovers("));
        let spawn = concat!("Command", "::new(");
        let spawns: Vec<&str> = src.match_indices(spawn).map(|(i, _)| src[i + spawn.len()..].split(')').next().unwrap_or_default()).collect();
        assert!(spawns.is_empty(), "leftovers.rs starts a program: {spawns:?}");
        for tool in ["pg_ctl", "mysqladmin", "mariadb-admin", "mysql", "psql"] {
            let exe = format!("{tool}.exe");
            assert!(!src.contains(&exe), "leftovers.rs names {exe}");
        }
        // No other way to start a process either.
        for api in [concat!("Create", "ProcessW"), concat!("Shell", "ExecuteW"), concat!("Shell", "ExecuteExW"), concat!("Win", "Exec")] {
            assert!(!src.contains(api), "leftovers.rs uses {api}");
        }
    }

    #[cfg(windows)]
    mod on_windows {
        use super::*;
        use std::os::windows::io::FromRawHandle;
        use std::time::{Duration, Instant};

        struct Child(std::process::Child);
        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        /// A server end of `pipe`, as a file (a client may connect before the server waits for it).
        fn pipe_server(pipe: &str) -> std::fs::File {
            use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
            use windows_sys::Win32::System::Pipes::CreateNamedPipeW;
            let wide: Vec<u16> = pipe.encode_utf16().chain(Some(0)).collect();
            // PIPE_ACCESS_DUPLEX, PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT: as PostgreSQL's.
            // SAFETY: NUL-terminated name, default security; the handle is owned by the File.
            let h = unsafe { CreateNamedPipeW(wide.as_ptr(), 3, 4 | 2, 1, 16, 16, 1000, std::ptr::null()) };
            assert_ne!(h, INVALID_HANDLE_VALUE, "{}", std::io::Error::last_os_error());
            // SAFETY: a handle this test just created.
            unsafe { std::fs::File::from_raw_handle(h as _) }
        }

        /// Reads the one signal byte a client sends, and echoes it (PostgreSQL's signal thread).
        fn serve_one(mut server: std::fs::File) -> std::thread::JoinHandle<Option<u8>> {
            use std::io::{Read, Write};
            std::thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(10);
                let mut b = [0u8; 1];
                // Until a client is there the read fails (the pipe is listening).
                while server.read_exact(&mut b).is_err() {
                    if Instant::now() > until {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = server.write_all(&b);
                let _ = server.flush();
                Some(b[0])
            })
        }

        #[test]
        fn a_fast_shutdown_is_one_byte_on_the_signal_pipe() {
            let me = std::process::id();
            // Not the real name: nothing else on the machine looks at this pipe.
            let pipe = format!(r"\\.\pipe\envkit-helper-test-pgsignal_{me}");
            let got = serve_one(pipe_server(&pipe));
            assert_eq!(pg_signal(&pipe, me, PG_SIGINT), Ok(()));
            assert_eq!(got.join().unwrap(), Some(PG_SIGINT));
        }

        #[test]
        fn a_signal_pipe_served_by_another_process_gets_nothing() {
            let me = std::process::id();
            let pipe = format!(r"\\.\pipe\envkit-helper-test-pgsignal-other_{me}");
            let server = pipe_server(&pipe);
            // The pipe is this test's, the target is some other pid: refused before anything is written.
            let err = pg_signal(&pipe, me.wrapping_add(4), PG_SIGINT).unwrap_err();
            assert!(err.contains("another process"), "{err}");
            let mut avail = 0u32;
            use std::os::windows::io::AsRawHandle;
            // SAFETY: an open pipe handle; only the byte count is asked for.
            unsafe { windows_sys::Win32::System::Pipes::PeekNamedPipe(server.as_raw_handle() as _, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut avail, std::ptr::null_mut()) };
            assert_eq!(avail, 0);
            // No pipe at all: an error, not a hang.
            assert!(pg_signal(&pg_signal_pipe(me), me, PG_SIGINT).is_err());
        }

        /// A data folder as a user could plant it: a "database" with a `pg_ctl`/`mysqladmin` and a
        /// pid file next to it. The stop asks (nothing answers), waits, and leaves the databases
        /// running; only the non-database is ended. Real processes (copies of ping.exe).
        #[test]
        fn a_database_that_does_not_stop_is_left_running_and_nothing_else_is_started() {
            let ping = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("PING.EXE");
            let t = tempfile::tempdir().unwrap();
            let services = t.path().join("services");
            let pg_bin = services.join("postgres").join("18").join("bin");
            let my_bin = services.join("mysql").join("8.4").join("bin");
            let web = services.join("nginx").join("1.28.0");
            for d in [&pg_bin, &my_bin, &web, &services.join("postgres").join("18").join("data")] {
                std::fs::create_dir_all(d).unwrap();
            }
            std::fs::write(services.join("manifest.json"), "{}").unwrap();
            let exe = |tool: &str| format!("{tool}.exe");
            let plant = |dir: &Path, name: &str| {
                std::fs::copy(&ping, dir.join(name)).unwrap();
                dir.join(name)
            };
            let (postgres, mysqld, nginx) = (plant(&pg_bin, "postgres.exe"), plant(&my_bin, "mysqld.exe"), plant(&web, "nginx.exe"));
            let planted = [plant(&pg_bin, &exe("pg_ctl")), plant(&my_bin, &exe("mysqladmin")), plant(&my_bin, &exe("mariadb-admin"))];
            let run = |image: &Path| Child(std::process::Command::new(image).args(["-n", "120", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap());
            let (mut pg, mut my, mut web_proc) = (run(&postgres), run(&mysqld), run(&nginx));
            std::fs::write(services.join("postgres").join("18").join("data").join("postmaster.pid"), format!("{}\n", pg.0.id())).unwrap();
            // The data folder as the process list spells it (a temp path can be a short name).
            let seen = processes().into_iter().find(|p| p.pid == pg.0.id()).expect("the planted postgres.exe is running");
            let root = seen.image.ancestors().nth(5).unwrap().to_path_buf();
            let pids = [pg.0.id(), my.0.id(), web_proc.0.id()];

            let dry = stop_leftovers(std::slice::from_ref(&root), Some(&pids), false, true).unwrap();
            assert!(dry.contains("[PgSignal]") && dry.contains("[MysqlEvent]") && dry.contains("[Kill]"), "{dry}");

            let report = stop_leftovers_within(&[root], Some(&pids), false, false, Duration::from_secs(1)).unwrap_err().to_string();
            assert!(report.contains("still running: ") && report.contains("postgres.exe") && report.contains("mysqld.exe"), "{report}");
            assert!(report.contains("stopped nginx.exe"), "{report}");
            assert!(pg.0.try_wait().unwrap().is_none(), "the database was ended: {report}");
            assert!(my.0.try_wait().unwrap().is_none(), "the database was ended: {report}");
            assert!(web_proc.0.wait().is_ok());
            // None of the planted tools runs (or is even looked at).
            let running = processes();
            for tool in &planted {
                let name = lower_name(tool);
                assert!(!running.iter().any(|p| lower_name(&p.image) == name && is_under(&p.image, t.path())), "{name} was started");
            }
        }
    }

    #[test]
    fn sids_and_folders_are_checked() {
        assert!(validate_sid("S-1-5-21-111-222-333-1001").is_ok());
        for bad in ["", "S-1-", "S-1-5-x", "Everyone", "S-1-5-21-1 & calc", "*S-1-5-32-545"] {
            assert!(validate_sid(bad).is_err(), "{bad}");
        }
        let system = vec![PathBuf::from(r"C:\Windows"), PathBuf::from(r"C:\Program Files")];
        let exact = vec![PathBuf::from(r"C:\ProgramData"), PathBuf::from(r"C:\Users\me")];
        let refused = |d: &str| repair_refused(Path::new(d), &system, &exact);
        assert!(refused(r"C:\"));
        assert!(refused(r"C:\ProgramData\"));
        assert!(refused(r"c:\users\me"));
        assert!(refused(r"C:\Windows\System32\envkit"));
        assert!(refused(r"C:\Program Files\EnvKit"));
        assert!(!refused(r"C:\ProgramData\envkit"));
        assert!(!refused(r"C:\Users\me\AppData\Local\envkit"));
        assert!(!refused(r"D:\envkit"));
    }

    #[test]
    fn default_roots_read_the_choice_files_first() {
        let t = tempfile::tempdir().unwrap();
        let inst = t.path().join("inst");
        let lad = t.path().join("lad");
        std::fs::create_dir_all(&inst).unwrap();
        std::fs::create_dir_all(&lad).unwrap();
        let custom = t.path().join("custom");
        std::fs::write(inst.join("datadir.txt"), format!("{}\r\n", custom.display())).unwrap();
        std::fs::write(lad.join("envkit.datadir"), "\0\0garbage").unwrap();
        let pd = t.path().join("pd");
        let roots = default_roots(Some(&inst), Some(&lad), Some(&pd));
        assert_eq!(roots, vec![custom, lad.join("envkit"), pd.join("envkit")]);
        // The same folder twice is listed once.
        std::fs::write(lad.join("envkit.datadir"), lad.join("envkit").display().to_string()).unwrap();
        assert_eq!(default_roots(None, Some(&lad), None), vec![lad.join("envkit")]);
    }

    #[test]
    fn profiles_are_left_to_their_owner() {
        let users = Path::new(r"C:\Users");
        assert!(!outside_profiles(Path::new(r"C:\Users\me\AppData\Local\envkit"), users));
        assert!(outside_profiles(Path::new(r"C:\ProgramData\envkit"), users));
        assert!(outside_profiles(Path::new(r"D:\envkit"), users));
    }
    /// The elevated repair never reaches through a junction, and what it leaves is
    /// private to the user it was asked for.
    #[cfg(windows)]
    #[test]
    fn the_repair_refuses_a_junction_and_makes_a_real_folder_private() {
        use envkit_platform::acl;
        let t = match std::env::var_os("ENVKIT_ACL_SCRATCH").filter(|v| !v.is_empty()) {
            Some(d) => {
                std::fs::create_dir_all(&d).unwrap();
                tempfile::tempdir_in(d).unwrap()
            }
            None => tempfile::tempdir().unwrap(),
        };
        let me = acl::current_user_sid().unwrap();
        let grant_users = |p: &Path| assert!(std::process::Command::new("icacls").arg(p).args(["/grant", "*S-1-5-32-545:(OI)(CI)RX"]).output().unwrap().status.success());
        // Someone else's folder that happens to look like a data folder.
        let victim = t.path().join("victim");
        std::fs::create_dir_all(victim.join("services")).unwrap();
        std::fs::write(victim.join("config.toml"), "").unwrap();
        std::fs::write(victim.join("services").join("manifest.json"), "{}").unwrap();
        grant_users(&victim);
        let before = acl::read_security(&victim.join("config.toml")).unwrap();
        let link = t.path().join("envkit");
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&victim).output().unwrap().status.success());
        // It passes the name and content checks (they look through the junction) ...
        let root = validate_root(&link.to_string_lossy(), true).unwrap();
        // ... and is refused for being a link, with nothing changed behind it.
        let e = repair_data_dir(&root, &me).unwrap_err().to_string();
        assert!(e.contains("junction"), "{e}");
        assert_eq!(acl::read_security(&victim.join("config.toml")).unwrap(), before);
        assert!(!acl::read_security(&victim).unwrap().protected);
        // A data folder below a junction: the same.
        std::fs::create_dir_all(victim.join("envkit-data")).unwrap();
        std::fs::write(victim.join("envkit-data").join("config.toml"), "").unwrap();
        let e = repair_data_dir(&link.join("envkit-data"), &me).unwrap_err().to_string();
        assert!(e.contains("junction"), "{e}");
        // The real folder: private afterwards, Users gone.
        std::fs::remove_dir(&link).unwrap();
        let real = t.path().join("envkit-real");
        std::fs::create_dir_all(real.join("certs")).unwrap();
        std::fs::write(real.join("config.toml"), "").unwrap();
        std::fs::write(real.join("certs").join("ca.key"), "k").unwrap();
        grant_users(&real);
        assert!(!acl::others_with_access(&acl::read_security(&real.join("certs").join("ca.key")).unwrap(), &me).is_empty());
        let said = repair_data_dir(&validate_root(&real.to_string_lossy(), true).unwrap(), &me).unwrap();
        assert!(said.contains("private"), "{said}");
        for p in [real.clone(), real.join("config.toml"), real.join("certs").join("ca.key")] {
            assert!(acl::others_with_access(&acl::read_security(&p).unwrap(), &me).is_empty(), "{}", p.display());
        }
        assert!(acl::read_security(&real).unwrap().protected);
        // For a user who does not own it (and is not an administrator): refused.
        // An elevated administrator's folders belong to the Administrators group: allowed.
        let owner = acl::read_security(&real).unwrap().owner;
        match repair_data_dir(&real, "S-1-5-21-9-9-9-9999") {
            Ok(said) => assert_eq!(owner, acl::SID_ADMINS, "{said}"),
            Err(e) => assert!(e.to_string().contains("belongs to another account"), "{e}"),
        }
    }
}
