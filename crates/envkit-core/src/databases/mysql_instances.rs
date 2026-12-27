//! Several MySQL/MariaDB versions running at once (Electron's mysql-instances.ts, #105). The
//! active version is the main `mariadb` unit on `ports.mysql`; any other installed version runs
//! next to it as `mysql-<version>` on its own sticky port, and the ones the user left running come
//! back with Start all. Every version already has its own folder, data and my.ini.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Extra instances listen on 3307, 3308, … (a test moves the range with ENVKIT_MYSQL_INSTANCE_BASE_PORT).
pub const BASE_PORT: u16 = 3307;
pub const MAX_PORT: u16 = 3399;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    /// Sticky: a version keeps it while it stays installed and non-active.
    pub port: u16,
    /// Started by the user and not stopped since.
    #[serde(default)]
    pub autostart: bool,
}

pub type Map = BTreeMap<String, Instance>;

pub fn base_port() -> u16 {
    std::env::var("ENVKIT_MYSQL_INSTANCE_BASE_PORT").ok().and_then(|p| p.parse().ok()).filter(|p| *p > 0).unwrap_or(BASE_PORT)
}

fn max_port(base: u16) -> u16 {
    base.saturating_add(MAX_PORT - BASE_PORT)
}

/// The `mysql` service ships MariaDB and Oracle MySQL under one catalog id. Which one a version
/// is: what its catalog download says (a `mariadb` archive, or Oracle's `mysql.com` one), else
/// the major number as a last resort (MariaDB is 10.x and up, MySQL 5.7/8.x/9.x).
pub fn is_mariadb(version: &str) -> bool {
    for a in crate::services::installer::catalog().into_iter().filter(|a| a.id == "mysql" && a.version == version) {
        let sources: Vec<String> = std::iter::once(a.mirror.clone()).chain(a.urls.iter().cloned()).map(|u| u.to_lowercase()).collect();
        if sources.iter().any(|u| u.contains("mariadb")) {
            return true;
        }
        if sources.iter().any(|u| u.contains("mysql.com")) {
            return false;
        }
    }
    by_number(version)
}

fn by_number(version: &str) -> bool {
    version.split('.').next().and_then(|m| m.parse::<u32>().ok()).is_some_and(|m| m >= 10)
}

/// [`is_mariadb`] for an installed version: a `mariadbd` binary says MariaDB; otherwise (only
/// `mysqld`, which MariaDB up to 10.4 also ships as its server, or nothing) the catalog, then
/// the number.
pub fn is_mariadb_at(dir: &std::path::Path, version: &str) -> bool {
    let exe = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
    dir.join("bin").join(exe("mariadbd")).is_file() || is_mariadb(version)
}

pub fn engine_label(version: &str) -> &'static str {
    if is_mariadb(version) {
        "MariaDB"
    } else {
        "MySQL"
    }
}

pub fn unit(version: &str) -> String {
    format!("mysql-{version}")
}

/// An instance's start error in the user's words: "mysql-11.8.9: …" → "MariaDB 11.8.9: …".
pub fn relabel_error(message: &str, version: &str) -> String {
    let id = format!("{}: ", unit(version));
    let Some(rest) = message.strip_prefix(&id) else { return message.to_string() };
    let engine = engine_label(version);
    let label = format!("{engine} {version}");
    match rest.strip_prefix(&format!("{engine} ")) {
        Some(tail) if !rest.starts_with(&label) => format!("{label} {tail}"),
        _ => format!("{label}: {rest}"),
    }
}

/// Drops versions that can no longer run as an extra instance (uninstalled, or now the active
/// one). The others keep their port: a port that moves breaks the DB_PORT in a project's .env.
pub fn prune(map: &Map, active: Option<&str>, installed: &[String]) -> Map {
    map.iter().filter(|(v, i)| Some(v.as_str()) != active && installed.contains(v) && i.port > 0).map(|(v, i)| (v.clone(), *i)).collect()
}

/// `version`'s port: its own when it has one, else the lowest free one from the base port that is
/// not the main port, not another instance's and not listened on. None when the range is used up.
pub fn pick_port(map: &Map, version: &str, main_port: u16, is_busy: &dyn Fn(u16) -> bool) -> Option<u16> {
    if let Some(i) = map.get(version).filter(|i| i.port > 0) {
        return Some(i.port);
    }
    let base = base_port();
    let taken: Vec<u16> = map.iter().filter(|(v, _)| v.as_str() != version).map(|(_, i)| i.port).chain([main_port]).collect();
    (base..=max_port(base)).find(|p| !taken.contains(p) && !is_busy(*p))
}

/// Versions to bring up on Start all, in version order.
pub fn autostart_versions(map: &Map, active: Option<&str>, installed: &[String]) -> Vec<String> {
    let mut v: Vec<String> = prune(map, active, installed).into_iter().filter(|(_, i)| i.autostart).map(|(v, _)| v).collect();
    v.sort_by_key(|v| v.split('.').map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>());
    v
}

/// Something already uses `port` (see `process::port_in_use`).
pub fn port_busy(port: u16) -> bool {
    crate::base::process::port_in_use(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(entries: &[(&str, u16, bool)]) -> Map {
        entries.iter().map(|(v, p, a)| (v.to_string(), Instance { port: *p, autostart: *a })).collect()
    }

    #[test]
    fn ports_are_sticky_and_skip_the_taken_ones() {
        let m = map(&[("10.11.19", 3307, true)]);
        assert_eq!(pick_port(&m, "10.11.19", 3306, &|_| true), Some(3307));
        assert_eq!(pick_port(&m, "8.4.4", 3306, &|_| false), Some(3308));
        assert_eq!(pick_port(&m, "8.4.4", 3308, &|p| p == 3309), Some(3310));
        assert_eq!(pick_port(&Map::new(), "8.4.4", 3306, &|_| true), None);
    }

    #[test]
    fn pruning_and_autostart() {
        let m = map(&[("10.11.19", 3307, true), ("11.8.9", 3308, true), ("8.4.4", 3309, false), ("5.7.44", 3310, true)]);
        let installed: Vec<String> = ["10.11.19", "11.8.9", "8.4.4"].iter().map(|s| s.to_string()).collect();
        let p = prune(&m, Some("11.8.9"), &installed);
        assert_eq!(p.keys().collect::<Vec<_>>(), ["10.11.19", "8.4.4"]);
        assert_eq!(autostart_versions(&m, Some("11.8.9"), &installed), ["10.11.19"]);
    }

    #[test]
    fn errors_name_the_engine_and_version() {
        assert_eq!(relabel_error("mysql-11.8.9: MariaDB can't create its data folder", "11.8.9"), "MariaDB 11.8.9 can't create its data folder");
        assert_eq!(relabel_error("mysql-8.4.4: port in use", "8.4.4"), "MySQL 8.4.4: port in use");
        assert_eq!(relabel_error("something else", "8.4.4"), "something else");
        assert_eq!(engine_label("10.11.19"), "MariaDB");
        // The catalog's Oracle archives say MySQL whatever the number; on disk the binaries decide.
        assert!(!is_mariadb("9.7.2") && !is_mariadb("8.4.3") && is_mariadb("11.8.9"));
        let d = tempfile::tempdir().unwrap();
        let exe = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
        let (maria, mysql) = (d.path().join("m"), d.path().join("o"));
        for (dir, files) in [(&maria, vec!["mariadbd", "mysqld"]), (&mysql, vec!["mysqld"])] {
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            for f in files {
                std::fs::write(dir.join("bin").join(exe(f)), b"x").unwrap();
            }
        }
        assert!(is_mariadb_at(&maria, "8.0.1"), "mariadbd beats the number");
        assert!(!is_mariadb_at(&mysql, "8.4.3") && is_mariadb_at(&mysql, "10.4.34"), "only mysqld (MariaDB <= 10.4 too): the catalog, then the number");
        assert!(is_mariadb_at(&d.path().join("none"), "10.11.19"), "nothing on disk: catalog, then number");
    }
}
