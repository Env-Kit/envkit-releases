//! The Site detail page's own ops through the real daemon: envkit.json (plan, export, open,
//! tasks with streamed output and cancel), the detail fields the site list lacks, Laravel dev,
//! FrankenPHP worker settings, a picked log file, the AI answers on a fake agent CLI, and the
//! Share card's local state. No real agent, broker, Cloudflare or cloudflared is ever reached.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;

use serde_json::{json, Value};

fn base(tmp: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let (data, home) = (tmp.join("data"), tmp.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    (data, home)
}

/// A recorder for ENVKIT_EDITOR_OPENER: appends its arguments to `<home>/opened.txt`.
fn opener(home: &Path) -> std::path::PathBuf {
    if cfg!(windows) {
        let f = home.join("opener.cmd");
        std::fs::write(&f, format!("@echo %* >> \"{}\"\r\n", home.join("opened.txt").display())).unwrap();
        f
    } else {
        let f = home.join("opener.sh");
        std::fs::write(&f, format!("#!/bin/sh\necho \"$*\" >> '{}'\n", home.join("opened.txt").display())).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        f
    }
}

/// envkit-releases#278: PHP worked in the site's Terminal, but in VS Code's terminal it was
/// "php.exe : The term 'php.exe' is not recognized as the name of a cmdlet, function, script file,
/// or operable program." An editor opened from EnvKit got the PATH the daemon had started with,
/// so a folder ticked in Tools → Environment (PATH) after that was missing from it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_in_editor_hands_over_the_ticked_path_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = base(tmp.path());
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 1;").unwrap();
    std::fs::create_dir_all(data.join("bin")).unwrap(); // the PHP launchers' folder (php:shims)
    let open = opener(&home);
    let seen = home.join("path.txt");
    // Written aside, then moved, so the test never reads half a line.
    let script = if cfg!(windows) {
        format!("@echo off\r\n(echo \"%PATH%\")> \"{0}.tmp\"\r\nmove /y \"{0}.tmp\" \"{0}\" >nul\r\n", seen.display())
    } else {
        format!("#!/bin/sh\nprintf '\"%s\"\\n' \"$PATH\" > '{0}.tmp' && mv '{0}.tmp' '{0}'\n", seen.display())
    };
    std::fs::write(&open, script).unwrap();
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_EDITOR_OPENER", &open)]).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();
    let shims = data.join("bin").display().to_string();
    let mut paths = vec![];
    for ticked in [json!([]), json!(["php:shims"])] {
        c.call("settings.save", json!({ "patch": { "general": { "path_env_selected": ticked } } })).await.unwrap();
        c.call("sites.openEditor", json!({ "name": "shop" })).await.unwrap();
        for _ in 0..200 {
            if seen.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        paths.push(std::fs::read_to_string(&seen).unwrap().trim().trim_matches('"').to_string());
        std::fs::remove_file(&seen).unwrap();
    }
    assert!(!paths[0].contains(&shims), "nothing ticked: {}", paths[0]);
    assert!(paths[1].starts_with(&shims), "ticked: {}", paths[1]);
    assert!(paths[1].ends_with(&paths[0]), "the rest is kept: {}", paths[1]);
}

/// envkit-releases#279: Node.js installed while EnvKit was running. The registry's Path had it, the
/// daemon's own PATH (from its start) didn't, and Run on `dev` ended with "'npm' is not recognized
/// as an internal or external command,\noperable program or batch file."
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_runs_on_the_node_installed_after_the_daemon_started() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = base(tmp.path());
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 1;").unwrap();
    std::fs::write(root.join("package.json"), r#"{"scripts":{"build":"vite build","dev":"vite"}}"#).unwrap();
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let none = home.join("no-nvm");
    let (_d, c) = common::spawn_env(&data, &home, &[("PATH", &system), ("NVM_HOME", &none), ("NVM_SYMLINK", &none)]).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();
    let run = json!({ "name": "shop", "script": "dev" });

    // No Node anywhere: said before anything runs.
    let e = c.call("sites.startScriptRun", run.clone()).await.unwrap_err();
    assert_eq!(e.message, "No Node.js runtime found. Install one in Services → Node.js first.");

    // Its installer adds the folder to the system Path (here ENVKIT_PATH_TARGET's stand-in).
    let node = home.join("Program Files").join("nodejs");
    std::fs::create_dir_all(&node).unwrap();
    std::fs::write(node.join("node.exe"), "").unwrap();
    std::fs::write(node.join("npm.cmd"), "@echo fake npm %*\r\n").unwrap();
    let target = home.join("path-target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("machine.path"), format!("{};{}\\", system.display(), node.display())).unwrap();

    c.call("sites.startScriptRun", run.clone()).await.unwrap();
    let mut out = Value::Null;
    for _ in 0..300 {
        out = c.call("sites.scriptRunOutput", run.clone()).await.unwrap();
        if out["info"]["state"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let text = out["text"].as_str().unwrap();
    assert!(!text.contains("'npm' is not recognized as an internal or external command,\noperable program or batch file."), "{out}");
    assert!(out["info"]["state"] == "exited" && text.contains("fake npm run dev"), "{out}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_config_tasks_stream_and_cancel() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = base(tmp.path());
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::write(root.join("public").join("index.php"), "<?php echo 1;").unwrap();
    let open = opener(&home);
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_EDITOR_OPENER", &open)]).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();

    // No envkit.json yet: open refuses, export writes one, a second export needs overwrite.
    let e = c.call("projectConfig.openFile", json!({ "name": "shop" })).await.unwrap_err();
    assert_eq!(e.message, "envkit.json is missing from this project.");
    let x = c.call("projectConfig.export", json!({ "name": "shop" })).await.unwrap();
    assert_eq!(Path::new(x["path"].as_str().unwrap()), root.join("envkit.json"), "{x}");
    let e = c.call("projectConfig.export", json!({ "name": "shop" })).await.unwrap_err();
    assert!(e.message.contains("already exists"), "{}", e.message);
    c.call("projectConfig.export", json!({ "name": "shop", "overwrite": true })).await.unwrap();
    // The project folder is gone: said, and not made again with only envkit.json in it.
    let away = home.join("Sites").join("shop-away");
    std::fs::rename(&root, &away).unwrap();
    let e = c.call("projectConfig.export", json!({ "name": "shop" })).await.unwrap_err();
    assert!(e.message.starts_with("The project folder is missing"), "{}", e.message);
    assert!(!root.exists());
    std::fs::rename(&away, &root).unwrap();
    let plan = c.call("projectConfig.plan", json!({ "name": "shop" })).await.unwrap();
    assert_eq!(plan["present"], true, "{plan}");
    let applied = c.call("projectConfig.apply", json!({ "name": "shop" })).await.unwrap();
    assert!(applied.get("sites").is_none() && applied["errors"].is_array(), "{applied}");
    c.call("projectConfig.openFile", json!({ "name": "shop" })).await.unwrap();
    common::until("the editor opener ran", || std::fs::read_to_string(home.join("opened.txt")).is_ok_and(|t| t.contains("envkit.json"))).await;

    // Tasks: the output streams as progress events of this op (opId), before the answer.
    let (echo, sleep) = if cfg!(windows) { ("echo one& echo two", "ping -n 30 127.0.0.1 >NUL") } else { ("echo one; echo two", "sleep 30") };
    let mut cfg: Value = serde_json::from_str(&std::fs::read_to_string(root.join("envkit.json")).unwrap()).unwrap();
    cfg["schema"] = json!(3);
    cfg["tasks"] = json!({ "hello": [echo], "slow": [sleep] });
    std::fs::write(root.join("envkit.json"), cfg.to_string()).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4096);
    let ev = std::sync::Arc::new(envkitd::client::Client::connect(&envkit_core::DataDir::new(&data).socket(), Some(tx)).await.unwrap());
    ev.subscribe().await.unwrap();
    let r = ev.call("projectConfig.runTask", json!({ "name": "shop", "task": "hello", "commands": [echo], "opId": "task-1" })).await.unwrap();
    assert_eq!((r["ok"].clone(), r["cancelled"].clone()), (json!(true), json!(false)), "{r}");
    let mut live = String::new();
    while let Ok(e) = rx.try_recv() {
        if e["type"] == "progress" && e["data"]["opId"] == "task-1" {
            assert_eq!(e["data"]["op"], "projectConfig.runTask", "{e}");
            live.push_str(e["data"]["message"].as_str().unwrap());
        }
    }
    assert!(live.contains("one") && live.contains("two"), "{live:?}");
    // Commands other than the ones the user saw are refused.
    let e = c.call("projectConfig.runTask", json!({ "name": "shop", "task": "hello", "commands": ["rm -rf /"] })).await.unwrap_err();
    assert!(e.message.contains("changed since its commands were shown"), "{}", e.message);
    // Cancel: false while nothing runs, true for a running task, which then ends cancelled.
    assert_eq!(c.call("projectConfig.cancelTask", json!({ "name": "shop", "task": "slow" })).await.unwrap(), json!(false));
    let run = tokio::spawn({
        let ev = ev.clone();
        async move { ev.call("projectConfig.runTask", json!({ "name": "shop", "task": "slow", "commands": [sleep] })).await }
    });
    let mut cancelled = false;
    for _ in 0..100 {
        if c.call("projectConfig.cancelTask", json!({ "name": "shop", "task": "slow" })).await.unwrap() == json!(true) {
            cancelled = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(cancelled);
    let r = tokio::time::timeout(std::time::Duration::from_secs(20), run).await.unwrap().unwrap().unwrap();
    assert_eq!((r["ok"].clone(), r["cancelled"].clone()), (json!(false), json!(true)), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detail_fields_worker_mode_laravel_dev_and_log_picks() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = base(tmp.path());
    let php = home.join("Sites").join("plain");
    std::fs::create_dir_all(php.join("public")).unwrap();
    std::fs::write(php.join("public").join("index.php"), "<?php echo 1;").unwrap();
    std::fs::create_dir_all(php.join("storage")).unwrap();
    std::fs::write(php.join("storage").join("app.log"), "x\n").unwrap();
    std::fs::write(php.join("notes.md"), "x\n").unwrap();
    let lara = home.join("Sites").join("lara");
    std::fs::create_dir_all(lara.join("storage").join("logs")).unwrap();
    std::fs::write(lara.join("artisan"), "<?php\n").unwrap();
    std::fs::write(lara.join("composer.json"), r#"{"require":{"laravel/framework":"^12.0"}}"#).unwrap();
    std::fs::write(lara.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
    std::fs::write(lara.join(".env"), "APP_NAME=lara\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "plain", "root": php })).await.unwrap();
    c.call("sites.add", json!({ "name": "lara", "root": lara })).await.unwrap();

    let d = c.call("sites.detailExtra", json!({ "name": "plain" })).await.unwrap();
    assert_eq!((d["hasArtisan"].clone(), d["envPath"].clone(), d["frankenphpActive"].clone(), d["frankenphpWorker"].clone()), (json!(false), Value::Null, json!(false), Value::Null), "{d}");
    assert_eq!(d["liveReloadAvailable"], true, "{d}");
    let d = c.call("sites.detailExtra", json!({ "name": "lara" })).await.unwrap();
    assert_eq!(d["hasArtisan"], true, "{d}");
    assert_eq!(Path::new(d["envPath"].as_str().unwrap()), lara.join(".env"), "{d}");
    assert!(d["workersStatus"]["scheduler"].is_object(), "{d}");
    assert!(c.call("sites.detailExtra", json!({ "name": "nope" })).await.is_err());

    // FrankenPHP worker mode is saved whatever the web server is; null clears num.
    c.call("sites.setFrankenphpWorker", json!({ "name": "plain", "enabled": true, "num": 4 })).await.unwrap();
    let w = c.call("sites.detailExtra", json!({ "name": "plain" })).await.unwrap()["frankenphpWorker"].clone();
    assert_eq!((w["enabled"].clone(), w["num"].clone()), (json!(true), json!(4)), "{w}");
    assert_eq!(c.call("sites.detailExtra", json!({ "name": "plain" })).await.unwrap()["frankenphpWorkerActive"], false);
    c.call("sites.setFrankenphpWorker", json!({ "name": "plain", "num": null })).await.unwrap();
    let w = c.call("sites.detailExtra", json!({ "name": "plain" })).await.unwrap()["frankenphpWorker"].clone();
    assert!(w["num"].is_null() && w["enabled"] == true, "{w}");
    let e = c.call("sites.setFrankenphpWorker", json!({ "name": "plain", "enabled": true, "file": "../outside.php" })).await.unwrap_err();
    assert!(!e.message.is_empty());

    // Laravel dev: off, then on writes a queue:listen worker and the dev-script process, then off.
    let e = c.call("sites.laravelDev", json!({ "name": "plain" })).await.unwrap_err();
    assert_eq!(e.message, "Laravel dev is only available for Laravel sites");
    let s = c.call("sites.laravelDev", json!({ "name": "lara" })).await.unwrap();
    assert_eq!((s["queue"].clone(), s["vite"].clone()), (json!("off"), json!("off")), "{s}");
    let on = c.call("sites.setLaravelDev", json!({ "name": "lara", "enabled": true })).await.unwrap();
    assert_eq!((on["state"]["queue"].clone(), on["state"]["vite"].clone()), (json!("on"), json!("on")), "{on}");
    let off = c.call("sites.setLaravelDev", json!({ "name": "lara", "enabled": false })).await.unwrap();
    assert_eq!((off["state"]["queue"].clone(), off["state"]["vite"].clone()), (json!("off"), json!("off")), "{off}");

    // A picked log file: relative inside the project; outside it, or not log-like, refused.
    let rel = c.call("sites.logPathFromFile", json!({ "name": "plain", "path": php.join("storage").join("app.log") })).await.unwrap();
    assert_eq!(rel, json!("storage/app.log"));
    let e = c.call("sites.logPathFromFile", json!({ "name": "plain", "path": lara.join("artisan") })).await.unwrap_err();
    assert!(e.message.starts_with("Pick a file inside the project folder"), "{}", e.message);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(lara.join("artisan"), php.join("link.log")).unwrap();
        let e = c.call("sites.logPathFromFile", json!({ "name": "plain", "path": php.join("link.log") })).await.unwrap_err();
        assert!(e.message.starts_with("Pick a file inside the project folder"), "{}", e.message);
    }
}

/// A fake Claude Code: records its arguments and stdin, answers like `--output-format stream-json`.
#[cfg(unix)]
fn fake_claude(dir: &Path, answer: &str, fail: bool) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir).unwrap();
    let line = if fail { json!({ "type": "result", "is_error": true, "result": "API overloaded" }) } else { json!({ "type": "result", "result": answer }) };
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{d}/argv.txt'\ncat > '{d}/stdin.txt'\necho '{{\"type\":\"system\"}}'\nprintf '%s\\n' '{line}'\n",
        d = dir.display(),
        line = line.to_string().replace('\'', "'\\''")
    );
    std::fs::write(dir.join("claude"), script).unwrap();
    std::fs::set_permissions(dir.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ai_answers_run_the_connected_agent_without_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = base(tmp.path());
    let root = home.join("Sites").join("blog");
    std::fs::create_dir_all(&root).unwrap();
    let agents = home.join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_AGENT_PATH", &agents)]).await;
    c.call("sites.add", json!({ "name": "blog", "root": root })).await.unwrap();

    // No agent in the (seam) folder: the AI page's message, verbatim.
    let e = c.call("sites.explainLogs", json!({ "name": "blog", "source": "laravel.log", "lines": "boom" })).await.unwrap_err();
    assert_eq!(e.message, "No AI agent is connected. Install Claude Code, Codex or OpenCode, then pick it on the AI page (AI → Connect).");
    let e = c.call("sites.explainLogs", json!({ "name": "blog", "source": "x", "lines": "  " })).await.unwrap_err();
    assert_eq!(e.message, "There are no log lines to explain.");

    fake_claude(&agents, "```\nThe database is down.\n```", false);
    let r = c.call("sites.explainLogs", json!({ "name": "blog", "source": "laravel.log", "lines": "SQLSTATE[HY000] [2002] Connection refused" })).await.unwrap();
    assert_eq!(r, json!({ "agent": "Claude Code", "text": "The database is down." }));
    let argv: Vec<String> = std::fs::read_to_string(agents.join("argv.txt")).unwrap().lines().map(str::to_string).collect();
    let tools = argv.iter().position(|a| a == "--tools").unwrap();
    assert_eq!(argv[tools + 1], "", "{argv:?}");
    for flag in ["-p", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"] {
        assert!(argv.iter().any(|a| a == flag), "{flag} missing: {argv:?}");
    }
    let stdin = std::fs::read_to_string(agents.join("stdin.txt")).unwrap();
    assert!(stdin.contains("<log-lines>\nSQLSTATE[HY000] [2002] Connection refused\n</log-lines>") && stdin.contains("of their site \"blog\""), "{stdin}");

    // The model picked on the AI page for this agent goes along.
    std::fs::create_dir_all(data.join("ai-ops")).unwrap();
    std::fs::write(data.join("ai-ops").join("settings.json"), r#"{"agent":"claudeCode","models":{"claudeCode":"sonnet"}}"#).unwrap();

    // Commit message: not a repository, then the staged diff of one.
    let e = c.call("sites.generateCommitMessage", json!({ "name": "blog" })).await.unwrap_err();
    assert_eq!(e.message, "This project is not a Git repository.");
    let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&root).status().unwrap().success(), "{args:?}");
    git(&["init", "-q"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "--allow-empty", "-m", "init"]);
    std::fs::write(root.join("index.php"), "<?php echo 'hi';\n").unwrap();
    git(&["add", "index.php"]);
    fake_claude(&agents, "Here is the commit message: Add index.php greeting", false);
    let msg = c.call("sites.generateCommitMessage", json!({ "name": "blog" })).await.unwrap();
    assert_eq!(msg, json!("Add index.php greeting"));
    let argv = std::fs::read_to_string(agents.join("argv.txt")).unwrap();
    assert!(argv.contains("--model\nsonnet"), "{argv}");
    let stdin = std::fs::read_to_string(agents.join("stdin.txt")).unwrap();
    assert!(stdin.contains("<diff>\ndiff --git a/index.php b/index.php") && stdin.contains("Output ONLY the commit message."), "{stdin}");
    // An empty answer falls back to the files the diff names.
    fake_claude(&agents, "", false);
    assert_eq!(c.call("sites.generateCommitMessage", json!({ "name": "blog" })).await.unwrap(), json!("Update index.php"));
    // A failing agent is named with its reason.
    fake_claude(&agents, "", true);
    let e = c.call("sites.generateCommitMessage", json!({ "name": "blog" })).await.unwrap_err();
    assert_eq!(e.message, "Claude Code could not answer: API overloaded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_card_reads_are_local() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = base(tmp.path());
    let root = home.join("Sites").join("blog");
    std::fs::create_dir_all(&root).unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "blog", "root": root })).await.unwrap();
    assert_eq!(c.call("share.state", json!({})).await.unwrap(), json!([]));
    assert_eq!(c.call("share.getAuth", json!({ "name": "blog" })).await.unwrap(), Value::Null);
    // A password Electron saved for the share (sites.json share_auth) is read back.
    let file = data.join("sites.json");
    let mut sites: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    sites.as_array_mut().unwrap().iter_mut().find(|s| s["name"] == "blog").unwrap()["share_auth"] = json!({ "user": "guest", "password": "s3cret" });
    std::fs::write(&file, sites.to_string()).unwrap();
    assert_eq!(c.call("share.getAuth", json!({ "name": "blog" })).await.unwrap(), json!({ "user": "guest", "password": "s3cret" }));
}
