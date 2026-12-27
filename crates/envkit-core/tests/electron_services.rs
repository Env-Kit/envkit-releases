#![allow(clippy::unwrap_used, clippy::expect_used)]
//! services/manifest.json, the Electron app's record of the active version of each service
//! (src/bundled/registry.ts). The `box-main` fixture is a real one.

use std::path::{Path, PathBuf};

use envkit_core::services::installer;
use envkit_core::base::paths::DataDir;
use serde_json::Value;

fn fixture() -> PathBuf {
    std::env::var_os("ENVKIT_CORE_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
        .join("electron/box-main/services/manifest.json")
}

/// A data dir holding that fixture's manifest, with its paths pointed at this data dir and the
/// version folders of `made` created.
fn data_dir(made: &[(&str, &str)]) -> (tempfile::TempDir, DataDir) {
    let d = tempfile::tempdir().unwrap();
    let data = DataDir::new(d.path());
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(fixture()).unwrap()).unwrap();
    for (id, rec) in m.as_object_mut().unwrap() {
        let v = rec["version"].as_str().unwrap().to_string();
        rec["path"] = installer::install_dir(&data, id, &v).to_string_lossy().into();
    }
    std::fs::create_dir_all(installer::services_dir(&data)).unwrap();
    std::fs::write(installer::manifest_path(&data), serde_json::to_string_pretty(&m).unwrap()).unwrap();
    for (id, v) in made {
        std::fs::create_dir_all(installer::install_dir(&data, id, v)).unwrap();
    }
    (d, data)
}

#[test]
fn the_active_version_comes_from_electrons_manifest() {
    let (_d, data) = data_dir(&[("nginx", "1.28.0"), ("nginx", "1.26.2"), ("php", "8.5.6")]);
    assert_eq!(installer::active_version(&data, "nginx").as_deref(), Some("1.28.0"));
    assert_eq!(installer::active_dir(&data, "php"), Some(installer::install_dir(&data, "php", "8.5.6")));
    // A record whose folder is gone is not active (Electron's isInstalled checks the path).
    assert_eq!(installer::active_version(&data, "redis"), None);
    assert_eq!(installer::active_version(&data, "nope"), None);
    assert_eq!(installer::installed_versions(&data, "nginx"), ["1.26.2", "1.28.0"]);
}

#[test]
fn making_a_version_active_keeps_the_other_records() {
    let (_d, data) = data_dir(&[("nginx", "1.28.0"), ("nginx", "1.29.1")]);
    let before: Value = serde_json::from_str(&std::fs::read_to_string(installer::manifest_path(&data)).unwrap()).unwrap();
    installer::set_active(&data, "nginx", "1.29.1").unwrap();
    let after: Value = serde_json::from_str(&std::fs::read_to_string(installer::manifest_path(&data)).unwrap()).unwrap();
    let (b, a) = (before.as_object().unwrap(), after.as_object().unwrap());
    assert_eq!(b.keys().collect::<Vec<_>>(), a.keys().collect::<Vec<_>>(), "record order kept");
    for (id, rec) in b {
        if id != "nginx" {
            assert_eq!(&a[id], rec, "{id} untouched");
        }
    }
    let rec = &a["nginx"];
    assert_eq!(rec["version"], "1.29.1");
    assert_eq!(rec["path"].as_str().unwrap(), installer::install_dir(&data, "nginx", "1.29.1").to_string_lossy());
    let at = rec["installedAt"].as_str().unwrap();
    assert!(at.len() == 24 && at.ends_with('Z') && at.as_bytes()[10] == b'T', "{at}");
    // Nothing but version folders in the service folder: Electron lists each one as a version.
    let names: Vec<String> = std::fs::read_dir(installer::services_dir(&data).join("nginx")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| n.starts_with("1.")), "{names:?}");
}

#[test]
fn a_corrupt_manifest_is_set_aside_like_electron() {
    let d = tempfile::tempdir().unwrap();
    let data = DataDir::new(d.path());
    std::fs::create_dir_all(installer::services_dir(&data)).unwrap();
    std::fs::write(installer::manifest_path(&data), "{\"nginx\": {").unwrap();
    assert_eq!(installer::active_version(&data, "nginx"), None);
    assert!(installer::services_dir(&data).join("manifest.json.corrupt").exists());
}

#[cfg(unix)]
#[test]
fn an_earlier_rust_builds_link_is_read_then_replaced() {
    let d = tempfile::tempdir().unwrap();
    let data = DataDir::new(d.path());
    std::fs::create_dir_all(installer::install_dir(&data, "redis", "8.8.0")).unwrap();
    std::os::unix::fs::symlink("8.8.0", installer::services_dir(&data).join("redis/current")).unwrap();
    assert_eq!(installer::active_version(&data, "redis").as_deref(), Some("8.8.0"));
    installer::set_active(&data, "redis", "8.8.0").unwrap();
    assert!(std::fs::symlink_metadata(installer::services_dir(&data).join("redis/current")).is_err());
    assert_eq!(installer::active_version(&data, "redis").as_deref(), Some("8.8.0"));
}

#[test]
fn uninstalling_follows_electron() {
    let (_d, data) = data_dir(&[("nginx", "1.28.0"), ("nginx", "1.26.2"), ("php", "8.5.6")]);
    // An idle copy: removed, the active one stays active.
    assert_eq!(installer::uninstall(&data, "nginx", Some("1.26.2")).unwrap().version.as_deref(), Some("1.26.2"));
    assert_eq!(installer::active_version(&data, "nginx").as_deref(), Some("1.28.0"));
    assert!(!installer::install_dir(&data, "nginx", "1.26.2").exists());
    // The active one with another left: that one is adopted.
    std::fs::create_dir_all(installer::install_dir(&data, "nginx", "1.29.1")).unwrap();
    installer::uninstall(&data, "nginx", Some("1.28.0")).unwrap();
    assert_eq!(installer::active_version(&data, "nginx").as_deref(), Some("1.29.1"));
    // No version named: the active one (here the last one left), so folder and record go; other
    // records are kept.
    installer::uninstall(&data, "nginx", None).unwrap();
    assert!(!installer::services_dir(&data).join("nginx").exists());
    let m: Value = serde_json::from_str(&std::fs::read_to_string(installer::manifest_path(&data)).unwrap()).unwrap();
    assert!(m.get("nginx").is_none() && m.get("php").is_some() && m.get("redis").is_some(), "{m}");
    // Not installed: an error, not a silent no-op (installer.rs: "nothing left"); so is a named
    // version that isn't there.
    assert_eq!(installer::uninstall(&data, "nginx", None).unwrap_err(), "nginx is not installed");
    assert!(installer::uninstall(&data, "php", Some("7.0.0")).is_err());
}
