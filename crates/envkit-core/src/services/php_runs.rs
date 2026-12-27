//! Whether a Windows PHP build can start on this PC before it becomes the default.
//!
//! PHP checks the Visual C++ runtime it loads against the one it was linked with and refuses to
//! start on an older one: PHP 8.6 (Visual C++ 2026, vs18) needs VCRUNTIME140 14.50 or newer, and
//! a PC on 14.4x gets "'VCRUNTIME140.dll' 14.44 is not compatible with this PHP build linked
//! with 14.51" from php.exe and php-cgi.exe alike. Making such a version the default took every
//! site on it down, so installing it, switching the default to it, or a version taking over
//! after an uninstall first runs `php.exe -n -v` from its folder (with a deadline, and with
//! Windows' system error dialogs off so a missing DLL is an exit code, not a dialog nobody sees);
//! a version that can't start stays installed and is not made the default.
//!
//! When the runtime is the reason, EnvKit installs the current x64 redistributable itself
//! (`vcredist::ensure_runtime`: download, Microsoft signature check, silent elevated install)
//! and checks again, so a first PHP on a PC without the runtime becomes the default after one
//! permission prompt. The manual link stays in the message for a declined prompt or a failed
//! install.

use std::path::Path;
use std::time::Duration;

/// Microsoft's link to the latest supported x64 Visual C++ v14 Redistributable (14.52 on
/// 2026-11-21). `aka.ms/vs/17/release/vc_redist.x64.exe` still serves 14.44, too old for PHP 8.6.
pub const VC_REDIST_URL: &str = "https://aka.ms/vc14/vc_redist.x64.exe";

/// How long `php -v` may take before the check gives up.
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);

/// STATUS_DLL_NOT_FOUND / STATUS_INVALID_IMAGE_FORMAT as process exit codes: the runtime DLL is
/// missing or the wrong kind.
const DLL_NOT_FOUND: i32 = 0xC000_0135_u32 as i32;
const BAD_IMAGE: i32 = 0xC000_007B_u32 as i32;

/// STATUS_SYSTEM_INTEGRITY_POLICY_VIOLATION as a process exit code: Windows code integrity
/// (Smart App Control, or an App Control for Business / WDAC policy) refused to run the program.
const APP_CONTROL_BLOCKED: i32 = 0xC0E9_0002_u32 as i32;

/// True for an exit code that means the program could not load a DLL it imports
/// (STATUS_DLL_NOT_FOUND / STATUS_INVALID_IMAGE_FORMAT): it never ran, so it printed nothing.
pub fn dll_load_failure(code: Option<i32>) -> bool {
    matches!(code, Some(DLL_NOT_FOUND) | Some(BAD_IMAGE))
}

/// What `php.exe -n -v` in a version's folder showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// It runs (or there is nothing to check: no php.exe there, or not Windows).
    Starts,
    /// It can't start: why, for the user.
    Fails(String),
    /// It didn't answer in time (or couldn't be launched to find out): not proven either way.
    Unverified(String),
}

/// Why the PHP in `root` can't start (Windows), or None when `php.exe -n -v` runs, when there
/// is no php.exe there, or elsewhere than Windows. A check that couldn't finish counts as a
/// problem here: a version is only made the default once it is known to start.
pub fn start_problem(root: &Path, version: &str) -> Option<String> {
    match check(root, version) {
        Check::Starts => None,
        Check::Fails(m) | Check::Unverified(m) => Some(m),
    }
}

/// [`start_problem`], telling a failure from a check that couldn't finish: a version that
/// already took over as the default is only moved off it for a real failure. A failure caused by
/// the Visual C++ runtime first gets EnvKit's own install of it (when this PC's runtime is
/// missing or too old) and one more try ([`check_with`]); its steps go to the log.
pub fn check(root: &Path, version: &str) -> Check {
    check_with(root, version, &|_, m, _| tracing::info!("PHP {version}: {m}"))
}

/// [`check`], with the runtime install's steps going to `progress`.
pub fn check_with(root: &Path, version: &str, progress: crate::os::vcredist::Progress) -> Check {
    heal(version, &|| probe(root, version), progress, &crate::os::vcredist::ensure_runtime)
}

/// [`start_problem`] with the runtime install's steps going to `progress`.
pub fn start_problem_with(root: &Path, version: &str, progress: crate::os::vcredist::Progress) -> Option<String> {
    match check_with(root, version, progress) {
        Check::Starts => None,
        Check::Fails(m) | Check::Unverified(m) => Some(m),
    }
}

/// A PHP that can't start because of the Visual C++ runtime (`probe` gives the runtime it needs):
/// `install` makes sure this PC has it (nothing is installed when it has already) and PHP is
/// checked again. When that can't help (the prompt declined, the install failed) or PHP still
/// fails, the failure says what EnvKit found or tried, after the manual download link it
/// already has.
///
/// A check that didn't finish (`php -v` silent past the deadline, or a launch error) gets one
/// more try first: a freshly unpacked php.exe's first start can be held past the deadline (an
/// antivirus scanning it and its DLLs on a slow disk), and the second start usually isn't.
/// Without it the install left PHP off the default and asked the
/// user to make it the default again.
fn heal(version: &str, probe: &dyn Fn() -> (Check, Option<(u32, u32)>), progress: crate::os::vcredist::Progress, install: &dyn Fn((u32, u32), crate::os::vcredist::Progress) -> crate::os::vcredist::Install) -> Check {
    use crate::os::vcredist::Phase;
    let (first, need) = match probe() {
        (Check::Unverified(m), _) => {
            tracing::info!("PHP {version}: the start check didn't finish ({m}); trying once more");
            probe()
        }
        done => done,
    };
    let Check::Fails(why) = first else { return first };
    let Some(min) = need else { return Check::Fails(why) };
    progress(Phase::Check, &format!("PHP {version} needs the Microsoft Visual C++ runtime {}.{} or newer. Checking this PC…", min.0, min.1), None);
    let r = install(min, progress);
    if !r.retry_worth() {
        return Check::Fails(format!("{why} {}", crate::os::vcredist::note(&r)));
    }
    tracing::info!("PHP {version}: checking again after the Visual C++ runtime step ({r:?})");
    match probe().0 {
        Check::Starts => {
            progress(Phase::Done, &format!("PHP {version} starts now."), None);
            Check::Starts
        }
        Check::Fails(again) | Check::Unverified(again) => {
            progress(Phase::Failed, &format!("PHP {version} still can't start."), None);
            Check::Fails(format!("{again} {}", crate::os::vcredist::note(&r)))
        }
    }
}

/// The runtime PHP `version` needs, from what it printed: the version it says it was linked
/// with, else 14.50 for PHP 8.6+ (Visual C++ 2026), else [`crate::os::vcredist::DEFAULT_MIN_RUNTIME`].
pub fn required_runtime(version: &str, text: &str) -> (u32, u32) {
    if let Some(linked) = crate::os::vcredist::linked_runtime(text) {
        return linked;
    }
    let mut it = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    if (it.next().unwrap_or(0), it.next().unwrap_or(0)) >= (8, 6) {
        (14, 50)
    } else {
        crate::os::vcredist::DEFAULT_MIN_RUNTIME
    }
}

/// One `php.exe -n -v` in `root`, and for a failure caused by the Visual C++ runtime the
/// runtime version it needs.
fn probe(root: &Path, version: &str) -> (Check, Option<(u32, u32)>) {
    if !cfg!(windows) {
        return (Check::Starts, None);
    }
    let exe = root.join("php.exe");
    if !exe.is_file() {
        return (Check::Starts, None);
    }
    quiet_error_dialogs();
    let mut cmd = crate::base::process::std_command(&exe);
    cmd.args(["-n", "-v"]).env("PHP_INI_SCAN_DIR", "").current_dir(root);
    match crate::base::process::output_within(cmd, CHECK_TIMEOUT) {
        Ok(o) if o.status.success() => (Check::Starts, None),
        Ok(o) => {
            let text = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            let need = runtime_need(version, &text, o.status.code()).map(|_| required_runtime(version, &text));
            (Check::Fails(problem_message(version, &text, o.status.code())), need)
        }
        Err(crate::base::process::SetupError::TimedOut) => (
            Check::Unverified(format!(
                "Couldn't check that PHP {version} starts: `php -v` didn't answer within {} s. It stays installed, but it isn't the default; try Make default again.",
                CHECK_TIMEOUT.as_secs()
            )),
            None,
        ),
        Err(crate::base::process::SetupError::Spawn(e)) => (spawn_refused(version, &e), None),
    }
}

/// ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION as an OS error: Windows code integrity refused to
/// load php.exe at all ("An Application Control policy has blocked this file. (os error 4551)").
const APP_CONTROL_SPAWN_REFUSED: i32 = 4551;

/// php.exe that couldn't be started for the check. Windows' application control (Smart App
/// Control, or an App Control for Business / WDAC policy) refusing it is a failure, not an
/// unfinished check: "try Make default again" would only be refused again.
/// Anything else may pass on a second try.
fn spawn_refused(version: &str, e: &std::io::Error) -> Check {
    if e.raw_os_error() == Some(APP_CONTROL_SPAWN_REFUSED) {
        return Check::Fails(format!(
            "PHP {version} can't start on this PC: Windows blocked php.exe (Smart App Control or an application control policy). Turn off Smart App Control in Windows Security > App & browser control, or ask your administrator to allow EnvKit's PHP, then make PHP {version} the default again. It stays installed, but it isn't the default."
        ));
    }
    Check::Unverified(format!("Couldn't check that PHP {version} starts: {e}. It stays installed, but it isn't the default; try Make default again."))
}

/// The message for a PHP that exited with `code` and printed `text`.
pub fn problem_message(version: &str, text: &str, code: Option<i32>) -> String {
    if let Some(need) = runtime_need(version, text, code) {
        return format!(
            "PHP {version} can't start on this PC: {need}. Install the latest x64 Visual C++ Redistributable from {VC_REDIST_URL}, then make PHP {version} the default again. It stays installed, but it isn't the default."
        );
    }
    let detail: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
    if detail.is_empty() && code == Some(APP_CONTROL_BLOCKED) {
        return format!(
            "PHP {version} can't start on this PC: Windows blocked php.exe (Smart App Control or an application control policy). Turn off Smart App Control in Windows Security > App & browser control, or ask your administrator to allow EnvKit's PHP, then make PHP {version} the default again. It stays installed, but it isn't the default."
        );
    }
    let detail = if detail.is_empty() {
        match code {
            Some(c) if c < 0 => format!("exit code 0x{:08X}", c as u32),
            Some(c) => format!("exit code {c}"),
            None => "no output".into(),
        }
    } else {
        detail.join(" ")
    };
    format!("PHP {version} can't start: {detail}. It stays installed, but it isn't the default.")
}

/// For `envkit php|composer|artisan`: a PHP that exited because it couldn't load the Visual C++
/// runtime (STATUS_DLL_NOT_FOUND / STATUS_INVALID_IMAGE_FORMAT, or PHP naming the runtime) gets
/// the explanation and the download link, so the command never fails without a word. None for
/// any other exit.
pub fn runtime_failure(version: &str, text: &str, code: Option<i32>) -> Option<String> {
    let need = runtime_need(version, text, code)?;
    Some(format!("PHP {version} can't start on this PC: {need}. Install the latest x64 Visual C++ Redistributable from {VC_REDIST_URL}, then try again."))
}

/// What is missing when PHP's output or exit code points at the Visual C++ runtime.
fn runtime_need(version: &str, text: &str, code: Option<i32>) -> Option<String> {
    let lower = text.to_lowercase();
    let named = lower.contains("vcruntime") || lower.contains("is not compatible with this php build");
    let dll_exit = matches!(code, Some(DLL_NOT_FOUND) | Some(BAD_IMAGE));
    if !named && !dll_exit {
        return None;
    }
    let have = found_runtime(text).map(|v| format!(" (this PC has {v})")).unwrap_or_default();
    Some(match (named, needs_vs18_runtime(version, text)) {
        (true, true) => format!("it needs the Microsoft Visual C++ runtime 14.50 or newer{have}"),
        (true, false) => format!("the Microsoft Visual C++ 2015-2026 runtime it needs is missing or too old{have}"),
        (false, true) => "a DLL it needs could not be loaded, most often the Microsoft Visual C++ runtime (14.50 or newer for this PHP)".to_string(),
        (false, false) => "a DLL it needs could not be loaded, most often the Microsoft Visual C++ 2015-2026 runtime".to_string(),
    })
}

/// PHP 8.6 and later are built with Visual C++ 2026 (vs18), which needs runtime 14.50+; PHP also
/// names the runtime it was linked with ("linked with 14.51").
fn needs_vs18_runtime(version: &str, text: &str) -> bool {
    if let Some(linked) = regex::Regex::new(r"(?i)linked with (\d+)\.(\d+)").ok().and_then(|re| re.captures(text)) {
        return (linked[1].parse::<u32>().unwrap_or(0), linked[2].parse::<u32>().unwrap_or(0)) >= (14, 50);
    }
    let mut it = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0)) >= (8, 6)
}

/// The runtime version PHP names: `'VCRUNTIME140.dll' 14.44 is not compatible…` → `14.44`.
fn found_runtime(text: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?i)'vcruntime\d+\.dll'\s+(\d+\.\d+)").ok()?;
    re.captures(text).map(|c| c[1].to_string())
}

/// Windows shows a modal "System Error: VCRUNTIME140.dll was not found" (or "Entry Point Not
/// Found" for a PECL DLL with a missing import) for a child that can't load a DLL unless the
/// process error mode says not to; children inherit it. EnvKit runs in the background, so nobody
/// would see the dialog and the child would hang on it. Set once for the whole process at the
/// start of every EnvKit program that starts children (envkitd, envkit, envkit-mcp, the
/// restricted launcher, envkit-helper), so every child gets it, as libuv did for the classic
/// app: see [`envkit_platform::error_mode`]. [`check`] calls it as well (idempotent) for tests
/// and callers that didn't start through main.
pub fn quiet_error_dialogs() {
    envkit_platform::error_mode::quiet();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_too_old_runtime_names_the_runtime_and_the_download() {
        let m = problem_message("8.6.0", "PHP Warning:  'VCRUNTIME140.dll' 14.44 is not compatible with this PHP build linked with 14.51 in Unknown on line 0", Some(1));
        assert!(m.contains("Visual C++ runtime 14.50 or newer (this PC has 14.44)"), "{m}");
        assert!(m.contains(VC_REDIST_URL) && m.contains("stays installed"), "{m}");
        let missing = problem_message("8.6.0", "", Some(DLL_NOT_FOUND));
        assert!(missing.contains("a DLL it needs could not be loaded") && missing.contains("14.50 or newer for this PHP") && missing.contains(VC_REDIST_URL), "{missing}");
    }

    #[test]
    fn an_older_php_names_the_runtime_without_the_8_6_minimum() {
        let m = problem_message("8.4.28", "", Some(DLL_NOT_FOUND));
        assert!(m.contains("most often the Microsoft Visual C++ 2015-2026 runtime") && m.contains(VC_REDIST_URL), "{m}");
        assert!(!m.contains("14.50"), "{m}");
        let linked = problem_message("8.5.13", "'VCRUNTIME140.dll' 14.29 is not compatible with this PHP build linked with 14.44", Some(1));
        assert!(linked.contains("missing or too old (this PC has 14.29)") && !linked.contains("14.50"), "{linked}");
    }

    #[test]
    fn a_cli_php_that_can_not_load_the_runtime_is_explained() {
        let m = runtime_failure("8.6.0", "", Some(-1073741515)).unwrap();
        assert!(m.contains("a DLL it needs could not be loaded") && m.contains("14.50 or newer") && m.contains(VC_REDIST_URL) && m.ends_with("then try again."), "{m}");
        assert!(!m.contains("default"), "{m}");
        let bad = runtime_failure("8.4.28", "", Some(0xC000_007B_u32 as i32)).unwrap();
        assert!(bad.contains("2015-2026 runtime") && !bad.contains("14.50"), "{bad}");
        assert_eq!(runtime_failure("8.6.0", "", Some(1)), None, "a script's own failure stays PHP's");
        assert_eq!(runtime_failure("8.6.0", "", Some(255)), None);
    }

    #[test]
    fn any_other_failure_shows_what_php_said() {
        let m = problem_message("8.6.0", "\nFatal error: something else\n", Some(255));
        assert_eq!(m, "PHP 8.6.0 can't start: Fatal error: something else. It stays installed, but it isn't the default.");
        assert!(problem_message("8.6.0", "", Some(3)).contains("exit code 3"));
    }

    /// "PHP 8.3.37 can't start: exit code -1058471934. It
    /// stays installed, but it isn't the default." -1058471934 is 0xC0E90002, Windows code
    /// integrity (Smart App Control / WDAC) refusing to run php.exe.
    #[test]
    fn a_php_blocked_by_windows_app_control_says_so() {
        let m = problem_message("8.3.37", "", Some(-1058471934));
        assert!(m.starts_with("PHP 8.3.37 can't start on this PC: Windows blocked php.exe (Smart App Control"), "{m}");
        assert!(m.contains("make PHP 8.3.37 the default again") && m.ends_with("It stays installed, but it isn't the default."), "{m}");
        assert!(!m.contains("-1058471934") && !m.contains(VC_REDIST_URL), "{m}");
    }

    #[test]
    fn an_unknown_windows_status_exit_is_shown_in_hex() {
        let m = problem_message("8.3.37", "", Some(0xC000_0409_u32 as i32));
        assert!(m.contains("exit code 0xC0000409"), "{m}");
    }

    /// A real message (1.0.1-1.0.5): a first PHP install or Make
    /// default failed on the missing runtime and the user only got a link. The runtime is now
    /// made sure of (with the version PHP needs) and PHP checked again.
    #[test]
    fn a_runtime_failure_installs_the_runtime_and_checks_again() {
        use crate::os::vcredist::{Install, Phase};
        use std::cell::{Cell, RefCell};
        let runtime_msg = problem_message("8.5.13", "", Some(DLL_NOT_FOUND));
        let probes = Cell::new(0);
        let lines = RefCell::new(Vec::<(Phase, String)>::new());
        let progress = |p: Phase, m: &str, _: Option<f64>| lines.borrow_mut().push((p, m.to_string()));
        // Fails on the runtime, then starts once it is installed.
        let probe = || {
            probes.set(probes.get() + 1);
            if probes.get() == 1 {
                (Check::Fails(runtime_msg.clone()), Some((14, 40)))
            } else {
                (Check::Starts, None)
            }
        };
        let asked = Cell::new(None);
        let install = |min: (u32, u32), _: crate::os::vcredist::Progress| {
            asked.set(Some(min));
            Install::Done { restart: false }
        };
        assert_eq!(heal("8.5.13", &probe, &progress, &install), Check::Starts);
        assert_eq!((probes.get(), asked.get()), (2, Some((14, 40))));
        let l = lines.borrow();
        assert!(l[0].0 == Phase::Check && l[0].1.contains("PHP 8.5.13 needs the Microsoft Visual C++ runtime 14.40 or newer"), "{l:?}");
        assert!(l.last().is_some_and(|(p, m)| *p == Phase::Done && m.contains("starts now")), "{l:?}");
        drop(l);

        // A declined prompt: no second check, the manual link stays and what EnvKit tried follows.
        probes.set(0);
        let declined = heal("8.5.13", &probe, &progress, &|_, _| Install::Declined);
        let Check::Fails(m) = declined else { panic!("still a failure") };
        assert_eq!(probes.get(), 1);
        assert!(m.starts_with(&runtime_msg) && m.contains("permission prompt was declined") && m.contains(VC_REDIST_URL), "{m}");

        // Installed, but PHP still can't start: the second failure, with the restart hint.
        let still = heal("8.5.13", &|| (Check::Fails(runtime_msg.clone()), Some((14, 40))), &progress, &|_, _| Install::Done { restart: true });
        assert!(matches!(&still, Check::Fails(m) if m.contains("restart Windows, then try again")), "{still:?}");
    }

    #[test]
    fn other_failures_never_install_anything() {
        let install = |_: (u32, u32), _: crate::os::vcredist::Progress| -> crate::os::vcredist::Install { panic!("no install for this failure") };
        let progress = |_: crate::os::vcredist::Phase, _: &str, _: Option<f64>| {};
        let blocked = problem_message("8.3.37", "", Some(-1058471934));
        assert_eq!(heal("8.3.37", &|| (Check::Fails(blocked.clone()), None), &progress, &install), Check::Fails(blocked));
        assert_eq!(heal("8.3.37", &|| (Check::Starts, None), &progress, &install), Check::Starts);
        let slow = Check::Unverified("slow".into());
        assert_eq!(heal("8.3.37", &|| (slow.clone(), None), &progress, &install), slow);
    }

    /// A real message: a first `php -v` that didn't answer in time is
    /// checked once more before the install gives up on making PHP the default.
    #[test]
    fn a_check_that_did_not_finish_is_tried_once_more() {
        use std::cell::Cell;
        let install = |_: (u32, u32), _: crate::os::vcredist::Progress| -> crate::os::vcredist::Install { panic!("no install for a slow check") };
        let progress = |_: crate::os::vcredist::Phase, _: &str, _: Option<f64>| {};
        let slow = Check::Unverified("Couldn't check that PHP 8.5.13 starts: `php -v` didn't answer within 20 s. It stays installed, but it isn't the default; try Make default again.".into());
        let probes = Cell::new(0);
        let then_starts = || {
            probes.set(probes.get() + 1);
            (if probes.get() == 1 { slow.clone() } else { Check::Starts }, None)
        };
        assert_eq!(heal("8.5.13", &then_starts, &progress, &install), Check::Starts);
        assert_eq!(probes.get(), 2);

        // Still silent the second time: the same unfinished check, and no third try.
        probes.set(0);
        let always_slow = || {
            probes.set(probes.get() + 1);
            (slow.clone(), None)
        };
        assert_eq!(heal("8.5.13", &always_slow, &progress, &install), slow);
        assert_eq!(probes.get(), 2);
    }

    #[test]
    fn the_runtime_php_needs() {
        assert_eq!(required_runtime("8.6.0", "'VCRUNTIME140.dll' 14.44 is not compatible with this PHP build linked with 14.51"), (14, 51));
        assert_eq!(required_runtime("8.6.0", ""), (14, 50));
        assert_eq!(required_runtime("8.4.28", ""), crate::os::vcredist::DEFAULT_MIN_RUNTIME);
    }

    #[test]
    fn nothing_to_check_without_php_exe() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(start_problem(d.path(), "8.6.0"), None);
    }

    /// A real message: "Couldn't check that PHP 8.5.13 starts: An
    /// Application Control policy has blocked this file. (os error 4551). … try Make default
    /// again." Windows refused to load php.exe: that is a failure with what to do.
    #[test]
    fn php_that_windows_app_control_refuses_to_load_fails_with_what_to_do() {
        let Check::Fails(m) = spawn_refused("8.5.13", &std::io::Error::from_raw_os_error(4551)) else { panic!("a failure") };
        assert!(m.starts_with("PHP 8.5.13 can't start on this PC: Windows blocked php.exe (Smart App Control"), "{m}");
        assert!(!m.contains("try Make default again"), "{m}");
        // Any other spawn error is still an unfinished check.
        assert!(matches!(spawn_refused("8.5.13", &std::io::Error::from_raw_os_error(5)), Check::Unverified(m) if m.contains("try Make default again")));
    }

    /// A real PHP 8.6 build next to an older VCRUNTIME140.dll is refused with the runtime message,
    /// and without any VCRUNTIME140.dll reachable (only php.exe + php8.dll copied, run where the
    /// system one is found) it runs. Opt-in: ENVKIT_TEST_PHP86_DIR (an unpacked php-8.6.0 zip) and
    /// ENVKIT_TEST_OLD_VCRUNTIME (a vcruntime140.dll older than 14.50).
    #[cfg(windows)]
    #[test]
    fn a_php_8_6_next_to_an_old_runtime_can_not_start() {
        let (Some(php), Some(old)) = (std::env::var_os("ENVKIT_TEST_PHP86_DIR"), std::env::var_os("ENVKIT_TEST_OLD_VCRUNTIME")) else {
            return crate::test_tools::note("opt-in: ENVKIT_TEST_PHP86_DIR and ENVKIT_TEST_OLD_VCRUNTIME");
        };
        let d = tempfile::tempdir().unwrap();
        for f in ["php.exe", "php8.dll"] {
            std::fs::copy(Path::new(&php).join(f), d.path().join(f)).unwrap();
        }
        assert_eq!(start_problem(d.path(), "8.6.0"), None, "runs with the system runtime");
        std::fs::copy(&old, d.path().join("vcruntime140.dll")).unwrap();
        let m = start_problem(d.path(), "8.6.0").expect("refused next to the old runtime");
        assert!(m.contains("Visual C++ runtime 14.50 or newer") && m.contains(VC_REDIST_URL), "{m}");
    }

    /// A program that can't load a DLL it imports exits with STATUS_DLL_NOT_FOUND instead of
    /// showing a dialog (the check would otherwise sit until its deadline). Opt-in:
    /// ENVKIT_TEST_PHP86_DIR — php.exe copied alone, without php8.dll next to it.
    #[cfg(windows)]
    #[test]
    fn a_missing_dll_is_an_exit_code_not_a_dialog() {
        let Some(php) = std::env::var_os("ENVKIT_TEST_PHP86_DIR") else { return crate::test_tools::note("opt-in: ENVKIT_TEST_PHP86_DIR") };
        let d = tempfile::tempdir().unwrap();
        std::fs::copy(Path::new(&php).join("php.exe"), d.path().join("php.exe")).unwrap();
        let started = std::time::Instant::now();
        let m = start_problem(d.path(), "8.6.0").expect("php.exe without php8.dll can't start");
        assert!(started.elapsed() < Duration::from_secs(10), "returned at once, no dialog: {:?}", started.elapsed());
        assert!(m.contains("a DLL it needs could not be loaded"), "{m}");
    }
}
