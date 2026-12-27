//! Memcached's Settings tab and panel through the real envkitd. On macOS and Windows envkitd
//! installs it from EnvKit's mirror (1.6.45 / 1.6.8, a few MB), runs it with the saved port,
//! memory and connection limit, and reads stats / flushes it. Linux has no mirrored memcached
//! (the Electron app doesn't ship there), so stats and flush run against an in-test
//! text-protocol server; the settings round (saved, start refused while not installed) runs
//! everywhere.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::json;

#[cfg(any(target_os = "macos", windows))]
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

// auto_park written here so the harness (common::auto_park_off) leaves the file as it is, and
// mcp_access_checked so the look at the assistants (`mcp_setup`) that a start makes once does.
fn config(port: u16) -> String {
    format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\nmcp_access_checked = true\n\n[services.memcached]\nenabled = true\nport = {port}\n")
}

/// Settings while memcached is not installed: defaults, then a save that keeps the numbers (and
/// only the numbers) and refuses the start with Electron's message.
async fn settings_round(c: &envkitd::client::Client, data: &std::path::Path, port: u16) {
    assert_eq!(c.call("memcached.settings", json!({})).await.unwrap(), json!({ "port": port, "memoryMb": 64, "maxConnections": 1024 }));
    let e = c.call("memcached.saveSettings", json!({ "patch": { "memoryMb": 32, "maxConnections": "lots" } })).await.unwrap_err();
    assert_eq!(e.message, "memcached is not installed yet — install it from the Services page, then start it.");
    assert_eq!(c.call("memcached.settings", json!({})).await.unwrap(), json!({ "port": port, "memoryMb": 32, "maxConnections": 1024 }));
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    // The Linux image has system PHPs, so the daemon also records their FastCGI ports.
    let rest = toml.strip_prefix(&format!("{}memory_mb = 32\n", config(port))).unwrap_or_else(|| panic!("only memory_mb added, the rest byte for byte: {toml}"));
    assert!(rest.is_empty() || rest.starts_with("\n[services.php.isolated_ports]\n"), "{toml}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memcached_settings_stats_and_flush_against_a_text_protocol_server() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let port = common::fake_memcached();
    std::fs::write(data.join("config.toml"), config(port)).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    settings_round(&c, &data, port).await;
    common::memcached_stats_round(&c, port, 67_108_864).await;
    let s = c.call("memcached.stats", json!({})).await.unwrap();
    assert_eq!((s["version"].clone(), s["hitRatio"].clone()), (json!("1.6.0-fake"), json!(0.25)), "{s}");
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn memcached_installs_runs_with_its_settings_and_flushes() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let port = free_port();
    std::fs::write(data.join("config.toml"), config(port)).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    settings_round(&c, &data, port).await;
    let e = c.call("memcached.stats", json!({})).await.unwrap_err();
    assert_eq!(e.message, format!("connect ECONNREFUSED 127.0.0.1:{port}"));

    let r = c.call("services.install", json!({ "id": "memcached" })).await.unwrap_or_else(|e| panic!("install: {}", e.message));
    assert_eq!(r["service"]["installed"], true, "{r}");
    let moved = free_port();
    let saved = c.call("memcached.saveSettings", json!({ "patch": { "port": moved, "memoryMb": 48, "maxConnections": 200 } })).await.unwrap();
    assert_eq!(saved, json!({ "port": moved, "memoryMb": 48, "maxConnections": 200 }));
    let st = c.call("status", json!({})).await.unwrap();
    let svc = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "memcached").unwrap().clone();
    assert_eq!((svc["state"].clone(), svc["ports"].clone()), (json!("running"), json!([moved])), "{svc}");
    // memcached's own view of its limits: -m 48 and -c 200 reached it.
    let raw = common::memcached_cmd(moved, "stats settings", "END");
    assert!(raw.contains("STAT maxconns 200\r\n") && raw.contains("STAT maxbytes 50331648\r\n") && raw.contains("STAT udpport 0\r\n"), "{raw}");
    assert!(std::fs::metadata(data.join("logs").join("memcached").join("memcached.log")).is_ok(), "Electron's log path");
    common::memcached_stats_round(&c, moved, 48 * 1024 * 1024).await;

    c.call("services.stop", json!({ "id": "memcached" })).await.unwrap();
    assert!(c.call("memcached.flush", json!({})).await.unwrap_err().message.contains("ECONNREFUSED"));
}
