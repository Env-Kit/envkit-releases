//! The PATH a user's own commands run with (dev servers, package scripts, site processes, cron
//! jobs) and the folders tools are looked up in.
//!
//! A macOS app started from the Finder or the Dock gets launchd's PATH (`/usr/bin:/bin:/usr/sbin:
//! /sbin`), and envkitd inherits it: `yarn start` then failed with "yarn: command not found"
//! although the user's Terminal finds it (#208), and a bun script couldn't find `cargo`. So the
//! login shell's PATH is read once (`$SHELL -l -i -c 'printenv PATH'`, a few seconds at most,
//! once per daemon start) and merged with the inherited one, plus the
//! usual per-user tool folders that exist (Homebrew, ~/.yarn/bin, ~/.bun/bin, ~/.cargo/bin, …).
//! Nothing is changed in the process environment itself.
//!
//! On Windows it is the inherited PATH, then the folders the registry's Path (user and system)
//! has by now that it lacks: envkitd keeps the environment it started with, so Node.js installed
//! while it runs was not found until it restarted (envkit-releases#279).
//!
//! Seams: `ENVKIT_LOGIN_SHELL` (the shell to ask; tests point it at a script), `ENVKIT_LOGIN_PATH=off`
//! (don't ask any shell; ENVKIT_LOGIN_SHELL still wins; on Windows, don't read the registry).
//! `ENVKIT_PATH_TARGET` ([`redirect`]) stands in for the registry's two Paths.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MARK_START: &str = "__ENVKIT_PATH_START__";
const MARK_END: &str = "__ENVKIT_PATH_END__";
const TIMEOUT: Duration = Duration::from_secs(4);

/// The login shell's PATH folders, read once per daemon. None until the first read finished.
static CACHE: Mutex<Option<Vec<PathBuf>>> = Mutex::new(None);
static FIRST: Mutex<()> = Mutex::new(());

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

fn disabled() -> bool {
    let shell_seam = var("ENVKIT_LOGIN_SHELL").is_some();
    cfg!(windows) || (!shell_seam && (cfg!(test) || var("ENVKIT_LOGIN_PATH").is_some_and(|v| v == "off")))
}

/// The shell whose login PATH counts: `ENVKIT_LOGIN_SHELL`, else `$SHELL` when it is an
/// absolute path to a file, else zsh (macOS' default) or sh.
fn shell() -> PathBuf {
    if let Some(s) = var("ENVKIT_LOGIN_SHELL") {
        return PathBuf::from(s);
    }
    var("SHELL").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()).unwrap_or_else(|| PathBuf::from(if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/sh" }))
}

/// The PATH between the markers of the shell's output (an interactive rc file may print
/// anything before or after).
pub fn parse_output(out: &str) -> Option<Vec<PathBuf>> {
    let start = out.find(MARK_START)? + MARK_START.len();
    let rest = &out[start..];
    let body = rest[..rest.find(MARK_END)?].trim();
    let dirs: Vec<PathBuf> = std::env::split_paths(body).filter(|p| p.is_absolute()).collect();
    (!dirs.is_empty()).then_some(dirs)
}

/// Asks the login shell for its PATH (`-l -i -c`: .zprofile and .zshrc both, where nvm, Homebrew
/// and yarn usually add themselves). Stdin is /dev/null, so an rc file waiting for input gets
/// EOF; a shell that hangs anyway is killed after [`TIMEOUT`]. `printenv` prints the exported
/// PATH colon-separated in every shell (fish's `$PATH` is a list).
fn ask_shell() -> Option<Vec<PathBuf>> {
    ask(&shell())
}

fn ask(sh: &Path) -> Option<Vec<PathBuf>> {
    use std::io::Read;
    use std::process::Stdio;
    let script = format!("echo {MARK_START}; /usr/bin/env printenv PATH; echo {MARK_END}");
    let mut cmd = crate::base::process::std_command(sh);
    // Its own session: no controlling terminal, so an interactive shell (`-i`) of a daemon started
    // from a terminal can't be stopped by SIGTTOU/SIGTTIN taking that terminal (seen with bash in
    // the Linux gate: it never answered); and its own process group, so a timeout ends whatever
    // the rc files started too.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no memory of this process.
        unsafe {
            cmd.pre_exec(|| nix::unistd::setsid().map(|_| ()).map_err(std::io::Error::from));
        }
    }
    let mut child = cmd
        .args(["-l", "-i", "-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("ENVKIT_READING_LOGIN_PATH", "1")
        .spawn()
        .map_err(|e| tracing::warn!("login PATH: {}: {e}", sh.display()))
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // The output arrives on a channel: a background process an rc file started may keep the
    // pipe open after the shell exits, and that must not hold this up either.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.by_ref().take(256 * 1024).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let deadline = Instant::now() + TIMEOUT;
    let give_up = |child: &mut std::process::Child| {
        #[cfg(unix)]
        if let Ok(pid) = i32::try_from(child.id()) {
            let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
        tracing::warn!("login PATH: {} did not answer within {}s; using the inherited PATH", sh.display(), TIMEOUT.as_secs());
    };
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                give_up(&mut child);
                return None;
            }
        }
    }
    let buf = match rx.recv_timeout(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(500)) {
        Ok(b) => b,
        Err(_) => {
            give_up(&mut child);
            return None;
        }
    };
    let out = String::from_utf8_lossy(&buf).into_owned();
    let dirs = parse_output(&out);
    if dirs.is_none() {
        tracing::warn!("login PATH: no PATH in {}'s output; using the inherited PATH", sh.display());
    }
    dirs
}

/// The login shell's PATH folders, read once per daemon start: the dirs are looked up on every
/// status poll, and re-running an interactive rc file there could start an agent each time.
/// Empty where there is none to read.
fn login_dirs() -> Vec<PathBuf> {
    if disabled() {
        return vec![];
    }
    if let Some(dirs) = CACHE.lock().ok().and_then(|c| c.clone()) {
        return dirs;
    }
    // One shell at a time: a caller arriving while warm() still waits for it gets its answer.
    let _first = FIRST.lock();
    if let Some(dirs) = CACHE.lock().ok().and_then(|c| c.clone()) {
        return dirs;
    }
    let dirs = ask_shell().unwrap_or_default();
    if let Ok(mut c) = CACHE.lock() {
        *c = Some(dirs.clone());
    }
    dirs
}

/// Reads the login PATH in the background now, so the first dev server doesn't wait for it.
pub fn warm() {
    if !disabled() {
        std::thread::spawn(|| {
            let _ = login_dirs();
        });
    }
}

/// The usual per-user tool folders, those that exist.
#[cfg(not(windows))]
fn known_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"].iter().map(PathBuf::from).collect();
    if let Some(h) = home {
        for rel in [".yarn/bin", ".config/yarn/global/node_modules/.bin", ".bun/bin", ".cargo/bin", ".deno/bin", ".volta/bin", "Library/pnpm", ".local/share/pnpm", ".local/bin"] {
            v.push(h.join(rel));
        }
    }
    v.into_iter().filter(|d| d.is_dir()).collect()
}

const SYSTEM_DIRS: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

/// The merge: the inherited folders that aren't the system ones (an app's own, kept first),
/// then the login shell's in its order (as in the user's Terminal), then the rest of the
/// inherited ones, then the known tool folders; each folder once.
pub fn merge(inherited: &[PathBuf], login: &[PathBuf], known: &[PathBuf]) -> Vec<PathBuf> {
    let system = |p: &PathBuf| SYSTEM_DIRS.iter().any(|s| Path::new(s) == p);
    let mut out: Vec<PathBuf> = vec![];
    let lead = inherited.iter().take_while(|p| !system(p));
    for p in lead.chain(login).chain(inherited).chain(known) {
        if !p.as_os_str().is_empty() && !out.contains(p) {
            out.push(p.clone());
        }
    }
    out
}

/// A Path as the registry stores it: unquoted, `%VAR%` expanded, absolute folders only.
#[cfg(windows)]
fn stored_dirs(raw: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    raw.split(';')
        .map(|e| envkit_helper::machine_path::expand_vars(e.trim().trim_matches('"').trim(), lookup))
        .filter(|e| !e.contains('%'))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .collect()
}

/// `inherited` as it is, then the folders of `stored` it lacks (no case, `/` or trailing `\`).
#[cfg(windows)]
fn with_stored(inherited: Vec<PathBuf>, stored: Vec<PathBuf>) -> Vec<PathBuf> {
    let key = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let mut seen: std::collections::HashSet<String> = inherited.iter().map(|p| key(p)).collect();
    let mut out = inherited;
    out.extend(stored.into_iter().filter(|p| seen.insert(key(p))));
    out
}

/// The folder `ENVKIT_PATH_TARGET` names, when set (tests).
/// In the dev sandbox (seams::dev_sandbox) it is `<data>/dev-sandbox-path` when not set: a dev
/// instance never writes the real PATH.
pub fn redirect() -> Option<PathBuf> {
    let set = std::env::var_os("ENVKIT_PATH_TARGET").filter(|v| !v.is_empty()).map(PathBuf::from);
    redirect_for(set, crate::base::seams::dev_sandbox(), || crate::base::paths::DataDir::from_env().root().to_path_buf())
}

pub(crate) fn redirect_for(set: Option<PathBuf>, sandbox: bool, data_root: impl FnOnce() -> PathBuf) -> Option<PathBuf> {
    set.or_else(|| sandbox.then(|| data_root().join("dev-sandbox-path")))
}

/// One scope's stand-in Path in that folder.
pub(crate) fn scope_file(dir: &Path, scope: &str) -> PathBuf {
    dir.join(format!("{}.path", if scope == "machine" { "machine" } else { "user" }))
}

/// The folders of the system Path, then the user's, as they are now (Windows' own order).
#[cfg(windows)]
fn registry_dirs() -> Vec<PathBuf> {
    use envkit_helper::machine_path::{read_path, RegTarget, MACHINE_ENV_KEY};
    let redirect = redirect();
    if redirect.is_none() && (cfg!(test) || var("ENVKIT_LOGIN_PATH").is_some_and(|v| v == "off")) {
        return vec![];
    }
    let value = |machine: bool, name: &str| {
        if let Some(dir) = &redirect {
            return name.eq_ignore_ascii_case("Path").then(|| std::fs::read_to_string(scope_file(dir, if machine { "machine" } else { "user" })).ok()).flatten();
        }
        let subkey = if machine { MACHINE_ENV_KEY } else { "Environment" };
        read_path(&RegTarget { machine, subkey: subkey.into(), value: name.into() }).ok().flatten().map(|(v, _)| v)
    };
    // An installer may have added the variable too (nvm-windows: `%NVM_SYMLINK%`).
    let lookup = |name: &str| var(name).or_else(|| value(false, name)).or_else(|| value(true, name));
    [true, false].into_iter().filter_map(|machine| value(machine, "Path")).flat_map(|raw| stored_dirs(&raw, &lookup)).collect()
}

/// The folders of [`path`].
pub fn dirs() -> Vec<PathBuf> {
    let inherited: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    #[cfg(windows)]
    {
        with_stored(inherited, registry_dirs())
    }
    #[cfg(not(windows))]
    {
        let home = crate::base::paths::home_dir();
        merge(&inherited, &login_dirs(), &known_dirs(Some(&home)))
    }
}

/// The PATH for a user's command line, before any folder a caller puts in front.
pub fn path() -> OsString {
    std::env::join_paths(dirs()).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

/// `name` (with `.exe` on Windows) in the first folder of [`dirs`] that has it as a file.
pub fn which(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) && !name.ends_with(".exe") { format!("{name}.exe") } else { name.to_string() };
    dirs().into_iter().map(|d| d.join(&exe)).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    // A unix shell's colon-separated PATH: parse_output only runs on macOS/Linux (dirs() asks
    // no shell on Windows), where split_paths splits on ':' and /opt/... is absolute.
    #[cfg(unix)]
    #[test]
    fn output_between_the_markers() {
        let out = format!("Welcome to oh-my-zsh\n{MARK_START}\n/opt/homebrew/bin:/Users/u/.yarn/bin:/usr/bin:relative\n{MARK_END}\nbye\n");
        assert_eq!(parse_output(&out).unwrap(), [PathBuf::from("/opt/homebrew/bin"), "/Users/u/.yarn/bin".into(), "/usr/bin".into()]);
        assert_eq!(parse_output("no markers"), None);
        assert_eq!(parse_output(&format!("{MARK_START}\n\n{MARK_END}")), None);
    }

    #[test]
    fn the_merge_keeps_app_folders_first_and_terminal_order_next() {
        let p = |v: &[&str]| v.iter().map(PathBuf::from).collect::<Vec<_>>();
        let inherited = p(&["/app/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"]);
        let login = p(&["/opt/homebrew/bin", "/Users/u/.yarn/bin", "/usr/bin", "/bin"]);
        let known = p(&["/Users/u/.cargo/bin", "/opt/homebrew/bin"]);
        assert_eq!(merge(&inherited, &login, &known), p(&["/app/bin", "/opt/homebrew/bin", "/Users/u/.yarn/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin", "/Users/u/.cargo/bin"]));
        assert_eq!(merge(&inherited, &[], &[]), inherited, "no login PATH: the inherited one as it was");
    }

    #[cfg(windows)]
    #[test]
    fn stored_folders_the_process_lacks_go_last_once() {
        let lookup = |n: &str| (n == "NVM_SYMLINK").then(|| r"C:\nvm4w\nodejs".to_string());
        let stored = stored_dirs(r#"c:/windows/System32/;"C:\Program Files\nodejs\";%NVM_SYMLINK%;%GONE%\bin;relative;;C:\nvm4w\nodejs"#, &lookup);
        let got = with_stored(vec![r"C:\app".into(), r"C:\Windows\system32".into()], stored);
        assert_eq!(got, [r"C:\app", r"C:\Windows\system32", r"C:\Program Files\nodejs\", r"C:\nvm4w\nodejs"].map(PathBuf::from));
    }

    /// The #208 case end to end: launchd's PATH, a throwaway HOME whose .zshrc-like rc adds a
    /// folder with a `yarn` in it, and the fake login shell reading that rc.
    #[cfg(unix)]
    #[test]
    fn a_tool_only_the_login_shell_knows_is_found() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let tools = d.path().join("yarn-home/bin");
        std::fs::create_dir_all(&tools).unwrap();
        let yarn = tools.join("yarn");
        std::fs::write(&yarn, "#!/bin/sh\necho yarn 1.22.22\n").unwrap();
        std::fs::set_permissions(&yarn, std::fs::Permissions::from_mode(0o755)).unwrap();
        let rc = d.path().join("rc");
        std::fs::write(&rc, format!("echo noise from rc\nexport PATH=\"{}:$PATH\"\n", tools.display())).unwrap();
        // A "login shell": sources the rc the way zsh -l -i would, then runs the -c script.
        let sh = d.path().join("fake-login-shell");
        std::fs::write(&sh, format!("#!/bin/sh\n. '{}'\nshift 3\nexec /bin/sh -c \"$1\"\n", rc.display())).unwrap();
        std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let launchd = [PathBuf::from("/usr/bin"), "/bin".into(), "/usr/sbin".into(), "/sbin".into()];
        let login = ask(&sh).expect("the fake shell answers");
        assert!(login.contains(&tools), "{login:?}");
        let merged = merge(&launchd, &login, &[]);
        assert_eq!(merged.iter().map(|d| d.join("yarn")).find(|p| p.is_file()), Some(yarn));
        // And a shell that never answers is given up on, not waited for.
        let stuck = d.path().join("stuck-shell");
        std::fs::write(&stuck, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o755)).unwrap();
        let t = Instant::now();
        assert_eq!(ask(&stuck), None);
        assert!(t.elapsed() < TIMEOUT + Duration::from_secs(2));
    }
}
