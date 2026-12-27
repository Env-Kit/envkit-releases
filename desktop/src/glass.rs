//! The glass window (Electron's src/main/window-material.ts and the window-material block of
//! src/main/index.ts): macOS an NSVisualEffectView (`Sidebar` material, dims with the window),
//! Windows 11 22H2+ (build 22621) the DWM acrylic system backdrop. Both through Tauri's window
//! effects (the window-vibrancy crate, public APIs only: on Windows the DWMWA_SYSTEMBACKDROP_TYPE
//! path, never the undocumented SetWindowCompositionAttribute, which only builds below 22523
//! use and which the gate below never reaches). Windows 10, Server 2022 and Linux keep the
//! opaque window and say why (Settings → Performance → Glass window).
//!
//! Precedence, as Electron's shouldUseVibrancy / glassSupport:
//!   1. only macOS, and Windows on build >= 22621;
//!   2. the user's `general.vibrancy` (default on: only an explicit false turns it off);
//!   3. the OS "Reduce transparency" / "Transparency effects" preference wins over the setting.
//!
//! The material needs a window created transparent (`transparent` is creation-only), so the
//! shell decides before the window exists. It can't read config.toml (the daemon owns it), so
//! the last known `general.vibrancy` is kept in `glass.txt` next to the window state, as
//! Electron keeps the theme in userData/theme-source.txt. Windows follows Electron exactly: the
//! window is created transparent only when the glass is on, so a window created opaque answers
//! `false` to setVibrancy(true) and the renderer offers the relaunch. macOS is created
//! transparent whenever the glass is possible, so the toggle works live there as in Electron
//! (whose NSWindow can take a material later).

use std::path::Path;

use serde_json::{json, Value};
use tauri::window::{Color, Effect, EffectState, EffectsBuilder};
use tauri::{Runtime, WebviewWindow};

/// Windows 11 22H2: the first build where the system backdrop does anything.
pub const WINDOWS_MATERIAL_MIN_BUILD: u32 = 22621;

/// The opaque fill when the material is off (Electron's MAC_OPAQUE_BACKGROUND, dark --background).
const OPAQUE: Color = Color(0x10, 0x14, 0x18, 0xff);
/// Fully clear so the material shows through the web contents (TRANSPARENT_BACKGROUND).
const CLEAR: Color = Color(0, 0, 0, 0);

const CACHE_FILE: &str = "glass.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Other,
}

/// What the machine says (Electron's WindowMaterialInput without the user's setting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    pub os: Os,
    /// nativeTheme.prefersReducedTransparency.
    pub reduced_transparency: bool,
    /// The Windows build; 0 elsewhere (or when it can't be read).
    pub windows_build: u32,
}

/// Why the glass window can't be had here at all, whatever the setting says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    Platform,
    WindowsVersion(u32),
    ReducedTransparency,
}

/// Electron's glassSupport: None = available.
pub fn unavailable(input: Input) -> Option<Unavailable> {
    match input.os {
        Os::Other => return Some(Unavailable::Platform),
        Os::Windows if input.windows_build < WINDOWS_MATERIAL_MIN_BUILD => return Some(Unavailable::WindowsVersion(input.windows_build)),
        _ => {}
    }
    input.reduced_transparency.then_some(Unavailable::ReducedTransparency)
}

/// Electron's shouldUseVibrancy (`setting` is general.vibrancy, already defaulted to on).
pub fn should_use(input: Input, setting: bool) -> bool {
    setting && unavailable(input).is_none()
}

/// The answer of window.getGlassSupport: {available, reason?, windowsBuild?}.
pub fn support_json(input: Input) -> Value {
    match unavailable(input) {
        None => json!({ "available": true }),
        Some(Unavailable::Platform) => json!({ "available": false, "reason": "platform" }),
        Some(Unavailable::WindowsVersion(build)) => json!({ "available": false, "reason": "windows-version", "windowsBuild": build }),
        Some(Unavailable::ReducedTransparency) => json!({ "available": false, "reason": "reduced-transparency" }),
    }
}

/// Electron's launch log line when a Windows user wants glass the machine can't show.
pub fn off_reason_line(input: Input) -> Option<String> {
    let why = unavailable(input)?;
    Some(match why {
        Unavailable::Platform => "glass window off: platform".to_string(),
        Unavailable::WindowsVersion(b) => format!("glass window off: windows-version (Windows build {b}, needs {WINDOWS_MATERIAL_MIN_BUILD}+)"),
        Unavailable::ReducedTransparency => "glass window off: reduced-transparency".to_string(),
    })
}

/// Whether the window is created transparent: Windows only when the glass is on at launch (an
/// opaque window keeps the native maximize, Electron's windowIsTransparent); macOS whenever the
/// glass is possible, so the toggle can turn it on later.
pub fn create_transparent(input: Input, setting: bool) -> bool {
    match input.os {
        Os::Mac => unavailable(input).is_none(),
        Os::Windows => should_use(input, setting),
        Os::Other => false,
    }
}

/// `glass.txt`: "1" / "0" (Electron's default when unknown: on).
pub fn parse_cached(text: &str) -> bool {
    text.trim() != "0"
}

pub fn cached_setting(dir: Option<&Path>) -> bool {
    dir.and_then(|d| std::fs::read_to_string(d.join(CACHE_FILE)).ok()).is_none_or(|t| parse_cached(&t))
}

/// Best-effort and atomic, like the window state file; unchanged values are not rewritten.
pub fn remember_setting(dir: Option<&Path>, on: bool) {
    let Some(dir) = dir else { return };
    let want = if on { "1" } else { "0" };
    if std::fs::read_to_string(dir.join(CACHE_FILE)).is_ok_and(|t| t.trim() == want) {
        return;
    }
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("{CACHE_FILE}.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, want).is_ok() && std::fs::rename(&tmp, dir.join(CACHE_FILE)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

pub fn this_os() -> Os {
    if cfg!(target_os = "macos") {
        Os::Mac
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::Other
    }
}

/// Reads the machine (cheap: one registry read each on Windows, one AppKit call on macOS).
pub fn probe() -> Input {
    Input { os: this_os(), reduced_transparency: reduced_transparency(), windows_build: windows_build() }
}

#[cfg(windows)]
fn windows_build() -> u32 {
    envkit_platform::windows::windows_build()
}

#[cfg(not(windows))]
fn windows_build() -> u32 {
    0
}

#[cfg(windows)]
fn reduced_transparency() -> bool {
    envkit_platform::windows::transparency_effects_off()
}

/// System Settings → Accessibility → Display → Reduce transparency
/// (NSWorkspace.accessibilityDisplayShouldReduceTransparency, public AppKit API).
#[cfg(target_os = "macos")]
fn reduced_transparency() -> bool {
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::msg_send;
    let Some(cls) = AnyClass::get(c"NSWorkspace") else { return false };
    // SAFETY: NSWorkspace is an AppKit class (AppKit is loaded by the window); sharedWorkspace
    // returns the shared instance (never released by us) and the property is a plain BOOL.
    unsafe {
        let ws: *mut AnyObject = msg_send![cls, sharedWorkspace];
        match ws.as_ref() {
            Some(ws) => {
                let reduce: Bool = msg_send![ws, accessibilityDisplayShouldReduceTransparency];
                reduce.as_bool()
            }
            None => false,
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn reduced_transparency() -> bool {
    false
}

/// The material: macOS `Sidebar` (Electron's MAC_VIBRANCY_MATERIAL, Finder's sidebar blur) that
/// dims with the window (visualEffectState followWindow); Windows acrylic (WIN_GLASS_MATERIAL).
pub fn effects() -> tauri::utils::config::WindowEffectsConfig {
    if cfg!(target_os = "macos") {
        EffectsBuilder::new().effect(Effect::Sidebar).state(EffectState::FollowsWindowActiveState).build()
    } else {
        EffectsBuilder::new().effect(Effect::Acrylic).build()
    }
}

/// The creation background: clear when the window is created with the material on.
pub fn creation_background(on: bool) -> Color {
    if on {
        CLEAR
    } else {
        OPAQUE
    }
}

/// Puts the material on a live window or takes it off (Electron's applyWindowMaterial body).
pub fn apply<R: Runtime>(w: &WebviewWindow<R>, on: bool) {
    if on {
        let _ = w.set_background_color(Some(CLEAR));
        let _ = w.set_effects(effects());
    } else {
        let _ = w.set_effects(None);
        let _ = w.set_background_color(Some(OPAQUE));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: Input = Input { os: Os::Mac, reduced_transparency: false, windows_build: 0 };
    const WIN: Input = Input { os: Os::Windows, reduced_transparency: false, windows_build: 0 };
    const LINUX: Input = Input { os: Os::Other, reduced_transparency: false, windows_build: 0 };

    // src/main/__tests__/window-material.test.ts, shouldUseVibrancy.
    #[test]
    fn defaults_on_on_macos_and_never_on_linux() {
        assert!(should_use(MAC, true));
        assert!(!should_use(LINUX, true));
    }

    #[test]
    fn windows_needs_22h2() {
        let w = |b| Input { windows_build: b, ..WIN };
        assert!(should_use(w(WINDOWS_MATERIAL_MIN_BUILD), true));
        assert!(should_use(w(26100), true));
        assert!(!should_use(w(22000), true));
        assert!(!should_use(w(19045), true));
        assert!(!should_use(WIN, true));
        assert!(!should_use(w(26100), false));
        assert!(!should_use(Input { reduced_transparency: true, ..w(26100) }, true));
    }

    #[test]
    fn explicit_off_and_reduced_transparency_win() {
        assert!(!should_use(MAC, false));
        assert!(!should_use(Input { reduced_transparency: true, ..MAC }, true));
    }

    // glassSupport (Settings shows the toggle honestly).
    #[test]
    fn support_answers_like_electron() {
        assert_eq!(
            support_json(Input { windows_build: 19045, ..WIN }),
            json!({ "available": false, "reason": "windows-version", "windowsBuild": 19045 })
        );
        assert_eq!(support_json(Input { windows_build: 20348, ..WIN })["windowsBuild"], json!(20348));
        assert_eq!(support_json(Input { windows_build: WINDOWS_MATERIAL_MIN_BUILD, ..WIN }), json!({ "available": true }));
        assert_eq!(support_json(MAC), json!({ "available": true }));
        assert_eq!(support_json(Input { reduced_transparency: true, ..MAC }), json!({ "available": false, "reason": "reduced-transparency" }));
        assert_eq!(support_json(LINUX), json!({ "available": false, "reason": "platform" }));
        // The Windows version is named before the OS preference (Electron's order).
        assert_eq!(support_json(Input { reduced_transparency: true, windows_build: 19045, ..WIN })["reason"], json!("windows-version"));
    }

    #[test]
    fn support_agrees_with_should_use_when_the_setting_is_on() {
        for os in [Os::Mac, Os::Windows, Os::Other] {
            for windows_build in [0, 19045, 22000, 22621, 26100] {
                for reduced_transparency in [false, true] {
                    let input = Input { os, reduced_transparency, windows_build };
                    assert_eq!(support_json(input)["available"] == json!(true), should_use(input, true));
                }
            }
        }
    }

    #[test]
    fn windows_is_created_transparent_only_with_the_glass_on() {
        let win11 = Input { windows_build: 26100, ..WIN };
        assert!(create_transparent(win11, true));
        assert!(!create_transparent(win11, false));
        assert!(!create_transparent(Input { windows_build: 20348, ..WIN }, true));
        assert!(create_transparent(MAC, false));
        assert!(!create_transparent(Input { reduced_transparency: true, ..MAC }, true));
        assert!(!create_transparent(LINUX, true));
    }

    #[test]
    fn off_line_names_the_build() {
        assert_eq!(off_reason_line(Input { windows_build: 20348, ..WIN }).as_deref(), Some("glass window off: windows-version (Windows build 20348, needs 22621+)"));
        assert_eq!(off_reason_line(Input { windows_build: 26100, ..WIN }), None);
    }

    #[test]
    fn cache_defaults_on_and_round_trips() {
        assert!(parse_cached(""));
        assert!(parse_cached("1\n"));
        assert!(!parse_cached("0\n"));
        assert!(cached_setting(None));
        let dir = std::env::temp_dir().join(format!("ek-glass-test-{}", std::process::id()));
        assert!(cached_setting(Some(&dir)));
        remember_setting(Some(&dir), false);
        assert!(!cached_setting(Some(&dir)));
        remember_setting(Some(&dir), true);
        assert!(cached_setting(Some(&dir)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
