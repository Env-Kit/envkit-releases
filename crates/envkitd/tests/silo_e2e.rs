//! SILO next to MinIO through the real envkitd. The rule (Electron's
//! silo-existing-user.test.ts, ported): a data dir that already has MinIO sees no change at all
//! — config.toml byte for byte, the same MinIO entry, no SILO service, folder or manifest record.
//! A config that already carries SILO's switch state keeps it. Those run everywhere. On macOS and
//! Windows MinIO and SILO install from EnvKit's mirror and "Switch to SILO" / "Switch back to
//! MinIO" round-trip a real bucket; Linux has no mirrored MinIO/SILO, so the switch itself is
//! covered there only by the unit tests' fake deps (envkit-core silo.rs).
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::Path;

/// A TOML basic string, as Electron's smol-toml writes paths.
fn toml_str(p: &Path) -> String {
    format!("\"{}\"", p.to_string_lossy().replace('\\', "\\\\"))
}

/// An existing MinIO user's data dir as the previous release left it: MinIO "latest" installed
/// and recorded, a public bucket, a custom console port. Returns MinIO's install folder.
fn seed_existing_minio_user(data: &Path, extra: &str) -> std::path::PathBuf {
    let root = data.join("services").join("minio").join("latest");
    std::fs::create_dir_all(root.join("data").join(".minio.sys")).unwrap();
    std::fs::create_dir_all(root.join("data").join("avatars")).unwrap();
    let bin = root.join(format!("minio{}", std::env::consts::EXE_SUFFIX));
    std::fs::write(&bin, "").unwrap();
    let manifest = json!({ "minio": { "version": "latest", "path": root, "installedAt": "2026-10-20T10:00:00.000Z" } });
    std::fs::write(data.join("services").join("manifest.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    let cfg = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\nmcp_access_checked = true\n\n[services.minio]\nenabled = true\nbinary = {}\nport = 9500\nconsole_port = 9555\ndata_dir = {}\ninstalled_version = \"latest\"\npublic_buckets = [ \"avatars\" ]\n{extra}",
        toml_str(&bin),
        toml_str(&root.join("data"))
    );
    std::fs::write(data.join("config.toml"), cfg).unwrap();
    root
}

/// MinIO's start is refused while SILO stands in for it (a failed start with the reason).
async fn assert_minio_refused(c: &envkitd::client::Client) {
    let r = c.call("services.start", json!({ "id": "minio" })).await.unwrap();
    assert!(r["state"] == "failed" && r["reason"].as_str().unwrap_or("").starts_with("MinIO is switched to SILO"), "{r}");
}

fn service(st: &Value, id: &str) -> Option<Value> {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned()
}

async fn dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("services")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    (tmp, data, home)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_minio_user_sees_no_change() {
    let (_tmp, data, home) = dirs().await;
    let root = seed_existing_minio_user(&data, "");
    let config_bytes = std::fs::read(data.join("config.toml")).unwrap();
    let manifest_bytes = std::fs::read(data.join("services").join("manifest.json")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Startup and every read leave config.toml and the manifest alone.
    let st = c.call("status", json!({})).await.unwrap();
    assert!(service(&st, "silo").is_none(), "no SILO in the service list: {st}");
    let minio = service(&st, "minio").unwrap();
    assert_eq!((minio["installed"].clone(), minio["ports"].clone(), minio["state"].clone()), (json!(true), json!([9500, 9555]), json!("stopped")), "{minio}");
    assert_eq!(minio["binary"], json!(root.join(format!("minio{}", std::env::consts::EXE_SUFFIX))), "{minio}");
    let info = c.call("silo.info", json!({})).await.unwrap();
    assert_eq!((info["installed"].clone(), info["replacesMinio"].clone(), info["minioInstalled"].clone()), (json!(false), json!(false), json!(true)), "{info}");
    assert_eq!((info["offeredVersion"].clone(), info["minMacos"].clone()), (json!("20261018000000.0.0"), json!("13")), "{info}");
    assert!(info.get("installedVersion").is_none(), "{info}");
    c.call("ports.get", json!({})).await.unwrap();
    assert_eq!(c.call("silo.settings", json!({})).await.unwrap_err().message, "SILO is not installed.");
    assert_eq!(c.call("silo.saveSettings", json!({ "publicBuckets": ["avatars"] })).await.unwrap_err().message, "SILO is not installed.");
    assert_eq!(c.call("silo.switchToMinio", json!({})).await.unwrap_err().message, "MinIO already serves its own endpoint.");
    // A refused SILO start adds nothing either.
    let r = c.call("services.start", json!({ "id": "silo" })).await.unwrap();
    assert_eq!((r["state"].clone(), r["reason"].clone()), (json!("failed"), json!("silo is not installed yet — install it from the Services page, then start it.")), "{r}");
    assert!(service(&c.call("status", json!({})).await.unwrap(), "silo").is_none());

    // The Linux image has system PHPs: the daemon may append their FastCGI ports, nothing else.
    let now = String::from_utf8(std::fs::read(data.join("config.toml")).unwrap()).unwrap();
    let now = now.split("\n[services.php.isolated_ports]\n").next().unwrap_or_default();
    assert_eq!(now.as_bytes(), config_bytes, "config.toml byte for byte");
    assert!(!String::from_utf8_lossy(&config_bytes).to_lowercase().contains("silo"));
    assert_eq!(std::fs::read(data.join("services").join("manifest.json")).unwrap(), manifest_bytes, "manifest byte for byte");
    assert!(!data.join("services").join("silo").exists(), "no SILO folder");

    // A later settings save elsewhere keeps the MinIO section and adds no SILO.
    c.call("memcached.saveSettings", json!({ "patch": { "memoryMb": 32 } })).await.unwrap_err();
    let after = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(after.starts_with(std::str::from_utf8(&config_bytes).unwrap()) && !after.to_lowercase().contains("silo"), "{after}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_switch_state_is_kept_and_minio_stays_refused() {
    let (_tmp, data, home) = dirs().await;
    let silo = "\n[services.silo]\nenabled = true\nbinary = \"/s/silo\"\ninstalled_version = \"20261018000000.0.0\"\nport = 9500\nconsole_port = 9555\ndata_dir = \"/s/minio-data\"\npublic_buckets = [ \"avatars\" ]\nreplaces_minio = true\n\n[services.silo.standalone]\nport = 9510\nconsole_port = 9511\ndata_dir = \"/s/data\"\n";
    seed_existing_minio_user(&data, silo);
    let before = std::fs::read_to_string(data.join("config.toml")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    let info = c.call("silo.info", json!({})).await.unwrap();
    assert_eq!((info["installed"].clone(), info["installedVersion"].clone(), info["replacesMinio"].clone()), (json!(true), json!("20261018000000.0.0"), json!(true)), "{info}");
    let s = c.call("silo.settings", json!({})).await.unwrap();
    assert_eq!(s, json!({ "port": 9500, "consolePort": 9555, "accessKey": "minioadmin", "secretKey": "minioadmin", "publicBuckets": ["avatars"], "replacesMinio": true }));
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!(service(&st, "silo").unwrap()["ports"], json!([9500, 9555]), "{st}");
    assert_minio_refused(&c).await;
    if info["supported"] == true {
        assert_eq!(c.call("silo.switchToSilo", json!({})).await.unwrap_err().message, "SILO already serves MinIO’s endpoint.");
    }
    // (The Linux image has system PHPs: the daemon may append their FastCGI ports, nothing else.)
    let now = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert_eq!(now.split("\n[services.php.isolated_ports]\n").next().unwrap_or_default(), before, "reads changed nothing");

    // SILO is not running: the list is saved (invalid names and duplicates dropped), no policy calls.
    let r = c.call("silo.saveSettings", json!({ "publicBuckets": ["avatars", "Bad_Name", " logs ", "avatars", "x"] })).await.unwrap();
    assert_eq!(r, json!({ "publicBuckets": ["avatars", "logs"], "applied": [] }));
    let after = std::fs::read_to_string(data.join("config.toml")).unwrap();
    let minio_block = |t: &str| t.split("\n[services.silo]").next().unwrap().to_string();
    assert_eq!(minio_block(&after), minio_block(&before), "MinIO's section untouched");
    assert!(after.contains("replaces_minio = true") && after.contains("[services.silo.standalone]\nport = 9510\nconsole_port = 9511\n"), "{after}");
    assert_eq!(c.call("silo.settings", json!({})).await.unwrap()["publicBuckets"], json!(["avatars", "logs"]));
}

/// MinIO and SILO from the mirror: a bucket made on MinIO survives "Switch to SILO" and
/// "Switch back to MinIO"; the public list follows; MinIO is refused while SILO stands in.
#[cfg(any(target_os = "macos", windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switch_to_silo_and_back_keeps_the_buckets() {
    let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (port, console) = (free(), free());
    let (_tmp, data, home) = dirs().await;
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.minio]\nenabled = true\nport = {port}\nconsole_port = {console}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let buckets = move || tokio::task::spawn_blocking(move || envkit_core::services::silo::list_buckets(port, 40, std::time::Duration::from_millis(250)));

    let r = c.call("services.install", json!({ "id": "minio" })).await.unwrap_or_else(|e| panic!("install minio: {}", e.message));
    assert_eq!(r["service"]["installed"], true, "{r}");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("silo"), "a MinIO install adds no SILO");
    c.call("services.start", json!({ "id": "minio" })).await.unwrap_or_else(|e| panic!("start minio: {}", e.message));
    buckets().await.unwrap().unwrap();
    let made = tokio::task::spawn_blocking(move || envkit_core::services::silo::s3_request(port, "PUT", "photos", "", "")).await.unwrap().unwrap();
    assert!((200..300).contains(&made.0), "{made:?}");
    assert_eq!(c.call("silo.info", json!({})).await.unwrap()["installed"], false);

    let r = c.call("silo.switchToSilo", json!({ "opId": "silo-1" })).await.unwrap();
    assert_eq!((r["ok"].clone(), r["before"].clone(), r["after"].clone()), (json!(true), json!(["photos"]), json!(["photos"])), "{r}");
    assert!(r["progress"].as_array().is_some_and(|p| !p.is_empty()), "{r}");
    let st = c.call("status", json!({})).await.unwrap();
    let (m, s) = (service(&st, "minio").unwrap(), service(&st, "silo").unwrap());
    assert!(m["state"] != "running" && s["state"] == "running" && s["ports"] == json!([port, console]), "{m} {s}");
    let info = c.call("silo.info", json!({})).await.unwrap();
    assert_eq!((info["installed"].clone(), info["installedVersion"].clone(), info["replacesMinio"].clone()), (json!(true), json!("20261018000000.0.0"), json!(true)), "{info}");
    assert_eq!(buckets().await.unwrap().unwrap(), vec!["photos".to_string()], "SILO serves MinIO's data");
    assert_minio_refused(&c).await;
    let cfg = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(cfg.contains("replaces_minio = true") && cfg.contains("[services.silo.standalone]\nport = 9510\nconsole_port = 9511\n"), "{cfg}");
    let saved = c.call("silo.saveSettings", json!({ "publicBuckets": ["photos"] })).await.unwrap();
    assert_eq!(saved["applied"], json!([{ "bucket": "photos", "outcome": "applied" }]), "{saved}");

    let r = c.call("silo.switchToMinio", json!({})).await.unwrap();
    assert_eq!((r["ok"].clone(), r["after"].clone()), (json!(true), json!(["photos"])), "{r}");
    let st = c.call("status", json!({})).await.unwrap();
    let (m, s) = (service(&st, "minio").unwrap(), service(&st, "silo").unwrap());
    assert!(m["state"] == "running" && s["state"] != "running" && s["ports"] == json!([9510, 9511]), "{m} {s}");
    assert_eq!(c.call("silo.settings", json!({})).await.unwrap()["replacesMinio"], false);
    assert_eq!(buckets().await.unwrap().unwrap(), vec!["photos".to_string()]);
    assert_eq!(c.call("silo.switchToMinio", json!({})).await.unwrap_err().message, "MinIO already serves its own endpoint.");
    c.call("services.stop", json!({ "id": "minio" })).await.unwrap();
}
