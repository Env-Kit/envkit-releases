//! Hidden sites/services and the Sites order against the real daemon: settings.save writes
//! `[general] hidden_sites`, `hidden_services`, `sites_sort` and `sites_order` losslessly (an empty list or the
//! default order removes the key, the file returns byte for byte), refuses malformed values,
//! drops a removed site from hidden_sites, and stamps `added_at` on a new site (Electron's
//! src/engine/view-prefs.ts and sites-registry.ts addRegisteredSite). With ENVKIT_PARITY_OUT set,
//! the written data dir is copied there, to be read with Electron's parser.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use serde_json::{json, Value};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hidden_lists_and_sites_sort() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    // A hand-written comment and an unknown key must survive every save.
    let original = "[general]\ntld = \"test\"\nmanage_hosts = false\n# keep me\nfuture_key = \"x\"\n";
    std::fs::write(data.join("config.toml"), original).unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    let toml = || std::fs::read_to_string(data.join("config.toml")).unwrap();
    for name in ["blog", "shop"] {
        let root = home.join("Sites").join(name);
        std::fs::create_dir_all(&root).unwrap();
        c.call("sites.add", json!({ "name": name, "root": root })).await.unwrap();
    }
    let baseline = toml();

    // added_at: on disk and in the list, an ISO time.
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    for s in on_disk.as_array().unwrap() {
        let at = s["added_at"].as_str().unwrap_or_default();
        assert!(at.len() == 24 && at.ends_with('Z') && at.contains('T'), "{s}");
    }
    let list = c.call("sites.list", json!({})).await.unwrap();
    assert!(list.as_array().unwrap().iter().all(|s| s["added_at"].is_string()), "{list}");

    // Save: clean lists, the order, the other keys untouched.
    let g = c
        .call("settings.save", json!({ "patch": { "general": { "hidden_sites": ["blog", " blog", "shop"], "hidden_services": ["redis"], "sites_sort": "custom", "sites_order": ["shop", "blog", " shop"] } } }))
        .await
        .unwrap();
    assert_eq!((g["hidden_sites"].clone(), g["hidden_services"].clone(), g["sites_sort"].clone(), g["sites_order"].clone()), (json!(["blog", "shop"]), json!(["redis"]), json!("custom"), json!(["shop", "blog"])), "{g}");
    let t = toml();
    assert!(t.contains("hidden_sites = [\"blog\", \"shop\"]") && t.contains("hidden_services = [\"redis\"]") && t.contains("sites_sort = \"custom\"") && t.contains("sites_order = [\"shop\", \"blog\"]"), "{t}");
    assert!(t.contains("# keep me") && t.contains("future_key = \"x\""), "{t}");
    let general = c.call("settings.general", json!({})).await.unwrap();
    assert_eq!(general["hidden_sites"], json!(["blog", "shop"]), "{general}");

    // Refusals change nothing.
    for bad in [json!({ "sites_sort": "size" }), json!({ "hidden_sites": "blog" }), json!({ "hidden_services": ["ok", 3] }), json!({ "sites_order": "shop" })] {
        assert!(c.call("settings.save", json!({ "patch": { "general": bad } })).await.is_err(), "{bad}");
    }
    assert_eq!(toml(), t, "a refused save leaves the file alone");

    // To be read with Electron's own parser.
    if let Ok(out) = std::env::var("ENVKIT_PARITY_OUT") {
        let to = std::path::Path::new(&out).join("view-prefs");
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(data.join("config.toml"), to.join("config.toml")).unwrap();
        std::fs::copy(data.join("sites.json"), to.join("sites.json")).unwrap();
    }

    // Removing a site drops it from hidden_sites and the Custom order; the keys go with the last name.
    c.call("sites.remove", json!({ "name": "blog" })).await.unwrap();
    assert!(toml().contains("hidden_sites = [\"shop\"]") && toml().contains("sites_order = [\"shop\"]"), "{}", toml());
    c.call("sites.remove", json!({ "name": "shop" })).await.unwrap();
    assert!(!toml().contains("hidden_sites") && !toml().contains("sites_order"), "{}", toml());

    // Emptied lists and the default order leave the file as it was.
    c.call("settings.save", json!({ "patch": { "general": { "hidden_services": [], "sites_sort": "name" } } })).await.unwrap();
    let t = toml();
    assert!(!t.contains("hidden_services") && !t.contains("sites_sort"), "{t}");
    let unchanged: Vec<&str> = baseline.lines().collect();
    assert_eq!(t.lines().filter(|l| unchanged.contains(l)).count(), t.lines().count(), "only the view keys came and went: {t}");
}
