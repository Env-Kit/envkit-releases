//! Windows wildcard DNS (#224): Settings → Local DNS → Wildcard resolver = On makes envkitd answer
//! `.test` on 127.0.0.1:53 and adds an NRPT rule (tagged "EnvKit") through the elevated helper,
//! so a name that is in no hosts file (`api.foo.test`) resolves through the real Windows DNS
//! Client; a TLD change moves the rule, Off removes it. The hosts block keeps every site name.
//!
//! Runs where the test itself is elevated (an ssh session of an administrator): envkitd then starts the
//! test-seams helper directly (no UAC prompt). The hosts file is a file of the test's own; the
//! NRPT is the machine's, so the test refuses to run while any EnvKit rule is already there (it
//! would be removed by Off) and removes every EnvKit rule it made however it ends.
//! `ENVKIT_DEV_AS_INSTALLED=1`: EnvKit Dev leaves the rule to the installed EnvKit otherwise.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{json, Value};

fn ps(script: &str) -> String {
    let o = Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", script]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// The namespaces of every NRPT rule tagged "EnvKit".
fn envkit_rules() -> Vec<String> {
    ps("Get-DnsClientNrptRule | Where-Object { $_.Comment -eq 'EnvKit' } | ForEach-Object { ($_.Namespace -join ',') + '=' + ($_.NameServers -join ',') }").lines().map(str::to_string).collect()
}

/// What the Windows DNS Client answers for `name` (A records), through the NRPT, not the hosts file.
fn resolve(name: &str) -> String {
    ps(&format!("Clear-DnsClientCache; (Resolve-DnsName -Name '{name}' -Type A -DnsOnly -QuickTimeout -ErrorAction SilentlyContinue | Where-Object {{ $_.Type -eq 'A' }}).IPAddress -join ','"))
}

/// Removes every EnvKit NRPT rule however the test ends (only when there was none before).
struct NrptGuard;
impl Drop for NrptGuard {
    fn drop(&mut self) {
        if !envkit_rules().is_empty() {
            ps("Get-DnsClientNrptRule | Where-Object { $_.Comment -eq 'EnvKit' } | Remove-DnsClientNrptRule -Force; Clear-DnsClientCache");
        }
    }
}

/// The helper built next to envkitd (`cargo build -p envkit-helper --features test-seams`: a
/// shipped helper would ignore ENVKIT_HOSTS_FILE and write the machine's hosts file).
fn helper() -> Option<PathBuf> {
    let p = common::envkitd().with_file_name("envkit-helper.exe");
    p.is_file().then_some(p)
}

fn elevated() -> bool {
    ps("([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)") == "True"
}

async fn status(c: &envkitd::client::Client) -> Value {
    c.call("dns.status", json!({})).await.unwrap()["resolver"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wildcard_names_resolve_through_an_nrpt_rule() {
    let skip = |why: &str| {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: {why}");
        eprintln!("SKIP: {why}");
    };
    let Some(helper) = helper() else { return skip("no envkit-helper.exe next to envkitd") };
    if !elevated() {
        return skip("not elevated");
    }
    if !envkit_rules().is_empty() {
        return skip("an EnvKit NRPT rule is already on this machine; the test would remove it");
    }
    let _guard = NrptGuard;
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let hosts = tmp.path().join("hosts");
    std::fs::write(&hosts, "127.0.0.1 localhost\r\n").unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DEV_AS_INSTALLED", Path::new("1")), ("ENVKIT_HOSTS_FILE", &hosts), ("ENVKIT_HELPER", &helper)]).await;

    // Auto is off on Windows (as in the classic app): nothing listens, no rule.
    let st = status(&c).await;
    assert_eq!((st["mode"].clone(), st["enabled"].clone(), st["listening"].clone(), st["error"].clone()), (json!("auto"), json!(false), json!(false), json!(null)), "{st}");
    let site = home.join("Sites").join("foo");
    std::fs::create_dir_all(&site).unwrap();
    c.call("sites.add", json!({ "name": "foo", "root": site })).await.unwrap();
    assert!(envkit_rules().is_empty());
    assert_eq!(resolve("api.foo.test"), "", "no rule yet: a name in no hosts file doesn't resolve");

    // On: the responder answers on port 53, the rule is added (one helper run), wildcards resolve.
    c.call("settings.save", json!({ "patch": { "general": { "dns_resolver": "on" } } })).await.unwrap();
    let st = status(&c).await;
    assert_eq!((st["mode"].clone(), st["listening"].clone(), st["osConfigured"].clone(), st["port"].clone(), st["error"].clone()), (json!("on"), json!(true), json!(true), json!(53), json!(null)), "{st}");
    assert_eq!(envkit_rules(), vec![".test=127.0.0.1".to_string()]);
    assert_eq!(resolve("api.foo.test"), "127.0.0.1");
    assert_eq!(resolve("deep.api.foo.test"), "127.0.0.1");
    // The hosts block is as before: every site name stays there (the fallback).
    let text = std::fs::read_to_string(&hosts).unwrap();
    assert!(text.contains("127.0.0.1\tfoo.test"), "{text:?}");

    // The TLD changes: the rule moves in the same helper run.
    c.call("general.setTld", json!({ "tld": "internal" })).await.unwrap();
    assert_eq!(envkit_rules(), vec![".internal=127.0.0.1".to_string()]);
    assert_eq!(resolve("api.foo.internal"), "127.0.0.1");
    assert_eq!(resolve("api.foo.test"), "", "the old TLD's rule is gone");
    c.call("general.setTld", json!({ "tld": "test" })).await.unwrap();
    assert_eq!(envkit_rules(), vec![".test=127.0.0.1".to_string()]);

    // A restart keeps it: the rule is still there, the responder listens again at launch.
    drop(c);
    drop(daemon);
    assert_eq!(envkit_rules(), vec![".test=127.0.0.1".to_string()], "quitting leaves the rule (hosts entries keep plain names working)");
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DEV_AS_INSTALLED", Path::new("1")), ("ENVKIT_HOSTS_FILE", &hosts), ("ENVKIT_HELPER", &helper)]).await;
    let mut st = status(&c).await;
    for _ in 0..20 {
        if st["listening"] == json!(true) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        st = status(&c).await;
    }
    assert_eq!((st["listening"].clone(), st["osConfigured"].clone(), st["error"].clone()), (json!(true), json!(true), json!(null)), "{st}");
    assert_eq!(resolve("api.foo.test"), "127.0.0.1");

    // Off: the rule goes, nothing listens on 53 any more.
    c.call("settings.save", json!({ "patch": { "general": { "dns_resolver": "off" } } })).await.unwrap();
    let st = status(&c).await;
    assert_eq!((st["mode"].clone(), st["listening"].clone(), st["osConfigured"].clone(), st["error"].clone()), (json!("off"), json!(false), json!(false), json!(null)), "{st}");
    assert!(envkit_rules().is_empty(), "{:?}", envkit_rules());
    assert_eq!(resolve("api.foo.test"), "");
    drop(c);
    drop(daemon);
}

/// envkit-releases#224 follow-up: the classic app's `.test` rule (comment "EnvKit") stays after
/// moving to this build while the resolver is off (auto = off on Windows), sending `.test` to a
/// 127.0.0.1:53 nothing answers. Settings → Local DNS reports it as a leftover and Remove
/// (`dns.cleanLeftover`) takes it out and forgets `<data>/dns-resolver.json`. Status alone never
/// changes anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_classic_apps_leftover_rule_is_offered_and_removed() {
    let skip = |why: &str| {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: {why}");
        eprintln!("SKIP: {why}");
    };
    let Some(helper) = helper() else { return skip("no envkit-helper.exe next to envkitd") };
    if !elevated() {
        return skip("not elevated");
    }
    if !envkit_rules().is_empty() {
        return skip("an EnvKit NRPT rule is already on this machine; the test would remove it");
    }
    let _guard = NrptGuard;
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let hosts = tmp.path().join("hosts");
    std::fs::write(&hosts, "127.0.0.1 localhost
").unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DEV_AS_INSTALLED", Path::new("1")), ("ENVKIT_HOSTS_FILE", &hosts), ("ENVKIT_HELPER", &helper)]).await;
    assert_eq!(status(&c).await["leftover"], json!(false));

    // The classic app's rule, as its dns-nrpt.ts adds it, and its state file.
    ps("Add-DnsClientNrptRule -Namespace '.test' -NameServers '127.0.0.1' -Comment 'EnvKit'");
    assert_eq!(envkit_rules(), vec![".test=127.0.0.1".to_string()]);
    let state = data.join("dns-resolver.json");
    std::fs::write(&state, "{\"tld\":\"test\",\"port\":53}
").unwrap();
    let st = status(&c).await;
    assert_eq!((st["enabled"].clone(), st["leftover"].clone()), (json!(false), json!(true)), "{st}");
    assert_eq!(envkit_rules(), vec![".test=127.0.0.1".to_string()], "reading the status removes nothing");

    let st = c.call("dns.cleanLeftover", json!({})).await.unwrap();
    assert_eq!(st["leftover"], json!(false), "{st}");
    assert!(envkit_rules().is_empty(), "{:?}", envkit_rules());
    assert_eq!(status(&c).await["leftover"], json!(false));
    assert!(!state.exists(), "no rule left: the state file goes too");
    drop(c);
    drop(daemon);
}

/// Port 53 is someone else's: a DNS server that answers on 127.0.0.1:53 (dnscrypt-proxy, Acrylic,
/// a dev DNS tool) is never shadowed or stopped. On reports `port-taken` with the program on the
/// port, nothing listens, and no rule is added (no helper run, so no elevation needed here).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dns_server_on_port_53_is_left_alone() {
    let Ok(other) = std::net::UdpSocket::bind("127.0.0.1:53") else {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: 127.0.0.1:53 is taken");
        return eprintln!("SKIP: 127.0.0.1:53 is taken on this machine");
    };
    let before = envkit_rules();
    // Answers every query (the reply bit set), as a real DNS server would; gone at the end.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    other.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    let (server, stopped) = (other, stop.clone());
    let answering = std::thread::spawn(move || {
        let mut b = [0u8; 512];
        while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
            if let Ok((n, from)) = server.recv_from(&mut b) {
                if n >= 3 {
                    b[2] |= 0x80;
                    let _ = server.send_to(&b[..n], from);
                }
            }
        }
    });
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let hosts = tmp.path().join("hosts");
    std::fs::write(&hosts, "127.0.0.1 localhost\r\n").unwrap();
    // A helper that can't run: any attempt to use it would fail the test below.
    let no_helper = tmp.path().join("no-helper.exe");
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_DEV_AS_INSTALLED", Path::new("1")), ("ENVKIT_HOSTS_FILE", &hosts), ("ENVKIT_HELPER", &no_helper)]).await;
    c.call("settings.save", json!({ "patch": { "general": { "dns_resolver": "on" } } })).await.unwrap();
    let st = status(&c).await;
    assert_eq!((st["mode"].clone(), st["listening"].clone(), st["osConfigured"].clone(), st["error"].clone()), (json!("on"), json!(false), json!(false), json!("port-taken")), "{st}");
    let detail = st["detail"].as_str().unwrap_or_default().to_string();
    assert!(detail.contains("127.0.0.1 port 53") && detail.contains("windows_dns_e2e"), "names the program on the port: {detail}");
    assert_eq!(envkit_rules(), before, "no NRPT rule for a responder that isn't there");
    // The other server is still there and still answers.
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    probe.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    probe.send_to(&[0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0], "127.0.0.1:53").unwrap();
    assert!(probe.recv_from(&mut [0u8; 64]).is_ok(), "the other DNS server keeps answering");
    drop(c);
    drop(daemon);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    answering.join().unwrap();
}
