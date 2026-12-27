//! Supervisor integration tests against a real child process (`envkit-testsvc`).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use envkit_core::settings::manifest::LaunchSpec;
use envkit_core::services::supervisor::{Event, Prepare, State, Supervisor, Tuning};
use envkit_platform::{Platform, Signal};
use tokio::sync::broadcast;

fn free_port() -> u16 {
    // Never the same port twice in one test binary: tests run in parallel, and the kernel can hand
    // a just-released port to the next asker before the first test's service has bound it.
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut given = GIVEN.lock().unwrap();
        if !given.contains(&port) {
            given.push(port);
            return port;
        }
    }
}

fn testsvc() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_envkit-testsvc"))
}

struct Fixture {
    _dir: tempfile::TempDir,
    sup: Supervisor,
    events: broadcast::Receiver<Event>,
    platform: Arc<dyn Platform>,
    pid_file: PathBuf,
}

fn tuning() -> Tuning {
    Tuning {
        ready_timeout: Duration::from_millis(1500),
        backoff: vec![Duration::from_millis(100)],
        crash_window: Duration::from_secs(30),
        max_crashes: 3,
        ..Tuning::default()
    }
}

fn fixture(port: u16, extra: &[&str], stop_timeout: Duration) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("svc.pid");
    let spec = LaunchSpec {
        web_lan_access: None,
        id: "svc".into(),
        program: testsvc(),
        args: std::iter::once(port.to_string()).chain(extra.iter().map(|s| s.to_string())).collect(),
        env: BTreeMap::new(),
        ready_port: port,
        ports: vec![port],
        stop_signal: Signal::Term,
        stop_timeout,
        log_file: dir.path().join("svc.log"),
        pid_file: pid_file.clone(),
        cwd: None,
        signal_args: Default::default(),
            restricted: false,
            ready_postgres: false,
            ready_wait: Default::default(),
            restart: Default::default(),
    };
    let prepare: Prepare = Arc::new(move || Ok(spec.clone()));
    let platform: Arc<dyn Platform> = Arc::from(envkit_platform::current());
    let (tx, rx) = broadcast::channel(64);
    let sup = Supervisor::new(vec![("svc".into(), prepare)], platform.clone(), tx, tuning());
    Fixture { _dir: dir, sup, events: rx, platform, pid_file }
}

fn drain_states(rx: &mut broadcast::Receiver<Event>) -> Vec<State> {
    let mut out = vec![];
    while let Ok(Event::Service(s)) = rx.try_recv() {
        out.push(s.state);
    }
    out
}

async fn wait_for(sup: &Supervisor, want: State, within: Duration) -> envkit_core::services::supervisor::ServiceStatus {
    let until = tokio::time::Instant::now() + within;
    loop {
        let s = sup.status("svc").unwrap();
        if s.state == want || tokio::time::Instant::now() > until {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn start_and_graceful_stop() {
    let port = free_port();
    let mut f = fixture(port, &[], Duration::from_secs(5));
    let s = f.sup.start("svc").await.unwrap();
    assert_eq!(s.state, State::Running, "{s:?}");
    let pid = s.pid.unwrap();
    assert!(f.platform.is_alive(pid));
    // The pid with its creation time: the pid alone does not name a process.
    assert_eq!(std::fs::read_to_string(&f.pid_file).unwrap(), format!("{pid} {}", f.platform.process_started(pid).unwrap()));
    // Second start is a no-op on the same process.
    assert_eq!(f.sup.start("svc").await.unwrap().pid, Some(pid));

    let s = f.sup.stop("svc").await.unwrap();
    assert_eq!(s.state, State::Stopped);
    assert_eq!(s.reason, None, "stopped by its signal, not killed");
    assert!(!f.platform.is_alive(pid));
    assert!(!f.pid_file.exists());
    assert_eq!(drain_states(&mut f.events), [State::Starting, State::Running, State::Stopping, State::Stopped]);
}

#[tokio::test]
async fn crash_is_restarted_with_backoff() {
    let port = free_port();
    // 1 s: long enough that a loaded machine still sees it listen first (300 ms crashed it
    // before the readiness check on the build PC, so start reported Failed).
    let f = fixture(port, &["--crash-after-ms", "1000"], Duration::from_secs(5));
    let first = f.sup.start("svc").await.unwrap();
    assert_eq!(first.state, State::Running, "{first:?}");
    // It crashes after 1 s, waits 100 ms, comes back: wait for the restart itself (a
    // fixed sleep failed once on a loaded runner), with a generous deadline.
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    let s = loop {
        let s = f.sup.status("svc").unwrap();
        if (s.restarts >= 1 && s.state == State::Running) || tokio::time::Instant::now() > until {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(s.restarts >= 1 && s.state == State::Running, "{s:?}");
    assert_ne!(s.pid, first.pid, "a new process");
    f.sup.stop("svc").await.unwrap();
}

#[tokio::test]
async fn gives_up_after_repeated_crashes_with_log_reason() {
    let port = free_port();
    let f = fixture(port, &["--crash-after-ms", "400"], Duration::from_secs(5));
    // The crash clock starts when it binds: on a loaded runner the first start can miss the
    // ready window and fail outright (a Start, not a crash), so start until it runs once.
    for _ in 0..10 {
        if f.sup.start("svc").await.unwrap().state == State::Running {
            break;
        }
    }
    // Then three crashes inside the window, each restarted after 100 ms: given up.
    let s = wait_for(&f.sup, State::Failed, Duration::from_secs(15)).await;
    assert_eq!(s.state, State::Failed, "{s:?}");
    let reason = s.reason.unwrap();
    assert!(reason.contains("crashing on purpose"), "{reason}");
    assert!(reason.contains("gave up"), "{reason}");
}

#[tokio::test]
async fn early_exit_fails_start_with_the_log_line() {
    let port = free_port();
    let f = fixture(port, &["--exit-now"], Duration::from_secs(5));
    let s = f.sup.start("svc").await.unwrap();
    assert_eq!(s.state, State::Failed);
    assert!(s.reason.as_deref().unwrap().contains("config broken"), "{s:?}");
}

#[tokio::test]
async fn foreign_listener_is_refused_and_left_alone() {
    let foreign = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = foreign.local_addr().unwrap().port();
    let f = fixture(port, &[], Duration::from_secs(5));
    let s = f.sup.start("svc").await.unwrap();
    assert_eq!(s.state, State::Failed);
    let reason = s.reason.unwrap();
    assert!(reason.contains(&format!("port {port} is in use by pid {}", std::process::id())), "{reason}");
    // We were not killed and the socket still accepts.
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_ok());
}

#[tokio::test]
async fn stubborn_process_is_killed_after_the_timeout() {
    let port = free_port();
    let f = fixture(port, &["--ignore-term"], Duration::from_millis(500));
    let pid = f.sup.start("svc").await.unwrap().pid.unwrap();
    let t = std::time::Instant::now();
    let s = f.sup.stop("svc").await.unwrap();
    assert!(t.elapsed() >= Duration::from_millis(500));
    assert_eq!(s.state, State::Stopped);
    assert!(s.reason.unwrap().contains("killed"));
    assert!(!f.platform.is_alive(pid));
}

#[tokio::test]
async fn never_ready_is_killed_and_failed() {
    let port = free_port();
    let f = fixture(port, &["--no-listen"], Duration::from_secs(5));
    let s = f.sup.start("svc").await.unwrap();
    assert_eq!(s.state, State::Failed);
    assert!(s.reason.unwrap().contains("did not accept connections"));
    assert!(!f.pid_file.exists());
}

#[tokio::test]
async fn leftover_of_our_binary_is_stopped_but_a_stranger_is_not() {
    // Our own leftover (same image as the manifest's program) holding the port.
    let port = free_port();
    let f = fixture(port, &[], Duration::from_secs(2));
    let mut leftover = std::process::Command::new(testsvc()).arg(port.to_string()).spawn().unwrap();
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // As the daemon that started it wrote it: pid and creation time.
    envkit_core::base::pid_file::write(&*f.platform, &f.pid_file, leftover.id()).unwrap();
    let s = f.sup.start("svc").await.unwrap();
    assert_eq!(s.state, State::Running, "{s:?}");
    assert_ne!(s.pid, Some(leftover.id()));
    let _ = leftover.wait();
    f.sup.stop("svc").await.unwrap();

    // A pid file pointing at someone else's program: untouched.
    let port2 = free_port();
    let f2 = fixture(port2, &[], Duration::from_secs(2));
    let mut stranger = std::process::Command::new("sleep").arg("30").spawn().unwrap();
    std::fs::write(&f2.pid_file, stranger.id().to_string()).unwrap();
    assert_eq!(f2.sup.start("svc").await.unwrap().state, State::Running);
    assert!(f2.platform.is_alive(stranger.id()), "a recycled pid must never be signalled");
    f2.sup.stop("svc").await.unwrap();
    stranger.kill().unwrap();
    let _ = stranger.wait();

    // The same image as the service's, holding nothing of ours (a dev server's image
    // is /bin/sh, the same as the user's own shell): a pid file without a creation time (an
    // earlier build's), or with another one (the pid was handed out again), proves nothing.
    let other = free_port();
    let mut same_image = std::process::Command::new(testsvc()).arg(other.to_string()).spawn().unwrap();
    let born = (0..100).find_map(|_| {
        std::thread::sleep(Duration::from_millis(10));
        f2.platform.process_started(same_image.id())
    });
    for stale in [same_image.id().to_string(), format!("{} {}", same_image.id(), born.unwrap() + 1)] {
        std::fs::write(&f2.pid_file, stale).unwrap();
        assert_eq!(f2.sup.start("svc").await.unwrap().state, State::Running);
        assert!(f2.platform.is_alive(same_image.id()), "a recycled pid with our image must never be signalled");
        f2.sup.stop("svc").await.unwrap();
    }
    same_image.kill().unwrap();
    let _ = same_image.wait();
}

#[tokio::test]
async fn units_added_at_runtime_start_and_are_removed_stopped() {
    let port = free_port();
    let f = fixture(free_port(), &[], Duration::from_secs(2));
    let dir = tempfile::tempdir().unwrap();
    let spec = LaunchSpec {
        web_lan_access: None,
        id: "dev".into(),
        program: testsvc(),
        args: vec![port.to_string()],
        env: BTreeMap::new(),
        ready_port: port,
        ports: vec![port],
        stop_signal: Signal::Term,
        stop_timeout: Duration::from_secs(2),
        log_file: dir.path().join("dev.log"),
        pid_file: dir.path().join("dev.pid"),
        cwd: Some(dir.path().to_path_buf()),
        signal_args: Default::default(),
            restricted: false,
            ready_postgres: false,
            ready_wait: Default::default(),
            restart: Default::default(),
    };
    let prepare: Prepare = Arc::new(move || Ok(spec.clone()));
    assert!(f.sup.add("dev", prepare.clone()));
    assert!(!f.sup.add("dev", prepare), "a second add keeps the first unit");
    let s = f.sup.start("dev").await.unwrap();
    assert_eq!(s.state, State::Running);
    let pid = s.pid.unwrap();
    assert_eq!(std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap(), dir.path().canonicalize().unwrap());
    f.sup.remove("dev").await.unwrap();
    assert!(f.sup.status("dev").is_none());
    assert!(!f.platform.is_alive(pid), "removing a unit stops its process");
    assert!(f.sup.start("dev").await.is_err());
}
