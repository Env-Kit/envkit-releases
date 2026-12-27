//! Installing another version of a service that keeps its data in the version's folder
//! (PostgreSQL, MongoDB, MySQL/MariaDB, MinIO, RustFS) through the real envkitd: the active
//! version stays active and the manifest is not touched, where 0.34.0-beta.9 made the new
//! version active and the server came up on a fresh, empty data folder (all databases "gone").
//! Switching is the explicit `set_active_version`.
//!
//! And envkit-releases #207 across versions: a record naming a folder outside the data dir (the
//! live data after a data-dir move) survives a side-by-side install and a switch to another
//! version and back; beta.9 rewrote it to the stale copy under the data dir.
//!
//! No download: the version the build offers is already on disk (the installer's "Already
//! installed" path), so the test needs no network and starts no server.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn toml_str(p: &Path) -> String {
    format!("\"{}\"", p.to_string_lossy().replace('\\', "\\\\"))
}

/// config.toml names the path `p` (as a literal or an escaped string).
fn names(cfg: &str, p: &Path) -> bool {
    cfg.contains(&format!("'{}'", p.to_string_lossy())) || cfg.contains(&toml_str(p))
}

fn service(st: &Value, id: &str) -> Option<Value> {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned()
}

fn manifest_text(data: &Path) -> String {
    std::fs::read_to_string(data.join("services/manifest.json")).unwrap()
}

fn manifest(data: &Path) -> Value {
    serde_json::from_str(&manifest_text(data)).unwrap()
}

/// A version folder as an install leaves it: `bin/`, and the service's executable at its top.
fn seed(data: &Path, cat: &str, version: &str) -> PathBuf {
    let dir = data.join("services").join(cat).join(version);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(dir.join(format!("{cat}{}", std::env::consts::EXE_SUFFIX)), "").unwrap();
    dir
}

async fn stop(daemon: common::Daemon, c: envkitd::client::Client) {
    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    let mut daemon = daemon;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

const OLD: &str = "0.0.1";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installing_another_version_keeps_the_active_one_and_its_data() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("services")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    // (service id, catalog id): the active version 0.0.1 holds the user's data.
    let all = [("postgres", "postgres"), ("mongodb", "mongodb"), ("mariadb", "mysql"), ("minio", "minio"), ("rustfs", "rustfs")];
    let mut m = serde_json::Map::new();
    for (_, cat) in all {
        let dir = seed(&data, cat, OLD);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("data").join("mine"), "databases").unwrap();
        m.insert(cat.into(), json!({ "version": OLD, "path": dir, "installedAt": "2026-07-13T10:00:00.000Z" }));
    }
    std::fs::write(data.join("services/manifest.json"), serde_json::to_string_pretty(&Value::Object(m)).unwrap()).unwrap();
    let rustfs_old = data.join("services").join("rustfs").join(OLD);
    let rustfs_section = format!(
        "[services.rustfs]\nenabled = true\nbinary = {}\nport = 9611\nconsole_port = 9612\ndata_dir = {}\naccess_key = \"KEEPMEKEEPMEKEEPME12\"\nsecret_key = \"0123456789abcdef0123456789abcdef01234567\"\nbucket = \"media\"\ninstalled_version = \"{OLD}\"\n",
        toml_str(&rustfs_old.join(format!("rustfs{}", std::env::consts::EXE_SUFFIX))),
        toml_str(&rustfs_old.join("data")),
    );
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n{rustfs_section}")).unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;

    let st = c.call("status", json!({})).await.unwrap();
    let mut checked = vec![];
    for (id, cat) in all {
        // What this build offers for this OS (none: the service comes from the system's packages).
        let Some(offered) = service(&st, id).and_then(|s| s["installable"].as_str().map(str::to_string)) else {
            eprintln!("SKIP {id}: not a download on this OS");
            continue;
        };
        let new = seed(&data, cat, &offered);
        let before = manifest_text(&data);
        let config_before = std::fs::read_to_string(data.join("config.toml")).unwrap();

        let r = c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {e}"));
        let note = r["note"].as_str().unwrap_or_else(|| panic!("{id}: no note in {r}"));
        assert!(note.contains("side by side") && note.contains(&format!("{OLD} stays active")), "{id}: {note}");
        assert_eq!(manifest_text(&data), before, "{id}: the install must not touch the manifest");
        assert_eq!(std::fs::read_to_string(data.join("config.toml")).unwrap(), config_before, "{id}: nor config.toml");
        let listed = c.call("services.installedVersions", json!({ "id": id })).await;
        if let Ok(l) = listed {
            assert!(l.as_array().is_some_and(|a| a.iter().any(|v| v == offered.as_str()) && a.iter().any(|v| v == OLD)), "{id}: both versions are installed: {l}");
        }

        // An update to that version is the same install: still side by side.
        c.call("services.update", json!({ "id": id, "version": offered })).await.unwrap_or_else(|e| panic!("update {id}: {e}"));
        assert_eq!(manifest_text(&data), before, "{id}: an update must not switch either");

        // The explicit switch moves to the new version, and back.
        c.call("services.setActive", json!({ "id": id, "version": offered })).await.unwrap_or_else(|e| panic!("switch {id}: {e}"));
        assert_eq!(manifest(&data)[cat]["version"], json!(offered), "{id}");
        if id == "rustfs" {
            let cfg = std::fs::read_to_string(data.join("config.toml")).unwrap();
            assert!(names(&cfg, &new.join("data")), "RustFS's section follows the switch: {cfg}");
            assert!(cfg.contains("KEEPMEKEEPMEKEEPME12"), "credentials kept: {cfg}");
        }
        c.call("services.setActive", json!({ "id": id, "version": OLD })).await.unwrap_or_else(|e| panic!("switch back {id}: {e}"));
        assert_eq!(manifest(&data)[cat]["version"], json!(OLD), "{id}");
        if id == "rustfs" {
            let cfg = std::fs::read_to_string(data.join("config.toml")).unwrap();
            assert!(names(&cfg, &rustfs_old.join("data")) && !names(&cfg, &new.join("data")), "and back: {cfg}");
        }
        assert_eq!(std::fs::read_to_string(data.join("services").join(cat).join(OLD).join("data").join("mine")).unwrap(), "databases");
        checked.push(id);
    }
    assert!(checked.contains(&"rustfs"), "RustFS is a download on every OS: {checked:?}");
    #[cfg(any(target_os = "macos", windows))]
    assert!(checked.contains(&"postgres") && checked.contains(&"mongodb") && checked.contains(&"mariadb"), "{checked:?}");
    stop(daemon, c).await;
}

/// #207 across versions (MySQL/MariaDB is a download on macOS and Windows).
#[cfg(any(target_os = "macos", windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recorded_folder_outside_the_data_dir_survives_an_install_and_a_switch_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("D envkit"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("services")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    // The live folder classic ran (outside the data dir) and the July copy under the data dir,
    // both with data; this build ran the live one last.
    let live = tmp.path().join("C ProgramData envkit").join("services").join("mysql").join(OLD);
    let stale = seed(&data, "mysql", OLD);
    for root in [&live, &stale] {
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(root.join("data").join("mysql")).unwrap();
        std::fs::write(root.join("data").join("ibdata1"), "x").unwrap();
    }
    let m = json!({ "mysql": { "version": OLD, "path": live, "ranFrom": live, "installedAt": "2026-07-13T10:00:00.000Z" } });
    std::fs::write(data.join("services/manifest.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();
    std::fs::write(data.join("switch-state.json"), r#"{"v":1,"from":"electron"}"#).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;

    let st = c.call("status", json!({})).await.unwrap();
    let offered = service(&st, "mariadb").unwrap()["installable"].as_str().unwrap().to_string();
    seed(&data, "mysql", &offered);
    let before = manifest_text(&data);

    // Another version installed side by side: the record still names the live folder.
    let r = c.call("services.install", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("install: {e}"));
    assert!(r["note"].as_str().is_some_and(|n| n.contains("side by side")), "{r}");
    assert_eq!(manifest_text(&data), before, "beta.9 rewrote `path` to the copy under the data dir and dropped `ranFrom`");

    // Switched to the new version and back: the live folder again, never the July copy.
    c.call("services.setActive", json!({ "id": "mariadb", "version": offered })).await.unwrap_or_else(|e| panic!("switch: {e}"));
    let rec = manifest(&data)["mysql"].clone();
    assert_eq!(rec["version"], json!(offered), "{rec}");
    assert_eq!(rec["roots"][OLD]["path"], json!(live.to_string_lossy()), "{rec}");
    c.call("services.setActive", json!({ "id": "mariadb", "version": OLD })).await.unwrap_or_else(|e| panic!("switch back: {e}"));
    let rec = manifest(&data)["mysql"].clone();
    assert_eq!(rec["version"], json!(OLD), "{rec}");
    assert_eq!(rec["path"], json!(live.to_string_lossy()), "{rec}");
    assert_eq!(rec["ranFrom"], json!(live.to_string_lossy()), "{rec}");
    assert!(live.join("data").join("ibdata1").is_file() && stale.join("data").join("ibdata1").is_file(), "nothing moved or deleted");
    stop(daemon, c).await;
}
