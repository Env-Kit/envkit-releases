//! envkit-releases #207, end to end with a real MariaDB: classic EnvKit's services/manifest.json
//! names the install it ran (an absolute folder outside the data dir, as after a data-dir move
//! that left the old folder behind), while the data dir holds an older copy of the same version.
//! 0.34 started the server on the copy (databases four months old). Now:
//! - straight from classic (not adopted yet): classic's folder runs and is remembered;
//! - adopted by 0.34.0 with nothing recorded and both copies holding data: the start is
//!   refused, both folders are named, nothing is moved or deleted;
//! - settled (the copy's `data` renamed): the recorded folder runs, and is remembered;
//! - the copy's data back in place: the remembered folder still runs.
//!
//! Needs network for the download (~30 MB on macOS, ~100 MB on Windows).
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let t = e.file_type().unwrap();
        if t.is_dir() {
            copy_tree(&src, &dst);
        } else if t.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&src).unwrap(), &dst).unwrap();
        } else {
            std::fs::copy(&src, &dst).unwrap();
        }
    }
}

fn manifest(data: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap()
}

/// The folder holding `bin/` under an install root (the archive may nest one level).
fn server_root(dir: &Path) -> PathBuf {
    if dir.join("bin").is_dir() {
        return dir.to_path_buf();
    }
    std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.join("bin").is_dir()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mariadb_never_switches_to_a_stale_copy_under_the_data_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("D envkit"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (mysql, http, https, fpm) = (free_port(), free_port(), free_port(), free_port());
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {mysql}\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n"),
    )
    .unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;
    let r = c.call("services.install", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("install: {e}"));
    assert_eq!(r["service"]["installed"], true, "{r}");
    let version = manifest(&data)["mysql"]["version"].as_str().unwrap().to_string();
    let derived = PathBuf::from(manifest(&data)["mysql"]["path"].as_str().unwrap());

    // The data set both copies start from (the July copy), then the live folder classic ran.
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    let live = tmp.path().join("C ProgramData envkit").join("services").join("mysql").join(&version);
    copy_tree(&derived, &live);
    let mut m = manifest(&data);
    m["mysql"]["path"] = json!(live.to_string_lossy());
    std::fs::write(data.join("services/manifest.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();
    let (live_srv, derived_srv) = (server_root(&live), server_root(&derived));

    let client = live_srv.join("bin").join(if cfg!(windows) { "mariadb.exe" } else { "mariadb" });
    let q = |statement: &str| -> String {
        let mut cmd = Command::new(&client);
        cmd.args(["--no-defaults", "-u", "root"]);
        if cfg!(windows) {
            cmd.args(["--protocol=TCP", "-h", "127.0.0.1", "-P", &mysql.to_string()]);
        } else {
            cmd.arg(format!("--socket={}", data.join("run").join("mysqld.sock").display()));
        }
        let out = cmd.args(["-N", "-B", "-e", statement]).output().unwrap();
        assert!(out.status.success(), "{statement}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let norm = |p: &str| {
        let s = p.replace('\\', "/").trim_end_matches('/').to_string();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    let canon = |p: &Path| norm(std::fs::canonicalize(p).unwrap().to_string_lossy().trim_start_matches(r"\\?\"));
    // 0. Straight from classic (this data dir not adopted yet): classic ran its record's folder,
    //    so that one runs although the copy here holds data too, and is remembered.
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"))["state"], "running");
    assert_eq!(canon(Path::new(&q("SELECT @@datadir"))), canon(&live_srv.join("data")), "classic's folder, not the copy");
    q("CREATE DATABASE live207");
    assert_eq!(manifest(&data)["mysql"]["ranFrom"], json!(live.to_string_lossy()));
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();

    // The state 0.34.0 left: adopted, the copy started once, nothing recorded.
    std::fs::write(data.join("switch-state.json"), r#"{"v":1,"from":"electron"}"#).unwrap();
    let mut m = manifest(&data);
    m["mysql"].as_object_mut().unwrap().remove("ranFrom");
    std::fs::write(data.join("services/manifest.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();

    // 1. Both hold data, nothing says which one ran last: refused, both named, nothing touched.
    let err = match c.call("services.start", json!({ "id": "mariadb" })).await {
        Ok(s) => {
            assert_eq!(s["state"], "failed", "a start on two data copies: {s}");
            s["reason"].as_str().unwrap_or_default().to_string()
        }
        Err(e) => e.to_string(),
    };
    assert!(err.contains("won't guess"), "{err}");
    assert!(err.contains(&live_srv.join("data").display().to_string()), "names the recorded folder: {err}");
    assert!(err.contains(&derived_srv.join("data").display().to_string()), "names the data dir's copy: {err}");
    assert!(live_srv.join("data").join("mysql").is_dir() && derived_srv.join("data").join("mysql").is_dir(), "nothing moved or deleted");
    assert_eq!(manifest(&data)["mysql"]["path"], json!(live.to_string_lossy()), "a refused start records nothing");

    // 2. Settled by renaming the copy's data folder: the recorded folder runs and is remembered.
    std::fs::rename(derived_srv.join("data"), derived_srv.join("data.old")).unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"))["state"], "running");
    assert_eq!(canon(Path::new(&q("SELECT @@datadir"))), canon(&live_srv.join("data")), "the server runs on the recorded folder's data");
    assert!(q("SHOW DATABASES").lines().any(|l| l == "live207"));
    let rec = manifest(&data)["mysql"].clone();
    assert_eq!(rec["ranFrom"], json!(live.to_string_lossy()), "{rec}");
    assert_eq!(rec["path"], json!(live.to_string_lossy()), "{rec}");
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();

    // 3. The copy's data back: the remembered folder still runs, no conflict.
    std::fs::rename(derived_srv.join("data.old"), derived_srv.join("data")).unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"))["state"], "running");
    assert_eq!(canon(Path::new(&q("SELECT @@datadir"))), canon(&live_srv.join("data")));
    assert!(q("SHOW DATABASES").lines().any(|l| l == "live207"), "the live data, not the copy");
    assert!(std::fs::read_to_string(live_srv.join("my.ini")).unwrap().contains(&live_srv.join("data").to_string_lossy().replace('\\', "/")), "my.ini names the live data");
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();

    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    let mut daemon = daemon;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != mysql), "MariaDB left running");
}
