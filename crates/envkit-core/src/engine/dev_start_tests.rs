//! A dev server that takes minutes to answer, or never does, holds up nothing but itself: other
//! saves go on, and a stop or a newer save of its own site ends its start.

use std::time::Duration;

use super::*;
use crate::services::supervisor::fake;

const SOON: Duration = Duration::from_secs(20);

/// An engine with the Node site `app` and a second site.
fn engine(tmp: &Path) -> Arc<Engine> {
    let e = crate::test_engine::engine(tmp);
    let sites: Vec<Site> = [("app", "node"), ("other", "generic")]
        .into_iter()
        .map(|(name, framework)| {
            let root = tmp.join("projects").join(name);
            std::fs::create_dir_all(&root).unwrap();
            Site { name: name.into(), root, framework: Some(framework.into()), ..Default::default() }
        })
        .collect();
    e.config
        .update(|c| {
            c.sites = sites.clone();
            Ok(())
        })
        .unwrap();
    e
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Runs and never listens.
fn never_ready() -> &'static str {
    if cfg!(windows) { "ping -n 120 127.0.0.1 >nul" } else { "exec sleep 120" }
}

/// Listens on `port` at once.
fn ready(port: u16) -> String {
    let exe = crate::base::process::shell_word(&std::env::current_exe().unwrap());
    format!("{exe} {}", fake::args(&format!("slow:{port}:0")).join(" "))
}

fn state(e: &Engine) -> Option<State> {
    e.supervisor.status("site-app").map(|s| s.state)
}

/// The process of a start under way.
async fn starting(e: &Engine) -> u32 {
    let end = std::time::Instant::now() + SOON;
    loop {
        if let Some(pid) = e.supervisor.status("site-app").filter(|s| s.state == State::Starting).and_then(|s| s.pid) {
            return pid;
        }
        assert!(std::time::Instant::now() < end, "the dev server's start never began");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn gone(e: &Engine, pid: u32) -> bool {
    let end = std::time::Instant::now() + SOON;
    while e.platform.is_alive(pid) && std::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    !e.platform.is_alive(pid)
}

async fn save_now(e: Arc<Engine>, port: u16, command: String) -> Result<Value, String> {
    e.set_dev_server("app", Some(port), Some(&command)).await
}

/// Saves `app`'s dev server on a task of its own, as a window's request runs.
fn save(e: &Arc<Engine>, port: u16, command: String) -> tokio::task::JoinHandle<Result<Value, String>> {
    tokio::spawn(save_now(e.clone(), port, command))
}

/// Runs `work` on a task of its own, once it waits in line for the lock the test holds: what is
/// asked for after this comes behind it.
async fn in_line<T: Send + 'static>(work: impl std::future::Future<Output = T> + Send + 'static) -> tokio::task::JoinHandle<T> {
    let mut work = Box::pin(work);
    tokio::select! {
        biased;
        _ = &mut work => panic!("it did not wait for the lock"),
        _ = std::future::ready(()) => {}
    }
    tokio::spawn(work)
}

async fn in_time<T>(what: &str, work: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(SOON, work).await.unwrap_or_else(|_| panic!("{what} waited for the dev server"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_server_that_never_answers_holds_up_no_other_save_and_can_be_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(tmp.path());
    let start = save(&e, port(), never_ready().into());
    let pid = starting(&e).await;

    in_time("another site's save", e.set_site_enabled("other", false)).await.unwrap();
    assert!(!start.is_finished(), "still starting");

    let stopped = in_time("the stop", e.stop_dev_server("app")).await.unwrap();
    assert_eq!(stopped["state"], "stopped");
    let answer = in_time("the save", start).await.unwrap().unwrap();
    assert_eq!(answer["devServer"]["state"], "stopped", "never reported as started: {answer}");
    assert!(gone(&e, pid).await, "its process is left");
    assert!(e.config.get().sites[0].command.is_some(), "a stop turns nothing off");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_save_replaces_a_start_under_way() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(tmp.path());
    let first = save(&e, port(), never_ready().into());
    let pid = starting(&e).await;

    let new = port();
    let answer = in_time("the second save", e.set_dev_server("app", Some(new), Some(&ready(new)))).await.unwrap();
    assert_eq!(answer["devServer"]["state"], "running", "{answer}");
    let replaced = in_time("the first save", first).await.unwrap().unwrap();
    assert_eq!(replaced["devServer"]["state"], "stopped", "{replaced}");
    assert!(gone(&e, pid).await, "the first process is left");
    let now = e.supervisor.status("site-app").unwrap();
    assert_eq!((now.state, now.ports), (State::Running, vec![new]), "the older start changed nothing");

    // Restart while it starts: the same.
    let second = save(&e, port(), never_ready().into());
    let pid = starting(&e).await;
    let e2 = e.clone();
    let restart = tokio::spawn(async move { e2.restart_dev_server("app").await });
    assert_eq!(in_time("the save", second).await.unwrap().unwrap()["devServer"]["state"], "stopped");
    assert!(gone(&e, pid).await && starting(&e).await != pid);
    e.stop_dev_server("app").await.unwrap();
    assert_eq!(in_time("the restart", restart).await.unwrap().unwrap()["state"], "stopped");
}

/// Stop pressed after Save, before the save got as far as its start; and the dev server turned
/// off then. The later request wins.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_or_a_turn_off_after_a_save_wins_also_before_its_start() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(tmp.path());
    let busy = e.apply_lock.lock().await;
    let start = in_line(save_now(e.clone(), port(), never_ready().into())).await;
    let e2 = e.clone();
    let stop = in_line(async move { e2.stop_dev_server("app").await }).await;
    drop(busy);
    in_time("the stop", stop).await.unwrap().unwrap();
    assert_eq!(in_time("the save", start).await.unwrap().unwrap()["devServer"]["state"], "stopped");
    assert_eq!(state(&e), Some(State::Stopped));

    in_time("turning it off", e.set_dev_server("app", None, None)).await.unwrap();
    let busy = e.apply_lock.lock().await;
    let start = in_line(save_now(e.clone(), port(), never_ready().into())).await;
    let e2 = e.clone();
    let off = in_line(async move { e2.set_dev_server_patch("app", json!({ "enabled": false }).as_object().unwrap()).await }).await;
    drop(busy);
    in_time("the turn-off", off).await.unwrap().unwrap();
    in_time("the save", start).await.unwrap().unwrap();
    assert_eq!((e.config.get().sites[0].command.clone(), state(&e)), (None, None));
}

/// The site goes to sleep, is turned off, moves to another folder or is removed while its dev
/// server starts: the start ends, and nothing of it runs on.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_the_site_ends_a_start_under_way() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(tmp.path());
    let moved = tmp.path().join("projects").join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    for change in ["sleep", "turn off", "move", "remove"] {
        let start = save(&e, port(), never_ready().into());
        let pid = starting(&e).await;
        let e2 = e.clone();
        let (what, to) = (change, moved.clone());
        let done = tokio::spawn(async move {
            match what {
                "sleep" => e2.sleep_site("app").await.map(|_| ()),
                "turn off" => e2.set_site_enabled("app", false).await.map(|_| ()),
                "move" => e2.set_site_root("app", &to.to_string_lossy()).await.map(|_| ()),
                _ => e2.remove_site("app").await,
            }
        });
        let answer = in_time(change, start).await.unwrap().unwrap();
        assert_eq!(answer["devServer"]["state"], "stopped", "{change}: {answer}");
        assert!(gone(&e, pid).await, "{change}: its process is left");
        if change == "move" {
            // It starts again in the new folder, and that start holds up nothing either.
            starting(&e).await;
            in_time("another site's save", e.set_site_enabled("other", false)).await.unwrap();
            e.stop_dev_server("app").await.unwrap();
        }
        in_time(change, done).await.unwrap().unwrap();
        assert!(matches!(state(&e), None | Some(State::Stopped)), "{change}: {:?}", state(&e));
        match change {
            "sleep" => drop(e.config.update_site("app", |s| { s.asleep = false; Ok(()) }).unwrap()),
            "turn off" => drop(e.config.update_site("app", |s| { s.disabled = false; Ok(()) }).unwrap()),
            _ => {}
        }
    }
}

/// Waking a site and turning one on start its dev server too.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_and_a_turn_on_hold_up_no_other_save() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(tmp.path());
    let set = |asleep: bool, disabled: bool| {
        e.config
            .update_site("app", |s| {
                (s.proxy_port, s.command) = (Some(port()), Some(never_ready().into()));
                (s.asleep, s.disabled) = (asleep, disabled);
                Ok(())
            })
            .unwrap();
    };
    for wake in [true, false] {
        set(wake, !wake);
        let e2 = e.clone();
        let up = tokio::spawn(async move { if wake { e2.wake_site("app", None).await } else { e2.set_site_enabled("app", true).await } });
        let pid = starting(&e).await;
        in_time("another site's save", e.set_site_enabled("other", false)).await.unwrap();
        in_time("the stop", e.stop_dev_server("app")).await.unwrap();
        in_time("the wake", up).await.unwrap().unwrap();
        assert!(gone(&e, pid).await);
    }
}

/// A site's PHP that changed by itself restarts a Hyde preview from inside a save of any site.
#[tokio::test(flavor = "multi_thread")]
async fn a_hyde_preview_that_follows_its_php_is_not_waited_for() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(tmp.path());
    e.config
        .update_site("app", |s| {
            s.framework = Some("hyde".into());
            Ok(())
        })
        .unwrap();
    let (program, args) = crate::base::process::shell_program(never_ready());
    let (dir, port) = (tmp.path().to_path_buf(), port());
    e.supervisor.add(
        "site-app",
        Arc::new(move || {
            Ok(crate::settings::manifest::LaunchSpec {
                web_lan_access: None,
                id: "site-app".into(),
                program: program.clone(),
                args: args.clone(),
                env: Default::default(),
                ready_port: port,
                ports: vec![port],
                stop_signal: Signal::Kill,
                stop_timeout: Duration::from_secs(5),
                log_file: dir.join("app.log"),
                pid_file: dir.join("app.pid"),
                cwd: None,
                signal_args: Default::default(),
                restricted: false,
                ready_postgres: false,
                ready_wait: crate::settings::manifest::ReadyWait::DevServer,
                restart: Default::default(),
            })
        }),
    );
    let _first = e.supervisor.queue_start("site-app").await.unwrap();
    let pid = starting(&e).await;
    e.php_followers.guard().insert("app".into());
    in_time("a save", e.set_site_enabled("other", false)).await.unwrap();
    assert!(gone(&e, pid).await, "it started again");
    e.supervisor.remove("site-app").await.unwrap();
}

/// #431, for the dev server EnvKit keeps running: `public/hot` goes with the Vite that wrote it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_dev_server_leaves_no_hot_file() {
    let tmp = tempfile::tempdir().unwrap();
    let e = engine(tmp.path());
    let port = port();
    let answer = save_now(e.clone(), port, ready(port)).await.unwrap();
    assert_eq!(answer["devServer"]["state"], "running", "{answer}");
    let public = tmp.path().join("projects").join("app").join("public");
    std::fs::create_dir_all(&public).unwrap();
    std::fs::write(public.join("hot"), format!("http://127.0.0.1:{port}")).unwrap();
    let stopped = e.stop_dev_server("app").await.unwrap();
    assert_eq!(stopped["state"], "stopped");
    assert!(!public.join("hot").exists());
}
