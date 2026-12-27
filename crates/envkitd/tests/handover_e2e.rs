//! The hand-over snapshot through the real envkitd (envkit-core handover.rs): before the window
//! stops everything for an update's installer, the switch back or restart as user, the daemon
//! writes down what runs (`handover.snapshot`, `<data>/run/restore-after-handover.json`); after a
//! hand-over that failed, the daemon started again starts exactly that (`handover.restore`),
//! once. A normal launch (`launch.autostart`) discards a snapshot nobody asked for.
//!
//! Here on a fresh data dir with nothing installed (every OS): the file's life. With real
//! services, across two daemons: launch_e2e.rs (the dev container).
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_snapshot_file_is_written_used_once_and_discarded_by_a_launch() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    let file = data.join("run").join("restore-after-handover.json");

    let (d1, c) = common::spawn(&data, &home).await;
    assert!(!file.exists());
    // Nothing runs: an empty snapshot is still one.
    assert_eq!(c.call("handover.snapshot", json!({})).await.unwrap(), json!({ "units": [] }));
    let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!((on_disk["v"].clone(), on_disk["units"].clone()), (json!(1), json!([])), "{on_disk}");

    // The hand-over: the daemon stops; the file stays for the daemon started after a failure.
    c.call("daemon.stop", json!({})).await.unwrap();
    let dd = envkit_core::DataDir::new(&data);
    assert!(envkitd::instance::wait_gone(&dd, std::time::Duration::from_secs(60)).await);
    drop((c, d1));
    assert!(file.is_file(), "the snapshot outlives the daemon that wrote it");

    let (_d2, c) = common::spawn(&data, &home).await;
    let r = c.call("handover.restore", json!({})).await.unwrap();
    assert_eq!(r, json!({ "ran": true, "snapshot": true, "units": [], "started": [] }));
    assert!(!file.exists(), "used once");
    // It was this daemon's launch start: a window that asks for one afterwards changes nothing.
    assert_eq!(c.call("launch.autostart", json!({})).await.unwrap()["ran"], json!(false));
    // No snapshot: the launch start instead (here it already ran).
    let again = c.call("handover.restore", json!({})).await.unwrap();
    assert_eq!((again["snapshot"].clone(), again["ran"].clone()), (json!(false), json!(false)), "{again}");

    // A hand-over that worked never asks: the next daemon's normal launch discards the file.
    c.call("handover.snapshot", json!({})).await.unwrap();
    assert!(file.is_file());
    c.call("daemon.stop", json!({})).await.unwrap();
    assert!(envkitd::instance::wait_gone(&dd, std::time::Duration::from_secs(60)).await);
    drop((c, _d2));
    let (_d3, c) = common::spawn(&data, &home).await;
    assert_eq!(c.call("launch.autostart", json!({})).await.unwrap()["ran"], json!(true));
    assert!(!file.exists(), "discarded by the launch");
}
