//! The Databases page's MongoDB browser through the real envkitd. On macOS and Windows it runs
//! against EnvKit's own mongod, installed from EnvKit's mirror (7.0.14; ~70 MB on macOS,
//! ~620 MB on Windows) and supervised by envkitd. Linux has no mirrored MongoDB build (the
//! Electron app doesn't ship there), so the same round runs against an in-test OP_MSG server.
//! Either way a stopped server answers `stopped`.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::json;

#[cfg(any(target_os = "macos", windows))]
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn config(port: u16) -> String {
    format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mongodb]\nport = {port}\n")
}

#[cfg(any(target_os = "macos", windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mongo_browser_on_envkits_own_mongod() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), config(free_port())).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    assert_eq!(c.call("mongoBrowser.status", json!({})).await.unwrap()["serverRunning"], false);
    assert_eq!(c.call("mongoBrowser.listDatabases", json!({})).await.unwrap()["code"], "stopped");
    let r = c.call("services.install", json!({ "id": "mongodb" })).await.unwrap_or_else(|e| panic!("install: {}", e.message));
    assert_eq!((r["service"]["installed"].clone(), r["service"]["version"].clone()), (json!(true), json!("7.0.14")), "{r}");
    let s = c.call("services.start", json!({ "id": "mongodb" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    assert!(std::path::Path::new(manifest["mongodb"]["path"].as_str().unwrap()).join("data").is_dir(), "data next to bin/, as in Electron");
    assert_eq!(c.call("mongoBrowser.status", json!({})).await.unwrap()["serverRunning"], true);

    common::mongo_browser_round(&c).await;

    c.call("services.stop", json!({ "id": "mongodb" })).await.unwrap();
    assert_eq!(c.call("mongoBrowser.status", json!({})).await.unwrap()["serverRunning"], false);
    let r = c.call("mongoBrowser.find", json!({ "db": "envkit_e2e", "coll": "users" })).await.unwrap();
    assert_eq!((r["ok"].clone(), r["code"].clone()), (json!(false), json!("stopped")), "{r}");
}

// Every OS: the wire-protocol layer against a server that is not mongod (on Linux the only one).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mongo_browser_against_a_wire_protocol_server() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let fake = common::fake_mongo();
    std::fs::write(data.join("config.toml"), config(fake.port)).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Not EnvKit's service: the browser still talks to whatever answers the configured port.
    assert_eq!(c.call("mongoBrowser.status", json!({})).await.unwrap()["serverRunning"], false);
    common::mongo_browser_round(&c).await;

    drop(fake);
    let r = c.call("mongoBrowser.listDatabases", json!({})).await.unwrap();
    assert_eq!((r["ok"].clone(), r["code"].clone()), (json!(false), json!("stopped")), "{r}");
}
