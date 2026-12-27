//! EnvKit Supporter against the real daemon (Electron: src/main/supporter.ts and
//! src/engine/supporter-prefs.ts): supporter.verify asks the backend (ENVKIT_SUPPORTER_URL, a
//! local fake here) and stores only the verified token, never the email; the supporter keys round
//! trip through settings.save losslessly; an unknown theme/icon id falls back to the default (the
//! key is removed); a forged token stays locked. The fake answers with a token signed by the TEST
//! key (its private half is not in the repository), which the debug
//! daemon trusts through ENVKIT_SUPPORTER_TEST_PUBKEY; the shipped key list never holds it.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

const TEST_PUBKEY: &str = "N-9qXvZIaQsgRoUW6W2Oh7ioa82lHIWkRnoofI9KJZE";
const TOKEN: &str = "eyJ2IjoxLCJraW5kIjoic3VwcG9ydGVyIiwiZW1haWxIYXNoIjoiOTBmYjQyNTI1YWZlMDJjYmQyMjI0ZWQ2YjNhZTAwZmExNzhiYjU1NmVhODY5OTY0MTVhMjU3NjY3YmQ4N2I2MCIsImlzc3VlZEF0IjoiMjAyNi0xMS0xMlQwMDowMDowMFoifQ.EV7THW9liPfT9DQf5JlZcv3WoBwKkHJ7dutHCopwL04GZqOwogajK8icT4kC0ytVRCkCbq5zKL0k_CKqX0WkCw";

/// A one-thread fake backend: fan@example.com gets TOKEN, forged@example.com a token with a broken
/// signature, full@example.com the 3-device limit, anyone else {supporter:false}; a request
/// without a well-formed installId gets 400, as from the real backend. Answers the given number of
/// requests and reports each installId it saw.
fn fake_backend(requests: usize) -> (String, std::sync::mpsc::Receiver<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/public/supporter/verify", l.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in l.incoming().take(requests) {
            let mut s = stream.unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let body = serde_json::from_slice::<Value>(&body).unwrap();
            let email = body["email"].as_str().unwrap_or_default().to_string();
            let id = body["installId"].as_str().unwrap_or_default().to_string();
            if !(8..=128).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                write!(s, "HTTP/1.1 400 Bad Request\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}").unwrap();
                continue;
            }
            let _ = tx.send(id);
            let out = match email.as_str() {
                "fan@example.com" => json!({ "supporter": true, "token": TOKEN }),
                "full@example.com" => json!({ "supporter": false, "reason": "device_limit", "limit": 3 }),
                "forged@example.com" => json!({ "supporter": true, "token": format!("{}A", &TOKEN[..TOKEN.len() - 1]) }),
                _ => json!({ "supporter": false }),
            }
            .to_string();
            write!(s, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}", out.len()).unwrap();
        }
    });
    (url, rx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ko_fi_unlock_and_supporter_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let original = "[general]\ntld = \"test\"\nmanage_hosts = false\n# keep me\n";
    std::fs::write(data.join("config.toml"), original).unwrap();
    // The install id Electron created on this machine: the daemon must send the same one.
    const INSTALL: &str = "4f1c0d2e9a8b7c6d5e4f3a2b1c0d9e8f";
    std::fs::write(data.join("supporter-install-id"), format!("{INSTALL}\n")).unwrap();
    let (url, ids) = fake_backend(4);
    let (_d, c) = common::spawn_env(
        &data,
        &home,
        &[("ENVKIT_SUPPORTER_URL", std::path::Path::new(&url)), ("ENVKIT_SUPPORTER_TEST_PUBKEY", std::path::Path::new(TEST_PUBKEY))],
    )
    .await;
    let toml = || std::fs::read_to_string(data.join("config.toml")).unwrap();
    // What the daemon wrote at start (its own defaults): the supporter keys must leave this.
    let baseline = toml();

    // Locked by default: no keys, the icon is the default.
    assert_eq!(c.call("supporter.status", json!({})).await.unwrap(), json!({ "unlocked": false }));
    assert_eq!(c.call("supporter.icon", json!({})).await.unwrap(), json!({ "icon": "default" }));

    // Not a supporter, a forged token: still locked, nothing stored.
    assert_eq!(c.call("supporter.verify", json!({ "email": "nobody@example.com" })).await.unwrap(), json!({ "state": "not_found" }));
    assert_eq!(c.call("supporter.verify", json!({ "email": "forged@example.com" })).await.unwrap(), json!({ "state": "invalid", "detail": "signature" }));
    // The email already unlocked 3 other installs: its own state, nothing stored.
    assert_eq!(c.call("supporter.verify", json!({ "email": "full@example.com" })).await.unwrap(), json!({ "state": "device_limit" }));
    assert!(!toml().contains("supporter"), "{}", toml());
    // A bad email never reaches the backend.
    assert_eq!(c.call("supporter.verify", json!({ "email": "nope" })).await.unwrap(), json!({ "state": "invalid", "detail": "email" }));

    // A supporter: the token is stored, the email is not.
    assert_eq!(c.call("supporter.verify", json!({ "email": " fan@example.com " })).await.unwrap(), json!({ "state": "unlocked" }));
    let t = toml();
    assert!(t.contains(&format!("supporter_token = \"{TOKEN}\"")) && t.contains("supporter = true"), "{t}");
    assert!(!t.contains("example.com"), "the email must not be stored: {t}");
    assert_eq!(c.call("supporter.status", json!({})).await.unwrap(), json!({ "unlocked": true }));
    // Every request carried Electron's id, and the file was left as it was.
    assert_eq!(ids.try_iter().collect::<Vec<_>>(), vec![INSTALL.to_string(); 4]);
    assert_eq!(std::fs::read_to_string(data.join("supporter-install-id")).unwrap(), format!("{INSTALL}\n"));

    // Theme and icon round trip; the default or an unknown id removes the key. The old theme id
    // "ember" is stored as "gold".
    let g = c.call("settings.save", json!({ "patch": { "general": { "supporter_theme": "ember", "app_icon": "gold" } } })).await.unwrap();
    assert_eq!((g["supporter_theme"].clone(), g["app_icon"].clone()), (json!("gold"), json!("gold")), "{g}");
    assert!(!toml().contains("ember"), "{}", toml());
    assert!(toml().contains("supporter_theme = \"gold\"") && toml().contains("app_icon = \"gold\""), "{}", toml());
    assert_eq!(c.call("supporter.icon", json!({})).await.unwrap(), json!({ "icon": "gold" }));
    let g = c.call("settings.save", json!({ "patch": { "general": { "supporter_theme": "neon", "app_icon": "default" } } })).await.unwrap();
    assert!(g.get("supporter_theme").is_none() && g.get("app_icon").is_none(), "{g}");
    assert!(!toml().contains("supporter_theme") && !toml().contains("app_icon"), "{}", toml());
    assert!(c.call("settings.save", json!({ "patch": { "general": { "supporter_theme": 7 } } })).await.is_err());

    // Locking again (the token removed) brings the file back to what it was.
    c.call("settings.save", json!({ "patch": { "general": { "supporter": null, "supporter_token": null } } })).await.unwrap();
    assert_eq!(c.call("supporter.status", json!({})).await.unwrap(), json!({ "unlocked": false }));
    let back: Vec<&str> = baseline.lines().collect();
    assert!(baseline.contains("# keep me"), "{baseline}");
    let now = toml();
    assert_eq!(now.lines().filter(|l| back.contains(l)).count(), now.lines().count(), "only the supporter keys came and went: {now}\n--- baseline\n{baseline}");
}
