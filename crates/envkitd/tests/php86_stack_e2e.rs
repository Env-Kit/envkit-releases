//! PHP 8.6 as the default PHP, end to end through the app's own operations: install 8.6.0 and
//! make it the default, nginx and MariaDB, then an empty PHP site, a fresh Laravel project
//! (composer create-project), the CLI's php / composer / artisan, a WordPress site, each
//! requested over HTTPS, and the Laravel installer and WP-CLI (phpMyAdmin on 8.6 is in
//! phpmyadmin_service_e2e). Every page and every CLI output is checked for PHP's
//! own "Deprecated:" / "Warning:" lines: PHP 8.6 deprecates things the tools EnvKit runs still do.
//!
//! Opt-in (downloads ~200 MB and needs Packagist): ENVKIT_E2E_PHP86_STACK=1.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::process::Command;
use std::sync::Mutex;

use serde_json::json;

/// The managed php.ini turns these on for 8.6 (EnvKit's default set on Windows; pdo_pgsql is
/// offered but off by default on every PHP version).
const DEFAULT_EXTENSIONS: &[&str] = &["mbstring", "openssl", "pdo_mysql", "mysqli", "curl", "zip", "intl", "gd", "fileinfo", "sodium", "zend opcache"];

/// PHP's own notices in a page or a command's output ("Deprecated: …", "<b>Deprecated</b>: …",
/// Composer's "Deprecation Notice: …"). WP-CLI's own memory-limit advice is not one.
fn php_notices(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.replace("<b>", "").replace("</b>", "").replace("<br />", ""))
        .filter(|l| !l.contains("WP-CLI operations"))
        .filter(|l| ["Deprecated:", "Deprecation Notice:", "Warning:", "Fatal error:", "Notice:"].iter().any(|k| l.trim_start().starts_with(k) || l.contains(&format!("PHP {k}"))))
        .map(|l| l.trim().chars().take(300).collect())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn php_8_6_as_the_default_serves_empty_laravel_and_wordpress_sites() {
    if std::env::var_os("ENVKIT_E2E_PHP86_STACK").is_none() {
        eprintln!("ENVKIT_E2E_PHP86_STACK unset: skipped");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (mysql, http, https, fpm) = (common::free_port(), common::free_port(), common::free_port(), common::free_port());
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {mysql}\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n"),
    )
    .unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    let r = c.call("services.install", json!({ "id": "php", "version": "8.6.0" })).await.unwrap_or_else(|e| panic!("install php 8.6.0: {}", e.message));
    assert_eq!(r["service"]["version"], "8.6.0", "{r}");
    c.call("php.setDefault", json!({ "version": "8.6.0" })).await.unwrap_or_else(|e| panic!("make 8.6.0 the default: {}", e.message));
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), "8.6.0");
    for id in ["nginx", "mariadb"] {
        c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {}", e.message));
    }
    for id in ["mariadb", "php", "nginx"] {
        let s = c.call("services.start", json!({ "id": id })).await.unwrap_or_else(|e| panic!("start {id}: {}", e.message));
        assert_eq!(s["state"], "running", "{id}: {s}");
    }

    // php -v / php -m with the managed php.ini: 8.6.0, EnvKit's default extensions, no notices.
    let cli = data.join("services").join("php").join("8.6.0").join("php.exe");
    let ini = data.join("conf").join("php").join("php.ini");
    let run = |args: &[&str]| {
        let out = Command::new(&cli).arg("-c").arg(&ini).args(args).env("PHP_INI_SCAN_DIR", "").output().unwrap();
        format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
    };
    let v = run(&["-v"]);
    assert!(v.starts_with("PHP 8.6.0 (cli)"), "{v}");
    let m = run(&["-m"]);
    let loaded: Vec<String> = m.lines().map(|l| l.trim().to_lowercase()).collect();
    for want in DEFAULT_EXTENSIONS {
        assert!(loaded.iter().any(|l| l == want), "{want} is not loaded:\n{m}");
    }
    assert!(php_notices(&m).is_empty() && !m.to_lowercase().contains("unable to load"), "{m}");
    eprintln!("php -v: {}", v.lines().next().unwrap_or_default());

    // Every page served below is kept for the notice check at the end.
    let seen: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);
    let ca = data.join("certs").join("ca.crt");
    let curl: &[&str] = &["curl.exe", "--ssl-no-revoke"];
    let get = |h: &str, p: &str| {
        let body = common::get_body(curl, &ca, h, https, p);
        for n in php_notices(&body) {
            seen.lock().unwrap().push((format!("https://{h}{p}"), n));
        }
        body
    };

    common::create_round(&c, &get).await;
    common::laravel_round(&c, &get).await;
    common::cli_tools_round(&c, &data, curl, &ca).await;
    common::wordpress_round(&c, &get).await;

    // The Composer global tools EnvKit installs (Settings → Tools), run on 8.6: the Laravel
    // installer and WP-CLI, through Composer on 8.6.
    let php_dir = data.join("services").join("php").join("8.6.0");
    let path = format!("{};{}", php_dir.display(), std::env::var("PATH").unwrap_or_default());
    for (id, args) in [("laravel", vec!["--version"]), ("wp", vec!["--info"])] {
        let r = c.call("composerGlobal.run", json!({ "id": id, "action": "install" })).await.unwrap_or_else(|e| panic!("install {id}: {}", e.message));
        let exe = home.join("composer-home").join("vendor").join("bin").join(format!("{id}.bat"));
        assert!(exe.is_file(), "{id}: {r}");
        let out = Command::new("cmd").arg("/c").arg(&exe).args(&args).env("PATH", &path).env("PHPRC", data.join("conf").join("php")).env("PHP_INI_SCAN_DIR", "").output().unwrap();
        let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        eprintln!("{id} {}: {}", args.join(" "), text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default());
        assert!(out.status.success(), "{id}: {text}\n{}: {}", exe.display(), std::fs::read_to_string(&exe).unwrap_or_default());
        for n in php_notices(&text) {
            seen.lock().unwrap().push((format!("{id} {}", args.join(" ")), n));
        }
    }

    // EnvKit's Composer on 8.6 (2.10.3 printed a deprecation notice into every run).
    let composer = data.join("tools").join("composer").join("composer.bat");
    let out = Command::new("cmd").arg("/c").arg(&composer).args(["show", "--platform"]).env("PATH", &path).env("PHPRC", data.join("conf").join("php")).env("PHP_INI_SCAN_DIR", "").output().unwrap();
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && text.contains("ext-mbstring"), "{text}");
    for n in php_notices(&text) {
        seen.lock().unwrap().push(("composer show --platform".into(), n));
    }

    let notices = seen.into_inner().unwrap();
    for (url, n) in &notices {
        eprintln!("NOTICE {url}: {n}");
    }
    assert!(notices.is_empty(), "PHP printed notices into pages: {notices:?}");
}
