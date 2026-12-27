//! Keeps the log files EnvKit writes from growing without end.
//!
//! The web servers and the services hold their log open for as long as they run, so a renamed log
//! would be written on under its new name. Here the log is copied to `<log>.1` and then emptied in
//! place: whoever has it open for append goes on at the new end. (PHP opens its log for every
//! line, so `project_error_log` renames that one.) What is written between the copy and the
//! emptying, some milliseconds, is lost. Caddy and FrankenPHP rotate their sites' logs themselves
//! (`caddy::access_log`).

use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::settings::config::Config;
use crate::base::paths::DataDir;

/// A log past this size is rotated.
pub const ROTATE_AT: u64 = 10 << 20;
/// Past this size only the end of the log (ROTATE_AT) is kept: the first look after an update can
/// meet a log of many GB, and that must not take as long, or as much disk, again.
pub const DROP_AT: u64 = 100 << 20;

#[derive(Debug, PartialEq)]
pub enum Rotated {
    /// Not due (or no such file).
    Small,
    /// `<log>.1` has all of it.
    Done,
    /// `<log>.1` has its end.
    Cut,
    /// The disk has no room for the copy, and it was past DROP_AT: emptied all the same.
    Dropped,
    /// Nothing was changed, and why.
    Failed(String),
}

/// `<file>.1`, or another ending.
pub(crate) fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(ending);
    PathBuf::from(name)
}

/// Copies `file` to `<file>.1`, then empties it in place. A stat when nothing is due.
pub fn rotate_in_place(file: &Path) -> Rotated {
    rotate_with(file, keep)
}

/// `keep`: [`keep`], which a test can't make run out of disk.
fn rotate_with(file: &Path, keep: fn(&File, u64, bool, &Path) -> std::io::Result<()>) -> Rotated {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // A link is somebody's own arrangement: what it points to is not ours to empty.
    let size = || std::fs::symlink_metadata(file).ok().filter(|m| m.file_type().is_file()).map_or(0, |m| m.len());
    if size() <= ROTATE_AT {
        return Rotated::Small;
    }
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let len = size();
    if len <= ROTATE_AT {
        return Rotated::Small;
    }
    // Opened for the emptying first: a log that can't be emptied isn't copied at every look.
    let log = match OpenOptions::new().read(true).write(true).open(file) {
        Ok(f) => f,
        Err(e) => return Rotated::Failed(e.to_string()),
    };
    let cut = len > DROP_AT;
    let copied = keep(&log, len, cut, file);
    // Only a full disk is worth the lines: a `.1` that is open in a viewer, or a scanner on the
    // copy, is over at one of the next looks.
    if let Err(e) = &copied {
        if !(cut && matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)) {
            return Rotated::Failed(e.to_string());
        }
    }
    match log.set_len(0) {
        Err(e) => Rotated::Failed(e.to_string()),
        Ok(()) if copied.is_err() => Rotated::Dropped,
        Ok(()) if cut => Rotated::Cut,
        Ok(()) => Rotated::Done,
    }
}

/// Writes `log` (its last ROTATE_AT bytes from a line start with `cut`) as `<file>.1`. The older
/// one stays until the new one is complete.
fn keep(mut log: &File, len: u64, cut: bool, file: &Path) -> std::io::Result<()> {
    let new = beside(file, ".1.tmp");
    let copied = (|| {
        let mut out = File::create(&new)?;
        if cut {
            log.seek(SeekFrom::Start(len - ROTATE_AT))?;
            let mut end = Vec::with_capacity(ROTATE_AT as usize);
            log.take(ROTATE_AT).read_to_end(&mut end)?;
            // From the next line start; one line longer than all of it is kept as it is.
            let from = end.iter().position(|b| *b == b'\n').map(|i| i + 1).filter(|i| *i < end.len()).unwrap_or(0);
            out.write_all(&end[from..])?;
        } else {
            // With a bound: a service that writes faster than this copies would keep it here.
            std::io::copy(&mut log.take(DROP_AT), &mut out)?;
        }
        drop(out);
        crate::base::atomic::rename_retrying(&new, &beside(file, ".1"))
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    copied
}

/// The logs that are rotated here. `units`: (id, log file, opened with append) of the services
/// that were started ([`crate::services::supervisor::Supervisor::logs`]).
pub fn targets(cfg: &Config, data: &DataDir, units: &[(String, PathBuf, bool)]) -> Vec<PathBuf> {
    let mut out: BTreeSet<PathBuf> = BTreeSet::new();
    let runs = |id: &str| crate::services::web_server::unit(&cfg.web_server) == id || crate::services::web_server::extras(&cfg.web_server, &cfg.extra_web_servers).contains(&id);
    let sites = data.logs().join("sites");
    // The sites, and what else has a folder there (the default page, the database tools).
    let mut folders: BTreeSet<PathBuf> = cfg.sites.iter().map(|s| sites.join(&s.name)).collect();
    folders.extend(std::fs::read_dir(&sites).into_iter().flatten().flatten().map(|e| e.path()));
    // A link here leads to files that aren't EnvKit's.
    folders.retain(|f| !std::fs::symlink_metadata(f).is_ok_and(|m| m.file_type().is_symlink()));
    // Also those of a server that isn't used any more: what it left can be big. `access.log` is
    // Caddy's and FrankenPHP's too, and theirs while one of them runs without nginx. `error.log`:
    // the database tools' (`render`).
    out.extend([data.log_for("nginx-access"), data.log_for("nginx-error")]);
    out.extend(folders.iter().flat_map(|f| ["error.log", "apache-access.log", "apache-error.log"].map(|l| f.join(l))));
    if runs("nginx") || !(runs("caddy") || runs("frankenphp")) {
        out.extend(folders.iter().map(|f| f.join("access.log")));
    }
    if cfg!(unix) {
        // php-fpm's own error log, one per pool (`render::php_fpm_conf_for`): the default PHP's,
        // then each `php-<version>` unit's.
        out.insert(data.log_for("php-fpm-error"));
        out.extend(units.iter().filter(|(id, _, _)| id.starts_with("php-")).map(|(id, _, _)| data.log_for(&format!("{id}-error"))));
    }
    // Without append the program goes on where the old end was, and the emptied file would become
    // a hole of that size. A log outside logs/ is the database's own, in its data folder.
    out.extend(units.iter().filter(|(_, log, append)| *append && log.starts_with(data.logs())).map(|(_, log, _)| log.clone()));
    out.into_iter().collect()
}

/// Rotates what is due. A log that can't be is noted once, not at every look.
pub fn rotate(logs: &[PathBuf]) {
    static NOTED: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());
    for log in logs {
        let why = match rotate_in_place(log) {
            Rotated::Small | Rotated::Done => continue,
            Rotated::Cut => {
                tracing::info!("{}: past {} MB; its last {} MB are in {}", log.display(), DROP_AT >> 20, ROTATE_AT >> 20, beside(log, ".1").display());
                continue;
            }
            Rotated::Dropped => format!("past {} MB with no room on the disk for a copy; emptied without one", DROP_AT >> 20),
            Rotated::Failed(e) => format!("past {} MB but could not be rotated: {e}", ROTATE_AT >> 20),
        };
        if NOTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(log.clone()) {
            tracing::warn!("{}: {why}", log.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::config::Site;

    #[test]
    fn log_rotation_lets_an_open_log_go_on() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("nginx-access.log");
        let mut w = std::fs::OpenOptions::new().create(true).append(true).open(&f).unwrap();
        w.write_all(&vec![b'a'; 11 << 20]).unwrap();
        assert_eq!(rotate_in_place(&f), Rotated::Done);
        w.write_all(b"x").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"x", "the same handle goes on at the new end");
        assert_eq!(std::fs::metadata(t.path().join("nginx-access.log.1")).unwrap().len(), 11 << 20);
        assert_eq!(rotate_in_place(&f), Rotated::Small);
    }

    #[test]
    fn log_rotation_keeps_only_the_end_of_a_huge_log() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("access.log");
        let mut all = Vec::with_capacity(102 << 20);
        let mut n = 0;
        while all.len() < 101 << 20 {
            n += 1;
            writeln!(all, "line {n} {}", "-".repeat(200)).unwrap();
        }
        std::fs::write(&f, &all).unwrap();
        assert_eq!(rotate_in_place(&f), Rotated::Cut);
        assert_eq!(std::fs::metadata(&f).unwrap().len(), 0);
        let kept = std::fs::read(t.path().join("access.log.1")).unwrap();
        assert!(kept.len() as u64 <= ROTATE_AT && kept.len() as u64 > ROTATE_AT - 1000, "{}", kept.len());
        assert!(kept.starts_with(b"line ") && all.ends_with(&kept));
    }

    #[test]
    fn log_rotation_with_a_copy_that_fails_keeps_the_log() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("access.log");
        // A folder in the way stands for a `.1` that can't be replaced: open in a viewer, scanned.
        std::fs::create_dir_all(t.path().join("access.log.1/x")).unwrap();
        for mb in [11u64, 101] {
            std::fs::write(&f, vec![b'a'; (mb << 20) as usize]).unwrap();
            assert!(matches!(rotate_in_place(&f), Rotated::Failed(_)), "{mb} MB");
            assert_eq!(std::fs::metadata(&f).unwrap().len(), mb << 20, "the log is kept");
            assert!(!t.path().join("access.log.1.tmp").exists());
        }
        // Out of disk: a log that big goes without a copy, a smaller one waits.
        let full = |_: &File, _: u64, _: bool, _: &Path| Err(ErrorKind::StorageFull.into());
        let g = t.path().join("error.log");
        std::fs::write(&g, vec![b'a'; 11 << 20]).unwrap();
        assert!(matches!(rotate_with(&g, full), Rotated::Failed(_)));
        assert_eq!(std::fs::metadata(&g).unwrap().len(), 11 << 20);
        std::fs::write(&g, vec![b'a'; 101 << 20]).unwrap();
        assert_eq!(rotate_with(&g, full), Rotated::Dropped);
        assert_eq!(std::fs::metadata(&g).unwrap().len(), 0);
        // The next look, with the way clear.
        std::fs::remove_dir_all(t.path().join("access.log.1")).unwrap();
        assert_eq!(rotate_in_place(&f), Rotated::Cut);
    }

    /// A site's log folder that is a link (moved to another disk, or shared) is its owner's.
    #[test]
    fn log_rotation_does_not_follow_a_linked_folder() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let (sites, own) = (data.logs().join("sites"), t.path().join("own"));
        std::fs::create_dir_all(&sites).unwrap();
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(sites.join("blog")).unwrap();
        for link in ["shop", "old"] {
            #[cfg(windows)]
            crate::app::data_dir::create_junction(&own, &sites.join(link)).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&own, sites.join(link)).unwrap();
        }
        let mut cfg = Config::default();
        cfg.sites.push(Site { name: "shop".into(), root: t.path().join("shop"), ..Default::default() });
        let all = targets(&cfg, &data, &[]);
        assert!(all.contains(&sites.join("blog").join("access.log")));
        assert!(!all.iter().any(|p| p.starts_with(sites.join("shop")) || p.starts_with(sites.join("old"))), "{all:?}");
    }

    #[test]
    fn log_rotation_targets() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path());
        let mut cfg = Config::default();
        cfg.sites.push(Site { name: "shop".into(), root: t.path().join("shop"), ..Default::default() });
        std::fs::create_dir_all(data.logs().join("sites").join("default")).unwrap();
        let site = |site: &str, log: &str| data.logs().join("sites").join(site).join(log);
        let mysql = data.root().join("services/mysql/8.4.3/data/mysql-error.log");
        let units = [
            ("mailpit".to_string(), data.log_for("mailpit"), true),
            ("php-8.3.9".to_string(), data.log_for("php-8.3.9"), true),
            ("redis".to_string(), data.log_for("redis"), false),
            ("mariadb".to_string(), mysql.clone(), true),
        ];
        let on = targets(&cfg, &data, &units);
        for log in [data.log_for("nginx-access"), data.log_for("nginx-error"), site("shop", "access.log"), site("default", "access.log"), site("default", "error.log"), site("shop", "apache-access.log"), data.log_for("mailpit"), data.log_for("php-8.3.9")] {
            assert!(on.contains(&log), "{} in {on:?}", log.display());
        }
        for log in [data.log_for("redis"), mysql] {
            assert!(!on.contains(&log), "{} in {on:?}", log.display());
        }
        for pool in ["php-fpm-error", "php-8.3.9-error"] {
            assert_eq!(on.contains(&data.log_for(pool)), cfg!(unix), "{pool}");
        }
        cfg.web_server = "apache".into();
        let on = targets(&cfg, &data, &[]);
        for log in [site("shop", "apache-access.log"), site("shop", "apache-error.log"), site("shop", "access.log"), data.log_for("nginx-access")] {
            assert!(on.contains(&log), "{} in {on:?}: nginx's old ones too", log.display());
        }
        // Caddy and FrankenPHP rotate their own. (Linux has no FrankenPHP: nginx runs in its place.)
        for own in ["caddy", "frankenphp"].into_iter().filter(|id| crate::services::web_server::AVAILABLE.contains(id)) {
            cfg.web_server = own.into();
            assert!(!targets(&cfg, &data, &[]).iter().any(|l| l.ends_with("access.log")), "{own}");
        }
        cfg.extra_web_servers = vec!["nginx".into()];
        assert!(targets(&cfg, &data, &[]).contains(&site("shop", "access.log")), "nginx next to it");
    }

    /// The Logs page follows a file across its rotation.
    #[test]
    fn log_rotation_is_followed() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join("access.log");
        std::fs::write(&f, vec![b'a'; 11 << 20]).unwrap();
        let mut follow = crate::sites::log_follow::start("access.log", f.clone(), false, None);
        rotate(std::slice::from_ref(&f));
        OpenOptions::new().append(true).open(&f).unwrap().write_all(b"next\n").unwrap();
        let out = crate::sites::log_follow::step(&mut follow, &|| None, crate::sites::log_follow::MAX_CATCHUP_BYTES);
        assert_eq!(out[0]["event"]["kind"], "truncated", "{out:?}");
        assert_eq!(out[1]["chunk"], "next\n");
    }
}
