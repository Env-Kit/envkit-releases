//! The Microsoft Visual C++ runtime on Windows: EnvKit's own install of the current
//! redistributable when a program fails for lack of it (see `ensure_runtime` below), and the
//! All-in-One Runtimes offer (Electron's engine/vcredist.ts installAioRuntimes): when the C++
//! runtime self-heal fails, the user can run the AIO installer. It is downloaded from the
//! mirror to a fresh temp file and launched elevated (UAC) without waiting: it is interactive
//! and the user drives it. Windows only; elsewhere the answer is `false`, as Electron's.
//!
//! The file is run elevated, so it is only launched once its sha256 matched the pinned one.
//!
//! Test seams (no real installer in a test): ENVKIT_AIO_RUNTIMES_URL replaces the download
//! (file:// works; ENVKIT_AIO_RUNTIMES_SHA256 is then the checksum it must have) and
//! ENVKIT_AIO_LAUNCHER is a program run with the downloaded file's path instead of the elevated
//! Start-Process.

pub const AIO_RUNTIMES_VERSION: &str = "2.5.0";
pub const AIO_RUNTIMES_MIRROR: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services/aio-runtimes-2.5.0.exe";
/// sha256 of the mirrored `aio-runtimes-2.5.0.exe`. Changes with the file: bump both together.
pub const AIO_RUNTIMES_SHA256: &str = "1ef7a716f3edd343f583abb0a0f75357ebd789e35b11eb267098f8aacd56780d";

/// installAioRuntimes: Ok(true) once the installer was launched.
pub fn install_aio_runtimes() -> Result<bool, String> {
    if !cfg!(windows) {
        return Ok(false);
    }
    let tmp = std::env::temp_dir();
    // A unique name per attempt: the launched installer runs from its file without being waited
    // on, so a fixed path could still be held open (EBUSY). Older copies go best-effort.
    if let Ok(list) = std::fs::read_dir(&tmp) {
        for e in list.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("envkit-aio-runtimes") && name.ends_with(".exe") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let dest = tmp.join(format!("envkit-aio-runtimes-{ms}.exe"));
    download(&dest)?;
    launch(&dest)?;
    Ok(true)
}

/// The installer at `dest`, complete and with the pinned checksum, or nothing there at all.
fn download(dest: &std::path::Path) -> Result<(), String> {
    let art = crate::services::installer::pinned_or_seam("All-in-One Runtimes", AIO_RUNTIMES_VERSION, AIO_RUNTIMES_SHA256, &[AIO_RUNTIMES_MIRROR.into()], "ENVKIT_AIO_RUNTIMES_URL", "ENVKIT_AIO_RUNTIMES_SHA256")?;
    crate::services::installer::download_verified(&art, &crate::services::installer::HttpFetch, dest)
}

#[cfg(windows)]
fn launch(file: &std::path::Path) -> Result<(), String> {
    let mut cmd = match std::env::var_os("ENVKIT_AIO_LAUNCHER").filter(|v| !v.is_empty()) {
        Some(launcher) => {
            let mut c = crate::base::process::std_command(launcher);
            c.arg(file);
            c
        }
        None => {
            let script = format!("Start-Process -FilePath '{}' -Verb RunAs", file.display().to_string().replace('\'', "''"));
            let mut c = crate::base::process::std_command("powershell");
            c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]);
            c
        }
    };
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not launch the runtimes installer: {e}"))?;
    // Start-Process returns once the UAC prompt was answered; Electron gives it 60 s.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(_)) => {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                return Err(format!("Could not launch the runtimes installer: {}", err.trim()));
            }
            Ok(None) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(200)),
            Ok(None) => {
                let _ = child.kill();
                return Err("Could not launch the runtimes installer: timed out".into());
            }
            Err(e) => return Err(format!("Could not launch the runtimes installer: {e}")),
        }
    }
}

#[cfg(not(windows))]
fn launch(_file: &std::path::Path) -> Result<(), String> {
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The Microsoft Visual C++ Redistributable, installed by EnvKit itself.
//
// A Windows PHP (and MariaDB, Apache) can't start without the Visual C++ 2015-2026 runtime, or
// with one older than it was linked against (PHP 8.6 needs 14.50+). New users hit this on their
// first PHP install and left: the message only linked the download. Now, when a program fails
// because of the runtime:
//
// 1. EnvKit checks what this PC has: the file versions of System32's vcruntime140.dll and
//    msvcp140.dll, and the redistributable's registry key. When that is already new enough
//    nothing is downloaded or installed (the failure is something else, and the message says so).
// 2. Otherwise it downloads the current x64 redistributable (EnvKit's GitHub mirror first with
//    its pinned checksum, then Microsoft's link, php_runs::VC_REDIST_URL, which is always the
//    newest and so has no fixed checksum). Whatever the source, the file only runs once Windows
//    says it is validly signed by Microsoft Corporation.
// 3. It runs it silent and elevated (`/install /quiet /norestart`, `Start-Process -Verb RunAs`
//    as the app's other admin steps: no Microsoft installer window, only Windows' permission
//    prompt when EnvKit isn't elevated already) and waits for it.
// 4. The caller tries the start again. A declined prompt or a failed install keeps the manual
//    link in the message.
//
// Every step goes to the log (URL, size and checksum, exit code) and to `progress` as a
// [`Phase`], which the window shows as EnvKit's own progress bar (`app.runtimeProgress`).
//
// Test seams: ENVKIT_VCREDIST_URL + ENVKIT_VCREDIST_SHA256 replace the download (file:// works;
// no fallback then), and ENVKIT_VCREDIST_RUNNER (debug / test-seams builds only) is a program
// run with the file's path instead of the signature check and the elevated start; its exit code
// is taken as the redistributable's. With the runner set, what the PC has is not checked.
// ---------------------------------------------------------------------------------------------

/// The redistributable on EnvKit's mirror, the version it installs.
pub const VC_REDIST_VERSION: &str = "14.52.37029";
/// `vc_redist.x64.exe` 14.52.37029.0 from https://aka.ms/vc14/vc_redist.x64.exe,
/// re-hosted on the `services` release under a versioned name (the unversioned
/// `vc_redist.x64.exe` there is the classic app's older 14.4x, too old for PHP 8.6).
pub const VC_REDIST_MIRROR: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services/vc_redist-14.52.37029.x64.exe";
/// sha256 of the mirrored file (18863624 bytes). Changes with the file: bump all three together.
pub const VC_REDIST_SHA256: &str = "9c02c9ed120f671b900e6b9471d890e3b2414117a7e53f4ae2e855466fa2b7c9";

/// The runtime a program needs when nothing more precise is known: PHP 8.x and MariaDB 11 for
/// Windows are built with Visual Studio 2022 (toolset 14.4x).
pub const DEFAULT_MIN_RUNTIME: (u32, u32) = (14, 40);

/// How long the installer may take, the administrator prompt included.
const VC_REDIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// Within this long after an install attempt, another failure gets that attempt's outcome
/// instead of a second download and prompt (an uninstall's takeover checks several PHP versions
/// in a row).
const ATTEMPT_REUSE: std::time::Duration = std::time::Duration::from_secs(120);

/// What the installer prints for a declined administrator prompt / a file not signed by Microsoft.
const UAC_DECLINED_MARK: &str = "ENVKIT_UAC_DECLINED";
const UNSIGNED_MARK: &str = "ENVKIT_VCREDIST_UNSIGNED";

/// A step of the runtime install, for the window's progress bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Looking at what the PC has / saying why the runtime is needed.
    Check,
    /// Downloading (with a percent when the size is known).
    Download,
    /// The silent installer runs (the permission prompt may be up).
    Install,
    /// Finished: the runtime is there (or the program starts now).
    Done,
    /// Finished without the runtime: the message says why.
    Failed,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Check => "check",
            Phase::Download => "download",
            Phase::Install => "install",
            Phase::Done => "done",
            Phase::Failed => "failed",
        }
    }
}

/// Where the steps go: `(phase, message, percent 0-100 of the download)`.
pub type Progress<'a> = &'a dyn Fn(Phase, &str, Option<f64>);

/// What installing the redistributable came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Install {
    /// Installed. `restart`: Windows has to restart before programs get the new DLLs
    /// (3010 / 1641: some of them were in use).
    Done { restart: bool },
    /// This PC has a new enough runtime already (seen before anything was downloaded, or the
    /// installer's 1638): installing changes nothing.
    AlreadyCurrent,
    /// The administrator prompt was declined (1223), or the setup cancelled (1602).
    Declined,
    /// Anything else, with why.
    Failed(String),
}

impl Install {
    /// Whether the runtime may be there now, so the failed program is worth one more try.
    pub fn retry_worth(&self) -> bool {
        matches!(self, Install::Done { .. } | Install::AlreadyCurrent)
    }
}

/// The installer's exit code (and its PowerShell wrapper's stderr) as an [`Install`].
pub fn outcome_of(code: Option<i32>, stderr: &str) -> Install {
    if stderr.contains(UAC_DECLINED_MARK) {
        return Install::Declined;
    }
    if stderr.contains(UNSIGNED_MARK) {
        return Install::Failed("the downloaded installer isn't signed by Microsoft, so it wasn't run".into());
    }
    match code {
        Some(0) => Install::Done { restart: false },
        Some(3010 | 1641) => Install::Done { restart: true },
        Some(1638) => Install::AlreadyCurrent,
        Some(1602 | 1223) => Install::Declined,
        Some(c) => {
            let said = stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).map(|l| format!(": {l}")).unwrap_or_default();
            Install::Failed(format!("the installer exited with code {c}{said}"))
        }
        None => Install::Failed("the installer was stopped".into()),
    }
}

/// What EnvKit did about the runtime, for the end of the failure message (the message before it
/// keeps the manual download link).
pub fn note(r: &Install) -> String {
    match r {
        Install::Done { restart: true } => format!(
            "EnvKit installed the Microsoft Visual C++ Redistributable {VC_REDIST_VERSION}, but Windows has to restart before programs can use it: restart Windows, then try again."
        ),
        Install::Done { restart: false } => format!("EnvKit installed the Microsoft Visual C++ Redistributable {VC_REDIST_VERSION}, but that didn't fix it; restarting Windows may help."),
        Install::AlreadyCurrent => {
            "This PC already has a new enough Microsoft Visual C++ runtime, so another DLL is missing or blocked; restarting Windows may help.".to_string()
        }
        Install::Declined => format!(
            "EnvKit tried to install the Microsoft Visual C++ Redistributable for you, but Windows' permission prompt was declined: try again and choose Yes, or install it yourself from {}.",
            crate::services::php_runs::VC_REDIST_URL
        ),
        Install::Failed(why) => format!(
            "EnvKit tried to install the Microsoft Visual C++ Redistributable for you, but couldn't ({why}): install it yourself from {}, then try again.",
            crate::services::php_runs::VC_REDIST_URL
        ),
    }
}

/// True when `message` says a program couldn't start because of the Visual C++ runtime: an exit
/// with STATUS_DLL_NOT_FOUND / STATUS_INVALID_IMAGE_FORMAT (0xC0000135 / 0xC000007B, also as
/// their decimal codes), or the runtime named ("VCRUNTIME140.dll … is not compatible", "Visual
/// C++"). Windows only: elsewhere there is nothing to install. A message saying EnvKit already
/// looked at the runtime ([`note`]) is not a new failure.
pub fn runtime_failure(message: &str) -> bool {
    use std::sync::LazyLock;
    static RE: LazyLock<Option<regex::Regex>> =
        LazyLock::new(|| regex::Regex::new(r"(?i)0xc0000135|0xc000007b|3221225781|3221225595|-1073741515|-1073741701|vcruntime[^\n]*not compatible|visual c\+\+").ok());
    let tried = ["Microsoft Visual C++ Redistributable for you", "EnvKit installed the Microsoft Visual C++", "already has a new enough Microsoft Visual C++"];
    cfg!(windows) && !tried.iter().any(|t| message.contains(t)) && RE.as_ref().is_some_and(|re| re.is_match(message))
}

/// The runtime version PHP names as the one it was linked with ("… linked with 14.51" → (14, 51)).
pub fn linked_runtime(text: &str) -> Option<(u32, u32)> {
    let re = regex::Regex::new(r"(?i)linked with (\d+)\.(\d+)").ok()?;
    let c = re.captures(text)?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?))
}

/// What this PC has, as far as can be seen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found {
    /// System32's vcruntime140.dll / msvcp140.dll file versions (major, minor, build).
    pub vcruntime: Option<(u32, u32, u32)>,
    pub msvcp: Option<(u32, u32, u32)>,
    /// The redistributable's registry key (Installed = 1, Major / Minor / Bld).
    pub registry: Option<(u32, u32, u32)>,
}

impl Found {
    /// The runtime programs load: the older of the two DLLs (both are needed; a missing one is
    /// no runtime). Without readable DLL versions, the registry's.
    pub fn effective(&self) -> Option<(u32, u32, u32)> {
        match (self.vcruntime, self.msvcp) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (None, None) => self.registry,
            _ => None,
        }
    }

    /// Whether it is at least `min` (major, minor).
    pub fn covers(&self, min: (u32, u32)) -> bool {
        self.effective().is_some_and(|(a, b, _)| (a, b) >= min)
    }

    fn describe(&self) -> String {
        let v = |x: Option<(u32, u32, u32)>| x.map_or_else(|| "missing".to_string(), |(a, b, c)| format!("{a}.{b}.{c}"));
        format!("vcruntime140.dll {}, msvcp140.dll {}, registry {}", v(self.vcruntime), v(self.msvcp), v(self.registry))
    }
}

#[cfg(windows)]
fn found() -> Found {
    let sys = std::env::var_os("SystemRoot").map_or_else(|| std::path::PathBuf::from(r"C:\Windows"), std::path::PathBuf::from).join("System32");
    let dll = |n: &str| envkit_platform::windows::file_version(&sys.join(n)).map(|(a, b, c, _)| (a, b, c));
    Found { vcruntime: dll("vcruntime140.dll"), msvcp: dll("msvcp140.dll"), registry: envkit_platform::windows::vc_runtime_x64() }
}

#[cfg(not(windows))]
fn found() -> Found {
    Found::default()
}

/// The last install attempt and its outcome ([`ATTEMPT_REUSE`]). Held while an install runs, so
/// a second caller waits for it and takes its outcome instead of prompting again.
static LAST_ATTEMPT: std::sync::Mutex<Option<(std::time::Instant, Install)>> = std::sync::Mutex::new(None);

/// Makes sure this PC has the x64 Visual C++ runtime `min` (major, minor) or newer: nothing
/// happens when it has (AlreadyCurrent); otherwise the redistributable is installed, unless an
/// attempt was made within [`ATTEMPT_REUSE`] (that one's outcome comes back). Blocking: call it
/// off the async threads.
pub fn ensure_runtime(min: (u32, u32), progress: Progress) -> Install {
    let runner = crate::base::seams::var_os("ENVKIT_VCREDIST_RUNNER");
    if !cfg!(windows) {
        return Install::Failed("only Windows has it".into());
    }
    let mut last = LAST_ATTEMPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if runner.is_none() {
        let have = found();
        tracing::info!("Visual C++ runtime check (needs {}.{}+): {}", min.0, min.1, have.describe());
        if have.covers(min) {
            progress(Phase::Done, &format!("This PC already has the Microsoft Visual C++ runtime {}.{} or newer.", min.0, min.1), None);
            return Install::AlreadyCurrent;
        }
    }
    if let Some((at, r)) = last.as_ref().filter(|(at, _)| at.elapsed() < ATTEMPT_REUSE) {
        tracing::info!("Visual C++ runtime: reusing the install attempt of {:?} ago: {r:?}", at.elapsed());
        return r.clone();
    }
    let r = install_runtime(runner, progress);
    tracing::info!("Visual C++ Redistributable install: {r:?}");
    match &r {
        Install::Done { restart: true } => progress(Phase::Done, "Installed the Microsoft Visual C++ runtime. Windows has to restart before programs can use it.", None),
        Install::Done { restart: false } | Install::AlreadyCurrent => progress(Phase::Done, "Installed the Microsoft Visual C++ runtime.", None),
        Install::Declined => progress(Phase::Failed, "The Microsoft Visual C++ runtime wasn't installed: Windows' permission prompt was declined.", None),
        Install::Failed(why) => progress(Phase::Failed, &format!("Couldn't install the Microsoft Visual C++ runtime: {why}"), None),
    }
    *last = Some((std::time::Instant::now(), r.clone()));
    r
}

/// [`ensure_runtime`] for the user's own click (the window's "Install Visual C++ runtime" button
/// on a failure that names the runtime): an attempt made in the last [`ATTEMPT_REUSE`] is not
/// reused, so a prompt declined a moment ago is shown again.
pub fn ensure_runtime_on_request(min: (u32, u32), progress: Progress) -> Install {
    LAST_ATTEMPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    ensure_runtime(min, progress)
}

/// The runtime a request asks for ("14.50"), never below [`DEFAULT_MIN_RUNTIME`]; the default
/// for none or anything else.
pub fn requested_min(text: Option<&str>) -> (u32, u32) {
    let asked = text.and_then(|t| {
        let (a, b) = t.trim().split_once('.')?;
        Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
    });
    asked.map_or(DEFAULT_MIN_RUNTIME, |m| m.max(DEFAULT_MIN_RUNTIME))
}

/// An [`Install`] for the window: `outcome` (installed, restart, alreadyCurrent, declined,
/// failed) and [`note`]'s sentence.
pub fn install_json(r: &Install) -> serde_json::Value {
    let outcome = match r {
        Install::Done { restart: false } => "installed",
        Install::Done { restart: true } => "restart",
        Install::AlreadyCurrent => "alreadyCurrent",
        Install::Declined => "declined",
        Install::Failed(_) => "failed",
    };
    serde_json::json!({ "outcome": outcome, "note": note(r) })
}

/// One attempt: download, install, wait.
fn install_runtime(runner: Option<std::ffi::OsString>, progress: Progress) -> Install {
    if crate::base::seams::dev_sandbox() {
        return Install::Failed(crate::base::seams::SANDBOX_REFUSAL.into());
    }
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let dest = std::env::temp_dir().join(format!("envkit-vc_redist-{ms}.x64.exe"));
    progress(Phase::Download, &format!("Downloading the Microsoft Visual C++ Redistributable {VC_REDIST_VERSION}…"), Some(0.0));
    if let Err(e) = download_redist(&dest, &crate::services::installer::HttpFetch, progress) {
        tracing::warn!("Visual C++ Redistributable download failed: {e}");
        return Install::Failed(format!("the download failed: {e}"));
    }
    progress(Phase::Install, "Installing the Microsoft Visual C++ runtime… If Windows asks for permission, choose Yes.", None);
    let r = run_redist(&dest, runner);
    let _ = std::fs::remove_file(&dest);
    r
}

/// The download sources in order, each with the checksum it must have (None: Microsoft's link,
/// checked by its signature before it runs). A test URL replaces them all.
fn sources() -> Result<Vec<(String, Option<String>)>, String> {
    let var = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    match var("ENVKIT_VCREDIST_URL") {
        Some(url) => match var("ENVKIT_VCREDIST_SHA256") {
            Some(sha) => Ok(vec![(url, Some(sha))]),
            None => Err("ENVKIT_VCREDIST_URL is set without ENVKIT_VCREDIST_SHA256: the download would not be checked".into()),
        },
        None => Ok(vec![(VC_REDIST_MIRROR.into(), Some(VC_REDIST_SHA256.into())), (crate::services::php_runs::VC_REDIST_URL.into(), None)]),
    }
}

/// The redistributable at `dest` from the first source that works, with the download's percent
/// on `progress` (at each whole percent) and every source's outcome in the log.
fn download_redist(dest: &std::path::Path, fetch: &dyn crate::services::installer::Fetch, progress: Progress) -> Result<(), String> {
    let part = dest.with_extension("part");
    let mut errors = vec![];
    for (url, sha) in sources()? {
        tracing::info!("Visual C++ Redistributable: downloading {url}");
        let shown = std::sync::atomic::AtomicI64::new(-1);
        let on = |n: u64, total: Option<u64>| {
            let Some(t) = total.filter(|t| *t > 0) else { return };
            let pct = (n.saturating_mul(100) / t).min(100) as i64;
            if shown.swap(pct, std::sync::atomic::Ordering::Relaxed) != pct {
                progress(
                    Phase::Download,
                    &format!("Downloading the Microsoft Visual C++ Redistributable… {:.1} / {:.1} MB", n as f64 / 1_048_576.0, t as f64 / 1_048_576.0),
                    Some(pct as f64),
                );
            }
        };
        let got = std::fs::File::create(&part).map_err(|e| e.to_string()).and_then(|mut f| {
            let n = fetch.fetch_progress(&url, &mut f, &on)?;
            std::io::Write::flush(&mut f).map_err(|e| e.to_string())?;
            Ok(n)
        });
        let checked = got.and_then(|n| {
            let hash = crate::services::installer::sha256_file(&part).map_err(|e| e.to_string())?;
            tracing::info!("Visual C++ Redistributable: {n} bytes, sha256 {hash} from {url}");
            match &sha {
                Some(want) if !want.eq_ignore_ascii_case(&hash) => Err(format!("checksum mismatch (expected {want})")),
                _ => Ok(()),
            }
        });
        match checked.and_then(|()| std::fs::rename(&part, dest).map_err(|e| e.to_string())) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                tracing::warn!("Visual C++ Redistributable: {url}: {e}");
                errors.push(format!("{url}: {e}"));
            }
        }
    }
    Err(errors.join("; "))
}

/// The PowerShell that checks the file's signature and runs it silent and elevated, waiting for
/// it; exits with the installer's code. A declined prompt prints [`UAC_DECLINED_MARK`] (Windows
/// keeps only the localized text of ERROR_CANCELLED, so both are checked), a file not validly
/// signed by Microsoft Corporation prints [`UNSIGNED_MARK`] and never runs.
pub fn install_script(file: &std::path::Path) -> String {
    let f = file.to_string_lossy().replace('\'', "''");
    [
        "$ErrorActionPreference='Stop';".to_string(),
        "Import-Module Microsoft.PowerShell.Security -ErrorAction SilentlyContinue;".to_string(),
        format!("$s = Get-AuthenticodeSignature -LiteralPath '{f}';"),
        format!("if ($s.Status -ne 'Valid' -or -not $s.SignerCertificate -or $s.SignerCertificate.Subject -notmatch '(^|,\\s*)O=Microsoft Corporation(,|$)') {{ [Console]::Error.WriteLine('{UNSIGNED_MARK} ' + $s.Status); exit 1 }};"),
        format!("try {{ $p = Start-Process -FilePath '{f}' -ArgumentList '/install','/quiet','/norestart' -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ErrorAction Stop; exit $p.ExitCode }} catch {{ $x = $_.Exception; $c = 0; for ($e = $x; $e; $e = $e.InnerException) {{ if ($e -is [ComponentModel.Win32Exception]) {{ $c = $e.NativeErrorCode }} }}; if ($c -eq 1223 -or $x.Message.Contains((New-Object ComponentModel.Win32Exception 1223).Message)) {{ [Console]::Error.WriteLine('{UAC_DECLINED_MARK}') }} else {{ [Console]::Error.WriteLine('The installer did not start: ' + $x.Message) }}; exit 1 }}"),
    ]
    .join(" ")
}

fn run_redist(file: &std::path::Path, runner: Option<std::ffi::OsString>) -> Install {
    let mut cmd = match runner {
        Some(r) => {
            let mut c = crate::base::process::std_command(r);
            c.arg(file);
            c
        }
        None => {
            let mut c = crate::base::process::std_command("powershell");
            c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &install_script(file)]);
            c
        }
    };
    cmd.current_dir(std::env::temp_dir());
    tracing::info!("Visual C++ Redistributable: running {} /install /quiet /norestart (elevated)", file.display());
    match crate::base::process::output_within(cmd, VC_REDIST_TIMEOUT) {
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            tracing::info!("Visual C++ Redistributable installer exit code {:?}{}", o.status.code(), if stderr.trim().is_empty() { String::new() } else { format!(": {}", stderr.trim()) });
            outcome_of(o.status.code(), &stderr)
        }
        Err(crate::base::process::SetupError::Spawn(e)) => Install::Failed(format!("the installer could not be started: {e}")),
        Err(crate::base::process::SetupError::TimedOut) => Install::Failed(format!("the installer didn't finish within {} minutes", VC_REDIST_TIMEOUT.as_secs() / 60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_the_runtime_or_gets_the_default() {
        assert_eq!(requested_min(Some("14.50")), (14, 50));
        assert_eq!(requested_min(Some("14.10")), DEFAULT_MIN_RUNTIME);
        assert_eq!(requested_min(Some("soon")), DEFAULT_MIN_RUNTIME);
        assert_eq!(requested_min(None), DEFAULT_MIN_RUNTIME);
        assert_eq!(install_json(&Install::Declined)["outcome"], "declined");
        assert_eq!(install_json(&Install::Done { restart: true })["outcome"], "restart");
        assert!(install_json(&Install::Failed("x".into()))["note"].as_str().unwrap().contains(crate::services::php_runs::VC_REDIST_URL));
    }

    #[test]
    fn exit_codes_read_as_microsofts_installer_means_them() {
        assert_eq!(outcome_of(Some(0), ""), Install::Done { restart: false });
        assert_eq!(outcome_of(Some(3010), ""), Install::Done { restart: true });
        assert_eq!(outcome_of(Some(1641), ""), Install::Done { restart: true });
        assert_eq!(outcome_of(Some(1638), ""), Install::AlreadyCurrent);
        assert_eq!(outcome_of(Some(1602), ""), Install::Declined);
        assert_eq!(outcome_of(Some(1), "ENVKIT_UAC_DECLINED\r\n"), Install::Declined);
        assert!(matches!(outcome_of(Some(1), "ENVKIT_VCREDIST_UNSIGNED NotSigned"), Install::Failed(m) if m.contains("isn't signed by Microsoft")));
        assert_eq!(outcome_of(Some(1603), "\nsomething broke\n"), Install::Failed("the installer exited with code 1603: something broke".into()));
        assert!(Install::Done { restart: true }.retry_worth() && Install::AlreadyCurrent.retry_worth());
        assert!(!Install::Declined.retry_worth() && !Install::Failed(String::new()).retry_worth());
    }

    #[test]
    fn a_declined_or_failed_install_keeps_the_manual_link() {
        for r in [Install::Declined, Install::Failed("offline".into())] {
            let n = note(&r);
            assert!(n.contains(crate::services::php_runs::VC_REDIST_URL) && n.starts_with("EnvKit tried to install"), "{n}");
        }
        assert!(note(&Install::Failed("offline".into())).contains("(offline)"));
        assert!(note(&Install::Done { restart: true }).contains("restart Windows, then try again"));
    }

    #[test]
    fn the_script_checks_microsofts_signature_before_running_it_elevated_and_silent() {
        let s = install_script(std::path::Path::new(r"C:\Users\O'Neil\AppData\Local\Temp\envkit-vc_redist-1.x64.exe"));
        let sig = s.find("Get-AuthenticodeSignature -LiteralPath 'C:\\Users\\O''Neil\\").expect("signature check");
        let run = s.find("Start-Process -FilePath 'C:\\Users\\O''Neil\\").expect("start");
        assert!(sig < run, "{s}");
        assert!(s.contains("O=Microsoft Corporation") && s.contains("'/install','/quiet','/norestart' -Verb RunAs -Wait -PassThru"), "{s}");
        assert!(s.contains("exit $p.ExitCode") && s.contains(UAC_DECLINED_MARK) && s.contains(UNSIGNED_MARK), "{s}");
    }

    #[test]
    fn what_the_pc_has_is_the_older_dll() {
        let f = Found { vcruntime: Some((14, 51, 36247)), msvcp: Some((14, 44, 35211)), registry: Some((14, 51, 36247)) };
        assert_eq!(f.effective(), Some((14, 44, 35211)));
        assert!(f.covers((14, 40)) && !f.covers((14, 50)));
        // A missing DLL is no runtime, whatever the registry says.
        assert!(!Found { vcruntime: None, msvcp: Some((14, 51, 0)), registry: Some((14, 51, 0)) }.covers((14, 0)));
        // DLL versions unreadable: the registry decides.
        assert!(Found { vcruntime: None, msvcp: None, registry: Some((14, 52, 1)) }.covers((14, 50)));
        assert!(!Found::default().covers((14, 0)));
    }

    #[test]
    fn php_names_the_runtime_it_was_linked_with() {
        assert_eq!(linked_runtime("'VCRUNTIME140.dll' 14.44 is not compatible with this PHP build linked with 14.51 in Unknown"), Some((14, 51)));
        assert_eq!(linked_runtime("nothing"), None);
    }

    /// The mirror first (checksum), then Microsoft's link; the percent at each whole step.
    #[test]
    fn the_download_falls_back_to_microsoft_and_reports_its_percent() {
        struct Fake;
        impl crate::services::installer::Fetch for Fake {
            fn fetch(&self, url: &str, out: &mut dyn std::io::Write) -> Result<u64, String> {
                self.fetch_progress(url, out, &|_, _| {})
            }
            fn fetch_progress(&self, url: &str, out: &mut dyn std::io::Write, on: &dyn Fn(u64, Option<u64>)) -> Result<u64, String> {
                if url == VC_REDIST_MIRROR {
                    return Err("HTTP 404".into());
                }
                for i in 1..=4u64 {
                    out.write_all(&[b'x'; 25]).map_err(|e| e.to_string())?;
                    on(i * 25, Some(100));
                }
                Ok(100)
            }
        }
        let d = tempfile::tempdir().unwrap();
        let dest = d.path().join("vc.exe");
        let seen = std::sync::Mutex::new(vec![]);
        let progress = |p: Phase, _: &str, pct: Option<f64>| seen.lock().unwrap().push((p, pct));
        // Without the test URL seam (the default sources).
        if std::env::var_os("ENVKIT_VCREDIST_URL").is_some() {
            return;
        }
        download_redist(&dest, &Fake, &progress).unwrap();
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 100);
        assert!(!dest.with_extension("part").exists());
        let pcts: Vec<_> = seen.lock().unwrap().iter().filter_map(|(_, p)| *p).collect();
        assert_eq!(pcts, vec![25.0, 50.0, 75.0, 100.0]);
    }

    #[cfg(windows)]
    #[test]
    fn runtime_failures_are_told_from_other_errors() {
        assert!(runtime_failure("mariadb exited while starting (exit code: 0xc0000135)"));
        assert!(runtime_failure("php exited while starting (exit code: 0xC000007B)"));
        assert!(runtime_failure("PHP Warning:  'VCRUNTIME140.dll' 14.44 is not compatible with this PHP build linked with 14.51"));
        assert!(!runtime_failure("nginx exited while starting (exit code: 1)"));
        assert!(!runtime_failure("Windows blocked php.exe (Smart App Control or an application control policy)"));
        assert!(!runtime_failure(&format!("mariadb exited while starting (exit code: 0xc0000135) {}", note(&Install::Declined))), "already tried");
        assert!(!runtime_failure(&format!("mariadb exited while starting (exit code: 0xc0000135) {}", note(&Install::AlreadyCurrent))), "already looked");
    }

    /// The real files of this PC (Windows): what the check reads. A Windows PC that can run
    /// these tests has the runtime.
    #[cfg(windows)]
    #[test]
    fn the_check_reads_this_pcs_runtime() {
        let f = found();
        assert!(f.vcruntime.is_some_and(|(a, _, _)| a == 14), "{f:?}");
    }
}
