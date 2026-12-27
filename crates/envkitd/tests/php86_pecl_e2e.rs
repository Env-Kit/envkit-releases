//! PHP 8.6 with every PECL extension EnvKit builds for it, through the app's own operations:
//! install PHP 8.6.0, then `install_php_extension` for each `[[build]]` (EnvKit's hosted zips,
//! sha256-checked), all of them on at once, PHP running, a page through nginx that uses them.
//!
//! The zips are the release candidates, not yet on the mirror: `ENVKIT_E2E_PECL86_DIR` names the
//! folder holding them and `index.json` (scripts' packaging output). The hosted-build catalog is
//! replaced (ENVKIT_TEST_PECL_BUILDS) by one pointing at those files with their real sha256.
//! Skipped when the variable is unset. `ENVKIT_E2E_ORACLE_DIR` (an Instant Client folder) is put
//! on PATH so oci8/pdo_oci can load, as on a machine that has the client installed.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn php_8_6_installs_and_runs_every_hosted_pecl_build() {
    let Some(dir) = std::env::var_os("ENVKIT_E2E_PECL86_DIR").map(PathBuf::from) else {
        eprintln!("ENVKIT_E2E_PECL86_DIR unset: skipped");
        return;
    };
    let index: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(dir.join("index.json")).unwrap()).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let (http, https, fpm) = (common::free_port(), common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n")).unwrap();

    // The hosted builds, pointing at the local zips.
    let mut toml = String::new();
    for b in &index {
        let name = b["name"].as_str().unwrap();
        let file = dir.join(name);
        assert!(file.is_file(), "{}", file.display());
        toml.push_str(&format!(
            "[[build]]\npecl = \"{}\"\nphp = \"8.6\"\ntoolset = \"vs18\"\nversion = \"{}\"\nname = \"{name}\"\nsha256 = \"{}\"\nmirror = 'file://{}'\n\n",
            b["pecl"].as_str().unwrap(),
            b["version"].as_str().unwrap(),
            b["sha256"].as_str().unwrap(),
            file.display()
        ));
    }
    let catalog = tmp.path().join("pecl-builds.toml");
    std::fs::write(&catalog, toml).unwrap();
    let mut path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(oracle) = std::env::var_os("ENVKIT_E2E_ORACLE_DIR") {
        let mut p = oracle;
        p.push(";");
        p.push(&path);
        path = p;
    }
    let path = PathBuf::from(path);
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_PECL_BUILDS", &catalog), ("PATH", &path)]).await;

    // PHP 8.6.0 (offered, not the default) and nginx.
    let r = c.call("services.install", json!({ "id": "php", "version": "8.6.0" })).await.unwrap_or_else(|e| panic!("install php 8.6.0: {e:?}"));
    assert_eq!(r["service"]["version"], "8.6.0", "{r}");
    c.call("services.install", json!({ "id": "nginx" })).await.unwrap();
    let root = data.join("services").join("php").join("8.6.0");
    let cli = root.join("php.exe");
    assert!(cli.is_file(), "{}", cli.display());
    let ini = data.join("conf").join("php").join("php.ini");

    let pecl = c.call("php.peclInstallable", json!({ "version": "8.6.0" })).await.unwrap();
    assert_eq!(pecl["build"]["majorMinor"], "8.6", "{pecl}");
    assert_eq!(pecl["build"]["vs"], "vs18", "{pecl}");
    assert_eq!(pecl["build"]["zendModuleApi"], "20261112", "{pecl}");

    // Every hosted build, installed and turned on by the app.
    let mut modules = vec![];
    for b in &index {
        let name = b["pecl"].as_str().unwrap();
        let r = c.call("install_php_extension", json!({ "name": name, "version": "8.6.0" })).await.unwrap_or_else(|e| panic!("install {name}: {}", e.message));
        eprintln!("installed {name}: {}", serde_json::to_string(&r).unwrap().chars().take(160).collect::<String>());
        let module = if name == "oci8" { "oci8".to_string() } else { name.to_string() };
        modules.push(module);
    }

    // All on at once: php -m with the managed php.ini lists every one and prints no warning.
    let out = Command::new(&cli).arg("-c").arg(&ini).arg("-m").env("PHP_INI_SCAN_DIR", "").env("PATH", &path).output().unwrap();
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let listed: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim().to_lowercase()).collect();
    for m in &modules {
        let want = if m == "xdebug" { "xdebug".to_string() } else { m.clone() };
        assert!(listed.iter().any(|l| l == &want), "{m} is not loaded:\n{text}");
    }
    let lower = text.to_lowercase();
    assert!(!lower.contains("warning") && !lower.contains("unable to load") && !lower.contains("error"), "{text}");

    // A site through nginx and php-cgi using them.
    let site_dir = tmp.path().join("Sites").join("ext86");
    std::fs::create_dir_all(&site_dir).unwrap();
    std::fs::write(
        site_dir.join("index.php"),
        r#"<?php
$m = array_map('strtolower', get_loaded_extensions());
$checks = [
  'igbinary' => igbinary_unserialize(igbinary_serialize(['a' => 1])) === ['a' => 1],
  'msgpack' => msgpack_unpack(msgpack_pack([1, 2])) === [1, 2],
  'apcu' => function_exists('apcu_enabled'),
  'yaml' => yaml_parse("a: 1") === ['a' => 1],
  'zstd' => zstd_uncompress(zstd_compress('envkit')) === 'envkit',
  'ds' => (new Ds\Seq([1, 2]))->count() === 2,
  'protobuf' => (new Google\Protobuf\Value())->setStringValue('x')->getStringValue() === 'x',
  'imagick' => count(Imagick::queryFormats('PNG')) === 1,
  'mailparse' => function_exists('mailparse_msg_create'),
  'xlswriter' => class_exists('Vtiful\Kernel\Excel'),
  'grpc' => class_exists('Grpc\Channel'),
];
echo PHP_VERSION, ' ', count($m), ' ', json_encode($checks), "\n", implode(',', $m);
"#,
    )
    .unwrap();
    let site = c.call("sites.add", json!({ "name": "ext86", "root": site_dir })).await.unwrap();
    assert!(site["url"].as_str().unwrap().contains("ext86.test"), "{site}");
    for id in ["php", "nginx"] {
        assert_eq!(c.call("services.start", json!({ "id": id })).await.unwrap()["state"], "running", "{id}");
    }
    let body = Command::new("curl.exe").args(["-sS", "--max-time", "20", "--resolve", &format!("ext86.test:{http}:127.0.0.1"), &format!("http://ext86.test:{http}/")]).output().unwrap();
    let page = String::from_utf8_lossy(&body.stdout).to_string();
    assert!(page.starts_with("8.6.0 "), "{page}");
    let first = page.lines().next().unwrap_or_default();
    assert!(!first.contains("false"), "a check failed: {first}");
    let loaded: Vec<&str> = page.lines().nth(1).unwrap_or_default().split(',').collect();
    for m in &modules {
        assert!(loaded.contains(&m.as_str()), "{m} is not loaded in php-cgi: {page}");
    }
    eprintln!("page: {first}");
}

/// A PHP that can't start on this PC (8.6 next to a Visual C++ runtime older than 14.50) is
/// installed but never made the default, through install and through Make default; once the
/// runtime is right it can be. Opt-in: ENVKIT_TEST_PHP86_DIR (an unpacked php-8.6.0 zip) and
/// ENVKIT_TEST_OLD_VCRUNTIME (a vcruntime140.dll older than 14.50).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn php_8_6_on_an_old_runtime_is_never_made_the_default() {
    let (Some(php86), Some(old)) = (std::env::var_os("ENVKIT_TEST_PHP86_DIR").map(PathBuf::from), std::env::var_os("ENVKIT_TEST_OLD_VCRUNTIME").map(PathBuf::from)) else {
        eprintln!("ENVKIT_TEST_PHP86_DIR / ENVKIT_TEST_OLD_VCRUNTIME unset: skipped");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let fpm = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.php]\nport = {fpm}\n")).unwrap();
    let (_daemon, c) = common::spawn_env(&data, &home, &[]).await;
    let r = c.call("services.install", json!({ "id": "php" })).await.unwrap();
    let default = r["service"]["version"].as_str().unwrap().to_string();
    assert!(default.starts_with("8.5."), "{r}");
    // The MCP tool: `php 8` is the default line (8.5), not 8.6.0 (installer::pick_requested).
    c.call("install_service", json!({ "id": "php", "version": "8" })).await.unwrap();
    assert!(!data.join("services").join("php").join("8.6.0").exists(), "php 8 must not install 8.6.0");
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), default.as_str());
    // 8.6.0 already unpacked (the install then skips the download) next to an old runtime.
    let dir = data.join("services").join("php").join("8.6.0");
    copy_dir(&php86, &dir);
    std::fs::copy(&old, dir.join("vcruntime140.dll")).unwrap();
    let err = c.call("services.install", json!({ "id": "php", "version": "8.6.0" })).await.unwrap_err().message;
    assert!(err.contains("Visual C++ runtime 14.50 or newer") && err.contains("aka.ms/vc14"), "{err}");
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), default.as_str(), "the default stays");
    let err = c.call("php.setDefault", json!({ "version": "8.6.0" })).await.unwrap_err().message;
    assert!(err.contains("Visual C++ runtime 14.50 or newer"), "{err}");
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), default.as_str());
    // With the system's runtime it starts, and Make default works.
    std::fs::remove_file(dir.join("vcruntime140.dll")).unwrap();
    c.call("php.setDefault", json!({ "version": "8.6.0" })).await.unwrap();
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), "8.6.0");
    // Back to 8.5 (it starts, and runs), then 8.6.0 breaks again and 8.5 is uninstalled: 8.6.0
    // must not take over as the default; with no other PHP that starts, none is the default.
    c.call("php.setDefault", json!({ "version": default })).await.unwrap();
    c.call("services.start", json!({ "id": "php" })).await.unwrap();
    assert!(php_state(&c, "running").await, "PHP {default} runs");
    std::fs::copy(&old, dir.join("vcruntime140.dll")).unwrap();
    let st = c.call("services.uninstall", json!({ "id": "php", "version": default })).await.unwrap();
    let w = st["warning"].as_str().unwrap_or_default();
    assert!(w.contains("No installed PHP can start") && w.contains("Visual C++ runtime 14.50"), "{st}");
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), Value::Null, "a PHP that can't start never takes over");
    assert!(c.call("php_versions", json!({})).await.unwrap().as_array().is_some_and(|a| a.is_empty()), "no PHP runs");
    // The no-default state is told, not a missing binary: the PHP card, Start, a version's
    // Start, and `uninstall php` with no version.
    let status = c.call("status", json!({})).await.unwrap();
    let card = status["services"].as_array().unwrap().iter().find(|s| s["id"] == "php").cloned().unwrap();
    assert!(card["noDefault"] == true && card["installed"] == true && card["reason"].as_str().unwrap_or_default().contains("No PHP is the default"), "{card}");
    for (op, args) in [("services.start", json!({ "id": "php" })), ("php.startVersion", json!({ "version": "8.6.0" }))] {
        let e = c.call(op, args).await.unwrap_err().message;
        assert!(e.contains("No PHP is the default") && e.contains("8.6.0") && e.contains("Make default"), "{op}: {e}");
        // Pressing Start again shows why the check failed, not only the state.
        assert!(e.contains("Last check:") && e.contains("Visual C++ runtime 14.50"), "{op}: {e}");
    }
    let e = c.call("services.uninstall", json!({ "id": "php" })).await.unwrap_err().message;
    assert!(e.contains("No PHP is the default") && e.contains("envkit uninstall php <version>"), "{e}");
    assert!(dir.is_dir(), "nothing removed");
    let e = c.call("services.updatePhpPatch", json!({ "from": "8.6.0", "to": "8.6.1" })).await.unwrap_err().message;
    assert!(e.contains("No PHP is the default") && e.contains("Then update PHP 8.6.0") && !e.contains("not installed"), "{e}");
    // The runtime fixed, Make default leaves the state and starts PHP again (EnvKit stopped it).
    std::fs::remove_file(dir.join("vcruntime140.dll")).unwrap();
    c.call("php.setDefault", json!({ "version": "8.6.0" })).await.unwrap();
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), "8.6.0");
    assert!(php_state(&c, "running").await, "PHP 8.6.0 runs again");
    let _ = c.call("services.stop", json!({ "id": "php" })).await;
}

/// Polls the `php` service's state for up to 20 s.
async fn php_state(c: &envkitd::client::Client, want: &str) -> bool {
    for _ in 0..40 {
        let st = c.call("status", json!({})).await.unwrap();
        if st["services"].as_array().unwrap().iter().any(|s| s["id"] == "php" && s["state"] == want) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    false
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}
