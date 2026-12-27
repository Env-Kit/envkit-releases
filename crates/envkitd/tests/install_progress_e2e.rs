//! A service install's steps go out live: the real envkitd downloads Mailpit (~8 MB, from
//! EnvKit's mirror on macOS and Windows, its own release on Linux) while a subscribed client
//! watches. Every `progress` event carries the op and the caller's opId, the lines come in
//! Electron's InstallProgress order (download 0–70 %, extract 72, configure 92, done 100), arrive
//! on the connection before the answer, and are the answer's `progress` too. Needs network.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_install_streams_its_steps_before_the_answer() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let (smtp, ui) = (common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mailpit]\nport = {smtp}\nui_port = {ui}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let version = c.call("status", json!({})).await.unwrap()["services"].as_array().unwrap().iter().find(|s| s["id"] == "mailpit").unwrap()["installable"].as_str().unwrap().to_string();

    // One connection for the call and the events: what is already in `rx` when the answer is
    // back was written before it.
    let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
    let ev = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap();
    ev.subscribe().await.unwrap();
    let r = ev.call("services.install", json!({ "id": "mailpit", "opId": "inst-1" })).await.unwrap_or_else(|e| panic!("install: {}", e.message));
    let mut live: Vec<(String, Option<f64>)> = vec![];
    while let Ok(e) = rx.try_recv() {
        if e["type"] == "progress" && e["data"]["opId"] == "inst-1" {
            assert_eq!(e["data"]["op"], "services.install", "{e}");
            live.push((e["data"]["message"].as_str().unwrap().to_string(), e["data"]["percent"].as_f64()));
        }
    }
    assert_eq!(r["service"]["installed"], true, "{r}");
    let lines: Vec<&str> = r["progress"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
    assert_eq!(lines.first().copied(), Some(format!("Downloading mailpit {version}…").as_str()), "{r}");
    assert_eq!(&lines[lines.len() - 3..], ["Extracting archive…", "Configuring…", "Installed successfully"], "{r}");
    let cached = std::env::var_os("ENVKIT_DOWNLOAD_CACHE").is_some_and(|v| !v.is_empty());
    let ticks = lines.iter().filter(|l| l.starts_with("Downloading… ")).count();
    assert!(cached || ticks > 1, "a real download reports its bytes: {lines:?}");

    // Every line went out live before the answer, in the answer's order.
    let live_lines: Vec<&str> = live.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(live_lines, lines);
    let pcts: Vec<f64> = live.iter().map(|(_, p)| p.expect("each install line has a percent")).collect();
    assert_eq!(pcts.first(), Some(&0.0));
    assert!(pcts.windows(2).all(|w| w[0] <= w[1]) && pcts.last() == Some(&100.0), "the percent never goes back and ends at 100: {pcts:?}");
    assert!(live.iter().any(|(m, p)| m == "Extracting archive…" && *p == Some(72.0)), "{live:?}");
    assert!(live.iter().filter(|(m, _)| m.starts_with("Downloading… ")).all(|(_, p)| p.unwrap() <= 70.0), "{live:?}");

    // Again: the version is there, nothing is downloaded.
    let again = ev.call("services.install", json!({ "id": "mailpit", "opId": "inst-2" })).await.unwrap();
    assert_eq!(again["progress"], json!(["Already installed", "Configuring…", "Installed successfully"]), "{again}");
    // Without an opId the lines still come back, and go out with a null opId (another
    // connection's op: its events reach this subscriber on their own schedule).
    let plain = c.call("services.install", json!({ "id": "mailpit" })).await.unwrap();
    assert_eq!(plain["progress"], again["progress"]);
    let mut nulls = vec![];
    while nulls.len() < 3 {
        let e = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv()).await.expect("the plain call's lines arrive").unwrap();
        if e["type"] == "progress" && e["data"]["op"] == "services.install" && e["data"]["opId"] == Value::Null {
            nulls.push(e["data"]["message"].clone());
        }
    }
    assert_eq!(json!(nulls), plain["progress"]);

    c.call("services.uninstall", json!({ "id": "mailpit" })).await.unwrap();
}
