//! Databases → pgAdmin and mongo-express on macOS and Windows (and mongo-express on Linux, where
//! pgAdmin has no bundle, as in the Electron app's pgAdminBundleAsset) through the real envkitd, with a throwaway
//! data dir and HOME (manage_hosts off, nothing trusted): each is installed from EnvKit's
//! mirror (pgAdmin's self-contained 8.14 bundle, ~90 MB; mongo-express 1.0.2, ~10 MB) with
//! PostgreSQL, MongoDB, Node and nginx, enabled (steps streamed as progress, in Electron's
//! order), served through nginx at its .test host on free high ports, written to
//! `[services.pgadmin]` / `[services.mongoExpress]` as Electron keeps them, then disabled.
//! Also: a .sql import into PostgreSQL streams its byte progress. Needs network.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use serde_json::{json, Value};

/// Our programs still running from inside `data`.
fn ours_running(data: &Path) -> Vec<String> {
    let root = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    let listing = if cfg!(windows) {
        let ps = "Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath } | ForEach-Object { \"$($_.ProcessId) $($_.ExecutablePath)\" }";
        Command::new("powershell.exe").args(["-NoProfile", "-Command", ps]).output().unwrap()
    } else if cfg!(target_os = "linux") {
        Command::new("sh").args(["-c", "for p in /proc/[0-9]*; do e=$(readlink \"$p/exe\" 2>/dev/null) && echo \"${p#/proc/} $e\"; done"]).output().unwrap()
    } else {
        Command::new("/bin/ps").args(["-axo", "pid=,comm="]).output().unwrap()
    };
    String::from_utf8_lossy(&listing.stdout)
        .lines()
        .filter(|l| {
            let exe = l.trim().split_once(' ').map(|(_, e)| e.trim()).unwrap_or_default();
            std::fs::canonicalize(exe).map(|e| e.starts_with(&root)).unwrap_or(false)
        })
        .map(str::to_string)
        .collect()
}

const CURL: &str = if cfg!(windows) { "curl.exe" } else if cfg!(target_os = "linux") { "curl" } else { "/usr/bin/curl" };

/// `curl http://127.0.0.1:<port>/` with this Host: (status code, body).
fn get(host: &str, port: u16) -> (String, String) {
    let out = Command::new(CURL).args(["-sS", "--max-time", "20", "-H", &format!("Host: {host}"), "-w", "\n%{http_code}", &format!("http://127.0.0.1:{port}/")]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", ""));
    (code.to_string(), body.to_string())
}

/// Calls `op` on a subscribed connection and returns its answer and the progress lines of
/// that opId that arrived before it (message, percent).
async fn call_watched(ev: &envkitd::client::Client, rx: &mut tokio::sync::mpsc::Receiver<Value>, op: &str, params: Value) -> (Result<Value, String>, Vec<(String, Option<f64>)>) {
    let id = params["opId"].as_str().unwrap().to_string();
    let r = ev.call(op, params).await.map_err(|e| e.message);
    let mut live = vec![];
    while let Ok(e) = rx.try_recv() {
        if e["type"] == "progress" && e["data"]["opId"] == id.as_str() {
            assert_eq!(e["data"]["op"], op, "{e}");
            live.push((e["data"]["message"].as_str().unwrap().to_string(), e["data"]["percent"].as_f64()));
        }
    }
    (r, live)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pgadmin_and_mongo_express_install_enable_serve_and_disable() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let p = common::free_port;
    let (http, https, pg, mongo, pga, me) = (p(), p(), p(), p(), p(), p());
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.postgres]\nport = {pg}\n[services.mongodb]\nport = {mongo}\n[services.pgadmin]\nport = {pga}\n[services.mongoExpress]\nport = {me}\n"
        ),
    )
    .unwrap();
    // No Node on PATH (Homebrew's would do): mongo-express must run on EnvKit's own.
    let path = if cfg!(windows) { "C:\\Windows\\system32;C:\\Windows;C:\\Windows\\System32\\WindowsPowerShell\\v1.0" } else { "/usr/bin:/bin:/usr/sbin:/sbin" };
    let (daemon, c) = common::spawn_env(&data, &home, &[("PATH", Path::new(path))]).await;
    let linux = cfg!(target_os = "linux");

    let st = c.call("adminUi.status", json!({})).await.unwrap();
    assert_eq!(st, json!({
        "pgadmin": { "enabled": false, "port": pga, "hostname": "pgadmin.test", "installed": false, "state": "stopped" },
        "mongoExpress": { "enabled": false, "port": me, "hostname": "mongo.test", "installed": false, "state": "stopped" },
    }));
    // mongo-express runs on Node: without one nothing is downloaded or saved.
    // (Linux: no MongoDB service there, so mongo-express is refused before its Node is looked for.)
    let e = c.call("adminUi.setMongoExpress", json!({ "enabled": true })).await.unwrap_err();
    assert_eq!(e.message, if linux { "MongoDB is not available on this platform — mongo-express is its web UI." } else { "Install a Node version from Services → Node.js to run mongo-express." });
    assert_eq!(c.call("adminUi.status", json!({})).await.unwrap()["mongoExpress"]["enabled"], false, "nothing saved");

    // Linux: nginx and PostgreSQL come from the distribution's packages.
    let downloads: &[&str] = if linux { &[] } else { &["nginx", "postgres", "mongodb", "nodejs"] };
    for &id in downloads {
        let t = Instant::now();
        c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {}", e.message));
        eprintln!("installed {id} in {:.1}s", t.elapsed().as_secs_f32());
    }

    let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
    let ev = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap();
    ev.subscribe().await.unwrap();

    if linux {
        // No pgAdmin bundle is built for Linux (Electron ships it for Windows and macOS only).
        let e = c.call("adminUi.setPgAdmin", json!({ "enabled": true })).await.unwrap_err();
        assert_eq!(e.message, format!("pgAdmin has no build for linux {} yet.", std::env::consts::ARCH));
        assert_eq!(c.call("adminUi.status", json!({})).await.unwrap()["pgadmin"]["enabled"], false, "nothing saved");
        if !common::has_service(&c, "postgres").await {
            common::skip("the .sql import needs the distribution's PostgreSQL");
            return;
        }
        let pg = c.call("services.start", json!({ "id": "postgres" })).await.unwrap();
        assert_eq!(pg["state"], "running", "{pg}");
    } else {
        // pgAdmin: Electron's steps, in order, live and in the answer.
        let t = Instant::now();
        let (r, live) = call_watched(&ev, &mut rx, "adminUi.setPgAdmin", json!({ "enabled": true, "opId": "pga-1" })).await;
        let r = r.unwrap_or_else(|e| panic!("setPgAdmin: {e}"));
        eprintln!("pgAdmin on in {:.1}s", t.elapsed().as_secs_f32());
        let lines: Vec<&str> = r["progress"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
        assert_eq!(lines, ["Downloading pgAdmin…", "Extracting pgAdmin…", "Preparing pgAdmin (one-time setup)…", "Starting PostgreSQL…", "Starting Nginx…", "Starting pgAdmin…"], "{r}");
        assert_eq!(live.iter().map(|(m, _)| m.as_str()).collect::<Vec<_>>(), lines);
        assert_eq!(r["pgadmin"], json!({ "enabled": true, "port": pga, "hostname": "pgadmin.test", "installed": true, "state": "running" }), "{r}");
        let pgdir = data.join("services/pgadmin");
        assert_eq!(std::fs::read_to_string(pgdir.join(".envkit-version")).unwrap(), "8.14");
        assert!(data.join("pgadmin/pgadmin4.db").is_file(), "setup-db made the config DB");
        assert!(data.join("pgadmin/.envkit-servers-seeded").is_file() && !data.join("pgadmin/.envkit-servers-pending").exists(), "the local server was registered");
        let servers: Value = serde_json::from_str(&std::fs::read_to_string(pgdir.join("servers.json")).unwrap()).unwrap();
        assert_eq!(servers["Servers"]["1"]["Port"], pg);
        let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
        assert!(toml.contains(&format!("[services.pgadmin]\nport = {pga}\nenabled = true\nhostname = \"pgadmin.test\"\n")), "{toml}");
        // Served through nginx at pgadmin.test (desktop mode: the root redirects into the browser).
        let (code, _) = get("pgadmin.test", http);
        assert!(code == "302" || code == "200", "pgadmin.test answered {code}");
        let out = Command::new(CURL).args(["-sS", "-L", "--max-time", "30", "-H", "Host: pgadmin.test", "-o", if cfg!(windows) { "NUL" } else { "/dev/null" }, "-w", "%{http_code}", &format!("http://127.0.0.1:{pga}/browser/")]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "200", "pgAdmin's own browser page");
        assert!(std::fs::read_to_string(data.join("conf/nginx/nginx.conf")).unwrap().contains(&format!("proxy_pass http://127.0.0.1:{pga};")));
        assert!(data.join("certs/sites/_pgadmin.crt").is_file());
        // On again: nothing is downloaded, no one-time setup.
        let again = c.call("adminUi.setPgAdmin", json!({ "enabled": true })).await.unwrap();
        assert_eq!(again["progress"], json!(["Starting pgAdmin…"]), "{again}");
    }

    if !linux {
        // mongo-express on EnvKit's Node, MongoDB started for it.
        let (r, live) = call_watched(&ev, &mut rx, "adminUi.setMongoExpress", json!({ "enabled": true, "opId": "me-1" })).await;
        let r = r.unwrap_or_else(|e| panic!("setMongoExpress: {e}"));
        let lines: Vec<&str> = r["progress"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
        assert_eq!(lines, ["Downloading mongo-express…", "Extracting mongo-express…", "Starting MongoDB…", "Starting mongo-express…"], "{r}");
        assert_eq!(live.len(), lines.len());
        assert_eq!(r["mongoExpress"], json!({ "enabled": true, "port": me, "hostname": "mongo.test", "installed": true, "state": "running" }), "{r}");
        let (code, body) = get("mongo.test", http);
        assert_eq!(code, "200", "{body}");
        assert!(body.contains("Mongo Express"), "{body}");
        let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
        assert!(toml.contains(&format!("[services.mongoExpress]\nport = {me}\nenabled = true\nhostname = \"mongo.test\"\n")), "{toml}");
    }
    let shell = c.call("databases.shell", json!({})).await.unwrap();
    let pg_card = shell["engines"].as_array().unwrap().iter().find(|e| e["engine"] == "postgres").unwrap().clone();
    assert_eq!(pg_card["adminUi"], json!({ "kind": "pgadmin", "label": "pgAdmin", "hostname": "pgadmin.test", "enabled": !linux }));

    // A .sql import streams the share of the file read (Electron's importDatabaseSqlFile).
    let sql = tmp.path().join("big.sql");
    let mut text = String::from("CREATE TABLE t (id int, note text);\n");
    let row = format!("INSERT INTO t VALUES (1, '{}');\n", "x".repeat(200));
    while text.len() < 3 * 1024 * 1024 {
        text.push_str(&row);
    }
    std::fs::write(&sql, &text).unwrap();
    let (r, live) = call_watched(&ev, &mut rx, "db.import", json!({ "engine": "postgres", "name": "imported", "path": sql, "opId": "imp-1" })).await;
    let r = r.unwrap_or_else(|e| panic!("import: {e}"));
    assert_eq!(r["created"], true, "{r}");
    let pcts: Vec<f64> = live.iter().map(|(_, p)| p.unwrap()).collect();
    assert!(pcts.len() > 10 && pcts.windows(2).all(|w| w[0] < w[1]) && pcts.last() == Some(&100.0), "{pcts:?}");
    let total = text.len();
    assert_eq!(live.last().unwrap().0, format!("Imported {total} of {total} bytes"));

    // Off: the units go, the vhosts too; config.toml keeps the sections.
    for (op, key, host) in [("adminUi.setPgAdmin", "pgadmin", "pgadmin.test"), ("adminUi.setMongoExpress", "mongoExpress", "mongo.test")] {
        if linux {
            continue;
        }
        let r = c.call(op, json!({ "enabled": false })).await.unwrap();
        assert_eq!((r[key]["enabled"].clone(), r[key]["state"].clone()), (json!(false), json!("stopped")), "{r}");
        assert_eq!(get(host, http).0, "404", "{host} is no longer served");
    }
    if !linux {
        assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("[services.pgadmin]\nport"));
    }

    c.call("services.stopAll", json!({})).await.unwrap();
    drop(ev);
    drop(c);
    drop(daemon);
    let left = ours_running(&data);
    assert!(left.is_empty(), "still running: {left:?}");
}

/// Databases → pgAdmin turned on while PostgreSQL
/// is off in Settings → Services. Each toggle is refused up front with that reason: nothing is
/// downloaded, no database is started and the UI is not saved as on (it was all done before,
/// then "pgAdmin failed to start"). No network needed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admin_ui_whose_database_is_off_is_refused_before_anything_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nmcp_access_checked = true\n\n[services.postgres]\nenabled = false\n\n[services.mongodb]\nenabled = false\n").unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let before = std::fs::read_to_string(data.join("config.toml")).unwrap();

    let e = c.call("adminUi.setPgAdmin", json!({ "enabled": true })).await.unwrap_err();
    assert_eq!(e.message, "PostgreSQL is turned off in Settings → Services; turn it on to use its web UI.");
    if !cfg!(target_os = "linux") {
        // Linux has no MongoDB service: mongo-express is refused for that first.
        let e = c.call("adminUi.setMongoExpress", json!({ "enabled": true })).await.unwrap_err();
        assert_eq!(e.message, "MongoDB is turned off in Settings → Services; turn it on to use its web UI.");
    }
    let st = c.call("adminUi.status", json!({})).await.unwrap();
    assert_eq!((st["pgadmin"]["enabled"].clone(), st["mongoExpress"]["enabled"].clone()), (json!(false), json!(false)), "{st}");
    assert_eq!(std::fs::read_to_string(data.join("config.toml")).unwrap(), before, "nothing saved");
    let left = ours_running(&data);
    assert!(left.is_empty(), "nothing started: {left:?}");
}
