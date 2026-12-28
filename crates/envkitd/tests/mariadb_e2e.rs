//! MariaDB on macOS and Windows, end to end: the real envkitd installs it from EnvKit's mirror
//! into a data folder whose path has a space (as `~/Library/Application Support` does), sets
//! it up once, then runs the Databases page's ops against it: create/list/drop, and users with
//! real logins over TCP. A stop is a clean shutdown (TERM on macOS, the server's shutdown event
//! on Windows), and a restart keeps the data without setting it up again.
//! Needs network for the download (~30 MB on macOS, ~100 MB on Windows).
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::{json, Value};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone()
}

/// The installed server's own folder (the one holding `bin/`).
fn install_root(data: &Path) -> PathBuf {
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    let dir = PathBuf::from(manifest["mysql"]["path"].as_str().unwrap_or_else(|| panic!("no mysql record: {manifest}")));
    if dir.join("bin").is_dir() {
        return dir;
    }
    std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.join("bin").is_dir()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mariadb_installs_runs_and_manages_databases_and_users() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (mysql, http, https, fpm) = (free_port(), free_port(), free_port(), free_port());
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {mysql}\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n"),
    )
    .unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;
    common::nvm_round(&c, &home).await;

    assert_eq!(service(&c.call("status", json!({})).await.unwrap(), "mariadb")["installed"], false);
    let t = Instant::now();
    let r = c.call("services.install", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("install: {e}"));
    assert_eq!(r["service"]["installed"], true, "{r}");
    eprintln!("installed mariadb {} in {:.1}s", r["service"]["version"], t.elapsed().as_secs_f32());
    let root = install_root(&data);

    let s = c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"));
    assert_eq!(s["state"], "running", "{s}");
    assert!(root.join("data").join("mysql").is_dir(), "set up in <install>/data like the Electron app");
    assert!(service(&c.call("status", json!({})).await.unwrap(), "mariadb")["version"].as_str().unwrap().starts_with("11.8"));

    // Databases.
    for name in ["shop", "blog"] {
        c.call("db.create", json!({ "engine": "mariadb", "name": name })).await.unwrap();
    }
    // mariadb-install-db.exe also makes an empty `test` database (the Electron app runs it with
    // the same options and lists it too); the unix script is told --skip-test-db.
    let listed = |extra: bool| if extra { json!(["blog", "shop", "test"]) } else { json!(["blog", "shop"]) };
    assert_eq!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap(), listed(cfg!(windows)));
    assert!(c.call("db.drop", json!({ "engine": "mariadb", "name": "mysql" })).await.is_err());

    // Users, with real logins over TCP through the installed client.
    let client = root.join("bin").join(if cfg!(windows) { "mariadb.exe" } else { "mariadb" });
    let run = |db: &str, statement: &str, pw: &str| -> bool {
        Command::new(&client)
            .args(["--no-defaults", "--protocol=TCP", "-h", "127.0.0.1", "-P", &mysql.to_string(), "-u", "app_user"])
            .arg(format!("-p{pw}"))
            .args(["-e", statement, db])
            .output()
            .unwrap()
            .status
            .success()
    };
    let password = "pa'ss w0rd";
    let made = c
        .call("db.createUser", json!({ "engine": "mariadb", "input": { "name": "app_user", "password": password, "grants": [{ "database": "shop", "access": "full" }, { "database": "blog", "access": "read" }] } }))
        .await
        .unwrap();
    let app = made["users"].as_array().unwrap().iter().find(|u| u["name"] == "app_user").unwrap().clone();
    assert_eq!(app["grants"], json!([{ "database": "blog", "access": "read" }, { "database": "shop", "access": "full" }]), "{made}");
    assert!(made["users"].as_array().unwrap().iter().any(|u| u["name"] == "root" && u["protected"] == true), "{made}");
    assert!(run("shop", "CREATE TABLE t (id int)", password), "full rights on shop");
    assert!(!run("blog", "CREATE TABLE t (id int)", password), "read-only on blog");
    assert!(!run("shop", "SELECT 1", "wrong"));
    c.call("db.updateUser", json!({ "engine": "mariadb", "name": "app_user", "patch": { "password": "n3w" } })).await.unwrap();
    assert!(run("shop", "SELECT 1", "n3w") && !run("shop", "SELECT 1", password));

    // The server keeps the rights on a dropped database. The edit dialog sends them back with
    // every save, and that must not stop a new password.
    c.call("db.create", json!({ "engine": "mariadb", "name": "old_shop" })).await.unwrap();
    let with_old = json!([{ "database": "blog", "access": "read" }, { "database": "old_shop", "access": "full" }, { "database": "shop", "access": "full" }]);
    c.call("db.updateUser", json!({ "engine": "mariadb", "name": "app_user", "patch": { "grants": with_old } })).await.unwrap();
    c.call("db.drop", json!({ "engine": "mariadb", "name": "old_shop" })).await.unwrap();
    let saved = c.call("db.updateUser", json!({ "engine": "mariadb", "name": "app_user", "patch": { "password": "n3w3r", "grants": with_old } })).await.unwrap();
    let app = saved["users"].as_array().unwrap().iter().find(|u| u["name"] == "app_user").unwrap();
    assert_eq!(app["grants"], with_old, "{saved}");
    assert!(run("shop", "SELECT 1", "n3w3r"));
    let fewer = json!([{ "database": "blog", "access": "read" }, { "database": "shop", "access": "full" }]);
    let saved = c.call("db.updateUser", json!({ "engine": "mariadb", "name": "app_user", "patch": { "grants": fewer } })).await.unwrap();
    let app = saved["users"].as_array().unwrap().iter().find(|u| u["name"] == "app_user").unwrap();
    assert_eq!(app["grants"], fewer, "the leftover right can be taken away: {saved}");

    // Snapshots, Export .sql and Import, checked as root the way EnvKit connects (TCP on
    // Windows, the socket in <data>/run elsewhere).
    let q = |db: &str, statement: &str| -> String {
        let mut cmd = Command::new(&client);
        cmd.args(["--no-defaults", "-u", "root"]);
        if cfg!(windows) {
            cmd.args(["--protocol=TCP", "-h", "127.0.0.1", "-P", &mysql.to_string()]);
        } else {
            cmd.arg(format!("--socket={}", data.join("run").join("mysqld.sock").display()));
        }
        let out = cmd.args(["-N", "-B", "-e", statement, db]).output().unwrap();
        assert!(out.status.success(), "{statement}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    common::snapshot_round(&c, &data, "mariadb", &q).await;
    common::drops_at_once_round(&c, "mariadb", &q).await;
    common::site_backup_db_round(&c, "mariadb", &q).await;
    common::site_restore_failure_round(&c, &data, "mariadb", &q).await;
    let root_sql = |statement: &str, pw: Option<&str>| -> Result<String, String> {
        let mut cmd = Command::new(&client);
        cmd.args(["--no-defaults", "-u", "root"]);
        if cfg!(windows) {
            cmd.args(["--protocol=TCP", "-h", "127.0.0.1", "-P", &mysql.to_string()]);
        } else {
            cmd.arg(format!("--socket={}", data.join("run").join("mysqld.sock").display()));
        }
        if let Some(pw) = pw {
            cmd.env("MYSQL_PWD", pw);
        }
        let out = cmd.args(["-N", "-B", "-e", statement]).output().unwrap();
        if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
    };
    common::mysql_root_password_round(&c, &data, &root_sql).await;
    common::db_clients_round(&c, &data, &home, mysql).await;
    common::mysql_settings_round(&c, &q).await;
    common::mcp_db_round(&c, "mysql").await;
    common::doctor_db_round(&c, "mysql").await;
    common::mcp_service_round(&c, "mysql", "mariadb").await;
    common::mysql_instances_round(&c, &data, mysql).await;

    // One-click WordPress needs PHP and the web server too.
    for id in ["php", "nginx"] {
        let r = c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
        let s = c.call("services.start", json!({ "id": id })).await.unwrap();
        assert_eq!(s["state"], "running", "{s}");
    }
    let ca = data.join("certs").join("ca.crt");
    let curl: &[&str] = if cfg!(windows) { &["curl.exe", "--ssl-no-revoke"] } else { &["/usr/bin/curl"] };
    common::wordpress_round(&c, &|h, p| common::get_body(curl, &ca, h, https, p)).await;
    common::phpmyadmin_round(&c, &|h, p| common::get_body(curl, &ca, h, https, p)).await;
    common::node_round(&c, &|h, p| common::get_body(curl, &ca, h, https, p)).await;
    common::git_round(&c).await;
    common::site_delete_round(&c, "mariadb").await;
    common::blueprint_database_round(&c, tmp.path(), &q).await;
    common::worktree_round(&c, &|h, p| common::get_body(curl, &ca, h, https, p), &q).await;
    common::laravel_round(&c, &|h, p| common::get_body(curl, &ca, h, https, p)).await;
    common::cli_tools_round(&c, &data, curl, &ca).await;
    common::caddy_round(&c, &data, curl, &ca).await;
    common::ci_bedrock_round(&c, &|h, p| common::get_body(curl, &ca, h, https, p)).await;
    for id in ["nginx", "php"] {
        c.call("services.stop", json!({ "id": id })).await.unwrap();
    }
    assert!(root.join("my.ini").is_file(), "my.ini next to bin/, where the Electron app keeps it");
    assert!(c.call("db.listUsers", json!({ "engine": "mariadb" })).await.unwrap()["users"].as_array().unwrap().iter().any(|u| u["name"] == "app_user"));
    assert!(c.call("db.deleteUser", json!({ "engine": "mariadb", "name": "root" })).await.is_err());
    let gone = c.call("db.deleteUser", json!({ "engine": "mariadb", "name": "app_user" })).await.unwrap();
    assert!(!gone["users"].as_array().unwrap().iter().any(|u| u["name"] == "app_user"));

    // A clean stop, well within the 20 s before a kill, and a restart that keeps the data.
    let t = Instant::now();
    let s = c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    assert_eq!((s["state"].clone(), s["reason"].clone()), (json!("stopped"), Value::Null), "{s}");
    assert!(t.elapsed().as_secs() < 15, "stop took {:?}: not a clean shutdown", t.elapsed());
    assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != mysql), "port still held");
    // The ER diagram on a stopped server: an error that says so (the page shows it).
    let e = c.call("db.schema", json!({ "engine": "mysql", "database": "shop" })).await.unwrap_err();
    assert!(e.message.contains("not running"), "{}", e.message);
    let marker = root.join("data").join("envkit-keep");
    std::fs::write(&marker, "x").unwrap();
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    assert!(marker.exists(), "set up again over existing data");
    assert_eq!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap(), listed(cfg!(windows)));

    // Uninstalling the active MariaDB while another MariaDB runs next to it as a side instance:
    // that one takes over (same engine), stops being a side instance and comes back as the main
    // server on the main port, and the answer says so and that its data is its own.
    const SIDE: &str = if cfg!(windows) { "10.11.20" } else { "10.11.19" };
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned();
    let main_version = svc(&c.call("status", json!({})).await.unwrap(), "mariadb").unwrap()["version"].as_str().unwrap().to_string();
    c.call("services.install", json!({ "id": "mariadb", "version": SIDE })).await.unwrap_or_else(|e| panic!("install {SIDE}: {e}"));
    let st = c.call("mysql.startVersion", json!({ "version": SIDE })).await.unwrap_or_else(|e| panic!("startVersion: {e}"));
    assert_eq!(svc(&st, &format!("mysql-{SIDE}")).unwrap()["state"], "running", "{st}");
    let st = c.call("services.uninstall", json!({ "id": "mariadb", "version": main_version })).await.unwrap_or_else(|e| panic!("uninstall {main_version}: {e}"));
    assert_eq!(st["activated"], SIDE, "{st}");
    let warning = st["warning"].as_str().unwrap_or_default();
    assert!(warning.contains(&format!("MariaDB {SIDE} is the active version now")) && warning.contains("data is its own"), "{warning}");
    assert!(svc(&st, &format!("mysql-{SIDE}")).is_none(), "no longer a side instance: {st}");
    let main = svc(&st, "mariadb").unwrap();
    assert_eq!((main["state"].clone(), main["version"].clone()), (json!("running"), json!(SIDE)), "{main}");
    assert!(envkit_platform::current().listeners().unwrap().iter().any(|l| l.port == mysql), "the main port is served again");
    assert!(c.call("db.list", json!({ "engine": "mariadb" })).await.is_ok(), "it answers as the main server");
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains(&format!("\"{SIDE}\" = {{ port")), "its instance entry is gone");

    // The CLI / MCP uninstall (no version): only the active one goes. A MariaDB running next to
    // it keeps running and takes over as the main server.
    c.call("services.install", json!({ "id": "mariadb", "version": main_version })).await.unwrap_or_else(|e| panic!("install {main_version}: {e}"));
    let st = c.call("mysql.startVersion", json!({ "version": main_version })).await.unwrap_or_else(|e| panic!("startVersion {main_version}: {e}"));
    assert_eq!(svc(&st, &format!("mysql-{main_version}")).unwrap()["state"], "running", "{st}");
    let r = c.call("uninstall_service", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("uninstall_service: {}", e.message));
    assert_eq!(r["activated"], main_version.as_str(), "the MCP answer names the version that took over: {r}");
    assert!(r["note"].as_str().is_some_and(|n| n.contains(&format!("MariaDB {main_version} is the active version now"))), "{r}");
    let st = c.call("status", json!({})).await.unwrap();
    let main = svc(&st, "mariadb").unwrap();
    assert_eq!((main["state"].clone(), main["version"].clone()), (json!("running"), json!(main_version)), "{main}");
    assert!(svc(&st, &format!("mysql-{main_version}")).is_none(), "{st}");
    // The last one goes; then a no-version uninstall says there is nothing, not "Uninstalled.".
    c.call("services.uninstall", json!({ "id": "mariadb" })).await.unwrap();
    let e = c.call("services.uninstall", json!({ "id": "mariadb" })).await.unwrap_err();
    assert!(e.message.contains("not installed"), "{}", e.message);

    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    let mut daemon = daemon;
    let until = Instant::now() + std::time::Duration::from_secs(40);
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != mysql), "MariaDB left running");
}

/// Databases EnvKit didn't name, and `envkit snapshot`, on MariaDB; `ENVKIT_E2E_MYSQL=8.4.3` runs
/// it on that version instead (MySQL's own dump program reads names in another way).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mariadb_databases_of_any_name_and_scheduled_snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let port = free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {port}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let version = std::env::var("ENVKIT_E2E_MYSQL").ok();
    c.call("services.install", json!({ "id": "mariadb", "version": version })).await.unwrap_or_else(|e| panic!("install: {e}"));
    c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"));
    let bin = install_root(&data).join("bin");
    let exe = |n: &str| bin.join(format!("{n}{}", std::env::consts::EXE_SUFFIX));
    let oracle = !exe("mariadb").is_file();
    let raw = common::db_rounds::Raw { engine: "mariadb", client: exe(if oracle { "mysql" } else { "mariadb" }), port, data: data.clone() };
    common::db_rounds::nasty_names_round(&c, &raw, &data, oracle).await;
    common::db_rounds::snapshot_all_round(&c, &raw, &data, &home, &common::bin("envkit", env!("CARGO_BIN_EXE_envkit"))).await;

    // A server that dies under an import: EnvKit had raised its limit to 1 GB, so the answer
    // points at the server and its log, not at Max allowed packet.
    let sql = tmp.path().join("goes away.sql");
    std::fs::write(&sql, "SELECT SLEEP(60);\nSELECT 1;\n").unwrap();
    let pid = service(&c.call("status", json!({})).await.unwrap(), "mariadb")["pid"].as_u64().unwrap().to_string();
    let die = async {
        let until = Instant::now() + std::time::Duration::from_secs(40);
        while raw.sql(None, "SELECT COUNT(*) FROM information_schema.processlist WHERE info = 'SELECT SLEEP(60)'").trim() != "1" {
            assert!(Instant::now() < until, "the import never reached the server");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let (kill, args) = if cfg!(windows) { ("taskkill", ["/F", "/PID"]) } else { ("kill", ["-9", "--"]) };
        assert!(std::process::Command::new(kill).args(args).arg(&pid).status().unwrap().success());
    };
    let (e, ()) = tokio::join!(c.call("db.import", json!({ "engine": "mariadb", "name": "cut_off", "path": sql })), die);
    let e = e.unwrap_err().message;
    assert!(e.contains("ERROR 2013 ") || e.contains("ERROR 2006 "), "{e}");
    assert!(e.contains("most likely stopped or restarted") && !e.contains("usually one statement"), "{e}");
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    c.call("daemon.stop", json!({})).await.unwrap();
}
