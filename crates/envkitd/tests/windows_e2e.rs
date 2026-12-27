//! End to end on Windows: the real envkitd with a fresh data dir installs nginx, PHP
//! (php-cgi) and Redis from EnvKit's mirror (checksums checked), serves `hello.test`
//! over HTTPS from its own CA on free high ports, reloads nginx for a second site,
//! and leaves nothing running after `daemon.stop`.
//! Cross-built on Linux and copied to the Windows computer, so the build-time
//! binary path doesn't exist there: the daemon is found next to the test instead.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use envkitd::client::Client;
use serde_json::{json, Value};

fn free_port() -> u16 {
    // Windows refuses UDP binds inside its excluded port ranges (Caddy's HTTP/3 listener hit one on the
    // box), so a port only counts as free when UDP binds on it too.
    // The OS may hand the same ephemeral port out twice once the probe socket is closed; a test that
    // asks for several ports must get different ones (a dev-server port equal to a service port is refused).
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut given = GIVEN.lock().unwrap();
        if !given.contains(&port) && std::net::UdpSocket::bind(("0.0.0.0", port)).is_ok() {
            given.push(port);
            return port;
        }
    }
}

/// `target/<triple>/release/deps/windows_e2e-….exe` → `target/<triple>/release/<name>.exe`.
fn bin(name: &str, baked: &str) -> PathBuf {
    let p = PathBuf::from(baked);
    if p.exists() {
        return p;
    }
    let exe = std::env::current_exe().unwrap();
    exe.parent().and_then(Path::parent).unwrap().join(format!("{name}.exe"))
}

fn envkitd() -> PathBuf {
    bin("envkitd", env!("CARGO_BIN_EXE_envkitd"))
}

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Tells a daemon that died (exit code) from one that only dropped the connection.
            eprintln!("envkitd at panic: {:?}", self.0.try_wait());
        }
        let _ = self.0.kill();
    }
}

/// Pids of our service binaries still running from inside `data`.
fn ours_running(data: &Path) -> Vec<String> {
    let p = envkit_platform::current();
    let root = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    let mut out = vec![];
    for image in ["nginx.exe", "php-cgi.exe", "redis-server.exe", "frankenphp.exe"] {
        let list = Command::new("tasklist").args(["/FI", &format!("IMAGENAME eq {image}"), "/FO", "CSV", "/NH"]).output().unwrap();
        for line in String::from_utf8_lossy(&list.stdout).lines() {
            let Some(pid) = line.split(',').nth(1).and_then(|v| v.trim_matches('"').parse::<u32>().ok()) else { continue };
            if let Ok(Some(exe)) = p.process_exe(pid) {
                let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
                if exe.starts_with(&root) {
                    out.push(format!("{pid} {}", exe.display()));
                }
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installs_and_serves_a_test_site_over_https_on_windows() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let site_dir = tmp.path().join("Sites").join("hello");
    std::fs::create_dir_all(&site_dir).unwrap();
    std::fs::write(site_dir.join("index.php"), "<?php echo 'hello from php ' . PHP_VERSION . ' on ' . PHP_OS_FAMILY . ' ext=' . (extension_loaded('mbstring') ? 'mbstring' : 'none');").unwrap();
    std::fs::write(site_dir.join("static.txt"), "plain file").unwrap();
    let (http, https, fpm, redis) = (free_port(), free_port(), free_port(), free_port());
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n[services.redis]\nport = {redis}\n"),
    )
    .unwrap();

    let socket = envkit_core::DataDir::new(&data).socket();
    assert!(socket.to_string_lossy().starts_with(r"\\.\pipe\envkitd-"), "{}", socket.display());
    let daemon = Daemon(Command::new(envkitd()).env("ENVKIT_DATA_DIR", &data).env("ENVKIT_LOG", "warn").env("ENVKIT_LIVE_RELOAD_PORT", free_port().to_string()).spawn().unwrap());
    // In a kill-on-close job held by this test: if the test process dies (an ssh drop
    // ended it once, skipping Drop), the daemon goes too, and with it every service.
    let guard = envkit_platform::current();
    guard.adopt(daemon.0.id()).unwrap();
    let until = Instant::now() + Duration::from_secs(15);
    let c = loop {
        match Client::connect(&socket, None).await {
            Ok(c) => break c,
            Err(e) => {
                assert!(Instant::now() < until, "daemon pipe never answered: {e}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    };
    // One daemon per data dir.
    let second = Command::new(envkitd()).env("ENVKIT_DATA_DIR", &data).output().unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("another envkitd"), "{}", String::from_utf8_lossy(&second.stderr));

    // Events arrive over the pipe too.
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(256);
    let events = Client::connect(&socket, Some(ev_tx)).await.unwrap();
    events.subscribe().await.unwrap();

    // Nothing installed yet; each install downloads from the mirror and checks the digest.
    let st = c.call("status", json!({})).await.unwrap();
    let mut php_version = String::new();
    for id in ["nginx", "php", "redis"] {
        let s = st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
        assert_eq!(s["installed"], false, "{s}");
        let t = Instant::now();
        let r = c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
        eprintln!("installed {id} {} in {:.1}s", r["service"]["version"], t.elapsed().as_secs_f32());
        if id == "php" {
            php_version = r["service"]["version"].as_str().unwrap().to_string();
        }
    }
    // The active versions are recorded in Electron's services/manifest.json; no link is made.
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    for id in ["php", "redis", "nginx"] {
        let path = manifest[id]["path"].as_str().unwrap_or_default();
        assert!(Path::new(path).is_dir(), "{id}: {manifest}");
        assert!(!data.join("services").join(id).join("current").exists());
    }

    let site = c.call("sites.add", json!({ "name": "hello", "root": site_dir })).await.unwrap();
    assert_eq!(site["url"], format!("https://hello.test:{https}"));
    for id in ["php", "redis", "nginx"] {
        let s = c.call("services.start", json!({ "id": id })).await.unwrap();
        assert_eq!(s["state"], "running", "{id}: {s}");
    }

    // HTTPS with only our CA trusted, hello.test resolved to loopback (Windows' curl.exe;
    // schannel would also want a revocation list, which a local CA doesn't publish).
    let ca = data.join("certs").join("ca.crt");
    let curl = |host: &str, url: String| {
        let out = Command::new("curl.exe")
            .args(["-sS", "--ssl-no-revoke", "--max-time", "10", "--cacert"])
            .arg(&ca)
            .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), "--resolve", &format!("{host}:{http}:127.0.0.1")])
            .arg(url)
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/"));
    assert!(ok, "curl failed: {err}");
    // The catalog's default PHP, not a fixed one (the mirror's default moves: 8.4, then 8.5).
    assert!(body.starts_with(&format!("hello from php {php_version} ")), "{php_version}: {body}");
    assert!(body.contains("on Windows"), "{body}");
    assert!(body.contains("ext=mbstring"), "extensions from ext\\ are loaded: {body}");
    let (ok, body, _) = curl("hello.test", format!("https://hello.test:{https}/static.txt"));
    assert!(ok && body == "plain file", "{body}");

    // PHP settings: saved to php.ini, PHP restarted because it runs, the page sees the value.
    std::fs::write(site_dir.join("mem.php"), "<?php echo ini_get('memory_limit');").unwrap();
    let saved = c.call("php.saveSettings", json!({ "patch": { "memory_limit": "321M" } })).await.unwrap();
    assert_eq!(c.call("php.settings", json!({})).await.unwrap()["settings"]["memory_limit"], "321M", "the Settings page reads it back");
    assert_eq!(saved["settings"]["memory_limit"], "321M", "{saved}");
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/mem.php"));
    assert!(ok && body == "321M", "{body} {err}");

    // php-cgi workers (#183/#187): 4 by default, a saved count restarts only that pool and
    // the running php-cgi sees it.
    std::fs::write(site_dir.join("kids.php"), "<?php echo getenv('PHP_FCGI_CHILDREN');").unwrap();
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/kids.php"));
    assert!(ok && body == "4", "{body} {err}");
    let w = c.call("php.setCgiWorkers", json!({ "version": "", "workers": 6 })).await.unwrap();
    assert!(w["isDefault"] == true && w["workers"] == 6 && w["applies"] == true && w["sites"] == json!(["hello"]), "{w}");
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/kids.php"));
    assert!(ok && body == "6", "{body} {err}");
    c.call("php.setCgiWorkers", json!({ "version": "", "workers": null })).await.unwrap();
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/kids.php"));
    assert!(ok && body == "4", "{body} {err}");

    // PHP extensions: an add-on turned off and back on, seen by the running site; an unknown
    // one is refused; the recommended set; PHP stopped and started by version, and restarted.
    std::fs::write(site_dir.join("ext.php"), "<?php echo strtolower(implode(',', get_loaded_extensions()));").unwrap();
    let list = c.call("php.extensions", json!({})).await.unwrap();
    let exts = list["extensions"].as_array().unwrap();
    assert!(exts.iter().all(|e| !e["name"].as_str().unwrap().starts_with('.')), "{list}");
    // Windows loads mbstring from ext\; the macOS build has it compiled in and ships PECL
    // add-ons (off until turned on) in ext/.
    let ext = ["mbstring", "sockets", "calendar", "exif", "bcmath", "apcu", "igbinary", "ds", "pcov"]
        .into_iter()
        .find_map(|n| exts.iter().find(|e| e["name"] == n && e["builtin"] == false))
        .unwrap_or_else(|| panic!("no add-on extension to toggle: {list}"));
    let (pick, was_on) = (ext["name"].as_str().unwrap().to_string(), ext["enabled"] == true);
    let loaded = || {
        let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/ext.php"));
        assert!(ok, "{body} {err}");
        body.split(',').any(|e| e == pick)
    };
    assert_eq!(loaded(), was_on);
    for on in [!was_on, was_on] {
        let r = c.call("php.setExtension", json!({ "name": pick, "enabled": on })).await.unwrap();
        assert_eq!(r["extensions"].as_array().unwrap().iter().find(|e| e["name"] == pick.as_str()).unwrap()["enabled"], on, "{r}");
        assert_eq!(loaded(), on, "{pick} enabled={on}");
    }
    assert!(c.call("php.setExtension", json!({ "name": "no_such_ext", "enabled": true })).await.is_err());
    common::mcp_php_round(&c, &pick, None).await;
    common::doctor_http_round(&c, "hello").await;
    common::nginx_settings_round(&c, &data, &|n| common::post_status(&["curl.exe", "--ssl-no-revoke"], &ca, "hello.test", https, n)).await;
    common::site_state_round(&c, &data, "hello", &|n| common::post_status(&["curl.exe", "--ssl-no-revoke"], &ca, "hello.test", https, n)).await;
    common::wake_listener_round(&c, &data, "hello", &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p), &|n| common::post_status(&["curl.exe", "--ssl-no-revoke"], &ca, "hello.test", https, n)).await;
    common::redis_settings_round(&c, redis).await;
    common::redis_browser_round(&c, redis).await;
    common::group_a_round(&c).await;
    common::group_b_round().await;
    common::group_c_round().await;
    common::proxy_and_docroot_round(&c, &data, "hello", &site_dir, &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p)).await;
    common::domain_round(&c, &data, "hello", &site_dir, &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p)).await;
    common::lan_round(&c, &data, "hello", http, &["curl.exe"]).await;
    common::log_paths_round(&c, tmp.path()).await;
    common::custom_config_round(&c, &data, "hello", &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p)).await;
    common::rewrite_round(&c, &data, "hello", http, https, &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p), &|h, p| common::http_head(&["curl.exe", "--ssl-no-revoke"], h, http, p)).await;
    common::tld_round(&c, &data, "hello", &site_dir, &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p)).await;

    // The default PHP (Settings → PHP "Make default", MCP set_default_php): the installed
    // version can be made the default again; a version that isn't installed is refused.
    let v = c.call("default_php", json!({})).await.unwrap();
    let st = c.call("php.setDefault", json!({ "version": v })).await.unwrap();
    assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "php" && s["state"] == "running"), "{st}");
    assert_eq!(c.call("set_default_php", json!({ "version": v })).await.unwrap(), v);
    assert!(c.call("php.setDefault", json!({ "version": "5.6.40" })).await.is_err());
    common::live_reload_round(&c, &data, "hello", &["curl.exe", "--ssl-no-revoke"], &ca, https).await;
    common::xdebug_round(&c, &data, &site_dir, &["curl.exe", "--ssl-no-revoke"], &ca, https).await;
    common::php_pin_round(&c, "hello", &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p)).await;
    common::php_patch_round(&c, &data, "hello", &|h, p| common::get_body(&["curl.exe", "--ssl-no-revoke"], &ca, h, https, p)).await;
    common::python_badges_round(&c).await;
    common::apache_round(&c, &data, &["curl.exe", "--ssl-no-revoke"], &ca, common::second_php()).await;
    common::frankenphp_round(&c, &data, &["curl.exe", "--ssl-no-revoke"], &ca).await;
    let rec = c.call("php.enableRecommended", json!({})).await.unwrap();
    assert!(rec["extensions"].as_array().unwrap().iter().any(|e| e["recommended"] == true && e["enabled"] == true), "{rec}");
    let php_state = |v: &Value| v.as_array().unwrap().iter().find(|p| p["default"] == true).unwrap()["state"].clone();
    let versions = c.call("php.versions", json!({})).await.unwrap();
    let default_ver = versions.as_array().unwrap().iter().find(|p| p["default"] == true).unwrap()["version"].as_str().unwrap().to_string();
    let stopped = c.call("php.stopVersion", json!({ "version": default_ver })).await.unwrap();
    assert_eq!(php_state(&stopped), "stopped", "{stopped}");
    let started = c.call("php.startVersion", json!({ "version": default_ver })).await.unwrap();
    assert_eq!(php_state(&started), "running", "{started}");
    let restarted = c.call("php.restart", json!({})).await.unwrap();
    assert_eq!(php_state(&restarted), "running", "{restarted}");
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/mem.php"));
    assert!(ok && body == "321M", "after restart: {body} {err}");
    assert!(c.call("php.startVersion", json!({ "version": "5.6" })).await.is_err());

    // Redis answers.
    let mut r = TcpStream::connect(("127.0.0.1", redis)).unwrap();
    r.write_all(b"PING\r\n").unwrap();
    let mut buf = [0u8; 7];
    r.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"+PONG\r\n");

    // A second site while nginx runs: reloaded with `nginx -s reload`, same master.
    let pid_of = |st: &serde_json::Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["pid"].clone();
    let nginx_pid = pid_of(&c.call("status", json!({})).await.unwrap(), "nginx");
    let other = tmp.path().join("Sites").join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("index.html"), "other site").unwrap();
    c.call("sites.add", json!({ "name": "other", "root": other })).await.unwrap();
    let (ok, body, err) = curl("other.test", format!("https://other.test:{https}/"));
    assert!(ok && body == "other site", "{body} {err}");
    assert_eq!(pid_of(&c.call("status", json!({})).await.unwrap(), "nginx"), nginx_pid);

    // Stopping nginx ends its workers too (job object), and frees the port.
    // Switching to the installed version restarts it; a version that isn't there is refused.
    let nginx_version = c.call("status", json!({})).await.unwrap()["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").unwrap()["version"].as_str().unwrap().to_string();
    assert!(c.call("services.setActive", json!({ "id": "nginx", "version": "0.0.1" })).await.is_err());
    let st = c.call("services.setActive", json!({ "id": "nginx", "version": nginx_version })).await.unwrap();
    assert_eq!(st["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").unwrap()["state"], "running", "{st}");
    // Removing Redis while it runs stops it first and drops its record.
    let st = c.call("services.uninstall", json!({ "id": "redis" })).await.unwrap();
    let rd = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "redis").unwrap().clone();
    assert_eq!((rd["installed"].clone(), rd["state"].clone()), (json!(false), json!("stopped")), "{rd}");
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    assert!(manifest.get("redis").is_none() && manifest.get("nginx").is_some(), "{manifest}");
    assert!(!data.join("services").join("redis").exists());

    let s = c.call("services.stop", json!({ "id": "nginx" })).await.unwrap();
    assert_eq!(s["state"], "stopped", "{s}");
    assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != https), "443 stand-in still held");
    let s = c.call("services.start", json!({ "id": "nginx" })).await.unwrap();
    assert_eq!(s["state"], "running", "{s}");

    let mut seen = vec![];
    while let Ok(ev) = ev_rx.try_recv() {
        seen.push(format!("{}:{}", ev["type"].as_str().unwrap_or(""), ev["data"]["id"].as_str().unwrap_or("")));
    }
    for want in ["service:php", "service:redis", "service:nginx", "sites:"] {
        assert!(seen.iter().any(|s| s.starts_with(want)), "missing {want} in {seen:?}");
    }

    // Stop all (the Dashboard's Stop button) then Start all.
    let stopped: Vec<Value> = serde_json::from_value(c.call("services.stopAll", json!({})).await.unwrap()).unwrap();
    assert!(!stopped.is_empty() && stopped.iter().all(|s| s["state"] != "running"), "{stopped:?}");
    let started: Vec<Value> = serde_json::from_value(c.call("services.startAll", json!({})).await.unwrap()).unwrap();
    assert!(started.iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "{started:?}");
    common::services_off_round(&c, &data).await;

    // `daemon.stop` stops every service and ends the daemon.
    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    drop(events);
    let mut daemon = daemon;
    let until = Instant::now() + Duration::from_secs(30);
    let st = loop {
        if let Some(st) = daemon.0.try_wait().unwrap() {
            break st;
        }
        assert!(Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(st.success(), "daemon exit: {st}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let left = ours_running(&data);
    assert!(left.is_empty(), "left running: {left:#?}");
}

/// Tools → Terminal (Cmder) on Windows: Cmder mini installed from EnvKit's mirror into the data
/// folder, Clink put in cmd's AutoRun (a fake registry file here, ENVKIT_AUTORUN_FAKE: the user's
/// HKCU is never written), the projects alias and the user's aliases in user_aliases.cmd, a
/// Windows Terminal profile in a settings.json under the test's own LOCALAPPDATA, and Open
/// handed to a recorder instead of starting Cmder.exe. Needs network (~10 MB).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cmder_install_aliases_windows_terminal_and_open() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, local) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("local"));
    let sites = home.join("Sites");
    std::fs::create_dir_all(&sites).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let wt = local.join("Packages").join("Microsoft.WindowsTerminal_8wekyb3d8bbwe").join("LocalState");
    std::fs::create_dir_all(&wt).unwrap();
    let settings = wt.join("settings.json");
    std::fs::write(&settings, "// Windows Terminal\n{\n  \"defaultProfile\": \"{x}\",\n  \"profiles\": { \"list\": [ { \"guid\": \"{x}\", \"name\": \"cmd\" }, ] },\n}\n").unwrap();
    let autorun = tmp.path().join("autorun.json");
    std::fs::write(&autorun, json!({ "HKCU": { "type": "REG_SZ", "value": "echo mine" } }).to_string()).unwrap();
    let projects = sites.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\nprojects_dir = \"{projects}\"\n")).unwrap();
    let recorder = common::db_client_recorder(&home);
    let blank = Path::new("");
    let (_daemon, c) = common::spawn_env(
        &data,
        &home,
        &[("LOCALAPPDATA", &local), ("ENVKIT_AUTORUN_FAKE", &autorun), ("ENVKIT_CMDER_OPENER", &recorder), ("user_aliases", blank), ("CMDER_USER_CONFIG", blank), ("CMDER_ROOT", blank)],
    )
    .await;
    let err = |r: Result<Value, envkitd::client::RpcError>| r.map(|v| panic!("expected an error, got {v}")).unwrap_err().message;

    // Not installed yet: Electron's refusals; Windows Terminal is found under LOCALAPPDATA.
    let st = c.call("cmder.status", json!({})).await.unwrap();
    assert_eq!((st["installed"].clone(), st["exePath"].clone()), (json!(false), Value::Null), "{st}");
    assert_eq!(c.call("cmder.wtStatus", json!({})).await.unwrap(), json!({ "installed": true, "settingsPaths": [settings] }));
    assert_eq!(err(c.call("cmder.listAliases", json!({})).await), "Install Cmder first — aliases live in its config folder.");
    assert_eq!(err(c.call("cmder.relink", json!({})).await), "Install Cmder first, then re-link Clink.");
    assert_eq!(err(c.call("cmder.open", json!({})).await), "Cmder is not installed yet — install it first.");
    assert_eq!(c.call("cmder.addToWindowsTerminal", json!({})).await.unwrap(), json!({ "ok": false, "updated": 0, "message": "Cmder is not installed yet — install it first." }));

    // Install: Electron's steps; Clink joins the user's own AutoRun command.
    let r = c.call("cmder.install", json!({})).await.unwrap_or_else(|e| panic!("install Cmder: {}", e.message));
    assert_eq!(r["progress"], json!(["Downloading Cmder (with Clink)…", "Extracting Cmder…", "Enabling Clink in all cmd terminals…", "Cmder installed."]), "{r}");
    let dir = data.join("tools").join("cmder");
    assert_eq!((r["installed"].clone(), r["exePath"].clone()), (json!(true), json!(dir.join("Cmder.exe"))), "{r}");
    let clink = dir.join("vendor").join("clink").join("clink.bat");
    let reg: Value = serde_json::from_str(&std::fs::read_to_string(&autorun).unwrap()).unwrap();
    assert_eq!(reg["HKCU"]["value"], format!("echo mine & \"{}\" inject --autorun --quiet", clink.display()), "{reg}");

    // Aliases: the projects alias is written at install and listed as managed.
    let aliases_file = dir.join("config").join("user_aliases.cmd");
    let list = c.call("cmder.listAliases", json!({})).await.unwrap();
    let managed: Vec<&Value> = list.as_array().unwrap().iter().filter(|a| a["managed"] == true).collect();
    assert_eq!(managed, vec![&json!({ "name": "ekit-projects", "command": format!("cd /d \"{}\"", sites.display()), "managed": true })], "{list}");
    let l = c.call("cmder.saveAlias", json!({ "name": "art", "command": "php artisan $*" })).await.unwrap();
    assert!(l.as_array().unwrap().contains(&json!({ "name": "art", "command": "php artisan $*", "managed": false })), "{l}");
    assert!(std::fs::read_to_string(&aliases_file).unwrap().contains("\r\nart=php artisan $*\r\n"));
    let l = c.call("cmder.saveAlias", json!({ "name": "ART", "command": "php artisan" })).await.unwrap();
    assert!(l.as_array().unwrap().contains(&json!({ "name": "art", "command": "php artisan", "managed": false })), "rewritten in place: {l}");
    assert_eq!(err(c.call("cmder.saveAlias", json!({ "name": "a b", "command": "x" })).await), "Alias names cannot be empty or contain spaces or \"=\".");
    assert_eq!(err(c.call("cmder.saveAlias", json!({ "name": "ok", "command": "a\nb" })).await), "The command cannot be empty or span several lines.");
    assert_eq!(err(c.call("cmder.saveAlias", json!({ "name": "EKIT-PROJECTS", "command": "x" })).await), "That name is EnvKit\u{2019}s projects alias — change it in Settings.");
    assert_eq!(err(c.call("cmder.removeAlias", json!({ "name": "ekit-projects" })).await), "EnvKit\u{2019}s projects alias is managed from Settings.");
    let l = c.call("cmder.removeAlias", json!({ "name": "art" })).await.unwrap();
    assert!(!l.as_array().unwrap().iter().any(|a| a["name"] == "art"), "{l}");

    // Re-link: the AutoRun lost Clink; relink puts it back.
    std::fs::write(&autorun, json!({ "HKCU": { "type": "REG_SZ", "value": "echo mine" } }).to_string()).unwrap();
    assert_eq!(c.call("cmder.relink", json!({})).await.unwrap(), json!({ "ok": true, "linked": true }));
    let reg: Value = serde_json::from_str(&std::fs::read_to_string(&autorun).unwrap()).unwrap();
    assert!(reg["HKCU"]["value"].as_str().unwrap().ends_with("inject --autorun --quiet"), "{reg}");

    // Windows Terminal: the profile added once, the old file kept as .envkit-bak.
    assert_eq!(c.call("cmder.addToWindowsTerminal", json!({})).await.unwrap(), json!({ "ok": true, "updated": 1 }));
    assert_eq!(c.call("cmder.addToWindowsTerminal", json!({})).await.unwrap(), json!({ "ok": true, "updated": 1 }));
    let s: Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    let list = s["profiles"]["list"].as_array().unwrap();
    assert_eq!(list.len(), 2, "{s}");
    assert_eq!((list[1]["name"].as_str(), list[1]["commandline"].clone()), (Some("Cmder (EnvKit)"), json!(format!("cmd.exe /s /k \"\"{}\"\"", dir.join("vendor").join("init.bat").display()))), "{s}");
    assert_eq!(s["defaultProfile"], "{x}", "the user's settings are kept");
    assert!(PathBuf::from(format!("{}.envkit-bak", settings.display())).is_file());

    // Open: Cmder.exe handed to the opener.
    let opened = home.join("db-client-opened.txt");
    c.call("cmder.open", json!({})).await.unwrap();
    let t0 = Instant::now();
    while !opened.is_file() || std::fs::metadata(&opened).map(|m| m.len()).unwrap_or(0) == 0 {
        assert!(t0.elapsed() < Duration::from_secs(20), "Cmder was not opened");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let argv = std::fs::read_to_string(&opened).unwrap();
    assert!(argv.starts_with("cmder ") && argv.contains("Cmder.exe"), "{argv}");
}
