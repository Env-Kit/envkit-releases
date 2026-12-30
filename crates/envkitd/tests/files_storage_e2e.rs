//! Files → storage connections through the real daemon, against EnvKit's own FTP server (libunftp,
//! FTPS with a self-signed certificate) started in the test:
//! - files.storage.* are window-only; the password goes to the credential store, never to
//!   connections.json or the daemon's log;
//! - files.connect asks about the untrusted certificate like a host key (TLS SHA-256), trusting
//!   it connects and keeps it in known_certs.json;
//! - files.list / mkdir / rename / remove, and the transfer queue both ways (upload, download)
//!   unchanged;
//! - a wrong password fails as badPassword, no password as needPassword; duplicate / remove.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use envkitd::client::Client;
use serde_json::{json, Value};

async fn window_client(data: &Path) -> Client {
    let c = Client::connect(&envkit_core::DataDir::new(data).socket(), None).await.unwrap();
    let token = std::fs::read_to_string(data.join("run").join("window.token")).unwrap();
    c.call("shell.hello", json!({ "token": token.trim() })).await.unwrap();
    c
}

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

/// An FTPS server (explicit, self-signed) with user alice; its port and root.
async fn ftps_server(t: &Path) -> (envkit_core::services::ftp::Runtime, u16, PathBuf) {
    let root = t.join("root");
    std::fs::create_dir_all(root.join("www")).unwrap();
    std::fs::write(root.join("www").join("index.html"), "<h1>hi</h1>").unwrap();
    let users = envkit_core::services::ftp::users_path(t);
    envkit_core::services::ftp::add_user(&users, &root, "alice", "s3cret-pass", "").unwrap();
    let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    let (crt, key) = (t.join("ftp.crt"), t.join("ftp.key"));
    std::fs::write(&crt, ck.cert.pem()).unwrap();
    std::fs::write(&key, ck.key_pair.serialize_pem()).unwrap();
    let (port, passive) = loop {
        let p = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        if p > 60000 {
            continue;
        }
        let range = p + 1..=p + 6;
        if range.clone().all(|q| std::net::TcpListener::bind(("127.0.0.1", q)).is_ok()) {
            break (p, range);
        }
    };
    let rt = envkit_core::services::ftp::Runtime::default();
    let spec = envkit_core::services::ftp::StartSpec { bind: std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), port, passive, root: root.clone(), users, log: t.join("ftp.log"), tls: Some((crt, key)), empty: t.join("empty") };
    rt.start(spec).await.unwrap();
    (rt, port, root)
}

fn all_text(dir: &Path) -> String {
    let mut out = String::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.push_str(&all_text(&p));
        } else if let Ok(b) = std::fs::read(&p) {
            out.push_str(&String::from_utf8_lossy(&b));
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ftp_storage_end_to_end() {
    let (data, home, srv, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (ftp, port, root) = ftps_server(srv.path()).await;
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_KEYSTORE", Path::new("memory"))]).await;
    for op in ["files.storage.list", "files.storage.save", "files.storage.remove", "files.storage.duplicate"] {
        assert_eq!(plain.call(op, json!({})).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT", "{op}");
    }
    let c = window_client(data.path()).await;

    // Saved with its password: only the flag reaches the file.
    let saved = c.call("files.storage.save", json!({ "conn": { "name": "Shop FTP", "kind": "ftp", "host": "127.0.0.1", "port": port, "user": "alice", "tls": "explicit" }, "password": "s3cret-pass" })).await.unwrap();
    let conn = saved["conn"].as_str().unwrap().to_string();
    assert!(conn.starts_with("ftp:"), "{saved}");
    assert_eq!(saved["hasSecret"], true);
    let file = std::fs::read_to_string(data.path().join("files").join("connections.json")).unwrap();
    assert!(file.contains("Shop FTP") && !file.contains("s3cret"), "{file}");
    assert_eq!(c.call("files.storage.list", json!({})).await.unwrap()["connections"].as_array().unwrap().len(), 1);

    // The self-signed certificate is asked about first.
    c.call("files.connect", json!({ "sessionId": conn })).await.unwrap();
    let st = wait_conn(&c, &conn, "the certificate question", |s| s["phase"] == "hostKey").await;
    let fp = st["hostKey"]["fingerprint"].as_str().unwrap().to_string();
    assert_eq!(fp.split(':').count(), 32, "{st}");
    assert_eq!(st["hostKey"]["changed"], false);
    c.call("files.answerHostKey", json!({ "conn": conn, "trust": true })).await.unwrap();
    wait_conn(&c, &conn, "connected", |s| s["phase"] == "connected").await;
    let known = std::fs::read_to_string(data.path().join("files").join("known_certs.json")).unwrap();
    assert!(known.contains(&fp), "{known}");
    let view = c.call("files.conns", json!({})).await.unwrap().as_array().unwrap().iter().find(|x| x["conn"] == conn).cloned().unwrap();
    assert_eq!((view["kind"].as_str(), view["name"].as_str(), view["sessionId"].as_str()), (Some("ftp"), Some("Shop FTP"), Some(conn.as_str())));

    // Lists, folders, renames.
    let l = c.call("files.list", json!({ "conn": conn })).await.unwrap();
    assert_eq!(l["path"], "/");
    assert!(l["entries"].as_array().unwrap().iter().any(|e| e["name"] == "www" && e["kind"] == "dir"), "{l}");
    c.call("files.mkdir", json!({ "conn": conn, "dir": "/", "name": "up" })).await.unwrap();
    assert!(root.join("up").is_dir());
    c.call("files.rename", json!({ "conn": conn, "from": "/up", "to": "/uploads" })).await.unwrap();
    assert!(root.join("uploads").is_dir());

    // Upload a local folder, then download a file back, through the queue.
    let src = local.path().join("site");
    std::fs::create_dir_all(src.join("css")).unwrap();
    std::fs::write(src.join("index.php"), "<?php echo 1;").unwrap();
    std::fs::write(src.join("css").join("app.css"), vec![b'x'; 300_000]).unwrap();
    let r = c.call("xfer.copy", json!({ "from": "local", "paths": [src.to_string_lossy()], "to": conn, "dir": "/uploads", "policy": "ask" })).await.unwrap();
    let ids = r["ids"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 2, "{r}");
    for j in wait_jobs(&c, &ids).await {
        assert_eq!(j["state"], "done", "{j}");
    }
    assert_eq!(std::fs::read(root.join("uploads/site/css/app.css")).unwrap().len(), 300_000);
    assert!(!root.join("uploads/site/index.php.part").exists());
    let down = local.path().join("down");
    std::fs::create_dir_all(&down).unwrap();
    let r = c.call("xfer.copy", json!({ "from": conn, "paths": ["/www/index.html"], "to": "local", "dir": down.to_string_lossy(), "policy": "ask" })).await.unwrap();
    for j in wait_jobs(&c, r["ids"].as_array().unwrap()).await {
        assert_eq!(j["state"], "done", "{j}");
    }
    assert_eq!(std::fs::read_to_string(down.join("index.html")).unwrap(), "<h1>hi</h1>");

    // A search by name goes through every folder, over the server's own listings.
    let id = c.call("files.search", json!({ "conn": conn, "path": "/", "query": "APP" })).await.unwrap()["id"].clone();
    let mut hits = Vec::new();
    let r = loop {
        let r = c.call("files.searchResults", json!({ "id": id, "after": hits.len() })).await.unwrap();
        hits.extend(r["hits"].as_array().unwrap().iter().cloned());
        if !r["end"].is_null() {
            break r;
        }
    };
    assert_eq!((r["end"].as_str(), r["unreadable"].as_u64()), (Some("complete"), Some(0)), "{r}");
    assert_eq!(hits.iter().map(|h| (h["rel"].as_str().unwrap(), h["path"].as_str().unwrap(), h["kind"].as_str().unwrap())).collect::<Vec<_>>(), [("uploads/site/css/app.css", "/uploads/site/css/app.css", "file")]);

    // The top folder needs its path typed; a folder tree goes.
    assert_eq!(c.call("files.remove", json!({ "conn": conn, "paths": ["/"] })).await.unwrap_err().code, "PROTECTED");
    let rm = c.call("files.remove", json!({ "conn": conn, "paths": ["/uploads"] })).await.unwrap();
    assert!(rm["removed"].as_u64().unwrap() >= 4, "{rm}");
    assert!(!root.join("uploads").exists());

    // Duplicate (same password), remove.
    let dup = c.call("files.storage.duplicate", json!({ "id": saved["id"] })).await.unwrap();
    assert_eq!((dup["name"].as_str(), dup["hasSecret"].as_bool()), (Some("Shop FTP copy"), Some(true)));
    assert_eq!(c.call("files.storage.remove", json!({ "id": dup["id"] })).await.unwrap()["ok"], true);

    // A wrong password, then none at all.
    let mut bad = saved.clone();
    bad["user"] = json!("alice");
    c.call("files.storage.save", json!({ "conn": bad, "password": "wrong-pass" })).await.unwrap();
    c.call("files.connect", json!({ "sessionId": conn })).await.unwrap();
    let st = wait_conn(&c, &conn, "a refused password", |s| s["phase"] == "failed").await;
    assert_eq!(st["code"], "badPassword", "{st}");
    c.call("files.storage.save", json!({ "conn": bad, "forgetPassword": true })).await.unwrap();
    c.call("files.connect", json!({ "sessionId": conn })).await.unwrap();
    let st = wait_conn(&c, &conn, "a password to type", |s| s["phase"] == "failed").await;
    assert_eq!(st["code"], "needPassword", "{st}");
    // Typed and saved from the prompt: connected (the certificate is trusted already).
    c.call("files.connect", json!({ "sessionId": conn, "password": "s3cret-pass", "save": true })).await.unwrap();
    wait_conn(&c, &conn, "connected again", |s| s["phase"] == "connected").await;
    assert_eq!(c.call("files.storage.list", json!({})).await.unwrap()["connections"][0]["hasSecret"], true);

    // No password anywhere in the data folder (the daemon's log included).
    let everything = all_text(data.path());
    assert!(!everything.contains("s3cret-pass") && !everything.contains("wrong-pass"), "a password reached a file");
    ftp.stop().await;
}

/// A MinIO or SILO binary for the S3 half (`ENVKIT_TEST_MINIO`, or EnvKit's own install).
fn minio_binary() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("ENVKIT_TEST_MINIO") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    let exe = if cfg!(windows) { ".exe" } else { "" };
    let bases = [std::env::var("LOCALAPPDATA").ok().map(|d| PathBuf::from(d).join("envkit")), std::env::var("HOME").ok().map(|h| PathBuf::from(h).join("Library/Application Support/envkit"))];
    for base in bases.into_iter().flatten() {
        for id in ["silo", "minio"] {
            let Ok(dirs) = std::fs::read_dir(base.join("services").join(id)) else { continue };
            for d in dirs.flatten() {
                let p = d.path().join(format!("{id}{exe}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// S3: "Browse buckets" makes (and keeps) one connection per local service; with a MinIO binary
/// around, a connection to it signs in, makes a bucket and a folder, uploads and downloads
/// through the queue and deletes the bucket; a wrong secret is badPassword.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn s3_storage_end_to_end() {
    let (data, home, srv, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_KEYSTORE", Path::new("memory"))]).await;
    assert_eq!(plain.call("files.storage.local", json!({ "service": "minio" })).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT");
    let c = window_client(data.path()).await;
    let m = c.call("files.storage.local", json!({ "service": "minio" })).await.unwrap();
    assert_eq!((m["kind"].as_str(), m["host"].as_str(), m["preset"].as_str(), m["hasSecret"].as_bool(), m["pathStyle"].as_bool()), (Some("s3"), Some("127.0.0.1"), Some("local-minio"), Some(true), Some(true)), "{m}");
    assert!(m["conn"].as_str().unwrap().starts_with("s3:"));
    assert_eq!(c.call("files.storage.local", json!({ "service": "minio" })).await.unwrap()["id"], m["id"], "the same connection again");
    assert_eq!(c.call("files.storage.local", json!({ "service": "nope" })).await.unwrap_err().code, "BAD_PARAMS");

    let Some(bin) = minio_binary() else {
        common::test_tools::skip("no MinIO or SILO (set ENVKIT_TEST_MINIO): the S3 transfer half");
        return;
    };
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let console = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _minio = Kill(envkit_core::base::process::std_command(&bin)
        .args(["server", &srv.path().join("data").to_string_lossy(), "--address", &format!("127.0.0.1:{port}"), "--console-address", &format!("127.0.0.1:{console}"), "--quiet"])
        .env("MINIO_ROOT_USER", "envkittest")
        .env("MINIO_ROOT_PASSWORD", "envkittest-secret")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap());
    {
        let saved = c.call("files.storage.save", json!({ "conn": { "name": "Local S3", "kind": "s3", "host": format!("http://127.0.0.1:{port}"), "user": "envkittest", "pathStyle": true }, "password": "envkittest-secret" })).await.unwrap();
        assert_eq!((saved["insecureHttp"].as_bool(), saved["region"].as_str()), (Some(true), Some("us-east-1")), "{saved}");
        let conn = saved["conn"].as_str().unwrap().to_string();
        let mut up = false;
        for _ in 0..50 {
            c.call("files.connect", json!({ "sessionId": conn })).await.unwrap();
            let st = wait_conn(&c, &conn, "an answer", |s| s["phase"] == "connected" || s["phase"] == "failed").await;
            if st["phase"] == "connected" {
                up = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(up, "MinIO answered");
        let l = c.call("files.list", json!({ "conn": conn })).await.unwrap();
        assert_eq!(l["path"], "/");
        c.call("files.mkdir", json!({ "conn": conn, "dir": "/", "name": "shop-media" })).await.unwrap();
        c.call("files.mkdir", json!({ "conn": conn, "dir": "/shop-media", "name": "img" })).await.unwrap();
        let src = local.path().join("site");
        std::fs::create_dir_all(src.join("css")).unwrap();
        std::fs::write(src.join("index.html"), "<h1>s3</h1>").unwrap();
        std::fs::write(src.join("css/app.css"), vec![b'a'; 300_000]).unwrap();
        let r = c.call("xfer.copy", json!({ "from": "local", "paths": [src.to_string_lossy()], "to": conn, "dir": "/shop-media/img", "policy": "ask" })).await.unwrap();
        for j in wait_jobs(&c, r["ids"].as_array().unwrap()).await {
            assert_eq!(j["state"], "done", "{j}");
        }
        let l = c.call("files.list", json!({ "conn": conn, "path": "/shop-media/img/site" })).await.unwrap();
        let names: Vec<&str> = l["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"index.html") && names.contains(&"css") && !names.iter().any(|n| n.ends_with(".part")), "{l}");
        let down = local.path().join("down");
        std::fs::create_dir_all(&down).unwrap();
        let r = c.call("xfer.copy", json!({ "from": conn, "paths": ["/shop-media/img/site/css/app.css"], "to": "local", "dir": down.to_string_lossy(), "policy": "ask" })).await.unwrap();
        for j in wait_jobs(&c, r["ids"].as_array().unwrap()).await {
            assert_eq!(j["state"], "done", "{j}");
        }
        assert_eq!(std::fs::read(down.join("app.css")).unwrap().len(), 300_000);
        let rm = c.call("files.remove", json!({ "conn": conn, "paths": ["/shop-media"] })).await.unwrap();
        assert!(rm["removed"].as_u64().unwrap() >= 3, "{rm}");
        assert!(c.call("files.list", json!({ "conn": conn })).await.unwrap()["entries"].as_array().unwrap().is_empty());

        let bad = c.call("files.storage.save", json!({ "conn": { "name": "Bad S3", "kind": "s3", "host": format!("http://127.0.0.1:{port}"), "user": "envkittest", "pathStyle": true }, "password": "wrong-secret" })).await.unwrap();
        let bconn = bad["conn"].as_str().unwrap().to_string();
        c.call("files.connect", json!({ "sessionId": bconn })).await.unwrap();
        let st = wait_conn(&c, &bconn, "the refusal", |s| s["phase"] == "failed").await;
        assert_eq!(st["code"], "badPassword", "{st}");
        assert!(!all_text(&data.path().join("logs")).contains("envkittest-secret"), "no secret in the logs");
    }
}
