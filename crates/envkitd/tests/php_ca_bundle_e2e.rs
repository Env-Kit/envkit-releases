//! Without a CA bundle PHP on Windows can make no outbound HTTPS request
//! ("SSL certificate OpenSSL verify result: unable to get local issuer certificate (20)", e.g.
//! Cloudflare Turnstile siteverify). Classic's php.ini named `<data>/certs/cacert.pem` in
//! curl.cainfo and openssl.cafile; the new app's php.ini had them empty. End to end with a real
//! PHP and nginx: the bundle is written, php.ini names it, PHP's curl trusts EnvKit's own CA
//! (a call to another .test site, #183) and the public roots, and an install whose php.ini has
//! the two keys empty is repaired by the next start.
//!
//! Windows only: the Windows PHP build is the one with no CA store of its own.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::process::Command;

use serde_json::json;

fn get(http: u16, path: &str) -> String {
    let out = Command::new("curl.exe").args(["-sS", "--max-time", "40", "--resolve", &format!("hello.test:{http}:127.0.0.1"), &format!("http://hello.test:{http}{path}")]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn php_trusts_envkits_ca_bundle_and_empty_values_are_repaired() {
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
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("ok.txt"), "ok-over-tls").unwrap();
    std::fs::write(site.join("ini.php"), "<?php echo ini_get('curl.cainfo'), '|', ini_get('openssl.cafile');").unwrap();
    // No CA option anywhere: PHP's curl must find the bundle through php.ini alone.
    std::fs::write(
        site.join("local.php"),
        format!(
            "<?php $h = curl_init('https://hello.test:{https}/ok.txt'); curl_setopt_array($h, [CURLOPT_RETURNTRANSFER => true, CURLOPT_RESOLVE => ['hello.test:{https}:127.0.0.1'], CURLOPT_TIMEOUT => 20]); $b = curl_exec($h); echo $b === false ? 'ERR ' . curl_error($h) : $b;"
        ),
    )
    .unwrap();
    // A public site through openssl.cafile (PHP's stream wrapper), like Turnstile's siteverify.
    std::fs::write(site.join("public.php"), "<?php $b = @file_get_contents('https://api.github.com/zen', false, stream_context_create(['http' => ['header' => \"User-Agent: envkit-e2e\\r\\n\", 'ignore_errors' => true, 'timeout' => 30]])); echo $b === false ? 'ERR ' . (error_get_last()['message'] ?? '') : 'OK';").unwrap();
    c.call("sites.add", json!({ "name": "hello", "root": site })).await.unwrap();
    for id in ["php", "nginx"] {
        assert_eq!(c.call("services.start", json!({ "id": id })).await.unwrap()["state"], "running", "{id}");
    }

    let bundle = data.join("certs").join("cacert.pem");
    let want = bundle.to_string_lossy().replace('\\', "/");
    assert!(std::fs::metadata(&bundle).map(|m| m.len() > 100_000).unwrap_or(false), "cacert.pem written");
    assert!(std::fs::read_to_string(&bundle).unwrap().contains("# BEGIN EnvKit Local CA"), "EnvKit's CA is in it");
    assert_eq!(get(http, "/ini.php"), format!("{want}|{want}"));
    assert_eq!(get(http, "/local.php"), "ok-over-tls", "curl to another .test site over https");
    assert_eq!(get(http, "/public.php"), "OK", "a public https site through openssl.cafile");

    // The reported state: both keys present but empty. The next start repairs them.
    let ini = data.join("conf").join("php").join("php.ini");
    let text = std::fs::read_to_string(&ini).unwrap();
    let blank: String = text
        .lines()
        .map(|l| if l.starts_with("curl.cainfo") { "curl.cainfo =" } else if l.starts_with("openssl.cafile") { "openssl.cafile =" } else { l })
        .map(|l| format!("{l}\n"))
        .collect();
    assert_ne!(blank, text);
    std::fs::write(&ini, &blank).unwrap();
    c.call("services.stop", json!({ "id": "php" })).await.unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "php" })).await.unwrap()["state"], "running");
    assert_eq!(get(http, "/ini.php"), format!("{want}|{want}"), "repaired on start");
    assert_eq!(get(http, "/local.php"), "ok-over-tls");
}
