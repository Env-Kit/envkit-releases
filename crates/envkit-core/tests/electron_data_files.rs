#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test
//! Contract: the small data files the Electron app keeps next to config.toml, read and written by
//! the Rust engine the way Electron does (same key order, JSON.stringify(…, null, 2) bytes, unknown
//! keys kept where Electron keeps them, files it doesn't own left alone).
//!
//! Fixtures: tests/fixtures/electron-data was written by Electron's own code
//! (identity.ts, sites-registry.ts, wake-server.ts,
//! user-locales.ts with the bundled EN); analytics.json and machine-state.json come from a
//! real install (tests/fixtures/electron/box-main), since their writers import `electron`.

use std::path::{Path, PathBuf};

use envkit_core::base::paths::DataDir;
use serde_json::{json, Value};

fn fixtures() -> PathBuf {
    std::env::var_os("ENVKIT_CORE_FIXTURES").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
}

fn data() -> PathBuf {
    fixtures().join("electron-data")
}

fn box_main() -> PathBuf {
    fixtures().join("electron").join("box-main")
}

/// A temp data dir holding a copy of `files` from `from`.
fn copy(from: &Path, files: &[&str]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for f in files {
        let to = d.path().join(f);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(from.join(f), &to).unwrap();
    }
    d
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

fn obj(p: &Path) -> Value {
    serde_json::from_str(&read(p)).unwrap()
}

fn keys(v: &Value) -> Vec<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

// ── share.json (engine/share/identity.ts) ──────────────────────────────────────────────

#[test]
fn share_json_is_read_and_written_like_identity_ts() {
    let f = data().join("share.json");
    assert_eq!(envkit_core::base::broker_protocol::read_identity(&f), Some(("6f0d3b8e-2c4a-4e1b-9d7f-0a1b2c3d4e5f".to_string(), "a1".repeat(32))));
    // A fresh register writes Electron's bytes: same keys, order and layout; only the time differs.
    let d = tempfile::tempdir().unwrap();
    let ours = d.path().join("share.json");
    envkit_core::base::broker_protocol::write_identity(&ours, "6f0d3b8e-2c4a-4e1b-9d7f-0a1b2c3d4e5f", &"a1".repeat(32)).unwrap();
    let at = obj(&ours)["registeredAt"].as_str().unwrap().to_string();
    assert!(at.len() == 24 && at.ends_with('Z') && at.as_bytes()[19] == b'.', "toISOString: {at}");
    assert_eq!(read(&ours).replace(&at, "2026-11-11T19:04:05.067Z"), read(&f));
    #[cfg(unix)]
    assert_eq!(mode(&ours), 0o600);
    // A key a newer build added survives a re-register (Electron rewrites the identity only).
    std::fs::write(&ours, read(&f).replace("\n}", ",\n  \"note\": \"newer\"\n}")).unwrap();
    envkit_core::base::broker_protocol::write_identity(&ours, "id-2", "s-2").unwrap();
    let v = obj(&ours);
    assert_eq!(keys(&v), ["installId", "secret", "registeredAt", "note"]);
    assert_eq!((v["installId"].as_str(), v["note"].as_str()), (Some("id-2"), Some("newer")));
}

// ── analytics.json (main/analytics.ts) ─────────────────────────────────────────────────

#[test]
fn analytics_json_from_the_box_reads_and_keeps_its_bytes() {
    let d = copy(&box_main(), &["analytics.json"]);
    let f = d.path().join("analytics.json");
    let before = read(&f);
    assert_eq!(envkit_core::base::broker_protocol::read_identity(&f).map(|x| x.0), Some("15510818-7723-0523-a181-74f859035905".to_string()));
    assert_eq!(envkit_core::app::telemetry::ui_language_sent(d.path()).as_deref(), Some("en"));
    // persistUiLanguageSent with the value it has: Electron's own bytes back.
    envkit_core::app::telemetry::store_set(d.path(), "uiLanguageSent", json!("en"));
    assert_eq!(read(&f), before);
    // A new language: one value changes, every other key and the order stay.
    envkit_core::app::telemetry::store_set(d.path(), "uiLanguageSent", json!("de"));
    assert_eq!(read(&f), before.replace("\"uiLanguageSent\": \"en\"", "\"uiLanguageSent\": \"de\""));
    #[cfg(unix)]
    assert_eq!(mode(&f), 0o600);
}

#[test]
fn analytics_401_keeps_only_the_seen_announcements_like_clear_identity() {
    // No seen ids: the file goes (Electron's rmSync).
    let d = copy(&box_main(), &["analytics.json"]);
    envkit_core::app::analytics::clear_identity(d.path());
    assert!(!d.path().join("analytics.json").exists());
    // Seen ids: only they stay, as JSON.stringify({ seenAnnouncements: seen }, null, 2).
    let f = d.path().join("analytics.json");
    std::fs::write(&f, read(&box_main().join("analytics.json")).replace("\"seenAnnouncements\": []", "\"seenAnnouncements\": [\n    \"a-1\",\n    \"b-2\"\n  ]")).unwrap();
    envkit_core::app::analytics::clear_identity(d.path());
    assert_eq!(read(&f), "{\n  \"seenAnnouncements\": [\n    \"a-1\",\n    \"b-2\"\n  ]\n}");
    assert_eq!(envkit_core::base::broker_protocol::read_identity(&f), None);
}

// ── machine-state.json and machine-id (main/machine.ts) ───────────────────────────────

#[test]
fn machine_state_from_the_box_reads_and_writes_like_state_write() {
    let d = copy(&box_main(), &["machine-state.json"]);
    let f = d.path().join("machine-state.json");
    let before = read(&f);
    assert_eq!(envkit_core::base::machine_state::read(d.path(), "Version").as_deref(), Some("0.33.0-beta.69"));
    assert_eq!(envkit_core::base::machine_state::read(d.path(), "PendingEvent").as_deref(), Some("none"));
    assert_eq!(envkit_core::base::machine_state::read(d.path(), "Nope"), None);
    // Writing a value it already has gives Electron's bytes back; a new key goes last.
    assert!(envkit_core::base::machine_state::write(d.path(), "Version", "0.33.0-beta.69"));
    assert_eq!(read(&f), before);
    assert!(envkit_core::base::machine_state::write(d.path(), "FeedbackGiven", "1"));
    assert_eq!(read(&f), before.replace("\n}", ",\n  \"FeedbackGiven\": \"1\"\n}"));
    // The machine id file (Electron's machine-id) is read as it is, trimmed.
    std::fs::write(d.path().join("machine-id"), "9b2f7a10-0000-4000-8000-000000000001\n").unwrap();
    assert_eq!(envkit_core::base::machine_state::hwid(d.path()), "9b2f7a10-0000-4000-8000-000000000001");
}

// ── env-paths.json (engine/windows-env.ts) ────────────────────────────────────────────

#[test]
fn env_paths_json_round_trips_like_save_managed_paths() {
    let d = copy(&box_main(), &["env-paths.json"]);
    let dd = DataDir::new(d.path());
    let before = read(&d.path().join("env-paths.json"));
    assert!(envkit_core::os::env_path::load_managed(&dd).is_empty());
    envkit_core::os::env_path::save_managed(&dd, &envkit_core::os::env_path::load_managed(&dd)).unwrap();
    assert_eq!(read(&d.path().join("env-paths.json")), before, "{{ paths: [] }} as Electron wrote it");
    let one = if cfg!(windows) { r"C:\Users\me\AppData\Local\envkit\bin" } else { "/home/me/.local/share/envkit/bin" };
    envkit_core::os::env_path::save_managed(&dd, &[one.to_string()]).unwrap();
    assert_eq!(read(&d.path().join("env-paths.json")), format!("{{\n  \"paths\": [\n    {}\n  ]\n}}", serde_json::to_string(one).unwrap()));
    assert_eq!(envkit_core::os::env_path::load_managed(&dd), [one]);
}

// ── sites-ignored.json (engine/sites-registry.ts) ─────────────────────────────────────

#[test]
fn sites_ignored_json_reads_and_keeps_electrons_bytes() {
    use envkit_core::settings::sites_ignored as ig;
    let d = copy(&data(), &["sites-ignored.json"]);
    let f = d.path().join("sites-ignored.json");
    assert_eq!(ig::load(&f), ["/srv/sites/Removed Shop", "/srv/sites/old-api", "/srv/sites/ünïcode"]);
    // Electron's key is path.resolve(root).toLowerCase().
    #[cfg(unix)]
    {
        let before = read(&f);
        assert!(ig::contains(&f, Path::new("/srv/sites/removed shop")));
        assert!(ig::contains(&f, Path::new("/srv/sites/x/../old-api")));
        // An existing entry again: nothing written.
        ig::add(&f, Path::new("/srv/sites/REMOVED SHOP")).unwrap();
        assert_eq!(read(&f), before);
        // Removing one rewrites the rest as JSON.stringify(roots, null, 2).
        ig::remove(&f, Path::new("/srv/sites/OLD-API")).unwrap();
        assert_eq!(read(&f), "[\n  \"/srv/sites/Removed Shop\",\n  \"/srv/sites/ünïcode\"\n]");
    }
    // Add then remove a folder: Electron's bytes back (on every OS).
    let mut f2 = read(&f);
    let extra = d.path().join("Another Site");
    ig::add(&f, &extra).unwrap();
    assert!(ig::contains(&f, &extra));
    ig::remove(&f, &extra).unwrap();
    assert_eq!(read(&f), std::mem::take(&mut f2));
}

#[test]
fn linking_a_folder_takes_it_off_the_removed_list() {
    use envkit_core::settings::config::{ConfigStore, Site};
    use envkit_core::settings::sites_ignored as ig;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("shop");
    std::fs::create_dir(&root).unwrap();
    let f = d.path().join("sites-ignored.json");
    ig::add(&f, &root).unwrap();
    ig::add(&f, &d.path().join("other")).unwrap();
    let store = ConfigStore::open(&d.path().join("config.toml")).unwrap();
    assert_eq!(store.ignored_roots_file(), f);
    store.add_site(Site { name: "shop".into(), root: root.clone(), ..Default::default() }).unwrap();
    assert_eq!(ig::load(&f), [d.path().join("other").to_string_lossy().into_owned()]);
}

// ── wake.json (engine/sleep/wake-server.ts) ───────────────────────────────────────────

#[test]
fn wake_json_port_is_read_for_the_running_check() {
    let src = data().join("wake.json");
    let v = obj(&src);
    assert_eq!(keys(&v), ["port", "secret"]);
    // The port Electron's listener wrote, pointed at a listener of this test.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("wake.json"), read(&src).replace(&v["port"].to_string(), &port.to_string())).unwrap();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut s, _) = l.accept().unwrap();
        let mut buf = [0u8; 256];
        let _ = s.read(&mut buf);
        let _ = s.write_all(b"HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n");
    });
    assert!(envkit_core::app::migration::electron_running(d.path(), std::time::Duration::from_secs(5)));
    server.join().unwrap();
    // Nothing listening: not running.
    std::fs::write(d.path().join("wake.json"), read(&src).replace(&v["port"].to_string(), "1")).unwrap();
    assert!(!envkit_core::app::migration::electron_running(d.path(), std::time::Duration::from_millis(500)));
}

// ── cron logs (engine/cron/manager.ts cronLogPath) ────────────────────────────────────

#[test]
fn cron_logs_live_where_electron_keeps_them() {
    let d = tempfile::tempdir().unwrap();
    let logs = d.path().join("logs");
    assert_eq!(envkit_core::sites::cron::log_path(&logs, "6b1f"), logs.join("cron").join("6b1f.log"));
    // A log the Electron app wrote is read by cron.tailLog (its last lines, newest last).
    std::fs::create_dir_all(logs.join("cron")).unwrap();
    std::fs::write(logs.join("cron").join("6b1f.log"), "--- 1 start: php artisan backup:run\nDone.\n--- end: ok\n").unwrap();
    assert_eq!(envkit_core::sites::cron::tail_log(&logs, "6b1f", 2).unwrap(), "Done.\n--- end: ok");
    assert_eq!(envkit_core::sites::cron::tail_log(&logs, "none-yet", 200).unwrap(), "");
    envkit_core::sites::cron::clear_log(&logs, "6b1f").unwrap();
    assert_eq!(read(&logs.join("cron").join("6b1f.log")), "");
    assert!(envkit_core::sites::cron::tail_log(&logs, "../config", 5).is_err());
}

// ── locales/ (main/user-locales.ts) ───────────────────────────────────────────────────

#[test]
fn locales_setup_writes_electrons_readme_and_template_bytes() {
    let src = data().join("locales");
    let en = obj(&src.join("_template.json"))["translation"].clone();
    assert!(en["nav"].is_object() && en.as_object().unwrap().len() > 20, "the bundled EN");
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("locales");
    // A stale template and README from an older build are replaced.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("_template.json"), "{}").unwrap();
    std::fs::write(dir.join("_README.md"), "old").unwrap();
    let got = envkit_core::app::user_locales::setup(&dir, &en);
    assert_eq!(got, json!([]));
    assert_eq!(std::fs::read(dir.join("_README.md")).unwrap(), std::fs::read(src.join("_README.md")).unwrap());
    assert_eq!(std::fs::read(dir.join("_template.json")).unwrap(), std::fs::read(src.join("_template.json")).unwrap(), "JSON.stringify(template, null, 2) bytes");
}

#[test]
fn locales_setup_loads_user_files_like_read_user_locales() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("locales");
    std::fs::create_dir_all(&dir).unwrap();
    // A new language, an override of a built-in one, files Electron skips.
    std::fs::write(dir.join("xx.json"), r#"{"_meta":{"label":"Xx Test","dir":"rtl"},"translation":{"nav":{"sites":"Sitez"}}}"#).unwrap();
    std::fs::write(dir.join("de.json"), r#"{"_meta":{"label":"Deutsch (eigene)"},"translation":{"nav":{"sites":"Seiten"}}}"#).unwrap();
    std::fs::write(dir.join("_x.json"), r#"{"_meta":{"label":"Hidden"},"translation":{}}"#).unwrap();
    std::fs::write(dir.join("broken.json"), "{ nope").unwrap();
    std::fs::write(dir.join("notes.txt"), "x").unwrap();
    std::fs::write(dir.join("nolabel.JSON"), r#"{"translation":{"a":"b"}}"#).unwrap();
    let got = envkit_core::app::user_locales::setup(&dir, &json!({ "nav": { "sites": "Sites" } }));
    let codes: Vec<&str> = got.as_array().unwrap().iter().map(|b| b["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["de", "nolabel", "xx"]);
    assert_eq!(got[0], json!({ "code": "de", "label": "Deutsch (eigene)", "dir": "ltr", "translation": { "nav": { "sites": "Seiten" } } }));
    assert_eq!(got[1], json!({ "code": "nolabel", "label": "nolabel", "dir": "ltr", "translation": { "a": "b" } }));
    assert_eq!(got[2], json!({ "code": "xx", "label": "Xx Test", "dir": "rtl", "translation": { "nav": { "sites": "Sitez" } } }));
    // The template carries the EN given now, and user files are never touched.
    assert_eq!(obj(&dir.join("_template.json"))["translation"], json!({ "nav": { "sites": "Sites" } }));
    assert_eq!(read(&dir.join("broken.json")), "{ nope");
}
