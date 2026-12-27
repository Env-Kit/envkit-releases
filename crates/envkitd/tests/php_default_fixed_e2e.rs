//! The Dashboard's Default PHP picker (and the tray's,
//! and PHP → Versions "Make default") were offered on distribution PHP, where the daemon
//! always refuses `php.setDefault`. `php.versions` now says `default_fixed` there, so the
//! window hides those controls.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};

const REFUSED: &str = "Here the newest installed PHP is the default; pin a site to another version instead";

#[tokio::test]
async fn distro_php_reports_a_fixed_default() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, fpm) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("sbin"));
    for d in [&data, &home, &fpm] {
        std::fs::create_dir_all(d).unwrap();
    }
    // Two distribution php-fpm binaries: 8.3 (the newest) is the default.
    std::fs::write(fpm.join("php-fpm8.2"), "").unwrap();
    std::fs::write(fpm.join("php-fpm8.3"), "").unwrap();
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_PHP_FPM_DIR", &fpm)]).await;

    let versions = c.call("php.versions", json!({})).await.unwrap();
    let list = versions.as_array().unwrap();
    assert_eq!(list.len(), 2, "{versions}");
    assert!(list.iter().all(|v| v["default_fixed"] == Value::Bool(true)), "{versions}");
    let err = c.call("php.setDefault", json!({ "version": "8.2" })).await.unwrap_err().message;
    assert_eq!(err, REFUSED);
}

