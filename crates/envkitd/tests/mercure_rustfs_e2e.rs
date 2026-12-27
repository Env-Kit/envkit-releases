//! Mercure and RustFS through the real envkitd. An Electron install that has both keeps
//! config.toml byte for byte and lists them installed on their own ports; on every OS envkitd
//! installs them from the catalog (EnvKit's mirror on macOS/Windows, upstream on Linux), runs
//! them with Electron's argv, Caddyfile and environment, makes RustFS's bucket, starts them
//! with the launch start and stops them. Mercure's `.test` proxy follows its install.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

fn toml_str(p: &Path) -> String {
    format!("\"{}\"", p.to_string_lossy().replace('\\', "\\\\"))
}

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_else(|| panic!("no {id} in {st}"))
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    // A space in the data dir: RustFS's volume argument must survive it (Electron's rustfsLaunch).
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("services")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    (tmp, data, home)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_electron_install_keeps_its_sections_and_lists_both() {
    let (_tmp, data, home) = dirs();
    let exe = std::env::consts::EXE_SUFFIX;
    let (m_root, r_root) = (data.join("services").join("mercure").join("1.1.2"), data.join("services").join("rustfs").join("1.0.3"));
    std::fs::create_dir_all(&m_root).unwrap();
    std::fs::create_dir_all(r_root.join("data")).unwrap();
    let (m_bin, r_bin) = (m_root.join(format!("mercure{exe}")), r_root.join(format!("rustfs{exe}")));
    std::fs::write(&m_bin, "").unwrap();
    std::fs::write(&r_bin, "").unwrap();
    let manifest = json!({
        "mercure": { "version": "1.1.2", "path": m_root, "installedAt": "2026-11-01T10:00:00.000Z" },
        "rustfs": { "version": "1.0.3", "path": r_root, "installedAt": "2026-11-01T10:00:00.000Z" },
    });
    std::fs::write(data.join("services").join("manifest.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    let cfg = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\nmcp_access_checked = true\n\n[services.mercure]\nenabled = true\nbinary = {}\nport = 3711\npublisher_jwt_key = \"pubpubpub\"\nsubscriber_jwt_key = \"subsubsub\"\nhostname = \"mercure.test\"\ninstalled_version = \"1.1.2\"\n\n[services.rustfs]\nenabled = true\nbinary = {}\nport = 9611\nconsole_port = 9612\ndata_dir = {}\naccess_key = \"KEEPMEKEEPMEKEEPME12\"\nsecret_key = \"0123456789abcdef0123456789abcdef01234567\"\nbucket = \"media\"\ninstalled_version = \"1.0.3\"\n",
        toml_str(&m_bin),
        toml_str(&r_bin),
        toml_str(&r_root.join("data"))
    );
    std::fs::write(data.join("config.toml"), &cfg).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    let st = c.call("status", json!({})).await.unwrap();
    let m = service(&st, "mercure");
    assert_eq!((m["installed"].clone(), m["ports"].clone(), m["state"].clone(), m["version"].clone()), (json!(true), json!([3711]), json!("stopped"), json!("1.1.2")), "{m}");
    let r = service(&st, "rustfs");
    assert_eq!((r["installed"].clone(), r["ports"].clone(), r["version"].clone()), (json!(true), json!([9611, 9612]), json!("1.0.3")), "{r}");
    assert_eq!(c.call("mercure.settings", json!({})).await.unwrap()["jwtSecret"], "pubpubpub");
    assert_eq!(c.call("rustfs.settings", json!({})).await.unwrap()["bucket"], "media");
    c.call("ports.get", json!({})).await.unwrap();
    // The Linux image has system PHPs: the daemon may append their FastCGI ports, nothing else.
    let now = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert_eq!(now.split("\n[services.php.isolated_ports]\n").next().unwrap_or_default(), cfg, "config.toml byte for byte");
}

/// GET `path` on 127.0.0.1:`port`: (status, body), or None while nothing answers.
fn get(port: u16, path: &str) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out.split_whitespace().nth(1)?.parse().ok()?;
    Some((code, out.split("\r\n\r\n").nth(1).unwrap_or_default().to_string()))
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(90), "{what} within 90 s");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_install_run_make_the_bucket_and_follow_the_launch_start() {
    let (_tmp, data, home) = dirs();
    let (mp, rp, rc) = (free_port(), free_port(), free_port());
    let cfg = format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.mercure]\nport = {mp}\n\n[services.rustfs]\nport = {rp}\nconsole_port = {rc}\nbucket = \"uploads\"\n");
    std::fs::write(data.join("config.toml"), &cfg).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Before the install: listed, not installed, and a start says so.
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((service(&st, "mercure")["installed"].clone(), service(&st, "rustfs")["installable"].clone()), (json!(false), json!("1.0.3")), "{st}");
    let r = c.call("services.start", json!({ "id": "mercure" })).await.unwrap();
    assert_eq!((r["state"].clone(), r["reason"].clone()), (json!("failed"), json!("mercure is not installed yet — install it from the Services page, then start it.")), "{r}");

    for id in ["mercure", "rustfs"] {
        let out = c.call("services.install", json!({ "id": id })).await.unwrap();
        assert_eq!(out["service"]["installed"], true, "{out}");
    }
    let toml: toml::Table = std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap();
    let (m, r) = (&toml["services"]["mercure"], &toml["services"]["rustfs"]);
    assert_eq!((m["installed_version"].as_str(), r["installed_version"].as_str()), (Some("1.1.2"), Some("1.0.3")), "{toml}");
    assert!(Path::new(m["binary"].as_str().unwrap()).is_file() && Path::new(r["data_dir"].as_str().unwrap()).is_dir(), "{toml}");
    assert_eq!((r["access_key"].as_str().unwrap().len(), r["secret_key"].as_str().unwrap().len()), (20, 40), "credentials made on install");
    // Mercure's .test proxy: rendered once it is installed.
    let nginx = std::fs::read_to_string(data.join("conf").join("nginx").join("nginx.conf")).unwrap_or_default();
    if !nginx.is_empty() {
        assert!(nginx.contains("server_name mercure.test;") && nginx.contains(&format!("proxy_pass http://127.0.0.1:{mp};")), "{nginx}");
    }

    // The hub: Electron's Caddyfile, plain HTTP on loopback, the keys made on its first start.
    let s = c.call("services.start", json!({ "id": "mercure" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");
    let (code, body) = get(mp, "/").unwrap();
    assert_eq!((code, body.as_str()), (200, "Mercure hub (EnvKit) — the hub URL is /.well-known/mercure"));
    let caddyfile = std::fs::read_to_string(data.join("generated").join("mercure").join("Caddyfile")).unwrap();
    let key = c.call("mercure.settings", json!({})).await.unwrap()["jwtSecret"].as_str().unwrap().to_string();
    assert!(key.len() == 64 && caddyfile.contains(&format!("jwt {key} HS256")), "{caddyfile}");

    // RustFS: health answers, and the configured bucket exists (signed with its own keys).
    let s = c.call("services.start", json!({ "id": "rustfs" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");
    wait_for("RustFS health", || get(rp, "/health").is_some_and(|(code, _)| code == 200)).await;
    let (ak, sk) = (r["access_key"].as_str().unwrap().to_string(), r["secret_key"].as_str().unwrap().to_string());
    wait_for("the uploads bucket", || envkit_core::services::silo::s3_request_as((&ak, &sk), rp, "HEAD", "uploads", "", "").is_ok_and(|(code, _)| code == 200)).await;

    // A port change restarts the running hub on it.
    let new_mp = free_port();
    c.call("mercure.saveSettings", json!({ "patch": { "port": new_mp } })).await.unwrap();
    wait_for("the hub on its new port", || get(new_mp, "/").is_some_and(|(code, _)| code == 200)).await;

    // Stop all, then the launch start brings both back.
    c.call("services.stopAll", json!({})).await.unwrap();
    assert!(get(new_mp, "/").is_none() && get(rp, "/health").is_none(), "both stopped");
    c.call("services.startAll", json!({})).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((service(&st, "mercure")["state"].clone(), service(&st, "rustfs")["state"].clone()), (json!("running"), json!("running")), "{st}");
    c.call("services.stopAll", json!({})).await.unwrap();

    // Uninstalling keeps the keys (the projects' .env stays valid) and clears the binary.
    c.call("services.uninstall", json!({ "id": "rustfs" })).await.unwrap();
    let toml: toml::Table = std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap();
    let r2 = &toml["services"]["rustfs"];
    assert_eq!((r2["binary"].as_str(), r2["access_key"].as_str(), r2.get("installed_version")), (Some(""), Some(ak.as_str()), None), "{toml}");
    assert_eq!(service(&c.call("status", json!({})).await.unwrap(), "rustfs")["installed"], false);
}

/// Repair on a Mercure that would not start failed with
/// `Error occurred in handler for 'envkit:services:repair': Error: no service "mercure"`. The
/// extra units have no manifest, so the probe behind diagnose/repair did not know them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn diagnose_and_repair_know_the_extra_units() {
    const REPORTED: &str = "Error occurred in handler for 'envkit:services:repair': Error: no service \"mercure\"";
    let (_tmp, data, home) = dirs();
    let exe = std::env::consts::EXE_SUFFIX;
    let m_root = data.join("services").join("mercure").join("1.1.2");
    std::fs::create_dir_all(&m_root).unwrap();
    // An empty file: installed, but it cannot start.
    let m_bin = m_root.join(format!("mercure{exe}"));
    std::fs::write(&m_bin, "").unwrap();
    let manifest = json!({ "mercure": { "version": "1.1.2", "path": m_root, "installedAt": "2026-11-01T10:00:00.000Z" } });
    std::fs::write(data.join("services").join("manifest.json"), manifest.to_string()).unwrap();
    let port = free_port();
    let cfg = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.mercure]\nenabled = true\nbinary = {}\nport = {port}\npublisher_jwt_key = \"pubpubpub\"\nsubscriber_jwt_key = \"subsubsub\"\nhostname = \"mercure.test\"\ninstalled_version = \"1.1.2\"\n",
        toml_str(&m_bin)
    );
    std::fs::write(data.join("config.toml"), &cfg).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    let d = c.call("services.diagnose", json!({ "id": "mercure" })).await.unwrap_or_else(|e| panic!("{e:?}"));
    assert!(d["issues"].is_array(), "{d}");
    let r = c.call("services.repair", json!({ "id": "mercure" })).await;
    let r = r.unwrap_or_else(|e| panic!("repair failed ({REPORTED} was the report): {e:?}"));
    assert_eq!(r["started"], false, "{r}");
    assert!(!r["error"].as_str().unwrap_or_default().contains("no service"), "{r}");
    // RustFS is not installed: diagnose names the missing binary instead of refusing the id.
    let d = c.call("services.diagnose", json!({ "id": "rustfs" })).await.unwrap_or_else(|e| panic!("{e:?}"));
    assert!(d["issues"].as_array().unwrap().iter().any(|i| i["kind"] == "missing-binary"), "{d}");
    // An unknown id is still refused.
    let e = c.call("services.diagnose", json!({ "id": "nope" })).await;
    assert!(format!("{e:?}").contains(r#"no service \"nope\""#), "{e:?}");
}
