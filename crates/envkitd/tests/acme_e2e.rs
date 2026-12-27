//! Let's Encrypt issuing end to end (Linux in Docker; Windows with Pebble and
//! challtestsrv already running on the loopback) against Pebble, Let's Encrypt's test CA, through the real
//! daemon: HTTP-01 (with nginx stopped and started around it, the vhost then serving the new
//! certificate), a re-issue, two sites at once on the one challenge listener, DNS-01 through a
//! Cloudflare API stub that publishes into pebble-challtestsrv, the failures, and the renewal
//! sweep (Electron's renewExpiringCerts: the `sites.renewLetsEncrypt` op, then the daemon's start
//! sweep repeated by ENVKIT_LE_RENEW_INTERVAL_MS) on the short-lived certificates pebble.sh
//! makes Pebble issue.
//!
//! Needs Pebble and pebble-challtestsrv, named by ENVKIT_PEBBLE_URL, ENVKIT_PEBBLE_MGMT,
//! ENVKIT_PEBBLE_CA, ENVKIT_CHALLTESTSRV and ENVKIT_PEBBLE_DNS. Our script that starts them in Docker
//! (pebble.sh) is not in this repository. Without ENVKIT_PEBBLE_URL the test is skipped, even under
//! ENVKIT_REQUIRE_E2E (the Linux gate has no Pebble); with it, nothing may be missing.
#![cfg(any(target_os = "linux", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

const HTTP01_PORT: &str = "5002";

struct Pebble {
    dir: String,
    mgmt: String,
    ca: String,
    chall: String,
    dns: String,
}

fn pebble() -> Option<Pebble> {
    let dir = std::env::var("ENVKIT_PEBBLE_URL").ok().filter(|v| !v.is_empty())?;
    let need = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("ENVKIT_PEBBLE_URL is set but {k} is not (the top of acme_e2e.rs lists what it needs)"));
    Some(Pebble { dir, mgmt: need("ENVKIT_PEBBLE_MGMT"), ca: need("ENVKIT_PEBBLE_CA"), chall: need("ENVKIT_CHALLTESTSRV"), dns: need("ENVKIT_PEBBLE_DNS") })
}

/// curl, or curl.exe on Windows (Schannel would also check revocation for Pebble's roots).
fn curl_cmd() -> Command {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    if cfg!(windows) {
        cmd.arg("--ssl-no-revoke");
    }
    cmd
}

/// Where a challenge can't be fetched from: Pebble's own loopback in Docker (the daemon runs in
/// another container), a TEST-NET address on Windows, where Pebble shares the daemon's loopback.
const UNREACHABLE: &str = if cfg!(windows) { "192.0.2.1" } else { "127.0.0.1" };

fn curl(args: &[&str]) -> String {
    let out = curl_cmd().args(["-sS", "--max-time", "20"]).args(args).output().unwrap();
    assert!(out.status.success(), "curl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// pebble-challtestsrv's management API.
fn chall(p: &Pebble, path: &str, body: Value) {
    curl(&["-X", "POST", "-d", &body.to_string(), &format!("{}{path}", p.chall)]);
}

fn have(bin: &str) -> bool {
    if cfg!(windows) {
        // nginx comes from services.install there.
        return bin == "nginx";
    }
    Command::new("sh").arg("-c").arg(format!("command -v {bin} || ls /usr/sbin/{bin}")).output().map(|o| o.status.success()).unwrap_or(false)
}

/// The PEM blocks of a chain, as DER.
fn ders(pem_text: &str) -> Vec<Vec<u8>> {
    pem::parse_many(pem_text).unwrap().into_iter().map(|p| p.into_contents()).collect()
}

/// The leaf is signed by the chain's intermediate and that by Pebble's root (fetched for this
/// run: Pebble makes new roots at every start). Returns the leaf's SANs and serial.
fn verify_chain(p: &Pebble, fullchain: &str) -> (Vec<String>, String) {
    use x509_parser::prelude::*;
    let chain = ders(fullchain);
    assert!(chain.len() >= 2, "leaf + intermediate: {fullchain}");
    let root_pem = curl(&["--cacert", &p.ca, &format!("{}/roots/0", p.mgmt)]);
    let root_der = ders(&root_pem).remove(0);
    let (_, leaf) = X509Certificate::from_der(&chain[0]).unwrap();
    let (_, inter) = X509Certificate::from_der(&chain[1]).unwrap();
    let (_, root) = X509Certificate::from_der(&root_der).unwrap();
    leaf.verify_signature(Some(inter.public_key())).expect("leaf signed by the intermediate");
    inter.verify_signature(Some(root.public_key())).expect("intermediate signed by Pebble's root");
    let sans = leaf
        .subject_alternative_name()
        .unwrap()
        .map(|e| e.value.general_names.iter().filter_map(|n| if let GeneralName::DNSName(d) = n { Some(d.to_string()) } else { None }).collect())
        .unwrap_or_default();
    (sans, leaf.raw_serial_as_string())
}

/// A Cloudflare API stub: one zone; a TXT record created through it is published in
/// challtestsrv (where Pebble and the daemon's TXT lookup read DNS) and cleared on delete.
fn cloudflare_stub(chall_url: String) -> (String, Arc<Mutex<Vec<String>>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        let mut records: HashMap<String, String> = HashMap::new();
        for (n, s) in l.incoming().enumerate() {
            let Ok(mut s) = s else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let mut it = line.split_whitespace();
            let (method, path) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string());
            let (mut len, mut auth) = (0usize, String::new());
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                let h = h.trim_end().to_string();
                if h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => len = v.trim().parse().unwrap(),
                        "authorization" => auth = v.trim().to_string(),
                        _ => {}
                    }
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            log.lock().unwrap().push(format!("{method} {path} {auth}"));
            let reply = if auth != "Bearer cf-test-token" {
                (403, json!({ "success": false, "errors": [{ "code": 9109, "message": "Invalid access token" }] }))
            } else if method == "GET" && path.starts_with("/zones") {
                (200, json!({ "success": true, "result": [{ "id": "zone-e2e", "name": "envkit-e2e.com" }] }))
            } else if method == "POST" && path == "/zones/zone-e2e/dns_records" {
                let b: Value = serde_json::from_slice(&body).unwrap();
                let (name, content) = (b["name"].as_str().unwrap().to_string(), b["content"].as_str().unwrap().to_string());
                assert_eq!((b["type"].clone(), b["ttl"].clone()), (json!("TXT"), json!(120)), "{b}");
                let out = curl_cmd().args(["-sS", "-X", "POST", "-d", &json!({ "host": format!("{name}."), "value": content }).to_string(), &format!("{chall_url}/set-txt")]).output().unwrap();
                assert!(out.status.success());
                let id = format!("rec-{n}");
                records.insert(id.clone(), name);
                (200, json!({ "success": true, "result": { "id": id } }))
            } else if method == "DELETE" {
                let id = path.rsplit('/').next().unwrap_or("").to_string();
                if let Some(name) = records.remove(&id) {
                    let _ = curl_cmd().args(["-sS", "-X", "POST", "-d", &json!({ "host": format!("{name}.") }).to_string(), &format!("{chall_url}/clear-txt")]).output();
                }
                (200, json!({ "success": true }))
            } else {
                (404, json!({ "success": false, "errors": [{ "code": 7003, "message": "No route" }] }))
            };
            let text = reply.1.to_string();
            let _ = write!(s, "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", reply.0, text.len());
        }
    });
    (base, seen)
}

fn port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("0.0.0.0", port)).is_ok()
}

fn ssl_of(sites: &Value, name: &str) -> Value {
    sites.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap_or_else(|| panic!("{name} in {sites}"))["ssl"].clone()
}

fn add_site(root: &Path, name: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), format!("hello from {name}")).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn letsencrypt_against_pebble() {
    let Some(p) = pebble() else {
        eprintln!("SKIP: ENVKIT_PEBBLE_URL is not set (the top of acme_e2e.rs says what it needs)");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, sites_dir) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("Sites"));
    std::fs::create_dir_all(&data).unwrap();
    let nginx = have("nginx");
    if !nginx {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip nginx");
        eprintln!("nginx not installed: the vhost and web-server steps are skipped");
    }
    let (http, https) = (common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n")).unwrap();
    let (cf_base, cf_seen) = cloudflare_stub(p.chall.clone());
    let env: Vec<(&str, &Path)> = vec![
        ("ENVKIT_ACME_DIRECTORY", Path::new(&p.dir)),
        ("ENVKIT_ACME_CA_PEM", Path::new(&p.ca)),
        ("ENVKIT_ACME_HTTP01_PORT", Path::new(HTTP01_PORT)),
        ("ENVKIT_DNS_RESOLVER", Path::new(&p.dns)),
        ("ENVKIT_CLOUDFLARE_API", Path::new(&cf_base)),
    ];
    let (_d, c) = common::spawn_env(&data, &home, &env).await;
    let challenge_port: u16 = HTTP01_PORT.parse().unwrap();

    for name in ["local", "shop", "blog", "api", "dns", "down"] {
        add_site(&sites_dir, name);
        c.call("sites.add", json!({ "name": name, "root": sites_dir.join(name) })).await.unwrap();
    }
    c.call("sites.setDomain", json!({ "name": "shop", "domain": "shop.envkit-e2e.com", "aliases": ["www.shop.envkit-e2e.com", "shop.test"], "allowPublic": true })).await.unwrap();
    for name in ["blog", "api", "dns", "down"] {
        c.call("sites.setDomain", json!({ "name": name, "domain": format!("{name}.envkit-e2e.com"), "allowPublic": true })).await.unwrap();
    }
    let email = json!("dev@envkit-e2e.com");

    // ── refused before anything reaches the CA, with Electron's words ──
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "local", "opts": { "challenge": "http-01", "email": email } })).await.unwrap_err();
    assert_eq!(e.message, "Let's Encrypt needs a real public domain (set the site's domain to one you own, not a .test host).");
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "shop", "opts": { "challenge": "http-01", "email": "  " } })).await.unwrap_err();
    assert_eq!(e.message, "An email is required for Let's Encrypt.");
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "nope", "opts": { "challenge": "http-01", "email": email } })).await.unwrap_err();
    assert_eq!(e.message, "Site not found: nope");
    // The local TLD is refused too, whatever it is.
    c.call("general.setTld", json!({ "tld": "localhost" })).await.unwrap();
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "local", "opts": { "challenge": "http-01", "email": email } })).await.unwrap_err();
    assert!(e.message.starts_with("Let's Encrypt needs a real public domain"), "{}", e.message);
    c.call("general.setTld", json!({ "tld": "test" })).await.unwrap();
    assert_eq!(c.call("sites.sslStatus", json!({ "name": "local" })).await.unwrap(), Value::Null, "nothing stored for a refused site");

    if nginx {
        if cfg!(windows) {
            let r = c.call("services.install", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("install nginx: {}", e.message));
            assert_eq!(r["service"]["installed"], true, "{r}");
        }
        let s = c.call("services.start", json!({ "id": "nginx" })).await.unwrap();
        assert_eq!(s["state"], "running", "{s}");
    }

    // ── HTTP-01: nginx stopped for the challenge, started again, the vhost serves the cert ──
    // Each step goes out live with the caller's opId before the answer comes back.
    let (ev, mut ev_rx) = subscribed(&data).await;
    let r = ev.call("sites.issueLetsEncrypt", json!({ "name": "shop", "opts": { "challenge": "http-01", "email": email }, "opId": "le-http" })).await.unwrap();
    let lines = strs(&r["progress"]);
    assert_eq!(lines.first().map(String::as_str), Some("Creating the order for shop.envkit-e2e.com, www.shop.envkit-e2e.com…"), "{r}");
    assert!(lines[1].starts_with("Serving HTTP-01 challenge on port"), "{r}");
    assert_eq!(&lines[2..], ["Waiting for Let's Encrypt to validate…", "Finalizing the order…", "Installing the certificate…", "Certificate installed"], "{r}");
    let before_reply = received(&mut ev_rx, "sites.issueLetsEncrypt", "le-http");
    assert_eq!(before_reply, lines, "every line went out live before the answer, in order");
    let ssl = ssl_of(&r["sites"], "shop");
    assert_eq!((ssl["mode"].clone(), ssl["status"].clone(), ssl["challenge"].clone(), ssl["email"].clone()), (json!("letsencrypt"), json!("issued"), json!("http-01"), email.clone()), "{ssl}");
    assert!(ssl.get("last_error").is_none(), "{ssl}");
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let (issued, expires) = (ssl["issued_at"].as_i64().unwrap(), ssl["expires_at"].as_i64().unwrap());
    assert!(issued <= now_ms + 60_000 && expires > now_ms + 86_400_000, "{ssl}");
    let le = data.join("certs/letsencrypt/shop.envkit-e2e.com");
    let chain = std::fs::read_to_string(le.join("fullchain.pem")).unwrap();
    assert!(std::fs::read_to_string(le.join("privkey.pem")).unwrap().contains("PRIVATE KEY"));
    let (sans, serial1) = verify_chain(&p, &chain);
    assert!(sans.contains(&"shop.envkit-e2e.com".to_string()) && sans.contains(&"www.shop.envkit-e2e.com".to_string()), "{sans:?}");
    assert!(!sans.iter().any(|s| s.ends_with(".test")), "a .test alias is not sent to the CA: {sans:?}");
    assert!(port_free(challenge_port), "the challenge listener is closed after the order");
    assert!(!data.join("certs/letsencrypt/account.key").exists(), "Electron's account key is never written");
    assert!(data.join("certs/letsencrypt/account-p256.key").exists());
    if nginx {
        let st = c.call("status", json!({})).await.unwrap();
        assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "nginx is back: {st}");
        // nginx serves the issued certificate, and it verifies against Pebble's root.
        let root = tmp.path().join("pebble-root.pem");
        std::fs::write(&root, curl(&["--cacert", &p.ca, &format!("{}/roots/0", p.mgmt)])).unwrap();
        let body = curl(&["--cacert", root.to_str().unwrap(), "--resolve", &format!("shop.envkit-e2e.com:{https}:127.0.0.1"), &format!("https://shop.envkit-e2e.com:{https}/")]);
        assert_eq!(body, "hello from shop");
        // The rendered vhost (wherever the renderer keeps it) points at the issued certificate.
        let vhost = walk(&data).into_iter().filter(|f| !f.starts_with(data.join("certs"))).find(|f| std::fs::read_to_string(f).unwrap_or_default().contains("letsencrypt/shop.envkit-e2e.com/fullchain.pem"));
        assert!(vhost.is_some(), "a vhost serves certs/letsencrypt/shop.envkit-e2e.com/fullchain.pem");
    }

    // ── a re-issue (renewal) through the Electron MCP tool: a new certificate ──
    let sites = c.call("issue_letsencrypt", json!({ "name": "shop", "opts": { "challenge": "http-01", "email": email } })).await.unwrap();
    assert!(sites.is_array(), "the MCP tool answers the site list: {sites}");
    let ssl2 = ssl_of(&sites, "shop");
    assert_eq!(ssl2["status"], "issued");
    assert!(ssl2["issued_at"].as_i64().unwrap() >= issued);
    let (_, serial2) = verify_chain(&p, &std::fs::read_to_string(le.join("fullchain.pem")).unwrap());
    assert_ne!(serial1, serial2, "renewal wrote a new certificate");

    // ── two sites at once share the one challenge listener ──
    let c2 = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), None).await.unwrap();
    let (a, b) = tokio::join!(
        c.call("sites.issueLetsEncrypt", json!({ "name": "blog", "opts": { "challenge": "http-01", "email": email } })),
        c2.call("sites.issueLetsEncrypt", json!({ "name": "api", "opts": { "challenge": "http-01", "email": email } })),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(ssl_of(&a["sites"], "blog")["status"], "issued");
    assert_eq!(ssl_of(&b["sites"], "api")["status"], "issued");
    for host in ["blog.envkit-e2e.com", "api.envkit-e2e.com"] {
        let (sans, _) = verify_chain(&p, &std::fs::read_to_string(data.join("certs/letsencrypt").join(host).join("fullchain.pem")).unwrap());
        assert_eq!(sans, vec![host.to_string()]);
    }
    assert!(port_free(challenge_port));
    if nginx {
        let st = c.call("status", json!({})).await.unwrap();
        assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "nginx is back after both: {st}");
    }

    // ── DNS-01 through Cloudflare: the TXT record is created, found in DNS, then removed ──
    let r = c.call("sites.issueLetsEncrypt", json!({ "name": "dns", "opts": { "challenge": "dns-01", "dnsProvider": "cloudflare", "cloudflareToken": "cf-test-token", "email": email } })).await.unwrap();
    let ssl = ssl_of(&r["sites"], "dns");
    assert_eq!((ssl["status"].clone(), ssl["challenge"].clone(), ssl["dns_provider"].clone()), (json!("issued"), json!("dns-01"), json!("cloudflare")), "{ssl}");
    assert!(r["progress"].as_array().unwrap().contains(&json!("Created Cloudflare TXT record; waiting for propagation…")), "{r}");
    verify_chain(&p, &std::fs::read_to_string(data.join("certs/letsencrypt/dns.envkit-e2e.com/fullchain.pem")).unwrap());
    let seen = cf_seen.lock().unwrap().clone();
    assert!(seen.iter().any(|l| l.starts_with("GET /zones?per_page=50 Bearer cf-test-token")), "{seen:?}");
    assert!(seen.iter().any(|l| l.starts_with("POST /zones/zone-e2e/dns_records ")), "{seen:?}");
    assert!(seen.iter().any(|l| l.starts_with("DELETE /zones/zone-e2e/dns_records/rec-")), "the record is cleaned up: {seen:?}");
    assert!(!ssl.to_string().contains("cf-test-token"), "the token is never stored");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("cf-test-token"));
    // A token Cloudflare rejects says what to fix.
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "dns", "opts": { "challenge": "dns-01", "dnsProvider": "cloudflare", "cloudflareToken": "wrong", "email": email } })).await.unwrap_err();
    assert!(e.message.starts_with("Cloudflare zone lookup failed: the Cloudflare API token is invalid or lacks Zone → DNS → Edit permission"), "{}", e.message);

    // ── DNS-01 by hand: the TXT record to add is a live line while the op waits for it ──
    add_site(&sites_dir, "manual");
    c.call("sites.add", json!({ "name": "manual", "root": sites_dir.join("manual") })).await.unwrap();
    c.call("sites.setDomain", json!({ "name": "manual", "domain": "manual.envkit-e2e.com", "allowPublic": true })).await.unwrap();
    let issue = {
        let ev = &ev;
        let email = email.clone();
        async move { ev.call("sites.issueLetsEncrypt", json!({ "name": "manual", "opts": { "challenge": "dns-01", "dnsProvider": "manual", "email": email }, "opId": "le-dns" })).await }
    };
    let publish = async {
        // The record and value come only from the live event: the op hasn't answered yet.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        let line = loop {
            let ev = tokio::time::timeout_at(deadline, ev_rx.recv()).await.expect("the TXT instruction arrives live").unwrap();
            if ev["type"] == "progress" && ev["data"]["opId"] == "le-dns" && ev["data"]["message"].as_str().unwrap().starts_with("Add this DNS TXT record") {
                break ev["data"]["message"].as_str().unwrap().to_string();
            }
        };
        let rec = line.lines().nth(1).unwrap().trim().to_string();
        let mut parts = rec.split_whitespace();
        let (name, kind, value) = (parts.next().unwrap().to_string(), parts.next().unwrap().to_string(), parts.next().unwrap().trim_matches('"').to_string());
        assert_eq!((name.as_str(), kind.as_str()), ("_acme-challenge.manual.envkit-e2e.com", "TXT"), "{line}");
        chall(&p, "/set-txt", json!({ "host": format!("{name}."), "value": value }));
        (line, name)
    };
    let (r, (line, txt_name)) = tokio::join!(issue, publish);
    let r = r.unwrap();
    chall(&p, "/clear-txt", json!({ "host": format!("{txt_name}.") }));
    assert!(strs(&r["progress"]).contains(&line), "the answer keeps the instruction too: {r}");
    let ssl = ssl_of(&r["sites"], "manual");
    assert_eq!((ssl["status"].clone(), ssl["challenge"].clone(), ssl["dns_provider"].clone()), (json!("issued"), json!("dns-01"), json!("manual")), "{ssl}");
    verify_chain(&p, &std::fs::read_to_string(data.join("certs/letsencrypt/manual.envkit-e2e.com/fullchain.pem")).unwrap());

    // ── failures: an unreachable challenge, a bad email ──
    chall(&p, "/add-a", json!({ "host": "down.envkit-e2e.com.", "addresses": [UNREACHABLE] }));
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "down", "opts": { "challenge": "http-01", "email": email } })).await.unwrap_err();
    assert!(e.message.starts_with("HTTP-01 validation failed: Let's Encrypt couldn't fetch the challenge from this machine over port 80."), "{}", e.message);
    let ssl = c.call("sites.sslStatus", json!({ "name": "down" })).await.unwrap();
    assert_eq!((ssl["mode"].clone(), ssl["status"].clone(), ssl["last_error"].clone()), (json!("letsencrypt"), json!("error"), json!(e.message)), "{ssl}");
    assert!(!data.join("certs/letsencrypt/down.envkit-e2e.com/fullchain.pem").exists());
    assert!(port_free(challenge_port), "no listener left behind after a failed order");
    if nginx {
        let st = c.call("status", json!({})).await.unwrap();
        assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "nginx is back after a failure: {st}");
    }
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "blog", "opts": { "challenge": "http-01", "email": "not-an-email" } })).await.unwrap_err();
    assert!(e.message.to_lowercase().contains("contact") || e.message.to_lowercase().contains("email"), "the CA refuses the contact: {}", e.message);
    eprintln!("bad email answer: {}", e.message);
    // The earlier certificate of that site stays in place.
    assert!(data.join("certs/letsencrypt/blog.envkit-e2e.com/fullchain.pem").exists());
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "blog", "opts": { "challenge": "tls-alpn-01", "email": email } })).await.unwrap_err();
    assert_eq!(e.message, "Unknown challenge: \"tls-alpn-01\" (http-01 or dns-01)");
    // A port someone else holds is named (Electron's describeBindError). `down` has no valid
    // authorization (pebble.sh turns Pebble's authorization reuse off anyway).
    let holder = std::net::TcpListener::bind(("0.0.0.0", challenge_port)).unwrap();
    let e = c.call("sites.issueLetsEncrypt", json!({ "name": "down", "opts": { "challenge": "http-01", "email": email } })).await.unwrap_err();
    drop(holder);
    assert!(e.message.starts_with(&format!("Could not serve the HTTP-01 challenge on port {challenge_port} — another program is already using it.")), "{}", e.message);

    // ── renewal (Electron's renewExpiringCerts) ──
    // pebble.sh makes Pebble issue short-lived certificates, so every one is inside the 30-day window.
    const DAY: i64 = 86_400_000;
    let ms = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let status = |name: &'static str| {
        let c = &c;
        async move { c.call("sites.sslStatus", json!({ "name": name })).await.unwrap() }
    };
    let serial_of = |host: &str| verify_chain(&p, &std::fs::read_to_string(data.join("certs/letsencrypt").join(host).join("fullchain.pem")).unwrap()).1;
    let shop0 = status("shop").await;
    assert!(shop0["expires_at"].as_i64().unwrap() < ms() + 30 * DAY, "Pebble must issue certificates shorter than 30 days (certificate.validityPeriod in its config): {shop0}");
    // A third due site, issued now.
    add_site(&sites_dir, "mail");
    c.call("sites.add", json!({ "name": "mail", "root": sites_dir.join("mail") })).await.unwrap();
    c.call("sites.setDomain", json!({ "name": "mail", "domain": "mail.envkit-e2e.com", "allowPublic": true })).await.unwrap();
    c.call("sites.issueLetsEncrypt", json!({ "name": "mail", "opts": { "challenge": "http-01", "email": email } })).await.unwrap();
    let mail0 = status("mail").await;
    // blog's stored email is the refused one from above; put the real one back, then make its
    // challenge unreachable (Pebble resolves it to its own loopback): its renewal must fail.
    c.call("sites.setSsl", json!({ "name": "blog", "patch": { "email": email } })).await.unwrap();
    chall(&p, "/add-a", json!({ "host": "blog.envkit-e2e.com.", "addresses": [UNREACHABLE] }));
    let blog0 = status("blog").await;
    // api is not due: an expiry two months out (its real certificate is short, the stored date decides).
    c.call("sites.setSsl", json!({ "name": "api", "patch": { "expires_at": ms() + 60 * DAY } })).await.unwrap();
    let (api0, dns0, down0) = (status("api").await, status("dns").await, status("down").await);
    let (shop_serial, blog_serial, api_serial, dns_serial, mail_serial) = (serial_of("shop.envkit-e2e.com"), serial_of("blog.envkit-e2e.com"), serial_of("api.envkit-e2e.com"), serial_of("dns.envkit-e2e.com"), serial_of("mail.envkit-e2e.com"));

    // The manual sweep: shop and mail renewed one after the other on the one listener, blog failed
    // and recorded, api (not due), dns (dns-01) and down (never issued) left alone.
    let _ = received(&mut ev_rx, "", "none");
    let r = ev.call("sites.renewLetsEncrypt", json!({ "opId": "le-renew" })).await.unwrap();
    let live = received(&mut ev_rx, "sites.renewLetsEncrypt", "le-renew");
    let all: Vec<String> = r.as_array().unwrap().iter().flat_map(|x| strs(&x["progress"])).collect();
    assert_eq!(live, all, "each site's lines went out live before the answer, in order");
    for (i, name) in ["shop", "blog", "mail"].iter().enumerate() {
        assert_eq!(r[i]["progress"][0], format!("Renewing {name}…"), "{r}");
    }
    assert!(strs(&r[1]["progress"]).last().unwrap().starts_with("Renewing blog failed: HTTP-01 validation failed:"), "{r}");
    let names: Vec<&str> = r.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["shop", "blog", "mail"], "only the due HTTP-01 sites, in site order: {r}");
    let (rs, rb, rm) = (&r[0], &r[1], &r[2]);
    assert_eq!((rs["status"].clone(), rm["status"].clone()), (json!("issued"), json!("issued")), "{r}");
    assert_eq!(rb["status"], "error", "{r}");
    let blog_err = rb["error"].as_str().unwrap().to_string();
    assert!(blog_err.starts_with("HTTP-01 validation failed: Let's Encrypt couldn't fetch the challenge from this machine over port 80."), "{blog_err}");
    for (name, before, serial, host, row) in [("shop", &shop0, &shop_serial, "shop.envkit-e2e.com", rs), ("mail", &mail0, &mail_serial, "mail.envkit-e2e.com", rm)] {
        let now = status(name).await;
        assert_eq!((now["status"].clone(), now["challenge"].clone(), now["email"].clone()), (json!("issued"), json!("http-01"), email.clone()), "{name}: {now}");
        assert!(now.get("last_error").is_none(), "{name}: {now}");
        assert!(now["issued_at"].as_i64().unwrap() >= before["issued_at"].as_i64().unwrap(), "{name}: {before} -> {now}");
        assert!(now["expires_at"].as_i64().unwrap() >= before["expires_at"].as_i64().unwrap(), "{name}: {before} -> {now}");
        assert_eq!(row["expires_at"], now["expires_at"], "the answer carries the new expiry");
        assert_ne!(&serial_of(host), serial, "{name} has a new certificate");
    }
    let blog1 = status("blog").await;
    assert_eq!((blog1["status"].clone(), blog1["last_error"].clone()), (json!("error"), json!(blog_err)), "{blog1}");
    assert_eq!((blog1["issued_at"].clone(), blog1["expires_at"].clone()), (blog0["issued_at"].clone(), blog0["expires_at"].clone()), "the old window stays: {blog1}");
    assert_eq!(serial_of("blog.envkit-e2e.com"), blog_serial, "the old certificate stays in place");
    assert_eq!(status("api").await, api0, "not due: untouched");
    assert_eq!(serial_of("api.envkit-e2e.com"), api_serial);
    assert_eq!(status("dns").await, dns0, "dns-01: untouched");
    assert_eq!(serial_of("dns.envkit-e2e.com"), dns_serial);
    assert_eq!(status("down").await, down0, "never issued: untouched");
    assert!(port_free(challenge_port), "no listener left behind after the sweep");
    if nginx {
        let st = c.call("status", json!({})).await.unwrap();
        assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "nginx is back after the sweep: {st}");
        let root = tmp.path().join("pebble-root.pem");
        let body = curl(&["--cacert", root.to_str().unwrap(), "--resolve", &format!("shop.envkit-e2e.com:{https}:127.0.0.1"), &format!("https://shop.envkit-e2e.com:{https}/")]);
        assert_eq!(body, "hello from shop", "the renewed certificate is served");
    }

    // ── the daemon's own sweep: once after it starts, repeated by ENVKIT_LE_RENEW_INTERVAL_MS ──
    drop(c2);
    drop(ev);
    drop(c);
    drop(_d);
    assert!(port_free(challenge_port));
    let shop_chain = || std::fs::read_to_string(data.join("certs/letsencrypt/shop.envkit-e2e.com/fullchain.pem")).unwrap();
    let mut env2 = env.clone();
    env2.push(("ENVKIT_LE_RENEW_INTERVAL_MS", Path::new("2000")));
    let (_d2, c) = common::spawn_env(&data, &home, &env2).await;
    // The first renewal is the start sweep, the second the timer (a renewal writes the file atomically).
    let mut seen = vec![shop_chain()];
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while seen.len() < 3 {
        assert!(std::time::Instant::now() < until, "the daemon renewed shop {} time(s) in 120 s, wanted 2", seen.len() - 1);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let s = shop_chain();
        if !seen.contains(&s) {
            seen.push(s);
        }
    }
    verify_chain(&p, &seen[2]);
    let api_now = c.call("sites.sslStatus", json!({ "name": "api" })).await.unwrap();
    assert_eq!(api_now, api0, "the timer leaves a site that is not due alone");
    assert_eq!(serial_of("api.envkit-e2e.com"), api_serial);
    // blog failed in the sweep above (`renew_failed_at`), so the timer backs off and does not stop
    // the web server for it again; were it tried, it is `pending` while its order runs.
    let blog2 = loop {
        let b = c.call("sites.sslStatus", json!({ "name": "blog" })).await.unwrap();
        if b["status"] != "pending" {
            break b;
        }
        assert!(std::time::Instant::now() < until, "blog stayed pending: {b}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    assert_eq!((blog2["status"].clone(), blog2["expires_at"].clone()), (json!("error"), blog0["expires_at"].clone()), "the failing site stays recorded (the timer leaves it alone for a week after the failed renewal above): {blog2}");
    assert!(blog2["last_error"].as_str().unwrap().starts_with("HTTP-01 validation failed:"), "{blog2}");
    assert_eq!(serial_of("blog.envkit-e2e.com"), blog_serial);
    drop(c);
    drop(_d2);
    assert!(port_free(challenge_port), "no listener left behind by the timer");
}

/// A subscribed client: its own calls' replies and every event arrive on one connection, in
/// the order the daemon wrote them, so an event already in `rx` when a call returns came first.
async fn subscribed(data: &Path) -> (envkitd::client::Client, tokio::sync::mpsc::Receiver<Value>) {
    let (tx, rx) = tokio::sync::mpsc::channel(1024);
    let c = envkitd::client::Client::connect(&envkit_core::DataDir::new(data).socket(), Some(tx)).await.unwrap();
    c.subscribe().await.unwrap();
    (c, rx)
}

/// The `progress` lines of `op` / `op_id` already received (nothing waited for).
fn received(rx: &mut tokio::sync::mpsc::Receiver<Value>, op: &str, op_id: &str) -> Vec<String> {
    let mut out = vec![];
    while let Ok(ev) = rx.try_recv() {
        if ev["type"] == "progress" && ev["data"]["opId"] == op_id {
            assert_eq!(ev["data"]["op"], op, "{ev}");
            out.push(ev["data"]["message"].as_str().unwrap().to_string());
        }
    }
    out
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect()
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}
