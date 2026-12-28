//! The Electron-named MCP tools of batch 1 against the real daemon, by their tool names (the
//! way an AI client set up for the Electron app calls them) and a few through envkit-mcp's
//! tools/call: site detail, serve modes, production builds, the dev server patch, database
//! connection details, the TLD and settings, opening a site in an editor (a recording opener,
//! never a real window), the managed dev tools, site backups (files, and a MariaDB dump), and
//! the tools found already wired (Boost guideline, clone from Git, package.json scripts, nvm,
//! branch sites, Octane). A throwaway data folder and HOME, high free ports, no hosts file.
//! Parts that need a program the machine lacks (Node, git, MariaDB) skip with a message
//! unless ENVKIT_REQUIRE_E2E is set.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// A skipped part: fine on a machine without the program, a failure when required.
#[track_caller]
fn skip(what: &str) {
    assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: {what}");
    common::test_tools::note(what);
}

fn on_path(cmd: &str) -> bool {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| exts.iter().any(|e| d.join(format!("{cmd}{e}")).is_file())))
}

fn write_exec(path: &Path, unix: &str, win: &str) {
    if cfg!(windows) {
        std::fs::write(path, win).unwrap();
    } else {
        std::fs::write(path, unix).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
}

fn http_get(port: u16) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "GET / HTTP/1.0\r\nHost: localhost\r\n\r\n").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

async fn wait_for_file(p: &Path) -> String {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(t) = std::fs::read_to_string(p) {
            if !t.trim().is_empty() {
                return t;
            }
        }
        assert!(Instant::now() < until, "{} never written", p.display());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn site(list: &Value, name: &str) -> Value {
    list.as_array().unwrap_or_else(|| panic!("not a list: {list}")).iter().find(|s| s["name"] == name).cloned().unwrap_or_else(|| panic!("{name} not in {list}"))
}

fn zip_names(path: &Path) -> Vec<String> {
    let z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut n: Vec<String> = z.file_names().map(str::to_string).collect();
    n.sort();
    n
}

fn zip_text(path: &Path, entry: &str) -> String {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    z.by_name(entry).unwrap().read_to_string(&mut s).unwrap();
    s
}

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn spawn(data: &Path) -> Mcp {
        let mut child = Command::new(common::envkit_mcp()).env("ENVKIT_DATA_DIR", data).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut m = Mcp { child, stdin, stdout, next: 1 };
        m.request("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
        m
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        writeln!(self.stdin, "{}", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("bad line {line:?}: {e}"))
    }
    fn call(&mut self, tool: &str, args: Value) -> Value {
        self.request("tools/call", json!({ "name": tool, "arguments": args }))["result"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn config(data: &Path, extra: &str) {
    let p = common::free_port;
    std::fs::write(
        data.join("config.toml"),
        format!(
            "[general]\ntld = \"test\"\nmanage_hosts = false\nmcp_enabled = true\n[services.nginx]\nport = {}\nssl_port = {}\n[services.php]\nport = {}\n[services.redis]\nport = {}\n[services.mysql]\nport = {}\n[services.postgres]\nport = {}\n[services.mailpit]\nport = {}\nui_port = {}\n{extra}",
            p(),
            p(),
            p(),
            p(),
            p(),
            p(),
            p(),
            p()
        ),
    )
    .unwrap();
}

/// The tools that need no database server: every one called by its Electron name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn batch1_tools_by_their_electron_names() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    config(&data, "");

    // open_site_in_editor: a fake `zed` first on PATH and a recording opener, so no real
    // editor or file manager ever opens.
    let bin = home.join("fakebin");
    std::fs::create_dir_all(&bin).unwrap();
    write_exec(&bin.join(if cfg!(windows) { "zed.cmd" } else { "zed" }), "#!/bin/sh\nexit 0\n", "@exit /b 0\r\n");
    // The Linux test container ships Node but no npm: a stand-in that runs `npm run <script>`
    // from package.json (and accepts install/ci as no-ops) lets the Node parts below run there too.
    let npm_shim = cfg!(unix) && on_path("node") && !on_path("npm");
    if npm_shim {
        write_exec(
            &bin.join("npm"),
            "#!/bin/sh\ncase \"$1\" in\n  run|run-script) shift; s=\"$1\"; c=$(node -e 'const p=require(\"./package.json\");process.stdout.write((p.scripts||{})[process.argv[1]]||\"\")' \"$s\"); [ -n \"$c\" ] || { echo \"Missing script: $s\" >&2; exit 1; }; exec sh -c \"$c\" ;;\n  *) exit 0 ;;\nesac\n",
            "",
        );
    }
    let record = home.join("editor-opened.txt");
    let opener = home.join(if cfg!(windows) { "editor-opener.cmd" } else { "editor-opener.sh" });
    write_exec(&opener, &format!("#!/bin/sh\necho \"$1|$2\" > '{}'\n", record.display()), &format!("@echo %~1^|%~2> \"{}\"\r\n", record.display()));
    // The rest of this test's PATH, minus any folder with the machine's own gh (dev_tools_status
    // below expects gh not installed).
    let mut path = OsString::from(bin.as_os_str());
    let rest = common::path_without("gh");
    if !rest.is_empty() {
        path.push(if cfg!(windows) { ";" } else { ":" });
        path.push(rest);
    }
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_EDITOR_OPENER", &opener), ("PATH", Path::new(&path))]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    let err = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.expect_err(op).message }
    };
    let projects = PathBuf::from(call("settings.paths", json!({})).await["projectsDir"].as_str().unwrap());

    // A plain PHP site.
    let php = projects.join("plain");
    std::fs::create_dir_all(php.join("src")).unwrap();
    std::fs::create_dir_all(php.join("vendor/x")).unwrap();
    std::fs::create_dir_all(php.join("storage/logs")).unwrap();
    std::fs::write(php.join("index.php"), "<?php echo 'plain';\n").unwrap();
    std::fs::write(php.join("src/app.txt"), "app").unwrap();
    std::fs::write(php.join("vendor/x/big.php"), "skip me").unwrap();
    std::fs::write(php.join("storage/logs/laravel.log"), "skip me").unwrap();
    call("add_site", json!({ "path": php, "name": "plain" })).await;

    // site_detail.
    let d = call("site_detail", json!({ "name": "plain" })).await;
    assert_eq!((d["name"].clone(), d["framework"].clone(), d["isNode"].clone(), d["asleep"].clone()), (json!("plain"), json!("generic"), json!(false), json!(false)), "{d}");
    // Idle (nothing of it runs): zeros and no groups, as Electron answers; never opened: no last visit.
    assert_eq!((d["usage"].clone(), d["lastVisit"].clone()), (json!({ "rssBytes": 0, "cpuPercent": 0, "groups": [] }), Value::Null), "{d}");
    assert_eq!(d["hostname"], "plain.test");
    assert_eq!(err("site_detail", json!({ "name": "nope" })).await, "Site not found: nope");
    assert_eq!(err("site_detail", json!({})).await, "missing string parameter \"name\"");

    // set_tld: normalized, every site follows, then back.
    let cfg = call("set_tld", json!({ "tld": ".Localhost" })).await;
    assert_eq!(cfg["tld"], "localhost", "returns the config");
    assert_eq!(call("site_detail", json!({ "name": "plain" })).await["hostname"], "plain.localhost");
    assert_eq!(call("set_tld", json!({ "tld": "" })).await["tld"], "test", "empty = test");
    assert_eq!(call("site_detail", json!({ "name": "plain" })).await["hostname"], "plain.test");

    // save_settings: general keys are stored, a service switched off, null removes a key.
    let cfg = call("save_settings", json!({ "patch": { "general": { "preferred_editor": "zed", "start_minimized": true }, "services": { "redis": { "enabled": false } } } })).await;
    assert_eq!((cfg["general"]["preferred_editor"].clone(), cfg["general"]["start_minimized"].clone()), (json!("zed"), json!(true)), "{cfg}");
    assert!(cfg["services_off"].as_array().unwrap().contains(&json!("redis")), "{cfg}");
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("preferred_editor"), "saved to config.toml");
    let cfg = call("save_settings", json!({ "patch": { "general": { "start_minimized": null }, "services": { "redis": { "enabled": true } } } })).await;
    assert!(cfg["general"].get("start_minimized").is_none() && !cfg["services_off"].as_array().unwrap().contains(&json!("redis")), "{cfg}");
    assert_eq!(err("save_settings", json!({ "patch": { "general": { "default_serve_mode": "fast" } } })).await, "default_serve_mode must be \"dev\" or \"prod\"");

    // open_site_in_editor: the preferred editor (found on PATH) gets the project folder.
    let r = call("open_site_in_editor", json!({ "name": "plain" })).await;
    assert_eq!((r["editor"].clone(), PathBuf::from(r["opened"].as_str().unwrap())), (json!("Zed"), php.clone()), "{r}");
    let line = wait_for_file(&record).await;
    assert_eq!(line.trim(), format!("zed|{}", php.display()), "the opener got the editor and the folder");
    assert_eq!(err("open_site_in_editor", json!({ "name": "nope" })).await, "Site not found: nope");
    // The Sites page's "Open in editor" and "Open folder" (sites.openEditor / openInExplorer).
    std::fs::remove_file(&record).unwrap();
    let r = call("sites.openEditor", json!({ "name": "plain" })).await;
    assert_eq!(r["editor"], "Zed", "{r}");
    assert_eq!(wait_for_file(&record).await.trim(), format!("zed|{}", php.display()));
    std::fs::remove_file(&record).unwrap();
    let r = call("sites.openInExplorer", json!({ "name": "plain" })).await;
    assert_eq!(PathBuf::from(r["opened"].as_str().unwrap()), php.clone(), "{r}");
    assert_eq!(wait_for_file(&record).await.trim(), format!("system|{}", php.display()), "the file manager, never the editor");
    assert_eq!(err("sites.openInExplorer", json!({ "name": "nope" })).await, "Site not found: nope");

    // Settings → Open (settings.openPath): a folder in the file manager, a file in the editor,
    // nothing outside EnvKit's folders; a missing EnvKit folder is created, any other is named.
    std::fs::remove_file(&record).unwrap();
    assert_eq!(call("settings.openPath", json!({ "path": data })).await, Value::Null);
    assert_eq!(wait_for_file(&record).await.trim(), format!("system|{}", data.display()));
    std::fs::remove_file(&record).unwrap();
    let cfg_file = data.join("config.toml");
    assert!(cfg_file.is_file());
    call("settings.openPath", json!({ "path": cfg_file })).await;
    assert_eq!(wait_for_file(&record).await.trim(), format!("file|{}", cfg_file.display()), "a file goes to the editor");
    assert_eq!(err("settings.openPath", json!({ "path": home })).await, "Path is outside the EnvKit data directory");
    assert_eq!(err("settings.openPath", json!({ "path": data.join("x").join("..").join("..") })).await, "Path is outside the EnvKit data directory", "`..` is folded first");
    let gone = data.join("gone");
    assert_eq!(err("settings.openPath", json!({ "path": gone })).await, format!("{} doesn't exist any more — it was moved or deleted.", gone.display()));
    let extra_root = tmp.path().join("more-projects");
    std::fs::create_dir_all(&extra_root).unwrap();
    call("settings.addProjectRoot", json!({ "dir": extra_root })).await;
    std::fs::remove_dir(&extra_root).unwrap();
    std::fs::remove_file(&record).unwrap();
    call("settings.openPath", json!({ "path": extra_root })).await;
    assert!(extra_root.is_dir(), "an EnvKit folder that went missing is made again");
    assert_eq!(wait_for_file(&record).await.trim(), format!("system|{}", extra_root.display()));
    call("settings.removeProjectRoot", json!({ "dir": extra_root })).await;
    // Linux: a service run from the system's packages (the distro nginx) shows its binary's folder
    // on its page (Open folder); that exact folder opens, anything below it is still refused.
    if cfg!(target_os = "linux") && Path::new("/usr/sbin/nginx").is_file() {
        let info = call("services.versionInfo", json!({ "id": "nginx", "version": "" })).await;
        if info["path"] == "/usr/sbin" {
            std::fs::remove_file(&record).unwrap();
            call("settings.openPath", json!({ "path": "/usr/sbin" })).await;
            assert_eq!(wait_for_file(&record).await.trim(), "system|/usr/sbin");
            assert_eq!(err("settings.openPath", json!({ "path": "/usr/sbin/nginx" })).await, "Path is outside the EnvKit data directory");
            eprintln!("openPath: the distro nginx folder opened");
        } else {
            eprintln!("openPath: nginx is not the distro one here ({info}), system-folder case skipped");
        }
    }

    // Databases → Snapshots → Open folder: the folder is made when missing and shown in the file
    // manager. A database can have any name, so one that reads as a path gets a folder of its own
    // below `mysql`; no name at all and an unknown engine are refused.
    std::fs::remove_file(&record).unwrap();
    let snaps = data.join("snapshots").join("mysql").join("appdb");
    assert!(!snaps.exists());
    let r = call("db.openSnapshotsFolder", json!({ "engine": "mariadb", "name": "appdb" })).await;
    assert_eq!(PathBuf::from(r["opened"].as_str().unwrap()), snaps, "{r}");
    assert!(snaps.is_dir());
    assert_eq!(wait_for_file(&record).await.trim(), format!("system|{}", snaps.display()));
    std::fs::remove_file(&record).unwrap();
    let r = call("db.openSnapshotsFolder", json!({ "engine": "mariadb", "name": "../x" })).await;
    assert_eq!(PathBuf::from(r["opened"].as_str().unwrap()), snaps.with_file_name("%2E%2E%2Fx"), "{r}");
    wait_for_file(&record).await;
    assert!(!data.join("snapshots").join("x").exists());
    for (engine, name) in [("mariadb", ""), ("mariadb", "a\nb"), ("sqlite", "appdb")] {
        err("db.openSnapshotsFolder", json!({ "engine": engine, "name": name })).await;
    }

    // Logs → Show in folder (logs.reveal): the file itself, selected; an unknown name is a no-op.
    let log = data.join("logs").join("reveal-me.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "x\n").unwrap();
    std::fs::remove_file(&record).unwrap();
    assert_eq!(call("logs.reveal", json!({ "name": "reveal-me.log" })).await, Value::Null);
    assert_eq!(wait_for_file(&record).await.trim(), format!("reveal|{}", log.display()));
    assert_eq!(call("logs.reveal", json!({ "name": "nope.log" })).await, Value::Null);

    // db_connections: only installed engines, the configured ports, and the .env block.
    let conn = call("db_connections", json!({})).await;
    assert!(conn["mongodb"].is_null(), "{conn}");
    let st = call("status", json!({})).await;
    let installed = |id: &str| st["services"].as_array().unwrap().iter().any(|s| s["id"] == id && s["installed"] == true);
    assert_eq!(conn["mysql"].is_null(), !installed("mariadb"), "{conn}");
    assert_eq!(conn["postgres"].is_null(), !installed("postgres"), "{conn}");
    assert_eq!(conn["redis"].is_null(), !installed("redis"), "{conn}");
    let env = conn["env"].as_str().unwrap();
    assert!(env.ends_with('\n'));
    if !conn["mysql"].is_null() {
        assert_eq!(conn["mysql"]["port"], st["ports"]["mysql"], "{conn}");
        assert!(env.contains(&format!("DB_PORT={}", st["ports"]["mysql"])) && env.contains("DB_CONNECTION=mysql"), "{env}");
    }
    if !conn["redis"].is_null() {
        assert!(env.contains("REDIS_PASSWORD=null"), "{env}");
    }

    // dev_tools_status + install_dev_tool.
    // Electron's control-server.ts: each tool's own status (pie, gh, the Laravel installer and the
    // Composer-global CLIs too).
    let tools = call("dev_tools_status", json!({})).await;
    assert!(tools["composer"].is_object() && tools["git"].is_object(), "{tools}");
    assert_eq!((tools["pie"].clone(), tools["gh"]["installed"].clone(), tools["laravelInstaller"]["installed"].clone()), (call("pie.status", json!({})).await, json!(false), json!(false)), "{tools}");
    assert_eq!(tools["pie"]["installed"], false, "{tools}");
    let ids: Vec<&str> = tools["composerGlobalTools"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["laravel", "statamic", "wp"], "{tools}");
    assert_eq!(err("install_dev_tool", json!({ "tool": "npm" })).await, "Unknown tool \"npm\" — use composer, pie, git, gh, laravel-installer, statamic-cli, or wp-cli.");
    // PIE: the checked phar from the mirror into <data>/tools/pie with its launcher.
    let pie = call("install_dev_tool", json!({ "tool": "pie" })).await;
    assert_eq!(pie, json!({ "installed": true, "dir": data.join("tools").join("pie"), "pharPath": data.join("tools").join("pie").join("pie.phar") }));
    assert!(std::fs::metadata(data.join("tools").join("pie").join("pie.phar")).unwrap().len() > 100_000);
    assert_eq!(call("dev_tools_status", json!({})).await["pie"]["installed"], true);
    // gh: Windows only, as in Electron (the Windows install runs in w12_e2e from a fake zip).
    if !cfg!(windows) {
        assert_eq!(err("install_dev_tool", json!({ "tool": "gh" })).await, "GitHub CLI install is only supported on Windows.");
    }
    let t = Instant::now();
    let composer = call("install_dev_tool", json!({ "tool": "composer" })).await;
    eprintln!("composer installed in {:.1}s", t.elapsed().as_secs_f32());
    assert_eq!((composer["installed"].clone(), composer["source"].clone()), (json!(true), json!("envkit")), "{composer}");
    assert_eq!(call("dev_tools_status", json!({})).await["composer"]["installed"], true);

    // backup_site + list_site_backups: files only (no database configured).
    assert_eq!(call("list_site_backups", json!({ "name": "plain" })).await, json!({ "backups": [] }));
    let b = call("backup_site", json!({ "name": "plain" })).await;
    let zip_path = PathBuf::from(b["path"].as_str().unwrap());
    assert!(zip_path.starts_with(data.join("backups").join("plain")), "{b}");
    assert_eq!((b["skipped"].clone(), b["databases"].clone()), (json!(["storage/logs", "vendor"]), json!([])), "{b}");
    assert_eq!(zip_names(&zip_path), ["files/index.php", "files/src/app.txt", "manifest.json"]);
    let manifest: Value = serde_json::from_str(&zip_text(&zip_path, "manifest.json")).unwrap();
    assert_eq!((manifest["version"].clone(), manifest["site"]["name"].clone(), manifest["site"]["domain"].clone(), manifest["site"]["framework"].clone()), (json!(1), json!("plain"), json!("plain.test"), json!("generic")), "{manifest}");
    assert_eq!(zip_text(&zip_path, "files/src/app.txt"), "app");
    let listed = call("list_site_backups", json!({ "name": "plain" })).await;
    assert_eq!(listed["backups"].as_array().unwrap().len(), 1, "{listed}");
    let one = &listed["backups"][0];
    assert_eq!((PathBuf::from(one["path"].as_str().unwrap()), one["siteName"].clone(), one["databases"].clone(), one["createdAt"].clone()), (zip_path.clone(), json!("plain"), json!([]), manifest["createdAt"].clone()), "{listed}");
    assert_eq!(one["size"].as_u64().unwrap(), std::fs::metadata(&zip_path).unwrap().len());
    // A chosen folder.
    let elsewhere = home.join("my backups");
    let b = call("backup_site", json!({ "name": "plain", "dest_dir": elsewhere })).await;
    assert!(PathBuf::from(b["path"].as_str().unwrap()).starts_with(&elsewhere), "{b}");
    assert_eq!(err("backup_site", json!({ "name": "nope" })).await, "Site not found: nope");
    assert_eq!(err("list_site_backups", json!({ "name": "nope" })).await, "Site not found: nope");
    // A database on a port EnvKit doesn't run is refused before anything is written.
    let foreign = projects.join("foreign");
    std::fs::create_dir_all(&foreign).unwrap();
    std::fs::write(foreign.join(".env"), "DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=1\nDB_DATABASE=elsewhere\n").unwrap();
    call("add_site", json!({ "path": foreign, "name": "foreign" })).await;
    assert_eq!(err("backup_site", json!({ "name": "foreign" })).await, "foreign's database is on port 1, which is not a MySQL/MariaDB server EnvKit runs — back it up with that server's own tools.");
    assert!(!data.join("backups").join("foreign").exists());

    // Already wired before this batch, called here by name too.
    let nvm = call("nvm_status", json!({})).await;
    assert_eq!((nvm["installed"].clone(), nvm["installedVersions"].clone()), (json!(false), json!([])), "{nvm}");
    assert_eq!(err("add_boost_guideline", json!({ "name": "plain" })).await, "Not a Laravel project");
    assert_eq!(err("add_boost_guideline", json!({ "name": "nope" })).await, "Site not found: nope");
    assert_eq!(err("restart_octane", json!({ "name": "plain" })).await, "Octane is not enabled for this site");
    let e = err("set_octane", json!({ "name": "plain", "patch": { "enabled": true } })).await;
    assert!(e.contains("Laravel") || e.contains("Octane"), "{e}");
    assert!(err("set_octane", json!({ "name": "nope", "patch": {} })).await.contains("nope"));
    assert!(err("create_worktree_site", json!({ "name": "nope", "branch": "x" })).await.contains("nope"));
    assert_eq!(err("clone_git_site", json!({ "url": " " })).await, "Repository URL is required");

    // run_site_script: the headless test terminal runs the launcher.
    let pkg = projects.join("scripts");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("package.json"), r#"{ "name": "scripts", "scripts": { "envkit-hello": "echo hello" } }"#).unwrap();
    std::fs::write(pkg.join("index.php"), "<?php").unwrap();
    call("add_site", json!({ "path": pkg, "name": "scripts" })).await;
    let r = call("run_site_script", json!({ "name": "scripts", "script": "envkit-hello" })).await;
    assert!(r["command"].as_str().unwrap().ends_with("run envkit-hello"), "{r}");
    assert_eq!(err("run_site_script", json!({ "name": "scripts", "script": "nope" })).await, "No \"nope\" script in package.json.");

    // Git: clone a local repository into a new site, and a branch site of it.
    let git = call("git.status", json!({})).await["gitExe"].as_str().map(PathBuf::from).filter(|g| g.exists());
    match git {
        None => skip("git (clone_git_site, create_worktree_site)"),
        Some(git) => {
            let sh = |dir: &Path, args: &[&str]| {
                let out = Command::new(&git).arg("-C").arg(dir).args(args).output().unwrap();
                assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            };
            let src = home.join("src-repo");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("index.php"), "<?php echo 'cloned';\n").unwrap();
            for args in [&["init", "-b", "main"][..], &["config", "user.name", "T"], &["config", "user.email", "t@envkit.test"], &["config", "core.autocrlf", "false"], &["add", "-A"], &["commit", "-m", "one"]] {
                sh(&src, args);
            }
            let r = call("clone_git_site", json!({ "url": src.to_string_lossy().replace('\\', "/"), "name": "cloned" })).await;
            let me = site(&r["sites"], "cloned");
            let root = PathBuf::from(me["root"].as_str().unwrap());
            assert_eq!(std::fs::read_to_string(root.join("index.php")).unwrap().replace("\r\n", "\n"), "<?php echo 'cloned';\n");
            let r = call("create_worktree_site", json!({ "name": "cloned", "branch": "feat" })).await;
            assert_eq!(r["site"], "cloned-feat", "{r}");
            assert!(root.join(".worktrees").join("feat").join("index.php").is_file(), "{r}");
        }
    }

    // Node: serve modes, the production build, the cache and the dev server patch.
    if !(on_path("node") && (on_path("npm") || npm_shim)) {
        skip("Node.js and npm (serve modes, build_site, clear_site_cache, set_dev_server)");
    } else {
        // A Vite site (static production build into dist/).
        let vite = projects.join("vitesite");
        std::fs::create_dir_all(vite.join("node_modules")).unwrap();
        std::fs::write(vite.join("vite.config.js"), "export default {};\n").unwrap();
        std::fs::write(
            vite.join("package.json"),
            r#"{ "name": "vitesite", "private": true, "scripts": { "build": "node -e \"const fs=require('fs');fs.mkdirSync('dist',{recursive:true});fs.writeFileSync('dist/index.html','built '+Date.now())\"" } }"#,
        )
        .unwrap();
        call("add_site", json!({ "path": vite, "name": "vitesite" })).await;
        assert_eq!(call("site_detail", json!({ "name": "vitesite" })).await["isNode"], true);
        let st = call("build_site", json!({ "name": "vitesite" })).await;
        assert_eq!(st["state"], "built", "{st}");
        let first = std::fs::read_to_string(vite.join("dist/index.html")).unwrap();
        assert!(first.starts_with("built "));
        assert_eq!(err("build_site", json!({ "name": "nope" })).await, "Site not found: nope");

        let sites = call("set_serve_mode", json!({ "name": "vitesite", "mode": "prod" })).await;
        assert_eq!(site(&sites, "vitesite")["serveMode"], "prod", "{sites}");
        let sites = call("set_serve_mode", json!({ "name": "vitesite", "mode": "anything" })).await;
        assert_eq!(site(&sites, "vitesite")["serveMode"], "dev", "anything but prod is dev");
        let set = call("set_all_serve_mode", json!({ "mode": "prod" })).await;
        assert_eq!((site(&set["sites"], "vitesite")["serveMode"].clone(), set["buildFailed"].clone()), (json!("prod"), json!([])));
        assert_eq!(site(&set["sites"], "vitesite")["serveMode"], "prod");
        assert_eq!(call("status", json!({})).await["defaultServeMode"], "prod");
        call("set_all_serve_mode", json!({ "mode": "dev" })).await;
        assert_eq!(call("status", json!({})).await["defaultServeMode"], "dev");

        tokio::time::sleep(Duration::from_millis(20)).await;
        let me = call("clear_site_cache", json!({ "name": "vitesite" })).await;
        assert_eq!(me["name"], "vitesite", "returns the site: {me}");
        assert_ne!(std::fs::read_to_string(vite.join("dist/index.html")).unwrap(), first, "rebuilt");
        assert_eq!(call("sites.buildStatus", json!({ "name": "vitesite" })).await["state"], "built");

        // A plain Node site with a dev server EnvKit runs on the port it is given.
        let node = projects.join("nodesite");
        std::fs::create_dir_all(node.join("node_modules")).unwrap();
        std::fs::write(node.join("server.js"), "require('http').createServer((q, s) => s.end('dev-server-ok')).listen(+process.env.PORT, '127.0.0.1');\n").unwrap();
        std::fs::write(node.join("package.json"), r#"{ "name": "nodesite", "private": true, "scripts": { "dev": "node server.js", "start": "node server.js" } }"#).unwrap();
        call("add_site", json!({ "path": node, "name": "nodesite" })).await;
        let port = common::free_classic_dev_port();
        // Values as text, the way some MCP clients send every patch value.
        let me = call("set_dev_server", json!({ "name": "nodesite", "patch": { "enabled": "true", "port": port.to_string(), "script": "dev" } })).await;
        // Electron's model: the script name (classicDev.script), launched with the package
        // manager; `command` is the shell line that runs.
        assert_eq!((me["proxyPort"].clone(), me["classicDev"]["script"].clone()), (json!(port), json!("dev")), "{me}");
        assert!(me["command"].as_str().is_some_and(|c| c.ends_with("run dev")), "{me}");
        assert_eq!(me["devServer"]["state"], "running", "{me}");
        assert!(http_get(port).contains("dev-server-ok"), "the dev server answers on its port");
        // Production fields are stored; empty clears.
        let prod = common::free_port();
        let me = call("set_dev_server", json!({ "name": "nodesite", "patch": { "build_script": "compile", "output_dir": "out", "prod_port": prod, "mode": "dev" } })).await;
        assert_eq!((me["buildScript"].clone(), me["outputDir"].clone(), me["prodPort"].clone(), me["serveModeStored"].clone()), (json!("compile"), json!("out"), json!(prod), json!("dev")), "{me}");
        let me = call("set_dev_server", json!({ "name": "nodesite", "patch": { "output_dir": "", "prod_port": null } })).await;
        assert_eq!((me["outputDir"].clone(), me["prodPort"].clone(), me["buildScript"].clone()), (Value::Null, Value::Null, json!("compile")), "{me}");
        // Refusals. A refused port saves nothing, production fields included.
        assert_eq!(err("set_dev_server", json!({ "name": "nodesite", "patch": { "port": 80, "build_script": "other" } })).await, "Port 80 is outside the range for a dev server. Enter a port from 1024 to 65535, or leave it empty for a free one.");
        assert_eq!(call("set_dev_server", json!({ "name": "nodesite", "patch": {} })).await["buildScript"], "compile");
        assert_eq!(err("set_dev_server", json!({ "name": "nodesite", "patch": { "runtime": "rust" } })).await, "Unknown dev-server runtime \"rust\" — use node, bun or deno");
        assert_eq!(err("set_dev_server", json!({ "name": "nodesite", "patch": { "script": "dev; rm -rf /" } })).await, "script \"dev; rm -rf /\" is not a package.json script name");
        assert_eq!(err("set_dev_server", json!({ "name": "plain", "patch": { "enabled": true } })).await, "A dev server is only available for Node/React/Next.js sites");
        assert_eq!(err("set_dev_server", json!({ "name": "nope", "patch": {} })).await, "Site not found: nope");
        // Off: the port is free again.
        let me = call("set_dev_server", json!({ "name": "nodesite", "patch": { "enabled": false } })).await;
        assert!(me["proxyPort"].is_null() && me["command"].is_null(), "{me}");
        let until = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(Instant::now() < until, "the dev server still answers on {port}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // start_dev_server / stop_dev_server / dev_server_status: the Sites list's Dev button for an
        // agent (an agent could not start a site's dev server over MCP, only
        // the Dev button could). A Node site's dev server that is off is turned on.
        let st = call("start_dev_server", json!({ "name": "nodesite" })).await;
        assert_eq!((st["kind"].clone(), st["state"].clone()), (json!("devServer"), json!("running")), "{st}");
        assert!(http_get(port).contains("dev-server-ok"), "the dev server answers again");
        // Already running: left as is (a second start restarted it).
        let pid = st["pid"].clone();
        assert!(pid.is_u64(), "{st}");
        let again = call("start_dev_server", json!({ "name": "nodesite" })).await;
        assert_eq!((again["state"].clone(), again["pid"].clone()), (json!("running"), pid), "{again}");
        let st = call("stop_dev_server", json!({ "name": "nodesite" })).await;
        assert_eq!(st["state"], "stopped", "{st}");
        let st = call("restart_dev_server", json!({ "name": "nodesite" })).await;
        assert_eq!(st["dev"]["state"], "running", "returns the site with its dev status: {st}");
        call("stop_dev_server", json!({ "name": "nodesite" })).await;

        // A PHP site with a package.json `dev` script (Laravel + Vite): the button runs
        // `npm run dev` inside EnvKit, and so does the tool; its output is readable.
        let pv = projects.join("phpvite");
        std::fs::create_dir_all(&pv).unwrap();
        std::fs::write(pv.join("index.php"), "<?php echo 'php';
").unwrap();
        std::fs::write(pv.join("composer.json"), "{}
").unwrap();
        std::fs::write(pv.join("vite.js"), "console.log('VITE ready'); setInterval(() => {}, 1000);
").unwrap();
        std::fs::write(pv.join("package.json"), r#"{ "private": true, "scripts": { "dev": "node vite.js" } }"#).unwrap();
        call("add_site", json!({ "path": pv, "name": "phpvite" })).await;
        assert_eq!(call("site_detail", json!({ "name": "phpvite" })).await["isNode"], false);
        let st = call("dev_server_status", json!({ "name": "phpvite" })).await;
        assert_eq!((st["kind"].clone(), st["state"].clone()), (json!("script"), json!("stopped")), "{st}");
        let st = call("start_dev_server", json!({ "name": "phpvite" })).await;
        assert_eq!((st["kind"].clone(), st["state"].clone()), (json!("script"), json!("running")), "{st}");
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let st = call("dev_server_status", json!({ "name": "phpvite" })).await;
            if st["output"].as_str().is_some_and(|o| o.contains("VITE ready")) {
                break;
            }
            assert!(Instant::now() < until, "no output: {st}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(call("start_dev_server", json!({ "name": "phpvite" })).await["state"], "running", "already running: left as is");
        assert_eq!(call("restart_dev_server", json!({ "name": "phpvite" })).await["dev"]["state"], "running");
        let st = call("stop_dev_server", json!({ "name": "phpvite" })).await;
        assert_eq!((st["state"].clone(), st["exitCode"].clone()), (json!("stopped"), Value::Null), "a user stop is no failure: {st}");
        // A site with nothing to run says why.
        let st = call("dev_server_status", json!({ "name": "plain" })).await;
        assert!(st["kind"].is_null() && st["why"].as_str().is_some_and(|w| w.contains("has no dev server")), "{st}");
        assert!(err("start_dev_server", json!({ "name": "plain" })).await.contains("has no dev server"));
        assert_eq!(err("start_dev_server", json!({ "name": "nope" })).await, "Site not found: nope");
    }

    // Through envkit-mcp: the tools are listed with their schemas and answer by name.
    let mut mcp = Mcp::spawn(&data);
    let tools = mcp.request("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    let by = |n: &str| tools.iter().find(|t| t["name"] == n).cloned().unwrap_or_else(|| panic!("{n} not listed"));
    for name in ["site_detail", "set_serve_mode", "set_all_serve_mode", "build_site", "clear_site_cache", "set_dev_server", "start_dev_server", "stop_dev_server", "dev_server_status", "db_connections", "set_tld", "save_settings", "open_site_in_editor", "dev_tools_status", "install_dev_tool", "backup_site", "list_site_backups"] {
        assert_eq!(by(name)["inputSchema"]["type"], "object", "{name}");
    }
    assert_eq!(by("set_dev_server")["inputSchema"]["required"], json!(["name", "patch"]));
    assert_eq!(by("site_detail")["annotations"]["readOnlyHint"], true);
    let r = mcp.call("site_detail", json!({ "name": "plain" }));
    assert_eq!((r["isError"].clone(), r["structuredContent"]["hostname"].clone()), (json!(false), json!("plain.test")), "{r}");
    let r = mcp.call("list_site_backups", json!({ "name": "plain" }));
    assert_eq!(r["structuredContent"]["backups"].as_array().map(Vec::len), Some(1), "{r}");
    let r = mcp.call("db_connections", json!({}));
    assert_eq!(r["isError"], false, "{r}");
    let r = mcp.call("backup_site", json!({ "name": "nope" }));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("Site not found: nope"), "{r}");
    let r = mcp.call("backup_site", json!({ "name": "plain", "nonsense": 1 }));
    assert!(r["content"][0]["text"].as_str().unwrap().contains("unknown argument"), "{r}");
    drop(mcp);
    drop(daemon);
}

/// backup_site with a database: the site's MariaDB database is dumped into db/<name>.sql,
/// the server started first when it was stopped. Linux uses the distro's MariaDB; macOS and
/// Windows install EnvKit's from the mirror (network).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backup_site_dumps_the_sites_mariadb_database() {
    if cfg!(target_os = "linux") && !Path::new("/usr/sbin/mariadbd").exists() {
        return skip("MariaDB (/usr/sbin/mariadbd) for the database backup");
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    config(&data, "");
    let (daemon, c) = common::spawn(&data, &home).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    if !cfg!(target_os = "linux") {
        let t = Instant::now();
        call("services.install", json!({ "id": "mariadb" })).await;
        eprintln!("mariadb installed in {:.1}s", t.elapsed().as_secs_f32());
    }
    let st = call("services.start", json!({ "id": "mariadb" })).await;
    assert_eq!(st["state"], "running", "{st}");
    let mysql_port = call("status", json!({})).await["ports"]["mysql"].clone();
    call("db.create", json!({ "engine": "mariadb", "name": "shop_b1" })).await;
    let projects = PathBuf::from(call("settings.paths", json!({})).await["projectsDir"].as_str().unwrap());
    let root = projects.join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php").unwrap();
    std::fs::write(root.join(".env"), format!("DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT={mysql_port}\nDB_DATABASE=shop_b1\n")).unwrap();
    call("add_site", json!({ "path": root, "name": "shop" })).await;
    let conn = call("db_connections", json!({})).await;
    assert_eq!((conn["mysql"]["port"].clone(), conn["mysql"]["username"].clone()), (mysql_port.clone(), json!("root")), "{conn}");

    // Stopped: the backup starts it, dumps, and stops it again.
    call("services.stop", json!({ "id": "mariadb" })).await;
    let b = call("backup_site", json!({ "name": "shop" })).await;
    assert_eq!(b["databases"], json!([{ "engine": "mysql", "name": "shop_b1" }]), "{b}");
    let zip_path = PathBuf::from(b["path"].as_str().unwrap());
    assert_eq!(zip_names(&zip_path), ["db/shop_b1.sql", "files/.env", "files/index.php", "manifest.json"]);
    let dump = zip_text(&zip_path, "db/shop_b1.sql");
    assert!(dump.contains("dump") || dump.contains("Dump"), "a mysqldump file: {}", &dump[..dump.len().min(300)]);
    let listed = call("list_site_backups", json!({ "name": "shop" })).await;
    assert_eq!(listed["backups"][0]["databases"], json!([{ "engine": "mysql", "name": "shop_b1" }]), "{listed}");
    assert_eq!(call("status", json!({})).await["services"].as_array().unwrap().iter().find(|s| s["id"] == "mariadb").unwrap()["state"], "stopped");

    // A database that doesn't exist fails the backup and leaves nothing behind.
    std::fs::write(root.join(".env"), format!("DB_CONNECTION=mysql\nDB_PORT={mysql_port}\nDB_DATABASE=no_such_db\n")).unwrap();
    let e = c.call("backup_site", json!({ "name": "shop" })).await.unwrap_err().message;
    assert!(e.starts_with("Failed to dump database \"no_such_db\": "), "{e}");
    assert_eq!(call("list_site_backups", json!({ "name": "shop" })).await["backups"].as_array().unwrap().len(), 1);
    let leftovers: Vec<_> = std::fs::read_dir(data.join("backups").join("shop")).unwrap().flatten().map(|e| e.file_name()).filter(|n| !n.to_string_lossy().ends_with(".zip")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    call("services.stop", json!({ "id": "mariadb" })).await;
    drop(daemon);
}
