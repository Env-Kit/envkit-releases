//! Settings → Startup values the window itself acts on, read from envkitd's `settings.general`
//! (the daemon owns config.toml; the shell never opens it). Electron: readGeneralPrefs and
//! applyDockPref in src/main/index.ts, the login item in index.ts (launch) and
//! engine-bridge.ts (envkit:settings:save), dock-visibility.ts.

use serde_json::Value;
use std::sync::atomic::{AtomicU8, Ordering};
use tauri::{AppHandle, Runtime};

/// The Dock visibility last applied (0 = never, 1 = hidden, 2 = shown), for the runner's
/// `ui_shell` (AppKit has no getter for it).
static DOCK: AtomicU8 = AtomicU8::new(0);
/// Windows under the runner: the login item last recorded instead of written to the Run key
/// (0 = never, 1 = off, 2 = on), so `ui_shell.loginItem` follows Save like on the other OSes.
static RECORDED_LOGIN: AtomicU8 = AtomicU8::new(0);

fn tri(v: u8) -> Option<bool> {
    match v {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}
use tauri_plugin_autostart::ManagerExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefs {
    pub start_minimized: bool,
    /// Default true: closing keeps EnvKit in the tray. Only an explicit false exits on close.
    pub close_to_tray: bool,
    pub launch_on_login: bool,
    /// macOS: the Dock icon while the window is closed (default on).
    pub show_dock_icon: bool,
    /// The glass window, macOS + Windows 11 (default on; only an explicit false turns it off).
    pub vibrancy: bool,
    /// Settings → Performance "Free memory while EnvKit is in the tray" (default on; only an
    /// explicit false turns it off): unload.rs.
    pub free_hidden_window: bool,
    /// Settings → General → Tray icon (tray_icon.rs): unset = the OS's look before 1.0.2.
    pub tray_icon: crate::tray_icon::Style,
}

impl Default for Prefs {
    /// Electron's fallback when config.toml can't be read.
    fn default() -> Self {
        Self { start_minimized: false, close_to_tray: true, launch_on_login: false, show_dock_icon: true, vibrancy: true, free_hidden_window: true, tray_icon: crate::tray_icon::Style::default() }
    }
}

impl Prefs {
    /// `[general]` as settings.general answers it, with Electron's defaults: only `true` turns
    /// start_minimized / launch_on_login on, only `false` turns close_to_tray / show_dock_icon off.
    pub fn from_general(g: &Value) -> Self {
        let is = |k: &str, v: bool| g.get(k) == Some(&Value::Bool(v));
        Self {
            start_minimized: is("start_minimized", true),
            close_to_tray: !is("close_to_tray", false),
            launch_on_login: is("launch_on_login", true),
            show_dock_icon: !is("show_dock_icon", false),
            vibrancy: !is("vibrancy", false),
            free_hidden_window: !is("free_hidden_window", false),
            tray_icon: crate::tray_icon::Style::from_general(g),
        }
    }
}

/// Electron's dockShouldShow: the Dock icon shows when the user wants it, or while the window
/// is open (with it off, EnvKit lives in the menu bar like a menu bar app).
pub fn dock_should_show(show_dock_icon: bool, window_visible: bool) -> bool {
    show_dock_icon || window_visible
}

/// The Dock visibility last applied on macOS (None elsewhere, or before the first sync).
pub fn dock_visible() -> Option<bool> {
    if cfg!(target_os = "macos") { tri(DOCK.load(Ordering::SeqCst)) } else { None }
}

/// macOS Dock icon per the pref and the window's visibility (a no-op elsewhere).
pub fn sync_dock<R: Runtime>(app: &AppHandle<R>, prefs: &Prefs, window_visible: bool) {
    let want = dock_should_show(prefs.show_dock_icon, window_visible);
    DOCK.store(if want { 2 } else { 1 }, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    {
        let _ = app.set_dock_visibility(want);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, want);
}

/// What to do to the login item: Some(true) = register, Some(false) = remove, None = it
/// already matches.
pub fn login_item_change(want: bool, registered: bool) -> Option<bool> {
    (want != registered).then_some(want)
}

/// Electron's app.setLoginItemSettings({ openAtLogin }): register or remove the login item
/// (macOS LaunchAgent plist in ~/Library/LaunchAgents, Linux ~/.config/autostart/<name>.desktop,
/// Windows the HKCU Run key). Under the click-through runner on Windows the Run key is not
/// scoped by the run's HOME, so the change is recorded (`login-item on|off`) instead.
pub fn apply_login_item<R: Runtime>(app: &AppHandle<R>, want: bool) -> Result<(), String> {
    if cfg!(windows) && crate::under_runner() {
        RECORDED_LOGIN.store(if want { 2 } else { 1 }, Ordering::SeqCst);
        return crate::report_line(&format!("login-item {}", if want { "on" } else { "off" }));
    }
    // The dev sandbox never writes the HKCU Run key / LaunchAgent (seams::dev_sandbox).
    if envkit_core::base::seams::dev_sandbox() {
        crate::trace(&format!("login-item {} (dev sandbox: not written)", if want { "on" } else { "off" }));
        return Ok(());
    }
    let al = app.autolaunch();
    let registered = al.is_enabled().unwrap_or(false);
    match login_item_change(want, registered) {
        Some(true) => {
            // auto-launch writes ~/Library/LaunchAgents/<name>.plist without creating the folder,
            // and a fresh macOS account may not have it yet ("No such file or directory").
            #[cfg(target_os = "macos")]
            if let Some(home) = std::env::var_os("HOME") {
                let _ = std::fs::create_dir_all(std::path::Path::new(&home).join("Library").join("LaunchAgents"));
            }
            al.enable().map_err(|e| e.to_string())?
        }
        Some(false) => al.disable().map_err(|e| e.to_string())?,
        // The LaunchAgent holds this executable's path, and the bundle's window was renamed
        // (envkit-shell -> EnvKit): write it again so it starts what is there now.
        #[cfg(target_os = "macos")]
        None if want => al.enable().map_err(|e| e.to_string())?,
        None => {}
    }
    crate::trace(&format!("login-item {}", if want { "on" } else { "off" }));
    Ok(())
}

/// Whether the login item is registered (the runner's view of it).
pub fn login_item_registered<R: Runtime>(app: &AppHandle<R>) -> bool {
    if cfg!(windows) && crate::under_runner() {
        return tri(RECORDED_LOGIN.load(Ordering::SeqCst)).unwrap_or(false);
    }
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_follow_electron() {
        assert_eq!(Prefs::from_general(&json!({})), Prefs::default());
        // Not a bool: the default, as Electron's `=== true` / `!== false`.
        let odd = Prefs::from_general(&json!({ "start_minimized": "yes", "close_to_tray": 0, "launch_on_login": 1, "show_dock_icon": null, "vibrancy": "no" }));
        assert_eq!(odd, Prefs::default());
    }

    #[test]
    fn explicit_values_win() {
        let p = Prefs::from_general(&json!({ "start_minimized": true, "close_to_tray": false, "launch_on_login": true, "show_dock_icon": false, "vibrancy": false, "free_hidden_window": false, "tray_icon": "mono" }));
        assert_eq!(p, Prefs { start_minimized: true, close_to_tray: false, launch_on_login: true, show_dock_icon: false, vibrancy: false, free_hidden_window: false, tray_icon: crate::tray_icon::Style::Mono });
    }

    #[test]
    fn dock_rules() {
        // src/main/__tests__/dock-visibility.test.ts
        assert!(dock_should_show(true, false));
        assert!(dock_should_show(true, true));
        assert!(dock_should_show(false, true));
        assert!(!dock_should_show(false, false));
    }

    #[test]
    fn login_item_changes_only_when_different() {
        assert_eq!(login_item_change(true, false), Some(true));
        assert_eq!(login_item_change(false, true), Some(false));
        assert_eq!(login_item_change(true, true), None);
        assert_eq!(login_item_change(false, false), None);
    }
}
