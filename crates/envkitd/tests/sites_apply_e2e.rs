//! What an apply must never do to a site, through the real daemon on every OS with no real web
//! server: a config the web server refuses is rolled back (envkit-testsvc
//! plays a Caddy that refuses marked Caddyfiles), names that can only collide are refused up
//! front, and a hand-edited Custom config vhost is never deleted.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn site(list: &Value, name: &str) -> Value {
    list.as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap_or_else(|| panic!("no site {name} in {list}"))
}

fn stored(data: &Path, name: &str) -> Value {
    let all: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    site(&all, name)
}

fn mkdir(p: PathBuf) -> PathBuf {
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// #21: a Caddyfile that Caddy refuses, in `caddy validate` before anything is touched or on
/// the reload itself, puts the saved config and the rendered files back and reloads them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_config_caddy_refuses_is_rolled_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let sites = mkdir(home.join("Sites"));
    let (http, https) = (common::free_port(), common::free_port());
    let caddy_dir = mkdir(data.join("services").join("caddy").join("9.9.9"));
    std::fs::copy(common::testsvc(), caddy_dir.join(format!("caddy{}", std::env::consts::EXE_SUFFIX))).unwrap();
    // phpMyAdmin as an install folder with an index.php: enough for its vhost and its settings.
    let pma_dir = mkdir(data.join("services").join("phpmyadmin").join("5.2.1"));
    std::fs::write(pma_dir.join("index.php"), "<?php\n").unwrap();
    std::fs::write(data.join("services").join("manifest.json"), json!({ "caddy": { "version": "9.9.9", "path": caddy_dir }, "phpmyadmin": { "version": "5.2.1", "path": pma_dir } }).to_string()).unwrap();
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\nweb_server = \"caddy\"\n[services.caddy]\nport = {http}\nssl_port = {https}\n[services.nginx]\nport = {}\nssl_port = {}\n[services.phpmyadmin]\nenabled = true\npath = '{}'\n",
            common::free_port(),
            common::free_port(),
            pma_dir.display()
        ),
    )
    .unwrap();
    common::auto_park_off(&data);
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": mkdir(sites.join("shop")) })).await.unwrap();
    let caddyfile = || std::fs::read_to_string(data.join("conf").join("caddy").join("Caddyfile")).unwrap();
    let reloads = || std::fs::read_to_string(data.join("conf").join("caddy").join("fake-caddy.log")).unwrap_or_default();
    assert!(caddyfile().contains("shop.test"), "{}", caddyfile());

    // Caddy is stopped: nothing reloads, so only `caddy validate` can catch it (before, the
    // alias was saved and the next start failed).
    let e = c.call("sites.setDomain", json!({ "name": "shop", "aliases": ["validate-refused.test"] })).await.unwrap_err();
    assert_eq!(e.message, "Caddy refused the new config: adapting config using caddyfile: ambiguous site definition: https://validate-refused.test");
    assert_eq!(stored(&data, "shop").get("aliases").cloned().unwrap_or(json!([])), json!([]), "not saved");
    assert!(!caddyfile().contains("validate-refused"), "the previous Caddyfile is back: {}", caddyfile());
    let e = c.call("sites.add", json!({ "name": "validate-refused", "root": mkdir(sites.join("validate-refused")) })).await.unwrap_err();
    assert!(e.message.starts_with("site validate-refused was not added: Caddy refused the new config:"), "{}", e.message);
    assert!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().all(|s| s["name"] != "validate-refused"));
    assert!(!caddyfile().contains("validate-refused"));

    // Caddy runs: the test passes, the reload is refused. The config goes back, the previous
    // Caddyfile is rendered and reloaded, and Caddy stays up.
    assert_eq!(c.call("services.start", json!({ "id": "caddy" })).await.unwrap()["state"], "running");
    c.call("sites.setDomain", json!({ "name": "shop", "aliases": ["www.shop.test"] })).await.unwrap();
    assert_eq!(reloads(), "reload ok\n");
    let e = c.call("sites.setDomain", json!({ "name": "shop", "aliases": ["www.shop.test", "reload-refused.test"] })).await.unwrap_err();
    assert!(e.message.starts_with("Caddy refused the new config: sending configuration to instance:"), "{}", e.message);
    assert_eq!(stored(&data, "shop")["aliases"], json!(["www.shop.test"]), "the aliases from before");
    assert!(caddyfile().contains("www.shop.test") && !caddyfile().contains("reload-refused"), "{}", caddyfile());
    assert_eq!(reloads(), "reload ok\nreload refused\nreload ok\n", "the previous Caddyfile was reloaded");
    let e = c.call("sites.add", json!({ "name": "reload-refused", "root": mkdir(sites.join("reload-refused")) })).await.unwrap_err();
    assert!(e.message.starts_with("site reload-refused was not added: Caddy refused the new config:"), "{}", e.message);
    assert!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().all(|s| s["name"] != "reload-refused"));
    assert!(!caddyfile().contains("reload-refused"));
    let st = c.call("status", json!({})).await.unwrap();
    assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "caddy" && s["state"] == "running"), "{st}");
    // Later applies work: the refused config left nothing behind.
    c.call("sites.setDomain", json!({ "name": "shop", "aliases": ["fine.test"] })).await.unwrap();
    assert!(caddyfile().contains("fine.test"));

    // phpMyAdmin's hostname goes into every web server's config as written: only a hostname,
    // never one that is taken, and a refused one is rolled back like a site's.
    let pma_host = || async { c.call("phpmyadmin.settings", json!({})).await.unwrap()["hostname"].clone() };
    assert_eq!(pma_host().await, "phpmyadmin.test");
    for (bad, want) in [
        ("pma.test; include /etc/passwd", "Invalid hostname: pma.test; include /etc/passwd"),
        ("pma.test\n}", "Invalid hostname: pma.test\n}"),
        ("Shop.test", "Hostname shop.test is already used by site \"shop\""),
        ("fine.test", "Hostname fine.test is already used by site \"shop\""),
        ("localhost", "localhost always means this computer. Pick another hostname."),
    ] {
        let e = c.call("phpmyadmin.saveSettings", json!({ "patch": { "hostname": bad } })).await.unwrap_err();
        assert!(e.message.starts_with(want), "{}", e.message);
    }
    let e = c.call("phpmyadmin.saveSettings", json!({ "patch": { "hostname": "reload-refused.test" } })).await.unwrap_err();
    assert!(e.message.starts_with("Caddy refused the new config:"), "{}", e.message);
    assert_eq!(pma_host().await, "phpmyadmin.test", "the hostname from before");
    assert!(caddyfile().contains("phpmyadmin.test") && !caddyfile().contains("reload-refused"), "{}", caddyfile());
    assert_eq!(c.call("phpmyadmin.saveSettings", json!({ "patch": { "hostname": "DB.test" } })).await.unwrap()["hostname"], "db.test");
    assert!(caddyfile().contains("db.test") && !caddyfile().contains("phpmyadmin.test"), "{}", caddyfile());
    // And the other way round: a site can't take the address phpMyAdmin is served on.
    let e = c.call("sites.setDomain", json!({ "name": "shop", "aliases": ["db.test"] })).await.unwrap_err();
    assert_eq!(e.message, "db.test is phpMyAdmin's address. Pick another hostname.");

    // Custom config under Caddy: the site's own custom/shop.caddy, seeded and imported.
    c.call("sites.setCustomConfig", json!({ "name": "shop", "enabled": true })).await.unwrap_or_else(|e| panic!("setCustomConfig: {}", e.message));
    assert_eq!(stored(&data, "shop")["custom_config"], json!(true));
    let own = std::fs::read_to_string(data.join("conf").join("caddy").join("custom").join("shop.caddy")).unwrap();
    assert!(own.starts_with("# EnvKit — user-owned Caddy vhost.") && own.contains("(envkit_site_shop) {"), "{own}");
    assert!(!caddyfile().contains("(envkit_site_shop) {") && caddyfile().contains("*.caddy\""), "{}", caddyfile());
    c.call("sites.setCustomConfig", json!({ "name": "shop", "enabled": false })).await.unwrap();
    assert!(caddyfile().contains("(envkit_site_shop) {"));
}

/// #21 and the lower findings: hostnames that can only collide are refused before anything is
/// saved, compared without case; `_` names are EnvKit's own; a folder nginx can't name is
/// refused before the site's processes stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn colliding_names_are_refused_up_front() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let sites = mkdir(home.join("Sites"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    common::auto_park_off(&data);
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": mkdir(sites.join("shop")) })).await.unwrap();
    c.call("sites.add", json!({ "name": "App", "root": mkdir(sites.join("App")) })).await.unwrap();

    for (domain, aliases) in [(Some("localhost"), vec![]), (Some("127.0.0.1"), vec![]), (None, vec!["LocalHost"]), (None, vec!["www.shop.test", "ip6-localhost"])] {
        let e = c.call("sites.setDomain", json!({ "name": "shop", "domain": domain, "aliases": aliases })).await.unwrap_err();
        assert!(e.message.ends_with("always means this computer. Pick another hostname."), "{domain:?} {aliases:?}: {}", e.message);
    }
    // App's hostname is app.test, whatever the case of the name or of the alias asked for.
    assert_eq!(site(&c.call("sites.list", json!({})).await.unwrap(), "App")["hostname"], "app.test");
    for alias in ["app.test", "APP.Test"] {
        let e = c.call("sites.setDomain", json!({ "name": "shop", "aliases": [alias] })).await.unwrap_err();
        assert_eq!(e.message, "Hostname app.test is already used by site \"App\"");
    }
    let e = c.call("sites.createProxy", json!({ "name": "api", "port": 5173, "domain": "App.test" })).await.unwrap_err();
    assert_eq!(e.message, "Hostname app.test is already used by site \"App\"");
    let e = c.call("sites.createProxy", json!({ "name": "api", "port": 5173, "domain": "localhost" })).await.unwrap_err();
    assert_eq!(e.message, "localhost always means this computer. Pick another hostname.");
    assert_eq!(stored(&data, "shop").get("aliases").cloned().unwrap_or(json!([])), json!([]), "nothing was saved");
    assert_eq!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().len(), 2);

    // `_localhost`, `_share-fallback`, `_phpmyadmin` are EnvKit's own certificate and log names.
    for name in ["_localhost", "_share-fallback", "_x"] {
        let e = c.call("sites.add", json!({ "name": name, "root": mkdir(sites.join(name)) })).await.unwrap_err();
        assert!(e.message.contains(name), "{name}: {}", e.message);
    }
    assert_eq!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().len(), 2);

    // A folder nginx can't take as a path is refused, and the site stays where it was.
    let bad = mkdir(sites.join("with$dollar"));
    let before = stored(&data, "shop")["root"].clone();
    let e = c.call("sites.setRoot", json!({ "name": "shop", "root": bad })).await.unwrap_err();
    assert!(e.message.contains("with$dollar"), "{}", e.message);
    assert_eq!(stored(&data, "shop")["root"], before);
}

/// #23: a Custom config vhost is the user's file. Disabling the site (or switching Custom
/// config off, or removing the site) takes it out of nginx's include without deleting an
/// edited one, and files that belong to no site are left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hand_edited_custom_vhost_is_never_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let sites = mkdir(home.join("Sites"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    common::auto_park_off(&data);
    let (_d, c) = common::spawn(&data, &home).await;
    for name in ["shop", "blog"] {
        c.call("sites.add", json!({ "name": name, "root": mkdir(sites.join(name)) })).await.unwrap();
        c.call("sites.setCustomConfig", json!({ "name": name, "enabled": true })).await.unwrap();
    }
    let custom = data.join("conf").join("nginx").join("custom");
    let read = |f: &str| std::fs::read_to_string(custom.join(f)).ok();
    let seed = read("shop.conf").unwrap();
    assert!(seed.starts_with("# EnvKit — user-owned nginx vhost."), "{seed}");
    // The user's own extra vhost, and an edit to shop's.
    std::fs::write(custom.join("extra.conf"), "# mine\n").unwrap();
    let edited = format!("{seed}# my change\n");
    std::fs::write(custom.join("shop.conf"), &edited).unwrap();

    // Disabled: both leave the include (`*.conf`). The edited file is parked, the untouched
    // seed (blog's) is simply removed; the user's own file stays.
    for name in ["shop", "blog"] {
        c.call("sites.setEnabled", json!({ "name": name, "enabled": false })).await.unwrap();
    }
    assert_eq!((read("shop.conf"), read("shop.conf.disabled")), (None, Some(edited.clone())));
    assert_eq!((read("blog.conf"), read("blog.conf.disabled")), (None, None));
    assert_eq!(read("extra.conf").as_deref(), Some("# mine\n"));
    // Enabled again: the edit is back, blog is seeded anew.
    for name in ["shop", "blog"] {
        c.call("sites.setEnabled", json!({ "name": name, "enabled": true })).await.unwrap();
    }
    assert_eq!((read("shop.conf"), read("shop.conf.disabled")), (Some(edited.clone()), None));
    assert!(read("blog.conf").unwrap().starts_with("# EnvKit — user-owned nginx vhost."));

    // Custom config off: the generated vhost takes over, the edit is kept beside it; on again
    // it comes back instead of a fresh seed overwriting it.
    c.call("sites.setCustomConfig", json!({ "name": "shop", "enabled": false })).await.unwrap();
    assert_eq!((read("shop.conf"), read("shop.conf.disabled")), (None, Some(edited.clone())));
    c.call("sites.setCustomConfig", json!({ "name": "shop", "enabled": true })).await.unwrap();
    assert_eq!((read("shop.conf"), read("shop.conf.disabled")), (Some(edited.clone()), None));

    // Removed: the same. A later apply never touches the parked file or the user's own.
    c.call("sites.remove", json!({ "name": "shop" })).await.unwrap();
    c.call("sites.remove", json!({ "name": "blog" })).await.unwrap();
    c.call("sites.add", json!({ "name": "other", "root": mkdir(sites.join("other")) })).await.unwrap();
    assert_eq!((read("shop.conf"), read("shop.conf.disabled")), (None, Some(edited)));
    assert_eq!((read("blog.conf"), read("blog.conf.disabled")), (None, None));
    assert_eq!(read("extra.conf").as_deref(), Some("# mine\n"));
}
