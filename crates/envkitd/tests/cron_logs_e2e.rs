//! Milestone 3: scheduled tasks and logs through the real daemon. One job is left
//! to the minute ticker (so this test takes up to ~65 s); the others run on demand.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// The shell differs: sh on Linux, cmd.exe on Windows (as in the Electron app).
#[cfg(unix)]
mod sh {
    pub const PWD_AND_ERR: &str = "echo ran in $PWD; echo ERROR sample >&2";
    pub const TICK: &str = "date +%s >> ticks.txt";
}
#[cfg(windows)]
mod sh {
    pub const PWD_AND_ERR: &str = "echo ran in %CD%& 1>&2 echo ERROR sample";
    pub const TICK: &str = "echo tick>> ticks.txt";
}

fn unix_secs(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cron_jobs_and_logs() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site = home.join("Sites").join("blog");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = 18081\nssl_port = 18444\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "blog", "root": site })).await.unwrap();

    // Validation: a bad schedule and a missing site are refused.
    assert!(c.call("cron.save", json!({ "id": "x", "schedule": "61 * * * *", "command": "true" })).await.is_err());
    assert!(c.call("cron.save", json!({ "id": "x", "schedule": "@daily", "command": "true", "site": "nope" })).await.is_err());

    // Run now: in the site's folder, output in its own log.
    c.call("cron.save", json!({ "id": "stamp", "schedule": "@daily", "command": sh::PWD_AND_ERR, "site": "blog" })).await.unwrap();
    let r = c.call("cron.run", json!({ "id": "stamp" })).await.unwrap();
    assert_eq!(r["state"], "ok", "{r}");
    // Electron's cron log: <logs>/cron/<id>.log, read with cron.tailLog (lines joined by \n).
    assert!(data.join("logs").join("cron").join("stamp.log").is_file());
    let t = c.call("cron.tailLog", json!({ "id": "stamp", "lines": 10 })).await.unwrap();
    let lines: Vec<String> = t.as_str().unwrap().lines().map(str::to_string).collect();
    assert!(lines.iter().any(|l| {
        // macOS: the temp folder is under /var, a link to /private/var, and $PWD shows the target.
        let shown = l.trim_end().strip_prefix("ran in ").unwrap_or_default();
        shown == site.display().to_string() || std::fs::canonicalize(shown).ok() == std::fs::canonicalize(&site).ok()
    }), "{lines:?}");
    let failing = c.call("cron.save", json!({ "id": "fails", "schedule": "@daily", "command": "exit 3" })).await;
    assert!(failing.is_ok());
    let r = c.call("cron.run", json!({ "id": "fails" })).await.unwrap();
    assert_eq!((r["state"].as_str(), r["exit"].as_i64()), (Some("failed"), Some(3)), "{r}");

    // The Electron app's MCP cron tools: a new job gets an id, an omitted `site` keeps the link,
    // run and remove answer with the list.
    let job = c.call("cron_save", json!({ "job": { "name": "MCP job", "schedule": "@daily", "command": "exit 0", "site": "blog" } })).await.unwrap();
    let id = job["id"].as_str().unwrap().to_string();
    assert!(!id.is_empty() && job["site"] == "blog", "{job}");
    let job = c.call("cron_save", json!({ "job": { "id": id, "name": "MCP job 2", "schedule": "@hourly", "command": "exit 0" } })).await.unwrap();
    assert_eq!((job["site"].as_str(), job["name"].as_str()), (Some("blog"), Some("MCP job 2")), "{job}");
    assert!(c.call("cron_save", json!({ "job": { "name": " ", "schedule": "@daily", "command": "true" } })).await.is_err());
    let list = c.call("cron_run", json!({ "id": id })).await.unwrap();
    assert!(list.as_array().unwrap().iter().any(|j| j["id"] == id.as_str()), "{list}");
    assert!(c.call("cron_list", json!({})).await.unwrap().as_array().unwrap().iter().any(|j| j["name"] == "MCP job 2"));
    let list = c.call("cron_remove", json!({ "id": id })).await.unwrap();
    assert!(!list.as_array().unwrap().iter().any(|j| j["id"] == id.as_str()), "{list}");

    // The ticker: an every-minute job runs on its own at the next minute. Saved away from a minute
    // boundary: one saved in a minute's first seconds is due in that same minute (as in Electron).
    while !(3..50).contains(&(unix_secs(std::time::SystemTime::now()) % 60)) {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    c.call("cron.save", json!({ "id": "tick", "schedule": "* * * * *", "command": sh::TICK, "site": "blog" })).await.unwrap();
    let list = c.call("cron.list", json!({})).await.unwrap();
    let tick = list.as_array().unwrap().iter().find(|j| j["id"] == "tick").unwrap().clone();
    let next = tick["next"].as_i64().unwrap();
    let now = unix_secs(std::time::SystemTime::now());
    assert!(next > now && next <= now + 60 && next % 60 == 0, "next {next} now {now}");
    let until = Instant::now() + Duration::from_secs(75);
    // Wait for a whole line: the file can exist a moment before `date` has written to it.
    let first_line = || std::fs::read_to_string(site.join("ticks.txt")).ok().and_then(|t| t.split_once('\n').map(|(l, _)| l.to_string()));
    while first_line().is_none() && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    first_line().expect("the ticker never ran the job");
    let ran_at = unix_secs(std::fs::metadata(site.join("ticks.txt")).unwrap().modified().unwrap());
    assert!((next..next + 5).contains(&ran_at), "ran at {ran_at}, scheduled for {next}");
    c.call("cron.save", json!({ "id": "tick", "schedule": "* * * * *", "command": "true", "site": "blog", "enabled": false })).await.unwrap();

    // A job whose site is gone is skipped (logged once), never run somewhere else.
    c.call("sites.remove", json!({ "name": "blog" })).await.unwrap();
    // Its folder is kept, so it goes on Electron's removed list (sites-ignored.json) and the
    // Electron app's auto-park won't register it again.
    let ignored: Vec<String> = serde_json::from_str(&std::fs::read_to_string(data.join("sites-ignored.json")).unwrap()).unwrap();
    assert_eq!(ignored.len(), 1, "{ignored:?}");
    assert!(envkit_core::settings::sites_ignored::contains(&data.join("sites-ignored.json"), &site), "{ignored:?}");
    // Linking it again takes it off.
    c.call("sites.add", json!({ "name": "blog", "root": site })).await.unwrap();
    assert!(!envkit_core::settings::sites_ignored::contains(&data.join("sites-ignored.json"), &site));
    c.call("sites.remove", json!({ "name": "blog" })).await.unwrap();
    for _ in 0..2 {
        let r = c.call("cron.run", json!({ "id": "stamp" })).await.unwrap();
        assert_eq!(r["state"], "skipped", "{r}");
    }
    let tail = |v: Value| v.as_str().unwrap().to_string();
    let text = tail(c.call("cron.tailLog", json!({ "id": "stamp" })).await.unwrap());
    assert_eq!(text.matches("skipped").count(), 1, "{text}");

    // The job's log is the Cron page's, not one of the Logs page's sources (as in Electron).
    let logs: Vec<Value> = serde_json::from_value(c.call("logs.list", json!({})).await.unwrap()).unwrap();
    assert!(!logs.iter().any(|l| l["name"].as_str().is_some_and(|n| n.contains("stamp"))), "{logs:?}");
    // The job's stderr line, plus its start line that names the command; the newest line last.
    let lower = text.to_lowercase();
    assert_eq!(lower.matches("error sample").count(), 2, "{text}");
    assert_eq!(text.lines().filter(|l| l.trim_end() == "ERROR sample").count(), 1, "{text}");
    c.call("cron.clearLog", json!({ "id": "stamp" })).await.unwrap();
    assert_eq!(tail(c.call("cron.tailLog", json!({ "id": "stamp" })).await.unwrap()), "");
    // A job that never ran has no log yet: "" (clearing it is a no-op); a path is not an id.
    assert_eq!(tail(c.call("cron.tailLog", json!({ "id": "never-ran" })).await.unwrap()), "");
    c.call("cron.clearLog", json!({ "id": "never-ran" })).await.unwrap();
    assert!(!data.join("logs").join("cron").join("never-ran.log").exists() || std::fs::read(data.join("logs").join("cron").join("never-ran.log")).unwrap().is_empty());
    assert!(c.call("cron.tailLog", json!({ "id": "../config" })).await.is_err());
    assert!(c.call("cron.clearLog", json!({ "id": "..\\x" })).await.is_err());
    c.call("cron.remove", json!({ "id": "fails" })).await.unwrap();
    assert!(c.call("cron.run", json!({ "id": "fails" })).await.is_err());
}

/// The Logs page: whole-file search with entries and offsets, the lines around a hit,
/// cancel, Save as, delete and Clear all, through the daemon and its MCP tools.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn logs_page_search_range_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("logs")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    // A big log: 300k entries, one with a stack trace near the end.
    let mut big = String::with_capacity(32 << 20);
    for i in 0..300_000 {
        big.push_str(&format!("[2026-11-07 10:{:02}:{:02}] local.INFO: request {i} served in 12 ms by worker\n", i / 60 % 60, i % 60));
        if i == 299_000 {
            big.push_str("[2026-11-07 11:00:00] local.ERROR: Undefined index: needle\n#0 /app/Http/Kernel.php(42): handle()\n#1 {main}\n");
        }
    }
    std::fs::write(data.join("logs").join("laravel.log"), &big).unwrap();
    std::fs::write(data.join("logs").join("small.log"), "one\nNeedle two\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    let at = big.find("[2026-11-07 11:00:00]").unwrap() as u64;

    let r = c.call("logs.searchFiles", json!({ "searchId": "ui", "names": ["laravel.log", "small.log", "missing.log"], "query": "kernel.php" })).await.unwrap();
    assert_eq!((r["truncated"].clone(), r["cancelled"].clone(), r["totalBytes"].clone()), (json!(false), json!(false), json!(big.len() + 15)), "{}", r["files"]);
    let hits = r["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!((hits[0]["id"].clone(), hits[0]["offset"].clone(), hits[0]["line"].clone()), (json!("laravel.log"), json!(at), json!(299_002)));
    assert_eq!(hits[0]["text"], "[2026-11-07 11:00:00] local.ERROR: Undefined index: needle\n#0 /app/Http/Kernel.php(42): handle()\n#1 {main}");
    let r = c.call("logs.searchFiles", json!({ "names": ["laravel.log", "small.log"], "query": "^needle", "regex": true })).await.unwrap();
    assert_eq!(r["hits"].as_array().unwrap().iter().map(|h| h["id"].clone()).collect::<Vec<_>>(), [json!("small.log")], "{r}");
    let e = c.call("logs.searchFiles", json!({ "names": ["small.log"], "query": "(", "regex": true })).await.unwrap_err();
    assert!(e.message.starts_with("That is not a valid regular expression"), "{}", e.message);
    assert_eq!(c.call("logs.searchFiles", json!({ "names": ["small.log"], "query": " " })).await.unwrap_err().message, "Enter something to search for.");
    let r = c.call("logs.searchFiles", json!({ "names": ["laravel.log"], "query": "served", "maxResults": 3 })).await.unwrap();
    assert_eq!((r["hits"].as_array().unwrap().len(), r["truncated"].clone()), (3, json!(true)));
    let r = c.call("logs.searchFiles", json!({ "names": ["laravel.log"], "query": "nothing like this", "timeoutMs": 1 })).await.unwrap();
    assert_eq!(r["cancelled"], true, "a search past its time limit stops with what it found");

    // Cancel from a second connection while the search runs.
    assert_eq!(c.call("logs.cancelSearch", json!({ "searchId": "none" })).await.unwrap(), false);
    let c2 = envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), None).await.unwrap();
    let (r, cancelled_once) = tokio::join!(c.call("logs.searchFiles", json!({ "searchId": "slow", "names": ["laravel.log"], "query": "NOTHING LIKE THIS" })), async {
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while std::time::Instant::now() < until {
            if c2.call("logs.cancelSearch", json!({ "searchId": "slow" })).await.unwrap() == true {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        false
    });
    let r = r.unwrap();
    assert!(cancelled_once, "the search was never seen running");
    assert_eq!(r["cancelled"], true, "{}", r["scannedBytes"]);
    assert!(r["scannedBytes"].as_u64().unwrap() < big.len() as u64);

    // The lines around the hit, whole lines only.
    let rr = c.call("logs.readRange", json!({ "name": "laravel.log", "offset": at, "before": 100, "after": 120 })).await.unwrap();
    let lines = rr["lines"].as_array().unwrap();
    let i = lines.iter().position(|l| l["offset"] == at).unwrap_or_else(|| panic!("{rr}"));
    assert_eq!(lines[i]["text"], "[2026-11-07 11:00:00] local.ERROR: Undefined index: needle");
    assert!(i >= 1 && lines[0]["text"].as_str().unwrap().starts_with("[2026-11-07"), "{rr}");
    assert_eq!(rr["start"], lines[0]["offset"]);

    // MCP: the same search with the tighter MCP bounds, and read_log_range.
    let m = c.call("search_logs", json!({ "ids": ["laravel.log"], "query": "served" })).await.unwrap();
    assert_eq!((m["hits"].as_array().unwrap().len(), m["truncated"].clone()), (50, json!(true)));
    let m = c.call("read_log_range", json!({ "id": "laravel.log", "offset": at, "before": 1 << 20, "after": 1 << 20 })).await.unwrap();
    let span = m["end"].as_u64().unwrap() - m["start"].as_u64().unwrap();
    assert!(span <= 64 * 1024 && span > 60 * 1024, "{span}");

    // Save as, delete, clear all.
    let out = tmp.path().join("copy.log");
    let s = c.call("logs.saveCopy", json!({ "name": "small.log", "path": out })).await.unwrap();
    assert_eq!((s["bytes"].clone(), std::fs::read_to_string(&out).unwrap()), (json!(15), "one\nNeedle two\n".to_string()));
    c.call("logs.delete", json!({ "name": "small.log" })).await.unwrap();
    assert!(!data.join("logs").join("small.log").exists());
    assert!(c.call("logs.delete", json!({ "name": "../config.toml" })).await.is_err());
    let all = c.call("logs.clearAll", json!({})).await.unwrap();
    assert!(all["cleared"].as_u64().unwrap() >= 1, "{all}");
    assert_eq!(std::fs::metadata(data.join("logs").join("laravel.log")).unwrap().len(), 0);
}

async fn job(c: &envkitd::client::Client, id: &str) -> Value {
    let list = c.call("cron.list", json!({})).await.unwrap();
    list.as_array().unwrap().iter().find(|j| j["id"] == id).unwrap().clone()
}

/// The jobs of a site that sleeps wait with it: nothing runs, the log says so once and not every
/// minute, and the user can still run one by hand. (Two rounds of the minute ticker.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_of_an_asleep_site_is_skipped_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site = home.join("Sites").join("nap");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "nap", "root": site })).await.unwrap();
    c.call("sites.sleep", json!({ "name": "nap" })).await.unwrap();
    c.call("cron.save", json!({ "id": "nap", "schedule": "* * * * *", "command": "echo ran> marker.txt", "site": "nap" })).await.unwrap();
    assert_eq!(job(&c, "nap").await["siteState"], "asleep");
    let (mut rounds, mut stored) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    let until = Instant::now() + Duration::from_secs(130);
    while rounds.len() < 2 && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = job(&c, "nap").await;
        assert!(!site.join("marker.txt").exists(), "{now}");
        if let (Some(at), Some("skipped")) = (now["last"]["at"].as_u64(), now["stored"]["lastStatus"].as_str()) {
            rounds.insert(at);
            stored.insert(now["stored"]["lastRunAt"].to_string());
        }
    }
    assert_eq!((rounds.len(), stored.len()), (2, 1), "skipped every minute, cron.json written once: {}", job(&c, "nap").await);
    let log = c.call("cron.tailLog", json!({ "id": "nap" })).await.unwrap();
    assert_eq!(log.as_str().unwrap().matches("--- skipped: site asleep").count(), 1, "{log}");
    let r = c.call("cron.run", json!({ "id": "nap" })).await.unwrap();
    assert_eq!((r["state"].as_str(), site.join("marker.txt").exists()), (Some("ok"), true), "{r}");
    c.call("cron.save", json!({ "id": "nap", "schedule": "* * * * *", "command": "echo ran> marker.txt", "site": "nap", "enabled": false })).await.unwrap();
    c.call("sites.wake", json!({ "name": "nap" })).await.unwrap();
    assert_eq!(job(&c, "nap").await["siteState"], "active");
    c.call("sites.setEnabled", json!({ "name": "nap", "enabled": false })).await.unwrap();
    assert_eq!(job(&c, "nap").await["siteState"], "disabled");
}

/// A program for the job to call that only prints `says`.
fn tool(dir: &std::path::Path, name: &str, says: &str) {
    std::fs::create_dir_all(dir).unwrap();
    #[cfg(windows)]
    std::fs::write(dir.join(format!("{name}.cmd")), format!("@echo {says}\r\n")).unwrap();
    #[cfg(unix)]
    {
        std::fs::write(dir.join(name), format!("#!/bin/sh\necho {says}\n")).unwrap();
        std::fs::set_permissions(dir.join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
}

/// What a job finds on its PATH: without a site, the computer's own programs first and EnvKit's
/// behind them; with one, the site's (here the Node its .nvmrc names). `envkit` for both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_without_a_site_keeps_its_own_php_first() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("my data"), tmp.path().join("home"));
    let (own, site) = (tmp.path().join("own"), home.join("Sites").join("shop"));
    let node = home.join("nvm-home").join(if cfg!(windows) { "v22.1.0" } else { "versions/node/v22.1.0/bin" });
    std::fs::create_dir_all(&site).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    // (Another `envkit` on the computer: the classic app's, or the window itself.)
    tool(&own, "envkit", "own");
    for name in ["php", "npm"] {
        tool(&own, name, "own");
        tool(&node, name, "site");
    }
    std::fs::write(node.join(if cfg!(windows) { "node.exe" } else { "node" }), "").unwrap();
    std::fs::write(site.join(".nvmrc"), "22.1.0\n").unwrap();
    let path = std::path::PathBuf::from(std::env::join_paths(std::iter::once(own.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()))).unwrap());
    let mut env = vec![("PATH", path.as_path())];
    let nvm = home.join("nvm-home");
    env.push(("NVM_DIR", nvm.as_path()));
    let (_d, c) = common::spawn_env(&data, &home, &env).await;
    c.call("sites.add", json!({ "name": "shop", "root": site })).await.unwrap();
    let show = if cfg!(windows) { "php& npm& envkit --version& echo PATH=%PATH%" } else { "php; npm; envkit --version; echo PATH=$PATH" };
    let mut out = vec![];
    for (id, site) in [("free", Value::Null), ("linked", json!("shop"))] {
        c.call("cron.save", json!({ "id": id, "schedule": "@daily", "command": show, "site": site })).await.unwrap();
        c.call("cron.run", json!({ "id": id })).await.unwrap();
        let log = c.call("cron.tailLog", json!({ "id": id })).await.unwrap().as_str().unwrap().to_string();
        let lines: Vec<String> = log.lines().map(|l| l.trim().to_string()).filter(|l| !l.starts_with("---")).collect();
        let dirs: Vec<std::path::PathBuf> = lines.iter().find_map(|l| l.strip_prefix("PATH=")).map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
        assert_eq!(lines[2], env!("CARGO_PKG_VERSION"), "{id}: `envkit` is this build's: {log}");
        assert!(dirs.contains(&own), "{id}: today's PATH stays: {log}");
        out.push((id, lines[0].clone(), lines[1].clone()));
    }
    let s = String::from;
    assert_eq!(out, [("free", s("own"), s("own")), ("linked", s("site"), s("site"))]);
}

/// The site's php.ini belongs to the site's `php` alone. A job that names another PHP by its path
/// (the usual crontab line) must run it as it always did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_linked_job_gets_no_php_settings_in_its_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site = home.join("Sites").join("shop");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.php"), "<?php").unwrap();
    install_php(&data, "8.4.1", |dir| {
        for f in if cfg!(windows) { ["php.exe", "php-cgi.exe"] } else { ["bin/php", "sbin/php-fpm"] } {
            let f = dir.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, "").unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
    });
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": site })).await.unwrap();
    let show = if cfg!(windows) { "set& echo PATH=%PATH%" } else { "env" };
    c.call("cron.save", json!({ "id": "env", "schedule": "@daily", "command": show, "site": "shop" })).await.unwrap();
    c.call("cron.run", json!({ "id": "env" })).await.unwrap();
    let log = c.call("cron.tailLog", json!({ "id": "env", "lines": 500 })).await.unwrap().as_str().unwrap().to_string();
    let ours: Vec<&str> = log.lines().filter(|l| ["PHPRC=", "PHP_INI_SCAN_DIR=", "ENVKIT_SITE_"].iter().any(|k| l.starts_with(k))).collect();
    assert_eq!(ours, Vec::<&str>::new());
    if cfg!(windows) {
        assert!(log.contains("8.4.1"), "the site's PHP is on PATH: {log}");
    }
}

/// `<data>/services/php/<version>` as the default PHP, filled by `fill`.
fn install_php(data: &std::path::Path, version: &str, fill: impl Fn(&std::path::Path)) {
    let dir = data.join("services").join("php").join(version);
    std::fs::create_dir_all(&dir).unwrap();
    fill(&dir);
    std::fs::write(data.join("services").join("manifest.json"), json!({ "php": { "version": version, "path": dir, "installedAt": "2026-12-01T00:00:00.000Z" } }).to_string()).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    std::fs::create_dir_all(data.join("conf").join("php")).unwrap();
    std::fs::write(data.join("conf").join("php").join("php.ini"), "[PHP]\nextension_dir = \"ext\"\nextension=mbstring\nmemory_limit = 333M\n").unwrap();
}

/// Two real PHPs (ENVKIT_REAL_PHP_ROOT = an EnvKit's `services\php`; copied, never written to):
/// the site's 8.4.26, and 8.5.7 somewhere else on the computer with a php.ini of its own. Each
/// must run with its own settings, whichever the job names.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs ENVKIT_REAL_PHP_ROOT (an installed EnvKit's services\\php)"]
async fn real_php_a_job_that_names_its_own_php_keeps_its_settings() {
    let Some(src) = std::env::var_os("ENVKIT_REAL_PHP_ROOT").map(std::path::PathBuf::from) else { return };
    let copy = |version: &str, to: &std::path::Path| {
        let out = std::process::Command::new("robocopy").arg(src.join(version)).arg(to).args(["/E", "/NFL", "/NDL", "/NJH", "/NJS", "/XF", "php.ini", "php.ini.*"]).output().unwrap();
        assert!(out.status.code().is_some_and(|c| c < 8), "{out:?}");
    };
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, own) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("laragon").join("php"));
    let site = home.join("Sites").join("shop");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("show.php"), "<?php echo PHP_VERSION, ' ', ini_get('memory_limit'), ' ', extension_loaded('mbstring') ? 'mbstring' : 'no mbstring', ' ', extension_loaded('pdo_mysql') ? 'pdo_mysql' : 'no pdo_mysql', PHP_EOL;").unwrap();
    install_php(&data, "8.4.26", |dir| copy("8.4.26", dir));
    copy("8.5.7", &own);
    std::fs::write(own.join("php.ini"), format!("extension_dir = \"{}\"\nextension=mbstring\nextension=pdo_mysql\nmemory_limit = 222M\n", own.join("ext").display())).unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": site })).await.unwrap();
    // As a start of PHP would leave it: EnvKit's php.ini, with its copy beside php.exe.
    c.call("apply", json!({})).await.unwrap();
    let mut out = vec![];
    for (id, command) in [("own", format!("\"{}\" show.php", own.join("php.exe").display())), ("site", "php show.php".to_string())] {
        c.call("cron.save", json!({ "id": id, "schedule": "@daily", "command": command, "site": "shop" })).await.unwrap();
        c.call("cron.run", json!({ "id": id })).await.unwrap();
        let log = c.call("cron.tailLog", json!({ "id": id })).await.unwrap().as_str().unwrap().to_string();
        println!("{id}: {log}");
        out.push(log.lines().filter(|l| !l.starts_with("---")).map(str::trim).collect::<Vec<_>>().join("|"));
    }
    assert_eq!(out[0], "8.5.7 222M mbstring pdo_mysql");
    assert!(out[1].starts_with("8.4.26 333M mbstring") && !out[1].contains("Warning"), "{}", out[1]);
}
