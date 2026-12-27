//! Desktop notifications (tauri-plugin-notification) for what envkitd pushes while the user is
//! not looking at EnvKit: a new Mailpit message (`mailpit.new`) and what an extension makes a
//! notice of (envkit-core extensions.rs `notice`).
//!
//! They are raised here, in the shell, from the daemon's event stream, so they work while the main
//! window is closed to the tray or unloaded. What envkitd already decides is not decided again: a
//! notice the user switched off there is never sent.
//!
//! Here: one toast per notice id (a re-sent event never raises a second), none while the main
//! window is visible and focused (the in-app toast covers that), and the OS permission asked once,
//! at the first notice that would show, never at startup. When it is denied no OS call is made.
//!
//! No sound: the builder never sets one (Windows: a toast without audio is silent; macOS: no
//! sound name is no sound).
//!
//! A click on the notification (the plugin's `tap` action) shows and focuses the window and opens
//! the message (Mailpit) or runs the operation the notice names. Per OS:
//! - Windows: the toast's activation, while it is on screen. A toast that already moved to the
//!   Action Center is not reported by the plugin; clicking it there starts EnvKit's exe, which
//!   (single instance) brings the running window to front. The AppUserModelID is the bundle
//!   identifier (com.envkit.app), which the NSIS installer puts on the Start-menu shortcut, so an
//!   installed EnvKit shows its own name and icon. Run from `target\debug` / `target\release`
//!   the plugin uses PowerShell's id instead (the toast says "Windows PowerShell"); an exe that
//!   was never installed and runs from elsewhere may have its toasts dropped by Windows.
//! - macOS: NSUserNotification's click, as long as EnvKit runs; the notice is attributed to the
//!   bundle identifier (in `tauri dev`, to Terminal).
//! - Linux: the notification server's `default` action (GNOME, KDE, most others); a server
//!   without actions still shows the notification, and the click then does nothing.
//!
//! The desktop plugin reports the permission as granted on every desktop OS (the OS has its own
//! per-app switch, which an app can't read through it), so "denied" is only reached where the
//! plugin says so.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use envkit_core::base::sync::Lock;
use serde_json::Value;
use tauri::plugin::PermissionState;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::Shared;

/// How many notice ids are remembered (one toast per incident) and how many shown notifications
/// keep their click target.
const REMEMBER: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Permission {
    /// Not asked yet: asked at the first notice that would show.
    #[default]
    Unknown,
    Granted,
    Denied,
}

impl Permission {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Permission::Unknown => "unknown",
            Permission::Granted => "granted",
            Permission::Denied => "denied",
        }
    }
}

/// What to do with one notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Nothing: not wanted, already raised, the user is looking, or the permission was denied.
    Skip,
    /// The click-through runner (ENVKIT_UI_REPORT): recorded instead of shown.
    Record,
    /// Ask the OS permission first, then show when granted.
    Ask,
    Show,
}

/// The dispatch decision, kept pure for the tests.
/// `wants`: the user wants this notice (a mail: the Mailpit bell). `seen`: a notice with this id was handled before.
pub(crate) fn decide(wants: bool, seen: bool, looking: bool, recording: bool, permission: Permission) -> Decision {
    if !wants || seen || looking {
        return Decision::Skip;
    }
    if recording {
        return Decision::Record;
    }
    match permission {
        Permission::Denied => Decision::Skip,
        Permission::Unknown => Decision::Ask,
        Permission::Granted => Decision::Show,
    }
}

#[derive(Default)]
pub(crate) struct State {
    permission: Mutex<Permission>,
    /// Notice keys (`kind:id`) already handled, oldest first.
    seen: Mutex<VecDeque<String>>,
    next_id: AtomicI32,
    /// Shown notifications by plugin id: the notice a click opens.
    targets: Mutex<HashMap<i32, Value>>,
}

impl State {
    pub(crate) fn permission(&self) -> Permission {
        *self.permission.guard()
    }

    /// Marks `key` handled; false when it already was.
    pub(crate) fn first_time(&self, key: &str) -> bool {
        let mut seen = self.seen.guard();
        if seen.iter().any(|k| k == key) {
            return false;
        }
        seen.push_back(key.to_string());
        while seen.len() > REMEMBER {
            seen.pop_front();
        }
        true
    }

    fn remember_target(&self, notice: Value) -> i32 {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        let mut targets = self.targets.guard();
        if targets.len() >= REMEMBER {
            if let Some(oldest) = targets.keys().min().copied() {
                targets.remove(&oldest);
            }
        }
        targets.insert(id, notice);
        id
    }

    fn take_target(&self, id: i32) -> Option<Value> {
        self.targets.guard().remove(&id)
    }
}

/// The main window is visible and focused: the in-app toast is enough.
fn looking(app: &AppHandle) -> bool {
    app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false))
}

fn recording() -> bool {
    envkit_core::base::seams::var_os("ENVKIT_UI_REPORT").is_some()
}

/// Asks the plugin once; the answer is kept for the rest of the run.
fn ask(app: &AppHandle, state: &State) -> Permission {
    let n = app.notification();
    let answer = match n.permission_state() {
        Ok(PermissionState::Granted) => Permission::Granted,
        Ok(PermissionState::Denied) => Permission::Denied,
        Ok(_) => match n.request_permission() {
            Ok(PermissionState::Granted) => Permission::Granted,
            _ => Permission::Denied,
        },
        Err(_) => Permission::Denied,
    };
    *state.permission.guard() = answer;
    crate::trace(&format!("notifications permission={}", answer.as_str()));
    answer
}

/// Raises the desktop notice for `notice` ({kind?, id, title, body, open?}) when the rules allow.
pub(crate) fn raise(app: &AppHandle, shared: &Shared, wants: bool, notice: Value) {
    let kind = notice["kind"].as_str().unwrap_or("mail");
    let Some(id) = notice["id"].as_str() else { return };
    let title = notice["title"].as_str().unwrap_or_default().to_string();
    let body = notice["body"].as_str().unwrap_or_default().to_string();
    let state = &shared.os_notices;
    // Only a notice that is wanted counts as handled, so a mail raised later with the bell on
    // still shows.
    let seen = wants && !state.first_time(&format!("{kind}:{id}"));
    let decision = decide(wants, seen, looking(app), recording(), state.permission());
    let show = match decision {
        Decision::Skip => false,
        Decision::Record => {
            shared.notices.guard().push(notice);
            let _ = crate::report_line(&format!("notice {title} — {body}"));
            return;
        }
        Decision::Ask => ask(app, state) == Permission::Granted,
        Decision::Show => true,
    };
    if !show {
        return;
    }
    let pid = state.remember_target(notice);
    let mut builder = app.notification().builder().id(pid).title(title);
    if !body.is_empty() {
        builder = builder.body(body);
    }
    if let Err(e) = builder.show() {
        state.take_target(pid);
        crate::trace(&format!("notification not shown: {e}"));
    }
}

/// Registers the click handler (once, at setup): a click shows the window and opens the notice's
/// target; a notification whose target is unknown still brings EnvKit to front.
pub(crate) fn on_click(app: &AppHandle, shared: Arc<Shared>) {
    let handle = app.clone();
    let _ = app.notification().on_action(move |performed| {
        if performed.action_id() != "tap" {
            return;
        }
        let target = performed.notification().and_then(|n| shared.os_notices.take_target(n.id()));
        let app = handle.clone();
        let shared = shared.clone();
        // The plugin calls this on its own waiting thread; the window work goes to the main
        // thread through Tauri, the op to the async runtime.
        tauri::async_runtime::spawn(async move {
            match target {
                Some(notice) => {
                    if let Err(e) = crate::notice_clicked(&app, &shared, &notice).await {
                        crate::trace(&format!("notice click: {e}"));
                    }
                }
                None => crate::show_main(&app),
            }
        });
    });
}

/// `granted`, `denied` or `unknown` (not asked yet), for an extension's own page.
#[cfg(feature = "private-extensions")]
#[tauri::command]
pub(crate) fn desktop_notices_state(state: tauri::State<'_, Arc<Shared>>) -> String {
    state.os_notices.permission().as_str().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unwanted_notice_raises_no_os_notice() {
        for p in [Permission::Unknown, Permission::Granted, Permission::Denied] {
            assert_eq!(decide(false, false, false, false, p), Decision::Skip);
        }
    }

    #[test]
    fn a_denied_permission_makes_no_os_call() {
        assert_eq!(decide(true, false, false, false, Permission::Denied), Decision::Skip);
    }

    #[test]
    fn the_permission_is_asked_at_the_first_notice_then_shown() {
        assert_eq!(decide(true, false, false, false, Permission::Unknown), Decision::Ask);
        assert_eq!(decide(true, false, false, false, Permission::Granted), Decision::Show);
    }

    #[test]
    fn nothing_while_the_user_looks_and_recorded_under_the_runner() {
        assert_eq!(decide(true, false, true, false, Permission::Granted), Decision::Skip);
        assert_eq!(decide(true, false, false, true, Permission::Unknown), Decision::Record);
    }

    #[test]
    fn one_toast_per_incident() {
        let s = State::default();
        assert!(s.first_time("alert:a1"));
        assert!(!s.first_time("alert:a1"));
        assert!(s.first_time("mail:a1"), "a mail and an alert with the same id are different notices");
        assert_eq!(decide(true, !s.first_time("alert:a1"), false, false, Permission::Granted), Decision::Skip);
        for i in 0..REMEMBER {
            s.first_time(&format!("x:{i}"));
        }
        assert!(s.seen.guard().len() <= REMEMBER);
    }

    #[test]
    fn a_click_finds_its_notice_once() {
        let s = State::default();
        let a = s.remember_target(serde_json::json!({ "kind": "alert", "id": "a1", "site": "shop" }));
        let b = s.remember_target(serde_json::json!({ "kind": "mail", "id": "m1" }));
        assert_ne!(a, b);
        assert_eq!(s.take_target(a).map(|n| n["site"].clone()), Some(serde_json::json!("shop")));
        assert!(s.take_target(a).is_none());
        for i in 0..(REMEMBER + 5) {
            s.remember_target(serde_json::json!({ "id": i.to_string() }));
        }
        assert!(s.targets.guard().len() <= REMEMBER);
    }
}
