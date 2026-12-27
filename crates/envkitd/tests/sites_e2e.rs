//! A PHP version per site and dev-server sites, end to end with the real
//! daemon, nginx and the distro's PHP-FPM versions (needs a container with 8.2, 8.3 and 8.4).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use envkitd::client::Client;
use serde_json::{json, Value};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Daemon(Child);
impl Daemon {
    fn spawn(data: &Path, home: &Path) -> Daemon {
        let child = Command::new(env!("CARGO_BIN_EXE_envkitd")).env("ENVKIT_DATA_DIR", data).env("HOME", home).env("ENVKIT_LOG", "warn").env("ENVKIT_LIVE_RELOAD_PORT", free_port().to_string()).spawn().unwrap();
        let sock = data.join("run/envkitd.sock");
        let until = Instant::now() + Duration::from_secs(10);
        while !sock.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        Daemon(child)
    }
    fn terminate(mut self) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let until = Instant::now() + Duration::from_secs(60);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("daemon did not exit after SIGTERM");
    }
}
/// A failed test ends here: the daemon gets the time to stop the servers it started.
impl Drop for Daemon {
    fn drop(&mut self) {
        if let Ok(Some(_)) = self.0.try_wait() {
            return;
        }
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(self.0.id() as i32), nix::sys::signal::Signal::SIGTERM);
        let until = Instant::now() + Duration::from_secs(30);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.0.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn alive(pid: u64) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    !stat.is_empty() && !stat.rsplit_once(')').map(|(_, r)| r.trim_start().starts_with('Z')).unwrap_or(true)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn php_per_site_and_dev_servers() {
    let fpms: Vec<_> = ["8.2", "8.3", "8.4"].iter().filter(|v| Path::new(&format!("/usr/sbin/php-fpm{v}")).exists()).collect();
    if fpms.len() < 2 || !Path::new("/usr/bin/node").exists() || !Path::new("/usr/sbin/nginx").exists() {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
        eprintln!("SKIP: needs the M3 container (two PHP-FPM versions, node, nginx)");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let (legacy, app) = (home.join("Sites/legacy"), home.join("Sites/app"));
    for d in [&legacy, &app, &data] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (http, https, fpm) = (free_port(), free_port(), free_port());
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n[services.redis]\nport = {}\n[services.mysql]\nport = {}\n[services.postgres]\nport = {}\n[services.mailpit]\nport = {}\nui_port = {}\n", free_port(), free_port(), free_port(), free_port(), free_port()),
    )
    .unwrap();
    std::fs::write(legacy.join("index.php"), "<?php echo PHP_MAJOR_VERSION . '.' . PHP_MINOR_VERSION;").unwrap();
    // A dev server that binds "localhost" (::1 on Node 17+) and reports what it was sent.
    std::fs::write(
        app.join("server.js"),
        "require('http').createServer((q, r) => r.end(`dev host=${q.headers.host} fwd=${q.headers['x-forwarded-host']} url=${q.url}`)).listen(process.env.PORT, 'localhost');\n",
    )
    .unwrap();

    let daemon = Daemon::spawn(&data, &home);
    let c = Client::connect(&data.join("run/envkitd.sock"), None).await.unwrap();
    let ca = data.join("certs/ca.crt");
    let get = |host: &str, path: &str| {
        let out = Command::new("curl")
            .args(["-sS", "--max-time", "15", "--cacert"])
            .arg(&ca)
            .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), &format!("https://{host}:{https}{path}")])
            .output()
            .unwrap();
        assert!(out.status.success(), "{host}{path}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).to_string()
    };

    // PHP versions: the highest is the default `php` service, the others get sticky ports.
    let versions = c.call("php.versions", json!({})).await.unwrap();
    let vs = versions.as_array().unwrap();
    assert_eq!(vs.len(), fpms.len(), "{versions}");
    let default = vs.iter().find(|v| v["default"] == true).unwrap()["version"].as_str().unwrap().to_string();
    assert_eq!(default, **fpms.last().unwrap());
    let oldest = vs[0]["version"].as_str().unwrap().to_string();
    assert_ne!(vs[0]["port"], json!(fpm));
    let cfg_text = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(cfg_text.contains("[services.php.isolated_ports]"), "{cfg_text}");

    // An idle extra version has no conf folder until its pool first runs: its Settings tab
    // seeds php.ini instead of failing with "cannot find the path".
    let idle_ini = data.join("conf").join(format!("php-{oldest}")).join("php.ini");
    let _ = std::fs::remove_dir_all(idle_ini.parent().unwrap());
    let idle = c.call("php.settings", json!({ "version": oldest })).await.unwrap();
    assert!(idle_ini.is_file() && idle["settings"].is_object(), "{idle}");

    for id in ["php", "nginx"] {
        assert_eq!(c.call("services.start", json!({ "id": id })).await.unwrap()["state"], "running");
    }
    c.call("sites.add", json!({ "name": "legacy", "root": legacy })).await.unwrap();
    assert_eq!(get("legacy.test", "/"), default);
    let set = c.call("sites.setPhp", json!({ "name": "legacy", "version": oldest })).await.unwrap();
    assert_eq!(set["service"]["state"], "running", "{set}");
    assert_eq!(get("legacy.test", "/"), oldest);
    assert!(c.call("sites.setPhp", json!({ "name": "legacy", "version": "5.6" })).await.is_err());
    assert_eq!(get("legacy.test", "/"), oldest, "a refused version changes nothing");
    // Services → PHP → "Move sites", then pinned back for the checks below.
    assert_eq!(c.call("services.movePhpSites", json!({ "from": oldest, "to": default })).await.unwrap(), json!({ "sitesMoved": 1 }));
    assert_eq!(get("legacy.test", "/"), default);
    assert!(c.call("services.movePhpSites", json!({ "from": default, "to": "5.6" })).await.is_err());
    c.call("sites.setPhp", json!({ "name": "legacy", "version": oldest })).await.unwrap();
    assert_eq!(get("legacy.test", "/"), oldest);
    let status = c.call("status", json!({})).await.unwrap();
    let extra = status["services"].as_array().unwrap().iter().find(|s| s["id"] == format!("php-{oldest}")).unwrap();
    assert_eq!(extra["state"], "running");
    assert!(extra["version"].as_str().unwrap().starts_with(&oldest));

    // PHP settings per version: saved to that version's php.ini, which restarts its running pool.
    std::fs::write(legacy.join("mem.php"), "<?php echo ini_get('memory_limit');").unwrap();
    let before = c.call("php.settings", json!({ "version": oldest })).await.unwrap();
    assert_eq!(before["version"], json!(oldest));
    assert!(before["iniPath"].as_str().unwrap().ends_with(&format!("php-{oldest}/php.ini")), "{before}");
    let saved = c.call("php.saveSettings", json!({ "version": oldest, "patch": { "memory_limit": "321M", "date.timezone": "UTC" } })).await.unwrap();
    assert_eq!((saved["settings"]["memory_limit"].as_str(), saved["settings"]["date.timezone"].as_str()), (Some("321M"), Some("UTC")), "{saved}");
    assert_eq!(get("legacy.test", "/mem.php"), "321M");
    let default_settings = c.call("php.settings", json!({})).await.unwrap();
    assert_ne!(default_settings["settings"]["memory_limit"], json!("321M"), "the default version has its own php.ini");
    assert_eq!(c.call("php.settings", json!({ "version": "5.6" })).await.unwrap(), json!(null));

    // PHP extensions of the older version: an add-on off and back on as its site sees it, an
    // unknown one refused, the recommended set; that version stopped and started by name; the
    // default restarted.
    std::fs::write(legacy.join("ext.php"), "<?php echo strtolower(implode(',', get_loaded_extensions()));").unwrap();
    let list = c.call("php.extensions", json!({ "version": oldest })).await.unwrap();
    assert!(list["iniPath"].as_str().unwrap().ends_with(&format!("php-{oldest}/php.ini")), "{list}");
    let exts = list["extensions"].as_array().unwrap();
    assert!(exts.iter().any(|e| e["builtin"] == true), "compiled-in modules are listed: {list}");
    let pick = ["mbstring", "sockets", "calendar", "exif", "bcmath", "fileinfo", "ctype"]
        .into_iter()
        .find(|n| exts.iter().any(|e| e["name"] == *n && e["builtin"] == false && e["enabled"] == true))
        .unwrap_or_else(|| panic!("no add-on extension to toggle: {list}"));
    let off = c.call("php.setExtension", json!({ "name": pick, "enabled": false, "version": oldest })).await.unwrap();
    assert_eq!(off["extensions"].as_array().unwrap().iter().find(|e| e["name"] == pick).unwrap()["enabled"], false, "{off}");
    assert!(!get("legacy.test", "/ext.php").split(',').any(|e| e == pick), "{pick} still loaded");
    c.call("php.setExtension", json!({ "name": pick, "enabled": true, "version": oldest })).await.unwrap();
    assert!(get("legacy.test", "/ext.php").split(',').any(|e| e == pick), "{pick} not loaded again");
    assert!(c.call("php.setExtension", json!({ "name": "no_such_ext", "enabled": true, "version": oldest })).await.is_err());
    // Extensions → Install (php.installPecl): Electron downloads PECL builds and the ionCube /
    // SourceGuardian loaders only for Windows (and SourceGuardian for macOS arm64); every other
    // OS gets its refusals, with php.ini and the extension list untouched.
    let ini_path = std::path::PathBuf::from(list["iniPath"].as_str().unwrap());
    let ini_before = std::fs::read_to_string(&ini_path).unwrap();
    let exts_before = c.call("php.extensions", json!({ "version": oldest })).await.unwrap();
    let refused = |name: &'static str| {
        let (c, oldest) = (&c, &oldest);
        async move { c.call("php.installPecl", json!({ "name": name, "version": oldest })).await.unwrap_err().message }
    };
    // Linux names its own way (the system's php-<ext> packages); macOS gets Electron's text.
    let pecl_refusal = if cfg!(target_os = "linux") { envkit_core::services::pecl::PECL_LINUX } else { envkit_core::services::pecl::PECL_WINDOWS_ONLY };
    assert_eq!(refused("redis").await, pecl_refusal);
    assert_eq!(refused("no_such_ext").await, pecl_refusal);
    assert_eq!(refused("ioncube").await, envkit_core::services::ioncube::IONCUBE_WINDOWS_ONLY);
    assert_eq!(refused("sourceguardian").await, "SourceGuardian loader is only available for Windows x64 and macOS on Apple Silicon in EnvKit.");
    assert_eq!(c.call("php.installPecl", json!({ "name": "redis", "version": "5.6" })).await.unwrap_err().message, "PHP 5.6 is not installed");
    assert_eq!(c.call("php.peclInstallable", json!({ "version": oldest })).await.unwrap(), json!(null));
    assert_eq!(std::fs::read_to_string(&ini_path).unwrap(), ini_before);
    assert_eq!(c.call("php.extensions", json!({ "version": oldest })).await.unwrap(), exts_before);
    common::mcp_php_round(&c, pick, Some(&oldest)).await;
    common::doctor_http_round(&c, "legacy").await;
    common::nginx_settings_round(&c, &data, &|n| common::post_status(&["curl"], &ca, "legacy.test", https, n)).await;
    common::site_state_round(&c, &data, "legacy", &|n| common::post_status(&["curl"], &ca, "legacy.test", https, n)).await;
    common::wake_listener_round(&c, &data, "legacy", &|h, p| common::get_body(&["curl"], &ca, h, https, p), &|n| common::post_status(&["curl"], &ca, "legacy.test", https, n)).await;
    common::proxy_and_docroot_round(&c, &data, "legacy", &legacy, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    common::domain_round(&c, &data, "legacy", &legacy, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    common::lan_round(&c, &data, "legacy", http, &["curl"]).await;
    common::log_paths_round(&c, &home).await;
    common::live_reload_round(&c, &data, "legacy", &["curl"], &ca, https).await;
    common::custom_config_round(&c, &data, "legacy", &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    common::rewrite_round(&c, &data, "legacy", http, https, &|h, p| common::get_body(&["curl"], &ca, h, https, p), &|h, p| common::http_head(&["curl"], h, http, p)).await;
    common::tld_round(&c, &data, "legacy", &legacy, &|h, p| common::get_body(&["curl"], &ca, h, https, p)).await;
    let builtin = exts.iter().find(|e| e["builtin"] == true).unwrap()["name"].as_str().unwrap().to_string();
    assert!(c.call("php.setExtension", json!({ "name": builtin, "enabled": false, "version": oldest })).await.is_err(), "a compiled-in module can't be turned off");
    c.call("php.enableRecommended", json!({ "version": oldest })).await.unwrap();
    assert_eq!(c.call("php.extensions", json!({ "version": "5.6" })).await.unwrap(), json!(null));
    let state_of = |v: &Value, ver: &str| v.as_array().unwrap().iter().find(|p| p["version"] == ver).unwrap()["state"].clone();
    assert_eq!(state_of(&c.call("php.stopVersion", json!({ "version": oldest })).await.unwrap(), &oldest), "stopped");
    assert_eq!(state_of(&c.call("php.startVersion", json!({ "version": oldest })).await.unwrap(), &oldest), "running");
    assert_eq!(get("legacy.test", "/mem.php"), "321M");
    assert_eq!(state_of(&c.call("php.restart", json!({})).await.unwrap(), &default), "running");
    assert!(c.call("php.startVersion", json!({ "version": "5.6" })).await.is_err());

    // Dev server: proxied with upgrades, the upstream gets its own Host.
    c.call("sites.add", json!({ "name": "app", "root": app })).await.unwrap();
    let mysql_port = status["ports"]["mysql"].as_u64().unwrap();
    assert!(c.call("sites.setDevServer", json!({ "name": "app", "port": mysql_port, "command": "node server.js" })).await.is_err());
    let dev_port = free_port();
    let d = c.call("sites.setDevServer", json!({ "name": "app", "port": dev_port, "command": "node server.js" })).await.unwrap();
    assert_eq!(d["devServer"]["state"], "running", "{d}");
    let dev_pid = d["devServer"]["pid"].as_u64().unwrap();
    assert_eq!(get("app.test", "/x?y=1"), format!("dev host=localhost:{dev_port} fwd=app.test url=/x?y=1"));
    let sites = c.call("sites.list", json!({})).await.unwrap();
    let app_site = sites.as_array().unwrap().iter().find(|s| s["name"] == "app").unwrap();
    assert_eq!(app_site["devServer"]["state"], "running");
    assert_eq!(app_site["proxyPort"], json!(dev_port));
    // The Electron app's MCP tool: the proxy target moves, the command stays.
    let other = free_port();
    // As in Electron, only a reverse-proxy site (no command EnvKit runs) has a target port.
    let e = c.call("set_site_proxy_port", json!({ "name": "app", "port": other.to_string() })).await.unwrap_err();
    assert!(e.message.contains("Only reverse-proxy sites have a target port"), "{}", e.message);
    assert!(c.call("set_site_proxy_port", json!({ "name": "legacy", "port": dev_port })).await.is_err(), "not a proxy site");
    // The dev server's own controls: stopped until restarted, then back on its port.
    let st = c.call("sites.stopDevServer", json!({ "name": "app" })).await.unwrap();
    assert_eq!(st["state"], "stopped", "{st}");
    let st = c.call("sites.restartDevServer", json!({ "name": "app" })).await.unwrap();
    assert_eq!(st["state"], "running", "{st}");
    let s = c.call("restart_dev_server", json!({ "name": "app" })).await.unwrap();
    assert_eq!(s["devServer"]["state"], "running", "{s}");
    assert_eq!(get("app.test", "/x?y=1"), format!("dev host=localhost:{dev_port} fwd=app.test url=/x?y=1"));

    // Daemon restart: Start all brings back the extra PHP pool and the dev server.
    drop(c);
    daemon.terminate();
    assert!(!alive(dev_pid), "dev server outlived the daemon");
    let daemon = Daemon::spawn(&data, &home);
    let c = Client::connect(&data.join("run/envkitd.sock"), None).await.unwrap();
    let started: Vec<Value> = serde_json::from_value(c.call("services.startAll", json!({})).await.unwrap()).unwrap();
    for id in [format!("php-{oldest}"), "site-app".to_string()] {
        let s = started.iter().find(|s| s["id"] == id.as_str()).unwrap_or_else(|| panic!("{id} not started: {started:?}"));
        assert_eq!(s["state"], "running", "{s}");
    }
    assert_eq!(get("legacy.test", "/"), oldest);
    assert!(get("app.test", "/").starts_with("dev host="));
    let stopped: Vec<Value> = serde_json::from_value(c.call("services.stopAll", json!({})).await.unwrap()).unwrap();
    assert!(stopped.iter().all(|s| s["state"] != "running"), "Stop all: {stopped:?}");
    let started: Vec<Value> = serde_json::from_value(c.call("services.startAll", json!({})).await.unwrap()).unwrap();
    assert!(started.iter().any(|s| s["id"] == "site-app" && s["state"] == "running"), "{started:?}");
    assert!(get("app.test", "/").starts_with("dev host="));
    common::services_off_round(&c, &data).await;

    // Back to PHP: the dev server stops; removing a site stops its dev server too.
    let pid2 = c.call("sites.list", json!({})).await.unwrap().as_array().unwrap().iter().find(|s| s["name"] == "app").unwrap()["devServer"]["pid"].as_u64().unwrap();
    c.call("sites.setDevServer", json!({ "name": "app", "port": null })).await.unwrap();
    assert!(!alive(pid2), "dev server still running after clearing it");
    std::fs::write(app.join("index.php"), "<?php echo 'php again';").unwrap();
    assert_eq!(get("app.test", "/"), "php again");
    let d = c.call("sites.setDevServer", json!({ "name": "app", "port": dev_port, "command": "node server.js" })).await.unwrap();
    let pid3 = d["devServer"]["pid"].as_u64().unwrap();
    c.call("sites.remove", json!({ "name": "app" })).await.unwrap();
    assert!(!alive(pid3), "dev server still running after removing its site");

    drop(c);
    daemon.terminate();
}
