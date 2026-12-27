//! Windows implementation of [`Platform`].
//!
//! - Listeners: IP Helper `GetExtendedTcpTable` (owner pid per socket, v4 and v6), the API
//!   netstat uses, so no child process and no output to parse (the Electron app's netstat
//!   scans overran Node's buffer on busy machines).
//! - Processes: `OpenProcess` + `QueryFullProcessImageNameW`; parents from a Toolhelp snapshot.
//! - Groups: Windows has none. Each service we spawn is put in its own job object
//!   ([`Platform::adopt`]); the job is the group for `process_group` / `signal_group`, and it
//!   is created with kill-on-close so nothing outlives a crashed daemon.
//! - Signals: only `Kill` exists (`TerminateProcess`). Graceful stops are the service's own
//!   stop command (nginx `-s quit`), chosen by the supervisor.

use std::collections::HashMap;
use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{CloseHandle, BOOL, ERROR_INSUFFICIENT_BUFFER, FILETIME, HANDLE, INVALID_HANDLE_VALUE, NO_ERROR, STILL_ACTIVE, UNICODE_STRING};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_TCP_STATE_ESTAB, TCP_TABLE_CLASS, TCP_TABLE_OWNER_PID_CONNECTIONS, TCP_TABLE_OWNER_PID_LISTENER,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenEventW, OpenProcess, SetEvent, EVENT_MODIFY_STATE, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
};

use crate::{Connection, Listener, Platform, ProbeError, Proto, Signal};

/// An owned process handle, closed on drop.
struct Proc(HANDLE);

impl Proc {
    fn open(pid: u32, access: u32) -> Option<Proc> {
        let h = unsafe { OpenProcess(access, 0, pid) };
        (!h.is_null()).then_some(Proc(h))
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// A job handle kept as an integer so the map is `Send`.
#[derive(Clone, Copy)]
struct Job(usize);

pub struct WindowsPlatform {
    /// Job per service, keyed by the pid we spawned.
    jobs: Mutex<HashMap<u32, Job>>,
}

impl WindowsPlatform {
    pub fn new() -> Self {
        Self { jobs: Mutex::new(HashMap::new()) }
    }

    /// The job map; a poisoned lock is used as-is (each change is one insert/remove).
    fn jobs(&self) -> std::sync::MutexGuard<'_, HashMap<u32, Job>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How many jobs are held (tests: a reaped child's job must not stay).
    pub fn job_count(&self) -> usize {
        self.jobs().len()
    }

    /// Closes the jobs no process is in any more (their root was reaped and nothing it started
    /// is left): a job is only ever closed by a group kill otherwise, so every cron run, script
    /// and tunnel that ended by itself kept its handle until the daemon ended. Closing an empty
    /// job ends nothing.
    fn drop_empty_jobs(&self, only: Option<u32>) {
        let mut jobs = self.jobs();
        let empty: Vec<u32> = jobs.iter().filter(|(pid, job)| only.is_none_or(|o| o == **pid) && job_is_empty(**job)).map(|(pid, _)| *pid).collect();
        for pid in empty {
            if let Some(job) = jobs.remove(&pid) {
                unsafe { CloseHandle(job.0 as HANDLE) };
            }
        }
    }
}

impl Default for WindowsPlatform {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether no process is in `job`. False when it can't be asked (the job is then kept).
fn job_is_empty(job: Job) -> bool {
    let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: info is a zeroed struct of exactly the size passed; the handle is one we hold.
    let ok = unsafe {
        QueryInformationJobObject(
            job.0 as HANDLE,
            JobObjectBasicAccountingInformation,
            (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            std::ptr::null_mut(),
        )
    } != 0;
    ok && info.ActiveProcesses == 0
}

/// One `GetExtendedTcpTable` read, growing the buffer until it fits.
fn tcp_table(family: u32, class: TCP_TABLE_CLASS) -> Result<Vec<u8>, ProbeError> {
    let mut size: u32 = 16 * 1024;
    for _ in 0..8 {
        // u64 storage keeps the table's u32 fields aligned.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let rc = unsafe { GetExtendedTcpTable(buf.as_mut_ptr() as *mut c_void, &mut size, 0, family, class, 0) };
        if rc == NO_ERROR {
            let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, size as usize) }.to_vec();
            return Ok(bytes);
        }
        if rc != ERROR_INSUFFICIENT_BUFFER {
            return Err(ProbeError::Failed(format!("GetExtendedTcpTable failed ({rc})")));
        }
    }
    Err(ProbeError::Failed("GetExtendedTcpTable kept growing".into()))
}

/// The port field holds a network-order u16 in its low bytes.
fn port_of(field: u32) -> u16 {
    u16::from_be(field as u16)
}

/// Parses a `MIB_TCPTABLE_OWNER_PID` / `MIB_TCP6TABLE_OWNER_PID` buffer: a u32 count,
/// then rows (the v4 rows start right after it, the v6 ones too: both rows are u32-aligned).
fn rows<T: Copy>(table: &[u8]) -> Vec<T> {
    let Some(count) = table.get(..4).and_then(|b| <[u8; 4]>::try_from(b).ok()) else { return vec![] };
    let n = u32::from_ne_bytes(count) as usize;
    let row = std::mem::size_of::<T>();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let at = 4 + i * row;
        if at + row > table.len() {
            break;
        }
        out.push(unsafe { std::ptr::read_unaligned(table[at..].as_ptr() as *const T) });
    }
    out
}

fn snapshot() -> Vec<(u32, u32)> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return vec![];
    }
    let mut out = vec![];
    let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut ok = unsafe { Process32FirstW(snap, &mut e) };
    while ok != 0 {
        out.push((e.th32ProcessID, e.th32ParentProcessID));
        ok = unsafe { Process32NextW(snap, &mut e) };
    }
    unsafe { CloseHandle(snap) };
    out
}

/// `pid` and everything below it, parents first.
/// When `pid` was created (100 ns ticks), or None when it can't be opened (gone).
fn created(pid: u32) -> Option<u64> {
    let p = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
    (unsafe { GetProcessTimes(p.0, &mut c, &mut e, &mut k, &mut u) } != 0)
        .then_some(((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
}

/// `child` really is `parent`'s child: Windows keeps a dead parent's pid as the parent of its
/// orphans, so once that number is reused a ppid match alone can name an unrelated process
/// (an older one, created before the parent).
fn born_after(child: u32, parent_created: Option<u64>) -> bool {
    match (parent_created, created(child)) {
        (Some(p), Some(c)) => c >= p,
        _ => false,
    }
}

/// `pid` and its descendants. Call it while `pid` is alive: a dead root has no creation time,
/// so nothing is taken as its child.
fn tree(pid: u32) -> Vec<u32> {
    let all = snapshot();
    let mut out = vec![pid];
    let mut i = 0;
    while i < out.len() {
        let parent = out[i];
        let parent_created = created(parent);
        for (p, pp) in &all {
            if *pp == parent && *p != parent && !out.contains(p) && born_after(*p, parent_created) {
                out.push(*p);
            }
        }
        i += 1;
    }
    out
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, len: u32, returned: *mut u32) -> i32;
}

/// SystemProcessIdInformation: a pid's image name, for any process, without opening it.
const SYSTEM_PROCESS_ID_INFORMATION: u32 = 88;

#[repr(C)]
struct ProcessIdInformation {
    pid: HANDLE,
    image: UNICODE_STRING,
}

/// The image of `pid` from the system's process list (NT path, turned into a drive path), for a
/// process `OpenProcess` refuses. None when there is no such process (or it has no image file:
/// System, Registry).
pub fn image_by_pid(pid: u32) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32767];
    let mut info = ProcessIdInformation {
        pid: pid as usize as HANDLE,
        image: UNICODE_STRING { Length: 0, MaximumLength: (buf.len() * 2) as u16, Buffer: buf.as_mut_ptr() },
    };
    // SAFETY: info points at a correctly laid out struct whose buffer outlives the call.
    let status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_ID_INFORMATION, (&mut info as *mut ProcessIdInformation).cast(), std::mem::size_of::<ProcessIdInformation>() as u32, std::ptr::null_mut()) };
    let len = usize::from(info.image.Length) / 2;
    if status < 0 || len == 0 || len > buf.len() {
        return None;
    }
    let nt = String::from_utf16_lossy(&buf[..len]);
    Some(PathBuf::from(dos_path(&nt, &drive_devices())))
}

/// `(drive, NT device)` for every drive letter that has one (`C:` → `\Device\HarddiskVolume3`).
fn drive_devices() -> Vec<(String, String)> {
    use windows_sys::Win32::Storage::FileSystem::QueryDosDeviceW;
    let mut out = vec![];
    for letter in b'A'..=b'Z' {
        let drive = format!("{}:", letter as char);
        let name: Vec<u16> = drive.encode_utf16().chain(Some(0)).collect();
        let mut target = vec![0u16; 1024];
        // SAFETY: name is NUL-terminated; target holds 1024 characters.
        let n = unsafe { QueryDosDeviceW(name.as_ptr(), target.as_mut_ptr(), target.len() as u32) } as usize;
        if n > 0 {
            let first = target[..n].split(|c| *c == 0).next().unwrap_or(&[]);
            out.push((drive, String::from_utf16_lossy(first)));
        }
    }
    out
}

/// An NT path (`\Device\HarddiskVolume3\x`) as a drive path (`C:\x`) by the drive table; a UNC
/// share (`\Device\Mup\srv\share`) as `\\srv\share`; anything else unchanged.
pub(crate) fn dos_path(nt: &str, drives: &[(String, String)]) -> String {
    // ASCII-only case folding: a device name is ASCII, and a byte offset into the path stays valid.
    let under = |prefix: &str| nt.get(..prefix.len()).is_some_and(|h| h.eq_ignore_ascii_case(prefix)) && nt[prefix.len()..].starts_with('\\');
    for (drive, device) in drives {
        if !device.is_empty() && under(device) {
            return format!("{drive}{}", &nt[device.len()..]);
        }
    }
    const MUP: &str = "\\Device\\Mup";
    if under(MUP) {
        return format!("\\{}", &nt[MUP.len()..]);
    }
    nt.to_string()
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationFile(file: HANDLE, io_status: *mut c_void, info: *mut c_void, len: u32, class: u32) -> i32;
}

/// FileProcessIdsUsingFileInformation: the system's own list of who has a file open, which
/// answers for folders and for other users' processes too and opens none of them.
const FILE_PROCESS_IDS_USING_FILE: u32 = 47;

fn users_of(path: &std::path::Path) -> Vec<u32> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
    // Reading attributes is allowed whatever the others share; the flags open a folder, and a
    // link itself.
    let mut open = std::fs::OpenOptions::new();
    open.access_mode(FILE_READ_ATTRIBUTES).share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let Ok(file) = open.open(path) else { return vec![] };
    // A count, then that many pids, each pointer-sized. More than this many users: not told.
    let mut buf = vec![0usize; 1025];
    let mut io_status = [0usize; 2];
    // SAFETY: both buffers are writable for their whole length and outlive the call.
    let status = unsafe { NtQueryInformationFile(file.as_raw_handle(), io_status.as_mut_ptr().cast(), buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf[..]) as u32, FILE_PROCESS_IDS_USING_FILE) };
    if status != 0 {
        return vec![];
    }
    let count = buf[0] as u32 as usize;
    buf[1..].iter().take(count).map(|pid| *pid as u32).collect()
}

fn terminate(pid: u32) -> bool {
    match Proc::open(pid, PROCESS_TERMINATE) {
        Some(p) => unsafe { TerminateProcess(p.0, 1) != 0 },
        None => false,
    }
}

/// MariaDB and MySQL on Windows shut down cleanly when the event named after their pid is
/// set (MariaDB `MySQLShutdown<pid>`, MySQL 8 `mysqld<pid>_shutdown`), with no credentials;
/// this is the TERM of a database there. False when the process has no such event.
fn set_shutdown_event(pid: u32) -> bool {
    for name in [format!("MySQLShutdown{pid}"), format!("mysqld{pid}_shutdown")] {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: wide is a NUL-terminated UTF-16 name; the handle is closed below.
        let h = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr()) };
        if h.is_null() {
            continue;
        }
        // SAFETY: h is a valid event handle opened above.
        let ok = unsafe { SetEvent(h) } != 0;
        unsafe { CloseHandle(h) };
        if ok {
            return true;
        }
    }
    false
}

impl Platform for WindowsPlatform {
    fn path_users(&self, path: &std::path::Path) -> Vec<u32> {
        users_of(path)
    }

    fn listeners(&self) -> Result<Vec<Listener>, ProbeError> {
        let mut out = vec![];
        for r in rows::<MIB_TCPROW_OWNER_PID>(&tcp_table(AF_INET as u32, TCP_TABLE_OWNER_PID_LISTENER)?) {
            out.push(Listener {
                proto: Proto::Tcp4,
                addr: IpAddr::V4(Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes())),
                port: port_of(r.dwLocalPort),
                inode: 0,
                pids: vec![r.dwOwningPid],
            });
        }
        for r in rows::<MIB_TCP6ROW_OWNER_PID>(&tcp_table(AF_INET6 as u32, TCP_TABLE_OWNER_PID_LISTENER)?) {
            out.push(Listener {
                proto: Proto::Tcp6,
                addr: IpAddr::V6(Ipv6Addr::from(r.ucLocalAddr)),
                port: port_of(r.dwLocalPort),
                inode: 0,
                pids: vec![r.dwOwningPid],
            });
        }
        Ok(out)
    }

    fn connections(&self) -> Result<Vec<Connection>, ProbeError> {
        let mut out = vec![];
        let up = |state: u32| state == MIB_TCP_STATE_ESTAB as u32;
        for r in rows::<MIB_TCPROW_OWNER_PID>(&tcp_table(AF_INET as u32, TCP_TABLE_OWNER_PID_CONNECTIONS)?).into_iter().filter(|r| up(r.dwState)) {
            let end = |addr: u32, port: u32| SocketAddr::from((addr.to_ne_bytes(), port_of(port)));
            out.push(Connection { local: end(r.dwLocalAddr, r.dwLocalPort), remote: end(r.dwRemoteAddr, r.dwRemotePort), pid: Some(r.dwOwningPid) });
        }
        for r in rows::<MIB_TCP6ROW_OWNER_PID>(&tcp_table(AF_INET6 as u32, TCP_TABLE_OWNER_PID_CONNECTIONS)?).into_iter().filter(|r| up(r.dwState)) {
            let end = |addr: [u8; 16], port: u32| SocketAddr::from((addr, port_of(port)));
            out.push(Connection { local: end(r.ucLocalAddr, r.dwLocalPort), remote: end(r.ucRemoteAddr, r.dwRemotePort), pid: Some(r.dwOwningPid) });
        }
        Ok(out)
    }

    fn is_alive(&self, pid: u32) -> bool {
        let Some(p) = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return false };
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(p.0, &mut code) != 0 && code == STILL_ACTIVE as u32 }
    }

    fn process_exe(&self, pid: u32) -> Result<Option<PathBuf>, ProbeError> {
        // A process this one may not open (an elevated one seen from a non-elevated process: the
        // classic EnvKit's services): its
        // image from the system's process list instead, which needs no access to the process.
        let Some(p) = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION) else { return Ok(image_by_pid(pid)) };
        let mut code = 0u32;
        if unsafe { GetExitCodeProcess(p.0, &mut code) } == 0 || code != STILL_ACTIVE as u32 {
            return Ok(None);
        }
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) } == 0 {
            return Err(ProbeError::Failed(format!("image name of {pid}")));
        }
        Ok(Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize]))))
    }

    fn exists(&self, pid: u32) -> bool {
        self.is_alive(pid) || image_by_pid(pid).is_some()
    }

    fn can_end(&self, pid: u32) -> bool {
        Proc::open(pid, PROCESS_TERMINATE).is_some()
    }

    fn process_started(&self, pid: u32) -> Option<u64> {
        created(pid)
    }

    fn parent(&self, pid: u32) -> Option<u32> {
        let parent = snapshot().into_iter().find(|(p, _)| *p == pid).map(|(_, pp)| pp)?;
        // A dead parent's number may belong to someone younger by now.
        (parent != 0 && parent != pid && born_after(pid, created(parent))).then_some(parent)
    }

    fn signal(&self, pid: u32, sig: Signal) -> Result<(), ProbeError> {
        match sig {
            Signal::Kill => terminate(pid).then_some(()).ok_or_else(|| ProbeError::Failed(format!("terminate {pid}"))),
            Signal::Term if set_shutdown_event(pid) => Ok(()),
            _ => Err(ProbeError::Unsupported("signals other than kill on Windows")),
        }
    }

    fn process_group(&self, pid: u32) -> Option<u32> {
        let p = Proc::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let jobs = self.jobs();
        jobs.iter().find_map(|(root, job)| {
            let mut inside: BOOL = 0;
            let ok = unsafe { IsProcessInJob(p.0, job.0 as HANDLE, &mut inside) } != 0;
            (ok && inside != 0).then_some(*root)
        })
    }

    fn all_pids(&self) -> Vec<u32> {
        snapshot().into_iter().map(|(p, _)| p).filter(|p| *p != 0).collect()
    }

    fn children(&self, pid: u32) -> Vec<u32> {
        let parent_created = created(pid);
        snapshot().into_iter().filter(|(p, pp)| *pp == pid && *p != pid && born_after(*p, parent_created)).map(|(p, _)| p).collect()
    }

    fn signal_group(&self, pgid: u32, sig: Signal) -> Result<(), ProbeError> {
        if sig != Signal::Kill {
            return Err(ProbeError::Unsupported("signals other than kill on Windows"));
        }
        // Walk the tree before the job ends the root: afterwards its pid is free and its
        // descendants can no longer be told from strangers.
        let tree = tree(pgid);
        let job = self.jobs().remove(&pgid);
        if let Some(job) = job {
            unsafe {
                TerminateJobObject(job.0 as HANDLE, 1);
                CloseHandle(job.0 as HANDLE);
            }
        }
        // Anything started before it joined the job (or from a group we never adopted).
        for p in tree.into_iter().rev() {
            terminate(p);
        }
        Ok(())
    }

    fn release(&self, pid: u32) {
        self.drop_empty_jobs(Some(pid));
    }

    fn adopt(&self, pid: u32) -> Result<(), ProbeError> {
        self.drop_empty_jobs(None);
        let p = Proc::open(pid, PROCESS_SET_QUOTA | PROCESS_TERMINATE).ok_or_else(|| ProbeError::Failed(format!("open process {pid}")))?;
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(ProbeError::Failed("CreateJobObject".into()));
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if AssignProcessToJobObject(job, p.0) == 0 {
                CloseHandle(job);
                return Err(ProbeError::Failed(format!("assign {pid} to a job")));
            }
            if let Some(old) = self.jobs().insert(pid, Job(job as usize)) {
                CloseHandle(old.0 as HANDLE);
            }
        }
        Ok(())
    }
}

/// One value under HKEY_LOCAL_MACHINE / HKEY_CURRENT_USER through `RegGetValueW` (no child
/// process): the raw bytes, `None` when the key or value is missing.
fn reg_value(root: windows_sys::Win32::System::Registry::HKEY, key: &str, value: &str, flags: u32) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Registry::RegGetValueW;
    let key: Vec<u16> = key.encode_utf16().chain(std::iter::once(0)).collect();
    let value: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    let mut len: u32 = 0;
    // SAFETY: key and value are NUL-terminated UTF-16; a null buffer asks for the size only.
    let rc = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), flags, std::ptr::null_mut(), std::ptr::null_mut(), &mut len) };
    if rc != NO_ERROR || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    // SAFETY: buf holds `len` bytes, the size RegGetValueW reported for this value.
    let rc = unsafe { RegGetValueW(root, key.as_ptr(), value.as_ptr(), flags, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len) };
    if rc != NO_ERROR {
        return None;
    }
    buf.truncate(len as usize);
    Some(buf)
}

/// The Windows build number (`CurrentBuildNumber`, e.g. 19045, 20348, 22631); 0 when it can't be
/// read. Electron reads it from os.release() ("10.0.<build>"), which Node takes from the same
/// version data (src/main/window-material.ts windowsBuild).
pub fn windows_build() -> u32 {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let Some(raw) = reg_value(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber", RRF_RT_REG_SZ) else {
        return 0;
    };
    let wide: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&wide).trim().parse().unwrap_or(0)
}

/// The x64 Microsoft Visual C++ v14 runtime this PC has, as (major, minor, build) from the key
/// its redistributable writes (`HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64`:
/// `Installed` = 1 and `Major` / `Minor` / `Bld`). None when it isn't installed or can't be read.
pub fn vc_runtime_x64() -> Option<(u32, u32, u32)> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD};
    const KEY: &str = r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64";
    let dword = |name: &str| reg_value(HKEY_LOCAL_MACHINE, KEY, name, RRF_RT_REG_DWORD).and_then(|b| b.first_chunk::<4>().map(|c| u32::from_le_bytes(*c)));
    if dword("Installed") != Some(1) {
        return None;
    }
    Some((dword("Major")?, dword("Minor")?, dword("Bld").unwrap_or(0)))
}

/// A file's version resource (`VS_FIXEDFILEINFO.dwFileVersion`) as (major, minor, build,
/// revision): `C:\Windows\System32\vcruntime140.dll` → (14, 51, 36247, 0). None when the file is
/// missing or has no version resource.
pub fn file_version(path: &std::path::Path) -> Option<(u32, u32, u32, u32)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut handle = 0u32;
    // SAFETY: `wide` is NUL-terminated UTF-16.
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    // SAFETY: `buf` holds `size` bytes, the size Windows reported for this file's version data.
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let root: [u16; 2] = [u16::from(b'\\'), 0];
    let mut info: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: `buf` is the version block GetFileVersionInfoW filled; "\" asks for its root
    // VS_FIXEDFILEINFO, which VerQueryValueW points into `buf` (alive for the read below).
    if unsafe { VerQueryValueW(buf.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) } == 0 || info.is_null() || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>() {
        return None;
    }
    // SAFETY: checked above: `info` points at a whole VS_FIXEDFILEINFO inside `buf`.
    let fixed = unsafe { std::ptr::read_unaligned(info.cast::<VS_FIXEDFILEINFO>()) };
    Some((fixed.dwFileVersionMS >> 16, fixed.dwFileVersionMS & 0xffff, fixed.dwFileVersionLS >> 16, fixed.dwFileVersionLS & 0xffff))
}

/// Asks DWM (Windows 11, build 22000+) to round a window's corners
/// (DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND). Earlier builds don't know the attribute and
/// refuse it; false then, and nothing changes.
pub fn round_window_corners(hwnd: isize) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    let pref = DWMWCP_ROUND;
    // SAFETY: `pref` lives across the call and the size matches it; an invalid hwnd only makes
    // the call fail.
    let hr = unsafe { DwmSetWindowAttribute(hwnd as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&raw const pref).cast(), std::mem::size_of_val(&pref) as u32) };
    hr >= 0
}

/// A press of Alt (or F10) on its own asks Windows for the window's menu. EnvKit's windows have
/// no menu bar, so Windows waits in the system menu instead and the page stands still until Esc
/// or a click. True for that request only: Alt+Space (the system menu, `lparam` = the space) and
/// every other command pass.
fn is_lone_alt(message: u32, wparam: usize, lparam: isize) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SC_KEYMENU, WM_SYSCOMMAND};
    // The low four bits are Windows' own (WM_SYSCOMMAND's documentation).
    message == WM_SYSCOMMAND && (wparam & 0xFFF0) == SC_KEYMENU as usize && lparam == 0
}

/// Makes a window ignore Alt (or F10) pressed on its own ([`is_lone_alt`]). To be called on the
/// thread that owns the window; false when Windows refuses.
pub fn ignore_lone_alt(hwnd: isize) -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::WM_NCDESTROY;
    const ID: usize = 0x656e_766b;
    unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        if is_lone_alt(message, wparam, lparam) {
            return 0;
        }
        if message == WM_NCDESTROY {
            // SAFETY: the subclass this very procedure was installed as, on the window's thread.
            unsafe { RemoveWindowSubclass(hwnd, Some(proc), ID) };
        }
        // SAFETY: the arguments Windows called this procedure with, passed on unchanged.
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }
    // SAFETY: `proc` is a static function with the required signature and uses no data pointer;
    // an invalid hwnd or another thread's window only makes the call fail.
    unsafe { SetWindowSubclass(hwnd as HWND, Some(proc), ID, 0) != 0 }
}

/// Settings → Personalization → Colors → "Transparency effects" turned off (Electron's
/// nativeTheme.prefersReducedTransparency on Windows): `EnableTransparency` = 0 under the
/// user's Personalize key. Missing = on (Windows' default).
pub fn transparency_effects_off() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    reg_value(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency", RRF_RT_REG_DWORD)
        .and_then(|raw| raw.first_chunk::<4>().map(|b| u32::from_le_bytes(*b)))
        == Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PortState;
    use std::net::TcpListener;
    use std::process::Command;

    #[test]
    fn only_alt_on_its_own_is_ignored() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SC_CLOSE, SC_KEYMENU, SC_MINIMIZE, WM_COMMAND, WM_SYSCOMMAND};
        assert!(is_lone_alt(WM_SYSCOMMAND, SC_KEYMENU as usize, 0));
        // Windows keeps the low four bits to itself.
        assert!(is_lone_alt(WM_SYSCOMMAND, SC_KEYMENU as usize | 3, 0));
        // Alt+Space opens the system menu, and the other commands do their work.
        assert!(!is_lone_alt(WM_SYSCOMMAND, SC_KEYMENU as usize, b' ' as isize));
        assert!(!is_lone_alt(WM_SYSCOMMAND, SC_CLOSE as usize, 0));
        assert!(!is_lone_alt(WM_SYSCOMMAND, SC_MINIMIZE as usize, 0));
        assert!(!is_lone_alt(WM_COMMAND, SC_KEYMENU as usize, 0));
    }

    #[test]
    fn sees_own_listener_with_our_pid() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let p = WindowsPlatform::new();
        let found = p.listeners().unwrap().into_iter().find(|x| x.port == port).expect("listener visible");
        assert_eq!(found.addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(found.pids, vec![std::process::id()]);
        assert_eq!(p.port_state(port), PortState::InUse { pids: vec![std::process::id()] });
    }

    #[test]
    fn names_the_process_that_has_a_file_or_folder_open() {
        let (p, d) = (WindowsPlatform::new(), tempfile::tempdir().unwrap());
        let (exe, log, other) = (d.path().join("ping.exe"), d.path().join("out.log"), d.path().join("other"));
        std::fs::copy(PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("ping.exe"), &exe).unwrap();
        std::fs::create_dir(&other).unwrap();
        let mut child = Command::new(&exe).args(["-n", "60", "127.0.0.1"]).current_dir(d.path()).stdout(std::fs::File::create(&log).unwrap()).spawn().unwrap();
        // It opens its working directory in its first moments.
        let cwd = (0..100).map(|_| p.path_users(d.path())).find(|u| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            !u.is_empty()
        });
        let found = [cwd.unwrap_or_default(), p.path_users(&exe), p.path_users(&log)];
        let free = [p.path_users(&other), p.path_users(&d.path().join("missing"))];
        let _ = (child.kill(), child.wait());
        assert_eq!(found, [[child.id()], [child.id()], [child.id()]]);
        assert!(free.iter().all(Vec::is_empty), "{free:?}");
    }

    #[test]
    fn closed_port_is_free() {
        let p = WindowsPlatform::new();
        let free = (0..10).any(|_| {
            let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            p.port_state(port) == PortState::Free
        });
        assert!(free);
    }

    #[test]
    fn own_process_is_alive_and_has_exe() {
        let p = WindowsPlatform::new();
        assert!(p.is_alive(std::process::id()));
        let exe = p.process_exe(std::process::id()).unwrap().unwrap();
        assert!(p.is_ours_to_signal(std::process::id(), &[exe]));
        assert!(!p.is_alive(0x7fff_fff0));
        assert_eq!(p.process_exe(0x7fff_fff0).unwrap(), None);
    }

    #[test]
    fn image_by_pid_matches_the_opened_image() {
        let p = WindowsPlatform::new();
        let me = std::process::id();
        let opened = p.process_exe(me).unwrap().unwrap();
        let listed = image_by_pid(me).expect("own image from the process list");
        assert_eq!(listed.to_string_lossy().to_lowercase(), opened.to_string_lossy().to_lowercase());
        assert!(p.exists(me) && p.can_end(me));
        assert_eq!(image_by_pid(0x7fff_fff0), None);
        assert!(!p.exists(0x7fff_fff0));
        // System has no image file.
        assert_eq!(image_by_pid(4).filter(|i| i.is_absolute()), None);
    }

    #[test]
    fn nt_paths_become_drive_paths() {
        let drives = vec![("C:".to_string(), r"\Device\HarddiskVolume3".to_string()), ("D:".to_string(), r"\Device\HarddiskVolume10".to_string())];
        assert_eq!(dos_path(r"\Device\HarddiskVolume3\Users\me\nginx.exe", &drives), r"C:\Users\me\nginx.exe");
        assert_eq!(dos_path(r"\Device\HarddiskVolume10\x.exe", &drives), r"D:\x.exe");
        // HarddiskVolume1 is not a prefix match for HarddiskVolume10.
        assert_eq!(dos_path(r"\Device\HarddiskVolume1\x.exe", &drives), r"\Device\HarddiskVolume1\x.exe");
        assert_eq!(dos_path(r"\Device\Mup\srv\share\a.exe", &drives), r"\\srv\share\a.exe");
    }

    #[test]
    fn job_is_the_group_and_kill_ends_the_tree() {
        let p = WindowsPlatform::new();
        // cmd starts a ping that would run ~60 s: a child that outlives its parent's kill
        // unless the group kill reaches it.
        let mut child = Command::new("cmd").args(["/d", "/c", "ping -n 60 127.0.0.1 >NUL"]).spawn().unwrap();
        let pid = child.id();
        p.adopt(pid).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let kid = loop {
            if let Some(k) = p.children(pid).first().copied() {
                break k;
            }
            assert!(std::time::Instant::now() < deadline, "ping never started");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert_eq!(p.process_group(kid), Some(pid));
        assert_eq!(p.process_group(std::process::id()), None);
        assert!(p.signal(pid, Signal::Term).is_err(), "no TERM on Windows");
        p.signal_group(pid, Signal::Kill).unwrap();
        child.wait().unwrap();
        let gone = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            !p.is_alive(kid)
        });
        assert!(gone, "the child survived the group kill");
    }

    #[test]
    fn a_reaped_childs_job_is_closed_and_a_live_one_is_kept() {
        let p = WindowsPlatform::new();
        // Ten runs that end by themselves (cron jobs, scripts): no job may stay behind.
        for _ in 0..10 {
            let mut c = Command::new("cmd").args(["/d", "/c", "exit 0"]).spawn().unwrap();
            let _ = p.adopt(c.id());
            c.wait().unwrap();
            p.release(c.id());
        }
        assert_eq!(p.job_count(), 0, "a reaped child's job was kept");
        // Without the release, the next adopt sweeps the empty ones.
        let mut done = Command::new("cmd").args(["/d", "/c", "exit 0"]).spawn().unwrap();
        let _ = p.adopt(done.id());
        done.wait().unwrap();
        let mut live = Command::new("cmd").args(["/d", "/c", "ping -n 60 127.0.0.1 >NUL"]).spawn().unwrap();
        p.adopt(live.id()).unwrap();
        assert_eq!(p.job_count(), 1, "only the live child's job is held");
        // A release never ends a job that still has members.
        p.release(live.id());
        assert_eq!(p.job_count(), 1);
        assert!(p.is_alive(live.id()));
        p.signal_group(live.id(), Signal::Kill).unwrap();
        live.wait().unwrap();
        assert_eq!(p.job_count(), 0);
    }

    #[test]
    fn creation_time_tells_two_processes_apart_and_parents_are_known() {
        let p = WindowsPlatform::new();
        let mut a = Command::new("cmd").args(["/d", "/c", "ping -n 60 127.0.0.1 >NUL"]).spawn().unwrap();
        let started = p.process_started(a.id()).expect("a live child has a creation time");
        assert_eq!(p.process_started(a.id()), Some(started), "stable for one process");
        assert_eq!(p.parent(a.id()), Some(std::process::id()));
        assert!(p.is_self_or_ancestor(std::process::id()));
        assert!(p.is_self_or_ancestor(p.parent(std::process::id()).expect("the test runner")), "the process that started us");
        assert!(!p.is_self_or_ancestor(a.id()), "a child is not an ancestor");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut b = Command::new("cmd").args(["/d", "/c", "ping -n 60 127.0.0.1 >NUL"]).spawn().unwrap();
        assert_ne!(p.process_started(b.id()), Some(started), "another process, another creation time");
        for c in [&mut a, &mut b] {
            for k in p.children(c.id()) {
                terminate(k);
            }
            c.kill().unwrap();
            c.wait().unwrap();
        }
        assert_eq!(p.process_started(0x7fff_fff0), None);
    }

    #[test]
    fn a_dead_parent_adopts_nothing() {
        // The ping keeps the dead cmd's pid as its parent; once that number is reused, a ppid
        // match alone would hand the ping (or anything older) to a stranger's tree.
        let p = WindowsPlatform::new();
        let mut cmd = Command::new("cmd").args(["/d", "/c", "start /b ping -n 60 127.0.0.1 >NUL & ping -n 3 127.0.0.1 >NUL"]).spawn().unwrap();
        let pid = cmd.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        // cmd lives ~2 s more (the second ping), long enough to see the long one as its child.
        let kid = loop {
            // The first ping started (the 60 s one) is the oldest child.
            if let Some(k) = p.children(pid).into_iter().min_by_key(|k| created(*k)) {
                assert!(tree(pid).contains(&k), "a live parent's tree has its child");
                break k;
            }
            assert!(std::time::Instant::now() < deadline, "ping never started");
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let started = created(pid);
        cmd.wait().unwrap();
        drop(cmd);
        // Its number is free once nobody (a virus scanner, say) holds the ended cmd open any more.
        while created(pid) == started && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(p.is_alive(kid), "the ping outlives cmd");
        assert_eq!(tree(pid), vec![pid], "a dead root's orphans are not its children");
        assert!(p.children(pid).is_empty());
        terminate(kid);
    }
}
