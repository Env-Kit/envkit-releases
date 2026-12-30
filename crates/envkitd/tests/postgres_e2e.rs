//! PostgreSQL on macOS and Windows, end to end: the real envkitd installs the EDB binaries (the
//! Electron app's archive) into a data folder whose path has a space, runs initdb once into
//! `<install>/data`, then runs the Databases page's ops against it: create/list/drop, users with
//! real logins, snapshots, export and import. A stop is the fast shutdown (INT on macOS,
//! `pg_ctl stop -m fast` on Windows), and a restart keeps the data without initdb again.
//! Needs network for the download (~330 MB) unless ENVKIT_DOWNLOAD_CACHE holds it.
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::{json, Value};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone()
}

/// The installed version folder; the archive's one top folder (`pgsql/`) is flattened into it.
fn install_root(data: &Path) -> PathBuf {
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    PathBuf::from(manifest["postgres"]["path"].as_str().unwrap_or_else(|| panic!("no postgres record: {manifest}")))
}

/// Windows (#203, #206): no postgres.exe in the service's tree opens a console of its own. The
/// restricted launch once started the postmaster with no console at all, so every backend,
/// checkpointer and io worker it started got a new console window (10+ on screen; closing one
/// ended that process with 0xC000013A and crashed the server). The only console in the tree is the
/// launcher's own hidden one.
#[cfg(windows)]
fn no_console_of_its_own(root: u32) {
    let (tree, hosts) = common::console_hosts_under(root);
    let postgres = tree.iter().filter(|(_, n)| n == "postgres.exe").count();
    eprintln!("postgres tree: {postgres} postgres.exe, console hosts under {hosts:?}");
    assert!(postgres >= 3, "the postmaster and its workers: {tree:?}");
    assert_eq!(hosts, vec![(root, "envkitd.exe".to_string())], "one console, the launcher's (pid {root}); tree {tree:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn postgres_installs_runs_and_manages_databases() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let pg = free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.postgres]\nport = {pg}\n")).unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;

    assert_eq!(service(&c.call("status", json!({})).await.unwrap(), "postgres")["installed"], false);
    let t = Instant::now();
    // Through the Electron app's MCP tool: an unknown version is refused, the offered one installs.
    let offered = service(&c.call("status", json!({})).await.unwrap(), "postgres")["installable"].as_str().unwrap().to_string();
    assert!(c.call("install_service", json!({ "id": "postgres", "version": "1.0" })).await.is_err());
    let r = c.call("install_service", json!({ "id": "postgres", "version": offered })).await.unwrap_or_else(|e| panic!("install: {e}"));
    let pgs = r.as_array().unwrap().iter().find(|s| s["id"] == "postgres").unwrap().clone();
    assert_eq!(pgs["installed"], true, "{pgs}");
    eprintln!("installed postgres {} in {:.1}s", pgs["version"], t.elapsed().as_secs_f32());
    let root = install_root(&data);
    assert!(root.join("bin").is_dir(), "bin/ directly in the version folder, as the Electron installer leaves it");

    let s = c.call("services.start", json!({ "id": "postgres" })).await.unwrap_or_else(|e| panic!("start: {e}"));
    assert_eq!(s["state"], "running", "{s}");
    assert!(root.join("data").join("PG_VERSION").is_file(), "initdb in <install>/data like the Electron app");

    // Databases.
    for name in ["shop", "blog"] {
        c.call("db.create", json!({ "engine": "postgres", "name": name })).await.unwrap();
    }
    assert_eq!(c.call("db.list", json!({ "engine": "postgres" })).await.unwrap(), json!(["blog", "shop"]));
    assert!(c.call("db.drop", json!({ "engine": "postgres", "name": "postgres" })).await.is_err());

    // The server's own client, the way EnvKit connects (socket in <data>/run, TCP on Windows).
    let psql = root.join("bin").join(if cfg!(windows) { "psql.exe" } else { "psql" });
    let login = |user: &str, db: &str, statement: &str| -> std::process::Output {
        let host = if cfg!(windows) { PathBuf::from("127.0.0.1") } else { data.join("run") };
        Command::new(&psql)
            .args(["-X", "-q", "-A", "-t", "-w", "-p", &pg.to_string(), "-U", user, "-d", db, "-v", "ON_ERROR_STOP=1", "-c", statement])
            .arg("-h")
            .arg(host)
            .output()
            .unwrap()
    };

    // Users: initdb trusts local logins (the Electron app's `-A trust`), so passwords aren't
    // checked; rights are.
    let made = c
        .call("db.createUser", json!({ "engine": "postgres", "input": { "name": "app_user", "password": "pa'ss", "grants": [{ "database": "shop", "access": "full" }, { "database": "blog", "access": "read" }] } }))
        .await
        .unwrap();
    assert_eq!(made["passwordsNotChecked"], true, "{made}");
    let app = made["users"].as_array().unwrap().iter().find(|u| u["name"] == "app_user").unwrap().clone();
    assert_eq!(app["grants"], json!([{ "database": "blog", "access": "read" }, { "database": "shop", "access": "full" }]), "{made}");
    assert!(made["users"].as_array().unwrap().iter().any(|u| u["name"] == "postgres" && u["protected"] == true), "{made}");
    assert!(login("app_user", "shop", "CREATE TABLE t_users (id int)").status.success(), "full rights on shop");
    assert!(!login("app_user", "blog", "CREATE TABLE t_users (id int)").status.success(), "read-only on blog");
    // A refused list of rights leaves the password as it was.
    let stored = || {
        let out = login("postgres", "postgres", "SELECT rolpassword FROM pg_authid WHERE rolname = 'app_user'");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let before = stored();
    assert!(before.starts_with("SCRAM-SHA-256$"), "{before}");
    for grants in [json!([{ "database": "shop" }]), json!([{ "database": "nope", "access": "full" }])] {
        c.call("db.updateUser", json!({ "engine": "postgres", "name": "app_user", "patch": { "password": "n3w", "grants": grants } })).await.unwrap_err();
        assert_eq!(stored(), before, "{grants}");
    }
    c.call("db.updateUser", json!({ "engine": "postgres", "name": "app_user", "patch": { "password": "n3w", "grants": [{ "database": "shop", "access": "full" }] } })).await.unwrap();
    assert_ne!(stored(), before);
    assert!(c.call("db.deleteUser", json!({ "engine": "postgres", "name": "postgres" })).await.is_err());
    let gone = c.call("db.deleteUser", json!({ "engine": "postgres", "name": "app_user" })).await.unwrap();
    assert!(!gone["users"].as_array().unwrap().iter().any(|u| u["name"] == "app_user"));
    #[cfg(windows)]
    no_console_of_its_own(service(&c.call("status", json!({})).await.unwrap(), "postgres")["pid"].as_u64().unwrap() as u32);

    let q = |db: &str, statement: &str| -> String {
        let out = login("postgres", db, statement);
        assert!(out.status.success(), "{statement}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    common::snapshot_round(&c, &data, "postgres", &q).await;
    common::drops_at_once_round(&c, "postgres", &q).await;
    common::site_backup_db_round(&c, "postgres", &q).await;
    common::site_restore_failure_round(&c, &data, "postgres", &q).await;
    common::mcp_db_round(&c, "postgres").await;
    common::site_delete_round(&c, "postgres").await;
    common::doctor_db_round(&c, "postgres").await;
    common::mcp_service_round(&c, "postgres", "postgres").await;

    // A clean stop, well within the 20 s before a kill, and a restart that keeps the data.
    let t = Instant::now();
    let s = c.call("services.stop", json!({ "id": "postgres" })).await.unwrap();
    assert_eq!((s["state"].clone(), s["reason"].clone()), (json!("stopped"), Value::Null), "{s}");
    assert!(t.elapsed().as_secs() < 15, "stop took {:?}: not a clean shutdown", t.elapsed());
    assert!(!root.join("data").join("postmaster.pid").exists(), "a clean shutdown removes postmaster.pid");
    assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != pg), "port still held");
    // The ER diagram on a stopped server: an error that says so (the page shows it).
    let e = c.call("db.schema", json!({ "engine": "postgres", "database": "shop" })).await.unwrap_err();
    assert!(e.message.contains("not running"), "{}", e.message);
    let marker = root.join("data").join("envkit-keep");
    std::fs::write(&marker, "x").unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "postgres" })).await.unwrap()["state"], "running");
    assert!(marker.exists(), "initdb again over existing data");
    assert_eq!(c.call("db.list", json!({ "engine": "postgres" })).await.unwrap(), json!(["blog", "shop"]));

    // Switch to the installed version, then remove it, by the Electron tool names.
    let v = service(&c.call("status", json!({})).await.unwrap(), "postgres")["version"].as_str().unwrap().to_string();
    let l = c.call("set_active_version", json!({ "id": "postgres", "version": v })).await.unwrap();
    assert!(l.as_array().unwrap().iter().any(|s| s["id"] == "postgres" && s["state"] == "running"), "{l}");
    c.call("stop_service", json!({ "name": "postgres" })).await.unwrap();
    let l = c.call("uninstall_service", json!({ "id": "postgres", "version": v })).await.unwrap();
    // The databases were moved aside: the answer names where, next to the list.
    assert!(l["dataKept"].as_str().is_some_and(|p| p.contains(".data-")), "{l}");
    let list = l["services"].as_array().unwrap_or_else(|| panic!("{l}"));
    assert!(list.iter().any(|s| s["id"] == "postgres" && s["installed"] == false), "{l}");
    assert!(!root.exists(), "the version folder is gone");

    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    let mut daemon = daemon;
    let until = Instant::now() + std::time::Duration::from_secs(40);
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != pg), "PostgreSQL left running");
}

/// Databases EnvKit didn't name, and `envkit snapshot`, on PostgreSQL.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn postgres_databases_of_any_name_and_scheduled_snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let port = free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.postgres]\nport = {port}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    c.call("services.install", json!({ "id": "postgres" })).await.unwrap_or_else(|e| panic!("install: {e}"));
    c.call("services.start", json!({ "id": "postgres" })).await.unwrap_or_else(|e| panic!("start: {e}"));
    let client = install_root(&data).join("bin").join(format!("psql{}", std::env::consts::EXE_SUFFIX));
    let raw = common::db_rounds::Raw { engine: "postgres", client, port, data: data.clone() };
    common::db_rounds::nasty_names_round(&c, &raw, &data, false).await;
    common::db_rounds::snapshot_all_round(&c, &raw, &data, &home, &common::bin("envkit", env!("CARGO_BIN_EXE_envkit"))).await;
    c.call("services.stop", json!({ "id": "postgres" })).await.unwrap();
    c.call("daemon.stop", json!({})).await.unwrap();
}
