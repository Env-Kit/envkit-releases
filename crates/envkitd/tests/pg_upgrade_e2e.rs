//! PostgreSQL's data moved to a newer version, end to end with the real EDB binaries
//! (envkit-releases#253, Windows). 18.4 (the built-in catalog's) gets a database and rows, 18.7
//! and 19.0 are offered through the ENVKIT_TEST_EXTRA_ARTIFACTS hook from the mirror, then:
//!
//! 1. status offers the update (`patchUpdate` 18.7) and the upgrade (`majorUpgrade` 19.0);
//! 2. a major upgrade that fails after pg_upgrade (ENVKIT_TEST_PG_UPGRADE_FAIL) rolls back: 18.4
//!    active and running with its rows, 19.0 without a cluster;
//! 3. the update 18.4 → 18.7 copies the cluster: 18.7 active and running with the rows, 18.4's
//!    folder still a cluster;
//! 4. the major upgrade 18.7 → 19.0 runs the real pg_upgrade (copy mode): 19.0 active with the
//!    rows, 18.7's cluster untouched (PG_VERSION 18);
//!
//! and a second test runs the pg_dumpall | psql fallback (ENVKIT_TEST_PG_FORCE_DUMP) 18.4 → 19.0,
//! with PostgreSQL speaking German. A third updates data that was not shut down cleanly.
//! Needs network for the downloads (~760 MB) unless ENVKIT_DOWNLOAD_CACHE holds them (by sha256).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const EXTRA: &str = "[[artifact]]\nid = \"postgres\"\nversion = \"18.7\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\n\
sha256 = \"c9bf7cec5fc3943bd89a3212db22d23394b1b14fa021432395bd1cbd05e77347\"\n\
mirror = \"https://github.com/Env-Kit/envkit-releases/releases/download/services/postgres-18.7.zip\"\nurls = []\n\n\
[[artifact]]\nid = \"postgres\"\nversion = \"19.0\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\n\
sha256 = \"f46b3a4e94a932a3627e0ebc88935a13ed61cee9f6c476b6860635a76eb37e80\"\n\
mirror = \"https://github.com/Env-Kit/envkit-releases/releases/download/services/postgres-19.0.zip\"\nurls = []\n";

const ROWS: &str = "CREATE TABLE orders (id int PRIMARY KEY, item text); INSERT INTO orders VALUES (1,'tea'),(2,'cake'),(3,'jam');";
const READ: &str = "SELECT string_agg(item, ',' ORDER BY id) FROM orders";

fn svc(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or(Value::Null)
}

fn root_of(data: &Path, version: &str) -> PathBuf {
    data.join("services").join("postgres").join(version)
}

/// psql of `root` against the server on `port`.
fn q(root: &Path, port: u16, db: &str, sql: &str) -> String {
    let out = Command::new(root.join("bin").join("psql.exe"))
        .args(["-X", "-q", "-A", "-t", "-w", "-h", "127.0.0.1", "-p", &port.to_string(), "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1", "-c", sql])
        .env_remove("PGPASSWORD")
        .output()
        .unwrap();
    assert!(out.status.success(), "{sql}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Setup {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    home: PathBuf,
    extra: PathBuf,
    cache: PathBuf,
    port: u16,
}

fn setup() -> Setup {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let cache = std::env::var_os("ENVKIT_DOWNLOAD_CACHE").map(PathBuf::from).unwrap_or_else(|| tmp.path().join("dl-cache"));
    std::fs::create_dir_all(&cache).unwrap();
    let port = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.postgres]\nport = {port}\n")).unwrap();
    let extra = tmp.path().join("extra.toml");
    std::fs::write(&extra, EXTRA).unwrap();
    Setup { _tmp: tmp, data, home, extra, cache, port }
}

/// 18.4 installed and running with the `shop` database and its rows.
async fn with_rows(s: &Setup, c: &envkitd::client::Client) {
    let r = c.call("services.install", json!({ "id": "postgres", "version": "18.4" })).await.unwrap_or_else(|e| panic!("install 18.4: {}", e.message));
    assert_eq!(r["service"]["version"], "18.4", "{r}");
    assert_eq!(c.call("services.start", json!({ "id": "postgres" })).await.unwrap()["state"], "running");
    c.call("db.create", json!({ "engine": "postgres", "name": "shop" })).await.unwrap();
    q(&root_of(&s.data, "18.4"), s.port, "shop", ROWS);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn postgres_update_and_major_upgrade_keep_the_databases() {
    let s = setup();
    let base: Vec<(&str, &Path)> = vec![("ENVKIT_TEST_EXTRA_ARTIFACTS", &s.extra), ("ENVKIT_DOWNLOAD_CACHE", &s.cache)];
    let (daemon, c) = common::spawn_env(&s.data, &s.home, &base).await;
    with_rows(&s, &c).await;
    let st = svc(&c.call("status", json!({})).await.unwrap(), "postgres");
    assert_eq!((st["activeVersion"].clone(), st["patchUpdate"].clone(), st["majorUpgrade"].clone()), (json!("18.4"), json!("18.7"), json!("19.0")), "{st}");
    let check = c.call("services.pgUpgradeCheck", json!({ "from": "18.4", "to": "19.0" })).await.unwrap();
    assert!(check["bytes"].as_u64().unwrap() > 1_000_000 && check["refused"].is_null(), "{check}");
    assert!(c.call("services.pgUpdateMinor", json!({ "from": "18.4", "to": "19.0" })).await.is_err(), "a major is not an update");
    assert!(c.call("services.pgUpgradeMajor", json!({ "from": "18.4", "to": "18.7" })).await.is_err(), "a minor is not an upgrade");
    assert!(c.call("services.pgUpgradeMajor", json!({ "from": "18.7", "to": "19.0" })).await.is_err(), "18.7 is not the active version");
    assert_eq!(c.call("services.stop", json!({ "id": "postgres" })).await.unwrap()["state"], "stopped");
    drop(daemon);

    // ── 2. a failed upgrade rolls back ──
    let one = PathBuf::from("1");
    let mut env = base.clone();
    env.push(("ENVKIT_TEST_PG_UPGRADE_FAIL", &one));
    let (daemon, c) = common::spawn_env(&s.data, &s.home, &env).await;
    assert_eq!(c.call("services.start", json!({ "id": "postgres" })).await.unwrap()["state"], "running");
    let e = c.call("services.pgUpgradeMajor", json!({ "from": "18.4", "to": "19.0" })).await.unwrap_err();
    eprintln!("rolled back: {}", e.message);
    assert!(e.message.contains("test hook") && e.message.contains("running again"), "{}", e.message);
    let st = svc(&c.call("status", json!({})).await.unwrap(), "postgres");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone()), (json!("18.4"), json!("running")), "{st}");
    assert_eq!(q(&root_of(&s.data, "18.4"), s.port, "shop", READ), "tea,cake,jam");
    assert!(root_of(&s.data, "19.0").join("bin").is_dir() && !root_of(&s.data, "19.0").join("data").exists(), "19.0 installed, its half-made cluster removed");
    assert_eq!(c.call("services.stop", json!({ "id": "postgres" })).await.unwrap()["state"], "stopped");
    drop(daemon);

    // ── 3. the update in place: 18.4 → 18.7 (18.4 was stopped: it stays stopped) ──
    let (_daemon, c) = common::spawn_env(&s.data, &s.home, &base).await;
    let r = c.call("services.pgUpdateMinor", json!({ "from": "18.4", "to": "18.7" })).await.unwrap_or_else(|e| panic!("update: {}", e.message));
    eprintln!("update: {}", r["version"]);
    assert_eq!(r["kind"], "minor", "{r}");
    assert!(r["version"].as_str().unwrap().starts_with("PostgreSQL 18.7 "), "{r}");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "postgres");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone(), st["patchUpdate"].clone(), st["majorUpgrade"].clone()), (json!("18.7"), json!("stopped"), Value::Null, json!("19.0")), "{st}");
    assert!(root_of(&s.data, "18.4").join("data").join("PG_VERSION").is_file(), "the old cluster is kept");
    assert_eq!(c.call("services.start", json!({ "id": "postgres" })).await.unwrap()["state"], "running");
    assert_eq!(q(&root_of(&s.data, "18.7"), s.port, "shop", READ), "tea,cake,jam");
    q(&root_of(&s.data, "18.7"), s.port, "shop", "INSERT INTO orders VALUES (4,'pie')");

    // ── 4. the real pg_upgrade: 18.7 → 19.0 (running: it runs again afterwards) ──
    let before = std::fs::read_to_string(root_of(&s.data, "18.7").join("data").join("PG_VERSION")).unwrap();
    let r = c.call("services.pgUpgradeMajor", json!({ "from": "18.7", "to": "19.0" })).await.unwrap_or_else(|e| panic!("upgrade: {}", e.message));
    eprintln!("upgrade: method {} version {} warnings {}", r["method"], r["version"], r["warnings"]);
    assert_eq!((r["kind"].clone(), r["method"].clone()), (json!("major"), json!("pg_upgrade")), "{r}");
    assert!(r["version"].as_str().unwrap().starts_with("PostgreSQL 19.0"), "{r}");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "postgres");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone(), st["majorUpgrade"].clone()), (json!("19.0"), json!("running"), Value::Null), "{st}");
    assert_eq!(q(&root_of(&s.data, "19.0"), s.port, "shop", READ), "tea,cake,jam,pie");
    assert_eq!(std::fs::read_to_string(root_of(&s.data, "19.0").join("data").join("PG_VERSION")).unwrap().trim(), "19");
    assert_eq!(std::fs::read_to_string(root_of(&s.data, "18.7").join("data").join("PG_VERSION")).unwrap(), before, "the old cluster is untouched");
    assert!(!root_of(&s.data, "18.7").join("data").join("global").join("pg_control.old").exists(), "never linked");
    assert_eq!(c.call("services.stop", json!({ "id": "postgres" })).await.unwrap()["state"], "stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn postgres_major_upgrade_by_dump_and_restore() {
    let s = setup();
    let one = PathBuf::from("1");
    // PostgreSQL's tools and server answer in German here.
    let german = PathBuf::from("de");
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_TEST_EXTRA_ARTIFACTS", &s.extra), ("ENVKIT_DOWNLOAD_CACHE", &s.cache), ("ENVKIT_TEST_PG_FORCE_DUMP", &one), ("LC_ALL", &german)];
    let (_daemon, c) = common::spawn_env(&s.data, &s.home, &env).await;
    with_rows(&s, &c).await;
    let r = c.call("services.pgUpgradeMajor", json!({ "from": "18.4", "to": "19.0" })).await.unwrap_or_else(|e| panic!("upgrade: {}", e.message));
    eprintln!("dump upgrade: {} warnings {}", r["version"], r["warnings"]);
    assert_eq!(r["method"], "dump", "{r}");
    assert!(!r["warnings"].to_string().contains("of the dump failed"), "{r}");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "postgres");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone()), (json!("19.0"), json!("running")), "{st}");
    assert_eq!(q(&root_of(&s.data, "19.0"), s.port, "shop", READ), "tea,cake,jam");
    assert!(root_of(&s.data, "18.4").join("data").join("PG_VERSION").is_file());
    assert_eq!(c.call("services.stop", json!({ "id": "postgres" })).await.unwrap()["state"], "stopped");
}

/// A real message: "Error occurred in handler for 'envkit:services:pgUpdateMinor':
/// Error: PostgreSQL 18.4's data was not shut down cleanly, so it is not moved. Start and stop
/// PostgreSQL 18.4 once, then try again. Nothing was changed." The server was ended without a
/// shutdown (as a PC restart does), so the update recovers the data itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn postgres_update_recovers_data_that_was_not_shut_down_cleanly() {
    let s = setup();
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_TEST_EXTRA_ARTIFACTS", &s.extra), ("ENVKIT_DOWNLOAD_CACHE", &s.cache)];
    let (_daemon, c) = common::spawn_env(&s.data, &s.home, &env).await;
    with_rows(&s, &c).await;
    assert_eq!(c.call("services.stop", json!({ "id": "postgres" })).await.unwrap()["state"], "stopped");
    // The same cluster run outside EnvKit, given a row, and ended without a shutdown.
    let root = root_of(&s.data, "18.4");
    let cluster = root.join("data");
    let tool = |name: &str| Command::new(root.join("bin").join(name));
    let up = tool("pg_ctl.exe")
        .arg("start")
        .arg("-D")
        .arg(&cluster)
        .args(["-w", "-t", "60", "-l"])
        .arg(s.home.join("outside.log"))
        .arg("-o")
        .arg(format!("-p {} -h 127.0.0.1", s.port))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(up.success(), "{}", std::fs::read_to_string(s.home.join("outside.log")).unwrap_or_default());
    q(&root, s.port, "shop", "INSERT INTO orders VALUES (4,'pie')");
    let ended = tool("pg_ctl.exe").arg("stop").arg("-D").arg(&cluster).args(["-m", "immediate", "-w"]).output().unwrap();
    assert!(ended.status.success(), "{}", String::from_utf8_lossy(&ended.stderr));
    let control = tool("pg_controldata.exe").arg("-D").arg(&cluster).env_remove("LC_ALL").env("LC_MESSAGES", "C").output().unwrap();
    let control = String::from_utf8_lossy(&control.stdout).into_owned();
    assert!(control.lines().any(|l| l.starts_with("Database cluster state:") && l.ends_with("in production")), "{control}");

    let r = c.call("services.pgUpdateMinor", json!({ "from": "18.4", "to": "18.7" })).await.unwrap_or_else(|e| panic!("update: {}", e.message));
    assert!(r["progress"].to_string().contains("was not shut down cleanly last time"), "{r}");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "postgres");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone()), (json!("18.7"), json!("stopped")), "it was off, so it stays off: {st}");
    assert_eq!(c.call("services.start", json!({ "id": "postgres" })).await.unwrap()["state"], "running");
    assert_eq!(q(&root_of(&s.data, "18.7"), s.port, "shop", READ), "tea,cake,jam,pie", "the row written before the crash is there too");
    assert_eq!(c.call("services.stop", json!({ "id": "postgres" })).await.unwrap()["state"], "stopped");
}
