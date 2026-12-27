//! What was running before a hand-over stopped it (`<data>/run/restore-after-handover.json`).
//!
//! The window stops every service and the daemon before an update's installer runs, before the
//! switch back to classic EnvKit and before it restarts as the user. When that hand-over then
//! fails (the installer refused, the UAC prompt declined), the user is left in the same app with
//! everything stopped. So right before the stop the daemon writes the units that run
//! (`handover.snapshot`), and after a failed hand-over the daemon that is started again (or the
//! same one, for the switch back) starts exactly those (`handover.restore`): not the autostart
//! set, and whatever `general.autostart` says. The file is used once. A hand-over that worked
//! never asks for it: the next normal launch (`launch.autostart`) discards it.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::supervisor::State;

pub const FILE: &str = "restore-after-handover.json";
/// The units that run now, kept while the daemon runs and removed when it ends as asked: a file
/// found at a start is of a daemon that died.
const RUNNING: &str = "running-units.json";

/// `<data>/run/restore-after-handover.json`.
pub fn path(data: &Path) -> PathBuf {
    data.join("run").join(FILE)
}

/// Whether a unit in this state comes back: one that runs, is starting, or crashed and waits for
/// its automatic restart. Never one the user stopped, one being stopped, or one that gave up.
pub fn comes_back(state: State) -> bool {
    matches!(state, State::Running | State::Starting | State::Backoff)
}

/// Writes the snapshot (replacing an earlier one).
pub fn write(data: &Path, units: &[String]) -> std::io::Result<()> {
    write_to(path(data), units)
}

pub fn write_running(data: &Path, units: &[String]) -> std::io::Result<()> {
    write_to(data.join("run").join(RUNNING), units)
}

/// What ran when the daemon before this one died. None after a normal end.
pub fn take_running(data: &Path) -> Option<Vec<String>> {
    take_from(&data.join("run").join(RUNNING))
}

fn write_to(file: PathBuf, units: &[String]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::base::atomic::write_atomic(&file, json!({ "v": 1, "at": crate::services::installer::iso_now(), "units": units }).to_string().as_bytes())
}

/// The units of a snapshot's text; None when it is not one.
fn parse(text: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["v"] != json!(1) {
        return None;
    }
    Some(v["units"].as_array()?.iter().filter_map(|u| u.as_str().map(str::to_string)).collect())
}

/// The snapshot, removed: it is used once. None when there is none (or the file is not one; it
/// is removed too).
pub fn take(data: &Path) -> Option<Vec<String>> {
    take_from(&path(data))
}

fn take_from(file: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(file).ok()?;
    let _ = std::fs::remove_file(file);
    parse(&text)
}

/// A normal launch: a snapshot nobody asked for is not kept for a later failure.
pub fn discard(data: &Path) {
    let _ = std::fs::remove_file(path(data));
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn written_taken_once_and_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        assert_eq!(take(data), None, "no snapshot");
        let units = vec!["nginx".to_string(), "mariadb".to_string(), "mysql-8.4.3".to_string()];
        write(data, &units).unwrap();
        assert!(data.join("run").join("restore-after-handover.json").is_file());
        assert_eq!(take(data), Some(units), "exactly what was written, in order");
        assert!(!path(data).exists() && take(data).is_none(), "used once");
        // Nothing ran: an empty list is still a snapshot (nothing comes back, not the autostart set).
        write(data, &[]).unwrap();
        assert_eq!(take(data), Some(vec![]));
        write(data, &["redis".to_string()]).unwrap();
        discard(data);
        assert!(!path(data).exists() && take(data).is_none());
        discard(data);
    }

    #[test]
    fn a_file_that_is_no_snapshot_is_removed_and_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("run")).unwrap();
        for bad in ["", "not json", r#"{"v":2,"units":["nginx"]}"#, r#"{"v":1}"#] {
            std::fs::write(path(dir.path()), bad).unwrap();
            assert_eq!(take(dir.path()), None, "{bad}");
            assert!(!path(dir.path()).exists(), "{bad}");
        }
        assert_eq!(parse(r#"{"v":1,"units":["nginx",3,"redis"]}"#), Some(vec!["nginx".to_string(), "redis".to_string()]));
    }

    #[test]
    fn only_units_that_ran_come_back() {
        for (state, want) in [(State::Running, true), (State::Starting, true), (State::Backoff, true), (State::Stopped, false), (State::Stopping, false), (State::Failed, false)] {
            assert_eq!(comes_back(state), want, "{state:?}");
        }
    }
}
