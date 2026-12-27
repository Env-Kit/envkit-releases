//! The Servers → SSH section through the real daemon, against an SSH server in this test
//! (russh's server, a fake shell and an SFTP server over a temp folder; nothing outside the
//! machine is reached):
//! - every ssh.* / sftp.* op is refused on a connection without the window's token;
//! - a password session (password only in the in-memory keystore, never in the sessions file);
//! - connect: the host key is asked about once (trust on first use), then known;
//! - the attach stream: the shell's output, the folder from OSC 7, input in order, resize;
//! - SFTP: list (the terminal's folder by default), upload (and its conflict), download, mkdir,
//!   rename, delete;
//! - broadcast input: one keystroke sent to two tabs' streams reaches both sessions;
//! - a second connect to the same server opens without a host-key question;
//! - the tab layout (split panes): stored per data folder, CONFLICT on a stale rev, pruned when a
//!   tab closes, pushed to every window;
//! - a tab moving to another window: the new window's attach replays the scrollback and takes the
//!   stream, the old window's late detach leaves it, no second login; a torn-off window's
//!   placement in the layout, pruned with its tab;
//! - the AI tools (MCP's ssh_*): refused until AI access, "Let AI tools use SSH servers" and the
//!   server's own switch are on (and a host key the window trusted), then run a command (capped
//!   output, timeout), read / write (overwrite guard) / list files, and every call is in the
//!   server's AI activity; the saved password is in no answer and no file.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
#[path = "common/ssh_fake.rs"]
mod ssh_fake;

use std::path::{Path, PathBuf};
use std::time::Duration;

use envkitd::client::Client;
use serde_json::{json, Value};
use ssh_fake::{start_server, start_server_opts, AI_PASSWORD};
use tokio::sync::mpsc;

/// Waits for an attach-stream message `pick` accepts (data is decoded and appended to `screen`).
async fn wait_for(rx: &mut mpsc::Receiver<Value>, screen: &mut String, what: &str, pick: impl Fn(&Value, &str) -> bool) -> Value {
    use base64::Engine as _;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let msg = tokio::time::timeout_at(deadline, rx.recv()).await.unwrap_or_else(|_| panic!("timed out waiting for {what}; screen so far: {screen:?}")).expect("attach stream ended");
        if msg["method"] == "ssh.data" {
            let b = base64::engine::general_purpose::STANDARD.decode(msg["params"]["b64"].as_str().unwrap()).unwrap();
            screen.push_str(&String::from_utf8_lossy(&b));
        }
        if pick(&msg, screen) {
            return msg;
        }
    }
}

/// The tab's state in a `state` event, or in the `tab` event an attach starts with.
fn state_of(m: &Value) -> Option<&Value> {
    let ev = &m["params"]["event"];
    (m["method"] == "ssh.event").then_some(())?;
    match ev["type"].as_str()? {
        "state" => Some(&ev["state"]),
        "tab" => Some(&ev["tab"]["state"]),
        _ => None,
    }
}

fn phase_is(m: &Value, p: &str) -> bool {
    state_of(m).is_some_and(|s| s["phase"] == p)
}

fn cwd_is(m: &Value, p: &str) -> bool {
    m["method"] == "ssh.event" && m["params"]["event"]["type"] == "cwd" && m["params"]["event"]["path"] == p
}

async fn window_client(data: &Path, events: Option<mpsc::Sender<Value>>) -> Client {
    let c = Client::connect(&envkit_core::DataDir::new(data).socket(), events).await.unwrap();
    let token = std::fs::read_to_string(data.join("run").join("window.token")).unwrap();
    c.call("shell.hello", json!({ "token": token.trim() })).await.unwrap();
    c
}

async fn wait_transfer(c: &Client, id: &str) -> Value {
    for _ in 0..200 {
        let list = c.call("sftp.transfers", Value::Null).await.unwrap();
        if let Some(t) = list.as_array().unwrap().iter().find(|t| t["id"] == id) {
            if matches!(t["state"].as_str(), Some("done" | "failed" | "canceled")) {
                return t.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("transfer {id} didn't finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_section_end_to_end() {
    let (data, home, remote, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv/www")).unwrap();
    std::fs::write(remote.path().join("srv/www/index.html"), "<h1>hi</h1>").unwrap();
    let (port, seen) = start_server(remote.path()).await;
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;

    // Not the window: refused, every op.
    for op in ["ssh.sessions", "ssh.publicKey", "ssh.connect", "sftp.list", "ssh.attach", "sftp.pause", "sftp.resume", "sftp.retry"] {
        let e = plain.call(op, json!({})).await.unwrap_err();
        assert_eq!(e.code, "NOT_FOR_THIS_CLIENT", "{op}");
    }
    assert_eq!(plain.call("shell.hello", json!({ "token": "guess" })).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT");
    assert_eq!(plain.call("ssh.sessions", json!({})).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT");

    let c = window_client(data.path(), None).await;
    // EnvKit's own key: made on the first ask, the same line after that.
    let key = c.call("ssh.publicKey", json!({})).await.unwrap();
    assert!(key["publicKey"].as_str().unwrap().starts_with("ssh-ed25519 AAAA"), "{key}");
    assert_eq!(c.call("ssh.publicKey", json!({})).await.unwrap(), key);
    let saved = c.call("ssh.saveSession", json!({ "session": { "name": "testbox", "host": "127.0.0.1", "port": port, "auth": "password" }, "password": "pw" })).await.unwrap();
    assert_eq!(saved["hasPassword"], true);
    assert_eq!(saved["user"], "root");
    let sid = saved["id"].as_str().unwrap().to_string();
    assert!(!std::fs::read_to_string(data.path().join("ssh/sessions.json")).unwrap().contains("\"pw\""));
    let list = c.call("ssh.sessions", json!({})).await.unwrap();
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);

    // Connect, then attach on a second connection (the window's terminal stream).
    let tab = c.call("ssh.connect", json!({ "sessionId": sid, "cols": 100, "rows": 30 })).await.unwrap()["tab"].as_str().unwrap().to_string();
    let (tx, mut rx) = mpsc::channel(4096);
    let stream = window_client(data.path(), Some(tx)).await;
    stream.call("ssh.attach", json!({ "tab": tab })).await.unwrap();
    let mut screen = String::new();
    let ask = wait_for(&mut rx, &mut screen, "the host-key question", |m, _| phase_is(m, "hostKey")).await;
    let hk = &state_of(&ask).unwrap()["hostKey"];
    assert_eq!(hk["kind"], "ssh-ed25519");
    assert!(hk["fingerprint"].as_str().unwrap().starts_with("SHA256:"));
    assert_eq!(hk["changed"], false);
    c.call("ssh.hostKeyAnswer", json!({ "tab": tab, "trust": true })).await.unwrap();
    wait_for(&mut rx, &mut screen, "connected", |m, _| phase_is(m, "connected")).await;
    wait_for(&mut rx, &mut screen, "the greeting", |_, s| s.contains("welcome to testbox")).await;
    wait_for(&mut rx, &mut screen, "the first folder", |m, _| cwd_is(m, "/srv")).await;
    assert!(std::fs::read_to_string(data.path().join("ssh/known_hosts")).unwrap().contains(&format!("[127.0.0.1]:{port} ssh-ed25519 ")));
    {
        let s = seen.lock().unwrap();
        assert_eq!(s.sizes[0], (100, 30));
        assert!(s.env.iter().any(|(k, v)| k == "LC_ENVKIT_TAB" && !v.is_empty()));
        assert!(s.execs.iter().any(|e| e.starts_with("exec /bin/sh -c '")), "{:?}", s.execs);
    }

    // Typing: in order, echoed, and the folder follows the shell.
    for chunk in ["c", "d", " ", "w", "w", "w", "\r"] {
        assert!(stream.notify("ssh.input", json!({ "data": chunk })));
    }
    wait_for(&mut rx, &mut screen, "the folder after cd", |m, _| cwd_is(m, "/srv/www")).await;
    assert!(screen.contains("cd www"));
    assert_eq!(seen.lock().unwrap().typed, b"cd www\r");
    assert!(stream.notify("ssh.resize", json!({ "cols": 132, "rows": 36 })));
    for _ in 0..100 {
        if seen.lock().unwrap().sizes.contains(&(132, 36)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(seen.lock().unwrap().sizes.contains(&(132, 36)));
    let tabs = c.call("ssh.tabs", Value::Null).await.unwrap();
    assert_eq!(tabs[0]["cwd"], "/srv/www");
    assert_eq!(tabs[0]["state"]["phase"], "connected");
    assert!(c.call("ssh.ping", json!({ "tab": tab })).await.unwrap()["ms"].is_u64());

    // SFTP: the panel's default is the terminal's folder.
    let l = c.call("sftp.list", json!({ "tab": tab })).await.unwrap();
    assert_eq!(l["path"], "/srv/www");
    let names: Vec<&str> = l["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["index.html"]);
    assert_eq!(l["entries"][0]["kind"], "file");
    assert_eq!(l["entries"][0]["size"], 11);
    let root = c.call("sftp.list", json!({ "tab": tab, "path": "/" })).await.unwrap();
    assert!(root["entries"].as_array().unwrap().iter().any(|e| e["name"] == "srv" && e["kind"] == "dir"));

    // Upload (a file and a folder), then the same name again is a conflict.
    let up = local.path().join("logo.svg");
    std::fs::write(&up, vec![b'x'; 600_000]).unwrap();
    std::fs::create_dir_all(local.path().join("assets/css")).unwrap();
    std::fs::write(local.path().join("assets/css/app.css"), "body{}").unwrap();
    let r = c.call("sftp.upload", json!({ "tab": tab, "paths": [up.to_string_lossy(), local.path().join("assets").to_string_lossy()], "dir": "/srv/www" })).await.unwrap();
    let ids: Vec<String> = r["ids"].as_array().unwrap().iter().map(|i| i.as_str().unwrap().to_string()).collect();
    assert_eq!(ids.len(), 2);
    for id in &ids {
        let t = wait_transfer(&c, id).await;
        assert_eq!(t["state"], "done", "{t}");
    }
    assert_eq!(std::fs::read(remote.path().join("srv/www/logo.svg")).unwrap().len(), 600_000);
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/assets/css/app.css")).unwrap(), "body{}");
    let again = c.call("sftp.upload", json!({ "tab": tab, "paths": [up.to_string_lossy()], "dir": "/srv/www" })).await.unwrap();
    assert_eq!(again["conflicts"], json!(["logo.svg"]));

    // Download through .part, renamed when complete.
    let dest = local.path().join("index-copy.html");
    let d = c.call("sftp.download", json!({ "tab": tab, "path": "/srv/www/index.html", "localPath": dest.to_string_lossy() })).await.unwrap();
    let t = wait_transfer(&c, d["ids"][0].as_str().unwrap()).await;
    assert_eq!(t["state"], "done");
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "<h1>hi</h1>");
    assert!(!local.path().join("index-copy.html.part").exists());

    // Pause / resume / retry from the window (a slowed server, so the upload is caught early).
    seen.lock().unwrap().io_delay = Duration::from_millis(20);
    let big = local.path().join("big.bin");
    std::fs::write(&big, vec![b'y'; 2_000_000]).unwrap();
    let r = c.call("sftp.upload", json!({ "tab": tab, "paths": [big.to_string_lossy()], "dir": "/srv/www" })).await.unwrap();
    let id = r["ids"][0].as_str().unwrap().to_string();
    assert_eq!(c.call("sftp.pause", json!({ "id": id })).await.unwrap()["ok"], true);
    let mut paused = false;
    for _ in 0..200 {
        let list = c.call("sftp.transfers", Value::Null).await.unwrap();
        if list.as_array().unwrap().iter().any(|t| t["id"] == id.as_str() && t["state"] == "paused") {
            paused = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(paused, "the upload didn't pause");
    assert!(!remote.path().join("srv/www/big.bin").exists());
    seen.lock().unwrap().io_delay = Duration::ZERO;
    assert_eq!(c.call("sftp.resume", json!({ "id": id })).await.unwrap()["ok"], true);
    assert_eq!(wait_transfer(&c, &id).await["state"], "done");
    assert_eq!(std::fs::metadata(remote.path().join("srv/www/big.bin")).unwrap().len(), 2_000_000);
    assert!(!remote.path().join("srv/www/big.bin.part").exists());
    assert_eq!(c.call("sftp.retry", json!({ "id": id })).await.unwrap()["ok"], false, "a done transfer isn't retried");
    std::fs::remove_file(remote.path().join("srv/www/big.bin")).unwrap();

    // mkdir, rename, delete (a folder tree).
    c.call("sftp.mkdir", json!({ "tab": tab, "dir": "/srv/www", "name": "uploads" })).await.unwrap();
    assert!(remote.path().join("srv/www/uploads").is_dir());
    assert!(c.call("sftp.mkdir", json!({ "tab": tab, "dir": "/srv/www", "name": "../x" })).await.is_err());
    c.call("sftp.rename", json!({ "tab": tab, "from": "/srv/www/logo.svg", "to": "/srv/www/brand.svg" })).await.unwrap();
    assert!(remote.path().join("srv/www/brand.svg").is_file());
    assert!(c.call("sftp.rename", json!({ "tab": tab, "from": "/srv/www/brand.svg", "to": "/srv/www/index.html" })).await.is_err());
    let rm = c.call("sftp.remove", json!({ "tab": tab, "path": "/srv/www/assets" })).await.unwrap();
    assert_eq!(rm["removed"], 3);
    assert!(!remote.path().join("srv/www/assets").exists());
    // A system folder needs its path typed back.
    assert_eq!(c.call("sftp.remove", json!({ "tab": tab, "path": "/srv" })).await.unwrap_err().code, "PROTECTED");
    assert!(remote.path().join("srv").is_dir());

    // The editor: read a text file, save it back (temp file + rename), a stale save is a
    // CONFLICT until forced, binary and image reads, new file, duplicate.
    let f = c.call("sftp.read", json!({ "tab": tab, "path": "/srv/www/index.html" })).await.unwrap();
    assert_eq!(f["text"], "<h1>hi</h1>");
    let saved = c.call("sftp.write", json!({ "tab": tab, "path": "/srv/www/index.html", "text": "<h1>edited</h1>
", "mtime": f["mtime"], "size": f["size"] })).await.unwrap();
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/index.html")).unwrap(), "<h1>edited</h1>
");
    assert_eq!(saved["size"], 16);
    let leftovers: Vec<_> = std::fs::read_dir(remote.path().join("srv/www")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.contains(".envkit-")).collect();
    assert!(leftovers.is_empty(), "temp files left behind: {leftovers:?}");
    let stale = c.call("sftp.write", json!({ "tab": tab, "path": "/srv/www/index.html", "text": "old view", "mtime": f["mtime"], "size": f["size"] })).await.unwrap_err();
    assert_eq!(stale.code, "CONFLICT");
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/index.html")).unwrap(), "<h1>edited</h1>
");
    c.call("sftp.write", json!({ "tab": tab, "path": "/srv/www/index.html", "text": "forced", "mtime": f["mtime"], "size": f["size"], "force": true })).await.unwrap();
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/index.html")).unwrap(), "forced");
    std::fs::write(remote.path().join("srv/www/blob.bin"), [0u8, 159, 146, 150, 0]).unwrap();
    assert_eq!(c.call("sftp.read", json!({ "tab": tab, "path": "/srv/www/blob.bin" })).await.unwrap()["binary"], true);
    assert_eq!(c.call("sftp.read", json!({ "tab": tab, "path": "/srv/www/blob.bin", "image": true })).await.unwrap()["b64"], "AJ+SlgA=");
    assert!(c.call("sftp.read", json!({ "tab": tab, "path": "/srv/www" })).await.is_err());
    // The viewer's byte reads: a range from an offset, the end marked; past the end is empty.
    let r = c.call("sftp.readRange", json!({ "tab": tab, "path": "/srv/www/blob.bin", "offset": 1, "length": 3 })).await.unwrap();
    assert_eq!((r["b64"].as_str(), r["eof"].as_bool(), r["size"].as_u64(), r["offset"].as_u64()), (Some("n5KW"), Some(false), Some(5), Some(1)));
    let r = c.call("sftp.readRange", json!({ "tab": tab, "path": "/srv/www/blob.bin", "offset": 3 })).await.unwrap();
    assert_eq!((r["b64"].as_str(), r["eof"].as_bool()), (Some("lgA="), Some(true)));
    let r = c.call("sftp.readRange", json!({ "tab": tab, "path": "/srv/www/blob.bin", "offset": 9 })).await.unwrap();
    assert_eq!((r["b64"].as_str(), r["eof"].as_bool()), (Some(""), Some(true)));
    assert!(c.call("sftp.readRange", json!({ "tab": tab, "path": "/srv/www" })).await.is_err());
    // An archive is listed by the server (read-only), extracted only on request.
    let a = c.call("sftp.archive", json!({ "tab": tab, "path": "/srv/www/site.zip" })).await.unwrap();
    assert_eq!(a["kind"], "zip");
    assert_eq!(a["entries"].as_array().map(Vec::len), Some(2));
    assert_eq!(a["entries"][1]["name"], "site/index.php");
    assert!(c.call("sftp.archive", json!({ "tab": tab, "path": "/srv/www/notes.txt" })).await.is_err());
    assert!(c.call("sftp.archive", json!({ "tab": tab, "path": "/srv/www/gone.tgz" })).await.unwrap_err().message.contains("tar isn't installed"));
    let x = c.call("sftp.extract", json!({ "tab": tab, "path": "/srv/www/site.zip" })).await.unwrap();
    assert_eq!((x["dir"].as_str(), x["ok"].as_bool()), (Some("/srv/www"), Some(true)));
    assert!(seen.lock().unwrap().execs.iter().any(|e| e == "LC_ALL=C unzip -n -q '/srv/www/site.zip' -d '/srv/www' 2>&1"));
    c.call("sftp.newFile", json!({ "tab": tab, "dir": "/srv/www", "name": "notes.md" })).await.unwrap();
    assert_eq!(std::fs::read(remote.path().join("srv/www/notes.md")).unwrap().len(), 0);
    assert!(c.call("sftp.newFile", json!({ "tab": tab, "dir": "/srv/www", "name": "notes.md" })).await.is_err());
    let dup = c.call("sftp.duplicate", json!({ "tab": tab, "path": "/srv/www/index.html" })).await.unwrap();
    assert_eq!(dup["path"], "/srv/www/index copy.html");
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/index copy.html")).unwrap(), "forced");
    assert_eq!(c.call("sftp.duplicate", json!({ "tab": tab, "path": "/srv/www/index.html" })).await.unwrap()["path"], "/srv/www/index copy 2.html");

    // Permissions: a folder and what is in it (folders 755, files 644, the folder itself 750,
    // owner www-data), one file alone; nothing to change is refused.
    std::fs::create_dir_all(remote.path().join("srv/www/app/sub")).unwrap();
    std::fs::write(remote.path().join("srv/www/app/a.php"), "<?php // a").unwrap();
    std::fs::write(remote.path().join("srv/www/app/sub/b.php"), "<?php // b").unwrap();
    seen.lock().unwrap().setstat.clear();
    let ch = c.call("sftp.chmod", json!({ "tab": tab, "paths": ["/srv/www/app"], "mode": 0o750, "recursive": true, "fileMode": 0o644, "dirMode": 0o755, "uid": 33, "gid": 33 })).await.unwrap();
    assert_eq!(ch["changed"], 4, "{ch}");
    assert_eq!(ch["failedCount"], 0);
    {
        let s = seen.lock().unwrap();
        let mode_of = |p: &str| s.setstat.iter().find(|x| x.0 == p && x.1.is_some()).and_then(|x| x.1);
        assert_eq!(mode_of("/srv/www/app"), Some(0o750));
        assert_eq!(mode_of("/srv/www/app/sub"), Some(0o755));
        assert_eq!(mode_of("/srv/www/app/a.php"), Some(0o644));
        assert_eq!(mode_of("/srv/www/app/sub/b.php"), Some(0o644));
        assert_eq!(s.setstat.iter().filter(|x| x.2 == Some(33) && x.3 == Some(33)).count(), 4, "{:?}", s.setstat);
    }
    seen.lock().unwrap().setstat.clear();
    assert_eq!(c.call("sftp.chmod", json!({ "tab": tab, "paths": ["/srv/www/index.html"], "mode": 0o600 })).await.unwrap()["changed"], 1);
    assert_eq!(seen.lock().unwrap().setstat, vec![("/srv/www/index.html".to_string(), Some(0o600), None, None)]);
    assert_eq!(c.call("sftp.chmod", json!({ "tab": tab, "paths": ["/srv/www/index.html"] })).await.unwrap_err().code, "BAD_PARAMS");
    assert_eq!(c.call("sftp.chmod", json!({ "tab": tab, "paths": ["/srv/www/nope"], "mode": 0o644 })).await.unwrap()["failedCount"], 1);
    let owners = c.call("sftp.owners", json!({ "tab": tab })).await.unwrap();
    assert_eq!(owners["root"], true);
    assert!(owners["users"].as_array().unwrap().iter().any(|u| u["name"] == "www-data" && u["id"] == 33), "{owners}");

    // Copy (no cp on this server: over SFTP): a folder and a file into another folder, a file
    // into its own folder (`copy 3`), never a folder into itself.
    let cp = c.call("sftp.copy", json!({ "tab": tab, "paths": ["/srv/www/app", "/srv/www/index.html"], "dir": "/srv/www/uploads" })).await.unwrap();
    assert_eq!(cp["paths"], json!(["/srv/www/uploads/app", "/srv/www/uploads/index.html"]), "{cp}");
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/uploads/app/sub/b.php")).unwrap(), "<?php // b");
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/uploads/index.html")).unwrap(), "forced");
    assert!(seen.lock().unwrap().execs.iter().any(|e| e.starts_with("cp -a -- '/srv/www/app' ")), "cp was tried first");
    let same = c.call("sftp.copy", json!({ "tab": tab, "paths": ["/srv/www/index.html"], "dir": "/srv/www" })).await.unwrap();
    assert_eq!(same["paths"], json!(["/srv/www/index copy 3.html"]));
    let into = c.call("sftp.copy", json!({ "tab": tab, "paths": ["/srv/www/app"], "dir": "/srv/www/app/sub" })).await.unwrap();
    assert_eq!(into["failedCount"], 1);
    assert!(!remote.path().join("srv/www/app/sub/app").exists());

    // Download into a picked folder: a folder with what is in it, then again under a free name.
    let picked = local.path().join("picked");
    std::fs::create_dir_all(&picked).unwrap();
    for want in ["app", "app (2)"] {
        let d = c.call("sftp.download", json!({ "tab": tab, "path": "/srv/www/app", "localDir": picked.to_string_lossy() })).await.unwrap();
        let ids = d["ids"].as_array().unwrap();
        assert_eq!(ids.len(), 2, "{want}: {d}");
        for id in ids {
            assert_eq!(wait_transfer(&c, id.as_str().unwrap()).await["state"], "done");
        }
        assert_eq!(std::fs::read_to_string(picked.join(want).join("sub").join("b.php")).unwrap(), "<?php // b");
    }

    // "Open terminal here" types a quoted cd.
    c.call("ssh.cd", json!({ "tab": tab, "path": "/srv" })).await.unwrap();
    wait_for(&mut rx, &mut screen, "the folder after Open terminal here", |m, _| cwd_is(m, "/srv")).await;

    // Broadcast input (split panes): the window sends each keystroke typed in one pane to every
    // receiving pane by the same ssh.input on each pane's own attach stream. One "cd www" typed
    // once reaches both sessions, in order, and each shell follows it on its own.
    let tab_b = c.call("ssh.connect", json!({ "sessionId": sid })).await.unwrap()["tab"].as_str().unwrap().to_string();
    let (tx_b, mut rx_b) = mpsc::channel(4096);
    let stream_b = window_client(data.path(), Some(tx_b)).await;
    stream_b.call("ssh.attach", json!({ "tab": tab_b })).await.unwrap();
    let mut screen_b = String::new();
    wait_for(&mut rx_b, &mut screen_b, "the second pane's prompt", |_, s| s.ends_with("$ ")).await;
    seen.lock().unwrap().typed.clear();
    for chunk in ["c", "d", " ", "w", "w", "w", "\r"] {
        assert!(stream.notify("ssh.input", json!({ "data": chunk })));
        assert!(stream_b.notify("ssh.input", json!({ "data": chunk })));
    }
    wait_for(&mut rx, &mut screen, "the first pane after the broadcast cd", |m, _| cwd_is(m, "/srv/www")).await;
    wait_for(&mut rx_b, &mut screen_b, "the second pane after the broadcast cd", |m, _| cwd_is(m, "/srv/www")).await;
    assert!(screen_b.contains("cd www"), "{screen_b:?}");
    {
        let typed = seen.lock().unwrap().typed.clone();
        assert_eq!(typed.iter().filter(|&&b| b == b'\r').count(), 2, "{:?}", String::from_utf8_lossy(&typed));
        assert_eq!(typed.len(), 2 * "cd www\r".len());
    }
    assert_eq!(c.call("ssh.close", json!({ "tab": tab_b })).await.unwrap()["closed"], true);
    c.call("ssh.cd", json!({ "tab": tab, "path": "/srv" })).await.unwrap();
    wait_for(&mut rx, &mut screen, "the folder back at /srv", |m, _| cwd_is(m, "/srv")).await;

    // Close; a new tab to the same server: the key is known now, no question.
    assert_eq!(c.call("ssh.close", json!({ "tab": tab })).await.unwrap()["closed"], true);
    let tab2 = c.call("ssh.connect", json!({ "sessionId": sid })).await.unwrap()["tab"].as_str().unwrap().to_string();
    let (tx2, mut rx2) = mpsc::channel(4096);
    let stream2 = window_client(data.path(), Some(tx2)).await;
    stream2.call("ssh.attach", json!({ "tab": tab2 })).await.unwrap();
    let mut screen2 = String::new();
    let m = wait_for(&mut rx2, &mut screen2, "connected or a question", |m, _| phase_is(m, "connected") || phase_is(m, "hostKey")).await;
    assert!(phase_is(&m, "connected"), "a known key was asked about again: {m}");
    let sessions = c.call("ssh.sessions", json!({})).await.unwrap();
    assert!(sessions["sessions"][0]["lastConnected"].is_u64());

    // Flow control: without acks the daemon stops near its credit (256 KiB) and drops nothing;
    // acking lets the rest through.
    wait_for(&mut rx2, &mut screen2, "the prompt", |_, s| s.ends_with("$ ")).await;
    assert!(stream2.notify("ssh.input", json!({ "data": "flood\r" })));
    let mut got = 0usize;
    let quiet = tokio::time::Instant::now() + Duration::from_millis(1500);
    while let Ok(Some(m)) = tokio::time::timeout_at(quiet, rx2.recv()).await {
        if m["method"] == "ssh.data" {
            use base64::Engine as _;
            got += base64::engine::general_purpose::STANDARD.decode(m["params"]["b64"].as_str().unwrap()).unwrap().len();
        }
    }
    assert!(got > 0 && got < 256 * 1024 + 64 * 1024, "unacked output went past the credit: {got}");
    let mut flood = String::new();
    let mut total = got;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    assert!(stream2.notify("ssh.ack", json!({ "bytes": got })));
    while !flood.contains("FLOOD-END") {
        let m = tokio::time::timeout_at(deadline, rx2.recv()).await.expect("flood stalled after acks").unwrap();
        if m["method"] == "ssh.data" {
            use base64::Engine as _;
            let b = base64::engine::general_purpose::STANDARD.decode(m["params"]["b64"].as_str().unwrap()).unwrap();
            total += b.len();
            flood.push_str(&String::from_utf8_lossy(&b[b.len().saturating_sub(16)..]));
            assert!(stream2.notify("ssh.ack", json!({ "bytes": b.len() })));
        }
    }
    // Everything arrived: the echo, the 2 MiB and the end marker.
    assert!(total >= 64 * 32 * 1024 + "FLOOD-END".len(), "{total}");

    // A wrong password is a clear failure.
    let bad = c.call("ssh.connect", json!({ "quick": { "host": "127.0.0.1", "port": port, "auth": "password" }, "password": "nope" })).await.unwrap()["tab"].as_str().unwrap().to_string();
    let (tx3, mut rx3) = mpsc::channel(4096);
    let stream3 = window_client(data.path(), Some(tx3)).await;
    stream3.call("ssh.attach", json!({ "tab": bad })).await.unwrap();
    let mut s3 = String::new();
    let f = wait_for(&mut rx3, &mut s3, "the failed state", |m, _| phase_is(m, "failed")).await;
    assert_eq!(state_of(&f).unwrap()["code"], "badPassword");
}

/// Every file under `dir` (to check a secret is in none).
fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            all_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

async fn wait_phase(c: &Client, tab: &str, phase: &str) {
    for _ in 0..400 {
        let tabs = c.call("ssh.tabs", Value::Null).await.unwrap();
        if tabs.as_array().unwrap().iter().any(|t| t["tab"] == tab && t["state"]["phase"] == phase) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("tab {tab} never reached {phase}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_ai_tools_end_to_end() {
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv/www")).unwrap();
    std::fs::write(remote.path().join("srv/www/index.html"), "<h1>hi</h1>").unwrap();
    std::fs::write(remote.path().join("srv/www/blob.bin"), [0u8, 159, 146, 150, 0]).unwrap();
    let (port, seen) = start_server(remote.path()).await;
    // `ai` is what envkit-mcp is: a plain daemon client calling the tools by name.
    let (_daemon, ai) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path(), None).await;
    let saved = c
        .call("ssh.saveSession", json!({ "session": { "name": "prod-box", "host": "127.0.0.1", "port": port, "auth": "password", "aiAllowed": true }, "password": AI_PASSWORD }))
        .await
        .unwrap();
    assert_eq!(saved["aiAllowed"], true);
    let sid = saved["id"].as_str().unwrap().to_string();
    let other = c.call("ssh.saveSession", json!({ "session": { "name": "private", "host": "127.0.0.1", "port": port, "auth": "password" }, "password": AI_PASSWORD })).await.unwrap();
    assert_eq!(other["aiAllowed"], false);
    let oid = other["id"].as_str().unwrap().to_string();

    // AI access off, then "Let AI tools use SSH servers" off: refused, with what to turn on.
    assert_eq!(ai.call("ssh_list_servers", json!({})).await.unwrap_err().code, "AI_SSH_OFF");
    c.call("mcp.setEnabled", json!({ "enabled": true })).await.unwrap();
    let e = ai.call("ssh_run", json!({ "server": sid, "command": "echo-test" })).await.unwrap_err();
    assert_eq!(e.code, "AI_SSH_OFF");
    assert!(e.message.contains("Let AI tools use SSH servers"), "{}", e.message);
    // An AI client can't turn the switches on itself, nor read the activity.
    for (op, p) in [("ssh.setAiAccess", json!({ "enabled": true })), ("ssh.saveSession", json!({ "session": { "id": oid, "host": "127.0.0.1", "aiAllowed": true } })), ("ssh.aiActivity", json!({}))] {
        assert_eq!(ai.call(op, p).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT", "{op}");
    }
    let s = c.call("ssh.setAiAccess", json!({ "enabled": true })).await.unwrap();
    assert_eq!((s["enabled"].clone(), s["mcpEnabled"].clone()), (json!(true), json!(true)));

    // Only the allowed session is listed, without secrets.
    let l = ai.call("ssh_list_servers", json!({})).await.unwrap();
    assert_eq!(l["servers"], json!([{ "id": sid, "name": "prod-box", "host": "127.0.0.1", "port": port, "user": "root", "source": "session" }]));
    assert_eq!(ai.call("ssh_run", json!({ "server": oid, "command": "echo-test" })).await.unwrap_err().code, "NOT_ALLOWED");

    // A host key the window never trusted: refused, and the user is told to connect once.
    let e = ai.call("ssh_run", json!({ "server": sid, "command": "echo-test" })).await.unwrap_err();
    assert_eq!(e.code, "HOST_KEY_UNKNOWN", "{}", e.message);
    assert!(!data.path().join("ssh/known_hosts").exists(), "an AI call trusted a key");
    let tab = c.call("ssh.connect", json!({ "sessionId": sid })).await.unwrap()["tab"].as_str().unwrap().to_string();
    wait_phase(&c, &tab, "hostKey").await;
    c.call("ssh.hostKeyAnswer", json!({ "tab": tab, "trust": true })).await.unwrap();
    wait_phase(&c, &tab, "connected").await;
    c.call("ssh.close", json!({ "tab": tab })).await.unwrap();
    let ptys_before = seen.lock().unwrap().sizes.len();

    // A command in a folder: both streams and the exit code, no terminal.
    let r = ai.call("ssh_run", json!({ "server": sid, "command": "echo-test hi", "cwd": "/srv/my app" })).await.unwrap();
    assert_eq!(r["exitCode"], 0, "{r}");
    assert_eq!(r["stdout"], "ran: cd -- '/srv/my app' && echo-test hi\n");
    assert_eq!(r["stderr"], "note\n");
    assert_eq!((r["timedOut"].clone(), r["stdoutTruncated"].clone()), (json!(false), json!(false)));
    // Too much output: each stream capped at 64 KB, flagged.
    let r = ai.call("ssh_run", json!({ "server": sid, "command": "big-output" })).await.unwrap();
    assert_eq!(r["exitCode"], 3);
    assert_eq!(r["stdout"].as_str().unwrap().len(), 64 * 1024);
    assert_eq!(r["stderr"].as_str().unwrap().len(), 64 * 1024);
    assert_eq!((r["stdoutTruncated"].clone(), r["stderrTruncated"].clone()), (json!(true), json!(true)));
    // A command that never ends: cut off at the timeout.
    let t0 = std::time::Instant::now();
    let r = ai.call("ssh_run", json!({ "server": sid, "command": "sleep-forever", "timeout": 1 })).await.unwrap();
    assert_eq!(r["timedOut"], true);
    assert!(r["exitCode"].is_null());
    assert!(t0.elapsed() < Duration::from_secs(10));
    assert_eq!(seen.lock().unwrap().sizes.len(), ptys_before, "an AI command asked for a terminal");
    assert_eq!(ai.call("ssh_run", json!({ "server": sid, "command": "top", "pty": true })).await.unwrap_err().code, "BAD_PARAMS");

    // Files: list, read (text, cut, binary, base64), write (new, refused, overwrite).
    let l = ai.call("ssh_list_dir", json!({ "server": sid, "path": "/srv/www" })).await.unwrap();
    let mut names: Vec<&str> = l["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["blob.bin", "index.html"]);
    let f = ai.call("ssh_read_file", json!({ "server": sid, "path": "/srv/www/index.html" })).await.unwrap();
    assert_eq!((f["text"].clone(), f["truncated"].clone()), (json!("<h1>hi</h1>"), json!(false)));
    // Relative to the login's home (the test server's is /).
    let cut = ai.call("ssh_read_file", json!({ "server": sid, "path": "srv/www/index.html", "maxBytes": 3 })).await.unwrap();
    assert_eq!((cut["text"].clone(), cut["truncated"].clone()), (json!("<h1"), json!(true)));
    assert_eq!(ai.call("ssh_read_file", json!({ "server": sid, "path": "/srv/www/blob.bin" })).await.unwrap()["binary"], true);
    assert_eq!(ai.call("ssh_read_file", json!({ "server": sid, "path": "/srv/www/blob.bin", "base64": true })).await.unwrap()["b64"], "AJ+SlgA=");
    let w = ai.call("ssh_write_file", json!({ "server": sid, "path": "/srv/www/new.txt", "content": "first\n" })).await.unwrap();
    assert_eq!(w["created"], true);
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/new.txt")).unwrap(), "first\n");
    let e = ai.call("ssh_write_file", json!({ "server": sid, "path": "/srv/www/new.txt", "content": "second\n" })).await.unwrap_err();
    assert_eq!(e.code, "EXISTS");
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/new.txt")).unwrap(), "first\n");
    // The server won't say whether the file is there: that isn't "no".
    seen.lock().unwrap().no_stat.push("/srv/www/new.txt".into());
    let e = ai.call("ssh_write_file", json!({ "server": sid, "path": "/srv/www/new.txt", "content": "second\n" })).await.unwrap_err();
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/new.txt")).unwrap(), "first\n");
    assert!(e.message.starts_with("Couldn't check whether /srv/www/new.txt is there already"), "{}", e.message);
    seen.lock().unwrap().no_stat.clear();
    let w = ai.call("ssh_write_file", json!({ "server": sid, "path": "/srv/www/new.txt", "content": "second\n", "overwrite": true })).await.unwrap();
    assert_eq!(w["created"], false);
    assert_eq!(std::fs::read_to_string(remote.path().join("srv/www/new.txt")).unwrap(), "second\n");
    let leftovers: Vec<_> = std::fs::read_dir(remote.path().join("srv/www")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.contains(".envkit-")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // The audit list: every call on this server, newest first, refusals too.
    let a = c.call("ssh.aiActivity", json!({ "server": sid })).await.unwrap();
    let entries = a["entries"].as_array().unwrap();
    let tools: Vec<&str> = entries.iter().map(|e| e["tool"].as_str().unwrap()).collect();
    assert_eq!(&tools[..3], ["ssh_write_file", "ssh_write_file", "ssh_write_file"]);
    assert_eq!(entries[2]["code"], "EXISTS");
    let timed = entries.iter().find(|e| e["detail"] == "sleep-forever").unwrap();
    assert_eq!((timed["timedOut"].clone(), timed["ok"].clone()), (json!(true), json!(true)));
    let first_run = entries.iter().find(|e| e["detail"] == "echo-test hi (in /srv/my app)").unwrap();
    assert_eq!((first_run["exitCode"].clone(), first_run["name"].clone()), (json!(0), json!("prod-box")));
    assert!(entries.iter().any(|e| e["code"] == "HOST_KEY_UNKNOWN"));
    assert!(entries.iter().any(|e| e["code"] == "AI_SSH_OFF"));
    assert!(entries.iter().all(|e| e["server"] == sid.as_str()));

    // The password is in no answer, no audit entry and no file (only the keystore has it).
    assert!(!a.to_string().contains(AI_PASSWORD) && !l.to_string().contains(AI_PASSWORD));
    let mut found = Vec::new();
    all_files(data.path(), &mut found);
    for f in &found {
        let text = String::from_utf8_lossy(&std::fs::read(f).unwrap_or_default()).to_string();
        assert!(!text.contains(AI_PASSWORD), "{} holds the password", f.display());
        // The commands are in the audit list, not in the daemon's log.
        if f.extension().is_some_and(|x| x == "log") {
            assert!(!text.contains("echo-test"), "{} has an AI command", f.display());
        }
    }

    // Turned off again: refused.
    c.call("ssh.setAiAccess", json!({ "enabled": false })).await.unwrap();
    assert_eq!(ai.call("ssh_run", json!({ "server": sid, "command": "echo-test" })).await.unwrap_err().code, "AI_SSH_OFF");
    // The MCP layer checks the arguments before the daemon (as envkit-mcp does).
    let (op, _) = envkit_core::api::mcp_setup::prepare_call(&json!({ "name": "ssh_run", "arguments": { "server": sid, "command": "id" } })).unwrap();
    assert_eq!(op.name, "ssh_run");
}

/// The tab's state once `pick` accepts it.
async fn wait_state(c: &Client, tab: &str, what: &str, pick: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let tabs = c.call("ssh.tabs", Value::Null).await.unwrap();
        if let Some(t) = tabs.as_array().unwrap().iter().find(|t| t["tab"] == tab) {
            if pick(&t["state"]) {
                return t["state"].clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let tabs = c.call("ssh.tabs", Value::Null).await.unwrap();
    panic!("tab {tab} never reached {what}: {tabs}");
}

/// A server reached only through another (ssh -J): office-db behind bastion.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_jump_host_end_to_end() {
    let (data, home, remote_a, remote_b, local) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote_b.path().join("srv/www")).unwrap();
    std::fs::write(remote_b.path().join("srv/www/index.html"), "<h1>behind</h1>").unwrap();
    let (port_a, seen_a) = start_server(remote_a.path()).await;
    let (port_b, seen_b) = start_server(remote_b.path()).await;
    let (port_c, _) = start_server_opts(remote_a.path(), false).await;
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path(), None).await;

    // The bastion asks for its password each time; office-db's is saved.
    let bastion = c.call("ssh.saveSession", json!({ "session": { "name": "bastion", "host": "127.0.0.1", "port": port_a, "auth": "password" } })).await.unwrap();
    let bid = bastion["id"].as_str().unwrap().to_string();
    let db = c.call("ssh.saveSession", json!({ "session": { "name": "office-db", "host": "127.0.0.1", "port": port_b, "auth": "password", "jumpId": bid }, "password": "pw" })).await.unwrap();
    assert_eq!(db["jumpId"], bid.as_str());
    let did = db["id"].as_str().unwrap().to_string();
    // A loop is refused on save; the bastion keeps no jump host.
    let e = c.call("ssh.saveSession", json!({ "session": { "id": bid, "name": "bastion", "host": "127.0.0.1", "port": port_a, "auth": "password", "jumpId": did } })).await.unwrap_err();
    assert!(e.message.contains("loop"), "{}", e.message);
    let list = c.call("ssh.sessions", json!({})).await.unwrap();
    let b = list["sessions"].as_array().unwrap().iter().find(|s| s["id"] == bid.as_str()).unwrap().clone();
    assert!(b.get("jumpId").is_none());
    assert_eq!(b["usedAsJumpBy"], json!(["office-db"]));

    // Connect: the bastion's password is asked for first (hop 0 of 2).
    let tab = c.call("ssh.connect", json!({ "sessionId": did, "cols": 100, "rows": 30 })).await.unwrap()["tab"].as_str().unwrap().to_string();
    let st = wait_state(&c, &tab, "needPassword", |s| s["phase"] == "failed").await;
    assert_eq!((st["code"].clone(), st["hop"].clone(), st["hopName"].clone(), st["hopCount"].clone()), (json!("needPassword"), json!(0), json!("bastion"), json!(2)), "{st}");
    // A wrong one: refused by the bastion, said so.
    c.call("ssh.reconnect", json!({ "tab": tab, "password": "nope", "hop": 0 })).await.unwrap();
    let st = wait_state(&c, &tab, "the bastion's host key", |s| s["phase"] == "hostKey").await;
    assert_eq!((st["hop"].clone(), st["port"].clone()), (json!(0), json!(port_a)), "{st}");
    c.call("ssh.hostKeyAnswer", json!({ "tab": tab, "trust": true })).await.unwrap();
    let st = wait_state(&c, &tab, "badPassword", |s| s["phase"] == "failed").await;
    assert_eq!((st["code"].clone(), st["hop"].clone()), (json!("badPassword"), json!(0)), "{st}");
    assert!(st["reason"].as_str().unwrap().starts_with("Jump host \"bastion\": "), "{st}");
    // The right one: the bastion's key is known now, office-db's is asked about (hop 1).
    c.call("ssh.reconnect", json!({ "tab": tab, "password": "pw", "hop": 0 })).await.unwrap();
    let st = wait_state(&c, &tab, "office-db's host key", |s| s["phase"] == "hostKey").await;
    assert_eq!((st["hop"].clone(), st["hopName"].clone(), st["port"].clone()), (json!(1), json!("office-db"), json!(port_b)), "{st}");
    c.call("ssh.hostKeyAnswer", json!({ "tab": tab, "trust": true })).await.unwrap();
    wait_phase(&c, &tab, "connected").await;
    let kh = std::fs::read_to_string(data.path().join("ssh/known_hosts")).unwrap();
    assert!(kh.contains(&format!("[127.0.0.1]:{port_a} ssh-ed25519 ")) && kh.contains(&format!("[127.0.0.1]:{port_b} ssh-ed25519 ")), "{kh}");
    assert_eq!(seen_a.lock().unwrap().forwards, vec![format!("127.0.0.1:{port_b}")]);
    let tabs = c.call("ssh.tabs", Value::Null).await.unwrap();
    let view = tabs.as_array().unwrap().iter().find(|t| t["tab"] == tab.as_str()).unwrap().clone();
    assert_eq!(view["via"], json!(["bastion"]));

    // The terminal: office-db's shell, through the tunnel.
    let (tx, mut rx) = mpsc::channel(4096);
    let stream = window_client(data.path(), Some(tx)).await;
    stream.call("ssh.attach", json!({ "tab": tab })).await.unwrap();
    let mut screen = String::new();
    wait_for(&mut rx, &mut screen, "the greeting", |_, s| s.contains("welcome to testbox")).await;
    for chunk in ["cd www", "\r"] {
        assert!(stream.notify("ssh.input", json!({ "data": chunk })));
    }
    wait_for(&mut rx, &mut screen, "the folder after cd", |m, _| cwd_is(m, "/srv/www")).await;
    assert_eq!(seen_b.lock().unwrap().typed, b"cd www\r");
    assert!(seen_a.lock().unwrap().typed.is_empty(), "the bastion got the keystrokes");

    // SFTP on office-db: list, upload, download.
    let l = c.call("sftp.list", json!({ "tab": tab, "path": "/srv/www" })).await.unwrap();
    assert_eq!(l["entries"][0]["name"], "index.html");
    let up = local.path().join("note.txt");
    std::fs::write(&up, vec![b'j'; 300_000]).unwrap();
    let r = c.call("sftp.upload", json!({ "tab": tab, "paths": [up.to_string_lossy()], "dir": "/srv/www" })).await.unwrap();
    assert_eq!(wait_transfer(&c, r["ids"][0].as_str().unwrap()).await["state"], "done");
    assert_eq!(std::fs::read(remote_b.path().join("srv/www/note.txt")).unwrap().len(), 300_000);
    assert!(!remote_a.path().join("srv/www/note.txt").exists());
    let dest = local.path().join("index-copy.html");
    let d = c.call("sftp.download", json!({ "tab": tab, "path": "/srv/www/index.html", "localPath": dest.to_string_lossy() })).await.unwrap();
    assert_eq!(wait_transfer(&c, d["ids"][0].as_str().unwrap()).await["state"], "done");
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), "<h1>behind</h1>");
    // The bastion's password was not saved (it wasn't asked to be).
    let list = c.call("ssh.sessions", json!({})).await.unwrap();
    let b = list["sessions"].as_array().unwrap().iter().find(|s| s["id"] == bid.as_str()).unwrap().clone();
    assert_eq!(b["hasPassword"], false);
    c.call("ssh.close", json!({ "tab": tab })).await.unwrap();

    // A jump host that doesn't allow forwarding: said so, with what to change.
    let nofwd = c.call("ssh.saveSession", json!({ "session": { "name": "locked", "host": "127.0.0.1", "port": port_c, "auth": "password" }, "password": "pw" })).await.unwrap();
    let nid = nofwd["id"].as_str().unwrap().to_string();
    let behind = c.call("ssh.saveSession", json!({ "session": { "name": "behind-locked", "host": "127.0.0.1", "port": port_b, "user": "root", "auth": "password", "jumpId": nid }, "password": "pw" })).await.unwrap();
    let hid = behind["id"].as_str().unwrap().to_string();
    let t2 = c.call("ssh.connect", json!({ "sessionId": hid })).await.unwrap()["tab"].as_str().unwrap().to_string();
    wait_state(&c, &t2, "the locked host's key", |s| s["phase"] == "hostKey").await;
    c.call("ssh.hostKeyAnswer", json!({ "tab": t2, "trust": true })).await.unwrap();
    let st = wait_state(&c, &t2, "the forwarding refusal", |s| s["phase"] == "failed").await;
    assert_eq!((st["code"].clone(), st["hop"].clone()), (json!("tunnel"), json!(1)), "{st}");
    let reason = st["reason"].as_str().unwrap();
    assert!(reason.starts_with("Through \"locked\": ") && reason.contains("AllowTcpForwarding"), "{reason}");
    c.call("ssh.close", json!({ "tab": t2 })).await.unwrap();

    // The jump host deleted: never a silent direct connect.
    c.call("ssh.deleteSession", json!({ "id": nid })).await.unwrap();
    let list = c.call("ssh.sessions", json!({})).await.unwrap();
    assert_eq!(list["sessions"].as_array().unwrap().iter().find(|s| s["id"] == hid.as_str()).unwrap()["jumpMissing"], true);
    let t3 = c.call("ssh.connect", json!({ "sessionId": hid })).await.unwrap()["tab"].as_str().unwrap().to_string();
    let st = wait_state(&c, &t3, "jumpMissing", |s| s["phase"] == "failed").await;
    assert_eq!(st["code"], "jumpMissing", "{st}");
    let forwards_b = seen_b.lock().unwrap().typed.len();
    assert_eq!(forwards_b, b"cd www\r".len());
}

/// Every file under `dir` (logs included) that holds `needle`.
fn files_with(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_with(&p, needle));
        } else if std::fs::read(&p).is_ok_and(|b| String::from_utf8_lossy(&b).contains(needle)) {
            out.push(p);
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_encrypted_export_end_to_end() {
    let (data, home, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path(), None).await;
    let pass = "export-passphrase-7Qx";
    let file = out.path().join("servers.ekx");
    let path = file.to_string_lossy().to_string();
    let saved = c.call("ssh.saveSession", json!({ "session": { "name": "prod", "host": "10.4.4.4", "auth": "password" }, "password": "pw-secret-9" })).await.unwrap();
    let sid = saved["id"].as_str().unwrap().to_string();

    // Only the window: the CLI/MCP connection can neither export nor import.
    for op in ["ssh.exportSessions", "ssh.importSessions"] {
        let e = plain.call(op, json!({ "path": path, "passphrase": pass, "includeSecrets": true })).await.unwrap_err();
        assert_eq!(e.code, "NOT_FOR_THIS_CLIENT", "{op}");
    }
    assert!(!file.exists());

    let r = c.call("ssh.exportSessions", json!({ "path": path, "passphrase": pass, "includeSecrets": true })).await.unwrap();
    assert_eq!((r["encrypted"].clone(), r["withoutSecret"].clone()), (json!(true), json!(0)));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("\"envkitExport\"") && !text.contains("pw-secret-9") && !text.contains("10.4.4.4"));

    // Forget the session, then bring it back from the file with its password.
    c.call("ssh.deleteSession", json!({ "id": sid })).await.unwrap();
    assert_eq!(c.call("ssh.importSessions", json!({ "path": path })).await.unwrap_err().code, "NEEDS_PASSPHRASE");
    let wrong = c.call("ssh.importSessions", json!({ "path": path, "passphrase": "not the passphrase" })).await.unwrap_err();
    assert_eq!(wrong.code, "BAD_PASSPHRASE");
    let r = c.call("ssh.importSessions", json!({ "path": path, "passphrase": pass })).await.unwrap();
    assert_eq!(r, json!({ "added": 1, "skipped": 0, "secretsSaved": 1, "secretsNotSaved": 0 }));
    let list = c.call("ssh.sessions", json!({})).await.unwrap();
    let s = &list["sessions"][0];
    assert_eq!((s["host"].clone(), s["hasPassword"].clone()), (json!("10.4.4.4"), json!(true)));
    // Again: the session is here now, so the window is asked what to do.
    let r = c.call("ssh.importSessions", json!({ "path": path, "passphrase": pass })).await.unwrap();
    assert_eq!(r, json!({ "conflicts": 1, "needsChoice": true }));
    let r = c.call("ssh.importSessions", json!({ "path": path, "passphrase": pass, "onConflict": "skip" })).await.unwrap();
    assert_eq!(r["skipped"], 1);

    // Neither the passphrase nor the password is written anywhere under the data folder (the
    // daemon's log included).
    assert_eq!(files_with(data.path(), pass), Vec::<PathBuf>::new());
    assert_eq!(files_with(data.path(), "pw-secret-9"), Vec::<PathBuf>::new());
}

/// A saved password session on the fake server at `port`, connected (its host key trusted).
async fn connected_tab(c: &Client, name: &str, port: u16, jump: Option<&str>) -> (String, String) {
    let mut session = json!({ "name": name, "host": "127.0.0.1", "port": port, "auth": "password" });
    if let Some(j) = jump {
        session["jumpId"] = json!(j);
    }
    let saved = c.call("ssh.saveSession", json!({ "session": session, "password": "pw" })).await.unwrap();
    let sid = saved["id"].as_str().unwrap().to_string();
    let tab = c.call("ssh.connect", json!({ "sessionId": sid })).await.unwrap()["tab"].as_str().unwrap().to_string();
    // One host-key question per server on the way (a jump host first).
    for _ in 0..if jump.is_some() { 2 } else { 1 } {
        wait_state(c, &tab, "a host-key question", |s| s["phase"] == "hostKey").await;
        c.call("ssh.hostKeyAnswer", json!({ "tab": tab, "trust": true })).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    wait_phase(c, &tab, "connected").await;
    (sid, tab)
}

/// Windows' own OpenSSH server has no /bin/sh: the terminal asks for the server's shell instead of
/// running the shell integration, which ended it at once. Every other server gets the integration.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_to_a_windows_server_opens_its_own_shell() {
    use ssh_fake::{start_with, Opts};
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let win = start_with(remote.path(), Opts { id: Some("SSH-2.0-OpenSSH_for_Windows_9.5"), ..Default::default() }).await;
    let linux = start_with(remote.path(), Opts { id: Some("SSH-2.0-OpenSSH_9.6"), ..Default::default() }).await;
    let (_daemon, _) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path(), None).await;
    connected_tab(&c, "windows-box", win.port, None).await;
    connected_tab(&c, "linux-box", linux.port, None).await;
    let got = |s: &std::sync::Mutex<ssh_fake::Seen>| {
        let s = s.lock().unwrap();
        (s.shells, s.execs.iter().filter(|e| e.starts_with("exec /bin/sh")).count())
    };
    let start = std::time::Instant::now();
    while (got(&win.seen).0, got(&linux.seen).1) != (1, 1) && start.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!((got(&win.seen), got(&linux.seen)), ((1, 0), (0, 1)));
}

/// The status row's commands the server got (not the terminal's, not the folder probe's).
fn stats_execs(seen: &std::sync::Mutex<ssh_fake::Seen>) -> usize {
    seen.lock().unwrap().execs.iter().filter(|e| e.starts_with("uname -s;") || e.starts_with("head -n 1 /proc/stat;") || e.starts_with("df -P -k")).count()
}

/// The server status row (ssh.stats): numbers from /proc over a short exec on the tab's own
/// connection, deltas between two samples, the switches (global and per session) that stop every
/// command, a non-Linux server, a server that refuses extra channels (the terminal still works),
/// a hanging df, and a server behind a jump host (its numbers, not the bastion's).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_server_stats_end_to_end() {
    use ssh_fake::{start_with, Opts};
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv/www")).unwrap();
    let linux = start_with(remote.path(), Opts::default()).await;
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    // Window-only, like every ssh.* op.
    for op in ["ssh.stats", "ssh.prefs", "ssh.setPrefs"] {
        assert_eq!(plain.call(op, json!({ "tab": "t1" })).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT", "{op}");
    }
    let c = window_client(data.path(), None).await;
    assert_eq!(c.call("ssh.prefs", json!({})).await.unwrap(), json!({ "serverStats": true }));
    let (sid, tab) = connected_tab(&c, "linux-box", linux.port, None).await;

    // First sample: what needs one reading; CPU and network need two.
    let s1 = c.call("ssh.stats", json!({ "tab": tab })).await.unwrap();
    assert_eq!((s1["supported"].clone(), s1["os"].clone(), s1["host"].clone(), s1["user"].clone()), (json!(true), json!("Linux"), json!("testbox"), json!("root")), "{s1}");
    assert_eq!((s1["cpu"].clone(), s1["net"].clone(), s1["cpuHistory"].clone()), (Value::Null, Value::Null, json!([])), "{s1}");
    assert_eq!(s1["mem"], json!({ "used": 3_000_000u64 * 1024, "total": 4_000_000u64 * 1024 }));
    assert_eq!(s1["swap"], Value::Null);
    assert_eq!((s1["uptimeS"].clone(), s1["load1"].clone()), (json!(86_400), json!(0.25)));
    assert_eq!(s1["disks"], json!([{ "mount": "/", "usedPct": 56, "usedKb": 11_200_000, "sizeKb": 20_000_000 }, { "mount": "/boot/efi", "usedPct": 6, "usedKb": 6186, "sizeKb": 106_858 }]));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let s2 = c.call("ssh.stats", json!({ "tab": tab })).await.unwrap();
    assert_eq!((s2["cpu"].clone(), s2["cpuHistory"].clone(), s2["uptimeS"].clone()), (json!(30.0), json!([30.0]), json!(86_403)), "{s2}");
    let (rx, tx) = (s2["net"]["rx"].as_i64().unwrap(), s2["net"]["tx"].as_i64().unwrap());
    // eth0 only (lo and docker0 moved by millions): 3000 vs 1500 bytes over the real gap.
    assert!(rx > 1000 && rx < 3000 * 10 && (rx - 2 * tx).abs() <= 1, "{s2}");
    assert_eq!(s2["disks"], s1["disks"]);
    {
        let s = linux.seen.lock().unwrap();
        assert_eq!(s.stats_samples, 2);
        // uname once per connection, df once per 10 samples; nothing typed into the terminal.
        assert_eq!(s.execs.iter().filter(|e| e.starts_with("uname -s;")).count(), 1);
        assert_eq!(s.execs.iter().filter(|e| e.starts_with("df -P -k")).count(), 1);
        assert!(s.typed.is_empty(), "{:?}", String::from_utf8_lossy(&s.typed));
    }

    // Off for everything: nothing runs.
    let before = stats_execs(&linux.seen);
    assert_eq!(c.call("ssh.setPrefs", json!({ "serverStats": false })).await.unwrap(), json!({ "serverStats": false }));
    assert!(std::fs::read_to_string(data.path().join("ssh/sessions.json")).unwrap().contains("\"serverStats\": false"));
    assert_eq!(c.call("ssh.stats", json!({ "tab": tab })).await.unwrap(), json!({ "supported": false, "reason": "off" }));
    c.call("ssh.setPrefs", json!({ "serverStats": true })).await.unwrap();
    // Off for this session (an edit while connected counts).
    let edited = c.call("ssh.saveSession", json!({ "session": { "id": sid, "name": "linux-box", "host": "127.0.0.1", "port": linux.port, "auth": "password", "serverStats": false } })).await.unwrap();
    assert_eq!(edited["serverStats"], false);
    assert_eq!(c.call("ssh.stats", json!({ "tab": tab })).await.unwrap()["reason"], "off");
    assert_eq!(stats_execs(&linux.seen), before);
    c.call("ssh.saveSession", json!({ "session": { "id": sid, "name": "linux-box", "host": "127.0.0.1", "port": linux.port, "auth": "password", "serverStats": true } })).await.unwrap();
    assert_eq!(c.call("ssh.stats", json!({ "tab": tab })).await.unwrap()["supported"], true);
    c.call("ssh.close", json!({ "tab": tab })).await.unwrap();
    assert_eq!(c.call("ssh.stats", json!({ "tab": tab })).await.unwrap_err().code, "NOT_FOUND");

    // A macOS server: said once, then nothing more is run on that connection.
    let mac = start_with(remote.path(), Opts { os: "Darwin", ..Opts::default() }).await;
    let (_, mtab) = connected_tab(&c, "mac-box", mac.port, None).await;
    for _ in 0..2 {
        assert_eq!(c.call("ssh.stats", json!({ "tab": mtab })).await.unwrap(), json!({ "supported": false, "reason": "notLinux", "os": "Darwin" }));
    }
    assert_eq!(stats_execs(&mac.seen), 1);
    assert_eq!(mac.seen.lock().unwrap().stats_samples, 0);
    c.call("ssh.close", json!({ "tab": mtab })).await.unwrap();

    // MaxSessions 1: the terminal has the only channel; the row is refused, the shell isn't.
    let one = start_with(remote.path(), Opts { max_sessions: Some(1), ..Opts::default() }).await;
    let (_, otab) = connected_tab(&c, "one-channel", one.port, None).await;
    assert_eq!(c.call("ssh.stats", json!({ "tab": otab })).await.unwrap(), json!({ "supported": false, "reason": "noExec" }));
    let (tx, mut rx) = mpsc::channel(4096);
    let stream = window_client(data.path(), Some(tx)).await;
    stream.call("ssh.attach", json!({ "tab": otab })).await.unwrap();
    let mut screen = String::new();
    wait_for(&mut rx, &mut screen, "the greeting", |_, s| s.contains("welcome to testbox")).await;
    assert!(stream.notify("ssh.input", json!({ "data": "still-here\r" })));
    wait_for(&mut rx, &mut screen, "the echo", |_, s| s.contains("still-here")).await;
    assert_eq!(c.call("ssh.stats", json!({ "tab": otab })).await.unwrap()["reason"], "noExec");
    assert_eq!(stats_execs(&one.seen), 0);
    c.call("ssh.close", json!({ "tab": otab })).await.unwrap();

    // df hangs: the disks go, the rest keeps coming; df isn't run again. A second call while the
    // first runs answers at once.
    let slow = start_with(remote.path(), Opts { hang_df: true, ..Opts::default() }).await;
    let (_, stab) = connected_tab(&c, "dead-nfs", slow.port, None).await;
    let first = {
        let (c2, t) = (window_client(data.path(), None).await, stab.clone());
        tokio::spawn(async move { c2.call("ssh.stats", json!({ "tab": t })).await.unwrap() })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = std::time::Instant::now();
    let busy = c.call("ssh.stats", json!({ "tab": stab })).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(2), "the second call waited");
    assert_eq!(busy, json!({ "supported": true, "pending": true }));
    let first = first.await.unwrap();
    assert_eq!((first["supported"].clone(), first["disks"].clone()), (json!(true), Value::Null), "{first}");
    assert!(first["mem"]["total"].as_u64().unwrap() > 0);
    for _ in 0..11 {
        let s = c.call("ssh.stats", json!({ "tab": stab })).await.unwrap();
        assert_eq!((s["supported"].clone(), s["disks"].clone()), (json!(true), Value::Null), "{s}");
        assert_eq!(s["cpu"], 30.0);
    }
    assert_eq!(slow.seen.lock().unwrap().execs.iter().filter(|e| e.starts_with("df -P -k")).count(), 1);
    c.call("ssh.close", json!({ "tab": stab })).await.unwrap();

    // Behind a jump host: the target's numbers, nothing run on the bastion.
    let bastion = start_with(remote.path(), Opts::default()).await;
    let target = start_with(remote.path(), Opts::default()).await;
    let b = c.call("ssh.saveSession", json!({ "session": { "name": "bastion", "host": "127.0.0.1", "port": bastion.port, "auth": "password" }, "password": "pw" })).await.unwrap();
    let (_, jtab) = connected_tab(&c, "behind", target.port, b["id"].as_str()).await;
    let j1 = c.call("ssh.stats", json!({ "tab": jtab })).await.unwrap();
    assert_eq!((j1["supported"].clone(), j1["host"].clone()), (json!(true), json!("testbox")), "{j1}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let j2 = c.call("ssh.stats", json!({ "tab": jtab })).await.unwrap();
    assert_eq!(j2["cpu"], 30.0, "{j2}");
    assert_eq!(target.seen.lock().unwrap().stats_samples, 2);
    assert_eq!((stats_execs(&bastion.seen), bastion.seen.lock().unwrap().stats_samples), (0, 0));
    assert_eq!(bastion.seen.lock().unwrap().forwards, vec![format!("127.0.0.1:{}", target.port)]);
    c.call("ssh.close", json!({ "tab": jtab })).await.unwrap();
}

/// Split panes (ssh.layout / ssh.setLayout): two tabs on the fake server side by side; a stale
/// rev is refused with CONFLICT; closing one tab prunes its pane (the split collapses) and every
/// subscribed window hears about each change; a pane naming a closed tab or a bad id is handled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_layout_end_to_end() {
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (port, _seen) = start_server(remote.path()).await;
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    for op in ["ssh.layout", "ssh.setLayout"] {
        assert_eq!(plain.call(op, json!({ "rev": 0, "groups": [] })).await.unwrap_err().code, "NOT_FOR_THIS_CLIENT", "{op}");
    }
    let c = window_client(data.path(), None).await;
    // Another window, subscribed to pushes.
    let (tx, mut rx) = mpsc::channel(1024);
    let other = window_client(data.path(), Some(tx)).await;
    other.subscribe().await.unwrap();

    assert_eq!(c.call("ssh.layout", json!({})).await.unwrap(), json!({ "rev": 0, "groups": [], "windows": {}, "titles": {} }));
    let (_s1, t1) = connected_tab(&c, "left", port, None).await;
    // The same server again: its host key is known now, no question.
    let saved = c.call("ssh.saveSession", json!({ "session": { "name": "right", "host": "127.0.0.1", "port": port, "auth": "password" }, "password": "pw" })).await.unwrap();
    let t2 = c.call("ssh.connect", json!({ "sessionId": saved["id"] })).await.unwrap()["tab"].as_str().unwrap().to_string();
    wait_phase(&c, &t2, "connected").await;
    assert_ne!(t1, t2, "the same server twice is two tabs, two connections");

    let tree = json!({ "dir": "row", "ratio": 0.5, "a": { "pane": t1 }, "b": { "pane": t2 } });
    let doc = c.call("ssh.setLayout", json!({ "rev": 0, "groups": [{ "id": "g1", "tree": tree, "focus": t2 }], "titles": { t1.clone(): "api" } })).await.unwrap();
    assert_eq!(doc["rev"], 1);
    assert_eq!(doc["groups"][0]["tree"]["b"]["pane"], json!(t2));
    assert_eq!(doc["titles"][&t1], "api");
    assert_eq!(other.call("ssh.layout", json!({})).await.unwrap(), doc, "every window reads the same doc");

    // A change made on rev 0 (another window got there first).
    let stale = c.call("ssh.setLayout", json!({ "rev": 0, "groups": [] })).await.unwrap_err();
    assert_eq!(stale.code, "CONFLICT");
    // Bad shapes are refused and change nothing.
    assert_eq!(c.call("ssh.setLayout", json!({ "rev": 1, "groups": [{ "id": "g1", "tree": { "pane": "../t" }, "focus": "../t" }] })).await.unwrap_err().code, "BAD_PARAMS");
    assert_eq!(c.call("ssh.setLayout", json!({ "rev": 1, "groups": [{ "id": "g1", "tree": { "dir": "row", "ratio": 0.5, "a": { "pane": t1 }, "b": { "pane": t1 } }, "focus": t1 }] })).await.unwrap_err().code, "BAD_PARAMS");
    assert_eq!(c.call("ssh.layout", json!({})).await.unwrap()["rev"], 1);

    // Closing the right pane's tab: the split collapses to the left pane, the focus follows.
    c.call("ssh.close", json!({ "tab": t2 })).await.unwrap();
    let after = c.call("ssh.layout", json!({})).await.unwrap();
    assert_eq!(after["rev"], 2);
    assert_eq!(after["groups"], json!([{ "id": "g1", "tree": { "pane": t1 }, "focus": t1 }]));
    // A pane naming the closed tab (a window that hadn't heard yet, on the current rev) is stored without it.
    let doc = c.call("ssh.setLayout", json!({ "rev": 2, "groups": [{ "id": "g1", "tree": { "dir": "col", "ratio": 0.3, "a": { "pane": t2 }, "b": { "pane": t1 } }, "focus": t2 }] })).await.unwrap();
    assert_eq!((doc["rev"].clone(), doc["groups"][0]["tree"].clone(), doc["groups"][0]["focus"].clone()), (json!(3), json!({ "pane": t1 }), json!(t1)));

    // The last tab closes: the group goes, titles too.
    c.call("ssh.close", json!({ "tab": t1 })).await.unwrap();
    assert_eq!(c.call("ssh.layout", json!({})).await.unwrap(), json!({ "rev": 4, "groups": [], "windows": {}, "titles": {} }));

    // The other window heard every change, in order.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut all = vec![];
    while let Ok(ev) = rx.try_recv() {
        all.push(ev);
    }
    let revs: Vec<u64> = all.iter().filter(|e| e["type"] == "servers.sshLayout").map(|e| e["data"]["rev"].as_u64().unwrap()).collect();
    assert_eq!(revs, vec![1, 2, 3, 4]);
    // A session that signs in writes its "Last connected" and tells every window, so the
    // sessions list shows it without a reload (1.0.12-test.6: it stayed "Never").
    assert!(all.iter().any(|e| e["type"] == "servers.sshSessions" && e["data"]["op"] == "connected"), "{all:?}");
}

/// The data an attach stream got so far (decoded), without waiting.
fn drain_text(rx: &mut mpsc::Receiver<Value>) -> String {
    use base64::Engine as _;
    let mut out = String::new();
    while let Ok(m) = rx.try_recv() {
        if m["method"] == "ssh.data" {
            out.push_str(&String::from_utf8_lossy(&base64::engine::general_purpose::STANDARD.decode(m["params"]["b64"].as_str().unwrap()).unwrap()));
        }
    }
    out
}

/// Tear-off: window A shows a tab; window B attaches the same tab (the tab
/// moved to B). B gets what A saw from the scrollback, then the live stream; A's detach arriving
/// after B's attach (A's view unmounting late) doesn't cut B; B's typing reaches the shell; the
/// server saw one login. The torn-off window's placement is stored and goes with the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_attach_handover_end_to_end() {
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir_all(remote.path().join("srv/www")).unwrap();
    let (port, seen) = start_server(remote.path()).await;
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path(), None).await;
    let (_sid, tab) = connected_tab(&c, "moving", port, None).await;

    // Window A shows the tab and types a line.
    let (ta, mut ra) = mpsc::channel(4096);
    let a = window_client(data.path(), Some(ta)).await;
    a.call("ssh.attach", json!({ "tab": tab })).await.unwrap();
    let mut sa = String::new();
    wait_for(&mut ra, &mut sa, "the prompt in A", |_, s| s.ends_with("$ ")).await;
    assert!(a.notify("ssh.input", json!({ "data": "echo before-move\r" })));
    wait_for(&mut ra, &mut sa, "A's line", |_, s| s.contains("echo before-move")).await;

    // The tab moves to window B: the scrollback first (A's line), then live output.
    let (tb, mut rb) = mpsc::channel(4096);
    let b = window_client(data.path(), Some(tb)).await;
    b.call("ssh.attach", json!({ "tab": tab })).await.unwrap();
    let mut sb = String::new();
    wait_for(&mut rb, &mut sb, "A's line replayed in B", |_, s| s.contains("echo before-move")).await;
    // A's view unmounts late: its detach must not take B's stream.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _ = drain_text(&mut ra);
    assert!(a.notify("ssh.detach", Value::Null));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(b.notify("ssh.input", json!({ "data": "echo after-move\r" })));
    wait_for(&mut rb, &mut sb, "B's line", |_, s| s.contains("echo after-move")).await;
    assert!(!drain_text(&mut ra).contains("after-move"), "A still got the tab's output after B took it");
    assert_eq!(seen.lock().unwrap().logins, 1, "moving a tab must not reconnect");

    // The torn-off window's placement; closing the tab takes it out again.
    let doc = c.call("ssh.setLayout", json!({ "rev": 0, "groups": [{ "id": "g1", "tree": { "pane": tab }, "focus": tab }], "windows": { "ssh-2": ["g1"] } })).await.unwrap();
    assert_eq!(doc["windows"], json!({ "ssh-2": ["g1"] }));
    // A label a page made up, or a group in two windows, is refused.
    assert_eq!(c.call("ssh.setLayout", json!({ "rev": doc["rev"], "groups": doc["groups"], "windows": { "Main Window": ["g1"] } })).await.unwrap_err().code, "BAD_PARAMS");
    assert_eq!(c.call("ssh.setLayout", json!({ "rev": doc["rev"], "groups": doc["groups"], "windows": { "ssh-2": ["g1"], "ssh-3": ["g1"] } })).await.unwrap_err().code, "BAD_PARAMS");
    c.call("ssh.close", json!({ "tab": tab })).await.unwrap();
    let after = c.call("ssh.layout", json!({})).await.unwrap();
    assert_eq!((after["groups"].clone(), after["windows"].clone()), (json!([]), json!({})));
}

/// A TCP echo server on 127.0.0.1 (the tunnels' target).
async fn echo_server() -> u16 {
    let l = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port()
}

async fn echo_through(stream: &mut tokio::net::TcpStream, text: &[u8]) -> Vec<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream.write_all(text).await.unwrap();
    let mut got = vec![0u8; text.len()];
    tokio::time::timeout(Duration::from_secs(10), stream.read_exact(&mut got)).await.expect("echo timed out").unwrap();
    got
}

async fn wait_run(c: &Client, sid: &str, tid: &str, what: &str, pick: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
        if let Some(r) = v["runs"].as_array().unwrap().iter().find(|r| r["sessionId"] == sid && r["tunnelId"] == tid) {
            if pick(r) {
                return r.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
    panic!("tunnel {tid} never reached {what}: {v}");
}

async fn wait_conn(c: &Client, sid: &str, what: &str, pick: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..400 {
        let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
        if let Some(st) = v["conns"].as_array().unwrap().iter().find(|x| x["sessionId"] == sid).map(|x| x["state"].clone()) {
            if pick(&st) {
                return st;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
    panic!("the tunnel connection of {sid} never reached {what}: {v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_tunnels_end_to_end() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let fake = ssh_fake::start(remote.path()).await;
    let closed = ssh_fake::start_opts(remote.path(), false).await;
    let echo = echo_server().await;
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path(), None).await;
    let sid = c.call("ssh.saveSession", json!({ "session": { "name": "web", "host": "127.0.0.1", "port": fake.port, "auth": "password" }, "password": "pw" })).await.unwrap()["id"].as_str().unwrap().to_string();

    // Saved with the session: loopback by default, shown in ssh.sessions, no secret in it.
    let (lport, dport, rport) = (free_port(), free_port(), free_port());
    let local = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "local", "name": "db", "bindPort": lport, "targetPort": echo } })).await.unwrap();
    assert_eq!(local["bindHost"], "127.0.0.1");
    let lid = local["id"].as_str().unwrap().to_string();
    let did = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "dynamic", "bindPort": dport } })).await.unwrap()["id"].as_str().unwrap().to_string();
    let rid = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "remote", "bindPort": rport, "targetPort": echo } })).await.unwrap()["id"].as_str().unwrap().to_string();
    let list = c.call("ssh.sessions", json!({})).await.unwrap();
    let sess = list["sessions"].as_array().unwrap().iter().find(|s| s["id"] == sid.as_str()).unwrap().clone();
    assert_eq!(sess["tunnels"].as_array().unwrap().len(), 3);

    // Local (-L): the first start asks about the host key on the tunnels' own connection.
    c.call("ssh.startTunnel", json!({ "sessionId": sid, "tunnelId": lid })).await.unwrap();
    wait_conn(&c, &sid, "the host key question", |s| s["phase"] == "hostKey").await;
    c.call("ssh.tunnelHostKey", json!({ "sessionId": sid, "trust": true })).await.unwrap();
    wait_run(&c, &sid, &lid, "listening", |r| r["phase"] == "listening").await;
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", lport)).await.unwrap();
    assert_eq!(echo_through(&mut s, b"hello through -L").await, b"hello through -L");
    let r = wait_run(&c, &sid, &lid, "one client", |r| r["clients"] == 1).await;
    assert_eq!(r["served"], 1);
    assert!(fake.seen.lock().unwrap().forwards.contains(&format!("127.0.0.1:{echo}")));
    drop(s);
    wait_run(&c, &sid, &lid, "no client", |r| r["clients"] == 0).await;
    // A running tunnel can't be edited.
    let e = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "id": lid, "kind": "local", "bindPort": lport, "targetPort": 1 } })).await.unwrap_err();
    assert!(e.message.contains("Stop"), "{}", e.message);

    // Dynamic (-D): SOCKS 5 by name, on the same connection (no new question).
    c.call("ssh.startTunnel", json!({ "sessionId": sid, "tunnelId": did })).await.unwrap();
    wait_run(&c, &sid, &did, "listening", |r| r["phase"] == "listening").await;
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", dport)).await.unwrap();
    s.write_all(&[5, 1, 0]).await.unwrap();
    let mut hello = [0u8; 2];
    s.read_exact(&mut hello).await.unwrap();
    assert_eq!(hello, [5, 0]);
    let mut req = vec![5, 1, 0, 3, 9];
    req.extend_from_slice(b"localhost");
    req.extend_from_slice(&echo.to_be_bytes());
    s.write_all(&req).await.unwrap();
    let mut reply = [0u8; 10];
    s.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0, "{reply:?}");
    assert_eq!(echo_through(&mut s, b"socks").await, b"socks");
    drop(s);

    // Remote (-R): the server listens, its connections come back to the echo server here.
    c.call("ssh.startTunnel", json!({ "sessionId": sid, "tunnelId": rid })).await.unwrap();
    wait_run(&c, &sid, &rid, "listening", |r| r["phase"] == "listening").await;
    assert_eq!(fake.seen.lock().unwrap().remote_forwards, vec![format!("127.0.0.1:{rport}")]);
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", rport)).await.unwrap();
    assert_eq!(echo_through(&mut s, b"back through -R").await, b"back through -R");
    drop(s);
    c.call("ssh.stopTunnel", json!({ "sessionId": sid, "tunnelId": rid })).await.unwrap();
    assert_eq!(fake.seen.lock().unwrap().cancelled_forwards, vec![u32::from(rport)]);

    // Stopped: nothing listens any more; the last one closes the connection.
    c.call("ssh.stopTunnel", json!({ "sessionId": sid, "tunnelId": lid })).await.unwrap();
    c.call("ssh.stopTunnel", json!({ "sessionId": sid, "tunnelId": did })).await.unwrap();
    let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
    assert_eq!((v["runs"].as_array().unwrap().len(), v["conns"].as_array().unwrap().len()), (0, 0), "{v}");
    let mut gone = false;
    for _ in 0..40 {
        if tokio::net::TcpStream::connect(("127.0.0.1", lport)).await.is_err() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(gone, "port {lport} still listens after Stop");

    // A port already in use here: said so in plain words.
    let busy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let bport = busy.local_addr().unwrap().port();
    let bid = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "local", "bindPort": bport, "targetPort": echo } })).await.unwrap()["id"].as_str().unwrap().to_string();
    c.call("ssh.startTunnel", json!({ "sessionId": sid, "tunnelId": bid })).await.unwrap();
    let r = wait_run(&c, &sid, &bid, "failed", |r| r["phase"] == "failed").await;
    assert!(r["error"].as_str().unwrap().contains("already in use"), "{r}");
    c.call("ssh.stopTunnel", json!({ "sessionId": sid, "tunnelId": bid })).await.unwrap();
    drop(busy);

    // A server that refuses forwarding: -L keeps listening but says why each connection failed;
    // -R fails at once.
    let nid = c.call("ssh.saveSession", json!({ "session": { "name": "locked", "host": "127.0.0.1", "port": closed.port, "auth": "password" }, "password": "pw" })).await.unwrap()["id"].as_str().unwrap().to_string();
    let nl = c.call("ssh.saveTunnel", json!({ "sessionId": nid, "tunnel": { "kind": "local", "bindPort": free_port(), "targetPort": echo } })).await.unwrap();
    let nlid = nl["id"].as_str().unwrap().to_string();
    let nr = c.call("ssh.saveTunnel", json!({ "sessionId": nid, "tunnel": { "kind": "remote", "bindPort": free_port(), "targetPort": echo } })).await.unwrap()["id"].as_str().unwrap().to_string();
    c.call("ssh.startTunnel", json!({ "sessionId": nid, "tunnelId": nlid })).await.unwrap();
    wait_conn(&c, &nid, "the host key question", |s| s["phase"] == "hostKey").await;
    c.call("ssh.tunnelHostKey", json!({ "sessionId": nid, "trust": true })).await.unwrap();
    wait_run(&c, &nid, &nlid, "listening", |r| r["phase"] == "listening").await;
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", nl["bindPort"].as_u64().unwrap() as u16)).await.unwrap();
    let mut buf = [0u8; 1];
    let _ = tokio::time::timeout(Duration::from_secs(10), s.read(&mut buf)).await;
    let r = wait_run(&c, &nid, &nlid, "the refusal", |r| r["lastError"].is_string()).await;
    assert!(r["lastError"].as_str().unwrap().contains("AllowTcpForwarding"), "{r}");
    c.call("ssh.startTunnel", json!({ "sessionId": nid, "tunnelId": nr })).await.unwrap();
    let r = wait_run(&c, &nid, &nr, "failed", |r| r["phase"] == "failed").await;
    assert!(r["error"].as_str().unwrap().contains("refused to listen"), "{r}");

    // Deleting the session stops its tunnels.
    c.call("ssh.deleteSession", json!({ "id": nid })).await.unwrap();
    let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
    assert!(v["runs"].as_array().unwrap().iter().all(|r| r["sessionId"] != nid.as_str()), "{v}");
}

/// A stop racing a start on one session never leaves a tunnel listening on a
/// closed connection; 0.0.0.0 needs allowNonLoopback; an import that replaces a session stops
/// its running tunnels the file removed and keeps the ones it didn't mention.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ssh_tunnels_stop_start_race_and_import() {
    let (data, home, remote) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let fake = ssh_fake::start(remote.path()).await;
    let echo = echo_server().await;
    let (_daemon, _plain) = common::spawn_env(data.path(), home.path(), &[("ENVKIT_SSH_KEYSTORE", Path::new("memory"))]).await;
    let c = window_client(data.path(), None).await;
    let c2 = window_client(data.path(), None).await;
    let sid = c.call("ssh.saveSession", json!({ "session": { "name": "web", "host": "127.0.0.1", "port": fake.port, "auth": "password" }, "password": "pw" })).await.unwrap()["id"].as_str().unwrap().to_string();

    // Not loopback: refused without the window's confirmation.
    let e = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "dynamic", "bindHost": "0.0.0.0", "bindPort": free_port() } })).await.unwrap_err();
    assert!(e.message.contains("allowNonLoopback"), "{}", e.message);
    let open = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "dynamic", "bindHost": "0.0.0.0", "bindPort": free_port() }, "allowNonLoopback": true })).await.unwrap();
    assert_eq!(open["bindHost"], "0.0.0.0");
    c.call("ssh.deleteTunnel", json!({ "sessionId": sid, "tunnelId": open["id"] })).await.unwrap();

    let (aport, bport) = (free_port(), free_port());
    let aid = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "local", "bindPort": aport, "targetPort": echo } })).await.unwrap()["id"].as_str().unwrap().to_string();
    let bid = c.call("ssh.saveTunnel", json!({ "sessionId": sid, "tunnel": { "kind": "local", "bindPort": bport, "targetPort": echo } })).await.unwrap()["id"].as_str().unwrap().to_string();
    c.call("ssh.startTunnel", json!({ "sessionId": sid, "tunnelId": aid })).await.unwrap();
    wait_conn(&c, &sid, "the host key question", |s| s["phase"] == "hostKey").await;
    c.call("ssh.tunnelHostKey", json!({ "sessionId": sid, "trust": true })).await.unwrap();
    wait_run(&c, &sid, &aid, "listening", |r| r["phase"] == "listening").await;

    // Stop the only running tunnel while another one of the session starts, a few times over:
    // the one that started always carries connections.
    let (mut on, mut off, mut on_port) = (aid.clone(), bid.clone(), aport);
    for round in 0..6 {
        let (stopped, started) = tokio::join!(
            c.call("ssh.stopTunnel", json!({ "sessionId": sid, "tunnelId": on })),
            c2.call("ssh.startTunnel", json!({ "sessionId": sid, "tunnelId": off })),
        );
        stopped.unwrap();
        started.unwrap();
        std::mem::swap(&mut on, &mut off);
        on_port = if on_port == aport { bport } else { aport };
        wait_run(&c, &sid, &on, "listening", |r| r["phase"] == "listening").await;
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", on_port)).await.unwrap();
        let text = format!("round {round}");
        assert_eq!(echo_through(&mut s, text.as_bytes()).await, text.as_bytes(), "round {round}");
        drop(s);
        let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
        assert_eq!(v["conns"].as_array().unwrap().len(), 1, "{v}");
    }

    // Both running; an import (replace) whose file lists only one of them.
    c.call("ssh.startTunnel", json!({ "sessionId": sid, "tunnelId": off })).await.unwrap();
    wait_run(&c, &sid, &off, "listening", |r| r["phase"] == "listening").await;
    let path = data.path().join("tunnels-export.json");
    let path_s = path.to_string_lossy().to_string();
    c.call("ssh.exportSessions", json!({ "path": path_s })).await.unwrap();
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let list = file["sessions"][0]["tunnels"].as_array_mut().unwrap();
    assert_eq!(list.len(), 2);
    list.retain(|t| t["id"] == aid.as_str());
    std::fs::write(&path, file.to_string()).unwrap();
    let r = c.call("ssh.importSessions", json!({ "path": path_s, "onConflict": "replace" })).await.unwrap();
    assert_eq!(r["replaced"], 1, "{r}");
    let v = c.call("ssh.tunnels", Value::Null).await.unwrap();
    let ids: Vec<&str> = v["runs"].as_array().unwrap().iter().map(|r| r["tunnelId"].as_str().unwrap()).collect();
    assert_eq!(ids, vec![aid.as_str()], "{v}");

    // A file that doesn't mention tunnels keeps the saved ones.
    file["sessions"][0].as_object_mut().unwrap().remove("tunnels");
    std::fs::write(&path, file.to_string()).unwrap();
    c.call("ssh.importSessions", json!({ "path": path_s, "onConflict": "replace" })).await.unwrap();
    let list = c.call("ssh.sessions", json!({})).await.unwrap();
    let sess = list["sessions"].as_array().unwrap().iter().find(|s| s["id"] == sid.as_str()).unwrap().clone();
    assert_eq!(sess["tunnels"].as_array().unwrap().len(), 1, "{sess}");
    wait_run(&c, &sid, &aid, "still listening", |r| r["phase"] == "listening").await;
    c.call("ssh.stopTunnel", json!({ "sessionId": sid, "tunnelId": aid })).await.unwrap();
}
