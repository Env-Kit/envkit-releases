//! Oracle MySQL 8 next to MariaDB, and Laragon's MySQL 8 import route, end to end through the
//! daemon with REAL servers (macOS and Windows; Linux runs the distribution's MariaDB only).
//!
//! 1. `oracle_mysql_runs_next_to_mariadb_and_serves_the_databases_page`: MariaDB 11.8 (the
//!    default) and Oracle MySQL 8.4 install from EnvKit's mirror side by side. The Oracle version
//!    is set up with `mysqld --initialize-insecure` (root with an empty password, reachable over
//!    TCP), runs as an extra instance next to the main MariaDB, is made the active version (its
//!    own data folder), then serves the Databases page (databases, users with real logins,
//!    snapshots / export / import, Settings with a restart and a port move) while MariaDB runs as
//!    the extra instance; switching back finds MariaDB's own data.
//! 2. `laragon_mysql8_databases_arrive_through_a_temp_server_and_from_a_live_one`: a fake
//!    Laragon whose `bin\mysql\mysql-8.x\` is a copy of that real Oracle MySQL (bin/lib/share,
//!    with the `.exe` names the detector wants), its my.ini naming a free port, and a data folder
//!    made by its own mysqld and seeded (tables with rows, MyISAM, a stored procedure, non-ASCII
//!    text). `sites.migrateLaragon` dumps it through the flow's own temp server (family `mysql`:
//!    `--set-gtid-purged`, `--column-statistics` and the MySQL→MariaDB rewrite) into EnvKit's
//!    MariaDB, then again from the source left running on its my.ini port (the live probe).
//!
//! Test-only environment: `ENVKIT_IMPORT_NO_INSTALL` (nothing else gets downloaded),
//! `ENVKIT_TEST_NO_WEBSERVER_CHECK`, `ENVKIT_TEST_COMPETING_ROOT` (nothing outside the tmp dir is
//! ever ended). Needs network the first time (~30 MB + ~50 MB on macOS, ~100 MB + ~260 MB on
//! Windows) unless `ENVKIT_DOWNLOAD_CACHE` holds the archives.
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Downloads, and the flow's temp server prefers port 33071: one test at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The default MariaDB (the catalog's last entry on this OS).
const MARIADB: &str = if cfg!(windows) { "11.8.10" } else { "11.8.9" };
/// The Oracle MySQL the tests install (an LTS the catalog offers on this OS).
const ORACLE: &str = if cfg!(windows) { "8.4.3" } else { "8.4.11" };

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// One installed version's own folder (the one holding `bin/`).
fn version_root(data: &Path, version: &str) -> PathBuf {
    let dir = data.join("services").join("mysql").join(version);
    if dir.join("bin").is_dir() {
        return dir;
    }
    std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.join("bin").is_dir()).unwrap_or_else(|| panic!("no bin/ under {}", dir.display()))
}

fn run_sql(client: &Path, conn: &[String], db: Option<&str>, sql: &str) -> Result<String, String> {
    let mut cmd = Command::new(client);
    // The SQL goes in on stdin as UTF-8: a Windows command line is in the ANSI code page and
    // would turn the emoji of the seed data into "?".
    cmd.arg("--no-defaults").args(conn).args(["--connect-timeout=5", "--default-character-set=utf8mb4", "-N", "-B"]);
    if let Some(d) = db {
        cmd.arg(d);
    }
    let mut child = cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        stdin.write_all(sql.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn tcp(port: u16, user: &str, password: Option<&str>) -> Vec<String> {
    let mut a = vec!["--protocol=TCP".into(), "-h".into(), "127.0.0.1".into(), "-P".into(), port.to_string(), "-u".into(), user.into()];
    if let Some(p) = password {
        a.push(format!("-p{p}"));
    }
    a
}

/// root the way EnvKit connects: TCP on Windows, the server's socket in `<data>/run` elsewhere.
fn root_conn(data: &Path, port: u16, sock: &str) -> Vec<String> {
    if cfg!(windows) {
        tcp(port, "root", None)
    } else {
        vec!["-u".into(), "root".into(), format!("--socket={}", data.join("run").join(sock).display())]
    }
}

fn service(st: &Value, id: &str) -> Option<Value> {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned()
}

fn listens(port: u16) -> bool {
    envkit_platform::current().listeners().unwrap().iter().any(|l| l.port == port)
}

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    port: u16,
    daemon: common::Daemon,
    c: envkitd::client::Client,
}

/// A daemon on a throwaway data dir with free ports, MariaDB 11.8 installed and running and
/// Oracle MySQL installed next to it (not running).
async fn start_env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    // macOS: /var → /private/var. The live probe compares the server's real datadir with the
    // path the detector read.
    let root = if cfg!(windows) { tmp.path().to_path_buf() } else { std::fs::canonicalize(tmp.path()).unwrap() };
    let (data, home) = (root.join("data"), root.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let port = common::free_port();
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n[services.php]\nport = {}\n[services.mysql]\nport = {port}\n",
            common::free_port(),
            common::free_port(),
            common::free_port()
        ),
    )
    .unwrap();
    let one = PathBuf::from("1");
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_TEST_NO_WEBSERVER_CHECK", &one), ("ENVKIT_TEST_COMPETING_ROOT", &root), ("ENVKIT_IMPORT_NO_INSTALL", &one)];
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;

    let st = c.call("status", json!({})).await.unwrap();
    let offered: Vec<String> = service(&st, "mariadb").unwrap()["installableVersions"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    let want: &[&str] = if cfg!(windows) { &["5.7.44", "8.0.40", "8.4.3", "9.7.2", "10.11.20", "11.4.14", "12.3.4", "13.0.2", MARIADB] } else { &["8.0.46", "8.4.11", "10.11.19", MARIADB] };
    assert_eq!(offered, want, "Oracle MySQL is offered next to MariaDB");

    let t = Instant::now();
    let r = c.call("services.install", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("install: {e}"));
    assert_eq!((r["service"]["installed"].clone(), r["service"]["version"].clone()), (json!(true), json!(MARIADB)), "the default stays MariaDB: {r}");
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    let r = c.call("services.install", json!({ "id": "mariadb", "version": ORACLE })).await.unwrap_or_else(|e| panic!("install {ORACLE}: {e}"));
    assert!(r["note"].as_str().is_some_and(|n| n.contains("side by side")), "{r}");
    let main = service(&c.call("status", json!({})).await.unwrap(), "mariadb").unwrap();
    assert_eq!((main["version"].clone(), main["state"].clone()), (json!(MARIADB), json!("running")), "MariaDB stays active: {main}");
    eprintln!("installed MariaDB {MARIADB} + MySQL {ORACLE} in {:.1}s", t.elapsed().as_secs_f32());
    Env { _tmp: tmp, root, data, port, daemon, c }
}

impl Env {
    fn mariadb_client(&self) -> PathBuf {
        version_root(&self.data, MARIADB).join("bin").join(exe("mariadb"))
    }

    /// SQL in EnvKit's main server (MariaDB in the import test) as root.
    fn envkit_sql(&self, sql: &str) -> String {
        run_sql(&self.mariadb_client(), &root_conn(&self.data, self.port, "mysqld.sock"), None, sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    /// daemon.stop, then the daemon must exit and leave nothing listening on the main port.
    async fn finish(self) {
        let Env { _tmp, port, mut daemon, c, .. } = self;
        c.call("daemon.stop", json!({})).await.unwrap();
        drop(c);
        let until = Instant::now() + Duration::from_secs(40);
        while daemon.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "daemon did not exit after daemon.stop");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!listens(port), "MySQL left running");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oracle_mysql_runs_next_to_mariadb_and_serves_the_databases_page() {
    let _serial = SERIAL.lock().await;
    let e = start_env().await;
    let (c, data, main_port) = (&e.c, e.data.clone(), e.port);
    let oracle_root = version_root(&data, ORACLE);
    let oracle_client = oracle_root.join("bin").join(exe("mysql"));
    let status = || async { c.call("status", json!({})).await.unwrap() };
    assert!(!oracle_root.join("data").exists(), "nothing is set up before the first start");

    // Oracle MySQL as an extra instance: set up by mysqld --initialize-insecure on its first start.
    let st = c.call("mysql.startVersion", json!({ "version": ORACLE })).await.unwrap_or_else(|e| panic!("startVersion: {e}"));
    let inst = service(&st, &format!("mysql-{ORACLE}")).unwrap_or_else(|| panic!("no instance in {st}"));
    assert_eq!((inst["state"].clone(), inst["label"].clone()), (json!("running"), json!(format!("MySQL {ORACLE}"))), "{inst}");
    let port: u16 = inst["port"].as_str().unwrap().parse().unwrap();
    let odata = oracle_root.join("data");
    assert!(odata.join("mysql.ibd").is_file() && !odata.join("aria_log_control").exists(), "an Oracle MySQL data folder");
    assert!(!oracle_root.join(".envkit-grant-root.sql").exists(), "the grant file is removed");
    let inst_sock = format!("mysqld-{ORACLE}.sock");
    let oq = |p: u16, sock: &str, sql: &str| run_sql(&oracle_client, &root_conn(&data, p, sock), None, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    assert!(oq(port, &inst_sock, "SELECT VERSION()").starts_with(ORACLE));
    // root with an empty password over TCP too (skip-name-resolve makes that root@127.0.0.1).
    assert_eq!(run_sql(&oracle_client, &tcp(port, "root", None), None, "SELECT CURRENT_USER()").unwrap(), "root@127.0.0.1");
    assert_eq!(oq(port, &inst_sock, "SELECT COUNT(*) FROM mysql.user WHERE user='root' AND host IN ('127.0.0.1','::1','%','localhost')"), "3", "none from another computer");
    // The X Plugin never takes 33060 for an instance on a port with no ×10.
    assert_ne!(oq(port, &inst_sock, "SELECT IFNULL((SELECT PLUGIN_STATUS FROM information_schema.PLUGINS WHERE PLUGIN_NAME='mysqlx'), 'none')"), "ACTIVE");
    // …while the main MariaDB keeps answering.
    let mq = |sql: &str| run_sql(&e.mariadb_client(), &root_conn(&data, main_port, "mysqld.sock"), None, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    assert!(mq("SELECT VERSION()").starts_with(MARIADB));
    mq("CREATE DATABASE only_on_mariadb");
    oq(port, &inst_sock, "CREATE DATABASE only_on_oracle");
    let s = c.call("mysql.settings", json!({ "version": ORACLE })).await.unwrap();
    assert_eq!(s["port"], json!(port), "{s}");
    assert!(PathBuf::from(s["iniPath"].as_str().unwrap()).starts_with(&oracle_root), "its own my.ini: {s}");

    // Made the active version: the main server is now Oracle MySQL on its own data folder.
    c.call("mysql.stopVersion", json!({ "version": ORACLE })).await.unwrap();
    let st = c.call("services.setActive", json!({ "id": "mariadb", "version": ORACLE })).await.unwrap_or_else(|e| panic!("setActive: {e}"));
    let main = service(&st, "mariadb").unwrap();
    assert_eq!((main["version"].clone(), main["state"].clone()), (json!(ORACLE), json!("running")), "{main}");
    let q = |db: &str, sql: &str| -> String { run_sql(&oracle_client, &root_conn(&data, main_port, "mysqld.sock"), Some(db), sql).unwrap_or_else(|e| panic!("{sql}: {e}")) };
    assert!(q("mysql", "SELECT VERSION()").starts_with(ORACLE));
    assert_eq!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap(), json!(["only_on_oracle"]), "the Oracle version's own data");

    // The Databases page against it.
    c.call("db.drop", json!({ "engine": "mariadb", "name": "only_on_oracle" })).await.unwrap();
    for name in ["shop", "blog"] {
        c.call("db.create", json!({ "engine": "mariadb", "name": name })).await.unwrap();
    }
    assert_eq!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap(), json!(["blog", "shop"]));
    assert!(c.call("db.drop", json!({ "engine": "mariadb", "name": "mysql" })).await.is_err());
    let login = |db: &str, sql: &str, pw: &str| run_sql(&oracle_client, &tcp(main_port, "app_user", Some(pw)), Some(db), sql).is_ok();
    let password = "pa'ss w0rd";
    let made = c
        .call("db.createUser", json!({ "engine": "mariadb", "input": { "name": "app_user", "password": password, "grants": [{ "database": "shop", "access": "full" }, { "database": "blog", "access": "read" }] } }))
        .await
        .unwrap_or_else(|e| panic!("createUser: {e}"));
    let users = made["users"].as_array().unwrap();
    let app = users.iter().find(|u| u["name"] == "app_user").unwrap();
    assert_eq!(app["grants"], json!([{ "database": "blog", "access": "read" }, { "database": "shop", "access": "full" }]), "{made}");
    for system in ["root", "mysql.sys", "mysql.session", "mysql.infoschema"] {
        assert!(users.iter().any(|u| u["name"] == system && u["protected"] == true), "{system}: {made}");
    }
    assert!(login("shop", "CREATE TABLE t (id int)", password), "full rights on shop");
    assert!(!login("blog", "CREATE TABLE t (id int)", password), "read-only on blog");
    assert!(login("blog", "SELECT 1", password) && !login("shop", "SELECT 1", "wrong"));
    c.call("db.updateUser", json!({ "engine": "mariadb", "name": "app_user", "patch": { "password": "n3w", "grants": [{ "database": "shop", "access": "read" }] } })).await.unwrap();
    assert!(login("shop", "SELECT 1", "n3w") && !login("shop", "SELECT 1", password));
    assert!(!login("shop", "CREATE TABLE t2 (id int)", "n3w") && !login("blog", "SELECT 1", "n3w"), "grants changed");
    assert!(c.call("db.deleteUser", json!({ "engine": "mariadb", "name": "mysql.sys" })).await.is_err());
    let gone = c.call("db.deleteUser", json!({ "engine": "mariadb", "name": "app_user" })).await.unwrap();
    assert!(!gone["users"].as_array().unwrap().iter().any(|u| u["name"] == "app_user"));
    q("shop", "DROP TABLE t");
    common::snapshot_round(c, &data, "mariadb", &q).await;
    common::mysql_settings_round(c, &q).await;

    // MariaDB now runs as the extra instance next to the Oracle main server.
    let st = c.call("mysql.startVersion", json!({ "version": MARIADB })).await.unwrap_or_else(|e| panic!("startVersion {MARIADB}: {e}"));
    let inst = service(&st, &format!("mysql-{MARIADB}")).unwrap_or_else(|| panic!("{st}"));
    assert_eq!((inst["state"].clone(), inst["label"].clone()), (json!("running"), json!(format!("MariaDB {MARIADB}"))), "{inst}");
    let mport: u16 = inst["port"].as_str().unwrap().parse().unwrap();
    let mi = |sql: &str| run_sql(&e.mariadb_client(), &root_conn(&data, mport, &format!("mysqld-{MARIADB}.sock")), None, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    assert!(mi("SELECT VERSION()").starts_with(MARIADB));
    assert!(mi("SHOW DATABASES").lines().any(|l| l == "only_on_mariadb"), "MariaDB's own data");
    assert!(q("mysql", "SELECT VERSION()").starts_with(ORACLE), "the Oracle main server keeps running");
    c.call("mysql.stopVersion", json!({ "version": MARIADB })).await.unwrap();

    // Back to MariaDB: its data is where it was, Oracle's stays in its own folder.
    let st = c.call("services.setActive", json!({ "id": "mariadb", "version": MARIADB })).await.unwrap();
    assert_eq!(service(&st, "mariadb").unwrap()["version"], json!(MARIADB));
    assert!(mq("SHOW DATABASES").lines().any(|l| l == "only_on_mariadb") && !mq("SHOW DATABASES").lines().any(|l| l == "shop"));
    assert!(odata.join("shop").is_dir());

    // An Oracle main server stops cleanly (TERM / its shutdown event), well within the 20 s.
    c.call("services.setActive", json!({ "id": "mariadb", "version": ORACLE })).await.unwrap();
    let t = Instant::now();
    let s = c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    assert_eq!((s["state"].clone(), s["reason"].clone()), (json!("stopped"), Value::Null), "{s}");
    assert!(t.elapsed().as_secs() < 15, "stop took {:?}: not a clean shutdown", t.elapsed());
    assert!(!listens(main_port));
    assert!(std::fs::read_to_string(odata.join("mysql-error.log")).unwrap().contains("Shutdown complete"), "a clean shutdown");
    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    assert_eq!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap(), json!(["blog", "shop"]), "not set up again over its data");
    assert!(service(&status().await, "mariadb").unwrap()["version"] == json!(ORACLE));
    e.finish().await;
}

/// A source server this test started (seeding, or Laragon left running). Shut down cleanly by
/// `stop`, killed if a failed assertion drops it first.
struct Server {
    child: Child,
    port: u16,
    client: PathBuf,
    admin: PathBuf,
}

impl Server {
    fn start(ver_root: &Path, data_dir: &Path, port: u16, socket: &Path, log: &Path) -> Server {
        let bin = ver_root.join("bin");
        let mut cmd = Command::new(bin.join("mysqld.exe"));
        cmd.arg("--no-defaults")
            .arg(format!("--basedir={}", ver_root.display()))
            .arg(format!("--datadir={}", data_dir.display()))
            .arg(format!("--port={port}"))
            .arg("--bind-address=127.0.0.1")
            .arg("--mysqlx=0")
            .arg(format!("--log-error={}", log.display()))
            .arg(format!("--pid-file={}", log.with_extension("pid").display()));
        if cfg!(unix) {
            cmd.arg(format!("--socket={}", socket.display()));
        }
        let child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let mut s = Server { child, port, client: bin.join("mysql.exe"), admin: bin.join(exe("mysqladmin")) };
        let until = Instant::now() + Duration::from_secs(120);
        while s.sql("SELECT 1").is_err() {
            assert!(s.child.try_wait().unwrap().is_none(), "source server exited: {}", std::fs::read_to_string(log).unwrap_or_default());
            assert!(Instant::now() < until, "source server never answered: {}", std::fs::read_to_string(log).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(200));
        }
        s
    }

    fn sql(&self, sql: &str) -> Result<String, String> {
        run_sql(&self.client, &tcp(self.port, "root", None), None, sql)
    }

    fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none() && self.sql("SELECT 1").is_ok()
    }

    fn stop(mut self) {
        let out = Command::new(&self.admin).arg("--no-defaults").args(tcp(self.port, "root", None)).arg("shutdown").output().unwrap();
        assert!(out.status.success(), "shutdown: {}", String::from_utf8_lossy(&out.stderr));
        let until = Instant::now() + Duration::from_secs(60);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "source server did not exit");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

const SEED: &str = "CREATE DATABASE shop_db; \
    CREATE TABLE shop_db.orders (id INT PRIMARY KEY, item VARCHAR(40)) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4; \
    INSERT INTO shop_db.orders VALUES (1, 'apple'), (2, 'pear'), (3, 'café ☕'); \
    CREATE PROCEDURE shop_db.order_count() SELECT COUNT(*) FROM shop_db.orders; \
    CREATE DATABASE blog_db; \
    CREATE TABLE blog_db.posts (id INT PRIMARY KEY, title VARCHAR(40)) ENGINE=MyISAM; \
    INSERT INTO blog_db.posts VALUES (1, 'hello');";

/// A copy (never a hard link: a running server may report any link as its path; on APFS a copy is
/// a clone and costs no disk) of a whole install tree.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let ft = e.file_type().unwrap();
        if ft.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&src).unwrap(), &dst).unwrap();
        } else if ft.is_dir() {
            copy_tree(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).unwrap_or_else(|e| panic!("copy {} → {}: {e}", src.display(), dst.display()));
        }
    }
}

/// Every file under `dir` (relative path → content hash).
fn digest(dir: &Path) -> BTreeMap<String, u64> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, u64>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                walk(base, &p, out);
            } else {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                std::fs::read(&p).unwrap().hash(&mut h);
                out.insert(p.strip_prefix(base).unwrap().display().to_string(), h.finish());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// The user databases' files of a source data folder (what the import must only read).
fn user_db_digest(data_dir: &Path) -> BTreeMap<String, BTreeMap<String, u64>> {
    ["shop_db", "blog_db"].iter().map(|d| (d.to_string(), digest(&data_dir.join(d)))).collect()
}

fn strs(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v.as_array().unwrap_or_else(|| panic!("not an array: {v}")).iter().map(|s| s.as_str().unwrap().to_string()).collect();
    out.sort();
    out
}

fn has_line(r: &Value, line: &str) -> bool {
    r["progress"].as_array().unwrap().iter().any(|l| l == line)
}

fn has_prefix(r: &Value, prefix: &str) -> bool {
    r["progress"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().starts_with(prefix))
}

fn ini_path(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn laragon_mysql8_databases_arrive_through_a_temp_server_and_from_a_live_one() {
    let _serial = SERIAL.lock().await;
    let e = start_env().await;

    // The fake Laragon: `bin\mysql\mysql-<ver>-winx64\` is a copy of the real Oracle MySQL.
    let lar = e.root.join("laragon");
    let ver_root = lar.join("bin").join("mysql").join(format!("mysql-{ORACLE}-winx64"));
    let installed = version_root(&e.data, ORACLE);
    for part in ["bin", "lib", "share"] {
        if installed.join(part).is_dir() {
            copy_tree(&installed.join(part), &ver_root.join(part));
        }
    }
    let bin = ver_root.join("bin");
    for name in ["mysqld", "mysqldump", "mysql"] {
        if !bin.join(format!("{name}.exe")).exists() {
            std::fs::copy(bin.join(name), bin.join(format!("{name}.exe"))).unwrap();
        }
    }
    let src = lar.join("data").join("mysql-8.4");
    let lport = common::free_port();
    std::fs::write(ver_root.join("my.ini"), format!("[client]\nport={lport}\n[mysqld]\ndatadir={}\nport={lport}\n", ini_path(&src))).unwrap();
    std::fs::create_dir_all(lar.join("www").join("shop")).unwrap();

    // Its data folder, made by its own mysqld (as Laragon does) and seeded.
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    let out = Command::new(bin.join("mysqld.exe"))
        .args(["--no-defaults", &format!("--basedir={}", ver_root.display()), &format!("--datadir={}", src.display()), "--initialize-insecure"])
        .output()
        .unwrap();
    assert!(out.status.success(), "initialize: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let seed = Server::start(&ver_root, &src, common::free_port(), &e.root.join("seed.sock"), &e.root.join("seed.err"));
    seed.sql(SEED).unwrap();
    let source_collation = "SELECT TABLE_COLLATION FROM information_schema.TABLES WHERE TABLE_SCHEMA='shop_db' AND TABLE_NAME='orders'";
    assert_eq!(seed.sql(source_collation).unwrap(), "utf8mb4_0900_ai_ci", "a MySQL 8 table, which the dump rewrite changes");
    seed.stop();
    let before = user_db_digest(&src);
    let tmp = e.data.join("services").join(".cache").join("laragon-dbimport");

    let assert_seed_arrived = |extra: Option<&str>| {
        let dbs: Vec<String> = e.envkit_sql("SHOW DATABASES").lines().map(str::to_string).collect();
        assert!(dbs.contains(&"shop_db".to_string()) && dbs.contains(&"blog_db".to_string()), "{dbs:?}");
        let mut want = "1\tapple\n2\tpear\n3\tcafé ☕".to_string();
        if let Some(x) = extra {
            want.push_str(&format!("\n4\t{x}"));
        }
        assert_eq!(e.envkit_sql("SELECT id, item FROM shop_db.orders ORDER BY id"), want);
        assert_eq!(e.envkit_sql("SELECT title FROM blog_db.posts"), "hello");
        assert_eq!(e.envkit_sql("SELECT ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA='shop_db'"), "order_count");
        assert!(e.envkit_sql("SELECT VERSION()").starts_with(MARIADB), "imported into EnvKit's MariaDB");
        // The MySQL→MariaDB rewrite ran: MySQL 8's utf8mb4_0900_ai_ci became utf8mb4_general_ci.
        assert_eq!(e.envkit_sql("SELECT TABLE_COLLATION FROM information_schema.TABLES WHERE TABLE_SCHEMA='shop_db' AND TABLE_NAME='orders'"), "utf8mb4_general_ci");
    };

    // Laragon's MySQL is not running: the flow starts its own mysqld on a temp port and dumps.
    let r = e.c.call("sites.migrateLaragon", json!({ "projectsDir": lar.join("www"), "root": lar })).await.unwrap();
    assert_eq!(strs(&r["added"]), ["shop"], "{r}");
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    assert!(has_line(&r, &format!("Detected Laragon: PHP none · mysql {ORACLE} (2 db)")), "the MySQL family: {r}");
    for l in ["Starting Laragon MySQL to read databases…", "Stopping Laragon MySQL…"] {
        assert!(has_line(&r, l), "{l}: {r}");
    }
    assert!(has_prefix(&r, "Exporting shop_db (") && has_prefix(&r, "Importing blog_db ("), "{r}");
    assert!(!has_line(&r, "Using the running Laragon MySQL…"), "{r}");
    assert_eq!(service(&e.c.call("status", json!({})).await.unwrap(), "mariadb").unwrap()["state"], "running");
    assert_seed_arrived(None);
    assert_eq!(user_db_digest(&src), before, "Laragon's databases are only read");
    assert!(!tmp.exists(), "temp dir removed");
    // The temp server is gone: nothing runs on the source's data folder, so a server can start on it.

    // Laragon's MySQL running on its my.ini port (and changed since): dumped from as it is, never
    // stopped, no temp server.
    for db in ["blog_db", "shop_db"] {
        e.c.call("db.drop", json!({ "engine": "mariadb", "name": db })).await.unwrap();
    }
    let mut live = Server::start(&ver_root, &src, lport, &e.root.join("live.sock"), &e.root.join("live.err"));
    live.sql("INSERT INTO shop_db.orders VALUES (4, 'live')").unwrap();
    let r = e.c.call("sites.migrateLaragon", json!({ "projectsDir": lar.join("www"), "root": lar })).await.unwrap();
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    assert!(has_line(&r, "Using the running Laragon MySQL…"), "the live probe found it on port {lport}: {r}");
    assert!(!has_line(&r, "Starting Laragon MySQL to read databases…") && !has_line(&r, "Stopping Laragon MySQL…"), "{r}");
    assert_seed_arrived(Some("live"));
    assert!(live.running(), "the user's running Laragon MySQL is never stopped");
    live.stop();
    assert!(!tmp.exists());
    e.finish().await;
}
