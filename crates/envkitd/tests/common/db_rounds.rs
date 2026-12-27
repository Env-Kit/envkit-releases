//! Rounds against a running MySQL/MariaDB or PostgreSQL about databases EnvKit didn't make and
//! about `envkit snapshot`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use envkitd::client::Client;
use serde_json::{json, Value};

/// The server's own client, as its administrator.
pub struct Raw {
    pub engine: &'static str,
    pub client: PathBuf,
    pub port: u16,
    pub data: PathBuf,
}

impl Raw {
    /// Runs statements in `db` and returns what they print. A name goes to psql as a link, where
    /// every character can be written.
    pub fn sql(&self, db: Option<&str>, statement: &str) -> String {
        let mut cmd = Command::new(&self.client);
        let port = self.port.to_string();
        if self.engine == "mariadb" {
            cmd.args(["--no-defaults", "-u", "root", "--default-character-set=utf8mb4", "-N", "-B", "--raw"]);
            if cfg!(windows) {
                cmd.args(["--protocol=TCP", "-h", "127.0.0.1", "-P", &port]);
            } else {
                cmd.arg(format!("--socket={}", self.data.join("run").join("mysqld.sock").display()));
            }
            cmd.args(db.map(|d| format!("--database={d}")));
        } else {
            let link: String = db.unwrap_or("postgres").bytes().map(|b| format!("%{b:02X}")).collect();
            let host = if cfg!(windows) { PathBuf::from("127.0.0.1") } else { self.data.join("run") };
            cmd.args(["-X", "-q", "-A", "-t", "-w", "-p", &port, "-U", "postgres", "-v", "ON_ERROR_STOP=1", "-d", &format!("postgresql:///{link}"), "-h"]).arg(host).env("PGCLIENTENCODING", "UTF8");
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(statement.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{db:?} {statement}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).replace('\r', "").trim_end_matches('\n').to_string()
    }

    fn quoted(&self, db: &str) -> String {
        if self.engine == "mariadb" { format!("`{}`", db.replace('`', "``")) } else { format!("\"{}\"", db.replace('"', "\"\"")) }
    }

    fn make(&self, db: &str) {
        // (No `;`: the client takes a name's last `\` for the start of an escape.)
        self.sql(None, &format!("CREATE DATABASE {}", self.quoted(db)));
    }
}

/// Names a server takes, each a trap for a statement, a command line or a disk.
const NASTY: &[&str] = &[
    "my-shop", "--help", " a b", "..", "../../x", "end.", "%path%", "a`b;c#", "host=evil", "postgresql://evil/x", "aux", "2048", "متجر", "é日本", "ā", "a",
];
/// MySQL's own mysqldump can't read these (MariaDB's can).
const QUOTED: &[&str] = &["a\"b'c", "a\\"];

/// Databases made by another program: each is listed, copied, dropped, put back, exported,
/// imported into and given to a user, and all the others keep what they have.
pub async fn nasty_names_round(c: &Client, raw: &Raw, data: &Path, oracle: bool) {
    let engine = raw.engine;
    let call = |op: &'static str, p: Value| async move { c.call(op, p.clone()).await.unwrap_or_else(|e| panic!("{engine} {op} {p}: {}", e.message)) };
    let had: Vec<String> = serde_json::from_value(call("db.list", json!({ "engine": engine })).await).unwrap();
    let mut names: Vec<&str> = NASTY.to_vec();
    if !oracle {
        names.extend(QUOTED);
    }
    if engine == "postgres" {
        // Told apart from `shop`, also where the disk doesn't.
        names.extend(["Shop", "shop", "trail ", "Postgres"]);
    }
    for (n, db) in names.iter().enumerate() {
        raw.make(db);
        raw.sql(Some(db), &format!("CREATE TABLE t (v varchar(20)); INSERT INTO t VALUES ('row{n}');"));
    }
    let others = || {
        for (n, db) in names.iter().enumerate() {
            assert_eq!(raw.sql(Some(db), "SELECT v FROM t;"), format!("row{n}"), "{db:?} after work on the others");
        }
    };
    let listed = |but: Option<&str>, got: Value| {
        let mut got: Vec<String> = serde_json::from_value(got).unwrap();
        got.retain(|d| !had.contains(d));
        got.sort_unstable();
        let mut want: Vec<&str> = names.iter().copied().filter(|d| Some(*d) != but).collect();
        want.sort_unstable();
        assert_eq!(got, want);
    };
    listed(None, call("db.list", json!({ "engine": engine })).await);
    let out = data.join("export dir");
    std::fs::create_dir_all(&out).unwrap();
    for (n, db) in names.iter().enumerate() {
        let on = |more: Value| {
            let mut p = json!({ "engine": engine, "name": db });
            p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            p
        };
        let row = || assert_eq!(raw.sql(Some(db), "SELECT v FROM t;"), format!("row{n}"), "{db:?}");
        let snap = call("db.snapshot", on(json!({}))).await;
        // By MCP, for every second one.
        let gone = if n % 2 == 0 { call("db.drop", on(json!({ "snapshotFirst": true }))).await } else { call("drop_db", on(json!({}))).await };
        listed(Some(db), call("db.list", json!({ "engine": engine })).await);
        let snaps = call("db.snapshots", on(json!({}))).await;
        let ids: Vec<&Value> = snaps.as_array().unwrap().iter().map(|s| &s["id"]).collect();
        assert_eq!((ids.len(), ids.contains(&&snap["id"]), ids.contains(&&gone["snapshotId"])), (2, true, true), "{db:?} {snaps}");
        let with = call("db.snapshotDatabases", json!({ "engine": engine })).await;
        assert!(with.as_array().unwrap().iter().any(|d| d["database"] == *db && d["count"] == 2), "{db:?} {with}");
        call("db.restoreSnapshot", on(json!({ "id": gone["snapshotId"] }))).await;
        row();
        raw.sql(Some(db), "DELETE FROM t;");
        let r = call("db.restoreSnapshot", on(json!({ "id": snap["id"] }))).await;
        assert!(r["safetySnapshot"]["id"].is_string(), "{r}");
        row();
        let file = out.join(format!("{n}.sql"));
        call("db.export", on(json!({ "path": file }))).await;
        assert!(std::fs::read_to_string(&file).unwrap().contains(&format!("row{n}")), "{db:?}");
        raw.sql(Some(db), "DROP TABLE t;");
        assert_eq!(call("db.import", on(json!({ "path": file }))).await["created"], false, "{db:?}");
        row();
        let schema = call("db.schema", json!({ "engine": engine, "database": db })).await;
        assert!(schema["sql"].as_str().unwrap().contains("CREATE TABLE"), "{db:?} {schema}");
        call("db.deleteSnapshot", on(json!({ "id": snap["id"] }))).await;
        let left = call("db.snapshots", on(json!({}))).await;
        assert!(!left.as_array().unwrap().is_empty() && left.as_array().unwrap().iter().all(|s| s["id"] != snap["id"]), "{db:?} {left}");
        eprintln!("{engine} {db:?}: ok");
    }
    others();
    // Nothing was written next to the snapshots' own folders.
    let root = data.join("snapshots").join(if engine == "mariadb" { "mysql" } else { engine });
    assert!(std::fs::read_dir(&root).unwrap().flatten().all(|e| e.path().is_dir()) && !data.join("x").exists() && !data.join("snapshots").join("x").exists());

    let grants = json!([{ "database": "my-shop", "access": "full" }, { "database": " a b", "access": "read" }, { "database": "متجر", "access": "read" }]);
    let user = call("db.createUser", json!({ "engine": engine, "input": { "name": "nasty_user", "password": "x1", "grants": grants } })).await;
    let user = user["users"].as_array().unwrap().iter().find(|u| u["name"] == "nasty_user").unwrap().clone();
    for g in grants.as_array().unwrap() {
        assert!(user["grants"].as_array().unwrap().contains(g), "{user}");
    }
    call("db.deleteUser", json!({ "engine": engine, "name": "nasty_user" })).await;

    // A name EnvKit makes keeps to its rule, and what can't be a name is refused.
    for bad in ["my-new", "a c", "2049"] {
        assert!(c.call("db.create", json!({ "engine": engine, "name": bad })).await.is_err(), "{bad}");
        assert!(c.call("db.import", json!({ "engine": engine, "name": bad, "path": out.join("0.sql") })).await.is_err(), "{bad}");
    }
    let own = if engine == "mariadb" { "MySQL" } else { "postgres" };
    for bad in ["", "a\nb", own] {
        for op in ["db.drop", "db.snapshot"] {
            assert!(c.call(op, json!({ "engine": engine, "name": bad })).await.is_err(), "{op} {bad:?}");
        }
    }
    if oracle {
        raw.make("a'b");
        let e = c.call("db.drop", json!({ "engine": engine, "name": "a'b", "snapshotFirst": true })).await.unwrap_err();
        assert!(e.message.contains("nothing was dropped") && e.message.contains("a quote or a backslash"), "{}", e.message);
        call("db.drop", json!({ "engine": engine, "name": "a'b" })).await;
    }
    for (n, db) in names.iter().enumerate() {
        call("db.drop", json!({ "engine": engine, "name": db })).await;
        for (m, left) in names.iter().enumerate().skip(n + 1).take(1) {
            assert_eq!(raw.sql(Some(left), "SELECT v FROM t;"), format!("row{m}"), "{left:?} after the drop of {db:?}");
        }
    }
    assert_eq!(call("db.list", json!({ "engine": engine })).await, json!(had));
    std::fs::remove_dir_all(&out).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

/// `envkit snapshot` as a scheduled task runs it: one database that can't be copied doesn't keep
/// the others from it and the exit code says so, `--keep` deletes only the job's own old copies,
/// and a server that was stopped is stopped again, also after a failure.
pub async fn snapshot_all_round(c: &Client, raw: &Raw, data: &Path, home: &Path, envkit: &Path) {
    let (engine, id) = (raw.engine, raw.engine);
    let word = if engine == "mariadb" { "mysql" } else { engine };
    let call = |op: &'static str, p: Value| async move { c.call(op, p.clone()).await.unwrap_or_else(|e| panic!("{engine} {op} {p}: {}", e.message)) };
    let run = |job: &str, args: &[&str]| {
        let mut cmd = Command::new(envkit);
        cmd.args(["snapshot", word]).args(args).env("ENVKIT_DATA_DIR", data).env("HOME", home).env("ENVKIT_PATH_TARGET", home.join("path-target")).current_dir(home);
        if !job.is_empty() {
            cmd.env("ENVKIT_CRON_JOB", job);
        }
        let o = cmd.output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
    };
    let state = || async { call("status", json!({})).await["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["state"].clone() };
    let of = |db: &'static str| async move { call("db.snapshots", json!({ "engine": engine, "name": db })).await.as_array().unwrap().clone() };
    for db in ["all_good", "all-odd"] {
        raw.make(db);
        raw.sql(Some(db), "CREATE TABLE t (v varchar(9)); INSERT INTO t VALUES ('in');");
    }
    let by_hand = call("db.snapshot", json!({ "engine": engine, "name": "all_good" })).await["id"].clone();

    // Up already: it stays up. Each run is a second apart at least, so the newest is known.
    for (job, args) in [("nightly", &["--keep", "2"][..]), ("weekly", &["--keep", "1"]), ("nightly", &["--keep", "2"]), ("nightly", &["--keep", "2"]), ("", &[])] {
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let (code, out, err) = run(job, args);
        assert_eq!(code, 0, "{out}{err}");
        assert!(out.contains("all_good: snapshot taken (") && out.contains("all-odd: snapshot taken ("), "{out}");
    }
    assert_eq!(state().await, "running");
    for db in ["all_good", "all-odd"] {
        let snaps = of(db).await;
        let count = |job: Value| snaps.iter().filter(|s| s["job"] == job && s["origin"] == "schedule").count();
        assert_eq!((count(json!("nightly")), count(json!("weekly"))), (2, 1), "{snaps:?}");
        assert_eq!(snaps.len(), if db == "all_good" { 5 } else { 4 }, "{snaps:?}");
    }
    assert!(of("all_good").await.iter().any(|s| s["id"] == by_hand));

    // One that can't be copied: a view of a table that is gone, or one that lets nobody in.
    if engine == "mariadb" {
        raw.make("all_bad");
        raw.sql(Some("all_bad"), "CREATE TABLE a (v int); CREATE VIEW b AS SELECT v FROM a; DROP TABLE a;");
    } else {
        raw.make("all_bad");
        raw.sql(None, "ALTER DATABASE all_bad ALLOW_CONNECTIONS false");
    }
    for bad in [true, false] {
        if !bad {
            call("db.drop", json!({ "engine": engine, "name": "all_bad" })).await;
        }
        call("services.stop", json!({ "id": id })).await;
        let before = of("all_good").await.len();
        let (code, out, err) = run("nightly", &["--keep", "9"]);
        assert_eq!(code, i32::from(bad), "{out}{err}");
        assert!(out.contains("all_good: snapshot taken (") && err.contains("all_bad: ") == bad && !out.contains("all_bad"), "{out}{err}");
        assert_eq!(state().await, "stopped", "started for the copies, so stopped again");
        assert_eq!(of("all_good").await.len(), before + 1);
        let left: Vec<String> = parts(&data.join("snapshots"));
        assert!(left.is_empty(), "{left:?}");
        call("services.start", json!({ "id": id })).await;
    }
    let newest = of("all-odd").await[0]["id"].clone();
    raw.sql(Some("all-odd"), "DELETE FROM t;");
    call("db.restoreSnapshot", json!({ "engine": engine, "name": "all-odd", "id": newest })).await;
    assert_eq!(raw.sql(Some("all-odd"), "SELECT v FROM t;"), "in");
    for db in ["all_good", "all-odd"] {
        call("db.drop", json!({ "engine": engine, "name": db })).await;
        for s in of(db).await {
            call("db.deleteSnapshot", json!({ "engine": engine, "name": db, "id": s["id"] })).await;
        }
    }
}

fn parts(dir: &Path) -> Vec<String> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(parts(&p));
        } else if p.extension().is_some_and(|x| x == "part") {
            out.push(p.display().to_string());
        }
    }
    out
}
