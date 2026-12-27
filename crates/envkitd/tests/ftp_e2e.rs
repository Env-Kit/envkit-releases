//! The built-in FTP service (Env-Kit/envkit-releases#71) through the real envkitd and a real FTP
//! client (curl): no user → no start; users added (hashed); started through MCP's start_service;
//! upload / list / download / delete in the projects folder; a wrong password refused; `..`,
//! absolute paths and a link (junction on Windows) pointing out of the folder refused; a user
//! kept to one folder; FTPS with EnvKit's CA; Start all only when turned on; Stop all; the log
//! never holds a password.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

const PASS: &str = "s3cret-Pass9";

fn curl(args: &[&str]) -> (i32, String, String) {
    let out = Command::new("curl").args(["-sS", "--max-time", "20"]).args(args).output().expect("curl on PATH");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn ftp_state(st: &Value) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == "ftp").unwrap_or_else(|| panic!("no ftp row: {st}")).clone()
}

/// A passive range nothing listens on (20 ports above a free one).
fn passive_range() -> (u16, u16) {
    loop {
        let p = common::free_port();
        if p < 60000 && (p..p + 20).all(|q| std::net::TcpListener::bind(("127.0.0.1", q)).is_ok()) {
            return (p, p + 19);
        }
    }
}

fn link_out(link: &Path, target: &Path) {
    #[cfg(windows)]
    {
        let out = Command::new("cmd").arg("/c").arg("mklink").arg("/J").arg(link).arg(target).output().unwrap();
        assert!(out.status.success(), "mklink /J: {}", String::from_utf8_lossy(&out.stderr));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ftp_service_end_to_end_with_curl() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, projects, outside) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("projects"), tmp.path().join("outside"));
    for d in [&data, &home, &projects.join("site-a"), &projects.join("site-b"), &outside] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(outside.join("secret.txt"), "not for ftp").unwrap();
    std::fs::write(tmp.path().join("secret.txt"), "not for ftp either").unwrap();
    link_out(&projects.join("escape"), &outside);
    let port = common::free_port();
    let (p0, p1) = passive_range();
    let proj = projects.to_string_lossy().replace('\\', "/");
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\nlan_access = false\nprojects_dir = \"{proj}\"\n\n[services.ftp]\nport = {port}\npassive_start = {p0}\npassive_end = {p1}\n"),
    )
    .unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Off by default, listed, not running; no user yet → the start says what to do.
    let st = c.call("status", json!({})).await.unwrap();
    let row = ftp_state(&st);
    assert_eq!((row["state"].clone(), row["installed"].clone(), row["enabled"].clone(), row["ports"].clone()), (json!("stopped"), json!(true), json!(false), json!([port])), "{row}");
    let e = c.call("services.start", json!({ "id": "ftp" })).await.unwrap_err();
    assert!(e.message.contains("Add an FTP user first"), "{}", e.message);

    // Users: hashed on disk, never answered with a hash; bad ones refused.
    c.call("ftp.addUser", json!({ "name": "alice", "password": PASS })).await.unwrap();
    let users = c.call("ftp.addUser", json!({ "name": "bob", "password": "bobs-password", "home": "site-b" })).await.unwrap();
    assert_eq!(users, json!([{ "name": "alice", "home": "" }, { "name": "bob", "home": "site-b" }]));
    assert!(c.call("ftp.addUser", json!({ "name": "eve", "password": "long-enough", "home": "../outside" })).await.is_err());
    assert!(c.call("ftp.addUser", json!({ "name": "eve", "password": "short" })).await.is_err());
    let raw = std::fs::read_to_string(data.join("ftp").join("users.json")).unwrap();
    assert!(!raw.contains(PASS) && !raw.contains("bobs-password") && raw.contains("$2"), "{raw}");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("alice"), "users stay out of config.toml");

    // A port that is EnvKit's own is refused.
    let mysql = st["ports"]["mysql"].as_u64().unwrap();
    let e = c.call("ftp.saveSettings", json!({ "patch": { "port": mysql } })).await.unwrap_err();
    assert!(e.message.contains("already EnvKit's"), "{}", e.message);

    // Started through MCP's generic tool.
    let st = c.call("start_service", json!({ "name": "ftp" })).await.unwrap_or_else(|e| panic!("start_service: {}", e.message));
    assert_eq!(ftp_state(&st)["state"], "running", "{st}");
    let info = c.call("ftp.settings", json!({})).await.unwrap();
    assert_eq!(info["status"]["bind"], "127.0.0.1", "loopback without LAN access: {info}");
    assert_eq!(info["rootResolved"].as_str().map(|s| s.replace('\\', "/")), Some(proj.clone()), "{info}");

    let base = format!("ftp://127.0.0.1:{port}");
    let alice = format!("alice:{PASS}");
    let up = tmp.path().join("hello.txt");
    std::fs::write(&up, "hello over ftp\n").unwrap();

    // Upload, list, download, delete.
    let (code, _, err) = curl(&["--user", &alice, "-T", up.to_str().unwrap(), &format!("{base}/site-a/hello.txt")]);
    assert_eq!(code, 0, "upload: {err}");
    assert_eq!(std::fs::read_to_string(projects.join("site-a").join("hello.txt")).unwrap(), "hello over ftp\n");
    let (code, out, err) = curl(&["--user", &alice, "--list-only", &format!("{base}/site-a/")]);
    assert_eq!(code, 0, "list: {err}");
    assert!(out.lines().any(|l| l.trim() == "hello.txt"), "{out}");
    let (code, out, err) = curl(&["--user", &alice, &format!("{base}/site-a/hello.txt")]);
    assert_eq!((code, out.as_str()), (0, "hello over ftp\n"), "download: {err}");
    // The same way of asking as the refusals below, on a path inside: it works (they're not
    // refused for the way they're sent).
    let (code, out, err) = curl(&["--user", &alice, "--path-as-is", "--ftp-method", "nocwd", &format!("{base}/site-b/../site-a/hello.txt")]);
    assert_eq!((code, out.as_str()), (0, "hello over ftp
"), "control: {err}");
    let (code, _, err) = curl(&["--user", &alice, "-Q", "DELE /site-a/hello.txt", &format!("{base}/")]);
    assert_eq!(code, 0, "delete: {err}");
    assert!(!projects.join("site-a").join("hello.txt").exists());

    // A wrong password and an unknown user are refused (curl 67: login denied).
    let (code, _, _) = curl(&["--user", "alice:wrong-password", &format!("{base}/")]);
    assert_eq!(code, 67);
    let (code, _, _) = curl(&["--user", "mallory:whatever1", &format!("{base}/")]);
    assert_eq!(code, 67);

    // Out of the folder: `..`, an absolute path, a link pointing out. Sent as they are
    // (--path-as-is, no CWD splitting) so the server, not curl, decides.
    for path in ["../secret.txt", "/../secret.txt", "site-a/../../secret.txt", "escape/secret.txt", "/escape/secret.txt"] {
        let (code, out, _) = curl(&["--user", &alice, "--path-as-is", "--ftp-method", "nocwd", &format!("{base}/{path}")]);
        assert!(code != 0 && !out.contains("not for ftp"), "{path}: read outside the folder ({code}): {out}");
    }
    let (code, _, _) = curl(&["--user", &alice, "--path-as-is", "--ftp-method", "nocwd", "-T", up.to_str().unwrap(), &format!("{base}/../evil.txt")]);
    assert_ne!(code, 0, "upload above the folder");
    let (code, _, _) = curl(&["--user", &alice, "--path-as-is", "--ftp-method", "nocwd", "-T", up.to_str().unwrap(), &format!("{base}/escape/evil.txt")]);
    assert_ne!(code, 0, "upload through a link out");
    assert!(!tmp.path().join("evil.txt").exists() && !outside.join("evil.txt").exists());
    let (code, _, _) = curl(&["--user", &alice, "-Q", "CWD ..", "--list-only", &format!("{base}/")]);
    assert!(code == 0 || code == 21, "CWD .. at the root stays at the root ({code})");

    // bob is kept to site-b: his `/` is site-b, and site-a is out of reach.
    let (code, _, err) = curl(&["--user", "bob:bobs-password", "-T", up.to_str().unwrap(), &format!("{base}/from-bob.txt")]);
    assert_eq!(code, 0, "bob upload: {err}");
    assert!(projects.join("site-b").join("from-bob.txt").exists());
    let (code, _, _) = curl(&["--user", "bob:bobs-password", "--path-as-is", "--ftp-method", "nocwd", &format!("{base}/../site-a/")]);
    assert_ne!(code, 0, "bob reached site-a");

    // FTPS (AUTH TLS) with a certificate from EnvKit's CA.
    let ca = data.join("certs").join("ca.crt");
    let mut tls = vec!["--ssl-reqd", "--cacert", ca.to_str().unwrap(), "--user", &alice, "--list-only"];
    if cfg!(windows) {
        tls.push("--ssl-no-revoke");
    }
    // By name: Windows' curl (Schannel) matches only DNS names, not the certificate's IP entry.
    let url = format!("ftp://localhost:{port}/");
    tls.push(&url);
    let (code, out, err) = curl(&tls);
    assert_eq!(code, 0, "FTPS: {err}");
    assert!(out.lines().any(|l| l.trim() == "site-a"), "{out}");

    // Stop all stops it; Start all leaves it off until it is turned on.
    let st = c.call("stop_all", json!({})).await.unwrap();
    assert_eq!(ftp_state(&st)["state"], "stopped", "{st}");
    c.call("services.startAll", json!({})).await.unwrap();
    assert_eq!(ftp_state(&c.call("status", json!({})).await.unwrap())["state"], "stopped", "off by default: not in Start all");
    let saved = c.call("ftp.saveSettings", json!({ "patch": { "enabled": true } })).await.unwrap();
    assert_eq!(saved["settings"]["enabled"], true);
    c.call("services.startAll", json!({})).await.unwrap();
    assert_eq!(ftp_state(&c.call("status", json!({})).await.unwrap())["state"], "running", "turned on: in Start all");
    let (code, _, err) = curl(&["--user", &alice, "--list-only", &format!("{base}/")]);
    assert_eq!(code, 0, "after Start all: {err}");

    // LAN access alone keeps FTP on this machine; FTP's own "Allow connections from other
    // devices" opens it, and turning LAN access off closes it again (a running server follows).
    c.call("settings.save", json!({ "patch": { "general": { "lan_access": true } } })).await.unwrap_or_else(|e| panic!("lan on: {}", e.message));
    let info = c.call("ftp.settings", json!({})).await.unwrap();
    assert_eq!((info["status"]["bind"].clone(), info["lanOpen"].clone(), info["settings"]["allowLan"].clone()), (json!("127.0.0.1"), json!(false), json!(false)), "LAN access alone: {info}");
    assert_eq!(info["hosts"], json!(["127.0.0.1"]), "{info}");
    let info = c.call("ftp.saveSettings", json!({ "patch": { "allowLan": true } })).await.unwrap();
    assert_eq!((info["status"]["state"].clone(), info["status"]["bind"].clone(), info["lanOpen"].clone()), (json!("running"), json!("0.0.0.0"), json!(true)), "both on: {info}");
    let (code, _, err) = curl(&["--user", &alice, "--list-only", &format!("{base}/")]);
    assert_eq!(code, 0, "after the LAN restart: {err}");
    c.call("settings.save", json!({ "patch": { "general": { "lan_access": false } } })).await.unwrap_or_else(|e| panic!("lan off: {}", e.message));
    let info = c.call("ftp.settings", json!({})).await.unwrap();
    assert_eq!((info["status"]["state"].clone(), info["status"]["bind"].clone(), info["lanOpen"].clone()), (json!("running"), json!("127.0.0.1"), json!(false)), "LAN access off closes FTP too: {info}");
    assert_eq!(info["settings"]["allowLan"], true, "FTP's own switch is kept");

    let st = c.call("stop_service", json!({ "name": "ftp" })).await.unwrap();
    assert_eq!(ftp_state(&st)["state"], "stopped");
    let (code, _, _) = curl(&["--user", &alice, &format!("{base}/")]);
    assert_eq!(code, 7, "nothing listens after Stop");

    // The log: logins and refusals, never a password.
    let log = std::fs::read_to_string(data.join("logs").join("ftp.log")).unwrap();
    assert!(log.contains("alice logged in") && log.contains("wrong password for alice") && log.contains("no user mallory"), "{log}");
    assert!(!log.contains(PASS) && !log.contains("wrong-password") && !log.contains("bobs-password"), "{log}");
    let logs = c.call("logs.list", json!({})).await.unwrap();
    assert!(logs.to_string().contains("ftp.log"), "{logs}");
}

/// Start with no projects folder
/// yet failed, and "Explain" on that failure did not know the service.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ftp_starts_before_the_first_site_and_can_be_diagnosed() {
    const REPORTED_START: &str = "Error occurred in handler for 'envkit:services:start': Error: The FTP folder ~\\AppData\\Local\\envkit\\projects doesn't exist. Create it or pick another in Services → FTP → Settings.";
    const REPORTED_EXPLAIN: &str = "Error occurred in handler for 'envkit:service:explain': Error: no service \"ftp\"";
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let port = common::free_port();
    let (p0, p1) = passive_range();
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.ftp]\nport = {port}\npassive_start = {p0}\npassive_end = {p1}\n"),
    )
    .unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    c.call("ftp.addUser", json!({ "name": "alice", "password": PASS })).await.unwrap();
    let projects = data.join("projects");
    let _ = std::fs::remove_dir(&projects);
    assert!(!projects.exists());

    // Explain reads this diagnosis first.
    let d = c.call("services.diagnose", json!({ "id": "ftp" })).await.unwrap_or_else(|e| panic!("{REPORTED_EXPLAIN} was the report: {e:?}"));
    assert_eq!((d["port"].clone(), d["running"].clone()), (json!(port), json!(false)), "{d}");
    assert!(d["issues"].as_array().unwrap().iter().any(|i| i["kind"] == "missing-datadir"), "{d}");

    c.call("services.start", json!({ "id": "ftp" })).await.unwrap_or_else(|e| panic!("{REPORTED_START} was the report: {}", e.message));
    assert!(projects.is_dir());
    let d = c.call("services.diagnose", json!({ "id": "ftp" })).await.unwrap();
    assert_eq!((d["running"].clone(), d["issues"].clone()), (json!(true), json!([])), "{d}");
    c.call("stop_service", json!({ "name": "ftp" })).await.unwrap();

    // A folder picked in Settings that is gone is named, not made; Repair makes it and starts.
    let picked = tmp.path().join("picked");
    std::fs::create_dir_all(&picked).unwrap();
    c.call("ftp.saveSettings", json!({ "patch": { "root": picked } })).await.unwrap();
    std::fs::remove_dir(&picked).unwrap();
    let e = c.call("services.start", json!({ "id": "ftp" })).await.unwrap_err();
    assert!(e.message.contains("doesn't exist. Create it or pick another in Services → FTP → Settings."), "{}", e.message);
    assert!(!picked.exists());
    let r = c.call("services.repair", json!({ "id": "ftp" })).await.unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!((r["started"].clone(), r["diagnosis"]["running"].clone()), (json!(true), json!(true)), "{r}");
    assert!(picked.is_dir());
}
