//! Milestone 3 end to end with the real daemon and a fresh data dir and HOME:
//! Mailpit downloaded and checksum-verified from its release, MariaDB and Postgres
//! set up on first start (and NOT again on the next), databases created, listed and
//! dropped, a PHP site that talks to MariaDB over TCP and whose mail lands in Mailpit,
//! and nothing left running afterwards.
//! Needs a disposable Linux container (mariadb, postgresql, php-fpm, curl) and network for the
//! download; anywhere else it skips with a message.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use envkitd::client::Client;
use serde_json::{json, Value};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn ready_here() -> bool {
    ["/usr/sbin/mariadbd", "/usr/bin/mariadb-install-db", "/usr/bin/curl"].iter().all(|p| Path::new(p).exists())
        && std::fs::read_dir("/usr/lib/postgresql").map(|mut d| d.next().is_some()).unwrap_or(false)
}

struct Daemon(Child);
impl Daemon {
    fn spawn(data: &Path, home: &Path) -> Daemon {
        let child = Command::new(env!("CARGO_BIN_EXE_envkitd")).env("ENVKIT_DATA_DIR", data).env("HOME", home).env("ENVKIT_LOG", "warn").env("ENVKIT_ERD_PORT", common::free_port().to_string()).env("ENVKIT_TERMINAL_OPENER", common::test_opener(home)).spawn().unwrap();
        let sock = data.join("run/envkitd.sock");
        let until = Instant::now() + Duration::from_secs(10);
        while !sock.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        Daemon(child)
    }
    fn terminate(mut self) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let until = Instant::now() + Duration::from_secs(60);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("daemon did not exit after SIGTERM");
    }
}
/// A failed test ends here: the daemon gets the time to stop the servers it started.
impl Drop for Daemon {
    fn drop(&mut self) {
        if let Ok(Some(_)) = self.0.try_wait() {
            return;
        }
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn processes_using(data: &Path) -> Vec<String> {
    let needle = data.to_string_lossy().to_string();
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().parse::<u32>().is_ok())
        .filter_map(|e| {
            let cmd = String::from_utf8_lossy(&std::fs::read(e.path().join("cmdline")).ok()?).replace('\0', " ");
            let stat = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
            let zombie = stat.rsplit_once(')').map(|(_, r)| r.trim_start().starts_with('Z')).unwrap_or(false);
            (cmd.contains(&needle) && !zombie).then_some(cmd)
        })
        .collect()
}

fn curl(args: &str) -> String {
    let out = Command::new("sh").arg("-c").arg(format!("curl -sS --max-time 20 {args}")).output().unwrap();
    assert!(out.status.success(), "curl {args}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).to_string()
}

async fn start(c: &Client, id: &str) -> Value {
    let s = c.call("services.start", json!({ "id": id })).await.unwrap();
    assert_eq!(s["state"], "running", "{id}: {s}");
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn databases_and_mail_end_to_end() {
    if !ready_here() {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
        eprintln!("SKIP: needs the M3 container (mariadb, postgresql, curl)");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site = home.join("Sites/shop");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let p = |_: ()| free_port();
    let (http, https, fpm, redis, mysql, pg, smtp, mp) = (p(()), p(()), p(()), p(()), p(()), p(()), p(()), p(()));
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n[services.redis]\nport = {redis}\n[services.mysql]\nport = {mysql}\n[services.postgres]\nport = {pg}\n[services.mailpit]\nport = {smtp}\nui_port = {mp}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        site.join("index.php"),
        format!(
            r#"<?php
$db = new mysqli('127.0.0.1', 'root', '', 'shop', {mysql});
$db->query('CREATE TABLE IF NOT EXISTS t (v VARCHAR(20))');
$db->query("INSERT INTO t VALUES ('from-php')");
$n = $db->query('SELECT COUNT(*) FROM t')->fetch_row()[0];
$sent = mail('dev@example.test', 'Order confirmed', 'Thanks!', 'From: shop@shop.test');
echo "rows=$n mail=" . ($sent ? 'sent' : 'failed');
"#
        ),
    )
    .unwrap();

    let daemon = Daemon::spawn(&data, &home);
    let c = Client::connect(&data.join("run/envkitd.sock"), None).await.unwrap();

    // Mailpit: not installed, then installed from its release with the checksum checked.
    let st = c.call("status", json!({})).await.unwrap();
    let mailpit = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "mailpit").unwrap().clone();
    assert_eq!(mailpit["installed"], false);
    assert_eq!(mailpit["installable"], "1.33.0");
    let e = c.call("list_mail", json!({})).await.unwrap_err();
    assert!(e.message.contains("install_service"), "{}", e.message);
    let inst = c.call("services.install", json!({ "id": "mailpit" })).await.unwrap();
    assert_eq!(inst["service"]["installed"], true, "{inst}");
    assert_eq!(inst["service"]["version"], "1.33.0", "{inst}");
    assert!(std::fs::read_to_string(data.join("conf/php/php.ini")).unwrap().contains(&format!("sendmail -S 127.0.0.1:{smtp}")));
    // A service from the distro can't be "installed" by download.
    assert!(c.call("services.install", json!({ "id": "nginx" })).await.is_err());

    // First start initialises each database's folder.
    for id in ["mariadb", "postgres", "mailpit", "php", "nginx"] {
        start(&c, id).await;
    }
    assert!(data.join("data/mariadb/mysql").is_dir());
    assert!(data.join("data/postgres/PG_VERSION").is_file());

    for engine in ["mariadb", "postgres"] {
        assert_eq!(c.call("db.list", json!({ "engine": engine })).await.unwrap(), json!([]), "{engine}");
        c.call("db.create", json!({ "engine": engine, "name": "shop" })).await.unwrap();
        c.call("db.create", json!({ "engine": engine, "name": "scratch" })).await.unwrap();
        assert_eq!(c.call("db.list", json!({ "engine": engine })).await.unwrap(), json!(["scratch", "shop"]), "{engine}");
        c.call("db.drop", json!({ "engine": engine, "name": "scratch" })).await.unwrap();
        // Dropping a database that isn't there is fine, and a quote in the name stays part of
        // the name: nothing after it runs.
        for name in ["x\"; DROP DATABASE shop; --", "x`; DROP DATABASE shop; #"] {
            c.call("db.drop", json!({ "engine": engine, "name": name })).await.unwrap();
        }
        assert_eq!(c.call("db.list", json!({ "engine": engine })).await.unwrap(), json!(["shop"]), "{engine}");
    }
    assert!(c.call("db.drop", json!({ "engine": "postgres", "name": "postgres" })).await.is_err());

    // Users: a login with full rights on one database and read-only on another. It really
    // logs in over TCP, can write where it has full rights only, and is changed and removed;
    // the engine's own accounts and the system databases are refused.
    let password = "pa'ss\\w0rd";
    for (engine, port) in [("mariadb", mysql), ("postgres", pg)] {
        c.call("db.create", json!({ "engine": engine, "name": "blog" })).await.unwrap();
        let input = json!({ "name": "app_user", "password": password, "grants": [{ "database": "shop", "access": "full" }, { "database": "blog", "access": "read" }] });
        let made = c.call("db.createUser", json!({ "engine": engine, "input": input })).await.unwrap();
        let users = made["users"].as_array().unwrap();
        let app = users.iter().find(|u| u["name"] == "app_user").unwrap_or_else(|| panic!("{made}"));
        assert_eq!(app["grants"], json!([{ "database": "blog", "access": "read" }, { "database": "shop", "access": "full" }]), "{engine}: {made}");
        assert_eq!(app["protected"], false);
        let own = if engine == "mariadb" { "root" } else { "postgres" };
        assert_eq!(users.iter().find(|u| u["name"] == own).unwrap()["protected"], true, "{made}");
        if engine == "mariadb" {
            assert_eq!(app["hosts"], json!(["127.0.0.1", "::1", "localhost"]), "{made}");
        }
        for (bad, why) in [
            (json!({ "name": own, "password": "x", "grants": [] }), "own account"),
            (json!({ "name": "app_user", "password": "x", "grants": [] }), "duplicate"),
            (json!({ "name": "other", "password": "x", "grants": [{ "database": if engine == "mariadb" { "mysql" } else { "postgres" }, "access": "full" }] }), "system database"),
            (json!({ "name": "other", "password": "x", "grants": [{ "database": "nope", "access": "full" }] }), "unknown database"),
            (json!({ "name": "other", "password": "a\nb", "grants": [] }), "control character"),
            (json!({ "name": "-x", "password": "x", "grants": [] }), "bad name"),
        ] {
            let err = c.call("db.createUser", json!({ "engine": engine, "input": bad })).await.unwrap_err();
            assert!(!err.message.contains(password), "{why}: {}", err.message);
        }
        let run = |db: &str, statement: &str, pw: &str| -> bool {
            let out = if engine == "mariadb" {
                Command::new("mariadb").args(["--no-defaults", "-h", "127.0.0.1", "-P", &port.to_string(), "-u", "app_user"]).arg(format!("-p{pw}")).args(["-e", statement, db]).output().unwrap()
            } else {
                Command::new("psql").args(["-X", "-q", "-h", "127.0.0.1", "-p", &port.to_string(), "-U", "app_user", "-d", db, "-v", "ON_ERROR_STOP=1", "-c", statement]).env("PGPASSWORD", pw).output().unwrap()
            };
            out.status.success()
        };
        assert!(run("shop", "CREATE TABLE t_users (id int)", password), "{engine}: full rights on shop");
        assert!(!run("blog", "CREATE TABLE t_users (id int)", password), "{engine}: read-only on blog");
        if engine == "mariadb" {
            assert!(!run("shop", "SELECT 1", "wrong"), "a wrong password is refused");
        }
        let changed = c.call("db.updateUser", json!({ "engine": engine, "name": "app_user", "patch": { "password": "n3w-pass", "grants": [{ "database": "shop", "access": "read" }] } })).await.unwrap();
        let app = changed["users"].as_array().unwrap().iter().find(|u| u["name"] == "app_user").unwrap();
        assert_eq!(app["grants"], json!([{ "database": "shop", "access": "read" }]), "{engine}: {changed}");
        assert!(run("shop", "SELECT 1", "n3w-pass"));
        if engine == "mariadb" {
            assert!(!run("shop", "SELECT 1", password), "the old password is gone");
        }
        assert!(!run("shop", "CREATE TABLE t_users2 (id int)", "n3w-pass"), "{engine}: now read-only");
        assert!(c.call("db.updateUser", json!({ "engine": engine, "name": own, "patch": { "password": "x" } })).await.is_err());
        assert!(c.call("db.deleteUser", json!({ "engine": engine, "name": own })).await.is_err());
        let gone = c.call("db.deleteUser", json!({ "engine": engine, "name": "app_user" })).await.unwrap();
        assert!(!gone["users"].as_array().unwrap().iter().any(|u| u["name"] == "app_user"), "{gone}");
        assert!(c.call("db.listUsers", json!({ "engine": engine })).await.unwrap()["users"].as_array().unwrap().iter().any(|u| u["name"] == own));
        c.call("db.drop", json!({ "engine": engine, "name": "blog" })).await.unwrap();
    }

    // Snapshots, Export .sql and Import on both engines, checked with the servers' own logins.
    for (engine, port) in [("mariadb", mysql), ("postgres", pg)] {
        let q = |db: &str, statement: &str| -> String {
            let out = if engine == "mariadb" {
                Command::new("mariadb").args(["--no-defaults", "-u", "root", "-N", "-B", "-e", statement, db]).arg(format!("--socket={}", data.join("run/mysqld.sock").display())).output().unwrap()
            } else {
                Command::new("psql").args(["-X", "-q", "-A", "-t", "-p", &port.to_string(), "-U", "postgres", "-d", db, "-v", "ON_ERROR_STOP=1", "-c", statement]).arg("-h").arg(data.join("run")).output().unwrap()
            };
            assert!(out.status.success(), "{engine} {statement}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        common::snapshot_round(&c, &data, engine, &q).await;
    }

    let root_sql = |statement: &str, pw: Option<&str>| -> Result<String, String> {
        let mut cmd = Command::new("mariadb");
        cmd.args(["--no-defaults", "-u", "root", "-N", "-B", "-e", statement]).arg(format!("--socket={}", data.join("run/mysqld.sock").display()));
        if let Some(pw) = pw {
            cmd.env("MYSQL_PWD", pw);
        }
        let out = cmd.output().unwrap();
        if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into_owned()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
    };
    common::mysql_root_password_round(&c, &data, &root_sql).await;
    common::python_badges_round(&c).await;
    assert!(c.call("services.updatePhpPatch", serde_json::json!({ "from": "8.3.6", "to": "8.3.7" })).await.unwrap_err().message.contains("comes from the system's packages"));
    // On-demand Xdebug: the distribution's PHP has no Xdebug EnvKit can find or fetch here.
    let xd = c.call("xdebug.status", serde_json::json!({})).await.unwrap();
    assert_eq!((xd["available"].clone(), xd["canInstall"].clone()), (serde_json::json!(false), serde_json::json!(false)), "{xd}");
    let e = c.call("xdebug.install", serde_json::json!({})).await.unwrap_err().message;
    assert!(e.contains("has no Xdebug") || e.contains("Install PHP first"), "{e}");

    // MySQL/MariaDB → Settings: my.ini under conf/mariadb, hand edits kept.
    let q = |db: &str, statement: &str| -> String {
        let out = Command::new("mariadb").args(["--no-defaults", "-u", "root", "-N", "-B", "-e", statement, db]).arg(format!("--socket={}", data.join("run/mysqld.sock").display())).output().unwrap();
        assert!(out.status.success(), "{statement}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    common::mysql_settings_round(&c, &q).await;
    linux_version_ops_round(&c, &data, &home, mysql).await;
    for engine in ["mysql", "postgres"] {
        common::mcp_db_round(&c, engine).await;
        common::doctor_db_round(&c, engine).await;
    }
    assert!(data.join("conf/mariadb/my.ini").is_file());

    // A PHP site uses MariaDB over TCP and sends mail; Mailpit catches it.
    c.call("sites.add", json!({ "name": "shop", "root": site })).await.unwrap();
    let ca = data.join("certs/ca.crt");
    let body = curl(&format!("--cacert {} --resolve shop.test:{https}:127.0.0.1 https://shop.test:{https}/", ca.display()));
    assert_eq!(body, "rows=1 mail=sent", "{body}");
    let mut msgs = Value::Null;
    for _ in 0..50 {
        msgs = serde_json::from_str(&curl(&format!("http://127.0.0.1:{mp}/api/v1/messages"))).unwrap();
        if msgs["total"].as_u64() == Some(1) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(msgs["messages"][0]["Subject"], "Order confirmed", "{msgs}");
    // The same mail through the daemon's Mailpit ops (what the Mail page uses).
    let list = c.call("mail.list", json!({})).await.unwrap();
    assert_eq!((list["total"].as_u64(), list["unread"].as_u64()), (Some(1), Some(1)), "{list}");
    let id = list["messages"][0]["ID"].as_str().unwrap().to_string();
    let msg = c.call("mail.get", json!({ "id": id })).await.unwrap();
    assert_eq!(msg["Text"].as_str().map(str::trim), Some("Thanks!"), "{msg}");
    assert!(c.call("mail.headers", json!({ "id": id })).await.unwrap()["Subject"].is_array());
    // The same through the Electron app's MCP mail tools.
    let l = c.call("list_mail", json!({ "limit": 5 })).await.unwrap();
    assert_eq!((l["total"].as_u64(), l["query"].clone(), l["messages"][0]["subject"].as_str()), (Some(1), Value::Null, Some("Order confirmed")), "{l}");
    assert_eq!(l["messages"][0]["id"], id.as_str());
    assert_eq!(c.call("list_mail", json!({ "query": " subject:nothing-like-this " })).await.unwrap()["messages"], json!([]));
    let m = c.call("read_mail", json!({ "id": id })).await.unwrap();
    assert_eq!((m["body"].as_str(), m["bodySource"].as_str(), m["subject"].as_str()), (Some("Thanks!"), Some("text"), Some("Order confirmed")), "{m}");
    assert!(m["headers"]["Subject"].is_array(), "{m}");
    let gone = c.call("read_mail", json!({ "id": "gone123" })).await.unwrap_err();
    assert!(gone.message.contains("No message with id \"gone123\""), "{}", gone.message);
    assert_eq!(c.call("mail.list", json!({ "query": "subject:nothing-like-this" })).await.unwrap()["messages_count"], 0);
    c.call("mail.markRead", json!({ "ids": [id] })).await.unwrap();
    assert_eq!(c.call("mail.list", json!({})).await.unwrap()["unread"], 0);
    assert!(c.call("mail.get", json!({ "id": "../../api/v1/messages" })).await.is_err());
    c.call("mail.delete", json!({})).await.unwrap();
    assert_eq!(c.call("mail.list", json!({})).await.unwrap()["total"], 0);
    assert_eq!(c.call("mail.get", json!({ "id": id })).await.unwrap(), Value::Null);

    // One-click WordPress; its installer's "New WordPress Site" mail lands in Mailpit too.
    common::wordpress_round(&c, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    common::phpmyadmin_round(&c, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    let mut subjects = vec![];
    for _ in 0..50 {
        let list = c.call("mail.list", json!({})).await.unwrap();
        subjects = list["messages"].as_array().unwrap().iter().filter_map(|m| m["Subject"].as_str().map(str::to_string)).collect();
        if !subjects.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(subjects, ["New WordPress Site"]);
    common::node_round(&c, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    common::git_round(&c).await;
    common::site_delete_round(&c, "mariadb").await;
    common::site_delete_round(&c, "postgres").await;
    // Sites → Worktrees: a branch served on its own subdomain, with a shared, cloned or empty database.
    common::worktree_round(&c, &|h, p| common::get_body(&["curl"], &ca, h, https, p), &q).await;
    common::laravel_round(&c, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    common::cli_tools_round(&c, &data, &["curl"], &ca).await;
    common::caddy_round(&c, &data, &["curl"], &ca).await;
    common::ci_bedrock_round(&c, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;

    // Restart the daemon: data stays, setup does not run again.
    let marker = data.join("data/mariadb/envkit-keep");
    std::fs::write(&marker, "x").unwrap();
    drop(c);
    daemon.terminate();
    assert!(processes_using(&data).is_empty(), "left running: {:?}", processes_using(&data));
    let daemon = Daemon::spawn(&data, &home);
    let c = Client::connect(&data.join("run/envkitd.sock"), None).await.unwrap();
    for id in ["mariadb", "postgres"] {
        start(&c, id).await;
    }
    assert!(marker.exists(), "an existing data folder was re-initialised");
    assert_eq!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap(), json!(["shop"]));
    assert_eq!(c.call("db.list", json!({ "engine": "postgres" })).await.unwrap(), json!(["shop"]));
    let rows = Command::new("mariadb")
        .args(["--no-defaults", "-u", "root", "-N", "-B", "shop", "-e", "SELECT v FROM t"])
        .arg(format!("--socket={}", data.join("run/mysqld.sock").display()))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&rows.stdout).trim(), "from-php");

    // Switching and removing a downloaded service (services/manifest.json, as Electron).
    assert!(c.call("services.setActive", json!({ "id": "mailpit", "version": "0.0.1" })).await.is_err());
    assert!(c.call("services.setActive", json!({ "id": "mariadb", "version": "11" })).await.is_err(), "a system package has no versions to switch");
    let st = c.call("services.setActive", json!({ "id": "mailpit", "version": "1.33.0" })).await.unwrap();
    let mp = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "mailpit").unwrap().clone();
    assert_eq!(mp["installed"], true, "{mp}");
    let st = c.call("services.uninstall", json!({ "id": "mailpit" })).await.unwrap();
    let mp = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "mailpit").unwrap().clone();
    assert_eq!((mp["installed"].clone(), mp["state"].clone()), (json!(false), json!("stopped")), "{mp}");
    assert!(!data.join("services/mailpit").exists());
    // The same through the Electron app's MCP tools.
    let l = c.call("install_service", json!({ "id": "mailpit", "version": "1.33.0" })).await.unwrap();
    assert!(l.as_array().unwrap().iter().any(|s| s["id"] == "mailpit" && s["installed"] == true), "{l}");
    c.call("set_active_version", json!({ "id": "mailpit", "version": "1.33.0" })).await.unwrap();
    common::mcp_service_round(&c, "mailpit", "mailpit").await;
    c.call("stop_service", json!({ "name": "mailpit" })).await.unwrap();
    let l = c.call("uninstall_service", json!({ "id": "mailpit" })).await.unwrap();
    assert!(l.as_array().unwrap().iter().any(|s| s["id"] == "mailpit" && s["installed"] == false), "{l}");

    drop(c);
    daemon.terminate();
    let left: Vec<String> = processes_using(&data);
    assert!(left.is_empty(), "left running: {left:?}");
    let _: PathBuf = data;
}

/// The version ops of the Services, PHP and MySQL pages on Linux, where PHP and MariaDB come from
/// the distribution's packages (one MariaDB, the PHP versions /usr/sbin/php-fpm* has). The
/// Electron app has no Linux build: these are the Rust engine's Linux answers (a refusal where a
/// download-based action has nothing to act on), checked through the ops and the MCP tools.
async fn linux_version_ops_round(c: &Client, data: &Path, home: &Path, mysql: u16) {
    let err = |r: Result<Value, envkitd::client::RpcError>| r.map(|v| panic!("expected an error, got {v}")).unwrap_err().message;
    let svc = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned();

    // MySQL → versions: the distribution's MariaDB is the one installed version, so starting
    // and stopping it is the main server (Electron's startMysqlVersion on the active version).
    let st = c.call("status", json!({})).await.unwrap();
    let maria = svc(&st, "mariadb").unwrap();
    let version = maria["version"].as_str().unwrap_or_else(|| panic!("no MariaDB version: {maria}")).to_string();
    assert_eq!(maria["state"], "running", "{maria}");
    let st = c.call("mysql.stopVersion", json!({ "version": version })).await.unwrap();
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "stopped", "{st}");
    let st = c.call("mysql.startVersion", json!({ "version": version })).await.unwrap();
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "running", "{st}");
    let st = c.call("stop_mysql_version", json!({ "version": version })).await.unwrap();
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "stopped", "{st}");
    let st = c.call("start_mysql_version", json!({ "version": version })).await.unwrap_or_else(|e| panic!("start_mysql_version: {}", e.message));
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "running", "{st}");
    assert_eq!(err(c.call("mysql.startVersion", json!({ "version": "10.6.99" })).await), "MariaDB 10.6.99 is not installed");
    assert_eq!(err(c.call("start_mysql_version", json!({ "version": "10.6.99" })).await), "MariaDB 10.6.99 is not installed");
    // Stopping a version that isn't running only clears its autostart: no error, the main server stays.
    let st = c.call("mysql.stopVersion", json!({ "version": "10.6.99" })).await.unwrap();
    assert_eq!(svc(&st, "mariadb").unwrap()["state"], "running", "{st}");
    let up = std::process::Command::new("mariadb").args(["--no-defaults", "-h", "127.0.0.1", "-P", &mysql.to_string(), "-u", "root", "-N", "-B", "-e", "SELECT 1"]).output().unwrap();
    assert!(up.status.success(), "MariaDB answers after the restart: {}", String::from_utf8_lossy(&up.stderr));

    // PHP → Make default: the newest php-fpm is the default here; a site is pinned instead.
    let php = svc(&c.call("status", json!({})).await.unwrap(), "php").unwrap();
    let pv = php["version"].as_str().unwrap_or_else(|| panic!("no PHP version: {php}")).to_string();
    let refused = "Here the newest installed PHP is the default; pin a site to another version instead";
    assert_eq!(err(c.call("php.setDefault", json!({ "version": pv })).await), refused);
    assert_eq!(err(c.call("set_default_php", json!({ "version": pv })).await), refused);
    // PHP → Refresh build and PECL: the distribution's PHP is updated with apt, not by EnvKit.
    let apt = "Here PHP comes from the system's packages; update it with the package manager";
    assert_eq!(err(c.call("php.refreshBuild", json!({})).await), apt);
    assert_eq!(err(c.call("refresh_php_build", json!({ "version": pv })).await), apt);
    assert_eq!(err(c.call("refresh_php_build", json!({ "version": "5.6.40" })).await), "PHP 5.6.40 is not installed");
    assert_eq!(c.call("php.peclInstallable", json!({})).await.unwrap(), Value::Null, "no PECL list for a system PHP");
    assert_eq!(err(c.call("install_php_extension", json!({ "name": "redis" })).await), envkit_core::services::pecl::PECL_LINUX);
    assert_eq!(err(c.call("php.installPecl", json!({ "name": "redis" })).await), envkit_core::services::pecl::PECL_LINUX);
    // Services → Update: PHP and MariaDB come from the packages; Mailpit (a download) moves
    // between offered versions, the active one again is a no-op.
    assert_eq!(err(c.call("services.update", json!({ "id": "php", "version": pv })).await), "PHP-FPM comes from the system's packages, not a download");
    // Uninstall is refused the same way, and the status
    // says so up front, so Service → Settings offers neither Update nor Uninstall for it.
    assert_eq!(err(c.call("services.uninstall", json!({ "id": "php", "version": pv })).await), "PHP-FPM comes from the system's packages, not a download");
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((svc(&st, "php").unwrap()["systemPackages"].clone(), svc(&st, "mailpit").unwrap()["systemPackages"].clone()), (json!(true), json!(false)), "{st}");
    let mp = svc(&c.call("services.update", json!({ "id": "mailpit", "version": "1.33.0" })).await.unwrap(), "mailpit").unwrap();
    assert_eq!((mp["installed"].clone(), mp["version"].clone(), mp["state"].clone()), (json!(true), json!("1.33.0"), json!("running")), "{mp}");
    // A version that was never released: GitHub is asked for it, and the running one stays.
    let e = err(c.call("services.update", json!({ "id": "mailpit", "version": "0.0.1" })).await);
    assert!(e.contains("0.0.1"), "{e}");
    let mp = svc(&c.call("status", json!({})).await.unwrap(), "mailpit").unwrap();
    assert_eq!((mp["version"].clone(), mp["state"].clone()), (json!("1.33.0"), json!("running")), "{mp}");
    // A version this build doesn't offer but that is installed (the classic app's Mailpit 1.30.3
    // on Windows, asked for again by onboarding): a no-op, not "not offered".
    let classic = data.join("services").join("mailpit").join("0.0.2");
    std::fs::create_dir_all(&classic).unwrap();
    let again = c.call("services.install", json!({ "id": "mailpit", "version": "0.0.2" })).await.unwrap();
    assert_eq!(again["alreadyInstalled"], true, "{again}");
    std::fs::remove_dir_all(&classic).unwrap();
    let e = err(c.call("services.install", json!({ "id": "mailpit", "version": "0.0.2" })).await);
    assert!(e.contains("0.0.2"), "{e}");
    assert_eq!(err(c.call("services.update", json!({ "id": "mailpit", "version": " " })).await), "A version is required");

    // Databases → Open in: no desktop client on Linux (HeidiSQL is Windows-only, TablePlus has
    // no Linux build EnvKit can find); the refusals are the Electron app's words.
    common::db_clients_round(c, data, home, mysql).await;
    let list = c.call("databases.listClients", json!({})).await.unwrap();
    assert!(list.as_array().unwrap().iter().all(|x| x["available"] == false), "{list}");
    assert_eq!(err(c.call("databases.installClient", json!({ "clientId": "heidisql" })).await), "HeidiSQL is Windows-only.");
    assert_eq!(err(c.call("databases.openClient", json!({ "engine": "mysql", "clientId": "tableplus", "database": "shop" })).await), "TablePlus isn't installed — install it, then try again.");
    assert_eq!(err(c.call("databases.openClient", json!({ "engine": "postgres", "clientId": "heidisql" })).await), "HeidiSQL isn't installed — install it, then try again.");
    assert_eq!(err(c.call("databases.openClient", json!({ "engine": "mysql", "clientId": "dbeaver" })).await), "Unknown database client: dbeaver");
}
