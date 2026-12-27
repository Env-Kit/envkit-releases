//! Redis 8 on Windows through the real envkitd (envkit-releases#251): 8.12.2, offered by the
//! remote catalog (redis-windows' msys2 build, on the services mirror), installs next to the
//! built-in 7.4.2, starts on the saved port and answers PING / SET / GET; switching back to 7.4.2
//! and to 8.12.2 again keeps the server working. The entry comes in through the
//! ENVKIT_TEST_EXTRA_ARTIFACTS hook with the same fields as the remote catalog.
//! Needs network for the downloads (~15 MB) unless ENVKIT_DOWNLOAD_CACHE holds them (by sha256).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

const EXTRA: &str = "[[artifact]]\nid = \"redis\"\nversion = \"8.12.2\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\n\
sha256 = \"885bbe7c561448d65b7330a74b173a215a9003ef6299eaf765d6e0f9f775c16a\"\n\
mirror = \"https://github.com/Env-Kit/envkit-releases/releases/download/services/redis-8.12.2.zip\"\n\
urls = [\"https://github.com/redis-windows/redis-windows/releases/download/8.12.2/Redis-8.12.2-Windows-x64-msys2.zip\"]\n";

fn svc(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or(Value::Null)
}

/// One RESP command over a plain socket; the reply line(s) as text.
fn resp(port: u16, args: &[&str]) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    let mut cmd = format!("*{}\r\n", args.len());
    for a in args {
        cmd.push_str(&format!("${}\r\n{a}\r\n", a.len()));
    }
    s.write_all(cmd.as_bytes()).unwrap();
    let mut buf = [0u8; 4096];
    let n = s.read(&mut buf).unwrap();
    String::from_utf8_lossy(&buf[..n]).to_string()
}

fn server_version(port: u16) -> String {
    let info = resp(port, &["INFO", "server"]);
    info.lines().find_map(|l| l.strip_prefix("redis_version:")).unwrap_or_default().trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn redis_8_installs_starts_and_switches() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let cache = std::env::var_os("ENVKIT_DOWNLOAD_CACHE").map(PathBuf::from).unwrap_or_else(|| tmp.path().join("dl-cache"));
    std::fs::create_dir_all(&cache).unwrap();
    let port = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n[services.redis]\nport = {port}\n")).unwrap();
    let extra = tmp.path().join("extra.toml");
    std::fs::write(&extra, EXTRA).unwrap();
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_TEST_EXTRA_ARTIFACTS", &extra), ("ENVKIT_DOWNLOAD_CACHE", &cache)];
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;

    let r = c.call("services.install", json!({ "id": "redis", "version": "8.12.2" })).await.unwrap_or_else(|e| panic!("install 8.12.2: {}", e.message));
    assert_eq!(r["service"]["version"], "8.12.2", "{r}");
    assert_eq!(c.call("services.start", json!({ "id": "redis" })).await.unwrap()["state"], "running");
    assert_eq!(resp(port, &["PING"]), "+PONG\r\n");
    assert_eq!(resp(port, &["SET", "envkit", "eight"]), "+OK\r\n");
    assert_eq!(resp(port, &["GET", "envkit"]), "$5\r\neight\r\n");
    assert_eq!(server_version(port), "8.12.2");
    let st = svc(&c.call("status", json!({})).await.unwrap(), "redis");
    assert_eq!((st["activeVersion"].clone(), st["state"].clone()), (json!("8.12.2"), json!("running")), "{st}");

    // The built-in 7.4.2 next to it, then back to 8.12.2: the switch restarts the running server.
    c.call("services.install", json!({ "id": "redis", "version": "7.4.2" })).await.unwrap_or_else(|e| panic!("install 7.4.2: {}", e.message));
    c.call("services.setActive", json!({ "id": "redis", "version": "7.4.2" })).await.unwrap_or_else(|e| panic!("use 7.4.2: {}", e.message));
    if svc(&c.call("status", json!({})).await.unwrap(), "redis")["state"] != "running" {
        assert_eq!(c.call("services.start", json!({ "id": "redis" })).await.unwrap()["state"], "running");
    }
    assert_eq!(server_version(port), "7.4.2");
    c.call("services.setActive", json!({ "id": "redis", "version": "8.12.2" })).await.unwrap_or_else(|e| panic!("use 8.12.2: {}", e.message));
    if svc(&c.call("status", json!({})).await.unwrap(), "redis")["state"] != "running" {
        assert_eq!(c.call("services.start", json!({ "id": "redis" })).await.unwrap()["state"], "running");
    }
    assert_eq!(resp(port, &["PING"]), "+PONG\r\n");
    assert_eq!(server_version(port), "8.12.2");
    assert_eq!(c.call("services.stop", json!({ "id": "redis" })).await.unwrap()["state"], "stopped");
}
