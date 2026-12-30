//! What the Windows installer does to a running EnvKit (packaging/windows/hooks.nsh,
//! EnvKitStopOwnProcesses), with the real script in a small installer, a real envkitd and a real
//! MariaDB from the mirror, all in a temp folder:
//! - an engine without a window is asked to stop, and MariaDB shuts down cleanly;
//! - an engine that can't be asked keeps its database: the installer gives up before it changes
//!   anything, and an engine that runs from another folder is not asked in its place;
//! - the uninstaller does the same.
//!
//! The small installer knows only the named pipe it is built with and the folder it is given, so
//! an EnvKit installed on this machine is neither asked nor ended. Needs makensis: the one
//! `node packaging/build.mjs` downloads, or ENVKIT_MAKENSIS.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use envkit_core::DataDir;
use serde_json::json;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn makensis() -> Option<PathBuf> {
    let own = std::env::var_os("ENVKIT_MAKENSIS").map(PathBuf::from);
    own.or_else(|| Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"tauri\NSIS\makensis.exe"))).filter(|p| p.is_file())
}

/// The small installer, which asks only the engine of `data` and waits `half_seconds`.
fn build(makensis: &Path, out: &Path, data: &Path, half_seconds: u32) {
    let socket = DataDir::new(data.to_path_buf()).socket();
    let pipe = socket.to_str().unwrap().strip_prefix(r"\\.\pipe\").unwrap().to_string();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/test/stop-engine.nsi");
    let made = Command::new(makensis)
        .args(["-V2", "-WX", "-INPUTCHARSET", "UTF8"])
        .arg(format!("-DOUT={}", out.display()))
        .arg(format!("-DENVKIT_ENGINE_PIPES={pipe}"))
        .arg(format!("-DENVKIT_ENGINE_WAIT={half_seconds}"))
        .arg(script)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}{}", String::from_utf8_lossy(&made.stdout), String::from_utf8_lossy(&made.stderr));
}

/// Silent, on `folder`: its exit code. `last` is the switch that names the folder: NSIS wants it
/// at the end and without quotes.
async fn run(exe: &Path, last: &str, folder: &Path) -> i32 {
    let mut cmd = Command::new(exe);
    cmd.arg("/S").raw_arg(format!("{last}{}", folder.display()));
    tokio::task::spawn_blocking(move || cmd.status().unwrap().code().unwrap()).await.unwrap()
}

/// The error log of the one MariaDB in `data`: `<install>/data/mysql-error.log`.
fn mariadb_log(data: &Path) -> String {
    let mut dirs = vec![data.join("services").join("mysql")];
    while let Some(dir) = dirs.pop() {
        if let Ok(text) = std::fs::read_to_string(dir.join("data").join("mysql-error.log")) {
            return text;
        }
        dirs.extend(std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()));
    }
    panic!("no mysql-error.log below {}", data.display())
}

/// How often this MariaDB ended by itself, and how often it had to repair after a hard end.
fn ends(data: &Path) -> (usize, usize) {
    let log = mariadb_log(data);
    (log.matches("Shutdown completed;").count(), log.matches("Starting crash recovery").count())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_engine_is_asked_and_its_database_is_never_ended_by_force() {
    let Some(makensis) = makensis() else { return common::skip("no makensis: run `node packaging/build.mjs` once, or set ENVKIT_MAKENSIS") };
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, app) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("EnvKit"));
    for dir in [&data, &home, &app] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(app.join("installer-stop-test"), "").unwrap();
    let engine = app.join("envkitd.exe");
    std::fs::copy(common::envkitd(), &engine).unwrap();
    let port = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {port}\n")).unwrap();
    let listening = || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok();

    // Another engine, not in the install folder. The first installer finds only its pipe.
    let (other_data, other_home) = (tmp.path().join("other data"), tmp.path().join("other home"));
    std::fs::create_dir_all(&other_data).unwrap();
    let (mut other, _other_client) = common::spawn(&other_data, &other_home).await;
    let (cannot_ask, can_ask) = (tmp.path().join("cannot-ask.exe"), tmp.path().join("can-ask.exe"));
    build(&makensis, &cannot_ask, &other_data, 6);
    build(&makensis, &can_ask, &data, 180);

    let (mut daemon, c) = common::spawn_from(&engine, &data, &home).await;
    c.call("services.install", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("install: {e}"));
    c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"));
    assert!(listening());
    let before = ends(&data);

    assert_eq!(run(&cannot_ask, "/D=", &app).await, 2, "given up");
    assert!(daemon.child.try_wait().unwrap().is_none() && listening(), "the engine and MariaDB still run");
    assert!(!app.join("installed").exists(), "nothing was installed");
    assert!(other.child.try_wait().unwrap().is_none(), "the other engine was left alone");
    assert_eq!(ends(&data), before);

    // With a window: ended first, or it would start a new engine.
    let mut window = Command::new(common::groupc_fake(&app, "EnvKit")).arg(common::free_port().to_string()).spawn().unwrap();
    assert_eq!(run(&can_ask, "/D=", &app).await, 0);
    assert!(app.join("installed").exists());
    assert!(window.try_wait().unwrap().is_some(), "the window ended");
    assert!(daemon.child.wait().unwrap().success(), "the engine ended by itself");
    assert!(!listening());
    assert_eq!(ends(&data), (before.0 + 1, before.1), "one more clean shutdown: {}", mariadb_log(&data));
    drop(c);

    // The uninstaller, run in place as a reinstall does (`_?=`).
    let (mut daemon, c) = common::spawn_from(&engine, &data, &home).await;
    c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"));
    let before = ends(&data);
    assert_eq!(before.1, 0, "no crash recovery after the installer: {}", mariadb_log(&data));
    assert_eq!(run(&app.join("uninstall.exe"), "_?=", &app).await, 0);
    assert!(daemon.child.wait().unwrap().success(), "the engine ended by itself");
    assert!(!app.join("installed").exists() && !listening());
    assert_eq!(ends(&data), (before.0 + 1, 0), "one more clean shutdown: {}", mariadb_log(&data));
    assert!(other.child.try_wait().unwrap().is_none(), "the other engine was left alone");
    other.kill();
}
