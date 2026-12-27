//! A site's custom processes follow the site, not Settings → Startup (Electron's
//! bootstrapOnLaunch syncs them whatever `general.autostart` says), and Start all brings back the
//! ones Stop all stopped ("processes added to a site don't start"). The real
//! envkitd with a fresh data dir and HOME, every service off; the process is a plain sleep.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::time::{Duration, Instant};

async fn running(c: &envkitd::client::Client) -> Value {
    let st = c.call("sites.workersStatus", json!({ "name": "app" })).await.unwrap();
    st["processes"].as_array().and_then(|p| p.first()).map(|p| p["running"].clone()).unwrap_or(Value::Null)
}

async fn until_running(c: &envkitd::client::Client, want: bool, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while running(c).await != json!(want) {
        assert!(Instant::now() < deadline, "{what}: {}", c.call("sites.workersStatus", json!({ "name": "app" })).await.unwrap());
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn site_processes_start_at_launch_with_autostart_off_and_with_start_all() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = tmp.path().join("app");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let mut config = "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\nautostart = false\n".to_string();
    for off in ["nginx", "apache", "caddy", "frankenphp", "php", "mysql", "postgres", "redis", "mailpit", "memcached", "mongodb"] {
        config.push_str(&format!("\n[services.{off}]\nenabled = false\n"));
    }
    std::fs::write(data.join("config.toml"), config).unwrap();
    let command = if cfg!(windows) { "ping -n 120 127.0.0.1" } else { "sleep 120" };
    let process = json!({ "id": "p1", "label": "Sleeper", "enabled": true, "command": command });
    std::fs::write(data.join("sites.json"), serde_json::to_string_pretty(&json!([{ "name": "app", "root": root, "processes": [process] }])).unwrap()).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    // The daemon alone starts nothing: only a launch that started it asks.
    assert_eq!(running(&c).await, json!(false));

    let r = c.call("launch.autostart", json!({})).await.unwrap();
    assert_eq!((r["autostart"].clone(), r["started"].clone()), (json!(false), json!([])), "no service started: {r}");
    until_running(&c, true, "the site's process after a launch with autostart off").await;

    // The process's output is a log source under Electron's id (Site → Processes →
    // View log asked for `process:app:p1` and got "is not a log name"; the Logs page never
    // listed it): listed, read and cleared by that id.
    let list = c.call("logs.list", json!({})).await.unwrap();
    let row = list.as_array().unwrap().iter().find(|r| r["name"] == "process:app:p1").cloned().unwrap_or_else(|| panic!("no process:app:p1 in {list}"));
    assert_eq!((row["label"].as_str(), row["kind"].as_str()), (Some("app.test process: Sleeper"), Some("site")));
    assert!(row["size"].is_u64(), "the running process has a log file: {row}");
    assert!(std::path::Path::new(row["path"].as_str().unwrap()).ends_with("sites/app/process-p1.log"), "{row}");
    for op in ["logs.tail", "logs.entries", "logs.clear"] {
        c.call(op, json!({ "name": "process:app:p1" })).await.unwrap_or_else(|e| panic!("{op}: {}", e.message));
    }
    // Another id of the same shape is still not a log.
    assert!(c.call("logs.tail", json!({ "name": "process:app:nope" })).await.is_err());

    c.call("services.stopAll", json!({})).await.unwrap();
    until_running(&c, false, "stopped by Stop all").await;
    // Every installed service is off here (the Linux image has system ones): Start all may say
    // "Nothing to start", and the site's process still comes back.
    if let Err(e) = c.call("services.startAll", json!({})).await {
        assert!(e.message.starts_with("Nothing to start"), "{}", e.message);
    }
    until_running(&c, true, "back after Start all").await;
    c.call("services.stopAll", json!({})).await.unwrap();
}
