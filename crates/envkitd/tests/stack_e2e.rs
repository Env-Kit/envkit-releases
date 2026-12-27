//! End to end: the real envkitd binary with a fresh data dir and HOME runs the
//! distro's nginx + php-fpm + redis, serves `hello.test` over HTTPS from its own
//! CA, pushes status events, and leaves nothing running after SIGTERM.
//! Skipped (with a message) where nginx/php-fpm/redis/curl aren't installed.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use envkitd::client::Client;
use serde_json::json;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn have(bin: &str) -> bool {
    Command::new("sh").arg("-c").arg(format!("command -v {bin} || ls /usr/sbin/{bin}* ")).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
}

struct Daemon {
    child: Child,
    data: PathBuf,
}

impl Daemon {
    fn spawn(data: &Path, home: &Path) -> Daemon {
        let child = Command::new(env!("CARGO_BIN_EXE_envkitd"))
            .env("ENVKIT_DATA_DIR", data)
            .env("HOME", home)
            .env("ENVKIT_LOG", "warn")
            .spawn()
            .unwrap();
        let sock = data.join("run/envkitd.sock");
        let until = Instant::now() + Duration::from_secs(10);
        while !sock.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(sock.exists(), "daemon socket never appeared");
        Daemon { child, data: data.to_path_buf() }
    }

    fn terminate(mut self) -> std::process::ExitStatus {
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.child.id() as i32), nix::sys::signal::Signal::SIGTERM).unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                return st;
            }
            assert!(Instant::now() < until, "daemon did not exit after SIGTERM");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A failed test ends here: the daemon gets the time to stop the servers it started.
impl Drop for Daemon {
    fn drop(&mut self) {
        if let Ok(Some(_)) = self.child.try_wait() {
            return;
        }
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.child.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Every process whose command line mentions our data dir.
fn processes_using(data: &Path) -> Vec<String> {
    let needle = data.to_string_lossy().to_string();
    let mut out = vec![];
    for e in std::fs::read_dir("/proc").unwrap().flatten() {
        if e.file_name().to_string_lossy().parse::<u32>().is_err() {
            continue;
        }
        if let Ok(cmd) = std::fs::read(e.path().join("cmdline")) {
            let cmd = String::from_utf8_lossy(&cmd).replace('\0', " ");
            let state = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
            let zombie = state.rsplit_once(')').map(|(_, r)| r.trim_start().starts_with('Z')).unwrap_or(false);
            if cmd.contains(&needle) && !zombie {
                out.push(format!("{}: {cmd}", e.file_name().to_string_lossy()));
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nginx_php_redis_serve_a_test_site_over_https() {
    for bin in ["nginx", "php-fpm", "redis-server", "curl"] {
        if !have(bin) {
            assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
        eprintln!("SKIP: {bin} not installed");
            return;
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let home = tmp.path().join("home");
    let site_dir = tmp.path().join("Sites/hello");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&site_dir).unwrap();
    std::fs::write(site_dir.join("index.php"), "<?php echo 'hello from php ' . PHP_VERSION . ' scan=' . var_export(php_ini_scanned_files(), true);").unwrap();
    std::fs::write(site_dir.join("static.txt"), "plain file").unwrap();

    let (http, https, fpm, redis) = (free_port(), free_port(), free_port(), free_port());
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\nforce_https = true\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n[services.redis]\nport = {redis}\n"),
    )
    .unwrap();

    let daemon = Daemon::spawn(&data, &home);
    // A second daemon on the same data dir must refuse to run.
    let second = Command::new(env!("CARGO_BIN_EXE_envkitd")).env("ENVKIT_DATA_DIR", &data).env("HOME", &home).output().unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("another envkitd"));

    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(256);
    let events_client = Client::connect(&data.join("run/envkitd.sock"), Some(ev_tx)).await.unwrap();
    events_client.subscribe().await.unwrap();
    let c = Client::connect(&data.join("run/envkitd.sock"), None).await.unwrap();

    let ops = c.call("ops.list", json!({})).await.unwrap();
    assert!(ops.as_array().unwrap().iter().any(|o| o["name"] == "sites.add"));
    assert_eq!(c.call("nope.nothing", json!({})).await.unwrap_err().code, "UNKNOWN_OP");
    assert_eq!(c.call("services.start", json!({})).await.unwrap_err().code, "BAD_PARAMS");

    let site = c.call("sites.add", json!({ "name": "hello", "root": site_dir })).await.unwrap();
    assert_eq!(site["url"], format!("https://hello.test:{https}"));
    // Bad input is refused and leaves no trace.
    // (A name with spaces is cleaned like Electron's safeSiteName, not refused;
    // a name already in use is.)
    assert!(c.call("sites.add", json!({ "name": "hello", "root": site_dir })).await.is_err());
    assert!(c.call("sites.add", json!({ "name": "evil", "root": format!("{}/$x", site_dir.display()) })).await.is_err());
    assert_eq!(c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().len(), 1);

    for id in ["php", "redis", "nginx"] {
        let s = c.call("services.start", json!({ "id": id })).await.unwrap();
        assert_eq!(s["state"], "running", "{id}: {s}");
    }

    // HTTPS with ONLY our CA trusted, hello.test resolved to loopback.
    let ca = data.join("certs/ca.crt");
    let curl = |url: String, extra: &[&str]| {
        let out = Command::new("curl")
            .args(["-sS", "--max-time", "10", "--cacert"])
            .arg(&ca)
            .args(["--resolve", &format!("hello.test:{https}:127.0.0.1"), "--resolve", &format!("hello.test:{http}:127.0.0.1")])
            .args(extra)
            .arg(url)
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    let (ok, body, err) = curl(format!("https://hello.test:{https}/"), &[]);
    assert!(ok, "curl failed: {err}");
    assert!(body.starts_with("hello from php "), "{body}");
    // No distro conf.d loaded (PHP_INI_SCAN_DIR emptied): no scanned ini files.
    assert!(body.contains("scan=false"), "distro conf.d was loaded: {body}");
    let (ok, body, _) = curl(format!("https://hello.test:{https}/static.txt"), &[]);
    assert!(ok && body == "plain file", "{body}");
    let (_, headers, _) = curl(format!("http://hello.test:{http}/x?y=1"), &["-D", "-", "-o", "/dev/null"]);
    assert!(headers.contains("301"), "{headers}");
    assert!(headers.to_lowercase().contains(&format!("location: https://hello.test:{https}/x?y=1")), "{headers}");
    // Without our CA the certificate is rejected.
    let plain = Command::new("curl").args(["-sS", "--max-time", "5", "--resolve", &format!("hello.test:{https}:127.0.0.1")]).arg(format!("https://hello.test:{https}/")).output().unwrap();
    assert!(!plain.status.success());

    // Redis answers.
    let mut r = TcpStream::connect(("127.0.0.1", redis)).unwrap();
    r.write_all(b"PING\r\n").unwrap();
    let mut buf = [0u8; 7];
    r.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"+PONG\r\n");
    common::redis_settings_round(&c, redis).await;
    common::redis_browser_round(&c, redis).await;
    common::group_a_round(&c).await;
    common::group_b_round().await;
    common::group_c_round().await;

    // Adding a second site while nginx runs reloads it (no restart).
    let nginx_pid = c.call("status", json!({})).await.unwrap()["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").unwrap()["pid"].clone();
    let other = tmp.path().join("Sites/other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("index.html"), "other site").unwrap();
    c.call("sites.add", json!({ "name": "other", "root": other })).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let out = Command::new("curl").args(["-sS", "--cacert"]).arg(&ca).args(["--resolve", &format!("other.test:{https}:127.0.0.1")]).arg(format!("https://other.test:{https}/")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "other site", "{}", String::from_utf8_lossy(&out.stderr));
    let status = c.call("status", json!({})).await.unwrap();
    assert_eq!(status["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").unwrap()["pid"], nginx_pid);

    // Events were pushed for every transition, plus the sites change.
    let mut seen = vec![];
    while let Ok(ev) = ev_rx.try_recv() {
        seen.push(format!("{}:{}", ev["type"].as_str().unwrap_or(""), ev["data"]["id"].as_str().or(ev["data"]["state"].as_str()).unwrap_or("")));
    }
    for want in ["service:php", "service:redis", "service:nginx", "sites:"] {
        assert!(seen.iter().any(|s| s.starts_with(want)), "missing {want} in {seen:?}");
    }

    // Stop one service through the API, then SIGTERM stops the rest.
    let s = c.call("services.stop", json!({ "id": "redis" })).await.unwrap();
    assert_eq!(s["state"], "stopped");
    assert!(TcpStream::connect(("127.0.0.1", redis)).is_err());
    drop(c);
    drop(events_client);
    let data_dir = daemon.data.clone();
    let st = daemon.terminate();
    assert!(st.success(), "daemon exit: {st}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let left = processes_using(&data_dir);
    assert!(left.is_empty(), "left running: {left:#?}");
    assert!(!data_dir.join("run/envkitd.sock").exists());
}
