//! Connected agents (AI → Connect): an MCP client's name and version from `initialize`, its
//! tool calls (names, times, outcomes; never arguments), and its session ending, over both
//! transports: the stdio `envkit-mcp` bin and the loopback HTTP endpoint.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use envkitd::client::Client;
use serde_json::{json, Value};

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn spawn(data: &Path) -> Mcp {
        let mut child = Command::new(common::envkit_mcp()).env("ENVKIT_DATA_DIR", data).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, stdin, stdout, next: 1 }
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        writeln!(self.stdin, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad line {line:?}: {e}"))
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One HTTP request to the endpoint: (status, Mcp-Session-Id header, JSON body).
fn http(port: u16, method: &str, token: &str, session: Option<&str>, body: &str) -> (u16, Option<String>, Value) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let sid = session.map(|s| format!("Mcp-Session-Id: {s}\r\n")).unwrap_or_default();
    write!(s, "{method} /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAuthorization: Bearer {token}\r\n{sid}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let status = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((&out, ""));
    let header = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("mcp-session-id")).map(|(_, v)| v.trim().to_string()));
    (status, header, serde_json::from_str(body).unwrap_or(Value::Null))
}

async fn agent(c: &Client, pred: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let list = c.call("mcp.agents", json!({})).await.unwrap();
        if let Some(s) = list["sessions"].as_array().unwrap().iter().find(|s| pred(s)) {
            return s.clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no matching session: {}", c.call("mcp.agents", json!({})).await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connected_agents_over_stdio_and_http() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(home.join("bin")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nmcp_enabled = true\n[services.nginx]\nport = 18083\nssl_port = 18446\n").unwrap();
    let port = common::free_port().to_string();
    let env: Vec<(&str, PathBuf)> = vec![
        ("ENVKIT_AGENT_PATH", home.join("bin")),
        ("ENVKIT_MCP_PORT", PathBuf::from(&port)),
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("CODEX_HOME", home.join(".codex")),
        ("APPDATA", home.join("AppData/Roaming")),
        ("LOCALAPPDATA", home.join("AppData/Local")),
    ];
    let env: Vec<(&str, &Path)> = env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;
    assert_eq!(c.call("mcp.agents", json!({})).await.unwrap()["sessions"], json!([]));

    // stdio: listed after initialize, before any tool call.
    let mut mcp = Mcp::spawn(&data);
    mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Antigravity", "version": "1.2.3" } }));
    let s = agent(&c, |s| s["client"] == "Antigravity").await;
    assert_eq!((s["version"].as_str(), s["transport"].as_str(), s["status"].as_str()), (Some("1.2.3"), Some("stdio"), Some("connected")), "{s}");
    let r = mcp.request("tools/call", json!({ "name": "status", "arguments": {} }));
    assert_eq!(r["result"]["isError"], false, "{r}");
    // A call that fails in the daemon is recorded with a short error; its arguments are not.
    let r = mcp.request("tools/call", json!({ "name": "site_detail", "arguments": { "name": "no-such-site-secret-arg" } }));
    let failed = r["result"]["isError"] == true;
    let s = agent(&c, |s| s["client"] == "Antigravity" && s["totalCalls"] == 2).await;
    let calls = s["calls"].as_array().unwrap();
    assert_eq!(calls[0]["tool"], "site_detail", "{s}");
    assert_eq!(calls[1]["tool"], "status");
    assert_eq!(calls[1]["ok"], true);
    assert!(calls[1]["durationMs"].is_u64(), "{s}");
    assert_eq!(calls[0]["ok"], !failed, "{s}");
    let text = s.to_string();
    assert!(!text.contains("arguments") && !text.contains("\"name\":\"no-such-site-secret-arg\""), "{text}");
    // The process ends (the AI client closed it): disconnected, still listed.
    drop(mcp);
    let s = agent(&c, |s| s["client"] == "Antigravity" && s["status"] == "disconnected").await;
    assert!(s["disconnectedAt"].is_u64(), "{s}");

    // http: initialize hands out a session id; calls carrying it count there; DELETE ends it.
    let on = c.call("mcp.setEnabled", json!({ "enabled": true })).await.unwrap();
    let (port, token) = (on["port"].as_u64().unwrap() as u16, on["token"].as_str().unwrap().to_string());
    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Cursor", "version": "2.0" } } });
    let (st, sid, body) = http(port, "POST", &token, None, &init.to_string());
    assert_eq!(st, 200, "{body}");
    let sid = sid.expect("an Mcp-Session-Id header");
    let call = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "status", "arguments": {} } });
    let (st, _, body) = http(port, "POST", &token, Some(&sid), &call.to_string());
    assert_eq!(st, 200, "{body}");
    let s = agent(&c, |s| s["id"] == sid.as_str()).await;
    assert_eq!((s["client"].as_str(), s["version"].as_str(), s["transport"].as_str(), s["status"].as_str()), (Some("Cursor"), Some("2.0"), Some("http"), Some("connected")), "{s}");
    assert_eq!(s["calls"][0]["tool"], "status");
    assert_eq!(s["calls"][0]["ok"], true);
    // No clientInfo, no session header: "Unknown client".
    let (st, _, _) = http(port, "POST", &token, None, &call.to_string());
    assert_eq!(st, 200);
    agent(&c, |s| s["client"] == "Unknown client" && s["transport"] == "http").await;
    let (st, _, _) = http(port, "DELETE", &token, Some(&sid), "");
    assert_eq!(st, 204);
    agent(&c, |s| s["id"] == sid.as_str() && s["status"] == "disconnected").await;
}
