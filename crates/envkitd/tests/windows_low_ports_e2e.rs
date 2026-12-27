//! Windows: a site on ports 80 and 443 with EnvKit running as a normal user. Windows has no
//! privileged ports, so the Electron app needs nothing for this in its run-as-user mode
//! (elevation-policy.ts; no port fallback either); the Rust engine used to refuse the start
//! ("needs permission to use port(s) [80, 443]").
//!
//! The daemon runs through the restricted launch (Administrators deny-only, no privileges, as
//! pg_ctl starts PostgreSQL), and nginx with it. The machine's own web server keeps 80/443 on
//! 0.0.0.0 (an installed EnvKit's): this nginx binds 127.0.0.2 only (LAN access off and the
//! ENVKIT_LISTEN_LOOPBACK test seam), and is never stopped or touched. When 127.0.0.2:80/443
//! can't be bound next to it, the test says so and skips.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

use serde_json::json;

const LOOPBACK: &str = "127.0.0.2";

fn curl(ca: &Path, url: &str, port: u16) -> (bool, String, String) {
    let out = Command::new("curl.exe")
        .args(["-sS", "--ssl-no-revoke", "--max-time", "10", "--cacert"])
        .arg(ca)
        .args(["--resolve", &format!("hello.test:{port}:{LOOPBACK}"), url])
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_site_answers_on_80_and_443_without_admin_rights() {
    for port in [80u16, 443] {
        if let Err(e) = TcpListener::bind((LOOPBACK, port)) {
            eprintln!("SKIP: {LOOPBACK}:{port} can't be bound next to this machine's own web server ({e}); nothing was stopped");
            return;
        }
    }
    // The restricted launch really drops the administrator rights.
    let whoami = common::restricted_launcher().args(["whoami.exe", "/groups"]).output().unwrap();
    let groups = String::from_utf8_lossy(&whoami.stdout).to_string();
    let admins = groups.lines().find(|l| l.contains("S-1-5-32-544")).unwrap_or_default().to_string();
    assert!(admins.contains("deny only"), "BUILTIN\\Administrators must be deny-only: {groups}");

    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site = home.join("Sites").join("hello");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "hello on 80/443").unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nlan_access = false\n[services.nginx]\nport = 80\nssl_port = 443\n").unwrap();
    let lo = Path::new(LOOPBACK);
    let (daemon, c) = common::spawn_env_restricted(&data, &home, &[("ENVKIT_LISTEN_LOOPBACK", lo)]).await;

    let low = c.call("status", json!({})).await.unwrap();
    assert_eq!((low["lowPorts"]["needed"].clone(), low["lowPorts"]["ready"].clone()), (json!(false), json!(true)), "nothing to enable on Windows: {}", low["lowPorts"]);
    let r = c.call("services.install", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("install nginx: {e}"));
    assert_eq!(r["service"]["installed"], true, "{r}");
    c.call("sites.add", json!({ "name": "hello", "root": site })).await.unwrap();
    let s = c.call("services.start", json!({ "id": "nginx" })).await.unwrap();
    // A machine web server started with administrator rights holds 0.0.0.0:80: Windows then refuses the
    // restricted (non-admin) nginx a bind next to it (os error 10013), although this elevated test
    // process could bind it above. That is the machine, not EnvKit: say so and skip, as above.
    if s["state"] == "failed" && s["reason"].as_str().is_some_and(|r| r.contains("can't be bound") && r.contains("10013")) {
        eprintln!("SKIP: the restricted nginx can't bind {LOOPBACK} next to this machine's own (elevated) web server: {}", s["reason"]);
        drop(daemon);
        return;
    }
    assert_eq!(s["state"], "running", "{s}");

    let conf = std::fs::read_to_string(data.join("generated").join("nginx").join("sites").join("hello.conf")).unwrap_or_default();
    let ca = data.join("certs").join("ca.crt");
    let (ok, body, err) = curl(&ca, "http://hello.test/", 80);
    assert!(ok && body == "hello on 80/443", "http://hello.test on {LOOPBACK}:80: {body} {err}\n{conf}");
    let (ok, body, err) = curl(&ca, "https://hello.test/", 443);
    assert!(ok && body == "hello on 80/443", "https://hello.test on {LOOPBACK}:443: {body} {err}");
    c.call("services.stop", json!({ "id": "nginx" })).await.unwrap();

    // Start all, in the bridge's order (envkit.start, the tray's Start all): the status says
    // nothing is needed for 80/443, so no ports.enableLow step, and the web server comes up.
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!(st["lowPorts"]["needed"], json!(false), "{}", st["lowPorts"]);
    c.call("services.startAll", json!({})).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    let nginx = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").cloned().unwrap();
    assert_eq!(nginx["state"], "running", "{nginx}");
    let (ok, body, err) = curl(&ca, "https://hello.test/", 443);
    assert!(ok && body == "hello on 80/443", "after Start all: {body} {err}");
    c.call("services.stopAll", json!({})).await.unwrap();
    drop(c);
    drop(daemon);
    for port in [80u16, 443] {
        assert!(TcpListener::bind((LOOPBACK, port)).is_ok(), "{LOOPBACK}:{port} released");
    }
}
