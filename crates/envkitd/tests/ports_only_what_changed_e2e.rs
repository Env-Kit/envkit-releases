//! Ports and who holds them, through the real envkitd on a fresh data dir: a new port
//! restarts only its own service, a dev server the user runs on EnvKit's Node.js is a program that
//! can be closed, a web server that isn't the selected one is not started, and a failed start
//! quotes a JSON log as text. Every service is envkit-testsvc planted as its binary, so nothing is
//! downloaded and nothing real runs.
#![cfg(any(target_os = "macos", windows))] // Linux runs the distribution's memcached
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::free_port;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const EXE: &str = std::env::consts::EXE_SUFFIX;

fn plant(data: &Path, id: &str, file: &str) -> PathBuf {
    let root = data.join("services").join(id).join("9.9.9");
    let exe = root.join(format!("{file}{EXE}"));
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::copy(common::testsvc(), &exe).unwrap();
    // Caddy and FrankenPHP play Caddy by their name.
    if matches!(id, "mailpit" | "memcached") {
        std::fs::write(exe.with_file_name("testsvc-mode"), "serve").unwrap();
    }
    root
}

struct Ports {
    caddy: u16,
    memcached: u16,
}

async fn stack(tmp: &Path) -> (common::Daemon, envkitd::client::Client, PathBuf, Ports) {
    let (data, home) = (tmp.join("data"), tmp.join("home"));
    std::fs::create_dir_all(&home).unwrap();
    let mut installed = serde_json::Map::new();
    for (id, file) in [("caddy", "caddy"), ("frankenphp", "frankenphp"), ("mailpit", "mailpit"), ("memcached", "bin/memcached")] {
        let root = plant(&data, id, file);
        installed.insert(id.into(), json!({ "version": "9.9.9", "path": root }));
    }
    std::fs::write(data.join("services").join("manifest.json"), Value::Object(installed).to_string()).unwrap();
    let p = Ports { caddy: free_port(), memcached: free_port() };
    let ports: Vec<u16> = (0..7).map(|_| free_port()).collect();
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\nweb_server = \"caddy\"\n[services.caddy]\nport = {}\nssl_port = {}\n[services.frankenphp]\nport = {}\nssl_port = {}\n[services.nginx]\nport = {}\nssl_port = {}\n[services.memcached]\nport = {}\n[services.mailpit]\nport = {}\nui_port = {}\n",
            p.caddy, ports[0], ports[1], ports[2], ports[3], ports[4], p.memcached, ports[5], ports[6]
        ),
    )
    .unwrap();
    common::auto_park_off(&data);
    let (daemon, c) = common::spawn(&data, &home).await;
    (daemon, c, data, p)
}

/// Each planted service's (state, pid).
async fn units(c: &envkitd::client::Client) -> Vec<(String, String, Option<u64>)> {
    let st = c.call("status", json!({})).await.unwrap();
    let one = |s: &Value| (s["id"].as_str().unwrap().to_string(), s["state"].as_str().unwrap_or_default().to_string(), s["pid"].as_u64());
    st["services"].as_array().unwrap().iter().map(one).filter(|(id, ..)| ["caddy", "frankenphp", "mailpit", "memcached"].contains(&id.as_str())).collect()
}

fn unit(all: &[(String, String, Option<u64>)], id: &str) -> (String, Option<u64>) {
    all.iter().find(|u| u.0 == id).map(|u| (u.1.clone(), u.2)).unwrap()
}

fn answers(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_port_restarts_only_its_own_service() {
    let tmp = tempfile::tempdir().unwrap();
    let (_daemon, c, data, p) = stack(tmp.path()).await;
    for id in ["caddy", "mailpit", "memcached"] {
        assert_eq!(c.call("services.start", json!({ "id": id })).await.unwrap()["state"], "running", "{id}");
    }
    let first = units(&c).await;
    let memcached = free_port();
    // The window sends every port of the form; only one of them is new.
    let mut all = c.call("ports.get", json!({})).await.unwrap();
    all["memcached"] = json!(memcached);
    c.call("ports.set", json!({ "patch": all })).await.unwrap_or_else(|e| panic!("{}", e.message));
    let now = units(&c).await;
    assert!(answers(memcached) && !answers(p.memcached), "Memcached moved");
    assert_ne!(unit(&now, "memcached").1, unit(&first, "memcached").1);
    for id in ["caddy", "mailpit"] {
        assert_eq!(unit(&now, id), unit(&first, id), "{id} was not touched");
    }

    // PHP's FastCGI port is in the web server's config: Caddy reads it again, without going down.
    let log = data.join("conf").join("caddy").join("fake-caddy.log");
    let reloads = || std::fs::read_to_string(&log).unwrap_or_default().matches("reload ok").count();
    let before = reloads();
    c.call("ports.set", json!({ "patch": { "php": free_port() } })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(units(&c).await, now, "nothing restarted");
    assert_eq!(reloads(), before + 1, "{}", log.display());

    // The same ports saved again: nothing to do.
    let same = c.call("ports.get", json!({})).await.unwrap();
    c.call("ports.set", json!({ "patch": same })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(units(&c).await, now);
}

/// A service that failed on a taken port must not keep that error after its port was moved off it,
/// or the page offers to close the program on the port it no longer uses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_off_a_taken_port_starts_the_service_that_failed_on_it() {
    let tmp = tempfile::tempdir().unwrap();
    let (_daemon, c, _data, p) = stack(tmp.path()).await;
    c.call("services.start", json!({ "id": "memcached" })).await.unwrap();
    let other = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let taken = other.local_addr().unwrap().port();
    let e = c.call("ports.set", json!({ "patch": { "memcached": taken } })).await.unwrap_err().message;
    assert!(e.contains(&format!("didn't start on port {taken}: port {taken} is in use")), "{e}");
    assert_eq!(unit(&units(&c).await, "memcached").0, "failed");
    c.call("ports.set", json!({ "patch": { "memcached": p.memcached } })).await.unwrap_or_else(|e| panic!("{}", e.message));
    let all = units(&c).await;
    assert_eq!(unit(&all, "memcached").0, "running");
    assert!(answers(p.memcached));
    // One that wasn't running and had no such failure is not started by a new port.
    c.call("services.stop", json!({ "id": "memcached" })).await.unwrap();
    c.call("ports.set", json!({ "patch": { "memcached": free_port() } })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(unit(&units(&c).await, "memcached").0, "stopped");
}

/// HTTP and HTTPS both saved as 8080 stopped the web server. Refused before
/// anything is saved, and the running server is left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_port_for_http_and_https_is_refused_and_nothing_moves() {
    let tmp = tempfile::tempdir().unwrap();
    let (_daemon, c, _data, p) = stack(tmp.path()).await;
    c.call("services.start", json!({ "id": "caddy" })).await.unwrap();
    let (running, saved) = (units(&c).await, c.call("ports.get", json!({})).await.unwrap());
    let port = free_port();
    for patch in [json!({ "caddyHttp": port, "caddySsl": port }), json!({ "caddySsl": p.caddy }), json!({ "nginxHttp": port, "nginxSsl": port })] {
        let e = c.call("ports.set", json!({ "patch": patch })).await.unwrap_err().message;
        assert!(e.contains("HTTPS's port. Pick another port for "), "{patch}: {e}");
    }
    assert_eq!(c.call("ports.get", json!({})).await.unwrap(), saved, "nothing saved");
    assert_eq!(units(&c).await, running, "nothing restarted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_dev_server_on_envkits_node_can_be_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let (_daemon, c, data, p) = stack(tmp.path()).await;
    let node = data.join("services").join("nodejs").join("22.0.0").join(format!("node{EXE}"));
    std::fs::create_dir_all(node.parent().unwrap()).unwrap();
    std::fs::copy(common::testsvc(), &node).unwrap();
    std::fs::write(node.with_file_name("testsvc-mode"), "serve").unwrap();
    // Started by the user (this test), not by EnvKit.
    let mut dev = envkit_core::base::process::std_command(&node).args(["-p", &p.memcached.to_string()]).spawn().unwrap();
    for _ in 0..100 {
        if answers(p.memcached) {
            break;
        }
        assert!(dev.try_wait().unwrap().is_none(), "the dev server ended");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let s = c.call("services.start", json!({ "id": "memcached" })).await;
    let why = s.map_or_else(|e| e.message, |s| s["reason"].as_str().unwrap_or_default().to_string());
    let holder = c.call("ports.holder", json!({ "port": p.memcached })).await.unwrap();
    let repair = c.call("services.repair", json!({ "id": "memcached", "killConflicting": true })).await.unwrap();
    let alive = dev.try_wait().unwrap().is_none();
    let closed = c.call("ports.close", json!({ "port": p.memcached, "exe": node, "pid": dev.id() })).await;
    let _ = dev.kill();
    let _ = dev.wait();
    assert!(why.contains(&format!("port {} is in use by pid {}", p.memcached, dev.id())) && why.contains("which is not part of EnvKit"), "{why}\n{holder}\n{repair}");
    assert!(envkit_core::app::error_report::is_benign(&why), "{why}");
    assert_eq!((&holder["closable"], &holder["keep"]), (&json!(true), &Value::Null), "{holder}");
    assert!(repair["conflictNotStopped"].as_str().unwrap().contains("is not one of EnvKit's programs"), "{repair}");
    assert!(alive, "Diagnose & repair never ends it");
    assert_eq!(closed.unwrap_or_else(|e| panic!("{}", e.message))["closed"][0]["pid"], dev.id());
    assert_eq!(c.call("services.start", json!({ "id": "memcached" })).await.unwrap()["state"], "running");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_web_server_that_is_not_selected_is_not_started() {
    let tmp = tempfile::tempdir().unwrap();
    let (_daemon, c, _data, p) = stack(tmp.path()).await;
    let refused = |r: Result<Value, String>, other: &str, selected: &str| {
        let e = match r {
            Ok(v) => panic!("{other} started: {v}"),
            Err(e) => e,
        };
        assert!(e.contains(&format!("{selected} is the selected web server")) && e.contains("Settings → Web server"), "{e}");
        assert!(!e.contains("in use") && envkit_core::app::error_report::is_benign(&e), "{e}");
    };
    // Also while the selected one is stopped: it would run without being the web server.
    refused(c.call("services.start", json!({ "id": "frankenphp" })).await.map_err(|e| e.message), "frankenphp", "Caddy");
    c.call("services.start", json!({ "id": "caddy" })).await.unwrap();
    let before = units(&c).await;
    for op in ["services.start", "services.restart", "services.repair"] {
        refused(c.call(op, json!({ "id": "frankenphp", "killConflicting": true })).await.map_err(|e| e.message), "frankenphp", "Caddy");
    }
    assert_eq!(units(&c).await, before);
    assert!(answers(p.caddy));
    // Turned on to run next to it, on its own ports: it starts, stops and starts again.
    c.call("services.setExtraWebServer", json!({ "server": "frankenphp", "enabled": true })).await.unwrap_or_else(|e| panic!("{}", e.message));
    c.call("services.stop", json!({ "id": "frankenphp" })).await.unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "frankenphp" })).await.unwrap()["state"], "running");
    c.call("services.setExtraWebServer", json!({ "server": "frankenphp", "enabled": false })).await.unwrap_or_else(|e| panic!("{}", e.message));
    // The other way round.
    c.call("services.setWebServer", json!({ "server": "frankenphp" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    refused(c.call("services.start", json!({ "id": "caddy" })).await.map_err(|e| e.message), "caddy", "FrankenPHP");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_switch_says_the_cause_as_text() {
    let tmp = tempfile::tempdir().unwrap();
    let (_daemon, c, data, _) = stack(tmp.path()).await;
    c.call("services.start", json!({ "id": "caddy" })).await.unwrap();
    std::fs::write(data.join("services").join("frankenphp").join("9.9.9").join("fail-run"), "").unwrap();
    let e = c.call("services.setWebServer", json!({ "server": "frankenphp" })).await.unwrap_err().message;
    assert!(e.starts_with("FrankenPHP didn't start, so the web server stays Caddy: ") && e.contains(": planted to fail"), "{e}");
    assert!(!e.contains('{') && !e.contains("shutting down"), "{e}");
}

/// A port another running EnvKit service has was saved, and the service moved
/// to it went down. Refused before anything is saved or stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_port_of_another_running_service_is_refused_and_nothing_moves() {
    let tmp = tempfile::tempdir().unwrap();
    let (_daemon, c, _data, p) = stack(tmp.path()).await;
    for id in ["caddy", "memcached"] {
        c.call("services.start", json!({ "id": id })).await.unwrap();
    }
    let (running, saved) = (units(&c).await, c.call("ports.get", json!({})).await.unwrap());
    let e = c.call("ports.set", json!({ "patch": { "caddyHttp": p.memcached } })).await.unwrap_err().message;
    assert!(e.contains(&format!("port {} is also Memcached's port. Pick another port for Caddy", p.memcached)), "{e}");
    assert_eq!(c.call("ports.get", json!({})).await.unwrap(), saved, "nothing saved");
    assert_eq!(units(&c).await, running, "nothing restarted");
    // FrankenPHP isn't the web server in use, so its port may be the same.
    c.call("ports.set", json!({ "patch": { "frankenphpHttp": p.memcached } })).await.unwrap_or_else(|e| panic!("{}", e.message));
}
