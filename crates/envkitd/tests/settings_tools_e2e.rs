//! Settings and Tools pages end to end against the real envkitd: editors, the language
//! folder, the app log, local DNS, Rate EnvKit (a fake analytics backend checks the app gate,
//! the install signature and the registration proof-of-work; updates are in update_e2e.rs), the CLI panel, PIE (the real mirror download),
//! share names / stop / your own domain (a fake broker), elevation and Cmder off Windows, and the data folder (use existing, then move) with
//! the pointer file in the test's folder. Nothing reaches a real backend or the real pointer.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use envkit_core::base::broker_protocol as proto;
use serde_json::{json, Value};
use sha2::Digest;

/// One request a fake backend received: method, path, headers (lower-case), body.
#[derive(Debug, Clone)]
struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

type Log = Arc<Mutex<Vec<Req>>>;

/// A tiny HTTP/1.1 server: `answer(req)` gives (status, content type, body).
fn serve(answer: impl Fn(&Req) -> (u16, &'static str, Vec<u8>) + Send + Sync + 'static) -> (u16, Log) {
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
                let (status, ty, out) = answer(&req);
                let mut w = s;
                let _ = write!(w, "HTTP/1.1 {status} X\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
                let _ = w.write_all(&out);
            });
        }
    });
    (port, log)
}

/// The app gate and (when `install` is given) the install signature, checked as the broker does.
fn check_signed(r: &Req, install: Option<(&str, &str)>) {
    let ua = r.headers.get("user-agent").unwrap();
    assert!(regex_lite_ua(ua), "user agent {ua}");
    let gate: Vec<&str> = r.headers.get("x-envkit-client").unwrap().split(':').collect();
    assert_eq!(gate.len(), 4);
    assert_eq!(gate[3], proto::hmac_hex(proto::app_secret(), &proto::canonical_request(&r.method, &r.path, gate[1], gate[2], &r.body)), "app gate of {}", r.path);
    if let Some((id, secret)) = install {
        let auth = r.headers.get("authorization").unwrap();
        let rest = auth.strip_prefix(&format!("EnvKit {id}:")).unwrap();
        let (ts, mac) = rest.split_once(':').unwrap();
        assert_eq!(mac, proto::hmac_hex(secret, &proto::canonical_request(&r.method, &r.path, ts, id, &r.body)), "install signature of {}", r.path);
    } else {
        assert!(!r.headers.contains_key("authorization"), "{} is anonymous", r.path);
    }
}

fn regex_lite_ua(ua: &str) -> bool {
    let Some(rest) = ua.strip_prefix("EnvKit/") else { return false };
    let Some((ver, tail)) = rest.split_once(" (") else { return false };
    !ver.is_empty() && tail.ends_with(')') && tail.trim_end_matches(')').split("; ").count() == 2
}

fn pow_ok(challenge: &str, solution: &str, bits: u32) -> bool {
    proto::has_leading_zero_bits(&sha2::Sha256::digest(format!("{challenge}:{solution}").as_bytes()), bits)
}

fn json_of(r: &Req) -> Value {
    serde_json::from_str(&r.body).unwrap_or(Value::Null)
}

fn recorder(dir: &Path) -> std::path::PathBuf {
    let out = dir.join("recorded.txt");
    if cfg!(windows) {
        let f = dir.join("recorder.cmd");
        std::fs::write(&f, format!("@echo %*>> \"{}\"\r\n", out.display())).unwrap();
        f
    } else {
        let f = dir.join("recorder.sh");
        std::fs::write(&f, format!("#!/bin/sh\necho \"$*\" >> '{}'\n", out.display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        f
    }
}

fn recorded(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("recorded.txt")).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_and_tools_ops() {
    // Elapsed time per section (cargo test -- --nocapture shows it): the PIE step downloads.
    let started = std::time::Instant::now();
    let lap = |what: &str| eprintln!("w5-step {what} {:.1}s", started.elapsed().as_secs_f64());
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, run) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("run"));
    for d in [&data, &home, &run, &run.join("resolver")] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();

    // The share broker: register (challenge 8 bits), names list / release.
    let names = Arc::new(Mutex::new(vec!["demo-site".to_string(), "blog-two".to_string()]));
    let names2 = names.clone();
    let (broker_port, broker) = serve(move |r| {
        let body = json_of(r);
        let out = match r.path.as_str() {
            "/v1/register/challenge" => json!({ "challenge": "chal-1", "difficulty": 8 }),
            "/v1/register" if pow_ok("chal-1", body["solution"].as_str().unwrap_or(""), 8) => json!({ "installId": "inst-1", "secret": "broker-secret" }),
            "/v1/names/list" => json!({ "names": names2.lock().unwrap().iter().map(|n| json!({ "subdomain": n, "hostname": format!("{n}.envkit.net"), "claimedAt": null, "lastUsedAt": null, "inUse": n == "blog-two" })).collect::<Vec<_>>(), "max": 3 }),
            "/v1/names/release" => {
                let n = body["subdomain"].as_str().unwrap_or("").to_string();
                if n == "blog-two" {
                    return (409, "application/json", br#"{"code":"in_use","message":"That name is serving a share. Stop it first."}"#.to_vec());
                }
                names2.lock().unwrap().retain(|x| *x != n);
                json!({})
            }
            _ => return (400, "application/json", br#"{"message":"bad request"}"#.to_vec()),
        };
        (200, "application/json", out.to_string().into_bytes())
    });
    // The analytics backend.
    let (stats_port, stats) = serve(move |r| {
        let body = json_of(r);
        let out = match r.path.as_str() {
            "/v1/register/challenge" => json!({ "challenge": "stats-c", "difficulty": 6 }),
            "/v1/register" if pow_ok("stats-c", body["solution"].as_str().unwrap_or(""), 6) => json!({ "installSecret": "stats-secret", "heartbeatSeconds": 90 }),
            "/v1/events" => json!({ "ok": true }),
            _ => return (400, "application/json", b"{}".to_vec()),
        };
        (200, "application/json", out.to_string().into_bytes())
    });
    let rec = recorder(&run);
    let (pointer, resolver) = (run.join("datadir-pointer"), run.join("resolver"));
    let (broker_url, stats_url) = (format!("http://127.0.0.1:{broker_port}"), format!("http://127.0.0.1:{stats_port}"));
    // No system gh on the daemon's PATH: the CLI panel's "gh: false" must mean EnvKit has none.
    let path = common::path_without("gh");
    let env: Vec<(&str, &Path)> = vec![
        ("ENVKIT_SHARE_BROKER", Path::new(&broker_url)),
        ("ENVKIT_STATS_URL", Path::new(&stats_url)),
        ("ENVKIT_TELEMETRY_FORCE", Path::new("1")),
        ("ENVKIT_DATADIR_POINTER", &pointer),
        ("ENVKIT_DNS_FLUSH_RECORDER", &rec),
        ("ENVKIT_EDITOR_OPENER", &rec),
        ("ENVKIT_RESOLVER_DIR", &resolver),
        ("PATH", Path::new(&path)),
    ];
    // ENVKIT_NO_TELEMETRY is not passed: the daemon gets only what spawn_env sets.
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;
    let call = |name: &'static str, p: Value| {
        let c = &c;
        async move { c.call(name, p).await.unwrap_or_else(|e| panic!("{name}: {}", e.message)) }
    };

    lap("before editors, locales, the app log");
    // ── editors, locales, the app log ─────────────────────────────────────────────────
    // Startup → Browser: whatever this machine has, each with an id and a name, and the choice is
    // stored in config.toml, where the window reads it (envkit-releases#272).
    let browsers = call("browsers.list", json!({})).await;
    assert!(browsers.as_array().unwrap().iter().all(|b| b["id"].is_string() && b["name"].is_string()), "{browsers}");
    let eds = call("editors.detect", json!({})).await;
    assert_eq!(eds[0], json!({ "id": "system", "name": "System default", "available": true }));
    assert!(eds.as_array().unwrap().iter().any(|e| e["id"] == "vscode" && e["name"] == "VS Code" && e["available"].is_boolean()));
    assert_eq!(call("locales.openFolder", json!({})).await, Value::Null);
    assert!(data.join("locales").is_dir());
    // One opener at a time: two recorder.cmd appending to the same file together lose a line
    // on Windows (cmd can't open a file the other one holds).
    common::until("the folder opener ran", || recorded(&run).contains("locales")).await;
    let log = call("diagnostics.logPath", json!({})).await;
    assert!(log.as_str().unwrap().ends_with("envkitd.log"), "{log}");
    call("diagnostics.openLog", json!({})).await;
    common::until("the log opener ran", || recorded(&run).contains("envkitd.log")).await;
    let r = recorded(&run);
    assert!(r.lines().any(|l| l.starts_with("system ") && l.ends_with("locales")), "{r}");
    assert!(r.lines().any(|l| l.starts_with("file ") && l.ends_with("envkitd.log")), "{r}");

    lap("before local DNS");
    // ── local DNS ─────────────────────────────────────────────────────────────────────
    std::fs::write(run.join("resolver").join("test"), "nameserver 127.0.0.1\nport 1\n").unwrap();
    let dns = call("dns.status", json!({})).await;
    assert_eq!(dns["platform"], json!(proto::node_platform()));
    assert_eq!(dns["tld"], json!("test"));
    assert_eq!(dns["resolverDir"], json!(run.join("resolver")));
    if cfg!(target_os = "linux") {
        assert_eq!(dns["resolver"], json!({ "mode": "auto", "enabled": false, "listening": false, "port": 15353, "tld": "test", "osConfigured": false, "error": null }));
    }
    if cfg!(target_os = "macos") {
        assert_eq!(dns["conflicts"][0]["domain"], json!("test"));
        assert_eq!(dns["conflicts"][0]["dead"], json!(true));
    } else {
        assert_eq!(dns["conflicts"], json!([]));
    }
    let flushed = call("dns.flush", json!({})).await;
    if cfg!(target_os = "linux") {
        assert_eq!(flushed, json!({ "flushed": false }));
        assert!(!recorded(&run).contains("dns-flush"));
    } else {
        assert_eq!(flushed, json!({ "flushed": true }));
        let want = if cfg!(windows) { "dns-flush ipconfig /flushdns" } else { "dns-flush killall -HUP mDNSResponder" };
        assert!(recorded(&run).contains(want), "{}", recorded(&run));
    }

    lap("before Rate EnvKit");
    // ── Rate EnvKit ───────────────────────────────────────────────────────────────────
    let st = call("feedback.state", json!({})).await;
    assert_eq!((st["given"].clone(), st["prompted"].clone(), st["lastSentMs"].clone()), (json!(false), json!(false), json!(0)));
    let st = call("feedback.touch", json!({ "active": true })).await;
    assert_eq!((st["activeDays"].clone(), st["freshVersion"].clone()), (json!(1), json!(true)));
    call("feedback.markPrompted", json!({})).await;
    assert_eq!(call("feedback.state", json!({})).await["prompted"], json!(true));
    assert_eq!(call("feedback.send", json!({ "rating": 0 })).await, json!({ "ok": false, "error": "Pick a rating first." }));
    assert_eq!(call("feedback.send", json!({ "rating": 4, "message": "  Nice app  " })).await, json!({ "ok": true }));
    let st = call("feedback.state", json!({})).await;
    assert_eq!(st["given"], json!(true));
    assert!(st["lastSentMs"].as_u64().unwrap() > 1_700_000_000_000);
    assert_eq!(call("feedback.requestFeature", json!({ "title": "Dark tray", "details": "please" })).await, json!({ "ok": true }));
    {
        let reqs = stats.lock().unwrap().clone();
        let paths: Vec<&str> = reqs.iter().map(|r| r.path.as_str()).collect();
        // Ten seconds after its start the daemon sends its own launch event and heartbeats to the
        // same server, so on a slow machine they are in this list too.
        assert_eq!(paths[..2], ["/v1/register/challenge", "/v1/register"], "{paths:?}");
        assert_eq!(paths.iter().filter(|p| p.starts_with("/v1/register")).count(), 2, "registered once: {paths:?}");
        let sent: Vec<&Req> = reqs.iter().filter(|r| r.path == "/v1/events" && json_of(r)["events"][0]["name"] == json!("feedback")).collect();
        assert_eq!(sent.len(), 2, "one event per message: {paths:?}");
        check_signed(&reqs[0], None);
        check_signed(&reqs[1], None);
        let reg = json_of(&reqs[1]);
        let id = reg["installId"].as_str().unwrap().to_string();
        assert_eq!(reg["hwid"], json!(std::fs::read_to_string(data.join("machine-id")).unwrap()));
        check_signed(sent[0], Some((&id, "stats-secret")));
        check_signed(sent[1], Some((&id, "stats-secret")));
        assert_eq!(json_of(sent[0])["events"][0]["props"], json!({ "rating": 4, "message": "Nice app" }));
        assert_eq!(json_of(sent[1])["events"][0]["props"], json!({ "kind": "feature", "rating": 0, "message": "Dark tray\n\nplease" }));
        let ident: Value = serde_json::from_str(&std::fs::read_to_string(data.join("analytics.json")).unwrap()).unwrap();
        assert_eq!((ident["installId"].as_str(), ident["secret"].as_str()), (Some(id.as_str()), Some("stats-secret")));
        // Electron's writeStore after a register: these keys in this order, seenAnnouncements
        // always there, registeredAt as toISOString, JSON.stringify(…, null, 2) (no newline).
        let text = std::fs::read_to_string(data.join("analytics.json")).unwrap();
        let keys: Vec<&str> = ident.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(&keys[..4], ["installId", "secret", "registeredAt", "seenAnnouncements"], "{text}");
        assert!(ident["seenAnnouncements"].is_array(), "{text}");
        let at = ident["registeredAt"].as_str().unwrap();
        assert!(at.len() == 24 && at.ends_with('Z') && at.as_bytes()[19] == b'.', "{at}");
        assert_eq!(text, serde_json::to_string_pretty(&ident).unwrap());
    }
    let ms: Value = serde_json::from_str(&std::fs::read_to_string(data.join("machine-state.json")).unwrap()).unwrap();
    assert_eq!((ms["FeedbackPrompted"].as_str(), ms["FeedbackGiven"].as_str()), (Some("1"), Some("1")));

    lap("before Tools: CLI panel, PIE");
    // ── Tools: CLI panel, PIE ─────────────────────────────────────────────────────────
    let cli = call("cli.panelStatus", json!({})).await;
    assert!(cli["git"]["installed"].is_boolean() && cli["gh"] == json!(false) && cli["laravel"].is_boolean(), "{cli}");
    assert_eq!(cli["gitContextMenu"], if cfg!(windows) && cli["git"]["installed"] == json!(true) { json!(false) } else { Value::Null });
    assert_eq!(call("pie.status", json!({})).await["installed"], json!(false));
    let pie = call("pie.install", json!({})).await;
    assert_eq!(pie["installed"], json!(true), "{pie}");
    let phar = data.join("tools").join("pie").join("pie.phar");
    assert!(std::fs::metadata(&phar).unwrap().len() > 100_000);
    assert!(data.join("tools").join("pie").join(if cfg!(windows) { "pie.bat" } else { "pie" }).is_file());

    lap("before sharing");
    // ── sharing ───────────────────────────────────────────────────────────────────────
    assert_eq!(call("share.state", json!({})).await, json!([]));
    let listed = call("share.listNames", json!({})).await;
    assert_eq!(listed["max"], json!(3));
    assert_eq!(listed["names"][0]["subdomain"], json!("demo-site"));
    assert_eq!(listed["names"][1]["inUse"], json!(true));
    call("share.releaseName", json!({ "subdomain": "demo-site" })).await;
    assert_eq!(*names.lock().unwrap(), vec!["blog-two".to_string()]);
    let e = c.call("share.releaseName", json!({ "subdomain": "blog-two" })).await.unwrap_err();
    assert_eq!(e.message, "That name is serving a share. Stop it first.");
    let before = broker.lock().unwrap().len();
    call("share.releaseName", json!({ "subdomain": "x" })).await; // not a valid name: no call
    {
        let reqs = broker.lock().unwrap().clone();
        assert_eq!(reqs.len(), before);
        assert_eq!(reqs.iter().map(|r| r.path.as_str()).collect::<Vec<_>>(), ["/v1/register/challenge", "/v1/register", "/v1/names/list", "/v1/names/release", "/v1/names/release"]);
        assert_eq!(json_of(&reqs[0])["hwid"], json!(std::fs::read_to_string(data.join("machine-id")).unwrap()));
        assert_eq!(json_of(&reqs[1])["platform"], json!(proto::node_platform()));
        check_signed(&reqs[1], None);
        for r in &reqs[2..] {
            check_signed(r, Some(("inst-1", "broker-secret")));
        }
        let ident: Value = serde_json::from_str(&std::fs::read_to_string(data.join("share.json")).unwrap()).unwrap();
        assert_eq!(ident["installId"], json!("inst-1"));
    }
    // A share's Vite hot file goes back to local development on Stop, while Vite still answers.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let vite = format!("http://{}", listener.local_addr().unwrap());
    let site = tmp.path().join("Sites").join("shop");
    std::fs::create_dir_all(site.join("public")).unwrap();
    std::fs::write(site.join("public").join("index.php"), "<?php echo 1;").unwrap();
    call("sites.add", json!({ "name": "shop", "root": site, "docRoot": "public" })).await;
    std::fs::write(site.join("public").join("hot"), "https://shop-demo.envkit.net").unwrap();
    std::fs::write(site.join("public").join(envkit_core::base::identity::IDENTITY.parked_hot), &vite).unwrap();
    call("share.stop", json!({ "name": "shop" })).await;
    assert_eq!(std::fs::read_to_string(site.join("public").join("hot")).unwrap(), vite);
    assert!(!site.join("public").join(envkit_core::base::identity::IDENTITY.parked_hot).exists());
    // Your own domain: what earlier shares left waits for a token (Electron's vault file can't be read here).
    assert_eq!(call("share.ownDomain.status", json!({})).await, json!({ "connected": false, "canStore": true, "tokenStorage": "encrypted", "pending": [] }));
    let entry = json!({ "hostname": "demo.example.com", "site": "shop", "zoneId": "z1", "accountId": "a1", "tunnelName": "envkit-share-ab12", "tunnelId": "t1", "recordId": null });
    std::fs::write(data.join("own-domain-shares.json"), json!({ "version": 1, "entries": [entry] }).to_string()).unwrap();
    std::fs::write(data.join("own-domain-credentials.bin"), "c2VjcmV0").unwrap();
    let pending = json!([{ "hostname": "demo.example.com", "site": "shop", "reason": "no-token" }]);
    assert_eq!(call("share.ownDomain.status", json!({})).await["pending"], pending);
    assert_eq!(call("share.ownDomain.retry", json!({})).await, pending);
    call("share.ownDomain.disconnect", json!({})).await;
    assert!(!data.join("own-domain-credentials.bin").exists());
    assert!(data.join("own-domain-shares.json").exists(), "the ledger stays until it is cleaned up");

    lap("before Windows-only parts, answered as Electron does elsewhere");
    // ── Windows-only parts, answered as Electron does elsewhere ───────────────────────
    let el = call("elevation.status", json!({})).await;
    assert_eq!(el["supported"], json!(cfg!(windows)));
    assert_eq!((el["accountMismatch"].as_bool(), el["launchedBy"].clone()), (Some(false), Value::Null));
    if !cfg!(windows) {
        assert_eq!(c.call("elevation.setRunAsUser", json!({ "on": true })).await.unwrap_err().message, "Only applies on Windows.");
        assert_eq!(c.call("git.setContextMenu", json!({ "enable": true })).await.unwrap_err().message, "The Git Bash context menu is Windows-only.");
        assert_eq!(call("cmder.status", json!({})).await["installed"], json!(false));
        assert_eq!(call("cmder.listAliases", json!({})).await, json!([]));
        assert_eq!(call("cmder.wtStatus", json!({})).await["installed"], json!(false));
        assert_eq!(c.call("cmder.install", json!({})).await.unwrap_err().message, "Cmder is only available on Windows.");
    }

    lap("before the data folder: use an existing one, then move this one");
    // ── the data folder: use an existing one, then move this one ──────────────────────
    let e = c.call("settings.useExistingDataDir", json!({ "dir": tmp.path().join("nope") })).await.unwrap_err();
    assert_eq!(e.message, "That folder does not exist. Pick the data folder from your previous install.");
    let other = tmp.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let e = c.call("settings.useExistingDataDir", json!({ "dir": other })).await.unwrap_err();
    assert!(e.message.starts_with("That folder doesn't look like an EnvKit data directory"), "{}", e.message);
    assert_eq!(call("settings.useExistingDataDir", json!({ "dir": data })).await["message"], json!("EnvKit is already using that data directory."));
    std::fs::write(other.join("config.toml"), "").unwrap();
    let r = call("settings.useExistingDataDir", json!({ "dir": other })).await;
    assert_eq!(r, json!({ "ok": true, "message": "Now using the existing data directory — restarting EnvKit to load it…", "path": other }));
    assert_eq!(std::fs::read_to_string(&pointer).unwrap(), other.to_string_lossy());
    let e = c.call("settings.relocateDataDir", json!({ "dir": other })).await.unwrap_err();
    assert_eq!(e.message, "Choose an empty (or non-existent) target folder.");
    let moved = tmp.path().join("moved").join("EnvKit");
    let r = call("settings.relocateDataDir", json!({ "dir": moved })).await;
    assert_eq!(r, json!({ "ok": true, "message": "Data directory moved — restarting EnvKit to use the new location…", "path": moved, "restartRequired": true }));
    assert_eq!(std::fs::read_to_string(&pointer).unwrap(), moved.to_string_lossy());
    assert!(moved.join("config.toml").is_file() && moved.join("tools").join("pie").join("pie.phar").is_file());
    // Unix renames the folder in place; Windows copies (the daemon's open files) and removes it.
    #[cfg(unix)]
    assert!(!data.join("config.toml").exists(), "the old folder is gone (renamed in place)");
    // the daemon still runs on the old folder: a second move waits for the restart
    let e = c.call("settings.relocateDataDir", json!({ "dir": tmp.path().join("again") })).await.unwrap_err();
    assert!(e.message.starts_with("The data directory was moved to") && e.message.contains("Restart EnvKit"), "{}", e.message);
    // also a move back to the old folder, which would otherwise be "already there"
    let e = c.call("settings.relocateDataDir", json!({ "dir": data })).await.unwrap_err();
    assert!(e.message.starts_with("The data directory was moved to"), "{}", e.message);
    lap("done");
}

/// Tools → Environment offers EnvKit's own GitHub CLI once it is installed, unticked, and ticking
/// it writes its folder to PATH.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_github_cli_can_be_put_on_path() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    common::auto_park_off(&data);
    let (_daemon, c) = common::spawn(&data, &home).await;
    let gh = |info: &Value| info["candidates"].as_array().unwrap().iter().find(|c| c["id"] == "gh:bin").cloned();

    let info = c.call("env.info", json!({})).await.unwrap();
    assert!(gh(&info).is_none(), "nothing to offer before it is installed: {info}");

    let bin = data.join("tools").join("gh").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("gh.exe"), b"").unwrap();
    let info = c.call("env.info", json!({})).await.unwrap();
    assert!(gh(&info).is_none(), "a broken download is not offered: {info}");

    std::fs::write(bin.join("gh.exe"), b"MZ\x90\x00").unwrap();
    let info = c.call("env.info", json!({})).await.unwrap();
    let entry = gh(&info).unwrap_or_else(|| panic!("offered: {info}"));
    assert_eq!((entry["label"].clone(), entry["service"].clone()), (json!("GitHub CLI"), json!("gh")));
    assert!(Path::new(entry["path"].as_str().unwrap()).ends_with("tools/gh/bin"), "{entry}");
    assert!(!info["selected"].as_array().unwrap().contains(&json!("gh:bin")), "unticked until the user ticks it: {info}");

    c.call("env.addToPath", json!({ "ids": ["gh:bin"] })).await.unwrap();
    let info = c.call("env.info", json!({})).await.unwrap();
    assert!(info["selected"].as_array().unwrap().contains(&json!("gh:bin")), "{info}");
    assert!(info["paths"].as_array().unwrap().contains(&entry["path"]), "{info}");
    if cfg!(windows) {
        let written = std::fs::read_to_string(home.join("path-target").join("user.path")).unwrap();
        assert!(written.split(';').any(|d| d == entry["path"].as_str().unwrap()), "{written}");
    }
}
