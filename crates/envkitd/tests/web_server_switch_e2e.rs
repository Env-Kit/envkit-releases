//! Switching the web server to one that can't start (its port is another program's), through the
//! real envkitd on a fresh data dir. Caddy and FrankenPHP are envkit-testsvc planted as their
//! binaries (`fake_caddy`), so nothing is downloaded and nothing real runs. In 1.0.14 the old
//! server stayed stopped with the new one selected: every site was down.
#![cfg(any(target_os = "macos", windows))] // FrankenPHP is not on Linux
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn plant(data: &Path, id: &str) -> PathBuf {
    let root = data.join("services").join(id).join("9.9.9");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::copy(common::testsvc(), root.join(format!("{id}{}", std::env::consts::EXE_SUFFIX))).unwrap();
    root
}

fn state(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_web_server_that_does_not_start_gives_way_to_the_previous_one() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&home).unwrap();
    let (caddy, franken) = (plant(&data, "caddy"), plant(&data, "frankenphp"));
    std::fs::write(data.join("services").join("manifest.json"), json!({ "caddy": { "version": "9.9.9", "path": caddy }, "frankenphp": { "version": "9.9.9", "path": franken } }).to_string()).unwrap();
    let caddy_http = common::free_port();
    // Another program on FrankenPHP's port: its config is fine, its start is not.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\nweb_server = \"caddy\"\n[services.caddy]\nport = {caddy_http}\nssl_port = {}\n[services.frankenphp]\nport = {taken_port}\nssl_port = {}\n[services.nginx]\nport = {}\nssl_port = {}\n",
            common::free_port(),
            common::free_port(),
            common::free_port(),
            common::free_port()
        ),
    )
    .unwrap();
    common::auto_park_off(&data);
    let (_daemon, c) = common::spawn(&data, &home).await;
    let status = || async { c.call("status", json!({})).await.unwrap() };
    let answers = || std::net::TcpStream::connect(("127.0.0.1", caddy_http)).is_ok();
    assert_eq!(c.call("services.start", json!({ "id": "caddy" })).await.unwrap()["state"], "running");

    let e = c.call("services.setWebServer", json!({ "server": "frankenphp" })).await.unwrap_err();
    let st = status().await;
    assert_eq!((st["webServer"].clone(), state(&st, "caddy"), state(&st, "frankenphp")), (json!("caddy"), json!("running"), json!("stopped")), "{}", e.message);
    assert!(answers(), "Caddy answers again");
    assert!(e.message.starts_with("FrankenPHP didn't start, so the web server stays Caddy: ") && e.message.contains(&taken_port.to_string()), "{}", e.message);
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("web_server = \"caddy\""));

    // Going back fails too: the message has both reasons.
    std::fs::write(caddy.join("fail-run"), "").unwrap();
    let e = c.call("services.setWebServer", json!({ "server": "frankenphp" })).await.unwrap_err();
    assert!(e.message.starts_with("FrankenPHP didn't start: ") && e.message.contains(&taken_port.to_string()), "{}", e.message);
    assert!(e.message.contains("going back to Caddy failed too"), "{}", e.message);
    assert_eq!(status().await["webServer"], "caddy");
    std::fs::remove_file(caddy.join("fail-run")).unwrap();

    // Nothing ran before: a switch starts nothing, so there is nothing to go back from.
    c.call("services.stop", json!({ "id": "caddy" })).await.unwrap();
    c.call("services.setWebServer", json!({ "server": "frankenphp" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    let st = status().await;
    assert_eq!((st["webServer"].clone(), state(&st, "caddy"), state(&st, "frankenphp")), (json!("frankenphp"), json!("stopped"), json!("stopped")));
    assert!(!answers());
}
