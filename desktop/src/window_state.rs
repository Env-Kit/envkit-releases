//! The main window's size, position and maximized state across launches: a port of the Electron
//! app's `src/main/window-state.ts` (same file name and JSON shape, `window-state.json`, so the two
//! read each other's file).
//!
//! Bounds are logical pixels (Electron's DIP), the window's last normal (not maximized, not
//! minimized, not full screen) bounds. A saved position is only reused when at least half the
//! window would land on one connected display (a monitor that was unplugged must not open the
//! window off-screen); otherwise only the size is kept and the OS places it. Full screen is never
//! restored.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use envkit_core::base::sync::Lock;
use serde_json::Value;
use tauri::{Manager, Runtime, WebviewWindow};

pub const FILE_NAME: &str = "window-state.json";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Saved {
    pub bounds: Rect,
    pub maximized: bool,
}

pub struct Limits {
    pub default_width: f64,
    pub default_height: f64,
    pub min_width: f64,
    pub min_height: f64,
}

/// The main window's (src/main/index.ts createWindow).
pub const LIMITS: Limits = Limits { default_width: 1200.0, default_height: 800.0, min_width: 900.0, min_height: 600.0 };

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Restored {
    pub width: f64,
    pub height: f64,
    /// Set only when the saved position is still on a display.
    pub position: Option<(f64, f64)>,
    pub maximized: bool,
}

/// Electron's parseWindowState: anything malformed counts as "nothing saved".
pub fn parse(raw: &str) -> Option<Saved> {
    let j: Value = serde_json::from_str(raw).ok()?;
    let b = j.get("bounds")?;
    let num = |k: &str| b.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
    Some(Saved {
        bounds: Rect { x: num("x")?, y: num("y")?, width: num("width")?, height: num("height")? },
        maximized: j.get("maximized") == Some(&Value::Bool(true)),
    })
}

/// The file's text, in the key order Electron's JSON.stringify writes.
pub fn serialize(s: &Saved) -> String {
    let n = |v: f64| v.round() as i64;
    format!(
        r#"{{"bounds":{{"x":{},"y":{},"width":{},"height":{}}},"maximized":{}}}"#,
        n(s.bounds.x),
        n(s.bounds.y),
        n(s.bounds.width),
        n(s.bounds.height),
        s.maximized
    )
}

fn overlap_area(a: &Rect, b: &Rect) -> f64 {
    let w = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let h = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    if w > 0.0 && h > 0.0 {
        w * h
    } else {
        0.0
    }
}

/// Electron's restoreWindowState: the size is clamped to the minimum and to the largest work
/// area; the position is kept only when at least half the window lands on one display.
pub fn restore(saved: Option<&Saved>, work_areas: &[Rect], limits: &Limits) -> Restored {
    let Some(saved) = saved else {
        return Restored { width: limits.default_width, height: limits.default_height, position: None, maximized: false };
    };
    let max_w = work_areas.iter().map(|a| a.width).fold(limits.min_width, f64::max);
    let max_h = work_areas.iter().map(|a| a.height).fold(limits.min_height, f64::max);
    let width = saved.bounds.width.max(limits.min_width).min(max_w).round();
    let height = saved.bounds.height.max(limits.min_height).min(max_h).round();
    let placed = Rect { x: saved.bounds.x.round(), y: saved.bounds.y.round(), width, height };
    let on_screen = work_areas.iter().any(|a| overlap_area(&placed, a) >= width * height / 2.0);
    Restored { width, height, position: on_screen.then_some((placed.x, placed.y)), maximized: saved.maximized }
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

pub fn load(dir: &Path) -> Option<Saved> {
    parse(&std::fs::read_to_string(path(dir)).ok()?)
}

/// Best-effort and atomic (a temp file renamed over the old one): the next launch just opens
/// at the default size when it fails.
pub fn save(dir: &Path, state: &Saved) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("{FILE_NAME}.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, serialize(state)).is_ok() && std::fs::rename(&tmp, path(dir)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Where the file lives: ENVKIT_SHELL_STATE_DIR when set; under the click-through runner the
/// run's throwaway data folder (`<data dir>/shell`, never the user's); else the app's own config
/// folder (Electron's userData).
pub fn dir<R: Runtime, M: Manager<R>>(app: &M) -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("ENVKIT_SHELL_STATE_DIR").filter(|d| !d.is_empty()) {
        return Some(d.into());
    }
    if crate::under_runner() || envkit_core::base::seams::dev_sandbox() {
        return Some(envkit_core::DataDir::from_env().root().join("shell"));
    }
    app.path().app_config_dir().ok()
}

/// The connected displays' work areas, in logical pixels.
pub fn work_areas<R: Runtime, M: Manager<R>>(app: &M) -> Vec<Rect> {
    let monitors = match app.app_handle().available_monitors() {
        Ok(m) => m,
        Err(_) => return vec![],
    };
    monitors
        .iter()
        .map(|m| {
            let s = m.scale_factor().max(0.1);
            let a = m.work_area();
            Rect { x: f64::from(a.position.x) / s, y: f64::from(a.position.y) / s, width: f64::from(a.size.width) / s, height: f64::from(a.size.height) / s }
        })
        .collect()
}

/// Follows one window and writes its state: debounced after a move or resize (500 ms, as
/// Electron), and at once on hide, close and quit (`flush`).
#[derive(Default)]
pub struct Tracker {
    dir: Mutex<Option<PathBuf>>,
    state: Mutex<Option<Saved>>,
    generation: AtomicU64,
}

impl Tracker {
    pub fn set_dir(&self, dir: Option<PathBuf>) {
        *self.dir.guard() = dir;
    }

    /// The folder of the state file (also glass.txt's).
    pub fn dir(&self) -> Option<PathBuf> {
        self.dir.guard().clone()
    }

    /// Reads the window's current state into memory. The bounds are only taken while the window
    /// is in its normal state, so the last windowed bounds are what come back (Tauri has no
    /// getNormalBounds; Windows reports -32000 for a minimized window).
    pub fn observe<R: Runtime>(&self, w: &WebviewWindow<R>) {
        let maximized = w.is_maximized().unwrap_or(false);
        if w.is_fullscreen().unwrap_or(false) || w.is_minimized().unwrap_or(false) {
            return;
        }
        let mut st = self.state.guard();
        if !maximized {
            let scale = w.scale_factor().unwrap_or(1.0).max(0.1);
            if let (Ok(pos), Ok(size)) = (w.outer_position(), w.inner_size()) {
                let pos = pos.to_logical::<f64>(scale);
                let size = size.to_logical::<f64>(scale);
                *st = Some(Saved { bounds: Rect { x: pos.x, y: pos.y, width: size.width, height: size.height }, maximized: false });
            }
        }
        if let Some(s) = st.as_mut() {
            s.maximized = maximized;
        }
    }

    /// observe, then a save 500 ms later unless another change comes first.
    pub fn changed<R: Runtime>(self: &Arc<Self>, w: &WebviewWindow<R>) {
        self.observe(w);
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if me.generation.load(Ordering::SeqCst) == gen {
                me.flush();
            }
        });
    }

    pub fn flush(&self) {
        let state = *self.state.guard();
        let dir = self.dir.guard().clone();
        if let (Some(state), Some(dir)) = (state, dir) {
            save(&dir, &state);
            crate::trace(&format!("window-state saved {}", serialize(&state)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cases of src/main/__tests__/window-state.test.ts.
    const LAPTOP: Rect = Rect { x: 0.0, y: 25.0, width: 1512.0, height: 920.0 };
    const EXTERNAL: Rect = Rect { x: 1512.0, y: 0.0, width: 2560.0, height: 1415.0 };
    fn saved(x: f64, y: f64, width: f64, height: f64, maximized: bool) -> Saved {
        Saved { bounds: Rect { x, y, width, height }, maximized }
    }

    #[test]
    fn default_size_when_nothing_was_saved() {
        assert_eq!(restore(None, &[LAPTOP], &LIMITS), Restored { width: 1200.0, height: 800.0, position: None, maximized: false });
    }

    #[test]
    fn reuses_size_position_and_maximized_while_on_a_display() {
        let s = saved(1700.0, 100.0, 1600.0, 1000.0, true);
        assert_eq!(restore(Some(&s), &[LAPTOP, EXTERNAL], &LIMITS), Restored { width: 1600.0, height: 1000.0, position: Some((1700.0, 100.0)), maximized: true });
    }

    #[test]
    fn keeps_only_the_size_when_its_monitor_is_gone_clamped() {
        let s = saved(1700.0, 100.0, 2400.0, 1300.0, false);
        assert_eq!(restore(Some(&s), &[LAPTOP], &LIMITS), Restored { width: 1512.0, height: 920.0, position: None, maximized: false });
    }

    #[test]
    fn never_below_the_minimum_size() {
        let s = saved(10.0, 40.0, 300.0, 200.0, false);
        let r = restore(Some(&s), &[LAPTOP], &LIMITS);
        assert_eq!((r.width, r.height, r.position), (900.0, 600.0, Some((10.0, 40.0))));
    }

    #[test]
    fn half_off_screen_keeps_the_position_less_does_not() {
        // 1200x800 window: half its area is 480000. 600 px of width on the laptop = exactly half.
        let half = saved(1512.0 - 600.0, 25.0, 1200.0, 800.0, false);
        assert!(restore(Some(&half), &[LAPTOP], &LIMITS).position.is_some());
        let less = saved(1512.0 - 599.0, 25.0, 1200.0, 800.0, false);
        assert!(restore(Some(&less), &[LAPTOP], &LIMITS).position.is_none());
    }

    #[test]
    fn no_displays_reported_keeps_size_drops_position() {
        let s = saved(10.0, 40.0, 1300.0, 900.0, true);
        assert_eq!(restore(Some(&s), &[], &LIMITS), Restored { width: 900.0, height: 600.0, position: None, maximized: true });
    }

    #[test]
    fn file_round_trips_and_ignores_a_damaged_file() {
        let dir = std::env::temp_dir().join(format!("envkit-winstate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir), None);
        save(&dir, &saved(5.0, 6.0, 1300.0, 900.0, true));
        assert_eq!(std::fs::read_to_string(path(&dir)).ok().as_deref(), Some(r#"{"bounds":{"x":5,"y":6,"width":1300,"height":900},"maximized":true}"#));
        assert_eq!(load(&dir), Some(saved(5.0, 6.0, 1300.0, 900.0, true)));
        let _ = std::fs::write(path(&dir), r#"{"bounds":{"x":"a"}}"#);
        assert_eq!(load(&dir), None);
        assert_eq!(parse("not json"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_the_electron_file() {
        // What Electron's saveWindowState writes (JSON.stringify of getNormalBounds + isMaximized).
        let s = parse(r#"{"bounds":{"x":-1180,"y":95,"width":1366,"height":844.5},"maximized":false}"#);
        assert_eq!(s, Some(saved(-1180.0, 95.0, 1366.0, 844.5, false)));
        assert_eq!(parse(r#"{"bounds":{"x":1,"y":2,"width":3,"height":4}}"#).map(|s| s.maximized), Some(false));
    }
}
