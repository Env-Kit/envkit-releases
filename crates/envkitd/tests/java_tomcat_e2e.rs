//! Java and Tomcat through the real envkitd. Installs Tomcat from the catalog, shows that a start
//! without Java is refused with a clear reason, installs Java (Temurin) as a runtime, starts
//! Tomcat in a data dir with a space in it, checks its welcome page and a hot-deployed app on
//! 127.0.0.1, then stops it and makes sure no java process is left. Downloads come from the
//! services mirror, or upstream (Adoptium, archive.apache.org) while the mirror assets are not
//! uploaded. Windows only for now.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_else(|| panic!("no {id} in {st}"))
}

/// GET `path` on 127.0.0.1:`port`: (status, whole response), or None while nothing answers.
fn get(port: u16, path: &str) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out.split_whitespace().nth(1)?.parse().ok()?;
    Some((code, out))
}

async fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(secs), "{what} within {secs} s");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Processes whose executable lives under `dir` (java.exe from EnvKit's JDK).
fn processes_under(dir: &Path) -> Vec<String> {
    let script = format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.ExecutablePath -and $_.ExecutablePath.StartsWith('{}', [StringComparison]::OrdinalIgnoreCase) }} | ForEach-Object {{ \"$($_.ProcessId) $($_.ExecutablePath)\" }}",
        dir.display().to_string().replace('\'', "''")
    );
    let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tomcat_needs_java_then_serves_and_stops_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("services")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let port = common::free_port();
    let cfg = format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.tomcat]\nport = {port}\n");
    std::fs::write(data.join("config.toml"), &cfg).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Listed before the install, with Java as a runtime card.
    let st = c.call("status", json!({})).await.unwrap();
    let t = service(&st, "tomcat");
    assert_eq!((t["installed"].clone(), t["installable"].clone(), t["ports"].clone()), (json!(false), json!("11.0.30"), json!([port])), "{t}");
    assert_eq!((service(&st, "java")["kind"].clone(), service(&st, "java")["installable"].clone()), (json!("language"), json!("25.0.5.1")), "{st}");
    let ports = c.call("ports.get", json!({})).await.unwrap();
    assert_eq!(ports["tomcat"], json!(port), "{ports}");

    // Tomcat installed, no Java: the start says so.
    let out = c.call("services.install", json!({ "id": "tomcat" })).await.unwrap();
    assert_eq!(out["service"]["installed"], true, "{out}");
    let r = c.call("services.start", json!({ "id": "tomcat" })).await.unwrap();
    assert_eq!(r["state"], "failed", "{r}");
    assert!(r["reason"].as_str().unwrap_or_default().contains("install Java from Services → Java"), "{r}");
    let s = c.call("tomcat.settings", json!({})).await.unwrap();
    assert_eq!((s["javaRunsOn"].clone(), s["url"].as_str()), (Value::Null, Some(format!("http://127.0.0.1:{port}/").as_str())), "{s}");

    // Java installed (the runtime): recorded, and Tomcat's settings see it.
    let out = c.call("services.install", json!({ "id": "java" })).await.unwrap();
    assert!(out["binary"].as_str().unwrap().ends_with(r"bin\java.exe"), "{out}");
    let toml: toml::Table = std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap();
    assert_eq!(toml["services"]["java"]["installed_version"].as_str(), Some("25.0.5.1"), "{toml}");
    assert!(toml["services"]["tomcat"]["binary"].as_str().unwrap().ends_with(r"bin\bootstrap.jar"), "{toml}");
    let s = c.call("tomcat.settings", json!({})).await.unwrap();
    assert_eq!(s["javaRunsOn"], "25.0.5.1", "{s}");
    let bad = c.call("tomcat.saveSettings", json!({ "patch": { "java": "17.0.1" } })).await.unwrap_err().to_string();
    assert!(bad.contains("not installed"), "{bad}");

    // Start: the welcome page from Tomcat on loopback; the base has ROOT and no manager apps.
    let s = c.call("services.start", json!({ "id": "tomcat" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");
    wait_for("Tomcat's welcome page", 120, || get(port, "/").is_some_and(|(code, body)| code == 200 && body.contains("Apache Tomcat"))).await;
    let base = data.join("tomcat");
    assert!(base.join("webapps").join("ROOT").is_dir());
    for app in ["manager", "host-manager", "examples", "docs"] {
        assert!(!base.join("webapps").join(app).exists(), "{app}");
    }
    let xml = std::fs::read_to_string(base.join("conf").join("server.xml")).unwrap();
    assert!(xml.contains(&format!(r#"address="127.0.0.1" port="{port}""#)) && xml.contains(r#"<Server port="-1""#), "{xml}");
    assert!(get(port, "/no-such-app/").is_some_and(|(code, _)| code == 404), "a 404 from Tomcat");

    // A folder dropped into webapps is deployed while it runs.
    let app = base.join("webapps").join("hello");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("index.html"), "hello from envkit").unwrap();
    wait_for("the dropped app deployed", 90, || get(port, "/hello/").is_some_and(|(code, body)| code == 200 && body.contains("hello from envkit"))).await;
    assert!(std::fs::read_to_string(data.join("logs").join("tomcat").join("tomcat.log")).unwrap().contains("Server startup"), "the console log");

    // Stop: the JVM is gone, nothing under the data dir keeps running.
    let pids = processes_under(&data);
    assert!(pids.iter().any(|p| p.to_ascii_lowercase().ends_with("java.exe")), "{pids:?}");
    c.call("services.stop", json!({ "id": "tomcat" })).await.unwrap();
    wait_for("no java process left", 30, || processes_under(&data).is_empty()).await;
    assert!(get(port, "/").is_none(), "stopped");

    // Its port held by another program: the start does not fail. Tomcat starts on the next free
    // port, says so (a warning naming the holder, with a way to its Settings), and the preferred
    // port stays in config.toml; status, Settings and the URL show the live one.
    let blocker = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let (_ev, mut rx) = common::event_stream(&data).await;
    let s = c.call("services.start", json!({ "id": "tomcat" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");
    let actual = u16::try_from(s["ports"][0].as_u64().unwrap()).unwrap();
    assert!(actual > port && actual <= port + 20, "{s}");
    let w = common::next_event(&mut rx, "app.warning", 30, |w| w["source"] == "tomcat.port").await;
    assert_eq!((w["params"]["port"].clone(), w["params"]["actual"].clone(), w["route"].clone()), (json!(port), json!(actual), json!("/services/tomcat")), "{w}");
    let holder = w["params"]["holder"].as_str().unwrap();
    assert!(holder.starts_with("java_tomcat_e2e"), "the test binary holds the port: {w}");
    assert_eq!(w["message"].as_str(), Some(format!("Port {port} is in use by {holder} — Tomcat started on {actual}.").as_str()), "{w}");
    wait_for("Tomcat on the fallback port", 120, || get(actual, "/").is_some_and(|(code, body)| code == 200 && body.contains("Apache Tomcat"))).await;
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!(service(&st, "tomcat")["ports"], json!([actual]), "{st}");
    let set = c.call("tomcat.settings", json!({})).await.unwrap();
    assert_eq!((set["port"].clone(), set["runningPort"].clone(), set["url"].as_str()), (json!(port), json!(actual), Some(format!("http://127.0.0.1:{actual}/").as_str())), "{set}");
    let toml: toml::Table = std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap();
    assert_eq!(toml["services"]["tomcat"]["port"].as_integer(), Some(i64::from(port)), "the preferred port is kept");
    c.call("services.stop", json!({ "id": "tomcat" })).await.unwrap();
    wait_for("no java process left", 30, || processes_under(&data).is_empty()).await;

    // Freed: the next start is back on the preferred port.
    drop(blocker);
    let s = c.call("services.start", json!({ "id": "tomcat" })).await.unwrap();
    assert_eq!((s["state"].clone(), s["ports"].clone()), (json!("running"), json!([port])), "{s}");
    let set = c.call("tomcat.settings", json!({})).await.unwrap();
    assert_eq!(set["runningPort"], json!(port), "{set}");
    c.call("services.stop", json!({ "id": "tomcat" })).await.unwrap();
    wait_for("no java process left", 30, || processes_under(&data).is_empty()).await;
}
