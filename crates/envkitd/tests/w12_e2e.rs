//! The w12 ops through the real daemon: the analytics backend's polls, support card,
//! announcements (heartbeat) and renderer error reports against a fake backend (and nothing sent
//! with the gate off); the user language files; config.toml / sites.json edited outside EnvKit;
//! the MCP tools open_app and laravel_dev; Tools → GitHub CLI, the Git Bash menu status and the
//! All-in-One Runtimes offer (Windows: a fake zip / installer, never a real one); and the
//! Dashboard's port warning, whose Stop it ends only EnvKit's own leftover, never a foreign
//! program (nor the system's copy of a server EnvKit also runs). No real backend, installer or
//! UAC prompt is reached.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::Digest;

#[derive(Debug, Clone)]
struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

type Log = Arc<Mutex<Vec<Req>>>;

/// A tiny HTTP/1.1 server: `answer(req)` gives (status, body JSON).
fn serve(answer: impl Fn(&Req) -> (u16, Value) + Send + Sync + 'static) -> (u16, Log) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log: Log = Arc::default();
    let (log2, answer) = (log.clone(), Arc::new(answer));
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let (log, answer) = (log2.clone(), answer.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut first = String::new();
                if r.read_line(&mut first).unwrap_or(0) == 0 {
                    return;
                }
                let mut headers = HashMap::new();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.insert(k.trim().to_lowercase(), v.trim().to_string());
                    }
                }
                let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                let mut body = vec![0u8; len];
                r.read_exact(&mut body).unwrap();
                let mut parts = first.split_whitespace();
                let req = Req { method: parts.next().unwrap_or("").into(), path: parts.next().unwrap_or("").into(), headers, body: String::from_utf8_lossy(&body).into() };
                log.lock().unwrap().push(req.clone());
                let (status, out) = answer(&req);
                let out = out.to_string();
                let mut w = s;
                let _ = write!(w, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
            });
        }
    });
    (port, log)
}

fn pow_ok(challenge: &str, solution: &str, bits: u32) -> bool {
    envkit_core::base::broker_protocol::has_leading_zero_bits(&sha2::Sha256::digest(format!("{challenge}:{solution}").as_bytes()), bits)
}

fn body_of(r: &Req) -> Value {
    serde_json::from_str(&r.body).unwrap_or(Value::Null)
}

fn requests(log: &Log, path: &str) -> Vec<Req> {
    log.lock().unwrap().iter().filter(|r| r.path == path).cloned().collect()
}

fn dirs(tmp: &Path) -> (PathBuf, PathBuf) {
    let (data, home) = (tmp.join("data"), tmp.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let p = common::free_port;
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n", p(), p())).unwrap();
    (data, home)
}

/// Waits until `f` holds (polling), panicking with `what` after `secs`.
async fn until(what: &str, secs: u64, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn log_text(p: &Value) -> String {
    std::fs::read_to_string(p.as_str().unwrap()).unwrap_or_default()
}

const POLL: &str = r#"{"id":"1","title":"Linux build?","body":"A native Linux app","createdAt":"2026-11-01","up":4,"down":1,"myVote":1}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stats_backend_polls_support_announcements_and_reports() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let (port, log) = serve(|r| {
        let body = body_of(r);
        let poll: Value = serde_json::from_str(POLL).unwrap();
        let out = match (r.method.as_str(), r.path.as_str()) {
            ("POST", "/v1/register/challenge") => json!({ "challenge": "w12-c", "difficulty": 6 }),
            ("POST", "/v1/register") if pow_ok("w12-c", body["solution"].as_str().unwrap_or(""), 6) => json!({ "installSecret": "w12-secret" }),
            ("POST", "/v1/events") => json!({ "ok": true }),
            ("POST", "/v1/heartbeat") => json!({
                "heartbeatSeconds": 3600,
                "announcements": [
                    { "id": "a1", "title": "Maintenance", "body": "Tonight", "severity": "info" },
                    { "id": "a2", "title": "New build", "body": "Out now", "severity": "warning" },
                    { "title": "no id" },
                ],
            }),
            ("GET", "/public/polls") => json!({ "polls": [{ "id": 1, "title": " Linux build? ", "up": "3", "down": -1 }, { "id": "", "title": "dropped" }, 7] }),
            ("GET", "/v1/polls") => json!({ "polls": [poll] }),
            ("POST", "/v1/polls/1/vote") => json!({ "poll": poll }),
            ("POST", "/v1/polls/gone/vote") => return (404, json!({ "error": "not_found" })),
            ("POST", "/v1/polls/suggestions") if body["title"] == "Too many ideas" => return (429, json!({ "error": "too_many_pending" })),
            ("POST", "/v1/polls/suggestions") => json!({ "suggestion": { "id": "s1", "title": body["title"], "body": body["body"], "status": "pending", "createdAt": "2026-11-20T10:00:00.000Z" } }),
            ("GET", "/v1/polls/suggestions?statuses=done") => json!({ "suggestions": [{ "id": "s0", "title": "Valkey", "status": "approved", "createdAt": "2026-11-19" }, { "id": "", "title": "dropped" }] }),
            ("GET", "/public/support") => json!({ "enabled": true, "url": "https://ko-fi.com/envkit", "goal": 350, "raised": 400, "currency": "USD" }),
            _ => return (404, json!({})),
        };
        (200, out)
    });
    let url = format!("http://127.0.0.1:{port}");
    let fallback = format!("{url}/support.json");
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_STATS_URL", Path::new(&url)), ("ENVKIT_SUPPORT_CONFIG_URL", Path::new(&fallback)), ("ENVKIT_TELEMETRY_FORCE", Path::new("1")), ("ENVKIT_ERROR_REPORT_FORCE", Path::new("1"))];
    let (_d, c) = common::spawn_env(&data, &home, &env).await;
    let (_ev, mut rx) = common::event_stream(&data).await;

    // Polls before this install registered: the public list (malformed items dropped); a vote
    // can't be made yet, which reads as a passing failure.
    let list = c.call("polls.list", json!({})).await.unwrap();
    assert_eq!(list, json!({ "ok": true, "canVote": true, "polls": [{ "id": "1", "title": "Linux build?", "body": null, "createdAt": "", "up": 3, "down": 0, "myVote": 0 }] }), "{list}");
    assert!(!requests(&log, "/public/polls")[0].headers.contains_key("authorization"));
    assert_eq!(c.call("polls.vote", json!({ "id": "1", "value": 1 })).await.unwrap(), json!({ "ok": false, "reason": "network" }));

    // The heartbeat (10 s after launch) registers, then brings the announcements: the unseen ones
    // go out to the window.
    let first = common::next_event(&mut rx, "announcements.changed", 45, |_| true).await;
    assert_eq!(first.as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap_or("")).collect::<Vec<_>>(), ["a1", "a2"], "{first}");
    let beat = &requests(&log, "/v1/heartbeat")[0];
    assert!(beat.headers.contains_key("authorization"), "signed heartbeat");
    assert_eq!(body_of(beat)["seenAnnouncements"], json!([]));
    assert_eq!(c.call("announcements.list", json!({})).await.unwrap().as_array().unwrap().len(), 2);
    c.call("announcements.markSeen", json!({ "id": "a1" })).await.unwrap();
    let after = common::next_event(&mut rx, "announcements.changed", 10, |_| true).await;
    assert_eq!(after.as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a2"]);
    let store: Value = serde_json::from_str(&std::fs::read_to_string(data.join("analytics.json")).unwrap()).unwrap();
    assert_eq!((store["seenAnnouncements"].clone(), store["installId"].is_string()), (json!(["a1"]), true), "{store}");
    c.call("announcements.markSeen", json!({ "id": "a1" })).await.unwrap();
    assert_eq!(c.call("announcements.list", json!({})).await.unwrap(), after);

    // Registered now: the device list with the user's own vote, and votes.
    let list = c.call("polls.list", json!({})).await.unwrap();
    assert_eq!(list["polls"][0]["myVote"], 1, "{list}");
    assert!(requests(&log, "/v1/polls")[0].headers.contains_key("authorization"));
    let v = c.call("polls.vote", json!({ "id": "1", "value": 1 })).await.unwrap();
    assert_eq!((v["ok"].clone(), v["poll"]["up"].clone()), (json!(true), json!(4)), "{v}");
    assert_eq!(body_of(&requests(&log, "/v1/polls/1/vote")[0]), json!({ "value": 1 }));
    assert_eq!(c.call("polls.vote", json!({ "id": "gone", "value": -1 })).await.unwrap(), json!({ "ok": false, "reason": "not_found" }));
    assert_eq!(c.call("polls.vote", json!({ "id": "1", "value": 5 })).await.unwrap(), json!({ "ok": false, "reason": "network" }));

    // Poll suggestions: cleaned and checked before they leave the machine, signed, and the
    // backend's answers mapped to the panel's reasons.
    let s = c.call("polls.suggest", json!({ "title": "  Valkey\tas a   service ", "body": "Like Redis\r\nbut open" })).await.unwrap();
    assert_eq!(s, json!({ "ok": true, "suggestion": { "id": "s1", "title": "Valkey as a service", "body": "Like Redis\nbut open", "status": "pending", "createdAt": "2026-11-20T10:00:00.000Z" } }), "{s}");
    let sent = &requests(&log, "/v1/polls/suggestions")[0];
    assert!(sent.headers.contains_key("authorization"), "signed suggestion");
    assert_eq!(body_of(sent), json!({ "title": "Valkey as a service", "body": "Like Redis\nbut open" }));
    let no_body = c.call("polls.suggest", json!({ "title": "FTP server" })).await.unwrap();
    assert_eq!(no_body["suggestion"]["body"], Value::Null, "{no_body}");
    assert_eq!(c.call("polls.suggest", json!({ "title": "Too many ideas" })).await.unwrap(), json!({ "ok": false, "reason": "too_many" }));
    let before = requests(&log, "/v1/polls/suggestions").len();
    for bad in [json!({ "title": "abc" }), json!({ "title": "   " }), json!({}), json!({ "title": "x".repeat(201) }), json!({ "title": "Fine title", "body": "y".repeat(1001) })] {
        assert_eq!(c.call("polls.suggest", bad.clone()).await.unwrap(), json!({ "ok": false, "reason": "invalid" }), "{bad}");
    }
    assert_eq!(requests(&log, "/v1/polls/suggestions").len(), before, "an invalid suggestion never leaves the machine");
    let mine = c.call("polls.suggestions", json!({})).await.unwrap();
    assert_eq!(mine, json!({ "ok": true, "suggestions": [{ "id": "s0", "title": "Valkey", "body": null, "status": "approved", "createdAt": "2026-11-19" }] }), "{mine}");

    // The support card: off until the first fetch (the backend's live total, raised capped at
    // the goal) changes it; the change goes out and is cached.
    assert_eq!(c.call("support.get", json!({})).await.unwrap()["enabled"], false);
    let changed = common::next_event(&mut rx, "support.changed", 20, |_| true).await;
    let want = json!({ "enabled": true, "url": "https://ko-fi.com/envkit", "goal": 350, "raised": 350, "currency": "USD" });
    assert_eq!(changed, want);
    assert_eq!(c.call("support.get", json!({})).await.unwrap(), want);
    let cached: Value = serde_json::from_str(&std::fs::read_to_string(data.join("support.json")).unwrap()).unwrap();
    assert_eq!(cached, want);
    assert!(requests(&log, "/support.json").is_empty(), "the backend answered: no fallback");

    // A renderer error: a line in the app log and one error event (the same error again is
    // deduplicated).
    let report = json!({ "source": "react", "message": "Boom\nsecond line", "stack": "at Sites (app.js:1)", "url": "#/sites" });
    c.call("diagnostics.report", report.clone()).await.unwrap();
    c.call("diagnostics.report", report).await.unwrap();
    let logp = c.call("diagnostics.logPath", json!({})).await.unwrap();
    assert!(log_text(&logp).contains("[renderer] [react] @ #/sites Boom\nsecond line\nat Sites (app.js:1)"), "{}", log_text(&logp));
    let errors = || requests(&log, "/v1/events").iter().flat_map(|r| body_of(r)["events"].as_array().cloned().unwrap_or_default()).filter(|e| e["name"] == "error").collect::<Vec<_>>();
    until("the error event", 10, || !errors().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let errs = errors();
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!((errs[0]["props"]["source"].clone(), errs[0]["props"]["message"].clone(), errs[0]["props"]["url"].clone()), (json!("renderer:react"), json!("Boom\nsecond line"), json!("#/sites")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_reaches_the_backend_with_sending_off() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let (port, log) = serve(|_| (200, json!({ "polls": [], "enabled": true })));
    let url = format!("http://127.0.0.1:{port}");
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_STATS_URL", Path::new(&url)), ("ENVKIT_SUPPORT_CONFIG_URL", Path::new(&url))]).await;
    assert_eq!(c.call("polls.list", json!({})).await.unwrap(), json!({ "ok": false, "reason": "network" }));
    assert_eq!(c.call("polls.vote", json!({ "id": "1", "value": 1 })).await.unwrap(), json!({ "ok": false, "reason": "telemetry_off" }));
    assert_eq!(c.call("polls.suggest", json!({ "title": "Valkey as a service" })).await.unwrap(), json!({ "ok": false, "reason": "telemetry_off" }));
    assert_eq!(c.call("polls.suggestions", json!({})).await.unwrap(), json!({ "ok": false, "reason": "telemetry_off" }));
    assert_eq!(c.call("support.get", json!({})).await.unwrap(), json!({ "enabled": false, "url": "", "goal": 0, "raised": 0, "currency": "USD" }));
    assert_eq!(c.call("announcements.list", json!({})).await.unwrap(), json!([]));
    c.call("diagnostics.report", json!({ "source": "window.onerror", "message": "Quiet" })).await.unwrap();
    let logp = c.call("diagnostics.logPath", json!({})).await.unwrap();
    assert!(log_text(&logp).contains("[renderer] [window.onerror] Quiet"), "{}", log_text(&logp));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    assert!(!data.join("analytics.json").exists() && !data.join("support.json").exists());

    // The user language files (no network either).
    let dir = data.join("locales");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("fr.json"), r#"{"_meta":{"label":"Français","dir":"ltr"},"translation":{"nav":{"sites":"Projets"}}}"#).unwrap();
    std::fs::write(dir.join("_draft.json"), r#"{"translation":{}}"#).unwrap();
    let got = c.call("locales.setup", json!({ "en": { "nav": { "sites": "Sites" } } })).await.unwrap();
    assert_eq!(got, json!([{ "code": "fr", "label": "Français", "dir": "ltr", "translation": { "nav": { "sites": "Projets" } } }]));
    let template: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("_template.json")).unwrap()).unwrap();
    assert_eq!(template["translation"], json!({ "nav": { "sites": "Sites" } }));
    assert!(std::fs::read_to_string(dir.join("_README.md")).unwrap().contains("Drop a <code>.json file"));
}

/// A zip with one stored (uncompressed) file.
fn stored_zip(path: &Path, name: &str, body: &[u8]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    w.start_file(name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
    w.write_all(body).unwrap();
    w.finish().unwrap();
}

/// A program that appends its arguments to `<dir>/launched.txt`.
fn launcher(dir: &Path) -> PathBuf {
    let out = dir.join("launched.txt");
    if cfg!(windows) {
        let f = dir.join("launcher.cmd");
        std::fs::write(&f, format!("@echo %*>> \"{}\"\r\n", out.display())).unwrap();
        f
    } else {
        let f = dir.join("launcher.sh");
        std::fs::write(&f, format!("#!/bin/sh\necho \"$*\" >> '{}'\n", out.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        f
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outside_edits_window_and_tools_ops() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let fake = tmp.path().join("fake");
    std::fs::create_dir_all(&fake).unwrap();
    let mut exe = b"MZ".to_vec();
    exe.extend((0..4096u32).map(|i| (i % 251) as u8));
    stored_zip(&fake.join("gh.zip"), "gh_2.95.0_windows_amd64/bin/gh.exe", &exe);
    std::fs::write(fake.join("aio.exe"), &exe).unwrap();
    let gh_url = format!("file://{}", fake.join("gh.zip").display());
    let aio_url = format!("file://{}", fake.join("aio.exe").display());
    let launch = launcher(&fake);
    // The replaced downloads are checked like the real ones: each against its own sha256.
    let sha = |name: &str| format!("{:x}", sha2::Sha256::digest(std::fs::read(fake.join(name)).unwrap()));
    let (gh_sha, aio_sha) = (sha("gh.zip"), sha("aio.exe"));
    // No system gh on the daemon's PATH: "not installed" before the install must mean it.
    let path = common::path_without("gh");
    let env: Vec<(&str, &Path)> = vec![
        ("ENVKIT_GH_ZIP_URL", Path::new(&gh_url)),
        ("ENVKIT_GH_ZIP_SHA256", Path::new(&gh_sha)),
        ("ENVKIT_AIO_RUNTIMES_URL", Path::new(&aio_url)),
        ("ENVKIT_AIO_RUNTIMES_SHA256", Path::new(&aio_sha)),
        ("ENVKIT_AIO_LAUNCHER", &launch),
        ("PATH", Path::new(&path)),
    ];
    let (_d, c) = common::spawn_env(&data, &home, &env).await;
    let (_ev, mut rx) = common::event_stream(&data).await;

    // config.toml edited by hand: read again and announced (with the site list).
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let text = std::fs::read_to_string(data.join("config.toml")).unwrap().replace("tld = \"test\"", "tld = \"dev\"");
    std::fs::write(data.join("config.toml"), text).unwrap();
    common::next_event(&mut rx, "config.changed", 15, |_| true).await;
    assert_eq!(c.call("config", json!({})).await.unwrap()["tld"], "dev");
    // sites.json too: a site added by hand shows up.
    let shop = home.join("Sites").join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(data.join("sites.json"), serde_json::to_string_pretty(&json!([{ "name": "shop", "root": shop }])).unwrap()).unwrap();
    common::next_event(&mut rx, "config.changed", 15, |_| true).await;
    let st = c.call("status", json!({})).await.unwrap();
    assert!(st["sites"].as_array().unwrap().iter().any(|s| s["name"] == "shop"), "{st}");
    // A change EnvKit makes itself is not an outside edit.
    let lara = home.join("Sites").join("lara");
    std::fs::create_dir_all(lara.join("storage").join("logs")).unwrap();
    std::fs::write(lara.join("artisan"), "<?php\n").unwrap();
    std::fs::write(lara.join("composer.json"), r#"{"require":{"laravel/framework":"^12.0"}}"#).unwrap();
    std::fs::write(lara.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
    c.call("sites.add", json!({ "name": "lara", "root": lara })).await.unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while let Ok(Some(ev)) = tokio::time::timeout(end.saturating_duration_since(Instant::now()), rx.recv()).await {
        assert_ne!(ev["type"], "config.changed", "our own save was taken for an outside edit");
    }

    // MCP open_app: the window is asked to show (and open the page).
    assert_eq!(c.call("open_app", json!({ "page": "Sites" })).await.unwrap(), json!({ "ok": true, "focused": true, "page": "sites" }));
    let ev = common::next_event(&mut rx, "app.open", 5, |_| true).await;
    assert_eq!(ev, json!({ "page": "sites", "route": "/sites" }));
    assert_eq!(c.call("open_app", json!({})).await.unwrap(), json!({ "ok": true, "focused": true }));
    assert_eq!(common::next_event(&mut rx, "app.open", 5, |_| true).await, json!({ "page": null, "route": null }));
    let e = c.call("open_app", json!({ "page": "nope" })).await.unwrap_err();
    assert!(e.message.starts_with("unknown page \"nope\" — use one of: dashboard, sites"), "{}", e.message);

    // MCP laravel_dev: read, on, off (Electron's LaravelDevState each time).
    let s = c.call("laravel_dev", json!({ "name": "lara" })).await.unwrap();
    assert_eq!((s["queue"].clone(), s["vite"].clone()), (json!("off"), json!("off")), "{s}");
    let on = c.call("laravel_dev", json!({ "name": "lara", "enabled": true })).await.unwrap();
    assert_eq!((on["enabled"].clone(), on["queue"].clone(), on["vite"].clone()), (json!(true), json!("on"), json!("on")), "{on}");
    let off = c.call("laravel_dev", json!({ "name": "lara", "enabled": false })).await.unwrap();
    assert_eq!((off["queue"].clone(), off["vite"].clone()), (json!("off"), json!("off")), "{off}");
    assert_eq!(c.call("laravel_dev", json!({ "name": "shop" })).await.unwrap_err().message, "Laravel dev is only available for Laravel sites");

    // Tools → GitHub CLI: Windows installs from the (fake) zip with its steps live; elsewhere the
    // install is refused as in Electron.
    let st = c.call("gh.status", json!({})).await.unwrap();
    assert_eq!((st["installed"].clone(), st["source"].clone()), (json!(false), Value::Null), "{st}");
    if cfg!(windows) {
        let st = c.call("gh.install", json!({ "opId": "gh-1" })).await.unwrap();
        assert_eq!((st["installed"].clone(), st["source"].clone()), (json!(true), json!("bundled")), "{st}");
        assert!(data.join("tools").join("gh").join("bin").join("gh.exe").is_file());
        common::next_event(&mut rx, "progress", 5, |d| d["opId"] == "gh-1" && d["message"] == "Downloading GitHub CLI…").await;
        common::next_event(&mut rx, "progress", 5, |d| d["opId"] == "gh-1" && d["message"] == "GitHub CLI installed.").await;
        assert_eq!(c.call("gh.status", json!({})).await.unwrap()["installed"], true);
        let panel = c.call("cli.panelStatus", json!({})).await.unwrap();
        assert_eq!((panel["gh"].clone(), panel["ghInfo"].clone()), (json!(true), c.call("gh.status", json!({})).await.unwrap()), "{panel}");
        // The MCP install_dev_tool gh: the same install again (idempotent), its status back.
        let st = c.call("install_dev_tool", json!({ "tool": "gh" })).await.unwrap();
        assert_eq!((st["installed"].clone(), st["source"].clone()), (json!(true), json!("bundled")), "{st}");
        assert_eq!(c.call("dev_tools_status", json!({})).await.unwrap()["gh"], c.call("gh.status", json!({})).await.unwrap());
    } else {
        assert_eq!(c.call("gh.install", json!({})).await.unwrap_err().message, "GitHub CLI install is only supported on Windows.");
    }

    // The Git Bash context menu status is read-only (the test machine's own registry on Windows).
    let ctx = c.call("git.contextMenuStatus", json!({})).await.unwrap();
    if cfg!(windows) {
        assert!(ctx.is_boolean(), "{ctx}");
    } else {
        assert_eq!(ctx, json!(false));
    }

    // All-in-One Runtimes: Windows downloads to a fresh temp file and launches it (a recorder
    // here, never the elevated installer); elsewhere false.
    let launched = c.call("runtime.installAioRuntimes", json!({})).await.unwrap();
    if cfg!(windows) {
        assert_eq!(launched, json!(true));
        let line = std::fs::read_to_string(fake.join("launched.txt")).unwrap();
        assert!(line.contains("envkit-aio-runtimes-") && line.trim_end().ends_with(".exe"), "{line}");
    } else {
        assert_eq!(launched, json!(false));
        assert!(!fake.join("launched.txt").exists());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn port_warning_stops_only_envkits_own_leftover() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let (_d, c) = common::spawn(&data, &home).await;
    assert_eq!(c.call("ports.conflict", json!({})).await.unwrap(), Value::Null);
    assert_eq!(c.call("ports.stopConflict", json!({})).await.unwrap(), json!({ "stopped": false }));
    let http = c.call("ports.get", json!({})).await.unwrap()["nginxHttp"].as_u64().unwrap() as u16;

    // A foreign program (this test) on the HTTP port: reported, never stopped.
    let foreign = std::net::TcpListener::bind(("127.0.0.1", http)).unwrap();
    let me = std::process::id();
    let w = c.call("ports.conflict", json!({})).await.unwrap();
    assert_eq!((w["port"].clone(), w["pid"].clone(), w["ours"].clone()), (json!(http), json!(me), json!(false)), "{w}");
    assert!(w["message"].as_str().unwrap().starts_with(&format!("Port {http} is in use by ")), "{w}");
    let example = if cfg!(target_os = "linux") { "" } else { " (e.g. Laravel Herd or Laragon)" };
    assert!(w["message"].as_str().unwrap().ends_with(&format!("not EnvKit nginx. Stop the other web server{example} and click Re-apply.")), "{w}");
    let r = c.call("ports.stopConflict", json!({})).await.unwrap();
    assert_eq!((r["stopped"].clone(), r["pid"].clone()), (json!(false), json!(me)), "{r}");
    assert!(r["error"].as_str().unwrap().contains("is not one of EnvKit's programs, so EnvKit won't stop it."), "{r}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", http)).is_ok(), "the foreign listener is untouched");

    // ports.close needs the program's own path, and refuses a kind it doesn't know (this test).
    let h = c.call("ports.holder", json!({ "port": http })).await.unwrap();
    assert_eq!((h["closable"].clone(), h["holders"][0]["pid"].clone()), (json!(false), json!(me)), "{h}");
    assert!(c.call("ports.close", json!({ "port": http, "exe": "/not/this/one" })).await.is_err());
    assert!(c.call("ports.close", json!({ "port": http, "exe": h["holders"][0]["exe"] })).await.is_err());
    let other = c.call("ports.close", json!({ "port": http, "exe": h["holders"][0]["exe"], "pid": 1 })).await.unwrap_err().to_string();
    assert!(other.contains("Another program took port"), "{other}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", http)).is_ok(), "still untouched");
    // A web server's other port: only the taken one moves.
    let s = c.call("ports.suggest", json!({ "key": "nginx" })).await.unwrap();
    assert_eq!(s["current"][0], json!(http), "{s}");
    assert!(s["patch"]["nginxHttp"].as_u64().unwrap() >= 8080 && s["patch"].get("nginxSsl").is_none(), "{s}");
    drop(foreign);
    assert_eq!(c.call("ports.holder", json!({ "port": http })).await.unwrap()["holders"], json!([]));

    // Another port for a database: the next one up nobody holds.
    let mysql = c.call("ports.get", json!({})).await.unwrap()["mysql"].as_u64().unwrap();
    let s = c.call("ports.suggest", json!({ "key": "mysql" })).await.unwrap();
    assert_eq!((s["key"].clone(), s["current"].clone()), (json!("mysql"), json!(mysql)), "{s}");
    let next = s["port"].as_u64().unwrap() as u16;
    assert!(u64::from(next) > mysql, "{s}");
    let held = std::net::TcpListener::bind(("127.0.0.1", next)).unwrap();
    let after = c.call("ports.suggest", json!({ "key": "mysql" })).await.unwrap();
    assert!(after["port"].as_u64().unwrap() > u64::from(next), "a port a program took is skipped: {after}");
    drop(held);
    assert!(c.call("ports.suggest", json!({ "key": "nginxHttp" })).await.is_err());

    // The system's copy of a server EnvKit also runs (Linux: /usr/bin/redis-server, which the
    // redis manifest resolves to when none is installed in the data folder), started outside
    // EnvKit: the distro's own service looks exactly like this. It was reported as "an earlier
    // EnvKit redis-server" and Stop it ended it; only an image inside this data folder's
    // `services` is EnvKit's (the unit test in pid_file.rs covers that side).
    #[cfg(target_os = "linux")]
    {
        /// Ends the leftover whatever happens, so a failed step can't leave it running.
        struct Reap(std::process::Child);
        impl Drop for Reap {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let Some(redis) = ["/usr/bin/redis-server", "/usr/local/bin/redis-server"].into_iter().map(PathBuf::from).find(|p| p.is_file()) else {
            return common::skip("a foreign server on a port needs the distribution's redis-server");
        };
        // Debian's redis-server is a link to redis-check-rdb: the image the OS reports.
        let image = std::fs::canonicalize(&redis).unwrap().file_name().unwrap().to_string_lossy().into_owned();
        let args = ["--port", &http.to_string(), "--bind", "127.0.0.1", "--save", "", "--appendonly", "no"].map(String::from);
        let mut child = Reap(std::process::Command::new(&redis).args(&args).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
        let pid = child.0.id();
        until("redis-server listening", 10, || std::net::TcpStream::connect(("127.0.0.1", http)).is_ok()).await;
        let w = c.call("ports.conflict", json!({})).await.unwrap();
        assert_eq!((w["pid"].clone(), w["ours"].clone(), w["process"].clone()), (json!(pid), json!(false), json!(image)), "{w}");
        let r = c.call("ports.stopConflict", json!({})).await.unwrap();
        assert_eq!((r["stopped"].clone(), r["pid"].clone()), (json!(false), json!(pid)), "{r}");
        assert!(r["error"].as_str().unwrap().contains("is not one of EnvKit's programs, so EnvKit won't stop it."), "{r}");
        std::thread::sleep(Duration::from_millis(500));
        assert!(child.0.try_wait().unwrap().is_none(), "the system's redis-server was ended");
        assert!(std::net::TcpStream::connect(("127.0.0.1", http)).is_ok(), "the system's redis-server no longer listens");
    }
}

/// Windows: every service is in a kill-on-close job, so no process a pid file names can have
/// outlived the daemon that wrote it: the files are removed at the daemon's start, before any
/// start could take the pid's new owner (the user's terminal, this daemon) for a leftover.
/// Elsewhere a service can outlive the daemon, so the files stay for the checked cleanup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pid_files_of_an_earlier_run_are_cleared_at_start_on_windows() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let run = data.join("run");
    std::fs::create_dir_all(run.join("nginx")).unwrap();
    // A dev server's and a restricted service's file, both naming this test process.
    let me = std::process::id().to_string();
    for f in ["dev-shop.pid", "postgres.pid"] {
        std::fs::write(run.join(f), &me).unwrap();
    }
    std::fs::write(run.join("nginx").join("nginx.pid"), &me).unwrap();
    std::fs::write(run.join("keep.txt"), "x").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    assert_eq!(c.call("ports.conflict", json!({})).await.unwrap(), Value::Null);
    for f in ["dev-shop.pid", "postgres.pid"] {
        assert_eq!(run.join(f).exists(), !cfg!(windows), "{f}");
    }
    assert!(run.join("keep.txt").exists() && run.join("nginx").join("nginx.pid").exists(), "only run/*.pid is EnvKit's to clear");
}
