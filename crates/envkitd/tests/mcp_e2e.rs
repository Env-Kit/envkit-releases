//! The MCP server as a client sees it: initialize, list tools (the curated set with typed
//! schemas, never the raw op registry), call a few, and get clear errors for bad arguments and
//! for a daemon that isn't running.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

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
    fn send(&mut self, msg: Value) {
        writeln!(self.stdin, "{msg}").unwrap();
        self.stdin.flush().unwrap();
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad line {line:?}: {e}"));
        assert_eq!(v["id"], json!(id));
        v
    }
    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({ "name": tool, "arguments": args }))["result"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_tools_from_the_registry() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(home.join("Sites").join("blog")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nmcp_enabled = true\nsupporter_token = \"sup-tok-123\"\n[services.nginx]\nport = 18082\nssl_port = 18445\n[services.mysql]\nroot_password = \"s3cret-root\"\n[services.redis]\npassword = \"redis-pw-9\"\n").unwrap();

    // Without a daemon: the handshake works, a call explains what to do.
    let mut mcp = Mcp::spawn(&data);
    let init = mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "envkit");
    mcp.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    let r = mcp.call("status", json!({}));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("isn't running"), "{r}");

    // The curated tools (the Electron app's names) plus the few registry ops that are Electron
    // tools under the same name, with typed schemas and hints. The raw op registry is the window's
    // and the CLI's API and is not published: before, every op was a tool, which
    // skipped the tools' confirmations and handed out terminals, env files and service secrets.
    let tools = mcp.request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    assert_eq!(tools.len(), envkit_core::api::mcp_tools::TOOLS.len() + envkit_core::api::mcp_setup::PUBLISHED_OPS.len());
    assert!(tools.len() < envkit_core::api::ops::all().count() / 2, "{} tools", tools.len());
    for t in &tools {
        let name = t["name"].as_str().unwrap();
        assert!(name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'), "{name}");
        assert_eq!(t["inputSchema"]["type"], "object");
    }
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    // Every tool the Electron app's MCP server has that is not in mcp_tools.rs.
    for n in envkit_core::api::mcp_setup::PUBLISHED_OPS {
        assert!(names.contains(n), "{n}");
    }
    for raw in [
        "sites_gitRun", "sites_runScript", "sites_tinker", "sites_terminal", "sites_devTerminal", "sites_envRead", "sites_envWrite", "sites_cloneGit", "portable_export", "portable_import",
        "service_explain", "config_open", "databases_openClient", "mcp_status", "mcp_setEnabled", "rustfs_settings", "mercure_settings", "db_drop", "sites_remove", "daemon_stop", "ops_list",
        "settings_relocateDataDir", "share_ownDomain_connect", "aiops_start",
    ] {
        assert!(!names.contains(&raw), "{raw} is a raw op, not a tool");
    }
    let by = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("{n} not listed")).clone();
    assert_eq!(by("drop_db")["annotations"]["destructiveHint"], true);
    assert_eq!(by("status")["annotations"]["readOnlyHint"], true);
    assert_eq!(by("share_status")["annotations"]["readOnlyHint"], true);
    // A tool that runs code, opens a program or changes something is never read-only.
    for n in ["run_site_script", "tinker_eval", "run_artisan", "open_app", "open_site_in_editor", "git_action", "clone_git_site", "share_site", "apply", "run_project_task"] {
        assert_eq!(by(n)["annotations"]["readOnlyHint"], false, "{n}");
    }
    assert_eq!(by("tail_log")["inputSchema"]["properties"]["lines"]["type"], "integer");
    assert_eq!(by("set_frankenphp_extensions")["inputSchema"]["properties"]["names"]["type"], json!(["array", "null"]));

    // With a daemon: calls go through and results are structured.
    let (daemon, c) = common::spawn(&data, &home).await;
    // No tool answer carries a saved secret: `config` shows "(saved)" in its place. The daemon's
    // own op (what the window and the CLI read) is untouched.
    let cfg = mcp.call("config", json!({}));
    assert_eq!(cfg["isError"], false, "{cfg}");
    let text = cfg.to_string();
    for secret in ["sup-tok-123", "s3cret-root", "redis-pw-9"] {
        assert!(!text.contains(secret), "config gave {secret} away: {text}");
    }
    assert!(text.contains("(saved)"), "{text}");
    let raw = c.call("config", json!({})).await.unwrap().to_string();
    assert!(raw.contains("sup-tok-123") && raw.contains("redis-pw-9"), "the op itself is unchanged: {raw}");
    for tool in ["status", "status_live", "paths", "db_connections", "list_sites", "share_status"] {
        let r = mcp.call(tool, json!({})).to_string();
        for secret in ["sup-tok-123", "s3cret-root", "redis-pw-9"] {
            assert!(!r.contains(secret), "{tool} gave {secret} away");
        }
    }
    let st = mcp.call("status", json!({}));
    assert_eq!(st["isError"], false, "{st}");
    assert_eq!(st["structuredContent"]["tld"], "test");
    let added = mcp.call("add_site", json!({ "name": "blog", "path": home.join("Sites").join("blog") }));
    assert_eq!(added["structuredContent"]["result"][0]["url"], "https://blog.test:18445", "{added}");
    let sites = mcp.call("list_sites", json!({}));
    assert_eq!(sites["structuredContent"]["result"][0]["name"], "blog");

    // Bad arguments never reach the daemon, and a raw op's name is no tool: it is refused
    // here, whatever its arguments.
    for (tool, args, want) in [
        ("remove_site", json!({}), "missing argument \"name\""),
        ("tail_log", json!({ "id": "x.log", "lines": "ten" }), "must be a integer"),
        ("status", json!({ "verbose": true }), "unknown argument"),
        ("nope", json!({}), "unknown tool"),
        ("sites_remove", json!({ "name": "blog" }), "unknown tool"),
        ("sites_gitRun", json!({ "name": "blog", "action": "discardFile", "payload": { "file": "x" } }), "unknown tool"),
        ("sites_envRead", json!({ "name": "blog", "file": ".env" }), "unknown tool"),
        ("mcp_status", json!({}), "unknown tool"),
        ("portable_export", json!({ "path": home.join("x.json") }), "unknown tool"),
        ("sites.remove", json!({ "name": "blog" }), "unknown tool"),
    ] {
        let r = mcp.call(tool, args);
        assert_eq!(r["isError"], true, "{tool}");
        assert!(r["content"][0]["text"].as_str().unwrap().contains(want), "{tool}: {r}");
    }
    assert!(!home.join("x.json").exists());
    assert_eq!(mcp.call("list_sites", json!({}))["structuredContent"]["result"][0]["name"], "blog", "the site is still there");
    // An op error comes back as a tool error, not a protocol error.
    let r = mcp.call("list_databases", json!({}));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("not running"), "{r}");
    // Unknown methods are protocol errors.
    assert_eq!(mcp.request("resources/list", json!({}))["error"]["code"], -32601);

    drop(daemon);
}

/// A data folder deep enough to pass the unix socket length limit still gets a daemon the
/// CLI and the MCP server can reach (macOS allows 104 bytes).
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deep_data_folder_still_gets_a_socket() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("d".repeat(60)).join("e".repeat(60));
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\nmcp_enabled = true\n").unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;
    assert!(daemon.socket.starts_with("/tmp"), "{}", daemon.socket.display());
    c.call("status", json!({})).await.unwrap();
    let mut mcp = Mcp::spawn(&data);
    mcp.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
    assert_eq!(mcp.call("status", json!({}))["isError"], false);
    drop(daemon);
}

/// A data folder whose switch says `mcp_enabled = <on>`, and a home of its own.
fn switched(tmp: &Path, on: bool) -> (std::path::PathBuf, std::path::PathBuf) {
    let (data, home) = (tmp.join("data"), tmp.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\nmcp_enabled = {on}\n")).unwrap();
    (data, home)
}

fn refused(r: &Value) -> bool {
    r["isError"] == true && r["content"][0]["text"].as_str().unwrap_or_default().contains(envkit_core::api::mcp_setup::AI_OFF)
}

/// "AI access off" stops the stdio server too: without an `initialize`, with one, and
/// for a client that was connected before the switch went off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stdio_is_refused_when_off() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = switched(tmp.path(), false);
    let project = home.join("Sites").join("blog");
    std::fs::create_dir_all(&project).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    // No initialize: the first line is a tool call.
    let mut raw = Mcp::spawn(&data);
    let r = raw.call("list_sites", json!({}));
    assert!(refused(&r), "{r}");
    let mut named = Mcp::spawn(&data);
    let init = named.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
    assert_eq!(init["result"]["serverInfo"]["name"], "envkit", "the handshake still answers: {init}");
    assert!(named.request("tools/list", json!({}))["result"]["tools"].is_array());
    for (tool, args) in [("status", json!({})), ("add_site", json!({ "name": "blog", "path": project })), ("set_site_enabled", json!({ "name": "blog", "enabled": false }))] {
        let r = named.call(tool, args);
        assert!(refused(&r), "{tool}: {r}");
    }
    assert_eq!(c.call("sites.list", json!({})).await.unwrap(), json!([]), "nothing changed, and the window's calls work");

    c.call("mcp.setEnabled", json!({ "enabled": true })).await.unwrap();
    assert_eq!(raw.call("list_sites", json!({}))["isError"], false, "on: no reconnect needed");
    assert_eq!(named.call("list_sites", json!({}))["isError"], false);
    c.call("mcp.setEnabled", json!({ "enabled": false })).await.unwrap();
    for m in [&mut raw, &mut named] {
        let r = m.call("list_sites", json!({}));
        assert!(refused(&r), "a client that is connected already: {r}");
    }
}

/// A `status` read is shared by everyone who asks while it runs. An assistant that may not have it
/// neither gets the window's answer nor hands its refusal to the window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_status_read_is_not_shared_with_a_refused_assistant() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = switched(tmp.path(), false);
    let (daemon, c) = common::spawn(&data, &home).await;
    let window = std::sync::Arc::new(c);
    let ai = std::sync::Arc::new(envkitd::client::Client::connect(&daemon.socket, None).await.unwrap());
    ai.notify(envkitd::MCP_AGENT_HELLO, json!({ "clientInfo": null }));
    let calls: Vec<_> = (0..40)
        .map(|i| {
            let from_ai = i % 2 == 0;
            let c = if from_ai { ai.clone() } else { window.clone() };
            tokio::spawn(async move { (from_ai, c.call("status", json!({})).await) })
        })
        .collect();
    for call in calls {
        match call.await.unwrap() {
            (true, r) => {
                let e = r.expect_err("the assistant got the window's status");
                assert_eq!(e.code, "AI_ACCESS_OFF", "{}", e.message);
            }
            (false, r) => assert!(r.expect("the window's status").get("services").is_some()),
        }
    }
    // Nothing else on that connection is answered either, the events included.
    for op in [envkitd::SUBSCRIBE, "sites.list", "mcp.setEnabled"] {
        assert_eq!(ai.call(op, json!({ "enabled": true })).await.unwrap_err().code, "AI_ACCESS_OFF", "{op}");
    }
}

/// A window's connection: it proves itself, then listens, as the desktop app does.
async fn window(data: &Path) -> (envkitd::client::Client, tokio::sync::mpsc::Receiver<Value>) {
    let (tx, rx) = tokio::sync::mpsc::channel(4096);
    let c = envkitd::client::Client::connect(&envkit_core::DataDir::new(data).socket(), Some(tx)).await.unwrap();
    let token = std::fs::read_to_string(data.join("run").join("window.token")).unwrap();
    c.call("shell.hello", json!({ "token": token.trim() })).await.unwrap();
    c.subscribe().await.unwrap();
    (c, rx)
}

/// The same, and closed again. Plain blocking files: what `window` returns keeps its connection
/// open in a task when it is dropped.
fn window_that_closes(data: &Path) {
    let socket = envkit_core::DataDir::new(data).socket();
    #[cfg(windows)]
    let mut conn = (0..100)
        .find_map(|_| {
            // Every pipe instance can be taken for a moment.
            let pipe = std::fs::OpenOptions::new().read(true).write(true).open(&socket).ok();
            if pipe.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            pipe
        })
        .unwrap();
    #[cfg(unix)]
    let mut conn = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    let mut answers = BufReader::new(conn.try_clone().unwrap());
    let token = std::fs::read_to_string(data.join("run").join("window.token")).unwrap();
    for (method, params, want) in [("shell.hello", json!({ "token": token.trim() }), "ok"), (envkitd::SUBSCRIBE, json!({}), "subscribed")] {
        writeln!(conn, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).unwrap();
        let mut line = String::new();
        answers.read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["result"][want], true, "{line}");
    }
}

/// Every event that is there within `ms`.
async fn events(rx: &mut tokio::sync::mpsc::Receiver<Value>, ms: u64) -> Vec<Value> {
    let mut all = vec![];
    let until = tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
    while let Ok(Some(ev)) = tokio::time::timeout_at(until, rx.recv()).await {
        all.push(ev);
    }
    all
}

/// The daemon starts before its window, and an assistant can be there first: the one warning
/// waits for a window that can show it, also after the first window was closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_warning_waits_for_a_window() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = switched(tmp.path(), false);
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_daemon, _c) = common::spawn(&data, &home).await;
    let mut mcp = Mcp::spawn(&data);
    let told = |evs: &[Value]| evs.iter().filter(|e| e["type"] == "app.warning" && e["data"]["key"] == "ai.accessOffWarning").count();
    assert!(refused(&mcp.call("list_sites", json!({}))), "nobody is there to see it");
    window_that_closes(&data);
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(refused(&mcp.call("list_sites", json!({}))), "the window is gone again");
    let (_second, mut rx) = window(&data).await;
    events(&mut rx, 300).await;
    for _ in 0..3 {
        assert!(refused(&mcp.call("list_sites", json!({}))));
    }
    let evs = events(&mut rx, 2000).await;
    assert_eq!(told(&evs), 1, "{evs:?}");
}

/// An update from a version without the switch: who had connected an assistant keeps it working,
/// through a real start of the daemon. Who hadn't gets a closed door, also when the entry there is
/// of the other EnvKit on this computer (the installed one next to EnvKit Dev, or the reverse).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_keeps_a_connected_assistant() {
    use envkit_core::base::identity::{IDENTITY, OFFICIAL};
    let other = if OFFICIAL { "envkit-dev" } else { "envkit" };
    for (entry, connected) in [(Some(IDENTITY.mcp_server), true), (Some(other), false), (None, false)] {
        let tmp = tempfile::tempdir().unwrap();
        let (data, home) = switched(tmp.path(), false);
        std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        let servers: serde_json::Map<String, Value> = entry.map(|name| (name.to_string(), json!({ "command": "envkit-mcp" }))).into_iter().collect();
        std::fs::write(home.join(".cursor").join("mcp.json"), json!({ "mcpServers": servers }).to_string()).unwrap();
        let (_daemon, c) = common::spawn(&data, &home).await;
        let mut mcp = Mcp::spawn(&data);
        // The look at the clients' files runs beside the start.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !std::fs::read_to_string(data.join("config.toml")).unwrap().contains("mcp_access_checked") {
            assert!(std::time::Instant::now() < until, "never looked");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let r = mcp.call("status_live", json!({}));
        assert_eq!((r["isError"] == false, refused(&r)), (connected, !connected), "{entry:?}: {r}");
        assert_eq!(c.call("mcp.status", json!({})).await.unwrap()["enabled"], connected);
    }
}

/// An assistant that listens to the events hears nothing more once the switch is off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_assistants_events_end_with_the_switch() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = switched(tmp.path(), true);
    let config = std::fs::read_to_string(data.join("config.toml")).unwrap() + "[services.nginx]\nport = 18082\nssl_port = 18445\n";
    std::fs::write(data.join("config.toml"), config).unwrap();
    let (daemon, _c) = common::spawn(&data, &home).await;
    let (win, mut win_rx) = window(&data).await;
    let (tx, mut ai_rx) = tokio::sync::mpsc::channel(4096);
    let ai = envkitd::client::Client::connect(&daemon.socket, Some(tx)).await.unwrap();
    ai.notify(envkitd::MCP_AGENT_HELLO, json!({ "clientInfo": null }));
    ai.subscribe().await.unwrap();
    for on in [true, false] {
        win.call("mcp.setEnabled", json!({ "enabled": on })).await.unwrap();
        events(&mut win_rx, 500).await;
        events(&mut ai_rx, 100).await;
        let project = home.join("Sites").join(format!("site-{on}"));
        std::fs::create_dir_all(&project).unwrap();
        win.call("sites.add", json!({ "name": format!("site-{on}"), "root": project })).await.unwrap();
        assert!(!events(&mut win_rx, 1000).await.is_empty(), "the window hears it");
        let heard = events(&mut ai_rx, 200).await;
        assert_eq!(heard.is_empty(), !on, "{on}: {heard:?}");
    }
}
