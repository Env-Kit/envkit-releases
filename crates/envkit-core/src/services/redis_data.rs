//! Redis's data folder across the switch from classic EnvKit.
//!
//! Classic ran Redis with `dir <install>/data` (`services/redis/<version>/data`, see
//! src/bundled/redis-configure.ts) and Redis's default save rules; this build runs it on
//! `<data>/data/redis`. Without a carry-over every key (cache, sessions, queued jobs) is gone
//! after the switch. So when a classic data folder is adopted for the first time
//! (migration::adopt), and this build's folder holds no dataset yet, classic's `dump.rdb` and
//! append-only files are COPIED in (never moved: Switch back finds its folder as it left it).
//! Only then: an install an earlier build already adopted ran Redis without persistence, and
//! its classic dump is as old as that switch, so it is never imported later.

use std::path::{Path, PathBuf};

use crate::base::paths::DataDir;

/// What Redis persists in its `dir`: the RDB snapshot, the AOF folder (Redis 7+) and the
/// single-file AOF of older versions.
const DATASET: &[&str] = &["dump.rdb", "appendonlydir", "appendonly.aof"];

/// This build's Redis `dir`.
pub fn dir(data: &DataDir) -> PathBuf {
    data.root().join("data/redis")
}

fn has_dataset(dir: &Path) -> bool {
    DATASET.iter().any(|n| std::fs::symlink_metadata(dir.join(n)).is_ok())
}

/// Newest change among a folder's dataset files (the AOF folder by its own time).
fn newest(dir: &Path) -> Option<std::time::SystemTime> {
    DATASET.iter().filter_map(|n| std::fs::metadata(dir.join(n)).and_then(|m| m.modified()).ok()).max()
}

/// Classic's Redis folders that hold a dataset: `<install>/data` of every version under
/// `services/redis`, and of the recorded install (it may sit elsewhere). Newest first.
fn classic_dirs(data: &DataDir) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = crate::services::installer::installed_versions(data, "redis").iter().map(|v| crate::services::installer::install_dir(data, "redis", v).join("data")).collect();
    if let Some(active) = crate::services::installer::active_dir(data, "redis").map(|d| d.join("data")) {
        if !dirs.contains(&active) {
            dirs.push(active);
        }
    }
    dirs.retain(|d| has_dataset(d));
    dirs.sort_by_key(|d| std::cmp::Reverse(newest(d)));
    dirs
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let (src, dest) = (e.path(), to.join(e.file_name()));
        if e.file_type()?.is_dir() {
            copy_tree(&src, &dest)?;
        } else {
            std::fs::copy(&src, &dest)?;
        }
    }
    Ok(())
}

/// Copies classic's dataset into this build's Redis folder when that folder has none.
/// Returns the folder it came from (None: nothing to carry, or this build already has data).
/// Each item lands under a temporary name and is renamed in, so a copy cut short never
/// leaves a half dump for Redis to load. Called by the first adoption only, before any
/// service starts.
pub fn adopt_classic(data: &DataDir) -> Result<Option<PathBuf>, String> {
    let dest = dir(data);
    if has_dataset(&dest) {
        return Ok(None);
    }
    let Some(from) = classic_dirs(data).into_iter().next() else {
        return Ok(None);
    };
    std::fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    // The snapshot last: has_dataset stays false (and the copy is retried) until the
    // append-only files, which Redis prefers when `appendonly yes`, are in.
    for name in ["appendonlydir", "appendonly.aof", "dump.rdb"] {
        let src = from.join(name);
        let Ok(meta) = std::fs::metadata(&src) else { continue };
        let tmp = dest.join(format!("{name}.adopting"));
        let _ = std::fs::remove_dir_all(&tmp).or_else(|_| std::fs::remove_file(&tmp));
        let copied = if meta.is_dir() { copy_tree(&src, &tmp) } else { std::fs::copy(&src, &tmp).map(|_| ()) };
        copied.and_then(|()| std::fs::rename(&tmp, dest.join(name))).map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp).or_else(|_| std::fs::remove_file(&tmp));
            format!("{} → {}: {e}", src.display(), dest.display())
        })?;
    }
    Ok(Some(from))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classic(data: &DataDir, version: &str) -> PathBuf {
        let d = crate::services::installer::install_dir(data, "redis", version).join("data");
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn classic_dump_and_aof_are_copied_once_and_left_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("d"));
        let old = classic(&data, "8.2.1");
        std::fs::write(old.join("dump.rdb"), b"REDIS0012-classic").unwrap();
        std::fs::create_dir_all(old.join("appendonlydir")).unwrap();
        std::fs::write(old.join("appendonlydir/appendonly.aof.1.incr.aof"), b"*1").unwrap();
        // leftovers of a copy cut short are replaced
        std::fs::create_dir_all(dir(&data)).unwrap();
        std::fs::write(dir(&data).join("dump.rdb.adopting"), b"half").unwrap();

        assert_eq!(adopt_classic(&data).unwrap(), Some(old.clone()));
        assert_eq!(std::fs::read(dir(&data).join("dump.rdb")).unwrap(), b"REDIS0012-classic");
        assert_eq!(std::fs::read(dir(&data).join("appendonlydir/appendonly.aof.1.incr.aof")).unwrap(), b"*1");
        assert!(!dir(&data).join("dump.rdb.adopting").exists());
        // classic's folder is untouched (Switch back)
        assert_eq!(std::fs::read(old.join("dump.rdb")).unwrap(), b"REDIS0012-classic");

        // this build's data now wins: a later classic dump is never copied over it
        std::fs::write(dir(&data).join("dump.rdb"), b"REDIS0012-rust").unwrap();
        std::fs::write(old.join("dump.rdb"), b"REDIS0012-newer-classic").unwrap();
        assert_eq!(adopt_classic(&data).unwrap(), None);
        assert_eq!(std::fs::read(dir(&data).join("dump.rdb")).unwrap(), b"REDIS0012-rust");
    }

    #[test]
    fn nothing_to_carry_on_a_fresh_install_and_the_newest_version_folder_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("d"));
        assert_eq!(adopt_classic(&data).unwrap(), None);
        classic(&data, "7.0.0"); // an empty data folder holds nothing to carry
        assert_eq!(adopt_classic(&data).unwrap(), None);
        assert!(!dir(&data).join("dump.rdb").exists());

        let a = classic(&data, "7.0.0");
        let b = classic(&data, "8.2.1");
        std::fs::write(a.join("dump.rdb"), b"old").unwrap();
        std::fs::write(b.join("dump.rdb"), b"new").unwrap();
        let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(a.join("dump.rdb")).unwrap().set_modified(earlier).unwrap();
        assert_eq!(adopt_classic(&data).unwrap(), Some(b));
        assert_eq!(std::fs::read(dir(&data).join("dump.rdb")).unwrap(), b"new");
    }
}
