//! Mailpit on Linux, macOS and Windows, end to end: the real envkitd installs it from EnvKit's mirror,
//! runs it, a message sent over SMTP is read through the Mail page's ops and the Electron app's
//! MCP tools (list_mail / read_mail: the body as text and its links), then it is
//! stopped and uninstalled. Needs network for the download (~8 MB).
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use serde_json::{json, Value};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A minimal SMTP client: one HTML message to Mailpit.
fn send_mail(port: u16, subject: &str, html: &str) {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut w = s;
    let mut expect = |code: &str| loop {
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.starts_with(code), "SMTP: wanted {code}, got {line:?}");
        if line.as_bytes().get(3) != Some(&b'-') {
            break;
        }
    };
    expect("220");
    for (cmd, code) in [("EHLO envkit.test", "250"), ("MAIL FROM:<shop@shop.test>", "250"), ("RCPT TO:<jane@example.com>", "250"), ("DATA", "354")] {
        write!(w, "{cmd}\r\n").unwrap();
        expect(code);
    }
    write!(
        w,
        "From: Shop <shop@shop.test>\r\nTo: jane@example.com\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n.\r\n"
    )
    .unwrap();
    expect("250");
    write!(w, "QUIT\r\n").unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mailpit_installs_catches_mail_and_reads_it_through_the_mcp_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (smtp, ui) = (free_port(), free_port());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mailpit]\nport = {smtp}\nui_port = {ui}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    let e = c.call("list_mail", json!({})).await.unwrap_err();
    assert!(e.message.contains("install_service"), "{}", e.message);
    // Linux's catalog offers only the current Mailpit (installer::offered_versions).
    let version = if cfg!(target_os = "linux") { "1.33.0" } else { "1.21.8" };
    let st = c.call("install_service", json!({ "id": "mailpit", "version": version })).await.unwrap_or_else(|e| panic!("install: {}", e.message));
    assert!(st.as_array().map(|a| a.iter().any(|s| s["id"] == "mailpit" && s["installed"] == true)).unwrap_or(true), "{st}");
    let s = c.call("start_service", json!({ "name": "mailpit" })).await.unwrap();
    let state = s["services"].as_array().unwrap().iter().find(|s| s["id"] == "mailpit").unwrap()["state"].clone();
    assert_eq!(state, "running", "{s}");

    let verify = "https://shop.test/email/verify/7/abc?expires=1&amp;signature=xyz";
    send_mail(smtp, "Verify your email", &format!("<html><head><style>p{{color:red}}</style></head><body><h1>Hello Jane</h1><p>Please click&nbsp;below.</p><a href=\"{verify}\">Verify Email Address</a></body></html>"));
    let mut list = Value::Null;
    for _ in 0..50 {
        list = c.call("list_mail", json!({ "limit": 5 })).await.unwrap();
        if list["total"] == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let m = &list["messages"][0];
    assert_eq!((m["subject"].as_str(), m["from"].as_str()), (Some("Verify your email"), Some("Shop <shop@shop.test>")), "{list}");
    assert_eq!(m["to"], json!(["jane@example.com"]));
    let id = m["id"].as_str().unwrap().to_string();
    assert_eq!(c.call("list_mail", json!({ "query": "subject:nothing-like-this" })).await.unwrap()["messages"], json!([]));

    let d = c.call("read_mail", json!({ "id": id })).await.unwrap();
    // Mailpit makes a text part from an HTML-only message, and the text part wins (as in the
    // Electron app); turning HTML into text ourselves is covered by mail_tools' unit tests.
    assert_eq!(d["bodySource"], "text", "{d}");
    let body = d["body"].as_str().unwrap();
    assert!(body.contains("Hello Jane") && body.contains("Please click") && body.contains("below.") && !body.contains("color:red"), "{body}");
    assert_eq!(d["links"], json!([{ "href": verify.replace("&amp;", "&"), "text": "Verify Email Address" }]));
    assert!(d["headers"]["Subject"].is_array(), "{d}");
    let gone = c.call("read_mail", json!({ "id": "gone123" })).await.unwrap_err();
    assert!(gone.message.contains("No message with id"), "{}", gone.message);
    // The Mail page's ops see the same message.
    assert_eq!(c.call("mail.get", json!({ "id": id })).await.unwrap()["Subject"], "Verify your email");
    // Opening a message reads it (Mailpit marks it); a second one stays unread until marked.
    assert_eq!(c.call("mail.list", json!({})).await.unwrap()["unread"], 0, "opened = read");
    send_mail(smtp, "Second", "<p>two</p>");
    let mut l = Value::Null;
    for _ in 0..50 {
        l = c.call("mail.list", json!({})).await.unwrap();
        if l["messages_count"] == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!((l["messages_count"].clone(), l["unread"].clone()), (json!(2), json!(1)), "{l}");
    let second = l["messages"].as_array().unwrap().iter().find(|m| m["Read"] == false).unwrap()["ID"].as_str().unwrap().to_string();
    c.call("mail.markRead", json!({ "ids": [second] })).await.unwrap();
    assert_eq!(c.call("mail.list", json!({})).await.unwrap()["unread"], 0, "marked read");
    assert!(c.call("mail.headers", json!({ "id": second })).await.unwrap()["Subject"].is_array());
    c.call("mail.delete", json!({})).await.unwrap();
    assert_eq!(c.call("list_mail", json!({})).await.unwrap()["total"], 0);
    // The window's live notices (mailpit.onNew / onStats).
    common::mailpit_events_round(&c, &data, &|subject| send_mail(smtp, subject, "<p>watched</p>")).await;

    c.call("stop_service", json!({ "name": "mailpit" })).await.unwrap();
    let e = c.call("list_mail", json!({})).await.unwrap_err();
    assert!(e.message.contains("not running") && e.message.contains("start_service"), "{}", e.message);
    c.call("uninstall_service", json!({ "id": "mailpit" })).await.unwrap();
    assert!(!data.join("services").join("mailpit").exists(), "uninstall removes its folder");
}
