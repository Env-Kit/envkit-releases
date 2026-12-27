//! Import from Laragon / XAMPP / WampServer with REAL databases, end to end through the daemon.
//!
//! The destination is EnvKit's own MariaDB (installed from EnvKit's mirror on macOS/Windows,
//! the distribution's server on Linux) in a throwaway data dir. Each source is a second, separate
//! real server: a fake Laragon / XAMPP / WampServer folder whose `mysqld.exe`, `mysqldump.exe` and
//! `mysql.exe` (the detectors look for those names on every OS) are hard links (or copies) of that
//! same MariaDB's programs, with its own my.ini and a data folder made by its own
//! `mariadb-install-db` and seeded with tables, rows, a stored procedure and non-ASCII text.
//!
//! Covered, per source:
//!  - Laragon MariaDB → EnvKit MariaDB: the whole data folder is copied (EnvKit's server is
//!    stopped first and started again); a second run leaves EnvKit's databases alone.
//!  - XAMPP and WampServer (MariaDB engine), source NOT running: their own mysqld is started
//!    read-only (`--innodb-read-only`) on a temp port, dumped, stopped; the source data folder is
//!    unchanged (Aria's log files aside, which any start touches); the temp dir is removed.
//!  - The same sources running: dumped live, never stopped.
//!  - A source that needs MariaDB and PHP while EnvKit has neither (macOS/Windows): the import
//!    installs both from the mirrored catalog, then imports into the MariaDB it just installed.
//!
//! Laragon's MySQL 8/9 dump route (Oracle MySQL's own mysqldump, `--set-gtid-purged` /
//! `--column-statistics`, the live probe on the port Laragon's my.ini names) runs with a real
//! Oracle MySQL in `importers_mysql_e2e.rs` (macOS/Windows).
//!
//! Test-only environment: `ENVKIT_IMPORT_NO_INSTALL` in the tests that install MariaDB
//! themselves (so a fake PHP folder never triggers a download), `ENVKIT_TEST_NO_WEBSERVER_CHECK`
//! (nginx is not installed here; it only gates site serving, not the database step),
//! `ENVKIT_TEST_COMPETING_ROOT` (nothing outside the tmp dir is ever ended).
//! Needs network the first time (or `ENVKIT_DOWNLOAD_CACHE`); on Linux it needs the distribution's
//! MariaDB and skips without it.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// The temp servers of the flows all prefer port 33071: one test at a time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The label the fake installs carry (only shown in progress lines).
const VER: &str = "11.8.9";

/// A real MariaDB's programs.
#[derive(Clone)]
struct Bins {
    /// The install folder holding `bin/` (macOS/Windows), linked whole into a fake `bin/`.
    install: Option<PathBuf>,
    basedir: PathBuf,
    server: PathBuf,
    dump: PathBuf,
    client: PathBuf,
    admin: PathBuf,
    install_db: PathBuf,
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The installed server's own folder (the one holding `bin/`), as in mariadb_e2e.
fn install_root(data: &Path) -> PathBuf {
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    let dir = PathBuf::from(manifest["mysql"]["path"].as_str().unwrap_or_else(|| panic!("no mysql record: {manifest}")));
    if dir.join("bin").is_dir() {
        return dir;
    }
    std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.join("bin").is_dir()).unwrap()
}

fn bins_of_install(root: &Path) -> Bins {
    let bin = root.join("bin");
    let pick = |names: &[&str]| names.iter().map(|n| bin.join(exe(n))).find(|p| p.exists()).unwrap_or_else(|| panic!("none of {names:?} in {}", bin.display()));
    Bins {
        install: Some(root.to_path_buf()),
        basedir: root.to_path_buf(),
        server: pick(&["mariadbd", "mysqld"]),
        dump: pick(&["mariadb-dump", "mysqldump"]),
        client: pick(&["mariadb", "mysql"]),
        admin: pick(&["mariadb-admin", "mysqladmin"]),
        install_db: pick(&["mariadb-install-db", "mysql_install_db"]),
    }
}

/// The distribution's MariaDB (Linux), or None when it isn't installed.
fn linux_bins() -> Option<Bins> {
    let first = |c: &[&str]| c.iter().map(PathBuf::from).find(|p| p.exists());
    Some(Bins {
        install: None,
        basedir: PathBuf::from("/usr"),
        server: first(&["/usr/sbin/mariadbd", "/usr/sbin/mysqld"])?,
        dump: first(&["/usr/bin/mariadb-dump", "/usr/bin/mysqldump"])?,
        client: first(&["/usr/bin/mariadb", "/usr/bin/mysql"])?,
        admin: first(&["/usr/bin/mariadb-admin", "/usr/bin/mysqladmin"])?,
        install_db: first(&["/usr/bin/mariadb-install-db", "/usr/bin/mysql_install_db"])?,
    })
}

/// A path as it goes into a my.ini: MariaDB reads `\` as an escape, so Windows paths use `/`
/// (as XAMPP's and WampServer's own files do).
fn ini_path(p: &Path) -> String {
    p.display().to_string().replace('\\', "/")
}

/// A hard link, else a copy. macOS always copies (a clone on APFS, so no extra disk): a process
/// running a hard-linked binary may report ANY of its links as its path, and EnvKit's own
/// mariadbd then reads as the source's, which the import rightly refuses to treat as EnvKit's.
fn link_or_copy(from: &Path, to: &Path) {
    if cfg!(target_os = "macos") || std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).unwrap_or_else(|e| panic!("copy {} → {}: {e}", from.display(), to.display()));
    }
}

fn link_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            link_tree(&src, &dst);
        } else {
            link_or_copy(&src, &dst);
        }
    }
}

/// A fake `bin/` of the source: the real programs (with their libraries / DLLs beside them, so
/// `@loader_path` and the DLL search still resolve) plus the `.exe` names the detectors want.
fn make_bin(bins: &Bins, dest: &Path) {
    match &bins.install {
        Some(root) => link_tree(&root.join("bin"), dest),
        None => std::fs::create_dir_all(dest).unwrap(),
    }
    let admin = exe("mysqladmin");
    for (name, src) in [("mysqld.exe", &bins.server), ("mysqldump.exe", &bins.dump), ("mysql.exe", &bins.client), (admin.as_str(), &bins.admin)] {
        if !dest.join(name).exists() {
            link_or_copy(src, &dest.join(name));
        }
    }
}

/// A server this test started (seed or a "live" source). Shut down cleanly by `stop`, killed if
/// a failed assertion drops it first.
struct Server {
    child: Child,
    port: u16,
    bins: Bins,
}

impl Server {
    fn start(bins: &Bins, data_dir: &Path, port: u16, socket: &Path, log: &Path) -> Server {
        let mut cmd = Command::new(&bins.server);
        cmd.arg("--no-defaults")
            .arg(format!("--basedir={}", bins.basedir.display()))
            .arg(format!("--datadir={}", data_dir.display()))
            .arg(format!("--port={port}"))
            .arg("--bind-address=127.0.0.1")
            .arg(format!("--log-error={}", log.display()))
            .arg(format!("--pid-file={}", log.with_extension("pid").display()));
        if cfg!(unix) {
            cmd.arg(format!("--socket={}", socket.display()));
        }
        let child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let mut s = Server { child, port, bins: bins.clone() };
        let until = Instant::now() + Duration::from_secs(60);
        while source_sql(bins, port, "SELECT 1").is_err() {
            assert!(s.child.try_wait().unwrap().is_none(), "source server exited: {}", std::fs::read_to_string(log).unwrap_or_default());
            assert!(Instant::now() < until, "source server never answered: {}", std::fs::read_to_string(log).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(200));
        }
        s
    }

    fn running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none() && source_sql(&self.bins, self.port, "SELECT 1").is_ok()
    }

    /// A clean shutdown, waited for: `--innodb-read-only` refuses a data dir that needs recovery.
    fn stop(mut self) {
        let out = Command::new(&self.bins.admin).args(["--no-defaults", "-h", "127.0.0.1", "-u", "root"]).arg(format!("-P{}", self.port)).arg("shutdown").output().unwrap();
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

/// SQL against a source server over TCP as root (no password).
fn source_sql(bins: &Bins, port: u16, sql: &str) -> Result<String, String> {
    let out = Command::new(&bins.client)
        .args(["--no-defaults", "--protocol=TCP", "-h", "127.0.0.1", "-u", "root", "--connect-timeout=3", "-N", "-B"])
        .arg(format!("-P{port}"))
        .args(["-e", sql])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

const SEED: &str = "CREATE DATABASE shop_db; \
    CREATE TABLE shop_db.orders (id INT PRIMARY KEY, item VARCHAR(40)) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4; \
    INSERT INTO shop_db.orders VALUES (1, 'apple'), (2, 'pear'), (3, 'café ☕'); \
    CREATE PROCEDURE shop_db.order_count() SELECT COUNT(*) FROM shop_db.orders; \
    CREATE DATABASE blog_db; \
    CREATE TABLE blog_db.posts (id INT PRIMARY KEY, title VARCHAR(40)) ENGINE=MyISAM; \
    INSERT INTO blog_db.posts VALUES (1, 'hello');";

/// A source data folder made by the server's own installer, seeded, and cleanly stopped.
fn make_data(bins: &Bins, data_dir: &Path, scratch: &Path) {
    std::fs::create_dir_all(data_dir.parent().unwrap()).unwrap();
    let mut cmd = Command::new(&bins.install_db);
    if cfg!(windows) {
        // EnvKit's own Windows setup (manifests/windows/mariadb.toml): root without a password.
        cmd.arg(format!("--datadir={}", data_dir.display())).args(["--password=", "--allow-remote-root-access"]);
    } else {
        cmd.arg("--no-defaults")
            .arg(format!("--basedir={}", bins.basedir.display()))
            .arg(format!("--datadir={}", data_dir.display()))
            .args(["--auth-root-authentication-method=normal", "--skip-test-db", "--skip-name-resolve"]);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "install-db: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let port = common::free_port();
    let s = Server::start(bins, data_dir, port, &scratch.join("seed.sock"), &scratch.join("seed.err"));
    source_sql(bins, port, SEED).unwrap();
    s.stop();
}

/// Every file under `dir` (relative path → content hash), for "nothing changed" checks.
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

/// `digest` without Aria's control/log files, which any MariaDB start (even read-only) writes.
fn digest_without_aria(dir: &Path) -> BTreeMap<String, u64> {
    digest(dir).into_iter().filter(|(k, _)| !k.starts_with("aria_log")).collect()
}

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    port: u16,
    bins: Bins,
    daemon: common::Daemon,
    c: envkitd::client::Client,
}

fn tmp_root() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    // macOS: /var → /private/var. The server reports its real datadir, and the live-server
    // probe compares it with the path the detector read.
    let root = if cfg!(windows) { tmp.path().to_path_buf() } else { std::fs::canonicalize(tmp.path()).unwrap() };
    (tmp, root)
}

/// A daemon on a throwaway data dir with high ports. `install`: MariaDB is installed (macOS /
/// Windows) and running. None = Linux without the distribution's MariaDB.
async fn start_env(install: bool, no_install: bool, bins: Option<Bins>) -> Option<Env> {
    let (tmp, root) = tmp_root();
    let (data, home) = (root.join("data"), root.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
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
    let mut env: Vec<(&str, &Path)> = vec![("ENVKIT_TEST_NO_WEBSERVER_CHECK", &one), ("ENVKIT_TEST_COMPETING_ROOT", &root)];
    if no_install {
        env.push(("ENVKIT_IMPORT_NO_INSTALL", &one));
    }
    let (daemon, c) = common::spawn_env(&data, &home, &env).await;
    let bins = if !install {
        bins.unwrap()
    } else if cfg!(target_os = "linux") {
        match linux_bins() {
            Some(b) if installed(&c, "mariadb").await => b,
            _ => {
                assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
                eprintln!("SKIP: needs the distribution's MariaDB (mariadbd, mariadb-install-db, mariadb-dump)");
                return None;
            }
        }
    } else {
        let r = c.call("services.install", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("install: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
        bins_of_install(&install_root(&data))
    };
    if install {
        let s = c.call("services.start", json!({ "id": "mariadb" })).await.unwrap_or_else(|e| panic!("start: {e}"));
        assert_eq!(s["state"], "running", "{s}");
    }
    Some(Env { _tmp: tmp, root, data, port, bins, daemon, c })
}

async fn installed(c: &envkitd::client::Client, id: &str) -> bool {
    let st = c.call("status", json!({})).await.unwrap();
    st["services"].as_array().unwrap().iter().any(|s| s["id"] == id && s["installed"] == true)
}

async fn state(c: &envkitd::client::Client, id: &str) -> Value {
    let st = c.call("status", json!({})).await.unwrap();
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["state"].clone()).unwrap_or(Value::Null)
}

impl Env {
    /// SQL in EnvKit's MariaDB the way EnvKit connects (its socket; TCP on Windows).
    fn envkit_sql(&self, sql: &str) -> String {
        let mut cmd = Command::new(&self.bins.client);
        cmd.args(["--no-defaults", "-u", "root"]);
        if cfg!(windows) {
            cmd.args(["--protocol=TCP", "-h", "127.0.0.1"]).arg(format!("-P{}", self.port));
        } else {
            cmd.arg(format!("--socket={}", self.data.join("run").join("mysqld.sock").display()));
        }
        let out = cmd.args(["-N", "-B", "-e", sql]).output().unwrap();
        assert!(out.status.success(), "{sql}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// The seed arrived whole: rows (non-ASCII intact), the MyISAM table and the procedure.
    async fn assert_seed_arrived(&self, extra_order: Option<&str>) {
        let dbs = self.c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap();
        for db in ["blog_db", "shop_db"] {
            assert!(dbs.as_array().unwrap().iter().any(|d| d == db), "{db} not in EnvKit: {dbs}");
        }
        let mut want = "1\tapple\n2\tpear\n3\tcafé ☕".to_string();
        if let Some(x) = extra_order {
            want.push_str(&format!("\n4\t{x}"));
        }
        assert_eq!(self.envkit_sql("SELECT id, item FROM shop_db.orders ORDER BY id"), want);
        assert_eq!(self.envkit_sql("SELECT title FROM blog_db.posts"), "hello");
        assert_eq!(self.envkit_sql("SELECT ROUTINE_NAME FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA='shop_db'"), "order_count");
    }

    async fn drop_seed(&self) {
        for db in ["blog_db", "shop_db"] {
            self.c.call("db.drop", json!({ "engine": "mariadb", "name": db })).await.unwrap();
        }
    }

    /// daemon.stop, then the daemon must exit and leave EnvKit's MariaDB stopped.
    async fn finish(self) {
        let Env { _tmp, port, mut daemon, c, .. } = self;
        c.call("daemon.stop", json!({})).await.unwrap();
        drop(c);
        let until = Instant::now() + Duration::from_secs(40);
        while daemon.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "daemon did not exit after daemon.stop");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != port), "MariaDB left running");
    }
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

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// unix: a socket path for a source server (short: macOS caps socket paths at 103 bytes).
fn sock(root: &Path, name: &str) -> PathBuf {
    root.join(format!("{name}.sock"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn laragon_mariadb_data_folder_is_copied() {
    let _serial = SERIAL.lock().await;
    let Some(e) = start_env(true, true, None).await else { return };
    let lar = e.root.join("laragon");
    let ver_root = lar.join("bin").join("mysql").join(format!("mariadb-{VER}-winx64"));
    let src = lar.join("data").join("mariadb-11.8");
    make_bin(&e.bins, &ver_root.join("bin"));
    write(&ver_root.join("my.ini"), &format!("[mysqld]\ndatadir={}\nport=3306\n", ini_path(&src)));
    make_data(&e.bins, &src, &e.root);
    std::fs::create_dir_all(lar.join("www").join("shop")).unwrap();
    let before = digest(&src);

    let r = e.c.call("sites.migrateLaragon", json!({ "projectsDir": lar.join("www"), "root": lar })).await.unwrap();
    assert_eq!(strs(&r["added"]), ["shop"], "{r}");
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    assert!(has_line(&r, &format!("Detected Laragon: PHP none · mariadb {VER} (2 db)")), "{r}");
    for l in ["Stopping MySQL to import databases…", "Copying 2 database(s) from Laragon…", "Copied 2 database(s)."] {
        assert!(has_line(&r, l), "{l}: {r}");
    }
    // EnvKit's server was running, so it is running again, with the databases in it.
    assert_eq!(state(&e.c, "mariadb").await, "running");
    e.assert_seed_arrived(None).await;
    assert_eq!(digest(&src), before, "the copy only reads Laragon's data folder");

    // A second run never copies over databases EnvKit already has.
    let again = e.c.call("sites.migrateLaragon", json!({ "projectsDir": lar.join("www"), "root": lar })).await.unwrap();
    assert_eq!(again["databases"], json!([]), "{again}");
    assert_eq!(again["dbNote"], "EnvKit already has 2 database(s); left untouched to avoid overwriting", "{again}");

    // And with EnvKit's server stopped during the import, the copy is there on the next start.
    e.drop_seed().await;
    e.c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    let r = e.c.call("sites.migrateLaragon", json!({ "projectsDir": lar.join("www"), "root": lar })).await.unwrap();
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert_eq!(state(&e.c, "mariadb").await, "stopped", "a stopped server is not started by the copy");
    assert_eq!(e.c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    e.assert_seed_arrived(None).await;
    assert_eq!(digest(&src), before);
    e.finish().await;
}

/// A fake XAMPP with a real MariaDB in `mysql/`, listening (when started) on `port`.
fn fake_xampp(e: &Env, name: &str, port: u16, php: Option<&str>) -> (PathBuf, PathBuf) {
    let xam = e.root.join(name);
    std::fs::create_dir_all(xam.join("htdocs").join("app")).unwrap();
    let mut readme = format!("+ MariaDB {VER}\n");
    if let Some(v) = php {
        readme = format!("+ PHP {v} (VS16 x64)\n{readme}");
        write(&xam.join("php").join("php.exe"), "");
        write(&xam.join("php").join("php.ini"), "extension=curl\nextension=mbstring\n");
    }
    write(&xam.join("readme_en.txt"), &readme);
    let data = xam.join("mysql").join("data");
    make_bin(&e.bins, &xam.join("mysql").join("bin"));
    let mut ini = format!("[client]\nport={port}\n[mysqld]\nport={port}\nbasedir={}\ndatadir={}\n", ini_path(&e.bins.basedir), ini_path(&data));
    if cfg!(unix) {
        ini.push_str(&format!("socket={}\n", sock(&e.root, name).display()));
    }
    write(&xam.join("mysql").join("bin").join("my.ini"), &ini);
    make_data(&e.bins, &data, &e.root);
    (xam, data)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xampp_databases_arrive_through_a_read_only_temp_server_and_from_a_live_one() {
    let _serial = SERIAL.lock().await;
    let Some(e) = start_env(true, true, None).await else { return };
    let xport = common::free_port();
    let (xam, data) = fake_xampp(&e, "xampp", xport, None);
    let before = digest_without_aria(&data);
    let tmp = e.data.join("services").join(".cache").join("xampp-dbimport");

    // XAMPP's MySQL is not running: its own mysqld reads the data folder read-only.
    let r = e.c.call("sites.migrateXampp", json!({ "root": xam })).await.unwrap();
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    assert_eq!(r["installedVersions"], json!([]), "{r}");
    for l in ["Stopping EnvKit MySQL…", "Starting XAMPP MySQL to read databases…", "Stopping XAMPP MySQL…", "Starting EnvKit MySQL…"] {
        assert!(has_line(&r, l), "{l}: {r}");
    }
    assert!(has_prefix(&r, "Exporting shop_db (") && has_prefix(&r, "Importing blog_db ("), "{r}");
    assert_eq!(state(&e.c, "mariadb").await, "running");
    e.assert_seed_arrived(None).await;
    assert_eq!(digest_without_aria(&data), before, "XAMPP's data folder is only read (tc.log / ddl_recovery.log the temp server made are removed)");
    assert!(!tmp.exists(), "temp dir removed");

    // A second run leaves what EnvKit already has alone.
    let again = e.c.call("sites.migrateXampp", json!({ "root": xam })).await.unwrap();
    assert_eq!(again["databases"], json!([]), "{again}");
    let note = again["dbNote"].as_str().unwrap_or_else(|| panic!("{again}"));
    assert!(note.starts_with("Already in EnvKit, not imported: ") && note.contains("blog_db") && note.contains("shop_db"), "{note}");
    assert!(!tmp.exists());

    // XAMPP's MySQL running (and changed since): dumped from as it is, and left running.
    e.drop_seed().await;
    let mut live = Server::start(&e.bins, &data, xport, &sock(&e.root, "xampp"), &e.root.join("xampp-live.err"));
    source_sql(&e.bins, xport, "INSERT INTO shop_db.orders VALUES (4, 'live')").unwrap();
    let r = e.c.call("sites.migrateXampp", json!({ "root": xam })).await.unwrap();
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    assert!(has_line(&r, "Using the running XAMPP MySQL…"), "{r}");
    assert!(!has_line(&r, "Stopping EnvKit MySQL…") && !has_line(&r, "Stopping XAMPP MySQL…"), "{r}");
    e.assert_seed_arrived(Some("live")).await;
    assert!(live.running(), "the user's running XAMPP MySQL is never stopped");
    live.stop();
    assert!(!tmp.exists());
    e.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wamp_mariadb_databases_arrive_through_a_read_only_temp_server_and_from_a_live_one() {
    let _serial = SERIAL.lock().await;
    let Some(e) = start_env(true, true, None).await else { return };
    let w = e.root.join("wamp64");
    let wport = common::free_port();
    std::fs::create_dir_all(w.join("www").join("blog")).unwrap();
    write(
        &w.join("wampmanager.conf"),
        &format!(
            "[main]\r\nwampserverVersion =\"3.3.2\"\r\n[options]\r\nSupportMySQL =\"off\"\r\nSupportMariaDB =\"on\"\r\n[php]\r\nmysqlDefaultPort= \"{wport}\"\r\n[mariadb]\r\nmariadbVersion =\"{VER}\"\r\n[mariadboptions]\r\nmariaPortUsed =\"{wport}\"\r\n[service]\r\nServiceMariadb =\"wampmariadb64\"\r\n"
        ),
    );
    let ver_root = w.join("bin").join("mariadb").join(format!("mariadb{VER}"));
    let data = ver_root.join("data");
    make_bin(&e.bins, &ver_root.join("bin"));
    // WampServer's my.ini: the server options sit in the service's group, not [mysqld].
    write(
        &ver_root.join("my.ini"),
        &format!(
            "[client]\r\nport={wport}\r\n[wampmariadb64]\r\nport={wport}\r\nbasedir=\"{}\"\r\ndatadir=\"{}\"\r\nlog_error=\"c:/wamp64/logs/mariadb.log\"\r\nkey_buffer_size=16M\r\n",
            ini_path(&e.bins.basedir),
            ini_path(&data)
        ),
    );
    make_data(&e.bins, &data, &e.root);
    let before = digest_without_aria(&data);
    let tmp = e.data.join("services").join(".cache").join("wamp-dbimport-mariadb");
    let port_note = envkit_core::importing::wamp::wamp_db_port_note("MariaDB", wport, e.port);

    let d = e.c.call("sites.wampDetect", json!({ "root": w })).await.unwrap();
    assert_eq!(strs(&d["dbs"][0]["databases"]), ["blog_db", "shop_db"], "{d}");

    let r = e.c.call("sites.migrateWamp", json!({ "root": w })).await.unwrap();
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert_eq!(r["dbNote"], json!(port_note), "only the DB_PORT note: {r}");
    let reading = format!("Reading WampServer's MariaDB {VER} databases…");
    for l in [reading.as_str(), "Stopping EnvKit MySQL…", "Starting WampServer's MariaDB to read databases…", "Stopping WampServer's MariaDB…", "Starting EnvKit MySQL…"] {
        assert!(has_line(&r, l), "{l}: {r}");
    }
    assert_eq!(state(&e.c, "mariadb").await, "running");
    e.assert_seed_arrived(None).await;
    assert_eq!(digest_without_aria(&data), before, "WampServer's data folder is only read");
    assert!(!w.join("bin").join("mariadb").join(format!("mariadb{VER}")).join("data").join("tc.log").exists());
    assert!(!tmp.exists(), "temp dir removed");

    e.drop_seed().await;
    let mut live = Server::start(&e.bins, &data, wport, &sock(&e.root, "wamp"), &e.root.join("wamp-live.err"));
    source_sql(&e.bins, wport, "INSERT INTO shop_db.orders VALUES (4, 'live')").unwrap();
    let r = e.c.call("sites.migrateWamp", json!({ "root": w })).await.unwrap();
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert_eq!(r["dbNote"], json!(port_note), "{r}");
    assert!(has_line(&r, "Using the running WampServer's MariaDB…"), "{r}");
    assert!(!has_line(&r, "Stopping EnvKit MySQL…"), "{r}");
    e.assert_seed_arrived(Some("live")).await;
    assert!(live.running(), "the user's running WampServer MariaDB is never stopped");
    live.stop();
    assert!(!tmp.exists());
    e.finish().await;
}

/// No `ENVKIT_IMPORT_NO_INSTALL`: EnvKit has neither MariaDB nor PHP, the XAMPP source needs both,
/// and the import installs them from the mirrored catalog before importing into that MariaDB.
/// The source's MariaDB comes from a separate "donor" data dir. macOS/Windows only: on Linux the
/// catalog offers no MariaDB or PHP (the distribution's packages are used).
#[cfg(any(target_os = "macos", windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn import_installs_the_missing_mariadb_and_php_then_imports() {
    let _serial = SERIAL.lock().await;
    // The donor: a MariaDB installed by another daemon, used only as the source's programs.
    let donor = start_env(true, true, None).await.unwrap();
    let donor_bins = donor.bins.clone();
    let donor_tmp = {
        let Env { _tmp, mut daemon, c, .. } = donor;
        c.call("daemon.stop", json!({})).await.unwrap();
        drop(c);
        let until = Instant::now() + Duration::from_secs(40);
        while daemon.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until, "donor daemon did not exit");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        _tmp
    };

    let e = start_env(false, false, Some(donor_bins)).await.unwrap();
    assert!(!installed(&e.c, "mariadb").await && !installed(&e.c, "php").await, "EnvKit starts with neither");
    let (xam, data) = fake_xampp(&e, "xampp", common::free_port(), Some("8.3.10"));
    let before = digest_without_aria(&data);

    let r = e.c.call("sites.migrateXampp", json!({ "root": xam })).await.unwrap();
    let versions = strs(&r["installedVersions"]);
    assert_eq!(versions.len(), 2, "{r}");
    assert!(versions[0].starts_with("mysql 11.") && versions[1].starts_with("php 8.3."), "the newest MariaDB and the PHP of XAMPP's minor: {r}");
    assert!(has_line(&r, &format!("Installing {} + {} in parallel…", versions[0], versions[1])), "{r}");
    // Each install's steps are among the import's lines, as Electron's installForImport sends them.
    let done = r["progress"].as_array().unwrap().iter().filter(|l| *l == "Installed successfully").count();
    assert_eq!(done, 2, "both installs report their steps into the import: {r}");
    assert!(has_prefix(&r, "Downloading mysql ") && has_prefix(&r, "Downloading php "), "{r}");
    let list = e.c.call("services.list", json!({})).await.unwrap();
    let services = list.as_array().or_else(|| list["services"].as_array()).unwrap_or_else(|| panic!("{list}"));
    for id in ["mariadb", "php"] {
        let s = services.iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("no {id}: {list}"));
        assert_eq!(s["installed"], true, "{id}: {s}");
    }
    // Dumped before the install, imported into the MariaDB the import installed and started.
    assert_eq!(strs(&r["databases"]), ["blog_db", "shop_db"], "{r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    assert!(r["phpExtensions"].is_array(), "{r}");
    assert_eq!(state(&e.c, "mariadb").await, "running");
    let e = Env { bins: bins_of_install(&install_root(&e.data)), ..e };
    e.assert_seed_arrived(None).await;
    assert_eq!(digest_without_aria(&data), before);
    e.finish().await;
    drop(donor_tmp);
}
