//! Every MySQL/MariaDB version the catalog offers on this OS installs from the mirror, sets up
//! its data folder, starts and runs queries through the engine: one fresh data dir per version.
//! Downloads every version (up to ~350 MB each), so it only runs when
//! `ENVKIT_E2E_MYSQL_VERSIONS` is set: `all`, or a comma list such as `5.7.44,13.0.2`.
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Instant;

use serde_json::{json, Value};

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone()
}

/// The folder named `name` anywhere under `root` (the data folder's place differs per OS).
fn walk_for(root: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    let dirs: Vec<_> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.iter().find(|p| p.file_name().is_some_and(|n| n == name)).cloned().or_else(|| dirs.iter().find_map(|d| walk_for(d, name)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_offered_mysql_version_installs_initializes_and_starts() {
    let Ok(want) = std::env::var("ENVKIT_E2E_MYSQL_VERSIONS") else {
        eprintln!("ENVKIT_E2E_MYSQL_VERSIONS unset: skipped");
        return;
    };
    let offered = envkit_core::services::installer::offered_versions("mysql");
    let versions: Vec<String> = if want == "all" { offered.clone() } else { want.split(',').map(|v| v.trim().to_string()).collect() };
    for v in &versions {
        assert!(offered.contains(v), "{v} is not offered: {offered:?}");
        let tmp = tempfile::tempdir().unwrap();
        let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let port = common::free_port();
        std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {port}\n")).unwrap();
        let (daemon, c) = common::spawn(&data, &home).await;
        let t = Instant::now();
        let r = c.call("services.install", json!({ "id": "mariadb", "version": v })).await.unwrap_or_else(|e| panic!("install {v}: {}", e.message));
        assert_eq!((r["service"]["installed"].clone(), r["service"]["version"].clone()), (json!(true), json!(v)), "{r}");
        let s = c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start {v}: {}", e.message));
        assert_eq!(s["state"], "running", "{v}: {s}");
        let st = service(&c.call("status", json!({})).await.unwrap(), "mariadb");
        assert_eq!((st["version"].clone(), st["state"].clone()), (json!(v), json!("running")), "{st}");
        c.call("db.create", json!({ "engine": "mariadb", "name": "parity_check" })).await.unwrap_or_else(|e| panic!("db.create on {v}: {}", e.message));
        let list = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap();
        assert!(list.as_array().unwrap().iter().any(|d| d == "parity_check"), "{v}: {list}");
        // A file the server doesn't own keeps the database's folder (ERROR 1010): the drop names it and leaves it alone, and works once it is gone.
        let dir = walk_for(&data, "parity_check").unwrap_or_else(|| panic!("{v}: no parity_check folder"));
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        let drop_db = || c.call("db.drop", json!({ "engine": "mariadb", "name": "parity_check" }));
        let e = drop_db().await.unwrap_err();
        eprintln!("{v}: {}", e.message);
        assert!(e.message.contains("did not remove (notes.txt)") && e.message.contains("drop the database again"), "{v}: {}", e.message);
        assert_eq!(std::fs::read_to_string(dir.join("notes.txt")).unwrap(), "mine", "{v}: never deleted");
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        drop_db().await.unwrap_or_else(|e| panic!("second db.drop on {v}: {}", e.message));
        let list = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap();
        assert!(!list.as_array().unwrap().iter().any(|d| d == "parity_check"), "{v}: {list}");
        let stopped = c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("stop {v}: {}", e.message));
        assert_eq!(stopped["state"], "stopped", "{v}: {stopped}");
        eprintln!("{v}: installed, initialized, started, queried and stopped in {:.1}s", t.elapsed().as_secs_f32());
        drop(c);
        drop(daemon);
    }
}
