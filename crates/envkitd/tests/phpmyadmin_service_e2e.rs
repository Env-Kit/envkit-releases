//! #205: phpMyAdmin is on the Services page as Electron lists it. The real envkitd (fresh data
//! dir and HOME, hosts left alone) lists it as a bundled service with no process (`kind: tool`),
//! installs it through `services.install` (download from EnvKit's mirror, live steps, then turned
//! on as the Databases switch does) and uninstalls it again (its vhost goes). Needs network.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};

fn row(st: &Value) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == "phpmyadmin").cloned().unwrap_or_else(|| panic!("no phpmyadmin row: {st}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn phpmyadmin_is_a_service_that_installs_and_uninstalls() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    // A verified copy of the download for reruns (ENVKIT_DOWNLOAD_CACHE, as the gates use).
    let cache = std::env::temp_dir().join("envkit-rust-download-cache");
    std::fs::create_dir_all(&cache).unwrap();
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DOWNLOAD_CACHE", cache.as_path())]).await;

    let before = row(&c.call("status", json!({})).await.unwrap());
    assert_eq!((before["kind"].clone(), before["installed"].clone(), before["state"].clone()), (json!("tool"), json!(false), json!("stopped")), "{before}");
    let offered = before["installable"].as_str().unwrap_or_else(|| panic!("offered on this OS: {before}")).to_string();

    let r = c.call("services.install", json!({ "id": "phpmyadmin" })).await.unwrap_or_else(|e| panic!("install: {}", e.message));
    let steps = r["progress"].as_array().unwrap();
    assert!(steps.first().is_some_and(|l| l.as_str().unwrap().starts_with("Downloading phpmyadmin")), "{r}");
    assert_eq!(steps.last(), Some(&json!("Installed successfully")), "{r}");
    assert_eq!(r["phpmyadmin"]["enabled"], json!(true), "{r}");
    // Nothing here runs it (no PHP, no web server, no MySQL): turning it on says so, where it
    // used to answer "on" and the page was a 502 or "can't be reached". On
    // Linux PHP and MariaDB are the system's packages, which a test box may have.
    if cfg!(any(windows, target_os = "macos")) {
        let w = r["phpmyadmin"]["warning"].as_str().unwrap_or_else(|| panic!("a warning: {r}"));
        assert!(w.starts_with("phpMyAdmin is on, but phpmyadmin.test won't open until you install PHP (Services → PHP) and Nginx") && w.contains("install one in Services"), "{w}");
        let on = c.call("adminUi.setPhpMyAdmin", json!({ "enabled": true })).await.unwrap();
        assert_eq!(on["warning"], r["phpmyadmin"]["warning"], "every time it is turned on (Open does that too)");
    }

    let st = c.call("status", json!({})).await.unwrap();
    let after = row(&st);
    assert_eq!((after["installed"].clone(), after["version"].clone()), (json!(true), json!(offered)), "{after}");
    let pma = &st["adminUis"]["phpmyadmin"];
    assert!(pma["enabled"] == json!(true) && pma["path"].as_str().is_some_and(|p| !p.is_empty()), "{pma}");
    let ini = std::fs::read_to_string(std::path::Path::new(pma["path"].as_str().unwrap()).join(".user.ini")).unwrap();
    assert!(ini.contains("display_errors = Off"), "its pages print no PHP deprecations: {ini}");
    assert_eq!(c.call("services.installedVersions", json!({ "id": "phpmyadmin" })).await.unwrap(), json!([offered]));

    // Installing again (an update, the same version here) keeps the user's switch: off stays off.
    let path = pma["path"].clone();
    c.call("adminUi.setPhpMyAdmin", json!({ "enabled": false })).await.unwrap();
    let again = c.call("services.install", json!({ "id": "phpmyadmin", "version": offered })).await.unwrap_or_else(|e| panic!("install again: {}", e.message));
    assert_eq!(again["phpmyadmin"]["enabled"], json!(false), "{again}");
    // Making a version active points the vhost at it (and keeps the switch).
    let st = c.call("services.setActive", json!({ "id": "phpmyadmin", "version": offered })).await.unwrap_or_else(|e| panic!("setActive: {}", e.message));
    let pma = &st["adminUis"]["phpmyadmin"];
    assert_eq!((pma["enabled"].clone(), pma["path"].clone()), (json!(false), path), "{pma}");
    c.call("adminUi.setPhpMyAdmin", json!({ "enabled": true })).await.unwrap();

    // Uninstalled: the vhost goes and the switch turns off (never "on" with nothing to serve).
    let st = c.call("services.uninstall", json!({ "id": "phpmyadmin" })).await.unwrap_or_else(|e| panic!("uninstall: {}", e.message));
    assert_eq!(row(&st)["installed"], json!(false), "{st}");
    let pma = &st["adminUis"]["phpmyadmin"];
    assert_eq!((pma["path"].clone(), pma["enabled"].clone()), (json!(""), json!(false)), "{pma}");
    let shell = c.call("databases.shell", json!({})).await.unwrap();
    assert!(!shell.to_string().contains(r#""enabled":true,"hostname":"phpmyadmin.test""#), "{shell}");
}
