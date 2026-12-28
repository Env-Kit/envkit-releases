//! A MySQL/MariaDB data folder without root@127.0.0.1 (ERROR 1130), on Windows, where EnvKit's own
//! login is that account: the Databases page says to restart, and the restart adds it as a copy of
//! root@localhost. With real servers from EnvKit's mirror (MariaDB and Oracle MySQL).
//! Needs network for the downloads unless `ENVKIT_DOWNLOAD_CACHE` holds the archives.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const MARIADB: &str = "11.8.10";
const ORACLE: &str = "8.4.3";

fn root_of(data: &Path, version: &str) -> PathBuf {
    let dir = data.join("services").join("mysql").join(version);
    envkit_core::databases::mysql_upgrade::server_root(&dir).unwrap_or_else(|| panic!("no server under {}", dir.display()))
}

fn sql(root: &Path, port: u16, password: Option<&str>, sql: &str) -> Result<String, String> {
    let client = ["mariadb.exe", "mysql.exe"].iter().map(|n| root.join("bin").join(n)).find(|p| p.is_file()).unwrap();
    let mut cmd = Command::new(client);
    cmd.args(["--no-defaults", "-u", "root", "--protocol=TCP", "-h", "127.0.0.1", "-P", &port.to_string(), "-N", "-B", "-e", sql]).env_remove("MYSQL_PWD");
    if let Some(pw) = password {
        cmd.env("MYSQL_PWD", pw);
    }
    let out = envkit_core::base::process::output_within(cmd, std::time::Duration::from_secs(30)).unwrap();
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
}

const HOSTS: &str = "SELECT GROUP_CONCAT(Host ORDER BY Host) FROM mysql.user WHERE User = 'root'";

/// Takes root's TCP accounts away, sees the refusal and the advice, restarts, and is in again.
async fn round(c: &envkitd::client::Client, root: &Path, port: u16, password: Option<&str>) {
    sql(root, port, password, "CREATE DATABASE IF NOT EXISTS shop; DROP USER 'root'@'127.0.0.1', 'root'@'::1'").unwrap();
    assert!(sql(root, port, password, "SELECT 1").unwrap_err().contains("1130"));
    let e = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap_err().message;
    assert!(e.contains("Restart MySQL in Services") && e.contains("Host '127.0.0.1' is not allowed"), "{e}");

    assert_eq!(c.call("services.restart", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    let list = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap_or_else(|e| panic!("still refused: {}", e.message));
    assert!(list.as_array().unwrap().contains(&json!("shop")), "the databases are kept: {list}");
    assert_eq!(sql(root, port, password, "SELECT CURRENT_USER()").unwrap(), "root@127.0.0.1");
    let hosts = sql(root, port, password, HOSTS).unwrap();
    assert!(hosts.contains("127.0.0.1") && hosts.contains("::1") && !hosts.contains('%'), "{hosts}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_gives_root_its_tcp_account_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let port = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {port}\n")).unwrap();
    let (mut daemon, c) = common::spawn(&data, &home).await;
    let active = |st: &Value| st["services"].as_array().unwrap().iter().find(|s| s["id"] == "mariadb").unwrap()["version"].clone();

    // MariaDB, root without a password.
    c.call("services.install", json!({ "id": "mariadb", "version": MARIADB })).await.unwrap_or_else(|e| panic!("install: {}", e.message));
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    round(&c, &root_of(&data, MARIADB), port, None).await;

    // Oracle MySQL on the same port, root with a password: the account gets that password, and
    // the first server's try doesn't count against this one.
    c.call("services.install", json!({ "id": "mariadb", "version": ORACLE })).await.unwrap_or_else(|e| panic!("install {ORACLE}: {}", e.message));
    let st = c.call("services.setActive", json!({ "id": "mariadb", "version": ORACLE })).await.unwrap_or_else(|e| panic!("setActive: {}", e.message));
    assert_eq!(active(&st), ORACLE);
    let oracle = root_of(&data, ORACLE);
    sql(&oracle, port, None, "ALTER USER 'root'@'localhost' IDENTIFIED BY 's3cret'; ALTER USER 'root'@'127.0.0.1' IDENTIFIED BY 's3cret'").unwrap();
    c.call("databases.setMysqlRootPassword", json!({ "password": "s3cret" })).await.unwrap();
    // A right taken from root@localhost is not given to the copy.
    sql(&oracle, port, Some("s3cret"), "REVOKE FILE ON *.* FROM 'root'@'localhost'").unwrap();
    round(&c, &oracle, port, Some("s3cret")).await;
    assert!(sql(&oracle, port, None, "SELECT 1").unwrap_err().contains("1045"), "never a passwordless root");
    let rights = |host: &str| sql(&oracle, port, Some("s3cret"), &format!("SET SESSION group_concat_max_len = 65535; SELECT GROUP_CONCAT(PRIVILEGE_TYPE ORDER BY PRIVILEGE_TYPE) FROM information_schema.USER_PRIVILEGES WHERE GRANTEE LIKE '%root%@%{host}%'")).unwrap();
    assert_eq!(rights("127.0.0.1"), rights("localhost"));
    assert!(rights("localhost").contains("DROP") && !rights("localhost").split(',').any(|r| r == "FILE"));

    // A locked root@localhost gets no unlocked copy, also in a folder that still has its try.
    for note in [format!("mysql-root-tcp-{port}"), "mysql-root-tcp-tried".into()] {
        let _ = std::fs::remove_file(data.join("run").join(note));
    }
    sql(&oracle, port, Some("s3cret"), "ALTER USER 'root'@'localhost' ACCOUNT LOCK; DROP USER 'root'@'::1', 'root'@'127.0.0.1'").unwrap();
    let e = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap_err().message;
    assert!(e.contains("Restart MySQL in Services"), "{e}");
    assert_eq!(c.call("services.restart", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    assert!(sql(&oracle, port, Some("s3cret"), "SELECT 1").unwrap_err().contains("1130"), "no copy of a locked account");
    let e = c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap_err().message;
    assert!(e.contains("Open my.ini"), "the steps, not the same promise again: {e}");

    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}
