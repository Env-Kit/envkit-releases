//! #234 end to end on Windows with real binaries: nginx stays the active web server on its
//! ports while Apache, turned on with "Also run on its own ports", serves the same PHP site
//! with the same `.test` certificate on its own pair. Start all / Stop all take it along,
//! Settings → Ports refuses a clash, turning it off stops only Apache, and making Apache the
//! web server moves it onto nginx's ports. A fresh data dir; nothing of the real app is touched.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::time::{Duration, Instant};

use serde_json::{json, Value};

const CURL: &[&str] = &["curl.exe", "--ssl-no-revoke"];

fn eventually(f: &dyn Fn() -> String, want: &str) -> String {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let got = f();
        if got.starts_with(want) || Instant::now() > until {
            return got;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn state(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nginx_active_and_apache_on_its_own_ports_serve_the_same_site() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site = tmp.path().join("Sites").join("shop");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(site.join("index.php"), "<?php echo 'shop ' . $_SERVER['SERVER_SOFTWARE'] . ' port=' . $_SERVER['SERVER_PORT'] . ' https=' . ($_SERVER['HTTPS'] ?? 'off');").unwrap();
    let (http, https, fpm) = (common::free_port(), common::free_port(), common::free_port());
    // Every web server has the same ports, as on a fresh install (all 80/443 there).
    let text = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\nweb_server = \"nginx\"\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.apache]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n"
    );
    std::fs::write(data.join("config.toml"), &text).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    for (id, version) in [("nginx", None), ("php", None), ("apache", Some("2.4.68"))] {
        let t = Instant::now();
        let mut p = json!({ "id": id });
        if let Some(v) = version {
            p["version"] = json!(v);
        }
        c.call("services.install", p).await.unwrap_or_else(|e| panic!("install {id}: {}", e.message));
        eprintln!("installed {id} in {:.1}s", t.elapsed().as_secs_f32());
    }
    c.call("sites.add", json!({ "name": "shop", "root": site })).await.unwrap();
    for id in ["php", "nginx"] {
        assert_eq!(c.call("services.start", json!({ "id": id })).await.unwrap()["state"], "running", "{id}");
    }
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), st["extraWebServers"].clone(), state(&st, "apache")), (json!("nginx"), json!([]), json!("stopped")), "{st}");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("extra_web_servers"), "nothing turned on: no key");
    let ca = data.join("certs").join("ca.crt");
    let nginx_body = eventually(&|| common::get_body(CURL, &ca, "shop.test", https, "/"), "shop");
    assert!(nginx_body.starts_with("shop ") && !nginx_body.contains("Apache"), "nginx serves it: {nginx_body}");

    // The active server can't be its own extra; an unknown one is refused.
    let e = c.call("services.setExtraWebServer", json!({ "server": "nginx", "enabled": true })).await.unwrap_err();
    assert!(e.message.contains("is the active web server"), "{}", e.message);
    assert!(c.call("services.setExtraWebServer", json!({ "server": "iis", "enabled": true })).await.is_err());

    // Apache on: its ports were nginx's, so it gets its own pair, and starts.
    let r = c.call("services.setExtraWebServer", json!({ "server": "apache", "enabled": true })).await.unwrap_or_else(|e| panic!("setExtraWebServer: {}", e.message));
    let (ah, ahs) = (r["http"].as_u64().unwrap() as u16, r["https"].as_u64().unwrap() as u16);
    assert!(r["enabled"] == true && r["state"] == "running" && ah != http && ahs != https && ah != ahs, "{r}");
    assert!((8080..8300).contains(&ah) && ahs == ah + 363, "Apache's default pair or a later free one: {r}");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), state(&st, "nginx"), state(&st, "apache")), (json!("nginx"), json!("running"), json!("running")), "{st}");
    assert_eq!(st["extraWebServers"], json!([{ "id": "apache", "label": "Apache", "http": ah, "https": ahs }]), "{st}");
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(toml.contains("extra_web_servers = [\"apache\"]") && toml.contains(&format!("port = {ah}")) && toml.contains(&format!("ssl_port = {ahs}")), "{toml}");
    let shop = st["sites"].as_array().unwrap().iter().find(|s| s["name"] == "shop").unwrap().clone();
    assert_eq!(shop["url"], format!("https://shop.test:{https}"), "the site's own URL stays nginx's");
    assert_eq!(shop["extraUrls"], json!([{ "server": "apache", "label": "Apache", "url": format!("https://shop.test:{ahs}"), "httpUrl": format!("http://shop.test:{ah}") }]), "{shop}");

    // The same site, the same certificate, through both servers at once.
    let apache_body = eventually(&|| common::get_body(CURL, &ca, "shop.test", ahs, "/"), "shop Apache");
    assert!(apache_body.starts_with("shop Apache") && apache_body.ends_with(&format!(" port={ahs} https=on")), "{apache_body}");
    let nginx_body = common::get_body(CURL, &ca, "shop.test", https, "/");
    assert!(nginx_body.starts_with("shop ") && !nginx_body.contains("Apache") && nginx_body.contains(&format!("port={https}")), "nginx still serves it: {nginx_body}");

    // Settings → Ports: an Apache port that is another EnvKit port is refused, nothing saved.
    let e = c.call("ports.set", json!({ "patch": { "apacheSsl": fpm } })).await.unwrap_err();
    assert!(e.message.contains(&format!("Apache HTTPS port {fpm} is also PHP FastCGI's port")), "{}", e.message);
    let e = c.call("ports.set", json!({ "patch": { "apacheHttp": https } })).await.unwrap_err();
    assert!(e.message.contains("is also Nginx HTTPS's port"), "{}", e.message);
    assert_eq!(c.call("ports.get", json!({})).await.unwrap()["apacheSsl"], ahs);

    // Stop all / Start all take the extra server along.
    c.call("services.stopAll", json!({})).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((state(&st, "nginx"), state(&st, "apache")), (json!("stopped"), json!("stopped")), "{st}");
    c.call("services.startAll", json!({})).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((state(&st, "nginx"), state(&st, "apache")), (json!("running"), json!("running")), "{st}");
    assert!(eventually(&|| common::get_body(CURL, &ca, "shop.test", ahs, "/"), "shop Apache").starts_with("shop Apache"));

    // A new site is served by both after the apply (Apache restarts on it).
    let second = tmp.path().join("Sites").join("blog");
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("index.php"), "<?php echo 'blog ' . $_SERVER['SERVER_SOFTWARE'];").unwrap();
    c.call("sites.add", json!({ "name": "blog", "root": second })).await.unwrap();
    assert!(eventually(&|| common::get_body(CURL, &ca, "blog.test", ahs, "/"), "blog Apache").starts_with("blog Apache"));
    assert!(eventually(&|| common::get_body(CURL, &ca, "blog.test", https, "/"), "blog").starts_with("blog "));

    // Off: Apache stops and its ports go back to the active server's, nginx keeps serving, the key goes.
    let r = c.call("services.setExtraWebServer", json!({ "server": "apache", "enabled": false })).await.unwrap();
    assert!(r["enabled"] == false && r["state"] == "stopped" && r["https"] == https, "{r}");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((state(&st, "nginx"), state(&st, "apache"), st["extraWebServers"].clone()), (json!("running"), json!("stopped"), json!([])), "{st}");
    assert!(st["sites"].as_array().unwrap().iter().all(|s| s.get("extraUrls").is_none()), "{st}");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("extra_web_servers"));
    assert_eq!(common::get_body(CURL, &ca, "shop.test", ahs, "/"), "", "Apache no longer answers");
    assert!(common::get_body(CURL, &ca, "shop.test", https, "/").starts_with("shop "));

    // On again, then Apache becomes the web server: it takes nginx's ports, nginx stops.
    c.call("services.setExtraWebServer", json!({ "server": "apache", "enabled": true })).await.unwrap();
    c.call("services.setWebServer", json!({ "server": "apache" })).await.unwrap_or_else(|e| panic!("setWebServer: {}", e.message));
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((st["webServer"].clone(), state(&st, "apache"), state(&st, "nginx"), st["extraWebServers"].clone()), (json!("apache"), json!("running"), json!("stopped"), json!([])), "{st}");
    let ports = c.call("ports.get", json!({})).await.unwrap();
    assert_eq!((ports["apacheHttp"].clone(), ports["apacheSsl"].clone()), (json!(http), json!(https)), "{ports}");
    assert!(eventually(&|| common::get_body(CURL, &ca, "shop.test", https, "/"), "shop Apache").starts_with("shop Apache"));
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("extra_web_servers"));

    // Review fix 1: nginx as the extra moves nginx's own ports (`[services.nginx]`), never the
    // sites' ports: the site URL, LAN info and doctor stay on Apache's.
    let r = c.call("services.setExtraWebServer", json!({ "server": "nginx", "enabled": true })).await.unwrap_or_else(|e| panic!("nginx extra: {}", e.message));
    let (nh, nhs) = (r["http"].as_u64().unwrap() as u16, r["https"].as_u64().unwrap() as u16);
    assert!(r["state"] == "running" && nh != http && nhs != https, "{r}");
    let st = c.call("status", json!({})).await.unwrap();
    let shop = st["sites"].as_array().unwrap().iter().find(|s| s["name"] == "shop").unwrap().clone();
    assert_eq!(shop["url"], format!("https://shop.test:{https}"), "the site URL is the active Apache's, not the extra nginx's: {shop}");
    assert_eq!(shop["extraUrls"][0]["url"], format!("https://shop.test:{nhs}"), "{shop}");
    let lan = c.call("lan.info", json!({})).await.unwrap();
    assert_eq!(lan["webPorts"], json!({ "http": http, "https": https }), "{lan}");
    assert!(eventually(&|| common::get_body(CURL, &ca, "shop.test", nhs, "/"), "shop").starts_with("shop "));
    assert!(common::get_body(CURL, &ca, "shop.test", https, "/").starts_with("shop Apache"));

    // Review fix 3: LAN access off restarts every running web server (the extra one too), so
    // both follow the setting; on again restores it.
    let pid_of = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["pid"].clone();
    let before = c.call("status", json!({})).await.unwrap();
    c.call("settings.save", json!({ "patch": { "general": { "lan_access": false } } })).await.unwrap_or_else(|e| panic!("lan off: {}", e.message));
    let after = c.call("status", json!({})).await.unwrap();
    for id in ["apache", "nginx"] {
        assert_eq!(state(&after, id), json!("running"), "{id}: {after}");
        assert_ne!(pid_of(&before, id), pid_of(&after, id), "{id} restarted on the LAN switch");
    }
    assert!(eventually(&|| common::get_body(CURL, &ca, "shop.test", nhs, "/"), "shop").starts_with("shop "));
    c.call("settings.save", json!({ "patch": { "general": { "lan_access": true } } })).await.unwrap();

    // An extra turned off and later made the web server keeps every site on the same ports
    // (it ran on a pair of its own only as an extra).
    c.call("services.setExtraWebServer", json!({ "server": "nginx", "enabled": false })).await.unwrap();
    c.call("services.setWebServer", json!({ "server": "nginx" })).await.unwrap_or_else(|e| panic!("setWebServer nginx: {}", e.message));
    let ports = c.call("ports.get", json!({})).await.unwrap();
    assert_eq!((ports["nginxHttp"].clone(), ports["nginxSsl"].clone()), (json!(http), json!(https)), "{ports}");
    let st = c.call("status", json!({})).await.unwrap();
    let shop = st["sites"].as_array().unwrap().iter().find(|s| s["name"] == "shop").unwrap().clone();
    assert_eq!(shop["url"], format!("https://shop.test:{https}"), "{shop}");
    assert!(eventually(&|| common::get_body(CURL, &ca, "shop.test", https, "/"), "shop nginx").starts_with("shop "));
    c.call("services.setWebServer", json!({ "server": "apache" })).await.unwrap_or_else(|e| panic!("back to apache: {}", e.message));
    c.call("services.setExtraWebServer", json!({ "server": "nginx", "enabled": true })).await.unwrap_or_else(|e| panic!("nginx extra again: {}", e.message));

    // Review fix 2: uninstalling the extra nginx takes it out of the extras (no URL, no key).
    c.call("services.uninstall", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("uninstall nginx: {}", e.message));
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!(st["extraWebServers"], json!([]), "{st}");
    assert!(st["sites"].as_array().unwrap().iter().all(|s| s.get("extraUrls").is_none()), "{st}");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("extra_web_servers"));

    c.call("services.stopAll", json!({})).await.unwrap();
}
