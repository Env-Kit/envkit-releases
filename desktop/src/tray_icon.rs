//! Settings → General → Tray icon (`general.tray_icon`, 1.0.2): the colour EnvKit mark, or a
//! single-colour glyph that sits with the other notification-area / menu-bar icons.
//!
//! - Windows, Monochrome: white on a dark taskbar, near-black on a light one, from the
//!   taskbar's own theme (`SystemUsesLightTheme`, envkit_platform::taskbar_theme; not the apps'
//!   theme, which can differ). A thread blocks on the registry's change notification and swaps
//!   the glyph when the user switches the taskbar theme: no polling unless the notification
//!   can't be set up (then a re-read every minute). The glyph is picked at the notification
//!   area's pixel size for the primary display's scale (16/20/24/32 px = 100/125/150/200 %),
//!   so Windows doesn't resample it; it is picked again when the window's scale changes.
//! - macOS, Monochrome: a template image, which the menu bar tints for light, dark and
//!   highlighted itself. This was the only macOS look before 1.0.2 (Electron's
//!   tray-template.ts), so it stays the macOS default; Colour shows the colour mark there.
//! - Linux, Monochrome: the white glyph. The appindicator protocol says nothing about the
//!   panel's colour, and most panels (GNOME, KDE Breeze Dark, Ubuntu) are dark; on a light
//!   panel Colour is the better choice.
//!
//! The tray has no state variants (running/stopped/failed are in its menu's status line and its
//! tooltip, not the icon), so Monochrome has none to map either.
//!
//! The glyphs are generated from brand/envkit-light.svg by scripts/gen-tray-icons.mjs into
//! desktop/icons/tray/ and compiled in.
//!
//! The setting is the daemon's (`settings.general`); the last known value is kept in
//! `tray-icon.txt` next to the window state (as glass.txt), so the icon is right from the
//! first frame of the next launch, before the daemon answers.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use envkit_core::base::sync::Lock;
use serde_json::Value;
use tauri::image::Image;
use tauri::{AppHandle, Manager};

use crate::glass::{this_os, Os};
use crate::Shared;

/// The notification-area icon sizes the glyph ships in (100/125/150/200 % scaling).
pub const SIZES: [u32; 4] = [16, 20, 24, 32];
const CACHE_FILE: &str = "tray-icon.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Colour,
    Mono,
}

impl Style {
    /// What an unset `tray_icon` means: each OS's look before the setting existed.
    pub fn default_for(os: Os) -> Style {
        if os == Os::Mac {
            Style::Mono
        } else {
            Style::Colour
        }
    }

    /// `general.tray_icon` as stored ("color" / "mono"); anything else is the OS default.
    pub fn parse(v: Option<&str>, os: Os) -> Style {
        match v.map(str::trim) {
            Some("mono") => Style::Mono,
            Some("color") => Style::Colour,
            _ => Style::default_for(os),
        }
    }

    pub fn from_general(g: &Value) -> Style {
        Style::parse(g.get("tray_icon").and_then(Value::as_str), this_os())
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Style::Colour => "color",
            Style::Mono => "mono",
        }
    }
}

impl Default for Style {
    fn default() -> Self {
        Style::default_for(this_os())
    }
}

/// The picture the tray shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// The app's colour icon (as before 1.0.2 on Windows and Linux).
    Colour,
    White(u32),
    Black(u32),
    /// macOS: the black glyph as a template image.
    Template,
}

/// The shipped size for a display scale: the smallest that is at least 16 px × scale (the
/// notification area's small-icon size), else the largest.
pub fn size_for_scale(scale: f64) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let want = (16.0 * scale).round();
    SIZES.iter().copied().find(|s| f64::from(*s) >= want).unwrap_or(SIZES[SIZES.len() - 1])
}

/// The glyph for a style on an OS. `light_taskbar` is Windows' SystemUsesLightTheme (None =
/// unknown, read as Windows' default dark taskbar).
pub fn choose(style: Style, os: Os, light_taskbar: Option<bool>, scale: f64) -> Glyph {
    match (style, os) {
        (Style::Colour, _) => Glyph::Colour,
        (Style::Mono, Os::Mac) => Glyph::Template,
        (Style::Mono, Os::Windows) if light_taskbar == Some(true) => Glyph::Black(size_for_scale(scale)),
        (Style::Mono, Os::Windows) => Glyph::White(size_for_scale(scale)),
        // The panel scales the appindicator's PNG itself: the largest one.
        (Style::Mono, Os::Other) => Glyph::White(SIZES[SIZES.len() - 1]),
    }
}

/// The compiled-in PNG of a glyph (None for the colour icon, which is the app's own).
pub fn png(g: Glyph) -> Option<&'static [u8]> {
    Some(match g {
        Glyph::Colour => return None,
        Glyph::White(16) => include_bytes!("../icons/tray/white-16.png"),
        Glyph::White(20) => include_bytes!("../icons/tray/white-20.png"),
        Glyph::White(24) => include_bytes!("../icons/tray/white-24.png"),
        Glyph::White(_) => include_bytes!("../icons/tray/white-32.png"),
        Glyph::Black(16) => include_bytes!("../icons/tray/black-16.png"),
        Glyph::Black(20) => include_bytes!("../icons/tray/black-20.png"),
        Glyph::Black(24) => include_bytes!("../icons/tray/black-24.png"),
        Glyph::Black(_) => include_bytes!("../icons/tray/black-32.png"),
        Glyph::Template => include_bytes!("../icons/tray/template-36.png"),
    })
}

pub fn parse_cached(text: &str) -> Option<Style> {
    match text.trim() {
        "mono" => Some(Style::Mono),
        "color" => Some(Style::Colour),
        _ => None,
    }
}

pub fn cached_style(dir: Option<&Path>) -> Style {
    dir.and_then(|d| std::fs::read_to_string(d.join(CACHE_FILE)).ok()).and_then(|t| parse_cached(&t)).unwrap_or_default()
}

/// Best-effort and atomic, like glass.txt; an unchanged value is not rewritten.
pub fn remember_style(dir: Option<&Path>, style: Style) {
    let Some(dir) = dir else { return };
    let want = style.as_str();
    if std::fs::read_to_string(dir.join(CACHE_FILE)).is_ok_and(|t| t.trim() == want) {
        return;
    }
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("{CACHE_FILE}.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, want).is_ok() && std::fs::rename(&tmp, dir.join(CACHE_FILE)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The style now: the daemon's once it answered, else last launch's (tray-icon.txt).
pub fn style(app: &AppHandle) -> Style {
    let Some(shared) = app.try_state::<Arc<Shared>>() else { return Style::default() };
    if let Some(p) = *shared.prefs.guard() {
        return p.tray_icon;
    }
    cached_style(shared.window.dir().as_deref())
}

fn primary_scale(app: &AppHandle) -> f64 {
    app.primary_monitor().ok().flatten().map_or(1.0, |m| m.scale_factor())
}

/// The glyph the tray should show now.
pub fn current(app: &AppHandle) -> Glyph {
    let os = this_os();
    let light = if os == Os::Windows { envkit_platform::taskbar_theme::light_taskbar() } else { None };
    choose(style(app), os, light, primary_scale(app))
}

/// The image of a glyph and whether it is a template (macOS).
pub fn image(app: &AppHandle, g: Glyph) -> Option<(Image<'static>, bool)> {
    match png(g) {
        Some(bytes) => Image::from_bytes(bytes).ok().map(|i| (i, g == Glyph::Template)),
        None => app.default_window_icon().cloned().map(|i| (i.to_owned(), false)),
    }
}

/// The glyph last put on the tray (the builder's, then each change).
static SHOWN: Mutex<Option<Glyph>> = Mutex::new(None);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// The glyph on the tray now, for the runner's `ui_shell` ("White(16)", "Colour", …).
pub fn shown() -> Option<String> {
    SHOWN.guard().map(|g| format!("{g:?}"))
}

/// Records the builder's glyph and, for a Windows glyph, starts the taskbar watcher.
pub fn built(app: &AppHandle, g: Glyph) {
    *SHOWN.guard() = Some(g);
    watch_if_needed(app, g);
}

/// Puts the right glyph on the tray if it isn't there: after the setting changes, the taskbar
/// theme changes, or the display scale changes. Cheap when nothing changed (one registry read).
pub fn apply(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("main") else { return };
    let g = current(app);
    if *SHOWN.guard() == Some(g) {
        return;
    }
    let Some((img, template)) = image(app, g) else { return };
    if tray.set_icon(Some(img)).is_err() {
        return;
    }
    let _ = tray.set_icon_as_template(template);
    *SHOWN.guard() = Some(g);
    watch_if_needed(app, g);
    crate::trace(&format!("tray icon {g:?}"));
}

/// Windows: one thread for the app's life, started the first time a themed glyph shows. It
/// sleeps in RegNotifyChangeKeyValue until a theme value changes; with Colour on it only
/// re-checks (nothing changes), so it is never stopped.
fn watch_if_needed(app: &AppHandle, g: Glyph) {
    if !cfg!(windows) || !matches!(g, Glyph::White(_) | Glyph::Black(_)) || WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("tray-theme".into()).spawn(move || loop {
        if envkit_platform::taskbar_theme::wait_for_change() {
            // Windows writes the Personalize values one by one: let them settle.
            std::thread::sleep(Duration::from_millis(300));
        } else {
            std::thread::sleep(Duration::from_secs(60));
        }
        apply(&app);
    });
    if spawned.is_err() {
        WATCHING.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn setting_values_and_os_defaults() {
        assert_eq!(Style::parse(None, Os::Windows), Style::Colour);
        assert_eq!(Style::parse(None, Os::Other), Style::Colour);
        // macOS showed a template image before the setting existed: that stays its default.
        assert_eq!(Style::parse(None, Os::Mac), Style::Mono);
        for os in [Os::Windows, Os::Mac, Os::Other] {
            assert_eq!(Style::parse(Some("mono"), os), Style::Mono);
            assert_eq!(Style::parse(Some(" color "), os), Style::Colour);
            assert_eq!(Style::parse(Some("rainbow"), os), Style::default_for(os));
            assert_eq!(Style::parse(Some(""), os), Style::default_for(os));
        }
        assert_eq!(Style::from_general(&json!({ "tray_icon": "mono" })), Style::Mono);
        assert_eq!(Style::from_general(&json!({ "tray_icon": 1 })), Style::default());
        assert_eq!(Style::from_general(&json!({})), Style::default());
    }

    #[test]
    fn sizes_follow_the_display_scale() {
        assert_eq!(size_for_scale(1.0), 16);
        assert_eq!(size_for_scale(1.25), 20);
        assert_eq!(size_for_scale(1.5), 24);
        assert_eq!(size_for_scale(1.75), 32);
        assert_eq!(size_for_scale(2.0), 32);
        assert_eq!(size_for_scale(3.0), 32);
        assert_eq!(size_for_scale(0.0), 16);
        assert_eq!(size_for_scale(f64::NAN), 16);
    }

    #[test]
    fn glyph_follows_style_os_and_taskbar() {
        assert_eq!(choose(Style::Colour, Os::Windows, Some(true), 1.0), Glyph::Colour);
        assert_eq!(choose(Style::Colour, Os::Mac, None, 2.0), Glyph::Colour);
        assert_eq!(choose(Style::Mono, Os::Windows, Some(false), 1.0), Glyph::White(16));
        assert_eq!(choose(Style::Mono, Os::Windows, Some(true), 1.5), Glyph::Black(24));
        // Unknown taskbar theme: Windows' default, dark.
        assert_eq!(choose(Style::Mono, Os::Windows, None, 1.25), Glyph::White(20));
        assert_eq!(choose(Style::Mono, Os::Mac, Some(true), 2.0), Glyph::Template);
        assert_eq!(choose(Style::Mono, Os::Other, None, 1.0), Glyph::White(32));
    }

    #[test]
    fn every_glyph_is_a_png_of_its_size() {
        for s in SIZES {
            for g in [Glyph::White(s), Glyph::Black(s)] {
                let img = Image::from_bytes(png(g).unwrap_or_default()).map_err(|e| e.to_string());
                let img = img.unwrap_or_else(|e| panic!("{g:?}: {e}"));
                assert_eq!((img.width(), img.height()), (s, s), "{g:?}");
                // Single colour: every visible pixel is the glyph's colour.
                let want: [u8; 3] = if matches!(g, Glyph::White(_)) { [0xff; 3] } else { [0x1c; 3] };
                let px = img.rgba().as_chunks::<4>().0;
                assert!(px.iter().any(|p| p[3] == 255), "{g:?} has no solid pixel");
                assert!(px.iter().filter(|p| p[3] > 0).all(|p| p[..3] == want), "{g:?} not single-colour");
            }
        }
        let t = Image::from_bytes(png(Glyph::Template).unwrap_or_default()).map_err(|e| e.to_string());
        let t = t.unwrap_or_else(|e| panic!("template: {e}"));
        assert!(t.rgba().as_chunks::<4>().0.iter().filter(|p| p[3] > 0).all(|p| p[..3] == [0, 0, 0]));
        assert_eq!(png(Glyph::Colour), None);
    }

    #[test]
    fn cache_round_trip() {
        let dir = std::env::temp_dir().join(format!("envkit-tray-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(cached_style(Some(&dir)), Style::default());
        remember_style(Some(&dir), Style::Mono);
        assert_eq!(cached_style(Some(&dir)), Style::Mono);
        remember_style(Some(&dir), Style::Colour);
        assert_eq!(cached_style(Some(&dir)), Style::Colour);
        assert_eq!(parse_cached("junk"), None);
        assert_eq!(cached_style(None), Style::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
