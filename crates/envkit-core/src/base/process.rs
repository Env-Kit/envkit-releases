//! Spawning children the same way on every OS.
//!
//! Every child process starts through [`std_command`] or [`command`] (or [`shell`]), never a
//! bare `Command::new`: on Windows those open no console window. The window and the daemon are
//! GUI/detached processes without a console, so each console program they start (reg.exe,
//! where.exe, mysql.exe, php.exe --version, …) otherwise got a console window of its own that
//! flashed up and took the focus (windows at every start, and in
//! a loop on Databases). `spawn_scan_tests` fails the build on a new bare `Command::new`.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use tokio::process::Command;

/// CREATE_NO_WINDOW: a console program gets a hidden console instead of a window. Ignored
/// together with DETACHED_PROCESS (no console at all), and for GUI programs, which still show.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// A `std::process::Command` for `program` that opens no console window on Windows.
pub fn std_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)] // only Windows sets flags
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    if let Some(v) = appimage_library_path() {
        match v {
            Some(v) => cmd.env("LD_LIBRARY_PATH", v),
            None => cmd.env_remove("LD_LIBRARY_PATH"),
        };
    }
    cmd
}

/// [`std_command`] for a program that must go on after this process exits: the app started again,
/// or a script that replaces it. When macOS started EnvKit at login, launchd ends whatever is left
/// in the app's process group as soon as the app exits, so the program gets a group of its own.
pub fn outliving_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)] // only unix has process groups
    let mut cmd = std_command(program);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    cmd
}

/// A `std::process::Command` that shares the caller's terminal: for a command-line wrapper whose
/// child must print to, prompt in and take Ctrl+C from the user's console (the `laravel`
/// wrapper). CREATE_NO_WINDOW would leave it without that console.
pub fn console_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(target_os = "linux")]
    if let Some(v) = appimage_library_path() {
        match v {
            Some(v) => cmd.env("LD_LIBRARY_PATH", v),
            None => cmd.env_remove("LD_LIBRARY_PATH"),
        };
    }
    cmd
}

/// A `tokio::process::Command` for `program` that opens no console window on Windows.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    #[cfg(target_os = "linux")]
    if let Some(v) = appimage_library_path() {
        match v {
            Some(v) => cmd.env("LD_LIBRARY_PATH", v),
            None => cmd.env_remove("LD_LIBRARY_PATH"),
        };
    }
    cmd
}

/// The `LD_LIBRARY_PATH` a child should get when EnvKit runs from an AppImage: the AppImage's
/// AppRun points it at the bundled libraries in its FUSE mount (`$APPDIR/usr/lib`), and every
/// child inherited that. System programs then loaded the bundled, older libsystemd and failed
/// (Ubuntu 26.04, 1.0.12: `uname: /tmp/.mount_EnvKitXXXX/usr/lib/libsystemd.so.0: version
/// `LIBSYSTEMD_254' not found`, so MariaDB setup failed). `None`: not an AppImage, leave the
/// variable alone; `Some(None)`: remove it; `Some(Some(v))`: set it to `v`.
#[cfg(target_os = "linux")]
fn appimage_library_path() -> Option<Option<OsString>> {
    let appdir = std::env::var_os("APPDIR").filter(|d| !d.is_empty())?;
    let current = std::env::var_os("LD_LIBRARY_PATH")?;
    host_library_path(&current, Path::new(&appdir))
}

/// `value` (an `LD_LIBRARY_PATH`) without the entries inside the AppImage mount `appdir`.
/// `None` when nothing pointed there (no change); `Some(None)` when nothing else is left.
pub fn host_library_path(value: &OsStr, appdir: &Path) -> Option<Option<OsString>> {
    let value = value.to_string_lossy();
    let kept: Vec<&str> = value.split(':').filter(|e| !e.is_empty() && !Path::new(e).starts_with(appdir)).collect();
    if kept.len() == value.split(':').filter(|e| !e.is_empty()).count() {
        return None;
    }
    Some((!kept.is_empty()).then(|| OsString::from(kept.join(":"))))
}

/// Why [`output_within`] has no output.
#[derive(Debug)]
pub enum SetupError {
    Spawn(std::io::Error),
    /// Still running at the deadline: it and everything it started were ended.
    TimedOut,
}

/// ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION as an OS error: Windows code integrity (Smart App
/// Control, or an App Control for Business / WDAC policy) refused to load the program at all.
pub const APP_CONTROL_SPAWN_REFUSED: i32 = 4551;

/// The message for a one-shot program that couldn't be started. Windows' application control
/// refusing it gets a message that says what to do, since starting again is refused again
/// (mariadb-install-db.exe blocked while creating a Laravel site);
/// anything else stays `<program>: <error>`.
pub fn spawn_failure(program: &std::path::Path, e: &std::io::Error) -> String {
    spawn_refusal(program, e).unwrap_or_else(|| format!("{}: {e}", program.display()))
}

/// The refusals of [`spawn_failure`] that get words of their own: the system would not start the
/// program, whatever the program is. None for any other error.
pub fn spawn_refusal(program: &std::path::Path, e: &std::io::Error) -> Option<String> {
    let name = || program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| program.display().to_string());
    if e.raw_os_error() == Some(APP_CONTROL_SPAWN_REFUSED) {
        return Some(format!(
            "Windows blocked {} (Smart App Control or an application control policy), so it can't run on this PC. Turn off Smart App Control in Windows Security > App & browser control, or ask your administrator to allow EnvKit's services folder, then try again. ({}: {e})",
            name(),
            program.display()
        ));
    }
    // EAGAIN from fork/posix_spawn: the user's (or the system's) limit of running processes. Its
    // text alone, "Resource temporarily unavailable (os error 35)", reached Databases on macOS
    //  and read as if the database had not answered.
    (e.kind() == std::io::ErrorKind::WouldBlock).then(|| {
        let system = if cfg!(target_os = "macos") { "macOS" } else { "The system" };
        format!("{system} could not start {}: too many programs are running (the limit of processes is reached). Close some programs or restart the computer, then try again. ({}: {e})", name(), program.display())
    })
}

/// The pids of the one-shot programs [`output_within`] is waiting for right now, so the daemon's
/// exit can end one that hangs ([`kill_running_setups`]).
static RUNNING_SETUPS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

// The pid of the last setup this thread started, so a test can look for its own on the list
// (which other tests add to at the same time).
#[cfg(test)]
thread_local!(static LAST_SETUP: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });

fn running_setups() -> std::sync::MutexGuard<'static, Vec<u32>> {
    RUNNING_SETUPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The one-shot programs EnvKit is waiting for right now (the Monitor page never ends one).
pub(crate) fn running_setup_pids() -> Vec<u32> {
    running_setups().clone()
}

/// Ends a process EnvKit itself started, with everything it started: its process group on unix
/// (the child was made its leader), its process tree on Windows.
fn kill_tree(pid: u32) {
    let _ = envkit_platform::current().signal_group(pid, envkit_platform::Signal::Kill);
}

/// Ends every one-shot program still running under [`output_within`] (daemon exit).
pub fn kill_running_setups() {
    let pids: Vec<u32> = running_setups().drain(..).collect();
    for pid in pids {
        tracing::warn!(pid, "ending a setup program that is still running");
        kill_tree(pid);
    }
}

/// Reads a child's pipe to its end while the child runs: a program that fills one would
/// otherwise never exit.
pub(crate) fn read_pipe(pipe: Option<impl std::io::Read + Send + 'static>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut pipe) = pipe {
        std::thread::spawn(move || {
            let mut buf = vec![];
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
    }
    rx
}

/// `Command::output()` with a deadline, for a one-shot program that must not be able to hang its
/// caller (a database's one-time setup): no stdin, its output collected, and at `timeout` the
/// program and everything it started are ended and [`SetupError::TimedOut`] comes back.
pub fn output_within(mut cmd: std::process::Command, timeout: std::time::Duration) -> Result<std::process::Output, SetupError> {
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    {
        // Its own group, so the whole of it can be ended (mariadb-install-db is a shell script
        // that starts the server).
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(SetupError::Spawn)?;
    let pid = child.id();
    running_setups().push(pid);
    #[cfg(test)]
    LAST_SETUP.set(pid);
    let (out, err) = (read_pipe(child.stdout.take()), read_pipe(child.stderr.take()));
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(Some(status)),
            Ok(None) if std::time::Instant::now() >= deadline => break Ok(None),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(e) => break Err(e),
        }
    };
    let Ok(Some(status)) = status else {
        // The tree first, while the root's pid is still its own (not reaped yet).
        kill_tree(pid);
        let _ = child.kill();
        let _ = child.wait();
        running_setups().retain(|p| *p != pid);
        return Err(match status {
            Err(e) => SetupError::Spawn(e),
            _ => SetupError::TimedOut,
        });
    };
    running_setups().retain(|p| *p != pid);
    // It has exited; something it left behind may still hold a pipe, so don't wait for ever.
    let grace = std::time::Duration::from_secs(2);
    Ok(std::process::Output { status, stdout: out.recv_timeout(grace).unwrap_or_default(), stderr: err.recv_timeout(grace).unwrap_or_default() })
}

/// The child leads its own group, so stopping it can end everything it started:
/// a process group on unix; on Windows a new console process group with no console
/// window (the supervisor then puts it in a job, see `Platform::adopt`).
/// `creation_flags` replaces the flags, so this keeps CREATE_NO_WINDOW itself.
pub fn own_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
}

/// Makes this process's stdin/stdout/stderr handles non-inheritable. Windows hands
/// every inheritable handle to every child, so without this a daemon started from the
/// window kept the window's redirected log file open, and so did each service it
/// started (seen: `shell.log` locked by envkitd and redis-server). Children
/// still get the stdio they are given: std duplicates those for the child itself.
/// A no-op on unix, where std already opens files close-on-exec.
pub fn keep_std_handles_private() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            let h = unsafe { GetStdHandle(which) };
            if !h.is_null() && h != INVALID_HANDLE_VALUE {
                unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) };
            }
        }
    }
}

/// The open-file limit envkitd asks for: the hard limit, but at most 10240 on macOS, where
/// `setrlimit` refuses more than `OPEN_MAX` (as Go's runtime does). `None` when the soft limit is
/// already there. A Mac app starts with a soft limit of 256,
/// every service inherits it, and nginx opens one access log per site, so a reload with many
/// sites failed with `open() ".../logs/sites/<site>/access.log" failed (24: Too many open files)`.
pub fn wanted_open_file_limit(soft: u64, hard: u64, macos: bool) -> Option<u64> {
    let want = if macos { hard.min(10240) } else { hard };
    (want > soft).then_some(want)
}

/// Raises this process's soft open-file limit (see [`wanted_open_file_limit`]) so every service
/// started from here inherits it. Called first thing by envkitd. A no-op on Windows.
pub fn raise_open_file_limit() {
    #[cfg(unix)]
    {
        use nix::sys::resource::{getrlimit, setrlimit, Resource};
        let Ok((soft, hard)) = getrlimit(Resource::RLIMIT_NOFILE) else { return };
        if let Some(want) = wanted_open_file_limit(soft, hard, cfg!(target_os = "macos")) {
            if let Err(e) = setrlimit(Resource::RLIMIT_NOFILE, want as _, hard) {
                tracing::warn!("could not raise the open-file limit from {soft} to {want}: {e}");
            }
        }
    }
}

/// The shell that runs a user's command line (a cron job, a dev server):
/// `/bin/sh -c` on unix, `cmd.exe /d /s /c` on Windows.
pub fn shell_program(command: &str) -> (PathBuf, Vec<String>) {
    #[cfg(windows)]
    {
        let cmd = std::env::var_os("COMSPEC").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("cmd.exe"));
        (cmd, vec!["/d".into(), "/s".into(), "/c".into(), command.to_string()])
    }
    #[cfg(not(windows))]
    {
        (PathBuf::from("/bin/sh"), vec!["-c".into(), command.to_string()])
    }
}

/// `word` in a cmd.exe line: in quotes, so `&`, `^`, `(` and spaces stay in it, and with every `%`
/// followed by an empty variable, so a folder named `100%PATH%` is not expanded (quotes don't
/// stop that, and `%%` means a `%` only inside a batch file). The standard library does the same.
pub fn cmd_word(word: &str) -> String {
    format!("\"{}\"", word.replace('%', "%%cd:~,%"))
}

/// A program's path in a [`shell`] line.
pub fn shell_word(path: &std::path::Path) -> String {
    let word = path.to_string_lossy();
    if cfg!(windows) { cmd_word(&word) } else { sh_word(&word) }
}

/// `word` in a `sh` line. In single quotes, where nothing (`$`, a backtick, `!`) means anything.
fn sh_word(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// `path` as text of a batch file, where `%%` is one `%`. It still belongs in quotes.
pub fn batch_text(path: &str) -> String {
    path.replace('%', "%%")
}

/// A batch file's text, ready to write: cmd reads it in the console's code page, so a file with a
/// folder like `مشروع` in it switches that to UTF-8 first.
pub fn batch_file(text: String) -> String {
    if text.is_ascii() { text } else { format!("@chcp 65001 >nul\r\n{text}") }
}

/// `bytes` as text in this computer's code page.
#[cfg(windows)]
pub(crate) fn code_page_text(bytes: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_ACP};
    let mut wide = vec![0u16; bytes.len()];
    let (len, room) = (i32::try_from(bytes.len()).unwrap_or(0), i32::try_from(wide.len()).unwrap_or(0));
    // SAFETY: both buffers are as long as said, and it writes at most `room` units.
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), room) };
    wide.truncate(usize::try_from(n).unwrap_or(0));
    String::from_utf16_lossy(&wide)
}

#[cfg(not(windows))]
pub(crate) fn code_page_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Adds `args` to `cmd`. On Windows a [`shell_program`] line (`/d /s /c <command>`) goes to
/// cmd.exe as typed inside one outer quote pair, which `/s` strips: the default quoting turns
/// an inner `"` into `\"`, which cmd passes on literally (a quoted sass path, say).
pub fn set_args(cmd: &mut Command, args: &[String]) {
    #[cfg(windows)]
    if let [d, s, c, line] = args {
        if d == "/d" && s == "/s" && c == "/c" {
            cmd.args([d, s, c]).raw_arg(format!("\"{line}\""));
            return;
        }
    }
    cmd.args(args);
}

/// A [`Command`] for `command` through the shell, in its own group.
pub fn shell(command: &str) -> Command {
    let (program, args) = shell_program(command);
    let mut cmd = self::command(program);
    set_args(&mut cmd, &args);
    own_group(&mut cmd);
    cmd
}

/// Something already uses TCP `port` here. A loopback bind alone is not enough: with
/// SO_REUSEADDR (which std sets on unix) macOS lets 127.0.0.1:N bind while another program
/// listens on *:N, and that program then answers the requests (a dev server got a NestJS 404).
/// So it also tries the wildcard address and a quick loopback connect. Vite listens on [::1]
/// alone, which no IPv4 check sees; a machine without IPv6 fails that bind with another error.
pub fn port_in_use(port: u16) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
    TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), std::time::Duration::from_millis(300)).is_ok()
        || TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_err()
        || TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err()
        || TcpListener::bind((Ipv6Addr::LOCALHOST, port)).is_err_and(|e| e.kind() == std::io::ErrorKind::AddrInUse)
}

/// [`shell`] for a test that waits for it.
#[cfg(all(test, windows))]
pub(crate) fn std_shell(line: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let (program, args) = shell_program(line);
    let mut cmd = std_command(program);
    cmd.args(&args[..3]).raw_arg(format!("\"{}\"", args[3]));
    cmd
}

/// Folder names that cmd.exe takes apart when a line or a batch file holds them as they are.
#[cfg(all(test, windows))]
pub(crate) const HARD_NAMES: [&str; 9] = ["R&D", "a b&c", "100%PATH%", "50% off", "a^b", "wow!", "a (b)", "it's, y=z", "مشروع & x"];

/// `kill_running_setups` ends every running setup: tests that run one take this first, so a
/// test of the shutdown can't end another test's.
#[cfg(test)]
pub(crate) fn setup_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod setup_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn fake(mode: &str) -> std::process::Command {
        let mut cmd = std_command(std::env::current_exe().unwrap());
        cmd.args(crate::services::supervisor::fake::args(mode));
        cmd
    }

    /// The setup this test ran last is no longer listed as running.
    fn assert_off_the_list() {
        let pid = LAST_SETUP.get();
        assert_ne!(pid, 0, "no setup was started");
        assert!(!running_setups().contains(&pid), "setup {pid} is still listed");
    }

    #[test]
    fn a_path_is_one_plain_word_to_sh() {
        for (path, word) in [("/a b/x", "'/a b/x'"), ("/$(id)/`id`/$HOME", "'/$(id)/`id`/$HOME'"), ("/it's \"q\"/\\n", "'/it'\\''s \"q\"/\\n'")] {
            assert_eq!(sh_word(path), word);
        }
        #[cfg(unix)]
        for name in ["a b", "$(exit 3)", "`exit 3`", "$HOME", "it's \"q\"", "a\\b", "!x"] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("here"), "").unwrap();
            let (sh, args) = shell_program(&format!("test -f {}", shell_word(&dir.join("here"))));
            assert!(std_command(sh).args(args).status().unwrap().success(), "{name}");
        }
    }

    /// The program is found, and gets the folder it is given.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_cmd_s_own_letters_is_one_word() {
        let tmp = tempfile::tempdir().unwrap();
        for name in HARD_NAMES {
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let tool = dir.join("tool.cmd");
            std::fs::write(&tool, "@if exist \"%~1\\tool.cmd\" if \"%~2\"==\"end\" exit 7\r\n@exit 3\r\n").unwrap();
            let line = format!("{} {} end", shell_word(&tool), shell_word(&dir));
            assert_eq!(std_shell(&line).status().unwrap().code(), Some(7), "{line}");
        }
    }

    #[test]
    fn a_program_that_ends_gives_its_output() {
        let _one = setup_test_lock();
        // Without a mode the stand-in is an ordinary (empty) test run that prints and exits 0.
        let mut cmd = std_command(std::env::current_exe().unwrap());
        cmd.args(["--exact", "services::supervisor::fake::service"]);
        let out = output_within(cmd, Duration::from_secs(60)).unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{out:?}");
        assert_off_the_list();
        assert!(matches!(output_within(std_command("/no/such/envkit-setup-program"), Duration::from_secs(5)), Err(SetupError::Spawn(_))));
    }

    /// "Database failed: ~\AppData\Local\envkit\services\mysql\11.8.10\bin\mariadb-install-db.exe:
    /// An Application Control policy has blocked this file. (os error 4551)" said nothing about
    /// what to do. The refusal now names the block and the way out; other errors are unchanged.
    #[test]
    fn an_app_control_refusal_says_what_to_do() {
        let program = std::path::Path::new(r"~\AppData\Local\envkit\services\mysql\11.8.10\bin\mariadb-install-db.exe");
        let m = spawn_failure(program, &std::io::Error::from_raw_os_error(APP_CONTROL_SPAWN_REFUSED));
        assert!(m.starts_with("Windows blocked "), "{m}");
        assert!(m.contains("(Smart App Control or an application control policy), so it can't run on this PC"), "{m}");
        assert!(m.contains("Windows Security > App & browser control"), "{m}");
        #[cfg(windows)]
        assert!(
            m.starts_with("Windows blocked mariadb-install-db.exe (")
                && m.contains(r"(~\AppData\Local\envkit\services\mysql\11.8.10\bin\mariadb-install-db.exe: ")
                // Windows' own text for 4551 differs between versions ("An Application Control policy
                // has blocked this file.", "Your organization used Device Guard to block this app.").
                && m.ends_with("(os error 4551))"),
            "{m}"
        );
        // `db.list` and `db.listUsers` start the
        // `mariadb` client, and fork refused with EAGAIN at the limit of processes.
        #[cfg(unix)]
        let full = std::io::Error::from_raw_os_error(if cfg!(target_os = "macos") { 35 } else { 11 });
        #[cfg(not(unix))]
        let full = std::io::Error::new(std::io::ErrorKind::WouldBlock, "Resource temporarily unavailable (os error 35)");
        let m = spawn_failure(std::path::Path::new("/x/bin/mariadb"), &full);
        assert!(m.contains(" could not start mariadb: too many programs are running") && m.contains("(/x/bin/mariadb: Resource temporarily unavailable (os error "), "{m}");
        let other = std::io::Error::new(std::io::ErrorKind::NotFound, "not found");
        assert_eq!(spawn_refusal(program, &other), None);
        let initdb = std::path::Path::new("x/initdb");
        assert_eq!(spawn_failure(initdb, &other), format!("{}: not found", initdb.display()));
    }

    /// Database setup ran with `.output()` and no deadline, so one that hung blocked
    /// its unit and the daemon's exit for ever. At the deadline the program and what it started
    /// are ended.
    #[test]
    fn a_program_that_hangs_is_ended_with_its_children_at_the_deadline() {
        let _one = setup_test_lock();
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("child.pid");
        let at = Instant::now();
        let res = output_within(fake(&format!("tree:{}", pid_file.display())), Duration::from_secs(4));
        assert!(matches!(res, Err(SetupError::TimedOut)), "{res:?}");
        assert!(at.elapsed() >= Duration::from_secs(4) && at.elapsed() < Duration::from_secs(30), "{:?}", at.elapsed());
        let child: u32 = std::fs::read_to_string(&pid_file).expect("the stand-in started its child").trim().parse().unwrap();
        let platform = envkit_platform::current();
        let until = Instant::now() + Duration::from_secs(10);
        while platform.is_alive(child) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!platform.is_alive(child), "what the setup started is ended with it");
        assert_off_the_list();
    }
}

#[cfg(test)]
mod appimage_env_tests {
    use super::*;

    /// The report (EnvKit 1.0.12 AppImage on Ubuntu 26.04.1).
    const REPORT: &str = "uname: /tmp/.mount_EnvKitXXXX/usr/lib/libsystemd.so.0: version `LIBSYSTEMD_254' not found (required by uname)";

    #[test]
    fn children_do_not_get_the_appimage_libraries() {
        let mount = "/tmp/.mount_EnvKitXXXX";
        let bundled = REPORT.split(' ').nth(1).unwrap().trim_end_matches(':');
        let lib_dir = Path::new(bundled).parent().unwrap().to_str().unwrap();
        assert_eq!(lib_dir, "/tmp/.mount_EnvKitXXXX/usr/lib");

        // Only the bundled dir: the child gets no LD_LIBRARY_PATH at all.
        assert_eq!(host_library_path(OsStr::new(lib_dir), Path::new(mount)), Some(None));
        // The user's own entries stay, in order.
        let v = format!("{lib_dir}:/opt/oracle/lib::{mount}/usr/lib/x86_64-linux-gnu:/usr/local/lib");
        assert_eq!(host_library_path(OsStr::new(&v), Path::new(mount)), Some(Some(OsString::from("/opt/oracle/lib:/usr/local/lib"))));
        // Nothing from the mount: leave it alone. A sibling mount name is not inside it.
        assert_eq!(host_library_path(OsStr::new("/opt/oracle/lib:/tmp/.mount_EnvKitXXXXY/usr/lib"), Path::new(mount)), None);
    }
}

#[cfg(test)]
mod port_tests {
    #[test]
    fn a_program_on_the_ipv6_loopback_alone_holds_the_port() {
        let Ok(l) = std::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, 0)) else { return };
        let port = l.local_addr().unwrap().port();
        assert!(super::port_in_use(port));
        drop(l);
        assert!(!super::port_in_use(port));
    }

    #[test]
    fn a_port_held_on_the_wildcard_address_is_in_use() {
        let held = std::net::TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        assert!(super::port_in_use(held.local_addr().unwrap().port()));
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(!super::port_in_use(free));
    }
}

/// A spawn made with a bare `Command::new` from the window/daemon flashes a console window on
/// Windows, at every start and in a loop on Databases. These scan the
/// sources of envkit-core, envkitd and the window crate so a new spawn can't skip the helpers.
#[cfg(test)]
mod spawn_scan_tests {
    use std::path::{Path, PathBuf};

    fn sources() -> Vec<(PathBuf, String)> {
        let core = Path::new(env!("CARGO_MANIFEST_DIR"));
        let roots = [core.join("src"), core.join("../envkitd/src"), core.join("../../desktop/src")];
        let mut out = vec![];
        // Test binaries can be cross-built elsewhere: the source tree isn't there.
        // The scan is OS-independent and runs in the macOS and Linux gates.
        if cfg!(windows) && !core.join("src").is_dir() {
            crate::test_tools::note("the source folder is not on this machine");
            return out;
        }
        let mut stack: Vec<PathBuf> = roots.to_vec();
        for r in &roots {
            assert!(r.is_dir(), "missing source folder {}", r.display());
        }
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    out.push((p, non_test_part(&text)));
                }
            }
        }
        assert!(out.len() > 100, "found only {} source files", out.len());
        out
    }

    /// The file without its `#[cfg(test)] mod … { … }` blocks (test code may spawn as it
    /// likes). Code after a test module is still scanned (php_ini.rs has some). Braces inside
    /// string and char literals don't count.
    fn non_test_part(text: &str) -> String {
        let lit = regex::Regex::new(r#""(\\.|[^"\\])*"|'(\\.|[^'\\])'"#).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let is_mod = |l: &str| {
            let l = l.trim_start();
            l.starts_with("mod ") || l.starts_with("pub mod ") || l.starts_with("pub(crate) mod ")
        };
        let mut keep = vec![];
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i].trim_start();
            if l.starts_with("#[cfg(test)]") || l.starts_with("#[cfg(all(test") {
                if let Some(j) = (i + 1..lines.len().min(i + 3)).find(|&k| is_mod(lines[k])) {
                    let (mut depth, mut opened, mut k) = (0i32, false, j);
                    while k < lines.len() {
                        let bare = lit.replace_all(lines[k], "\"\"");
                        depth += bare.matches('{').count() as i32 - bare.matches('}').count() as i32;
                        opened |= bare.contains('{');
                        if opened && depth <= 0 {
                            break;
                        }
                        k += 1;
                    }
                    i = k + 1;
                    continue;
                }
            }
            keep.push(lines[i]);
            i += 1;
        }
        keep.join("\n")
    }

    /// This file, and the tests' own helper, which envkitd's tests compile without `process`.
    fn is_this_file(p: &Path) -> bool {
        p.ends_with("envkit-core/src/base/process.rs") || p.ends_with("envkit-core/src/test_tools.rs")
    }

    /// Every start of the app that waits for this one to exit, and the switch back to classic.
    #[test]
    fn what_outlives_the_window_leaves_its_process_group() {
        let start = regex::Regex::new(r#"\b(\w+_command)\([^;]*?(?:\.env\((?:crate::)?(?:RELAUNCH_WAIT|LOCK_RETRY),|\.arg\(&script\))[^;]*?\.spawn\(\)"#).unwrap();
        let sources = sources();
        if sources.is_empty() {
            return; // sources() said why: a Windows test binary away from its source tree
        }
        let mut helpers = vec![];
        for (path, text) in sources {
            if path.components().any(|c| c.as_os_str() == "desktop") {
                helpers.extend(start.captures_iter(&text).map(|c| (path.file_name().unwrap().to_owned(), c[1].to_string())));
            }
        }
        assert!(helpers.len() >= 4, "found only {helpers:?}");
        assert!(helpers.iter().all(|(_, h)| h == "outliving_command"), "launchd ends these with the window it started at login: {helpers:?}");
    }

    #[cfg(unix)]
    #[test]
    fn an_outliving_command_leads_its_own_process_group() {
        let mut child = super::outliving_command("sleep").arg("5").spawn().unwrap();
        let group = envkit_platform::current().process_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(group, Some(child.id()));
    }

    #[test]
    fn every_spawn_goes_through_the_no_console_helpers() {
        let re = regex::Regex::new(r"\b\w*Command::new\(").unwrap();
        let mut bad = vec![];
        for (path, text) in sources() {
            if is_this_file(&path) {
                continue;
            }
            for (n, line) in text.lines().enumerate() {
                if re.is_match(line) && !line.trim_start().starts_with("//") {
                    bad.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(bad.is_empty(), "use envkit_core::process::std_command / command (no console window on Windows), not Command::new:\n{}", bad.join("\n"));
    }

    /// `creation_flags` replaces the flags the helpers set, so it is only for a detached
    /// spawn (no console at all: the daemon, a restart, a terminal launcher).
    #[test]
    fn creation_flags_only_for_detached_spawns() {
        let mut bad = vec![];
        for (path, text) in sources() {
            if is_this_file(&path) {
                continue;
            }
            for (n, line) in text.lines().enumerate() {
                if line.contains("creation_flags(") && !(line.contains("DETACHED_PROCESS") || line.contains("0x0000_0008")) {
                    bad.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(bad.is_empty(), "creation_flags outside process.rs drops CREATE_NO_WINDOW:\n{}", bad.join("\n"));
    }

    #[test]
    fn the_scan_sees_test_blocks_and_comments() {
        let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() { let _ = \"}\"; Command::new(\"x\"); }\n}\nfn c() { Command::new(\"y\"); }\n";
        let kept = non_test_part(text);
        assert!(!kept.contains("Command::new(\"x\")"), "{kept}");
        assert!(kept.contains("Command::new(\"y\")"), "code after a test module is still scanned: {kept}");
        assert!(non_test_part("fn a() { Command::new(\"x\"); }").contains("Command::new"));
    }
}

/// A PECL DLL with a missing import showed php.exe's modal "Entry Point Not Found" box
/// (0.34 on Windows). Every EnvKit program that starts children turns Windows' error dialogs off
/// first thing (`envkit_platform::error_mode::quiet`), and every child must inherit that mode:
/// nothing may pass CREATE_DEFAULT_ERROR_MODE, and no spawn helper may drop it.
#[cfg(test)]
mod open_file_limit_tests {
    use super::wanted_open_file_limit;

    #[test]
    fn a_mac_app_s_256_is_raised_to_open_max() {
        // The macOS default for an app (launchd): soft 256, hard unlimited.
        assert_eq!(wanted_open_file_limit(256, u64::MAX, true), Some(10240));
        assert_eq!(wanted_open_file_limit(256, 4096, true), Some(4096));
        assert_eq!(wanted_open_file_limit(1024, 524288, false), Some(524288));
    }

    #[test]
    fn a_limit_already_high_enough_is_left_alone() {
        assert_eq!(wanted_open_file_limit(10240, u64::MAX, true), None);
        assert_eq!(wanted_open_file_limit(4096, 4096, false), None);
    }

    #[cfg(unix)]
    #[test]
    fn raising_it_leaves_the_soft_limit_at_least_where_it_was() {
        use nix::sys::resource::{getrlimit, Resource};
        let (before, _) = getrlimit(Resource::RLIMIT_NOFILE).unwrap();
        super::raise_open_file_limit();
        let (after, _) = getrlimit(Resource::RLIMIT_NOFILE).unwrap();
        assert!(after >= before);
    }
}

#[cfg(test)]
mod error_mode_tests {
    use std::path::{Path, PathBuf};

    fn read_tree(root: &Path, out: &mut Vec<(PathBuf, String)>) {
        let Ok(rd) = std::fs::read_dir(root) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                read_tree(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push((p.clone(), std::fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }

    /// The crates' sources, or None on a box that runs test binaries built elsewhere.
    fn crate_dir() -> Option<PathBuf> {
        let core = Path::new(env!("CARGO_MANIFEST_DIR"));
        if !core.join("src").is_dir() {
            crate::test_tools::note("the source folder is not on this machine");
            return None;
        }
        Some(core.join(".."))
    }

    #[test]
    fn nothing_creates_a_child_with_the_default_error_mode() {
        let Some(crates) = crate_dir() else { return };
        let mut files = vec![];
        for sub in ["envkit-core/src", "envkitd/src", "envkit-platform/src", "envkit-helper/src", "../desktop/src"] {
            read_tree(&crates.join(sub), &mut files);
        }
        assert!(files.len() > 50, "scanned only {} files", files.len());
        let re = regex::Regex::new(r"(?i)CREATE_DEFAULT_ERROR_MODE|0x0?4_?000_?000\b|0x0400_0000").unwrap();
        let mut bad = vec![];
        for (path, text) in &files {
            if path.ends_with("envkit-platform/src/error_mode.rs") || path.ends_with("envkit-core/src/base/process.rs") {
                continue;
            }
            for (n, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    bad.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                }
            }
        }
        assert!(bad.is_empty(), "a child created with CREATE_DEFAULT_ERROR_MODE shows modal Windows error boxes:\n{}", bad.join("\n"));
    }

    /// Each program that starts children sets the quiet mode in `main` (envkit-mcp and
    /// envkit-helper didn't).
    #[test]
    fn every_program_that_starts_children_turns_the_dialogs_off() {
        let Some(crates) = crate_dir() else { return };
        for (file, call) in [
            ("envkitd/src/bin/envkitd.rs", "quiet_error_dialogs()"),
            ("envkitd/src/bin/envkit.rs", "quiet_error_dialogs()"),
            ("envkitd/src/bin/envkit-mcp.rs", "quiet_error_dialogs()"),
            ("envkit-helper/src/main.rs", "error_mode::quiet()"),
            ("envkit-platform/src/restricted.rs", "error_mode::quiet()"),
        ] {
            let text = std::fs::read_to_string(crates.join(file)).unwrap_or_default();
            assert!(text.contains(call), "{file} must call {call} before it starts anything");
        }
    }

    /// The child half of the inheritance tests: prints its own error mode when asked to.
    #[test]
    fn error_mode_child() {
        if std::env::var_os("ENVKIT_TEST_PRINT_ERROR_MODE").is_some() {
            println!("ENVKIT_ERROR_MODE={}", envkit_platform::error_mode::current());
        }
    }

    #[cfg(windows)]
    const CHILD_ARGS: [&str; 4] = ["--exact", "base::process::error_mode_tests::error_mode_child", "--nocapture", "--test-threads=1"];

    #[cfg(windows)]
    fn child_mode(out: &std::process::Output) -> u32 {
        let text = String::from_utf8_lossy(&out.stdout);
        text.lines()
            .find_map(|l| l.split_once("ENVKIT_ERROR_MODE=").and_then(|(_, v)| v.split_whitespace().next()?.parse().ok()))
            .unwrap_or_else(|| panic!("no mode printed: {text} {}", String::from_utf8_lossy(&out.stderr)))
    }

    /// This test binary started again through each spawn helper EnvKit uses for php.exe,
    /// php-cgi.exe and the services (std_command, command, own_group, the cmd.exe shell) has
    /// the quiet mode. A child started with CREATE_DEFAULT_ERROR_MODE doesn't, so the check sees
    /// a missing mode.
    #[cfg(windows)]
    #[test]
    fn children_inherit_the_quiet_error_mode() {
        use envkit_platform::error_mode::{current, quiet, CREATE_DEFAULT_ERROR_MODE, QUIET};
        use std::os::windows::process::CommandExt;
        quiet();
        assert_eq!(current() & QUIET, QUIET);
        let exe = std::env::current_exe().unwrap();
        let env = ("ENVKIT_TEST_PRINT_ERROR_MODE", "1");

        let out = super::std_command(&exe).args(CHILD_ARGS).env(env.0, env.1).output().unwrap();
        assert_eq!(child_mode(&out) & QUIET, QUIET, "std_command");

        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let out = rt.block_on(super::command(&exe).args(CHILD_ARGS).env(env.0, env.1).output()).unwrap();
        assert_eq!(child_mode(&out) & QUIET, QUIET, "command");

        let mut grouped = super::command(&exe);
        grouped.args(CHILD_ARGS).env(env.0, env.1);
        super::own_group(&mut grouped);
        let out = rt.block_on(grouped.output()).unwrap();
        assert_eq!(child_mode(&out) & QUIET, QUIET, "own_group");

        let line = format!("\"{}\" {}", exe.display(), CHILD_ARGS.join(" "));
        let mut shell = super::shell(&line);
        shell.env(env.0, env.1);
        let out = rt.block_on(shell.output()).unwrap();
        assert_eq!(child_mode(&out) & QUIET, QUIET, "cmd.exe shell");

        let out = std::process::Command::new(&exe)
            .args(CHILD_ARGS)
            .env(env.0, env.1)
            .creation_flags(super::CREATE_NO_WINDOW | CREATE_DEFAULT_ERROR_MODE)
            .output()
            .unwrap();
        assert_ne!(child_mode(&out) & QUIET, QUIET, "the control child should have the default mode");
    }
}
