//! Servers → SSH: the window's side of a terminal tab's stream. Each attached tab gets its own
//! envkitd connection (`shell.hello` with the daemon's window token, then `ssh.attach`), so a
//! burst of terminal output never delays an op's reply on the main connection. Output goes to
//! the page as raw bytes over an ordered `tauri::ipc::Channel` (an ArrayBuffer there, straight
//! into xterm.js), events (state, folder, transfers) over a second one. Keystrokes, resizes and
//! acks go back as notifications on the same connection, in order.
//!
//! Every attach gets an id; input, resize, ack and detach name it and act only on that attach.
//! A tab moving to another window attaches there while the old view is still unmounting: its
//! late detach (by tab name, before) cut the new window's stream.
//!
//! Torn-off windows: `ssh-<n>` windows load `ssh.html`. Labels, sizes and
//! positions come from here, never from a page. Closing one with connected sessions asks its page
//! first (keep them in the main window, or end them); a page that doesn't answer in time is closed.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use envkit_core::base::sync::Lock;
use envkit_core::DataDir;
use envkitd::client::Client;
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// The tabs attached in any window, each under the id of its attach.
pub(crate) struct Attachments<C> {
    next: u64,
    map: HashMap<String, (u64, C)>,
}

impl<C> Default for Attachments<C> {
    fn default() -> Self {
        Self { next: 0, map: HashMap::new() }
    }
}

impl<C: Clone> Attachments<C> {
    /// A new attach of `tab`: its id (never 0) and the attach it replaces, if any.
    pub(crate) fn insert(&mut self, tab: &str, c: C) -> (u64, Option<C>) {
        self.next += 1;
        let id = self.next;
        (id, self.map.insert(tab.to_string(), (id, c)).map(|(_, old)| old))
    }

    /// The attach `id` of `tab`, if it is still the current one.
    pub(crate) fn get(&self, tab: &str, id: u64) -> Option<C> {
        self.map.get(tab).filter(|(cur, _)| *cur == id).map(|(_, c)| c.clone())
    }

    /// Ends attach `id` of `tab`; a newer attach of the tab (another window's) stays.
    pub(crate) fn remove(&mut self, tab: &str, id: u64) -> Option<C> {
        if self.map.get(tab).is_some_and(|(cur, _)| *cur == id) {
            self.map.remove(tab).map(|(_, c)| c)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    tabs: Mutex<Attachments<Arc<Client>>>,
    /// Torn-off windows whose page was asked about a close and hasn't answered yet.
    asked: Mutex<HashSet<String>>,
}

/// The daemon's window token (None before the daemon wrote one).
pub(crate) fn token(data: &DataDir) -> Option<String> {
    envkit_core::remote::ssh::read_window_token(data.root())
}

/// Proves the main connection is the window's, so the bridge's `ssh.*` / `sftp.*` ops pass. An
/// older daemon without the SSH section answers an error: ignored.
pub(crate) async fn hello(client: &Client, data: &DataDir) {
    if let Some(t) = token(data) {
        let _ = client.call("shell.hello", json!({ "token": t })).await;
    }
}

fn valid_tab(tab: &str) -> bool {
    !tab.is_empty() && tab.len() <= 40 && tab.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Attaches the tab to this page; the answer is the attach's id (input, resize, ack, detach name it).
#[tauri::command]
pub(crate) async fn ssh_attach(app: tauri::AppHandle, tab: String, on_data: Channel<InvokeResponseBody>, on_event: Channel<Value>) -> Result<u64, String> {
    if !valid_tab(&tab) {
        return Err("unknown tab".into());
    }
    let data = DataDir::from_env();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Value>(1024);
    let client = Client::connect(&data.socket(), Some(tx)).await.map_err(|e| format!("EnvKit engine (envkitd) is not connected ({e})"))?;
    let t = token(&data).ok_or("EnvKit engine (envkitd) has not started the SSH section yet")?;
    client.call("shell.hello", json!({ "token": t })).await.map_err(|e| e.message)?;
    client.call("ssh.attach", json!({ "tab": tab })).await.map_err(|e| e.message)?;
    let client = Arc::new(client);
    let state = app.state::<State>();
    let (id, old) = state.tabs.guard().insert(&tab, client.clone());
    if let Some(old) = old {
        old.notify("ssh.detach", Value::Null);
    }
    let me = client.clone();
    tauri::async_runtime::spawn(async move {
        use base64::Engine as _;
        while let Some(msg) = rx.recv().await {
            let sent = match msg["method"].as_str() {
                Some("ssh.data") => {
                    let bytes = base64::engine::general_purpose::STANDARD.decode(msg["params"]["b64"].as_str().unwrap_or_default()).unwrap_or_default();
                    on_data.send(InvokeResponseBody::Raw(bytes)).is_ok()
                }
                Some("ssh.event") => on_event.send(msg["params"]["event"].clone()).is_ok(),
                _ => true,
            };
            // The page is gone (reloaded, closed): this stream ends; a new page attaches again.
            if !sent {
                break;
            }
        }
        let state = app.state::<State>();
        state.tabs.guard().remove(&tab, id);
        me.notify("ssh.detach", Value::Null);
        let _ = on_event.send(json!({ "type": "detached" }));
    });
    Ok(id)
}

fn attached(state: &State, tab: &str, attach: u64) -> Result<Arc<Client>, String> {
    state.tabs.guard().get(tab, attach).ok_or_else(|| "this tab isn't attached here".to_string())
}

/// Keystrokes (and pastes, which the page sends in pieces of at most 16 KB): sync, so they are
/// sent in the order the page called.
#[tauri::command]
pub(crate) fn ssh_input(state: tauri::State<'_, State>, tab: String, attach: u64, data: String) -> Result<(), String> {
    if data.is_empty() {
        return Ok(());
    }
    if !attached(&state, &tab, attach)?.notify("ssh.input", json!({ "data": data })) {
        return Err("the terminal stream is closed".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn ssh_resize(state: tauri::State<'_, State>, tab: String, attach: u64, cols: u32, rows: u32) -> Result<(), String> {
    attached(&state, &tab, attach)?.notify("ssh.resize", json!({ "cols": cols, "rows": rows }));
    Ok(())
}

/// What the terminal has drawn (the daemon's flow-control credit).
#[tauri::command]
pub(crate) fn ssh_ack(state: tauri::State<'_, State>, tab: String, attach: u64, bytes: u64) -> Result<(), String> {
    attached(&state, &tab, attach)?.notify("ssh.ack", json!({ "bytes": bytes }));
    Ok(())
}

/// The page stops showing the tab (closed it, or the view went away); the tab itself goes on.
/// Only this attach ends: when the tab moved to another window, that window's stream stays.
#[tauri::command]
pub(crate) fn ssh_detach(state: tauri::State<'_, State>, tab: String, attach: u64) {
    if let Some(c) = state.tabs.guard().remove(&tab, attach) {
        c.notify("ssh.detach", Value::Null);
    }
}

// ── torn-off windows ──────────────────────────────────────────────────────────

/// Torn-off windows at most (the main window aside).
pub(crate) const MAX_WINDOWS: usize = 8;
const PREFIX: &str = "ssh-";
/// How long a page has to answer a close before the window closes anyway (a hung page).
const CLOSE_ANSWER: Duration = Duration::from_secs(3);

/// The next free label (`ssh-2`, `ssh-3`, …; main is the first window), None at the cap.
pub(crate) fn next_label<'a>(open: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let taken: HashSet<&str> = open.into_iter().filter(|l| l.starts_with(PREFIX)).collect();
    if taken.len() >= MAX_WINDOWS {
        return None;
    }
    (2..).map(|n| format!("{PREFIX}{n}")).find(|l| !taken.contains(l.as_str()))
}

/// The torn-off windows open now, in label order.
fn open_windows(app: &AppHandle) -> Vec<String> {
    let mut v: Vec<String> = app.webview_windows().into_keys().filter(|l| is_ssh_window(l)).collect();
    v.sort_by_key(|l| (l.len(), l.clone()));
    v
}

pub(crate) fn is_ssh_window(label: &str) -> bool {
    label.strip_prefix(PREFIX).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Tells every window which torn-off windows are open (`closed`: the one that just went).
fn announce(app: &AppHandle, closed: Option<&str>) {
    let _ = app.emit(crate::EVENT, json!({ "type": "servers.sshWindows", "data": { "windows": open_windows(app), "closed": closed } }));
}

/// The torn-off windows open now (the "Move to window" items; main hides the groups they show).
#[tauri::command]
pub(crate) fn ssh_windows(app: AppHandle) -> Vec<String> {
    open_windows(&app)
}

/// A new torn-off window, the size of the one asking and a little offset from it; its label.
/// Async: on Windows a webview built inside a synchronous command deadlocks the event loop.
#[tauri::command]
/// `at`: a tab dragged out and let go there (screen pixels, from `ssh_drop_at`); the new window
/// opens with its tab strip under the pointer, kept on that screen.
pub(crate) async fn ssh_open_window(app: AppHandle, window: tauri::WebviewWindow, theme: Option<String>, at: Option<(f64, f64)>) -> Result<String, String> {
    let open = open_windows(&app);
    let label = next_label(open.iter().map(String::as_str)).ok_or("too many windows")?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let size = window.inner_size().map(|s| s.to_logical::<f64>(scale)).unwrap_or(tauri::LogicalSize::new(1100.0, 700.0));
    let size = (size.width.max(480.0), size.height.max(320.0));
    let pos = match at.and_then(|(x, y)| app.monitor_from_point(x, y).ok().flatten().map(|m| (x, y, m))) {
        Some((x, y, m)) => {
            let ms = m.scale_factor();
            let a = m.work_area();
            let area = (a.position.x as f64, a.position.y as f64, a.size.width as f64, a.size.height as f64);
            let (px, py) = place_at((x, y), (size.0 * ms, size.1 * ms), area, (GRAB.0 * ms, GRAB.1 * ms));
            Some((px / ms, py / ms))
        }
        None => window.outer_position().map(|p| p.to_logical::<f64>(scale)).ok().map(|p| (p.x + 32.0, p.y + 32.0)),
    };
    build_window(&app, &label, theme.as_deref(), size, pos)?;
    announce(&app, None);
    Ok(label)
}

fn build_window(app: &AppHandle, label: &str, theme: Option<&str>, size: (f64, f64), at: Option<(f64, f64)>) -> Result<(), String> {
    let theme = if theme == Some("light") { "light" } else { "dark" };
    let query = json!({ "label": label, "theme": theme });
    let init = format!("history.replaceState(null, '', location.pathname + '?' + new URLSearchParams({query}).toString());\n{}{}", crate::tab_drag::carry_script(app), crate::BRIDGE);
    let (native, bg) = if theme == "light" { (tauri::Theme::Light, tauri::window::Color(0xee, 0xf4, 0xf8, 0xff)) } else { (tauri::Theme::Dark, tauri::window::Color(0x06, 0x09, 0x0d, 0xff)) };
    let builder = crate::isolated(app, WebviewWindowBuilder::new(app, label, WebviewUrl::App("ssh.html".into())))
        .title("EnvKit Servers")
        .theme(Some(native))
        .background_color(bg)
        .inner_size(size.0, size.1)
        .min_inner_size(480.0, 320.0)
        // Shown once it is on the screen's work area (keep_on_work_area).
        .visible(false)
        .initialization_script(init);
    let builder = match at {
        Some((x, y)) => builder.position(x, y),
        None => builder.center(),
    };
    // macOS: the tab strip is the title bar, as in the main window.
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(14.0, crate::TRAFFIC_LIGHT_Y));
    let win = builder.build().map_err(|e| e.to_string())?;
    keep_on_work_area(&win);
    let _ = win.show();
    let _ = win.set_focus();
    let (handle, me) = (app.clone(), label.to_string());
    win.on_window_event(move |ev| match ev {
        WindowEvent::CloseRequested { api, .. } => {
            let state = handle.state::<State>();
            api.prevent_close();
            // The page decides (keep the sessions in main, end them, or cancel); a page that
            // doesn't answer is closed after a moment, its sessions going back to main.
            state.asked.guard().insert(me.clone());
            let _ = handle.emit_to(me.as_str(), crate::EVENT, json!({ "type": "servers.sshCloseRequested", "data": {} }));
            let (handle, me) = (handle.clone(), me.clone());
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(CLOSE_ANSWER).await;
                if handle.state::<State>().asked.guard().remove(&me) {
                    if let Some(w) = handle.get_webview_window(&me) {
                        let _ = w.destroy();
                    }
                }
            });
        }
        WindowEvent::Destroyed => {
            handle.state::<State>().asked.guard().remove(&me);
            announce(&handle, Some(&me));
        }
        _ => {}
    });
    Ok(())
}

/// Moves (and if need be shrinks) a new window so that all of it, title bar and frame included,
/// is on its screen's work area: not under the Windows taskbar, the macOS menu bar or Dock. The
/// placement before it counts the page's size only, and a window the size of a maximized main
/// one reached y = 1079 on a 1080 px screen with its status bar under the taskbar (1.0.12-test.3).
pub(crate) fn keep_on_work_area(w: &tauri::WebviewWindow) {
    let (Ok(p), Ok(s)) = (w.outer_position(), w.outer_size()) else { return };
    let (pos, size) = ((p.x as f64, p.y as f64), (s.width as f64, s.height as f64));
    // The screen it is mostly on; else the one under its centre; else the primary one.
    let monitor = w
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| w.app_handle().monitor_from_point(pos.0 + size.0 / 2.0, pos.1 + size.1 / 2.0).ok().flatten())
        .or_else(|| w.primary_monitor().ok().flatten());
    let Some(m) = monitor else { return };
    let a = m.work_area();
    let area = (a.position.x as f64, a.position.y as f64, a.size.width as f64, a.size.height as f64);
    let (to, fit) = fit_rect(pos, size, area);
    if fit != size {
        if let Ok(inner) = w.inner_size() {
            let _ = w.set_size(tauri::PhysicalSize::new((inner.width as f64 - (size.0 - fit.0)).max(1.0), (inner.height as f64 - (size.1 - fit.1)).max(1.0)));
        }
    }
    if to != pos {
        let _ = w.set_position(tauri::PhysicalPosition::new(to.0, to.1));
    }
}

/// A window's outer rectangle (`pos`, `size`) kept inside the work `area` (x, y, width, height):
/// no bigger than it, and moved back in where it sticks out. All in screen pixels.
pub(crate) fn fit_rect(pos: (f64, f64), size: (f64, f64), area: (f64, f64, f64, f64)) -> ((f64, f64), (f64, f64)) {
    let size = (size.0.min(area.2), size.1.min(area.3));
    let fit = |at: f64, len: f64, start: f64, room: f64| at.min(start + room - len).max(start);
    ((fit(pos.0, size.0, area.0, area.2), fit(pos.1, size.1, area.1, area.3)), size)
}

/// Where the pointer holds a new window that a tab was dragged out into (logical pixels from its
/// top-left corner): over its tab strip, a little in from the start.
pub(crate) const GRAB: (f64, f64) = (120.0, 18.0);

/// The new window's top-left corner (screen pixels) so that `cursor` sits `grab` into it, moved
/// back onto the screen's work `area` (x, y, width, height) when it would stick out.
pub(crate) fn place_at(cursor: (f64, f64), size: (f64, f64), area: (f64, f64, f64, f64), grab: (f64, f64)) -> (f64, f64) {
    let fit = |want: f64, len: f64, start: f64, room: f64| want.min(start + room - len).max(start);
    (fit(cursor.0 - grab.0, size.0, area.0, area.2), fit(cursor.1 - grab.1, size.1, area.1, area.3))
}

/// Of the windows (label, x, y, width, height) under `p`, the smallest: a torn-off window over
/// main is the one on top in practice (window order isn't known here).
pub(crate) fn window_under(p: (f64, f64), wins: &[(String, f64, f64, f64, f64)]) -> Option<String> {
    wins.iter()
        .filter(|(_, x, y, w, h)| p.0 >= *x && p.0 < x + w && p.1 >= *y && p.1 < y + h)
        .min_by(|a, b| (a.3 * a.4).total_cmp(&(b.3 * b.4)))
        .map(|w| w.0.clone())
}

/// A tab dragged out of `window` was let go: `{window, x, y}`, the other EnvKit window under the
/// pointer (`main` or a torn-off one, brought to the front; the tab joins it) or null, and the
/// pointer in screen pixels (a new window opens there). Null where the pointer's screen position
/// is unknown (Wayland): there a tab moves through its menu only.
#[tauri::command]
pub(crate) fn ssh_drop_at(app: AppHandle, window: tauri::WebviewWindow) -> Option<Value> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return None;
    }
    let p = app.cursor_position().ok()?;
    let wins: Vec<(String, f64, f64, f64, f64)> = app
        .webview_windows()
        .into_iter()
        .filter(|(l, w)| (l == "main" || is_ssh_window(l)) && l != window.label() && w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(true))
        .filter_map(|(l, w)| {
            let (at, size) = (w.outer_position().ok()?, w.outer_size().ok()?);
            Some((l, at.x as f64, at.y as f64, size.width as f64, size.height as f64))
        })
        .collect();
    let under = window_under((p.x, p.y), &wins);
    if let Some(w) = under.as_deref().and_then(|l| app.get_webview_window(l)) {
        let _ = w.set_focus();
    }
    Some(json!({ "window": under, "x": p.x, "y": p.y }))
}

/// A torn-off window's page about its close: `asking` (a dialog is up, don't close it under the
/// user), `close` (close it now: nothing to keep, or the user chose).
#[tauri::command]
pub(crate) fn ssh_window_close(app: AppHandle, window: tauri::WebviewWindow, mode: String) -> Result<(), String> {
    let label = window.label().to_string();
    if !is_ssh_window(&label) {
        return Err("not a Servers window".into());
    }
    app.state::<State>().asked.guard().remove(&label);
    if mode == "close" {
        window.destroy().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_ids() {
        assert!(valid_tab("t0a1b2c3d4e5f"));
        assert!(!valid_tab(""));
        assert!(!valid_tab("../x"));
    }

    #[test]
    fn a_late_detach_leaves_the_new_attach() {
        let mut a: Attachments<&str> = Attachments::default();
        let (first, old) = a.insert("t1", "main");
        assert_eq!(old, None);
        assert_ne!(first, 0);
        // The tab moves: the new window attaches while main's view still unmounts.
        let (second, old) = a.insert("t1", "ssh-2");
        assert_eq!(old, Some("main"));
        assert_ne!(first, second);
        // Main's late input, resize, ack and detach name its own attach: ignored.
        assert_eq!(a.get("t1", first), None);
        assert_eq!(a.remove("t1", first), None);
        assert_eq!(a.get("t1", second), Some("ssh-2"));
        // The new window's own detach ends it.
        assert_eq!(a.remove("t1", second), Some("ssh-2"));
        assert_eq!(a.get("t1", second), None);
        // Another tab is unaffected by ids of this one.
        let (third, _) = a.insert("t2", "x");
        assert_eq!(a.get("t1", third), None);
    }

    #[test]
    fn dropped_windows_open_under_the_pointer_on_screen() {
        let area = (0.0, 0.0, 1920.0, 1040.0);
        assert_eq!(place_at((500.0, 300.0), (800.0, 600.0), area, (120.0, 18.0)), (380.0, 282.0));
        // Past the right and bottom edges: moved back on.
        assert_eq!(place_at((1900.0, 1000.0), (800.0, 600.0), area, (120.0, 18.0)), (1120.0, 440.0));
        // Past the left and top edges, and a second screen to the left (negative x).
        assert_eq!(place_at((10.0, 5.0), (800.0, 600.0), area, (120.0, 18.0)), (0.0, 0.0));
        assert_eq!(place_at((-1000.0, 300.0), (800.0, 600.0), (-1920.0, 0.0, 1920.0, 1040.0), (120.0, 18.0)), (-1120.0, 282.0));
        // Bigger than the screen: its corner at the screen's.
        assert_eq!(place_at((500.0, 300.0), (3000.0, 600.0), area, (120.0, 18.0)), (0.0, 282.0));
    }

    #[test]
    fn new_windows_stay_on_the_work_area() {
        // 1920 x 1080 with a 40 px taskbar at the bottom.
        let area = (0.0, 0.0, 1920.0, 1040.0);
        // The test.3 case: a main-sized window (frame included) put at y = 148 reached 1079.
        assert_eq!(fit_rect((138.0, 148.0), (1286.0, 931.0), area), ((138.0, 109.0), (1286.0, 931.0)));
        // Taller than the work area: as tall as it, at its top.
        assert_eq!(fit_rect((32.0, 32.0), (1920.0, 1080.0), area), ((0.0, 0.0), (1920.0, 1040.0)));
        // Already inside: untouched.
        assert_eq!(fit_rect((100.0, 100.0), (800.0, 600.0), area), ((100.0, 100.0), (800.0, 600.0)));
        // A second screen to the left, taskbar on top (work area starts at y = 40), and a
        // macOS screen whose menu bar and Dock leave 25..1000.
        assert_eq!(fit_rect((-1000.0, 0.0), (800.0, 600.0), (-1920.0, 40.0, 1920.0, 1040.0)), ((-1000.0, 40.0), (800.0, 600.0)));
        assert_eq!(fit_rect((-100.0, 600.0), (800.0, 600.0), (-1920.0, 40.0, 1920.0, 1040.0)), ((-800.0, 480.0), (800.0, 600.0)));
        assert_eq!(fit_rect((200.0, 0.0), (900.0, 700.0), (0.0, 25.0, 1512.0, 975.0)), ((200.0, 25.0), (900.0, 700.0)));
        assert_eq!(fit_rect((200.0, 500.0), (900.0, 700.0), (0.0, 25.0, 1512.0, 975.0)), ((200.0, 300.0), (900.0, 700.0)));
    }

    #[test]
    fn the_window_under_the_pointer() {
        let wins = vec![("main".to_string(), 0.0, 0.0, 1600.0, 1000.0), ("ssh-2".to_string(), 200.0, 200.0, 800.0, 600.0)];
        assert_eq!(window_under((100.0, 100.0), &wins).as_deref(), Some("main"));
        assert_eq!(window_under((300.0, 300.0), &wins).as_deref(), Some("ssh-2"));
        assert_eq!(window_under((1700.0, 300.0), &wins), None);
        assert_eq!(window_under((1600.0, 300.0), &wins), None);
    }

    #[test]
    fn labels() {
        assert_eq!(next_label(["main", "tray", "log-x"]).as_deref(), Some("ssh-2"));
        assert_eq!(next_label(["main", "ssh-2", "ssh-4"]).as_deref(), Some("ssh-3"));
        let full: Vec<String> = (2..2 + MAX_WINDOWS).map(|n| format!("ssh-{n}")).collect();
        assert_eq!(next_label(full.iter().map(String::as_str)), None);
        assert!(is_ssh_window("ssh-12"));
        assert!(!is_ssh_window("ssh-"));
        assert!(!is_ssh_window("ssh-2x"));
        assert!(!is_ssh_window("main"));
    }
}
