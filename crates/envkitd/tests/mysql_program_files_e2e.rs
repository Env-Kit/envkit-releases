//! A MariaDB whose server.dll or mysqld.exe is gone (an antivirus took it) must not be offered a
//! data folder reset by Diagnose & repair. A new data folder can't fix the program, so
//! the engine refuses the reset for every "the program is broken" cause and brings the version's
//! own files back instead (`mysql.reinstallFiles`), with the databases where they are.
//! - The refusals: planted files, no download.
//! - The reinstall: a real MariaDB (~90 MB), only when `ENVKIT_E2E_MYSQL_VERSIONS` names versions.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::Path;

fn write_config(data: &Path) {
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n[services.mysql]\nport = {}\n", common::free_port())).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_server_program_never_resets_the_data_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&home).unwrap();
    write_config(&data);
    let ver = "11.8.10";
    let root = data.join("services").join("mysql").join(ver);
    let (bin, db) = (root.join("bin"), root.join("data"));
    std::fs::create_dir_all(&bin).unwrap();
    // A fresh data folder (no schema of the user's): what a reset is allowed on.
    std::fs::create_dir_all(db.join("mysql")).unwrap();
    std::fs::write(db.join("ibdata1"), "x").unwrap();
    std::fs::write(data.join("services").join("manifest.json"), json!({ "mysql": { "version": ver, "path": root, "installedAt": "2026-12-22T00:00:00.000Z" } }).to_string()).unwrap();
    let stub = "MZ..server.dll..";
    for f in ["mariadbd.exe", "mysqld.exe", "mariadb-install-db.exe"] {
        std::fs::write(bin.join(f), stub).unwrap();
    }
    let (_daemon, c) = common::spawn(&data, &home).await;

    let refused = async |what: &str, says: &str, reinstall: bool| {
        let k = c.call("mysql.freshRepairCheck", json!({})).await.unwrap_or_else(|e| panic!("{what}: {}", e.message));
        assert_eq!((k["eligible"].clone(), k["program"]["reinstall"].clone(), k["program"]["version"].clone()), (json!(false), json!(reinstall), json!(ver)), "{what}: {k}");
        assert!(k["program"]["message"].as_str().unwrap().contains(says), "{what}: {k}");
        let e = c.call("mysql.reinitFreshDataDir", json!({})).await.expect_err(what);
        assert!(e.message.contains(says) && e.message.contains("was left as it is"), "{what}: {}", e.message);
        assert!(db.join("ibdata1").is_file(), "{what}: the data folder is where it was");
        assert_eq!(std::fs::read_dir(&root).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("broken")).count(), 0, "{what}");
    };

    refused("no server.dll", "server.dll is missing from the MariaDB install folder", true).await;
    // All there, but not a program Windows can run.
    std::fs::write(bin.join("server.dll"), "x").unwrap();
    refused("a damaged mysqld.exe", "mysqld.exe", false).await;
    // The server's own programs gone: the version is still known, and so is its data folder.
    for f in ["mariadbd.exe", "mysqld.exe"] {
        std::fs::remove_file(bin.join(f)).unwrap();
    }
    refused("no mysqld.exe", "mysqld.exe is missing from the MariaDB install folder", true).await;
    // Diagnose & repair answers (it doesn't throw), so the window gets to the offer.
    let r = c.call("services.repair", json!({ "id": "mariadb" })).await.unwrap();
    assert_eq!(r["started"], json!(false), "{r}");
    assert!(db.join("ibdata1").is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reinstall_brings_the_files_back_and_keeps_the_databases() {
    let Ok(want) = std::env::var("ENVKIT_E2E_MYSQL_VERSIONS") else {
        eprintln!("ENVKIT_E2E_MYSQL_VERSIONS unset: skipped");
        return;
    };
    for ver in want.split(',').map(str::trim).filter(|v| *v != "all") {
        let tmp = tempfile::tempdir().unwrap();
        let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
        std::fs::create_dir_all(&home).unwrap();
        write_config(&data);
        let (_daemon, c) = common::spawn(&data, &home).await;
        c.call("services.install", json!({ "id": "mariadb", "version": ver })).await.unwrap_or_else(|e| panic!("install {ver}: {}", e.message));
        assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
        c.call("db.create", json!({ "engine": "mariadb", "name": "kept_shop" })).await.unwrap();
        let e = c.call("mysql.reinstallFiles", json!({})).await.expect_err("while it runs");
        assert!(e.message.contains("is running"), "{}", e.message);
        c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
        let k = c.call("mysql.freshRepairCheck", json!({})).await.unwrap();
        assert_eq!((k["program"].clone(), k["userData"].clone()), (Value::Null, json!(["kept_shop"])), "a healthy install: {k}");

        let root = data.join("services").join("mysql").join(ver);
        let ini = std::fs::read_to_string(root.join("my.ini")).unwrap();
        for f in ["server.dll", "mysqld.exe", "mariadbd.exe"] {
            let _ = std::fs::remove_file(root.join("bin").join(f));
        }
        let r = c.call("services.repair", json!({ "id": "mariadb" })).await.unwrap();
        assert_eq!(r["started"], json!(false), "{r}");
        let k = c.call("mysql.freshRepairCheck", json!({})).await.unwrap();
        assert_eq!((k["eligible"].clone(), k["program"]["reinstall"].clone()), (json!(false), json!(true)), "{k}");

        let r = c.call("mysql.reinstallFiles", json!({})).await.unwrap_or_else(|e| panic!("reinstall {ver}: {}", e.message));
        assert_eq!(r, json!({ "version": ver, "started": true }), "{r}");
        let list = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap();
        assert!(list.as_array().unwrap().iter().any(|d| d == "kept_shop"), "{ver}: {list}");
        assert_eq!(std::fs::read_to_string(root.join("my.ini")).unwrap(), ini, "my.ini");
        c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    }
}
