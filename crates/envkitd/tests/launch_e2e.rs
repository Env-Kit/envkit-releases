//! The launch start (`launch.autostart`: orchestrator.ts bootstrapOnLaunch) through the real
//! envkitd on a fresh data dir: the window calls it once, when its launch started the daemon.
//! - `general.autostart` unset: the installed services that are on start, one after the other,
//!   each announced to the boot screen (boot.phase events), then boot.done; a second call (a
//!   second window, a reconnect) does nothing.
//! - `general.autostart = false`: nothing starts, the boot screen still ends.
//! - a daemon nobody asked (a reconnect to a running daemon never calls the op) starts nothing.
//!
//! Needs the dev container (redis-server); anywhere else it skips with a message.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};

fn ready_here() -> bool {
    let ok = ["/usr/bin/redis-server", "/usr/sbin/nginx"].iter().all(|p| std::path::Path::new(p).exists());
    if !ok {
        assert!(std::env::var("ENVKIT_REQUIRE_E2E").is_err(), "ENVKIT_REQUIRE_E2E is set but redis-server / nginx are missing");
        eprintln!("skipped: needs the dev container (redis-server, nginx)");
    }
    ok
}

/// Redis and nginx on (free ports); every other installed service off, so the test starts two
/// light services whatever the image has.
fn config(autostart: Option<bool>) -> String {
    let general = match autostart {
        Some(v) => format!("autostart = {v}\n"),
        None => String::new(),
    };
    let mut t = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n{general}\n[services.nginx]\nport = {}\nssl_port = {}\n\n[services.redis]\nport = {}\n",
        common::free_port(),
        common::free_port(),
        common::free_port()
    );
    for off in ["php", "mysql", "postgres", "mailpit", "memcached", "mongodb"] {
        t.push_str(&format!("\n[services.{off}]\nenabled = false\n"));
    }
    t
}

fn states(st: &Value) -> Vec<(String, String)> {
    st["services"].as_array().unwrap().iter().filter(|s| s["state"] == "running").map(|s| (s["id"].as_str().unwrap().to_string(), s["state"].as_str().unwrap().to_string())).collect()
}

/// Every boot event up to and including boot.done, in order: ("phase", data) / ("done", null).
async fn boot_events(rx: &mut tokio::sync::mpsc::Receiver<Value>) -> Vec<Value> {
    let mut out = vec![];
    loop {
        let ev = tokio::time::timeout(std::time::Duration::from_secs(120), rx.recv()).await.expect("no boot.done in 120 s").expect("event stream closed");
        if ev["type"] == "boot.phase" {
            out.push(ev["data"].clone());
        } else if ev["type"] == "boot.done" {
            return out;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_starts_the_installed_services_once() {
    if !ready_here() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), config(None)).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    // The daemon alone starts nothing: only a launch that started it asks.
    assert_eq!(states(&c.call("status", json!({})).await.unwrap()), vec![]);

    let (_events, mut rx) = common::event_stream(&data).await;
    let r = c.call("launch.autostart", json!({})).await.unwrap();
    assert_eq!((r["ran"].clone(), r["autostart"].clone()), (json!(true), json!(true)), "{r}");
    let started: Vec<&str> = r["started"].as_array().unwrap().iter().filter(|s| s["state"] == "running").filter_map(|s| s["id"].as_str()).collect();
    assert_eq!(started, ["nginx", "redis"], "{r}");
    // The boot screen's phases, in Electron's order: listed, then starting/started per service
    // (one after the other), then finishing.
    let phases = boot_events(&mut rx).await;
    assert_eq!(
        phases,
        vec![
            json!("listed"),
            json!({ "kind": "starting", "service": "nginx" }),
            json!({ "kind": "started", "service": "nginx" }),
            json!({ "kind": "starting", "service": "redis" }),
            json!({ "kind": "started", "service": "redis" }),
            json!("finishing"),
        ]
    );
    let mut running = states(&c.call("status", json!({})).await.unwrap());
    running.sort();
    assert_eq!(running, vec![("nginx".to_string(), "running".to_string()), ("redis".to_string(), "running".to_string())]);

    // Once per daemon: after the user stopped a service, a second window (or a reconnect that
    // asked again) must not bring it back.
    c.call("services.stop", json!({ "id": "redis" })).await.unwrap();
    let again = c.call("launch.autostart", json!({})).await.unwrap();
    assert_eq!(again["ran"], json!(false), "{again}");
    assert_eq!(states(&c.call("status", json!({})).await.unwrap()), vec![("nginx".to_string(), "running".to_string())]);
    c.call("services.stopAll", json!({})).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_with_autostart_off_starts_nothing() {
    if !ready_here() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), config(Some(false))).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    // As the daemon left it at its start (the container's extra PHP versions get their ports).
    let text = std::fs::read_to_string(data.join("config.toml")).unwrap();
    let (_events, mut rx) = common::event_stream(&data).await;
    let r = c.call("launch.autostart", json!({})).await.unwrap();
    assert_eq!(r, json!({ "ran": true, "autostart": false, "started": [] }));
    assert_eq!(boot_events(&mut rx).await, vec![json!("listed"), json!("finishing")]);
    assert_eq!(states(&c.call("status", json!({})).await.unwrap()), vec![]);
    // The launch wrote nothing to config.toml.
    assert_eq!(std::fs::read_to_string(data.join("config.toml")).unwrap(), text);
}

/// A hand-over that failed (an update's installer refused, envkit-core handover.rs): the daemon
/// started again brings back exactly what ran before the window stopped everything. Here only
/// Redis ran (nginx was stopped by hand), so only Redis comes back, with autostart on (the launch
/// start would also start nginx) and with autostart off (it would start nothing).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_handover_restores_exactly_what_ran() {
    if !ready_here() {
        return;
    }
    for autostart in [None, Some(false)] {
        let tmp = tempfile::tempdir().unwrap();
        let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(data.join("config.toml"), config(autostart)).unwrap();
        let (daemon, c) = common::spawn(&data, &home).await;
        c.call("services.start", json!({ "id": "redis" })).await.unwrap();
        c.call("services.start", json!({ "id": "nginx" })).await.unwrap();
        c.call("services.stop", json!({ "id": "nginx" })).await.unwrap();
        let only_redis = vec![("redis".to_string(), "running".to_string())];
        assert_eq!(states(&c.call("status", json!({})).await.unwrap()), only_redis);

        // The window, before it stops everything for the installer.
        assert_eq!(c.call("handover.snapshot", json!({})).await.unwrap(), json!({ "units": ["redis"] }));
        c.call("daemon.stop", json!({})).await.unwrap();
        let dd = envkit_core::DataDir::new(&data);
        assert!(envkitd::instance::wait_gone(&dd, std::time::Duration::from_secs(60)).await, "the daemon ended");
        drop((c, daemon));

        // The installer was refused: a daemon is started again and owes the restore.
        let (_daemon, c) = common::spawn(&data, &home).await;
        assert_eq!(states(&c.call("status", json!({})).await.unwrap()), vec![]);
        let r = c.call("handover.restore", json!({})).await.unwrap();
        assert_eq!((r["ran"].clone(), r["snapshot"].clone(), r["units"].clone()), (json!(true), json!(true), json!(["redis"])), "{r}");
        assert_eq!(states(&c.call("status", json!({})).await.unwrap()), only_redis, "autostart {autostart:?}: {r}");
        assert!(!data.join("run").join("restore-after-handover.json").exists(), "used once");
        c.call("services.stopAll", json!({})).await.unwrap();
    }
}
