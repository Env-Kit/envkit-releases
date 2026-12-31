//! EnvKit window (Tauri v2). It is only a client of `envkitd`: it starts the
//! daemon when none answers, forwards operations to it and re-emits its pushed
//! events. Closing the window never stops a service.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod after_update;
mod app_icon;
mod app_menu;
mod bundle_name;
mod error_report;
mod glass;
mod os_notice;
mod popover;
mod prefs;
#[cfg(target_os = "macos")]
mod refresh_rate;
mod files_win;
mod ssh;
mod switch;
mod tab_drag;
mod tray;
mod tray_icon;
mod unload;
mod updater;
mod window_state;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use envkit_core::base::identity::IDENTITY;
use envkit_core::base::sync::Lock;
use envkit_core::DataDir;
use envkitd::client::Client;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

// The name and app id in the window's config (tauri.conf.json, or tauri.official.conf.json over it)
// are this build's own. A release build where they differ stops here: an official EnvKit under the Dev
// id would lose its window state, login item and single-instance lock, and EnvKit Dev under the
// official one would take over an installed EnvKit. A debug window may borrow the official id through
// TAURI_CONFIG.
const _: () = assert!(
    cfg!(debug_assertions) || (envkit_core::base::identity::same(env!("ENVKIT_CONF_APP_ID"), IDENTITY.app_id) && envkit_core::base::identity::same(env!("ENVKIT_CONF_NAME"), IDENTITY.name)),
    "the window's name and app id don't match this build. An official build needs the release settings (envkit-core/src/base/identity.rs) AND desktop/tauri.official.conf.json as a --config / TAURI_CONFIG overlay; your own build (EnvKit Dev) needs neither"
);

/// Loaded before the renderer's own scripts; defines `window.envkit`. bridge/envkit-bridge.js, and in
/// front of it the private part's scripts in a build that has them (build.rs).
pub(crate) const BRIDGE: &str = include_str!(concat!(env!("OUT_DIR"), "/bridge.js"));
pub(crate) const EVENT: &str = "envkit://event";
const HIDDEN_EVENT: &str = "envkit://window-hidden";
const BOOT_EVENT: &str = "envkit://boot";
const VIBRANCY_EVENT: &str = "envkit://vibrancy";

#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) client: Mutex<Option<Arc<Client>>>,
    /// Desktop notices raised under the click-through runner (ENVKIT_UI_REPORT): recorded here
    /// instead of shown, so a plan can find and click one (ui_notices / ui_notice_click).
    notices: Mutex<Vec<Value>>,
    /// The OS notifications: permission, one per notice, click targets (os_notice.rs).
    os_notices: os_notice::State,
    /// window.relaunch calls recorded under the click-through runner (ui_relaunches).
    relaunches: Mutex<u32>,
    /// The next window.reload under the click-through runner really reloads (ui_arm_reload),
    /// once; any other is only reported.
    reload_armed: AtomicBool,
    /// The window asked the daemon to stop for a hand-over (an update's installer, the switch
    /// back, restart as user): until it is cleared the connection loop starts no other daemon
    /// (one started now would be the one the installer ends, and would hold the lock the
    /// hand-over waits on). See `stop_daemon_for_handover`.
    handover: AtomicBool,
    /// A hand-over stopped the services and then failed (installer refused, UAC declined): the
    /// next connection owes them a restore, exactly the ones that ran (`handover.restore`).
    restore_owed: AtomicBool,
    /// update_install calls recorded under the click-through runner (updater.rs).
    update_installs: Mutex<u32>,
    /// Settings → Startup values from the daemon (None until the first connection answered).
    prefs: Mutex<Option<prefs::Prefs>>,
    /// The first show-or-stay-hidden decision was made (start minimized, or the fallback).
    decided: AtomicBool,
    /// The main window's size/position file (window_state.rs).
    window: Arc<window_state::Tracker>,
    /// The tray's status line, and the generation of its pending refresh.
    pub(crate) tray_status: Mutex<String>,
    pub(crate) tray_gen: AtomicU64,
    /// Tray → Quit calls recorded under the click-through runner.
    quits: Mutex<u32>,
    /// elevation.restartAsUser calls recorded under the click-through runner.
    restarts_as_user: Mutex<u32>,
    /// The tray popover (popover.rs).
    pub(crate) popover: popover::State,
    /// The app's theme (window.setTheme: light, dark or system), for windows made later.
    pub(crate) theme_source: Mutex<String>,
    /// Per window label: the hidden state last sent to its page (window.onHidden).
    pub(crate) hidden_sent: Mutex<HashMap<String, bool>>,
    /// The boot phases sent so far (bootstrap.onPhase / onDone), replayed to a late page.
    boot: Mutex<Vec<Value>>,
    /// Whether the main window wears the glass material now (Electron's vibrancyActive).
    glass_active: AtomicBool,
    /// Whether the main window was created transparent, so it can take the material at all
    /// (Electron's windowCreatedGlass; glass.rs create_transparent).
    glass_capable: AtomicBool,
    /// The hidden main window's unload (unload.rs).
    pub(crate) unload: unload::State,
    /// The main window's page finished loading (reset when a window is built or dropped).
    main_loaded: AtomicBool,
    /// A rebuilt main window is being made (recreate_main).
    recreating: AtomicBool,
    /// macOS: the main window's miniaturize observers, removed when the window goes.
    #[cfg(target_os = "macos")]
    mini_observers: Mutex<Vec<usize>>,
}

/// The page click-through runner drives this window: test hooks answer, and
/// what would leave the run's sandbox (a restart, a quit, the Windows Run key) is recorded.
/// Its variables (ENVKIT_UI_SCRIPT, ENVKIT_UI_REPORT) and ENVKIT_URL_OPENER are read only in debug
/// and `test-seams` builds (envkit_core::base::seams): a shipped window never loads a script or runs
/// an opener named by the environment.
pub(crate) fn under_runner() -> bool {
    envkit_core::base::seams::var_os("ENVKIT_UI_SCRIPT").is_some() && envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").is_some()
}

/// Test hook: ENVKIT_SHELL_TRACE names a file that gets one line per shell event (shown,
/// hidden, second-instance, window-state saved, tray status, login-item), for the scripted
/// checks that run the window without the page runner.
pub(crate) fn trace(line: &str) {
    use std::io::Write;
    let Some(path) = std::env::var_os("ENVKIT_SHELL_TRACE").filter(|p| !p.is_empty()) else { return };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{}", line.replace('\n', " "));
    }
}

pub(crate) fn current_prefs(shared: &Shared) -> prefs::Prefs {
    shared.prefs.guard().unwrap_or_default()
}

/// WebView2 failing to come up for a moment: ERROR_BUSY (0x800700AA, "The requested resource is
/// in use": the user data folder still held by a WebView2 browser process of the EnvKit window
/// that just quit, as after an update or a quick relaunch) or RPC_E_DISCONNECTED (0x80010108,
/// its browser process went away) or E_UNEXPECTED (0x8000FFFF, "Catastrophic failure" /
/// "Schwerwiegender Fehler" at launch; WebView2 returns it when its
/// browser process or user data folder is not ready yet). At launch the setup hook
/// returned it and tauri panicked ("Failed to setup app"): the window never opened.
pub(crate) fn webview2_transient(err: &str) -> bool {
    err.contains("WebView2") && ["0x800700AA", "0x800700aa", "0x80010108", "0x8000FFFF", "0x8000ffff"].iter().any(|c| err.contains(c))
}

/// Linux: the instance holding the single-instance name was quitting while this one started, so
/// it left the D-Bus before answering the hand-over and the launch failed.
/// A moment later the name is free.
fn instance_was_quitting(err: &str) -> bool {
    err.contains("single-instance") && err.contains("org.freedesktop.DBus.Error.NoReply") && err.contains("disconnected from message bus")
}

/// Set on the one process started again after [`instance_was_quitting`].
const LOCK_RETRY: &str = "ENVKIT_LOCK_RETRY";

/// Starts the launch again, once, after a moment (the builder that failed can't run twice).
fn start_again_after_quitting_instance() -> bool {
    std::thread::sleep(Duration::from_millis(1500));
    // An AppImage's own path is gone with this process's mount (as in updater.rs).
    let exe = std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()).map(std::path::PathBuf::from).map_or_else(std::env::current_exe, Ok);
    exe.is_ok_and(|exe| envkit_core::base::process::outliving_command(exe).args(std::env::args_os().skip(1)).env(LOCK_RETRY, "1").spawn().is_ok())
}

/// How often a webview is built in all before the user is told that it does not come up.
pub(crate) const WEBVIEW_TRIES: u32 = 4;

/// `build` again after `pause` while it fails with a [`webview2_transient`] error, `attempts`
/// times in all; `before_retry` cleans up what a failed build left. Any other error, or the
/// last one, is returned.
pub(crate) fn retry_webview_busy<T, E: std::fmt::Display>(attempts: u32, pause: Duration, mut build: impl FnMut() -> Result<T, E>, mut before_retry: impl FnMut(&E)) -> Result<T, E> {
    let mut n = 1;
    loop {
        match build() {
            Err(e) if n < attempts && webview2_transient(&e.to_string()) => {
                before_retry(&e);
                std::thread::sleep(pause);
                n += 1;
            }
            r => return r,
        }
    }
}

/// What the launch does with its window's build: a WebView2 still busy after every retry
/// leaves the app without a window for now (None) instead of ending
/// it with a panic. The tray and the daemon come up, and show_main builds the window when it is
/// time to show it, on a tray click or on a second launch. Any other error still ends the launch.
fn launch_window<T, E: std::fmt::Display>(built: Result<T, E>) -> Result<Option<T>, E> {
    match built {
        Ok(w) => Ok(Some(w)),
        Err(e) if webview2_transient(&e.to_string()) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Electron's createWindow: the main window, at launch and again on the first show after an
/// unload (unload.rs), then on the route it was on (`start` sets it before the page loads; a
/// route sent after the build could beat the page's listener, Electron's navigateTo).
fn create_main(app: &AppHandle, shared: &Arc<Shared>, start: &str, rebuilt: bool) -> tauri::Result<tauri::WebviewWindow> {
    let runner = ui_script();
    // Reopen at last time's size and position (window_state.rs). Hidden until the daemon says
    // whether to start minimized (load_prefs), as Electron's show: false; a rebuilt window is
    // shown by show_main.
    let state_dir = shared.window.dir();
    let saved = state_dir.as_deref().and_then(window_state::load);
    let restored = window_state::restore(saved.as_ref(), &window_state::work_areas(app), &window_state::LIMITS);
    // The glass window is decided before it exists (Electron's createWindow): from the last
    // known general.vibrancy (the daemon's once it answered, else glass.txt), settled again once
    // the daemon answers (load_prefs).
    let glass_input = glass::probe();
    let glass_setting = shared.prefs.guard().map_or_else(|| glass::cached_setting(state_dir.as_deref()), |p| p.vibrancy);
    let glass_on = glass::should_use(glass_input, glass_setting);
    let glass_transparent = glass::create_transparent(glass_input, glass_setting);
    shared.glass_capable.store(glass_transparent, Ordering::SeqCst);
    shared.glass_active.store(glass_on, Ordering::SeqCst);
    if glass_input.os == glass::Os::Windows && glass_setting && !glass_on {
        if let Some(line) = glass::off_reason_line(glass_input) {
            trace(&line);
        }
    }
    let mut main = isolated(app, WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into())))
        .title(IDENTITY.name)
        .inner_size(restored.width, restored.height)
        .min_inner_size(window_state::LIMITS.min_width, window_state::LIMITS.min_height)
        .visible(false);
    main = match restored.position {
        Some((x, y)) => main.position(x, y),
        None => main.center(),
    };
    // Popups (a target="_blank" link, window.open), e.g. a link in a Mail page message
    // (mail-html.ts: the frame turns every link into one): http(s) opens in the user's
    // browser and the window is always denied, as Electron's setWindowOpenHandler did.
    // Without a handler wry marks the request handled and drops it, so the links did
    // nothing in the new app (envkit-releases #159, again on 1.0.7).
    main = main.on_new_window(|url, _features| {
        if matches!(url.scheme(), "http" | "https") {
            let _ = open_external(url.to_string());
        }
        tauri::webview::NewWindowResponse::Deny
    });
    // The app draws its own header (TitleBar.tsx), as in Electron (src/main/index.ts
    // createWindow): macOS keeps the real traffic lights over it (hiddenInset at 14,12),
    // Windows and Linux are frameless and the header carries minimize/maximize/close.
    #[cfg(target_os = "macos")]
    {
        main = main
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            // Not Electron's 12: tao doesn't move the buttons down by y, it shrinks the
            // title-bar container to (button height + y) and the buttons keep AppKit's
            // bottom offset in it. 21 centres them on the 38 px header (--titlebar-h),
            // where 12 left them ~9 px high (checked on a capture of the window).
            .traffic_light_position(tauri::LogicalPosition::new(14.0, TRAFFIC_LIGHT_Y));
    }
    #[cfg(not(target_os = "macos"))]
    {
        main = main.decorations(false);
    }
    // Glass: created transparent (creation-only) with the material on, or (macOS) clear
    // of it with Electron's opaque fill so Settings can turn it on live.
    if glass_transparent {
        main = main.transparent(true).background_color(glass::creation_background(glass_on));
        if glass_on {
            main = main.effects(glass::effects());
        }
    } else if rebuilt {
        // A rebuilt window opens in the app's theme and background (Electron starts it from the
        // last theme preference), so nothing flashes before the page paints.
        let (native, bg) = theme_colors(&shared.theme_source.guard().clone());
        main = main.theme(native).background_color(bg);
    }
    // Under the click-through runner the page must keep running while another window
    // covers it: WebKit otherwise suspends a hidden view (macOS 14+), and the runner's
    // timers stop mid-plan. A normal window keeps the default (it rests when hidden).
    if !runner.is_empty() {
        main = main.background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
    }
    // The classic app's UI state (switch.rs): imported by this window's init script,
    // before the page reads localStorage; the file is done once that page has loaded.
    let ui_state_root = DataDir::from_env().root().to_path_buf();
    let ui_state = switch::ui_state_script(&ui_state_root);
    {
        let handle = app.clone();
        let imported = ui_state.is_some().then(|| ui_state_root.clone());
        main = main.on_page_load(move |_w, p| {
            if matches!(p.event(), tauri::webview::PageLoadEvent::Finished) {
                if let Some(root) = &imported {
                    switch::ui_state_imported(root);
                }
                if let Some(sh) = handle.try_state::<Arc<Shared>>() {
                    sh.main_loaded.store(true, Ordering::SeqCst);
                    if let Some(t) = *sh.unload.reopen_at.guard() {
                        if under_runner() {
                            let _ = report_line(&format!("reopen page-loaded {} ms", t.elapsed().as_millis()));
                        }
                    }
                }
                trace("main page loaded");
            }
        });
    }
    shared.main_loaded.store(false, Ordering::SeqCst);
    let page = format!("{}{start}", ui_state.unwrap_or_default());
    let window = main.initialization_script(format!("{}{BRIDGE}\n{runner}", top_frame_only(&page))).build()?;
    if !runner.is_empty() {
        keep_active_when_covered(&window);
    }
    shared.window.observe(&window);
    watch_miniaturize(app, &window);
    if restored.maximized {
        let _ = window.maximize();
    }
    trace(&format!("window {} {}x{} at {:?} maximized={} pid={}", if rebuilt { "rebuilt" } else { "restored" }, restored.width, restored.height, restored.position, restored.maximized, std::process::id()));
    let (w, handle, shared) = (window.clone(), app.clone(), shared.clone());
    window.on_window_event(move |ev| match ev {
        WindowEvent::Moved(_) => shared.window.changed(&w),
        // Minimize and restore arrive as resizes (window.onHidden).
        WindowEvent::Resized(_) => {
            shared.window.changed(&w);
            sync_main_hidden(&handle);
        }
        // Electron re-decides on nativeTheme 'updated' (the OS transparency preference
        // changed while running); Tauri has no such event, so it is re-read on focus.
        WindowEvent::Focused(true) => {
            sync_main_hidden(&handle);
            updater::on_foreground(&shared);
            if shared.glass_capable.load(Ordering::SeqCst) {
                let want = shared.prefs.guard().map_or(glass_setting, |p| p.vibrancy);
                let on = glass::should_use(glass::probe(), want);
                if on != shared.glass_active.load(Ordering::SeqCst) {
                    apply_glass(&handle, &shared, want);
                }
            }
        }
        // Electron's close handler: hide to the tray unless the user turned that off (then the
        // window exits, the daemon and its services keep running) or the desktop has none.
        WindowEvent::CloseRequested { api, .. } => {
            let close_to_tray = current_prefs(&shared).close_to_tray;
            match tray::on_close(close_to_tray, !close_to_tray || tray::has_host()) {
                tray::OnClose::Hide => {
                    api.prevent_close();
                    hide_main(&handle);
                }
                tray::OnClose::AskToQuit => {
                    api.prevent_close();
                    tray::ask_to_quit(&handle);
                }
                tray::OnClose::Exit => {
                    shared.window.flush();
                    handle.exit(0);
                }
            }
        }
        WindowEvent::Destroyed => forget_main(&shared),
        // A new display scale: the monochrome tray glyph has a size per scale (tray_icon.rs).
        WindowEvent::ScaleFactorChanged { .. } => tray_icon::apply(&handle),
        _ => {}
    });
    app_menu::apply_zoom(&window);
    Ok(window)
}

/// What the shell keeps per main window, dropped with it (an unload): its hidden state and, on
/// macOS, the miniaturize observers.
pub(crate) fn forget_main(shared: &Shared) {
    shared.hidden_sent.guard().remove("main");
    shared.main_loaded.store(false, Ordering::SeqCst);
    unwatch_miniaturize(shared);
}

/// The first show after an unload: build the window again (off the event thread: on Windows a
/// webview built inside a synchronous handler deadlocks the event loop, see open_log_window) on
/// `route`, else the route it was unloaded on, and show it.
fn recreate_main(app: &AppHandle, route: Option<String>) {
    let Some(shared) = app.try_state::<Arc<Shared>>().map(|s| s.inner().clone()) else { return };
    if let Some(r) = route.filter(|r| r.starts_with('/')) {
        *shared.unload.route_override.guard() = Some(r);
    }
    let in_flight = shared.recreating.swap(true, Ordering::SeqCst);
    match reopen_plan(in_flight, app.get_webview_window("main").is_some()) {
        Reopen::Wait => return,
        Reopen::ShowExisting => {
            // The callers check for the window first; a rebuild that finished between that check
            // and here already made it ("a webview with label main already
            // exists"). Show that one, on the route asked for.
            shared.recreating.store(false, Ordering::SeqCst);
            let route = shared.unload.route_override.guard().take();
            show_main(app);
            if let Some(r) = route {
                let _ = app.emit(EVENT, json!({ "type": "window.navigate", "data": r }));
            }
            return;
        }
        Reopen::Build => {}
    }
    *shared.unload.reopen_at.guard() = Some(std::time::Instant::now());
    trace("reopen requested");
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let kept = unload::take_kept(&shared.unload);
        let start = kept.script();
        shared.unload.ready.store(false, Ordering::SeqCst);
        // On a blocking thread: the waits between two tries would hold up the other async tasks.
        let (a, s) = (app.clone(), shared.clone());
        let built = tauri::async_runtime::spawn_blocking(move || {
            retry_webview_busy(WEBVIEW_TRIES, Duration::from_millis(1500), || create_main(&a, &s, &start, true), |e| {
                trace(&format!("main window: WebView2 busy, retrying: {e}"));
                if let Some(w) = a.get_webview_window("main") {
                    let _ = w.destroy();
                }
            })
        })
        .await
        .unwrap_or_else(Err);
        if let Some(t) = *shared.unload.reopen_at.guard() {
            trace(&format!("reopen built {} ms", t.elapsed().as_millis()));
            if under_runner() {
                let _ = report_line(&format!("reopen built {} ms", t.elapsed().as_millis()));
            }
        }
        if built.is_err() && app.get_webview_window("main").is_none() {
            // The next try opens where this one would have. Before the next one may start: it
            // could be asked for a newer route, which this one must not replace.
            unload::put_back(&shared.unload, kept);
        }
        shared.recreating.store(false, Ordering::SeqCst);
        match built {
            Ok(_) => {
                // Shown once the page has its content up (the bridge's shell_main_ready), so the
                // user never sees it fill in; at most READY_CAP after the build.
                let until = std::time::Instant::now() + READY_CAP;
                while !shared.unload.ready.load(Ordering::SeqCst) && std::time::Instant::now() < until {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                let ready = shared.unload.ready.load(Ordering::SeqCst);
                trace(&format!("reopen shown on {}", if ready { "page ready" } else { "the 400 ms cap" }));
                if under_runner() {
                    let _ = report_line(&format!("reopen shown on {}", if ready { "page ready" } else { "the 400 ms cap" }));
                }
                show_main(&app);
                if let Some(t) = *shared.unload.reopen_at.guard() {
                    trace(&format!("reopen visible {} ms", t.elapsed().as_millis()));
                    if under_runner() {
                        let _ = report_line(&format!("reopen visible {} ms", t.elapsed().as_millis()));
                    }
                }
            }
            // Belt and braces: another path made the window while this one was being built.
            Err(_) if app.get_webview_window("main").is_some() => show_main(&app),
            Err(e) => {
                let e = e.to_string();
                if webview2_transient(&e) {
                    tray::say_no_window(&app);
                }
                error_report::console_error(format!("EnvKit: could not open the window again: {e}"));
            }
        }
    });
}

/// What a request to build the main window again does.
#[derive(Debug, PartialEq, Eq)]
enum Reopen {
    /// A rebuild is already under way: it takes the route and shows the window.
    Wait,
    /// The window is there (a rebuild finished since the caller looked): show it.
    ShowExisting,
    /// Build it.
    Build,
}

fn reopen_plan(rebuild_in_flight: bool, window_exists: bool) -> Reopen {
    if rebuild_in_flight {
        Reopen::Wait
    } else if window_exists {
        Reopen::ShowExisting
    } else {
        Reopen::Build
    }
}

/// How long a rebuilt window may stay hidden waiting for its page's content (recreate_main).
const READY_CAP: Duration = Duration::from_millis(400);

/// Waits (up to 10 s) for a rebuilt main window's page to load and mount its listeners, so an
/// event sent for it (a notice's mailpit.open) is not lost.
async fn main_page_ready(shared: &Shared) {
    for _ in 0..100 {
        if shared.main_loaded.load(Ordering::SeqCst) && !shared.recreating.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(800)).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Electron's showMainWindow: un-minimize, show, focus (the tray, a second launch, the Dock).
pub(crate) fn show_main(app: &AppHandle) {
    // Unloaded after a long close-to-tray (unload.rs): build it again on the route it was on.
    let Some(w) = app.get_webview_window("main") else { return recreate_main(app, None) };
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    if let Some(shared) = app.try_state::<Arc<Shared>>() {
        shared.decided.store(true, Ordering::SeqCst);
        prefs::sync_dock(app, &current_prefs(&shared), true);
        unload::on_show(&shared);
    }
    set_hidden_state(app, "main", false);
    trace("shown");
    // For the scripted checks: where the window ended up, in logical pixels (a WM may move it).
    if std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
        let w = w.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(700)).await;
            let s = w.scale_factor().unwrap_or(1.0);
            if let (Ok(p), Ok(z)) = (w.outer_position(), w.inner_size()) {
                trace(&format!("geometry {},{} {}x{}", (f64::from(p.x) / s).round(), (f64::from(p.y) / s).round(), (f64::from(z.width) / s).round(), (f64::from(z.height) / s).round()));
            }
        });
    }
}

/// Close to the tray: the window hides (its state is saved first), the stack and the tray stay.
pub(crate) fn hide_main(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    if let Some(shared) = app.try_state::<Arc<Shared>>() {
        shared.window.flush();
        prefs::sync_dock(app, &current_prefs(&shared), false);
    }
    let _ = w.hide();
    set_hidden_state(app, "main", true);
    trace("hidden");
    // …and after a long hide, free the web view itself (Electron's watchHiddenWindow).
    unload::on_hide(app);
}

/// Electron's envkit:window:hidden (src/main/index.ts, sent on minimize, hide, restore and show):
/// tells a window's page whether it is out of sight, so the renderer's document.hidden gates
/// pause every poll (lib/window-hidden.ts) even where the webview itself keeps reporting
/// visible (background throttling off under the runner, a covered window). Sent on change only.
pub(crate) fn set_hidden_state(app: &AppHandle, label: &str, hidden: bool) {
    let Some(shared) = app.try_state::<Arc<Shared>>() else { return };
    let before = shared.hidden_sent.guard().insert(label.to_string(), hidden);
    if before == Some(hidden) {
        return;
    }
    let _ = app.emit(HIDDEN_EVENT, json!({ "label": label, "hidden": hidden }));
    trace(&format!("window-hidden {label} {hidden}"));
}

/// The main window after a resize or a focus change: minimized counts as hidden (Electron's
/// minimize / restore events).
fn sync_main_hidden(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    let hidden = !w.is_visible().unwrap_or(false) || w.is_minimized().unwrap_or(false);
    set_hidden_state(app, "main", hidden);
}

/// Test hook (and the bridge's first read): the hidden state last sent to the calling window.
#[tauri::command]
fn window_hidden(window: tauri::WebviewWindow, state: tauri::State<'_, Arc<Shared>>) -> Option<bool> {
    state.hidden_sent.guard().get(window.label()).copied()
}

/// The native theme and the background a window opens with for the app's theme (`light`,
/// `dark`, anything else = follow the system). The colours are Electron's --background tokens.
pub(crate) fn theme_colors(theme: &str) -> (Option<tauri::Theme>, tauri::window::Color) {
    match theme {
        "light" => (Some(tauri::Theme::Light), tauri::window::Color(0xee, 0xf4, 0xf8, 0xff)),
        "dark" => (Some(tauri::Theme::Dark), tauri::window::Color(0x06, 0x09, 0x0d, 0xff)),
        _ => (None, tauri::window::Color(0x06, 0x09, 0x0d, 0xff)),
    }
}

/// Electron's envkit:window:setTheme (nativeTheme.themeSource): every window's native theme
/// follows the app's (title bar, and the webview's prefers-color-scheme). `system` must reach
/// the window as "no theme" (follow the OS), never as a pinned one (theme.tsx tellMainTheme).
#[tauri::command]
fn window_set_theme(app: AppHandle, state: tauri::State<'_, Arc<Shared>>, theme: String) -> Result<(), String> {
    if !matches!(theme.as_str(), "light" | "dark" | "system") {
        return Err(format!("unknown theme {theme}"));
    }
    if *state.theme_source.guard() == theme {
        return Ok(());
    }
    *state.theme_source.guard() = theme.clone();
    let (native, _) = theme_colors(&theme);
    for w in app.webview_windows().values() {
        let _ = w.set_theme(native);
    }
    trace(&format!("theme {theme}"));
    Ok(())
}

/// Electron's applyWindowMaterial: re-decide the main window's material from the user's setting
/// and the OS preference, apply it when it changed, and tell the page (window.onVibrancy, which
/// toggles `html.vibrancy`). A window created opaque stays opaque (relaunch to change it).
fn apply_glass(app: &AppHandle, shared: &Shared, want: bool) -> bool {
    let Some(w) = app.get_webview_window("main") else { return false };
    let on = glass::should_use(glass::probe(), want) && shared.glass_capable.load(Ordering::SeqCst);
    if shared.glass_active.swap(on, Ordering::SeqCst) != on {
        glass::apply(&w, on);
        trace(&format!("glass {}", if on { "on" } else { "off" }));
    }
    let _ = app.emit(VIBRANCY_EVENT, json!({ "label": "main", "on": on }));
    on
}

/// Electron's envkit:window:getVibrancy: whether the window is glass now (the main window only;
/// the popover and log windows are always opaque).
#[tauri::command]
fn window_get_vibrancy(window: tauri::WebviewWindow, state: tauri::State<'_, Arc<Shared>>) -> bool {
    window.label() == "main" && state.glass_active.load(Ordering::SeqCst)
}

/// Electron's envkit:window:glassSupport: whether this machine can show the glass window at all.
#[tauri::command]
fn window_glass_support() -> Value {
    glass::support_json(glass::probe())
}

/// Electron's envkit:window:setVibrancy: the live toggle from Settings. Persisting is the
/// renderer's (settings.save → general.vibrancy); this re-applies the material and answers the
/// resulting state, so a Windows window created opaque answers false and the page offers the
/// relaunch.
#[tauri::command]
fn window_set_vibrancy(app: AppHandle, state: tauri::State<'_, Arc<Shared>>, on: bool) -> bool {
    apply_glass(&app, &state, on)
}

/// Electron's envkit:bootstrap:phase / envkit:bootstrap:done for the launch (engine-bridge.ts
/// bootstrapEngineOnLaunch). Here the launch is the shell's first connection to envkitd: `config`
/// while it connects (and starts the daemon), `finishing` once connected, then `ready` and done
/// (with the error when no daemon answered). When this launch started the daemon, the engine's
/// launch start runs in between (`launch.autostart`: orchestrator.ts bootstrapOnLaunch) and sends
/// `listed`, `{kind: starting | started, service}` and `finishing` itself (boot.phase events).
/// Each entry is kept so a page that subscribes later gets them too (shell_boot).
fn boot_send(app: &AppHandle, shared: &Shared, mut entry: Value) {
    let mut log = shared.boot.guard();
    entry["seq"] = json!(log.len());
    log.push(entry.clone());
    drop(log);
    trace(&format!("boot {entry}"));
    let _ = app.emit(BOOT_EVENT, entry);
}

/// A boot phase; none after the launch ended (a launch start owed to a daemon that answered only
/// after the launch gave up runs without a boot screen).
fn boot_phase(app: &AppHandle, shared: &Shared, phase: &str) {
    if boot_ended(shared) {
        return;
    }
    boot_send(app, shared, json!({ "phase": phase }));
}

/// Whether the launch already ended (boot_done).
fn boot_ended(shared: &Shared) -> bool {
    shared.boot.guard().iter().any(|e| e.get("done").is_some())
}

/// Once per launch: a second call (the launch start's event and its answer both end it) does nothing.
fn boot_done(app: &AppHandle, shared: &Shared, error: Option<String>) {
    if boot_ended(shared) {
        return;
    }
    boot_phase(app, shared, "ready");
    let payload = match error {
        Some(e) => json!({ "error": e }),
        None => Value::Null,
    };
    boot_send(app, shared, json!({ "done": payload }));
}

/// The boot entries sent so far ({seq, phase} or {seq, done}), oldest first.
#[tauri::command]
fn shell_boot(state: tauri::State<'_, Arc<Shared>>) -> Vec<Value> {
    state.boot.guard().clone()
}

/// Electron's navigateTo (tray shortcuts): show the window and send the route (envkit:nav,
/// window.onNavigate in the bridge).
pub(crate) fn navigate(app: &AppHandle, route: &str) {
    if app.get_webview_window("main").is_none() {
        // Rebuilt (first open after an unload): load straight onto the route (Electron's
        // navigateTo) — a route sent now would beat the new page's listener.
        return recreate_main(app, Some(route.to_string()));
    }
    show_main(app);
    let _ = app.emit(EVENT, json!({ "type": "window.navigate", "data": route }));
}

/// Tray → Quit: Electron's app.quit, whose before-quit stops every service
/// (shutdownEngineOnQuit). Here the daemon owns them: `daemon.stop` stops the services and the
/// daemon, then the window exits. Under the click-through runner it is recorded (`quit`).
pub(crate) fn quit(app: &AppHandle, shared: &Arc<Shared>) {
    if under_runner() {
        *shared.quits.guard() += 1;
        let _ = report_line("quit");
        return;
    }
    shared.window.flush();
    let (app, shared) = (app.clone(), shared.clone());
    tauri::async_runtime::spawn(async move {
        // A required update downloaded: installed on the way out (autoInstallOnAppQuit); that
        // already stopped the daemon.
        if updater::install_on_quit(&app, &shared).await {
            trace("quit (update installed)");
            app.exit(0);
            return;
        }
        let client = shared.client.guard().clone();
        if let Some(client) = client {
            let _ = tokio::time::timeout(Duration::from_secs(60), client.call("daemon.stop", Value::Null)).await;
        }
        trace("quit");
        app.exit(0);
    });
}

/// The Startup prefs after a (re)connection: the first time, show the window unless it starts
/// minimized and register/remove the login item to match (Electron, at launch); every time, the
/// Dock icon.
async fn load_prefs(app: &AppHandle, shared: &Shared, client: &Client) {
    let Ok(general) = client.call("settings.general", Value::Null).await else { return };
    let p = prefs::Prefs::from_general(&general);
    let first = shared.prefs.guard().replace(p).is_none();
    // The glass setting the window was created from was last launch's (glass.txt): keep the
    // cache in step and settle the material before the window shows.
    glass::remember_setting(shared.window.dir().as_deref(), p.vibrancy);
    apply_glass(app, shared, p.vibrancy);
    tray_icon::remember_style(shared.window.dir().as_deref(), p.tray_icon);
    tray_icon::apply(app);
    if first {
        // Electron registers the login item at launch only in a packaged app (a dev build's
        // path would be registered); the test runs (throwaway HOME) check it too.
        if !tauri::is_dev() || under_runner() || std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
            if let Err(e) = prefs::apply_login_item(app, p.launch_on_login) {
                error_report::console_error(format!("EnvKit: login item: {e}"));
            }
        }
        if !shared.decided.swap(true, Ordering::SeqCst) {
            // #227: the launch after "Restart & install" shows the window once, whatever Start
            // minimized says (the update dialog promises it comes back).
            let after_update = after_update::take(shared.window.dir().as_deref(), std::time::SystemTime::now());
            if after_update {
                trace("show after update");
            }
            if p.start_minimized && !after_update {
                prefs::sync_dock(app, &p, false);
                trace("start minimized");
            } else {
                show_main(app);
            }
        }
    }
    let visible = app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false));
    prefs::sync_dock(app, &p, visible);
}

/// Called by the bridge after settings.save (Electron's envkit:settings:save): re-read the
/// prefs, apply the Dock icon, and the login item when the patch sets launch_on_login.
#[tauri::command]
async fn shell_settings_saved(app: AppHandle, state: tauri::State<'_, Arc<Shared>>, general: Option<Value>) -> Result<(), String> {
    let client = state.client.guard().clone().ok_or("EnvKit engine (envkitd) is not connected")?;
    let g = client.call("settings.general", Value::Null).await.map_err(|e| e.message)?;
    let p = prefs::Prefs::from_general(&g);
    *state.prefs.guard() = Some(p);
    glass::remember_setting(state.window.dir().as_deref(), p.vibrancy);
    // Settings → General → Tray icon applies at once, no restart.
    tray_icon::remember_style(state.window.dir().as_deref(), p.tray_icon);
    tray_icon::apply(&app);
    let visible = app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false));
    prefs::sync_dock(&app, &p, visible);
    if let Some(want) = general.as_ref().and_then(|g| g.get("launch_on_login")).and_then(Value::as_bool) {
        prefs::apply_login_item(&app, want)?;
    }
    Ok(())
}

/// Test hook (ENVKIT_UI_REPORT only): the shell's own state (window, tray, prefs, login item).
#[tauri::command]
fn ui_shell(app: AppHandle, state: tauri::State<'_, Arc<Shared>>) -> Result<Value, String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    // The main window may be unloaded (unload.rs): then it is neither visible nor anything else.
    let w = app.get_webview_window("main");
    let p = *state.prefs.guard();
    let mut out = json!({
        "mainExists": w.is_some(),
        "visible": w.as_ref().is_some_and(|w| w.is_visible().unwrap_or(false)),
        "maximized": w.as_ref().is_some_and(|w| w.is_maximized().unwrap_or(false)),
        "minimized": w.as_ref().is_some_and(|w| w.is_minimized().unwrap_or(false)),
        "tray": app.tray_by_id("main").is_some(),
        "trayStatus": state.tray_status.guard().clone(),
        "trayIcon": tray_icon::shown(),
        "trayItems": tray::ITEMS.iter().map(|(id, label)| json!({ "id": id, "label": label })).collect::<Vec<_>>(),
        "quits": *state.quits.guard(),
        "restartsAsUser": *state.restarts_as_user.guard(),
        "popover": popover::visible(&app),
        "popoverExists": popover::exists(&app),
        "themeSource": state.theme_source.guard().clone(),
        "appIcon": app_icon::current(),
        "mainHidden": state.hidden_sent.guard().get("main").copied(),
        "popoverHidden": state.hidden_sent.guard().get(popover::LABEL).copied(),
        "loginItem": prefs::login_item_registered(&app),
        "dockVisible": prefs::dock_visible(),
        "prefs": p.map(|p| json!({ "start_minimized": p.start_minimized, "close_to_tray": p.close_to_tray, "launch_on_login": p.launch_on_login, "show_dock_icon": p.show_dock_icon, "vibrancy": p.vibrancy, "free_hidden_window": p.free_hidden_window, "tray_icon": p.tray_icon.as_str() })),
        "freeHiddenWindow": p.map(|p| p.free_hidden_window),
        "vibrancy": state.glass_active.load(Ordering::SeqCst),
        "glassCapable": state.glass_capable.load(Ordering::SeqCst),
        "glassSupport": glass::support_json(glass::probe()),
    });
    if let (Some(o), Value::Object(u)) = (out.as_object_mut(), unload::shell_json(&state)) {
        o.extend(u);
    }
    Ok(out)
}

/// Test hook (ENVKIT_UI_REPORT only): click a tray menu item (tray::ITEMS ids).
#[tauri::command]
fn ui_tray_click(app: AppHandle, id: String) -> Result<(), String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    if !tray::ITEMS.iter().any(|(i, _)| *i == id) {
        return Err(format!("no tray item {id}"));
    }
    tray::action(&app, &id);
    Ok(())
}

fn daemon_binary() -> PathBuf {
    if let Some(p) = std::env::var_os("ENVKIT_DAEMON") {
        return p.into();
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name(if cfg!(windows) { "envkitd.exe" } else { "envkitd" });
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from("envkitd")
}

/// Starts envkitd in its own process group with its log in the data dir, so it
/// outlives this window (the opposite of the Electron app, where the GUI owned nginx).
/// On Windows: no console window, and out of this window's console group.
/// Returns the child (to see an early exit) and where its log ended before it started.
fn spawn_daemon(data: &DataDir) -> std::io::Result<(std::process::Child, u64)> {
    data.ensure()?;
    envkit_core::base::process::keep_std_handles_private();
    let log = std::fs::OpenOptions::new().create(true).append(true).open(data.log_for("envkitd"))?;
    let from = log.metadata().map(|m| m.len()).unwrap_or(0);
    let mut cmd = envkit_core::base::process::std_command(daemon_binary());
    cmd.stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(windows)]
    {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        use std::os::windows::process::CommandExt;
        // Out of any job this window runs in, so closing it can't end the daemon; a job
        // that forbids breakaway refuses that, and then the daemon starts inside it.
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        if let Ok(child) = cmd.spawn() {
            return Ok((child, from));
        }
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    Ok((cmd.spawn()?, from))
}

/// Windows: a data folder outside the user's profile that other accounts on this PC can open
/// (`C:\ProgramData\envkit` inherits "Users: read, create files"; envkit-core data_dir_acl.rs).
/// A folder this user owns is closed right here, as the daemon does at its start. What is left
/// needs an administrator: the window says so and offers the repair through the elevated helper
/// (one UAC prompt), at most once a week when the answer is "Not now". Once per launch, off the
/// main thread; never under the click-through runner.
fn data_folder_access_check(app: &AppHandle, data: &DataDir) {
    #[cfg(windows)]
    {
        if under_runner() {
            return;
        }
        let (app, root) = (app.clone(), data.root().to_path_buf());
        std::thread::spawn(move || {
            use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
            let Some(why) = envkit_core::os::data_dir_acl::secure(&root) else { return };
            trace(&format!("data folder open to other accounts: {why}"));
            if !envkit_core::os::data_dir_acl::ask_due(&root, std::time::SystemTime::now()) {
                return;
            }
            // A whole drive (D:\): said, but no Repair button; the helper refuses it, and a
            // repair would change the rights of every file on the drive.
            if !envkit_core::os::data_dir_acl::repairable(&root) {
                app.dialog().message(why).title(IDENTITY.name).kind(MessageDialogKind::Warning).buttons(MessageDialogButtons::Ok).blocking_show();
                return;
            }
            let repair = app
                .dialog()
                .message(format!("{why}\n\nEnvKit can make the folder private to you, SYSTEM and Administrators. Windows will ask for an administrator's approval."))
                .title(IDENTITY.name)
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom("Repair".into(), "Not now".into()))
                .blocking_show();
            if !repair {
                return;
            }
            let result = envkit_core::os::system_windows::repair_data_dir(&root);
            match envkit_core::os::data_dir_acl::problem(&root) {
                None => trace("data folder made private"),
                Some(still) => {
                    let why = result.err().unwrap_or(still);
                    trace(&format!("data folder repair: {why}"));
                    app.dialog().message(format!("The data folder could not be made private: {why}")).title(IDENTITY.name).kind(MessageDialogKind::Error).blocking_show();
                }
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (app, data);
    }
}

/// Why no connection was made.
#[derive(Debug)]
enum ConnectError {
    /// Worth trying again: the daemon may still be starting, or an earlier one stopping.
    Retry(String),
    /// Trying again can't help, so the launch reports it at once. `repair`: the data folder is
    /// not writable, which the elevated helper can fix (Windows).
    Fatal { message: String, repair: bool },
}

impl ConnectError {
    fn message(&self) -> &str {
        match self {
            ConnectError::Retry(m) | ConnectError::Fatal { message: m, .. } => m,
        }
    }
}

/// The last non-empty line envkitd wrote to its log at byte `from` or later: its reason for
/// stopping (anyhow prints `Error: …`).
fn daemon_last_words(data: &DataDir, from: u64) -> String {
    let bytes = std::fs::read(data.log_for("envkitd")).unwrap_or_default();
    let start = usize::try_from(from).ok().filter(|f| *f <= bytes.len()).unwrap_or(0);
    let text = String::from_utf8_lossy(&bytes[start..]);
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).map(|l| l.trim_start_matches("Error: ").to_string()).unwrap_or_default()
}

/// A running daemon's answer to `version`, judged against this build's version and build id
/// (`own_build`, envkitd::BUILD_ID). Some(how to name it, or `unknown …` when it could not say)
/// when it is another build's: another version, or the same version with another build id when
/// both have one (a daemon from before build ids is judged by its version only). None when it is
/// this build's, or when it did not answer in time (`None` answer): a slow answer is no proof of
/// another build, and replacing the daemon stops every service.
fn other_build(own: &str, own_build: Option<&str>, answer: Option<Result<Value, envkitd::client::RpcError>>) -> Option<String> {
    match answer? {
        Ok(v) => {
            let their_build = v.get("build").and_then(Value::as_str);
            match v.get("version").and_then(Value::as_str) {
                Some(theirs) if theirs != own => Some(match their_build {
                    Some(b) => format!("{theirs} (build {b})"),
                    None => theirs.to_string(),
                }),
                Some(theirs) => match (own_build, their_build) {
                    (Some(mine), Some(b)) if mine != b => Some(format!("{theirs} (build {b})")),
                    _ => None,
                },
                None => Some("unknown (no version in its answer)".into()),
            }
        }
        Err(e) => Some(format!("unknown ({})", e.code)),
    }
}

/// This build, as the swap line in envkitd.log names it.
fn own_build_label() -> String {
    match envkitd::BUILD_ID {
        Some(b) => format!("{} (build {b})", envkit_core::VERSION),
        None => envkit_core::VERSION.to_string(),
    }
}

/// How long a replaced daemon gets to stop its services and end (the updater gives `daemon.stop`
/// the same minute; MySQL alone may wait 20 s for a clean shutdown).
const RETIRE_PATIENCE: Duration = Duration::from_secs(60);

/// A line in envkitd.log from the window (the daemon's own log, where a report looks first).
fn daemon_log_line(data: &DataDir, line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(data.log_for("envkitd")) {
        let _ = writeln!(f, "{} envkit window {}: {line}", envkit_core::services::installer::iso_now(), envkit_core::VERSION);
    }
}

/// Ends a daemon of another build that was already running for this data dir (a new build
/// dragged over the app while the old daemon kept running: the new window then drove the old
/// engine, whose updater offered the build already installed). Stopped as the
/// updater stops it before an install (`daemon.stop`: its services, then itself), then waited
/// for until its lock is free: its socket stops answering BEFORE its services are stopped.
async fn retire_daemon(data: &DataDir, client: Client, theirs: &str) -> Result<(), ConnectError> {
    let line = format!("envkitd {theirs} was running for {}; stopping it to start this build's ({})", data.root().display(), own_build_label());
    trace(&line);
    daemon_log_line(data, &line);
    // Answered at once (it only signals the daemon's shutdown); a dropped connection is fine.
    let _ = tokio::time::timeout(Duration::from_secs(10), client.call("daemon.stop", Value::Null)).await;
    drop(client);
    if envkitd::instance::wait_gone(data, RETIRE_PATIENCE).await {
        trace("previous envkitd stopped");
        return Ok(());
    }
    let why = format!("the previous envkitd ({theirs}) did not stop within {} s", RETIRE_PATIENCE.as_secs());
    daemon_log_line(data, &why);
    Err(ConnectError::Retry(why))
}

/// Stops the services and the daemon before something replaces or outlives this window (an
/// update's installer, the switch back, restart as user), and waits until the daemon is really
/// gone, up to `patience`. `daemon.stop` only signals the shutdown and answers at once; an
/// installer started right then force-ends envkitd.exe, and with it (kill-on-close job objects)
/// MariaDB/MySQL and PostgreSQL in the middle of their clean shutdown. While the hand-over lasts
/// the connection loop starts no new daemon (`Shared::handover`); a hand-over that fails calls
/// `handover_failed`. `snapshot`: what runs now is written down first, for that failure
/// (`snapshot_running`; false when the caller already did it, before it stopped the services
/// itself). True when the daemon is gone.
pub(crate) async fn stop_daemon_for_handover(shared: &Shared, client: &Client, patience: Duration, snapshot: bool) -> bool {
    shared.handover.store(true, Ordering::SeqCst);
    if snapshot {
        snapshot_running(client).await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(10), client.call("daemon.stop", Value::Null)).await;
    let data = DataDir::from_env();
    let gone = envkitd::instance::wait_gone(&data, patience).await;
    if gone {
        trace("envkitd stopped for the hand-over");
    } else {
        let why = format!("envkitd did not stop within {} s; the hand-over goes on", patience.as_secs());
        trace(&why);
        daemon_log_line(&data, &why);
    }
    gone
}

/// Before a hand-over stops the services: the daemon writes down which units run
/// (`handover.snapshot`, `<data>/run/restore-after-handover.json`), so a hand-over that fails
/// brings back exactly those. When it can't be written the restore falls back to the launch start.
pub(crate) async fn snapshot_running(client: &Client) {
    match tokio::time::timeout(Duration::from_secs(10), client.call("handover.snapshot", Value::Null)).await {
        Ok(Ok(r)) => trace(&format!("hand-over snapshot: {}", r["units"])),
        Ok(Err(e)) => trace(&format!("hand-over snapshot failed: {}", e.message)),
        Err(_) => trace("hand-over snapshot failed: no answer"),
    }
}

/// A failed hand-over whose daemon is still running (the switch back: `migration.unadopt` stopped
/// the services, not the daemon): the units of the snapshot start again on it.
pub(crate) async fn restore_running(client: &Client) {
    match client.call(RESTORE_OP, Value::Null).await {
        Ok(r) => trace(&format!("hand-over failed: restored {}", r["units"])),
        Err(e) => trace(&format!("hand-over failed: the restore did not run: {}", e.message)),
    }
}

/// A hand-over that stopped the daemon did not happen (the installer could not start, the UAC
/// prompt was declined): the connection loop starts a daemon again and owes it the restore of
/// what ran before (`handover.restore`). False when no hand-over had stopped the daemon.
pub(crate) fn handover_failed(shared: &Shared) -> bool {
    let stopped = shared.handover.swap(false, Ordering::SeqCst);
    if stopped {
        shared.restore_owed.store(true, Ordering::SeqCst);
        trace("hand-over failed: the services that ran are owed a start");
    }
    stopped
}

/// The connection to the daemon started after a failed hand-over: the first client that is not
/// `old`, waited for up to `patience`.
pub(crate) async fn client_after(shared: &Shared, old: Option<&Arc<Client>>, patience: Duration) -> Option<Arc<Client>> {
    let until = std::time::Instant::now() + patience;
    loop {
        let now = shared.client.guard().clone();
        if let Some(c) = now.filter(|c| old.is_none_or(|o| !Arc::ptr_eq(o, c))) {
            return Some(c);
        }
        if std::time::Instant::now() >= until {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// The launch's check of the daemon's build (connect), kept across its tries.
#[derive(Default)]
struct Swap {
    /// A connection was made this launch, or a replacement was tried: later ones keep whatever
    /// answers (a replacement there would stop the services in the middle of the window's life,
    /// and a daemon that did not end when asked would be asked again for ever).
    checked: bool,
    /// A daemon of another build was asked to stop and the launch start (its services back, as after
    /// an update's relaunch) has not run yet: it runs on whichever later try reaches the new
    /// daemon, even one after the launch reported a failed start.
    start_owed: bool,
    /// Time spent stopping the previous daemon: not counted against BOOT_PATIENCE (it alone may
    /// take RETIRE_PATIENCE, longer than the launch's patience).
    spent: Duration,
}

/// Whether a connection runs the launch start: the launch's first connection when it had to
/// start the daemon, or any connection once a daemon of another build was replaced and the
/// start was not run yet.
fn launch_start_due(first: bool, spawned: bool, start_owed: bool) -> bool {
    (first && spawned) || start_owed
}

const AUTOSTART_OP: &str = "launch.autostart";
const RESTORE_OP: &str = "handover.restore";
const RECOVER_OP: &str = "launch.recover";
/// A daemon that dies again this soon after its services came back is left with none running: one of
/// them may be what ends it.
const RECOVER_AGAIN: Duration = Duration::from_secs(120);

/// The start a connection runs, if any: after a hand-over that stopped the services and then
/// failed (`restore_owed`, `handover_failed`), exactly the services that ran before it
/// (`handover.restore`, whatever general.autostart says) on whichever connection comes next;
/// otherwise the launch start when it is due (`launch_start_due`); otherwise, for a daemon started
/// later in this window's life, what ran when the one before it died (`launch.recover`, which does
/// nothing after a daemon that ended as asked).
fn launch_start_op(first: bool, spawned: bool, start_owed: bool, restore_owed: bool) -> Option<&'static str> {
    if restore_owed {
        Some(RESTORE_OP)
    } else if launch_start_due(first, spawned, start_owed) {
        Some(AUTOSTART_OP)
    } else if spawned {
        Some(RECOVER_OP)
    } else {
        None
    }
}

/// A daemon a terminal command started while EnvKit was closed: to the window it is a new one.
fn on_demand(answer: &Option<Result<Value, envkitd::client::RpcError>>) -> bool {
    matches!(answer, Some(Ok(v)) if v["onDemand"] == true)
}

/// The connection, and whether this call had to start the daemon (none was answering, or only one
/// that a terminal command had started).
/// Until a first connection is made (`swap.checked`), a running daemon of another build
/// (`other_build`) is replaced with this build's (see `Swap`).
async fn connect(data: &DataDir, events: tokio::sync::mpsc::Sender<Value>, swap: &mut Swap) -> Result<(Client, bool), ConnectError> {
    match Client::connect(&data.socket(), Some(events.clone())).await {
        Ok(c) if swap.checked => {
            let answer = tokio::time::timeout(Duration::from_secs(5), c.call("version", Value::Null)).await.ok();
            return Ok((c, on_demand(&answer)));
        }
        Ok(c) => {
            let answer = tokio::time::timeout(Duration::from_secs(5), c.call("version", Value::Null)).await.ok();
            let for_a_command = on_demand(&answer);
            match other_build(envkit_core::VERSION, envkitd::BUILD_ID, answer) {
                None => {
                    swap.checked = true;
                    return Ok((c, for_a_command));
                }
                Some(theirs) => {
                    let t0 = std::time::Instant::now();
                    let retired = retire_daemon(data, c, &theirs).await;
                    swap.spent += t0.elapsed();
                    // Its services were told to stop either way: they are owed a start.
                    swap.start_owed = true;
                    if retired.is_err() {
                        // One try per launch: a daemon that doesn't end isn't asked again every
                        // minute; the next try takes whatever answers (or starts this build's
                        // once it is gone).
                        swap.checked = true;
                    }
                    retired?;
                }
            }
        }
        // The pipe is there but refuses this window: its daemon runs as administrator (or as
        // another user). A second daemon would only find the data folder locked.
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(5) => {
            return Err(ConnectError::Fatal {
                message: format!(
                    "EnvKit's engine for {} (envkitd.exe) is already running as administrator, so this window, which is not, can't connect to it. End envkitd.exe in Task Manager (or restart Windows), then open EnvKit again.",
                    data.root().display()
                ),
                repair: false,
            })
        }
        Err(_) => {}
    }
    // Said before a start that would fail on it (and whose log may not even open).
    if let Some((path, e)) = data.write_access_problem() {
        return Err(ConnectError::Fatal { message: envkit_core::base::paths::not_writable_message(data.root(), &path, &e), repair: true });
    }
    let (mut child, from) = spawn_daemon(data).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            ConnectError::Fatal { message: envkit_core::base::paths::not_writable_message(data.root(), data.root(), &e), repair: cfg!(windows) }
        } else {
            ConnectError::Retry(format!("could not start envkitd: {e}"))
        }
    })?;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Ok(c) = Client::connect(&data.socket(), Some(events.clone())).await {
            swap.checked = true;
            return Ok((c, true));
        }
        // It stopped: its own reason now, not "did not answer" 45 s later.
        if let Ok(Some(status)) = child.try_wait() {
            let why = daemon_last_words(data, from);
            if status.code() == Some(envkit_core::base::paths::EXIT_DATA_DIR_NOT_WRITABLE) {
                let message = if why.is_empty() { format!("EnvKit can't write to its data folder {}.", data.root().display()) } else { why };
                return Err(ConnectError::Fatal { message, repair: cfg!(windows) });
            }
            return Err(ConnectError::Retry(if why.is_empty() { format!("envkitd stopped ({status})") } else { format!("envkitd stopped: {why}") }));
        }
    }
    Err(ConnectError::Retry(format!("envkitd did not answer on {}", data.socket().display())))
}

/// The data folder made writable for this user through the elevated helper (one administrator
/// prompt). Windows only; never under the click-through runner.
async fn repair_data_dir(data: &DataDir) -> Result<(), String> {
    #[cfg(windows)]
    {
        if under_runner() {
            return Err("not under the test runner".into());
        }
        let root = data.root().to_path_buf();
        if !envkit_core::os::data_dir_acl::repairable(&root) {
            return Err(format!("{} is a whole drive, whose access rights EnvKit does not change", root.display()));
        }
        trace(&format!("data folder not writable: asking the helper to repair {}", root.display()));
        tauri::async_runtime::spawn_blocking(move || envkit_core::os::system_windows::repair_data_dir(&root).map(|_| ())).await.map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = data;
        Err("not on this OS".into())
    }
}

/// The launch error once the repair of the data folder didn't go through.
fn repair_failed(message: &str, why: &str) -> String {
    if envkit_core::os::elevated_wait::is_timeout(why) {
        return format!("{message} (The repair may still be running: {why} Then open EnvKit again.)");
    }
    format!("{message} (The repair did not run: {why}. Open EnvKit again to retry.)")
}

/// How long a launch keeps trying to reach envkitd before it reports a failed start.
const BOOT_PATIENCE: Duration = Duration::from_secs(45);

/// The launch's patience once `spent` went into stopping a daemon of another build: that time is
/// added, up to one full retirement (its `daemon.stop` call and RETIRE_PATIENCE), so a daemon
/// that never stops can't keep the launch waiting for ever.
fn boot_patience(spent: Duration) -> Duration {
    BOOT_PATIENCE + spent.min(RETIRE_PATIENCE + Duration::from_secs(10))
}
/// When this window process started its launch.
static LAUNCHED: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);

/// Whether a call refused for want of a connection should be asked again by the page (the bridge's
/// invokeOp) instead of failing: the launch has not reported a failed start, and either its first
/// connection is still being made or the launch is young. The second case is an update's
/// relaunch that reached the PREVIOUS daemon in its last second: the launch is "done", that
/// connection drops, and the new daemon answers some seconds later.
fn connecting(boot: &[Value], since_launch: Duration) -> bool {
    let done = boot.iter().find_map(|e| e.get("done"));
    match done {
        Some(payload) if !payload.is_null() => false,
        Some(_) => since_launch < BOOT_PATIENCE,
        None => true,
    }
}

/// Keeps one subscribed connection; reconnects (and restarts the daemon) if it drops.
async fn connection_loop(app: AppHandle, shared: Arc<Shared>) {
    let data = DataDir::from_env();
    // The launch's boot phases go out for the first connection only (Electron: once per launch).
    let mut first = true;
    // An update's relaunch can find the previous daemon still stopping its services (seen:
    // 8 s), and the new one answers only after that: the launch keeps retrying this long
    // before it reports a failed start (it showed "EnvKit failed to start" with the daemon
    // up 3 s later).
    let started = *LAUNCHED;
    let mut repair_asked = false;
    let mut access_checked = false;
    // The daemon's build check and a launch start it owes (connect, Swap).
    let mut swap = Swap::default();
    let mut recovered: Option<std::time::Instant> = None;
    trace(&format!("shell {}", own_build_label()));
    boot_phase(&app, &shared, "config");
    loop {
        // A hand-over is stopping the daemon (stop_daemon_for_handover): no reconnect, and above
        // all no new daemon, until it either took this window with it or failed.
        while shared.handover.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        match connect(&data, tx, &mut swap).await {
            Ok((client, spawned)) => {
                let client = Arc::new(client);
                // The SSH section's ops answer only on the window's own connection.
                ssh::hello(&client, &data).await;
                let subscribed = client.subscribe().await;
                // The launch start (Electron's bootstrapOnLaunch: installed services, when
                // general.autostart is on): only when THIS launch started the daemon, or replaced
                // one of another build (`swap.start_owed`, also on a try after the launch gave
                // up). A daemon that was already running keeps its services as they are; one
                // restarted later in this window's life, because the last one died, starts what
                // ran then (`launch.recover`). After a failed hand-over
                // (`shared.restore_owed`) the services that ran before it come back instead
                // (`handover.restore`). ENVKIT_SKIP_AUTOSTART=1 as in Electron.
                let start_op = launch_start_op(first, spawned, swap.start_owed, shared.restore_owed.load(Ordering::SeqCst))
                    .filter(|op| *op != RECOVER_OP || recovered.is_none_or(|t| t.elapsed() >= RECOVER_AGAIN))
                    .filter(|_| subscribed.is_ok() && std::env::var("ENVKIT_SKIP_AUTOSTART").as_deref() != Ok("1"));
                if start_op == Some(RECOVER_OP) {
                    recovered = Some(std::time::Instant::now());
                }
                let autostart = start_op.is_some();
                if autostart {
                    swap.start_owed = false;
                    shared.restore_owed.store(false, Ordering::SeqCst);
                }
                if first {
                    first = false;
                    if !autostart {
                        // Why nothing is started at this launch, where a report looks first (#275).
                        daemon_log_line(&data, if spawned { "the launch start is not run (ENVKIT_SKIP_AUTOSTART, or no event stream)" } else { "envkitd was already running: the launch start is not run, its services stay as they are" });
                    }
                    match &subscribed {
                        Ok(_) if autostart => {}
                        Ok(_) => boot_phase(&app, &shared, "finishing"),
                        Err(e) => boot_done(&app, &shared, Some(e.message.clone())),
                    }
                }
                if subscribed.is_ok() {
                    *shared.client.guard() = Some(client.clone());
                    let _ = app.emit(EVENT, json!({ "type": "connected" }));
                    // A classic install is taken over before the login item is synced from
                    // general.launch_on_login (load_prefs), so one launch does both.
                    switch::first_start(&client).await;
                    load_prefs(&app, &shared, &client).await;
                    updater::start(&app, &shared);
                    if !access_checked {
                        access_checked = true;
                        data_folder_access_check(&app, &data);
                    }
                    if let Some(start_op) = start_op {
                        // Not waited for here: its phases arrive as events on this connection
                        // (boot.phase, then boot.done), forwarded by the loop below.
                        let (app, shared, client) = (app.clone(), shared.clone(), client.clone());
                        tauri::async_runtime::spawn(async move {
                            match client.call(start_op, Value::Null).await {
                                // Another client ran it first: nothing more comes.
                                Ok(r) if r["ran"] != json!(true) => {
                                    boot_phase(&app, &shared, "finishing");
                                    boot_done(&app, &shared, None);
                                }
                                Ok(_) => {}
                                Err(e) => boot_done(&app, &shared, Some(e.message)),
                            }
                        });
                    } else if shared.boot.guard().last().is_some_and(|e| e["phase"] == "finishing") {
                        boot_done(&app, &shared, None);
                    }
                    tray::refresh_soon(&app, &shared);
                    while let Some(ev) = rx.recv().await {
                        if ev["type"] == "boot.phase" {
                            // Not after the launch already ended (a start owed to a daemon that
                            // answered only after the launch gave up).
                            if autostart && !boot_ended(&shared) {
                                boot_send(&app, &shared, json!({ "phase": ev["data"] }));
                            }
                            continue;
                        }
                        if ev["type"] == "boot.done" {
                            if autostart {
                                boot_done(&app, &shared, None);
                            }
                            continue;
                        }
                        if ev["type"] == "mailpit.new" {
                            mail_notice(&app, &shared, &ev["data"]);
                        }
                        // The page shows it as a toast; this one is for a user who is not looking.
                        if ev["type"] == "app.warning" && ev["data"]["source"] == "backup" {
                            // Without a tray its texts are read from a file.
                            let (of, warning) = (app.clone(), ev["data"].clone());
                            if let Ok(Some(notice)) = tokio::task::spawn_blocking(move || tray::backup_notice(&of, &warning)).await {
                                os_notice::raise(&app, &shared, true, notice);
                            }
                        }
                        if let Some(notice) = envkit_core::extensions::notice(&ev) {
                            os_notice::raise(&app, &shared, true, notice);
                        }
                        if ev["type"] == "service" {
                            tray::refresh_soon(&app, &shared);
                        }
                        // MCP open_app: show and focus the window (showMainWindow); the page
                        // itself opens in the bridge (window.onNavigate).
                        if ev["type"] == "app.open" {
                            match ev["data"]["route"].as_str().filter(|_| app.get_webview_window("main").is_none()) {
                                Some(route) => navigate(&app, route),
                                None => show_main(&app),
                            }
                        }
                        if ev["type"] == "update.status" {
                            updater::on_status(&shared, &ev["data"]);
                        }
                        let _ = app.emit(EVENT, ev);
                    }
                }
                *shared.client.guard() = None;
                tray::disconnected(&app, &shared);
                let _ = app.emit(EVENT, json!({ "type": "disconnected" }));
            }
            Err(mut e) => {
                // A data folder the classic EnvKit created as administrator: repaired through the
                // helper (an administrator prompt), once per launch, then tried again at once.
                if let ConnectError::Fatal { repair: true, message } = &e {
                    if !repair_asked {
                        repair_asked = true;
                        match repair_data_dir(&data).await {
                            Ok(()) => continue,
                            Err(why) => {
                                trace(&format!("data folder repair: {why}"));
                                e = ConnectError::Fatal { message: repair_failed(message, &why), repair: true };
                            }
                        }
                    }
                }
                let fatal = matches!(e, ConnectError::Fatal { .. });
                if first && !fatal && started.elapsed() < boot_patience(swap.spent) {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
                if first {
                    first = false;
                    boot_done(&app, &shared, Some(e.message().to_string()));
                }
                let _ = app.emit(EVENT, json!({ "type": "disconnected", "data": e.message() }));
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Electron's mailpit-notify.ts: a new message raises a desktop notice (title = sender,
/// body = subject) when the user wants them (`notify`, the Mailpit page's bell) and is not
/// already looking at EnvKit (main window visible and focused). Its click shows and focuses the
/// window and sends mailpit.open {id}, which opens the message on the Mailpit page.
/// Under the click-through runner the notice is recorded (and reported as `notice <from> —
/// <subject>`) instead of shown; a plan clicks it through ui_notice_click. See os_notice.rs.
fn mail_notice(app: &AppHandle, shared: &Shared, data: &Value) {
    let (Some(id), Some(from), Some(subject)) = (data["id"].as_str(), data["from"].as_str(), data["subject"].as_str()) else { return };
    let wants = data["notify"] == Value::Bool(true);
    os_notice::raise(app, shared, wants, json!({ "id": id, "title": from, "body": subject }));
}

/// The click on a notice: Electron's n.on('click') (restore, show, focus, mailpit:open), or the
/// operation the notice names (envkit-core extensions.rs).
async fn notice_clicked(app: &AppHandle, shared: &Shared, notice: &Value) -> Result<(), String> {
    if let Some(route) = notice["route"].as_str() {
        // A page that is still loading doesn't listen yet; one that is gone is loaded onto the route.
        if app.get_webview_window("main").is_some() && !shared.main_loaded.load(Ordering::SeqCst) {
            show_main(app);
            main_page_ready(shared).await;
        }
        navigate(app, route);
        return Ok(());
    }
    // Right after launch the page is still loading; a rebuilt window starts over.
    let loading = app.get_webview_window("main").is_none() || !shared.main_loaded.load(Ordering::SeqCst);
    show_main(app);
    // It must be listening before mailpit.open goes out to every window.
    if loading {
        main_page_ready(shared).await;
    }
    let client = shared.client.guard().clone().ok_or("EnvKit engine (envkitd) is not connected")?;
    let (op, params) = match notice["open"]["op"].as_str() {
        Some(op) => (op, notice["open"]["params"].clone()),
        None => ("mailpit.open", json!({ "id": notice["id"] })),
    };
    client.call(op, params).await.map(|_| ()).map_err(|e| e.message)
}

/// Test hook (ENVKIT_UI_REPORT only): the notices raised so far, oldest first.
#[tauri::command]
fn ui_notices(state: tauri::State<'_, Arc<Shared>>) -> Result<Vec<Value>, String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    Ok(state.notices.guard().clone())
}

/// Test hook (ENVKIT_UI_REPORT only): click notice `index` (from ui_notices).
#[tauri::command]
async fn ui_notice_click(app: AppHandle, state: tauri::State<'_, Arc<Shared>>, index: usize) -> Result<(), String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    let notice = state.notices.guard().get(index).cloned().ok_or("no such notice")?;
    notice_clicked(&app, &state, &notice).await
}

/// Test hook (ENVKIT_UI_REPORT only): hide (`hide`) or show and focus (`show`) the main window,
/// so a plan can stand for a user who is not looking at EnvKit.
#[tauri::command]
fn ui_main_window(app: AppHandle, action: String) -> Result<(), String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    match action.as_str() {
        "hide" => hide_main(&app),
        "show" => show_main(&app),
        _ => return Err(format!("unknown action {action}")),
    }
    Ok(())
}

/// Electron's envkit:window:relaunch (quit, then start again). The engine is its own process
/// here and keeps running when the window restarts, so it is stopped first only when the data
/// folder changed (Settings → Move data directory / Use existing): the new window then starts a
/// daemon on the new folder. Under the click-through runner the call is recorded and reported
/// (`relaunch`) instead, so the plan goes on.
#[tauri::command]
async fn window_relaunch(app: AppHandle, state: tauri::State<'_, Arc<Shared>>) -> Result<(), String> {
    if envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").is_some() {
        *state.relaunches.guard() += 1;
        return report_line("relaunch");
    }
    relaunch(&app, &state).await
}

async fn relaunch(app: &AppHandle, shared: &Shared) -> Result<(), String> {
    let running = shared.client.guard().clone();
    if let Some(client) = running {
        let moved = client.call("settings.paths", Value::Null).await.ok().and_then(|p| p["dataDir"].as_str().map(PathBuf::from)).is_some_and(|d| d != DataDir::from_env().root());
        if moved {
            let _ = client.call("daemon.stop", Value::Null).await;
        }
    }
    restart_window_process(app, shared)
}

/// Starts this window again as a new process and exits. The new one first waits for this one
/// to be gone (ENVKIT_RELAUNCH_WAIT, see main), so it doesn't hand itself to the old instance's
/// single-instance lock and exit (Electron's app.relaunch + app.quit).
fn restart_window_process(app: &AppHandle, shared: &Shared) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    shared.window.flush();
    envkit_core::base::process::outliving_command(exe)
        .args(std::env::args_os().skip(1))
        .env(RELAUNCH_WAIT, std::process::id().to_string())
        // The test hook relaunches once, not in a loop.
        .env_remove("ENVKIT_SHELL_TEST_RELAUNCH")
        .spawn()
        .map_err(|e| format!("could not start EnvKit again: {e}"))?;
    trace("relaunch");
    app.exit(0);
    Ok(())
}

pub(crate) const RELAUNCH_WAIT: &str = "ENVKIT_RELAUNCH_WAIT";

/// A relaunched window: wait (up to 15 s) for the process that started it to exit.
fn wait_for_previous_instance() {
    let Some(pid) = std::env::var(RELAUNCH_WAIT).ok().and_then(|p| p.parse::<u32>().ok()) else { return };
    // Not passed on to the daemon or a later relaunch (each sets its own).
    std::env::remove_var(RELAUNCH_WAIT);
    let platform = envkit_platform::current();
    for _ in 0..150 {
        if !platform.is_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Electron's restartAsUserCommand (src/main/elevation-policy.ts): wait for the elevated process
/// to exit, then start the app through the desktop shell (explorer.exe), which runs it as the
/// signed-in user without elevation.
pub(crate) fn restart_as_user_command(exe: &str, pid: u32, timeout_sec: u32) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let quoted = format!("\"{}\"", exe.replace('"', ""));
    format!(
        "Wait-Process -Id {pid} -Timeout {timeout_sec} -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500; Start-Process -FilePath (Join-Path $env:SystemRoot 'explorer.exe') -ArgumentList {}",
        q(&quoted)
    )
}

/// Electron's envkit:elevation:restartAsUser (src/main/index.ts): an elevated Windows window
/// restarts as the normal user. The daemon was started by the elevated window and runs elevated
/// too, so it is stopped first (Electron's quit stops every service); the new window starts a
/// daemon as the user. Anywhere else (not Windows, not elevated, a dev build) it is a relaunch.
/// Under the click-through runner it is recorded and reported (`restart-as-user`).
#[tauri::command]
async fn elevation_restart_as_user(app: AppHandle, state: tauri::State<'_, Arc<Shared>>) -> Result<(), String> {
    if under_runner() {
        *state.restarts_as_user.guard() += 1;
        return report_line("restart-as-user");
    }
    let client = state.client.guard().clone();
    let elevated = match &client {
        Some(c) => c.call("elevation.status", Value::Null).await.ok().is_some_and(|s| s["elevated"] == Value::Bool(true)),
        None => false,
    };
    if !cfg!(windows) || !elevated || tauri::is_dev() {
        return relaunch(&app, &state).await;
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Waited for: the elevated daemon must be gone (its lock free) before the user's window
    // starts its own, and the loop must not start another elevated one meanwhile.
    if let Some(c) = &client {
        stop_daemon_for_handover(&state, c, RETIRE_PATIENCE, true).await;
    }
    state.window.flush();
    let mut cmd = envkit_core::base::process::std_command("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &restart_as_user_command(&exe.to_string_lossy(), std::process::id(), 120)]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }
    if let Err(e) = cmd.spawn() {
        // The window stays: the services that ran come back with the daemon the loop starts again.
        handover_failed(&state);
        return Err(format!("could not restart EnvKit as your user: {e}"));
    }
    trace("restart-as-user");
    app.exit(0);
    Ok(())
}

/// Electron's envkit:tray:open: close the popover, show the window on that page.
#[tauri::command]
fn tray_open(app: AppHandle, route: Option<String>) {
    popover::hide(&app);
    let route = route.filter(|r| r.starts_with('/')).unwrap_or_else(|| "/".into());
    navigate(&app, &route);
}

/// tray.setLabels: the tray menu's texts in the page's language (tray.rs, #223).
#[tauri::command]
fn tray_set_labels(app: AppHandle, labels: Value) {
    tray::set_labels(&app, &labels);
}

/// Electron's envkit:tray:hide.
#[tauri::command]
fn tray_hide(app: AppHandle) {
    popover::hide(&app);
}

/// Electron's envkit:tray:quit (app.quit): as Tray → Quit (recorded under the runner).
#[tauri::command]
fn tray_quit(app: AppHandle, state: tauri::State<'_, Arc<Shared>>) {
    popover::hide(&app);
    quit(&app, &state);
}

/// Test hook (ENVKIT_UI_REPORT only): open (as a click on the icon would), hide or toggle the
/// tray popover.
#[tauri::command]
fn ui_popover(app: AppHandle, action: String) -> Result<(), String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    match action.as_str() {
        "open" if !popover::visible(&app) => popover::toggle(&app, None),
        "open" => {}
        "hide" => popover::hide(&app),
        "toggle" => popover::toggle(&app, None),
        _ => return Err(format!("unknown action {action}")),
    }
    Ok(())
}

/// Test hook (ENVKIT_UI_REPORT only): a native file drop on the main window, as the webview
/// reports it (Tauri's tauri://drag-drop with the paths and the position in physical pixels).
#[tauri::command]
fn ui_drop(app: AppHandle, paths: Vec<String>, x: f64, y: f64) -> Result<(), String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    app.emit_to("main", "tauri://drag-drop", json!({ "paths": paths, "position": { "x": x, "y": y } })).map_err(|e| e.to_string())
}

/// Electron's envkit:window:reload: the calling window reloads from the shell (the error
/// screen's Reload, the stale-chunk auto-reload). Under the click-through runner it is reported
/// (`reload`) instead, so the plan's page stays.
/// A plan arms one real reload first (ui_arm_reload), to check what the page keeps across it.
#[tauri::command]
fn window_reload(window: tauri::WebviewWindow, state: tauri::State<'_, Arc<Shared>>) -> Result<(), String> {
    if envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").is_some() {
        report_line("reload")?;
        if !state.reload_armed.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
    }
    window.reload().map_err(|e| e.to_string())
}

/// Test hook (ENVKIT_UI_REPORT only): the next window.reload really reloads (see window_reload).
#[tauri::command]
fn ui_arm_reload(state: tauri::State<'_, Arc<Shared>>) -> Result<(), String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    state.reload_armed.store(true, Ordering::SeqCst);
    Ok(())
}

/// Test hook (ENVKIT_UI_REPORT only): how many times window.relaunch was called.
#[tauri::command]
fn ui_relaunches(state: tauri::State<'_, Arc<Shared>>) -> Result<u32, String> {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    Ok(*state.relaunches.guard())
}

/// Test hook (ENVKIT_UI_REPORT only): a text file next to the report (the run's throwaway
/// folder), so a plan can check what an action wrote outside the window (the data-dir pointer).
#[tauri::command]
fn ui_read_file(path: String) -> Result<Option<String>, String> {
    let report = PathBuf::from(envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?);
    let base = report.parent().ok_or("no report folder")?;
    let p = PathBuf::from(&path);
    if !p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) || !p.starts_with(base) {
        return Err(format!("{path} is outside {}", base.display()));
    }
    Ok(std::fs::read_to_string(p).ok())
}

#[tauri::command]
async fn envkit_op(state: tauri::State<'_, Arc<Shared>>, name: String, params: Option<Value>) -> Result<Value, Value> {
    let client = state.client.guard().clone();
    let Some(client) = client else {
        // `connecting`: the bridge asks again instead of failing the page's first calls (an
        // update's relaunch waits for the previous daemon to stop: "EnvKit failed to start" with
        // a healthy daemon).
        let ask_again = connecting(&state.boot.guard(), LAUNCHED.elapsed());
        return Err(json!({ "code": "DISCONNECTED", "message": "EnvKit engine (envkitd) is not connected", "connecting": ask_again }));
    };
    let mut params = params.unwrap_or(Value::Null);
    // The Monitor page counts the window and its web view's helper processes under "EnvKit app"
    // (Electron passes app.getAppMetrics()); the daemon finds the helpers from this pid.
    if name == "monitor.processes" || name == "monitor.endProcess" {
        if !params.is_object() {
            params = json!({});
        }
        params["shell"] = json!(std::process::id());
    }
    client.call(&name, params).await.map_err(|e| json!(e))
}

/// "Download the latest version" (Dashboard's "EnvKit failed to start", Settings → Updates while
/// the engine is down): the window finds the newest release of this app for this platform
/// itself, with no envkitd (envkit-core manual_download.rs), and opens it in the browser. Offline
/// or rate-limited it opens the releases page. Never `/releases/latest` (classic).
#[tauri::command]
async fn open_latest_download() -> Result<Value, String> {
    let found = tauri::async_runtime::spawn_blocking(envkit_core::app::manual_download::find).await.unwrap_or_else(|_| envkit_core::app::manual_download::Found {
        url: envkit_core::app::manual_download::RELEASES_PAGE.to_string(),
        version: None,
        direct: false,
    });
    open_external(found.url.clone())?;
    Ok(found.to_json())
}

/// The clipboard's text, for the SSH terminal's paste. The webview can't read it itself:
/// WebView2 answers navigator.clipboard.readText() with "Read permission denied".
#[tauri::command]
fn clipboard_read_text() -> Result<String, String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).map_err(|e| e.to_string())
}

/// A screenshot on the clipboard, for the SSH terminal's paste: saved as a PNG under the temp
/// folder so the terminal can upload it to the server and paste its path (AI CLIs such as Claude
/// Code, Codex and Gemini take an image by path). None when the clipboard holds no image.
#[tauri::command]
fn clipboard_save_image() -> Result<Option<String>, String> {
    let img = match arboard::Clipboard::new().and_then(|mut c| c.get_image()) {
        Ok(img) => img,
        Err(arboard::Error::ContentNotAvailable) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let dir = std::env::temp_dir().join("envkit-paste");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Earlier pastes: a day is plenty for the upload that needed them.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(86_400));
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let path = dir.join(format!("envkit-paste-{stamp}.png"));
    let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width as u32, img.height as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&img.bytes).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

// Off the main thread: finding the chosen browser runs reg.exe on Windows.
#[tauri::command(async)]
fn open_external(url: String) -> Result<(), String> {
    // Besides http(s), only Windows Security's App & browser control page: the button on a
    // "Windows blocked php.exe (Smart App Control …)" error.
    let os_page = cfg!(windows) && url == "windowsdefender://appbrowser";
    if !(url.starts_with("https://") || url.starts_with("http://") || os_page) {
        return Err("only http(s) links can be opened".into());
    }
    // Test hook: ENVKIT_URL_OPENER gets the URL instead of the system browser.
    if let Some(test) = envkit_core::base::seams::var_os("ENVKIT_URL_OPENER") {
        let mut cmd = envkit_core::base::process::std_command(test);
        cmd.arg(&url);
        // A .cmd recorder started from this GUI process would get its own console window, which
        // takes the foreground from the page (the clipboard then refuses: "Document is not
        // focused"). The system opener (rundll32) has no console, so neither does the hook.
        return cmd.spawn().map(|_| ()).map_err(|e| e.to_string());
    }
    // Settings → Startup → Browser; not set or no longer installed: the system default below.
    if envkit_core::os::browser::open_in_chosen(&DataDir::from_env().config_file(), &url) {
        return Ok(());
    }
    #[cfg(windows)]
    let opener = envkit_core::base::process::std_command("rundll32").args(["url.dll,FileProtocolHandler", &url]).spawn();
    #[cfg(target_os = "macos")]
    let opener = envkit_core::base::process::std_command("open").arg(&url).spawn();
    #[cfg(not(any(windows, target_os = "macos")))]
    let opener = envkit_core::base::process::std_command("xdg-open").arg(&url).spawn();
    opener.map(|_| ()).map_err(|e| e.to_string())
}

/// Test hook for the page click-through runner: appends one line to
/// ENVKIT_UI_REPORT. `done ok` / `done fail ...` ends the app with exit code 0 / 1.
/// Without ENVKIT_UI_REPORT it refuses, so a normal window can't write anywhere.
/// Electron's openLogWindow: one window per log (focused when already open), log.html with the
/// bridge; the log id, label and theme go in the query string log.tsx reads.
/// Async on purpose: on Windows, building a webview window inside a synchronous command
/// deadlocks the event loop (the window froze at Dashboard → Open log).
#[tauri::command]
async fn open_log_window(app: AppHandle, id: String, label: String, theme: Option<String>) -> Result<(), String> {
    let key: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let win = format!("log-{key}");
    if let Some(w) = app.get_webview_window(&win) {
        let _ = w.unminimize();
        return w.set_focus().map_err(|e| e.to_string());
    }
    let theme = if theme.as_deref() == Some("light") { "light" } else { "dark" };
    let query = json!({ "id": id, "label": label, "theme": theme });
    let init = format!("history.replaceState(null, '', location.pathname + '?' + new URLSearchParams({query}).toString());\n{BRIDGE}");
    // The window takes the app's theme, not the system's: a dark app on a light Mac got a white
    // native title bar over a dark page (Electron has the same gap). The background is Electron's
    // (log-window.ts, the --background tokens) so nothing flashes before the page paints.
    let (native, bg) = if theme == "light" { (tauri::Theme::Light, tauri::window::Color(0xee, 0xf4, 0xf8, 0xff)) } else { (tauri::Theme::Dark, tauri::window::Color(0x06, 0x09, 0x0d, 0xff)) };
    let builder = isolated(&app, WebviewWindowBuilder::new(&app, win, WebviewUrl::App("log.html".into())))
        .title(if label.is_empty() { "Log" } else { label.as_str() })
        .theme(Some(native))
        .background_color(bg)
        .inner_size(900.0, 560.0)
        .initialization_script(init);
    // macOS: the page's header is the title bar (log.tsx), as in the main window and Electron's
    // log window (hiddenInset, lights at 14/12): the label shows once, not in a native bar too.
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(14.0, TRAFFIC_LIGHT_Y));
    builder
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Where the webviews keep their storage (localStorage, IndexedDB, cookies), when it must not be
/// the user's: ENVKIT_WEBVIEW_DATA_DIR, else, under the click-through runner, `<data dir>/webview`
/// (the run's throwaway data folder). None = the platform default (a normal window).
fn webview_data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ENVKIT_WEBVIEW_DATA_DIR").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    // The dev sandbox: never the installed app's WebView2 profile (localStorage, onboarding).
    if envkit_core::base::seams::dev_sandbox() {
        return Some(DataDir::from_env().root().join("webview"));
    }
    (envkit_core::base::seams::var_os("ENVKIT_UI_SCRIPT").is_some() && envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").is_some()).then(|| DataDir::from_env().root().join("webview"))
}

/// A window whose storage belongs to this run only. WKWebView (macOS) keeps a persistent store
/// in the real ~/Library/WebKit/<app> whatever HOME says, and wry's data_directory does not move
/// it: there the store is in memory (incognito = a non-persistent WKWebsiteDataStore, kept for
/// the life of the process, so a reload keeps it). WebView2 and WebKitGTK use the folder, and
/// must not be incognito: on Linux wry gives every incognito webview its own ephemeral WebKit
/// context, while Tauri registers the tauri:// scheme only for the first webview of a data
/// folder, so a second window (the tray popover, a pop-out log) showed "The URL can't be shown".
///
/// macOS: every window also runs at the display's refresh rate (refresh_rate.rs), as Electron's do.
pub(crate) fn isolated<'a, R: tauri::Runtime, M: Manager<R>>(m: &M, b: WebviewWindowBuilder<'a, R, M>) -> WebviewWindowBuilder<'a, R, M> {
    let b = b.devtools(devtools_allowed());
    let dir = webview_data_dir();
    #[cfg(target_os = "macos")]
    let b = match refresh_rate::configuration_for(m.app_handle(), dir.is_some()) {
        Some(config) => b.with_webview_configuration(config),
        None => b,
    };
    #[cfg(not(target_os = "macos"))]
    let _ = m;
    match dir {
        Some(dir) => b.incognito(cfg!(target_os = "macos")).data_directory(dir),
        None => b,
    }
}

/// The web inspector (Inspect Element, F12, Cmd+Option+I) is off in every window: users get the
/// app's own context menu. A developer turns it on in a debug build with ENVKIT_DEVTOOLS=1; a
/// release build never has it (Tauri's `devtools` feature is not enabled).
pub(crate) fn devtools_allowed() -> bool {
    cfg!(debug_assertions) && std::env::var_os("ENVKIT_DEVTOOLS").is_some_and(|v| v == "1")
}

/// Wraps an init script so it runs in the top frame only. WebView2 adds init scripts to every
/// frame whatever Tauri's main-frame flag says (wry), so a Mail message's sandboxed frame would
/// otherwise get the page's boot snapshot, route and localStorage import too. The bridge guards
/// itself (envkit-bridge.js).
pub(crate) fn top_frame_only(script: &str) -> String {
    if script.is_empty() {
        return String::new();
    }
    format!("if (window.self === window.top) {{\n{script}}}\n")
}

/// ENVKIT_UI_SCRIPT (with ENVKIT_UI_REPORT): the click-through runner, loaded after the bridge.
pub(crate) fn ui_script() -> String {
    match (envkit_core::base::seams::var_os("ENVKIT_UI_SCRIPT"), envkit_core::base::seams::var_os("ENVKIT_UI_REPORT")) {
        (Some(script), Some(_)) => std::fs::read_to_string(script).unwrap_or_else(|e| format!("console.error('ENVKIT_UI_SCRIPT: {}');", e.to_string().replace('\'', " "))),
        _ => String::new(),
    }
}

pub(crate) fn report_line(line: &str) -> Result<(), String> {
    use std::io::Write;
    let path = envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").ok_or("no report file")?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| e.to_string())?;
    writeln!(f, "{}", line.replace('\n', " ")).map_err(|e| e.to_string())
}

#[tauri::command]
fn ui_report(app: AppHandle, state: tauri::State<'_, Arc<Shared>>, line: String) -> Result<(), String> {
    report_line(&line)?;
    if let Some(rest) = line.strip_prefix("done ") {
        state.window.flush();
        app.exit(if rest.starts_with("ok") { 0 } else { 1 });
    }
    Ok(())
}

/// Electron's requestSingleInstanceLock (src/main/index.ts): a second launch focuses the
/// running window and exits 0. The plugin's lock is per app identifier for the whole user
/// session (D-Bus name, /tmp socket, named mutex), not per data dir, so under the click-through
/// runner (parallel runs on one machine) it is off unless ENVKIT_SINGLE_INSTANCE=1;
/// ENVKIT_SINGLE_INSTANCE=0 turns it off anywhere.
fn single_instance_on() -> bool {
    match std::env::var("ENVKIT_SINGLE_INSTANCE").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        // The dev sandbox: the lock is per app identifier, so it would hand off to the installed app.
        _ if envkit_core::base::seams::dev_sandbox() => false,
        _ => envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").is_none(),
    }
}

/// macOS traffic-light inset for tao (see the window builder): centres them on the 38 px header.
#[cfg(target_os = "macos")]
pub(crate) const TRAFFIC_LIGHT_Y: f64 = 21.0;

/// Under the click-through runner only: macOS stops a WKWebView's animation frames and reports the
/// page hidden while another window covers it (background throttling off doesn't change that), so
/// dialogs never finish opening/closing and plans failed whenever somebody used the Mac
/// during a run. WKWebView's `_setWindowOcclusionDetectionEnabled:` (the switch WebKit's own test
/// tools use) keeps the page active. A normal window keeps the default.
#[cfg(target_os = "macos")]
pub(crate) fn keep_active_when_covered<R: tauri::Runtime>(w: &tauri::WebviewWindow<R>) {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{msg_send, sel};
    let _ = w.with_webview(|wv| {
        let view = wv.inner().cast::<AnyObject>();
        // SAFETY: `inner()` is the live WKWebView of this window, on the main thread (with_webview);
        // the private selector is only sent after respondsToSelector: confirms it exists.
        unsafe {
            if let Some(view) = view.as_ref() {
                let has: Bool = msg_send![view, respondsToSelector: sel!(_setWindowOcclusionDetectionEnabled:)];
                if has.as_bool() {
                    let _: () = msg_send![view, _setWindowOcclusionDetectionEnabled: Bool::NO];
                }
            }
        }
    });
}

/// macOS: a minimize to the Dock (and back) is no resize and need not move the focus, so the
/// window's own miniaturize notifications decide the hidden state, as Electron's 'minimize' and
/// 'restore' events do (its polls stop while it sits in the Dock).
#[cfg(target_os = "macos")]
fn watch_miniaturize(app: &AppHandle, w: &tauri::WebviewWindow) {
    use block2::RcBlock;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use std::ptr::NonNull;
    let Ok(ns) = w.ns_window() else { return };
    let Some(shared) = app.try_state::<Arc<Shared>>().map(|s| s.inner().clone()) else { return };
    let ns = ns.cast::<AnyObject>();
    for name in [c"NSWindowDidMiniaturizeNotification", c"NSWindowDidDeminiaturizeNotification"] {
        let h = app.clone();
        let block = RcBlock::new(move |_n: NonNull<AnyObject>| sync_main_hidden(&h));
        // SAFETY: on the main thread (setup, or recreate_main's build, which Tauri runs on the
        // main thread); `ns` is this live NSWindow. The notification centre copies the block and
        // returns the observer, retained here until unwatch_miniaturize removes it when the
        // window goes (an unload, unload.rs); the main queue calls it back on the main thread.
        unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let queue: *mut AnyObject = msg_send![class!(NSOperationQueue), mainQueue];
            let key: *mut AnyObject = msg_send![class!(NSString), stringWithUTF8String: name.as_ptr()];
            let observer: *mut AnyObject = msg_send![center, addObserverForName: key, object: ns, queue: queue, usingBlock: &*block];
            if !observer.is_null() {
                let _: *mut AnyObject = msg_send![observer, retain];
                shared.mini_observers.guard().push(observer as usize);
            }
        }
    }
}

/// Removes the main window's miniaturize observers (it is being destroyed).
#[cfg(target_os = "macos")]
fn unwatch_miniaturize(shared: &Shared) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    let observers: Vec<usize> = std::mem::take(&mut *shared.mini_observers.guard());
    for o in observers {
        let observer = o as *mut AnyObject;
        // SAFETY: each pointer was retained by watch_miniaturize and is released once here;
        // removeObserver: is safe from any thread.
        unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let _: () = msg_send![center, removeObserver: observer];
            let _: () = msg_send![observer, release];
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn watch_miniaturize(_app: &AppHandle, _w: &tauri::WebviewWindow) {}

#[cfg(not(target_os = "macos"))]
fn unwatch_miniaturize(_shared: &Shared) {}

#[cfg(not(target_os = "macos"))]
pub(crate) fn keep_active_when_covered<R: tauri::Runtime>(_w: &tauri::WebviewWindow<R>) {}

/// Windows: every EnvKit window ignores Alt pressed on its own, which froze its page until Esc
/// or a click (`envkit_platform::windows::ignore_lone_alt`).
fn lone_alt_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    let plugin = tauri::plugin::Builder::new("envkit-lone-alt");
    #[cfg(windows)]
    let plugin = plugin.on_window_ready(|w| {
        let window = w.clone();
        // On the thread that owns the window.
        let _ = w.run_on_main_thread(move || {
            let done = window.hwnd().is_ok_and(|h| envkit_platform::windows::ignore_lone_alt(h.0 as isize));
            if !done {
                trace(&format!("window {}: Alt on its own still opens the system menu", window.label()));
            }
        });
    });
    plugin.build()
}

fn main() {
    std::sync::LazyLock::force(&LAUNCHED);
    error_report::install_panic_hook();
    // Also keeps the mark in the binary for packaging/check-identity.sh.
    trace(envkit_core::base::identity::MARK);
    wait_for_previous_instance();
    let lock_retried = std::env::var_os(LOCK_RETRY).is_some();
    // Not passed on to the daemon or a later relaunch.
    std::env::remove_var(LOCK_RETRY);
    bundle_name::heal_at_start();
    let shared = Arc::new(Shared::default());
    let on_exit = shared.clone();
    let mut builder = tauri::Builder::default();
    // First, so a second instance exits before anything else starts.
    if single_instance_on() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
            trace("second-instance");
            if envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").is_some() {
                let _ = report_line("second-instance");
            }
            // What the user sees a moment later (the focus lands asynchronously).
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if let Some(w) = app.get_webview_window("main") {
                    trace(&format!("second-instance visible={} focused={}", w.is_visible().unwrap_or(false), w.is_focused().unwrap_or(false)));
                }
            });
        }));
    }
    let autostart = tauri_plugin_autostart::Builder::new();
    // macOS: a LaunchAgent plist (never the AppleScript login item, which is not scoped by HOME).
    #[cfg(target_os = "macos")]
    let autostart = autostart.macos_launcher(tauri_plugin_autostart::MacosLauncher::LaunchAgent);
    // macOS: the menu bar (app_menu.rs), with the standard Mac shortcuts. Windows and Linux have
    // no menu bar (frameless windows).
    #[cfg(target_os = "macos")]
    let builder = builder.menu(app_menu::build).on_menu_event(|app, ev| app_menu::on_event(app, ev.id().as_ref()));
    let app = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(autostart.build())
        // Installs only (updater.rs); its JavaScript commands are not granted to any window.
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Desktop notifications, raised from Rust only (os_notice.rs); its JavaScript commands
        // are not granted to any window.
        .plugin(tauri_plugin_notification::init())
        .plugin(lone_alt_plugin())
        .manage(shared.clone())
        .manage(ssh::State::default())
        .manage(tab_drag::State::default())
        .invoke_handler(tauri::generate_handler![switch::switch_back, envkit_op, open_external, clipboard_read_text, clipboard_save_image, open_latest_download, ui_report, open_log_window, ui_notices, ui_notice_click, #[cfg(feature = "private-extensions")] os_notice::desktop_notices_state, ui_main_window, window_relaunch, window_reload, ui_arm_reload, ui_relaunches, ui_read_file, shell_settings_saved, ui_shell, ui_tray_click, window_hidden, window_set_theme, window_get_vibrancy, window_glass_support, window_set_vibrancy, shell_boot, elevation_restart_as_user, tray_open, tray_set_labels, tray_hide, tray_quit, ui_popover, ui_drop, app_icon::app_set_icon, updater::update_install, updater::ui_update_installs, unload::shell_unload_answer, unload::ui_resume, unload::ui_reopen_painted, unload::ui_unload_timing, unload::shell_main_ready, ssh::ssh_attach, ssh::ssh_input, ssh::ssh_resize, ssh::ssh_ack, ssh::ssh_detach, ssh::ssh_windows, ssh::ssh_open_window, ssh::ssh_window_close, ssh::ssh_drop_at, files_win::files_open_window, files_win::files_drop_at, files_win::files_send_tab, files_win::files_window_close, tab_drag::tab_carry, tab_drag::tab_drag_start, tab_drag::tab_drag_out, tab_drag::tab_drag_end])
        .setup(move |app| {
            // ENVKIT_START_ROUTE=/services opens on that page, past onboarding and the guided
            // tour (used by the Linux smoke test, whose window profile is fresh on every run; the
            // bridge no longer marks the tour seen for everyone).
            let route = std::env::var("ENVKIT_START_ROUTE").unwrap_or_default();
            let start = if route.starts_with('/') && route.chars().all(|c| c.is_ascii_alphanumeric() || "/-_".contains(c)) {
                format!("try {{ localStorage.setItem('envkit-onboarded', '1'); localStorage.setItem('envkit-tour-done', '1'); }} catch (_) {{}}\nif (!location.hash) location.hash = '#{route}';\n")
            } else {
                String::new()
            };
            shared.window.set_dir(window_state::dir(app));
            os_notice::on_click(app.handle(), shared.clone());
            let built = retry_webview_busy(WEBVIEW_TRIES, Duration::from_millis(1500), || create_main(app.handle(), &shared, &start, false), |e| {
                trace(&format!("main window: WebView2 busy, retrying: {e}"));
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.destroy();
                }
            });
            if let Err(e) = &built {
                error_report::console_error(format!("EnvKit: the window could not be opened at launch: {e}"));
            }
            let window = launch_window(built)?;
            if window.is_none() {
                // What the failed build left would count as the window.
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.destroy();
                }
            }
            tray::build(app.handle());
            // Test hook (with ENVKIT_SHELL_TRACE only): ENVKIT_SHELL_TEST_TRAY=<item>@<seconds>
            // clicks that tray item after so long (Xvfb has no tray host to click it).
            if std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
                let spec = std::env::var("ENVKIT_SHELL_TEST_TRAY").unwrap_or_default();
                if let Some((id, secs)) = spec.split_once('@') {
                    if let (Some((id, _)), Ok(secs)) = (tray::ITEMS.iter().find(|(i, _)| *i == id), secs.parse::<u64>()) {
                        let handle = app.handle().clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(secs)).await;
                            tray::action(&handle, id);
                        });
                    }
                }
            }
            // Test hook (with ENVKIT_SHELL_TRACE only): ENVKIT_SHELL_TEST_HIDE=<seconds> closes the
            // window to the tray that long after the launch (Xvfb has no window manager to close it),
            // so shell-linux.sh can watch the unload (unload.rs) of a page with no runner in it.
            if std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
                if let Some(secs) = std::env::var("ENVKIT_SHELL_TEST_HIDE").ok().and_then(|v| v.parse::<u64>().ok()) {
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(secs)).await;
                        hide_main(&handle);
                    });
                }
            }
            // Test hook (with ENVKIT_SHELL_TRACE only): ENVKIT_SHELL_TEST_RELAUNCH=<seconds> calls
            // window.relaunch's real path that long after the launch (shell-linux.sh checks that
            // a new window process comes up past the single-instance lock, the daemon kept).
            if std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
                if let Some(secs) = std::env::var("ENVKIT_SHELL_TEST_RELAUNCH").ok().and_then(|v| v.parse::<u64>().ok()) {
                    let (handle, shared) = (app.handle().clone(), shared.clone());
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(secs)).await;
                        trace(&format!("relaunch from {}", std::process::id()));
                        if let Err(e) = relaunch(&handle, &shared).await {
                            trace(&format!("relaunch failed {e}"));
                        }
                    });
                }
            }
            // Test hook (with ENVKIT_SHELL_TRACE only): ENVKIT_SHELL_TEST_GEOMETRY=<x>,<y>,<w>,<h>@<seconds>
            // moves and resizes the main window (logical pixels) that long after the launch, where
            // no X tool can (shell-macos.sh); the move/resize events save it as a user's would.
            if std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
                let spec = std::env::var("ENVKIT_SHELL_TEST_GEOMETRY").unwrap_or_default();
                if let Some((geo, secs)) = spec.split_once('@') {
                    let n: Vec<f64> = geo.split(',').filter_map(|v| v.trim().parse().ok()).collect();
                    if let (&[x, y, width, height], Ok(secs), Some(w)) = (n.as_slice(), secs.parse::<u64>(), window.clone()) {
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(secs)).await;
                            let _ = w.set_size(tauri::LogicalSize::new(width, height));
                            let _ = w.set_position(tauri::LogicalPosition::new(x, y));
                            trace(&format!("geometry set {x},{y} {width}x{height}"));
                        });
                    }
                }
            }
            // No answer from the daemon in time: show the window anyway (it says "disconnected").
            {
                let (handle, shared) = (app.handle().clone(), shared.clone());
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(4)).await;
                    if !shared.decided.load(Ordering::SeqCst) {
                        show_main(&handle);
                    }
                });
            }
            // Test hook: a second window on an https URL shows whether WebKitGTK (a real
            // browser engine) trusts the site through /etc/hosts and the system store.
            if let Ok(url) = std::env::var("ENVKIT_PROBE_URL") {
                if let Ok(parsed) = url.parse() {
                    WebviewWindowBuilder::new(app, "probe", WebviewUrl::External(parsed))
                        .title("probe")
                        .inner_size(700.0, 300.0)
                        .position(720.0, 560.0)
                        .build()?;
                }
            }
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(connection_loop(handle, shared.clone()));
            Ok(())
        })
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(e) => {
            if !lock_retried && instance_was_quitting(&e.to_string()) && start_again_after_quitting_instance() {
                std::process::exit(0);
            }
            crate::error_report::console_error_blocking(format!("EnvKit window failed to start: {e}"));
            std::process::exit(1);
        }
    };
    app.run(move |handle, ev| match ev {
        RunEvent::Exit => on_exit.window.flush(),
        // The last window went (the main window unloaded while hidden, unload.rs, and the popover
        // freed): EnvKit keeps running in the tray, as Electron's window-all-closed does. An
        // explicit exit (Quit, close with close-to-tray off) carries a code and goes through.
        RunEvent::ExitRequested { code: None, api, .. } => {
            trace("all windows closed, staying in the tray");
            api.prevent_exit();
        }
        // macOS: a click on the Dock icon (Electron's 'activate').
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main(handle),
        _ => {
            let _ = handle;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Mail message's sandboxed frame got the page's init scripts too (WebView2 runs them in
    /// every frame): they now run in the top frame only, and the bridge guards itself.
    #[test]
    fn page_init_scripts_run_in_the_top_frame_only() {
        assert_eq!(top_frame_only(""), "");
        assert_eq!(top_frame_only("a();\n"), "if (window.self === window.top) {\na();\n}\n");
        assert!(BRIDGE.contains("if (window.self !== window.top) return;"));
    }

    /// The private part's calls (bridge/extensions-private) are in the window only when its script
    /// runs before envkit-bridge.js, which takes them in and drops the global. Without the feature
    /// the window has none of it.
    #[test]
    fn the_private_script_comes_before_the_bridge() {
        let adds = BRIDGE.find("(window.__envkitExtensions = window.__envkitExtensions || []).push(");
        let takes = BRIDGE.find("of window.__envkitExtensions || []").unwrap();
        assert_eq!(adds.is_some_and(|a| a < takes), cfg!(feature = "private-extensions"));
        assert!(cfg!(feature = "private-extensions") || adds.is_none());
        assert_eq!(BRIDGE.contains("if (window.self === window.top) (window.__envkitExtensions"), adds.is_some(), "in the top frame only");
    }

    /// A real message: a show/navigate saw no window, a rebuild finished
    /// before its own recreate ran, and the second build failed with "a webview with label main
    /// already exists". An existing window is shown, never built again; one rebuild at a time.
    #[test]
    fn a_reopen_never_builds_a_second_main_window() {
        assert_eq!(reopen_plan(false, true), Reopen::ShowExisting);
        assert_eq!(reopen_plan(false, false), Reopen::Build);
        assert_eq!(reopen_plan(true, false), Reopen::Wait);
        assert_eq!(reopen_plan(true, true), Reopen::Wait);
    }

    /// A real message: the launch's window build failed once with WebView2
    /// busy and the app panicked. Now it is built again; other errors still fail at once.
    #[test]
    fn a_busy_webview2_at_launch_is_retried() {
        let busy = "runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x800700AA), message: \"The requested resource is in use.\" })";
        assert!(webview2_transient(busy));
        assert!(webview2_transient("runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x80010108), message: \"The object invoked has disconnected from its clients.\" })"));
        // A real message.
        assert!(webview2_transient("runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x8000FFFF), message: \"Schwerwiegender Fehler\" })"));
        assert!(!webview2_transient("runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x80070002), message: \"The system cannot find the file specified.\" })"));
        let (mut tries, mut cleanups) = (0, 0);
        let r: Result<&str, String> = retry_webview_busy(4, Duration::ZERO, || {
            tries += 1;
            if tries < 3 { Err(busy.to_string()) } else { Ok("window") }
        }, |_| cleanups += 1);
        assert_eq!((r, tries, cleanups), (Ok("window"), 3, 2));
        let mut tries = 0;
        let r: Result<(), String> = retry_webview_busy(4, Duration::ZERO, || {
            tries += 1;
            Err(busy.to_string())
        }, |_| {});
        assert_eq!((r.is_err(), tries), (true, 4), "gives up after the last attempt");
        let mut tries = 0;
        let r: Result<(), String> = retry_webview_busy(4, Duration::ZERO, || {
            tries += 1;
            Err("a webview with label `main` already exists".to_string())
        }, |_| {});
        assert_eq!((r.is_err(), tries), (true, 1), "any other error at once");
        // A real message: still busy after the last try. The launch goes on
        // without a window (it was a panic); any other error still ends it.
        assert_eq!(launch_window::<(), _>(Err(busy.to_string())), Ok(None));
        assert_eq!(launch_window::<_, String>(Ok("window")), Ok(Some("window")));
        assert!(launch_window::<(), _>(Err("a webview with label `main` already exists".to_string())).is_err());
    }

    #[test]
    fn a_quitting_first_instance_is_recognised() {
        let gone = "failed to initialize plugin `single-instance`: failed to forward arguments to the running instance: org.freedesktop.DBus.Error.NoReply: Message recipient disconnected from message bus without replying";
        assert!(instance_was_quitting(gone));
        assert!(!instance_was_quitting("failed to initialize plugin `single-instance`: failed to forward arguments to the running instance: org.freedesktop.DBus.Error.AccessDenied: not allowed"));
        assert!(!instance_was_quitting("failed to initialize plugin `dialog`: org.freedesktop.DBus.Error.NoReply: Message recipient disconnected from message bus without replying"));
    }

    // A call refused for want of a connection is asked again while the launch may still connect.
    #[test]
    fn connecting_until_the_launch_failed_or_is_old() {
        let young = Duration::from_secs(3);
        let old = BOOT_PATIENCE + Duration::from_secs(1);
        // The first connection is still being made, however long it takes.
        assert!(connecting(&[json!({ "phase": "config", "seq": 0 })], young));
        assert!(connecting(&[json!({ "phase": "config", "seq": 0 })], old));
        // Connected once (an update's relaunch reached the previous daemon), then dropped.
        let done = [json!({ "phase": "ready", "seq": 1 }), json!({ "done": null, "seq": 2 })];
        assert!(connecting(&done, young));
        assert!(!connecting(&done, old));
        // The launch reported a failed start: the page gets the error.
        let failed = [json!({ "done": { "error": "envkitd did not answer" }, "seq": 1 })];
        assert!(!connecting(&failed, young));
        assert!(!connecting(&failed, old));
    }

    // A running daemon of another build is replaced at launch; this build's, or one that did not
    // answer in time, is kept.
    #[test]
    fn other_build_only_when_the_daemon_says_another_version_or_cannot_say() {
        let rpc = |code: &str| envkitd::client::RpcError { code: code.into(), message: "x".into(), retry_in_s: None, reported: false };
        let ob = |own_build: Option<&str>, answer| other_build("0.34.0-beta.7", own_build, answer);
        assert_eq!(ob(None, Some(Ok(json!({ "version": "0.34.0-beta.7", "platform": "macos" })))), None);
        // beta.6 and older answer no `build`: judged by the version only.
        assert_eq!(ob(Some("abc"), Some(Ok(json!({ "version": "0.34.0-beta.6" })))).as_deref(), Some("0.34.0-beta.6"));
        assert_eq!(ob(Some("abc"), Some(Ok(json!({ "version": "0.34.0-beta.7" })))), None);
        assert_eq!(ob(Some("abc"), Some(Ok(json!({ "version": "0.34.0-beta.7", "build": null })))), None);
        // Newer daemons too: a downgrade dragged over the app runs this build's engine.
        assert_eq!(ob(None, Some(Ok(json!({ "version": "0.34.0-beta.8", "build": "def" })))).as_deref(), Some("0.34.0-beta.8 (build def)"));
        // Same version, another build: replaced only when both sides have an id.
        assert_eq!(ob(Some("abc"), Some(Ok(json!({ "version": "0.34.0-beta.7", "build": "def" })))).as_deref(), Some("0.34.0-beta.7 (build def)"));
        assert_eq!(ob(Some("abc"), Some(Ok(json!({ "version": "0.34.0-beta.7", "build": "abc" })))), None);
        assert_eq!(ob(None, Some(Ok(json!({ "version": "0.34.0-beta.7", "build": "def" })))), None);
        assert!(ob(None, Some(Ok(json!({})))).is_some());
        assert!(ob(None, Some(Err(rpc("UNKNOWN_OP")))).is_some_and(|v| v.contains("UNKNOWN_OP")));
        assert!(ob(None, Some(Err(rpc("DISCONNECTED")))).is_some());
        assert_eq!(ob(Some("abc"), None), None);
    }

    // The launch start: a daemon this launch started, or the one that replaced another build's,
    // also when it answers only after the launch gave up; never a daemon that was already there.
    #[test]
    fn launch_start_for_a_started_or_replacing_daemon_only() {
        assert!(launch_start_due(true, true, false));
        assert!(!launch_start_due(true, false, false), "a daemon that was already running keeps its services");
        assert!(!launch_start_due(false, true, false), "a daemon restarted later in the window's life");
        assert!(launch_start_due(true, false, true), "a replacement that answered on a later try of the launch");
        assert!(launch_start_due(false, true, true), "a replacement that answered after the launch gave up");
    }

    // A hand-over (update install, restart as user) that stopped the daemon and then failed owes
    // the daemon the loop starts again a restore of what ran; one that never stopped
    // the daemon owes nothing, and the loop is released either way.
    #[test]
    fn a_failed_handover_owes_the_restore() {
        let shared = Shared::default();
        assert!(!handover_failed(&shared), "the daemon was never stopped");
        assert!(!shared.restore_owed.load(Ordering::SeqCst));
        shared.handover.store(true, Ordering::SeqCst);
        assert!(handover_failed(&shared));
        assert!(!shared.handover.load(Ordering::SeqCst), "the connection loop goes on");
        assert_eq!(launch_start_op(false, true, false, shared.restore_owed.load(Ordering::SeqCst)), Some("handover.restore"), "the reconnect brings back what ran");
        assert!(!handover_failed(&shared), "once");
    }

    // Which start a connection runs: the services that ran before a failed hand-over (never the
    // autostart set, on any next connection), else the launch start when it is due, else none.
    #[test]
    fn the_restore_wins_over_the_launch_start() {
        assert_eq!(launch_start_op(true, true, false, false), Some("launch.autostart"));
        assert_eq!(launch_start_op(false, true, true, false), Some("launch.autostart"), "a replaced daemon");
        assert_eq!(launch_start_op(false, true, false, false), Some("launch.recover"), "a daemon restarted later: what ran when the last one died");
        assert_eq!(launch_start_op(false, false, false, false), None, "the same daemon again");
        let version = |v: Value| on_demand(&Some(Ok(v)));
        assert!(version(json!({ "version": "1.0.16", "onDemand": true })) && !version(json!({ "version": "1.0.15" })) && !on_demand(&None));
        assert_eq!(launch_start_op(true, false, false, false), None, "a daemon that was already running");
        assert_eq!(launch_start_op(false, true, false, true), Some("handover.restore"), "the daemon started again after the failure");
        assert_eq!(launch_start_op(false, false, false, true), Some("handover.restore"), "even one that was already answering");
        assert_eq!(launch_start_op(false, true, true, true), Some("handover.restore"), "not the autostart set");
    }

    // Stopping the previous daemon doesn't eat the launch's patience (it may take its full
    // minute, longer than the 45 s), but one that never stops can't stretch it for ever.
    #[test]
    fn boot_patience_adds_the_swap_up_to_one_retirement() {
        assert_eq!(boot_patience(Duration::ZERO), BOOT_PATIENCE);
        assert_eq!(boot_patience(Duration::from_secs(50)), BOOT_PATIENCE + Duration::from_secs(50));
        let cap = BOOT_PATIENCE + RETIRE_PATIENCE + Duration::from_secs(10);
        assert_eq!(boot_patience(Duration::from_secs(70)), cap);
        assert_eq!(boot_patience(Duration::from_secs(600)), cap);
        assert!(boot_patience(RETIRE_PATIENCE + Duration::from_secs(10)) > RETIRE_PATIENCE + Duration::from_secs(10), "a full swap still leaves time to start the new daemon");
    }

    // The shell and envkitd ship from one version: the window compares envkit_core::VERSION (the
    // workspace's) with the daemon's, and its own crate must not drift from it (the updater
    // reads this crate's).
    #[test]
    fn shell_version_is_the_workspace_version() {
        assert_eq!(env!("CARGO_PKG_VERSION"), envkit_core::VERSION);
    }

    // src/main/__tests__/elevation-policy.test.ts, restartAsUserCommand (#140).
    #[test]
    fn restart_as_user_waits_then_starts_through_explorer() {
        let exe = r"C:\Program Files\EnvKit\EnvKit.exe";
        let cmd = restart_as_user_command(exe, 4242, 120);
        let wait = cmd.find("Wait-Process -Id 4242 -Timeout 120").unwrap_or(usize::MAX);
        let start = cmd.find("Start-Process").unwrap_or(0);
        assert!(wait < start, "{cmd}");
        assert!(cmd.contains("'explorer.exe'"));
        assert!(cmd.contains(&format!("'\"{exe}\"'")), "{cmd}");
        assert!(!cmd.contains("ping -n"));
    }

    #[test]
    fn restart_as_user_escapes_quotes() {
        assert!(restart_as_user_command(r"C:\O'Brien\EnvKit.exe", 1, 120).contains("O''Brien"));
        // A double quote can't end the quoted path early.
        assert!(restart_as_user_command("C:\\a\"b\\EnvKit.exe", 1, 120).contains("'\"C:\\ab\\EnvKit.exe\"'"));
    }

    #[test]
    fn theme_sources() {
        assert_eq!(theme_colors("light").0, Some(tauri::Theme::Light));
        assert_eq!(theme_colors("dark").0, Some(tauri::Theme::Dark));
        // "system" follows the OS: no pinned theme.
        assert_eq!(theme_colors("system").0, None);
        assert_eq!(theme_colors("").0, None);
    }
}
