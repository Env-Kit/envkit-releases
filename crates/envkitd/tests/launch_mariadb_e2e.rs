//! envkit-releases#275: MariaDB stays down when EnvKit starts, while the other services come up,
//! and nothing says why. Such a setup through the real envkitd on a fresh data dir: three
//! MariaDB versions installed, 12.3.4 active, on a port of its own (theirs is 3307), the switch in
//! Settings → Services on. The servers are envkit-testsvc planted as `mariadbd`.
//! - That setup starts at launch, also after EnvKit was quit and started again, also with an older
//!   version recorded to run next to it on the same port.
//! - However the launch leaves an installed service down, envkitd.log has a line that says why.
//!
//! Where a manifest's MariaDB runs from the data dir (Windows and macOS), so one can be planted.
#![cfg(any(windows, target_os = "macos"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

const ACTIVE: &str = "12.3.4";

struct Setup {
    tmp: tempfile::TempDir,
    port: u16,
}

impl Setup {
    /// `mode`: what the active MariaDB does (envkit-testsvc's planted modes). `mysql`: more lines
    /// for `[services.mysql]`, `{port}` being its port.
    fn new(mode: &str, mysql: &str) -> Self {
        let s = Self { tmp: tempfile::tempdir().unwrap(), port: common::free_port() };
        std::fs::create_dir_all(s.home()).unwrap();
        for (version, mode) in [("10.11.19", "serve"), ("11.8.10", "serve"), (ACTIVE, mode)] {
            let root = s.root(version);
            // A data folder that is set up already: the launch runs no first-time setup.
            std::fs::create_dir_all(root.join("data").join("mysql")).unwrap();
            plant(&root.join("bin"), "mariadbd", mode);
        }
        let memcached = s.data().join("services").join("memcached").join("1.6.39");
        plant(&memcached, "memcached", "serve");
        plant(&memcached.join("bin"), "memcached", "serve");
        let record = |version: &str, path: PathBuf| json!({ "version": version, "path": path, "installedAt": "2026-12-01T00:00:00.000Z" });
        std::fs::write(s.data().join("services").join("manifest.json"), json!({ "mysql": record(ACTIVE, s.root(ACTIVE)), "memcached": record("1.6.39", memcached) }).to_string()).unwrap();
        let mut config = format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n\n[services.mysql]\nport = {}\n{}\n\n[services.memcached]\nenabled = true\nport = {}\n",
            s.port,
            mysql.replace("{port}", &s.port.to_string()),
            common::free_port()
        );
        for off in ["nginx", "apache", "caddy", "frankenphp", "php", "postgres", "redis", "mailpit", "mongodb"] {
            config.push_str(&format!("\n[services.{off}]\nenabled = false\n"));
        }
        std::fs::write(s.data().join("config.toml"), config).unwrap();
        s
    }
    fn data(&self) -> PathBuf {
        self.tmp.path().join("data")
    }
    fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }
    fn root(&self, version: &str) -> PathBuf {
        self.data().join("services").join("mysql").join(version)
    }
    fn log(&self) -> String {
        std::fs::read_to_string(self.tmp.path().join("envkitd.log")).unwrap()
    }
    /// EnvKit started: the daemon, then the window's launch start.
    async fn launch(&self) -> (common::Daemon, envkitd::client::Client) {
        let (daemon, c) = common::spawn_logged(&self.data(), &self.home(), &self.tmp.path().join("envkitd.log")).await;
        let r = c.call("launch.autostart", json!({})).await.unwrap();
        assert_eq!((r["ran"].clone(), r["autostart"].clone()), (json!(true), json!(true)), "{r}");
        (daemon, c)
    }
}

fn plant(dir: &Path, name: &str, mode: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::copy(common::testsvc(), dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))).unwrap();
    std::fs::write(dir.join("testsvc-mode"), mode).unwrap();
}

async fn state(c: &envkitd::client::Client, id: &str) -> String {
    let st: Value = c.call("status", json!({})).await.unwrap();
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).and_then(|s| s["state"].as_str()).unwrap_or("none").to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_active_of_three_versions_starts_at_every_launch() {
    // Also with an older version left "running next to it" on the port the active one has now.
    for extra in ["", "enabled = true", "enabled = true\ninstances = { \"10.11.19\" = { port = {port}, autostart = true } }"] {
        let s = Setup::new("serve", extra);
        for launch in 1..=2 {
            let (daemon, c) = s.launch().await;
            assert_eq!((state(&c, "mariadb").await, state(&c, "memcached").await), ("running".into(), "running".into()), "launch {launch} with {extra:?}: {}", s.log());
            c.call("daemon.stop", json!({})).await.unwrap();
            assert!(envkitd::instance::wait_gone(&envkit_core::DataDir::new(s.data()), Duration::from_secs(60)).await, "the daemon ended");
            drop((c, daemon));
        }
        let log = s.log();
        // The older version could not have the port: said, not dropped.
        assert_eq!(log.contains("autostart mysql-10.11.19: ") && log.contains(&format!("port {} is in use", s.port)), extra.contains("instances"), "{log}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_data_folder_move_that_fails_starts_again_what_ran() {
    let s = Setup::new("serve", "");
    let (_daemon, c) = common::spawn_logged(&s.data(), &s.home(), &s.tmp.path().join("envkitd.log")).await;
    c.call("services.start", json!({ "id": "memcached" })).await.unwrap();
    // A program EnvKit did not start keeps the folder in use.
    let exe = common::groupc_fake(&s.data().join("services").join("other").join("1.0"), "other-server");
    let port = common::free_port();
    let mut other = std::process::Command::new(&exe).arg(port.to_string()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    common::until("the other program listens", || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()).await;
    let e = c.call("settings.relocateDataDir", json!({ "dir": s.tmp.path().join("moved") })).await;
    let _ = other.kill();
    let _ = other.wait();
    let e = e.unwrap_err().message;
    assert!(e.contains("Nothing was moved") && e.ends_with("The services that ran are running again."), "{e}");
    assert_eq!((state(&c, "memcached").await, state(&c, "mariadb").await), ("running".into(), "stopped".into()));
}

/// The daemon ended by force: what ran then runs again with the next one, once, and nothing does
/// after a normal end or a Stop all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_ran_when_the_daemon_died_runs_again() {
    let s = Setup::new("serve", "");
    let start = || async { common::spawn_logged(&s.data(), &s.home(), &s.tmp.path().join("envkitd.log")).await };
    let noted = s.data().join("run").join("running-units.json");
    let note_says = |unit: &'static str, there: bool| {
        let noted = noted.clone();
        move || std::fs::read_to_string(&noted).unwrap_or_default().contains(unit) == there
    };
    let (mut daemon, c) = start().await;
    c.call("services.start", json!({ "id": "memcached" })).await.unwrap();
    common::until("the running service is noted", note_says("memcached", true)).await;
    daemon.kill();
    drop((c, daemon));
    let (daemon, c) = start().await;
    assert_eq!(state(&c, "memcached").await, "stopped");
    let r = c.call("launch.recover", json!({})).await.unwrap();
    assert_eq!((r["ran"].clone(), r["units"].clone()), (json!(true), json!(["memcached"])), "{r}");
    assert_eq!((state(&c, "memcached").await, state(&c, "mariadb").await), ("running".into(), "stopped".into()), "only what ran");
    assert_eq!(c.call("launch.recover", json!({})).await.unwrap()["ran"], json!(false), "once");
    c.call("daemon.stop", json!({})).await.unwrap();
    assert!(envkitd::instance::wait_gone(&envkit_core::DataDir::new(s.data()), Duration::from_secs(60)).await);
    drop((c, daemon));
    assert!(!noted.exists(), "a normal end leaves nothing to bring back");

    let (mut daemon, c) = start().await;
    assert_eq!(c.call("launch.recover", json!({})).await.unwrap()["ran"], json!(false));
    c.call("services.start", json!({ "id": "memcached" })).await.unwrap();
    common::until("the running service is noted", note_says("memcached", true)).await;
    c.call("services.stopAll", json!({})).await.unwrap();
    common::until("the stop is noted", note_says("memcached", false)).await;
    daemon.kill();
    drop((c, daemon));
    let (_daemon, c) = start().await;
    assert_eq!(c.call("launch.recover", json!({})).await.unwrap()["ran"], json!(false), "everything was stopped before");
}

/// Runs `f` as a process of its own would: its connections are closed when it is done (a client's
/// tasks keep one open for as long as their runtime lives).
fn apart<T: Send>(f: impl std::future::Future<Output = T> + Send) -> T {
    std::thread::scope(|s| s.spawn(|| tokio::runtime::Runtime::new().unwrap().block_on(f)).join().unwrap())
}

/// `envkit status` with EnvKit closed: the daemon it starts goes away again, the app opened
/// meanwhile starts its services, and a service started from the terminal keeps running.
#[test]
fn a_daemon_a_command_started_is_not_a_running_envkit() {
    let s = Setup::new("serve", "");
    let dd = envkit_core::DataDir::new(s.data());
    let connect = || async { envkitd::client::Client::connect(&dd.socket(), None).await };
    let daemon = apart(async {
        let (daemon, c) = common::spawn_on_demand(&s.data(), &s.home(), 2).await;
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(c.call("version", json!({})).await.unwrap()["onDemand"], json!(true), "a client keeps it");
        daemon
    });
    assert!(apart(envkitd::instance::wait_gone(&dd, Duration::from_secs(30))), "nobody uses it");
    drop(daemon);

    let daemon = apart(async {
        let (daemon, c) = common::spawn_on_demand(&s.data(), &s.home(), 2).await;
        c.call("services.start", json!({ "id": "memcached" })).await.unwrap();
        daemon
    });
    std::thread::sleep(Duration::from_secs(5));
    apart(async {
        let c = connect().await.expect("a running service keeps it");
        // The app opens: its launch start runs, and from then on this is EnvKit's own daemon.
        assert_eq!(c.call("launch.autostart", json!({})).await.unwrap()["ran"], json!(true));
        assert_eq!((state(&c, "mariadb").await, state(&c, "memcached").await), ("running".into(), "running".into()));
        c.call("services.stopAll", json!({})).await.unwrap();
    });
    std::thread::sleep(Duration::from_secs(5));
    apart(async {
        let c = connect().await.expect("EnvKit's own daemon stays");
        assert_eq!(c.call("version", json!({})).await.unwrap()["onDemand"], json!(false));
    });
    drop(daemon);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mariadb_left_down_says_why() {
    // (what is wrong, the line that has to be in envkitd.log)
    type Break = fn(&Setup) -> Option<std::net::TcpListener>;
    let cases: [(&str, &str, &str, Break, &str); 6] = [
        ("switch off", "serve", "enabled = false", |_| None, "autostart: skipped MySQL / MariaDB (turned off in Settings → Services)"),
        (
            "program gone",
            "serve",
            "enabled = true",
            |s| {
                std::fs::remove_dir_all(s.root(ACTIVE).join("bin")).unwrap();
                None
            },
            "autostart mariadb: not started, the program of its active version 12.3.4 was not found in ",
        ),
        (
            "no active version",
            "serve",
            "enabled = true",
            |s| {
                std::fs::write(s.data().join("services").join("manifest.json"), "{}").unwrap();
                None
            },
            "autostart mariadb: not started, none of its installed versions (10.11.19, 11.8.10, 12.3.4) is the active one",
        ),
        ("fails", "exit", "enabled = true", |_| None, "autostart mariadb: mariadb exited while starting"),
        ("port taken", "serve", "enabled = true", |s| Some(std::net::TcpListener::bind(("127.0.0.1", s.port)).unwrap()), "autostart mariadb: port "),
        // It came up and ended later: the launch start saw it running.
        ("dies after it came up", "serve-then-exit", "enabled = true", |_| None, "mariadb exited with "),
    ];
    for (what, mode, mysql, break_it, line) in cases {
        let s = Setup::new(mode, mysql);
        let _held = break_it(&s);
        let (_daemon, c) = s.launch().await;
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while !s.log().contains(line) {
            assert!(std::time::Instant::now() < until, "{what}: no {line:?} in\n{}", s.log());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        c.call("services.stopAll", json!({})).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mariadb_stopped_while_it_starts_says_so() {
    let s = Setup::new("hang", "enabled = true");
    let (_daemon, c) = common::spawn_logged(&s.data(), &s.home(), &s.tmp.path().join("envkitd.log")).await;
    let (_events, mut rx) = common::event_stream(&s.data()).await;
    let starter = envkitd::client::Client::connect(&envkit_core::DataDir::new(s.data()).socket(), None).await.unwrap();
    let launch = tokio::spawn(async move { starter.call("launch.autostart", json!({})).await });
    common::next_event(&mut rx, "service", 60, |e| e["id"] == "mariadb" && e["state"] == "starting").await;
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    launch.await.unwrap().unwrap();
    // The other services still come up: this is the shape of the report.
    assert_eq!((state(&c, "mariadb").await, state(&c, "memcached").await), ("stopped".into(), "running".into()));
    assert!(s.log().contains("autostart mariadb: mariadb was stopped while it was starting."), "{}", s.log());
}
