//! The tray popover: Electron's tray-window.ts (a small frameless always-on-top window next to
//! the tray icon, tray.html with the bridge, hidden on blur, freed a minute after it closes) and
//! its IPC in src/main/index.ts (envkit:tray:open / hide / quit). A left click on the icon
//! toggles it on Windows and macOS (tray.rs); Linux's appindicator sends no clicks, so there the
//! native menu stays the way in.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use envkit_core::base::sync::Lock;
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

use crate::Shared;

pub const LABEL: &str = "tray";
/// tray-window.ts: 340 x 640.
const WIDTH: f64 = 340.0;
const HEIGHT: f64 = 640.0;
/// A hidden popover still holds a whole webview; free it a minute after it closes (Electron's
/// RELEASE_AFTER_MS). The next click creates it again.
const RELEASE_AFTER: Duration = Duration::from_secs(60);
/// The click that immediately follows a blur-hide (a click on the icon while it is open) is
/// not a new open (Electron's 250 ms).
const RECLICK: Duration = Duration::from_millis(250);
/// A blur right after showing is the focus hand-over, not the user leaving.
const BLUR_GRACE: Duration = Duration::from_millis(300);
/// The re-check of a blur inside the grace runs this long after the grace ends, so a focus
/// that comes back at the very end of the hand-over is seen.
const RECHECK_MARGIN: Duration = Duration::from_millis(50);
/// After a double click, the clicks that come with it are not opens. Windows sends Up, Up,
/// DoubleClick, Up for one double click: the last Up toggled the popover open again next to
/// the main window. Windows' default double-click time is 500 ms.
const AFTER_DOUBLE_CLICK: Duration = Duration::from_millis(600);

#[derive(Default)]
pub struct State {
    last_hidden: Mutex<Option<Instant>>,
    shown_at: Mutex<Option<Instant>>,
    release_gen: AtomicU64,
    /// One build at a time: two clicks while the first build was still running each built a
    /// window ("a webview with label `tray` already exists").
    building: AtomicBool,
    /// Whether the popover being built should show once it exists: a second click while it is
    /// built takes the open back, a double click cancels it.
    want_shown: AtomicBool,
    clicks_ignored_until: Mutex<Option<Instant>>,
    /// The popover's focus as its own window events report it, and whether it has held the
    /// focus at all since it was last shown (see [`blur_action`]).
    focused: AtomicBool,
    gained_focus: AtomicBool,
    /// Counts the shows, so a re-check scheduled for one show never closes the next.
    show_gen: AtomicU64,
}

/// What a blur of the visible popover does.
#[derive(Debug, PartialEq, Clone, Copy)]
enum Blur {
    /// The user left: hide (Electron's popover.on('blur')).
    Hide,
    /// Inside the show grace, after the popover did hold the focus: it may be the focus
    /// hand-over (focus comes straight back) or the user leaving at once (a click elsewhere
    /// within 300 ms). Look again when the grace is over.
    Recheck,
    /// Inside the grace and the popover never held the focus since it was shown (the OS refused
    /// the focus, or the click-through runner drives it unfocused): nothing says the user left,
    /// so it stays. Closing it here made it flash and vanish, which is why the first re-check
    /// (which asked only "is it focused now?") was reverted.
    Ignore,
}

fn blur_action(fresh: bool, gained_focus: bool) -> Blur {
    match (fresh, gained_focus) {
        (false, _) => Blur::Hide,
        (true, true) => Blur::Recheck,
        (true, false) => Blur::Ignore,
    }
}

/// The look after the grace: the popover goes only if it is still the same show, still on
/// screen, and the focus it lost has not come back.
fn recheck_hides(same_show: bool, visible: bool, focused: bool) -> bool {
    same_show && visible && !focused
}

/// Whether a click at `now` is an open/close, not part of a double click handled already.
fn click_counts(ignored_until: Option<Instant>, now: Instant) -> bool {
    ignored_until.is_none_or(|t| now >= t)
}

/// A rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Electron's positionAndShow: centred on the icon, above it (taskbar at the bottom), below it
/// when that leaves the work area (taskbar or menu bar at the top), then kept `gap` inside the
/// work area.
pub fn place(icon: Area, size: (f64, f64), area: Area, gap: f64) -> (f64, f64) {
    let (w, h) = size;
    let mut x = (icon.x + icon.width / 2.0 - w / 2.0).round();
    let mut y = (icon.y - h - gap).round();
    if y < area.y {
        y = (icon.y + icon.height + gap).round();
    }
    x = x.min(area.x + area.width - w - gap).max(area.x + gap);
    y = y.min(area.y + area.height - h - gap).max(area.y + gap);
    (x, y)
}

fn shared(app: &AppHandle) -> Option<Arc<Shared>> {
    app.try_state::<Arc<Shared>>().map(|s| s.inner().clone())
}

pub fn visible(app: &AppHandle) -> bool {
    app.get_webview_window(LABEL).is_some_and(|w| w.is_visible().unwrap_or(false))
}

pub fn exists(app: &AppHandle) -> bool {
    app.get_webview_window(LABEL).is_some()
}

/// Electron's toggleTrayPopover: open it next to the icon (creating it when needed), or close it.
pub fn toggle(app: &AppHandle, icon: Option<Area>) {
    let Some(sh) = shared(app) else { return };
    if !click_counts(*sh.popover.clicks_ignored_until.guard(), Instant::now()) {
        return;
    }
    if let Some(w) = app.get_webview_window(LABEL) {
        if w.is_visible().unwrap_or(false) {
            hide(app);
            return;
        }
        if sh.popover.last_hidden.guard().is_some_and(|t| t.elapsed() < RECLICK) {
            return;
        }
        show_at(app, &sh, &w, icon);
        return;
    }
    if sh.popover.building.swap(true, Ordering::SeqCst) {
        // Still being built: this click takes the open back (or asks for it again).
        sh.popover.want_shown.fetch_xor(true, Ordering::SeqCst);
        return;
    }
    sh.popover.want_shown.store(true, Ordering::SeqCst);
    // Built off the event thread: on Windows a webview built inside a synchronous handler can
    // deadlock the event loop (see open_log_window).
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // WebView2 not up for a moment (sleep, an Edge WebView2 Runtime update, a busy profile): wry
        // asks for a fresh environment on every build, so again after a beat.
        // On a blocking thread: the waits between two tries would hold up the other async tasks.
        let (a, s) = (app.clone(), sh.clone());
        let built = tauri::async_runtime::spawn_blocking(move || {
            crate::retry_webview_busy(crate::WEBVIEW_TRIES, RETRY_PAUSE, || create_once_free(&a, &s), |e| {
                crate::trace(&format!("popover: WebView2 not up, retrying: {e}"));
                if let Some(w) = a.get_webview_window(LABEL) {
                    let _ = w.destroy();
                }
            })
        })
        .await
        .unwrap_or_else(Err);
        sh.popover.building.store(false, Ordering::SeqCst);
        match built {
            Ok(w) if sh.popover.want_shown.load(Ordering::SeqCst) => show_at(&app, &sh, &w, icon),
            // Cancelled while it was built: it stays hidden and is freed like a closed one.
            Ok(_) => release_later(&app, &sh),
            Err(e) => {
                let e = e.to_string();
                // Every retry failed: say so, and report it once a run (the next click tries again).
                let transient = crate::webview2_transient(&e);
                if transient {
                    crate::tray::say_no_window(&app);
                }
                if !transient || !DOWN_REPORTED.swap(true, Ordering::SeqCst) {
                    crate::error_report::console_error(format!("EnvKit: tray popover: {e}"));
                }
                crate::trace(&format!("popover failed {e}"));
            }
        }
    });
}

/// A popover whose WebView2 doesn't come up is reported once a run, not on every click.
static DOWN_REPORTED: AtomicBool = AtomicBool::new(false);

/// Between two tries: short, the user is waiting for the popover they clicked.
const RETRY_PAUSE: Duration = Duration::from_millis(500);

/// [`create`], once more shortly after when the one freed before it (a minute after closing, or
/// by a retry) is still being torn down.
fn create_once_free(app: &AppHandle, sh: &Arc<Shared>) -> tauri::Result<WebviewWindow> {
    let built = create(app, sh);
    if built.as_ref().is_err_and(|e| e.to_string().contains("already exists")) {
        std::thread::sleep(Duration::from_millis(300));
        return create(app, sh);
    }
    built
}

fn create(app: &AppHandle, sh: &Arc<Shared>) -> tauri::Result<WebviewWindow> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    let runner = crate::ui_script();
    let theme = sh.theme_source.guard().clone();
    let (native, bg) = crate::theme_colors(&theme);
    let mut b = crate::isolated(app, WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("tray.html".into())))
        .title(envkit_core::base::identity::IDENTITY.name)
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .shadow(popover_shadow(this_windows_build()))
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        .theme(native)
        .background_color(bg)
        .initialization_script(format!("{}{}\n{runner}", square_card_script(this_windows_build()), crate::BRIDGE))
        .on_page_load(|_w, p| {
            let line = format!("popover page {:?} {}", p.event(), p.url());
            crate::trace(&line);
            if crate::under_runner() {
                let _ = crate::report_line(&line);
            }
        });
    if !runner.is_empty() {
        b = b.background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
    }
    let w = match b.build() {
        Ok(w) => w,
        // Made meanwhile by another path: use that one.
        Err(e) => return app.get_webview_window(LABEL).ok_or(e),
    };
    if !runner.is_empty() {
        crate::keep_active_when_covered(&w);
    }
    #[cfg(windows)]
    if round_corners(this_windows_build()) {
        if let Ok(hwnd) = w.hwnd() {
            envkit_platform::windows::round_window_corners(hwnd.0 as isize);
        }
    }
    crate::set_hidden_state(app, LABEL, true);
    let handle = app.clone();
    w.on_window_event(move |ev| match ev {
        // Electron: popover.on('blur') hides it.
        WindowEvent::Focused(true) => {
            if let Some(sh) = shared(&handle) {
                sh.popover.focused.store(true, Ordering::SeqCst);
                sh.popover.gained_focus.store(true, Ordering::SeqCst);
            }
        }
        WindowEvent::Focused(false) => {
            let Some(sh) = shared(&handle) else { return };
            sh.popover.focused.store(false, Ordering::SeqCst);
            if !visible(&handle) {
                return;
            }
            let age = sh.popover.shown_at.guard().map(|t| t.elapsed());
            let fresh = age.is_some_and(|a| a < BLUR_GRACE);
            match blur_action(fresh, sh.popover.gained_focus.load(Ordering::SeqCst)) {
                Blur::Hide => hide(&handle),
                Blur::Ignore => {}
                // A blur inside the grace used to be dropped for good: a popover the user left
                // within 300 ms stayed open with nothing to close it.
                Blur::Recheck => {
                    let gen = sh.popover.show_gen.load(Ordering::SeqCst);
                    let wait = BLUR_GRACE.saturating_sub(age.unwrap_or_default()) + RECHECK_MARGIN;
                    let (handle, sh) = (handle.clone(), sh.clone());
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let same_show = sh.popover.show_gen.load(Ordering::SeqCst) == gen;
                        if recheck_hides(same_show, visible(&handle), sh.popover.focused.load(Ordering::SeqCst)) {
                            crate::trace("popover blur re-check: hidden");
                            hide(&handle);
                        }
                    });
                }
            }
        }
        WindowEvent::Destroyed => {
            if let Some(sh) = shared(&handle) {
                sh.hidden_sent.guard().remove(LABEL);
            }
            crate::trace("popover released");
        }
        _ => {}
    });
    crate::trace("popover created");
    Ok(w)
}

fn show_at(app: &AppHandle, sh: &Arc<Shared>, w: &WebviewWindow, icon: Option<Area>) {
    // Cancel a pending release.
    sh.popover.release_gen.fetch_add(1, Ordering::SeqCst);
    let scale = w.scale_factor().unwrap_or(1.0);
    let size = (WIDTH * scale, HEIGHT * scale);
    let monitor = match icon {
        Some(i) => app.monitor_from_point(i.x, i.y).ok().flatten(),
        None => None,
    }
    .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(m) = monitor {
        let a = m.work_area();
        let area = Area { x: f64::from(a.position.x), y: f64::from(a.position.y), width: f64::from(a.size.width), height: f64::from(a.size.height) };
        let gap = 8.0 * m.scale_factor();
        // No icon (the runner's hook): the top-right corner, where a menu-bar icon would be.
        let icon = icon.unwrap_or(Area { x: area.x + area.width - size.0 / 2.0 - gap, y: area.y, width: 0.0, height: 0.0 });
        let (x, y) = place(icon, size, area, gap);
        let _ = w.set_position(PhysicalPosition::new(x, y));
    }
    *sh.popover.shown_at.guard() = Some(Instant::now());
    // A new show: it has not held the focus yet, and an older show's re-check is void.
    sh.popover.show_gen.fetch_add(1, Ordering::SeqCst);
    sh.popover.gained_focus.store(false, Ordering::SeqCst);
    let _ = w.show();
    let _ = w.set_focus();
    crate::set_hidden_state(app, LABEL, false);
    crate::trace("popover shown");
}

/// A double click on the icon opens the main window only: the popover its first click opened
/// (or is still building) goes, and the clicks that belong to it open nothing.
pub fn on_double_click(app: &AppHandle) {
    if let Some(sh) = shared(app) {
        *sh.popover.clicks_ignored_until.guard() = Some(Instant::now() + AFTER_DOUBLE_CLICK);
        sh.popover.want_shown.store(false, Ordering::SeqCst);
    }
    hide(app);
}

/// Electron's hideTrayPopover: hide it, and free it a minute later unless it opened again.
pub fn hide(app: &AppHandle) {
    let Some(sh) = shared(app) else { return };
    let Some(w) = app.get_webview_window(LABEL) else { return };
    if !w.is_visible().unwrap_or(false) {
        return;
    }
    let _ = w.hide();
    *sh.popover.last_hidden.guard() = Some(Instant::now());
    crate::set_hidden_state(app, LABEL, true);
    crate::trace("popover hidden");
    release_later(app, &sh);
}

/// Free the hidden popover a minute from now unless it opens again meanwhile.
fn release_later(app: &AppHandle, sh: &Arc<Shared>) {
    let gen = sh.popover.release_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let after = release_after();
    let (app, sh) = (app.clone(), sh.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(after).await;
        if sh.popover.release_gen.load(Ordering::SeqCst) != gen {
            return;
        }
        if let Some(w) = app.get_webview_window(LABEL) {
            if !w.is_visible().unwrap_or(false) {
                let _ = w.destroy();
            }
        }
    });
}

/// Test hook: ENVKIT_TRAY_RELEASE_MS shortens the release delay under the click-through runner
/// or the shell trace, so a plan can see the popover freed.
fn release_after() -> Duration {
    if crate::under_runner() || std::env::var_os("ENVKIT_SHELL_TRACE").is_some() {
        if let Some(ms) = std::env::var("ENVKIT_TRAY_RELEASE_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            return Duration::from_millis(ms);
        }
    }
    RELEASE_AFTER
}

/// No tao shadow on Windows at all. Windows 10 and Server 2022 (build 20348) draw a 1 px white
/// frame around an undecorated window that has one. On Windows 11 the shadow makes
/// tao keep the resize frame as non-client area (WM_NCCALCSIZE insets on the left, right and
/// bottom, none on top), and on some machines it is painted white: a 5 px white band on three
/// sides of the card (measured from the screenshot). Windows 11
/// gets its rounded corners from DWM instead ([`round_corners`]). macOS and Linux keep their
/// default.
fn popover_shadow(windows_build: Option<u32>) -> bool {
    windows_build.is_none()
}

/// Windows 11 (build 22000+) rounds the popover through DWM, the rounding the shadow used to
/// bring, without a frame around the webview.
fn round_corners(windows_build: Option<u32>) -> bool {
    windows_build.is_some_and(|b| b >= 22000)
}

/// Below Windows 11 nothing rounds the popover window, which is opaque with the theme's
/// background, so the card's CSS rounding left that background in the four corners (black
/// corners, envkit-releases #235, Windows 10 LTSC). There the page draws the
/// card square (`window.__envkitSquarePopover`, read by ui/src/tray.tsx).
fn square_card(windows_build: Option<u32>) -> bool {
    windows_build.is_some_and(|b| !round_corners(Some(b)))
}

fn square_card_script(windows_build: Option<u32>) -> &'static str {
    if square_card(windows_build) {
        "window.__envkitSquarePopover = true;\n"
    } else {
        ""
    }
}

#[cfg(windows)]
fn this_windows_build() -> Option<u32> {
    Some(envkit_platform::windows::windows_build())
}

#[cfg(not(windows))]
fn this_windows_build() -> Option<u32> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Area = Area { x: 0.0, y: 0.0, width: 1920.0, height: 1040.0 };

    /// Real messages: E_UNEXPECTED was not tried again here. A missing file is no passing trouble.
    #[test]
    fn a_webview2_that_is_not_up_is_retried() {
        for (code, message, tries) in [("0x8000FFFF", "嚴重失敗", 4), ("0x80010108", "The object invoked has disconnected from its clients.", 4), ("0x80070002", "The system cannot find the file specified.", 1)] {
            let e = format!("runtime error: failed to create webview: WebView2 error: WindowsError(Error {{ code: HRESULT({code}), message: \"{message}\" }})");
            let mut n = 0;
            let r: Result<(), String> = crate::retry_webview_busy(crate::WEBVIEW_TRIES, Duration::ZERO, || {
                n += 1;
                Err(e.clone())
            }, |_| {});
            assert_eq!((r.is_err(), n), (true, tries), "{code}");
        }
    }

    #[test]
    fn no_shadow_frame_on_windows() {
        assert!(!popover_shadow(Some(19045)), "Windows 10 22H2");
        assert!(!popover_shadow(Some(20348)), "Server 2022 (a white frame)");
        assert!(!popover_shadow(Some(22000)), "Windows 11: white bands left/right/bottom");
        assert!(!popover_shadow(Some(26100)));
        assert!(popover_shadow(None), "macOS / Linux keep their default");
        assert!(!round_corners(Some(20348)) && !round_corners(None));
        assert!(round_corners(Some(22000)) && round_corners(Some(26100)));
    }

    #[test]
    fn square_card_where_windows_does_not_round_the_popover() {
        // envkit-releases #235: "Black corners in the new pop-up tray menu." (Windows 10 x64 LTSC)
        assert!(square_card(Some(19044)), "Windows 10 LTSC 2021");
        assert!(square_card(Some(20348)), "Server 2022");
        assert!(!square_card(Some(22000)) && !square_card(Some(26100)), "Windows 11: DWM rounds it");
        assert!(!square_card(None), "macOS / Linux");
        assert_eq!(square_card_script(Some(19044)), "window.__envkitSquarePopover = true;\n");
        assert_eq!(square_card_script(Some(22631)), "");
    }

    #[test]
    fn clicks_of_a_double_click_open_nothing() {
        let now = Instant::now();
        assert!(click_counts(None, now));
        assert!(!click_counts(Some(now + AFTER_DOUBLE_CLICK), now), "the Up after DoubleClick");
        assert!(click_counts(Some(now), now + Duration::from_millis(1)), "a later click opens again");
    }

    // A blur inside the show grace was ignored and never looked at again.
    #[test]
    fn a_blur_inside_the_grace_is_rechecked_only_after_the_popover_held_the_focus() {
        // After the grace: a blur hides, as before.
        assert_eq!(blur_action(false, true), Blur::Hide);
        assert_eq!(blur_action(false, false), Blur::Hide);
        // Inside it: looked at again if the popover had the focus and lost it ...
        assert_eq!(blur_action(true, true), Blur::Recheck);
        // ... and left alone when it never had it (the reverted re-check closed this one).
        assert_eq!(blur_action(true, false), Blur::Ignore);
    }

    #[test]
    fn the_recheck_closes_only_a_popover_that_is_still_unfocused() {
        assert!(recheck_hides(true, true, false), "the user left inside the grace");
        assert!(!recheck_hides(true, true, true), "the focus hand-over: it came back");
        assert!(!recheck_hides(false, true, false), "shown again meanwhile: that show's own events decide");
        assert!(!recheck_hides(true, false, false), "hidden already");
    }

    #[test]
    fn above_a_bottom_taskbar_icon() {
        // Windows: icon in the bottom-right notification area.
        let icon = Area { x: 1700.0, y: 1044.0, width: 24.0, height: 24.0 };
        assert_eq!(place(icon, (340.0, 640.0), AREA, 8.0), (1542.0, 392.0));
    }

    #[test]
    fn below_a_top_menu_bar_icon() {
        // macOS: the menu bar is above the work area.
        let area = Area { x: 0.0, y: 25.0, width: 1440.0, height: 875.0 };
        let icon = Area { x: 1200.0, y: 0.0, width: 22.0, height: 24.0 };
        // Below the icon (24 + 8), then at least the gap inside the work area (25 + 8).
        assert_eq!(place(icon, (340.0, 640.0), area, 8.0), (1041.0, 33.0));
    }

    #[test]
    fn kept_inside_the_work_area() {
        // An icon at the far right edge: the popover does not run off the screen.
        let icon = Area { x: 1910.0, y: 1044.0, width: 10.0, height: 24.0 };
        let (x, _) = place(icon, (340.0, 640.0), AREA, 8.0);
        assert_eq!(x, 1920.0 - 340.0 - 8.0);
        // A tiny work area: the top-left gap wins.
        let small = Area { x: 100.0, y: 100.0, width: 200.0, height: 200.0 };
        assert_eq!(place(icon, (340.0, 640.0), small, 8.0), (108.0, 108.0));
    }
}
