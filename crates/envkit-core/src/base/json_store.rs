//! The small JSON files that keep a few values each (`machine-state.json`, `analytics.json`, a
//! site's debug state): reading one, changing it and writing it back is one step in this process,
//! and a reader sees the old file or the new one.

use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::base::sync::Lock;

/// One for all of them: they are tiny and seldom written.
static LOCK: Mutex<()> = Mutex::new(());

/// Runs `f` while nothing in this process changes one of these files.
pub fn locked<T>(f: impl FnOnce() -> T) -> T {
    let _one = LOCK.guard();
    f()
}

/// The object in the file; empty when it is missing, damaged or can't be read.
pub fn read(file: &Path) -> Map<String, Value> {
    locked(|| load(file)).unwrap_or_default()
}

/// A damaged file counts as empty (nothing in it can be used); one that can't be read is an error.
fn load(file: &Path) -> io::Result<Map<String, Value>> {
    match std::fs::read(file) {
        Ok(b) => Ok(serde_json::from_slice::<Value>(&b).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(e),
    }
}

/// Changes the file and returns its new content. One that can't be read stays as it is: writing
/// it anew would drop every other value. `mode`: as in [`crate::base::atomic::write_atomic_mode`].
pub fn update(file: &Path, mode: Option<u32>, change: impl FnOnce(&mut Map<String, Value>)) -> io::Result<Map<String, Value>> {
    locked(|| {
        // A damaged file is put aside first, so nothing in it is lost.
        let mut all: Map<String, Value> = crate::base::atomic::read_json_to_change(file).map_err(io::Error::other)?;
        change(&mut all);
        let text = serde_json::to_vec_pretty(&all).map_err(io::Error::other)?;
        crate::base::atomic::write_atomic_mode(file, &text, mode)?;
        Ok(all)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writers lose nothing, and a file that can't be read is never written over.
    #[test]
    fn a_json_file_is_changed_in_one_step() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("sub/state.json");
        assert!(read(&file).is_empty());
        std::thread::scope(|s| {
            for w in 0..4 {
                let file = &file;
                s.spawn(move || {
                    for i in 0..25 {
                        update(file, None, |m| drop(m.insert(format!("{w}-{i}"), Value::from(i)))).unwrap();
                        assert!(read(file).contains_key(&format!("{w}-{i}")));
                    }
                });
            }
        });
        assert_eq!(read(&file).len(), 100);
        std::fs::write(&file, "{nope").unwrap();
        assert_eq!(update(&file, None, |m| drop(m.insert("a".into(), Value::from(1)))).unwrap().len(), 1);
        // A folder in its place fails the read on every system.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(update(&file, None, |_| ()).is_err());
    }
}
