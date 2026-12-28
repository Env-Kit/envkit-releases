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
    let started = e.wanted_processes(&site).into_iter().chain(e.wanted_reverb(&site)).chain(e.wanted_octane(&site));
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
    let (_, sig, _) = e.wanted_reverb(&shop(&e)).unwrap();
    set(&e, json!({}));
    assert_ne!(e.wanted_reverb(&shop(&e)).unwrap().1, sig, "a changed variable starts it again");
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
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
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
