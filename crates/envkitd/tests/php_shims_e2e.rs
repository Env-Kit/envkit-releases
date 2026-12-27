//! The `php` launchers in `<data>/bin` follow the default PHP (PHP
//! 8.5 made the default, but `php` in a new terminal still ran 8.4, because classic EnvKit's
//! `php.bat` there, first on PATH, was never rewritten). Through the real envkitd, with fake PHP
//! installs (envkit-testsvc playing php.exe / php-cgi.exe, nothing downloaded):
//! - a stale classic `php.bat` is rewritten at launch;
//! - Make default from the window (`php.setDefault`) and from MCP (`set_default_php`) rewrites
//!   `php.bat` and its Git Bash twin at once, and the launcher really runs the new version;
//! - `php84` / `php85` stay one command away, a launcher of a removed version goes, and the
//!   folder's other files (`envkit.cmd`) stay.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;

use serde_json::{json, Value};

const OLD: &str = "8.4.22";
const NEW: &str = "8.5.6";

/// `versions` of PHP installed (the first one active): php.exe and php-cgi.exe are envkit-testsvc.
fn fake_php_installs(data: &Path, versions: &[&str]) {
    let services = data.join("services");
    for v in versions {
        let dir = services.join("php").join(v);
        common::groupc_fake(&dir, "php");
        common::groupc_fake(&dir, "php-cgi");
    }
    let m = json!({ "php": { "version": versions[0], "path": services.join("php").join(versions[0]).to_string_lossy(), "installedAt": "2026-11-01T00:00:00.000Z" } });
    std::fs::write(services.join("manifest.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();
}

/// Classic EnvKit's launcher for one PHP (php-shims.ts renderWindowsPhpCliLauncher).
fn classic_bat(data: &Path, version: &str) -> String {
    let root = data.join("services").join("php").join(version);
    format!("@echo off\r\nset \"PHPRC={}\"\r\nset \"PHP_INI_SCAN_DIR=\"\r\n\"{}\" %*\r\n", root.join("php.ini").display(), root.join("php.exe").display())
}

/// What `php -v` through the launcher folder's `php.bat` prints (cmd, as a new terminal runs it).
fn run_bat(bin: &Path, name: &str) -> String {
    let out = std::process::Command::new("cmd.exe").arg("/d").arg("/c").arg(bin.join(format!("{name}.bat"))).arg("-v").output().unwrap();
    assert!(out.status.success(), "{name}.bat: {out:?}");
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn ran(out: &str, version: &str) -> bool {
    out.contains(&format!("\\php\\{version}\r\n")) || out.contains(&format!("\\php\\{version}\n"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn php_launchers_follow_the_default() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let fpm = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.php]\nport = {fpm}\n")).unwrap();
    common::auto_park_off(&data);
    fake_php_installs(&data, &[NEW, OLD]);

    // What classic EnvKit left: `php` = 8.4 (its last default), a php83 whose PHP is gone, and
    // the `envkit` command, which isn't a PHP launcher.
    let bin = data.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("php.bat"), classic_bat(&data, OLD)).unwrap();
    std::fs::write(bin.join("php"), "#!/bin/sh\nexec 'C:/old/8.4/php.exe' \"$@\"\n").unwrap();
    std::fs::write(bin.join("php83.bat"), classic_bat(&data, "8.3.9")).unwrap();
    std::fs::write(bin.join("envkit.cmd"), "@echo off\r\nrem keep\r\n").unwrap();

    let (_daemon, c) = common::spawn(&data, &home).await;
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), NEW);

    // Launch: the stale launchers follow the default the app already has (written right after the
    // daemon starts serving).
    let read = |n: &str| std::fs::read_to_string(bin.join(n)).unwrap_or_default();
    common::until("the launchers at launch", || bin.join("php84").is_file() && read("php").contains(&format!("/php/{NEW}/php.exe"))).await;
    assert!(ran(&run_bat(&bin, "php"), NEW), "php.bat after launch:\n{}", read("php.bat"));
    assert!(read("php").contains(&format!("/php/{NEW}/php.exe")), "Git Bash twin:\n{}", read("php"));
    assert!(!bin.join("php83.bat").exists(), "the launcher of a PHP that's gone is removed");
    assert_eq!(read("envkit.cmd"), "@echo off\r\nrem keep\r\n", "other files stay");
    assert!(ran(&run_bat(&bin, "php84"), OLD) && ran(&run_bat(&bin, "php85"), NEW));

    // Make default (the window's op): `php` runs 8.4 at once, without restarting EnvKit.
    c.call("php.setDefault", json!({ "version": OLD })).await.unwrap();
    assert_eq!(c.call("default_php", json!({})).await.unwrap(), OLD);
    let out = run_bat(&bin, "php");
    assert!(ran(&out, OLD), "php.bat after Make default {OLD}: {out}\n{}", read("php.bat"));
    // The php.ini `envkit php` gives the default PHP.
    let env = c.call("cli.phpEnv", json!({ "path": home })).await.unwrap();
    assert!(env["php"].as_str().unwrap().contains(OLD), "{env}");
    let ini = env["ini"].as_str().unwrap();
    assert!(out.lines().any(|l| l.trim_end() == format!("PHPRC={ini}")), "its php.ini ({ini}): {out}");
    assert!(read("php").contains(&format!("/php/{OLD}/php.exe")) && !read("php").contains(&format!("/php/{NEW}/")));

    // And back through the MCP tool.
    c.call("set_default_php", json!({ "version": NEW })).await.unwrap();
    assert!(ran(&run_bat(&bin, "php"), NEW), "php.bat after set_default_php {NEW}:\n{}", read("php.bat"));
    assert!(ran(&run_bat(&bin, "php84"), OLD), "php84 stays 8.4");

    // The launcher folder is on the PATH EnvKit writes, ahead of the PHP folder itself.
    let info: Value = c.call("env.info", json!({})).await.unwrap();
    let ids: Vec<&str> = info["candidates"].as_array().unwrap().iter().filter_map(|c| c["id"].as_str()).collect();
    let (shims, php) = (ids.iter().position(|i| *i == "php:shims"), ids.iter().position(|i| *i == "php:bin"));
    assert!(shims.is_some() && shims < php, "{info}");
}

/// A fresh data folder with PHP and no launcher folder yet gets one at launch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launchers_are_written_for_a_new_install() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    common::auto_park_off(&data);
    fake_php_installs(&data, &[OLD]);
    let (_daemon, _c) = common::spawn(&data, &home).await;
    let bin = data.join("bin");
    common::until("the launchers at launch", || bin.join("php84").is_file()).await;
    assert!(ran(&run_bat(&bin, "php"), OLD));
    assert!(bin.join("php").is_file() && bin.join("php84.bat").is_file());
}
