//! sites.icon through the real daemon: a favicon in the project wins, a GitHub origin gets the
//! owner's avatar from a fake avatar host (ENVKIT_GITHUB_AVATAR_URL) cached on disk, and a site
//! with neither answers nulls. GitHub itself is never reached.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;

const PNG: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
const ICO: &[u8] = &[0, 0, 1, 0, 1, 0, 16, 16, 0, 0];

/// A one-route avatar host: `/acme.png` answers a PNG, anything else 404; counts requests.
fn avatar_server() -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            h.fetch_add(1, Ordering::SeqCst);
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
            if path.starts_with("/acme.png?size=96") {
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", PNG.len());
                let _ = s.write_all(PNG);
            } else {
                let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    (base, hits)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn favicon_then_github_avatar_then_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let mk = |name: &str| {
        let root = home.join("Sites").join(name);
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public").join("index.html"), "<h1>hi</h1>").unwrap();
        root
    };
    let fav = mk("fav");
    std::fs::write(fav.join("public").join("favicon.ico"), ICO).unwrap();
    let gh = mk("gh");
    std::fs::create_dir_all(gh.join(".git")).unwrap();
    std::fs::write(gh.join(".git").join("config"), "[remote \"origin\"]\n\turl = git@github.com:Acme/shop.git\n").unwrap();
    let other = mk("other");
    std::fs::create_dir_all(other.join(".git")).unwrap();
    std::fs::write(other.join(".git").join("config"), "[remote \"origin\"]\n\turl = https://gitlab.com/acme/shop.git\n").unwrap();
    let plain = mk("plain");

    let (base, hits) = avatar_server();
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_GITHUB_AVATAR_URL", Path::new(&base))]).await;
    for (name, root) in [("fav", &fav), ("gh", &gh), ("other", &other), ("plain", &plain)] {
        c.call("sites.add", json!({ "name": name, "root": root })).await.unwrap();
    }

    let r = c.call("sites.icon", json!({ "name": "fav" })).await.unwrap();
    assert_eq!(r["kind"], "favicon", "{r}");
    assert_eq!(r["src"], "data:image/x-icon;base64,AAABAAEAEBAAAA==");

    let r = c.call("sites.icon", json!({ "name": "gh" })).await.unwrap();
    assert_eq!(r["kind"], "github", "{r}");
    assert!(r["src"].as_str().unwrap().starts_with("data:image/png;base64,"), "{r}");
    assert!(data.join("cache").join("site-icons").join("acme.png").is_file());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    // Cached: no second request.
    c.call("sites.icon", json!({ "name": "gh" })).await.unwrap();
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    for name in ["other", "plain", "missing"] {
        let r = c.call("sites.icon", json!({ "name": name })).await.unwrap();
        assert_eq!(r, json!({ "src": null, "kind": null }), "{name}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1, "a non-GitHub remote never reaches the avatar host");
}
