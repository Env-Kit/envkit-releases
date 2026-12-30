//! The window's half of the updater (Electron's src/main/updater.ts; envkitd does the check and
//! the download, envkit-core/src/app/updates.rs):
//! - checkForUpdatesOnLaunch: a check 8 s after the first connection, then every hour (never
//!   while one is in flight or waiting to install), and checkForUpdatesOnForeground: a show /
//!   focus re-checks at most every 10 minutes. A REQUIRED update found by any check is
//!   downloaded at once (the ask-first policy yields to it); the dialog (UpdateNotice) then
//!   restarts on its 60 s countdown.
//! - envkit:update:install → `update_install`: envkitd's `update.prepareInstall` hands over the
//!   verified file, its manifest and the key that signed it; tauri-plugin-updater's
//!   `restore_update` + `install` apply it (the signature is checked once more). Before that the
//!   services stop (`daemon.stop`, Electron's quit shutdown: an installer can't replace a running
//!   envkitd, and the new window must not attach to the old daemon), and the window waits until
//!   the daemon is gone (`stop_daemon_for_handover`; `daemon.stop` only signals the shutdown).
//!   An install that fails after that gets the services that ran back (`handover_failed`,
//!   the daemon's `handover.snapshot` / `handover.restore`) and reports
//!   `update.installFailed` to the daemon started again. On Windows the plugin runs
//!   the installer and exits (the installer restarts the app); elsewhere the new build is in place
//!   and the window starts it again (Electron's quitAndInstall(isSilent, isForceRunAfter)).
//! - autoInstallOnAppQuit for a required update: Tray → Quit with a required update downloaded
//!   installs it on the way out (no relaunch).
//!
//! Under the click-through runner (ENVKIT_UI_REPORT) the automatic checks are off (a plan's
//! fake feed would open the dialog over the page) unless ENVKIT_UPDATE_AUTO_CHECK_MS sets the
//! first delay, and `update_install` does everything up to the installer (prepareInstall,
//! restore_update, the plugin's own signature check) and reports `update-install <version>`
//! instead of replacing the binary under test; ENVKIT_UPDATE_REAL_INSTALL=1 lets it install for
//! real.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

use crate::{report_line, trace, under_runner, Shared, EVENT};
use envkit_core::base::sync::Lock;

/// EnvKit is a tray app that runs for weeks: re-check every hour (PERIODIC_CHECK_MS).
const PERIODIC: Duration = Duration::from_secs(60 * 60);
/// A window show/focus re-checks at most this often (FOREGROUND_CHECK_GAP_MS).
const FOREGROUND_GAP_MS: u64 = 10 * 60 * 1000;
/// The launch check waits so launch and first paint don't compete with a network round-trip.
const LAUNCH_DELAY: Duration = Duration::from_secs(8);

static STARTED: AtomicBool = AtomicBool::new(false);
static LAST_CHECK_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn client(shared: &Shared) -> Option<Arc<envkitd::client::Client>> {
    shared.client.guard().clone()
}

/// The status as every page gets it (envkit:update:status).
fn emit_status(app: &AppHandle, status: &Value) {
    let _ = app.emit(EVENT, json!({ "type": "update.status", "data": status }));
}

/// checkBusy: a check, a download or an install waiting.
async fn busy(c: &envkitd::client::Client) -> bool {
    let st = c.call("update.current", Value::Null).await.map(|v| v["status"]["state"].as_str().unwrap_or("").to_string()).unwrap_or_default();
    matches!(st.as_str(), "checking" | "downloading" | "downloaded")
}

/// runCheck: one check, and the required update's download. Never fails (offline is a status).
async fn run_check(shared: &Shared, label: &str) {
    let Some(c) = client(shared) else { return };
    let supported = c.call("update.current", Value::Null).await.map(|v| v["supported"] == json!(true)).unwrap_or(false);
    if !supported {
        return;
    }
    LAST_CHECK_MS.store(now_ms(), Ordering::Relaxed);
    if let Err(e) = c.call("update.check", Value::Null).await {
        trace(&format!("updater ({label} check): {}", e.message));
    }
}

/// Every update status the daemon sends (connection_loop): a REQUIRED update found by any check
/// (the launch / periodic / focus check, Settings, the dialog's retry) downloads at once, as
/// Electron's update-available handler does. The daemon's download is single-flight.
pub(crate) fn on_status(shared: &Arc<Shared>, st: &Value) {
    if !(st["state"] == json!("available") && st["required"] == json!(true)) {
        return;
    }
    let Some(c) = client(shared) else { return };
    let version = st["version"].as_str().unwrap_or("?").to_string();
    tauri::async_runtime::spawn(async move {
        trace(&format!("updater: {version} is a REQUIRED update - downloading"));
        if let Err(e) = c.call("update.download", Value::Null).await {
            trace(&format!("updater: required download failed: {}", e.message));
        }
    });
}

/// checkForUpdatesOnLaunch, from the first connection on (once per process).
pub(crate) fn start(app: &AppHandle, shared: &Arc<Shared>) {
    // The dev sandbox never checks for or installs an update (it would replace the real install).
    if envkit_core::base::seams::dev_sandbox() || STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let first = match std::env::var("ENVKIT_UPDATE_AUTO_CHECK_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
        Some(ms) => Duration::from_millis(ms),
        None if under_runner() => return,
        None => LAUNCH_DELAY,
    };
    let (_app, shared) = (app.clone(), shared.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(first).await;
        run_check(&shared, "launch").await;
        loop {
            tokio::time::sleep(PERIODIC).await;
            // Never interrupt an update already in flight or waiting to install.
            if let Some(c) = client(&shared) {
                if busy(&c).await {
                    continue;
                }
            }
            run_check(&shared, "periodic").await;
        }
    });
}

/// checkForUpdatesOnForeground: throttled, skipped while busy, never under the runner.
pub(crate) fn on_foreground(shared: &Arc<Shared>) {
    if !STARTED.load(Ordering::SeqCst) || (under_runner() && std::env::var_os("ENVKIT_UPDATE_AUTO_CHECK_MS").is_none()) {
        return;
    }
    if now_ms().saturating_sub(LAST_CHECK_MS.load(Ordering::Relaxed)) < FOREGROUND_GAP_MS {
        return;
    }
    LAST_CHECK_MS.store(now_ms(), Ordering::Relaxed);
    let shared = shared.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(c) = client(&shared) {
            if busy(&c).await {
                return;
            }
        }
        run_check(&shared, "foreground").await;
    });
}

/// The error status an install failure shows (updateErrorStatus; the classes that apply here).
fn install_error(message: &str, reason: &str, version: Option<&str>, required: bool) -> Value {
    let release_url = match version {
        Some(v) => format!("https://github.com/{}/releases/tag/v{v}", envkit_core::app::updates::RELEASES_REPO),
        None => format!("https://github.com/{}/releases/latest", envkit_core::app::updates::RELEASES_REPO),
    };
    let mut manual = json!({ "releaseUrl": release_url });
    if let Some(v) = version {
        manual["version"] = json!(v);
    }
    json!({ "state": "error", "message": message.lines().next().unwrap_or("").chars().take(200).collect::<String>(), "required": required, "reason": reason, "manual": manual })
}

/// What prepareInstall handed over, made into the plugin's Update and checked by it.
struct Ready {
    update: tauri_plugin_updater::Update,
    bytes: Vec<u8>,
    version: String,
    required: bool,
}

async fn ready(app: &AppHandle, c: &envkitd::client::Client) -> Result<Ready, Value> {
    let p = c.call("update.prepareInstall", Value::Null).await.map_err(|e| install_error(&e.message, "unknown", None, false))?;
    let version = p["version"].as_str().unwrap_or_default().to_string();
    let required = p["required"] == json!(true);
    let fail = |m: String, reason: &str| install_error(&m, reason, Some(&version), required);
    let file = p["file"].as_str().unwrap_or_default().to_string();
    let bytes = std::fs::read(&file).map_err(|e| fail(format!("The downloaded update can't be read: {e}"), "unknown"))?;
    let mut builder = app.updater_builder().pubkey(p["pubkey"].as_str().unwrap_or_default());
    if let Some(t) = p["target"].as_str().filter(|t| !t.is_empty()) {
        builder = builder.target(t);
    }
    let updater = builder.build().map_err(|e| fail(format!("The updater could not start: {e}"), "unknown"))?;
    let update = updater
        .restore_update(p["manifest"].clone())
        .map_err(|e| fail(format!("The downloaded update's manifest can't be used: {e}"), "unknown"))?
        .ok_or_else(|| fail(format!("Version {version} is not newer than this build."), "unknown"))?;
    if update.version.trim_start_matches('v') != version.trim_start_matches('v') {
        return Err(fail(format!("The manifest names {} but {version} was downloaded.", update.version), "checksum"));
    }
    update.verify(&bytes).map_err(|e| fail(format!("The downloaded update failed its signature check: {e}."), "checksum"))?;
    Ok(Ready { update, bytes, version, required })
}

/// The `.app` bundle that holds `exe` (`<name>.app/Contents/MacOS/<exe>`), or None for a binary
/// run outside one (a development build). Pure, so it is tested on every OS.
fn app_bundle_of(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let named = |p: &std::path::Path, n: &str| p.file_name().is_some_and(|f| f == n);
    (named(macos, "MacOS") && named(contents, "Contents") && app.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"))).then(|| app.to_path_buf())
}

/// What the window says when this EnvKit is not an installed app (app_bundle_of).
fn not_installed_message(exe: &std::path::Path, version: &str) -> String {
    format!(
        "This EnvKit runs from {} and not from an installed EnvKit.app, so it can't update itself. Download {version} from https://envkit.net/download and open EnvKit from Applications.",
        exe.display()
    )
}

/// Start this app again after an install (macOS / Linux): the AppImage when running from one
/// (the file the plugin replaced), else the executable; the new process waits for this one.
fn relaunch_installed(app: &AppHandle, shared: &Shared) -> Result<(), String> {
    let exe = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()).map(std::path::PathBuf::from).map_or_else(std::env::current_exe, Ok).map_err(|e| e.to_string())?;
    shared.window.flush();
    envkit_core::base::process::outliving_command(&exe)
        .args(std::env::args_os().skip(1))
        .env(crate::RELAUNCH_WAIT, std::process::id().to_string())
        .spawn()
        .map_err(|e| format!("could not start EnvKit again: {e}"))?;
    trace("update relaunch");
    app.exit(0);
    Ok(())
}

async fn install(app: &AppHandle, shared: &Shared, relaunch: bool) -> Result<(), Value> {
    if envkit_core::base::seams::dev_sandbox() {
        return Err(install_error(envkit_core::base::seams::SANDBOX_REFUSAL, "dev-sandbox", None, false));
    }
    // EnvKit Dev (envkit-core identity.rs) never runs our installer: it would replace the installed EnvKit.
    if !envkit_core::app::updates::supported() {
        return Err(install_error("This build does not get updates.", "unknown", None, false));
    }
    let c = client(shared).ok_or_else(|| install_error("EnvKit's engine is not running.", "unknown", None, false))?;
    let r = ready(app, &c).await?;
    if under_runner() && std::env::var_os("ENVKIT_UPDATE_REAL_INSTALL").is_none() {
        let _ = report_line(&format!("update-install {}", r.version));
        *shared.update_installs.guard() += 1;
        return Ok(());
    }
    // Linux: the plugin replaces the AppImage the app runs from. Without one (a package install,
    // or a build run in place) nothing is written over; the package manager updates it.
    if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_none_or(|p| p.is_empty()) {
        return Err(install_error(&envkit_core::app::updates::package_message(&r.version), "unknown", Some(&r.version), false));
    }
    // macOS: the plugin replaces the .app bundle around the running executable. A build run in
    // place (`tauri dev`, target/release/envkit-shell) has no bundle, and the plugin took its
    // build folder for one: it replaced `target/release` with the new app and then could not
    // start the old path again. Only an
    // installed EnvKit.app updates itself; nothing is stopped or written before this check.
    if cfg!(target_os = "macos") {
        let exe = std::env::current_exe().unwrap_or_default();
        if app_bundle_of(&exe).is_none() {
            return Err(install_error(&not_installed_message(&exe, &r.version), "unknown", Some(&r.version), false));
        }
    }
    trace(&format!("updater: stopping services before installing {}", r.version));
    // Waited for until the daemon is gone (its databases finished their clean shutdown): the
    // Windows installer ends whatever envkitd.exe is left.
    crate::stop_daemon_for_handover(shared, &c, crate::RETIRE_PATIENCE, true).await;
    shared.window.flush();
    let update = if relaunch { r.update } else { r.update.restart_after_install(false) };
    // #227: the relaunch shows the window even with Start minimized on (an install on quit
    // doesn't relaunch, so it leaves no marker).
    let state_dir = shared.window.dir();
    if relaunch {
        crate::after_update::mark(state_dir.as_deref());
    }
    // Windows: runs the installer and exits here (the installer restarts EnvKit).
    if let Err(e) = update.install(&r.bytes) {
        crate::after_update::clear(state_dir.as_deref());
        let reason = if e.to_string().contains("signature") { "checksum" } else { "install-blocked" };
        return Err(install_error(&format!("The update could not be installed: {e}"), reason, Some(&r.version), r.required));
    }
    trace(&format!("updater: {} installed", r.version));
    if relaunch {
        relaunch_installed(app, shared).map_err(|e| {
            crate::after_update::clear(state_dir.as_deref());
            install_error(&e, "unknown", Some(&r.version), r.required)
        })?;
    }
    Ok(())
}

/// envkit:update:install (Settings → Restart & install, the dialog's button and its countdown).
#[tauri::command]
pub(crate) async fn update_install(app: AppHandle, state: tauri::State<'_, Arc<Shared>>) -> Result<(), String> {
    let shared: Arc<Shared> = state.inner().clone();
    let before = client(&shared);
    match install(&app, &shared, true).await {
        Ok(()) => Ok(()),
        Err(status) => {
            trace(&format!("updater: install failed: {}", status["message"].as_str().unwrap_or("")));
            // The daemon was already stopped for the installer (it refused, or the UAC prompt was
            // declined): the connection loop starts one again and owes it the restore of the
            // services that ran (handover.restore), and THAT daemon gets the failure (the
            // stopped one can't keep the status or note the reason for update_failed).
            if shared.handover.load(Ordering::SeqCst) {
                // Into the marker before a daemon starts again: its launch reports the marker.
                let code = status["code"].as_str().map(str::to_string).or_else(|| status["code"].as_i64().map(|c| c.to_string()));
                envkit_core::app::updates::note_handed_off_failure(
                    envkit_core::DataDir::from_env().root(),
                    &envkit_core::base::broker_protocol::app_version(),
                    status["reason"].as_str().unwrap_or("unknown"),
                    code.as_deref(),
                );
            }
            let c = if crate::handover_failed(&shared) { crate::client_after(&shared, before.as_ref(), Duration::from_secs(30)).await } else { client(&shared) };
            // Everyone's status now (the daemon keeps it), so a retry checks again.
            let reported = match c {
                Some(c) => c.call("update.installFailed", json!({ "status": status })).await.is_ok(),
                None => false,
            };
            if !reported {
                emit_status(&app, &status);
            }
            Err(status["message"].as_str().unwrap_or("The update could not be installed.").to_string())
        }
    }
}

/// update_install calls recorded under the click-through runner.
#[tauri::command]
pub(crate) fn ui_update_installs(state: tauri::State<'_, Arc<Shared>>) -> Result<u32, String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    Ok(*state.update_installs.guard())
}

/// autoInstallOnAppQuit for a required update: a quit with one downloaded installs it (no
/// relaunch). True when the install took over the quit.
pub(crate) async fn install_on_quit(app: &AppHandle, shared: &Shared) -> bool {
    let Some(c) = client(shared) else { return false };
    let st = c.call("update.current", Value::Null).await.map(|v| v["status"].clone()).unwrap_or(Value::Null);
    if !(st["state"] == json!("downloaded") && st["required"] == json!(true)) {
        return false;
    }
    match install(app, shared, false).await {
        Ok(()) => true,
        Err(status) => {
            // No `handover_failed` here: the app is quitting, so a stopped daemon stays stopped
            // (the loop must not start one, and its services, on the way out).
            trace(&format!("updater: install on quit failed: {}", status["message"].as_str().unwrap_or("")));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{app_bundle_of, not_installed_message};
    use std::path::{Path, PathBuf};

    /// Only a binary inside `<name>.app/Contents/MacOS/` updates itself; a build run in place
    /// (`target/release/envkit-shell`) is refused before anything is replaced.
    #[test]
    fn only_an_installed_app_bundle_updates_itself() {
        assert_eq!(app_bundle_of(Path::new("/Applications/EnvKit.app/Contents/MacOS/EnvKit")), Some(PathBuf::from("/Applications/EnvKit.app")));
        assert_eq!(app_bundle_of(Path::new("/Users/me/Applications/EnvKit.APP/Contents/MacOS/envkit-shell")), Some(PathBuf::from("/Users/me/Applications/EnvKit.APP")));
        assert_eq!(app_bundle_of(Path::new("/Volumes/External/cargo-targets/ek-rel-target/release/envkit-shell")), None);
        assert_eq!(app_bundle_of(Path::new("/src/envkit/target/debug/envkit-shell")), None);
        assert_eq!(app_bundle_of(Path::new("/Applications/EnvKit.app/Contents/Resources/EnvKit")), None);
        assert_eq!(app_bundle_of(Path::new("envkit-shell")), None);
        let m = not_installed_message(Path::new("/x/release/envkit-shell"), "1.0.2");
        assert!(m.contains("/x/release/envkit-shell") && m.contains("1.0.2") && m.contains("envkit.net/download"), "{m}");
    }
}
