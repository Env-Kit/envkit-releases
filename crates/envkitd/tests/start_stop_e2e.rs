//! Stop all against a Start all in flight, and a start that fails, through the real envkitd on a
//! fresh data dir. The services are envkit-testsvc planted as their binaries
//! (a `testsvc-mode` file next to it: `hang` never listens, `exit` ends at once), so nothing is
//! downloaded and nothing real runs.
//! - Start all is starting Mercure when Stop all comes: Mercure is stopped and RustFS, next in
//!   the order, never starts. It used to come up after Stop all had answered.
//! - Windows (where a manifest service runs from the data dir, so one can be planted): a Redis
//!   that cannot start is not reported as started by `services.repair`.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn toml_str(p: &Path) -> String {
    format!("\"{}\"", p.to_string_lossy().replace('\\', "\\\\"))
}

/// envkit-testsvc as `<data>/services/<id>/<version>/<file>`, playing `mode`.
fn plant(data: &Path, id: &str, version: &str, file: &str, mode: &str) -> PathBuf {
    let root = data.join("services").join(id).join(version);
    std::fs::create_dir_all(&root).unwrap();
    let bin = root.join(format!("{file}{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(common::testsvc(), &bin).unwrap();
    std::fs::write(root.join("testsvc-mode"), mode).unwrap();
    bin
}

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_else(|| panic!("no {id} in {st}"))
}

/// Every service the image or the computer may have, off: only the planted ones start.
fn others_off(config: &mut String, keep: &[&str]) {
    for off in ["nginx", "apache", "caddy", "frankenphp", "php", "mysql", "postgres", "redis", "mailpit", "memcached", "mongodb"] {
        if !keep.contains(&off) {
            config.push_str(&format!("\n[services.{off}]\nenabled = false\n"));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_ends_a_start_all_in_flight() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    // Mercure, then RustFS: Start all's order. Mercure never listens, so its start waits (up
    // to 15 s) for the port.
    let m_bin = plant(&data, "mercure", "1.1.2", "mercure", "hang");
    let r_bin = plant(&data, "rustfs", "1.0.3", "rustfs", "hang");
    let mut config = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.mercure]\nenabled = true\nbinary = {}\nport = {}\ninstalled_version = \"1.1.2\"\n\n[services.rustfs]\nenabled = true\nbinary = {}\nport = {}\nconsole_port = {}\ninstalled_version = \"1.0.3\"\n",
        toml_str(&m_bin),
        common::free_port(),
        toml_str(&r_bin),
        common::free_port(),
        common::free_port()
    );
    others_off(&mut config, &[]);
    std::fs::write(data.join("config.toml"), config).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((service(&st, "mercure")["installed"].clone(), service(&st, "rustfs")["installed"].clone()), (json!(true), json!(true)), "{st}");

    let (_events, mut rx) = common::event_stream(&data).await;
    let starter = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), None).await.unwrap();
    let start_all = tokio::spawn(async move { starter.call("services.startAll", json!({})).await });
    common::next_event(&mut rx, "service", 60, |s| s["id"] == "mercure" && s["state"] == "starting").await;

    // Stop all while Start all waits for Mercure: it answers without waiting for that start.
    let stopped = tokio::time::timeout(Duration::from_secs(30), c.call("services.stopAll", json!({}))).await.expect("Stop all answered").unwrap();
    assert!(stopped.as_array().unwrap().iter().all(|s| s["state"] == "stopped"), "{stopped}");
    // Start all ends too, having started nothing more: no RustFS in what it reports.
    let started = tokio::time::timeout(Duration::from_secs(30), start_all).await.expect("Start all ended with the Stop all").unwrap().unwrap();
    let started = started.as_array().unwrap();
    assert!(started.iter().all(|s| s["id"] == "mercure" && s["state"] == "stopped"), "{started:?}");

    // And it stays that way: before the fix Start all went on to RustFS once Mercure was
    // stopped (seen with the fix taken out: RustFS's start ran and ended `failed`).
    tokio::time::sleep(Duration::from_secs(3)).await;
    let st = c.call("status", json!({})).await.unwrap();
    for id in ["mercure", "rustfs"] {
        assert_eq!(service(&st, id)["state"], "stopped", "{id}: {st}");
    }
    while let Ok(ev) = rx.try_recv() {
        assert!(!(ev["type"] == "service" && ev["data"]["id"] == "rustfs" && ev["data"]["state"] != "stopped"), "RustFS was started after Stop all: {ev}");
    }

    // The next Start all is its own run: it starts Mercure again.
    let starter = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), None).await.unwrap();
    let again = tokio::spawn(async move { starter.call("services.startAll", json!({})).await });
    common::next_event(&mut rx, "service", 60, |s| s["id"] == "mercure" && s["state"] == "starting").await;
    c.call("services.stopAll", json!({})).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), again).await.expect("the second Start all ended").unwrap().unwrap();
}

/// Stop all can be pressed while the services start at launch, so the launch start (and the restore after a failed hand-over) must end with
/// it: nothing more is started, and `boot.done` still comes, which is what takes the window out
/// of its "Starting…" state.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_ends_the_launch_start() {
    for op in ["launch.autostart", "handover.restore"] {
        let tmp = tempfile::tempdir().unwrap();
        let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
        std::fs::create_dir_all(data.join("run")).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let m_bin = plant(&data, "mercure", "1.1.2", "mercure", "hang");
        let r_bin = plant(&data, "rustfs", "1.0.3", "rustfs", "hang");
        let mut config = format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.mercure]\nenabled = true\nbinary = {}\nport = {}\ninstalled_version = \"1.1.2\"\n\n[services.rustfs]\nenabled = true\nbinary = {}\nport = {}\nconsole_port = {}\ninstalled_version = \"1.0.3\"\n",
            toml_str(&m_bin),
            common::free_port(),
            toml_str(&r_bin),
            common::free_port(),
            common::free_port()
        );
        others_off(&mut config, &[]);
        std::fs::write(data.join("config.toml"), config).unwrap();
        let (_daemon, c) = common::spawn(&data, &home).await;
        c.call("status", json!({})).await.unwrap();
        if op == "handover.restore" {
            envkit_core::app::handover::write(&data, &["mercure".to_string(), "rustfs".to_string()]).unwrap();
        }

        let (_events, mut rx) = common::event_stream(&data).await;
        let starter = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), None).await.unwrap();
        let launch = tokio::spawn(async move { starter.call(op, json!({})).await });
        common::next_event(&mut rx, "service", 60, |s| s["id"] == "mercure" && s["state"] == "starting").await;
        c.call("services.stopAll", json!({})).await.unwrap_or_else(|e| panic!("{op}: {}", e.message));

        // The launch run ends right away, and says so to the window.
        let ran = tokio::time::timeout(Duration::from_secs(30), launch).await.expect("the launch start ended with the Stop all").unwrap().unwrap();
        assert!(ran["started"].as_array().unwrap().iter().all(|s| s["id"] == "mercure" && s["state"] == "stopped"), "{op}: {ran}");
        let done = common::next_event(&mut rx, "boot.done", 5, |_| true).await;
        assert!(done["error"].is_null(), "{op}: {done}");

        tokio::time::sleep(Duration::from_secs(2)).await;
        let st = c.call("status", json!({})).await.unwrap();
        for id in ["mercure", "rustfs"] {
            assert_eq!(service(&st, id)["state"], "stopped", "{op} {id}: {st}");
        }
    }
}

/// The same button before the launch start was asked for (the window says "Preparing…"): the
/// launch start then starts nothing, and a Start all afterwards does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_before_the_launch_start_holds() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let m_bin = plant(&data, "mercure", "1.1.2", "mercure", "exit");
    let mut config = format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.mercure]\nenabled = true\nbinary = {}\nport = {}\ninstalled_version = \"1.1.2\"\n", toml_str(&m_bin), common::free_port());
    others_off(&mut config, &[]);
    std::fs::write(data.join("config.toml"), config).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let (_events, mut rx) = common::event_stream(&data).await;
    c.call("services.stopAll", json!({})).await.unwrap();
    let ran = c.call("launch.autostart", json!({})).await.unwrap();
    assert_eq!((ran["ran"].clone(), ran["started"].clone()), (json!(true), json!([])), "{ran}");
    common::next_event(&mut rx, "boot.done", 5, |_| true).await;
    let started = c.call("services.startAll", json!({})).await.unwrap();
    assert!(started.as_array().unwrap().iter().any(|s| s["id"] == "mercure"), "{started}");
}

/// `services.repair` ended with a start whose failure came back as a status, and
/// reported `started: true`.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repair_whose_start_fails_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let root = plant(&data, "redis", "7.2.4", "redis-server", "exit").parent().unwrap().to_path_buf();
    std::fs::write(data.join("services").join("manifest.json"), json!({ "redis": { "version": "7.2.4", "path": root, "installedAt": "2026-11-18T00:00:00.000Z" } }).to_string()).unwrap();
    let mut config = format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.redis]\nport = {}\n", common::free_port());
    others_off(&mut config, &["redis"]);
    std::fs::write(data.join("config.toml"), config).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    assert_eq!(service(&c.call("status", json!({})).await.unwrap(), "redis")["installed"], true);

    // The start itself still answers with the status (the window reads `failed` from it).
    let s = c.call("services.start", json!({ "id": "redis" })).await.unwrap();
    assert_eq!(s["state"], "failed", "{s}");
    let r = c.call("services.repair", json!({ "id": "redis" })).await.unwrap();
    assert_eq!(r["started"], false, "{r}");
    let error = r["error"].as_str().unwrap_or_default();
    assert!(error.contains("Redis exited while starting") && error.contains("planted to fail"), "{r}");
}

/// `php.startVersion` must not read a pool whose start came back as a `failed` status as started,
/// and answer with the versions list as if PHP were up.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_php_start_that_fails_says_so() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let root = plant(&data, "php", "8.4.1", "php-cgi", "exit").parent().unwrap().to_path_buf();
    std::fs::write(data.join("services").join("manifest.json"), json!({ "php": { "version": "8.4.1", "path": root, "installedAt": "2026-11-24T00:00:00.000Z" } }).to_string()).unwrap();
    let mut config = format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.php]\nport = {}\n", common::free_port());
    others_off(&mut config, &["php"]);
    std::fs::write(data.join("config.toml"), config).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    let e = c.call("php.startVersion", json!({ "version": "8.4.1" })).await.expect_err("a PHP that exits at once did not start");
    assert!(e.message.contains("planted to fail"), "{}", e.message);
}

/// A PHP folder that appeared in services/php after
/// the daemon started had no unit, so its Start answered
/// `unknown service "php-php-8.5.5-Win32-vs17-x64"` instead of starting it.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_php_version_added_after_start_can_be_started() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let root = plant(&data, "php", "8.4.1", "php-cgi", "exit").parent().unwrap().to_path_buf();
    std::fs::write(data.join("services").join("manifest.json"), json!({ "php": { "version": "8.4.1", "path": root, "installedAt": "2026-11-24T00:00:00.000Z" } }).to_string()).unwrap();
    let mut config = format!("[general]
tld = \"test\"
manage_hosts = false
auto_park = false

[services.php]
port = {}
", common::free_port());
    others_off(&mut config, &["php"]);
    std::fs::write(data.join("config.toml"), config).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Unpacked by hand once EnvKit was running, under the zip's own folder name.
    plant(&data, "php", "php-8.5.5-Win32-vs17-x64", "php-cgi", "exit");
    let e = c.call("php.startVersion", json!({ "version": "php-8.5.5-Win32-vs17-x64" })).await.expect_err("a PHP that exits at once did not start");
    assert!(!e.message.contains("unknown service"), "{}", e.message);
    assert!(e.message.contains("planted to fail"), "{}", e.message);
}
