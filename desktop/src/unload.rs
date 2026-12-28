//! Free the main window's web view after a long close-to-tray: Electron's main/window-unload.ts
//! (and its renderer half, lib/use-unload-guard.ts, which this window's page runs too).
//!
//! EnvKit lives in the tray, and a hidden window still holds its whole web view (WebKit's
//! WebContent + GPU + Networking processes on macOS, WebKitGTK's web process on Linux, the
//! msedgewebview2 tree on Windows) for a UI nobody is looking at. After UNLOAD_AFTER hidden the
//! window is destroyed; the next show (tray, Dock, second launch, a notice, MCP open_app)
//! recreates it (main.rs show_main) on the route it was on. The shell itself keeps running with
//! no window: the tray, the daemon connection, the notices and the updater live here.
//!
//! Never while anything would be lost: a running action, install or open dialog (the page
//! answers `window.__envkitCanUnload`), or an update in flight (the required-update countdown
//! runs in that page). A refusal tries again RETRY later.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use envkit_core::base::sync::Lock;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::{trace, Shared};

/// Electron's UNLOAD_AFTER_MS: 10 minutes; ENVKIT_UNLOAD_HIDDEN_MS shortens it to try it.
const UNLOAD_AFTER: Duration = Duration::from_secs(10 * 60);
/// Electron's RETRY_MS.
const RETRY: Duration = Duration::from_secs(2 * 60);
/// Electron's ASK_TIMEOUT_MS: a page that doesn't answer in time is not unloaded.
const ASK_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct State {
    /// Bumped on every hide and show: a timer from an older generation does nothing.
    gen: AtomicU64,
    /// The route the window was on when it was unloaded (Electron's unloadedRoute).
    route: Mutex<Option<String>>,
    /// The route a reopen asked for (a tray shortcut, MCP open_app), over the unloaded one.
    pub(crate) route_override: Mutex<Option<String>>,
    /// The page's last status and config, handed over with its yes (the store's
    /// __envkitUnloadSnapshot): the rebuilt page starts from them (lib/boot-snapshot.ts).
    snapshot: Mutex<Option<Value>>,
    /// The rebuilt page has its content up (shell_main_ready): the window shows then.
    pub(crate) ready: std::sync::atomic::AtomicBool,
    /// The page's pending answers to "may I unload you?", by nonce.
    asks: Mutex<HashMap<u64, tokio::sync::oneshot::Sender<Answer>>>,
    nonce: AtomicU64,
    /// Under the click-through runner / shell trace: how often it unloaded, refused, and when a
    /// recreate was asked for (for the reopen timing).
    pub(crate) unloads: AtomicU64,
    pub(crate) refusals: AtomicU64,
    pub(crate) reopen_at: Mutex<Option<Instant>>,
    /// Under the runner: the web-view helpers still running after the last unload (Monitor's
    /// `app` group without the window and the daemon), and the plan's resume point.
    pub(crate) helpers_after: Mutex<Option<Value>>,
    pub(crate) resume: Mutex<Option<String>>,
    /// Under the runner: the plan's own unload delay and retry (ui_unload_timing), in ms; 0 = unset.
    test_after_ms: AtomicU64,
    test_retry_ms: AtomicU64,
}

/// The page's answer: may it go, where it is, and what it had on screen.
struct Answer {
    ok: bool,
    url: String,
    snapshot: Option<Value>,
}

/// `tauri://localhost/index.html#/sites/shop` → `/sites/shop` (Electron's routeFromUrl: the
/// renderer routes by hash).
pub fn route_from_url(url: &str) -> String {
    let hash = url.split_once('#').map_or("", |(_, h)| h);
    if hash.starts_with('/') { hash.to_string() } else { "/".to_string() }
}

/// The renderer's route as an init script sets it on a recreated window, or None for `/`
/// (no hash: the app's own start page). JSON-escaped: routes carry site names.
pub fn route_script(route: Option<&str>) -> Option<String> {
    let r = route.filter(|r| r.starts_with('/') && *r != "/" && !r.contains(['\n', '\r']))?;
    Some(format!("if (!location.hash) location.hash = {};\n", json!(format!("#{r}"))))
}

/// Electron's updateInProgress (src/main/updater.ts) over the last update status: a download
/// running or done, or a REQUIRED update that is available or failed (that page retries it
/// every 30 s).
pub fn update_in_progress(status: &Value) -> bool {
    let state = status["state"].as_str().unwrap_or("");
    let required = status["required"].as_bool().unwrap_or(false);
    matches!(state, "downloading" | "downloaded") || (matches!(state, "available" | "error") && required)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing to do (shown again, gone, or the setting is off).
    Skip,
    /// Not now: try again RETRY later.
    Retry,
    Unload,
}

/// Electron's attempt(), as a pure decision: `asked` is the page's answer (None = not asked,
/// because a cheaper check already decided).
pub fn decide(exists: bool, visible: bool, enabled: bool, updating: bool, asked: Option<bool>) -> Step {
    if !exists || visible || !enabled {
        return Step::Skip;
    }
    if updating {
        return Step::Retry;
    }
    match asked {
        Some(true) => Step::Unload,
        _ => Step::Retry,
    }
}

fn ms_env(name: &str) -> Option<Duration> {
    std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok()).filter(|ms| *ms > 0).map(Duration::from_millis)
}

fn after(sh: &Shared) -> Duration {
    match sh.unload.test_after_ms.load(Ordering::SeqCst) {
        0 => ms_env("ENVKIT_UNLOAD_HIDDEN_MS").unwrap_or(UNLOAD_AFTER),
        ms => Duration::from_millis(ms),
    }
}

/// Test seam (the runner / shell trace only): ENVKIT_UNLOAD_RETRY_MS shortens the retry.
fn retry(sh: &Shared) -> Duration {
    let ms = sh.unload.test_retry_ms.load(Ordering::SeqCst);
    if ms > 0 {
        return Duration::from_millis(ms);
    }
    if crate::under_runner() || std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
        if let Some(d) = ms_env("ENVKIT_UNLOAD_RETRY_MS") {
            return d;
        }
    }
    RETRY
}

fn shared(app: &AppHandle) -> Option<Arc<Shared>> {
    app.try_state::<Arc<Shared>>().map(|s| s.inner().clone())
}

/// Electron's 'hide' handler: arm the timer when the setting is on.
pub fn on_hide(app: &AppHandle) {
    let Some(sh) = shared(app) else { return };
    if !crate::current_prefs(&sh).free_hidden_window {
        sh.unload.gen.fetch_add(1, Ordering::SeqCst);
        return;
    }
    let wait = after(&sh);
    arm(app, &sh, wait);
}

/// Electron's 'show' handler: disarm.
pub fn on_show(sh: &Shared) {
    sh.unload.gen.fetch_add(1, Ordering::SeqCst);
}

fn arm(app: &AppHandle, sh: &Arc<Shared>, wait: Duration) {
    let gen = sh.unload.gen.fetch_add(1, Ordering::SeqCst) + 1;
    let (app, sh) = (app.clone(), sh.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(wait).await;
        if sh.unload.gen.load(Ordering::SeqCst) == gen {
            attempt(&app, &sh, gen).await;
        }
    });
}

fn main_visible(app: &AppHandle) -> (bool, bool) {
    match app.get_webview_window("main") {
        Some(w) => (true, w.is_visible().unwrap_or(false)),
        None => (false, false),
    }
}

async fn updating(sh: &Shared) -> bool {
    let client = sh.client.guard().clone();
    match client {
        Some(c) => c.call("update.current", Value::Null).await.map(|v| update_in_progress(&v["status"])).unwrap_or(false),
        None => false,
    }
}

/// Asks the page whether it may go (`window.__envkitCanUnload()`), and where it is. Tauri's eval
/// returns nothing, so the page answers through `shell_unload_answer` with the nonce.
async fn ask(app: &AppHandle, sh: &Shared) -> Option<Answer> {
    let w = app.get_webview_window("main")?;
    let nonce = sh.unload.nonce.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, rx) = tokio::sync::oneshot::channel();
    sh.unload.asks.guard().insert(nonce, tx);
    let js = format!(
        "(() => {{ let ok = false; try {{ ok = typeof window.__envkitCanUnload === 'function' && window.__envkitCanUnload() === true; }} catch (_) {{}} \
         let snapshot = null; if (ok) {{ try {{ snapshot = typeof window.__envkitUnloadSnapshot === 'function' ? window.__envkitUnloadSnapshot() : null; }} catch (_) {{}} }} \
         window.__TAURI_INTERNALS__.invoke('shell_unload_answer', {{ nonce: {nonce}, ok, url: String(location.href), snapshot }}).catch(() => {{}}); }})();"
    );
    if w.eval(js).is_err() {
        sh.unload.asks.guard().remove(&nonce);
        return None;
    }
    let answer = tokio::time::timeout(ASK_TIMEOUT, rx).await.ok().and_then(Result::ok);
    sh.unload.asks.guard().remove(&nonce);
    answer
}

/// The page's answer to `ask` (main window only).
#[tauri::command]
pub fn shell_unload_answer(window: tauri::WebviewWindow, state: tauri::State<'_, Arc<Shared>>, nonce: u64, ok: bool, url: String, snapshot: Option<Value>) {
    if window.label() != "main" {
        return;
    }
    if let Some(tx) = state.unload.asks.guard().remove(&nonce) {
        let _ = tx.send(Answer { ok, url, snapshot: snapshot.filter(|s| s.is_object()) });
    }
}

/// The rebuilt main window's page has its content up (the bridge, after a reopen): show it.
#[tauri::command]
pub fn shell_main_ready(window: tauri::WebviewWindow, state: tauri::State<'_, Arc<Shared>>) {
    if window.label() == "main" {
        state.unload.ready.store(true, Ordering::SeqCst);
    }
}

/// What a rebuilt page starts from.
pub struct Kept {
    route: Option<String>,
    snapshot: Option<Value>,
}

impl Kept {
    /// The init script lines that hand it over: the snapshot (lib/boot-snapshot.ts) and the route.
    pub fn script(&self) -> String {
        let snapshot = self.snapshot.as_ref().map(|v| format!("window.__envkitBoot = {v};\n")).unwrap_or_default();
        format!("{snapshot}{}", route_script(self.route.as_deref()).unwrap_or_default())
    }
}

/// The route to open a recreated window on (the one asked for, else the unloaded one) and the
/// page's snapshot. Taken: the next unload records its own.
pub fn take_kept(st: &State) -> Kept {
    let asked = st.route_override.guard().take();
    Kept { route: asked.or_else(|| st.route.guard().take()), snapshot: st.snapshot.guard().take() }
}

/// No window could be built: the next try starts from the same.
pub fn put_back(st: &State, kept: Kept) {
    if kept.route.is_some() {
        *st.route.guard() = kept.route;
    }
    *st.snapshot.guard() = kept.snapshot;
}

async fn attempt(app: &AppHandle, sh: &Arc<Shared>, gen: u64) {
    let (exists, visible) = main_visible(app);
    let enabled = crate::current_prefs(sh).free_hidden_window;
    let busy = exists && !visible && enabled && updating(sh).await;
    let answer = if exists && !visible && enabled && !busy { ask(app, sh).await } else { None };
    trace(&format!("unload asked busy={busy} answer={:?}", answer.as_ref().map(|a| a.ok)));
    match decide(exists, visible, enabled, busy, answer.as_ref().map(|a| a.ok)) {
        Step::Skip => {}
        Step::Retry => {
            sh.unload.refusals.fetch_add(1, Ordering::SeqCst);
            if crate::under_runner() {
                let _ = crate::report_line(&format!("unload refused (busy={busy} answered={})", answer.is_some()));
            }
            if sh.unload.gen.load(Ordering::SeqCst) == gen {
                arm(app, sh, retry(sh));
            }
        }
        Step::Unload => {
            // Re-check: the window may have been shown while the page answered.
            let (exists, visible) = main_visible(app);
            if !exists || visible || sh.unload.gen.load(Ordering::SeqCst) != gen {
                return;
            }
            let Some(answer) = answer else { return };
            *sh.unload.snapshot.guard() = answer.snapshot;
            unload(app, sh, &route_from_url(&answer.url));
        }
    }
}

fn unload(app: &AppHandle, sh: &Arc<Shared>, route: &str) {
    let Some(w) = app.get_webview_window("main") else { return };
    sh.window.flush();
    *sh.unload.route.guard() = Some(route.to_string());
    crate::forget_main(sh);
    if w.destroy().is_err() {
        return;
    }
    sh.unload.unloads.fetch_add(1, Ordering::SeqCst);
    // Electron's log line.
    eprintln!("EnvKit: main window unloaded after a long close-to-tray (route {route})");
    trace(&format!("unloaded {route}"));
    if crate::under_runner() {
        let _ = crate::report_line(&format!("unloaded {route}"));
        let (app, sh) = (app.clone(), sh.clone());
        tauri::async_runtime::spawn(async move { after_unload_under_runner(&app, &sh).await });
    } else if std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
        let (app, sh) = (app.clone(), sh.clone());
        tauri::async_runtime::spawn(async move {
            let left = wait_for_helpers(&sh).await;
            trace(&format!("unload helpers {left}"));
            let _ = app;
        });
    }
}

/// The window's web-view helpers still running (Monitor's `app` group without the window
/// itself and the daemon), polled up to 10 s for them to exit.
async fn wait_for_helpers(sh: &Shared) -> Value {
    let mut left = Value::Null;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let client = sh.client.guard().clone();
        let Some(c) = client else { continue };
        let Ok(m) = c.call("monitor.processes", json!({ "shell": std::process::id() })).await else { continue };
        let helpers: Vec<Value> = m["groups"]
            .as_array()
            .and_then(|g| g.iter().find(|g| g["id"] == "app"))
            .and_then(|g| g["processes"].as_array())
            .map(|ps| {
                ps.iter()
                    .filter(|p| !matches!(p["role"]["type"].as_str(), Some("Browser" | "Daemon")))
                    .map(|p| json!({ "pid": p["pid"], "name": p["name"], "type": p["role"]["type"], "rssBytes": p["rssBytes"] }))
                    .collect()
            })
            .unwrap_or_default();
        left = Value::Array(helpers);
        if left.as_array().is_some_and(Vec::is_empty) {
            break;
        }
    }
    left
}

/// Under the click-through runner the page that drives the plan is gone: the shell checks what
/// is left of the web view, then reopens the window through the tray's Open (a user's way back);
/// the recreated page's runner resumes the plan (ui_resume) and asserts on ui_shell.
async fn after_unload_under_runner(app: &AppHandle, sh: &Arc<Shared>) {
    let left = wait_for_helpers(sh).await;
    let _ = crate::report_line(&format!("unload helpers {left}"));
    *sh.unload.helpers_after.guard() = Some(left);
    let wait = ms_env("ENVKIT_UNLOAD_REOPEN_MS").unwrap_or(Duration::from_millis(500));
    tokio::time::sleep(wait).await;
    let _ = crate::report_line("unload reopen (tray open)");
    crate::tray::action(app, "open");
}

/// Test hook (ENVKIT_UI_REPORT only): keep (`set`) or take the plan's resume point across an
/// unload (the page and its sessionStorage are gone).
#[tauri::command]
pub fn ui_resume(state: tauri::State<'_, Arc<Shared>>, set: Option<String>) -> Result<Option<String>, String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    Ok(match set {
        Some(v) => {
            *state.unload.resume.guard() = Some(v);
            None
        }
        None => state.unload.resume.guard().take(),
    })
}

/// Test hook (ENVKIT_UI_REPORT only): the plan's unload delay and retry in ms (0 = the default),
/// so a plan tries the unload in seconds on any OS without an environment variable.
#[tauri::command]
pub fn ui_unload_timing(state: tauri::State<'_, Arc<Shared>>, after_ms: u64, retry_ms: u64) -> Result<(), String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    state.unload.test_after_ms.store(after_ms, Ordering::SeqCst);
    state.unload.test_retry_ms.store(retry_ms, Ordering::SeqCst);
    Ok(())
}

/// Test hook (ENVKIT_UI_REPORT only): the page of a recreated window says its content is up; the
/// answer is the time since the reopen was asked for (ms), and is reported.
#[tauri::command]
pub fn ui_reopen_painted(state: tauri::State<'_, Arc<Shared>>, what: String) -> Result<Option<u64>, String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    let ms = state.unload.reopen_at.guard().map(|t| t.elapsed().as_millis() as u64);
    if let Some(ms) = ms {
        crate::report_line(&format!("reopen {what} {ms} ms"))?;
    }
    Ok(ms)
}

/// For ui_shell.
pub fn shell_json(sh: &Shared) -> Value {
    json!({
        "unloads": sh.unload.unloads.load(Ordering::SeqCst),
        "unloadRefusals": sh.unload.refusals.load(Ordering::SeqCst),
        "unloadHelpers": sh.unload.helpers_after.guard().as_ref().map(|v| v.as_array().map_or(0, Vec::len)),
        // The page processes left (WebContent / WebKitWebProcess, and on Windows any of the
        // msedgewebview2 tree, which exits as a whole). macOS keeps WebKit's GPU process while any
        // web view lives in the app (the tray popover), shrunk to ~20 MB: counted apart.
        "unloadPages": sh.unload.helpers_after.guard().as_ref().map(|v| v.as_array().map_or(0, |l| l.iter().filter(|p| p["type"].as_str() == Some("Tab") || p["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().starts_with("msedgewebview2"))).count())),
        "unloadGpu": sh.unload.helpers_after.guard().as_ref().map(|v| v.as_array().map_or(0, |l| l.iter().filter(|p| p["type"].as_str() == Some("GPU")).count())),
        "unloadHelperList": sh.unload.helpers_after.guard().clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_from_urls() {
        assert_eq!(route_from_url("tauri://localhost/index.html#/sites/shop"), "/sites/shop");
        assert_eq!(route_from_url("http://tauri.localhost/#/settings"), "/settings");
        assert_eq!(route_from_url("tauri://localhost/index.html"), "/");
        assert_eq!(route_from_url("tauri://localhost/index.html#"), "/");
        assert_eq!(route_from_url("tauri://localhost/index.html#anchor"), "/");
        assert_eq!(route_from_url(""), "/");
    }

    #[test]
    fn route_scripts_escape_and_skip_root() {
        assert_eq!(route_script(None), None);
        assert_eq!(route_script(Some("/")), None);
        assert_eq!(route_script(Some("settings")), None);
        assert_eq!(route_script(Some("/sites/a\nb")), None);
        assert_eq!(route_script(Some("/services")).as_deref(), Some("if (!location.hash) location.hash = \"#/services\";\n"));
        // A site name with a quote stays inside the string.
        assert_eq!(route_script(Some("/sites/o\"k")).as_deref(), Some("if (!location.hash) location.hash = \"#/sites/o\\\"k\";\n"));
    }

    #[test]
    fn update_in_progress_like_electron() {
        for (st, req, want) in [
            ("downloading", false, true),
            ("downloaded", false, true),
            ("available", true, true),
            ("error", true, true),
            ("available", false, false),
            ("error", false, false),
            ("checking", true, false),
            ("idle", false, false),
            ("not-available", false, false),
        ] {
            assert_eq!(update_in_progress(&json!({ "state": st, "required": req })), want, "{st} required={req}");
        }
        assert!(!update_in_progress(&Value::Null));
    }

    #[test]
    fn decisions() {
        // Shown again, gone, or the setting turned off: nothing.
        assert_eq!(decide(true, true, true, false, Some(true)), Step::Skip);
        assert_eq!(decide(false, false, true, false, Some(true)), Step::Skip);
        assert_eq!(decide(true, false, false, false, Some(true)), Step::Skip);
        // An update in flight, a refusal or no answer in time: later.
        assert_eq!(decide(true, false, true, true, None), Step::Retry);
        assert_eq!(decide(true, false, true, false, Some(false)), Step::Retry);
        assert_eq!(decide(true, false, true, false, None), Step::Retry);
        assert_eq!(decide(true, false, true, false, Some(true)), Step::Unload);
    }

    #[test]
    fn a_rebuilt_page_starts_from_what_was_kept() {
        let st = State::default();
        assert_eq!(take_kept(&st).script(), "");
        *st.snapshot.guard() = Some(json!({ "status": { "sites": [{ "name": "a</script>\u{2028}" }] } }));
        let line = take_kept(&st).script();
        assert!(line.starts_with("window.__envkitBoot = {\"status\""), "{line}");
        assert!(line.ends_with(";\n"));
        // Taken: the next rebuild (no new unload) starts without one.
        assert_eq!(take_kept(&st).script(), "");
    }

    /// The window that could not be built took the route and the snapshot with it.
    #[test]
    fn a_failed_rebuild_keeps_its_place_for_the_next() {
        let st = State::default();
        *st.route.guard() = Some("/sites/shop".into());
        *st.snapshot.guard() = Some(json!({ "status": {} }));
        let kept = take_kept(&st);
        let script = kept.script();
        assert!(script.contains("__envkitBoot") && script.contains("#/sites/shop"), "{script}");
        put_back(&st, kept);
        assert_eq!(take_kept(&st).script(), script);
        // The route a failed reopen was asked for goes before the unloaded one.
        *st.route.guard() = Some("/sites/shop".into());
        *st.route_override.guard() = Some("/settings".into());
        let kept = take_kept(&st);
        put_back(&st, kept);
        assert!(take_kept(&st).script().contains("#/settings"));
    }
}
