//! Windows: a data folder outside the user's profile is private to its user once the daemon runs
//! on it.
//!
//! `C:\ProgramData\envkit` (the classic installer's default) inherits "Users: read, create files"
//! from `C:\ProgramData`: every local account could read `certs\ca.key`, `mcp.json`, the MySQL
//! root password in `config.toml`, and add programs under `services\`. The test builds that
//! situation in a folder of its own (`Users:(OI)(CI)RX` granted on it, as ProgramData hands it
//! down) and starts envkitd on it with a profile that is elsewhere.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::path::{Path, PathBuf};

use envkit_platform::acl;
use serde_json::json;

fn every_item(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                stack.push(p.clone());
            }
            out.push(p);
        }
    }
    out
}

/// The first item someone other than this user, SYSTEM and Administrators can open.
fn open_item(root: &Path, me: &str) -> Option<String> {
    for p in every_item(root) {
        // A file that went away since the listing (a temp file) is not one anybody reads.
        let Ok(sec) = acl::read_security(&p) else { continue };
        let others = acl::others_with_access(&sec, me);
        if !others.is_empty() {
            return Some(format!("{}: {others:?}", p.display()));
        }
    }
    None
}

#[tokio::test]
async fn the_daemon_makes_its_data_folder_private() {
    let t = match std::env::var_os("ENVKIT_ACL_SCRATCH").filter(|v| !v.is_empty()) {
        Some(d) => {
            std::fs::create_dir_all(&d).unwrap();
            tempfile::tempdir_in(d).unwrap()
        }
        None => tempfile::tempdir().unwrap(),
    };
    let (data, home) = (t.path().join("envkit"), t.path().join("home"));
    for d in [data.join("certs"), data.join("services").join("nginx"), home.clone()] {
        std::fs::create_dir_all(d).unwrap();
    }
    // What an earlier run left: a CA key and a service binary, written while the folder was open.
    std::fs::write(data.join("certs").join("ca.key.old"), "key").unwrap();
    std::fs::write(data.join("services").join("nginx").join("nginx.exe"), "MZ").unwrap();
    let granted = std::process::Command::new("icacls").arg(&data).args(["/grant", "*S-1-5-32-545:(OI)(CI)RX"]).output().unwrap();
    assert!(granted.status.success(), "{}", String::from_utf8_lossy(&granted.stdout));
    let me = acl::current_user_sid().unwrap();
    assert!(open_item(&data, &me).is_some(), "the folder starts out readable by Users");

    // The profile is `home`, so `data` is outside it (as C:\ProgramData\envkit is).
    let (_daemon, c) = common::spawn_env(&data, &home, &[("USERPROFILE", &home)]).await;
    common::until("the data folder is private", || {
        let top = acl::read_security(&data).unwrap();
        top.protected && open_item(&data, &me).is_none()
    })
    .await;
    // What the daemon writes from here on is private too: a new site's files, the CA, a config change.
    c.call("general.setTld", json!({ "tld": "test" })).await.unwrap();
    std::fs::write(data.join("services").join("nginx").join("later.txt"), "x").unwrap();
    assert_eq!(open_item(&data, &me), None);
    // The user still owns and uses it.
    assert!(acl::read_security(&data).unwrap().aces.iter().any(|a| a.allow && a.sid == me && a.mask & 0x1f01ff == 0x1f01ff));

    // The doctor says so.
    let r = c.call("doctor_site", json!({})).await.unwrap();
    let line = r["checks"].as_array().unwrap().iter().find(|c| c["id"] == "data_dir.private").cloned().unwrap_or_else(|| panic!("no data_dir.private: {r}"));
    assert_eq!(line["status"], "ok", "{line}");
}

/// Inside the profile nothing is changed: the profile folder already keeps other accounts out,
/// and its access list is the user's business.
#[tokio::test]
async fn a_data_folder_inside_the_profile_is_left_alone() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().join("home");
    let data = home.join("AppData").join("Local").join("envkit");
    std::fs::create_dir_all(&data).unwrap();
    let before = acl::read_security(&data).unwrap();
    let (_daemon, c) = common::spawn_env(&data, &home, &[("USERPROFILE", &home)]).await;
    let r = c.call("doctor_site", json!({})).await.unwrap();
    assert!(r["checks"].as_array().unwrap().iter().all(|c| c["id"] != "data_dir.private"), "{r}");
    // Long enough for the start's background check to have run.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(acl::read_security(&data).unwrap(), before);
}
