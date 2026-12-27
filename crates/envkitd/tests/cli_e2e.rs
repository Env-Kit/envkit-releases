//! `envkit`, the command line, against a real daemon on every OS: the commands that need no
//! installed service (sites, status, logs, sleep/wake, usage errors) with their exact output and
//! exit codes, the daemon started on demand, and the binary itself.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::Path;
use std::process::Command;

use envkit_core::DataDir;
use envkitd::cli::{self, BufIo, Confirm, Ctx};
use serde_json::json;

struct Cli {
    ctx: Ctx,
    io: BufIo,
}

impl Cli {
    fn new(data: &Path, cwd: &Path) -> Self {
        let io = BufIo::default();
        let ctx = Ctx { data: DataDir::new(data), cwd: cwd.to_path_buf(), io: Box::new(io.clone()), daemon_bin: Some(common::envkitd()), confirm: Confirm::NoTty };
        Self { ctx, io }
    }

    /// Runs one invocation; returns (exit code, stdout, stderr) and clears the capture.
    async fn run(&mut self, args: &[&str]) -> (i32, String, String) {
        let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let code = cli::run(&argv, &mut self.ctx).await;
        let out = (code, self.io.stdout(), self.io.stderr());
        self.io.stdout.lock().unwrap().clear();
        self.io.stderr.lock().unwrap().clear();
        out
    }
}

fn setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(home.join("Sites")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    (tmp, data, home)
}

const RUNNING: &str = " in EnvKit (the app owns the services)…\n";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_snapshot_that_was_not_taken_exits_1() {
    let (_tmp, data, home) = setup();
    let mut cli = Cli::new(&data, &home);
    // Refused before a daemon is asked (none runs here).
    for (args, says) in [
        (&["snapshot"][..], "error: missing required argument 'engine'\n"),
        (&["snapshot", "oracle"], "engine must be one of: mysql, postgres\n"),
        (&["snapshot", "mysql", "--keep", "0"], "--keep must be a whole number, 1 or more\n"),
        (&["snapshot", "mysql", "--keep", "all"], "--keep must be a whole number, 1 or more\n"),
        (&["snapshot", "mysql", "--instance", ""], "--instance must name a version, for example 8.4.3\n"),
    ] {
        let (code, out, err) = cli.run(args).await;
        assert_eq!((code, out.as_str(), err.as_str()), (1, "", says), "{args:?}");
    }
    let (_d, c) = common::spawn(&data, &home).await;
    for (args, says) in [(&["snapshot", "postgres"][..], "PostgreSQL is not installed in EnvKit.\n"), (&["snapshot", "mysql", "--instance", "8.4.3"], "MySQL 8.4.3 is not set up in EnvKit.\n")] {
        // A Linux distribution's PostgreSQL counts as installed.
        if args[1] == "postgres" && common::has_service(&c, "postgres").await {
            continue;
        }
        let (code, _, err) = cli.run(args).await;
        assert_eq!((code, err.as_str()), (1, says), "{args:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sites_status_init_and_logs() {
    let (_tmp, data, home) = setup();
    let (_d, _c) = common::spawn(&data, &home).await;
    let sites = home.join("Sites");
    std::fs::create_dir_all(sites.join("blog/public")).unwrap();
    std::fs::create_dir_all(sites.join("shop")).unwrap();
    let mut cli = Cli::new(&data, &sites);

    // No sites yet: the hint, exit 0.
    assert_eq!(cli.run(&["sites"]).await, (0, "No sites. Run: envkit sites-link <path> or envkit sites-new <name>\n".into(), String::new()));

    // sites-link resolves the path against the cwd, says the daemon is doing it, names the host.
    let (code, out, err) = cli.run(&["sites-link", "blog"]).await;
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert_eq!(out, format!("Linking {} in EnvKit (the app owns the services)…\nLinked: blog.test\n", sites.join("blog").display()));
    let (code, out, _) = cli.run(&["sites-link", "./shop/../shop", "-n", "store"]).await;
    assert_eq!(code, 0);
    assert!(out.ends_with("Linked: store.test\n"), "{out}");
    // A whole drive has no folder name to call the site by: refused for what it is.
    let drive = if cfg!(windows) { "C:\\" } else { "/" };
    let (code, _, err) = cli.run(&["sites-link", drive]).await;
    assert_eq!(code, 1);
    assert!(err.contains("is a whole drive"), "{err}");

    // sites: hostname, served folder, framework, tab separated.
    let (code, out, _) = cli.run(&["sites"]).await;
    assert_eq!(code, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(lines.iter().any(|l| l.starts_with("blog.test\t") && l.split('\t').count() == 3 && l.ends_with(']')), "{out}");
    assert!(lines.iter().any(|l| l.starts_with("store.test\t") && l.contains("shop")), "{out}");

    // status: the block Electron prints.
    let (code, out, _) = cli.run(&["status"]).await;
    assert_eq!(code, 0);
    let head: Vec<&str> = out.lines().take(6).collect();
    assert!(head[0].starts_with("Projects dir: "), "{out}");
    assert_eq!(head[1], "Web server: nginx");
    assert_eq!(head[2], "Sites:");
    assert!(head[3].starts_with("  blog.test → ") && head[4].starts_with("  store.test → "), "{out}");
    assert_eq!(head[5], "Services:");
    assert!(out.contains("\nBundled:\n"), "{out}");

    // init: creates the folders (already there), then the same status.
    let (code, out, _) = cli.run(&["init"]).await;
    assert_eq!(code, 0);
    assert!(out.starts_with(&format!("Initialized at {}\nConfig: {}\nProjects dir: ", data.display(), data.join("config.toml").display())), "{out}");

    // sites-remove keeps the files.
    let (code, out, _) = cli.run(&["sites-remove", "store"]).await;
    assert_eq!((code, out.as_str()), (0, format!("Removing site store{RUNNING}Removed site: store\n").as_str()));
    assert!(sites.join("shop").is_dir());
    // A site that isn't there is an error: the daemon's message on stderr, exit 1.
    let (code, out, err) = cli.run(&["sites-remove", "ghost"]).await;
    assert_eq!(code, 1);
    assert!(out.starts_with("Removing site ghost in EnvKit"), "{out}");
    assert!(err.contains("ghost"), "{err}");

    // Logs: list, tail (default and -n), search with its summary on stderr.
    let logs = data.join("logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("app.log"), (1..=80).map(|i| format!("line {i}\n")).collect::<String>() + "2026-11-07 10:00:00 ERROR boom\n").unwrap();
    let (code, out, _) = cli.run(&["logs", "list"]).await;
    assert_eq!(code, 0);
    assert!(out.lines().any(|l| l.starts_with("app.log\t")), "{out}");
    let (code, out, _) = cli.run(&["logs", "tail", "app.log"]).await;
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 50);
    assert!(out.ends_with("ERROR boom\n"));
    let (_, out, _) = cli.run(&["logs", "tail", "app.log", "-n", "2"]).await;
    assert_eq!(out, "line 80\n2026-11-07 10:00:00 ERROR boom\n");
    let (code, out, err) = cli.run(&["logs", "search", "boom", "app.log"]).await;
    assert_eq!(code, 0);
    assert!(out.starts_with("app.log:") && out.contains(" @") && out.contains("ERROR boom\n"), "{out}");
    assert!(err.starts_with("1 match(es) in ") && err.trim_end().ends_with(" bytes"), "{err}");
    let (_, out, err) = cli.run(&["logs", "search", "-c", "BOOM", "app.log"]).await;
    assert_eq!((out.as_str(), err.starts_with("0 match(es)")), ("", true));
    let (_, out, _) = cli.run(&["logs", "search", "-r", "-m", "1", "line (7|8)0", "app.log"]).await;
    assert!(out.contains("line 70") && !out.contains("line 80"), "{out}");
    let (code, _, err) = cli.run(&["logs", "tail", "nope.log"]).await;
    assert_eq!(code, 1);
    assert!(!err.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sleep_wake_and_service_commands_that_need_nothing_installed() {
    let (_tmp, data, home) = setup();
    let (_d, _c) = common::spawn(&data, &home).await;
    let root = home.join("Sites").join("blog");
    std::fs::create_dir_all(&root).unwrap();
    let mut cli = Cli::new(&data, &home);
    assert_eq!(cli.run(&["sites-link", root.to_str().unwrap()]).await.0, 0);

    assert_eq!(cli.run(&["sleep", "blog"]).await, (0, "blog is asleep.\n".into(), String::new()));
    assert_eq!(cli.run(&["wake", "blog"]).await, (0, "blog is awake.\n".into(), String::new()));
    cli.run(&["sleep", "blog"]).await;
    assert_eq!(cli.run(&["wake", "blog", "--for", "60"]).await, (0, "blog is awake for 60 minutes.\n".into(), String::new()));
    let (code, out, err) = cli.run(&["wake", "blog", "--for", "5"]).await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("60"), "{err}");
    let (code, out, err) = cli.run(&["sleep", "ghost"]).await;
    assert_eq!((code, out.as_str(), err.as_str()), (1, "", "Site not found: ghost\n"));

    // services / catalog-refresh list the catalog the same way.
    let (code, out, _) = cli.run(&["services"]).await;
    assert_eq!(code, 0);
    assert!(out.lines().any(|l| l.contains("(nginx): ") && (l.contains("not installed") || l.contains("installed "))), "{out}");
    assert_eq!(cli.run(&["catalog-refresh"]).await.1, out);

    // stop: the app line, then a line for each installed service (the Linux image has several),
    // every one stopped. With nothing installed there are no service lines at all.
    let (code, out, _) = cli.run(&["stop"]).await;
    assert_eq!(code, 0);
    let rest = out.strip_prefix(format!("Stopping all services{RUNNING}").as_str()).unwrap_or_else(|| panic!("{out}"));
    assert!(rest.is_empty() || rest.starts_with("Services:\n"), "{out}");
    assert!(rest.lines().skip(1).all(|l| l.starts_with("  ") && l.ends_with(": stopped")), "{out}");
    let (code, out, _) = cli.run(&["start", "nope"]).await;
    assert_eq!(code, 1);
    assert_eq!(out, format!("Starting nope{RUNNING}"));

    // Unknown service ids and versions are refused with Electron's message / the daemon's.
    let (code, out, err) = cli.run(&["install", "bogus", "1.0"]).await;
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("service must be one of: nginx, apache, caddy, frankenphp, php, mysql, postgres, nodejs,") && err.trim_end().ends_with("typesense, rustfs, silo, opensearch, rabbitmq, java, tomcat"), "{err}");
    assert_eq!(cli.run(&["activate", "bogus", "1"]).await.0, 1);
    assert_eq!(cli.run(&["uninstall", "bogus"]).await.0, 1);
    assert_eq!(cli.run(&["update", "bogus", "1"]).await.0, 1);
    let (code, _, err) = cli.run(&["install", "nginx", "0.0.1"]).await;
    assert_eq!(code, 1);
    assert!(err.contains("not offered"), "{err}");
    let (code, _, err) = cli.run(&["activate", "nginx", "0.0.1"]).await;
    assert_eq!(code, 1);
    assert!(!err.is_empty());

    // apply renders and reloads.
    let (code, out, _) = cli.run(&["apply"]).await;
    assert_eq!((code, out.as_str()), (0, format!("Applying configuration{RUNNING}Applied configuration.\n").as_str()));

    // Usage errors go through the same entry point.
    assert_eq!(cli.run(&["--version"]).await, (0, concat!(env!("CARGO_PKG_VERSION"), "\n").into(), String::new()));
    assert_eq!(cli.run(&["sites", "x"]).await.0, 1);
}

/// No daemon: the command starts one, detached, and goes through it. Nothing is left running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_is_started_when_none_runs() {
    let (_tmp, data, _home) = setup();
    let mut cli = Cli::new(&data, &data);
    let (code, out, err) = cli.run(&["sites"]).await;
    assert_eq!((code, out.as_str(), err.as_str()), (0, "No sites. Run: envkit sites-link <path> or envkit sites-new <name>\n", ""));
    let socket = DataDir::new(&data).socket();
    let client = envkitd::client::Client::connect(&socket, None).await.expect("the daemon the command started");
    // EnvKit itself is still closed, so a write command doesn't say it is asking it.
    let (code, out, _) = cli.run(&["sites-remove", "ghost"]).await;
    assert_eq!((code, out.contains("in EnvKit")), (1, false), "{out}");
    client.call("launch.autostart", json!({})).await.unwrap();
    // Now it is open.
    let (code, out, _) = cli.run(&["sites-remove", "ghost"]).await;
    assert_eq!(code, 1);
    assert!(out.starts_with("Removing site ghost in EnvKit"), "{out}");
    let _ = client.call("daemon.stop", json!({})).await;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while envkitd::client::Client::connect(&socket, None).await.is_ok() {
        assert!(std::time::Instant::now() < until, "daemon did not stop");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

/// `envkit status | findstr Web` in cmd with no engine running: the daemon the command starts
/// got a copy of the pipe (Windows hands every inheritable handle to a child) and outlives the
/// command, so findstr waited for ever.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_started_daemon_does_not_hold_the_pipe() {
    use std::os::windows::process::CommandExt;
    use std::time::{Duration, Instant};
    let (_tmp, data, home) = setup();
    common::auto_park_off(&data);
    let hosts = home.join("hosts");
    std::fs::write(&hosts, "127.0.0.1 localhost\r\n").unwrap();
    let out = std::fs::File::create(home.join("out.txt")).unwrap();
    let mut cmd = Command::new("cmd");
    cmd.raw_arg(format!("/d /s /c \"\"{}\" status | findstr Web\"", common::bin("envkit", env!("CARGO_BIN_EXE_envkit")).display()));
    cmd.env("ENVKIT_DATA_DIR", &data).env("ENVKIT_DAEMON_BIN", common::envkitd()).env("HOME", &home);
    // The daemon stays off the machine's own files and ports, as common::spawn's does.
    cmd.env("ENVKIT_PATH_TARGET", home.join("path-target")).env("ENVKIT_HOSTS_FILE", hosts).env("ENVKIT_ELECTRON_BASE", home.join("electron-base"));
    cmd.env("ENVKIT_MACHINE_REG_KEY", "").env("ENVKIT_LIVE_RELOAD_PORT", common::free_port().to_string());
    let mut child = cmd.stdin(std::process::Stdio::null()).stdout(out).current_dir(&home).spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(40);
    let mut ended = None;
    while ended.is_none() && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(100)).await;
        ended = child.try_wait().unwrap();
    }
    // The daemon is still up (it is what held the pipe); it goes before the verdict.
    let client = envkitd::client::Client::connect(&DataDir::new(&data).socket(), None).await.expect("the daemon the command started");
    let _ = client.call("daemon.stop", json!({})).await;
    let _ = child.wait();
    assert_eq!(ended.and_then(|s| s.code()), Some(0), "findstr never saw the end of the input");
    assert_eq!(std::fs::read_to_string(home.join("out.txt")).unwrap().trim(), "Web server: nginx");
}

/// The binary: exit codes and streams as a shell sees them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_envkit_binary() {
    let (_tmp, data, home) = setup();
    let (_d, _c) = common::spawn(&data, &home).await;
    let bin = common::bin("envkit", env!("CARGO_BIN_EXE_envkit"));
    let run = |args: &[&str]| {
        let o = Command::new(&bin).args(args).env("ENVKIT_DATA_DIR", &data).env("HOME", &home).env("ENVKIT_PATH_TARGET", home.join("path-target")).current_dir(&home).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).to_string(), String::from_utf8_lossy(&o.stderr).to_string())
    };
    assert_eq!(run(&["-V"]), (0, concat!(env!("CARGO_PKG_VERSION"), "\n").into(), String::new()));
    let (code, out, err) = run(&["--help"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.starts_with("Usage: envkit [options] [command]\n\nEnvKit — local dev environment manager\n"), "{out}");
    let (code, out, err) = run(&["bogus"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("error: unknown command 'bogus'"), "{err}");
    let (code, out, err) = run(&[]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.starts_with("Usage: envkit [options] [command]"), "{err}");
    assert_eq!(run(&["sites"]), (0, "No sites. Run: envkit sites-link <path> or envkit sites-new <name>\n".into(), String::new()));
    let (code, out, _) = run(&["status"]);
    assert_eq!(code, 0);
    assert!(out.contains("Web server: nginx\nSites:\n  (none)\nServices:\n"), "{out}");
    // The developer extras stay: any registry op as JSON.
    let (code, out, _) = run(&["call", "version"]);
    assert_eq!(code, 0);
    assert!(out.contains("\"platform\""), "{out}");
}

/// doctor: text and JSON, a site by name, `.` and a path, and the exit code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn doctor_command() {
    let (_tmp, data, home) = setup();
    let (_d, _c) = common::spawn(&data, &home).await;
    let blog = home.join("Sites").join("blog");
    std::fs::create_dir_all(blog.join("app")).unwrap();
    let mut cli = Cli::new(&data, &blog.join("app"));
    assert_eq!(cli.run(&["sites-link", blog.to_str().unwrap()]).await.0, 0);

    // The whole stack: header, a line per check, a blank line, the summary. Exit 1 only when a check failed.
    let (code, out, err) = cli.run(&["doctor"]).await;
    assert_eq!(err, "");
    assert!(out.starts_with("envkit doctor: whole stack (EnvKit is running)\n  "), "{out}");
    let summary = out.lines().last().unwrap();
    assert!(summary.contains(" ok, ") && summary.contains(" failed"), "{out}");
    assert_eq!(code, i32::from(!summary.contains(", 0 failed")), "{out}");

    // --json: Electron's key order, pretty printed with two spaces.
    let (_, json, _) = cli.run(&["doctor", "--json"]).await;
    assert!(json.starts_with("{\n  \"scope\": \"stack\",\n  \"app\": \"running\",\n  \"checks\": ["), "{json}");
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    let keys: Vec<&str> = report.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["scope", "app", "checks", "summary", "ok"]);
    let summary_keys: Vec<&str> = report["summary"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(summary_keys, ["ok", "warn", "fail", "skipped"]);

    // A site by name, and "." from inside its folder (cwd is blog/app).
    for arg in ["blog", ".", "../app"] {
        let (_, out, _) = cli.run(&["doctor", arg]).await;
        assert!(out.starts_with(&format!("envkit doctor: site blog ({}) (EnvKit is running)\n", blog.display())), "{arg}: {out}");
    }
    let (_, json, _) = cli.run(&["doctor", "blog", "--json"]).await;
    let keys: Vec<String> = serde_json::from_str::<serde_json::Value>(&json).unwrap().as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["scope", "site", "app", "checks", "summary", "ok"]);

    // An unknown site is a failed check (exit 1); a folder outside every site says so.
    let (code, out, _) = cli.run(&["doctor", "nosuch"]).await;
    assert_eq!(code, 1);
    assert!(out.contains("site.found") && out.contains("FAIL") && out.contains("No site named \"nosuch\""), "{out}");
    let outside = home.join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let (code, out, _) = cli.run(&["doctor", outside.to_str().unwrap()]).await;
    assert_eq!(code, 1);
    assert!(out.starts_with("envkit doctor: site (EnvKit is running)\n"), "{out}");
    assert!(out.contains(&format!("{} is not inside a registered site folder.", outside.display())), "{out}");
    assert!(out.contains("fix: run it inside a site folder, name the site (envkit sites), or register the folder: envkit sites-link <path>"), "{out}");
    assert!(out.ends_with("\n\n0 ok, 0 warnings, 1 failed\n"), "{out}");
}

/// boost: the guideline file, the artisan step through the daemon, and the refusals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn boost_command() {
    let (_tmp, data, home) = setup();
    let (_d, client) = common::spawn(&data, &home).await;
    let app = home.join("Sites").join("shop");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("artisan"), "<?php echo 'artisan ' . implode(' ', array_slice($argv, 1));\n").unwrap();
    std::fs::write(app.join("composer.json"), r#"{"require":{"laravel/framework":"^11"},"require-dev":{"laravel/boost":"^1"}}"#).unwrap();
    let plain = home.join("Sites").join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let mut cli = Cli::new(&data, &app);
    assert_eq!(cli.run(&["sites-link", app.to_str().unwrap()]).await.0, 0);
    assert_eq!(cli.run(&["sites-link", plain.to_str().unwrap()]).await.0, 0);
    let have_php = client.call("cli.phpEnv", json!({ "path": app })).await.is_ok();

    // From inside the site (no name): writes the file, then runs boost:update.
    let (code, out, err) = cli.run(&["boost"]).await;
    let file = app.join(".ai").join("guidelines").join("envkit.md");
    assert!(std::fs::read_to_string(&file).unwrap().starts_with("<!-- envkit-guideline v1 — written by EnvKit;"));
    assert!(out.starts_with(&format!("Wrote {} (v1)\n$ php artisan boost:update --no-interaction\n", file.display())), "{out}");
    if have_php {
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.ends_with("artisan boost:update --no-interaction\n"), "{out}");
    } else {
        // No PHP in this environment: the step fails, the file is kept, exit 1.
        assert_eq!(code, 1);
        assert!(err.contains("No PHP version is installed") && err.ends_with("boost:update failed; the guideline file was kept.\n"), "{err}");
    }
    // A second run: nothing to write.
    let (_, out, _) = cli.run(&["boost", "shop"]).await;
    assert!(out.starts_with(&format!("Up to date: {} (v1)\n", file.display())), "{out}");

    // The user's own file is protected unless --overwrite.
    std::fs::write(&file, "mine").unwrap();
    let (code, out, err) = cli.run(&["boost", "shop"]).await;
    assert_eq!((code, out.as_str(), err.as_str()), (1, "", ".ai/guidelines/envkit.md already exists and was not written by EnvKit — pass overwrite to replace it.\n"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
    let (_, out, _) = cli.run(&["boost", "shop", "--overwrite"]).await;
    assert!(out.starts_with(&format!("Updated {} (v1)\n", file.display())), "{out}");

    // Refusals.
    assert_eq!(cli.run(&["boost", "nosuch"]).await, (1, String::new(), "Site not found: nosuch\n".into()));
    assert_eq!(cli.run(&["boost", "plain"]).await, (1, String::new(), "Not a Laravel project\n".into()));
    let mut elsewhere = Cli::new(&data, &home);
    assert_eq!(elsewhere.run(&["boost"]).await, (1, String::new(), "No registered site contains the current directory — pass a site name.\n".into()));
}

/// php / composer / artisan: run the site's tools with this terminal's stdio; exit with theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn php_composer_artisan_proxies() {
    let (_tmp, data, home) = setup();
    let (_d, client) = common::spawn(&data, &home).await;
    let app = home.join("Sites").join("shop");
    std::fs::create_dir_all(app.join("sub")).unwrap();
    std::fs::write(app.join("artisan"), "<?php echo 'artisan:' . implode(',', array_slice($argv, 1)) . ' cwd=' . basename(getcwd()); exit(7);\n").unwrap();
    let mut cli = Cli::new(&data, &app.join("sub"));
    assert_eq!(cli.run(&["sites-link", app.to_str().unwrap()]).await.0, 0);

    let env = client.call("cli.phpEnv", json!({ "path": app.join("sub") })).await;
    let Ok(env) = env else {
        // No PHP here (a Mac without one): the proxies refuse with the engine's one-line message.
        for tool in ["php", "composer", "artisan"] {
            let (code, out, err) = cli.run(&[tool, "-v"]).await;
            assert_eq!((code, out.as_str()), (1, ""), "{tool}");
            assert!(err.starts_with("No PHP version is installed"), "{tool}: {err}");
        }
        return;
    };
    assert_eq!(env["site"]["name"], "shop");
    assert!(env["composerPhar"].is_null(), "{env}");

    let php = env["php"].as_str().unwrap();
    // The php proxy runs the site's PHP: its --version output reaches the terminal's stdio, which the
    // test reads by running the binary the same way.
    let version = Command::new(php).arg("--version").output().unwrap();
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("PHP "));
    assert_eq!(cli.run(&["php", "-r", "exit(3);"]).await.0, 3, "the tool's exit code is ours");
    assert_eq!(cli.run(&["php", "--", "-r", "exit(0);"]).await.0, 0, "a leading -- is dropped");
    // artisan: found in the site's app folder from a sub folder, run from there, exit code passed on.
    assert_eq!(cli.run(&["artisan", "about", "--env=x"]).await.0, 7);
    // Composer is not installed in this data dir.
    assert_eq!(cli.run(&["composer", "--version"]).await, (1, String::new(), "Composer is not installed. Install it from Tools in EnvKit.\n".into()));
    // No artisan anywhere: a one-line message.
    let mut bare = Cli::new(&data, &home);
    assert_eq!(bare.run(&["artisan"]).await, (1, String::new(), "artisan not found in the current directory or site root.\n".into()));
}

/// task: list, show-and-confirm, run, fail, and the refusals.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_command() {
    let (_tmp, data, home) = setup();
    let (_d, _c) = common::spawn(&data, &home).await;
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(root.join("tools")).unwrap();
    std::fs::write(
        root.join("envkit.json"),
        serde_json::json!({
            "schema": 3,
            "tasks": {
                "hello": { "description": "Say hello", "commands": ["echo hello from $(basename \"$PWD\")", "echo second"], "cwd": "tools", "timeout": 20 },
                "boom": ["echo before", "echo bad >&2; exit 4", "echo never"],
                "setup": "echo setup"
            },
            "hooks": { "post-setup": ["setup"] }
        })
        .to_string(),
    )
    .unwrap();
    let mut cli = Cli::new(&data, &root.join("tools"));
    assert_eq!(cli.run(&["sites-link", root.to_str().unwrap()]).await.0, 0);

    // No name: the list, with the commands and the post-setup hint. cwd is inside the site.
    let (code, out, err) = cli.run(&["task"]).await;
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "Tasks in shop's envkit.json (run one with: envkit task <name>):\n  hello \u{2014} Say hello\n      $ echo hello from $(basename \"$PWD\")\n      $ echo second\n  boom\n      $ echo before\n      $ echo bad >&2; exit 4\n      $ echo never\n  setup [suggested after setup]\n      $ echo setup\n"
    );

    // With a name and no terminal: the commands are shown and nothing runs.
    let (code, out, err) = cli.run(&["task", "hello"]).await;
    assert_eq!(code, 1);
    assert_eq!(
        out,
        format!("Task \"hello\" \u{2014} Say hello\n  folder:  {}/tools\n  timeout: 20s per command; stops at the first failing command\n  commands:\n    1. echo hello from $(basename \"$PWD\")\n    2. echo second\n", root.display())
    );
    assert_eq!(err, "No terminal to confirm on. Review the commands above and pass --yes to run them.\n");

    // Answering no: "Not run." and exit 1. Answering yes runs it in the task's folder.
    cli.ctx.confirm = Confirm::Scripted(vec!["n".into()]);
    let (code, out, _) = cli.run(&["task", "hello"]).await;
    assert_eq!((code, out.ends_with("    2. echo second\nNot run.\n")), (1, true), "{out}");
    cli.ctx.confirm = Confirm::Scripted(vec!["Yes".into()]);
    let (code, out, err) = cli.run(&["task", "hello"]).await;
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.ends_with("$ echo hello from $(basename \"$PWD\")\nhello from tools\n$ echo second\nsecond\n\nTask \"hello\" finished.\n"), "{out}");

    // --yes skips the question; the first failing command stops the task, exit 1.
    let (code, out, err) = cli.run(&["task", "boom", "--yes"]).await;
    assert_eq!(code, 1);
    assert!(out.ends_with("$ echo before\nbefore\n$ echo bad >&2; exit 4\nbad\n\n[exit code 4 \u{2014} the remaining commands were not run]\n"), "{out}");
    assert_eq!(err, "\nTask \"boom\" failed.\n");
    assert!(!out.contains("\nnever\n"), "the third command must not run");

    // --site names the site from anywhere; unknown names and tasks are refused.
    let mut elsewhere = Cli::new(&data, &home);
    let (code, out, _) = elsewhere.run(&["task", "setup", "-s", "shop", "-y"]).await;
    assert_eq!(code, 0);
    assert!(out.ends_with("$ echo setup\nsetup\n\nTask \"setup\" finished.\n"), "{out}");
    assert_eq!(elsewhere.run(&["task"]).await, (1, String::new(), format!("{} is not inside a registered site folder. Run it inside a site folder or pass --site <name> (envkit sites).\n", home.display())));
    assert_eq!(elsewhere.run(&["task", "-s", "ghost"]).await, (1, String::new(), "Site not found: ghost\n".into()));
    let (code, _, err) = cli.run(&["task", "nope"]).await;
    assert_eq!((code, err.as_str()), (1, "envkit.json has no task named \"nope\" (tasks: hello, boom, setup)\n"));

    // A broken file is reported in the app's words.
    std::fs::write(root.join("envkit.json"), "{\"schema\": 3, \"tasks\": {\"a\": []}}").unwrap();
    let (code, _, err) = cli.run(&["task"]).await;
    assert_eq!(code, 1);
    assert_eq!(err, "envkit.json has problems \u{2014} fix the file first: tasks.a: must list at least one command\n");
    std::fs::remove_file(root.join("envkit.json")).unwrap();
    assert_eq!(cli.run(&["task"]).await.2, "envkit.json is missing from this project.\n");
    std::fs::write(root.join("envkit.json"), "{\"schema\": 3}").unwrap();
    assert_eq!(cli.run(&["task"]).await, (0, "shop: envkit.json defines no tasks.\n".into(), String::new()));
}

/// task on Windows: the commands run through cmd.exe (Electron's runner spawns with a shell),
/// with the same list, show-and-confirm, run, fail and refusals as on unix.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_command() {
    let (_tmp, data, home) = setup();
    let (_d, _c) = common::spawn(&data, &home).await;
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(root.join("tools")).unwrap();
    std::fs::write(
        root.join("envkit.json"),
        serde_json::json!({
            "schema": 3,
            "tasks": {
                "hello": { "description": "Say hello", "commands": ["cd", "echo second"], "cwd": "tools", "timeout": 20 },
                "boom": ["echo before", ">&2 echo bad& exit /b 4", "echo never"],
                "setup": "echo setup"
            },
            "hooks": { "post-setup": ["setup"] }
        })
        .to_string(),
    )
    .unwrap();
    // cmd.exe ends its lines with CRLF; compare the text.
    let lf = |s: String| s.replace("\r\n", "\n");
    let mut cli = Cli::new(&data, &root.join("tools"));
    assert_eq!(cli.run(&["sites-link", root.to_str().unwrap()]).await.0, 0);

    let (code, out, err) = cli.run(&["task"]).await;
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(
        out,
        "Tasks in shop's envkit.json (run one with: envkit task <name>):\n  hello \u{2014} Say hello\n      $ cd\n      $ echo second\n  boom\n      $ echo before\n      $ >&2 echo bad& exit /b 4\n      $ echo never\n  setup [suggested after setup]\n      $ echo setup\n"
    );

    let (code, out, err) = cli.run(&["task", "hello"]).await;
    assert_eq!(code, 1);
    assert_eq!(
        out,
        format!("Task \"hello\" \u{2014} Say hello\n  folder:  {}/tools\n  timeout: 20s per command; stops at the first failing command\n  commands:\n    1. cd\n    2. echo second\n", root.display())
    );
    assert_eq!(err, "No terminal to confirm on. Review the commands above and pass --yes to run them.\n");

    cli.ctx.confirm = Confirm::Scripted(vec!["n".into()]);
    let (code, out, _) = cli.run(&["task", "hello"]).await;
    assert_eq!((code, out.ends_with("    2. echo second\nNot run.\n")), (1, true), "{out}");
    cli.ctx.confirm = Confirm::Scripted(vec!["Yes".into()]);
    let (code, out, err) = cli.run(&["task", "hello"]).await;
    assert_eq!((code, err.as_str()), (0, ""));
    // `cd` prints the folder the command runs in: the task's cwd inside the site.
    let out = lf(out);
    let ran_in = out.split("$ cd\n").nth(1).and_then(|r| r.lines().next()).unwrap_or_default().to_string();
    let same = |p: &Path| std::fs::canonicalize(p).ok();
    assert_eq!(same(Path::new(&ran_in)), same(&root.join("tools")), "cd printed {ran_in:?}: {out}");
    assert!(out.ends_with(&format!("$ cd\n{ran_in}\n$ echo second\nsecond\n\nTask \"hello\" finished.\n")), "{out}");

    let (code, out, err) = cli.run(&["task", "boom", "--yes"]).await;
    assert_eq!(code, 1);
    let out = lf(out);
    assert!(out.ends_with("$ echo before\nbefore\n$ >&2 echo bad& exit /b 4\nbad\n\n[exit code 4 \u{2014} the remaining commands were not run]\n"), "{out}");
    assert_eq!(err, "\nTask \"boom\" failed.\n");
    assert!(!out.contains("\nnever\n"), "the third command must not run");

    let mut elsewhere = Cli::new(&data, &home);
    let (code, out, _) = elsewhere.run(&["task", "setup", "-s", "shop", "-y"]).await;
    assert_eq!(code, 0);
    assert!(lf(out.clone()).ends_with("$ echo setup\nsetup\n\nTask \"setup\" finished.\n"), "{out}");
    assert_eq!(elsewhere.run(&["task"]).await, (1, String::new(), format!("{} is not inside a registered site folder. Run it inside a site folder or pass --site <name> (envkit sites).\n", home.display())));
    assert_eq!(elsewhere.run(&["task", "-s", "ghost"]).await, (1, String::new(), "Site not found: ghost\n".into()));
    let (code, _, err) = cli.run(&["task", "nope"]).await;
    assert_eq!((code, err.as_str()), (1, "envkit.json has no task named \"nope\" (tasks: hello, boom, setup)\n"));

    std::fs::write(root.join("envkit.json"), "{\"schema\": 3, \"tasks\": {\"a\": []}}").unwrap();
    let (code, _, err) = cli.run(&["task"]).await;
    assert_eq!(code, 1);
    assert_eq!(err, "envkit.json has problems \u{2014} fix the file first: tasks.a: must list at least one command\n");
    std::fs::remove_file(root.join("envkit.json")).unwrap();
    assert_eq!(cli.run(&["task"]).await.2, "envkit.json is missing from this project.\n");
    std::fs::write(root.join("envkit.json"), "{\"schema\": 3}").unwrap();
    assert_eq!(cli.run(&["task"]).await, (0, "shop: envkit.json defines no tasks.\n".into(), String::new()));
}

/// install / activate / update / start / stop / uninstall: a real download (Mailpit, from the
/// download cache when the gate has one), the service running on its port and gone again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_lifecycle_commands() {
    let (_tmp, data, home) = setup();
    let free = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (smtp, ui) = (free(), free());
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mailpit]\nport = {smtp}\nui_port = {ui}\n")).unwrap();
    let (_d, _c) = common::spawn(&data, &home).await;
    let mut cli = Cli::new(&data, &home);
    let v = if cfg!(target_os = "linux") { "1.33.0" } else { "1.21.8" };
    let listening = || std::net::TcpStream::connect(("127.0.0.1", smtp)).is_ok();

    let (code, out, err) = cli.run(&["install", "mailpit", v]).await;
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with(&format!("Installing mailpit {v}{RUNNING}")) && out.contains("Installed.\n") && out.contains(v), "{out}");
    let (code, out, err) = cli.run(&["activate", "mailpit", v]).await;
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains(&format!("mailpit {v} is now active.\n")), "{out}");
    let (code, out, err) = cli.run(&["update", "mailpit", v]).await;
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with(&format!("Updating mailpit to {v}{RUNNING}")) && out.contains("Updated.\n"), "{out}");

    let (code, out, err) = cli.run(&["start", "mailpit"]).await;
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with(&format!("Starting mailpit{RUNNING}")) && out.contains("Services:\n") && out.contains("mailpit"), "{out}");
    common::until("mailpit listening", listening).await;
    let (code, out, err) = cli.run(&["status"]).await;
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("mailpit"), "{out}");
    let (code, out, err) = cli.run(&["stop", "mailpit"]).await;
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with(&format!("Stopping mailpit{RUNNING}")), "{out}");
    common::until("mailpit stopped", || !listening()).await;

    let (code, out, err) = cli.run(&["uninstall", "mailpit"]).await;
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with(&format!("Uninstalling mailpit{RUNNING}")) && out.contains("Uninstalled.\n"), "{out}");
}
