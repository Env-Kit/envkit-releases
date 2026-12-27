//! macOS menu bar. Without it the standard Mac shortcuts do nothing or the wrong thing: Tauri's
//! default menu has no Settings (⌘,), no Show All, no Find, no Help link, and its Quit is
//! NSApp's terminate:, which ends the window process without stopping the services the way the
//! tray's Quit does.
//!
//! The layout is a plain list ([`spec`]), so it is unit-tested on every OS; [`build`] turns it
//! into a Tauri menu on macOS only (Windows and Linux are frameless windows with no menu bar,
//! their Ctrl shortcuts live in the page: lib/app-shortcuts.ts).
//!
//! Keys the page handles itself (⌘F on a page with a search box, ⌘R, ⌘[ / ⌘]) reach the page
//! first: WKWebView gives a key equivalent to the menu only when the page did not
//! preventDefault it. The menu items still work with a mouse click, and send the same command.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use std::sync::atomic::{AtomicU32, Ordering};

use envkit_core::base::identity::IDENTITY;

/// A menu item EnvKit handles itself (the rest are AppKit's own actions, [`Std`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmd {
    Settings,
    Quit,
    Find,
    PastePlain,
    Refresh,
    Back,
    Forward,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Docs,
}

pub const ALL_CMDS: [Cmd; 11] = [Cmd::Settings, Cmd::Quit, Cmd::Find, Cmd::PastePlain, Cmd::Refresh, Cmd::Back, Cmd::Forward, Cmd::ZoomIn, Cmd::ZoomOut, Cmd::ZoomReset, Cmd::Docs];

impl Cmd {
    /// The menu item id. Prefixed, so a tray item id ("settings", "quit") never matches.
    pub fn id(self) -> &'static str {
        match self {
            Cmd::Settings => "appmenu:settings",
            Cmd::Quit => "appmenu:quit",
            Cmd::Find => "appmenu:find",
            Cmd::PastePlain => "appmenu:paste-plain",
            Cmd::Refresh => "appmenu:refresh",
            Cmd::Back => "appmenu:back",
            Cmd::Forward => "appmenu:forward",
            Cmd::ZoomIn => "appmenu:zoom-in",
            Cmd::ZoomOut => "appmenu:zoom-out",
            Cmd::ZoomReset => "appmenu:zoom-reset",
            Cmd::Docs => "appmenu:docs",
        }
    }

    pub fn from_id(id: &str) -> Option<Cmd> {
        ALL_CMDS.into_iter().find(|c| c.id() == id)
    }

    /// The command the page runs (`window.command` event, envkit.window.onCommand), for the
    /// items whose work is in the page.
    pub fn page_command(self) -> Option<&'static str> {
        match self {
            Cmd::Find => Some("find"),
            Cmd::PastePlain => Some("pastePlain"),
            Cmd::Refresh => Some("refresh"),
            Cmd::Back => Some("back"),
            Cmd::Forward => Some("forward"),
            _ => None,
        }
    }
}

/// AppKit's own items (Tauri's predefined menu items).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Std {
    About,
    Services,
    Hide,
    HideOthers,
    ShowAll,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Fullscreen,
    Minimize,
    Zoom,
    CloseWindow,
    BringAllToFront,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Sep,
    Std(Std),
    /// Label, accelerator (Tauri's syntax).
    Item(Cmd, &'static str, Option<&'static str>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Plain,
    /// NSApp's Window menu: macOS adds the window list.
    Window,
    /// NSApp's Help menu: macOS adds the search box.
    Help,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sub {
    pub title: &'static str,
    pub role: Role,
    pub entries: Vec<Entry>,
}

pub const DOCS_URL: &str = "https://envkit.net/docs";

/// The menu bar, in order. The first submenu is the app menu (macOS titles it with the app name).
pub fn spec() -> Vec<Sub> {
    use Entry::{Item, Sep};
    let s = Entry::Std;
    vec![
        Sub {
            title: IDENTITY.name,
            role: Role::Plain,
            entries: vec![
                s(Std::About),
                Sep,
                Item(Cmd::Settings, "Settings…", Some("CmdOrCtrl+,")),
                Sep,
                s(Std::Services),
                Sep,
                s(Std::Hide),
                s(Std::HideOthers),
                s(Std::ShowAll),
                Sep,
                Item(Cmd::Quit, "Quit EnvKit", Some("CmdOrCtrl+Q")),
            ],
        },
        Sub {
            title: "Edit",
            role: Role::Plain,
            entries: vec![
                s(Std::Undo),
                s(Std::Redo),
                Sep,
                s(Std::Cut),
                s(Std::Copy),
                s(Std::Paste),
                Item(Cmd::PastePlain, "Paste and Match Style", Some("Alt+Shift+CmdOrCtrl+V")),
                s(Std::SelectAll),
                Sep,
                Item(Cmd::Find, "Find…", Some("CmdOrCtrl+F")),
            ],
        },
        Sub {
            title: "View",
            role: Role::Plain,
            entries: vec![
                Item(Cmd::Refresh, "Refresh", Some("CmdOrCtrl+R")),
                Sep,
                Item(Cmd::Back, "Back", Some("CmdOrCtrl+[")),
                Item(Cmd::Forward, "Forward", Some("CmdOrCtrl+]")),
                Sep,
                Item(Cmd::ZoomReset, "Actual Size", Some("CmdOrCtrl+0")),
                Item(Cmd::ZoomIn, "Zoom In", Some("CmdOrCtrl+=")),
                Item(Cmd::ZoomOut, "Zoom Out", Some("CmdOrCtrl+-")),
                Sep,
                s(Std::Fullscreen),
            ],
        },
        Sub {
            title: "Window",
            role: Role::Window,
            entries: vec![s(Std::Minimize), s(Std::Zoom), Sep, s(Std::CloseWindow), Sep, s(Std::BringAllToFront)],
        },
        Sub { title: "Help", role: Role::Help, entries: vec![Item(Cmd::Docs, "EnvKit Documentation", None)] },
    ]
}

/// Page zoom steps, in percent (the browsers' list, trimmed).
pub const ZOOM_STEPS: [u32; 11] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];

/// The next zoom level from `cur` (+1 in, -1 out, 0 reset). A level between steps moves to the
/// nearest step in that direction.
pub fn next_zoom(cur: u32, dir: i32) -> u32 {
    match dir.signum() {
        0 => 100,
        1 => ZOOM_STEPS.iter().copied().find(|&z| z > cur).unwrap_or(ZOOM_STEPS[ZOOM_STEPS.len() - 1]),
        _ => ZOOM_STEPS.iter().rev().copied().find(|&z| z < cur).unwrap_or(ZOOM_STEPS[0]),
    }
}

/// The main window's zoom, for this run (a rebuilt window gets it back: [`apply_zoom`]).
static ZOOM: AtomicU32 = AtomicU32::new(100);

/// A (re)built main window: the zoom the user set earlier in this run.
pub fn apply_zoom<R: tauri::Runtime>(w: &tauri::WebviewWindow<R>) {
    let z = ZOOM.load(Ordering::SeqCst);
    if z != 100 {
        let _ = w.set_zoom(f64::from(z) / 100.0);
    }
}

#[cfg(target_os = "macos")]
pub use mac::{build, on_event};

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::sync::Arc;
    use tauri::menu::{AboutMetadata, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
    use tauri::{AppHandle, Emitter, Manager, Wry};

    fn std_item(app: &AppHandle, s: Std) -> tauri::Result<PredefinedMenuItem<Wry>> {
        Ok(match s {
            Std::About => {
                let meta = AboutMetadata { name: Some(IDENTITY.name.into()), version: Some(app.package_info().version.to_string()), website: Some("https://envkit.net".into()), ..Default::default() };
                PredefinedMenuItem::about(app, Some(&format!("About {}", IDENTITY.name)), Some(meta))?
            }
            Std::Services => PredefinedMenuItem::services(app, None)?,
            Std::Hide => PredefinedMenuItem::hide(app, Some(&format!("Hide {}", IDENTITY.name)))?,
            Std::HideOthers => PredefinedMenuItem::hide_others(app, None)?,
            Std::ShowAll => PredefinedMenuItem::show_all(app, None)?,
            Std::Undo => PredefinedMenuItem::undo(app, None)?,
            Std::Redo => PredefinedMenuItem::redo(app, None)?,
            Std::Cut => PredefinedMenuItem::cut(app, None)?,
            Std::Copy => PredefinedMenuItem::copy(app, None)?,
            Std::Paste => PredefinedMenuItem::paste(app, None)?,
            Std::SelectAll => PredefinedMenuItem::select_all(app, None)?,
            Std::Fullscreen => PredefinedMenuItem::fullscreen(app, None)?,
            Std::Minimize => PredefinedMenuItem::minimize(app, None)?,
            Std::Zoom => PredefinedMenuItem::maximize(app, Some("Zoom"))?,
            Std::CloseWindow => PredefinedMenuItem::close_window(app, None)?,
            Std::BringAllToFront => PredefinedMenuItem::bring_all_to_front(app, None)?,
        })
    }

    /// Builder::menu: the whole menu bar from [`spec`].
    pub fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
        let menu = Menu::new(app)?;
        for sub in spec() {
            let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = vec![];
            for e in &sub.entries {
                items.push(match e {
                    Entry::Sep => Box::new(PredefinedMenuItem::separator(app)?),
                    Entry::Std(s) => Box::new(std_item(app, *s)?),
                    Entry::Item(cmd, label, accel) => Box::new(MenuItem::with_id(app, cmd.id(), *label, true, *accel)?),
                });
            }
            let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|b| b.as_ref()).collect();
            let submenu = Submenu::with_items(app, sub.title, true, &refs)?;
            match sub.role {
                Role::Window => submenu.set_as_windows_menu_for_nsapp()?,
                Role::Help => submenu.set_as_help_menu_for_nsapp()?,
                Role::Plain => {}
            }
            menu.append(&submenu)?;
        }
        Ok(menu)
    }

    /// Builder::on_menu_event. Ids that are not ours (the tray's) are left alone.
    pub fn on_event(app: &AppHandle, id: &str) {
        let Some(cmd) = Cmd::from_id(id) else { return };
        crate::trace(&format!("app menu {id}"));
        match cmd {
            Cmd::Settings => crate::navigate(app, "/settings"),
            // The tray's Quit: the services and the daemon stop, then the window exits.
            Cmd::Quit => {
                if let Some(shared) = app.try_state::<Arc<crate::Shared>>() {
                    crate::quit(app, shared.inner());
                }
            }
            Cmd::Docs => {
                let _ = crate::open_external(DOCS_URL.to_string());
            }
            Cmd::ZoomIn | Cmd::ZoomOut | Cmd::ZoomReset => {
                let dir = match cmd {
                    Cmd::ZoomIn => 1,
                    Cmd::ZoomOut => -1,
                    _ => 0,
                };
                let z = next_zoom(ZOOM.load(Ordering::SeqCst), dir);
                ZOOM.store(z, Ordering::SeqCst);
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_zoom(f64::from(z) / 100.0);
                }
            }
            _ => {
                if let Some(c) = cmd.page_command() {
                    let _ = app.emit(crate::EVENT, serde_json::json!({ "type": "window.command", "data": c }));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<(Cmd, &'static str, Option<&'static str>)> {
        spec()
            .into_iter()
            .flat_map(|s| s.entries)
            .filter_map(|e| match e {
                Entry::Item(c, l, a) => Some((c, l, a)),
                _ => None,
            })
            .collect()
    }

    fn accel(cmd: Cmd) -> Option<&'static str> {
        items().into_iter().find(|(c, _, _)| *c == cmd).and_then(|(_, _, a)| a)
    }

    #[test]
    fn standard_mac_keys() {
        assert_eq!(accel(Cmd::Settings), Some("CmdOrCtrl+,"));
        assert_eq!(accel(Cmd::Quit), Some("CmdOrCtrl+Q"));
        assert_eq!(accel(Cmd::Find), Some("CmdOrCtrl+F"));
        assert_eq!(accel(Cmd::PastePlain), Some("Alt+Shift+CmdOrCtrl+V"));
        assert_eq!(accel(Cmd::Refresh), Some("CmdOrCtrl+R"));
        assert_eq!(accel(Cmd::Back), Some("CmdOrCtrl+["));
        assert_eq!(accel(Cmd::Forward), Some("CmdOrCtrl+]"));
        assert_eq!(accel(Cmd::ZoomIn), Some("CmdOrCtrl+="));
        assert_eq!(accel(Cmd::ZoomOut), Some("CmdOrCtrl+-"));
        assert_eq!(accel(Cmd::ZoomReset), Some("CmdOrCtrl+0"));
    }

    #[test]
    fn menus_in_mac_order_with_appkit_items() {
        let subs = spec();
        let titles: Vec<_> = subs.iter().map(|s| s.title).collect();
        assert_eq!(titles, [IDENTITY.name, "Edit", "View", "Window", "Help"]);
        let has = |title: &str, s: Std| subs.iter().find(|x| x.title == title).unwrap().entries.contains(&Entry::Std(s));
        for s in [Std::About, Std::Services, Std::Hide, Std::HideOthers, Std::ShowAll] {
            assert!(has(IDENTITY.name, s), "{s:?}");
        }
        for s in [Std::Undo, Std::Redo, Std::Cut, Std::Copy, Std::Paste, Std::SelectAll] {
            assert!(has("Edit", s), "{s:?}");
        }
        assert!(has("View", Std::Fullscreen));
        for s in [Std::Minimize, Std::Zoom, Std::CloseWindow, Std::BringAllToFront] {
            assert!(has("Window", s), "{s:?}");
        }
        assert_eq!(subs[3].role, Role::Window);
        assert_eq!(subs[4].role, Role::Help);
        // Quit is ours (stops the services like the tray's Quit), never AppKit's terminate:.
        assert!(matches!(subs[0].entries.last(), Some(Entry::Item(Cmd::Quit, _, _))));
    }

    #[test]
    fn every_command_is_in_the_menu_once_and_ids_round_trip() {
        let all = items();
        for c in ALL_CMDS {
            assert_eq!(all.iter().filter(|(x, _, _)| *x == c).count(), 1, "{c:?}");
            assert_eq!(Cmd::from_id(c.id()), Some(c));
        }
        // No accelerator twice.
        let mut keys: Vec<_> = all.iter().filter_map(|(_, _, a)| *a).collect();
        keys.sort_unstable();
        let n = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), n);
        // The tray's ids are not ours.
        for (id, _) in crate::tray::ITEMS {
            assert_eq!(Cmd::from_id(id), None);
        }
    }

    #[test]
    fn page_commands() {
        assert_eq!(Cmd::Find.page_command(), Some("find"));
        assert_eq!(Cmd::PastePlain.page_command(), Some("pastePlain"));
        assert_eq!(Cmd::Refresh.page_command(), Some("refresh"));
        assert_eq!(Cmd::Back.page_command(), Some("back"));
        assert_eq!(Cmd::Forward.page_command(), Some("forward"));
        for c in [Cmd::Settings, Cmd::Quit, Cmd::Docs, Cmd::ZoomIn, Cmd::ZoomOut, Cmd::ZoomReset] {
            assert_eq!(c.page_command(), None, "{c:?}");
        }
    }

    #[test]
    fn zoom_steps() {
        assert_eq!(next_zoom(100, 1), 110);
        assert_eq!(next_zoom(100, -1), 90);
        assert_eq!(next_zoom(150, 0), 100);
        assert_eq!(next_zoom(200, 1), 200);
        assert_eq!(next_zoom(50, -1), 50);
        assert_eq!(next_zoom(105, 1), 110);
        assert_eq!(next_zoom(105, -1), 100);
    }
}
