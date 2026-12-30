//! #202 review: a dev server carried over from classic (`dev_server: { enabled, port, script }`)
//! keeps classic's model through Site → Run (sites.setDevServerPatch, what the window's
//! setDevServer sends): turned on again it comes back on its saved port with its saved script,
//! an edit keeps classic's record (no command line of this build's own), and turned off it is
//! saved the way classic keeps it. The real envkitd with a fresh data dir and HOME; needs Node.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn site(sites: &Value, name: &str) -> Value {
    sites.as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap_or_else(|| panic!("no {name}: {sites}"))
}

fn record(data: &std::path::Path) -> Value {
    let list: Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
    list.as_array().unwrap().iter().find(|s| s["name"] == "app").cloned().unwrap()
}

fn answers(port: u16) -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.write_all(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n");
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out.contains("classic-dev-ok")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_classic_dev_server_keeps_classics_model_through_site_run() {
    let on_path = |exe: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file() || ["exe", "cmd"].iter().any(|x| d.join(format!("{exe}.{x}")).is_file())));
    if !(on_path("node") && on_path("npm")) {
        common::test_tools::skip("no Node.js and npm on PATH");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = tmp.path().join("app");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(root.join("node_modules")).unwrap();
    std::fs::write(root.join("server.js"), "require('http').createServer((q, s) => s.end('classic-dev-ok')).listen(+process.env.PORT, '127.0.0.1');\n").unwrap();
    std::fs::write(root.join("package.json"), r#"{ "name": "app", "private": true, "scripts": { "start": "node server.js" } }"#).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    let saved = common::free_classic_dev_port();
    // Classic turned it off, keeping its port and script.
    std::fs::write(data.join("sites.json"), serde_json::to_string_pretty(&json!([{ "name": "app", "root": root, "dev_server": { "enabled": false, "port": saved, "script": "start" } }])).unwrap()).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    let st = c.call("status", json!({})).await.unwrap();
    let s = site(&st["sites"], "app");
    assert_eq!((s["classicDev"]["port"].clone(), s["classicDev"]["script"].clone(), s["proxyPort"].clone()), (json!(saved), json!("start"), Value::Null), "{s}");

    // Turned on again with no port or script: the saved ones.
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true } })).await.unwrap_or_else(|e| panic!("on: {}", e.message));
    let s = site(&sites, "app");
    assert_eq!((s["proxyPort"].clone(), s["classicDev"]["script"].clone(), s["devServerActive"].clone()), (json!(saved), json!("start"), json!(true)), "{s}");
    let until = Instant::now() + Duration::from_secs(20);
    while !answers(saved) {
        assert!(Instant::now() < until, "the dev server answers on its saved port");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": true, "port": saved, "script": "start" }), "classic's record");

    // An edit (another port) keeps classic's model and script.
    let moved = common::free_classic_dev_port();
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "port": moved } })).await.unwrap_or_else(|e| panic!("edit: {}", e.message));
    assert_eq!(site(&sites, "app")["proxyPort"], json!(moved));
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": true, "port": moved, "script": "start" }), "no command line of this build's own");

    // A port below 1024 is refused.
    let e = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "port": 80 } })).await.unwrap_err();
    assert_eq!(e.message, "Port 80 is outside the range for a dev server. Enter a port from 1024 to 65535, or leave it empty for a free one.");

    // One outside 5170-5199 is the project's own choice: the dev server runs there.
    let own = common::free_port();
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "port": own } })).await.unwrap_or_else(|e| panic!("own port: {}", e.message));
    let s = site(&sites, "app");
    assert_eq!((s["proxyPort"].clone(), s["devServer"]["state"].clone()), (json!(own), json!("running")), "{s}");
    assert!(answers(own));
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": true, "port": own, "script": "start" }), "classic's record");

    // Set to a port another program listens on: that program is named and left alone.
    let foreign = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let held = foreign.local_addr().unwrap().port();
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "port": held } })).await.unwrap_or_else(|e| panic!("held: {}", e.message));
    let s = site(&sites, "app");
    assert_eq!(s["devServer"]["state"], "failed", "{s}");
    assert!(s["devServer"]["reason"].as_str().is_some_and(|r| r.contains(&format!("port {held} is in use"))), "{s}");
    assert!(std::net::TcpStream::connect(("127.0.0.1", held)).is_ok(), "still listening");
    drop(foreign);

    c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "port": moved } })).await.unwrap_or_else(|e| panic!("back: {}", e.message));

    // Off: saved the way classic keeps it.
    c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": false } })).await.unwrap();
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": false, "port": moved, "script": "start" }));
    let until = Instant::now() + Duration::from_secs(10);
    while answers(moved) {
        assert!(Instant::now() < until, "the dev server stopped");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // A port saved while it is off is the one it comes back on.
    let next = common::free_port();
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "port": next, "script": "start", "runtime": "node" } })).await.unwrap_or_else(|e| panic!("off, port: {}", e.message));
    assert_eq!((site(&sites, "app")["classicDev"]["port"].clone(), site(&sites, "app")["command"].clone()), (json!(next), Value::Null));
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": false, "port": next, "script": "start" }));
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true } })).await.unwrap_or_else(|e| panic!("on, new port: {}", e.message));
    let s = site(&sites, "app");
    assert_eq!((s["proxyPort"].clone(), s["devServer"]["state"].clone()), (json!(next), json!("running")), "{s}");
    assert!(answers(next));
}

/// A dev server with a command line of this build's own is kept when it is
/// turned off and comes back as that command (not rewritten into classic's shape); a kept port
/// the OS has bound since is swapped for a free one instead of failing; a new dev server in
/// classic's shape gets a port in classic's range (5170-5199) unless one is set by hand, so classic can still edit it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn own_command_dev_servers_are_kept_and_ports_stay_usable() {
    let on_path = |exe: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file() || ["exe", "cmd"].iter().any(|x| d.join(format!("{exe}.{x}")).is_file())));
    if !(on_path("node") && on_path("npm")) {
        common::test_tools::skip("no Node.js and npm on PATH");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    let mk = |name: &str| {
        let root = tmp.path().join(name);
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("server.js"), "require('http').createServer((q, s) => s.end('classic-dev-ok')).listen(+process.env.PORT, '127.0.0.1');\n").unwrap();
        std::fs::write(root.join("package.json"), format!(r#"{{ "name": "{name}", "private": true, "scripts": {{ "dev": "node server.js" }} }}"#)).unwrap();
        root
    };
    let (app, fresh) = (mk("app"), mk("fresh"));
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    let first = common::free_port();
    // This build's own command line (`command` beside `script`), running.
    std::fs::write(
        data.join("sites.json"),
        serde_json::to_string_pretty(&json!([
            { "name": "app", "root": app, "dev_server": { "enabled": true, "port": first, "script": "node server.js", "command": "node server.js" } },
            { "name": "fresh", "root": fresh },
        ]))
        .unwrap(),
    )
    .unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Off: kept, command and port.
    c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": false } })).await.unwrap_or_else(|e| panic!("off: {}", e.message));
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": false, "port": first, "script": "node server.js", "command": "node server.js" }));

    // Its port taken by another program meanwhile: on again on a free port, the same command.
    let until = Instant::now() + Duration::from_secs(10);
    let held = loop {
        match std::net::TcpListener::bind(("0.0.0.0", first)) {
            Ok(l) => break l,
            Err(e) => assert!(Instant::now() < until, "bind {first}: {e}"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true } })).await.unwrap_or_else(|e| panic!("on: {}", e.message));
    let s = site(&sites, "app");
    let port = s["proxyPort"].as_u64().unwrap() as u16;
    assert!(port != first && s["command"] == "node server.js" && s["classicDev"].is_null(), "{s}");
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": true, "port": port, "script": "node server.js", "command": "node server.js" }));
    let until = Instant::now() + Duration::from_secs(20);
    while !answers(port) {
        assert!(Instant::now() < until, "the dev server answers on {port}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    drop(held);
    // Off, then the Start button of Site → Run, which sends the form as it shows it: the same command.
    c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": false } })).await.unwrap_or_else(|e| panic!("off again: {}", e.message));
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true, "port": port, "script": "", "runtime": "node" } })).await.unwrap_or_else(|e| panic!("Start: {}", e.message));
    let s = site(&sites, "app");
    assert_eq!((s["proxyPort"].clone(), s["command"].clone(), s["classicDev"].clone()), (json!(port), json!("node server.js"), Value::Null), "{s}");
    let until = Instant::now() + Duration::from_secs(20);
    while !answers(port) {
        assert!(Instant::now() < until, "the dev server answers on {port} after Start");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(!(5170..=5199).contains(&port), "an own command's port comes from 3000 up: {port}");
    // Site → Run saves the script with the port it shows (an older build's port outside classic's
    // range): the script changes, the port stays.
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true, "port": port, "script": "dev", "runtime": "node" } })).await.unwrap_or_else(|e| panic!("edit: {}", e.message));
    let s = site(&sites, "app");
    assert_eq!((s["proxyPort"].clone(), s["classicDev"]["script"].clone()), (json!(port), json!("dev")), "{s}");
    assert_eq!(record(&data)["dev_server"], json!({ "enabled": true, "port": port, "script": "dev" }), "classic's record, the same port");
    let until = Instant::now() + Duration::from_secs(20);
    while !answers(port) {
        assert!(Instant::now() < until, "the dev server answers on {port} after the edit");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": false } })).await.unwrap();

    // A new dev server (classic's shape): a port in classic's range.
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "fresh", "patch": { "enabled": true } })).await.unwrap_or_else(|e| panic!("fresh: {}", e.message));
    let s = site(&sites, "fresh");
    let p = s["proxyPort"].as_u64().unwrap();
    assert!((5170..=5199).contains(&p), "{s}");
    assert!(s["command"].as_str().is_some_and(|c| c.ends_with("run dev")), "the shell line that runs: {s}");
    c.call("sites.setDevServerPatch", json!({ "name": "fresh", "patch": { "enabled": false } })).await.unwrap();
}

/// Site → Run → Dev server with arguments after the script name
/// (`dev -- --host :: --port 5171 --strictPort` was refused as a script name): it runs
/// as the command line its preview shows, `npm run dev -- <args>`, on the arguments' --port.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dev_script_with_arguments_runs_as_its_command_line() {
    let on_path = |exe: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| ["", ".exe", ".cmd"].iter().any(|ext| d.join(format!("{exe}{ext}")).is_file())));
    if !(on_path("node") && on_path("npm")) {
        common::test_tools::skip("no Node.js and npm on PATH");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = tmp.path().join("app");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(root.join("node_modules")).unwrap();
    // The port comes from the arguments only: the server answers only if they reached it.
    std::fs::write(root.join("server.js"), "const a = process.argv; const port = +a[a.indexOf('--port') + 1];\nrequire('http').createServer((q, s) => s.end('classic-dev-ok')).listen(port, a[a.indexOf('--host') + 1]);\n").unwrap();
    std::fs::write(root.join("package.json"), r#"{ "name": "app", "private": true, "scripts": { "dev": "node server.js" } }"#).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    std::fs::write(data.join("sites.json"), serde_json::to_string_pretty(&json!([{ "name": "app", "root": root, "framework": "node" }])).unwrap()).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let port = common::free_classic_dev_port();

    // Anything but a plain argument is refused, and a --port that isn't the Port field.
    let e = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true, "script": "dev -- --host ::;calc" } })).await.unwrap_err();
    assert!(e.message.starts_with("\"::;calc\" can't be passed to the dev server"), "{}", e.message);
    let e = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true, "port": port, "script": format!("dev -- --port {}", port + 1) } })).await.unwrap_err();
    assert!(e.message.starts_with(&format!("The script's --port {} isn't the dev server's port {port}", port + 1)), "{}", e.message);

    let script = format!("dev -- --host 127.0.0.1 --port {port} --strictPort");
    let sites = c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true, "port": port, "script": script, "runtime": "node" } })).await.unwrap_or_else(|e| panic!("on: {}", e.message));
    let s = site(&sites, "app");
    let command = format!("npm run dev -- --host 127.0.0.1 --port {port} --strictPort");
    assert!(s["proxyPort"] == json!(port) && s["command"] == json!(command) && s["classicDev"].is_null(), "{s}");
    let until = Instant::now() + Duration::from_secs(30);
    while !answers(port) {
        assert!(Instant::now() < until, "the dev server answers on {port}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": false } })).await.unwrap();
}

/// A running Node site switched to a framework without a dev server (Static = generic, Laravel)
/// must not leave the dev server running, with nothing but Stop all to end it. It ends with the
/// switch; a framework that still uses one keeps the same process.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_away_from_node_ends_the_dev_server() {
    let on_path = |exe: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file() || ["exe", "cmd"].iter().any(|x| d.join(format!("{exe}.{x}")).is_file())));
    if !(on_path("node") && on_path("npm")) {
        common::test_tools::skip("no Node.js and npm on PATH");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = tmp.path().join("app");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(root.join("node_modules")).unwrap();
    std::fs::write(root.join("server.js"), "require('http').createServer((q, s) => s.end('classic-dev-ok ' + process.pid)).listen(+process.env.PORT, '127.0.0.1');\n").unwrap();
    std::fs::write(root.join("package.json"), r#"{ "name": "app", "private": true, "scripts": { "start": "node server.js" } }"#).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    let port = common::free_classic_dev_port();
    std::fs::write(data.join("sites.json"), serde_json::to_string_pretty(&json!([{ "name": "app", "root": root, "framework": "node", "dev_server": { "enabled": false, "port": port, "script": "start" } }])).unwrap()).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let body = || {
        use std::io::{Read, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        s.write_all(b"GET / HTTP/1.0\r\nHost: x\r\n\r\n").ok()?;
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out.split("classic-dev-ok ").nth(1).map(str::to_string)
    };

    for away in ["generic", "laravel"] {
        c.call("sites.setFramework", json!({ "name": "app", "framework": "node" })).await.unwrap();
        c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": true } })).await.unwrap_or_else(|e| panic!("on: {}", e.message));
        let until = Instant::now() + Duration::from_secs(20);
        let pid = loop {
            if let Some(p) = body() {
                break p;
            }
            assert!(Instant::now() < until, "the dev server answers");
            tokio::time::sleep(Duration::from_millis(200)).await;
        };

        // Another Node framework: the same process goes on.
        c.call("sites.setFramework", json!({ "name": "app", "framework": "vite" })).await.unwrap_or_else(|e| panic!("vite: {}", e.message));
        assert_eq!(body().as_deref(), Some(pid.as_str()), "still the same dev server");

        c.call("sites.setFramework", json!({ "name": "app", "framework": away })).await.unwrap_or_else(|e| panic!("{away}: {}", e.message));
        let until = Instant::now() + Duration::from_secs(5);
        while body().is_some() {
            assert!(Instant::now() < until, "the dev server still runs on a {away} site");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(record(&data)["dev_server"]["port"], json!(port), "its settings stay for a switch back");
        c.call("sites.setFramework", json!({ "name": "app", "framework": "node" })).await.unwrap();
        c.call("sites.setDevServerPatch", json!({ "name": "app", "patch": { "enabled": false } })).await.unwrap();
    }
}
