//! Stop install and Refresh versions on a service's page (Electron's services:cancelInstall and
//! services:refresh, engine-bridge.ts). The real envkitd starts downloading Node.js (in the
//! catalog on Linux, macOS and Windows, tens of MB) with an EMPTY download cache, a subscribed
//! client sees the first "Downloading…" tick and stops the install: the install fails with
//! Electron's `<id> install cancelled`, tries no other source, and leaves no version folder, no
//! temp folder and no manifest record. Needs network.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_install_ends_a_download_and_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, cache) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("dlcache"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    // An empty download cache: the archive really downloads, so there is something to stop.
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", cache.as_path())]).await;

    // Nothing installing: Electron answers true all the same.
    assert_eq!(c.call("services.cancelInstall", json!({ "id": "nodejs" })).await.unwrap(), json!(true));

    let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
    let ev = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap();
    ev.subscribe().await.unwrap();
    let install = tokio::spawn(async move { ev.call("services.install", json!({ "id": "nodejs", "opId": "node-1" })).await });
    let mut lines = vec![];
    loop {
        let e = tokio::time::timeout(std::time::Duration::from_secs(120), rx.recv()).await.expect("the download reports its bytes").unwrap();
        if e["type"] == "progress" && e["data"]["opId"] == "node-1" {
            let m = e["data"]["message"].as_str().unwrap().to_string();
            lines.push(m.clone());
            if m.starts_with("Downloading… ") {
                break;
            }
        }
    }
    assert_eq!(c.call("services.cancelInstall", json!({ "id": "nodejs" })).await.unwrap(), json!(true));
    let err = tokio::time::timeout(std::time::Duration::from_secs(60), install).await.expect("the install stops").unwrap().expect_err("a stopped install fails");
    assert_eq!(err.message, "nodejs install cancelled", "{lines:?}");
    while let Ok(e) = rx.try_recv() {
        if e["type"] == "progress" && e["data"]["opId"] == "node-1" {
            lines.push(e["data"]["message"].as_str().unwrap().to_string());
        }
    }
    assert!(!lines.iter().any(|l| l.contains("(source ") || l.starts_with("Extracting") || l.starts_with("Configuring")), "no other source, no extract: {lines:?}");

    let dir = data.join("services").join("nodejs");
    let left: Vec<_> = std::fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "nothing is left in {}: {left:?}", dir.display());
    let manifest = std::fs::read_to_string(data.join("services").join("manifest.json")).unwrap_or_default();
    assert!(!manifest.contains("\"nodejs\""), "{manifest}");
    // The partial download is not kept in the cache.
    assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);

    // Node.js reads as not installed, and no version folder is reported.
    assert_eq!(c.call("services.installedVersions", json!({ "id": "nodejs" })).await.unwrap(), json!([]));
    let info = c.call("services.versionInfo", json!({ "id": "nodejs", "version": "1.0.0" })).await.unwrap();
    assert_eq!(info, json!({ "version": "1.0.0", "installed": false, "active": false, "path": "" }));

    // A service the system's packages provide (Linux) has its one version, with its binary's
    // folder; an id that is no service has none.
    if cfg!(target_os = "linux") && std::path::Path::new("/usr/sbin/nginx").exists() {
        let v = c.call("services.installedVersions", json!({ "id": "nginx" })).await.unwrap();
        let ver = v.as_array().and_then(|a| a.first()).and_then(|x| x.as_str()).expect("nginx's version").to_string();
        let info = c.call("services.versionInfo", json!({ "id": "nginx", "version": ver })).await.unwrap();
        // `envkit ports enable-low` was run on this computer: nginx is EnvKit's own copy.
        let low = "/usr/local/lib/envkit/bin";
        let dir = if std::path::Path::new(low).join("nginx").exists() { low } else { "/usr/sbin" };
        assert_eq!((info["installed"].clone(), info["active"].clone(), info["path"].clone()), (json!(true), json!(true), json!(dir)), "{info}");
    }
    assert_eq!(c.call("services.installedVersions", json!({ "id": "git" })).await.unwrap(), json!([]));

    // Refresh versions answers the services, as status lists them.
    let services = c.call("services.refresh", json!({})).await.unwrap();
    let status = c.call("status", json!({})).await.unwrap();
    let ids = |v: &serde_json::Value| v.as_array().unwrap().iter().map(|s| s["id"].clone()).collect::<Vec<_>>();
    assert!(!ids(&services).is_empty());
    assert_eq!(ids(&services), ids(&status["services"]));
}
