//! The sleep page's wake listener against a real nginx (Linux), and auto-park
//! (`general.auto_park`) with the real daemon: the projects folder watched, a tombstoned root
//! skipped, a folder a create flow is still making left to the flow, off stops it.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use envkitd::client::Client;
use serde_json::{json, Value};

#[cfg(target_os = "linux")] // only the real-nginx wake round (Linux) needs ports
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn sites(c: &Client) -> Vec<Value> {
    c.call("sites.list", json!({})).await.unwrap().as_array().cloned().unwrap_or_default()
}

fn on_root<'a>(list: &'a [Value], root: &Path) -> Vec<&'a Value> {
    let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    list.iter().filter(|s| s["root"].as_str().is_some_and(|r| Path::new(r) == root || Path::new(r) == real)).collect()
}

async fn wait_until(c: &Client, what: &str, secs: u64, f: impl Fn(&[Value]) -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        let list = sites(c).await;
        if f(&list) {
            return;
        }
        assert!(Instant::now() < until, "{what}: {list:?}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sleep_page_wakes_the_site_through_the_listener() {
    if !Path::new("/usr/sbin/nginx").exists() {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
        eprintln!("SKIP: needs nginx");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site = home.join("Sites/nap");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(site.join("index.html"), "the real site\n").unwrap();
    let (http, https) = (free_port(), free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n")).unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "nap", "root": site })).await.unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "nginx" })).await.unwrap()["state"], "running");
    let ca = data.join("certs/ca.crt");
    assert!(common::get_body(&["curl"], &ca, "nap.test", https, "/").contains("the real site"));
    common::wake_listener_round(&c, &data, "nap", &|h, p| common::get_body(&["curl"], &ca, h, https, p), &|n| common::post_status(&["curl"], &ca, "nap.test", https, n)).await;
    assert!(common::get_body(&["curl"], &ca, "nap.test", https, "/").contains("the real site"));
    // A wake from any other path clears nothing it shouldn't: sleeping again shows the page
    // with the same token (the secret is persisted).
    let token = |page: &str| page.split("\"token\":\"").nth(1).and_then(|r| r.split('"').next()).map(str::to_string);
    c.call("sites.sleep", json!({ "name": "nap" })).await.unwrap();
    let page = common::get_body(&["curl"], &ca, "nap.test", https, "/");
    let wake: Value = serde_json::from_str(&std::fs::read_to_string(data.join("wake.json")).unwrap()).unwrap();
    assert_eq!(token(&page), Some(envkit_core::sites::wake_server::token_with(wake["secret"].as_str().unwrap(), "nap")));
    c.call("sites.wake", json!({ "name": "nap" })).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_park_registers_project_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let projects = data.join("projects");
    for d in [projects.join("pre"), projects.join(".hidden"), home.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(projects.join("notes.txt"), "not a folder").unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    // A slow `git clone` (a create flow mid-scaffold): the folder exists for 3 s before the
    // flow registers it. A shell script, so unix only.
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    #[cfg(unix)]
    {
        let git = bin.join("git");
        std::fs::write(&git, "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'git version 2.43.0'; exit 0; fi\nfor to; do :; done\ncase \" $* \" in *\" clone \"*) mkdir -p \"$to\"; sleep 3; echo '<?php echo 1;' > \"$to/index.php\";; esac\nexit 0\n").unwrap();
        std::fs::set_permissions(&git, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let path = PathBuf::from(std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()))).unwrap());
    let (_d, c) = common::spawn_env(&data, &home, &[("PATH", &path)]).await;

    // Off (the harness's config value): nothing is registered.
    assert_eq!(c.call("settings.general", json!({})).await.unwrap()["auto_park"], false);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(sites(&c).await.is_empty());

    // On: the folders already there are registered (not hidden ones, not files).
    let g = c.call("settings.save", json!({ "patch": { "general": { "auto_park": true } } })).await.unwrap();
    assert_eq!(g["auto_park"], true, "{g}");
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("auto_park = true"));
    wait_until(&c, "the existing folder is parked", 15, |l| on_root(l, &projects.join("pre")).len() == 1).await;
    let list = sites(&c).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(on_root(&list, &projects.join("pre"))[0]["name"], "pre");

    // A new folder appears as a site once it settles.
    std::fs::create_dir_all(projects.join("fresh")).unwrap();
    wait_until(&c, "a new folder is parked", 20, |l| on_root(l, &projects.join("fresh")).len() == 1).await;

    // Removed by the user (the folder stays): tombstoned, never parked again, not by a reload
    // scan either.
    c.call("sites.remove", json!({ "name": "pre" })).await.unwrap();
    let ignored = std::fs::read_to_string(data.join("sites-ignored.json")).unwrap();
    assert!(ignored.contains("pre"), "{ignored}");
    c.call("reloadAll", json!({})).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(on_root(&sites(&c).await, &projects.join("pre")).is_empty());

    // A folder deleted from disk takes its site with it.
    std::fs::remove_dir_all(projects.join("fresh")).unwrap();
    wait_until(&c, "a deleted folder is unparked", 20, |l| on_root(l, &projects.join("fresh")).is_empty()).await;

    // A create flow's folder is the flow's: one site, the flow's, not a second one from the
    // watcher while git was still writing it.
    #[cfg(unix)]
    clone_mid_scaffold(&c, &projects).await;

    // Off stops it.
    c.call("settings.save", json!({ "patch": { "general": { "auto_park": false } } })).await.unwrap();
    std::fs::create_dir_all(projects.join("late")).unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(on_root(&sites(&c).await, &projects.join("late")).is_empty());
    // On again: the scan picks it up.
    c.call("settings.save", json!({ "patch": { "general": { "auto_park": true } } })).await.unwrap();
    wait_until(&c, "turning it on scans", 15, |l| on_root(l, &projects.join("late")).len() == 1).await;
    assert!(on_root(&sites(&c).await, &projects.join("pre")).is_empty(), "still tombstoned");
}

/// The default (2026-12): a brand-new data folder gets `auto_park = false` written at the first
/// start and parks nothing, even with a folder in the projects folder; an install from before
/// (a config.toml without the key) keeps the old implicit "on", written once as `true`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_park_is_off_for_a_new_install_and_kept_for_an_existing_one() {
    let keep = [("ENVKIT_TEST_KEEP_AUTO_PARK", Path::new("1"))];
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("new-data"), tmp.path().join("home"));
    let projects = data.join("projects");
    std::fs::create_dir_all(projects.join("one-page")).unwrap();
    std::fs::write(projects.join("one-page").join("index.html"), "<h1>hi</h1>").unwrap();
    std::fs::create_dir_all(&home).unwrap();
    {
        let (_d, c) = common::spawn_env(&data, &home, &keep).await;
        assert_eq!(c.call("settings.general", json!({})).await.unwrap()["auto_park"], false);
        let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
        assert!(toml.contains("auto_park = false"), "{toml}");
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert!(sites(&c).await.is_empty(), "a new install never parks before the user turns it on");
    }

    let data = tmp.path().join("old-data");
    std::fs::create_dir_all(data.join("projects")).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn_env(&data, &home, &keep).await;
    assert_eq!(c.call("settings.general", json!({})).await.unwrap()["auto_park"], true);
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(toml.contains("auto_park = true"), "{toml}");
}

#[cfg(unix)]
async fn clone_mid_scaffold(c: &Client, projects: &Path) {
    let cloned = c.call("sites.cloneGit", json!({ "url": "https://example.invalid/slow.git", "name": "slow" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    let slow = projects.join("slow");
    assert_eq!(on_root(cloned["sites"].as_array().unwrap(), &slow).len(), 1, "{cloned}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let list = sites(c).await;
    assert_eq!(on_root(&list, &slow).len(), 1, "{list:?}");
    assert_eq!(on_root(&list, &slow)[0]["name"], "slow");
}

/// A daemon on a fresh data folder whose projects folder is `<data>/projects`, auto-park off.
async fn park_round(tmp: &Path) -> (common::Daemon, Client, PathBuf) {
    let (data, home) = (tmp.join("data"), tmp.join("home"));
    let projects = data.join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (d, c) = common::spawn(&data, &home).await;
    (d, c, projects)
}

async fn auto_park(c: &Client, on: bool) {
    c.call("settings.save", json!({ "patch": { "general": { "auto_park": on } } })).await.unwrap();
}

/// A repository somebody else wrote: each of its scripts leaves a file `ran` behind.
fn stranger(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let ran = r#"node -e \"require('fs').writeFileSync('ran','')\""#;
    std::fs::write(dir.join("vite.config.js"), "export default {}").unwrap();
    std::fs::write(dir.join("index.html"), "x").unwrap();
    std::fs::write(dir.join("package.json"), format!(r#"{{"scripts":{{"dev":"{ran}","build":"{ran}","start":"{ran}"}},"dependencies":{{"vite":"^7.0.0"}}}}"#)).unwrap();
}

/// What EnvKit found by itself runs nothing until the user presses Start: a folder that was there
/// before auto-park was turned on (the scan), one that comes later (the watcher), one whose
/// package.json arrives after it was parked (a slow `git clone`), and all of them through
/// "every Node site to production", which builds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parking_a_node_project_starts_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (_d, c, projects) = park_round(tmp.path()).await;
    let (before, later, slow) = (projects.join("before"), projects.join("stranger"), projects.join("slow"));
    stranger(&before);
    auto_park(&c, true).await;
    wait_until(&c, "the scan parked it", 20, |l| on_root(l, &before).len() == 1).await;
    stranger(&later);
    std::fs::create_dir_all(slow.join(".git")).unwrap();
    wait_until(&c, "the watcher parked them", 20, |l| on_root(l, &later).len() == 1 && on_root(l, &slow).len() == 1).await;
    stranger(&slow);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let all = [&before, &later, &slow];
    let nothing_ran = |list: &[Value], when: &str| {
        for dir in all {
            let s = on_root(list, dir)[0];
            assert_eq!((s["notReady"].as_str(), s["command"].as_str(), dir.join("ran").exists()), (Some("start"), None, false), "{when}: {s}");
        }
    };
    nothing_ran(&sites(&c).await, "parked");
    c.call("sites.setAllServeMode", json!({ "mode": "prod" })).await.unwrap();
    nothing_ran(&sites(&c).await, "every Node site to production");
    // Start as the window sends it, with "every Node site to production" still the default: the
    // dev script runs, not a production build that isn't there.
    for dir in all {
        let name = on_root(&sites(&c).await, dir)[0]["name"].clone();
        // The answer may be an error on a computer without Node: the user has said Start all the same.
        let _ = c.call("sites.setDevServerPatch", json!({ "name": name, "patch": { "enabled": true, "mode": "dev" } })).await;
    }
    let list = sites(&c).await;
    assert!(list.iter().all(|s| s["notReady"].is_null() && s["command"].is_string()), "{list:?}");
    if std::process::Command::new(if cfg!(windows) { "npm.cmd" } else { "npm" }).arg("--version").output().is_ok_and(|o| o.status.success()) {
        let until = Instant::now() + Duration::from_secs(60);
        while !all.iter().all(|d| d.join("ran").exists()) && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(all.iter().all(|d| d.join("ran").exists()), "the dev script ran: {list:?}");
    }
}

/// A project folder renamed in the file manager (or by `git clone` into a new name) is the same
/// site: its name, address, note and group stay, and no second site appears.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_renamed_parked_folder_keeps_its_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let (_d, c, projects) = park_round(tmp.path()).await;
    let (shop, moved) = (projects.join("shop"), projects.join("shop-v2"));
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.join("index.html"), "x").unwrap();
    auto_park(&c, true).await;
    wait_until(&c, "parked", 20, |l| on_root(l, &shop).len() == 1).await;
    c.call("sites.setMeta", json!({ "name": "shop", "patch": { "notes": "the till", "group": "clients" } })).await.unwrap();
    std::fs::rename(&shop, &moved).unwrap();
    wait_until(&c, "the site follows its folder", 20, |l| on_root(l, &moved).len() == 1).await;
    // Longer than the wait before a site whose folder is gone is removed.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let list = sites(&c).await;
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!((list[0]["name"].as_str(), list[0]["notes"].as_str(), list[0]["group"].as_str()), (Some("shop"), Some("the till"), Some("clients")), "{list:?}");
    assert_eq!(on_root(&list, &moved).len(), 1, "{list:?}");
}
