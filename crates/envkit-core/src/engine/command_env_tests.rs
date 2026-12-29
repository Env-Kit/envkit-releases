//! A site's own variables (sites/command_env.rs) reach every command EnvKit starts for it, and
//! nothing else.

use std::collections::BTreeMap;

use super::site_php_tests::{engine_with, shop};
use super::*;

fn set(e: &Engine, env: Value) {
    let env: BTreeMap<String, String> = serde_json::from_value(env).unwrap();
    e.config
        .update_site("shop", |s| {
            s.env = env.clone();
            Ok(())
        })
        .unwrap();
}

/// What a real child started with `env` sees under `name`.
fn seen_by_a_child(env: &BTreeMap<String, String>, name: &str) -> String {
    let (program, args) = crate::base::process::shell_program(&if cfg!(windows) { format!("echo %{name}%") } else { format!("printenv {name}") });
    let mut cmd = crate::base::process::std_command(program);
    cmd.args(args).envs(env.iter().filter(|(k, _)| *k != "PATH"));
    String::from_utf8_lossy(&cmd.output().unwrap().stdout).trim().to_string()
}

/// The environment of each command EnvKit starts for `shop`.
fn environments(e: &Engine) -> Vec<(String, BTreeMap<String, String>)> {
    let site = shop(e);
    let mut out: Vec<(String, BTreeMap<String, String>)> = e.wanted_workers(&site).unwrap().into_iter().map(|(unit, _, spec)| (unit, spec.env)).collect();
    let started = e.wanted_processes(&site).into_iter().chain(e.wanted_reverb(&site).unwrap()).chain(e.wanted_octane(&site).unwrap());
    out.extend(started.map(|(unit, _, prepare)| (unit, prepare().unwrap().env)));
    out.push(("terminal".into(), e.site_terminal_context(&site, vec![]).1));
    out.push(("cron".into(), e.cron_env(Some(&site))));
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn every_command_of_a_site_gets_its_variables() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    std::fs::create_dir_all(shop(&e).root.join("vendor").join("laravel").join("octane")).unwrap();
    e.config
        .update_site("shop", |s| {
            s.octane = Some(json!({ "enabled": true, "port": 8010 }));
            Ok(())
        })
        .unwrap();
    let before = environments(&e);
    set(&e, json!({ "LARAVEL_ENV": ".env.local", "PATH": "/nowhere", "PHP_INI_SCAN_DIR": "/nowhere", "PHPRC": "/nowhere" }));
    let after = environments(&e);
    let names: Vec<&str> = after.iter().map(|(n, _)| n.as_str()).collect();
    let mut all = vec!["queue-shop-w1-0", "scheduler-shop", "process-shop-p1", "reverb-shop"];
    if !cfg!(windows) {
        all.push("octane-shop");
    }
    all.extend(["terminal", "cron"]);
    assert_eq!(names, all);
    for ((what, before), (_, after)) in before.into_iter().zip(after) {
        assert_eq!(seen_by_a_child(&after, "LARAVEL_ENV"), ".env.local", "{what}");
        // Nothing else changed: what EnvKit sets can't be broken, also by a sites.json edited by hand.
        let mut rest = after.clone();
        rest.remove("LARAVEL_ENV");
        if what != "cron" && what != "terminal" {
            assert_eq!(rest, before, "{what}");
        }
        assert!(!rest.values().any(|v| v == "/nowhere"), "{what}: {rest:?}");
    }
    let (_, sig, _) = e.wanted_reverb(&shop(&e)).unwrap().unwrap();
    set(&e, json!({}));
    assert_ne!(e.wanted_reverb(&shop(&e)).unwrap().unwrap().1, sig, "a changed variable starts it again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_server_gets_them_and_keeps_its_port() {
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    let root = tmp.path().join("projects").join("app");
    std::fs::create_dir_all(&root).unwrap();
    let site = Site { name: "app".into(), root, framework: Some("node".into()), command: Some("node server.js".into()), proxy_port: Some(5199), env: [("API_URL".to_string(), "x y".to_string()), ("PORT".to_string(), "1".to_string())].into(), ..Default::default() };
    e.config
        .update(|c| {
            c.sites = vec![site.clone()];
            Ok(())
        })
        .unwrap();
    let env = dev_server_prepare(e.config.clone(), e.data.clone(), None, "app".into())().unwrap().env;
    assert_eq!((env["API_URL"].as_str(), env["PORT"].as_str()), ("x y", "5199"));
}

/// The values can be secrets: they are in sites.json and nowhere a client, a file for others or
/// the web server's configuration shows them.
#[tokio::test(flavor = "multi_thread")]
async fn the_values_stay_out_of_lists_exports_and_web_requests() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    set(&e, json!({ "DEPLOY_NOTE": "s3cret-value" }));
    let site = shop(&e);
    assert!(std::fs::read_to_string(e.data.config_file().with_file_name("sites.json")).unwrap().contains("s3cret-value"), "stored");
    assert_eq!(e.site_command_env("shop").unwrap(), json!({ "DEPLOY_NOTE": "s3cret-value" }));
    apply_files(&e.config.get(), &e.data).unwrap();
    let mut texts = vec![
        ("sites.list", e.sites_json(&e.config.get()).to_string()),
        ("config", e.config_json().to_string()),
        ("settings export", crate::app::portable::export_site(&crate::settings::config::site_to_json(&site), "").to_string()),
    ];
    e.export_project_config("shop", true).unwrap();
    texts.push(("envkit.json", std::fs::read_to_string(site.root.join("envkit.json")).unwrap()));
    for (what, text) in texts {
        assert!(!text.contains("s3cret-value"), "{what}: {text}");
    }
    let mut dirs = vec![e.data.root().join("conf")];
    while let Some(dir) = dirs.pop() {
        for f in std::fs::read_dir(dir).unwrap().flatten().map(|f| f.path()) {
            if f.is_dir() {
                dirs.push(f);
            } else {
                assert!(!String::from_utf8_lossy(&std::fs::read(&f).unwrap()).contains("s3cret-value"), "{}", f.display());
            }
        }
    }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    until_within(30, what, f).await
}

async fn until_within(secs: u64, what: &str, f: impl Fn() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    while !f() {
        assert!(std::time::Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// A save starts what runs again, with the new value; a process's own variable wins; a program
/// that was stopped stays stopped.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_restarts_what_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    let root = tmp.path().join("projects").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    let command = |file: &str| if cfg!(windows) { format!("echo %EK_A%-%EK_B%> {file} & ping -n 120 127.0.0.1 >nul") } else { format!("echo $EK_A-$EK_B > {file}; exec sleep 120") };
    let site = Site { name: "shop".into(), root: root.clone(), framework: Some("generic".into()), ..Default::default() };
    e.config
        .update(|c| {
            c.sites = vec![site.clone()];
            Ok(())
        })
        .unwrap();
    let wrote = |file: &str| std::fs::read_to_string(root.join(file)).unwrap_or_default().trim().to_string();
    e.set_site_command_env("shop", &json!({ "EK_A": "one", "EK_B": "site" })).await.unwrap();
    let list = [json!({ "id": "a", "label": "A", "enabled": true, "command": command("a.txt"), "env": { "EK_B": "own" } }), json!({ "id": "b", "label": "B", "enabled": true, "command": command("b.txt") })];
    e.set_site_processes("shop", &list).await.unwrap();
    until("both processes", || wrote("a.txt") == "one-own" && wrote("b.txt") == "one-site").await;

    e.stop_site_process("shop", "b").await.unwrap();
    e.set_site_command_env("shop", &json!({ "EK_A": "two", "EK_B": "site" })).await.unwrap();
    until("the restarted process", || wrote("a.txt") == "two-own").await;
    assert_eq!(wrote("b.txt"), "one-site", "stopped by hand: stays stopped");
    let pid = || e.supervisor.status("process-shop-a").and_then(|s| s.pid);
    let running = pid();
    e.set_site_command_env("shop", &json!({ "EK_A": "two", "EK_B": "site" })).await.unwrap();
    assert_eq!(pid(), running, "nothing changed: nothing restarts");
    e.start_site_process("shop", "b").await.unwrap();
    until("the started process", || wrote("b.txt") == "two-site").await;

    let refused = e.set_site_command_env("shop", &json!({ "PATH": "x" })).await.unwrap_err();
    assert!(refused.starts_with("PATH is set by EnvKit"), "{refused}");
    assert_eq!(e.site_command_env("shop").unwrap(), json!({ "EK_A": "two", "EK_B": "site" }), "a refused save changes nothing");

    let _ = e.supervisor.stop_all().await;
    e.set_site_command_env("shop", &json!({ "EK_A": "three" })).await.unwrap();
    assert!(pid().is_none(), "a stopped stack stays stopped");
}

/// An engine with one plain site `shop`, and its folder.
fn plain_shop(tmp: &Path) -> (Arc<Engine>, PathBuf) {
    let e = crate::test_engine::engine(tmp);
    let root = tmp.join("projects").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    let site = Site { name: "shop".into(), root: root.clone(), framework: Some("generic".into()), ..Default::default() };
    e.config
        .update(|c| {
            c.sites = vec![site.clone()];
            Ok(())
        })
        .unwrap();
    (e, root)
}

/// Adds a line with EK_A to `file`, then stays.
fn notes_and_stays(file: &str) -> String {
    if cfg!(windows) { format!("echo %EK_A%>> {file}& ping -n 120 127.0.0.1 >nul") } else { format!("echo $EK_A >> {file}; exec sleep 120") }
}

/// Whether a process is over. One that ends within its first half second is "failed", whatever its
/// exit code; on a busy computer the same command can take longer and is then "stopped".
fn is_over(e: &Engine, id: &str) -> bool {
    e.supervisor.status(&format!("process-shop-{id}")).is_some_and(|s| matches!(s.state, State::Failed | State::Stopped))
}

fn lines(file: PathBuf) -> Vec<String> {
    std::fs::read_to_string(file).unwrap_or_default().lines().map(|l| l.trim().to_string()).collect()
}

/// A command that is meant to run once (`restart: never`) and has ended does not run again
/// because the variables were saved while another process runs. Its next start has them.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_does_not_run_an_ended_command_again() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, root) = plain_shop(tmp.path());
    // One that is over at once, which counts as a failed start, and one that was up for a moment.
    let quick = if cfg!(windows) { "echo %EK_A%>> quick.txt" } else { "echo $EK_A >> quick.txt" };
    let once = if cfg!(windows) { "echo %EK_A%>> once.txt& ping -n 3 127.0.0.1 >nul" } else { "echo $EK_A >> once.txt; sleep 2" };
    let list = [json!({ "id": "quick", "label": "Quick", "enabled": true, "command": quick, "restart": "never" }), json!({ "id": "once", "label": "Once", "enabled": true, "command": once, "restart": "never" }), json!({ "id": "b", "label": "B", "enabled": true, "command": notes_and_stays("b.txt") })];
    e.set_site_command_env("shop", &json!({ "EK_A": "one" })).await.unwrap();
    e.set_site_processes("shop", &list).await.unwrap();
    until("both", || lines(root.join("once.txt")) == ["one"] && lines(root.join("b.txt")) == ["one"]).await;
    until("the end of the first", || e.supervisor.status("process-shop-once").is_some_and(|s| s.state == State::Stopped)).await;
    until("the end of the quick one", || is_over(&e, "quick")).await;

    e.set_site_command_env("shop", &json!({ "EK_A": "two" })).await.unwrap();
    until("the one that runs", || lines(root.join("b.txt")) == ["one", "two"]).await;
    e.sync_workers("shop").await;
    assert_eq!(e.supervisor.status("process-shop-once").map(|s| s.state), Some(State::Stopped));
    assert_eq!((lines(root.join("once.txt")), lines(root.join("quick.txt"))), (vec!["one".to_string()], vec!["one".to_string()]));
    e.restart_site_process("shop", "once").await.ok();
    until("the next start", || lines(root.join("once.txt")) == ["one", "two"]).await;
    let _ = e.supervisor.stop_all().await;
}

/// A command that is started again only after an error, and ended at once because a variable was
/// missing, starts with the save that adds it. One that ended at once without an error is done.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_starts_a_command_that_failed_at_once() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, root) = plain_shop(tmp.path());
    let needs = if cfg!(windows) { format!("(if not defined EK_A exit 3)& {}", notes_and_stays("needs.txt")) } else { format!("[ -n \"$EK_A\" ] || exit 3; {}", notes_and_stays("needs.txt")) };
    let quick = if cfg!(windows) { "echo x>> quick.txt" } else { "echo x >> quick.txt" };
    let list = [json!({ "id": "needs", "label": "Needs", "enabled": true, "command": needs, "restart": "on-failure" }), json!({ "id": "quick", "label": "Quick", "enabled": true, "command": quick, "restart": "on-failure" })];
    e.set_site_processes("shop", &list).await.unwrap();
    let status = |id: &str| e.supervisor.status(&format!("process-shop-{id}")).map(|s| (s.state, s.last_exit));
    // Failed at once, or (a busy computer) after the tries it gets when it was up for a moment.
    until_within(180, "the command that fails", || status("needs") == Some((State::Failed, Some(3)))).await;
    until("the one that is done", || is_over(&e, "quick") && status("quick").is_some_and(|s| s.1 == Some(0))).await;

    e.set_site_command_env("shop", &json!({ "EK_A": "one" })).await.unwrap();
    until("the command that failed", || lines(root.join("needs.txt")) == ["one"]).await;
    assert_eq!(status("needs").map(|s| s.0), Some(State::Running));
    assert_eq!(lines(root.join("quick.txt")), ["x"], "it was done");
    let _ = e.supervisor.stop_all().await;
}

/// A changed command starts, also when variables are saved between the change and its own sync:
/// that save leaves the stopped command stopped, and the sync still sees that it changed.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_leaves_a_changed_command_to_its_own_sync() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, root) = plain_shop(tmp.path());
    let list = |command: String| vec![json!({ "id": "once", "label": "Once", "enabled": true, "command": command, "restart": "never" })];
    e.set_site_command_env("shop", &json!({ "EK_A": "one" })).await.unwrap();
    e.set_site_processes("shop", &list(if cfg!(windows) { "echo %EK_A%>> old.txt" } else { "echo $EK_A >> old.txt" }.into())).await.unwrap();
    // Over, not only its line written: a save starts what still runs, with the changed command.
    until("the end of the first command", || lines(root.join("old.txt")) == ["one"] && is_over(&e, "once")).await;

    // set_site_processes up to its sync.
    let next = list(notes_and_stays("new.txt"));
    e.config
        .update_site("shop", |s| {
            s.processes = next.clone();
            Ok(())
        })
        .unwrap();
    for value in ["two", "three"] {
        e.set_site_command_env("shop", &json!({ "EK_A": value })).await.unwrap();
        assert_eq!(e.supervisor.status("process-shop-once").map(|s| s.state), Some(State::Stopped), "the save itself starts nothing");
    }
    e.sync_workers("shop").await;
    until("the changed command", || lines(root.join("new.txt")) == ["three"]).await;
    let pid = || e.supervisor.status("process-shop-once").and_then(|s| s.pid);
    let running = pid();
    e.sync_workers("shop").await;
    assert_eq!((pid(), lines(root.join("old.txt"))), (running, vec!["one".to_string()]), "started once");
    let _ = e.supervisor.stop_all().await;
}

/// Saves that overlap, with each other or with another change of the site's processes, leave
/// everything on the variables that were saved last.
#[tokio::test(flavor = "multi_thread")]
async fn overlapping_saves_end_on_the_last_variables() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, root) = plain_shop(tmp.path());
    let list = |b: &str| [json!({ "id": "a", "label": "A", "enabled": true, "command": notes_and_stays("a.txt") }), json!({ "id": "b", "label": "B", "enabled": true, "command": notes_and_stays(b) })];
    e.set_site_command_env("shop", &json!({ "EK_A": "one" })).await.unwrap();
    e.set_site_processes("shop", &list("b.txt")).await.unwrap();
    let last = |file: &str| lines(root.join(file)).pop().unwrap_or_default();
    until("both", || last("a.txt") == "one" && last("b.txt") == "one").await;

    let (two, three) = (json!({ "EK_A": "two" }), json!({ "EK_A": "three" }));
    let (x, y) = tokio::join!(e.set_site_command_env("shop", &two), e.set_site_command_env("shop", &three));
    assert!(x.is_ok() && y.is_ok(), "{x:?} {y:?}");
    until("the last save", || last("a.txt") == "three" && last("b.txt") == "three").await;

    let (changed, four) = (list("c.txt"), json!({ "EK_A": "four" }));
    let (x, y) = tokio::join!(e.set_site_processes("shop", &changed), e.set_site_command_env("shop", &four));
    assert!(x.is_ok() && y.is_ok(), "{x:?} {y:?}");
    until("the save during a change of the processes", || last("a.txt") == "four" && last("c.txt") == "four").await;
    let _ = e.supervisor.stop_all().await;
}

/// The variables are saved, but a process whose folder is gone can't come back with them: the
/// answer names it, and the other one runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_says_what_did_not_come_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, root) = plain_shop(tmp.path());
    std::fs::create_dir_all(root.join("sub")).unwrap();
    let list = [json!({ "id": "a", "label": "Mails", "enabled": true, "cwd": "sub", "command": format!("cd ..&& {}", notes_and_stays("a.txt")) }), json!({ "id": "b", "label": "B", "enabled": true, "command": notes_and_stays("b.txt") })];
    e.set_site_command_env("shop", &json!({ "EK_A": "one" })).await.unwrap();
    e.set_site_processes("shop", &list).await.unwrap();
    until("both", || lines(root.join("a.txt")) == ["one"] && lines(root.join("b.txt")) == ["one"]).await;
    std::fs::remove_dir(root.join("sub")).unwrap();

    let said = e.set_site_command_env("shop", &json!({ "EK_A": "two" })).await.unwrap_err();
    assert!(said.starts_with("The variables are saved, but") && said.contains("The process \"Mails\" did not start: The working folder") && !said.contains("\"B\""), "{said}");
    assert_eq!(e.site_command_env("shop").unwrap(), json!({ "EK_A": "two" }));
    until("the other one", || lines(root.join("b.txt")) == ["one", "two"]).await;
    let _ = e.supervisor.stop_all().await;
}

/// The same for Reverb and Octane, which can't even be prepared without a PHP: also when the site
/// has no queue worker and no scheduler, whose missing PHP was all that was said.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_says_that_reverb_and_octane_have_no_php() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, root) = plain_shop(tmp.path());
    if e.php_cli(None).is_ok() {
        crate::test_tools::note("this system's own PHP is used");
        return;
    }
    for package in ["reverb", "octane"] {
        std::fs::create_dir_all(root.join("vendor").join("laravel").join(package)).unwrap();
    }
    std::fs::write(root.join("artisan"), "").unwrap();
    e.config
        .update_site("shop", |s| {
            s.framework = Some("laravel".into());
            s.reverb = Some(json!({ "enabled": true, "port": 8080 }));
            s.octane = Some(json!({ "enabled": true, "port": 8010 }));
            Ok(())
        })
        .unwrap();
    // Octane doesn't run on Windows.
    let units = if cfg!(windows) { vec!["reverb-shop"] } else { vec!["reverb-shop", "octane-shop"] };
    for unit in &units {
        e.supervisor.add(unit, Arc::new(|| Err("it needs EK_A".into())));
        assert_eq!(e.supervisor.start(unit).await.unwrap().state, State::Failed);
    }
    e.worker_units.lock().unwrap().insert("shop".into(), units.iter().map(|u| (u.to_string(), "{}".to_string())).collect());

    let said = e.set_site_command_env("shop", &json!({ "EK_A": "one" })).await.unwrap_err();
    assert_eq!((said.contains("Reverb did not start: "), said.contains("Octane did not start: ")), (true, !cfg!(windows)), "{said}");
    assert_eq!(e.site_command_env("shop").unwrap(), json!({ "EK_A": "one" }));
}

/// A Stop all while a save is on its way also stops the dev server for good: the save found it
/// still starting, its Stop in the queue, and queued a restart behind that.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_does_not_undo_a_stop_all() {
    let tmp = tempfile::tempdir().unwrap();
    let (e, _root) = plain_shop(tmp.path());
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = starts.clone();
    let began = move || starts.load(std::sync::atomic::Ordering::SeqCst);
    // A dev server whose start serves no Stop until `go` is dropped.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let prepare = move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // `block_in_place`: a machine with one core has one worker, and the test runs on it too.
        let _ = tokio::task::block_in_place(|| wait.lock().unwrap().recv_timeout(std::time::Duration::from_secs(120)));
        Err("no command here".to_string())
    };
    e.supervisor.add(&dev_unit("shop"), Arc::new(prepare));

    // The save waits for a sync of the site's processes.
    let lock = e.sync_lock("shop");
    let sync = lock.lock().await;
    let env = json!({ "EK_A": "one" });
    let mut save = Box::pin(e.set_site_command_env("shop", &env));
    tokio::select! {
        biased;
        _ = &mut save => panic!("the save did not wait"),
        _ = std::future::ready(()) => {}
    }
    let (sup, unit) = (e.supervisor.clone(), dev_unit("shop"));
    let start = tokio::spawn(async move { sup.start(&unit).await });
    until("the dev server's start", || began() == 1).await;
    let (sup, before) = (e.supervisor.clone(), e.supervisor.stop_alls());
    let stop = tokio::spawn(async move { sup.stop_all().await });
    until("the Stop all", || e.supervisor.stop_alls() > before).await;
    drop(sync);

    // The dev server is still starting when the save gets to it. The save ends without asking for
    // another start; one that asks waits for it, and is let go to be seen below.
    let saved = tokio::select! {
        saved = &mut save => Some(saved),
        _ = until("the save", || e.supervisor.starts(&dev_unit("shop")) > 1) => None,
    };
    drop(go);
    let saved = match saved {
        Some(saved) => saved,
        None => save.await,
    };
    assert_eq!(saved.unwrap(), env, "saved, and what the user stopped is no failure");
    assert_eq!(stop.await.unwrap(), Vec::<String>::new());
    start.await.unwrap().unwrap();
    assert_eq!((began(), e.supervisor.status(&dev_unit("shop")).map(|s| s.state)), (1, Some(State::Stopped)));
}

/// With a real PHP each of these runs a project's `artisan`, which notes what it was called with
/// and the variable it saw: ENVKIT_TEST_PHP=<php.exe> cargo test -p envkit-core --lib
/// command_env_tests -- --ignored
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_real_php_sees_them() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    let php = PathBuf::from(std::env::var("ENVKIT_TEST_PHP").expect("ENVKIT_TEST_PHP"));
    let into = e.php_cli(Some("8.5.1")).unwrap().0;
    for f in std::fs::read_dir(php.parent().unwrap()).unwrap().flatten().filter(|f| f.path().is_file()) {
        std::fs::copy(f.path(), into.with_file_name(f.file_name())).unwrap();
    }
    let root = shop(&e).root;
    let notes = root.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(root.join("artisan"), "<?php\n$a = $argv[1]; $t = getenv('LARAVEL_ENV') . '|' . getenv('PHP_INI_SCAN_DIR');\nfile_put_contents(__DIR__ . '/notes/' . str_replace(':', '_', $a), $t);\necho $t;\nif ($a === 'reverb:start') { $s = stream_socket_server('tcp://127.0.0.1:' . substr($argv[3], 7)); }\nif (in_array($a, ['queue:work', 'reverb:start'])) { sleep(60); }\n").unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    e.config
        .update_site("shop", |s| {
            s.reverb = Some(json!({ "enabled": true, "port": port }));
            s.processes = vec![json!({ "id": "p1", "label": "P", "enabled": true, "command": "php artisan app:process" })];
            Ok(())
        })
        .unwrap();
    e.set_site_command_env("shop", &json!({ "LARAVEL_ENV": ".env.local" })).await.unwrap();
    e.sync_workers("shop").await;
    let note = |n: &str| std::fs::read_to_string(notes.join(n)).unwrap_or_default();
    for n in ["queue_work", "schedule_run", "app_process", "reverb_start"] {
        until(n, || note(n) == ".env.local|").await;
    }
    assert_eq!(e.site_artisan("shop", vec!["about".into()]).await.unwrap(), ".env.local|");
    assert_eq!(e.site_tinker_eval("shop", "1").await.unwrap(), ".env.local|");
    let job = serde_json::from_value(json!({ "id": "j", "schedule": "* * * * *", "command": "php artisan app:cron", "site": "shop", "enabled": true })).unwrap();
    let ran = e.cron_run_job(job).await.unwrap();
    assert_eq!((ran["state"].as_str(), note("app_cron").as_str()), (Some("ok"), ".env.local|"), "{ran}");
    let _ = e.supervisor.stop_all().await;
}
