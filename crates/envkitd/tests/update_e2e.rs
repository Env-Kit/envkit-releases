//! Updates end to end against the real envkitd (Electron's src/main/updater.ts, update-policy.ts):
//! a fake release feed (GitHub's releases list + Tauri static `latest-rust.json` manifests) and
//! update files signed like `tauri signer sign --app-version`. Each scenario gets its own daemon
//! (one after the other, in one test):
//! - the platform-aware pick (a newer release without this platform's manifest is passed over),
//!   the release body as notes, check → download (statuses to every client) → downloaded, a
//!   check that keeps `downloaded`, and prepareInstall (verified again, pointer pinned, the
//!   UpdateAttempt marker);
//! - a file signed by the NEXT trusted key is accepted (key rotation);
//! - a tampered file and a file signed by an untrusted key are refused and deleted;
//! - a signature for another version is refused (a tampered manifest);
//! - a required release (`<!-- envkit:required -->` in (current, offered]) marks every status;
//! - the releases list unreachable: the default feed; no update; no entry for this platform;
//! - the releases list unreachable (rate limit): the tags from `releases.atom`, the manifest from
//!   the newest Rust tag, its own required marker kept; a partial release (no entry for this
//!   platform) passed over for the one before it, or "up to date" when there is none;
//! - a failed install (update.installFailed) and a package install (never forced, no download);
//! - the release's own shape: a 0.34.0-beta.1 install, the releases repo holding classic
//!   (Electron) releases with latest.yml next to the Rust ones, 0.34.0-beta.2 offered.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};

use envkit_core::app::updates::{manifest_name, target, test_signer};
use serde_json::{json, Value};

type Log = Arc<Mutex<Vec<String>>>;

/// A tiny HTTP/1.1 server: `answer(path)` gives (status, body); every request path is logged.
fn serve(answer: impl Fn(&str) -> (u16, Vec<u8>) + Send + Sync + 'static) -> (String, Log) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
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
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                        break;
                    }
                }
                let path = first.split_whitespace().nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(path.clone());
                let (status, out) = answer(&path);
                let mut w = s;
                let _ = write!(w, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
                let _ = w.write_all(&out);
                let _ = w.flush();
                let mut sink = [0u8; 16];
                let _ = r.get_mut().read(&mut sink);
            });
        }
    });
    (url, log)
}

const KEY_CURRENT: &str = "e2e-current";
const KEY_NEXT: &str = "e2e-next";
const KEY_OTHER: &str = "e2e-untrusted";
const FILE: &str = "EnvKit-99.0.0.AppImage";

struct Feed {
    /// The releases list (None: 404).
    releases: Option<Value>,
    /// The manifest at `/r/99.0.0/<manifest>` and at `/<manifest>` (the default feed).
    manifest: Value,
    file: Vec<u8>,
    /// More paths: (path, status, body).
    extra: Vec<(String, u16, Vec<u8>)>,
}

/// One scenario: the feed it serves, a fresh daemon on it, and a subscribed client.
struct Run {
    _tmp: tempfile::TempDir,
    data: std::path::PathBuf,
    run: std::path::PathBuf,
    _daemon: common::Daemon,
    c: envkitd::client::Client,
    ev: envkitd::client::Client,
    rx: tokio::sync::mpsc::Receiver<Value>,
    log: Log,
}

impl Run {
    async fn call(&self, name: &str, p: Value) -> Value {
        self.c.call(name, p).await.unwrap_or_else(|e| panic!("{name}: {}", e.message))
    }
    /// The update.status events received so far.
    fn statuses(&mut self) -> Vec<Value> {
        let mut out = vec![];
        while let Ok(e) = self.rx.try_recv() {
            if e["type"] == json!("update.status") {
                out.push(e["data"].clone());
            }
        }
        out
    }
    /// The update.status events, waiting (up to 10 s) until the last one is `last`: the events
    /// come on another connection than the call's answer.
    async fn statuses_until(&mut self, last: &Value) -> Vec<Value> {
        let mut got = vec![];
        for _ in 0..200 {
            got.extend(self.statuses());
            if got.last() == Some(last) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        got
    }
    fn requested(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

/// The bundle every scenario serves (an ELF-looking 300 KB file) and a manifest for it.
fn bundle() -> Vec<u8> {
    let mut b = b"\x7fELF".to_vec();
    b.extend((0..300_000u32).map(|i| (i % 251) as u8));
    b
}

fn manifest(url: &str, signature: &str, version: &str) -> Value {
    json!({ "version": version, "pub_date": "2026-11-11T00:00:00Z", "platforms": { target(): { "url": url, "signature": signature } } })
}

fn release(tag: &str, body: &str, manifest_url: Option<&str>) -> Value {
    let assets: Vec<Value> = manifest_url.map(|u| json!({ "name": manifest_name(), "browser_download_url": u })).into_iter().chain([json!({ "name": "latest-other.json", "browser_download_url": "http://nowhere/x" })]).collect();
    json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": body, "assets": assets })
}

async fn start(make: impl FnOnce(&str) -> Feed) -> Run {
    start_env(make, &[]).await
}

async fn start_env(make: impl FnOnce(&str) -> Feed, extra: &[(&str, &str)]) -> Run {
    let slot: Arc<Mutex<Option<Feed>>> = Arc::default();
    let s2 = slot.clone();
    let (url, log) = serve(move |path| {
        let g = s2.lock().unwrap();
        let f = g.as_ref().unwrap();
        let m = manifest_name();
        if let Some((_, status, body)) = f.extra.iter().find(|(e, ..)| e == path) {
            return (*status, body.clone());
        }
        match path {
            "/releases.json" => f.releases.as_ref().map_or((404, b"Not Found".to_vec()), |r| (200, r.to_string().into_bytes())),
            p if p == format!("/r/99.0.0/{m}") || p == format!("/{m}") => (200, f.manifest.to_string().into_bytes()),
            p if p == format!("/r/99.0.0/{FILE}") => (200, f.file.clone()),
            _ => (404, b"Not Found".to_vec()),
        }
    });
    *slot.lock().unwrap() = Some(make(&url));
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, run) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("run"));
    for d in [&data, &home, &run] {
        std::fs::create_dir_all(d).unwrap();
    }
    let keys = format!("{},{}", test_signer::public_key(KEY_CURRENT).unwrap(), test_signer::public_key(KEY_NEXT).unwrap());
    let pointer = run.join("datadir-pointer");
    let mut env: Vec<(&str, &Path)> = vec![
        ("ENVKIT_UPDATE_FEED", Path::new(&url)),
        ("ENVKIT_UPDATE_PUBKEYS", Path::new(&keys)),
        ("ENVKIT_APP_VERSION", Path::new("1.0.0")),
        ("ENVKIT_DATADIR_POINTER", &pointer),
    ];
    env.extend(extra.iter().map(|(k, v)| (*k, Path::new(*v))));
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    let (tx, rx) = tokio::sync::mpsc::channel(4096);
    let ev = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap();
    ev.subscribe().await.unwrap();
    Run { _tmp: tmp, data, run, _daemon: daemon, c, ev, rx, log }
}

/// A feed whose 99.0.0 file is signed with `key` for `signed_version`; the bytes served are
/// `served` (the signed ones unless tampered).
fn signed_feed(url: &str, key: &str, signed_version: &str, served: Option<Vec<u8>>, releases: Option<Value>) -> Feed {
    let file = bundle();
    let sig = test_signer::sign(key, &file, FILE, signed_version).unwrap();
    let m = manifest(&format!("{url}/r/99.0.0/{FILE}"), &sig, "99.0.0");
    let releases = releases.map(|r| {
        let mut r = r;
        let fixed = r.to_string().replace("{FEED}", url);
        r = serde_json::from_str(&fixed).unwrap();
        r
    });
    Feed { releases, manifest: m, file: served.unwrap_or(file), extra: vec![] }
}

/// The usual list: a newer release with no manifest for this platform, then 99.0.0 with one.
fn platform_list() -> Value {
    json!([
        release("v99.1.0", "<p>Other platforms only</p>", None),
        release("v99.0.0", "<h3>99.0.0</h3><ul><li>Faster sites</li><li>Fewer prompts</li></ul>", Some(&format!("{{FEED}}/r/99.0.0/{}", manifest_name()))),
    ])
}

/// One test, the scenarios in order: their daemons never start side by side.
#[tokio::test(flavor = "multi_thread")]
async fn updates() {
    update_flow().await;
    next_key_and_refusals().await;
    required_and_feed_fallbacks().await;
    install_failed_and_package().await;
    install_failed_after_the_daemon_stopped().await;
    rust_release_next_to_classic_ones().await;
    atom_fallback_and_partial_release().await;
}

/// No API and a partial release. The releases list answers 403 (GitHub's rate limit): the tags
/// come from `releases.atom`, the manifest from the newest Rust tag's own URL, and the marker in
/// its notes still makes it required. A release whose manifest has no entry for this platform is
/// passed over for the one before it; with none before it the app is up to date, not in error.
async fn atom_fallback_and_partial_release() {
    let m = manifest_name();
    let atom = |tags: &[&str]| {
        let entries: String = tags.iter().map(|t| format!("<entry><id>tag:github.com,2008:Repository/1/{t}</id><link rel=\"alternate\" type=\"text/html\" href=\"https://github.com/Env-Kit/envkit-releases/releases/tag/{t}\"/><title>EnvKit {t}</title></entry>")).collect();
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><feed xmlns=\"http://www.w3.org/2005/Atom\">{entries}</feed>").into_bytes()
    };
    let other_platform = json!({ "version": "99.1.0", "platforms": { "plan9-mips": { "url": "x", "signature": "y" } } }).to_string().into_bytes();

    // The list is rate-limited; the Atom feed names a partial 99.1.0, 99.0.0 and a classic release.
    let mut r = start(|u| {
        let mut f = signed_feed(u, KEY_CURRENT, "99.0.0", None, None);
        f.manifest["notes"] = json!("Security fix\n<!-- envkit:required -->");
        f.extra = vec![
            ("/releases.json".into(), 403, b"{\"message\":\"API rate limit exceeded\"}".to_vec()),
            ("/releases.atom".into(), 200, atom(&["v99.1.0", "v99.0.0", "v0.33.0-beta.73"])),
            (format!("/download/v99.1.0/{m}"), 200, other_platform.clone()),
            (format!("/download/v99.0.0/{m}"), 200, f.manifest.to_string().into_bytes()),
        ];
        f
    })
    .await;
    let found = r.call("update.check", json!({})).await;
    assert_eq!(found, json!({ "state": "available", "version": "99.0.0", "notes": "Security fix\n<!-- envkit:required -->", "required": true }));
    assert_eq!(r.requested(), vec!["/releases.json".to_string(), "/releases.atom".to_string(), format!("/download/v99.1.0/{m}"), format!("/download/v99.0.0/{m}")]);
    let done = r.call("update.download", json!({})).await;
    assert_eq!(done, json!({ "state": "downloaded", "version": "99.0.0", "required": true }));
    r.statuses_until(&done).await;

    // Nothing answers on a custom feed (no list, no Atom feed, no manifest of its own): no feed.
    let r = start(|_| Feed { releases: None, manifest: Value::Null, file: vec![], extra: vec![(format!("/{m}"), 404, vec![])] }).await;
    let st = r.call("update.check", json!({})).await;
    assert_eq!((st["state"].as_str(), st["reason"].as_str()), (Some("error"), Some("feed-missing")));
    assert_eq!(r.requested(), vec!["/releases.json".to_string(), "/releases.atom".to_string(), format!("/{m}")]);

    // The list read: the newest release's manifest has no entry for this platform, the one before
    // it does.
    let list = || json!([release("v99.1.0", "Other platforms first", Some(&format!("{{FEED}}/partial/{}", manifest_name()))), release("v99.0.0", "Notes", Some(&format!("{{FEED}}/r/99.0.0/{}", manifest_name())))]);
    let r = start(|u| {
        let mut f = signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(list()));
        f.extra = vec![(format!("/partial/{m}"), 200, other_platform.clone())];
        f
    })
    .await;
    assert_eq!(r.call("update.check", json!({})).await, json!({ "state": "available", "version": "99.0.0", "notes": "Notes", "required": false }));
    assert_eq!(r.requested(), vec!["/releases.json".to_string(), format!("/partial/{m}"), format!("/r/99.0.0/{m}")]);

    // Only the partial release is newer than this install: up to date.
    let r = start_env(
        |u| {
            let mut f = signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(list()));
            f.extra = vec![(format!("/partial/{m}"), 200, other_platform.clone())];
            f
        },
        &[("ENVKIT_APP_VERSION", "99.0.0")],
    )
    .await;
    assert_eq!(r.call("update.check", json!({})).await, json!({ "state": "not-available", "version": "99.0.0" }));
    assert_eq!(r.requested(), vec!["/releases.json".to_string(), format!("/partial/{m}")]);
}

/// The first Rust -> Rust update as it will be published: the install runs
/// 0.34.0-beta.1; the repo's list holds a classic release numbered above every Rust one, the Rust
/// 0.34.0-beta.2 (latest-rust.json + next.yml), the Rust 0.34.0-beta.1 and an older classic
/// release marked required. Only a release with latest-rust.json is ever read: beta.2 is offered,
/// not required, downloads and is handed to the installer; marked required itself, it is required;
/// an install already on beta.2 is up to date.
async fn rust_release_next_to_classic_ones() {
    let m = manifest_name();
    let classic = |tag: &str, body: &str| json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": body, "assets": [
        { "name": "latest.yml", "browser_download_url": "{FEED}/classic/latest.yml" },
        { "name": "latest-mac.yml", "browser_download_url": "{FEED}/classic/latest-mac.yml" },
    ] });
    let rust = |tag: &str, body: &str, path: &str| json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": body, "assets": [
        { "name": manifest_name(), "browser_download_url": format!("{{FEED}}/r/{path}/{}", manifest_name()) },
        { "name": "next.yml", "browser_download_url": "{FEED}/next/next.yml" },
        { "name": "next-mac.yml", "browser_download_url": "{FEED}/next/next-mac.yml" },
    ] });
    let list = |beta2_body: &str| json!([
        classic("v0.34.1", "Classic EnvKit"),
        rust("v0.34.0-beta.2", beta2_body, "99.0.0"),
        rust("v0.34.0-beta.1", "First Rust beta", "old"),
        classic("v0.33.0-beta.71", "Classic EnvKit\n<!-- envkit:required -->"),
    ]);
    let feed = |url: &str, body: &str| {
        let mut f = signed_feed(url, KEY_CURRENT, "0.34.0-beta.2", None, Some(list(body)));
        f.manifest["version"] = json!("0.34.0-beta.2");
        f
    };
    let at = [("ENVKIT_APP_VERSION", "0.34.0-beta.1")];

    let mut r = start_env(|u| feed(u, "<p>Second Rust beta</p>"), &at).await;
    assert_eq!(r.call("update.current", json!({})).await["version"], json!("0.34.0-beta.1"));
    let found = r.call("update.check", json!({})).await;
    assert_eq!(found, json!({ "state": "available", "version": "0.34.0-beta.2", "notes": "Second Rust beta", "required": false }));
    // The list, then the Rust release's manifest: nothing of a classic release, no next.yml.
    assert_eq!(r.requested(), vec!["/releases.json".to_string(), format!("/r/99.0.0/{m}")]);
    let done = r.call("update.download", json!({})).await;
    assert_eq!(done, json!({ "state": "downloaded", "version": "0.34.0-beta.2", "required": false }));
    r.statuses_until(&done).await;
    let p = r.call("update.prepareInstall", json!({})).await;
    assert_eq!((p["version"].as_str(), p["manifest"]["version"].as_str()), (Some("0.34.0-beta.2"), Some("0.34.0-beta.2")));
    let ms: Value = serde_json::from_str(&std::fs::read_to_string(r.data.join("machine-state.json")).unwrap()).unwrap();
    assert_eq!(ms["UpdateAttempt"], json!("0.34.0-beta.1>0.34.0-beta.2"));
    assert!(!r.requested().iter().any(|p| p.contains("classic") || p.contains("next")), "{:?}", r.requested());

    // The Rust release itself marked required: mandatory for a beta.1 install.
    let r = start_env(|u| feed(u, "Fix\n<!-- envkit:required -->"), &at).await;
    assert_eq!(r.call("update.check", json!({})).await, json!({ "state": "available", "version": "0.34.0-beta.2", "notes": "Fix", "required": true }));

    // Already on beta.2: up to date, although a classic release is numbered above it.
    let r = start_env(|u| feed(u, "Second Rust beta"), &[("ENVKIT_APP_VERSION", "0.34.0-beta.2")]).await;
    assert_eq!(r.call("update.check", json!({})).await, json!({ "state": "not-available", "version": "0.34.0-beta.2" }));
}

/// The window's update install: `daemon.stop` answers at once, so the window
/// waits until the daemon is gone (instance::wait_gone) before the installer runs. When the
/// installer then fails, the reason goes into the marker from the window (the daemon that handed
/// the attempt off is gone), and the daemon started again takes `update.installFailed`.
async fn install_failed_after_the_daemon_stopped() {
    let r = start(|u| signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(platform_list()))).await;
    r.call("update.check", json!({})).await;
    assert_eq!(r.call("update.download", json!({})).await["state"], json!("downloaded"));
    assert_eq!(r.call("update.prepareInstall", json!({})).await["version"], json!("99.0.0"));
    let marker = |data: &Path| envkit_core::base::machine_state::read(data, envkit_core::app::updates::UPDATE_ATTEMPT_KEY);
    assert_eq!(marker(&r.data).as_deref(), Some("1.0.0>99.0.0"));

    let dd = envkit_core::DataDir::new(&r.data);
    assert_eq!(r.call("daemon.stop", json!({})).await, json!({ "ok": true }));
    assert!(envkitd::instance::wait_gone(&dd, std::time::Duration::from_secs(60)).await, "the daemon ended after daemon.stop");
    assert!(!envkitd::instance::held(&dd), "its lock is free: an installer may replace it now");
    let Run { _tmp, data, run, _daemon, c, ev, .. } = r;
    drop((c, ev, _daemon));

    // The installer was refused: the window notes why, then a daemon is started again.
    assert!(envkit_core::app::updates::note_handed_off_failure(&data, "1.0.0", "install-blocked", None));
    let pointer = run.join("datadir-pointer");
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_APP_VERSION", Path::new("1.0.0")), ("ENVKIT_DATADIR_POINTER", &pointer)];
    let (_d2, c2) = common::spawn_env(&data, &_tmp.path().join("home"), &env).await;
    let failed = json!({ "state": "error", "message": "The update could not be installed: denied", "reason": "install-blocked", "required": false });
    assert_eq!(c2.call("update.installFailed", json!({ "status": failed })).await.unwrap(), failed);
    assert_eq!(c2.call("update.current", json!({})).await.unwrap()["status"], failed, "the new daemon's status is the failure");
    // Still the window's reason (this daemon handed nothing off, so it adds none), unless its
    // launch already reported and cleared it.
    let m = marker(&data);
    assert!(matches!(m.as_deref(), Some("1.0.0>99.0.0>install-blocked" | "none")), "{m:?}");
}

/// The window could not install (update.installFailed): everyone's status is that error, and a
/// check runs again instead of answering `downloaded`. A package install (the .deb) is told about
/// the update but never forced, and never downloads.
async fn install_failed_and_package() {
    let list = || json!([
        release("v99.0.0", "Notes", Some(&format!("{{FEED}}/r/99.0.0/{}", manifest_name()))),
        release("v98.0.0", "<!-- envkit:required -->", None),
    ]);
    let mut r = start(|u| signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(list()))).await;
    r.call("update.check", json!({})).await;
    let done = r.call("update.download", json!({})).await;
    assert_eq!(done["state"], json!("downloaded"));
    r.statuses_until(&done).await;
    let failed = json!({ "state": "error", "message": "The update could not be installed: denied", "reason": "install-blocked", "required": true });
    assert_eq!(r.call("update.installFailed", json!({ "status": failed })).await, failed);
    assert_eq!(r.statuses_until(&failed).await, vec![failed.clone()]);
    // Nothing handed off yet: a failure records no reason anywhere.
    assert!(!r.data.join("machine-state.json").exists() || !std::fs::read_to_string(r.data.join("machine-state.json")).unwrap().contains("UpdateAttempt"));
    assert_eq!(r.call("update.current", json!({})).await["status"], failed);
    let n = r.requested().len();
    assert_eq!(r.call("update.check", json!({})).await["state"], json!("available"));
    assert!(r.requested().len() > n, "the check asked the feed again");
    // The file is still there: the next try installs it.
    assert_eq!(r.call("update.download", json!({})).await["state"], json!("downloaded"));
    let marker = |r: &Run| serde_json::from_str::<Value>(&std::fs::read_to_string(r.data.join("machine-state.json")).unwrap_or_default()).unwrap_or(Value::Null)["UpdateAttempt"].clone();
    assert_eq!(marker(&r), Value::Null, "nothing was handed to the installer before");
    assert_eq!(r.call("update.prepareInstall", json!({})).await["version"], json!("99.0.0"));
    // A failure after the hand-off goes with the marker (noteUpdateAttemptFailure); the first wins.
    assert_eq!(marker(&r), json!("1.0.0>99.0.0"));
    r.call("update.installFailed", json!({ "status": failed })).await;
    assert_eq!(marker(&r), json!("1.0.0>99.0.0>install-blocked"));
    r.call("update.installFailed", json!({ "status": { "state": "error", "message": "x", "reason": "checksum" } })).await;
    assert_eq!(marker(&r), json!("1.0.0>99.0.0>install-blocked"));

    let r = start_env(|u| signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(list())), &[("ENVKIT_UPDATE_PACKAGED", "1")]).await;
    assert_eq!(r.call("update.check", json!({})).await, json!({ "state": "available", "version": "99.0.0", "notes": "Notes", "required": false }));
    let st = r.call("update.download", json!({})).await;
    assert_eq!(st["message"], json!("This EnvKit was installed from a package: update it to 99.0.0 with your package manager, or download it from the release page."));
    assert_eq!((st["state"].as_str(), st["required"].as_bool()), (Some("error"), Some(false)));
    assert!(!r.requested().iter().any(|p| p.ends_with(FILE)), "nothing downloaded");
}

async fn update_flow() {
    let mut r = start(|u| signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(platform_list()))).await;
    let cur = r.call("update.current", json!({})).await;
    assert_eq!(cur, json!({ "version": "1.0.0", "status": { "state": "idle" }, "supported": true, "channel": "classic", "switchBack": !cfg!(target_os = "linux") && envkit_core::base::identity::acts_as_installed() }));
    let found = r.call("update.check", json!({})).await;
    assert_eq!(found, json!({ "state": "available", "version": "99.0.0", "notes": "99.0.0\n• Faster sites\n• Fewer prompts", "required": false }));
    // The platform's release, not the default feed or the newer other-platform one.
    let m = manifest_name();
    assert_eq!(r.requested(), vec!["/releases.json".to_string(), format!("/r/99.0.0/{m}")]);
    assert_eq!(r.statuses_until(&found).await, vec![json!({ "state": "checking" }), found.clone()]);

    let done = r.call("update.download", json!({ "opId": "u1" })).await;
    assert_eq!(done, json!({ "state": "downloaded", "version": "99.0.0", "required": false }));
    let st = r.statuses_until(&done).await;
    assert!(st.len() >= 3, "{st:?}");
    assert!(st[..st.len() - 1].iter().all(|s| s["state"] == json!("downloading") && s["required"] == json!(false) && s["total"] == json!(bundle().len())), "{st:?}");
    assert_eq!(st[st.len() - 2]["percent"], json!(100.0));
    assert_eq!(st.last().unwrap(), &done);
    let dir = r.data.join("cache").join("updates");
    assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), bundle());
    let pending: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("pending.json")).unwrap()).unwrap();
    assert_eq!(pending["pubkey"], json!(test_signer::public_key(KEY_CURRENT).unwrap()));
    assert_eq!(pending["target"], json!(target()));
    // Downloaded: a check keeps it (keepStatusInsteadOfCheck) and asks the feed nothing.
    let n = r.requested().len();
    assert_eq!(r.call("update.check", json!({})).await, done);
    assert_eq!(r.requested().len(), n);
    assert_eq!(r.call("update.current", json!({})).await["status"], done);

    let p = r.call("update.prepareInstall", json!({})).await;
    assert_eq!(p["version"], json!("99.0.0"));
    assert_eq!(p["file"], json!(dir.join(FILE).to_string_lossy()));
    assert!(p["manifest"]["platforms"][target()]["url"].as_str().unwrap().ends_with(&format!("/r/99.0.0/{FILE}")), "{p}");
    assert_eq!(std::fs::read_to_string(r.run.join("datadir-pointer")).unwrap().trim(), r.data.to_string_lossy());
    let ms: Value = serde_json::from_str(&std::fs::read_to_string(r.data.join("machine-state.json")).unwrap()).unwrap();
    assert_eq!(ms["UpdateAttempt"], json!("1.0.0>99.0.0"));
    // The file changed on disk after the download: refused, and both files go.
    std::fs::write(dir.join(FILE), b"\x7fELF changed").unwrap();
    let e = r.c.call("update.prepareInstall", json!({})).await.unwrap_err();
    assert!(e.message.contains("failed its signature check"), "{}", e.message);
    assert!(!dir.join(FILE).exists() && !dir.join("pending.json").exists());
    let e = r.c.call("update.prepareInstall", json!({})).await.unwrap_err();
    assert_eq!(e.message, "There is no downloaded update to install. Download it first.");
    drop(r.ev);
}

async fn next_key_and_refusals() {
    // Signed with the next trusted key: accepted (rotation).
    let r = start(|u| signed_feed(u, KEY_NEXT, "99.0.0", None, Some(platform_list()))).await;
    r.call("update.check", json!({})).await;
    assert_eq!(r.call("update.download", json!({})).await["state"], json!("downloaded"));
    let p = r.call("update.prepareInstall", json!({})).await;
    assert_eq!(p["pubkey"], json!(test_signer::public_key(KEY_NEXT).unwrap()));

    // Tampered bytes, an untrusted key, a signature for another version: refused, nothing kept.
    let mut tampered = bundle();
    tampered[1000] ^= 1;
    for (key, ver, served, why) in [
        (KEY_CURRENT, "99.0.0", Some(tampered), "not signed by a trusted EnvKit key"),
        (KEY_OTHER, "99.0.0", None, "not signed by a trusted EnvKit key"),
        (KEY_CURRENT, "98.0.0", None, "the signature is for version 98.0.0, not 99.0.0"),
    ] {
        let mut r = start(|u| signed_feed(u, key, ver, served, Some(platform_list()))).await;
        assert_eq!(r.call("update.check", json!({})).await["state"], json!("available"));
        let st = r.call("update.download", json!({})).await;
        assert_eq!(st["state"], json!("error"), "{st}");
        assert_eq!(st["reason"], json!("checksum"));
        assert!(st["message"].as_str().unwrap().starts_with("The downloaded update failed its signature check: ") && st["message"].as_str().unwrap().contains(why), "{st}");
        assert_eq!(st["manual"], json!({ "releaseUrl": "https://github.com/Env-Kit/envkit-releases/releases/tag/v99.0.0", "version": "99.0.0" }));
        assert_eq!(r.statuses_until(&st).await.last().unwrap(), &st);
        let dir = r.data.join("cache").join("updates");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing kept in {dir:?}");
        assert!(r.c.call("update.prepareInstall", json!({})).await.is_err());
    }
}

async fn required_and_feed_fallbacks() {
    // 98.0.0 is marked required (no build of its own for this platform): moving to 99.0.0 is
    // mandatory, and every status says so.
    let list = json!([
        release("v99.0.0", "Notes", Some(&format!("{{FEED}}/r/99.0.0/{}", manifest_name()))),
        release("v98.0.0", "Security fix\n<!-- envkit:required -->", None),
        release("v0.9.0", "<!-- envkit:required -->", None),
    ]);
    let mut r = start(|u| signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(list))).await;
    let found = r.call("update.check", json!({})).await;
    assert_eq!(found, json!({ "state": "available", "version": "99.0.0", "notes": "Notes", "required": true }));
    let done = r.call("update.download", json!({})).await;
    assert_eq!(done, json!({ "state": "downloaded", "version": "99.0.0", "required": true }));
    assert!(r.statuses_until(&done).await.iter().filter(|s| s["state"] == json!("downloading")).all(|s| s["required"] == json!(true)));

    // A marked release at or below the running version forces nothing.
    let list = json!([release("v99.0.0", "", Some(&format!("{{FEED}}/r/99.0.0/{}", manifest_name()))), release("v1.0.0", "<!-- envkit:required -->", None)]);
    let r = start(|u| signed_feed(u, KEY_CURRENT, "99.0.0", None, Some(list))).await;
    assert_eq!(r.call("update.check", json!({})).await["required"], json!(false));

    // The releases list can't be read, nor releases.atom: a custom feed's own manifest
    // (<feed>/latest-rust.json); not required.
    let r = start(|u| signed_feed(u, KEY_CURRENT, "99.0.0", None, None)).await;
    assert_eq!(r.call("update.check", json!({})).await, json!({ "state": "available", "version": "99.0.0", "required": false }));
    assert_eq!(r.requested(), vec!["/releases.json".to_string(), "/releases.atom".to_string(), format!("/{}", manifest_name())]);

    // No newer version.
    let r = start(|u| {
        let mut f = signed_feed(u, KEY_CURRENT, "99.0.0", None, None);
        f.manifest["version"] = json!("1.0.0");
        f
    })
    .await;
    assert_eq!(r.call("update.check", json!({})).await, json!({ "state": "not-available", "version": "1.0.0" }));
    let st = r.call("update.download", json!({})).await;
    assert_eq!(st["message"], json!("There is no update to download. Check for updates first."));

    // A manifest with no entry for this platform; no manifest at all.
    let r = start(|u| {
        let mut f = signed_feed(u, KEY_CURRENT, "99.0.0", None, None);
        f.manifest["platforms"] = json!({ "plan9-mips": { "url": "x", "signature": "y" } });
        f
    })
    .await;
    let st = r.call("update.check", json!({})).await;
    assert_eq!((st["state"].as_str(), st["reason"].as_str()), (Some("error"), Some("feed-missing")));
    assert_eq!(st["message"], json!(format!("The update feed's {} could not be read: it has no entry for {}.", manifest_name(), target())));
    let r = start(|_| Feed { releases: Some(json!([])), manifest: Value::Null, file: vec![], extra: vec![] }).await;
    let st = r.call("update.check", json!({})).await;
    assert_eq!(st["state"], json!("error"));
}
