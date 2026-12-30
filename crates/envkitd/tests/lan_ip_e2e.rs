//! A site on several LAN ports, and one that answers this computer's IP address, on real nginx,
//! Apache and Caddy: the real envkitd in a fresh data folder installs them and is asked over a raw
//! socket. Every name has to keep reaching its own site, and the config passes each server's own
//! check. It starts from a sites.json written before a site could have more than one port.
//! Needs network (the mirror).
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

const L: &str = "127.0.0.1";

/// `<status> <body>`; the body of a 404 is left out.
fn ask(ip: &str, port: u16, host: &str, headers: &str) -> String {
    let Ok(mut s) = TcpStream::connect((ip, port)) else { return "closed".into() };
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(format!("GET / HTTP/1.0\r\nHost: {host}\r\n{headers}\r\n").as_bytes()).unwrap();
    let mut out = vec![];
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split_whitespace().nth(1).unwrap_or("none");
    if status == "200" { format!("200 {}", body.trim()) } else { status.to_string() }
}

fn find_exe(dir: &Path, name: &str) -> Option<PathBuf> {
    let (dirs, files): (Vec<_>, Vec<_>) = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).partition(|p| p.is_dir());
    files.into_iter().find(|p| p.file_name().is_some_and(|f| f == name)).or_else(|| dirs.iter().find_map(|d| find_exe(d, name)))
}

/// `nginx -t` / `httpd -t` on the generated files.
fn config_test(server: &str, data: &Path) {
    let exe = if server == "nginx" { "nginx" } else { "httpd" };
    let bin = find_exe(&data.join("services"), &format!("{exe}{}", std::env::consts::EXE_SUFFIX)).unwrap_or_else(|| panic!("no {exe}"));
    let args = if server == "nginx" {
        vec!["-t".to_string(), "-c".into(), data.join("conf").join("nginx").join("nginx.conf").display().to_string()]
    } else {
        // Its own folder, or httpd reads the one it was built for.
        let root = bin.parent().and_then(Path::parent).unwrap();
        vec!["-d".into(), root.display().to_string(), "-f".into(), root.join("conf").join("httpd.conf").display().to_string(), "-t".into()]
    };
    let out = std::process::Command::new(&bin).args(&args).current_dir(bin.parent().unwrap()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && !said.contains("conflicting"), "{server} config test: {said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn several_lan_ports_and_the_ip_address() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, sites_dir) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("Sites"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    for s in ["shop", "blog"] {
        std::fs::create_dir_all(sites_dir.join(s)).unwrap();
        std::fs::write(sites_dir.join(s).join("index.php"), format!("<?php echo '{s} ' . $_SERVER['SERVER_NAME'];")).unwrap();
    }
    let port = common::free_port;
    let (p1, p2) = (port(), port());
    let sites = json!([
        { "name": "shop", "root": sites_dir.join("shop"), "framework": "generic", "lan_port": p1, "force_https": true },
        { "name": "blog", "root": sites_dir.join("blog"), "framework": "generic", "aliases": ["10.example.com", "*.a.b.example.com"] },
    ]);
    std::fs::write(data.join("sites.json"), sites.to_string()).unwrap();
    let http = port();
    // The servers share their ports, as they do by default.
    let https = port();
    let sections: String = ["nginx", "apache", "caddy"].iter().map(|id| format!("[services.{id}]\nport = {http}\nssl_port = {https}\n")).collect();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.php]\nport = {}\n{sections}", port())).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    for id in ["php", "nginx"] {
        c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {}", e.message));
        c.call("services.start", json!({ "id": id })).await.unwrap_or_else(|e| panic!("start {id}: {}", e.message));
    }
    let soon = |ip: &str, port: u16, host: &str, want: &str, why: &str| {
        let got = common::eventually(&|| ask(ip, port, host, ""), want);
        assert_eq!(got, want, "{why}: {host} on {ip}:{port}");
    };
    let row = |v: &Value, name: &str| v.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap().clone();
    let stored = || row(&serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap(), "shop");

    // The old file: its one port works, and the IP address opens nothing.
    assert!(ask(L, p1, "phone", "").starts_with("200 shop"), "{}", common::eventually(&|| ask(L, p1, "phone", ""), "200 shop shop.test"));
    soon(L, http, "192.0.2.10", "404", "no site has the address");

    let v = c.call("sites.setLanPort", json!({ "name": "shop", "ports": [p1, p2], "ip": true })).await.unwrap_or_else(|e| panic!("{}", e.message));
    let shop = row(&v, "shop");
    assert_eq!((&shop["lanPorts"], &shop["lanPort"], &shop["lanIp"]), (&json!([p1, p2]), &json!(p1), &json!(true)), "{shop}");
    let urls: Vec<String> = serde_json::from_value(shop["lanPortUrls"].clone()).unwrap();
    assert!(urls.is_empty() || urls[0].ends_with(&format!(":{http}")), "{urls:?}");
    assert_eq!((&stored()["lan_port"], &stored()["lan_ports"], &stored()["lan_ip"]), (&json!(p1), &json!([p1, p2]), &json!(true)));
    let own = urls.first().map(|u| u.trim_start_matches("http://").split(':').next().unwrap().to_string());

    for server in ["nginx", "apache"] {
        if server != "nginx" {
            c.call("services.install", json!({ "id": server })).await.unwrap_or_else(|e| panic!("install {server}: {}", e.message));
            c.call("services.setWebServer", json!({ "server": server })).await.unwrap_or_else(|e| panic!("switch to {server}: {}", e.message));
        }
        config_test(server, &data);
        // Any IPv4 address, with and without the port, and PHP is told the one that was asked for.
        for host in ["192.0.2.10", "10.1.2.3"] {
            soon(L, http, host, &format!("200 shop {host}"), server);
            soon(L, http, &format!("{host}:{http}"), &format!("200 shop {host}"), server);
        }
        if let Some(ip) = &own {
            soon(ip, http, ip, &format!("200 shop {ip}"), server);
        }
        for p in [p1, p2] {
            assert!(ask(L, p, "192.0.2.10", "").starts_with("200 shop"), "{server} port {p}: {}", ask(L, p, "192.0.2.10", ""));
        }
        // Names are not touched by it.
        soon(L, http, "blog.test", "200 blog blog.test", server);
        assert!(ask(L, http, "10.example.com", "").starts_with("200 blog"), "{server}: an alias that starts like an address");
        assert!(ask(L, http, "x.a.b.example.com", "").starts_with("200 blog"), "{server}: a wildcard alias with three dots");
        assert_eq!(ask(L, http, "shop.test", ""), "301", "{server}: the site's own name still goes to HTTPS");
        for host in ["nobody.test", "a.b.c.d4", "1.2.3.4.5", "1.2.3", L, "localhost"] {
            // Apache itself answers 400 to a Host that only looks like an address.
            let got = ask(L, http, host, "");
            assert!(got == "404" || (server == "apache" && host.starts_with("1.2.") && got == "400"), "{server}: {host}: {got}");
        }
        assert_eq!(ask(L, http, "192.0.2.10", "Cf-Ray: 1\r\n"), "404", "{server}: never through a tunnel");

        // One site at most; the refusal names it and changes nothing.
        let e = c.call("sites.setLanPort", json!({ "name": "blog", "ip": true })).await.unwrap_err().message;
        assert_eq!(e, "This computer's IP address already opens site \"shop\". Turn it off there first.");
        let e = c.call("sites.setLanPort", json!({ "name": "blog", "ports": [port(), p2] })).await.unwrap_err().message;
        assert_eq!(e, format!("Port {p2} is already the LAN port of site \"shop\"."));
        let e = c.call("sites.setLanPort", json!({ "name": "blog", "port": http })).await.unwrap_err().message;
        assert_eq!(e, format!("Port {http} is already used by EnvKit (http). Pick another port."));
        soon(L, http, "blog.test", "200 blog blog.test", "after the refusals");

        // LAN access off: neither, and back with it.
        c.call("settings.save", json!({ "patch": { "general": { "lan_access": false } } })).await.unwrap();
        soon(L, http, "192.0.2.10", "404", "LAN access off");
        soon(L, p2, "x", "closed", "LAN access off");
        c.call("settings.save", json!({ "patch": { "general": { "lan_access": true } } })).await.unwrap();
        soon(L, http, "192.0.2.10", "200 shop 192.0.2.10", "LAN access on again");

        // One port less, the address stays; then all back, through the MCP tool.
        c.call("sites.setLanPort", json!({ "name": "shop", "ports": [p2] })).await.unwrap();
        soon(L, p1, "x", "closed", "a port taken away");
        assert!(ask(L, p2, "x", "").starts_with("200 shop") && ask(L, http, "192.0.2.10", "").starts_with("200 shop"));
        assert_eq!((stored()["lan_port"].clone(), stored().get("lan_ports").cloned()), (json!(p2), None));
        let m = c.call("set_site_lan_port", json!({ "name": "shop", "port": format!("{p1}, {p2}") })).await.unwrap();
        assert_eq!((&m["lanPorts"], &m["lanIp"]), (&json!([p1, p2]), &json!(true)), "{m}");
        let m = c.call("set_site_lan_port", json!({ "name": "shop", "ip": false })).await.unwrap();
        assert_eq!((&m["lanPorts"], &m["lanIp"]), (&json!([p1, p2]), &json!(false)), "{m}");
        soon(L, http, "192.0.2.10", "404", "turned off");
        c.call("set_site_lan_port", json!({ "name": "shop", "ip": "true" })).await.unwrap();
        soon(L, http, "192.0.2.10", "200 shop 192.0.2.10", "turned on");
    }

    // Caddy has neither yet: nothing new is accepted, what is there can go.
    c.call("services.install", json!({ "id": "caddy" })).await.unwrap_or_else(|e| panic!("install caddy: {}", e.message));
    c.call("services.setWebServer", json!({ "server": "caddy" })).await.unwrap_or_else(|e| panic!("switch to caddy: {}", e.message));
    soon(L, http, "blog.test", "200 blog blog.test", "caddy");
    assert_eq!((ask(L, http, "192.0.2.10", ""), ask(L, p1, "x", "")), ("404".into(), "closed".into()));
    for change in [json!({ "name": "blog", "ip": true }), json!({ "name": "blog", "port": port() })] {
        let e = c.call("sites.setLanPort", change).await.unwrap_err().message;
        assert!(e.starts_with("Caddy can't open a site by IP address"), "{e}");
    }
    let v = c.call("sites.setLanPort", json!({ "name": "shop", "port": null, "ip": false })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!((&row(&v, "shop")["lanPorts"], &row(&v, "shop")["lanIp"], &row(&v, "shop")["lanPortUrls"]), (&json!([]), &json!(false), &json!([])));
    assert!(stored().get("lan_port").is_none() && stored().get("lan_ports").is_none() && stored().get("lan_ip").is_none(), "{}", stored());
    for id in ["caddy", "apache", "nginx", "php"] {
        let _ = c.call("services.stop", json!({ "id": id })).await;
    }
}
