//! OpenSearch and RabbitMQ through the real envkitd (Env-Kit/envkit-releases#106), Windows only
//! (upstream publishes no macOS build of either). Installs both from the catalog (EnvKit's
//! mirror; RabbitMQ brings Erlang/OTP), starts them in a data dir with a space in it, checks
//! OpenSearch's HTTP answer, RabbitMQ's management API and `rabbitmq-diagnostics ping`, moves a
//! port through the Settings op, and makes sure Stop all leaves none of their processes
//! (java, erl, epmd) behind. Another RabbitMQ on the PC (its `rabbit` node in the shared epmd)
//! doesn't matter: `envkit_core::services::rabbitmq::epmd_port`.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_else(|| panic!("no {id} in {st}"))
}

/// GET `path` on 127.0.0.1:`port` (with HTTP basic auth): (status, body), or None while nothing answers.
fn get(port: u16, path: &str, auth: Option<&str>) -> Option<(u16, String)> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let auth = auth.map(|a| format!("Authorization: Basic {a}\r\n")).unwrap_or_default();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}Connection: close\r\n\r\n").as_bytes()).ok()?;
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let code = out.split_whitespace().nth(1)?.parse().ok()?;
    Some((code, out.split("\r\n\r\n").nth(1).unwrap_or_default().to_string()))
}

async fn wait_for(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(secs), "{what} within {secs} s");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Processes whose executable lives under `dir` (java.exe from OpenSearch's JDK, erl.exe and
/// epmd.exe from EnvKit's Erlang, cmd.exe is outside).
fn processes_under(dir: &Path) -> Vec<String> {
    let script = format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.ExecutablePath -and $_.ExecutablePath.StartsWith('{}', [StringComparison]::OrdinalIgnoreCase) }} | ForEach-Object {{ \"$($_.ProcessId) $($_.ExecutablePath)\" }}",
        dir.display().to_string().replace('\'', "''")
    );
    let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// A free AMQP port whose inter-node port (+20000) is free too.
fn free_amqp_port() -> u16 {
    loop {
        let p = common::free_port();
        if p < 45000 && std::net::TcpListener::bind(("127.0.0.1", p + 20000)).is_ok() {
            return p;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opensearch_and_rabbitmq_install_run_and_stop_clean() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data dir"), tmp.path().join("home"));
    std::fs::create_dir_all(data.join("services")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (op, ot, rp, rm) = (common::free_port(), common::free_port(), free_amqp_port(), common::free_port());
    let cfg = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\nlan_access = false\n\n[services.opensearch]\nport = {op}\ntransport_port = {ot}\n\n[services.rabbitmq]\nport = {rp}\nmanagement_port = {rm}\n"
    );
    std::fs::write(data.join("config.toml"), &cfg).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // Listed before the install; a start says it isn't installed.
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((service(&st, "opensearch")["installed"].clone(), service(&st, "rabbitmq")["installable"].clone()), (json!(false), json!("4.4.1")), "{st}");
    assert_eq!(service(&st, "opensearch")["ports"], json!([op, ot]));
    let r = c.call("services.start", json!({ "id": "rabbitmq" })).await.unwrap();
    assert_eq!((r["state"].clone(), r["reason"].clone()), (json!("failed"), json!("rabbitmq is not installed yet — install it from the Services page, then start it.")), "{r}");
    // Settings → Ports lists their ports; a clash with another EnvKit port is refused.
    let ports = c.call("ports.get", json!({})).await.unwrap();
    assert_eq!((ports["opensearch"].clone(), ports["rabbitmqManagement"].clone()), (json!(op), json!(rm)), "{ports}");
    let clash = c.call("rabbitmq.saveSettings", json!({ "patch": { "managementPort": op } })).await.unwrap_err().to_string();
    assert!(clash.contains("already EnvKit's opensearch port"), "{clash}");

    for id in ["opensearch", "rabbitmq"] {
        let out = c.call("services.install", json!({ "id": id })).await.unwrap();
        assert_eq!(out["service"]["installed"], true, "{out}");
    }
    let toml: toml::Table = std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap();
    let (o, r) = (&toml["services"]["opensearch"], &toml["services"]["rabbitmq"]);
    assert_eq!((o["installed_version"].as_str(), r["installed_version"].as_str()), (Some("3.10.1"), Some("4.4.1")), "{toml}");
    assert!(o["binary"].as_str().unwrap().ends_with(r"bin\opensearch.bat") && r["binary"].as_str().unwrap().ends_with(r"sbin\rabbitmq-server.bat"), "{toml}");
    let erlang = data.join("services").join("erlang").join("28.5.0.9");
    assert!(erlang.join("bin").join("erl.exe").is_file(), "Erlang installed with RabbitMQ");
    // Installed, their ports are guarded in Settings → Ports too.
    let clash = c.call("ports.set", json!({ "patch": { "redis": op } })).await.unwrap_err().to_string();
    assert!(clash.contains(&format!("Port {op} is already EnvKit's redis port")) || clash.contains("opensearch"), "{clash}");

    // OpenSearch: its version answers on loopback, its indexes live in the data dir.
    let s = c.call("services.start", json!({ "id": "opensearch" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");
    wait_for("OpenSearch's HTTP answer", 120, || get(op, "/", None).is_some_and(|(code, body)| code == 200 && body.contains("\"number\" : \"3.10.1\""))).await;
    let yml = std::fs::read_to_string(data.join("opensearch").join("config").join("opensearch.yml")).unwrap();
    assert!(yml.contains("http.host: 127.0.0.1") && yml.contains(&format!("transport.port: {ot}")), "{yml}");
    assert!(data.join("opensearch").join("data").join("nodes").is_dir() || data.join("opensearch").join("data").read_dir().unwrap().next().is_some(), "indexes in the data dir");
    let settings = c.call("opensearch.settings", json!({})).await.unwrap();
    assert_eq!((settings["url"].as_str(), settings["listensOnNetwork"].clone()), (Some(format!("http://127.0.0.1:{op}").as_str()), json!(false)), "{settings}");

    // RabbitMQ: AMQP answers, the management API signs guest in, the CLI pings the node.
    let s = c.call("services.start", json!({ "id": "rabbitmq" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");
    let guest = "Z3Vlc3Q6Z3Vlc3Q="; // guest:guest
    wait_for("RabbitMQ's management API", 120, || get(rm, "/api/overview", Some(guest)).is_some_and(|(code, body)| code == 200 && body.contains("\"rabbitmq_version\":\"4.4.1\""))).await;
    let base = data.join("rabbitmq");
    assert!(base.join(".erlang.cookie").is_file(), "the cookie stays in the data dir");
    let sbin = Path::new(r["binary"].as_str().unwrap()).parent().unwrap().to_path_buf();
    let mut ping = std::process::Command::new(sbin.join("rabbitmq-diagnostics.bat"));
    ping.args(["-q", "ping"]);
    for (k, v) in envkit_core::services::rabbitmq::spawn_env(&erlang, &base, rp, envkit_core::services::rabbitmq::epmd_port(rp, rm)) {
        ping.env(k, v);
    }
    let out = ping.output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Ping succeeded"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));

    // A new management port through the Settings op: RabbitMQ restarts on it.
    let rm2 = common::free_port();
    let saved = c.call("rabbitmq.saveSettings", json!({ "patch": { "managementPort": rm2 } })).await.unwrap();
    assert_eq!(saved["managementPort"], rm2, "{saved}");
    wait_for("the management UI on its new port", 120, || get(rm2, "/api/overview", Some(guest)).is_some_and(|(code, _)| code == 200)).await;

    // LAN access on: RabbitMQ restarts listening on every interface; OpenSearch (its own
    // network switch off) keeps loopback.
    c.call("settings.save", json!({ "patch": { "general": { "lan_access": true } } })).await.unwrap();
    let conf = std::fs::read_to_string(base.join("rabbitmq.conf")).unwrap();
    assert!(conf.contains(&format!("listeners.tcp.default = {rp}")), "{conf}");
    wait_for("RabbitMQ back after the LAN switch", 120, || get(rm2, "/api/overview", Some(guest)).is_some_and(|(code, _)| code == 200)).await;
    assert!(std::fs::read_to_string(data.join("opensearch").join("config").join("opensearch.yml")).unwrap().contains("http.host: 127.0.0.1"));

    // Stop: the node shuts down by itself (it used to be ended after a second, with nothing in its log).
    let log = data.join("logs").join("rabbitmq").join("rabbitmq.log");
    let before = std::fs::read_to_string(&log).unwrap_or_default().len();
    let s = c.call("services.stop", json!({ "id": "rabbitmq" })).await.unwrap();
    assert_eq!((s["state"].clone(), s["gracefulStop"].clone()), (json!("stopped"), json!(true)), "{s}");
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text[before..].contains("RabbitMQ is asked to stop"), "{}", &text[before..]);
    let s = c.call("services.start", json!({ "id": "rabbitmq" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");

    // Stop all: nothing of theirs is left running (the JVM, erl, epmd).
    c.call("services.stopAll", json!({})).await.unwrap();
    wait_for("their processes gone", 30, || processes_under(&data).is_empty()).await;
    assert!(get(op, "/", None).is_none() && std::net::TcpStream::connect(("127.0.0.1", rp)).is_err(), "both stopped");

    // Start all brings both back, then stops clean again.
    c.call("services.startAll", json!({})).await.unwrap();
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!((service(&st, "opensearch")["state"].clone(), service(&st, "rabbitmq")["state"].clone()), (json!("running"), json!("running")), "{st}");
    c.call("services.stopAll", json!({})).await.unwrap();
    wait_for("their processes gone after Start all", 30, || processes_under(&data).is_empty()).await;
}
