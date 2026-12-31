//! The tray / menu-bar icon. Electron (src/main/tray.ts) has a native menu (Open EnvKit,
//! Settings, Quit) and, on a left click, the popover (ui/src/tray.tsx) with the stack's
//! status and Start all / Stop all. The native menu here also carries the popover's
//! stack line and its Start all / Stop all in it (Linux's appindicator gives no click events, so
//! everything has to be in the menu there). Left click (Windows, macOS) opens the popover
//! (popover.rs, tray.html), a double click the window.
//! The status line follows the daemon's pushed `service` events; nothing polls.
//! The texts are the page's language: the renderer sends them (tray.setLabels, tray-labels.ts)
//! and they are kept in `tray-labels.json` next to the window state, so the next launch builds
//! the menu in that language before any page has loaded (envkit-releases #223).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use envkit_core::base::sync::Lock;
use serde_json::{json, Value};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::Shared;

/// The menu, top to bottom (after the status line). Labels as Electron's menu and popover
/// (en: tray.openEnvKit, topbar.startAll / stopAll, nav.settings, tray.quit); the English ones
/// until the page sends its language's (Labels).
pub const ITEMS: &[(&str, &str)] = &[("open", "Open EnvKit"), ("start-all", "Start all"), ("stop-all", "Stop all"), ("settings", "Settings"), ("quit", "Quit")];

const LABELS_FILE: &str = "tray-labels.json";
/// A label longer than this is not a menu label (a broken locale file): English stays.
const LABEL_MAX: usize = 200;

/// The menu's texts in the app's language. `running_of` keeps `{{running}}` / `{{total}}` and
/// `failed_count` `{{n}}` (the locale strings tray.runningOf / tray.failedCount as they are).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    pub open: String,
    pub start_all: String,
    pub stop_all: String,
    pub settings: String,
    pub quit: String,
    pub no_services: String,
    pub running_of: String,
    pub failed_count: String,
    pub disconnected: String,
    pub connecting: String,
    /// Asked on closing the window where the desktop has no tray (`{no_tray}` / quit / cancel).
    pub no_tray: String,
    /// Said when Windows' WebView2 does not start, so no window can open.
    pub no_window: String,
    pub cancel: String,
    /// The desktop notice for an automatic site backup that failed (`backup_body` keeps `{{site}}`).
    pub backup_title: String,
    pub backup_body: String,
}

impl Default for Labels {
    fn default() -> Self {
        Labels {
            open: "Open EnvKit".into(),
            start_all: "Start all".into(),
            stop_all: "Stop all".into(),
            settings: "Settings".into(),
            quit: "Quit".into(),
            no_services: "No services installed yet".into(),
            running_of: "{{running}} of {{total}} running".into(),
            failed_count: "{{n}} failed".into(),
            disconnected: "EnvKit engine is not connected".into(),
            connecting: "Connecting…".into(),
            no_tray: "This desktop has no tray, so EnvKit can't stay open without its window. Quit EnvKit and stop its services? To keep them running, minimize the window instead.".into(),
            no_window: "The EnvKit window can't open: Microsoft Edge WebView2 didn't start. Your services are not affected. Restart Windows, or repair WebView2 Runtime in Windows Settings > Apps.".into(),
            cancel: "Cancel".into(),
            backup_title: "Automatic backup problem".into(),
            backup_body: "EnvKit couldn't make a complete backup of {{site}}. Open EnvKit to see why.".into(),
        }
    }
}

const KEYS: [&str; 15] = ["open", "startAll", "stopAll", "settings", "quit", "noServices", "runningOf", "failedCount", "disconnected", "connecting", "noTray", "noWindow", "cancel", "backupTitle", "backupBody"];

impl Labels {
    fn slot(&mut self, key: &str) -> Option<&mut String> {
        Some(match key {
            "open" => &mut self.open,
            "startAll" => &mut self.start_all,
            "stopAll" => &mut self.stop_all,
            "settings" => &mut self.settings,
            "quit" => &mut self.quit,
            "noServices" => &mut self.no_services,
            "runningOf" => &mut self.running_of,
            "failedCount" => &mut self.failed_count,
            "disconnected" => &mut self.disconnected,
            "connecting" => &mut self.connecting,
            "noTray" => &mut self.no_tray,
            "noWindow" => &mut self.no_window,
            "cancel" => &mut self.cancel,
            "backupTitle" => &mut self.backup_title,
            "backupBody" => &mut self.backup_body,
            _ => return None,
        })
    }

    /// The page's labels (camelCase keys). A missing, empty, over-long or multi-line text keeps
    /// the English one, and so does a count template without its placeholders (the status line
    /// would lose its numbers).
    pub fn from_json(v: &Value) -> Labels {
        let mut out = Labels::default();
        for key in KEYS {
            let Some(text) = v[key].as_str().map(str::trim) else { continue };
            if text.is_empty() || text.chars().count() > LABEL_MAX || text.contains(['\n', '\r']) {
                continue;
            }
            let needs: &[&str] = match key {
                "runningOf" => &["{{running}}", "{{total}}"],
                "failedCount" => &["{{n}}"],
                "backupBody" => &["{{site}}"],
                _ => &[],
            };
            if !needs.iter().all(|n| text.contains(n)) {
                continue;
            }
            if let Some(slot) = out.slot(key) {
                *slot = text.to_string();
            }
        }
        out
    }

    fn to_json(&self) -> Value {
        let mut copy = self.clone();
        let mut map = serde_json::Map::new();
        for key in KEYS {
            if let Some(slot) = copy.slot(key) {
                map.insert(key.to_string(), Value::String(std::mem::take(slot)));
            }
        }
        Value::Object(map)
    }

    /// A menu item's text by its ITEMS id.
    pub fn item(&self, id: &str) -> &str {
        match id {
            "open" => &self.open,
            "start-all" => &self.start_all,
            "stop-all" => &self.stop_all,
            "settings" => &self.settings,
            "quit" => &self.quit,
            _ => "",
        }
    }
}

/// What the status line shows, kept so a language change redraws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Connecting,
    Disconnected,
    Counts(Counts),
    /// An engine error, as the engine wrote it.
    Text(String),
}

impl Line {
    pub fn render(&self, l: &Labels) -> String {
        match self {
            Line::Connecting => l.connecting.clone(),
            Line::Disconnected => l.disconnected.clone(),
            Line::Counts(c) => summary(*c, l),
            Line::Text(t) => t.clone(),
        }
    }
}

/// The menu's items and texts (managed once the icon is built).
struct TrayMenu {
    status: MenuItem<Wry>,
    items: Vec<(&'static str, MenuItem<Wry>)>,
    labels: Mutex<Labels>,
    line: Mutex<Line>,
}

fn labels_file(app: &AppHandle) -> Option<PathBuf> {
    let shared = app.try_state::<Arc<Shared>>()?;
    let dir = shared.window.dir()?;
    Some(dir.join(LABELS_FILE))
}

fn saved_labels(app: &AppHandle) -> Labels {
    labels_file(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map_or_else(Labels::default, |v| Labels::from_json(&v))
}

/// tray.setLabels: the menu in the page's language, kept for the next launch.
pub fn set_labels(app: &AppHandle, v: &Value) {
    let labels = Labels::from_json(v);
    if let Some(menu) = app.try_state::<TrayMenu>() {
        if *menu.labels.guard() == labels {
            return;
        }
        for (id, item) in &menu.items {
            let _ = item.set_text(labels.item(id));
        }
        *menu.labels.guard() = labels.clone();
        let line = menu.line.guard().clone();
        if let Some(shared) = app.try_state::<Arc<Shared>>() {
            show(app, &shared, &line.render(&labels));
        }
    }
    if let Some(path) = labels_file(app) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, labels.to_json().to_string());
    }
    crate::trace("tray labels");
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub running: usize,
    pub total: usize,
    pub failed: usize,
}

/// The services the Dashboard and the popover count: installed top-level services, without the
/// per-version entries (PHP pools `php-8.x`, extra MySQL instances), web servers that aren't in
/// use, a MinIO that SILO replaced, and FTP (it comes with EnvKit) while it is off.
pub fn counts(status: &Value) -> Counts {
    let mut c = Counts::default();
    let empty = vec![];
    let services = status["services"].as_array().unwrap_or(&empty);
    let web = status["webServer"].as_str().unwrap_or("nginx");
    let extra_web = status["extraWebServers"].as_array().unwrap_or(&empty);
    let minio_replaced = services.iter().any(|s| s["replacesMinio"] == Value::Bool(true));
    for s in services {
        let id = s["id"].as_str().unwrap_or("");
        let unused = match id {
            "nginx" | "apache" | "caddy" | "frankenphp" => id != web && !extra_web.iter().any(|e| e["id"] == id),
            "minio" => minio_replaced,
            _ => false,
        };
        if (unused && s["state"] != "running") || (id == "ftp" && s["state"] == "stopped") {
            continue;
        }
        let pool = id.split_once('-').is_some_and(|(head, ver)| (head == "php" || head == "mysql") && ver.starts_with(|ch: char| ch.is_ascii_digit()));
        // phpMyAdmin (kind tool) and the language runtimes (kind language) run no process.
        if s["installed"] != Value::Bool(true) || s["kind"] == "mysql-instance" || s["kind"] == "tool" || s["kind"] == "language" || pool {
            continue;
        }
        c.total += 1;
        match s["state"].as_str() {
            Some("running") => c.running += 1,
            Some("failed") => c.failed += 1,
            _ => {}
        }
    }
    c
}

/// The status line: the popover's meter (tray.runningOf) and summary (tray.failedCount /
/// tray.noServices).
pub fn summary(c: Counts, l: &Labels) -> String {
    if c.total == 0 {
        return l.no_services.clone();
    }
    let base = l.running_of.replace("{{running}}", &c.running.to_string()).replace("{{total}}", &c.total.to_string());
    if c.failed > 0 {
        format!("{base} · {}", l.failed_count.replace("{{n}}", &c.failed.to_string()))
    } else {
        base
    }
}

/// What closing the window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnClose {
    /// EnvKit goes on in the tray.
    Hide,
    /// The window ends; the daemon and its services go on.
    Exit,
    /// There is no tray to come back from: Quit, after asking.
    AskToQuit,
}

pub fn on_close(close_to_tray: bool, tray_host: bool) -> OnClose {
    match (close_to_tray, tray_host) {
        (false, _) => OnClose::Exit,
        (true, true) => OnClose::Hide,
        (true, false) => OnClose::AskToQuit,
    }
}

/// Whether the desktop shows tray icons. Linux: a StatusNotifierWatcher on the session bus
/// (GNOME has none without an extension); the icon is created without an error either way.
#[cfg(target_os = "linux")]
pub fn has_host() -> bool {
    let ask = || -> zbus::Result<bool> {
        let bus = zbus::blocking::Connection::session()?;
        let names = zbus::blocking::fdo::DBusProxy::new(&bus)?;
        Ok(names.name_has_owner("org.kde.StatusNotifierWatcher".try_into()?)?)
    };
    ask().unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
pub fn has_host() -> bool {
    true
}

/// The desktop notice for an `app.warning` about an automatic site backup, in the page's language;
/// a click opens the site's Backups. None for any other warning.
pub fn backup_notice(app: &AppHandle, warning: &Value) -> Option<Value> {
    let l = app.try_state::<TrayMenu>().map_or_else(|| saved_labels(app), |m| m.labels.guard().clone());
    backup_notice_in(&l, warning)
}

fn backup_notice_in(l: &Labels, warning: &Value) -> Option<Value> {
    if warning["source"] != "backup" {
        return None;
    }
    let body = l.backup_body.replace("{{site}}", warning["site"].as_str()?);
    Some(serde_json::json!({ "kind": "backup", "id": warning["id"], "title": l.backup_title, "body": body, "route": warning["route"] }))
}

/// Closing without a tray: Quit (as the tray's) after asking; Cancel leaves the window open.
pub fn ask_to_quit(app: &AppHandle) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let l = app.try_state::<TrayMenu>().map_or_else(|| saved_labels(app), |m| m.labels.guard().clone());
    let handle = app.clone();
    app.dialog().message(l.no_tray).title("EnvKit").kind(MessageDialogKind::Warning).buttons(MessageDialogButtons::OkCancelCustom(l.quit, l.cancel)).show(move |quit| {
        if quit {
            action(&handle, "quit");
        }
    });
}

/// Says that no window can open, in a native message (there is no page to say it). One at a time:
/// clicks on the icon while it is up add none.
pub fn say_no_window(app: &AppHandle) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    static OPEN: AtomicBool = AtomicBool::new(false);
    if crate::under_runner() || OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    let l = app.try_state::<TrayMenu>().map_or_else(|| saved_labels(app), |m| m.labels.guard().clone());
    app.dialog().message(l.no_window).title("EnvKit").kind(MessageDialogKind::Error).buttons(MessageDialogButtons::Ok).show(|_| OPEN.store(false, Ordering::SeqCst));
}

/// Creates the icon. A failure (no tray host, a missing library) is logged and the window goes
/// on without it.
pub fn build(app: &AppHandle) {
    if let Err(e) = try_build(app) {
        crate::error_report::console_error(format!("EnvKit: no tray icon: {e}"));
        crate::trace(&format!("tray failed {e}"));
    }
}

fn try_build(app: &AppHandle) -> tauri::Result<()> {
    let labels = saved_labels(app);
    let status = MenuItem::with_id(app, "status", &labels.connecting, false, None::<&str>)?;
    let mut items: Vec<MenuItem<Wry>> = vec![];
    for (id, _) in ITEMS {
        items.push(MenuItem::with_id(app, *id, labels.item(id), true, None::<&str>)?);
    }
    let sep = || PredefinedMenuItem::separator(app);
    let (s1, s2, s3) = (sep()?, sep()?, sep()?);
    // status | Open | Start all, Stop all | Settings | Quit
    let menu = Menu::with_items(app, &[&status, &s1, &items[0], &items[1], &items[2], &s2, &items[3], &s3, &items[4]])?;
    let mut b = TrayIconBuilder::with_id("main")
        .tooltip(envkit_core::base::identity::IDENTITY.name)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| action(app, ev.id().as_ref()))
        .on_tray_icon_event(|tray, ev| match ev {
            // Electron: a left click toggles the popover next to the icon (Windows notification
            // area, macOS menu bar), a double click opens the window. The menu stays on the right
            // click there, and is the only way in on Linux (appindicator sends no clicks).
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } => {
                let app = tray.app_handle();
                let scale = app.primary_monitor().ok().flatten().map_or(1.0, |m| m.scale_factor());
                let at = rect.position.to_physical::<f64>(scale);
                let size = rect.size.to_physical::<f64>(scale);
                crate::popover::toggle(app, Some(crate::popover::Area { x: at.x, y: at.y, width: size.width, height: size.height }));
            }
            TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => {
                crate::popover::on_double_click(tray.app_handle());
                crate::show_main(tray.app_handle());
            }
            _ => {}
        });
    // Settings → General → Tray icon (tray_icon.rs): the colour mark, or a monochrome glyph
    // (macOS: a template image the menu bar recolours, its default as in Electron's
    // tray-template.ts; Windows: white or black for the taskbar's theme).
    let glyph = crate::tray_icon::current(app);
    if let Some((icon, template)) = crate::tray_icon::image(app, glyph) {
        b = b.icon(icon).icon_as_template(template);
    }
    b.build(app)?;
    crate::tray_icon::built(app, glyph);
    let items = ITEMS.iter().map(|(id, _)| *id).zip(items).collect();
    app.manage(TrayMenu { status, items, labels: Mutex::new(labels), line: Mutex::new(Line::Connecting) });
    crate::trace("tray built");
    Ok(())
}

fn set_status(app: &AppHandle, shared: &Shared, line: Line) {
    let text = match app.try_state::<TrayMenu>() {
        Some(menu) => {
            let text = line.render(&menu.labels.guard());
            *menu.line.guard() = line;
            text
        }
        None => line.render(&Labels::default()),
    };
    show(app, shared, &text);
}

fn show(app: &AppHandle, shared: &Shared, text: &str) {
    *shared.tray_status.guard() = text.to_string();
    if let Some(menu) = app.try_state::<TrayMenu>() {
        let _ = menu.status.set_text(text);
    }
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(format!("{} — {text}", envkit_core::base::identity::IDENTITY.name)));
    }
    crate::trace(&format!("tray status {text}"));
}

/// Re-reads the status a moment after a change (a burst of `service` events gives one read).
pub fn refresh_soon(app: &AppHandle, shared: &Arc<Shared>) {
    let gen = shared.tray_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let (app, shared) = (app.clone(), shared.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if shared.tray_gen.load(Ordering::SeqCst) == gen {
            refresh(&app, &shared).await;
        }
    });
}

pub async fn refresh(app: &AppHandle, shared: &Shared) {
    let client = shared.client.guard().clone();
    let line = match client {
        None => Line::Disconnected,
        Some(c) => match c.call("status", Value::Null).await {
            Ok(st) => Line::Counts(counts(&st)),
            Err(e) => Line::Text(e.message),
        },
    };
    set_status(app, shared, line);
}

pub fn disconnected(app: &AppHandle, shared: &Shared) {
    set_status(app, shared, Line::Disconnected);
}

/// A menu item (or the runner's ui_tray_click).
pub fn action(app: &AppHandle, id: &str) {
    let Some(shared) = app.try_state::<Arc<Shared>>().map(|s| s.inner().clone()) else { return };
    crate::trace(&format!("tray click {id}"));
    match id {
        "open" => crate::show_main(app),
        "settings" => crate::navigate(app, "/settings"),
        "start-all" | "stop-all" => {
            let app = app.clone();
            let id = id.to_string();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = start_stop(&shared, &id).await {
                    // The popover shows a failed action inline for a few seconds; here it is
                    // the status line until the next refresh.
                    set_status(&app, &shared, Line::Text(e));
                    tokio::time::sleep(Duration::from_secs(6)).await;
                }
                refresh(&app, &shared).await;
            });
        }
        "quit" => crate::quit(app, &shared),
        _ => {}
    }
}

/// The popover's Start all / Stop all (envkit.start / envkit.stop in the bridge: low ports
/// first when the web server needs them).
async fn start_stop(shared: &Shared, id: &str) -> Result<(), String> {
    let client = shared.client.guard().clone().ok_or("EnvKit engine (envkitd) is not connected")?;
    let call = |name: &'static str| {
        let c = client.clone();
        async move { c.call(name, json!({})).await.map_err(|e| e.message) }
    };
    if id == "start-all" {
        let st = call("status").await?;
        if st["lowPorts"]["needed"] == Value::Bool(true) && st["lowPorts"]["ready"] != Value::Bool(true) {
            call("ports.enableLow").await?;
        }
        call("services.startAll").await?;
    } else {
        call("services.stopAll").await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_installed_top_level_services_only() {
        let st = json!({ "services": [
            { "id": "nginx", "installed": true, "state": "running" },
            { "id": "php", "installed": true, "state": "running" },
            { "id": "php-8.3", "installed": true, "state": "running" },
            { "id": "mysql", "installed": true, "state": "failed" },
            { "id": "mysql-8.4", "kind": "mysql-instance", "installed": true, "state": "running" },
            { "id": "redis", "installed": true, "state": "stopped" },
            { "id": "mongodb", "installed": false, "state": "stopped" },
            { "id": "php-fpm-x", "installed": true, "state": "backoff" },
        ]});
        assert_eq!(counts(&st), Counts { running: 2, total: 5, failed: 1 });
        assert_eq!(counts(&json!({})), Counts::default());
    }

    #[test]
    fn counts_as_the_dashboard_does() {
        let st = |extra: Value, web: &str, ftp: &str| {
            let mut services: Vec<Value> = ["nginx", "caddy", "apache", "redis"].iter().map(|id| json!({ "id": id, "installed": true, "state": if *id == "nginx" { "running" } else { "stopped" } })).collect();
            services.push(json!({ "id": "ftp", "installed": true, "state": ftp }));
            json!({ "services": services, "webServer": web, "extraWebServers": extra })
        };
        assert_eq!(counts(&st(json!([]), "nginx", "stopped")), Counts { running: 1, total: 2, failed: 0 });
        assert_eq!(counts(&st(json!([{ "id": "caddy" }]), "nginx", "running")), Counts { running: 2, total: 4, failed: 0 });
        assert_eq!(counts(&st(json!([]), "apache", "failed")), Counts { running: 1, total: 4, failed: 1 }, "one that still runs counts");
        let minio = |replaced: bool| json!({ "services": [{ "id": "minio", "installed": true, "state": "stopped" }, { "id": "silo", "installed": true, "state": "running", "replacesMinio": replaced }] });
        assert_eq!((counts(&minio(true)).total, counts(&minio(false)).total), (1, 2));
    }

    #[test]
    fn summary_lines() {
        let en = Labels::default();
        assert_eq!(summary(Counts::default(), &en), "No services installed yet");
        assert_eq!(summary(Counts { running: 3, total: 3, failed: 0 }, &en), "3 of 3 running");
        assert_eq!(summary(Counts { running: 0, total: 4, failed: 0 }, &en), "0 of 4 running");
        assert_eq!(summary(Counts { running: 2, total: 5, failed: 1 }, &en), "2 of 5 running · 1 failed");
    }

    // envkit-releases #223: the tray menu stayed English in a Russian UI.
    #[test]
    fn labels_from_the_page() {
        let ru = Labels::from_json(&json!({
            "open": "Открыть EnvKit", "startAll": "Start", "stopAll": "Stop",
            "settings": "Einstellungen", "quit": "Beenden", "noServices": "none",
            "runningOf": "{{running}} / {{total}}", "failedCount": "errors: {{n}}",
            "disconnected": "offline", "connecting": "wait",
        }));
        assert_eq!(ru.item("open"), "Открыть EnvKit");
        assert_eq!(ru.item("quit"), "Beenden");
        assert_eq!(summary(Counts { running: 2, total: 5, failed: 1 }, &ru), "2 / 5 · errors: 1");
        assert_eq!(summary(Counts::default(), &ru), "none");
        assert_eq!(Line::Disconnected.render(&ru), "offline");
        assert_eq!(Line::Connecting.render(&ru), "wait");
        assert_eq!(Line::Text("boom".into()).render(&ru), "boom");
        // Saved and read back the same.
        assert_eq!(Labels::from_json(&ru.to_json()), ru);
    }

    #[test]
    fn closing_without_a_tray_asks_instead_of_hiding() {
        assert_eq!(on_close(true, true), OnClose::Hide);
        assert_eq!(on_close(true, false), OnClose::AskToQuit);
        assert_eq!((on_close(false, true), on_close(false, false)), (OnClose::Exit, OnClose::Exit));
        assert!(cfg!(target_os = "linux") || has_host());
        assert_eq!(Labels::from_json(&json!({ "noTray": "Нет трея", "cancel": "Отмена" })).no_tray, "Нет трея");
    }

    #[test]
    fn a_backup_warning_is_a_notice_in_the_pages_language() {
        let ru = Labels::from_json(&json!({ "backupTitle": "Копия", "backupBody": "Сайт {{site}}" }));
        let w = json!({ "source": "backup", "id": "a:1", "site": "shop", "route": "/sites/shop?tab=backups" });
        assert_eq!(backup_notice_in(&ru, &w), Some(json!({ "kind": "backup", "id": "a:1", "title": "Копия", "body": "Сайт shop", "route": "/sites/shop?tab=backups" })));
        assert_eq!(backup_notice_in(&ru, &json!({ "source": "hosts", "site": "shop" })), None);
        assert_eq!(Labels::from_json(&json!({ "backupBody": "no name" })).backup_body, Labels::default().backup_body);
    }

    /// A label over the limit would silently stay English.
    #[test]
    fn the_messages_fit_a_label() {
        let en = Labels::default();
        assert!(en.no_window.chars().count() <= LABEL_MAX && en.no_tray.chars().count() <= LABEL_MAX);
        assert_eq!(Labels::from_json(&json!({ "noWindow": "Окно не открывается" })).no_window, "Окно не открывается");
    }

    #[test]
    fn bad_labels_keep_english() {
        let en = Labels::default();
        let l = Labels::from_json(&json!({
            "open": "", "startAll": 5, "stopAll": "a\nb", "settings": "x".repeat(LABEL_MAX + 1),
            "runningOf": "{{running}} running", "failedCount": "failed",
        }));
        assert_eq!(l, en);
        assert_eq!(Labels::from_json(&json!(null)), en);
        assert_eq!(Labels::from_json(&json!({ "quit": "  Beenden " })).quit, "Beenden");
    }
}
