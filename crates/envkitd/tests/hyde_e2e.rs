//! Sites → New project → HydePHP (Env-Kit/envkit-releases#269) and linked projects that wait for
//! a first step (#268), end to end on a real stack: the real envkitd in a fresh data folder
//! installs PHP and the web servers, `sites.createHyde` makes a real Hyde project, and its pages
//! are fetched through each web server: live (`php hyde serve`), then from the built `_site/`.
//! Needs network (the mirror and Packagist, ~150 MB).
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Web {
    ca: PathBuf,
    https: u16,
}

impl Web {
    /// (status, headers, body) of one request; `via` is the address the browser connects to.
    fn send(&self, via: &str, host: &str, path: &str, extra: &[&str]) -> (u16, String, String) {
        let https = self.https;
        let curl: &[&str] = if cfg!(windows) { &["curl.exe", "--ssl-no-revoke"] } else { &["/usr/bin/curl"] };
        let out = std::process::Command::new(curl[0])
            .args(&curl[1..])
            .args(["-s", "-i", "--http1.1", "--max-time", "30", "--cacert"])
            .arg(&self.ca)
            .args(["--resolve", &format!("{host}:{https}:{via}")])
            .args(extra)
            .arg(format!("https://{host}:{https}{path}"))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let (head, body) = text.split_once("\r\n\r\n").map(|(h, b)| (h.to_string(), b.to_string())).unwrap_or((text, String::new()));
        let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        (status, head, body)
    }
    fn get(&self, host: &str, path: &str) -> (u16, String, String) {
        self.send("127.0.0.1", host, path, &[])
    }
    fn until(&self, host: &str, path: &str, want: &str) -> String {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let (status, _, body) = self.get(host, path);
            if body.contains(want) {
                return body;
            }
            assert!(Instant::now() < end, "https://{host}{path} never had {want:?}: {status} {}", &body[..body.len().min(1500)]);
            std::thread::sleep(Duration::from_millis(400));
        }
    }
}

/// This PC's address on its network (no packet is sent).
fn lan_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("10.255.255.255:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
}

fn site<'a>(sites: &'a Value, name: &str) -> &'a Value {
    sites.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap_or_else(|| panic!("{name} listed"))
}

/// Every address a page links to: its own host only, over https, never the preview's port.
fn check_links(body: &str, host: &str, dev_port: Option<u64>) {
    assert!(!body.contains("Deprecated"), "PHP notices in the page: {}", &body[..body.len().min(600)]);
    assert!(!body.contains("localhost"), "a localhost link: {body}");
    if let Some(p) = dev_port {
        assert!(!body.contains(&format!(":{p}")), "the preview's own port {p} leaks into the page");
    }
    assert!(!body.contains(&format!("http://{host}")), "an http:// link on an https page");
}

/// The live preview through one web server.
fn live(w: &Web, server: &str, root: &Path, dev_port: u64) {
    let home = w.until("docs.test", "/", "You're running on");
    check_links(&home, "docs.test", Some(dev_port));
    std::fs::write(root.join("_pages").join("hello.md"), format!("---\ntitle: Hello\n---\n\n# Edited on {server}\n")).unwrap();
    let page = w.until("docs.test", "/hello", &format!("Edited on {server}"));
    check_links(&page, "docs.test", Some(dev_port));
    let css = page.split("href=\"").skip(1).filter_map(|r| r.split('"').next()).find(|h| h.contains("app.css")).expect("the page links its stylesheet").to_string();
    let path = css.split_once(&format!("docs.test:{}", w.https)).map(|(_, p)| p.to_string()).unwrap_or(css);
    let (status, head, body) = w.get("docs.test", &format!("/{}", path.trim_start_matches('/')));
    assert!(status == 200 && head.to_lowercase().contains("text/css") && body.len() > 10_000, "{server} stylesheet {path}: {status} {head}");
    let (status, head, body) = w.get("docs.test", "/nope");
    assert_eq!(status, 404, "{server}: a page that isn't there: {head}\n{}", &body[..body.len().min(3000)]);
    // Project files are not pages.
    for f in ["/composer.json", "/.env", "/config/hyde.php"] {
        assert_eq!(w.get("docs.test", f).0, 404, "{server} {f}");
    }

    // The dashboard and the live editor change files: on this PC only.
    assert_eq!(w.get("docs.test", "/dashboard").0, 200, "{server}: the dashboard on this PC");
    assert!(page.contains("live-edit") || page.contains("liveEdit"), "{server}: the live editor on this PC");
    let guarded = |what: &str, via: &str, extra: &[&str]| {
        let (status, _, body) = w.send(via, "docs.test", "/hello", extra);
        assert!(status == 200 && !body.contains("live-edit") && !body.contains("liveEdit"), "{server} {what}: {status}");
        assert_eq!(w.send(via, "docs.test", "/dashboard", extra).0, 404, "{server} {what}: dashboard");
        let post: Vec<&str> = extra.iter().copied().chain(["-X", "POST", "-d", "page=_pages/hello.md&markdown=x&currentContentHash=x"]).collect();
        assert_eq!(w.send(via, "docs.test", "/_hyde/live-edit", &post).0, 404, "{server} {what}: edit");
    };
    guarded("through a tunnel", "127.0.0.1", &["-H", "Cf-Ray: 8f0000000000abcd-CAI"]);
    if let Some(ip) = lan_ip() {
        guarded("from the network", &ip, &[]);
        guarded("from the network, claiming to be local", &ip, &["-H", "X-Forwarded-For: 127.0.0.1"]);
    }
}

/// The built `_site/` through one web server.
fn built(w: &Web, server: &str) {
    let home = w.until("docs.test", "/", "You're running on");
    check_links(&home, "docs.test", None);
    for p in ["/hello.html", "/hello"] {
        let (status, _, body) = w.get("docs.test", p);
        assert!(status == 200 && body.contains("Built page"), "{server} {p}: {status} {body}");
    }
    let (status, _, body) = w.get("docs.test", "/nope");
    assert!(status == 404 && !body.contains("You're running on") && body.contains("<html"), "{server}: Hyde's own 404 page, no fallback to the home page: {status} {body}");
    let (status, head, _) = w.get("docs.test", "/media/app.css");
    assert!(status == 200 && head.to_lowercase().contains("text/css"), "{server}: {status} {head}");
    assert_eq!(w.get("docs.test", "/dashboard").0, 404, "{server}: no dashboard in the built site");
}

/// A Laravel for Rust, a Laravel for Go and a Hyde project folder, linked and never prepared (#268).
fn unprepared_folders(at: &Path) -> Vec<(&'static str, PathBuf)> {
    let files: [(&str, &str, &str); 3] = [
        ("rusty", "Cargo.toml", "[package]\nname = \"rusty\"\n\n[dependencies]\nlaravel-rust = \"0.1\"\n"),
        ("gopher", "go.mod", "module gopher\n\nrequire go.laravel.com v0.2.0\n"),
        ("manual", "composer.json", "{\"require\":{\"hyde/framework\":\"^2.0\"}}"),
    ];
    files
        .into_iter()
        .map(|(name, manifest, text)| {
            let root = at.join(name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(manifest), text).unwrap();
            std::fs::write(root.join(".env"), "DB_PASSWORD=raw-secret\n").unwrap();
            if name == "manual" {
                std::fs::write(root.join("hyde"), "<?php // raw-secret\n").unwrap();
            }
            (name, root)
        })
        .collect()
}

/// Their address before Prepare, through one web server: a 503 page that says what to do on this
/// PC, a bare one for the network, and never a file of the project (`/.env` was a download, #268).
fn unprepared(w: &Web, server: &str) {
    w.until("rusty.test", "/", "rusty.test needs Prepare");
    for (name, manifest) in [("rusty", "Cargo.toml"), ("gopher", "go.mod"), ("manual", "composer.json")] {
        for via in ["127.0.0.1".to_string()].into_iter().chain(lan_ip()) {
            for p in ["/".to_string(), "/.env".into(), format!("/{manifest}"), "/some/page".into()] {
                let (status, head, body) = w.send(&via, &format!("{name}.test"), &p, &[]);
                assert!(status == 503 && head.to_lowercase().contains("text/html"), "{server} {name} via {via} {p}: {status} {head}");
                assert!(!body.contains("raw-secret") && !body.contains("require"), "{server} {name} via {via} {p}: {body}");
                let steps = body.contains(&format!("Sites → {name} → Overview"));
                assert_eq!(steps, via == "127.0.0.1", "{server} {name} via {via} {p}: {body}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hyde_is_created_served_live_and_built() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (http, https, fpm) = (free_port(), free_port(), free_port());
    // Every server on ports of its own: 80/443 belong to an EnvKit installed on this machine.
    let others: String = ["caddy", "frankenphp", "apache"].iter().map(|id| format!("[services.{id}]\nport = {}\nssl_port = {}\n", free_port(), free_port())).collect();
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n{others}"),
    )
    .unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // From an empty machine: PHP, Composer and nginx are installed by the create.
    let t = Instant::now();
    let r = c.call("sites.createHyde", json!({ "name": "Docs" })).await.unwrap_or_else(|e| panic!("createHyde: {}", e.message));
    eprintln!("HydePHP created in {:.1}s: {}", t.elapsed().as_secs_f32(), r["hyde"]);
    let s = site(&r["sites"], "docs").clone();
    assert_eq!((s["framework"].as_str(), s["serveMode"].as_str(), s["devServer"]["state"].as_str()), (Some("hyde"), Some("dev"), Some("running")), "{s}");
    assert_eq!(s["command"], "php hyde serve");
    let root = PathBuf::from(s["root"].as_str().unwrap());
    let dev_port = s["proxyPort"].as_u64().unwrap();
    let web_of = |sites: &Value| -> u16 { site(sites, "docs")["url"].as_str().unwrap().rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(443) };
    let ca = data.join("certs").join("ca.crt");

    for (name, root) in unprepared_folders(&tmp.path().join("linked")) {
        c.call("sites.add", json!({ "name": name, "root": root })).await.unwrap_or_else(|e| panic!("link {name}: {}", e.message));
    }
    let sites = c.call("sites.list", json!({})).await.unwrap();
    for name in ["rusty", "gopher", "manual"] {
        let s = site(&sites, name);
        assert_eq!((s["notReady"].as_str(), s["command"].as_str()), (Some("prepare"), None), "linking starts nothing: {s}");
    }
    assert_eq!(site(&sites, "docs")["notReady"], Value::Null);

    let mut servers = vec!["nginx", "caddy", "frankenphp"];
    if cfg!(windows) {
        servers.push("apache");
    }
    for server in servers {
        if server != "nginx" {
            c.call("services.install", json!({ "id": server })).await.unwrap_or_else(|e| panic!("install {server}: {}", e.message));
            c.call("services.setWebServer", json!({ "server": server })).await.unwrap_or_else(|e| panic!("switch to {server}: {}", e.message));
        }
        let sites = c.call("sites.list", json!({})).await.unwrap();
        let w = Web { ca: ca.clone(), https: web_of(&sites) };
        unprepared(&w, server);
        live(&w, server, &root, dev_port);
        eprintln!("{server}: live preview OK");

        std::fs::write(root.join("_pages").join("hello.md"), "---\ntitle: Hello\n---\n\n# Built page\n").unwrap();
        let sites = c.call("sites.setServeMode", json!({ "name": "docs", "mode": "prod" })).await.unwrap_or_else(|e| panic!("{server} build: {}", e.message));
        assert_eq!(site(&sites, "docs")["serveMode"], "prod");
        assert!(root.join("_site").join("hello.html").is_file());
        built(&w, server);
        assert!(std::net::TcpStream::connect(("127.0.0.1", dev_port as u16)).is_err(), "the preview is stopped while the built site is served");
        eprintln!("{server}: built site OK");
        c.call("sites.setServeMode", json!({ "name": "docs", "mode": "dev" })).await.unwrap();
    }

    // Removing the packages: the preview says what to do, and Prepare puts it right.
    c.call("sites.setDevServerPatch", json!({ "name": "docs", "patch": { "enabled": false } })).await.unwrap();
    let sites = c.call("sites.list", json!({})).await.unwrap();
    assert_eq!(site(&sites, "docs")["notReady"], "off");
    let w = Web { ca: ca.clone(), https: web_of(&sites) };
    w.until("docs.test", "/", "docs.test isn't running");
    assert_eq!(w.get("docs.test", "/composer.json").0, 503, "off: not the project folder either");
    std::fs::remove_dir_all(root.join("vendor")).unwrap();
    let e = c.call("sites.setDevServerPatch", json!({ "name": "docs", "patch": { "enabled": true } })).await.unwrap_err();
    assert!(e.message.contains("Prepare"), "{}", e.message);
    let e = c.call("sites.build", json!({ "name": "docs" })).await.unwrap_err();
    assert!(e.message.contains("Prepare"), "{}", e.message);
    let r = c.call("sites.prepareHyde", json!({ "name": "docs" })).await.unwrap_or_else(|e| panic!("prepareHyde: {}", e.message));
    assert_eq!(site(&r["sites"], "docs")["devServer"]["state"], "running", "{r}");
    assert!(root.join("vendor").join("autoload.php").is_file());

    c.call("sites.setDevServerPatch", json!({ "name": "docs", "patch": { "enabled": false } })).await.unwrap();
    for id in ["apache", "frankenphp", "caddy", "nginx", "php"] {
        let _ = c.call("services.stop", json!({ "id": id })).await;
    }
}
