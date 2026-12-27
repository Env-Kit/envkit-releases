//! A MariaDB update keeps the user's databases (services.carryMysqlData). Windows, where the
//! catalog offers a newer patch of the line. MariaDB 11.8.9 (no longer listed; offered through
//! the ENVKIT_TEST_EXTRA_ARTIFACTS hook from the mirror copy) gets a database and rows, then:
//!
//! 1. the update to 11.8.10: while it runs, a start and a second move are refused; after it the
//!    rows are there, 11.8.10 is active, the update dot is gone, and 11.8.9's own data still
//!    serves the rows when switched back to; a downgrade is refused;
//! 2. refusals that change nothing: a junction in the data folder, an InnoDB path in my.ini
//!    outside it;
//! 3. a move to 12.3.4 (installed and running next to it on its own port, its my.ini marked)
//!    that fails after the new server started (ENVKIT_TEST_MYSQL_CARRY_FAIL) rolls back: 11.8.10
//!    active and running with the rows, 12.3.4's my.ini, data folder and instance as they were,
//!    the incomplete copy set aside once and named in the error;
//! 5. the daemon dies while copying, before the swap, while the private server starts, during the
//!    upgrade and during the rollback: the next launch undoes the move, never taking 12.3.4's own
//!    data for the copy;
//! 6. an undo that stops midway is run again twice and finishes the third time;
//! 7. an unreadable journal refuses moves and shows a warning;
//! 8. the daemon dies right after the commit: the next launch keeps 12.3.4 with the rows;
//! 4. a line move, 10.11.20 → 11.8.10, in a fresh data folder, with rows.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

fn root_of(data: &Path, version: &str) -> PathBuf {
    let dir = data.join("services").join("mysql").join(version);
    envkit_core::databases::mysql_upgrade::server_root(&dir).unwrap_or_else(|| panic!("no server under {}", dir.display()))
}

fn q(root: &Path, port: u16, sql: &str) -> String {
    let out = Command::new(root.join("bin").join("mariadb.exe"))
        .args(["--no-defaults", "-u", "root", "--protocol=TCP", "-h", "127.0.0.1", "-P", &port.to_string(), "-N", "-B", "-e", sql])
        .output()
        .unwrap();
    assert!(out.status.success(), "{sql}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Why a start of the main server was refused (its error, or the reason of a failed state).
async fn start_main(c: &envkitd::client::Client) -> String {
    match c.call("services.start", json!({ "id": "mariadb" })).await {
        Err(e) => e.message,
        Ok(s) => s["reason"].as_str().unwrap_or_default().to_string(),
    }
}

fn svc(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or(Value::Null)
}

const ROWS: &str = "CREATE DATABASE shop; CREATE TABLE shop.orders (id INT PRIMARY KEY, item VARCHAR(20)) ENGINE=InnoDB; INSERT INTO shop.orders VALUES (1,'tea'),(2,'cake'),(3,'jam');";
const READ: &str = "SELECT GROUP_CONCAT(item ORDER BY id) FROM shop.orders";

fn config(data: &Path, port: u16) {
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {port}\n")).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mariadb_update_keeps_the_databases_and_a_failed_move_rolls_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, cache) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("dl-cache"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    let port = common::free_port();
    config(&data, port);
    let extra = tmp.path().join("extra.toml");
    std::fs::write(
        &extra,
        "[[artifact]]\nid = \"mysql\"\nversion = \"11.8.9\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\n\
         sha256 = \"830c46727d9278eae212ae3eca44eeb9e71b2a68704e95f344a64fba7b1963f5\"\n\
         mirror = \"https://github.com/Env-Kit/envkit-releases/releases/download/services/mysql-11.8.9.zip\"\nurls = []\n",
    )
    .unwrap();
    let one = PathBuf::from("1");

    // ── 11.8.9 with a database and rows ──
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_EXTRA_ARTIFACTS", &extra), ("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    let r = c.call("services.install", json!({ "id": "mariadb", "version": "11.8.9" })).await.unwrap_or_else(|e| panic!("install 11.8.9: {}", e.message));
    assert_eq!(r["service"]["version"], "11.8.9", "{r}");
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    let old = root_of(&data, "11.8.9");
    q(&old, port, ROWS);
    let st = svc(&c.call("status", json!({})).await.unwrap(), "mariadb");
    assert_eq!(st["patchUpdate"], "11.8.10", "the update dot names the next patch of the line: {st}");

    // ── 1. the update; a start and a second move while it runs are refused ──
    let socket = envkit_core::DataDir::new(&data).socket();
    let c2 = envkitd::client::Client::connect(&socket, None).await.unwrap();
    let carry = tokio::spawn(async move { c2.call("services.carryMysqlData", json!({ "from": "11.8.9", "to": "11.8.10" })).await });
    // Let the move take its hold first (it downloads 11.8.10 under it, so it stays held a while).
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let (mut start_refused, mut carry_refused) = (None, None);
    while !carry.is_finished() {
        if start_refused.is_none() {
            if let Err(e) = c.call("services.start", json!({ "id": "mariadb" })).await {
                start_refused = Some(e.message);
            }
        }
        if carry_refused.is_none() {
            if let Err(e) = c.call("services.carryMysqlData", json!({ "from": "11.8.9", "to": "11.8.10" })).await {
                if e.message.contains("moving your databases") {
                    carry_refused = Some(e.message);
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let r = carry.await.unwrap().unwrap_or_else(|e| panic!("update: {}", e.message));
    let start_refused = start_refused.expect("a start during the move was refused");
    assert!(start_refused.contains("EnvKit is moving your databases to MariaDB 11.8.10"), "{start_refused}");
    assert!(carry_refused.is_some(), "a second move during the move was refused");
    assert_eq!((r["kind"].clone(), r["to"].clone()), (json!("patch"), json!("11.8.10")), "{r}");
    let lines: Vec<&str> = r["progress"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|l| !l.starts_with("Downloading")).collect();
    eprintln!("update: {lines:#?}");
    assert!(lines.iter().any(|l| l.starts_with("Copying… ")), "the copy reports its progress: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("privately on the copied databases")), "the upgrade runs on a private port: {lines:?}");
    assert!(!data.join("mysql-carry.json").exists(), "a finished move leaves no journal");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "mariadb");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone(), st["patchUpdate"].clone()), (json!("11.8.10"), json!("running"), Value::Null), "{st}");
    let new = root_of(&data, "11.8.10");
    assert_eq!(q(&new, port, READ), "tea,cake,jam", "the rows came along");
    assert!(q(&new, port, "SELECT VERSION()").starts_with("11.8.10"));
    assert!(old.join("data").join("shop").join("orders.ibd").is_file(), "11.8.9's own data stays as the backup");
    c.call("services.setActive", json!({ "id": "mariadb", "version": "11.8.9" })).await.unwrap_or_else(|e| panic!("switch back: {}", e.message));
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    assert_eq!(q(&old, port, READ), "tea,cake,jam", "11.8.9's data was not touched");
    c.call("services.setActive", json!({ "id": "mariadb", "version": "11.8.10" })).await.unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    let e = c.call("services.carryMysqlData", json!({ "from": "11.8.10", "to": "11.8.9" })).await.unwrap_err();
    assert!(e.message.contains("not newer"), "{}", e.message);

    // ── 2. refusals that change nothing ──
    let running = |st: &Value| svc(st, "mariadb")["state"] == "running" && svc(st, "mariadb")["activeVersion"] == "11.8.10";
    let elsewhere = tmp.path().join("elsewhere-db");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let junction = new.join("data").join("linked_db");
    assert!(Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&junction).arg(&elsewhere).output().unwrap().status.success());
    let e = c.call("services.carryMysqlData", json!({ "from": "11.8.10", "to": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("symlink or junction"), "{}", e.message);
    assert!(running(&c.call("status", json!({})).await.unwrap()));
    std::fs::remove_dir(&junction).unwrap();
    let ini = new.join("my.ini");
    let ini_text = std::fs::read_to_string(&ini).unwrap();
    std::fs::write(&ini, ini_text.replacen("[mysqld]", "[mysqld]\ninnodb_log_group_home_dir=D:/elsewhere/innodb-logs", 1)).unwrap();
    let e = c.call("services.carryMysqlData", json!({ "from": "11.8.10", "to": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("outside its data folder") && e.message.contains("innodb_log_group_home_dir"), "{}", e.message);
    assert!(running(&c.call("status", json!({})).await.unwrap()));
    std::fs::write(&ini, &ini_text).unwrap();
    assert_eq!(q(&new, port, READ), "tea,cake,jam");

    // 12.3.4 next to it: installed, running on its own port (its own empty data), my.ini marked.
    c.call("services.install", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_or_else(|e| panic!("install 12.3.4: {}", e.message));
    c.call("mysql.startVersion", json!({ "version": "12.3.4" })).await.unwrap_or_else(|e| panic!("start 12.3.4: {}", e.message));
    let side = root_of(&data, "12.3.4");
    let side_ini = side.join("my.ini");
    let marked = format!("{}\n# envkit-test-marker\n", std::fs::read_to_string(&side_ini).unwrap());
    std::fs::write(&side_ini, &marked).unwrap();
    let side_port = svc(&c.call("status", json!({})).await.unwrap(), "mysql-12.3.4")["ports"][0].as_u64().unwrap();
    drop(c);
    drop(daemon);

    // ── 3. a move that fails after the new server started: rolled back ──
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_EXTRA_ARTIFACTS", &extra), ("ENVKIT_DOWNLOAD_CACHE", &cache), ("ENVKIT_TEST_MYSQL_CARRY_FAIL", &one)]).await;
    for (id, call) in [("mariadb", json!({ "id": "mariadb" }))] {
        if svc(&c.call("status", json!({})).await.unwrap(), id)["state"] != "running" {
            c.call("services.start", call).await.unwrap();
        }
    }
    if svc(&c.call("status", json!({})).await.unwrap(), "mysql-12.3.4")["state"] != "running" {
        c.call("mysql.startVersion", json!({ "version": "12.3.4" })).await.unwrap();
    }
    // A failed copy of an earlier attempt: replaced, never kept twice.
    std::fs::create_dir_all(side.join("data.envkit-failed-1")).unwrap();
    // (An undone move's copy: only those are ever deleted.)
    std::fs::write(side.join(".envkit-carry-finished-1"), "undone").unwrap();
    let e = c.call("services.carryMysqlData", json!({ "from": "11.8.10", "to": "12.3.4" })).await.unwrap_err();
    eprintln!("rollback: {}", e.message);
    assert!(e.message.contains("Couldn't move to MariaDB 12.3.4") && e.message.contains("MariaDB 11.8.10 is the active server again"), "{}", e.message);
    assert!(e.message.contains("my.ini put back") && e.message.contains("own data folder put back") && e.message.contains("data.envkit-failed-"), "{}", e.message);
    assert!(!e.message.contains("Could not:"), "every step of the rollback worked: {}", e.message);
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((svc(&st, "mariadb")["activeVersion"].clone(), svc(&st, "mariadb")["state"].clone()), (json!("11.8.10"), json!("running")), "rolled back: {st}");
    assert_eq!(q(&new, port, READ), "tea,cake,jam", "the rows are still there");
    assert_eq!(std::fs::read_to_string(&side_ini).unwrap(), marked, "12.3.4's own my.ini is back");
    assert!(side.join("data").join("mysql").is_dir(), "12.3.4's own data folder is back");
    assert_eq!(svc(&st, "mysql-12.3.4")["state"], "running", "12.3.4 runs next to it again: {st}");
    assert_eq!(svc(&st, "mysql-12.3.4")["ports"][0].as_u64().unwrap(), side_port, "on its own port");
    let failed_copies = || -> Vec<String> { std::fs::read_dir(&side).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("data.envkit-failed-")).collect() };
    // The earlier failed copy goes in the background, after the rollback.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while failed_copies().len() > 1 && std::time::Instant::now() < until {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let failed = failed_copies();
    assert_eq!(failed.len(), 1, "one failed copy kept: {failed:?}");
    assert_ne!(failed[0], "data.envkit-failed-1");
    drop(c);
    drop(daemon);

    // ── 5. the daemon dies in the middle (copying, while the private server upgrades the copy,
    //       during the rollback): the next launch undoes the move from its journal ──
    let journal = data.join("mysql-carry.json");
    // A file only 12.3.4's own data folder has: never in a failed copy, always back in place.
    let own_marker = side.join("data").join("envkit-test-own-data.txt");
    std::fs::write(&own_marker, "12.3.4 own data").unwrap();
    let crash = |phase: &'static str, fail: bool| {
        let (data, home, extra, cache, one, journal) = (data.clone(), home.clone(), extra.clone(), cache.clone(), one.clone(), journal.clone());
        async move {
            let phase_path = PathBuf::from(phase);
            let mut env: Vec<(&str, &Path)> = vec![("ENVKIT_TEST_EXTRA_ARTIFACTS", &extra), ("ENVKIT_DOWNLOAD_CACHE", &cache), ("ENVKIT_TEST_MYSQL_CARRY_CRASH", &phase_path)];
            if fail {
                env.push(("ENVKIT_TEST_MYSQL_CARRY_FAIL", &one));
            }
            let (mut daemon, c) = common::spawn_env(&data, &home, &env).await;
            if svc(&c.call("status", json!({})).await.unwrap(), "mariadb")["state"] != "running" {
                c.call("services.start", json!({ "id": "mariadb" })).await.unwrap();
            }
            assert!(c.call("services.carryMysqlData", json!({ "from": "11.8.10", "to": "12.3.4" })).await.is_err(), "{phase}: the daemon died");
            let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while daemon.child.try_wait().unwrap().is_none() {
                assert!(std::time::Instant::now() < until, "{phase}: the daemon did not die");
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
            drop(c);
            drop(daemon);
            assert!(journal.is_file(), "{phase}: the crash left the journal");
        }
    };
    let failed_copies_hold_only_copies = |phase: &str| {
        for e in std::fs::read_dir(&side).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("data.envkit-failed-")) {
            assert!(!e.path().join("envkit-test-own-data.txt").exists(), "{phase}: 12.3.4's own data was set aside as a failed copy ({})", e.path().display());
        }
        assert!(own_marker.is_file(), "{phase}: 12.3.4's own data folder is back");
    };
    for phase in ["copying", "swapping", "starting", "upgrading", "rolling-back"] {
        crash(phase, phase == "rolling-back").await;

        let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
        assert!(!journal.exists(), "{phase}: the launch undid the move");
        let st = svc(&c.call("status", json!({})).await.unwrap(), "mariadb");
        assert_eq!(st["activeVersion"], "11.8.10", "{phase}: {st}");
        if st["state"] != "running" {
            assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running", "{phase}");
        }
        assert_eq!(q(&new, port, READ), "tea,cake,jam", "{phase}: the rows are intact");
        let own = envkit_core::databases::mysql_fresh_repair::user_data(&side.join("data")).unwrap();
        assert!(!own.iter().any(|d| d == "shop"), "{phase}: 12.3.4's data folder is not the copy: {own:?}");
        assert!(!std::fs::read_dir(&side).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("data.envkit-incoming-")), "{phase}: no incomplete copy left in place");
        let p = envkit_platform::current();
        let left: Vec<u32> = p.all_pids().into_iter().filter(|pid| p.process_exe(*pid).ok().flatten().is_some_and(|e| e.starts_with(&side))).collect();
        assert!(left.is_empty(), "{phase}: no server left running on the copy: {left:?}");
        let failed = std::fs::read_dir(&side).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("data.envkit-failed-")).count();
        assert!(failed <= 2, "{phase}: the earlier failed copy goes in the background ({failed})");
        failed_copies_hold_only_copies(phase);
        eprintln!("{phase}: undone at launch");
        drop(c);
        drop(daemon);
    }

    // ── 6. an undo that stops midway (after setting the copy aside), run again twice: it only
    //       does what is left, and 12.3.4's own data never becomes a "failed copy" ──
    crash("upgrading", false).await;
    let undo_fail: Vec<(&str, &Path)> = vec![("ENVKIT_DOWNLOAD_CACHE", &cache), ("ENVKIT_TEST_MYSQL_UNDO_FAIL", &one)];
    for run in 1..=2 {
        let (daemon, c) = common::spawn_env(&data, &home, &undo_fail).await;
        assert!(journal.is_file(), "undo run {run}: stopped, the journal kept");
        let r = c.call("services.carryMysqlCheck", json!({ "from": "11.8.10", "to": "12.3.4" })).await.unwrap();
        let refused = r["refused"].as_str().unwrap();
        assert!(refused.contains("isn't finished: test hook") && refused.contains("discard the move") && r["blocking"] == true, "undo run {run}: no new move meanwhile, and what failed is named: {r}");
        // A move to another version waits too (one journal), but a plain switch to it doesn't.
        let r = c.call("services.carryMysqlCheck", json!({ "from": "11.8.10", "to": "13.0.2" })).await.unwrap();
        assert!(r["refused"].as_str().unwrap().contains("one move at a time") && r["blocking"] == false, "undo run {run}: {r}");
        // The main server is never held: switching it (here to the version already active) works.
        c.call("services.setActive", json!({ "id": "mariadb", "version": "11.8.10" })).await.unwrap_or_else(|e| panic!("undo run {run}: switching main stays possible: {}", e.message));
        // Nothing may start, switch to, install or remove the move's target (or remove its source)
        // until a launch finishes it.
        for (op, params) in [
            ("services.uninstall", json!({ "id": "mariadb" })),
            ("services.setActive", json!({ "id": "mariadb", "version": "12.3.4" })),
            ("mysql.startVersion", json!({ "version": "12.3.4" })),
            ("services.start", json!({ "id": "mysql-12.3.4" })),
            ("services.install", json!({ "id": "mariadb", "version": "12.3.4" })),
            ("services.uninstall", json!({ "id": "mariadb", "version": "12.3.4" })),
            ("services.uninstall", json!({ "id": "mariadb", "version": "11.8.10" })),
        ] {
            let e = c.call(op, params.clone()).await.unwrap_err();
            assert!(e.message.contains("isn't finished"), "undo run {run}: {op} {params} refused: {}", e.message);
        }
        let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
        assert!(carry["message"].as_str().unwrap().contains("isn't finished") && carry["to"] == "12.3.4", "undo run {run}: the Dashboard panel: {carry}");
        for e in std::fs::read_dir(&side).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("data.envkit-failed-")) {
            assert!(!e.path().join("envkit-test-own-data.txt").exists(), "undo run {run}: 12.3.4's own data set aside as a failed copy");
        }
        assert!(carry["action"] == "discard" && carry["canAct"] == true, "undo run {run}: {carry}");
        if run == 2 {
            // A Discard whose data step fails (another program holds 12.3.4's my.ini backup) keeps
            // the record and the hold, and says what failed.
            let backup = std::fs::read_dir(&side).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with("my.ini.envkit-carry-")).expect("the my.ini backup");
            let lock = {
                use std::os::windows::fs::OpenOptionsExt;
                std::fs::OpenOptions::new().read(true).share_mode(0).open(&backup).unwrap()
            };
            let e = c.call("services.discardMysqlCarry", json!({})).await.unwrap_err();
            assert!(e.message.contains("Couldn't discard the move") && e.message.contains("my.ini"), "{}", e.message);
            assert!(journal.is_file(), "a failed discard keeps the record");
            let e = c.call("services.start", json!({ "id": "mysql-12.3.4" })).await.unwrap_err();
            assert!(e.message.contains("isn't finished"), "and the hold: {}", e.message);
            drop(lock);
            // The way out without a restart: Discard (the undo's test hook doesn't apply to it).
            let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard: {}", e.message));
            assert_eq!(r["discarded"], true, "{r}");
            assert!(r["notDone"].as_array().unwrap().is_empty(), "{r}");
            assert!(!journal.exists(), "discard deleted the record");
            assert!(own_marker.is_file(), "discard put 12.3.4's own data back");
            assert_eq!(c.call("status", json!({})).await.unwrap()["mysqlCarry"], Value::Null);
            let r = c.call("services.carryMysqlCheck", json!({ "from": "11.8.10", "to": "12.3.4" })).await.unwrap();
            assert!(r["refused"].is_null() && r["need"].as_u64().is_some(), "after discard a move is possible again: {r}");
        }
        drop(c);
        drop(daemon);
    }
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    assert!(!journal.exists(), "discarded: no journal at the next launch");
    failed_copies_hold_only_copies("undo re-run");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "mariadb");
    assert_eq!(st["activeVersion"], "11.8.10", "{st}");
    if st["state"] != "running" {
        assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    }
    assert_eq!(q(&new, port, READ), "tea,cake,jam", "undo re-run: the rows are intact");
    drop(c);
    drop(daemon);

    // ── 7. a journal that can't be read: logged, shown, and no move until it is sorted out ──
    std::fs::write(&journal, "{not json").unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    assert!(journal.is_file(), "an unreadable journal is left alone");
    let r = c.call("services.carryMysqlCheck", json!({ "from": "11.8.10", "to": "12.3.4" })).await.unwrap();
    assert!(r["refused"].as_str().unwrap().contains("can't read the record") && r["blocking"] == false, "unreadable: a plain switch stays possible: {r}");
    // Installs and uninstalls wait (which version the record names is unknown); a switch doesn't.
    let e = c.call("services.uninstall", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("can't read the record"), "{}", e.message);
    c.call("services.setActive", json!({ "id": "mariadb", "version": "11.8.10" })).await.unwrap_or_else(|e| panic!("switch with an unreadable record: {}", e.message));
    let e = c.call("services.carryMysqlData", json!({ "from": "11.8.10", "to": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("can't read the record"), "{}", e.message);
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["unreadable"] == true && carry["message"].as_str().unwrap().contains("can't read the record"), "{carry}");
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard an unreadable record: {}", e.message));
    assert!(!journal.exists() && std::path::Path::new(r["recordKept"].as_str().unwrap()).is_file(), "the unreadable record is set aside, not deleted: {r}");
    drop(c);
    drop(daemon);

    // ── 7b. the journal deleted in the middle of the upgrade: the copy (no tombstone) is an
    //        unfinished move, never taken for a finished one: its start is refused, the panel
    //        says so from the folders, and Discard puts 12.3.4's own data back ──
    crash("upgrading", false).await;
    std::fs::remove_file(&journal).unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    assert!(side.join("data").join("shop").is_dir(), "the launch leaves the copy alone");
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["evidence"] == true && carry["to"] == "12.3.4" && carry["canAct"] == true, "{carry}");
    let why = match c.call("mysql.startVersion", json!({ "version": "12.3.4" })).await {
        Err(e) => e.message,
        Ok(st) => svc(&st, "mysql-12.3.4")["reason"].as_str().unwrap_or_default().to_string(),
    };
    assert!(why.contains("isn't finished"), "no start on the copy: {why}");
    // No uninstall (it could make another version active) and no install while that copy is
    // on disk.
    let e = c.call("services.uninstall", json!({ "id": "mariadb", "version": "11.8.10" })).await.unwrap_err();
    assert!(e.message.contains("holds a copy") && e.message.contains("won't remove"), "{}", e.message);
    let e = c.call("services.install", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("holds a copy") && e.message.contains("won't install"), "{}", e.message);
    let e = c.call("services.setActive", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("isn't finished"), "no switch to it: {}", e.message);
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard from the folders: {}", e.message));
    assert_eq!(r["discarded"], true, "{r}");
    // Without a journal EnvKit can't tell the copy from the newest data: kept as "unsure".
    assert!(r["keptUnsure"] == true && r["kept"].as_str().unwrap().contains("data.envkit-unsure-") && std::path::Path::new(r["kept"].as_str().unwrap()).join("shop").is_dir(), "{r}");
    assert!(own_marker.is_file() && !side.join("data").join("shop").exists(), "12.3.4's own data is back: {r}");
    assert_eq!(c.call("status", json!({})).await.unwrap()["mysqlCarry"], Value::Null);
    drop(c);
    drop(daemon);
    failed_copies_hold_only_copies("journal deleted");

    // ── 7c. an unreadable journal that still names its stamp: a switch to the copy's version is
    //        refused; Discard sets the copy aside and puts the original back ──
    let truncate = || {
        let text = std::fs::read_to_string(&journal).unwrap();
        std::fs::write(&journal, &text[..text.len() - 40]).unwrap();
    };
    crash("upgrading", false).await;
    truncate();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    let e = c.call("services.setActive", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("holds a copy") || e.message.contains("isn't finished"), "{}", e.message);
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["unreadable"] == true && carry["action"] == "discard", "{carry}");
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard, unreadable: {}", e.message));
    assert!(!journal.exists() && r["recordKept"].is_string() && own_marker.is_file(), "{r}");
    drop(c);
    drop(daemon);
    failed_copies_hold_only_copies("unreadable");

    // ── 7d. the same in the swap window (12.3.4's data set aside, the copy not yet in place),
    //        with an older original next to it: the original of this move comes back ──
    crash("swapping", false).await;
    truncate();
    std::fs::create_dir_all(side.join("data.envkit-original-1")).unwrap();
    assert!(!side.join("data").exists());
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    // The put-back fails first (a file in the original is held open): the record stays, the
    // panel shows the waiting original, the start is refused; once released, Discard finishes.
    let held = {
        use std::os::windows::fs::OpenOptionsExt;
        let orig = std::fs::read_dir(&side).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with("data.envkit-original-") && p.join("envkit-test-own-data.txt").is_file()).unwrap();
        std::fs::OpenOptions::new().read(true).share_mode(0).open(orig.join("envkit-test-own-data.txt")).unwrap()
    };
    let e = c.call("services.discardMysqlCarry", json!({})).await.unwrap_err();
    assert!(e.message.contains("Couldn't put") && e.message.contains("Done so far"), "{}", e.message);
    assert!(journal.is_file(), "the record stays");
    let why = match c.call("mysql.startVersion", json!({ "version": "12.3.4" })).await {
        Err(e) => e.message,
        Ok(st) => svc(&st, "mysql-12.3.4")["reason"].as_str().unwrap_or_default().to_string(),
    };
    assert!((why.contains("is missing") && why.contains("Discard")) || why.contains("can't read the record"), "held, or refused by the start check: {why}");
    drop(held);
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard in the swap window: {}", e.message));
    assert!(!journal.exists() && own_marker.is_file(), "this move's original came back: {r}");
    assert!(side.join("data.envkit-original-1").is_dir(), "the older one is left alone");
    assert!(!std::fs::read_dir(&side).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("data.envkit-incoming-")), "the incoming copy is set aside");
    std::fs::remove_dir(side.join("data.envkit-original-1")).unwrap();
    // A copy left before its swap next to the ACTIVE version (it never ran): Discard sets it
    // aside, the active data untouched.
    let active_root = root_of(&data, "11.8.10");
    std::fs::create_dir_all(active_root.join("data.envkit-incoming-55")).unwrap();
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["evidence"] == true && carry["message"].as_str().unwrap().contains("never ran") && carry["canAct"] == true, "{carry}");
    c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard a leftover incoming copy: {}", e.message));
    assert!(!active_root.join("data.envkit-incoming-55").exists() && active_root.join("data").join("shop").is_dir());
    assert_eq!(c.call("status", json!({})).await.unwrap()["mysqlCarry"], Value::Null);
    drop(c);
    drop(daemon);

    // ── 8. the daemon dies at the commit (before and right after the new version started on
    //       the real port): the copy was upgraded and checked, so the next launch keeps it ──
    crash("committing", false).await;
    // The copy's marker gone (by hand): the launch can't tell what 12.3.4's data folder holds.
    let stamp_marker = std::fs::read_dir(side.join("data")).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with(".envkit-carry-")).unwrap().path();
    std::fs::rename(&stamp_marker, tmp.path().join("marker-moved")).unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    assert!(journal.is_file(), "committing without the marker: held, not undone");
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["message"].as_str().unwrap().contains("doesn't carry the copy's marker"), "{carry}");
    assert_eq!(svc(&c.call("status", json!({})).await.unwrap(), "mariadb")["activeVersion"], "11.8.10");
    assert!(side.join("data").join("shop").is_dir(), "the folder is left as it was");
    // EnvKit can't tell whether that folder is the moved copy: Discard sets it aside as "unsure"
    // (never deleted) and puts 12.3.4's own data and my.ini back.
    assert!(carry["action"] == "discard" && carry["canAct"] == true, "{carry}");
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard: {}", e.message));
    assert_eq!(r["discarded"], true, "{r}");
    assert!(!journal.exists() && own_marker.is_file(), "12.3.4's own data is back");
    let kept = std::path::PathBuf::from(r["kept"].as_str().unwrap_or_default());
    assert!(r["keptUnsure"] == true && kept.file_name().unwrap().to_string_lossy().starts_with("data.envkit-unsure-") && kept.join("shop").is_dir(), "the folder that may be the copy is kept as unsure: {r}");
    // An uninstall moves what a move set aside out of the version's folder, never deletes it.
    let st = c.call("services.uninstall", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_or_else(|e| panic!("uninstall 12.3.4: {}", e.message));
    let kept_aside: Vec<PathBuf> = st["keptAside"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(PathBuf::from)).collect()).unwrap_or_default();
    assert!(kept_aside.iter().any(|p| p.file_name().unwrap().to_string_lossy().starts_with("data.envkit-unsure-") && p.join("shop").is_dir()), "the unsure folder survives the uninstall: {st}");
    assert!(kept_aside.iter().all(|p| p.exists()), "{kept_aside:?}");
    drop(c);
    drop(daemon);
    crash("committing", false).await;
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    assert!(!journal.exists(), "committing: the launch finished the move");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "mariadb");
    assert_eq!(st["activeVersion"], "12.3.4", "committing: rolled forward: {st}");
    if st["state"] != "running" {
        assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    }
    assert_eq!(q(&side, port, READ), "tea,cake,jam", "committing: the rows are on 12.3.4");
    // Back to 11.8.10, and 12.3.4 removed, for the next crash.
    c.call("services.setActive", json!({ "id": "mariadb", "version": "11.8.10" })).await.unwrap_or_else(|e| panic!("switch back: {}", e.message));
    c.call("services.uninstall", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_or_else(|e| panic!("uninstall 12.3.4: {}", e.message));
    drop(c);
    drop(daemon);
    // A move left at its commit while 11.8.10 is still active: Finish is offered until 11.8.10
    // runs again; after that the copy is out of date, and only Discard is (it never switches to
    // the stale copy).
    crash("committing", false).await;
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache), ("ENVKIT_TEST_MYSQL_NO_RECOVERY", &one)]).await;
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["action"] == "finish", "committing, 11.8.10 not used since the copy: {carry}");
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["action"] == "discard" && carry["message"].as_str().unwrap().contains("out of date"), "11.8.10 ran after the copy: {carry}");
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("discard a stale copy: {}", e.message));
    assert_eq!(r["discarded"], true, "{r}");
    assert!(!journal.exists());
    assert_eq!(svc(&c.call("status", json!({})).await.unwrap(), "mariadb")["activeVersion"], "11.8.10", "never switched to the stale copy");
    assert_eq!(q(&new, port, READ), "tea,cake,jam");
    drop(c);
    drop(daemon);
    crash("committed", false).await;
    // A committed move a launch didn't finish (test hook): the panel offers Finish, never Discard,
    // and the main server may start on the committed copy.
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache), ("ENVKIT_TEST_MYSQL_NO_RECOVERY", &one)]).await;
    assert!(journal.is_file());
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["action"] == "finish" && carry["canAct"] == true, "{carry}");
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("finish: {}", e.message));
    assert_eq!(r["finished"], true, "{r}");
    drop(c);
    drop(daemon);
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    assert!(!journal.exists(), "committed: finished, not undone");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "mariadb");
    assert_eq!(st["activeVersion"], "12.3.4", "committed: kept, not undone: {st}");
    if st["state"] != "running" {
        assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    }
    assert_eq!(q(&side, port, READ), "tea,cake,jam", "committed: the rows are on 12.3.4");
    assert!(q(&side, port, "SELECT VERSION()").starts_with("12.3.4"));
    assert!(!std::fs::read_dir(side.join("data")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".envkit-carry-")), "committed: the copy marker is cleaned up");

    // ── 10. the marker invariant: no server starts on a folder with a copy marker unless a
    //        tombstone says its move ended (a leftover, removed at the start, or named when it
    //        can't be) or the journal says it is committed ──
    let stray = side.join("data").join(".envkit-carry-999");
    std::fs::write(&stray, "x").unwrap();
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    let why = start_main(&c).await;
    assert!(why.contains("isn't finished") && why.contains(".envkit-carry-999"), "no journal, no tombstone: unfinished, refused: {why}");
    // The active version holding a copy is the live data (it is made active only at a commit):
    // the way out is Finish, with or without a journal, originals or not.
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["evidence"] == true && carry["action"] == "finish" && carry["canAct"] == true, "no journal: {carry}");
    std::fs::write(&journal, "{\"version\": 1, \"state\": \"committing\", \"from\": \"11.8.10\", \"to\": \"12.3.4\", \"stamp\": 999, broken").unwrap();
    std::fs::create_dir_all(side.join("data.envkit-original-5")).unwrap();
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["unreadable"] == true && carry["action"] == "finish", "unreadable, an original kept aside: {carry}");
    assert!(start_main(&c).await.contains("isn't finished"));
    let r = c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("finish from the folders: {}", e.message));
    assert!(r["finished"] == true && !stray.exists() && !journal.exists() && side.join("data").join("shop").is_dir() && side.join("data.envkit-original-5").is_dir(), "{r}");
    std::fs::remove_dir(side.join("data.envkit-original-5")).unwrap();
    std::fs::write(&stray, "x").unwrap();
    // The move ended (tombstone): the marker is a leftover. Held open it can't go: named.
    std::fs::write(side.join(".envkit-carry-finished-999"), "finished").unwrap();
    let lock = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(&stray).unwrap()
    };
    let why = start_main(&c).await;
    assert!(why.contains("can't remove") && why.contains(".envkit-carry-999"), "a stuck leftover marker is named: {why}");
    drop(lock);
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running", "a leftover marker is removed and the start goes on");
    assert!(!stray.exists());
    assert_eq!(q(&side, port, READ), "tea,cake,jam");
    // The ACTIVE version with its data folder missing and its original waiting (no tombstone):
    // the start is refused, and Discard puts the original back (a tombstone only after that).
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    std::fs::rename(side.join("data"), side.join("data.envkit-original-4242")).unwrap();
    let why = start_main(&c).await;
    assert!(why.contains("is missing") && why.contains("data.envkit-original-4242"), "{why}");
    let carry = c.call("status", json!({})).await.unwrap()["mysqlCarry"].clone();
    assert!(carry["evidence"] == true && carry["action"] == "discard" && carry["message"].as_str().unwrap().contains("Discard puts it back"), "{carry}");
    c.call("services.discardMysqlCarry", json!({})).await.unwrap_or_else(|e| panic!("put the active version's data back: {}", e.message));
    assert!(side.join("data").join("shop").is_dir() && !side.join("data.envkit-original-4242").exists());
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    assert_eq!(q(&side, port, READ), "tea,cake,jam", "the active version's own data, back");
    // The side unit too, and a switch to a version holding an unfinished copy.
    c.call("services.setActive", json!({ "id": "mariadb", "version": "11.8.10" })).await.unwrap_or_else(|e| panic!("switch: {}", e.message));
    let stray2 = side.join("data").join(".envkit-carry-998");
    std::fs::write(&stray2, "x").unwrap();
    std::fs::write(&journal, "{not json").unwrap();
    let why = match c.call("mysql.startVersion", json!({ "version": "12.3.4" })).await {
        Err(e) => e.message,
        Ok(st) => svc(&st, "mysql-12.3.4")["reason"].as_str().unwrap_or_default().to_string(),
    };
    assert!(why.contains("holds a copy EnvKit made"), "side unit start refused: {why}");
    let e = c.call("services.setActive", json!({ "id": "mariadb", "version": "12.3.4" })).await.unwrap_err();
    assert!(e.message.contains("holds a copy"), "no switch onto an unfinished copy with an unreadable journal: {}", e.message);
    std::fs::remove_file(&journal).unwrap();
    std::fs::remove_file(&stray2).unwrap();
    // A missing data folder next to an original whose move has no tombstone is refused; with the
    // tombstone (or none at all) it is a reset and a fresh one is made.
    std::fs::rename(side.join("data"), side.join("data-kept-by-test")).unwrap();
    std::fs::create_dir_all(side.join("data.envkit-original-77")).unwrap();
    let why = match c.call("mysql.startVersion", json!({ "version": "12.3.4" })).await {
        Err(e) => e.message,
        Ok(st) => svc(&st, "mysql-12.3.4")["reason"].as_str().unwrap_or_default().to_string(),
    };
    assert!(why.contains("is missing") && why.contains("data.envkit-original-77"), "{why}");
    std::fs::write(side.join(".envkit-carry-finished-77"), "undone").unwrap();
    c.call("mysql.startVersion", json!({ "version": "12.3.4" })).await.unwrap_or_else(|e| panic!("12.3.4 starts fresh after a reset: {}", e.message));
    assert!(side.join("data").join("mysql").is_dir(), "a fresh data folder");
    drop(c);
    drop(daemon);

    // ── 4. a line move with rows: 10.11.20 → 11.8.10, in a fresh data folder ──
    let data2 = tmp.path().join("data2");
    let port2 = common::free_port();
    config(&data2, port2);
    let (daemon, c) = common::spawn_env(&data2, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    c.call("services.install", json!({ "id": "mariadb", "version": "10.11.20" })).await.unwrap_or_else(|e| panic!("install 10.11.20: {}", e.message));
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    q(&root_of(&data2, "10.11.20"), port2, ROWS);
    assert_eq!(svc(&c.call("status", json!({})).await.unwrap(), "mariadb")["patchUpdate"], Value::Null, "11.8.10 is another line: no update dot");
    let r = c.call("services.carryMysqlData", json!({ "from": "10.11.20", "to": "11.8.10" })).await.unwrap_or_else(|e| panic!("line move: {}", e.message));
    assert_eq!(r["kind"], "line", "{r}");
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("newer MariaDB line")), "{r}");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "mariadb");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone()), (json!("11.8.10"), json!("running")), "{st}");
    let moved = root_of(&data2, "11.8.10");
    assert_eq!(q(&moved, port2, READ), "tea,cake,jam", "the rows came along across lines");
    assert!(q(&moved, port2, "SELECT VERSION()").starts_with("11.8.10"));
    drop(c);
    drop(daemon);

    // ── 9. MySQL 5.7.44: its pre-check gets through the variable query (innodb_doublewrite_dir,
    //       MySQL ≥ 8.0.20, is unknown there: unset, not a refusal). 5.7.45 is offered only to
    //       have a newer patch to check against; it is never downloaded ──
    let data3 = tmp.path().join("data3");
    let port3 = common::free_port();
    config(&data3, port3);
    let extra57 = tmp.path().join("extra57.toml");
    std::fs::write(
        &extra57,
        "[[artifact]]\nid = \"mysql\"\nversion = \"5.7.45\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\n\
         sha256 = \"0000000000000000000000000000000000000000000000000000000000000000\"\n\
         mirror = \"https://example.invalid/mysql-5.7.45.zip\"\nurls = []\n",
    )
    .unwrap();
    let (_daemon, c) = common::spawn_env(&data3, &home, &[("ENVKIT_DOWNLOAD_CACHE", &cache), ("ENVKIT_TEST_EXTRA_ARTIFACTS", &extra57)]).await;
    c.call("services.install", json!({ "id": "mariadb", "version": "5.7.44" })).await.unwrap_or_else(|e| panic!("install 5.7.44: {}", e.message));
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    let r = c.call("services.carryMysqlCheck", json!({ "from": "5.7.44", "to": "5.7.45" })).await.unwrap();
    assert!(r["refused"].is_null() && r["need"].as_u64().is_some(), "5.7.44's checks pass: {r}");
}
