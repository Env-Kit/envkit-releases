//! The three PHP settings classic had and the new app hid until the daemon acted on them,
//! end to end with a real PHP and nginx:
//! - Settings → Startup → per-project php_error.log (`general.php_project_error_log`)
//! - Tools → Xdebug → debug automatically when PhpStorm has breakpoints (`general.xdebug_breakpoints`)
//! - Settings → Startup → auto-restart PHP (`general.php_auto_restart`)
//!
//! Windows only: Xdebug is fetched from PECL there (macOS's PHP build has it already, and the
//! crash loop uses taskkill).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// The page's last line: err.php prints PHP's error_log after the warning, which
/// display_errors (On in EnvKit's php.ini) shows first.
fn last_line(s: &str) -> String {
    s.lines().last().unwrap_or("").trim().replace('\\', "/")
}

/// The HTTP status of `path` on `host` (a plain-HTTP port).
fn code_on(host: &str, port: u16, path: &str) -> String {
    let out = Command::new("curl.exe").args(["-s", "-o", "NUL", "-w", "%{http_code}", "--max-time", "20", "--resolve", &format!("{host}:{port}:127.0.0.1"), &format!("http://{host}:{port}{path}")]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn code(http: u16, path: &str) -> String {
    code_on("hello.test", http, path)
}

fn get_on(host: &str, port: u16, path: &str) -> String {
    let out = Command::new("curl.exe").args(["-sS", "--max-time", "20", "--resolve", &format!("{host}:{port}:127.0.0.1"), &format!("http://{host}:{port}{path}")]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn get(http: u16, path: &str) -> String {
    let out = Command::new("curl.exe").args(["-sS", "--max-time", "20", "--resolve", &format!("hello.test:{http}:127.0.0.1"), &format!("http://hello.test:{http}{path}")]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

async fn until(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

const BREAKPOINT_WS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4">
  <component name="XDebuggerManager">
    <breakpoint-manager>
      <breakpoints>
        <line-breakpoint enabled="true" type="php"><url>file://$PROJECT_DIR$/public/xd.php</url><line>1</line></line-breakpoint>
      </breakpoints>
    </breakpoint-manager>
  </component>
</project>"#;

fn php_state(st: &Value) -> String {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == "php").map(|s| s["state"].as_str().unwrap_or("").to_string()).unwrap_or_default()
}

fn php_pid(st: &Value) -> Option<u64> {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == "php")?["pid"].as_u64()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_error_log_breakpoints_and_auto_restart() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let (http, https, fpm) = (common::free_port(), common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    for id in ["php", "nginx"] {
        c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {e:?}"));
    }
    let site = tmp.path().join("Sites").join("hello");
    let public = site.clone();
    std::fs::create_dir_all(&public).unwrap();
    std::fs::write(public.join("err.php"), "<?php trigger_error('probe-' . ($_GET['n'] ?? ''), E_USER_WARNING); echo ini_get('error_log');").unwrap();
    std::fs::write(public.join("xd.php"), "<?php echo extension_loaded('xdebug') ? 'x' : '-';").unwrap();
    // A git repo with a commit, so the .gitignore rule applies (not a clone in progress).
    let git = |args: &[&str]| Command::new("git").arg("-C").arg(&site).args(args).output().unwrap();
    git(&["init", "-q"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
    c.call("sites.add", json!({ "name": "hello", "root": site })).await.unwrap();
    for id in ["php", "nginx"] {
        assert_eq!(c.call("services.start", json!({ "id": id })).await.unwrap()["state"], "running", "{id}");
    }

    // ---- per-project php_error.log ----
    let log = site.join("php_error.log");
    get(http, "/err.php?n=before");
    assert!(!log.exists(), "off: nothing is written into the project");
    // A user's own auto_prepend_file: the switch is refused, nothing saved.
    let ini = data.join("conf").join("php").join("php.ini");
    let ini_text = std::fs::read_to_string(&ini).unwrap();
    std::fs::write(&ini, format!("{ini_text}\nauto_prepend_file = \"C:/mine/boot.php\"\n")).unwrap();
    let refused = c.call("settings.save", json!({ "patch": { "general": { "php_project_error_log": true } } })).await.unwrap_err().message;
    assert!(refused.contains("already sets auto_prepend_file") && refused.ends_with("Remove it to use the per-project php_error.log."), "{refused}");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("php_project_error_log = true"), "nothing saved");
    std::fs::write(&ini, ini_text).unwrap();
    c.call("settings.save", json!({ "patch": { "general": { "php_project_error_log": true } } })).await.unwrap();
    let shown = get(http, "/err.php?n=on");
    assert_eq!(last_line(&shown), log.to_string_lossy().replace('\\', "/"), "PHP's error_log is the project's file: {shown}");
    until("the warning in the project's php_error.log", 10, || std::fs::read_to_string(&log).unwrap_or_default().contains("probe-on")).await;
    // Kept out of git through the repo's local exclude file; the tracked .gitignore is untouched.
    assert!(std::fs::read_to_string(site.join(".git").join("info").join("exclude")).unwrap_or_default().lines().any(|l| l == "php_error.log"), "kept out of git");
    assert!(!site.join(".gitignore").exists(), "no .gitignore written");
    let st = Command::new("git").arg("-C").arg(&site).args(["status", "--porcelain"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&st.stdout).contains("php_error.log"), "git does not see it");
    assert_eq!(code(http, "/php_error.log"), "404", "the log is never served");
    assert_eq!(code(http, "/PHP_ERROR.LOG"), "404", "in any case (NTFS serves it under any case)");
    c.call("settings.save", json!({ "patch": { "general": { "php_project_error_log": false } } })).await.unwrap();
    let shown = get(http, "/err.php?n=off");
    assert_ne!(last_line(&shown), log.to_string_lossy().replace('\\', "/"), "off again: the global log: {shown}");
    assert!(!std::fs::read_to_string(&log).unwrap_or_default().contains("probe-off"));

    // ---- PhpStorm breakpoints ----
    let st = detail(&c).await;
    assert_eq!((st["settingOn"].clone(), st["blocker"].clone()), (json!(false), json!("setting-off")), "{st}");
    let x = c.call("xdebug.install", json!({})).await.unwrap_or_else(|e| panic!("xdebug.install: {}", e.message));
    assert_eq!(x["available"], true, "{x}");
    c.call("settings.save", json!({ "patch": { "general": { "xdebug_breakpoints": true } } })).await.unwrap();
    assert_eq!(detail(&c).await["blocker"], "xdebug-off", "needs on-demand Xdebug first");
    c.call("settings.save", json!({ "patch": { "general": { "xdebug": true } } })).await.unwrap();
    let st = detail(&c).await;
    assert_eq!((st["blocker"].clone(), st["hasBreakpoints"].clone(), st["debugging"].clone()), (Value::Null, json!(false), json!(false)), "{st}");
    // The twin is up once a triggered request reaches it.
    until("the Xdebug twin answers a trigger", 40, || get(http, "/xd.php?XDEBUG_TRIGGER=1") == "x").await;
    assert_eq!(get(http, "/xd.php"), "-", "no breakpoints: the fast PHP");
    let flag = data.join("generated").join("xdebug-breakpoints").join("hello.flag");

    // PhpStorm opens the project and sets a breakpoint: every request is debugged.
    std::fs::create_dir_all(site.join(".idea")).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    std::fs::write(site.join(".idea").join("workspace.xml"), BREAKPOINT_WS).unwrap();
    until("the flag after a breakpoint", 40, || flag.is_file()).await;
    assert_eq!(get(http, "/xd.php"), "x", "a plain request goes to the twin");
    // Routed, a script that does not exist is still a 404 (no PHP for /uploads/a.jpg/x.php).
    std::fs::create_dir_all(site.join("uploads")).unwrap();
    std::fs::write(site.join("uploads").join("a.jpg"), "<?php echo 'ran';").unwrap();
    assert_eq!(code(http, "/uploads/a.jpg/x.php"), "404");
    assert_eq!(code(http, "/nope.php"), "404");
    let st = detail(&c).await;
    assert_eq!((st["hasBreakpoints"].clone(), st["debugging"].clone()), (json!(true), json!(true)), "{st}");
    // The breakpoint removed: back to normal, without a reload.
    std::fs::write(site.join(".idea").join("workspace.xml"), BREAKPOINT_WS.replace(r#"enabled="true" "#, "")).unwrap();
    until("the flag gone after the breakpoint is disabled", 40, || !flag.exists()).await;
    assert_eq!(get(http, "/xd.php"), "-");
    // The setting off: no watch, no flag, no route.
    std::fs::write(site.join(".idea").join("workspace.xml"), BREAKPOINT_WS).unwrap();
    until("the flag back", 40, || flag.is_file()).await;
    c.call("settings.save", json!({ "patch": { "general": { "xdebug_breakpoints": false } } })).await.unwrap();
    assert!(!flag.exists(), "turning it off removes the flag");
    assert!(!std::fs::read_to_string(data.join("conf/nginx/nginx.conf")).unwrap().contains("envkit_cookie"));
    assert_eq!(get(http, "/xd.php"), "-");
    c.call("settings.save", json!({ "patch": { "general": { "xdebug": false } } })).await.unwrap();

    // ---- auto-restart ----
    // Make PHP crash until the supervisor gives up (Failed): the binary is renamed away and the
    // running PHP killed (the whole tree, so no FastCGI child keeps the port), so every restart
    // fails at once. The binary comes back afterwards.
    let st = c.call("status", json!({})).await.unwrap();
    let binary = std::path::PathBuf::from(st["services"].as_array().unwrap().iter().find(|s| s["id"] == "php").unwrap()["binary"].as_str().unwrap());
    let parked = binary.with_extension("exe.parked");
    async fn crash_until_failed(c: &envkitd::client::Client, binary: &std::path::Path, parked: &std::path::Path) {
        let st = c.call("status", json!({})).await.unwrap();
        assert_eq!(php_state(&st), "running", "{st}");
        std::fs::rename(binary, parked).unwrap();
        let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &php_pid(&st).unwrap().to_string()]).output();
        let end = Instant::now() + Duration::from_secs(90);
        loop {
            let st = c.call("status", json!({})).await.unwrap();
            if php_state(&st) == "failed" {
                return;
            }
            assert!(Instant::now() < end, "PHP never reached Failed: {st}");
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    crash_until_failed(&c, &binary, &parked).await;
    std::fs::rename(&parked, &binary).unwrap();
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "failed", "auto-restart off: PHP stays down");
    c.call("settings.save", json!({ "patch": { "general": { "php_auto_restart": true } } })).await.unwrap();
    // A Failed PHP that never ran again since is not "armed" (a start that never got PHP running
    // is not retried): start it, then make it fail again.
    assert_eq!(c.call("services.start", json!({ "id": "php" })).await.unwrap()["state"], "running");
    crash_until_failed(&c, &binary, &parked).await;
    // Auto-restart tries at once and fails (no binary yet); with the binary back, its 15 s check
    // brings PHP up.
    std::fs::rename(&parked, &binary).unwrap();
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        let st = c.call("status", json!({})).await.unwrap();
        if php_state(&st) == "running" {
            break;
        }
        assert!(Instant::now() < end, "auto-restart never brought PHP back: {st}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert_eq!(get(http, "/xd.php"), "-", "PHP answers again");
    // A user stop is respected.
    c.call("services.stop", json!({ "id": "php" })).await.unwrap();
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "stopped", "a stopped PHP stays stopped");

    // ---- Apache (mod_fcgid): a project path past FcgidInitialEnv's 256-byte buffer ----
    let (ahttp, ahttps) = (common::free_port(), common::free_port());
    c.call("ports.set", json!({ "patch": { "apacheHttp": ahttp, "apacheSsl": ahttps } })).await.unwrap();
    c.call("install_service", json!({ "id": "apache", "version": "2.4.68" })).await.unwrap_or_else(|e| panic!("install apache: {}", e.message));
    // A root whose php_error.log path is about 300 characters: past mod_fcgid's 256-byte
    // FcgidInitialEnv buffer (and Windows' old 260, which PHP and Apache handle).
    let base = tmp.path().join("Sites");
    let mut long = base.clone();
    while long.to_string_lossy().len() + 1 + "php_error.log".len() < 300 {
        long = long.join("x".repeat(40));
    }
    std::fs::create_dir_all(&long).unwrap();
    c.call("settings.save", json!({ "patch": { "general": { "php_project_error_log": true } } })).await.unwrap();
    std::fs::write(long.join("err.php"), "<?php trigger_error('apache-probe', E_USER_WARNING); echo ini_get('error_log');").unwrap();
    let long_log = long.join("php_error.log");
    let want = long_log.to_string_lossy().replace('\\', "/");
    assert!(want.len() > 256, "{want}");
    c.call("sites.add", json!({ "name": "longsite", "root": long })).await.unwrap();
    c.call("set_web_server", json!({ "server": "apache" })).await.unwrap_or_else(|e| panic!("set_web_server: {}", e.message));
    let vhosts = std::fs::read_to_string(data.join("conf").join("apache").join("envkit-apache.conf")).unwrap();
    assert!(vhosts.contains(&format!("SetEnv ENVKIT_PROJECT_ERROR_LOG \"{want}\"")), "{vhosts}");
    let end = Instant::now() + Duration::from_secs(40);
    let mut shown = String::new();
    while Instant::now() < end {
        shown = last_line(&get_on("longsite.test", ahttp, "/err.php"));
        if shown == want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(shown, want, "the whole path reaches PHP through mod_fcgid");
    until("the warning in the long project's php_error.log", 10, || std::fs::read_to_string(&long_log).unwrap_or_default().contains("apache-probe")).await;
    assert_eq!(code_on("longsite.test", ahttp, "/php_error.log"), "403", "Apache refuses the log");
    assert_eq!(code_on("longsite.test", ahttp, "/PHP_ERROR.LOG"), "403", "in any case");
    c.call("services.setWebServer", json!({ "server": "nginx" })).await.unwrap();
}

async fn detail(c: &envkitd::client::Client) -> Value {
    c.call("sites.detailExtra", json!({ "name": "hello" })).await.unwrap()["xdebugBreakpoints"].clone()
}
