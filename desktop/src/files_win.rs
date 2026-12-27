//! Files: a tab dragged out of the tab strip opens in its own window (`files-<n>`, `files.html`),
//! or joins the EnvKit window it is let go over, as the Servers tabs do (ssh.rs). Connections and
//! the transfer queue live in envkitd, so a tab only carries where it was (no reconnect, transfers
//! keep running). Labels, sizes and positions come from here, never from a page.

use std::collections::HashSet;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::ssh::{keep_on_work_area, place_at, window_under, GRAB, MAX_WINDOWS};

const PREFIX: &str = "files-";

pub(crate) fn is_files_window(label: &str) -> bool {
    label.strip_prefix(PREFIX).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The next free label (`files-2`, `files-3`, …), None at the cap.
pub(crate) fn next_label<'a>(open: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let taken: HashSet<&str> = open.into_iter().filter(|l| is_files_window(l)).collect();
    if taken.len() >= MAX_WINDOWS {
        return None;
    }
    (2..).map(|n| format!("{PREFIX}{n}")).find(|l| !taken.contains(l.as_str()))
}

/// A tab as the page sends it: `sessionId` (an SSH session id or a storage conn id), the folders.
/// Anything else is dropped, so the query and the event carry nothing a page didn't mean.
pub(crate) fn clean_tab(tab: &Value) -> Option<Value> {
    let id = tab.get("sessionId")?.as_str()?;
    if id.is_empty() || id.len() > 200 || id.chars().any(|c| c.is_control()) {
        return None;
    }
    let path = |k: &str| tab.get(k).and_then(Value::as_str).filter(|s| s.len() <= 4096).map(str::to_string);
    Some(json!({ "sessionId": id, "path": path("path"), "localPath": path("localPath") }))
}

/// A new Files window with `tab` in it, the size of the one asking; its label. `at`: the tab was
/// dragged out and let go there (screen pixels, from `files_drop_at`): the window opens under the
/// pointer. Async: on Windows a webview built inside a synchronous command deadlocks the event loop.
#[tauri::command]
pub(crate) async fn files_open_window(app: AppHandle, window: tauri::WebviewWindow, theme: Option<String>, at: Option<(f64, f64)>, tab: Value) -> Result<String, String> {
    let tab = clean_tab(&tab).ok_or("not a Files tab")?;
    let windows = app.webview_windows();
    let label = next_label(windows.keys().map(String::as_str)).ok_or("too many windows")?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let size = window.inner_size().map(|s| s.to_logical::<f64>(scale)).unwrap_or(tauri::LogicalSize::new(1100.0, 700.0));
    let size = (size.width.max(640.0), size.height.max(400.0));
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
    let theme = if theme.as_deref() == Some("light") { "light" } else { "dark" };
    let query = json!({ "label": label, "theme": theme, "tab": tab.to_string() });
    let init = format!("history.replaceState(null, '', location.pathname + '?' + new URLSearchParams({query}).toString());\n{}{}", crate::tab_drag::carry_script(&app), crate::BRIDGE);
    let (native, bg) = if theme == "light" { (tauri::Theme::Light, tauri::window::Color(0xee, 0xf4, 0xf8, 0xff)) } else { (tauri::Theme::Dark, tauri::window::Color(0x06, 0x09, 0x0d, 0xff)) };
    let builder = crate::isolated(&app, WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("files.html".into())))
        .title("EnvKit Files")
        .theme(Some(native))
        .background_color(bg)
        .inner_size(size.0, size.1)
        .min_inner_size(640.0, 400.0)
        .visible(false)
        .initialization_script(init);
    let builder = match pos {
        Some((x, y)) => builder.position(x, y),
        None => builder.center(),
    };
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(14.0, crate::TRAFFIC_LIGHT_Y));
    let win = builder.build().map_err(|e| e.to_string())?;
    keep_on_work_area(&win);
    let _ = win.show();
    let _ = win.set_focus();
    Ok(label)
}

/// A Files tab dragged out of `window` was let go: `{window, x, y}`, the other window that shows
/// Files under the pointer (`main` or a `files-<n>`, brought to the front) or null, and the pointer
/// in screen pixels. Null where the pointer's screen position is unknown (Wayland).
#[tauri::command]
pub(crate) fn files_drop_at(app: AppHandle, window: tauri::WebviewWindow) -> Option<Value> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return None;
    }
    let p = app.cursor_position().ok()?;
    let wins: Vec<(String, f64, f64, f64, f64)> = app
        .webview_windows()
        .into_iter()
        .filter(|(l, w)| (l == "main" || is_files_window(l)) && l != window.label() && w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(true))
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

/// Hands `tab` to window `to` (`main` or a `files-<n>`): its page opens it (`files.tabArrived`).
#[tauri::command]
pub(crate) fn files_send_tab(app: AppHandle, to: String, tab: Value) -> Result<(), String> {
    if to != "main" && !is_files_window(&to) {
        return Err("not a Files window".into());
    }
    let tab = clean_tab(&tab).ok_or("not a Files tab")?;
    let w = app.get_webview_window(&to).ok_or("that window is gone")?;
    if to == "main" {
        let _ = w.unminimize();
        let _ = w.show();
    }
    let _ = w.set_focus();
    // Every window's listener hears an event (listen is "any target"): the page checks `to`.
    w.emit_to(to.as_str(), crate::EVENT, json!({ "type": "files.tabArrived", "data": { "to": to, "tab": tab } })).map_err(|e| e.to_string())
}

/// A Files window whose last tab went: it closes (the transfers run on in envkitd).
#[tauri::command]
pub(crate) fn files_window_close(window: tauri::WebviewWindow) -> Result<(), String> {
    if !is_files_window(window.label()) {
        return Err("not a Files window".into());
    }
    window.destroy().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert!(is_files_window("files-2"));
        assert!(!is_files_window("files-"));
        assert!(!is_files_window("files-x"));
        assert!(!is_files_window("ssh-2"));
        assert!(!is_files_window("main"));
        assert_eq!(next_label(["main", "ssh-2"]).as_deref(), Some("files-2"));
        assert_eq!(next_label(["files-2", "files-4"]).as_deref(), Some("files-3"));
        let full: Vec<String> = (2..2 + MAX_WINDOWS).map(|n| format!("files-{n}")).collect();
        assert_eq!(next_label(full.iter().map(String::as_str)), None);
    }

    #[test]
    fn a_tab_carries_only_its_id_and_folders() {
        let t = clean_tab(&json!({ "sessionId": "ftp:abc", "path": "/srv", "localPath": null, "n": 4, "evil": true })).unwrap();
        assert_eq!(t, json!({ "sessionId": "ftp:abc", "path": "/srv", "localPath": null }));
        assert!(clean_tab(&json!({ "sessionId": "" })).is_none());
        assert!(clean_tab(&json!({ "sessionId": "a\nb" })).is_none());
        assert!(clean_tab(&json!({ "path": "/srv" })).is_none());
    }
}
