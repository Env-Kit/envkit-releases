//! "Show the window after this update" (#227). With Settings → Startup → Start minimized on, a
//! launch keeps the window hidden. The launch that follows "Restart & install" is one too (the
//! Windows installer's `/R`, `relaunch_installed` elsewhere), so the window didn't come back
//! although the update dialog says it would. Before an install that relaunches, the shell writes
//! a marker next to its window state; the next launch shows the window once and deletes it.
//! Only a recent marker counts, so an install that failed or never restarted can't open the
//! window days later.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const FILE: &str = "show-after-update";
/// How long a marker stays good: an update's install and relaunch take well under a minute;
/// this leaves room for a slow installer or a held-up restart.
pub const FRESH: Duration = Duration::from_secs(30 * 60);

fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}

/// Writes the marker before an install that relaunches. Best effort: without it the window
/// stays as Start minimized says, as before.
pub fn mark(dir: Option<&Path>) {
    let Some(dir) = dir else { return };
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(path(dir), b"1");
}

/// Removes the marker (the install failed, so no relaunch follows).
pub fn clear(dir: Option<&Path>) {
    if let Some(dir) = dir {
        let _ = std::fs::remove_file(path(dir));
    }
}

/// At launch: true when a fresh marker was there (show the window this once). The marker is
/// deleted either way, so it never counts twice.
pub fn take(dir: Option<&Path>, now: SystemTime) -> bool {
    let Some(dir) = dir else { return false };
    let p = path(dir);
    let Ok(modified) = std::fs::metadata(&p).and_then(|m| m.modified()) else { return false };
    let _ = std::fs::remove_file(&p);
    // A clock set back leaves a marker "in the future": count it, it is still this update's.
    now.duration_since(modified).map_or(true, |age| age <= FRESH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("envkit-after-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_fresh_marker_shows_the_window_once() {
        let d = scratch("fresh");
        assert!(!take(Some(&d), SystemTime::now()), "no marker: Start minimized as usual");
        mark(Some(&d));
        assert!(take(Some(&d), SystemTime::now()), "the launch after Restart & install shows the window");
        assert!(!take(Some(&d), SystemTime::now()), "only once: the next launch follows Start minimized again");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_old_or_cleared_marker_does_nothing() {
        let d = scratch("old");
        mark(Some(&d));
        assert!(!take(Some(&d), SystemTime::now() + FRESH + Duration::from_secs(60)), "an install that never relaunched long ago");
        assert!(!path(&d).exists(), "an old marker is removed too");
        mark(Some(&d));
        clear(Some(&d));
        assert!(!take(Some(&d), SystemTime::now()), "a failed install cleared it");
        assert!(!take(None, SystemTime::now()));
        mark(None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
