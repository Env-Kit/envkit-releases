//! End to end on macOS and Windows: the real envkitd with a throwaway data dir and HOME installs
//! PHP from EnvKit's mirror, then exercises PHP → Extensions beyond the toggles: the PECL list,
//! `install_php_extension` (PECL, ionCube, SourceGuardian) with its refusals and its error paths
//! (a wrong checksum and a failed download leave the install untouched), and `refresh_php_build`
//! on a build marked out of date. Free high ports, no hosts file, nothing left running.
//!
//! What runs where, as in the Electron app:
//! - macOS (arm64): PECL and ionCube are refused with the Electron app's messages; the
//!   SourceGuardian loader is downloaded from the mirror and loads into the mirror PHP; a PHP
//!   whose `ext/` is gone reports `legacyBuild` and is refreshed in place.
//! - Windows (x64): the same, plus a real PECL install (redis, from
//!   downloads.php.net) and the ionCube loader, which must come before every other
//!   zend_extension. `legacyBuild` is never true there; the refresh swaps `ext\` only (the
//!   PHP zip has no `bin\`).
//!
//! Needs network (PHP ~90 MB, the loaders ~1–4 MB; set ENVKIT_DOWNLOAD_CACHE to keep them).
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

/// `php -c <ini> -m` with no scan dir: the module names, lowercase, and the whole output.
fn php_m(cli: &Path, ini: &Path) -> (Vec<String>, String) {
    let out = Command::new(cli).arg("-c").arg(ini).arg("-m").env("PHP_INI_SCAN_DIR", "").output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let all = format!("{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    (stdout.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect(), all)
}

/// The files in a folder, sorted (to prove a failed install changed nothing).
fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn php_state(st: &Value) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == "php").unwrap()["state"].clone()
}

fn sg_archive() -> &'static str {
    if cfg!(windows) {
        "sourceguardian-loaders-17.0.0-windows-x86_64.zip"
    } else {
        "sourceguardian-loaders-17.0.0-macosx-arm64.zip"
    }
}

/// A loader catalog that replaces the built-in one (ENVKIT_TEST_LOADER_CATALOG).
fn loader_catalog(url: &str, sha: &str) -> String {
    format!(
        "[[loader]]\nkind = \"sourceguardian\"\nname = \"{}\"\nos = \"{}\"\narch = \"{}\"\nversion = \"17.0.0\"\nsha256 = \"{sha}\"\nmirror = '{url}'\nurls = []\n",
        sg_archive(),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installs_php_extensions_and_refreshes_the_php_build() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let (http, https, fpm) = (common::free_port(), common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n")).unwrap();
    let catalog = tmp.path().join("loader-catalog.toml");
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_LOADER_CATALOG", &catalog)]).await;

    let r = c.call("services.install", json!({ "id": "php" })).await.unwrap_or_else(|e| panic!("install php: {e:?}"));
    let ver = r["service"]["version"].as_str().unwrap().to_string();
    let mm = ver.split('.').take(2).collect::<Vec<_>>().join(".");
    // The version folder, or the archive's top folder inside it when the install kept it
    // (the macOS tarball's `._` entry stops the flattening).
    let vdir = data.join("services").join("php").join(&ver);
    let probe = if cfg!(windows) { "php.exe" } else { "bin/php" };
    let root = if vdir.join(probe).is_file() {
        vdir.clone()
    } else {
        std::fs::read_dir(&vdir).unwrap().flatten().map(|e| e.path()).find(|p| p.join(probe).is_file()).unwrap_or_else(|| panic!("no PHP under {}", vdir.display()))
    };
    let ext = root.join("ext");
    let cli: PathBuf = if cfg!(windows) { root.join("php.exe") } else { root.join("bin").join("php") };
    assert!(cli.is_file(), "{}", cli.display());
    assert_eq!(c.call("services.start", json!({ "id": "php" })).await.unwrap()["state"], "running");
    let ini = data.join("conf").join("php").join("php.ini");
    assert!(ini.is_file());

    // The Extensions tab: a current build, nothing linked in.
    let exts = c.call("php.extensions", json!({})).await.unwrap();
    assert_eq!((exts["legacyBuild"].clone(), exts["externalPath"].clone()), (json!(false), Value::Null), "{exts}");

    // The PECL list: on Windows the packages with the PHP build, ionCube and SourceGuardian; on
    // macOS only the SourceGuardian row.
    let pecl = c.call("php.peclInstallable", json!({})).await.unwrap();
    assert_eq!(pecl["version"], ver.as_str(), "{pecl}");
    let rows = pecl["packages"].as_array().unwrap();
    let sg_row = |p: &Value| p["packages"].as_array().unwrap().iter().find(|r| r["peclName"] == "sourceguardian").unwrap().clone();
    assert_eq!(sg_row(&pecl)["dllPresent"], false, "{pecl}");
    if cfg!(windows) {
        assert_eq!(pecl["build"]["majorMinor"], mm.as_str(), "{pecl}");
        assert_eq!(pecl["build"]["threadSafe"], false, "{pecl}");
        for n in ["redis", "xdebug", "oci8", "ioncube", "sourceguardian"] {
            assert!(rows.iter().any(|r| r["peclName"] == n), "{n}: {pecl}");
        }
    } else {
        assert!(pecl.get("build").is_none() && rows.len() == 1, "{pecl}");
        assert!(sg_row(&pecl).get("unavailable").is_none(), "{pecl}");
    }
    assert_eq!(c.call("php.peclInstallable", json!({ "version": "5.6.40" })).await.unwrap(), Value::Null);

    // Refusals and error paths: none of them touches ext/ or php.ini.
    let (ini_before, ext_before) = (std::fs::read(&ini).unwrap(), listing(&ext));
    let untouched = |what: &str| {
        assert_eq!(std::fs::read(&ini).unwrap(), ini_before, "{what}: php.ini changed");
        assert_eq!(listing(&ext), ext_before, "{what}: ext/ changed");
    };
    let err = |r: Result<Value, envkitd::client::RpcError>| r.map(|v| panic!("expected an error, got {v}")).unwrap_err().message;
    let unknown = err(c.call("install_php_extension", json!({ "name": "no_such_ext" })).await);
    if cfg!(windows) {
        assert_eq!(unknown, "Unknown PECL package: no_such_ext");
    } else {
        // Electron checks the platform first: every PECL name gets the same answer.
        assert!(unknown.starts_with("PECL downloads are Windows-only."), "{unknown}");
        let redis = err(c.call("install_php_extension", json!({ "name": "redis" })).await);
        assert_eq!(redis, envkit_core::services::pecl::PECL_WINDOWS_ONLY);
        let ion = err(c.call("install_php_extension", json!({ "name": "ioncube" })).await);
        assert_eq!(ion, envkit_core::services::ioncube::IONCUBE_WINDOWS_ONLY);
    }
    untouched("unknown / refused");
    let missing = err(c.call("install_php_extension", json!({ "name": "sourceguardian", "version": "5.6.40" })).await);
    assert_eq!(missing, "PHP 5.6.40 is not installed");
    let off = err(c.call("set_php_extension", json!({ "name": "sourceguardian", "enabled": true })).await);
    assert_eq!(off, "SourceGuardian loader is not installed yet.");

    // A wrong checksum (the bytes come from a file:// URL) and a download that fails.
    let fake = tmp.path().join("fake-loaders.zip");
    std::fs::write(&fake, b"PK\x03\x04 not the real archive").unwrap();
    std::fs::write(&catalog, loader_catalog(&format!("file://{}", fake.display()), &"0".repeat(64))).unwrap();
    let mismatch = err(c.call("install_php_extension", json!({ "name": "sourceguardian" })).await);
    assert!(mismatch.contains("checksum mismatch"), "{mismatch}");
    untouched("checksum mismatch");
    std::fs::write(&catalog, loader_catalog(&format!("file://{}", tmp.path().join("gone.zip").display()), &"0".repeat(64))).unwrap();
    let failed = err(c.call("install_php_extension", json!({ "name": "sourceguardian" })).await);
    assert!(failed.contains("could not download") && failed.contains("gone.zip"), "{failed}");
    untouched("failed download");
    assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "running");
    std::fs::remove_file(&catalog).unwrap();

    // Customise php.ini: a value and an add-on turned on. Both must survive the refresh.
    c.call("php.saveSettings", json!({ "patch": { "memory_limit": "333M" } })).await.unwrap();
    let list = c.call("php.extensions", json!({})).await.unwrap();
    let addon = ["apcu", "igbinary", "ds", "sockets", "calendar", "bcmath", "pcov", "bz2", "gettext", "gmp", "exif"]
        .into_iter()
        .find(|n| list["extensions"].as_array().unwrap().iter().any(|e| e["name"] == *n && e["builtin"] == false && e["enabled"] == false))
        .unwrap_or_else(|| panic!("no add-on that is off: {list}"))
        .to_string();
    c.call("set_php_extension", json!({ "name": addon, "enabled": true })).await.unwrap();
    assert!(php_m(&cli, &ini).0.contains(&addon));

    // An install from before the ext/ add-ons (macOS): ext/ gone → legacyBuild, the loader is
    // refused with the Electron app's reason. Windows never reports it.
    let parked = tmp.path().join("parked-ext");
    if cfg!(target_os = "macos") {
        std::fs::rename(&ext, &parked).unwrap();
        let exts = c.call("php_extensions", json!({})).await.unwrap();
        assert_eq!(exts["legacyBuild"], true, "{exts}");
        assert_eq!(sg_row(&c.call("php.peclInstallable", json!({})).await.unwrap())["unavailable"], json!({ "reason": "legacyBuild" }));
        let legacy = err(c.call("install_php_extension", json!({ "name": "sourceguardian" })).await);
        assert_eq!(legacy, "This PHP build cannot load the SourceGuardian loader. Update the PHP build from its Extensions tab first.");
    }

    // The refresh: bin/ + ext/ from the mirror again (checksum checked), php.ini and its choices
    // kept, PHP running again because it ran.
    let refreshed = c.call("refresh_php_build", json!({})).await.unwrap_or_else(|e| panic!("refresh: {e:?}"));
    assert_eq!(refreshed["legacyBuild"], false, "{refreshed}");
    assert!(ext.is_dir() && cli.is_file());
    assert_eq!(listing(&ext), ext_before, "ext/ is the archive's again");
    let text = std::fs::read_to_string(&ini).unwrap();
    assert!(text.contains("memory_limit = 333M"), "{text}");
    assert!(text.lines().any(|l| l.trim() == format!("extension = {addon}")), "{text}");
    assert!(refreshed["extensions"].as_array().unwrap().iter().any(|e| e["name"] == addon.as_str() && e["enabled"] == true), "{refreshed}");
    let (mods, out) = php_m(&cli, &ini);
    assert!(mods.contains(&addon) && !out.to_lowercase().contains("warning"), "{out}");
    assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "running");
    assert!(err(c.call("refresh_php_build", json!({ "version": "5.6.40" })).await).contains("5.6.40"));
    let leftovers: Vec<String> = listing(&data.join("services").join("php")).into_iter().filter(|n| n.starts_with('.')).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // SourceGuardian for real: the mirrored archive, the loader for this PHP in ext/, one
    // absolute `extension=` line, PHP lists it and the default PHP restarted.
    let platform = if cfg!(windows) { "win" } else { "dar" };
    let loader = format!("ixed.{mm}.{platform}");
    let name = c.call("install_php_extension", json!({ "name": "sourceguardian" })).await.unwrap_or_else(|e| panic!("sourceguardian: {e:?}"));
    assert_eq!(name, loader.as_str());
    assert!(ext.join(&loader).is_file());
    let text = std::fs::read_to_string(&ini).unwrap();
    let want = format!("extension=\"{}/{loader}\"", ext.to_string_lossy().replace('\\', "/"));
    assert_eq!(text.lines().filter(|l| l.contains(&loader)).collect::<Vec<_>>(), [want.as_str()], "{text}");
    assert!(php_m(&cli, &ini).0.contains(&"sourceguardian".to_string()));
    assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "running");
    let row = sg_row(&c.call("php.peclInstallable", json!({})).await.unwrap());
    assert_eq!((row["dllPresent"].clone(), row["enabled"].clone()), (json!(true), json!(true)), "{row}");
    for on in [false, true] {
        c.call("set_php_extension", json!({ "name": "sourceguardian", "enabled": on })).await.unwrap();
        assert_eq!(php_m(&cli, &ini).0.contains(&"sourceguardian".to_string()), on, "sourceguardian enabled={on}");
        assert_eq!(sg_row(&c.call("php.peclInstallable", json!({})).await.unwrap())["enabled"], on);
    }
    // A second install reuses the file and keeps one line. The app's op (Extensions tab → Install)
    // answers {name, extensions, pecl} (Electron's installPhpPeclExtension + both lists).
    let r = c.call("php.installPecl", json!({ "name": "sourceguardian", "version": ver })).await.unwrap_or_else(|e| panic!("php.installPecl: {e:?}"));
    assert_eq!(r["name"], loader.as_str(), "{r}");
    assert_eq!(r["extensions"], c.call("php.extensions", json!({ "version": ver })).await.unwrap(), "{r}");
    assert_eq!(r["pecl"], c.call("php.peclInstallable", json!({ "version": ver })).await.unwrap(), "{r}");
    assert_eq!(std::fs::read_to_string(&ini).unwrap().matches(&loader).count(), 1);
    assert_eq!(c.call("php.installPecl", json!({ "name": "sourceguardian", "version": "5.6.40" })).await.unwrap_err().message, "PHP 5.6.40 is not installed");
    if !cfg!(windows) {
        assert_eq!(c.call("php.installPecl", json!({ "name": "apcu" })).await.unwrap_err().message, envkit_core::services::pecl::PECL_WINDOWS_ONLY);
    }

    // Windows only: a real PECL build and the ionCube loader.
    #[cfg(windows)]
    {
        // redis from downloads.php.net (NTS, x64, the PHP's toolset): php_redis.dll in ext\,
        // `extension = redis` in the managed block, PHP lists it; off and on again.
        let r = c.call("install_php_extension", json!({ "name": "redis" })).await.unwrap_or_else(|e| panic!("redis: {e:?}"));
        assert_eq!(r, "redis");
        assert!(ext.join("php_redis.dll").is_file());
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(text.lines().any(|l| l.trim() == "extension = redis"), "{text}");
        assert!(php_m(&cli, &ini).0.contains(&"redis".to_string()));
        common::mcp_php_round(&c, "redis", None).await;
        let row = c.call("php.peclInstallable", json!({})).await.unwrap()["packages"].as_array().unwrap().iter().find(|r| r["peclName"] == "redis").unwrap().clone();
        assert_eq!((row["dllPresent"].clone(), row["enabled"].clone()), (json!(true), json!(true)), "{row}");
        // The app's op with a second real PECL build (apcu, small): php_apcu.dll in ext\, on in the
        // managed block, loaded, and the answer carries both lists with it.
        let r = c.call("php.installPecl", json!({ "name": "APCu", "version": ver })).await.unwrap_or_else(|e| panic!("apcu: {e:?}"));
        assert_eq!(r["name"], "apcu", "{r}");
        assert!(ext.join("php_apcu.dll").is_file());
        assert!(r["extensions"]["extensions"].as_array().unwrap().iter().any(|e| e["name"] == "apcu" && e["enabled"] == true), "{r}");
        let row = r["pecl"]["packages"].as_array().unwrap().iter().find(|p| p["peclName"] == "apcu").unwrap().clone();
        assert_eq!((row["dllPresent"].clone(), row["enabled"].clone()), (json!(true), json!(true)), "{row}");
        assert!(php_m(&cli, &ini).0.contains(&"apcu".to_string()));
        assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "running");

        // ionCube: the loader for this minor, its zend_extension line above the managed block
        // and every other zend_extension (OPcache), PHP lists it, and it toggles.
        let dll = format!("ioncube_loader_win_{mm}.dll");
        let r = c.call("install_php_extension", json!({ "name": "ioncube" })).await.unwrap_or_else(|e| panic!("ioncube: {e:?}"));
        assert_eq!(r, dll.as_str());
        let text = std::fs::read_to_string(&ini).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let ion = lines.iter().position(|l| l.trim_start().starts_with("zend_extension") && l.contains(&dll)).unwrap_or_else(|| panic!("{text}"));
        let first_zend = lines.iter().position(|l| l.trim_start().starts_with("zend_extension")).unwrap();
        let begin = lines.iter().position(|l| *l == envkit_core::services::php_ini::EXT_BEGIN).unwrap();
        assert!(ion == first_zend && ion < begin, "{text}");
        assert!(php_m(&cli, &ini).1.to_lowercase().contains("ioncube"), "ionCube loaded");
        c.call("set_php_extension", json!({ "name": "ioncube", "enabled": false })).await.unwrap();
        assert!(!php_m(&cli, &ini).1.to_lowercase().contains("ioncube"));
        c.call("set_php_extension", json!({ "name": "ioncube", "enabled": true })).await.unwrap();
        assert!(php_m(&cli, &ini).1.to_lowercase().contains("ioncube"));
        assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "running");
    }

    // The refresh again with the loader installed: ext/ is replaced whole, but the loader EnvKit put
    // there (named in php.ini) comes back with it, so PHP never loads a file that is gone.
    c.call("set_php_extension", json!({ "name": "sourceguardian", "enabled": false })).await.unwrap();
    c.call("php.refreshBuild", json!({})).await.unwrap();
    assert!(ext.join(&loader).exists(), "the loader survives the refresh");
    assert_eq!(php_state(&c.call("status", json!({})).await.unwrap()), "running");
    c.call("set_php_extension", json!({ "name": "sourceguardian", "enabled": true })).await.unwrap();
    assert!(php_m(&cli, &ini).0.contains(&"sourceguardian".to_string()));

    assert_eq!(c.call("services.stop", json!({ "id": "php" })).await.unwrap()["state"], "stopped");
    drop(c);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&parked);
}
