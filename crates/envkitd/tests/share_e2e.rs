//! Share online against a fake broker and a fake cloudflared. Nothing reaches
//! api.envkit.net, Cloudflare or a real tunnel; no Cloudflare token exists anywhere.
//!
//! - The fake broker (`ENVKIT_SHARE_BROKER`) speaks the real broker's protocol and
//!   checks every request the way the real one does: the User-Agent, the app gate
//!   (`X-EnvKit-Client`, HMAC over the canonical request with the public dev secret, fresh
//!   timestamp, single-use nonce) and, past registration, the install signature. The HMAC here
//!   is computed independently of envkit_core::base::broker_protocol, and is itself checked against
//!   vectors produced by src/shared/share-protocol.ts.
//! - The fake cloudflared is envkit-testsvc copied to `<data>/tools/cloudflared/cloudflared`:
//!   it records its argv and stays up until stopped.
//! - The vhost is real: nginx serves the share host's own block, which the test requests with
//!   the public Host (401 without the share password, 200 with it; `.test` stays open).
//!
//! Windows (and macOS) install EnvKit's own nginx through services.install; Linux serves with
//! the distro's. On Windows curl.exe is the client, a killed process is `taskkill /F` (exit 1)
//! and the DNS-flush recorder is a .cmd. The FastCGI Location map needs php-fpm, so only Linux
//! exercises it.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// The public dev secret (sha256 of "envkit-dev-app-secret"): what a
/// build without a release secret signs with, and all this fake accepts.
const DEV_SECRET: &str = "85793799a71e7d47e9dc757765c147ea36543bfc43e1c0dfc81cfb0efc1cf0d0";

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// HMAC-SHA256 (RFC 2104) over sha2, not ring: independent of the client's signer.
fn hmac_sha256(key: &[u8], msg: &[u8]) -> String {
    let mut k = if key.len() > 64 { Sha256::digest(key).to_vec() } else { key.to_vec() };
    k.resize(64, 0);
    let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    let inner = Sha256::new().chain_update(&ipad).chain_update(msg).finalize();
    hex(&Sha256::new().chain_update(&opad).chain_update(inner).finalize())
}

/// share-protocol.ts canonicalRequest + hmacHex.
fn sign(secret: &str, method: &str, path: &str, ts: &str, disc: &str, body: &str) -> String {
    let canonical = [method.to_uppercase(), path.to_string(), ts.to_string(), disc.to_string(), hex(&Sha256::digest(body.as_bytes()))].join("\n");
    hmac_sha256(secret.as_bytes(), canonical.as_bytes())
}

fn fresh(ts: &str) -> bool {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    ts.parse::<i64>().is_ok_and(|t| (now - t).abs() <= 300)
}

fn iso_in(secs: u64) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + secs;
    envkit_core::services::installer::iso_ms(t * 1000)
}

#[derive(Default)]
struct Broker {
    installs: HashMap<String, String>,
    nonces: HashSet<String>,
    names: HashMap<String, String>,
    shares: HashSet<String>,
    started: u32,
    /// Every accepted call, in order: "<path> <subdomain>".
    calls: Vec<String>,
    /// Every request the gate or the signature refused (must stay empty).
    rejected: Vec<String>,
    /// Heartbeats answer 404 no_share for these subdomains.
    gone: HashSet<String>,
    /// Heartbeats answer a lease that already ran out for these (the broker's reaper has not
    /// swept the share yet).
    lapsed: HashSet<String>,
    /// /v1/share/stop answers but the share stays, for these.
    stuck: HashSet<String>,
}

/// The broker's check that a request comes from the app: the User-Agent, the gate header, its MAC with the dev
/// secret, a fresh timestamp and a nonce never seen before.
fn verify_gate(b: &mut Broker, r: &Req) -> Result<(), String> {
    let ua = r.headers.get("user-agent").cloned().unwrap_or_default();
    let ua_version = ua.strip_prefix("EnvKit/").and_then(|rest| rest.split_once(" (")).map(|(v, tail)| (v.to_string(), tail)).filter(|(_, tail)| tail.ends_with(')') && tail.contains("; ")).map(|(v, _)| v).ok_or("user-agent")?;
    let gate = r.headers.get("x-envkit-client").cloned().unwrap_or_default();
    let parts: Vec<&str> = gate.split(':').collect();
    let [version, ts, nonce, mac] = parts[..] else { return Err("gate shape".into()) };
    if version != ua_version || !ts.bytes().all(|c| c.is_ascii_digit()) || nonce.len() != 32 || mac.len() != 64 {
        return Err("gate fields".into());
    }
    if !fresh(ts) {
        return Err("stale".into());
    }
    // The secret this build carries: the public dev one, or a release one when ENVKIT_APP_SECRET
    // was set at compile time (a release machine may export it), as the real broker accepts it.
    if sign(envkit_core::base::broker_protocol::app_secret(), &r.method, &r.path, ts, nonce, &r.body) != mac {
        return Err("gate mac".into());
    }
    if !b.nonces.insert(nonce.to_string()) {
        return Err("replay".into());
    }
    Ok(())
}

/// verifyInstall: `Authorization: EnvKit <id>:<ts>:<mac>` with the install's own secret.
fn verify_install(b: &Broker, r: &Req) -> Result<String, String> {
    let auth = r.headers.get("authorization").cloned().unwrap_or_default();
    let rest = auth.strip_prefix("EnvKit ").ok_or("no install auth")?;
    let parts: Vec<&str> = rest.split(':').collect();
    let [id, ts, mac] = parts[..] else { return Err("install shape".into()) };
    let secret = b.installs.get(id).ok_or("unknown install")?;
    if !fresh(ts) || sign(secret, &r.method, &r.path, ts, id, &r.body) != mac {
        return Err("install mac".into());
    }
    Ok(id.to_string())
}

type Reply = (u16, Value);

fn broker_answer(b: &mut Broker, r: &Req) -> Reply {
    if let Err(e) = verify_gate(b, r) {
        b.rejected.push(format!("{} gate: {e}", r.path));
        return (403, json!({ "code": "forbidden", "message": "This endpoint only accepts requests from the EnvKit app." }));
    }
    let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    let sub = body["subdomain"].as_str().unwrap_or("").to_string();
    match r.path.as_str() {
        "/v1/register/challenge" => return (200, json!({ "challenge": "chal-w13", "difficulty": 8 })),
        "/v1/register" => {
            let sol = body["solution"].as_str().unwrap_or("");
            if !envkit_core::base::broker_protocol::has_leading_zero_bits(&Sha256::digest(format!("chal-w13:{sol}").as_bytes()), 8) {
                return (400, json!({ "code": "bad_solution", "message": "bad proof" }));
            }
            b.installs.insert("inst-w13".into(), "broker-secret-w13".into());
            b.calls.push("/v1/register".into());
            return (200, json!({ "installId": "inst-w13", "secret": "broker-secret-w13" }));
        }
        _ => {}
    }
    let id = match verify_install(b, r) {
        Ok(id) => id,
        Err(e) => {
            b.rejected.push(format!("{} install: {e}", r.path));
            return (401, json!({ "code": "unauthorized", "message": "This installation is not recognised." }));
        }
    };
    b.calls.push(format!("{} {sub}", r.path));
    match r.path.as_str() {
        "/v1/names/claim" => {
            if sub == "taken-name" || b.names.get(&sub).is_some_and(|o| *o != id) {
                return (409, json!({ "code": "name_taken", "message": format!("\"{sub}\" is already taken. Try a different name.") }));
            }
            b.names.insert(sub.clone(), id);
            (200, json!({ "subdomain": sub, "hostname": format!("{sub}.envkit.net") }))
        }
        "/v1/share/start" => {
            if b.names.get(&sub) != Some(&id) {
                return (403, json!({ "code": "not_yours", "message": "Reserve that subdomain before sharing on it." }));
            }
            let port = body["localPort"].as_u64().unwrap_or(0);
            if !(1..=65535).contains(&port) {
                return (400, json!({ "code": "bad_port", "message": "The local port is not valid." }));
            }
            b.started += 1;
            b.shares.insert(sub.clone());
            (200, json!({ "url": format!("https://{sub}.envkit.net"), "hostname": format!("{sub}.envkit.net"), "subdomain": sub, "token": format!("tok-{}-{}", sub, b.started), "expiresAt": iso_in(4 * 3600) }))
        }
        "/v1/share/heartbeat" => {
            if b.gone.contains(&sub) || !b.shares.contains(&sub) {
                return (404, json!({ "code": "no_share", "message": "That share is no longer running." }));
            }
            if b.lapsed.contains(&sub) {
                let ago = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 60;
                return (200, json!({ "expiresAt": envkit_core::services::installer::iso_ms(ago * 1000) }));
            }
            (200, json!({ "expiresAt": iso_in(3 * 3600) }))
        }
        "/v1/share/stop" => {
            if !b.stuck.contains(&sub) {
                b.shares.remove(&sub);
            }
            (200, json!({ "stopped": true }))
        }
        // routes.ts releaseName: refused while the broker holds a share on the name.
        "/v1/names/release" => {
            if b.shares.contains(&sub) {
                return (409, json!({ "code": "name_in_use", "message": "Stop the active share before releasing its subdomain." }));
            }
            b.names.remove(&sub);
            (200, json!({ "released": true }))
        }
        _ => (404, json!({ "code": "not_found", "message": "Unknown endpoint." })),
    }
}

/// A tiny HTTP/1.1 server on 127.0.0.1: `answer(req)` gives the status and the JSON body.
fn serve(answer: impl Fn(&Req) -> Reply + Send + Sync + 'static) -> (u16, Arc<Mutex<Vec<Req>>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log: Arc<Mutex<Vec<Req>>> = Arc::default();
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
                let (status, out) = answer(&req);
                let out = out.to_string();
                let mut s = s;
                let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len());
            });
        }
    });
    (port, log)
}

fn have(bin: &str) -> bool {
    if cfg!(windows) {
        // nginx comes from services.install; curl.exe ships with Windows.
        return bin == "nginx" || Command::new(format!("{bin}.exe")).arg("--version").output().is_ok_and(|o| o.status.success());
    }
    Command::new("sh").arg("-c").arg(format!("command -v {bin} || ls /usr/sbin/{bin}")).output().map(|o| o.status.success()).unwrap_or(false)
}

/// `curl` against the local HTTPS port with `host` resolving to loopback: (status, body).
fn get(host: &str, port: u16, user: Option<&str>) -> (String, String) {
    let mut cmd = curl();
    cmd.args(["-sk", "--max-time", "10", "-w", "\n%{http_code}", "--resolve", &format!("{host}:{port}:127.0.0.1")]);
    if let Some(u) = user {
        cmd.args(["-u", u]);
    }
    let out = String::from_utf8_lossy(&cmd.arg(format!("https://{host}:{port}/")).output().unwrap().stdout).into_owned();
    let (body, code) = out.rsplit_once('\n').unwrap_or(("", &out));
    (code.trim().to_string(), body.to_string())
}

/// curl (curl.exe on Windows, where Schannel would also check revocation for our CA).
fn curl() -> Command {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    if cfg!(windows) {
        cmd.arg("--ssl-no-revoke");
    }
    cmd
}

/// Ends a process at once: SIGKILL, or `taskkill /F` (the process then exits 1).
fn kill_hard(pid: u32) {
    #[cfg(unix)]
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL).unwrap();
    #[cfg(windows)]
    assert!(Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output().unwrap().status.success(), "taskkill {pid}");
}

/// How the supervisor names a process [`kill_hard`] ended.
const KILLED: &str = if cfg!(windows) { "exit 1" } else { "signal SIGKILL" };

/// A DNS-flush recorder that does nothing.
fn flush_recorder(dir: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("flush.sh");
        std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
    #[cfg(windows)]
    {
        let p = dir.join("flush.cmd");
        std::fs::write(&p, "@exit /b 0\r\n").unwrap();
        p
    }
}

fn runs(dir: &Path) -> Vec<(u32, String)> {
    std::fs::read_to_string(dir.join("runs.txt")).unwrap_or_default().lines().filter_map(|l| l.split_once(' ').map(|(p, a)| (p.parse().unwrap_or(0), a.to_string()))).collect()
}

fn alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        out.contains(&format!("\"{pid}\""))
    }
    #[cfg(unix)]
    {
        // A zombie (exited, not reaped yet) is not running: /proc says so on Linux.
        if let Ok(st) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            return !st.split(") ").nth(1).is_some_and(|rest| rest.starts_with('Z'));
        }
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid as i32), None).is_ok()
    }
}

async fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn share_of<'a>(states: &'a Value, site: &str) -> Option<&'a Value> {
    states.as_array().and_then(|a| a.iter().find(|s| s["site"] == site))
}

#[test]
fn fake_broker_signs_like_share_protocol_ts() {
    // Produced by src/shared/share-protocol.ts (signAppGate / signInstall) under Node.
    let body = r#"{"subdomain":"demo-share","localPort":18443}"#;
    assert_eq!(sign(DEV_SECRET, "POST", "/v1/share/start", "1794391200", "0123456789abcdef0123456789abcdef", body), "3939735d236b1a2a60f3e30c239ae3439ba014a95e9f156adf4f57fd755643d0");
    assert_eq!(sign("broker-secret", "POST", "/v1/share/start", "1794391200", "inst-1", body), "d4f3d404b7c7ae0661e36a3b74388805d402c30bdacf5e91d9c4a80af8714099");
    // And the app's own signer agrees with both.
    use envkit_core::base::broker_protocol as proto;
    let canonical = proto::canonical_request("POST", "/v1/share/start", "1794391200", "0123456789abcdef0123456789abcdef", body);
    assert_eq!(proto::hmac_hex(DEV_SECRET, &canonical), "3939735d236b1a2a60f3e30c239ae3439ba014a95e9f156adf4f57fd755643d0");
    // A build without ENVKIT_APP_SECRET carries the public dev secret.
    if option_env!("ENVKIT_APP_SECRET").is_none_or(|v| v.is_empty()) {
        assert_eq!(proto::app_secret(), DEV_SECRET, "a build without ENVKIT_APP_SECRET carries the public dev secret");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn share_online_against_fake_broker() {
    if !have("nginx") || !have("curl") {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: nginx or curl missing");
        common::test_tools::skip("no nginx or curl");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (http, https) = (common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n")).unwrap();

    // Two sites: a static one and a WordPress one (wp-config.php + wp-content).
    let blog = tmp.path().join("Sites/blog");
    std::fs::create_dir_all(&blog).unwrap();
    std::fs::write(blog.join("index.html"), "blog home\n").unwrap();
    let wp = tmp.path().join("Sites/wp");
    std::fs::create_dir_all(wp.join("wp-content")).unwrap();
    std::fs::write(wp.join("wp-config.php"), "<?php\n").unwrap();
    std::fs::write(wp.join("index.php"), "<?php echo 'wp';\n").unwrap();

    // The fakes.
    let broker = Arc::new(Mutex::new(Broker::default()));
    let b2 = broker.clone();
    let (broker_port, _broker_log) = serve(move |r| broker_answer(&mut b2.lock().unwrap(), r));
    let cf_dir = data.join("tools").join("cloudflared");
    let fake = common::groupc_fake(&cf_dir, "cloudflared");
    assert!(fake.ends_with(Path::new("tools").join("cloudflared").join(format!("cloudflared{}", std::env::consts::EXE_SUFFIX))), "{}", fake.display());
    // Your own domain's Cloudflare API: a fake that knows one token.
    let (cf_port, cf_log) = serve(|r| {
        let auth = r.headers.get("authorization").cloned().unwrap_or_default();
        if auth != "Bearer good-token" {
            return (403, json!({ "success": false, "errors": [{ "code": 10000, "message": "Authentication error" }] }));
        }
        if r.path.starts_with("/zones?per_page=50&page=1") {
            return (200, json!({ "success": true, "result": [
                { "id": "z1", "name": "example.com", "status": "active", "account": { "id": "acc1" } },
                { "id": "z2", "name": "pending.org", "status": "pending", "account": { "id": "acc1" } },
            ] }));
        }
        if r.path.starts_with("/accounts/acc1/cfd_tunnel?name=envkit-share-") && r.path.ends_with("&is_deleted=false&per_page=1") {
            return (200, json!({ "success": true, "result": [] }));
        }
        (404, json!({ "success": false, "errors": [{ "code": 7003, "message": "no route" }] }))
    });

    let (broker_url, cf_url) = (format!("http://127.0.0.1:{broker_port}"), format!("http://127.0.0.1:{cf_port}"));
    let recorder = flush_recorder(tmp.path());
    let env: Vec<(&str, &Path)> = vec![
        ("ENVKIT_SHARE_BROKER", Path::new(&broker_url)),
        ("ENVKIT_CLOUDFLARE_API", Path::new(&cf_url)),
        ("ENVKIT_SHARE_HEARTBEAT_MS", Path::new("1500")),
        ("ENVKIT_DNS_FLUSH_RECORDER", &recorder),
    ];
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    let (_sub, mut rx) = {
        let (tx, rx) = tokio::sync::mpsc::channel(4096);
        let sc = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap();
        sc.subscribe().await.unwrap();
        (sc, rx)
    };
    // macOS: EnvKit never adopts Homebrew's nginx, so it installs its own (as macos_e2e does), as
    // Windows does (windows_e2e); Linux serves with the distro's nginx.
    if cfg!(any(target_os = "macos", windows)) {
        let r = c.call("services.install", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("install nginx: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
    }
    c.call("sites.add", json!({ "name": "blog", "root": blog })).await.unwrap();
    c.call("sites.add", json!({ "name": "wp", "root": wp })).await.unwrap();

    // ── share.claimName ──
    let e = c.call("share.claimName", json!({ "subdomain": "My Blog!" })).await.unwrap_err();
    assert_eq!(e.message, "\"My Blog!\" cannot be used as a subdomain. Use 3–63 letters, numbers and hyphens — and not a reserved name.");
    let e = c.call("share.claimName", json!({ "subdomain": "taken-name" })).await.unwrap_err();
    assert_eq!(e.message, "\"taken-name\" is already taken. Try a different name.");
    let claimed = c.call("share.claimName", json!({ "subdomain": "Blog-Demo" })).await.unwrap();
    assert_eq!(claimed, json!({ "subdomain": "blog-demo", "hostname": "blog-demo.envkit.net" }));

    // ── share.start (EnvKit Share, password-protected) ──
    let e = c.call("share.start", json!({ "name": "blog", "request": { "provider": "cloudflare", "subdomain": "mine" } })).await.unwrap_err();
    assert!(e.message.starts_with("Cloudflare quick tunnels can't use a chosen subdomain"), "{}", e.message);
    let e = c.call("share.start", json!({ "name": "blog", "request": { "durationHours": 0 } })).await.unwrap_err();
    assert!(e.message.starts_with("EnvKit Share can run for 1, 6 or 24 hours."), "{}", e.message);
    let e = c.call("share.start", json!({ "name": "blog", "request": { "auth": { "enabled": true, "password": "short" } } })).await.unwrap_err();
    assert_eq!(e.message, "The share password must be 8–72 printable characters, without spaces at the start or end.");
    let st = c.call("share.start", json!({ "name": "blog", "request": { "subdomain": "blog-demo", "auth": { "enabled": true, "user": "guest", "password": "hunter2hunter2" } } })).await.unwrap();
    assert_eq!(st["site"], "blog");
    assert_eq!(st["provider"], "envkit");
    assert_eq!(st["url"], "https://blog-demo.envkit.net");
    assert_eq!(st["hostname"], "blog-demo.envkit.net");
    assert_eq!(st["auth"], json!({ "user": "guest", "password": "hunter2hunter2" }));
    assert_eq!(st["originPort"], json!(https));
    assert!(st["status"] == "starting" || st["status"] == "live", "{st}");
    let live = common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "live")).await;
    assert!(share_of(&live, "blog").unwrap().get("error").is_none(), "{live}");

    // cloudflared ran with the broker's run token, as an argument, and nothing else.
    let r = runs(&cf_dir);
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(r[0].1, "tunnel --no-autoupdate run env:TUNNEL_TOKEN=tok-blog-demo-1", "the token by environment, never argv");
    let blog_pid = r[0].0;
    assert!(alive(blog_pid));
    let log = std::fs::read_to_string(data.join("logs/sites/blog/share.log")).unwrap();
    assert!(log.contains("--- share blog-demo.envkit.net (") && log.contains("Starting tunnel (fake cloudflared)"), "{log}");
    {
        let b = broker.lock().unwrap();
        assert!(b.rejected.is_empty(), "the broker refused: {:?}", b.rejected);
        // The claim a name someone else holds is refused at the broker (409), the one for ours
        // twice (claimName, then the start's own idempotent claim), then the start.
        assert_eq!(b.calls[..5], ["/v1/register", "/v1/names/claim taken-name", "/v1/names/claim blog-demo", "/v1/names/claim blog-demo", "/v1/share/start blog-demo"], "{:?}", b.calls);
    }

    // sites.json keeps the share name and the login with both hashes; the htpasswd file is nginx's.
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    let rec = sites.as_array().unwrap().iter().find(|s| s["name"] == "blog").unwrap();
    assert_eq!(rec["share_subdomain"], "blog-demo");
    assert_eq!(rec["share_auth"]["user"], "guest");
    assert!(rec["share_auth"]["apr1"].as_str().unwrap().starts_with("$apr1$"), "{rec}");
    assert!(rec["share_auth"]["bcrypt"].as_str().unwrap().starts_with("$2"), "{rec}");
    let htpasswd = std::fs::read_to_string(data.join("generated/share-auth/blog.htpasswd")).unwrap();
    assert_eq!(htpasswd, format!("guest:{}\n", rec["share_auth"]["apr1"].as_str().unwrap()));
    assert_eq!(c.call("share.getAuth", json!({ "name": "blog" })).await.unwrap(), json!({ "user": "guest", "password": "hunter2hunter2" }));

    // The share host's own block: the concrete name, never a wildcard, never rewritten to .test
    // (#54); the password only there.
    let conf = std::fs::read_to_string(data.join("conf/nginx/nginx.conf")).unwrap();
    assert!(conf.contains("# site blog (share host)") && conf.contains("server_name blog-demo.envkit.net;"), "{conf}");
    assert!(!conf.contains("*.envkit.net"), "{conf}");
    assert_eq!(conf.matches("auth_basic \"EnvKit share\";").count(), 1, "{conf}");
    assert_eq!(get("blog-demo.envkit.net", https, None).0, "401", "the share host asks for the password");
    assert_eq!(get("blog-demo.envkit.net", https, Some("guest:wrong-password")).0, "401");
    let (code, body) = get("blog-demo.envkit.net", https, Some("guest:hunter2hunter2"));
    assert_eq!((code.as_str(), body.trim()), ("200", "blog home"));
    assert_eq!(get("blog.test", https, None), ("200".to_string(), "blog home\n".to_string()), ".test stays open");

    // ── heartbeat: the lease moves to the broker's new expiry ──
    wait_for("a heartbeat", 15, || broker.lock().unwrap().calls.iter().any(|c| c == "/v1/share/heartbeat blog-demo")).await;
    let states = c.call("share.state", json!({})).await.unwrap();
    assert_eq!(states.as_array().unwrap().len(), 1, "{states}");

    // ── MCP: share_site (WordPress, 1 hour) and share_status ──
    let e = c.call("share_site", json!({ "name": "wp", "provider": "ngrok" })).await.unwrap_err();
    assert_eq!(e.message, "Unknown share provider \"ngrok\". Use one of: envkit, cloudflare, own-domain.");
    let e = c.call("share_site", json!({ "name": "wp", "hostname": "wp.example.com" })).await.unwrap_err();
    assert_eq!(e.message, "hostname is only for provider \"own-domain\". Use subdomain for EnvKit Share.");
    let e = c.call("share_site", json!({ "name": "wp", "subdomain": "blog-demo" })).await.unwrap_err();
    assert_eq!(e.message, "\"blog-demo\" is already used by the site \"blog\". Pick a different subdomain.");
    let r = c.call("share_site", json!({ "name": "wp", "subdomain": "wp-demo", "duration_hours": 1 })).await.unwrap();
    assert_eq!(r["started"], true);
    assert_eq!(r["url"], "https://wp-demo.envkit.net");
    assert!(r.get("auth").is_none(), "{r}");
    // The hour the user chose ends before the broker's 4-hour lease.
    let exp = r["expiresAt"].as_str().unwrap().to_string();
    assert!(exp <= iso_in(3600 + 5) && exp >= iso_in(3600 - 60), "{exp}");
    // WordPress: the mu-plugin is written and the share block hands it the public origin.
    let mu = std::fs::read_to_string(wp.join("wp-content/mu-plugins/envkit-share.php")).unwrap();
    assert!(mu.contains("ENVKIT_SHARE_URL"), "{mu}");
    let conf = std::fs::read_to_string(data.join("conf/nginx/nginx.conf")).unwrap();
    let wp_share = conf.split("# site wp (share host)").nth(1).unwrap();
    assert!(wp_share.contains("server_name wp-demo.envkit.net;") && wp_share.contains("fastcgi_param ENVKIT_SHARE_URL \"https://$host\";"), "{conf}");
    let local_wp = conf.split("# site wp\n").nth(1).unwrap().split("# site wp (share host)").next().unwrap();
    assert!(!local_wp.contains("ENVKIT_SHARE_URL") && !local_wp.contains("auth_basic"), "the .test block stays as it was: {local_wp}");
    common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "wp").is_some_and(|s| s["status"] == "live")).await;
    let status = c.call("share_status", json!({})).await.unwrap();
    let shares = status["shares"].as_array().unwrap();
    assert_eq!(shares.iter().map(|s| s["site"].as_str().unwrap()).collect::<Vec<_>>(), ["blog", "wp"], "oldest first");
    // share_status says a share is protected and for whom, never the password.
    assert_eq!((shares[0]["passwordProtected"].clone(), shares[0]["user"].clone(), shares[0].get("auth")), (json!(true), json!("guest"), None), "{status}");
    assert_eq!((shares[1]["passwordProtected"].clone(), shares[1].get("user")), (json!(false), None), "{status}");
    assert!(!status.to_string().contains("hunter2"), "{status}");

    // ── a tunnel that drops is restarted with the same token ──
    let wp_pid = runs(&cf_dir).iter().find(|(_, a)| a.ends_with("tok-wp-demo-2")).unwrap().0;
    kill_hard(wp_pid);
    let ev = common::next_event(&mut rx, "share.changed", 10, |d| share_of(d, "wp").is_some_and(|s| s["status"] == "reconnecting")).await;
    assert_eq!(share_of(&ev, "wp").unwrap()["error"], format!("The tunnel process stopped ({KILLED})."));
    common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "wp").is_some_and(|s| s["status"] == "live" && s.get("error").is_none())).await;
    let again: Vec<_> = runs(&cf_dir).into_iter().filter(|(_, a)| a.ends_with("tok-wp-demo-2")).collect();
    assert_eq!(again.len(), 2, "{again:?}");
    let wp_pid = again[1].0;

    // ── stop_share: cloudflared ends first, then the broker releases the tunnel ──
    let r = c.call("stop_share", json!({ "name": "wp" })).await.unwrap();
    assert_eq!(r, json!({ "stopped": true }));
    assert!(!alive(wp_pid), "cloudflared ended");
    assert!(broker.lock().unwrap().calls.iter().any(|c| c == "/v1/share/stop wp-demo"));
    common::next_event(&mut rx, "share.changed", 10, |d| share_of(d, "wp").is_none() && share_of(d, "blog").is_some()).await;

    // ── the broker says a share is gone: it expires locally, with no release call ──
    broker.lock().unwrap().gone.insert("blog-demo".into());
    common::next_event(&mut rx, "share.changed", 15, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "expired")).await;
    wait_for("the expired tunnel to end", 10, || !alive(blog_pid)).await;
    let stops_before = broker.lock().unwrap().calls.iter().filter(|c| c.starts_with("/v1/share/stop")).count();
    c.call("share.stop", json!({ "name": "blog" })).await.unwrap(); // the panel's Dismiss
    assert_eq!(c.call("share.state", json!({})).await.unwrap(), json!([]));
    assert_eq!(broker.lock().unwrap().calls.iter().filter(|c| c.starts_with("/v1/share/stop")).count(), stops_before, "an expired share is not released again");

    // ── Share again keeps the name and the password (no auth in the request) ──
    broker.lock().unwrap().gone.clear();
    let st = c.call("share.start", json!({ "name": "blog" })).await.unwrap();
    assert_eq!(st["subdomain"], "blog-demo");
    assert_eq!(st["auth"], json!({ "user": "guest", "password": "hunter2hunter2" }));
    common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "live")).await;
    let last = runs(&cf_dir).last().cloned().unwrap();
    assert!(last.1.starts_with("tunnel --no-autoupdate run env:TUNNEL_TOKEN=tok-blog-demo-"), "{last:?}");

    // Shared again by an assistant that gave no password: the saved one stays on, unsaid.
    let r = c.call("share_site", json!({ "name": "blog" })).await.unwrap();
    assert_eq!((&r["started"], &r["passwordProtected"], &r["user"], r.get("auth")), (&json!(true), &json!(true), &json!("guest"), None), "{r}");
    assert!(!r.to_string().contains("hunter2") && r["passwordNote"].as_str().is_some_and(|n| n.contains("saved") && n.contains("in EnvKit")), "{r}");
    common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "live")).await;
    let status = c.call("share_status", json!({})).await.unwrap();
    let blog = status["shares"].as_array().unwrap().iter().find(|s| s["site"] == "blog").cloned().unwrap();
    assert!(blog["passwordNote"].is_string() && !status.to_string().contains("hunter2"), "{status}");

    // ── Your own domain: connect / zones, the token kept in the data folder (#220) ──
    let st = c.call("share.ownDomain.status", json!({})).await.unwrap();
    assert_eq!(st, json!({ "connected": false, "canStore": true, "tokenStorage": "encrypted", "pending": [] }));
    let e = c.call("share.ownDomain.zones", json!({})).await.unwrap_err();
    assert_eq!(e.message, "Your own domain: connect your Cloudflare account first, or connect it again if the token was removed.");
    let e = c.call("share.ownDomain.connect", json!({ "token": "bad-token" })).await.unwrap_err();
    assert!(e.message.starts_with("Your own domain: Cloudflare refused this token."), "{}", e.message);
    let zones = c.call("share.ownDomain.connect", json!({ "token": " good-token " })).await.unwrap();
    assert_eq!(zones, json!([{ "id": "z1", "name": "example.com", "accountId": "acc1" }]));
    assert!(cf_log.lock().unwrap().iter().any(|r| r.path.starts_with("/accounts/acc1/cfd_tunnel?name=envkit-share-")), "connect checks the tunnel permission");
    assert_eq!(c.call("share.ownDomain.status", json!({})).await.unwrap()["connected"], true);
    assert_eq!(c.call("share.ownDomain.zones", json!({})).await.unwrap(), zones);
    assert_eq!(c.call("share_domains", json!({})).await.unwrap(), json!({ "connected": true, "domains": ["example.com"], "pendingCleanup": [] }));
    // Kept for the next run (#220) in a file only this user can read: sealed with DPAPI on
    // Windows, mode 0600 elsewhere. No file holds the token as typed.
    let token_file = data.join("own-domain-token.json");
    assert!(token_file.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&token_file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    for f in walk(&data) {
        if let Ok(t) = std::fs::read_to_string(&f) {
            assert!(!t.contains("good-token"), "the token leaked into {}", f.display());
        }
    }
    c.call("share.ownDomain.disconnect", json!({})).await.unwrap();
    assert!(!data.join("own-domain-token.json").exists());
    assert_eq!(c.call("share_domains", json!({})).await.unwrap(), json!({ "connected": false, "domains": [], "pendingCleanup": [] }));

    // ── fail-closed: a share host no site claims gets the "not shared" page, never another vhost ──
    let not_shared = |(code, body): (String, String)| code == "404" && body.contains("This site isn't shared right now.");
    assert!(not_shared(get("nobody-here.envkit.net", https, None)));

    // ── an apply ends a share no block answers for any more (stopUnreachableShares) ──
    // Disabled: it stops into a panel that says why; the tunnel ends and is released.
    let stop_calls = || broker.lock().unwrap().calls.iter().filter(|c| c.starts_with("/v1/share/stop")).count();
    let stops = stop_calls();
    c.call("sites.setEnabled", json!({ "name": "blog", "enabled": false })).await.unwrap();
    let ev = common::next_event(&mut rx, "share.changed", 10, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "stopped")).await;
    assert_eq!(
        share_of(&ev, "blog").unwrap()["error"],
        "The share was stopped. This site is disabled, so no vhost answers for it and a shared link would open EnvKit's local overview instead. Enable the site, then share it."
    );
    wait_for("the disabled site's tunnel to end", 10, || !alive(last.0)).await;
    wait_for("its broker release", 10, || stop_calls() > stops).await;
    assert!(not_shared(get("blog-demo.envkit.net", https, Some("guest:hunter2hunter2"))));
    assert_eq!(share_of(&c.call("share.state", json!({})).await.unwrap(), "blog").unwrap()["status"], "stopped", "the panel stays");
    // Removed: a live share goes with its site.
    c.call("share.start", json!({ "name": "wp", "request": { "subdomain": "wp-demo" } })).await.unwrap();
    common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "wp").is_some_and(|s| s["status"] == "live")).await;
    let wp_pid = runs(&cf_dir).last().unwrap().0;
    c.call("sites.remove", json!({ "name": "wp" })).await.unwrap();
    common::next_event(&mut rx, "share.changed", 10, |d| share_of(d, "wp").is_none()).await;
    wait_for("the removed site's tunnel to end", 10, || !alive(wp_pid)).await;
    assert!(not_shared(get("wp-demo.envkit.net", https, None)));
    // Back on, shared again: the stopped panel is replaced.
    c.call("sites.setEnabled", json!({ "name": "blog", "enabled": true })).await.unwrap();
    c.call("share.start", json!({ "name": "blog" })).await.unwrap();
    common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "live" && s.get("error").is_none())).await;
    let last = runs(&cf_dir).last().cloned().unwrap();

    // ── #213: a reserved name is released ──
    let calls_to = |path: &str| broker.lock().unwrap().calls.iter().filter(|c| c.starts_with(path)).count();
    // Refused while its share runs here, without asking the broker.
    let e = c.call("share.releaseName", json!({ "subdomain": "Blog-Demo" })).await.unwrap_err();
    assert_eq!(e.message, "\"blog-demo\" is still in use by the running share of the site \"blog\". Stop that share first, then release the name.");
    assert_eq!(calls_to("/v1/names/release"), 0);
    // The lease runs out by our own clock while the broker still holds the share (its reaper
    // has not run): the share expires here AND the broker is told to stop it.
    let stops = stop_calls();
    broker.lock().unwrap().lapsed.insert("blog-demo".into());
    common::next_event(&mut rx, "share.changed", 15, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "expired")).await;
    wait_for("the expired tunnel to end", 10, || !alive(last.0)).await;
    wait_for("the expired share's broker stop", 10, || stop_calls() > stops).await;
    assert!(!broker.lock().unwrap().shares.contains("blog-demo"), "the broker no longer holds the expired share");
    broker.lock().unwrap().lapsed.clear();
    // A share the broker still holds that is not running here (left by a daemon that was
    // killed): the release stops it and goes through on the second try.
    broker.lock().unwrap().shares.insert("blog-demo".into());
    let at = broker.lock().unwrap().calls.len();
    c.call("share.releaseName", json!({ "subdomain": "blog-demo" })).await.unwrap();
    {
        let b = broker.lock().unwrap();
        let after: Vec<&String> = b.calls[at..].iter().filter(|c| !c.starts_with("/v1/share/heartbeat")).collect();
        assert_eq!(after, ["/v1/names/release blog-demo", "/v1/share/stop blog-demo", "/v1/names/release blog-demo"]);
        assert!(!b.names.contains_key("blog-demo") && !b.shares.contains("blog-demo"));
    }
    // The site forgets the released name: its record, and the share host's block.
    let sites: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    let rec = sites.as_array().unwrap().iter().find(|s| s["name"] == "blog").unwrap();
    assert!(rec.get("share_subdomain").is_none_or(Value::is_null), "{rec}");
    assert_eq!(rec["share_auth"]["user"], "guest", "the share login stays");
    assert!(!std::fs::read_to_string(data.join("conf/nginx/nginx.conf")).unwrap().contains("blog-demo.envkit.net"));
    assert!(not_shared(get("blog-demo.envkit.net", https, Some("guest:hunter2hunter2"))));
    // A share the broker can't stop: a message that says what to do, not the broker's.
    c.call("share.claimName", json!({ "subdomain": "held-name" })).await.unwrap();
    {
        let mut b = broker.lock().unwrap();
        b.shares.insert("held-name".into());
        b.stuck.insert("held-name".into());
    }
    let e = c.call("share.releaseName", json!({ "subdomain": "held-name" })).await.unwrap_err();
    assert_eq!(e.message, "\"held-name\" is still in use by a running share, and the share service could not stop it. Stop the share if it is still running, or try again in a few minutes.");
    assert!(broker.lock().unwrap().names.contains_key("held-name"));
    // Share again: not under the released name, but the one suggested from the site's.
    let st = c.call("share.start", json!({ "name": "blog" })).await.unwrap();
    assert_eq!(st["subdomain"], "blog");
    assert_eq!(st["auth"], json!({ "user": "guest", "password": "hunter2hunter2" }));
    common::next_event(&mut rx, "share.changed", 20, |d| share_of(d, "blog").is_some_and(|s| s["status"] == "live")).await;
    let last = runs(&cf_dir).last().cloned().unwrap();

    // ── the daemon exits: no cloudflared outlives it ──
    let pid = last.0;
    assert!(alive(pid));
    drop(c);
    drop(daemon);
    wait_for("cloudflared to end with the daemon", 10, || !alive(pid)).await;
    assert!(broker.lock().unwrap().rejected.is_empty(), "{:?}", broker.lock().unwrap().rejected);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

// ── The quick tunnel and Your own domain providers, and the share link rewrite ──────

/// `curl` one path on the local HTTPS port with `host` resolving to loopback: (status, the
/// Location header, body). Redirects are not followed.
fn fetch(host: &str, port: u16, path: &str, user: Option<&str>) -> (String, String, String) {
    let mut cmd = curl();
    cmd.args(["-sk", "--max-time", "10", "-D", "-", "--resolve", &format!("{host}:{port}:127.0.0.1")]);
    if let Some(u) = user {
        cmd.args(["-u", u]);
    }
    let out = String::from_utf8_lossy(&cmd.arg(format!("https://{host}:{port}{path}")).output().unwrap().stdout).into_owned();
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    let code = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("").to_string();
    let location = head.lines().find_map(|l| l.strip_prefix("Location: ").or_else(|| l.strip_prefix("location: "))).unwrap_or("").trim().to_string();
    (code, location, body.to_string())
}

/// A stateful fake of the Cloudflare API calls Your own domain makes (cf-client.ts), for the
/// token `good-token`: one active zone (example.com, account acc1), DNS records, tunnels.
#[derive(Default)]
struct FakeCf {
    records: Vec<Value>,
    tunnels: Vec<Value>,
    seq: u32,
    /// "<METHOD> <path>" of every call.
    calls: Vec<String>,
    /// Bodies of POST/PUT calls by path.
    bodies: Vec<(String, Value)>,
    /// A tunnel delete answers 1022 (still connected) this many times first.
    busy: u32,
    /// Tunnel deletes fail with a 500 while set.
    broken: bool,
}

fn cf_answer(f: &mut FakeCf, r: &Req) -> Reply {
    if r.headers.get("authorization").map(String::as_str) != Some("Bearer good-token") {
        return (403, json!({ "success": false, "errors": [{ "code": 10000, "message": "Authentication error" }] }));
    }
    let (path, query) = r.path.split_once('?').unwrap_or((&r.path, ""));
    let q = |k: &str| query.split('&').find_map(|kv| kv.strip_prefix(&format!("{k}="))).map(|v| v.replace("%2A", "*").replace("%2a", "*"));
    f.calls.push(format!("{} {}", r.method, r.path));
    let body: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    if !body.is_null() {
        f.bodies.push((r.path.clone(), body.clone()));
    }
    let ok = |v: Value| (200, json!({ "success": true, "result": v }));
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (r.method.as_str(), parts.as_slice()) {
        ("GET", ["zones"]) => ok(json!([{ "id": "z1", "name": "example.com", "status": "active", "account": { "id": "acc1" } }])),
        ("GET", ["zones", "z1", "dns_records"]) => {
            let name = q("name").unwrap_or_default();
            ok(json!(f.records.iter().filter(|x| x["name"] == name.as_str()).cloned().collect::<Vec<_>>()))
        }
        ("POST", ["zones", "z1", "dns_records"]) => {
            if f.records.iter().any(|x| x["name"] == body["name"]) {
                return (400, json!({ "success": false, "errors": [{ "code": 81053, "message": "exists" }] }));
            }
            f.seq += 1;
            let mut rec = body.clone();
            rec["id"] = json!(format!("rec{}", f.seq));
            f.records.push(rec.clone());
            ok(rec)
        }
        ("DELETE", ["zones", "z1", "dns_records", id]) => {
            let before = f.records.len();
            f.records.retain(|x| x["id"] != *id);
            if f.records.len() == before {
                return (404, json!({ "success": false, "errors": [{ "code": 81044, "message": "not found" }] }));
            }
            ok(json!({ "id": id }))
        }
        ("GET", ["accounts", "acc1", "cfd_tunnel"]) => {
            let name = q("name").unwrap_or_default();
            ok(json!(f.tunnels.iter().filter(|t| t["name"] == name.as_str()).cloned().collect::<Vec<_>>()))
        }
        ("POST", ["accounts", "acc1", "cfd_tunnel"]) => {
            f.seq += 1;
            let t = json!({ "id": format!("tun{}", f.seq), "name": body["name"] });
            f.tunnels.push(t.clone());
            ok(t)
        }
        ("PUT", ["accounts", "acc1", "cfd_tunnel", _, "configurations"]) => ok(json!({})),
        ("GET", ["accounts", "acc1", "cfd_tunnel", id, "token"]) => ok(json!(format!("run-token-{id}"))),
        ("DELETE", ["accounts", "acc1", "cfd_tunnel", _, "connections"]) => ok(json!({})),
        ("DELETE", ["accounts", "acc1", "cfd_tunnel", id]) => {
            if f.broken {
                return (500, json!({ "success": false, "errors": [{ "code": 1000, "message": "boom" }] }));
            }
            if f.busy > 0 {
                f.busy -= 1;
                return (400, json!({ "success": false, "errors": [{ "code": 1022, "message": "has connections" }] }));
            }
            let before = f.tunnels.len();
            f.tunnels.retain(|t| t["id"] != *id);
            if f.tunnels.len() == before {
                return (404, json!({ "success": false, "errors": [{ "code": 1003, "message": "not found" }] }));
            }
            ok(json!({ "id": id }))
        }
        _ => (404, json!({ "success": false, "errors": [{ "code": 7003, "message": "no route" }] })),
    }
}

/// A tiny upstream for a proxy site: `/go` answers a 302 to the site's .test address, every
/// other path a page that links to it.
fn redirecting_upstream() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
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
                let mut s = s;
                if first.contains(" /go ") {
                    let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: https://api.test/next?x=1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                } else {
                    let body = "<a href=\"https://api.test/next\">next</a>";
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                }
            });
        }
    });
    port
}

fn conf_of(data: &Path) -> String {
    std::fs::read_to_string(data.join("conf/nginx/nginx.conf")).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quick_tunnel_and_own_domain_against_fakes() {
    if !have("nginx") || !have("curl") {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: nginx or curl missing");
        common::test_tools::skip("no nginx or curl");
        return;
    }
    // The distro's php-fpm is versioned (php-fpm8.3), as stack_e2e finds it.
    // PHP for the FastCGI Location map: Linux adopts the distro's php-fpm; macOS installs EnvKit's
    // own below (a php-fpm on the Mac's PATH, Homebrew's or a real EnvKit's, is never adopted by
    // this throwaway data dir); Windows skips it.
    let php = cfg!(target_os = "macos")
        || (cfg!(target_os = "linux") && Command::new("sh").arg("-c").arg("command -v php-fpm || ls /usr/sbin/php-fpm*").output().map(|o| o.status.success()).unwrap_or(false));
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (http, https, fpm) = (common::free_port(), common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n")).unwrap();

    // shop: a page with absolute links to its own .test address (HTML and JSON-escaped forms),
    // and a PHP script that redirects to it.
    let shop = tmp.path().join("Sites/shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.join("index.html"), format!("<img src=\"https://shop.test/storage/a.png\"><a href=\"http://shop.test:{http}/about\">a</a><script>var u=\"https:\\/\\/shop.test\\/api\";</script>\n")).unwrap();
    std::fs::write(shop.join("go.php"), "<?php header('Location: https://shop.test/login?next=1'); http_response_code(302);\n").unwrap();
    let up = redirecting_upstream();

    let cf_dir = data.join("tools").join("cloudflared");
    common::groupc_fake(&cf_dir, "cloudflared");
    let cf = Arc::new(Mutex::new(FakeCf::default()));
    let cf2 = cf.clone();
    let (cf_port, _) = serve(move |r| cf_answer(&mut cf2.lock().unwrap(), r));
    let cf_url = format!("http://127.0.0.1:{cf_port}");
    let recorder = flush_recorder(tmp.path());
    let env: Vec<(&str, &Path)> = vec![
        ("ENVKIT_CLOUDFLARE_API", Path::new(&cf_url)),
        ("ENVKIT_DNS_FLUSH_RECORDER", &recorder),
        ("ENVKIT_SHARE_CONNECT_TIMEOUT_MS", Path::new("2500")),
        ("ENVKIT_OWN_DOMAIN_BUSY_RETRY_MS", Path::new("200")),
        // A leftover cloudflared variable in the user's environment never reaches the tunnel.
        ("TUNNEL_HOSTNAME", Path::new("leak.example.org")),
    ];
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    let (_sub, mut rx) = {
        let (tx, rx) = tokio::sync::mpsc::channel(4096);
        let sc = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap();
        sc.subscribe().await.unwrap();
        (sc, rx)
    };
    // macOS and Windows install EnvKit's own nginx (as share_online does).
    if cfg!(any(target_os = "macos", windows)) {
        let r = c.call("services.install", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("install nginx: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
    }
    c.call("sites.add", json!({ "name": "shop", "root": shop })).await.unwrap();
    c.call("add_proxy_site", json!({ "name": "api", "port": up })).await.unwrap();
    if cfg!(target_os = "macos") {
        let r = c.call("services.install", json!({ "id": "php" })).await.unwrap_or_else(|e| panic!("install php: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
        let st = c.call("services.start", json!({ "id": "php" })).await.unwrap();
        assert_eq!(st["state"], "running", "{st}");
    }

    // ── Cloudflare quick tunnel ──
    let e = c.call("share_site", json!({ "name": "shop", "provider": "cloudflare", "password": "longenough" })).await.unwrap_err();
    assert!(e.message.starts_with("Cloudflare quick tunnels can't be password-protected."), "{}", e.message);
    let st = c.call("share_site", json!({ "name": "shop", "provider": "cloudflare", "duration_hours": 0 })).await.unwrap();
    assert_eq!(st["provider"], "cloudflare");
    assert_eq!(st["status"], "live", "live only after the vhost and the edge connection: {st}");
    let url = st["url"].as_str().unwrap().to_string();
    let quick = url.trim_start_matches("https://").to_string();
    assert!(quick.starts_with("fake-words-") && quick.ends_with(".trycloudflare.com"), "{url}");
    assert_eq!(st["hostname"], quick.as_str());
    assert_eq!(st["expiresAt"], "", "until stopped: {st}");
    let r = runs(&cf_dir);
    let cfg_file = data.join("generated").join("cloudflared-quick-tunnel.yml");
    assert_eq!(r.last().unwrap().1, format!("tunnel --config {} --no-autoupdate --url https://127.0.0.1:{https} --no-tls-verify --origin-server-name shop.test", cfg_file.display()), "no --http-host-header, no TUNNEL_*, the site's name as SNI: {r:?}");
    assert!(std::fs::read_to_string(&cfg_file).unwrap().contains("no-autoupdate: true"));
    let quick_pid = r.last().unwrap().0;
    let log = std::fs::read_to_string(data.join("logs/sites/shop/share.log")).unwrap();
    assert!(log.contains("--- share via Cloudflare quick tunnel (") && log.contains(&url), "{log}");
    // The vhost answers for the concrete host, which is never saved and never in a certificate.
    let conf = conf_of(&data);
    assert!(conf.contains(&format!("server_name {quick};")), "{conf}");
    assert!(!std::fs::read_to_string(data.join("sites.json")).unwrap().contains("trycloudflare"));
    // The link rewrite: links built from the .test address point at the public host; .test itself
    // stays as it is.
    let (code, _, body) = fetch(&quick, https, "/", None);
    assert_eq!(code, "200", "{body}");
    assert!(body.contains(&format!("src=\"https://{quick}/storage/a.png\"")) && body.contains(&format!("href=\"https://{quick}/about\"")), "{body}");
    assert!(body.contains(&format!("\"https:\\/\\/{quick}\\/api\"")), "{body}");
    let (_, _, local) = fetch("shop.test", https, "/", None);
    assert!(local.contains("https://shop.test/storage/a.png"), "{local}");
    if php {
        let (code, loc, _) = fetch(&quick, https, "/go.php", None);
        assert_eq!((code.as_str(), loc.as_str()), ("302", format!("https://{quick}/login?next=1").as_str()), "FastCGI Location through the map");
        let (_, loc, _) = fetch("shop.test", https, "/go.php", None);
        assert_eq!(loc, "https://shop.test/login?next=1", ".test keeps its redirects");
    } else {
        eprintln!("php-fpm not installed: the FastCGI Location map was not exercised");
    }

    // The process ends by itself: the share stops with the reason, the host leaves the vhost,
    // and the catch-all answers it.
    kill_hard(quick_pid);
    let ev = common::next_event(&mut rx, "share.changed", 10, |d| share_of(d, "shop").is_some_and(|s| s["status"] == "stopped")).await;
    assert_eq!(share_of(&ev, "shop").unwrap()["error"], "The Cloudflare tunnel stopped. Share again for a new link.");
    wait_for("the ended quick host to leave the vhost", 10, || !conf_of(&data).contains(&quick)).await;
    wait_for("nginx to answer the ended host with the catch-all", 10, || {
        let (code, _, body) = fetch(&quick, https, "/", None);
        code == "404" && body.contains("This site isn't shared right now.")
    })
    .await;
    assert_eq!(runs(&cf_dir).len(), 1, "a quick tunnel is never restarted (a restart is a new link)");

    // Refused by Cloudflare (trycloudflare's 429): the start fails with the reason and leaves nothing.
    std::fs::write(cf_dir.join("rate-limit"), "").unwrap();
    let e = c.call("share.start", json!({ "name": "shop", "request": { "provider": "cloudflare" } })).await.unwrap_err();
    assert_eq!(e.message, "Cloudflare is limiting new quick tunnels from this network right now (429 Too Many Requests). Wait a few minutes and share again, or use EnvKit Share.");
    std::fs::remove_file(cf_dir.join("rate-limit")).unwrap();
    assert!(share_of(&c.call("share.state", json!({})).await.unwrap(), "shop").is_none());
    // A URL but no edge connection: refused once the (shortened) connect wait is over.
    std::fs::write(cf_dir.join("no-connect"), "").unwrap();
    let e = c.call("share.start", json!({ "name": "shop", "request": { "provider": "cloudflare" } })).await.unwrap_err();
    assert!(e.message.starts_with("Cloudflare handed out a link, but the tunnel didn't connect within 45 seconds. Check your internet connection and share again.\nLast output from cloudflared:"), "{}", e.message);
    std::fs::remove_file(cf_dir.join("no-connect")).unwrap();
    let dead = runs(&cf_dir).last().unwrap().0;
    wait_for("the unconnected tunnel to end", 10, || !alive(dead)).await;
    wait_for("its host to leave the vhost", 10, || !conf_of(&data).contains("fake-words-")).await;

    // Shared again (a new link), then stopped: the process ends and the host leaves the vhost.
    let st = c.call("share.start", json!({ "name": "shop", "request": { "provider": "cloudflare" } })).await.unwrap();
    let again = st["hostname"].as_str().unwrap().to_string();
    assert_ne!(again, quick);
    assert!(conf_of(&data).contains(&format!("server_name {again};")));
    let pid = runs(&cf_dir).last().unwrap().0;
    let r = c.call("stop_share", json!({ "name": "shop" })).await.unwrap();
    assert_eq!(r, json!({ "stopped": true }));
    assert!(!alive(pid));
    assert!(!conf_of(&data).contains(&again), "the stop re-rendered without the host");

    // ── Your own domain ──
    let e = c.call("share.start", json!({ "name": "api", "request": { "provider": "own-domain", "hostname": "demo.example.com" } })).await.unwrap_err();
    assert_eq!(e.message, "Your own domain: connect your Cloudflare account first, or connect it again if the token was removed.");
    c.call("share.ownDomain.connect", json!({ "token": "good-token" })).await.unwrap();
    let refused = |host: &str| {
        let c = &c;
        let host = host.to_string();
        async move { c.call("share.start", json!({ "name": "api", "request": { "provider": "own-domain", "hostname": host } })).await.unwrap_err().message }
    };
    assert_eq!(refused("demo.envkit.net").await, "Your own domain: demo.envkit.net belongs to another EnvKit share option. Pick a name on your own domain.");
    assert_eq!(refused("demo.other.org").await, "Your own domain: this connection can't see the domain of demo.other.org. If the domain isn't on Cloudflare yet, add it there first.");
    assert_eq!(refused("a.b.example.com").await, "Your own domain: use example.com itself or one word in front of it, like demo.example.com. Cloudflare's free certificate doesn't cover deeper names.");
    cf.lock().unwrap().records.push(json!({ "id": "mine", "type": "A", "name": "taken.example.com", "content": "203.0.113.7" }));
    assert_eq!(refused("taken.example.com").await, "Your own domain: taken.example.com already has an A record pointing at 203.0.113.7. EnvKit won't change it. Pick another name.");
    assert_eq!(refused("api.test").await, "Your own domain: the site \"api\" already answers for api.test on this computer. Pick another name.");
    assert!(cf.lock().unwrap().tunnels.is_empty(), "a refused name creates nothing");
    assert!(!data.join("own-domain-shares.json").exists());

    let st = c
        .call("share_site", json!({ "name": "api", "provider": "own-domain", "hostname": "Demo.Example.com", "username": "guest", "password": "hunter2hunter2" }))
        .await
        .unwrap();
    assert_eq!(st["provider"], "own-domain");
    assert_eq!(st["url"], "https://demo.example.com");
    assert_eq!(st["auth"], json!({ "user": "guest", "password": "hunter2hunter2" }));
    {
        let f = cf.lock().unwrap();
        let tunnel = f.tunnels.first().cloned().unwrap();
        let tname = tunnel["name"].as_str().unwrap();
        assert!(tname.starts_with("envkit-share-") && tname.len() == "envkit-share-".len() + 12, "{tname}");
        let ingress = f.bodies.iter().find(|(p, _)| p.ends_with("/configurations")).unwrap().1.clone();
        assert_eq!(ingress["config"]["ingress"][0], json!({ "hostname": "demo.example.com", "service": format!("https://127.0.0.1:{https}"), "originRequest": { "noTLSVerify": true, "connectTimeout": 30, "originServerName": "demo.example.com" } }));
        assert_eq!(ingress["config"]["ingress"][1], json!({ "service": "http_status:404" }));
        let rec = f.records.iter().find(|r| r["name"] == "demo.example.com").cloned().unwrap();
        assert_eq!(rec["type"], "CNAME");
        assert_eq!(rec["content"], format!("{}.cfargotunnel.com", tunnel["id"].as_str().unwrap()));
        assert_eq!(rec["proxied"], true);
        assert_eq!(rec["comment"], "EnvKit share (remove by stopping the share in EnvKit)");
        // The DNS record is the last call of the start.
        let order: Vec<&str> = f.calls.iter().map(String::as_str).filter(|c| !c.starts_with("GET")).collect();
        assert_eq!(order.last().copied(), Some("POST /zones/z1/dns_records"), "{:?}", f.calls);
    }
    let ledger: Value = serde_json::from_str(&std::fs::read_to_string(data.join("own-domain-shares.json")).unwrap()).unwrap();
    assert_eq!(ledger["version"], 1);
    assert_eq!(ledger["entries"][0]["hostname"], "demo.example.com");
    assert_eq!(ledger["entries"][0]["site"], "api");
    assert!(ledger["entries"][0]["tunnelId"].is_string() && ledger["entries"][0]["recordId"].is_string(), "{ledger}");
    let run = runs(&cf_dir).last().cloned().unwrap();
    let tid = ledger["entries"][0]["tunnelId"].as_str().unwrap();
    assert_eq!(run.1, format!("tunnel --config {} --no-autoupdate run env:TUNNEL_TOKEN=run-token-{tid}", cfg_file.display()), "the token by environment, never argv: {run:?}");
    let own_pid = run.0;
    // The own host is password-protected; .test stays open; redirects and pages from the proxied
    // upstream point at the public host.
    assert_eq!(fetch("demo.example.com", https, "/", None).0, "401");
    let (code, _, body) = fetch("demo.example.com", https, "/", Some("guest:hunter2hunter2"));
    assert_eq!(code, "200");
    assert!(body.contains("href=\"https://demo.example.com/next\""), "{body}");
    let (code, loc, _) = fetch("demo.example.com", https, "/go", Some("guest:hunter2hunter2"));
    assert_eq!((code.as_str(), loc.as_str()), ("302", "https://demo.example.com/next?x=1"), "proxy_redirect");
    let (code, loc, _) = fetch("api.test", https, "/go", None);
    assert_eq!((code.as_str(), loc.as_str()), ("302", "https://api.test/next?x=1"));
    let e = c.call("share.ownDomain.disconnect", json!({})).await.unwrap_err();
    assert_eq!(e.message, "Your own domain: stop your running share first. EnvKit needs the token to remove its DNS record and tunnel.");
    let dom = c.call("share_domains", json!({})).await.unwrap();
    assert_eq!(dom, json!({ "connected": true, "domains": ["example.com"], "pendingCleanup": [] }));

    // Stop: cloudflared ends, then the record and the tunnel go (a busy tunnel is retried).
    cf.lock().unwrap().busy = 1;
    let r = c.call("stop_share", json!({ "name": "api" })).await.unwrap();
    assert_eq!(r, json!({ "stopped": true }));
    assert!(!alive(own_pid));
    {
        let f = cf.lock().unwrap();
        assert!(f.records.iter().all(|r| r["name"] != "demo.example.com"), "{:?}", f.records);
        assert!(f.tunnels.is_empty(), "{:?}", f.tunnels);
        assert_eq!(f.calls.iter().filter(|c| c.starts_with("DELETE /accounts/acc1/cfd_tunnel/") && !c.ends_with("/connections")).count(), 2, "retried once after 1022");
    }
    assert!(!data.join("own-domain-shares.json").exists());
    assert!(!conf_of(&data).contains("demo.example.com"));

    // The process ends by itself: the share stops and the account side is released.
    c.call("share.start", json!({ "name": "api", "request": { "provider": "own-domain", "hostname": "demo.example.com" } })).await.unwrap();
    let pid = runs(&cf_dir).last().unwrap().0;
    kill_hard(pid);
    let ev = common::next_event(&mut rx, "share.changed", 10, |d| share_of(d, "api").is_some_and(|s| s["status"] == "stopped")).await;
    assert_eq!(share_of(&ev, "api").unwrap()["error"], "The tunnel stopped, so EnvKit took the name off your domain. Share again to bring it back.");
    wait_for("the ended share's release", 10, || cf.lock().unwrap().tunnels.is_empty() && !data.join("own-domain-shares.json").exists()).await;
    wait_for("the own host to leave the vhost", 10, || !conf_of(&data).contains("demo.example.com")).await;
    c.call("share.stop", json!({ "name": "api" })).await.unwrap();

    // A cleanup Cloudflare refuses stays pending until Retry.
    c.call("share.start", json!({ "name": "api", "request": { "provider": "own-domain", "hostname": "demo.example.com" } })).await.unwrap();
    cf.lock().unwrap().broken = true;
    c.call("stop_share", json!({ "name": "api" })).await.unwrap();
    let st = c.call("share.ownDomain.status", json!({})).await.unwrap();
    assert_eq!(st["pending"], json!([{ "hostname": "demo.example.com", "site": "api", "reason": "failed" }]), "{st}");
    assert_eq!(c.call("share_domains", json!({})).await.unwrap()["pendingCleanup"], json!(["demo.example.com"]));
    cf.lock().unwrap().broken = false;
    assert_eq!(c.call("share.ownDomain.retry", json!({})).await.unwrap(), json!([]));
    assert!(cf.lock().unwrap().tunnels.is_empty() && !data.join("own-domain-shares.json").exists());
    c.call("share.ownDomain.disconnect", json!({})).await.unwrap();
    assert_eq!(c.call("share.ownDomain.status", json!({})).await.unwrap()["connected"], false);
    // Nothing of the token is on disk.
    for f in walk(&data) {
        if let Ok(t) = std::fs::read_to_string(&f) {
            assert!(!t.contains("good-token"), "the token leaked into {}", f.display());
        }
    }
    drop(c);
    drop(daemon);
    for (pid, _) in runs(&cf_dir) {
        wait_for("every cloudflared to end with the daemon", 10, || !alive(pid)).await;
    }
}

/// Ends the daemon the way an update or a quit does (`daemon.stop`, its shutdown runs).
async fn stop_daemon(c: envkitd::client::Client, daemon: common::Daemon) {
    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    let mut daemon = daemon;
    let until = std::time::Instant::now() + Duration::from_secs(40);
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A site shared "until I stop" stays shared after an update of EnvKit. A share still running when the daemon
/// stops for an update comes back when it starts again; after a plain restart (same version), or
/// once the user stopped it, it does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_comes_back_after_envkit_restarts() {
    if !have("nginx") || !have("curl") {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: nginx or curl missing");
        common::test_tools::skip("no nginx or curl");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (http, https) = (common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]
tld = \"test\"
manage_hosts = false
[services.nginx]
port = {http}
ssl_port = {https}
")).unwrap();
    let shop = tmp.path().join("Sites/shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.join("index.html"), "shop
").unwrap();
    let cf_dir = data.join("tools").join("cloudflared");
    common::groupc_fake(&cf_dir, "cloudflared");
    let recorder = flush_recorder(tmp.path());
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_DNS_FLUSH_RECORDER", &recorder), ("ENVKIT_SHARE_CONNECT_TIMEOUT_MS", Path::new("2500"))];
    let resume_file = data.join("share-resume.json");
    async fn live(c: &envkitd::client::Client) -> Option<Value> {
        c.call("share_status", json!({})).await.unwrap()["shares"].as_array().unwrap().iter().find(|s| s["site"] == "shop" && s["status"] == "live").cloned()
    }

    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    if cfg!(any(target_os = "macos", windows)) {
        let r = c.call("services.install", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("install nginx: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
    }
    c.call("sites.add", json!({ "name": "shop", "root": shop })).await.unwrap();
    let st = c.call("share_site", json!({ "name": "shop", "provider": "cloudflare", "duration_hours": 0 })).await.unwrap();
    assert_eq!(st["status"], "live", "{st}");
    let first = st["url"].as_str().unwrap().to_string();
    let kept = std::fs::read_to_string(&resume_file).unwrap();
    assert!(kept.contains("\"shop\"") && kept.contains("\"cloudflare\"") && !kept.contains("expires_ms"), "until I stop: {kept}");

    // A quit or a reboot (the same version starts again): the share stays stopped.
    stop_daemon(c, daemon).await;
    assert!(resume_file.exists(), "a shutdown is not a Stop");
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while resume_file.exists() {
        assert!(std::time::Instant::now() < until, "the entry of a restart without an update stays");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(live(&c).await.is_none() && runs(&cf_dir).len() == 1, "no share after a plain restart");
    let st = c.call("share_site", json!({ "name": "shop", "provider": "cloudflare", "duration_hours": 0 })).await.unwrap();
    assert_eq!(st["status"], "live", "{st}");

    // An update: the daemon stops with the share running, and a newer version starts (the entry
    // says it started on an older one).
    stop_daemon(c, daemon).await;
    let mut kept: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&resume_file).unwrap()).unwrap();
    assert_eq!(kept[0]["version"], env!("CARGO_PKG_VERSION"), "{kept:?}");
    kept[0]["version"] = json!("0.0.1-before-update");
    std::fs::write(&resume_file, serde_json::to_string(&kept).unwrap()).unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    let mut back = None;
    let until = std::time::Instant::now() + Duration::from_secs(60);
    while back.is_none() {
        assert!(std::time::Instant::now() < until, "the share did not come back: {}", c.call("share_status", json!({})).await.unwrap());
        tokio::time::sleep(Duration::from_millis(250)).await;
        back = live(&c).await;
    }
    let back = back.unwrap();
    assert_eq!((back["provider"].clone(), back["expiresAt"].clone()), (json!("cloudflare"), json!("")), "{back}");
    assert_eq!(runs(&cf_dir).len(), 3, "one new tunnel");
    let host = back["hostname"].as_str().unwrap().to_string();
    assert!(conf_of(&data).contains(&format!("server_name {host};")), "the vhost answers the resumed host");
    eprintln!("quick tunnel: {first} before the restart, https://{host} after");

    // Stopped by the user: it stays stopped at the next launch.
    c.call("stop_share", json!({ "name": "shop" })).await.unwrap();
    assert!(!resume_file.exists(), "a Stop forgets it");
    stop_daemon(c, daemon).await;
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(live(&c).await.is_none() && runs(&cf_dir).len() == 3, "a stopped share stays stopped");
    drop(c);
    drop(daemon);
}

/// A request the way cloudflared sends one: to 127.0.0.1 with no SNI (an IP address), the
/// public Host in the header, the certificate not checked. (status, body)
fn via_tunnel(port: u16, host: &str, path: &str, user: Option<&str>, cf_ray: bool) -> (String, String) {
    let mut cmd = curl();
    cmd.args(["-sk", "--max-time", "10", "-w", "\n%{http_code}", "-H", &format!("Host: {host}")]);
    if cf_ray {
        cmd.args(["-H", "Cf-Ray: 8f00000000000000-AMS"]);
    }
    if let Some(u) = user {
        cmd.args(["-u", u]);
    }
    let out = String::from_utf8_lossy(&cmd.arg(format!("https://127.0.0.1:{port}{path}")).output().unwrap().stdout).into_owned();
    let (body, code) = out.rsplit_once('\n').unwrap_or(("", &out));
    (code.trim().to_string(), body.to_string())
}

/// Sharing through Caddy (caddy.ts share blocks): a quick tunnel's open block, a password-guarded
/// Your own domain block, the localhost default block refusing tunnels and the hostless
/// catch-all for share hosts no site claims, against a real Caddy. Linux (where services_e2e's
/// caddy_round installs it); Windows runs FrankenPHP's own rounds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn share_through_caddy() {
    if !cfg!(target_os = "linux") {
        eprintln!("share through Caddy runs on Linux");
        return;
    }
    if !have("curl") {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: curl missing");
        common::test_tools::skip("no curl");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (http, https) = (common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n", common::free_port(), common::free_port())).unwrap();
    let shop = tmp.path().join("Sites/shop");
    std::fs::create_dir_all(&shop).unwrap();
    std::fs::write(shop.join("index.html"), "shop home\n").unwrap();

    let cf_dir = data.join("tools").join("cloudflared");
    common::groupc_fake(&cf_dir, "cloudflared");
    let cf = Arc::new(Mutex::new(FakeCf::default()));
    let cf2 = cf.clone();
    let (cf_port, _) = serve(move |r| cf_answer(&mut cf2.lock().unwrap(), r));
    let cf_url = format!("http://127.0.0.1:{cf_port}");
    let recorder = flush_recorder(tmp.path());
    let env: Vec<(&str, &Path)> = vec![
        ("ENVKIT_CLOUDFLARE_API", Path::new(&cf_url)),
        ("ENVKIT_DNS_FLUSH_RECORDER", &recorder),
        ("ENVKIT_SHARE_CONNECT_TIMEOUT_MS", Path::new("2500")),
        ("ENVKIT_OWN_DOMAIN_BUSY_RETRY_MS", Path::new("200")),
    ];
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    c.call("ports.set", json!({ "patch": { "caddyHttp": http, "caddySsl": https } })).await.unwrap();
    c.call("install_service", json!({ "id": "caddy", "version": "2.11.4" })).await.unwrap_or_else(|e| panic!("install caddy: {}", e.message));
    c.call("sites.add", json!({ "name": "shop", "root": shop })).await.unwrap();
    c.call("sites.setRewrite", json!({ "name": "shop", "patch": { "rewrite": "static" } })).await.unwrap_or_else(|e| panic!("setRewrite: {}", e.message));
    c.call("set_web_server", json!({ "server": "caddy" })).await.unwrap_or_else(|e| panic!("set_web_server: {}", e.message));
    // Nothing was running, so the switch only chose it: start it.
    c.call("services.start", json!({ "id": "caddy" })).await.unwrap_or_else(|e| panic!("start caddy: {}", e.message));
    let until = Instant::now() + Duration::from_secs(20);
    while via_tunnel(https, "shop.test", "/", None, false) != ("200".into(), "shop home\n".into()) {
        if Instant::now() > until {
            let st = c.call("status", json!({})).await.unwrap();
            let caddy = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "caddy").cloned();
            let log = walk(&data.join("logs")).into_iter().filter(|p| p.to_string_lossy().contains("caddy")).map(|p| format!("{}:\n{}", p.display(), std::fs::read_to_string(&p).unwrap_or_default())).collect::<Vec<_>>().join("\n");
            let sni = curl().args(["-sk", "-o", "/dev/null", "-w", "%{http_code}", "--resolve", &format!("shop.test:{https}:127.0.0.1"), &format!("https://shop.test:{https}/")]).output().unwrap();
            panic!("Caddy doesn't serve shop.test over the tunnel path: {:?} (with SNI: {}); caddy {caddy:?}\n{log}", via_tunnel(https, "shop.test", "/", None, false), String::from_utf8_lossy(&sni.stdout));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    // The localhost default block never answers a tunnel, and nothing else of the machine either.
    assert_eq!(via_tunnel(https, "localhost", "/", None, true).0, "404");
    // A share host no site claims: the catch-all's page, not another site.
    let (code, body) = via_tunnel(https, "nobody.trycloudflare.com", "/", None, false);
    assert_eq!(code, "404", "{body}");
    assert!(body.contains("This site isn't shared right now."), "{body}");

    // A quick tunnel: an open block for the concrete host, through the tunnel's SNI-less TLS.
    let st = c.call("share_site", json!({ "name": "shop", "provider": "cloudflare", "duration_hours": 0 })).await.unwrap();
    assert_eq!(st["status"], "live", "{st}");
    let quick = st["hostname"].as_str().unwrap().to_string();
    assert_eq!(runs(&cf_dir).last().unwrap().1.split(" --url ").nth(1), Some(format!("https://127.0.0.1:{https} --no-tls-verify --origin-server-name shop.test").as_str()), "the tunnel targets Caddy's HTTPS port");
    let caddyfile = std::fs::read_to_string(data.join("conf").join("caddy").join("Caddyfile")).unwrap();
    assert!(caddyfile.contains(&format!("https://{quick}:{https} {{")) && caddyfile.contains("(envkit_site_shop_share) {"), "{caddyfile}");
    assert_eq!(via_tunnel(https, &quick, "/", None, true), ("200".into(), "shop home\n".into()));
    c.call("stop_share", json!({ "name": "shop" })).await.unwrap();
    wait_for("Caddy to drop the quick host", 20, || via_tunnel(https, &quick, "/", None, true).0 == "404").await;

    // Your own domain with a password: the guarded block asks for the login; .test stays open.
    c.call("share.ownDomain.connect", json!({ "token": "good-token" })).await.unwrap();
    let st = c
        .call("share_site", json!({ "name": "shop", "provider": "own-domain", "hostname": "demo.example.com", "username": "guest", "password": "hunter2hunter2" }))
        .await
        .unwrap();
    assert_eq!(st["status"], "live", "{st}");
    assert_eq!(via_tunnel(https, "demo.example.com", "/", None, true).0, "401");
    assert_eq!(via_tunnel(https, "demo.example.com", "/", Some("guest:wrong-password"), true).0, "401");
    assert_eq!(via_tunnel(https, "demo.example.com", "/", Some("guest:hunter2hunter2"), true), ("200".into(), "shop home\n".into()));
    assert_eq!(via_tunnel(https, "shop.test", "/", None, false), ("200".into(), "shop home\n".into()));
    c.call("stop_share", json!({ "name": "shop" })).await.unwrap();
    // The own host is no share domain, so it falls through like any unknown Host (Caddy's empty
    // answer, as in caddy.ts): what matters is that the site and its login are gone.
    wait_for("Caddy to drop the own host", 20, || {
        let (code, body) = via_tunnel(https, "demo.example.com", "/", Some("guest:hunter2hunter2"), true);
        code != "401" && !body.contains("shop home")
    })
    .await;
    wait_for("stopping to release the tunnel", 20, || cf.lock().unwrap().tunnels.is_empty()).await;
    c.call("share.ownDomain.disconnect", json!({})).await.unwrap();

    c.call("set_web_server", json!({ "server": "nginx" })).await.unwrap();
    drop(c);
    drop(daemon);
    for (pid, _) in runs(&cf_dir) {
        wait_for("every cloudflared to end with the daemon", 10, || !alive(pid)).await;
    }
}

// ── A share and the project's own Vite dev server ────────────────────────────────────────

/// `public/hot` and where a share parks it.
type HotFiles = (Option<String>, Option<String>);

fn hot_files(root: &Path) -> HotFiles {
    let read = |f: &str| std::fs::read_to_string(root.join("public").join(f)).ok().map(|t| t.trim().to_string());
    (read("hot"), read(envkit_core::base::identity::IDENTITY.parked_hot))
}

/// Ends on drop, also when the test fails.
struct Ended(std::process::Child);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The whole start, up to a fake tunnel: Vite's address is gone, and the share host's block is
/// there, before the broker is asked for a tunnel; visitors reach Vite only when the site allows
/// it; a killed daemon's next launch hands the file back.
///
/// `ENVKIT_TEST_VITE`: a project with `vite` and `laravel-vite-plugin` in its node_modules, built
/// once, whose real Vite is used (otherwise a fake one). `ENVKIT_TEST_WEB`: another web server
/// than nginx.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn vite_is_parked_before_a_share_has_a_tunnel() {
    if !have("nginx") || !have("curl") {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: nginx or curl missing");
        common::test_tools::skip("no nginx or curl");
        return;
    }
    let web = std::env::var("ENVKIT_TEST_WEB").unwrap_or_else(|_| "nginx".into());
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    for d in [&data, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (http, https) = (common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\nweb_server = \"{web}\"\n[services.{web}]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {}\n", common::free_port())).unwrap();

    // The project, and its Vite.
    let real = std::env::var_os("ENVKIT_TEST_VITE").map(PathBuf::from);
    let root = real.clone().unwrap_or_else(|| tmp.path().join("Sites/shop"));
    std::fs::create_dir_all(root.join("public/build")).unwrap();
    std::fs::write(root.join("artisan"), "").unwrap();
    std::fs::write(root.join("public/index.php"), "<?php\n").unwrap();
    std::fs::write(root.join("public/page.html"), "a page\n").unwrap();
    let (_vite, vite_log, at) = if real.is_some() {
        let _ = std::fs::remove_file(root.join("public/hot"));
        let port = common::free_port().to_string();
        let child = Ended(Command::new("node").arg("node_modules/vite/bin/vite.js").args(["--port", &port, "--strictPort"]).current_dir(&root).stdout(std::process::Stdio::null()).spawn().unwrap());
        wait_for("Vite to write its address", 60, || hot_files(&root).0.is_some_and(|h| h.contains(&port))).await;
        (Some(child), None, hot_files(&root).0.unwrap())
    } else {
        std::fs::write(root.join("public/build/manifest.json"), r#"{"resources/js/app.js":{"file":"assets/app-1.js"}}"#).unwrap();
        let (port, log) = serve(|_| (200, json!("import vite")));
        let at = format!("http://127.0.0.1:{port}");
        std::fs::write(root.join("public/hot"), &at).unwrap();
        (None, Some(log), at)
    };
    eprintln!("{web}: Vite is at {at}");

    // What stands on disk when the broker is asked for the tunnel.
    let broker = Arc::new(Mutex::new(Broker::default()));
    let seen: Arc<Mutex<Vec<(HotFiles, bool)>>> = Arc::default();
    let (b2, seen2, root2, conf) = (broker.clone(), seen.clone(), root.clone(), data.join("conf").join(&web));
    let (broker_port, _log) = serve(move |r| {
        if r.path == "/v1/share/start" {
            let block = walk(&conf).iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("shop-demo.envkit.net")));
            seen2.lock().unwrap().push((hot_files(&root2), block));
        }
        broker_answer(&mut b2.lock().unwrap(), r)
    });
    let cf_dir = data.join("tools").join("cloudflared");
    common::groupc_fake(&cf_dir, "cloudflared");
    let broker_url = format!("http://127.0.0.1:{broker_port}");
    let recorder = flush_recorder(tmp.path());
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_SHARE_BROKER", Path::new(&broker_url)), ("ENVKIT_DNS_FLUSH_RECORDER", &recorder)];
    let (mut daemon, c) = common::spawn_env(&data, &home, &env).await;
    if web != "nginx" || cfg!(any(target_os = "macos", windows)) {
        c.call("services.install", json!({ "id": web })).await.unwrap_or_else(|e| panic!("install {web}: {e}"));
    }
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();
    let parked = (None, Some(at.clone()));
    let back = (Some(at.clone()), None);
    let host = "shop-demo.envkit.net";
    let page = |path: &str| fetch(host, https, path, None);

    // ── visitors get the built files ──
    if let Err(e) = c.call("share.start", json!({ "name": "shop", "request": { "subdomain": "shop-demo" } })).await {
        let started = c.call("services.start", json!({ "id": web })).await;
        let logs: Vec<String> = walk(&data.join("logs")).iter().filter(|f| f.to_string_lossy().contains(&web)).filter_map(|f| std::fs::read_to_string(f).ok()).collect();
        panic!("{e:?}\n{started:?}\n{}", logs.join("\n"));
    }
    assert_eq!(*seen.lock().unwrap(), [(parked.clone(), true)], "before the tunnel exists");
    wait_for("the tunnel program", 20, || runs(&cf_dir).len() == 1).await;
    assert_eq!(hot_files(&root), parked);
    assert_eq!((page("/page.html").0, page("/build/manifest.json").0), ("200".into(), "200".into()));
    let client = page("/@vite/client");
    // The app answers (FrankenPHP has its PHP built in), or there is no PHP to ask.
    assert!(!client.2.contains("import"), "{client:?}");
    if let Some(log) = &vite_log {
        assert!(log.lock().unwrap().is_empty(), "nobody reached Vite");
    }
    c.call("share.stop", json!({ "name": "shop" })).await.unwrap();
    assert_eq!(hot_files(&root), back);

    // ── the user lets them reach Vite ──
    c.call("share.start", json!({ "name": "shop", "request": { "subdomain": "shop-demo", "allow": ["vite"] } })).await.unwrap();
    let pointed = (Some(format!("https://{host}")), Some(at.clone()));
    assert_eq!(seen.lock().unwrap().last().unwrap(), &(pointed.clone(), true));
    let client = page("/@vite/client");
    assert!(client.0 == "200" && client.2.contains("import"), "{web}: {} {}", client.0, client.2.chars().take(400).collect::<String>());
    if real.is_some() {
        let js = page("/resources/js/app.js");
        assert!(js.0 == "200" && js.2.contains("hello from the app"), "{js:?}");
        assert_eq!(page("/node_modules/.vite/deps/none.js").0, "404", "Vite's own 404, or the dot-file rule's");
        // Its socket is asked for at the site's own root.
        let mut ws = curl();
        ws.args(["-sk", "--http1.1", "--max-time", "4", "-D", "-", "--resolve", &format!("{host}:{https}:127.0.0.1")]);
        for h in ["Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", "Sec-WebSocket-Protocol: vite-ping"] {
            ws.args(["-H", h]);
        }
        let out = String::from_utf8_lossy(&ws.arg(format!("https://{host}:{https}/")).output().unwrap().stdout).into_owned();
        assert!(out.starts_with("HTTP/1.1 101"), "{web}: {out}");
    }
    assert_eq!(page("/page.html").0, "200");

    // ── killed, and started again ──
    wait_for("the second tunnel program", 20, || runs(&cf_dir).len() == 2).await;
    let tunnel = runs(&cf_dir)[1].0;
    daemon.child.kill().unwrap();
    daemon.child.wait().unwrap();
    assert_eq!(hot_files(&root), pointed, "nothing could clean up");
    drop(c);
    drop(daemon);
    // Windows ends it with the daemon; elsewhere the next launch does. The list below is empty,
    // so a tunnel that lives on would be a public link nobody sees.
    if cfg!(windows) {
        wait_for("the tunnel to go with the daemon", 20, || !alive(tunnel)).await;
    }
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;
    wait_for("the killed daemon's tunnel to end", 20, || !alive(tunnel)).await;
    wait_for("Vite's address to come back", 60, || hot_files(&root) == back).await;
    assert_eq!(c.call("share.state", json!({})).await.unwrap(), json!([]));
    // What else the killed daemon left: a start takes the old server's place, and the end of
    // this daemon stops the new one.
    let ids: Vec<Value> = c.call("status", json!({})).await.unwrap()["services"].as_array().unwrap().iter().filter(|s| s["installed"] == true && (s["id"] == json!(web) || s["id"] == "php")).map(|s| s["id"].clone()).collect();
    for id in ids {
        c.call("services.start", json!({ "id": id })).await.unwrap_or_else(|e| panic!("start {id}: {e}"));
    }
    assert!(broker.lock().unwrap().rejected.is_empty(), "{:?}", broker.lock().unwrap().rejected);
}

/// "Only these people can open it", up to a fake tunnel client: a client that can't limit the
/// share, or doesn't say that it does, never leaves a share open to everybody; the list survives
/// an update, also on a share with a time limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_for_certain_people_is_never_open_to_everybody() {
    if !have("nginx") || !have("curl") {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: nginx or curl missing");
        common::test_tools::skip("no nginx or curl");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, shop) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("Sites/shop"));
    for d in [&data, &home, &shop] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n", common::free_port(), common::free_port())).unwrap();
    std::fs::write(shop.join("index.html"), "shop\n").unwrap();

    // The client of an older EnvKit, and the pinned one's download, which isn't there yet.
    let cf_dir = data.join("tools").join("cloudflared");
    let old = common::groupc_fake(&cf_dir, "cloudflared");
    std::fs::write(cf_dir.join("cloudflared.version"), "2026.8.2").unwrap();
    let new = cf_dir.join(format!("cloudflared-2026.12.2{}", std::env::consts::EXE_SUFFIX));
    let made = common::groupc_fake(&tmp.path().join("made"), "cloudflared");
    if cfg!(target_os = "macos") {
        let out = made.with_extension("tgz");
        assert!(Command::new("tar").arg("-czf").arg(&out).arg("-C").arg(made.parent().unwrap()).arg("cloudflared").status().unwrap().success());
        std::fs::rename(out, &made).unwrap();
    }
    let sha = {
        hex(&Sha256::digest(std::fs::read(&made).unwrap()))
    };
    let asset = tmp.path().join("asset");
    let url = format!("file://{}", asset.display());
    let recorder = flush_recorder(tmp.path());
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_DNS_FLUSH_RECORDER", &recorder), ("ENVKIT_CLOUDFLARED_URL", Path::new(&url)), ("ENVKIT_CLOUDFLARED_SHA256", Path::new(&sha))];
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    if cfg!(any(target_os = "macos", windows)) {
        c.call("services.install", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("install nginx: {e}"));
    }
    c.call("sites.add", json!({ "name": "shop", "root": shop })).await.unwrap();
    let start = |request: Value| {
        let c = &c;
        async move { c.call("share.start", json!({ "name": "shop", "request": request })).await }
    };
    let limited = json!({ "provider": "cloudflare", "durationHours": 6, "allowedMail": ["Sara@Example.com", "*@b.co"] });
    // The addresses the client was given: in a file of its own that is gone after the start, never
    // on the command line, which every user of the computer can read.
    let given = || {
        let (pid, args) = runs(&cf_dir).pop().unwrap();
        assert!(!args.contains("example.com") && !args.contains("allowed-mail"), "{args}");
        assert!(!data.join("generated").join("cloudflared-mail-shop.yml").exists());
        std::fs::read_to_string(cf_dir.join(format!("mail-{pid}.txt"))).unwrap()
    };
    let list = "sara@example.com,*@b.co";

    // ── the newer client can't be had: nothing is shared ──
    let e = start(limited.clone()).await.unwrap_err().message;
    assert!(e.starts_with("The email list needs a newer tunnel client. EnvKit could not download it: ") && e.ends_with(". Nothing was shared."), "{e}");
    assert_eq!((c.call("share.state", json!({})).await.unwrap(), runs(&cf_dir).len()), (json!([]), 0));
    // Something else than the pinned file is no client either.
    std::fs::write(&asset, "not the pinned file").unwrap();
    assert!(start(limited.clone()).await.unwrap_err().message.ends_with(". Nothing was shared."));
    assert!(!new.exists());

    // ── a client that takes the list and doesn't check it ──
    std::fs::copy(&made, &asset).unwrap();
    std::fs::write(cf_dir.join("ignore-mail"), "").unwrap();
    let e = start(limited.clone()).await.unwrap_err().message;
    assert_eq!(e, "The tunnel client didn't take the email list, so everybody with the link could have opened the site. Nothing was shared.");
    assert!(given() == list && !alive(runs(&cf_dir).pop().unwrap().0));
    assert!(!conf_of(&data).contains("trycloudflare.com"), "the site never answered for its link");
    std::fs::remove_file(cf_dir.join("ignore-mail")).unwrap();

    // ── the share itself, with the new client beside the old one ──
    let st = start(limited).await.unwrap();
    assert_eq!(given(), list);
    assert_eq!((st["status"].clone(), st["allowedMail"].clone()), (json!("live"), json!(["sara@example.com", "*@b.co"])), "{st}");
    assert!(new.exists() && std::fs::read(&old).unwrap() == std::fs::read(common::testsvc()).unwrap());
    let said = c.call("share_status", json!({})).await.unwrap();
    assert!(said["shares"][0]["allowedMailCount"] == 2 && !said.to_string().contains("sara"), "{said}");
    let e = start(json!({ "provider": "envkit", "subdomain": "shop-demo" })).await.unwrap_err().message;
    assert!(e.starts_with("The email list works with a Cloudflare quick tunnel."), "{e}");
    assert!(alive(runs(&cf_dir).last().unwrap().0), "a refused start leaves the running share alone");

    // ── an update: it comes back with its list, though the site has lost its own ──
    let ran = runs(&cf_dir).len();
    stop_daemon(c, daemon).await;
    let edit = |file: PathBuf, change: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        v.as_array_mut().unwrap().iter_mut().for_each(change);
        std::fs::write(&file, v.to_string()).unwrap();
    };
    edit(data.join("share-resume.json"), &|e| e["version"] = json!("0.0.1-before-update"));
    edit(data.join("sites.json"), &|s| assert!(s.as_object_mut().unwrap().remove("share_allowed_mail").is_some()));
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    wait_for("the share to come back", 60, || runs(&cf_dir).len() > ran).await;
    let mut state = Value::Null;
    for _ in 0..80 {
        state = c.call("share.state", json!({})).await.unwrap();
        if state[0]["status"] == "live" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(state[0]["status"] == "live" && state[0]["allowedMail"] == json!(["sara@example.com", "*@b.co"]) && state[0]["expiresAt"] != "", "{state}");
    assert_eq!(given(), list);

    // ── the user clears it: an open share again, and any client will do ──
    c.call("share.stop", json!({ "name": "shop" })).await.unwrap();
    let st = c.call("share.start", json!({ "name": "shop", "request": { "provider": "cloudflare", "allowedMail": [] } })).await.unwrap();
    assert!(st.get("allowedMail").is_none() && given().is_empty(), "{st}");
    drop(c);
    drop(daemon);
}
