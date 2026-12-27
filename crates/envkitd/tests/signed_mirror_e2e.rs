//! Env-Kit/envkit-releases#136: a mirrored Windows archive with a signed copy installs FROM the
//! signed copy, its programs and DLLs carry the signature, and the services start.
//!
//! Opt-in (needs signed archives, signed_mirror.rs): `ENVKIT_E2E_SIGNED_DIR` names
//! its `out` folder holding `nginx-1.30.7-signed.zip` and `php-8.5.13-signed.zip` (a rehearsal
//! signed with a throwaway certificate works as well as the Certum one: only the presence of the
//! signature is checked here, and Smart App Control itself can't run on a test box). The signed
//! copies are served from file:// through the ENVKIT_TEST_SIGNED_MIRROR hook, the originals are
//! never reachable (empty download cache, the hook's URL first).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use serde_json::json;

fn sha256(p: &Path) -> String {
    envkit_core::services::installer::sha256_file(p).unwrap()
}

fn entry(id: &str, version: &str, file: &Path) -> String {
    let a = envkit_core::services::installer::catalog().into_iter().find(|a| a.id == id && a.version == version && a.os == "windows").unwrap_or_else(|| panic!("{id} {version} is not in the catalog"));
    format!(
        "[[signed]]\nid = \"{id}\"\nversion = \"{version}\"\nos = \"windows\"\narch = \"x86_64\"\nsource_sha256 = \"{}\"\nurl = 'file://{}'\nsha256 = \"{}\"\n",
        a.sha256,
        file.display(),
        sha256(file)
    )
}

fn find(dir: &Path, name: &str) -> PathBuf {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)) {
                return p;
            }
        }
    }
    panic!("no {name} under {}", dir.display())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_copies_install_and_start() {
    let Some(out) = std::env::var_os("ENVKIT_E2E_SIGNED_DIR").map(PathBuf::from) else {
        eprintln!("ENVKIT_E2E_SIGNED_DIR not set: skipped");
        return;
    };
    let (nginx_zip, php_zip) = (out.join("nginx-1.30.7-signed.zip"), out.join("php-8.5.13-signed.zip"));
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, cache) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("dl-cache"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    let (http, https, fpm) = (common::free_port(), common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n")).unwrap();
    let signed = tmp.path().join("signed-mirror.toml");
    std::fs::write(&signed, format!("{}\n{}", entry("nginx", "1.30.7", &nginx_zip), entry("php", "8.5.13", &php_zip))).unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_SIGNED_MIRROR", &signed), ("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;

    for (id, version, zip) in [("nginx", "1.30.7", &nginx_zip), ("php", "8.5.13", &php_zip)] {
        let r = c.call("services.install", json!({ "id": id, "version": version })).await.unwrap_or_else(|e| panic!("install {id}: {}", e.message));
        assert_eq!(r["service"]["version"], version, "{r}");
        // The download cache keeps what was downloaded, under its sha256: the signed copy's.
        assert!(cache.join(sha256(zip)).is_file(), "{id}: the signed copy was not the one downloaded");
    }
    let svc = data.join("services");
    for (dir, file) in [("nginx", "nginx.exe"), ("php", "php.exe"), ("php", "php-cgi.exe"), ("php", "php_pdo_mysql.dll"), ("php", "php8.dll")] {
        let f = find(&svc.join(dir), file);
        assert_eq!(envkit_core::os::app_control::pe_has_signature(&f), Some(true), "{} carries no signature", f.display());
    }
    let left = envkit_core::os::app_control::unsigned_files(&svc);
    assert!(left.is_empty(), "unsigned files left: {left:?}");

    assert_eq!(c.call("services.start", json!({ "id": "php" })).await.unwrap_or_else(|e| panic!("start php: {}", e.message))["state"], "running");
    assert_eq!(c.call("services.start", json!({ "id": "nginx" })).await.unwrap_or_else(|e| panic!("start nginx: {}", e.message))["state"], "running");
    // php.exe with every extension the build ships: a signed DLL still loads.
    let php = find(&svc.join("php"), "php.exe");
    let o = std::process::Command::new(&php).args(["-n", "-d", &format!("extension_dir={}", php.parent().unwrap().join("ext").display()), "-d", "extension=pdo_mysql", "-d", "extension=mbstring", "-d", "extension=openssl", "-m"]).output().unwrap();
    let mods = String::from_utf8_lossy(&o.stdout).to_lowercase();
    assert!(mods.contains("pdo_mysql") && mods.contains("mbstring") && mods.contains("openssl"), "{mods}{}", String::from_utf8_lossy(&o.stderr));
    let _ = c.call("services.stop", json!({ "id": "nginx" })).await;
    let _ = c.call("services.stop", json!({ "id": "php" })).await;
    drop(daemon);
}
