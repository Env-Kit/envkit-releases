//! The Files page through the real daemon, against the in-test SSH server:
//! - every files.* / xfer.* op is refused on a connection without the window's token;
//! - a saved session opened for its files only (files.connect): the host-key question, then
//!   connected; a jump-host session asks for the bastion's password first (hop 0), as a tab does;
//! - files.list / mkdir / rename / remove on both sides (a system folder needs its path typed);
//! - xfer.copy: a local folder tree to the server; the same copy again comes back as conflicts,
//!   then skip / overwrite / rename settle them; a move across sides deletes the sources only
//!   once copied;
//! - the queue is stored in <data>/files/queue.json (no secrets), the prefs set the concurrency;
//! - files.watch wakes on a change; the editor's sftp.read works on a Files connection.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
#[path = "common/ssh_fake.rs"]
mod ssh_fake;

use std::path::Path;
use std::time::Duration;

use envkitd::client::Client;
use serde_json::{json, Value};
use ssh_fake::start_server;

async fn window_client(data: &Path) -> Client {
    let c = Client::connect(&envkit_core::DataDir::new(data).socket(), None).await.unwrap();
    let token = std::fs::read_to_string(data.join("run").join("window.token")).unwrap();
    c.call("shell.hello", json!({ "token": token.trim() })).await.unwrap();
    c
}

/// The connection's state once `pick` accepts it.
async fn wait_conn(c: &Client, conn: &str, what: &str, pick: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let list = c.call("files.conns", json!({})).await.unwrap();
        if let Some(st) = list.as_array().unwrap().iter().find(|x| x["conn"] == conn).map(|x| x["state"].clone()) {
            if pick(&st) {
                return st;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Waits until every listed job is finished; their views.
async fn wait_jobs(c: &Client, ids: &[Value]) -> Vec<Value> {
    for _ in 0..400 {
        let list = c.call("xfer.list", json!({})).await.unwrap();
        let mine: Vec<Value> = list.as_array().unwrap().iter().filter(|j| ids.contains(&j["id"])).cloned().collect();
        if mine.len() == ids.len() && mine.iter().all(|j| matches!(j["state"].as_str(), Some("done" | "failed" | "canceled" | "skipped"))) {
            return mine;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the transfers didn't finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_page_end_to_end() {
    let (data, home, remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv/www")).unwrap();
    std::fs::create_dir_all(remote.path().join("etc/nginx")).unwrap();
    std::fs::write(remote.path().join("srv/www/index.html"), "<h1>hi</h1>").unwrap();
    let (port, _seen) = start_server(remote.path()).await;
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;

    for op in ["files.list", "files.search", "files.searchResults", "files.searchCancel", "files.conns", "files.connect", "files.watch", "xfer.list", "xfer.copy"] {
        assert_eq!(plain.call(op, json!({})).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT", "{op}");
    }

    let c = window_client(data.path()).await;
    let sid = c.call("ssh.saveSession", json!({ "session": { "name": "testbox", "host": "127.0.0.1", "port": port, "auth": "password" }, "password": "pw" })).await.unwrap()["id"].as_str().unwrap().to_string();

    // Open it: the host key is asked about once, then connected (no terminal tab).
    let seq0 = c.call("files.watch", json!({ "since": 0 })).await.unwrap()["seq"].as_u64().unwrap();
    let conn = c.call("files.connect", json!({ "sessionId": sid })).await.unwrap()["conn"].as_str().unwrap().to_string();
    assert_eq!(conn, format!("ssh:{sid}"));
    let woke = c.call("files.watch", json!({ "since": seq0 })).await.unwrap()["seq"].as_u64().unwrap();
    assert!(woke > seq0);
    let st = wait_conn(&c, &conn, "the host-key question", |s| s["phase"] == "hostKey").await;
    assert!(st["hostKey"]["fingerprint"].as_str().unwrap().starts_with("SHA256:"), "{st}");
    c.call("files.answerHostKey", json!({ "conn": conn, "trust": true })).await.unwrap();
    wait_conn(&c, &conn, "connected", |s| s["phase"] == "connected").await;
    assert_eq!(c.call("ssh.tabs", json!({})).await.unwrap().as_array().unwrap().len(), 0, "no terminal tab");

    // Lists on both sides.
    let l = c.call("files.list", json!({ "conn": conn, "path": "/srv/www" })).await.unwrap();
    assert_eq!(l["path"], "/srv/www");
    assert_eq!(l["entries"][0]["name"], "index.html");
    std::fs::create_dir_all(local.path().join("site/assets")).unwrap();
    std::fs::write(local.path().join("site/index.php"), "<?php echo 1;").unwrap();
    std::fs::write(local.path().join("site/assets/app.css"), "body{}").unwrap();
    let lp = local.path().to_string_lossy().to_string();
    let l = c.call("files.list", json!({ "conn": "local", "path": lp })).await.unwrap();
    assert_eq!(l["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect::<Vec<_>>(), vec!["site"]);
    let roots = c.call("files.roots", json!({})).await.unwrap();
    assert!(!roots["roots"].as_array().unwrap().is_empty());

    // A folder tree up; the same again: conflicts, nothing starts.
    let site = local.path().join("site").to_string_lossy().to_string();
    let r = c.call("xfer.copy", json!({ "from": "local", "paths": [site], "to": conn, "dir": "/srv/www" })).await.unwrap();
    assert_eq!(r["files"], 2);
    let jobs = wait_jobs(&c, r["ids"].as_array().unwrap()).await;
    assert!(jobs.iter().all(|j| j["state"] == "done"), "{jobs:?}");
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/site/assets/app.css")).unwrap(), "body{}");
    let r = c.call("xfer.copy", json!({ "from": "local", "paths": [site], "to": conn, "dir": "/srv/www", "policy": "ask" })).await.unwrap();
    assert_eq!(r["conflicts"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(r["ids"].as_array().unwrap().len(), 0);
    // Skip all but one, which is renamed.
    let one = r["conflicts"][0]["dst"].as_str().unwrap().to_string();
    let mut per_item = serde_json::Map::new();
    per_item.insert(one, json!("rename"));
    let r = c.call("xfer.copy", json!({ "from": "local", "paths": [site], "to": conn, "dir": "/srv/www", "policy": "skip", "perItem": per_item })).await.unwrap();
    assert_eq!(r["skipped"], 1, "{r}");
    let jobs = wait_jobs(&c, r["ids"].as_array().unwrap()).await;
    let renamed = jobs.iter().find(|j| j["state"] == "done").unwrap();
    assert!(renamed["dst"]["path"].as_str().unwrap().contains(" (2)"), "{renamed}");
    // Overwrite: the remote copy gets the new content.
    std::fs::write(local.path().join("site/index.php"), "<?php echo 2;").unwrap();
    let r = c.call("xfer.copy", json!({ "from": "local", "paths": [local.path().join("site/index.php").to_string_lossy()], "to": conn, "dir": "/srv/www/site", "policy": "overwrite" })).await.unwrap();
    wait_jobs(&c, r["ids"].as_array().unwrap()).await;
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/site/index.php")).unwrap(), "<?php echo 2;");
    // The queue's store has connection ids and paths, no password.
    let q = std::fs::read_to_string(data.path().join("files/queue.json")).unwrap_or_default();
    assert!(!q.contains("\"pw\""));

    // A move down: the server's copy goes once it is here, its folders after.
    let down = local.path().join("down");
    std::fs::create_dir_all(&down).unwrap();
    let r = c.call("xfer.copy", json!({ "from": conn, "paths": ["/srv/www/site"], "to": "local", "dir": down.to_string_lossy(), "move": true })).await.unwrap();
    let jobs = wait_jobs(&c, r["ids"].as_array().unwrap()).await;
    assert!(jobs.iter().all(|j| j["state"] == "done"), "{jobs:?}");
    assert_eq!(std::fs::read_to_string(down.join("site/assets/app.css")).unwrap(), "body{}");
    let mut gone = false;
    for _ in 0..100 {
        if !remote.path().join("srv/www/site").exists() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "the moved folder is still on the server");
    // A move on one side is a rename.
    std::fs::create_dir_all(local.path().join("moved")).unwrap();
    let r = c.call("xfer.copy", json!({ "from": "local", "paths": [down.join("site").to_string_lossy()], "to": "local", "dir": local.path().join("moved").to_string_lossy(), "move": true })).await.unwrap();
    assert_eq!(r["moved"], 1, "{r}");
    assert!(local.path().join("moved/site/assets/app.css").exists());
    assert!(!down.join("site").exists());

    // mkdir / rename / remove, both sides.
    c.call("files.mkdir", json!({ "conn": conn, "dir": "/srv", "name": "new" })).await.unwrap();
    c.call("files.rename", json!({ "conn": conn, "from": "/srv/new", "to": "/srv/renamed" })).await.unwrap();
    assert!(remote.path().join("srv/renamed").is_dir());
    let e = c.call("files.remove", json!({ "conn": conn, "paths": ["/etc"] })).await.unwrap_err();
    assert_eq!(e.code, "PROTECTED");
    assert!(remote.path().join("etc/nginx").exists());
    let r = c.call("files.remove", json!({ "conn": conn, "paths": ["/srv/renamed", "/srv/www"] })).await.unwrap();
    assert_eq!(r["failed"].as_array().unwrap().len(), 0, "{r}");
    assert!(!remote.path().join("srv/www").exists());
    c.call("files.mkdir", json!({ "conn": "local", "dir": lp, "name": "tmpdir" })).await.unwrap();
    let r = c.call("files.remove", json!({ "conn": "local", "paths": [local.path().join("tmpdir").to_string_lossy()], "permanent": true })).await.unwrap();
    assert_eq!(r["removed"], 1);
    assert!(!local.path().join("tmpdir").exists());
    assert_eq!(c.call("files.remove", json!({ "conn": "local", "paths": [home.path().to_string_lossy()], "permanent": true })).await.unwrap_err().code, "PROTECTED");

    // The editor's read works on a Files connection; prefs.
    std::fs::write(remote.path().join("note.txt"), "hello").unwrap();
    let f = c.call("sftp.read", json!({ "tab": conn, "path": "/note.txt" })).await.unwrap();
    assert_eq!(f["text"], "hello");
    assert_eq!(c.call("files.prefs", json!({})).await.unwrap()["concurrency"], 3);
    assert_eq!(c.call("files.setPrefs", json!({ "concurrency": 20 })).await.unwrap()["concurrency"], 8);
    assert_eq!(c.call("files.prefs", json!({})).await.unwrap()["concurrency"], 8);

    c.call("xfer.clear", json!({})).await.unwrap();
    assert_eq!(c.call("xfer.list", json!({})).await.unwrap().as_array().unwrap().len(), 0);
    assert_eq!(c.call("files.disconnect", json!({ "conn": conn })).await.unwrap()["ok"], true);
    assert_eq!(c.call("files.list", json!({ "conn": conn })).await.unwrap_err().code, "NOT_CONNECTED");
}

/// A session behind a jump host: the bastion's password is asked for first, as in a tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_through_a_jump_host() {
    let (data, home, remote_a, remote_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote_b.path().join("srv")).unwrap();
    std::fs::write(remote_b.path().join("srv/behind.txt"), "behind").unwrap();
    let (port_a, _) = start_server(remote_a.path()).await;
    let (port_b, _) = start_server(remote_b.path()).await;
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path()).await;
    let bid = c.call("ssh.saveSession", json!({ "session": { "name": "bastion", "host": "127.0.0.1", "port": port_a, "auth": "password" } })).await.unwrap()["id"].as_str().unwrap().to_string();
    let did = c.call("ssh.saveSession", json!({ "session": { "name": "office-db", "host": "127.0.0.1", "port": port_b, "auth": "password", "jumpId": bid }, "password": "pw" })).await.unwrap()["id"].as_str().unwrap().to_string();

    let conn = c.call("files.connect", json!({ "sessionId": did })).await.unwrap()["conn"].as_str().unwrap().to_string();
    let st = wait_conn(&c, &conn, "needPassword", |s| s["phase"] == "failed").await;
    assert_eq!((st["code"].clone(), st["hop"].clone(), st["hopName"].clone()), (json!("needPassword"), json!(0), json!("bastion")), "{st}");
    c.call("files.connect", json!({ "sessionId": did, "password": "pw", "hop": 0 })).await.unwrap();
    for hop in 0..2 {
        wait_conn(&c, &conn, "a host-key question", |s| s["phase"] == "hostKey" && s["hop"] == hop).await;
        c.call("files.answerHostKey", json!({ "conn": conn, "trust": true })).await.unwrap();
    }
    wait_conn(&c, &conn, "connected", |s| s["phase"] == "connected").await;
    let v = c.call("files.conns", json!({})).await.unwrap();
    assert_eq!(v[0]["via"], json!(["bastion"]));
    let l = c.call("files.list", json!({ "conn": conn, "path": "/srv" })).await.unwrap();
    assert_eq!(l["entries"][0]["name"], "behind.txt");
}

const BIG: usize = 3 * 1024 * 1024;

fn big() -> Vec<u8> {
    (0..BIG).map(|i| (i * 7 % 251) as u8).collect()
}

/// The job's view once `pick` accepts it.
async fn wait_job(c: &Client, id: &Value, what: &str, pick: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..1200 {
        let list = c.call("xfer.list", json!({})).await.unwrap();
        if let Some(j) = list.as_array().unwrap().iter().find(|j| &j["id"] == id) {
            if pick(j) {
                return j.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let list = c.call("xfer.list", json!({})).await.unwrap();
    panic!("timed out waiting for {what}: {list}");
}

/// A saved session (password `pw`) opened in Files, its host key trusted; its connection id.
async fn open_testbox(c: &Client, port: u16) -> (String, String) {
    let sid = c.call("ssh.saveSession", json!({ "session": { "name": "testbox", "host": "127.0.0.1", "port": port, "auth": "password" }, "password": "pw" })).await.unwrap()["id"].as_str().unwrap().to_string();
    let conn = c.call("files.connect", json!({ "sessionId": sid })).await.unwrap()["conn"].as_str().unwrap().to_string();
    wait_conn(c, &conn, "the host-key question", |s| s["phase"] == "hostKey").await;
    c.call("files.answerHostKey", json!({ "conn": conn, "trust": true })).await.unwrap();
    wait_conn(c, &conn, "connected", |s| s["phase"] == "connected").await;
    (sid, conn)
}

/// 1.0.12-test.4: a connection dropped in the middle of a download, and the retries said "Not
/// connected" until the user opened the server again. The retries sign in again by themselves
/// and the download goes on from its partial file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dropped_connection_signs_in_again_for_the_retries() {
    let (data, home, remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv")).unwrap();
    std::fs::write(remote.path().join("srv/big.bin"), big()).unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    fake.seen.lock().unwrap().io_delay = Duration::from_millis(15);
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path()).await;
    let (_sid, conn) = open_testbox(&c, fake.port).await;

    let r = c.call("xfer.copy", json!({ "from": conn, "paths": ["/srv/big.bin"], "to": "local", "dir": local.path().to_string_lossy() })).await.unwrap();
    let id = r["ids"][0].clone();
    wait_job(&c, &id, "a third", |j| j["done"].as_u64().unwrap() > BIG as u64 / 3).await;
    fake.drop_connections().await;
    let j = wait_job(&c, &id, "the end", |j| matches!(j["state"].as_str(), Some("done" | "failed"))).await;
    assert_eq!(j["state"], "done", "{j}");
    assert!(j["attempts"].as_u64().unwrap() >= 1, "it was retried: {j}");
    assert_eq!(std::fs::read(local.path().join("big.bin")).unwrap(), big());
    let reads: Vec<u64> = fake.seen.lock().unwrap().first_reads.iter().filter(|(p, _)| p == "/srv/big.bin").map(|(_, o)| *o).collect();
    assert!(reads.last().unwrap() > &0, "it went on from the partial file: {reads:?}");
    wait_conn(&c, &conn, "connected again", |s| s["phase"] == "connected").await;
}

/// 1.0.12-test.4: a download paused before a restart, and Resume said "The server isn't open in
/// Files." Resume opens the saved session itself (the same sign-in: saved password, known host
/// key); when only the user can answer (the password isn't saved), it fails as AUTH with the
/// connection asking for it, and Retry once it is there finishes the download.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_download_resumes_after_a_restart() {
    let (data, home, remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv")).unwrap();
    std::fs::write(remote.path().join("srv/big.bin"), big()).unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    fake.seen.lock().unwrap().io_delay = Duration::from_millis(15);
    let env = [("ENVKIT_SSH_KEYSTORE", Path::new("memory"))];
    let (id, sid, conn) = {
        let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &env).await;
        let c = window_client(data.path()).await;
        let (sid, conn) = open_testbox(&c, fake.port).await;
        let r = c.call("xfer.copy", json!({ "from": conn, "paths": ["/srv/big.bin"], "to": "local", "dir": local.path().to_string_lossy() })).await.unwrap();
        let id = r["ids"][0].clone();
        wait_job(&c, &id, "a third", |j| j["done"].as_u64().unwrap() > BIG as u64 / 3).await;
        assert_eq!(c.call("xfer.pause", json!({ "id": id })).await.unwrap()["ok"], true);
        wait_job(&c, &id, "paused", |j| j["state"] == "paused").await;
        (id, sid, conn)
    };
    let kept = std::fs::metadata(local.path().join("big.bin.part")).unwrap().len();
    assert!(kept > 0 && kept < BIG as u64, "{kept}");

    // Restarted. The test keystore lives in memory, so the saved password is gone with the
    // first daemon: the resume opens the session, which asks for it.
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &env).await;
    let c = window_client(data.path()).await;
    wait_job(&c, &id, "restored paused", |j| j["state"] == "paused").await;
    assert_eq!(c.call("xfer.resume", json!({ "id": id })).await.unwrap()["ok"], true);
    let j = wait_job(&c, &id, "asking for the password", |j| j["state"] == "failed").await;
    assert_eq!(j["errorCode"], "AUTH", "{j}");
    let st = wait_conn(&c, &conn, "the password question", |s| s["phase"] == "failed").await;
    assert_eq!(st["code"], "needPassword", "{st}");

    // Saved again: Retry signs in on its own (the host key is known) and continues.
    c.call("ssh.saveSession", json!({ "session": { "id": sid, "name": "testbox", "host": "127.0.0.1", "port": fake.port, "auth": "password" }, "password": "pw" })).await.unwrap();
    assert_eq!(c.call("xfer.retry", json!({ "id": id })).await.unwrap()["ok"], true);
    let j = wait_job(&c, &id, "the end", |j| matches!(j["state"].as_str(), Some("done" | "failed"))).await;
    assert_eq!(j["state"], "done", "{j}");
    assert_eq!(std::fs::read(local.path().join("big.bin")).unwrap(), big());
    let last = fake.seen.lock().unwrap().first_reads.last().cloned().unwrap();
    assert!(last.1 > 0, "it went on from the partial file ({kept} bytes kept): {last:?}");
    wait_conn(&c, &conn, "connected", |s| s["phase"] == "connected").await;
}

/// A search to its end: its results' relative paths, sorted, and the last answer.
async fn search(c: &Client, params: Value) -> (Vec<String>, Value) {
    let id = c.call("files.search", params).await.unwrap()["id"].clone();
    let mut hits: Vec<Value> = Vec::new();
    loop {
        let r = c.call("files.searchResults", json!({ "id": id, "after": hits.len() })).await.unwrap();
        hits.extend(r["hits"].as_array().unwrap().iter().cloned());
        if !r["end"].is_null() {
            let mut rels: Vec<String> = hits.iter().map(|h| h["rel"].as_str().unwrap().to_string()).collect();
            rels.sort();
            return (rels, r);
        }
    }
}

/// files.search on a server: with a shell that has GNU find in one command, without one folder
/// by folder over SFTP, with the same results; a cancel closes the command's channel.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_is_searched_by_name() {
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let www = remote.path().join("www/wwwroot");
    std::fs::create_dir_all(www.join("erp.example.com/public")).unwrap();
    std::fs::create_dir_all(www.join("test.example.com/src/config")).unwrap();
    std::fs::create_dir_all(www.join("locked")).unwrap();
    std::fs::write(www.join("test.example.com/src/config/erp.php"), "").unwrap();
    std::fs::write(www.join("test.example.com/src/index.php"), "").unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    fake.seen.lock().unwrap().no_list.push("/www/wwwroot/locked".into());
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path()).await;
    let sid = c.call("ssh.saveSession", json!({ "session": { "name": "testbox", "host": "127.0.0.1", "port": fake.port, "auth": "password" }, "password": "pw" })).await.unwrap()["id"].as_str().unwrap().to_string();
    let conn = c.call("files.connect", json!({ "sessionId": sid })).await.unwrap()["conn"].as_str().unwrap().to_string();
    wait_conn(&c, &conn, "the host-key question", |s| s["phase"] == "hostKey").await;
    c.call("files.answerHostKey", json!({ "conn": conn, "trust": true })).await.unwrap();
    wait_conn(&c, &conn, "connected", |s| s["phase"] == "connected").await;

    let ask = json!({ "conn": conn, "path": "/www/wwwroot", "query": "erp" });
    let want = (vec!["erp.example.com".to_string(), "test.example.com/src/config/erp.php".to_string()], Some("complete"), Some(1), Some(7));
    let got = |(rels, r): (Vec<String>, Value)| (rels, r["end"].as_str().map(str::to_string), r["unreadable"].as_u64(), r["folders"].as_u64());
    let want = (want.0, want.1.map(str::to_string), want.2, want.3);

    // No find on the server: every folder over SFTP.
    assert_eq!(got(search(&c, ask.clone()).await), want);
    assert!(fake.seen.lock().unwrap().listed.contains(&"/www/wwwroot/test.example.com/src/config".to_string()));

    // With find: only the start folder is listed over SFTP.
    {
        let mut s = fake.seen.lock().unwrap();
        s.listed.clear();
        s.find = Some(ssh_fake::Find::Works);
    }
    assert_eq!(got(search(&c, ask.clone()).await), want);
    assert_eq!(fake.seen.lock().unwrap().listed, ["/www/wwwroot"]);
    // What is searched for never reaches the server's shell.
    let cmd = fake.seen.lock().unwrap().execs.last().cloned().unwrap();
    assert!(cmd.ends_with(" sh '/www/wwwroot'") && !cmd.contains("erp"), "{cmd}");

    // Cancel: the command's channel is closed at once, and the connection still works.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let closed = {
        let mut s = fake.seen.lock().unwrap();
        s.find = Some(ssh_fake::Find::Endless);
        s.closed
    };
    let id = c.call("files.search", ask).await.unwrap()["id"].clone();
    assert!(c.call("files.searchResults", json!({ "id": id })).await.unwrap()["end"].is_null());
    assert_eq!(c.call("files.searchCancel", json!({ "id": id })).await.unwrap()["ok"], true);
    for _ in 0..100 {
        if fake.seen.lock().unwrap().closed > closed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.seen.lock().unwrap().closed, closed + 1);
    assert_eq!(c.call("files.searchResults", json!({ "id": id })).await.unwrap_err().code, "NOT_FOUND");
    assert_eq!(c.call("files.list", json!({ "conn": conn, "path": "/www/wwwroot" })).await.unwrap()["path"], "/www/wwwroot");

    // A server that doesn't say what an entry is: its name counts, and that it may be a folder.
    {
        let mut s = fake.seen.lock().unwrap();
        s.find = None;
        s.posix = Some(ssh_fake::Posix { hidden: true, ..ssh_fake::Posix::user(0, &[0]) });
    }
    let (rels, r) = search(&c, json!({ "conn": conn, "path": "/www/wwwroot", "query": "erp" })).await;
    assert_eq!((rels, r["end"].as_str(), r["unreadable"].as_u64()), (want.0, Some("complete"), Some(3)), "{r}");
}

/// A server that never answers the request for a file channel (its connection stays up): the wait
/// has an end, and the next try works once the server answers again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_channel_that_never_opens_is_given_up() {
    use envkit_core::remote::ssh::transport::{self, Credential};
    let remote = tempfile::tempdir().unwrap();
    let fake = ssh_fake::start(remote.path()).await;
    let handle = std::sync::Arc::new(transport::connect("127.0.0.1", fake.port, "root", Credential::Password("pw".into()), |_| async { true }).await.unwrap().handle);
    fake.seen.lock().unwrap().mute = Some(Vec::new());
    let open = tokio::time::timeout(Duration::from_secs(10), transport::open_sftp(&handle, Duration::from_millis(300))).await.expect("the wait has an end");
    let e = open.err().unwrap();
    assert!(e.contains("in time"), "{e}");
    assert!(transport::ping(&handle).await.is_some(), "the connection is still up");

    // The answer comes after all: that channel is closed again.
    let (late, closed) = {
        let mut s = fake.seen.lock().unwrap();
        (s.mute.take().unwrap(), s.closed)
    };
    assert_eq!(late.len(), 1);
    for l in late {
        l.accept().await;
    }
    for _ in 0..100 {
        if fake.seen.lock().unwrap().closed > closed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.seen.lock().unwrap().closed, closed + 1);
    let sftp = transport::open_sftp(&handle, Duration::from_secs(10)).await.unwrap();
    assert!(!sftp.canonicalize(".").await.unwrap().is_empty());
}
