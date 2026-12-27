//! Logical Laragon→EnvKit database migration (MySQL 8/9 → MariaDB), following the
//! Electron app's `src/engine/laragon-db.ts`. The XAMPP and WampServer importers reuse
//! the same pipeline through [`DumpSourceOptions`].
//!
//! EnvKit bundles MariaDB, which cannot read a MySQL 8/9 data directory, so databases
//! move logically — in two SEQUENTIAL phases so only one database server is ever running
//! at a time (no port/lock contention):
//!
//!   Phase 1 (dump):   start the source's own mysqld on a temp port against its data dir
//!                     (or use it when it is already running on that data dir), mysqldump
//!                     every user database to a file, rewrite the MySQL-9-only
//!                     collations/comments, then STOP the temp mysqld.
//!   Phase 2 (import): the caller starts EnvKit's MariaDB; [`import_dumps`] creates and
//!                     imports each dumped database into it.
//!
//! Laragon's root is passwordless by default, so we connect over TCP as root with no
//! password — crucially WITHOUT `--skip-grant-tables`, which on MySQL 8/9 also disables
//! networking and would make the dump connection impossible.
//!
//! Differences from the TS: everything is synchronous (`std::process`; callers wrap it in
//! `spawn_blocking`), the dump rewrite runs in-process instead of on a worker thread, and
//! EnvKit's saved root password is not looked up here: the caller passes it to
//! [`import_dumps`] as `MYSQL_PWD` in [`ImportOptions::env`] (TS `mysqlClientEnv`).

use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;

use crate::importing::laragon::{DbEngineFamily, LaragonDbInfo};

/// Extra environment variables for a child (on top of the inherited environment).
pub type EnvVars = [(String, String)];

/// One dumped database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DumpedDb {
    pub db: String,
    pub file: String,
}

/// A database that could not be dumped or imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedDb {
    pub db: String,
    pub error: String,
}

/// DumpResult.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DumpResult {
    pub dumps: Vec<DumpedDb>,
    pub failed: Vec<FailedDb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The temp server's error log, set only when the temp server would not start and
    /// `note` names this file: the temp dir is then kept so the user can read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub err_log: Option<String>,
    /// The temp dir the dumps were written to (set by the orchestrator, removed after phase 2).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmp_dir: Option<String>,
}

/// ImportResult.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct ImportResult {
    pub imported: Vec<String>,
    pub failed: Vec<FailedDb>,
    /// Databases EnvKit's server already has: left as they are, not imported.
    pub existing: Vec<String>,
}

/// What a captured client run returned. `code` -1 = could not run or timed out
/// (`timed_out`: it ran, and was still running at the timeout).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CaptureResult {
    pub code: i32,
    pub out: String,
    pub err: Option<String>,
    pub timed_out: bool,
}

/// What [`DbProcessIo::run_with_input`] feeds the client on stdin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputSource {
    File(PathBuf),
    Text(String),
}

/// The bits of a spawned mysqld the stop sequence uses (a `std::process::Child` fits).
pub trait TempServerHandle {
    fn pid(&self) -> Option<u32>;
    /// Whether the process has exited (polled; never blocks).
    fn has_exited(&mut self) -> bool;
    /// SIGTERM (a clean mysqld shutdown on unix). False when it could not be sent.
    fn terminate(&mut self) -> bool;
    /// SIGKILL / TerminateProcess.
    fn kill(&mut self) -> bool;
}

impl TempServerHandle for Child {
    fn pid(&self) -> Option<u32> {
        Some(self.id())
    }
    fn has_exited(&mut self) -> bool {
        !matches!(self.try_wait(), Ok(None))
    }
    fn terminate(&mut self) -> bool {
        #[cfg(unix)]
        {
            let Ok(pid) = i32::try_from(self.id()) else { return false };
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGTERM).is_ok()
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
    fn kill(&mut self) -> bool {
        Child::kill(self).is_ok()
    }
}

/// The child-process calls the dump/import pipeline makes, so tests can pass fakes.
/// [`SystemIo`] spawns the real binaries.
pub trait DbProcessIo {
    /// Run a client, capture stdout/stderr; `code` -1 = could not run or timed out.
    fn capture(&self, exe: &str, args: &[String], timeout: Option<Duration>, env: Option<&EnvVars>) -> CaptureResult;
    /// Run a client feeding it a file or text on stdin; `Err` on a non-zero exit.
    fn run_with_input(&self, exe: &str, args: &[String], input: &InputSource, env: Option<&EnvVars>) -> Result<(), String>;
    /// Last resort: kill the temp server (and its children).
    fn force_kill(&self, server: &mut dyn TempServerHandle);
}

/// The real child processes.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemIo;


fn apply_env(cmd: &mut Command, env: Option<&EnvVars>) {
    for (k, v) in env.unwrap_or_default() {
        cmd.env(k, v);
    }
}

fn spawn_reader<R: Read + Send + 'static>(src: Option<R>) -> (Arc<Mutex<Vec<u8>>>, Option<std::thread::JoinHandle<()>>) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let handle = src.map(|mut r| {
        let buf = Arc::clone(&buf);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = r.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if let Ok(mut b) = buf.lock() {
                    b.extend_from_slice(&chunk[..n]);
                }
            }
        })
    });
    (buf, handle)
}

fn take_text(buf: &Arc<Mutex<Vec<u8>>>) -> String {
    buf.lock().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

fn exit_code_text(code: Option<i32>) -> String {
    code.map(|c| c.to_string()).unwrap_or_else(|| "null".into())
}

#[cfg(windows)]
fn taskkill_exe() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("taskkill.exe"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("taskkill"))
}

impl DbProcessIo for SystemIo {
    fn capture(&self, exe: &str, args: &[String], timeout: Option<Duration>, env: Option<&EnvVars>) -> CaptureResult {
        let mut cmd = crate::base::process::std_command(exe);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        apply_env(&mut cmd, env);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return CaptureResult { code: -1, out: String::new(), err: Some(e.to_string()), timed_out: false },
        };
        let (out, out_t) = spawn_reader(child.stdout.take());
        let (err, err_t) = spawn_reader(child.stderr.take());
        let deadline = timeout.map(|t| Instant::now() + t);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    for t in [out_t, err_t].into_iter().flatten() {
                        let _ = t.join();
                    }
                    return CaptureResult {
                        code: status.code().unwrap_or(-1),
                        out: take_text(&out),
                        err: Some(take_text(&err)),
                        timed_out: false,
                    };
                }
                Ok(None) => {}
                Err(e) => return CaptureResult { code: -1, out: String::new(), err: Some(e.to_string()), timed_out: false },
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                let _ = child.kill();
                let _ = child.wait();
                // The readers are not joined: a grandchild may still hold the pipes.
                return CaptureResult { code: -1, out: take_text(&out), err: Some(take_text(&err)), timed_out: true };
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn run_with_input(&self, exe: &str, args: &[String], input: &InputSource, env: Option<&EnvVars>) -> Result<(), String> {
        let mut cmd = crate::base::process::std_command(exe);
        cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        apply_env(&mut cmd, env);
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let (err, err_t) = spawn_reader(child.stderr.take());
        if let Some(mut stdin) = child.stdin.take() {
            // A client that quits early closes its stdin: the write error is not the story,
            // its exit code and stderr are.
            let _ = match input {
                InputSource::File(file) => fs::File::open(file).and_then(|mut f| std::io::copy(&mut f, &mut stdin).map(|_| ())),
                InputSource::Text(text) => stdin.write_all(text.as_bytes()),
            };
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if let Some(t) = err_t {
            let _ = t.join();
        }
        if status.success() {
            return Ok(());
        }
        let text = take_text(&err);
        let text = text.trim();
        Err(if text.is_empty() { format!("client exited {}", exit_code_text(status.code())) } else { text.to_string() })
    }

    fn force_kill(&self, server: &mut dyn TempServerHandle) {
        #[cfg(not(windows))]
        {
            let _ = server.kill();
        }
        #[cfg(windows)]
        {
            let Some(pid) = server.pid() else { return };
            let mut cmd = crate::base::process::std_command(taskkill_exe());
            cmd.args(["/PID", &pid.to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            let _ = cmd.status();
        }
    }
}

/// Who the source server belongs to, so the same dump pipeline serves Laragon, XAMPP and
/// WampServer. Defaults reproduce the Laragon behavior exactly.
#[derive(Debug, Clone, Default)]
pub struct DumpSourceOptions {
    /// Product name used in progress lines and notes ("Laragon", "XAMPP"). Default Laragon.
    pub label: Option<String>,
    /// Where the source's own server listens when it is running (default 3306).
    pub port: Option<u16>,
    /// Passed as mysqld's FIRST argument (`--defaults-file` must lead).
    pub defaults_file: Option<String>,
    /// Extra mysqld flags for the temp server (e.g. XAMPP's read-only mode).
    pub server_args: Vec<String>,
    /// Replaces the default "close it and retry" advice when the temp server won't start.
    pub start_failure_hint: Option<String>,
    /// The server as progress lines name it (default `<label> MySQL`). WampServer passes
    /// "WampServer's MariaDB", whose label already names the engine.
    pub server_name: Option<String>,
    /// How long to wait for the temp server's port (default 40 s, as in the TS). Rust-only,
    /// so tests don't wait 40 s for a server that never comes up.
    pub start_timeout: Option<Duration>,
}

const DEFAULT_START_TIMEOUT: Duration = Duration::from_secs(40);

/// `findFreePort`: the preferred port when it binds, else the next one (unchecked).
fn find_free_port(preferred: u16) -> u16 {
    match TcpListener::bind(("127.0.0.1", preferred)) {
        Ok(l) => l.local_addr().map(|a| a.port()).unwrap_or(preferred),
        Err(_) => preferred.wrapping_add(1),
    }
}

fn wait_for_port(port: u16, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    loop {
        if TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok() {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err("timed out waiting for MySQL to start".into());
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

struct Rewrite {
    re: Regex,
    to: &'static str,
}

/// What a MySQL 8/9 dump needs changed for MariaDB, in order (also used, line by line, by
/// Databases → Import: `db_snapshots`).
pub(crate) const DUMP_REWRITES: [(&str, &str); 5] = [
    (r"(?i)utf8mb4_0900_ai_ci", "utf8mb4_general_ci"),
    (r"(?i)utf8mb4_0900_as_cs", "utf8mb4_bin"),
    (r"(?i)utf8mb4_0900_[a-z0-9_]+", "utf8mb4_general_ci"),
    (r"(?i)utf8mb3", "utf8"),
    (r"/\*!(8\d{4}|9\d{4})", "/* ${1} "),
];

#[allow(clippy::unwrap_used)] // constant patterns
fn dump_rewrites() -> &'static [Rewrite] {
    static R: OnceLock<Vec<Rewrite>> = OnceLock::new();
    R.get_or_init(|| {
        DUMP_REWRITES
        .into_iter()
        .map(|(re, to)| Rewrite { re: Regex::new(re).unwrap(), to })
        .collect()
    })
}

/// Rewrite a MySQL 8/9 dump so MariaDB accepts it.
pub fn transform_dump_for_mariadb(sql: &str) -> String {
    let mut out = sql.to_string();
    for r in dump_rewrites() {
        out = r.re.replace_all(&out, r.to).into_owned();
    }
    out
}

/// Read + rewrite a dump file in place (the TS does this on a worker thread).
fn transform_file(file: &Path) -> Result<(), String> {
    let bytes = fs::read(file).map_err(|e| e.to_string())?;
    let out = transform_dump_for_mariadb(&String::from_utf8_lossy(&bytes));
    fs::write(file, out).map_err(|e| e.to_string())
}

/// Spawn a process, streaming stdout to a file; `Ok` on exit 0.
fn dump_to_file(exe: &str, args: &[String], out_file: &Path) -> Result<(), String> {
    let out = fs::File::create(out_file).map_err(|e| e.to_string())?;
    let mut cmd = crate::base::process::std_command(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let (err, err_t) = spawn_reader(child.stderr.take());
    let status = child.wait().map_err(|e| e.to_string())?;
    if let Some(t) = err_t {
        let _ = t.join();
    }
    if status.success() {
        return Ok(());
    }
    let text = take_text(&err);
    let text = text.trim();
    Err(if text.is_empty() { format!("mysqldump exited {}", exit_code_text(status.code())) } else { text.to_string() })
}

/// Normalise a path for comparison: forward slashes, repeated slashes collapsed (a client
/// in `-s` mode prints `C:\\wamp64\\…`, every backslash doubled), no trailing slash, lower
/// case. A leading `//` (UNC) is kept.
pub fn norm_path(p: &str) -> String {
    let s = p.trim().replace('\\', "/");
    let unc = s.starts_with("//");
    let mut collapsed = String::with_capacity(s.len() + 1);
    if unc {
        collapsed.push('/');
    }
    for ch in s.chars() {
        if ch == '/' && collapsed.ends_with('/') && collapsed.len() > usize::from(unc) {
            continue;
        }
        collapsed.push(ch);
    }
    // `.replace(/(.)\/+$/, '$1')`: drop trailing slashes, keeping at least one character.
    while collapsed.len() > 1 && collapsed.ends_with('/') {
        collapsed.pop();
    }
    collapsed.to_lowercase()
}

/// mysqladmin / mariadb-admin beside the server's client tools, or None.
pub fn find_admin_exe(bin_dir: Option<&str>) -> Option<String> {
    let bin_dir = bin_dir.filter(|b| !b.is_empty())?;
    ["mysqladmin.exe", "mariadb-admin.exe", "mysqladmin", "mariadb-admin"]
        .iter()
        .map(|n| Path::new(bin_dir).join(n))
        .find(|p| p.exists())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Connection args for the temp server. `--no-defaults` must lead: a WampServer my.ini
/// next to the tools has a `[client]` group (port 3307, a socket) the client would
/// otherwise read.
fn temp_server_client_args(port: u16) -> Vec<String> {
    ["--no-defaults".to_string(), format!("--port={port}"), "-h".into(), "127.0.0.1".into(), "-u".into(), "root".into(), "--connect-timeout=5".into()]
        .to_vec()
}

/// `mysqladmin shutdown` against the temp server.
pub fn admin_shutdown_args(port: u16) -> Vec<String> {
    let mut a = temp_server_client_args(port);
    a.push("shutdown".into());
    a
}

/// The SQL `SHUTDOWN` statement (MySQL 5.7.9+, MariaDB 10.0.4+) through the client.
pub fn sql_shutdown_args(port: u16) -> Vec<String> {
    let mut a = temp_server_client_args(port);
    a.extend(["-e".to_string(), "SHUTDOWN".to_string()]);
    a
}

/// How to reach the temp server for a clean stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempServerTarget {
    pub port: u16,
    /// mysqladmin / mariadb-admin, or None.
    pub admin: Option<String>,
    /// mysql / mariadb client, or None.
    pub client: Option<String>,
}

/// Options of [`stop_temp_server`].
#[derive(Debug, Clone, Copy)]
pub struct StopOptions {
    /// The whole graceful budget (default 30 s).
    pub timeout: Duration,
    /// Windows has no SIGTERM step (default: the build target).
    pub windows: bool,
}

impl Default for StopOptions {
    fn default() -> Self {
        StopOptions { timeout: Duration::from_secs(30), windows: cfg!(windows) }
    }
}

/// How [`stop_temp_server`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopResult {
    pub exited: bool,
    pub forced: bool,
}

fn exit_within(server: &mut dyn TempServerHandle, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        if server.has_exited() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Stop the temp server the dump read from, cleanly when possible: a killed MariaDB leaves
/// tc.log / ddl_recovery.log behind and the source stack's next start runs crash recovery
/// on its data dir. In order: `mysqladmin shutdown`, the SQL `SHUTDOWN` through the client,
/// SIGTERM (a clean shutdown for mysqld on unix; Windows has no equivalent) — each followed
/// by a wait for the process to exit (`timeout` in all) — and only then a forced kill.
/// Returns once the process has exited (or the kill was sent).
pub fn stop_temp_server(
    server: &mut dyn TempServerHandle,
    target: &TempServerTarget,
    io: &dyn DbProcessIo,
    opts: StopOptions,
) -> StopResult {
    if server.has_exited() {
        return StopResult { exited: true, forced: false };
    }
    let deadline = Instant::now() + opts.timeout;
    let remaining = || deadline.saturating_duration_since(Instant::now());

    enum Attempt<'a> {
        Capture(&'a str, Vec<String>),
        Term,
    }
    let mut attempts = Vec::new();
    if let Some(admin) = &target.admin {
        attempts.push(Attempt::Capture(admin, admin_shutdown_args(target.port)));
    }
    if let Some(client) = &target.client {
        attempts.push(Attempt::Capture(client, sql_shutdown_args(target.port)));
    }
    if !opts.windows {
        attempts.push(Attempt::Term);
    }
    for attempt in attempts {
        if remaining().is_zero() {
            break;
        }
        // `mysqladmin shutdown` waits for the server to finish; still waiting at the cap
        // means the server took the request and is slow to exit (MySQL 8 dumps its buffer
        // pool), not that it refused — so a timeout counts as asked.
        let accepted = match attempt {
            Attempt::Capture(exe, args) => {
                let r = io.capture(exe, &args, Some(Duration::from_secs(15)), None);
                r.code == 0 || r.timed_out
            }
            Attempt::Term => server.terminate(),
        };
        // A refused request still gets a moment: the server may be on its way out.
        let wait = if accepted { remaining() } else { remaining().min(Duration::from_secs(1)) };
        if exit_within(server, wait) {
            return StopResult { exited: true, forced: false };
        }
        if accepted {
            break; // it accepted the shutdown but never exited — stop waiting
        }
    }
    io.force_kill(server);
    StopResult { exited: exit_within(server, Duration::from_secs(5)), forced: true }
}

/// Files a MariaDB start creates in the data dir and a clean shutdown leaves behind (the
/// transaction coordinator log, the DDL recovery log). The temp server opens the data
/// read-only, so ones it created are removed afterwards — the source's data dir ends as
/// it was.
const SERVER_CREATED_FILES: &[&str] = &["tc.log", "ddl_recovery.log"];

/// Which of the server-created files exist in `data_dir` right now.
pub fn snapshot_server_files(data_dir: &Path) -> HashSet<String> {
    SERVER_CREATED_FILES.iter().filter(|f| data_dir.join(f).exists()).map(|f| f.to_string()).collect()
}

/// Remove the server-created files that were not in `before`.
pub fn remove_new_server_files(data_dir: &Path, before: &HashSet<String>) -> Vec<String> {
    let mut removed = Vec::new();
    for f in SERVER_CREATED_FILES {
        if before.contains(*f) {
            continue;
        }
        let p = data_dir.join(f);
        if p.exists() && fs::remove_file(&p).is_ok() {
            removed.push(f.to_string());
        }
    }
    removed
}

/// mysqld flags for the temp server a dump reads from. `--mysqlx` is an Oracle MySQL 8+
/// option — MariaDB (every XAMPP since 2015) aborts on it as an unknown variable, so it is
/// only passed when the source is not MariaDB, and as `--loose-` so a MySQL 5.7 (WampServer
/// 3.2 ships one, without the X plugin) ignores it instead of aborting.
pub fn temp_server_args(data_dir: &str, family: DbEngineFamily, port: u16, err_log: &str, opts: &DumpSourceOptions) -> Vec<String> {
    let mut a = Vec::new();
    if let Some(df) = opts.defaults_file.as_deref().filter(|d| !d.is_empty()) {
        a.push(format!("--defaults-file={df}"));
    }
    a.push(format!("--datadir={data_dir}"));
    a.push(format!("--port={port}"));
    a.push("--bind-address=127.0.0.1".into());
    if family != DbEngineFamily::Mariadb {
        a.push("--loose-mysqlx=0".into());
    }
    a.push("--skip-networking=0".into());
    a.push(format!("--log-error={err_log}"));
    // A unix temp server takes its socket from the defaults file, or else binds the build's
    // default (/tmp/mysql.sock), which another server (or another user) may hold. Windows has none.
    if cfg!(unix) && !opts.server_args.iter().any(|a| a.starts_with("--socket")) {
        a.push(format!("--socket={}", temp_socket_path(err_log, port)));
    }
    a.extend(opts.server_args.iter().cloned());
    a
}

/// The temp server's unix socket: next to its error log, or `/tmp` when that path would not fit
/// a socket address (about 100 bytes).
pub fn temp_socket_path(err_log: &str, port: u16) -> String {
    let beside = std::path::Path::new(err_log).parent().map(|d| d.join(format!("mysqld-{port}.sock")).display().to_string());
    match beside {
        Some(p) if p.len() < 100 => p,
        _ => format!("/tmp/envkit-import-{port}.sock"),
    }
}

/// mysqldump flags for one database. `--set-gtid-purged` and `--column-statistics` exist
/// only in Oracle's mysqldump; MariaDB's rejects both ("unknown variable"), so they are
/// dropped for a MariaDB source. `--column-statistics` is also new in MySQL 8.0, so a
/// known 5.x source (`version`) doesn't get it either; an unknown version keeps it.
pub fn dump_args(family: DbEngineFamily, port: u16, db: &str, version: Option<&str>) -> Vec<String> {
    let major: Option<u64> = version.and_then(|v| v.split_once('.')).and_then(|(m, _)| m.parse().ok());
    let oracle = family != DbEngineFamily::Mariadb;
    let column_stats = oracle && major.is_none_or(|m| m >= 8);
    let mut a: Vec<String> = [
        format!("--port={port}"),
        "-h".into(),
        "127.0.0.1".into(),
        "-u".into(),
        "root".into(),
        "--no-tablespaces".into(),
        "--single-transaction".into(),
        "--skip-lock-tables".into(),
    ]
    .to_vec();
    if oracle {
        a.push("--set-gtid-purged=OFF".into());
    }
    if column_stats {
        a.push("--column-statistics=0".into());
    }
    a.extend(["--routines", "--events", "--default-character-set=utf8mb4"].map(String::from));
    a.extend(crate::databases::db::names::mysql_dump_args(db));
    a
}

/// True when a MySQL server on `port` serves `data_dir` and lets root in without a
/// password (e.g. Laragon's own, still running) — so we can dump from it directly instead
/// of starting a second server on the same data dir (which would fail on the lock). Asking
/// the server for its data dir, not just "is the port open", is what keeps EnvKit's own
/// server on the same port from passing for it.
pub fn find_running_server(client: &str, data_dir: &str, port: u16, io: &dyn DbProcessIo) -> bool {
    let res = io.capture(client, &running_server_probe_args(port), None, None);
    res.code == 0 && server_serves_data_dir(&res.out, data_dir)
}

/// The probe's args. `--raw`: in `-s` mode the client escapes backslashes, so a Windows
/// server answers `C:\\wamp64\\…\\data\\` and the comparison never matched.
pub fn running_server_probe_args(port: u16) -> Vec<String> {
    [
        format!("--port={port}"),
        "-h".into(),
        "127.0.0.1".into(),
        "-u".into(),
        "root".into(),
        "--connect-timeout=3".into(),
        "--default-character-set=utf8mb4".into(),
        "-N".into(),
        "-s".into(),
        "--raw".into(),
        "-e".into(),
        "SELECT @@datadir".into(),
    ]
    .to_vec()
}

/// True when the probe's output (`@@datadir`, raw or `-s`-escaped) names `data_dir`.
pub fn server_serves_data_dir(output: &str, data_dir: &str) -> bool {
    norm_path(output.trim()) == norm_path(data_dir)
}

/// `label.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '')`.
fn label_slug(label: &str) -> String {
    let mut slug = String::new();
    for ch in label.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            slug.push(ch);
        } else if !slug.ends_with('-') || slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.strip_prefix('-').unwrap_or(&slug);
    slug.strip_suffix('-').unwrap_or(slug).to_string()
}

/// One file per database: `my db` and `my_db` shared one before.
fn dump_file_name(db: &str) -> String {
    format!("{}.sql", crate::databases::db::names::file_name(db))
}

/// The last `n` lines of the temp server's error log, joined with spaces.
fn err_log_tail(err_log: &Path) -> Option<String> {
    let bytes = fs::read(err_log).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.trim().split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let tail = lines[lines.len().saturating_sub(4)..].join(" ");
    Some(tail).filter(|t| !t.is_empty())
}

/// The Laragon version's my.ini (`bin\mysql\<ver>\my.ini`, next to its `bin\`).
fn laragon_my_ini(db: &LaragonDbInfo) -> Option<PathBuf> {
    let bin = Path::new(db.bin_dir.as_deref().filter(|b| !b.is_empty())?);
    let ver_root = if bin.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin")) { bin.parent()? } else { bin };
    Some(ver_root.join("my.ini")).filter(|p| p.is_file())
}

/// How the Laragon source is dumped. The TS probes a running Laragon MySQL on 3306 only; here the
/// port its my.ini's `[mysqld]` names counts (as XAMPP and WampServer read theirs), 3306 when it
/// names none. Everything else is the TS default (no defaults file, no extra flags).
pub fn laragon_dump_options(db: &LaragonDbInfo) -> DumpSourceOptions {
    let port = laragon_my_ini(db)
        .and_then(|p| crate::importing::xampp::read_text(&p.to_string_lossy()))
        .and_then(|body| crate::importing::xampp_db::mysqld_port_from_my_ini(&body));
    DumpSourceOptions { port, ..DumpSourceOptions::default() }
}

/// Phase 1 — dump every user database to a transformed .sql file, then stop the temp
/// server. Only the source's mysqld runs during this phase. The XAMPP / WampServer
/// importers reuse it through `opts` (their own label, my.ini and read-only flags).
pub fn dump_laragon_databases(
    laragon: &LaragonDbInfo,
    tmp_dir: &Path,
    on_progress: &mut dyn FnMut(&str),
    opts: &DumpSourceOptions,
) -> DumpResult {
    dump_laragon_databases_with(laragon, tmp_dir, on_progress, opts, &SystemIo)
}

/// [`dump_laragon_databases`] with the client calls (probe, temp server stop) going
/// through `io`. The temp mysqld and mysqldump are always spawned for real.
pub fn dump_laragon_databases_with(
    laragon: &LaragonDbInfo,
    tmp_dir: &Path,
    on_progress: &mut dyn FnMut(&str),
    opts: &DumpSourceOptions,
    io: &dyn DbProcessIo,
) -> DumpResult {
    let label = opts.label.clone().unwrap_or_else(|| "Laragon".into());
    let server_name = opts.server_name.clone().unwrap_or_else(|| format!("{label} MySQL"));
    let mut result = DumpResult::default();
    let (Some(mysqld), Some(mysqldump), Some(data_dir)) = (
        laragon.mysqld.as_deref().filter(|s| !s.is_empty()),
        laragon.mysqldump.as_deref().filter(|s| !s.is_empty()),
        laragon.data_dir.as_deref().filter(|s| !s.is_empty()),
    ) else {
        result.note = Some(format!("{server_name} tools not found (mysqld/mysqldump)."));
        return result;
    };
    if laragon.databases.is_empty() {
        result.note = Some(format!("no user databases in {label}."));
        return result;
    }

    if let Err(e) = fs::create_dir_all(tmp_dir) {
        result.note = Some(format!("could not create {}: {e}", tmp_dir.display()));
        return result;
    }

    // If the source's MySQL is already running on its data dir (the user left Laragon
    // open), dump straight from it — starting a second server on the same data dir would
    // fail on InnoDB's exclusive lock. Otherwise start our own temp server.
    let client = laragon.client.as_deref().filter(|c| !c.is_empty());
    let live_port = opts.port.unwrap_or(3306);
    let mut temp: Option<(Child, u16, HashSet<String>)> = None;
    let dump_port;
    if client.is_some_and(|c| find_running_server(c, data_dir, live_port, io)) {
        on_progress(&format!("Using the running {server_name}…"));
        dump_port = live_port;
    } else {
        let tmp_port = find_free_port(33071);
        let err_log = tmp_dir.join(format!("{}-mysqld.err", label_slug(&label)));
        let err_log_s = err_log.to_string_lossy().into_owned();
        on_progress(&format!("Starting {server_name} to read databases…"));
        // Recorded before the server starts: files it creates are removed after it stops.
        let files_before = snapshot_server_files(Path::new(data_dir));
        // No --skip-grant-tables by default: on MySQL 8/9 it also disables TCP, which
        // would make the dump connection impossible. Laragon's root is passwordless.
        let mut cmd = crate::base::process::std_command(mysqld);
        cmd.args(temp_server_args(data_dir, laragon.family, tmp_port, &err_log_s, opts))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = Path::new(mysqld).parent().filter(|d| !d.as_os_str().is_empty()) {
            cmd.current_dir(dir);
        }
        let (started, spawn_err) = match cmd.spawn() {
            Ok(c) => (Some(c), String::new()),
            Err(e) => (None, e.to_string()),
        };
        let up = match &started {
            Some(_) => wait_for_port(tmp_port, opts.start_timeout.unwrap_or(DEFAULT_START_TIMEOUT)).is_ok(),
            None => false,
        };
        match started {
            Some(child) if up => {
                std::thread::sleep(Duration::from_millis(800));
                temp = Some((child, tmp_port, files_before));
                dump_port = tmp_port;
            }
            started => {
                if let Some(mut child) = started {
                    stop_started(&mut child, tmp_port, &files_before, laragon, mysqld, data_dir, &server_name, io);
                }
                let (detail, log_read) = match err_log_tail(&err_log) {
                    Some(log) => (log, true),
                    None => (spawn_err, false),
                };
                let mut note = opts.start_failure_hint.clone().unwrap_or_else(|| {
                    format!("could not start {server_name} — if {label} is open, close it (or stop its MySQL) and retry.")
                });
                if !detail.is_empty() {
                    note.push_str(&format!(" ({detail})"));
                }
                if log_read {
                    note.push_str(&format!(" The server's log is kept at {err_log_s}."));
                    result.err_log = Some(err_log_s);
                }
                result.note = Some(note);
                return result;
            }
        }
    }

    let total = laragon.databases.len();
    for (i, db) in laragon.databases.iter().enumerate() {
        on_progress(&format!("Exporting {db} ({}/{total})…", i + 1));
        let file = tmp_dir.join(dump_file_name(db));
        // The rewrite is CPU-bound; the TS ran it on a worker thread.
        let mut args = dump_args(laragon.family, dump_port, db, laragon.version.as_deref());
        // (All but `-- <name>`.)
        let before = args[..args.len() - 2].to_vec();
        let named = crate::databases::db::names::mysql_dump_name(
            || {
                let mut c = crate::base::process::std_command(mysqldump);
                c.args(&before);
                c
            },
            db,
        );
        match named
            .and_then(|name| {
                args.truncate(before.len());
                args.extend(crate::databases::db::names::mysql_dump_args(&name));
                dump_to_file(mysqldump, &args, &file)
            })
            .and_then(|()| transform_file(&file))
        {
            Ok(()) => result.dumps.push(DumpedDb { db: db.clone(), file: file.to_string_lossy().into_owned() }),
            Err(error) => {
                result.failed.push(FailedDb { db: db.clone(), error });
                let _ = fs::remove_file(&file);
            }
        }
    }

    // Only stop a server WE started; never kill the user's running Laragon.
    if let Some((mut child, port, files_before)) = temp {
        on_progress(&format!("Stopping {server_name}…"));
        stop_started(&mut child, port, &files_before, laragon, mysqld, data_dir, &server_name, io);
    }
    result
}

/// The TS `stopServer` closure: stop our temp server, then remove the files it created.
#[allow(clippy::too_many_arguments)]
fn stop_started(
    child: &mut Child,
    port: u16,
    files_before: &HashSet<String>,
    laragon: &LaragonDbInfo,
    mysqld: &str,
    data_dir: &str,
    server_name: &str,
    io: &dyn DbProcessIo,
) {
    let bin_dir = laragon
        .bin_dir
        .clone()
        .filter(|b| !b.is_empty())
        .or_else(|| Path::new(mysqld).parent().map(|p| p.to_string_lossy().into_owned()));
    let target = TempServerTarget {
        port,
        admin: find_admin_exe(bin_dir.as_deref()),
        client: laragon.client.clone().filter(|c| !c.is_empty()),
    };
    let stopped = stop_temp_server(child, &target, io, StopOptions::default());
    if stopped.forced {
        tracing::warn!("[laragon-db] {server_name} temp server did not stop cleanly; killed it");
    }
    if stopped.exited {
        remove_new_server_files(Path::new(data_dir), files_before);
    }
    // Reap it (it has exited, or was killed).
    let _ = child.try_wait();
}

/// Who is listening on a MySQL port, from the listener's executable path: EnvKit's own
/// server (its binary dir), the source stack's (Laragon's / XAMPP's), or anything else.
/// `None` = nothing listens. A listener whose path could not be read is `Foreign` — never
/// treat as ours what we can't identify, because EnvKit's stop kills whatever holds its port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MysqlPortOwner {
    None,
    Envkit,
    Source,
    Foreign,
}

/// `listener`: `None` = nothing listens; `Some(None)` = a listener whose exe is unknown.
pub fn mysql_port_owner(listener: Option<Option<&str>>, envkit_dir: Option<&str>, source_dir: Option<&str>) -> MysqlPortOwner {
    let Some(listener) = listener else { return MysqlPortOwner::None };
    let Some(exe) = listener.filter(|e| !e.is_empty()) else { return MysqlPortOwner::Foreign };
    let exe = norm_path(exe);
    // `exe.slice(0, exe.lastIndexOf('/'))`: with no slash, JS drops the last character.
    let dir = match exe.rfind('/') {
        Some(i) => &exe[..i],
        None => exe.char_indices().last().map(|(i, _)| &exe[..i]).unwrap_or(""),
    };
    if envkit_dir.filter(|d| !d.is_empty()).is_some_and(|d| dir == norm_path(d)) {
        return MysqlPortOwner::Envkit;
    }
    if source_dir.filter(|d| !d.is_empty()).is_some_and(|d| dir == norm_path(d)) {
        return MysqlPortOwner::Source;
    }
    MysqlPortOwner::Foreign
}

/// Why phase 2 must not run, or None when it may. Starting EnvKit's MySQL while another
/// server holds its port ADOPTS that server, so the import would write the dumps back into
/// the source — or into some other stack's server — and report success with nothing in
/// EnvKit.
pub fn import_target_note(owner: MysqlPortOwner, port: u16, label: &str) -> Option<String> {
    match owner {
        MysqlPortOwner::None | MysqlPortOwner::Envkit => None,
        MysqlPortOwner::Source => Some(format!(
            "{label}'s MySQL is still running on port {port}, the port EnvKit's MySQL uses — stop it in {label} and retry."
        )),
        MysqlPortOwner::Foreign => {
            Some(format!("another program is using port {port}, the port EnvKit's MySQL uses — stop it and retry."))
        }
    }
}

/// Options of [`import_dumps`].
#[derive(Default)]
pub struct ImportOptions<'a> {
    /// Import over a database EnvKit already has (the old behaviour).
    pub overwrite: bool,
    /// Defaults to [`SystemIo`].
    pub io: Option<&'a dyn DbProcessIo>,
    /// Defaults to "the file exists".
    pub client_exists: Option<&'a dyn Fn(&str) -> bool>,
    /// Extra env for EnvKit's client: its saved root password as `MYSQL_PWD`, if any (TS
    /// `mysqlClientEnv(targetPort)`; the caller looks it up).
    pub env: Option<Vec<(String, String)>>,
}

/// Phase 2 — import already-dumped .sql files into the (running) EnvKit MariaDB. Cleans
/// up each dump file as it goes.
///
/// A database EnvKit's server already has is skipped (listed in `existing`), not imported
/// over: running an import a second time must not replace what the user changed in EnvKit
/// since the first one. `overwrite` restores the old behaviour. When the target's
/// databases can't be listed nothing is imported — without the list there is no telling
/// what would be overwritten.
pub fn import_dumps(
    dumps: &[DumpedDb],
    target_client_exe: &str,
    target_port: u16,
    target_defaults_file: Option<&str>,
    on_progress: &mut dyn FnMut(&str),
    opts: &ImportOptions<'_>,
) -> ImportResult {
    let io: &dyn DbProcessIo = opts.io.unwrap_or(&SystemIo);
    let mut result = ImportResult::default();
    let remove_dump = |file: &str| {
        let _ = fs::remove_file(file);
    };
    let client_exists = match opts.client_exists {
        Some(f) => f(target_client_exe),
        None => Path::new(target_client_exe).exists(),
    };
    if !client_exists {
        for d in dumps {
            result.failed.push(FailedDb { db: d.db.clone(), error: "EnvKit MariaDB client not found".into() });
        }
        return result;
    }
    let env = opts.env.as_deref();
    let base_args = |db: Option<&str>| -> Vec<String> {
        let mut a = Vec::new();
        if let Some(df) = target_defaults_file.filter(|d| !d.is_empty()) {
            a.push(format!("--defaults-file={df}"));
        }
        a.extend([format!("--port={target_port}"), "-h".into(), "127.0.0.1".into(), "-u".into(), "root".into()]);
        a.push("--default-character-set=utf8mb4".into());
        // A dump's extended INSERT can pass the client's 16M default (ERROR 2020 / 2013).
        a.push("--max-allowed-packet=1073741824".into());
        if let Some(db) = db {
            a.push(crate::databases::db::names::mysql_client_arg(db));
        }
        a
    };

    // Names compare case-insensitively: EnvKit's server runs with lower_case_table_names
    // on Windows and macOS.
    let mut present: HashSet<String> = HashSet::new();
    if !opts.overwrite && !dumps.is_empty() {
        let mut args = base_args(None);
        args.extend(["-N", "-s", "--raw", "-e", "SHOW DATABASES"].map(String::from));
        let listed = io.capture(target_client_exe, &args, Some(Duration::from_secs(30)), env);
        if listed.code != 0 {
            let err = listed.err.unwrap_or_default();
            let why = err.trim().split('\n').next_back().map(|l| l.strip_suffix('\r').unwrap_or(l)).unwrap_or("");
            let error = if why.is_empty() {
                "could not list EnvKit's databases to check for existing ones".to_string()
            } else {
                format!("could not list EnvKit's databases to check for existing ones ({why})")
            };
            for d in dumps {
                result.failed.push(FailedDb { db: d.db.clone(), error: error.clone() });
                remove_dump(&d.file);
            }
            return result;
        }
        present = listed.out.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
    }

    let total = dumps.iter().filter(|d| !present.contains(&d.db.to_lowercase())).count();
    let mut i = 0;
    for DumpedDb { db, file } in dumps {
        if present.contains(&db.to_lowercase()) {
            result.existing.push(db.clone());
            remove_dump(file);
            continue;
        }
        i += 1;
        on_progress(&format!("Importing {db} ({i}/{total})…"));
        let create = InputSource::Text(format!(
            "CREATE DATABASE IF NOT EXISTS {} CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci;",
            crate::databases::db::names::ident("mariadb", db)
        ));
        let res = io
            .run_with_input(target_client_exe, &base_args(None), &create, env)
            .and_then(|()| io.run_with_input(target_client_exe, &base_args(Some(db)), &InputSource::File(PathBuf::from(file)), env));
        match res {
            Ok(()) => result.imported.push(db.clone()),
            Err(error) => result.failed.push(FailedDb { db: db.clone(), error }),
        }
        remove_dump(file);
    }
    result
}

/// The result note for databases [`import_dumps`] left alone, or None.
pub fn existing_databases_note(existing: &[String]) -> Option<String> {
    (!existing.is_empty()).then(|| format!("Already in EnvKit, not imported: {}.", existing.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const WAMP_DATADIR: &str = "C:\\wamp64\\bin\\mariadb\\mariadb11.4.9\\data";

    type CaptureFn = dyn Fn(&str, &[String]) -> CaptureResult + Send + Sync;
    type CaptureCall = (String, Vec<String>, Option<Vec<(String, String)>>);

    /// Records every call; `capture` answers through `on_capture` (default: code 0).
    #[derive(Default)]
    struct FakeIo {
        on_capture: Option<Box<CaptureFn>>,
        captures: Mutex<Vec<CaptureCall>>,
        inputs: Mutex<Vec<(String, Vec<String>, InputSource)>>,
        fail_input: Option<String>,
        force_kills: AtomicUsize,
        /// What force_kill does to the server: make it exit.
        kill_exits: bool,
    }

    impl DbProcessIo for FakeIo {
        fn capture(&self, exe: &str, args: &[String], _t: Option<Duration>, env: Option<&EnvVars>) -> CaptureResult {
            self.captures.lock().unwrap().push((exe.to_string(), args.to_vec(), env.map(<[_]>::to_vec)));
            match &self.on_capture {
                Some(f) => f(exe, args),
                None => CaptureResult::default(),
            }
        }
        fn run_with_input(&self, exe: &str, args: &[String], input: &InputSource, _e: Option<&EnvVars>) -> Result<(), String> {
            self.inputs.lock().unwrap().push((exe.to_string(), args.to_vec(), input.clone()));
            match &self.fail_input {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
        fn force_kill(&self, server: &mut dyn TempServerHandle) {
            self.force_kills.fetch_add(1, Ordering::SeqCst);
            if self.kill_exits {
                server.kill();
            }
        }
    }

    /// A mysqld stand-in: `exit_after` makes it exit like the real one, a bit later.
    #[derive(Clone, Default)]
    struct FakeServer {
        exited: Arc<AtomicBool>,
        signals: Arc<Mutex<Vec<&'static str>>>,
        exit_on_term: bool,
    }

    impl FakeServer {
        fn exit_after(&self, ms: u64) {
            let flag = Arc::clone(&self.exited);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(ms));
                flag.store(true, Ordering::SeqCst);
            });
        }
    }

    impl TempServerHandle for FakeServer {
        fn pid(&self) -> Option<u32> {
            Some(4242)
        }
        fn has_exited(&mut self) -> bool {
            self.exited.load(Ordering::SeqCst)
        }
        fn terminate(&mut self) -> bool {
            self.signals.lock().unwrap().push("SIGTERM");
            if self.exit_on_term {
                self.exit_after(5);
            }
            true
        }
        fn kill(&mut self) -> bool {
            self.signals.lock().unwrap().push("SIGKILL");
            self.exited.store(true, Ordering::SeqCst);
            true
        }
    }

    fn ok(code: i32, out: &str) -> CaptureResult {
        CaptureResult { code, out: out.into(), ..CaptureResult::default() }
    }

    fn win(ms: u64) -> StopOptions {
        StopOptions { timeout: Duration::from_millis(ms), windows: true }
    }

    fn target(admin: Option<&str>, client: Option<&str>) -> TempServerTarget {
        TempServerTarget { port: 33071, admin: admin.map(String::from), client: client.map(String::from) }
    }

    // ── laragon.test.ts ────────────────────────────────────────────────────────

    #[test]
    fn transform_maps_0900_collations() {
        let out = transform_dump_for_mariadb("CREATE TABLE t (a int) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;");
        assert!(out.contains("utf8mb4_general_ci"));
        assert!(!out.contains("utf8mb4_0900_ai_ci"));
        assert!(transform_dump_for_mariadb("COLLATE=utf8mb4_0900_as_cs").contains("utf8mb4_bin"));
        assert_eq!(transform_dump_for_mariadb("COLLATE=UTF8MB4_0900_AS_CI"), "COLLATE=utf8mb4_general_ci");
        assert_eq!(transform_dump_for_mariadb("CHARSET=utf8mb3"), "CHARSET=utf8");
    }

    #[test]
    fn transform_neutralises_version_gated_comments() {
        let out = transform_dump_for_mariadb("/*!80016 DEFERRED */");
        assert!(!out.contains("/*!80016"));
        assert!(out.contains("/* 80016 "));
        assert_eq!(transform_dump_for_mariadb("/*!90001 X */ /*!40101 SET */"), "/* 90001  X */ /*!40101 SET */");
        let sql = "INSERT INTO `users` VALUES (1, \"a\");";
        assert_eq!(transform_dump_for_mariadb(sql), sql);
    }

    #[test]
    fn dump_args_keep_oracle_flags_for_mysql_only() {
        let a = dump_args(DbEngineFamily::Mysql, 33071, "shop", None);
        assert!(a.contains(&"--set-gtid-purged=OFF".to_string()));
        assert!(a.contains(&"--column-statistics=0".to_string()));
        assert_eq!(a.last().map(String::as_str), Some("shop"));
        assert_eq!(a[0], "--port=33071");
        let a = dump_args(DbEngineFamily::Mariadb, 33071, "shop", None);
        assert!(!a.contains(&"--set-gtid-purged=OFF".to_string()));
        assert!(!a.contains(&"--column-statistics=0".to_string()));
        assert!(a.contains(&"--single-transaction".to_string()));
        assert_eq!(a.last().map(String::as_str), Some("shop"));
    }

    #[test]
    fn dump_args_version_gating() {
        let has = |v: Option<&str>| dump_args(DbEngineFamily::Mysql, 1, "d", v).contains(&"--column-statistics=0".to_string());
        assert!(!has(Some("5.7.44")));
        assert!(has(Some("8.0.30")));
        assert!(has(Some("9.4.0")));
        // Unknown or unreadable version: keep it (JS `!(NaN < 8)`).
        assert!(has(None));
        assert!(has(Some("abc")));
        // 5.7 still gets --set-gtid-purged (Oracle).
        assert!(dump_args(DbEngineFamily::Mysql, 1, "d", Some("5.7.44")).contains(&"--set-gtid-purged=OFF".to_string()));
        assert!(dump_args(DbEngineFamily::Unknown, 1, "d", None).contains(&"--set-gtid-purged=OFF".to_string()));
    }

    #[test]
    fn laragon_live_port_comes_from_its_my_ini_else_3306() {
        let t = tempfile::tempdir().unwrap();
        let ver = t.path().join("bin").join("mysql").join("mysql-8.4.3-winx64");
        fs::create_dir_all(ver.join("bin")).unwrap();
        let db = LaragonDbInfo { bin_dir: Some(ver.join("bin").to_string_lossy().into_owned()), ..LaragonDbInfo::default() };
        // No my.ini, or one without a [mysqld] port: the TS default.
        assert_eq!(laragon_dump_options(&db).port, None);
        fs::write(ver.join("my.ini"), "[client]\nport=3399\n[mysqld]\ndatadir=C:/laragon/data/mysql-8.4\n").unwrap();
        assert_eq!(laragon_dump_options(&db).port, None, "a [client] port is not the server's");
        fs::write(ver.join("my.ini"), "[client]\nport=3399\n[mysqld]\ndatadir=C:/laragon/data/mysql-8.4\nport = 3307\n").unwrap();
        let o = laragon_dump_options(&db);
        assert_eq!(o.port, Some(3307));
        assert!(o.label.is_none() && o.defaults_file.is_none() && o.server_args.is_empty(), "otherwise the TS default");
        // A Laragon whose version folder has no bin\ (bin_dir is the version folder itself).
        let flat = LaragonDbInfo { bin_dir: Some(ver.to_string_lossy().into_owned()), ..LaragonDbInfo::default() };
        assert_eq!(laragon_dump_options(&flat).port, Some(3307));
        assert_eq!(laragon_dump_options(&LaragonDbInfo::default()).port, None);
    }

    #[test]
    fn temp_server_args_reproduce_laragon() {
        let mut a = temp_server_args("C:\\laragon\\data\\mysql-8.4", DbEngineFamily::Mysql, 33071, "err.log", &DumpSourceOptions::default());
        // Unix only: a socket of its own, so the temp server never binds the build's default.
        if cfg!(unix) {
            assert_eq!(a.pop().as_deref(), Some("--socket=mysqld-33071.sock"));
        }
        assert_eq!(
            a,
            [
                "--datadir=C:\\laragon\\data\\mysql-8.4",
                "--port=33071",
                "--bind-address=127.0.0.1",
                "--loose-mysqlx=0",
                "--skip-networking=0",
                "--log-error=err.log",
            ]
        );
        let opts = DumpSourceOptions {
            defaults_file: Some("my.ini".into()),
            server_args: vec!["--innodb-read-only=1".into()],
            ..DumpSourceOptions::default()
        };
        let a = temp_server_args("d", DbEngineFamily::Mariadb, 33071, "err.log", &opts);
        assert_eq!(a[0], "--defaults-file=my.ini");
        assert_eq!(a.last().map(String::as_str), Some("--innodb-read-only=1"));
        assert!(!a.contains(&"--loose-mysqlx=0".to_string()));
        // A socket the defaults/server args already name is not overridden.
        let own = DumpSourceOptions { server_args: vec!["--socket=/x/own.sock".into()], ..DumpSourceOptions::default() };
        let a = temp_server_args("d", DbEngineFamily::Mariadb, 33071, "err.log", &own);
        assert_eq!(a.iter().filter(|x| x.starts_with("--socket")).count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_sits_beside_the_error_log_unless_the_path_is_too_long() {
        assert_eq!(temp_socket_path("/tmp/imp/x.err", 33071), "/tmp/imp/mysqld-33071.sock");
        let long = format!("/{}/x.err", "d".repeat(120));
        assert_eq!(temp_socket_path(&long, 33071), "/tmp/envkit-import-33071.sock");
    }

    #[test]
    fn port_owner_by_binary_folder() {
        let envkit = Some("C:\\ProgramData\\envkit\\services\\mysql\\11.8.2\\bin");
        let source = Some("C:\\xampp\\mysql\\bin");
        assert_eq!(mysql_port_owner(None, envkit, source), MysqlPortOwner::None);
        assert_eq!(
            mysql_port_owner(Some(Some("C:\\ProgramData\\EnvKit\\services\\mysql\\11.8.2\\bin\\mysqld.exe")), envkit, source),
            MysqlPortOwner::Envkit
        );
        assert_eq!(mysql_port_owner(Some(Some("C:\\xampp\\mysql\\bin\\mysqld.exe")), envkit, source), MysqlPortOwner::Source);
        assert_eq!(mysql_port_owner(Some(Some("C:\\wamp64\\bin\\mysql\\bin\\mysqld.exe")), envkit, source), MysqlPortOwner::Foreign);
        assert_eq!(mysql_port_owner(Some(None), envkit, source), MysqlPortOwner::Foreign);
        assert_eq!(mysql_port_owner(Some(Some("C:\\xampp\\mysql\\bin\\mysqld.exe")), None, None), MysqlPortOwner::Foreign);
        // No slash at all: JS slices off the last character (bug-for-bug).
        assert_eq!(mysql_port_owner(Some(Some("mysqldx")), Some("mysqld"), None), MysqlPortOwner::Envkit);
    }

    #[test]
    fn import_target_notes() {
        assert_eq!(import_target_note(MysqlPortOwner::None, 3306, "XAMPP"), None);
        assert_eq!(import_target_note(MysqlPortOwner::Envkit, 3306, "XAMPP"), None);
        assert_eq!(
            import_target_note(MysqlPortOwner::Source, 3306, "XAMPP").as_deref(),
            Some("XAMPP's MySQL is still running on port 3306, the port EnvKit's MySQL uses — stop it in XAMPP and retry.")
        );
        assert_eq!(
            import_target_note(MysqlPortOwner::Foreign, 3307, "XAMPP").as_deref(),
            Some("another program is using port 3307, the port EnvKit's MySQL uses — stop it and retry.")
        );
    }

    // ── import-db-pipeline.test.ts ─────────────────────────────────────────────

    #[test]
    fn probe_matches_escaped_and_raw_output() {
        // Verbatim from `mysql.exe -N -s -e "SELECT @@datadir"` against WampServer's MariaDB.
        assert!(server_serves_data_dir("C:\\\\wamp64\\\\bin\\\\mariadb\\\\mariadb11.4.9\\\\data\\\\\r\n", WAMP_DATADIR));
        assert!(server_serves_data_dir("C:\\wamp64\\bin\\mariadb\\mariadb11.4.9\\data\\\n", WAMP_DATADIR));
        assert!(!server_serves_data_dir("C:\\wamp64\\bin\\mysql\\mysql8.4.7\\data\\", WAMP_DATADIR));
        assert!(server_serves_data_dir("/opt/lampp/var/mysql/\n", "/opt/lampp/var/mysql"));
    }

    #[test]
    fn find_running_server_asks_for_raw_output() {
        let io = FakeIo {
            on_capture: Some(Box::new(|_, _| ok(0, "C:\\wamp64\\bin\\mariadb\\mariadb11.4.9\\data\\\n"))),
            ..FakeIo::default()
        };
        assert!(find_running_server("mysql.exe", WAMP_DATADIR, 3307, &io));
        let args = io.captures.lock().unwrap()[0].1.clone();
        for a in ["--port=3307", "-N", "-s", "--raw"] {
            assert!(args.contains(&a.to_string()), "{a}");
        }
        let io = FakeIo { on_capture: Some(Box::new(|_, _| ok(1, WAMP_DATADIR))), ..FakeIo::default() };
        assert!(!find_running_server("mysql.exe", WAMP_DATADIR, 3307, &io));
    }

    #[test]
    fn norm_path_keeps_unc_and_collapses_slashes() {
        assert_eq!(
            mysql_port_owner(
                Some(Some("C:\\wamp64\\bin\\mariadb\\mariadb11.4.9\\bin\\mysqld.exe")),
                Some("C:\\ProgramData\\envkit\\services\\mysql\\bin"),
                Some("C:\\wamp64\\bin\\mariadb\\mariadb11.4.9\\bin\\"),
            ),
            MysqlPortOwner::Source
        );
        // A UNC path keeps its leading `//`: \\nas\share is not \share.
        assert_eq!(
            mysql_port_owner(Some(Some("\\\\nas\\share\\bin\\mysqld.exe")), Some("\\\\nas\\share\\bin"), None),
            MysqlPortOwner::Envkit
        );
        assert_eq!(
            mysql_port_owner(Some(Some("\\\\nas\\share\\bin\\mysqld.exe")), Some("\\nas\\share\\bin"), None),
            MysqlPortOwner::Foreign
        );
        assert_eq!(norm_path("  C:\\\\A\\\\b\\\\ "), "c:/a/b");
        assert_eq!(norm_path("////x//y"), "//x/y");
        assert_eq!(norm_path("/"), "/");
        assert_eq!(norm_path("///"), "/");
    }

    #[test]
    fn stop_with_mysqladmin_never_force_kills_a_server_that_exits() {
        let mut server = FakeServer::default();
        let s2 = server.clone();
        let io = FakeIo {
            on_capture: Some(Box::new(move |_, _| {
                s2.exit_after(5);
                ok(0, "")
            })),
            ..FakeIo::default()
        };
        let res = stop_temp_server(&mut server, &target(Some("C:\\w\\bin\\mysqladmin.exe"), Some("C:\\w\\bin\\mysql.exe")), &io, win(2000));
        assert_eq!(res, StopResult { exited: true, forced: false });
        let calls = io.captures.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "C:\\w\\bin\\mysqladmin.exe");
        assert_eq!(calls[0].1, admin_shutdown_args(33071));
        assert_eq!(io.force_kills.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_falls_back_to_sql_shutdown() {
        let mut server = FakeServer::default();
        let s2 = server.clone();
        let io = FakeIo {
            on_capture: Some(Box::new(move |exe, _| {
                if exe.ends_with("mysqladmin.exe") {
                    return ok(1, "");
                }
                s2.exit_after(5);
                ok(0, "")
            })),
            ..FakeIo::default()
        };
        let res = stop_temp_server(&mut server, &target(Some("C:\\w\\bin\\mysqladmin.exe"), Some("C:\\w\\bin\\mysql.exe")), &io, win(3000));
        assert!(!res.forced);
        assert_eq!(io.captures.lock().unwrap()[1].1, sql_shutdown_args(33071));
        assert_eq!(sql_shutdown_args(33071)[0], "--no-defaults");
        assert_eq!(io.force_kills.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_force_kills_when_every_graceful_stop_fails() {
        let mut server = FakeServer::default();
        let io = FakeIo { on_capture: Some(Box::new(|_, _| ok(1, ""))), kill_exits: true, ..FakeIo::default() };
        let res = stop_temp_server(&mut server, &target(Some("C:\\w\\bin\\mysqladmin.exe"), Some("C:\\w\\bin\\mysql.exe")), &io, win(100));
        assert_eq!(res, StopResult { exited: true, forced: true });
        assert_eq!(io.force_kills.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stop_force_kills_a_server_that_accepted_but_never_exits() {
        let mut server = FakeServer::default();
        let io = FakeIo { kill_exits: true, ..FakeIo::default() };
        let res = stop_temp_server(&mut server, &target(Some("C:\\w\\bin\\mysqladmin.exe"), None), &io, win(50));
        assert!(res.forced);
        assert_eq!(io.force_kills.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stop_keeps_waiting_when_mysqladmin_times_out() {
        let mut server = FakeServer::default();
        let s2 = server.clone();
        let io = FakeIo {
            on_capture: Some(Box::new(move |_, _| {
                s2.exit_after(30);
                CaptureResult { code: -1, timed_out: true, ..CaptureResult::default() }
            })),
            ..FakeIo::default()
        };
        let res = stop_temp_server(&mut server, &target(Some("C:\\w\\bin\\mysqladmin.exe"), Some("C:\\w\\bin\\mysql.exe")), &io, win(2000));
        assert_eq!(res, StopResult { exited: true, forced: false });
        assert_eq!(io.captures.lock().unwrap().len(), 1); // no SQL SHUTDOWN against a server mid-exit
        assert_eq!(io.force_kills.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_uses_sigterm_off_windows_before_any_kill() {
        let mut server = FakeServer { exit_on_term: true, ..FakeServer::default() };
        let io = FakeIo::default();
        let res = stop_temp_server(&mut server, &target(None, None), &io, StopOptions { timeout: Duration::from_secs(2), windows: false });
        assert_eq!(res, StopResult { exited: true, forced: false });
        assert_eq!(*server.signals.lock().unwrap(), ["SIGTERM"]);
        assert_eq!(io.force_kills.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_has_no_sigterm_step_on_windows() {
        let mut server = FakeServer { exit_on_term: true, ..FakeServer::default() };
        let io = FakeIo { kill_exits: true, ..FakeIo::default() };
        let res = stop_temp_server(&mut server, &target(None, None), &io, win(200));
        assert_eq!(res, StopResult { exited: true, forced: true });
        assert_eq!(*server.signals.lock().unwrap(), ["SIGKILL"]);
    }

    #[test]
    fn stop_does_nothing_for_a_server_that_already_exited() {
        let mut server = FakeServer::default();
        server.exited.store(true, Ordering::SeqCst);
        let io = FakeIo::default();
        let res = stop_temp_server(&mut server, &target(Some("a"), Some("c")), &io, StopOptions::default());
        assert_eq!(res, StopResult { exited: true, forced: false });
        assert!(io.captures.lock().unwrap().is_empty());
    }

    #[test]
    fn removes_only_server_files_the_temp_server_created() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path();
        fs::write(dir.join("ddl_recovery.log"), "theirs").unwrap();
        fs::write(dir.join("aria_log.00000001"), "theirs").unwrap();
        let before = snapshot_server_files(dir);
        fs::write(dir.join("tc.log"), "ours").unwrap();
        assert_eq!(remove_new_server_files(dir, &before), ["tc.log"]);
        let mut left: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["aria_log.00000001", "ddl_recovery.log"]);
    }

    fn dumps_of(dir: &Path, dbs: &[&str]) -> Vec<DumpedDb> {
        dbs.iter()
            .map(|db| {
                let file = dir.join(format!("{db}.sql"));
                fs::write(&file, "-- dump").unwrap();
                DumpedDb { db: db.to_string(), file: file.to_string_lossy().into_owned() }
            })
            .collect()
    }

    fn dir_is_empty(dir: &Path) -> bool {
        fs::read_dir(dir).unwrap().next().is_none()
    }

    #[test]
    fn import_skips_a_database_envkit_has_and_imports_a_new_one() {
        let t = tempfile::tempdir().unwrap();
        let io = FakeIo {
            on_capture: Some(Box::new(|_, _| ok(0, "information_schema\nmysql\nShop_DB\r\nperformance_schema\n"))),
            ..FakeIo::default()
        };
        let yes = |_: &str| true;
        let env = vec![("MYSQL_PWD".to_string(), "pw".to_string())];
        let opts = ImportOptions { io: Some(&io), client_exists: Some(&yes), env: Some(env.clone()), ..ImportOptions::default() };
        let mut log = Vec::new();
        let res = import_dumps(&dumps_of(t.path(), &["shop_db", "wiki"]), "mysql.exe", 3306, Some("my.ini"), &mut |m| log.push(m.to_string()), &opts);
        assert_eq!(res.existing, ["shop_db"]);
        assert_eq!(res.imported, ["wiki"]);
        assert!(res.failed.is_empty());
        let inputs = io.inputs.lock().unwrap().clone();
        assert_eq!(inputs.len(), 2);
        match &inputs[0].2 {
            InputSource::Text(t) => assert!(t.contains("`wiki`")),
            other => panic!("{other:?}"),
        }
        assert_eq!(inputs[0].1[0], "--defaults-file=my.ini");
        assert_eq!(inputs[1].1.last().map(String::as_str), Some("--database=wiki"));
        assert!(matches!(inputs[1].2, InputSource::File(_)));
        let listing = io.captures.lock().unwrap()[0].clone();
        assert_eq!(listing.2, Some(env));
        assert!(listing.1.ends_with(&["-N", "-s", "--raw", "-e", "SHOW DATABASES"].map(String::from)));
        assert!(dir_is_empty(t.path()));
        assert_eq!(log, ["Importing wiki (1/1)…"]);
        assert_eq!(existing_databases_note(&res.existing).as_deref(), Some("Already in EnvKit, not imported: shop_db."));
        assert_eq!(existing_databases_note(&[]), None);
    }

    #[test]
    fn import_nothing_when_envkits_databases_cannot_be_listed() {
        let t = tempfile::tempdir().unwrap();
        let io = FakeIo {
            on_capture: Some(Box::new(|_, _| CaptureResult {
                code: 1,
                err: Some("Warning: x\nERROR 2002 (HY000): Can't connect to server on '127.0.0.1'\n".into()),
                ..CaptureResult::default()
            })),
            ..FakeIo::default()
        };
        let yes = |_: &str| true;
        let opts = ImportOptions { io: Some(&io), client_exists: Some(&yes), ..ImportOptions::default() };
        let res = import_dumps(&dumps_of(t.path(), &["wiki"]), "mysql.exe", 3306, None, &mut |_| {}, &opts);
        assert!(res.imported.is_empty());
        assert_eq!(res.failed.len(), 1);
        assert_eq!(res.failed[0].db, "wiki");
        assert_eq!(
            res.failed[0].error,
            "could not list EnvKit's databases to check for existing ones (ERROR 2002 (HY000): Can't connect to server on '127.0.0.1')"
        );
        assert!(io.inputs.lock().unwrap().is_empty());
        assert!(dir_is_empty(t.path()));
    }

    #[test]
    fn import_overwrite_skips_the_listing() {
        let t = tempfile::tempdir().unwrap();
        let io = FakeIo { on_capture: Some(Box::new(|_, _| ok(0, "wiki\n"))), ..FakeIo::default() };
        let yes = |_: &str| true;
        let opts = ImportOptions { overwrite: true, io: Some(&io), client_exists: Some(&yes), ..ImportOptions::default() };
        let res = import_dumps(&dumps_of(t.path(), &["wiki"]), "mysql.exe", 3306, None, &mut |_| {}, &opts);
        assert_eq!(res.imported, ["wiki"]);
        assert!(io.captures.lock().unwrap().is_empty());
    }

    #[test]
    fn import_failures_and_a_missing_client() {
        let t = tempfile::tempdir().unwrap();
        let io = FakeIo { fail_input: Some("ERROR 1064".into()), ..FakeIo::default() };
        let yes = |_: &str| true;
        let opts = ImportOptions { io: Some(&io), client_exists: Some(&yes), ..ImportOptions::default() };
        let res = import_dumps(&dumps_of(t.path(), &["a"]), "mysql.exe", 3306, None, &mut |_| {}, &opts);
        assert_eq!(res.failed, [FailedDb { db: "a".into(), error: "ERROR 1064".into() }]);
        assert!(dir_is_empty(t.path()));

        let opts = ImportOptions { io: Some(&io), ..ImportOptions::default() };
        let res = import_dumps(&dumps_of(t.path(), &["b"]), &t.path().join("nope.exe").to_string_lossy(), 3306, None, &mut |_| {}, &opts);
        assert_eq!(res.failed, [FailedDb { db: "b".into(), error: "EnvKit MariaDB client not found".into() }]);
    }

    #[test]
    fn progress_wording_names_the_server() {
        let db = LaragonDbInfo {
            family: DbEngineFamily::Mysql,
            version: Some("8.4.0".into()),
            data_dir: Some("C:\\laragon\\data\\mysql-8".into()),
            databases: vec!["a".into()],
            ..LaragonDbInfo::default()
        };
        let t = tempfile::tempdir().unwrap();
        let res = dump_laragon_databases(&db, t.path(), &mut |_| {}, &DumpSourceOptions::default());
        assert_eq!(res.note.as_deref(), Some("Laragon MySQL tools not found (mysqld/mysqldump)."));
        let opts = DumpSourceOptions {
            label: Some("WampServer".into()),
            server_name: Some("WampServer's MariaDB".into()),
            ..DumpSourceOptions::default()
        };
        let res = dump_laragon_databases(&db, t.path(), &mut |_| {}, &opts);
        assert_eq!(res.note.as_deref(), Some("WampServer's MariaDB tools not found (mysqld/mysqldump)."));
        let none = LaragonDbInfo {
            mysqld: Some("m".into()),
            mysqldump: Some("d".into()),
            databases: vec![],
            ..db.clone()
        };
        let opts = DumpSourceOptions { label: Some("XAMPP".into()), ..DumpSourceOptions::default() };
        let res = dump_laragon_databases(&none, t.path(), &mut |_| {}, &opts);
        assert_eq!(res.note.as_deref(), Some("no user databases in XAMPP."));
        assert!(dir_is_empty(t.path()));
    }

    #[test]
    fn slugs_and_dump_file_names() {
        assert_eq!(label_slug("Laragon"), "laragon");
        assert_eq!(label_slug("WampServer's MariaDB"), "wampserver-s-mariadb");
        assert_eq!(label_slug("  XAMPP!! "), "xampp");
        assert_eq!(dump_file_name("shop-db"), "shop-db.sql");
        assert_ne!(dump_file_name("a b"), dump_file_name("a_b"));
    }

    #[test]
    fn serialises_with_the_ts_field_names() {
        let r = DumpResult { err_log: Some("e".into()), tmp_dir: Some("t".into()), ..DumpResult::default() };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["errLog"], "e");
        assert_eq!(v["tmpDir"], "t");
        assert!(v.get("note").is_none());
        assert_eq!(serde_json::to_value(MysqlPortOwner::Envkit).unwrap(), "envkit");
    }

    // ── the real process plumbing, with tiny /bin/sh stand-ins (unix only) ─────

    #[cfg(unix)]
    mod processes {
        use super::*;

        /// Written by a child `sh`, not by this process: on Linux an exec fails with ETXTBSY
        /// ("Text file busy") when another test thread forked while this process still held the
        /// script open for writing.
        fn script(dir: &Path, name: &str, body: &str) -> String {
            let p = dir.join(name);
            let ok = std::process::Command::new("/bin/sh")
                .args(["-c", "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh"])
                .arg(format!("#!/bin/sh\n{body}\n"))
                .arg(&p)
                .status()
                .unwrap()
                .success();
            assert!(ok, "writing {}", p.display());
            p.to_string_lossy().into_owned()
        }

        #[test]
        fn system_io_capture_runs_times_out_and_reports_spawn_errors() {
            let t = tempfile::tempdir().unwrap();
            let echo = script(t.path(), "echo.sh", "echo \"out:$1:$MYSQL_PWD\"; echo err >&2; exit 3");
            let env = [("MYSQL_PWD".to_string(), "pw".to_string())];
            let r = SystemIo.capture(&echo, &["a".into()], Some(Duration::from_secs(10)), Some(&env));
            assert_eq!(r.code, 3);
            assert_eq!(r.out, "out:a:pw\n");
            assert_eq!(r.err.as_deref(), Some("err\n"));
            assert!(!r.timed_out);

            let slow = script(t.path(), "slow.sh", "echo started; exec sleep 5");
            let start = Instant::now();
            let r = SystemIo.capture(&slow, &[], Some(Duration::from_millis(300)), None);
            assert!(r.timed_out);
            assert_eq!(r.code, -1);
            assert!(start.elapsed() < Duration::from_secs(4));

            let r = SystemIo.capture(&t.path().join("missing").to_string_lossy(), &[], None, None);
            assert_eq!(r.code, -1);
            assert!(!r.timed_out);
        }

        #[test]
        fn system_io_run_with_input_feeds_stdin() {
            let t = tempfile::tempdir().unwrap();
            let sink = t.path().join("sink.txt");
            let cat = script(t.path(), "cat.sh", &format!("cat > '{}'", sink.display()));
            SystemIo.run_with_input(&cat, &[], &InputSource::Text("CREATE DATABASE x;".into()), None).unwrap();
            assert_eq!(fs::read_to_string(&sink).unwrap(), "CREATE DATABASE x;");
            let dump = t.path().join("d.sql");
            fs::write(&dump, "INSERT 1;\n").unwrap();
            SystemIo.run_with_input(&cat, &[], &InputSource::File(dump), None).unwrap();
            assert_eq!(fs::read_to_string(&sink).unwrap(), "INSERT 1;\n");

            let fail = script(t.path(), "fail.sh", "cat >/dev/null; echo 'ERROR 1064 near x' >&2; exit 1");
            assert_eq!(SystemIo.run_with_input(&fail, &[], &InputSource::Text("x".into()), None), Err("ERROR 1064 near x".into()));
            let quiet = script(t.path(), "quiet.sh", "exit 2");
            assert_eq!(SystemIo.run_with_input(&quiet, &[], &InputSource::Text("x".into()), None), Err("client exited 2".into()));
        }

        #[test]
        fn system_io_force_kill_and_child_handle() {
            let t = tempfile::tempdir().unwrap();
            let slow = script(t.path(), "srv.sh", "exec sleep 30");
            let mut child = Command::new(&slow).spawn().unwrap();
            assert!(!child.has_exited());
            SystemIo.force_kill(&mut child);
            assert!(exit_within(&mut child, Duration::from_secs(5)));

            // SIGTERM through the Child handle: the stop sequence's unix step.
            let mut child = Command::new(&slow).spawn().unwrap();
            let res = stop_temp_server(&mut child, &target(None, None), &SystemIo, StopOptions { timeout: Duration::from_secs(5), windows: false });
            assert_eq!(res, StopResult { exited: true, forced: false });
        }

        /// The source server already runs on its data dir: the dump uses it (no temp
        /// server), rewrites each dump, keeps going after a failed database.
        #[test]
        fn dumps_from_the_running_server() {
            let t = tempfile::tempdir().unwrap();
            let bin = t.path().join("bin");
            fs::create_dir_all(&bin).unwrap();
            let data = t.path().join("data");
            fs::create_dir_all(&data).unwrap();
            let client = script(&bin, "mysql.exe", &format!("echo '{}/'", data.display()));
            let dump = script(
                &bin,
                "mysqldump.exe",
                "for a; do db=$a; done\n\
                 case \"$*\" in *--port=3399*) ;; *) echo wrong port >&2; exit 9;; esac\n\
                 if [ \"$db\" = broken ]; then echo \"mysqldump: Got error: 1049: Unknown database 'broken'\" >&2; exit 2; fi\n\
                 echo \"CREATE TABLE t (a int) COLLATE=utf8mb4_0900_ai_ci; /*!80016 x */ -- $db\"",
            );
            let db = LaragonDbInfo {
                version: Some("8.0.30".into()),
                family: DbEngineFamily::Mysql,
                data_dir: Some(data.to_string_lossy().into_owned()),
                bin_dir: Some(bin.to_string_lossy().into_owned()),
                mysqld: Some(bin.join("mysqld.exe").to_string_lossy().into_owned()),
                mysqldump: Some(dump),
                client: Some(client),
                databases: vec!["shop".into(), "broken".into(), "blog v2".into()],
            };
            let tmp = t.path().join("tmp");
            let mut log = Vec::new();
            let opts = DumpSourceOptions { port: Some(3399), ..DumpSourceOptions::default() };
            let res = dump_laragon_databases(&db, &tmp, &mut |m| log.push(m.to_string()), &opts);
            assert_eq!(res.note, None);
            assert_eq!(
                log,
                [
                    "Using the running Laragon MySQL…",
                    "Exporting shop (1/3)…",
                    "Exporting broken (2/3)…",
                    "Exporting blog v2 (3/3)…",
                ]
            );
            assert_eq!(res.dumps.iter().map(|d| d.db.as_str()).collect::<Vec<_>>(), ["shop", "blog v2"]);
            assert_eq!(res.dumps[1].file, tmp.join("blog%20v2.sql").to_string_lossy());
            let sql = fs::read_to_string(&res.dumps[0].file).unwrap();
            assert_eq!(sql, "CREATE TABLE t (a int) COLLATE=utf8mb4_general_ci; /* 80016  x */ -- shop\n");
            assert_eq!(res.failed, [FailedDb { db: "broken".into(), error: "mysqldump: Got error: 1049: Unknown database 'broken'".into() }]);
            assert!(!tmp.join("broken.sql").exists());
        }

        /// The temp server never comes up: the note names the hint, the log's last lines,
        /// and where the log is kept; the files it created in the data dir are removed.
        #[test]
        fn temp_server_that_wont_start() {
            let t = tempfile::tempdir().unwrap();
            let bin = t.path().join("bin");
            fs::create_dir_all(&bin).unwrap();
            let data = t.path().join("data");
            fs::create_dir_all(&data).unwrap();
            fs::write(data.join("ddl_recovery.log"), "theirs").unwrap();
            // A mysqld that logs four+ lines, leaves a tc.log behind, and exits.
            let mysqld = script(
                &bin,
                "mysqld.exe",
                &format!(
                    "for a; do case $a in --log-error=*) log=${{a#--log-error=}};; esac; done\n\
                     printf 'l1\\nl2\\r\\nl3\\nl4\\n[ERROR] Can not lock ibdata1\\n' > \"$log\"\n\
                     : > '{}'\nexit 1",
                    data.join("tc.log").display()
                ),
            );
            // The client says another data dir is being served on 3306.
            let client = script(&bin, "mysql.exe", "echo /elsewhere");
            let db = LaragonDbInfo {
                family: DbEngineFamily::Mariadb,
                data_dir: Some(data.to_string_lossy().into_owned()),
                bin_dir: Some(bin.to_string_lossy().into_owned()),
                mysqld: Some(mysqld),
                mysqldump: Some(bin.join("mysqldump.exe").to_string_lossy().into_owned()),
                client: Some(client),
                databases: vec!["shop".into()],
                ..LaragonDbInfo::default()
            };
            let tmp = t.path().join("tmp");
            let mut log = Vec::new();
            let opts = DumpSourceOptions {
                label: Some("XAMPP".into()),
                start_timeout: Some(Duration::from_millis(1500)),
                ..DumpSourceOptions::default()
            };
            let res = dump_laragon_databases(&db, &tmp, &mut |m| log.push(m.to_string()), &opts);
            assert_eq!(log.first().map(String::as_str), Some("Starting XAMPP MySQL to read databases…"));
            let err_log = tmp.join("xampp-mysqld.err").to_string_lossy().into_owned();
            // Unless something real happens to listen on the temp port, it never comes up.
            assert!(res.note.is_some() || !res.failed.is_empty() || !res.dumps.is_empty());
            if res.dumps.is_empty() && res.failed.is_empty() {
                assert_eq!(log, ["Starting XAMPP MySQL to read databases…"]);
                assert_eq!(
                    res.note.as_deref(),
                    Some(
                        format!(
                            "could not start XAMPP MySQL — if XAMPP is open, close it (or stop its MySQL) and retry. \
                             (l2 l3 l4 [ERROR] Can not lock ibdata1) The server's log is kept at {err_log}."
                        )
                        .as_str()
                    )
                );
                assert_eq!(res.err_log.as_deref(), Some(err_log.as_str()));
                assert!(!data.join("tc.log").exists());
                assert!(data.join("ddl_recovery.log").exists());
            }
        }

        #[test]
        fn missing_mysqld_reports_the_spawn_error_and_hint() {
            let t = tempfile::tempdir().unwrap();
            let db = LaragonDbInfo {
                family: DbEngineFamily::Mysql,
                data_dir: Some(t.path().to_string_lossy().into_owned()),
                mysqld: Some(t.path().join("no-mysqld.exe").to_string_lossy().into_owned()),
                mysqldump: Some("mysqldump.exe".into()),
                databases: vec!["shop".into()],
                ..LaragonDbInfo::default()
            };
            let opts = DumpSourceOptions { start_failure_hint: Some("Close XAMPP first.".into()), ..DumpSourceOptions::default() };
            let res = dump_laragon_databases(&db, &t.path().join("tmp"), &mut |_| {}, &opts);
            let note = res.note.unwrap_or_default();
            assert!(note.starts_with("Close XAMPP first. ("), "{note}");
            assert_eq!(res.err_log, None);
        }
    }
}
