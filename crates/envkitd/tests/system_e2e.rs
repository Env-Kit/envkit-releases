//! End to end, as the real product would run on a Linux desktop:
//! ports 80/443 without a root daemon (capped nginx copy), `hello.test` through
//! /etc/hosts, the CA trusted by the system store and NSS, PHP with its
//! extensions, then everything reversed.
//!
//! It changes /etc/hosts, the system trust store and /usr/local/lib, so it runs
//! only in the disposable test container, where
//! `ENVKIT_ELEVATE="sudo -n"` stands in for pkexec. Anywhere else it skips.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::time::{Duration, Instant};

use envkitd::client::Client;
use serde_json::{json, Value};

fn in_test_container() -> bool {
    std::env::var("ENVKIT_ELEVATE").as_deref() == Ok("sudo -n")
        && Path::new("/etc/sudoers.d/envkit-helper").exists()
        && std::env::var_os("ENVKIT_HELPER").map(|h| Path::new(&h).exists()).unwrap_or(false)
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn sh(cmd: &str) -> Output {
    Command::new("sh").arg("-c").arg(cmd).output().unwrap()
}

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn https_on_443_through_hosts_and_system_trust() {
    if !in_test_container() {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
        eprintln!("SKIP: needs the M2+ test container (sudo for envkit-helper) and the helper built first: cargo build --release --workspace --bins");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let home = tmp.path().join("home");
    let site = home.join("Sites/hello");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let exts = ["mysqli", "pdo_mysql", "opcache", "mbstring", "intl", "gd", "curl", "zip", "redis"];
    std::fs::write(
        site.join("index.php"),
        format!(
            "<?php echo 'hello over 443; ';\nforeach ({:?} as $e) {{ echo $e, '=', (extension_loaded($e) || extension_loaded('Zend ' . ucfirst($e)) ? 'yes' : 'no'), ' '; }}",
            exts
        )
        .replace("[", "array(")
        .replace("]", ")"),
    )
    .unwrap();
    // Real web ports; the rest high so nothing else in the container collides.
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nforce_https = true\n[services.nginx]\nport = 80\nssl_port = 443\n[services.php]\nport = {}\n[services.redis]\nport = {}\n", free_port(), free_port()),
    )
    .unwrap();
    // The container's /etc/hosts is shared by every test; start from no block.
    let hosts_before = std::fs::read_to_string("/etc/hosts").unwrap();

    let daemon = Daemon(
        Command::new(env!("CARGO_BIN_EXE_envkitd")).env("ENVKIT_DATA_DIR", &data).env("HOME", &home).env("ENVKIT_LOG", "warn").spawn().unwrap(),
    );
    let sock = data.join("run/envkitd.sock");
    let until = Instant::now() + Duration::from_secs(10);
    while !sock.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let c = Client::connect(&sock, None).await.unwrap();

    // 1. Without the capped binary nginx refuses up front with a clear reason.
    let capped = PathBuf::from("/usr/local/lib/envkit/bin/nginx");
    if !capped.exists() {
        let s = c.call("services.start", json!({ "id": "nginx" })).await.unwrap();
        assert_eq!(s["state"], "failed");
        assert!(s["reason"].as_str().unwrap().contains("ports enable-low"), "{s}");
    }
    // 2. One admin action: root-owned copy with cap_net_bind_service only.
    let r = c.call("ports.enableLow", json!({})).await.unwrap();
    assert_eq!(r["lowPorts"]["ready"], true, "{r}");
    let caps = sh(&format!("getcap {}", capped.display()));
    assert!(String::from_utf8_lossy(&caps.stdout).contains("cap_net_bind_service"), "{caps:?}");
    let owner = sh(&format!("stat -c '%U %a' {}", capped.display()));
    assert_eq!(String::from_utf8_lossy(&owner.stdout).trim(), "root 755");

    // 3. Adding the site writes the /etc/hosts block through the helper.
    let added = c.call("sites.add", json!({ "name": "hello", "root": site })).await.unwrap();
    assert_eq!(added["url"], "https://hello.test");
    assert_eq!(added["hosts"]["ok"], true, "{added}");
    let hosts = std::fs::read_to_string("/etc/hosts").unwrap();
    assert!(hosts.contains("127.0.0.1\thello.test"), "{hosts}");
    assert!(hosts.starts_with(&hosts_before), "lines outside the block are kept");

    // 4. Trust: system store (helper) + NSS (~/.pki/nssdb created for this HOME).
    let t = c.call("ca.trust", json!({})).await.unwrap();
    assert_eq!(t["system"]["ok"], true, "{t}");
    let st = c.call("ca.status", json!({})).await.unwrap();
    assert_eq!(st["system"], true, "{st}");
    assert!(st["nss"].as_array().unwrap().iter().any(|d| d["trusted"] == true), "{st}");
    let status: Value = c.call("status", json!({})).await.unwrap();
    assert_eq!(status["caTrusted"], true);

    // 5. Start as the unprivileged user; nginx binds 80/443 itself.
    for id in ["php", "nginx"] {
        let s = c.call("services.start", json!({ "id": id })).await.unwrap();
        assert_eq!(s["state"], "running", "{id}: {s}");
    }
    assert!(!nix::unistd::geteuid().is_root());

    // 6. A plain client: no --resolve, no --cacert. Name via /etc/hosts, trust via the system bundle.
    let out = sh("curl -sS --max-time 10 https://hello.test/");
    let body = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "curl: {}", String::from_utf8_lossy(&out.stderr));
    assert!(body.starts_with("hello over 443; "), "{body}");
    for e in exts {
        assert!(body.contains(&format!("{e}=yes")), "{e} not loaded: {body}");
    }
    let redirect = sh("curl -sS -o /dev/null -w '%{http_code} %{redirect_url}' http://hello.test/a?b=1");
    assert_eq!(String::from_utf8_lossy(&redirect.stdout), "301 https://hello.test/a?b=1");
    // NSS (the store Chromium and Firefox use) holds the CA too.
    let nss = sh(&format!("certutil -L -d sql:{}/.pki/nssdb -n '{}'", home.display(), envkit_core::os::system::NSS_NICK));
    assert!(nss.status.success());

    // 7. Reverse everything; a plain client must fail again.
    let u = c.call("ca.untrust", json!({})).await.unwrap();
    assert_eq!(u["system"]["ok"], true, "{u}");
    let after = sh("curl -sS --max-time 10 https://hello.test/");
    assert!(!after.status.success(), "still trusted after untrust");
    assert!(!sh(&format!("certutil -L -d sql:{}/.pki/nssdb -n '{}'", home.display(), envkit_core::os::system::NSS_NICK)).status.success());
    c.call("sites.remove", json!({ "name": "hello" })).await.unwrap();
    let hosts = std::fs::read_to_string("/etc/hosts").unwrap();
    assert!(!hosts.contains("hello.test"), "{hosts}");
    assert_eq!(hosts, hosts_before, "hosts file restored exactly");

    drop(c);
    drop(daemon);
    let _ = sh("sudo -n $ENVKIT_HELPER bind-remove nginx");
}
