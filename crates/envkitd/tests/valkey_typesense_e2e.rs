//! Valkey and Typesense through the real envkitd. A classic config.toml that has their sections
//! keeps them byte for byte. On macOS and Linux both install from the catalog, run next to Redis's
//! port in a data dir with a space in it, take real writes, keep them over a port change and a
//! Stop all / Start all, and leave their data and Typesense's key behind when uninstalled. The key
//! never reaches a log or the process arguments. On Windows (no upstream build) neither is
//! listed and a start says why.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::PathBuf;

fn service(st: &Value, id: &str) -> Option<Value> {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned()
}

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("services")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    (tmp, data, home)
}

const GENERAL: &str = "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\nmcp_access_checked = true\n";

/// The sections classic wrote for two services it knew but the user never installed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_config_from_before_is_not_changed() {
    let (_tmp, data, home) = dirs();
    let cfg = format!("{GENERAL}\n[services.valkey]\nenabled = true\nbinary = \"\"\nport = 6380\ndata_dir = \"\"\n\n[services.typesense]\nenabled = true\nbinary = \"\"\nport = 8108\npeering_port = 8107\ndata_dir = \"\"\napi_key = \"\"\n");
    std::fs::write(data.join("config.toml"), &cfg).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let st = c.call("status", json!({})).await.unwrap();
    for (id, ports) in [("valkey", json!([6380])), ("typesense", json!([8108, 8107]))] {
        let s = service(&st, id);
        if cfg!(windows) {
            assert!(s.is_none(), "{id} has no Windows build: {s:?}");
            let r = c.call("services.start", json!({ "id": id })).await;
            assert!(format!("{r:?}").contains("isn't available in this version of EnvKit"), "{r:?}");
            assert!(c.call("services.install", json!({ "id": id })).await.is_err(), "{id} can't be installed on Windows");
        } else {
            let s = s.unwrap_or_else(|| panic!("no {id} in {st}"));
            assert_eq!((s["installed"].clone(), s["ports"].clone(), s["state"].clone()), (json!(false), ports, json!("stopped")), "{s}");
        }
    }
    c.call("services.startAll", json!({})).await.unwrap();
    c.call("ports.get", json!({})).await.unwrap();
    let now = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert_eq!(now.split("\n[services.php.isolated_ports]\n").next().unwrap_or_default(), cfg, "config.toml byte for byte");
}

#[cfg(unix)]
mod real {
    use super::*;
    use std::io::{Read, Write};
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn connect(port: u16) -> Option<std::net::TcpStream> {
        let s = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        Some(s)
    }

    /// One inline Redis-protocol command: its raw answer.
    fn valkey(port: u16, cmd: &str) -> Option<String> {
        let mut s = connect(port)?;
        s.write_all(format!("{cmd}\r\nQUIT\r\n").as_bytes()).ok()?;
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        Some(out)
    }

    fn typesense(port: u16, key: &str, method: &str, path: &str, body: &str) -> Option<(u16, String)> {
        let mut s = connect(port)?;
        s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-TYPESENSE-API-KEY: {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).ok()?;
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        Some((out.split_whitespace().nth(1)?.parse().ok()?, out.split("\r\n\r\n").nth(1).unwrap_or_default().to_string()))
    }

    async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(90), "{what} within 90 s");
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    fn config(data: &Path) -> toml::Table {
        std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap()
    }

    /// Every file under `dir` (the logs) that contains `needle`.
    fn files_with(dir: &Path, needle: &str) -> Vec<PathBuf> {
        let mut found = vec![];
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                found.extend(files_with(&p, needle));
            } else if String::from_utf8_lossy(&std::fs::read(&p).unwrap_or_default()).contains(needle) {
                found.push(p);
            }
        }
        found
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn both_install_run_keep_their_data_and_stop() {
        let (_tmp, data, home) = dirs();
        // Redis's configured port is the one Valkey's section names: the install must move Valkey.
        let (redis, api, peering) = (common::free_port(), common::free_port(), common::free_port());
        std::fs::write(data.join("config.toml"), format!("{GENERAL}\n[services.redis]\nenabled = true\nport = {redis}\n\n[services.valkey]\nport = {redis}\n\n[services.typesense]\nport = {api}\npeering_port = {peering}\n")).unwrap();
        let (_daemon, c) = common::spawn(&data, &home).await;

        let r = c.call("services.start", json!({ "id": "typesense" })).await.unwrap();
        assert_eq!((r["state"].clone(), r["reason"].clone()), (json!("failed"), json!("typesense is not installed yet — install it from the Services page, then start it.")), "{r}");
        for id in ["valkey", "typesense"] {
            let out = c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {e:?}"));
            assert_eq!(out["service"]["installed"], true, "{out}");
        }
        let toml = config(&data);
        let (v, t) = (&toml["services"]["valkey"], &toml["services"]["typesense"]);
        assert!(Path::new(v["binary"].as_str().unwrap()).is_file() && Path::new(t["data_dir"].as_str().unwrap()).is_dir(), "{toml}");
        let vp = c.call("valkey.settings", json!({})).await.unwrap()["port"].as_u64().unwrap() as u16;
        assert_ne!(vp, redis, "Valkey moved off Redis's port");
        let key = t["api_key"].as_str().unwrap().to_string();
        assert!(key.len() >= 32, "a key made on install");

        for id in ["valkey", "typesense"] {
            let s = c.call("services.start", json!({ "id": id })).await.unwrap();
            // Not under Docker Desktop and other WSL kernels: EnvKit says why and doesn't start it.
            if id == "typesense" && cfg!(target_os = "linux") && !Path::new("/proc/self/io").exists() {
                assert!(s["state"] == "failed" && s["reason"].as_str().unwrap().contains("/proc/self/io is missing"), "{s}");
                return common::skip("Typesense can't run on this kernel (no /proc/self/io)");
            }
            assert_eq!(s["state"], "running", "{s}");
        }
        // Real writes and reads.
        assert!(valkey(vp, "SET shop:1 lamp").unwrap().starts_with("+OK"));
        assert!(valkey(vp, "GET shop:1").unwrap().contains("lamp"));
        assert!(valkey(vp, "INFO server").unwrap().contains("valkey_version:"));
        wait_for("Typesense health", || typesense(api, "", "GET", "/health", "").is_some_and(|(code, _)| code == 200)).await;
        let schema = r#"{"name":"products","fields":[{"name":"title","type":"string"}]}"#;
        assert_eq!(typesense(api, &key, "POST", "/collections", schema).unwrap().0, 201);
        assert_eq!(typesense(api, &key, "POST", "/collections/products/documents", r#"{"id":"1","title":"Brass desk lamp"}"#).unwrap().0, 201);
        let search = |port: u16, key: &str| typesense(port, key, "GET", "/collections/products/documents/search?q=lmap&query_by=title", "");
        let (code, body) = search(api, &key).unwrap();
        assert!(code == 200 && body.contains("\"found\":1") && body.contains("Brass"), "a typo still finds it: {body}");
        assert_eq!(search(api, "wrong").unwrap().0, 401);

        // The key is in neither the logs nor the arguments other users can list.
        assert_eq!(files_with(&data.join("logs"), &key), Vec::<PathBuf>::new(), "key in a log");
        let ps = std::process::Command::new("ps").args(["-axww", "-o", "args="]).output().unwrap();
        let ps = String::from_utf8_lossy(&ps.stdout).into_owned();
        assert!(ps.contains("typesense-server") && !ps.contains(&key), "key in the process list");
        let logs = c.call("logs.list", json!({})).await.unwrap().to_string();
        assert!(logs.contains("valkey.log") && logs.contains("typesense.log"), "{logs}");
        let tail = c.call("logs.tail", json!({ "name": "valkey.log", "lines": 200 })).await.unwrap().to_string();
        assert!(tail.contains("Ready to accept connections"), "{tail}");

        // Redis's port is refused by name, in the service's settings and in Settings → Ports.
        for r in [c.call("valkey.saveSettings", json!({ "patch": { "port": redis } })).await, c.call("ports.set", json!({ "patch": { "valkey": redis } })).await] {
            assert!(r.as_ref().unwrap_err().message.contains("redis"), "{r:?}");
        }
        // A port change restarts each on it, with its data; a new key replaces the old one.
        let (vp2, api2) = (common::free_port(), common::free_port());
        c.call("valkey.saveSettings", json!({ "patch": { "port": vp2 } })).await.unwrap();
        assert!(valkey(vp2, "GET shop:1").unwrap().contains("lamp") && valkey(vp, "PING").is_none(), "on its new port, with its data");
        c.call("ports.set", json!({ "patch": { "typesense": api2 } })).await.unwrap();
        wait_for("Typesense on its new port", || search(api2, &key).is_some_and(|(code, b)| code == 200 && b.contains("Brass"))).await;
        let key2 = c.call("typesense.saveSettings", json!({ "patch": { "regenerateApiKey": true } })).await.unwrap()["apiKey"].as_str().unwrap().to_string();
        wait_for("the new key", || search(api2, &key2).is_some_and(|(code, _)| code == 200)).await;
        assert_eq!(search(api2, &key).unwrap().0, 401, "the old key no longer works");

        // Healthy: nothing to repair.
        for id in ["valkey", "typesense"] {
            let d = c.call("services.diagnose", json!({ "id": id })).await.unwrap_or_else(|e| panic!("{e:?}"));
            assert_eq!(d["issues"], json!([]), "{d}");
        }

        c.call("services.stopAll", json!({})).await.unwrap();
        assert!(connect(vp2).is_none() && connect(api2).is_none() && connect(peering).is_none(), "both stopped");
        c.call("services.startAll", json!({})).await.unwrap();
        assert!(valkey(vp2, "GET shop:1").unwrap().contains("lamp"));
        wait_for("Typesense after Start all", || search(api2, &key2).is_some_and(|(code, b)| code == 200 && b.contains("Brass"))).await;

        // Uninstall while running: stopped, the data moved aside, the key kept for the projects' .env.
        for id in ["valkey", "typesense"] {
            c.call("services.uninstall", json!({ "id": id })).await.unwrap_or_else(|e| panic!("uninstall {id}: {e:?}"));
            let aside = std::fs::read_dir(data.join("services").join(id)).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(".data-"));
            assert!(aside, "{id}'s data kept aside");
            assert_eq!(service(&c.call("status", json!({})).await.unwrap(), id).unwrap()["installed"], false);
        }
        assert!(connect(vp2).is_none() && connect(api2).is_none(), "gone after the uninstall");
        let toml = config(&data);
        let t = &toml["services"]["typesense"];
        assert_eq!((t["binary"].as_str(), t["data_dir"].as_str(), t["api_key"].as_str(), t.get("installed_version")), (Some(""), Some(""), Some(key2.as_str()), None), "{toml}");
    }
}
