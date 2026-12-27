//! The analytics client and the error reporter through the real daemon, against a local fake
//! stats backend (never stats.envkit.net): registration with the proof-of-work and the register
//! payload, `launch` and `install`, the heartbeat with the buffered feature events (the renderer's
//! allow-listed ones, the engine's, the CLI's queued runs) and the UI language, a 401 that
//! re-registers and resends, error events for failed ops and shell errors with Electron's benign
//! filter, Rate EnvKit, the `exit` flush on daemon.stop; and the opt-outs (ENVKIT_NO_TELEMETRY,
//! ENVKIT_NO_ERROR_REPORTING) and a debug build's default (nothing sent).
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::Digest;

#[derive(Debug, Clone)]
struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Value,
}

type Log = Arc<Mutex<Vec<Req>>>;

/// A tiny HTTP/1.1 server: `answer(req)` gives (status, body JSON).
fn serve(answer: impl Fn(&Req) -> (u16, Value) + Send + Sync + 'static) -> (String, Log) {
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
                let req = Req { method: parts.next().unwrap_or("").into(), path: parts.next().unwrap_or("").into(), headers, body: serde_json::from_slice(&body).unwrap_or(Value::Null) };
                log.lock().unwrap().push(req.clone());
                let (status, out) = answer(&req);
                let out = out.to_string();
                let mut w = s;
                let _ = write!(w, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
            });
        }
    });
    (format!("http://127.0.0.1:{port}"), log)
}

fn pow_ok(challenge: &str, solution: &str, bits: u32) -> bool {
    envkit_core::base::broker_protocol::has_leading_zero_bits(&sha2::Sha256::digest(format!("{challenge}:{solution}").as_bytes()), bits)
}

fn requests(log: &Log, path: &str) -> Vec<Req> {
    log.lock().unwrap().iter().filter(|r| r.path == path).cloned().collect()
}

/// Every event the backend took from /v1/events (in order).
fn posted(log: &Log) -> Vec<Value> {
    requests(log, "/v1/events").iter().filter(|r| r.headers.contains_key("authorization")).flat_map(|r| r.body["events"].as_array().cloned().unwrap_or_default()).collect()
}

fn names(events: &[Value]) -> Vec<String> {
    events.iter().map(|e| e["name"].as_str().unwrap_or_default().to_string()).collect()
}

fn dirs(tmp: &Path) -> (PathBuf, PathBuf) {
    let (data, home) = (tmp.join("data"), tmp.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let p = common::free_port;
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n", p(), p())).unwrap();
    (data, home)
}

async fn until(what: &str, secs: u64, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The fake backend: difficulty 6, heartbeats every 1 s asked (the client waits at least 5 s);
/// `reject_beat` answers the next heartbeat 401 once.
fn backend(reject_beat: Arc<AtomicBool>) -> (String, Log) {
    let registers = Arc::new(Mutex::new(0u32));
    serve(move |r| {
        let out = match (r.method.as_str(), r.path.as_str()) {
            ("POST", "/v1/register/challenge") => json!({ "challenge": "w22-c", "difficulty": 6 }),
            ("POST", "/v1/register") if pow_ok("w22-c", r.body["solution"].as_str().unwrap_or(""), 6) => {
                let mut n = registers.lock().unwrap();
                *n += 1;
                json!({ "installSecret": format!("w22-secret-{n}"), "heartbeatSeconds": 1 })
            }
            ("POST", "/v1/events") => json!({ "ok": true }),
            ("POST", "/v1/heartbeat") if reject_beat.swap(false, Ordering::SeqCst) => return (401, json!({ "error": "bad_signature" })),
            ("POST", "/v1/heartbeat") => json!({ "heartbeatSeconds": 1, "announcements": [] }),
            _ => return (404, json!({})),
        };
        (200, out)
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registers_beats_reports_and_flushes() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    // Two runs of the CLI before the daemon: a known command and one that is never sent.
    std::fs::write(data.join("analytics-cli.queue"), "1700000000 sites\n1700000001 rm-rf\n").unwrap();
    let reject = Arc::new(AtomicBool::new(false));
    let (url, log) = backend(reject.clone());
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_STATS_URL", Path::new(&url)), ("ENVKIT_TELEMETRY_FORCE", Path::new("1")), ("ENVKIT_ERROR_REPORT_FORCE", Path::new("1")), ("LANG", Path::new("de_DE.UTF-8"))];
    let (_d, c) = common::spawn_env(&data, &home, &env).await;

    // The window's language and usage events before the first call (10 s after launch).
    c.call("analytics.setUiLanguage", json!({ "code": "ar" })).await.unwrap();
    for (name, props) in [
        ("page.view", json!({ "route": "/sites" })),
        ("page.view", json!({ "route": "/sites" })),
        ("page.view", json!({ "route": "/sites/acme-client" })),
        ("settings.change", json!({ "key": "github_token", "value": "ghp_secret" })),
        ("not.allowed", json!({})),
    ] {
        c.call("analytics.track", json!({ "name": name, "props": props })).await.unwrap();
    }
    // An engine failure (a FAILED op): an error event as Electron's rejected IPC handler, and a
    // service.start_failed feature event.
    assert!(c.call("services.start", json!({ "id": "w22-nope" })).await.is_err());
    // The shell's errors: an expected one (Electron's BENIGN_RE) is never sent.
    c.call("diagnostics.reportMain", json!({ "source": "console.error", "message": "update check: connect ETIMEDOUT 1.2.3.4:443" })).await.unwrap();
    c.call("diagnostics.reportMain", json!({ "source": "uncaughtException", "message": "panic: tray menu went away", "stack": "at main.rs:1" })).await.unwrap();

    // Registration: challenge, proof-of-work, the payload Electron sends.
    until("the register", 40, || !requests(&log, "/v1/register").is_empty()).await;
    let reg = &requests(&log, "/v1/register")[0];
    assert!(!reg.headers.contains_key("authorization") && reg.headers.contains_key("x-envkit-client"), "{:?}", reg.headers);
    let b = &reg.body;
    for k in ["hwid", "installId", "version", "challenge", "solution"] {
        assert!(b[k].as_str().is_some_and(|v| !v.is_empty()), "{k}: {b}");
    }
    assert_eq!(b["uiLanguage"], "ar", "{b}");
    assert_eq!(b["installSource"], if cfg!(target_os = "macos") { "dmg" } else { "unknown" }, "{b}");
    assert_eq!(b["installCampaign"], Value::Null);
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        o => o,
    };
    assert_eq!(b["sys"]["os"], os, "{b}");
    assert!(b["sys"]["osVersion"].as_str().is_some_and(|v| !v.is_empty()) && b["sys"]["ramGb"].as_f64().is_some_and(|r| r > 0.0), "{b}");
    if !cfg!(windows) {
        assert_eq!(b["locale"], "de-DE", "{b}");
    }
    let read_store = || std::fs::read_to_string(data.join("analytics.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
    until("analytics.json", 10, || read_store()["secret"].is_string()).await;
    let store = read_store();
    assert_eq!((store["installId"].clone(), store["secret"].clone(), store["uiLanguageSent"].clone()), (b["installId"].clone(), json!("w22-secret-1"), json!("ar")), "{store}");

    // launch opens the session, then the first install (machine-state.json markers).
    until("launch + install", 20, || names(&posted(&log)).iter().filter(|n| *n == "launch" || *n == "install").count() == 2).await;
    let ev = posted(&log);
    let install = ev.iter().find(|e| e["name"] == "install").unwrap();
    assert_eq!(install["props"]["os"], os);
    let state: Value = serde_json::from_str(&std::fs::read_to_string(data.join("machine-state.json")).unwrap()).unwrap();
    assert_eq!((state["PendingEvent"].clone(), state["Version"].is_string(), state["InstalledAt"].is_string()), (json!("none"), true, true), "{state}");

    // The error events: the failed op and the shell's panic, not the benign one.
    let errors = || posted(&log).into_iter().filter(|e| e["name"] == "error").collect::<Vec<_>>();
    until("two error events", 20, || errors().len() >= 2).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let errs = errors();
    assert_eq!(errs.len(), 2, "{errs:?}");
    let op = errs.iter().find(|e| e["props"]["source"] == "console.error").unwrap();
    assert!(op["props"]["message"].as_str().unwrap().starts_with("Error occurred in handler for 'envkit:services:start': Error: "), "{op}");
    assert_eq!(op["props"]["fatal"], false);
    assert!(op["props"]["runtime"].as_str().unwrap().contains("EnvKit"), "{op}");
    let panic = errs.iter().find(|e| e["props"]["source"] == "uncaughtException").unwrap();
    assert_eq!((panic["props"]["fatal"].clone(), panic["props"]["stack"].clone()), (json!(true), json!("at main.rs:1")), "{panic}");

    // The first heartbeat: signed, the buffered events (page.view once, the setting's name only,
    // the CLI's known command, the failed start) and the language the register already sent.
    until("a heartbeat", 20, || !requests(&log, "/v1/heartbeat").is_empty()).await;
    let beat = requests(&log, "/v1/heartbeat")[0].clone();
    assert!(beat.headers.contains_key("authorization"));
    let events = beat.body["events"].as_array().cloned().unwrap();
    let pick = |n: &str| events.iter().filter(|e| e["name"] == n).map(|e| e["props"].clone()).collect::<Vec<_>>();
    assert_eq!(pick("page.view"), vec![json!({ "route": "/sites" })], "{events:?}");
    assert_eq!(pick("settings.change"), vec![json!({ "key": "github_token" })]);
    assert_eq!(pick("cli.run"), vec![json!({ "command": "sites" })]);
    assert_eq!(pick("service.start_failed"), vec![json!({ "service": "w22-nope", "code": "unknown" })], "the service and a code for why, never the reason");
    assert!(pick("not.allowed").is_empty());
    assert_eq!(beat.body["uiLanguage"], Value::Null, "already sent at register: {}", beat.body);
    assert!(!data.join("analytics-cli.queue").exists());

    // A language change goes with the next beat; a 401 forgets the identity, the events of the
    // rejected beat come back, the install registers again and the next beat carries them.
    c.call("analytics.setUiLanguage", json!({ "code": "pt-BR" })).await.unwrap();
    c.call("analytics.track", json!({ "name": "debug.open" })).await.unwrap();
    reject.store(true, Ordering::SeqCst);
    until("a second register", 30, || requests(&log, "/v1/register").len() == 2).await;
    let carrying = || requests(&log, "/v1/heartbeat").into_iter().filter(|r| names(r.body["events"].as_array().unwrap()) == ["debug.open"]).collect::<Vec<_>>();
    until("the resent events", 30, || carrying().len() == 2).await;
    let (rejected, resent) = (carrying()[0].clone(), carrying()[1].clone());
    assert_eq!(rejected.body["uiLanguage"], "pt-BR", "{}", rejected.body);
    let ids: Vec<String> = requests(&log, "/v1/register").iter().map(|r| r.body["installId"].as_str().unwrap().to_string()).collect();
    assert!(rejected.headers["authorization"].contains(&ids[0]) && resent.headers["authorization"].contains(&ids[1]), "signed with the old, then the new identity");
    assert_eq!(requests(&log, "/v1/register")[1].body["uiLanguage"], "pt-BR");

    // Rate EnvKit: one feedback event.
    assert_eq!(c.call("feedback.send", json!({ "rating": 5, "message": "  nice  " })).await.unwrap(), json!({ "ok": true }));
    let fb: Vec<Value> = posted(&log).into_iter().filter(|e| e["name"] == "feedback").collect();
    assert_eq!(fb.len(), 1);
    assert_eq!(fb[0]["props"], json!({ "rating": 5, "message": "nice" }));

    // daemon.stop: `exit` (and anything buffered) before the services stop.
    c.call("analytics.track", json!({ "name": "share.nudge_shown" })).await.unwrap();
    let _ = c.call("daemon.stop", json!({})).await;
    until("the exit flush", 10, || names(&posted(&log)).iter().any(|n| n == "exit")).await;
    let last = requests(&log, "/v1/events").last().cloned().unwrap();
    assert_eq!(names(last.body["events"].as_array().unwrap()), vec!["share.nudge_shown", "exit"], "{}", last.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opt_outs_and_the_default_send_nothing() {
    // A debug build without ENVKIT_TELEMETRY_FORCE (the gates' and runners' default), and an
    // explicit ENVKIT_NO_TELEMETRY over a forced one: no request at all, past the first call's 10 s.
    for env_set in [vec![], vec![("ENVKIT_TELEMETRY_FORCE", "1"), ("ENVKIT_ERROR_REPORT_FORCE", "1"), ("ENVKIT_NO_TELEMETRY", "1")]] {
        let tmp = tempfile::tempdir().unwrap();
        let (data, home) = dirs(tmp.path());
        std::fs::write(data.join("analytics-cli.queue"), "1700000000 sites\n").unwrap();
        let (url, log) = backend(Arc::default());
        let mut env: Vec<(&str, &Path)> = vec![("ENVKIT_STATS_URL", Path::new(&url))];
        env.extend(env_set.iter().map(|(k, v)| (*k, Path::new(v))));
        let (_d, c) = common::spawn_env(&data, &home, &env).await;
        c.call("analytics.track", json!({ "name": "page.view", "props": { "route": "/" } })).await.unwrap();
        c.call("analytics.setUiLanguage", json!({ "code": "en" })).await.unwrap();
        assert!(c.call("services.start", json!({ "id": "w22-nope" })).await.is_err());
        c.call("diagnostics.reportMain", json!({ "message": "panic: x" })).await.unwrap();
        assert_eq!(c.call("feedback.send", json!({ "rating": 4 })).await.unwrap(), json!({ "ok": false, "error": "Telemetry is disabled." }));
        tokio::time::sleep(Duration::from_secs(13)).await;
        let _ = c.call("daemon.stop", json!({})).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(log.lock().unwrap().is_empty(), "{env_set:?}: {:?}", log.lock().unwrap());
        assert!(!data.join("analytics.json").exists());
        assert!(data.join("analytics-cli.queue").exists(), "the queue waits for a build that sends");
    }

    // ENVKIT_NO_ERROR_REPORTING: analytics on, error events off.
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let (url, log) = backend(Arc::default());
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_STATS_URL", Path::new(&url)), ("ENVKIT_TELEMETRY_FORCE", Path::new("1")), ("ENVKIT_ERROR_REPORT_FORCE", Path::new("1")), ("ENVKIT_NO_ERROR_REPORTING", Path::new("1"))];
    let (_d, c) = common::spawn_env(&data, &home, &env).await;
    assert!(c.call("services.start", json!({ "id": "w22-nope" })).await.is_err());
    c.call("diagnostics.reportMain", json!({ "message": "panic: x" })).await.unwrap();
    c.call("diagnostics.report", json!({ "source": "react", "message": "Boom" })).await.unwrap();
    until("a heartbeat", 40, || !requests(&log, "/v1/heartbeat").is_empty()).await;
    assert!(names(&posted(&log)).contains(&"launch".to_string()));
    assert!(!names(&posted(&log)).contains(&"error".to_string()), "{:?}", posted(&log));
    let _ = c.call("daemon.stop", json!({})).await;
}

/// reportFailedUpdateAttempt: a launch that still runs the version an install started from sends
/// `update_failed` (from, to, the recorded reason and code) with the next beat and clears the
/// marker.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_update_attempt_reports_update_failed() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let state = json!({ "Version": "7.0.0", "InstalledAt": "2026-11-01T00:00:00.000Z", "PendingEvent": "none", "UpdateAttempt": "7.0.0>8.0.0>install-blocked>2" });
    std::fs::write(data.join("machine-state.json"), state.to_string()).unwrap();
    let (url, log) = backend(Arc::default());
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_STATS_URL", Path::new(&url)), ("ENVKIT_TELEMETRY_FORCE", Path::new("1")), ("ENVKIT_APP_VERSION", Path::new("7.0.0"))];
    let (_d, c) = common::spawn_env(&data, &home, &env).await;
    let failed = || {
        requests(&log, "/v1/heartbeat").iter().flat_map(|r| r.body["events"].as_array().cloned().unwrap_or_default()).filter(|e| e["name"] == "update_failed").collect::<Vec<_>>()
    };
    until("update_failed in a heartbeat", 80, || !failed().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let ev = failed();
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert_eq!(ev[0]["props"], json!({ "from": "7.0.0", "to": "8.0.0", "reason": "install-blocked", "exit_code": 2 }));
    // Same version as before: no `update` event, and the marker is cleared.
    assert!(!names(&posted(&log)).contains(&"update".to_string()), "{:?}", posted(&log));
    let ms: Value = serde_json::from_str(&std::fs::read_to_string(data.join("machine-state.json")).unwrap()).unwrap();
    assert_eq!(ms["UpdateAttempt"], json!("none"), "{ms}");
    let _ = c.call("daemon.stop", json!({})).await;
}

/// Settings → General → About → "Send usage data and error reports"
/// (`general.telemetry`): off in config.toml sends nothing even in a build that sends (forced
/// here), hides the polls and refuses Rate EnvKit; turned on in Settings, the daemon registers and
/// beats without a restart; turned off again, the beats stop and only `false` is in the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_settings_switch_stops_and_starts_sending() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = dirs(tmp.path());
    let toml_path = data.join("config.toml");
    let toml = std::fs::read_to_string(&toml_path).unwrap().replace("[general]\n", "[general]\ntelemetry = false\n");
    std::fs::write(&toml_path, toml).unwrap();
    std::fs::write(data.join("analytics-cli.queue"), "1700000000 sites\n").unwrap();
    let (url, log) = backend(Arc::default());
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_STATS_URL", Path::new(&url)), ("ENVKIT_TELEMETRY_FORCE", Path::new("1")), ("ENVKIT_ERROR_REPORT_FORCE", Path::new("1"))];
    let (_d, c) = common::spawn_env(&data, &home, &env).await;
    assert_eq!(c.call("settings.general", json!({})).await.unwrap()["telemetry"], json!(false));

    // Off: nothing leaves, past the first call's 10 s.
    c.call("analytics.track", json!({ "name": "page.view", "props": { "route": "/" } })).await.unwrap();
    assert!(c.call("services.start", json!({ "id": "w22-nope" })).await.is_err());
    c.call("diagnostics.reportMain", json!({ "message": "panic: x" })).await.unwrap();
    assert_eq!(c.call("feedback.send", json!({ "rating": 4 })).await.unwrap(), json!({ "ok": false, "error": "Telemetry is disabled." }));
    assert_eq!(c.call("polls.list", json!({})).await.unwrap(), json!({ "ok": false, "reason": "telemetry_off" }));
    tokio::time::sleep(Duration::from_secs(13)).await;
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    assert!(!data.join("analytics.json").exists());

    // On: the key goes from the file and the daemon registers and beats.
    let g = c.call("settings.save", json!({ "patch": { "general": { "telemetry": true } } })).await.unwrap();
    assert!(g.get("telemetry").is_none(), "{g}");
    assert!(!std::fs::read_to_string(&toml_path).unwrap().contains("telemetry"));
    until("a heartbeat after the switch went on", 40, || !requests(&log, "/v1/heartbeat").is_empty()).await;
    assert!(names(&posted(&log)).contains(&"launch".to_string()), "{:?}", posted(&log));

    // Off again: `false` in the file, the CLI queue dropped, and nothing after the call in flight.
    c.call("settings.save", json!({ "patch": { "general": { "telemetry": false } } })).await.unwrap();
    assert!(std::fs::read_to_string(&toml_path).unwrap().contains("telemetry = false"));
    assert!(!data.join("analytics-cli.queue").exists());
    assert!(c.call("settings.save", json!({ "patch": { "general": { "telemetry": "no" } } })).await.is_err());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let before = log.lock().unwrap().len();
    c.call("analytics.track", json!({ "name": "share.nudge_shown" })).await.unwrap();
    assert!(c.call("services.start", json!({ "id": "w22-nope" })).await.is_err());
    tokio::time::sleep(Duration::from_secs(12)).await;
    let _ = c.call("daemon.stop", json!({})).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = log.lock().unwrap().clone();
    assert_eq!(after.len(), before, "sent after the switch went off: {:?}", &after[before..]);
}
