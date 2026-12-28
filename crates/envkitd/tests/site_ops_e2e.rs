//! Per-site operations that need no running service, through the real daemon on every OS.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::json;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn site_env_files() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    std::fs::write(root.join(".env.testing"), "DB=testing\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();

    let files = c.call("sites.envList", json!({ "name": "shop" })).await.unwrap();
    assert_eq!(files, json!([".env", ".env.example", ".env.testing"]));
    assert_eq!(c.call("sites.envRead", json!({ "name": "shop", "file": ".env" })).await.unwrap(), json!(""));
    assert_eq!(c.call("sites.envRead", json!({ "name": "shop", "file": ".env.testing" })).await.unwrap(), json!("DB=testing\n"));

    let w = c.call("sites.envWrite", json!({ "name": "shop", "file": ".env.testing", "content": "DB=other\n" })).await.unwrap();
    let backup = w["backup"].as_str().unwrap();
    assert!(std::path::Path::new(backup).starts_with(data.join("env-backups").join("shop")), "{w}");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "DB=testing\n");
    assert_eq!(std::fs::read_to_string(root.join(".env.testing")).unwrap(), "DB=other\n");

    for bad in ["../x", ".env/../../x", "config.php"] {
        assert!(c.call("sites.envRead", json!({ "name": "shop", "file": bad })).await.is_err(), "{bad}");
        assert!(c.call("sites.envWrite", json!({ "name": "shop", "file": bad, "content": "" })).await.is_err(), "{bad}");
    }
    assert!(c.call("sites.envList", json!({ "name": "nope" })).await.is_err());

    // The Electron app's MCP info tools: help, config, paths, and a diagnosis of a service
    // that isn't installed (names the binary it looks for, changes nothing).
    let h = c.call("help", json!({ "topic": "editor" })).await.unwrap();
    assert!(h["topics"].as_array().unwrap().iter().any(|t| t["id"] == "editor"), "{h}");
    assert!(c.call("help", json!({})).await.unwrap()["index"].as_array().unwrap().len() >= 30);
    let cfg = c.call("config", json!({})).await.unwrap();
    assert_eq!(cfg["tld"], "test", "{cfg}");
    let p = c.call("paths", json!({})).await.unwrap();
    assert_eq!(std::path::PathBuf::from(p["dataDir"].as_str().unwrap()), data, "{p}");
    assert_eq!(std::path::PathBuf::from(p["configPath"].as_str().unwrap()), data.join("config.toml"));
    assert!(p["hostsPath"].as_str().unwrap().ends_with("hosts"), "{p}");
    let d = c.call("diagnose_service", json!({ "name": "redis" })).await.unwrap();
    assert_eq!((d["service"].clone(), d["running"].clone()), (json!("redis"), json!(false)), "{d}");
    assert!(c.call("diagnose_service", json!({ "name": "nope" })).await.is_err());

    // The Electron app's MCP site tools: add (name from the folder), list, remove.
    let blog = home.join("Sites").join("blog");
    std::fs::create_dir_all(&blog).unwrap();
    let sites = c.call("add_site", json!({ "path": blog })).await.unwrap();
    assert!(sites.as_array().unwrap().iter().any(|s| s["name"] == "blog"), "{sites}");
    assert_eq!(c.call("list_sites", json!({})).await.unwrap().as_array().unwrap().len(), 2);
    let sites = c.call("remove_site", json!({ "name": "blog" })).await.unwrap();
    assert!(!sites.as_array().unwrap().iter().any(|s| s["name"] == "blog") && blog.is_dir(), "{sites}");
    // With delete_files the folder goes too.
    c.call("add_site", json!({ "path": blog })).await.unwrap();
    let r = c.call("remove_site", json!({ "name": "blog", "delete_files": true })).await.unwrap();
    assert_eq!((r["deletedRoot"].clone(), r["errors"].clone()), (json!(blog), json!([])), "{r}");
    assert!(!blog.exists());
}

/// The Sites page's metadata through the real daemon: favorite, group (normalized, renamed for
/// every site in it, dissolved), notes and sleep suggestions land in sites.json as Electron
/// writes them, and the MCP set_site_group tool answers with the site.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn site_favorite_group_notes() {
    use serde_json::Value;
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    for name in ["one", "two", "three"] {
        let root = home.join("Sites").join(name);
        std::fs::create_dir_all(&root).unwrap();
        c.call("sites.add", json!({ "name": name, "root": root })).await.unwrap();
    }
    let row = |v: &Value, name: &str| v.as_array().unwrap().iter().find(|s| s["name"] == name).cloned().unwrap();
    let on_disk = || -> Value { serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap() };

    let v = c.call("sites.setMeta", json!({ "name": "one", "patch": { "favorite": true, "group": "  Client   work ", "notes": "Staging creds in 1Password.  \r\n" } })).await.unwrap();
    let one = row(&v, "one");
    assert_eq!((one["favorite"].clone(), one["group"].as_str(), one["notes"].as_str()), (json!(true), Some("Client work"), Some("Staging creds in 1Password.")), "{v}");
    let d = row(&on_disk(), "one");
    assert_eq!((d["favorite"].clone(), d["group"].clone(), d["notes"].clone()), (json!(true), json!("Client work"), json!("Staging creds in 1Password.")), "{d}");
    assert!(row(&on_disk(), "two").get("favorite").is_none(), "an untouched site gets no new keys");

    let s = c.call("set_site_group", json!({ "name": "two", "group": "Client work" })).await.unwrap();
    assert_eq!((s["name"].as_str(), s["group"].as_str()), (Some("two"), Some("Client work")), "{s}");
    let e = c.call("sites.setMeta", json!({ "name": "three", "patch": { "group": "x".repeat(41) } })).await.unwrap_err();
    assert!(e.message.contains("40 characters or fewer"), "{}", e.message);
    let e = c.call("sites.setMeta", json!({ "name": "nope", "patch": { "favorite": true } })).await.unwrap_err();
    assert!(e.message.contains("Site not found: nope"), "{}", e.message);

    let v = c.call("sites.renameGroup", json!({ "from": "client work", "to": "Agency" })).await.unwrap();
    assert_eq!(row(&v, "one")["group"], "Client work", "titles match exactly (case too), as in Electron: {v}");
    let v = c.call("sites.renameGroup", json!({ "from": "Client work", "to": "Agency" })).await.unwrap();
    assert_eq!((row(&v, "one")["group"].as_str(), row(&v, "two")["group"].as_str(), row(&v, "three")["group"].clone()), (Some("Agency"), Some("Agency"), Value::Null), "{v}");
    let v = c.call("sites.renameGroup", json!({ "from": "Agency", "to": null })).await.unwrap();
    assert!(row(&v, "one")["group"].is_null() && row(&v, "two")["group"].is_null(), "{v}");
    assert!(row(&on_disk(), "one").get("group").is_none(), "a dissolved group's key is removed");
    assert!(c.call("sites.renameGroup", json!({ "from": "  " })).await.unwrap_err().message.contains("Group name is required"));

    let v = c.call("sites.setMeta", json!({ "name": "one", "patch": { "favorite": false, "notes": null, "sleep_suggest": false } })).await.unwrap();
    let one = row(&v, "one");
    assert_eq!((one["favorite"].clone(), one["notes"].clone(), one["sleep_suggest"].clone()), (json!(false), Value::Null, json!(false)), "{v}");
    let d = row(&on_disk(), "one");
    assert_eq!((d["favorite"].clone(), d.get("notes").is_none(), d["sleep_suggest"].clone()), (json!(false), true, json!(false)), "{d}");
}

/// Settings → Ports and the hosts status through the real daemon (no service running): every
/// port read, valid ones saved to config.toml (the unmodelled services' too, byte-safe), a PHP
/// port in Xdebug's range refused; hosts.status against a hosts file of the test's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ports_and_hosts_status() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "# mine\n[general]\ntld = \"test\"\nmanage_hosts = false\n\n[services.memcached]\nport = 11300 # keep me\n").unwrap();
    let hosts = tmp.path().join("hosts");
    std::fs::write(&hosts, "127.0.0.1 localhost\n# BEGIN envkit\n127.0.0.1 one.test\n127.0.0.1 gone.test\n# END envkit\n::1 one.test\n").unwrap();
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_HOSTS_FILE", &hosts)]).await;

    let p = c.call("ports.get", json!({})).await.unwrap();
    assert_eq!((p["memcached"].clone(), p["apacheHttp"].clone(), p["mongodb"].clone()), (json!(11300), json!(80), json!(27017)), "{p}");
    for k in ["nginxHttp", "nginxSsl", "php", "mysql", "postgres", "redis", "mailpitSmtp", "mailpitUi", "valkey", "rustfsConsole"] {
        assert!(p[k].as_u64().is_some_and(|v| v > 0), "{k}: {p}");
    }
    let e = c.call("ports.set", json!({ "patch": { "php": 9050 } })).await.unwrap_err();
    assert!(e.message.contains("outside 9001–9100"), "{}", e.message);
    let p = c.call("ports.set", json!({ "patch": { "redis": 6390, "mysql": 3307, "memcached": 11400, "mercure": 3701, "valkey": 0, "php": 9200 } })).await.unwrap();
    assert_eq!((p["redis"].clone(), p["mysql"].clone(), p["memcached"].clone(), p["mercure"].clone(), p["valkey"].clone(), p["php"].clone()), (json!(6390), json!(3307), json!(11400), json!(3701), json!(6380), json!(9200)), "{p}");
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(toml.starts_with("# mine\n") && toml.contains("port = 11400 # keep me") && toml.contains("[services.mercure]"), "{toml}");
    assert_eq!(c.call("ports.get", json!({})).await.unwrap()["redis"], 6390);

    for name in ["one", "two"] {
        let root = home.join("Sites").join(name);
        std::fs::create_dir_all(&root).unwrap();
        c.call("sites.add", json!({ "name": name, "root": root })).await.unwrap();
    }
    let h = c.call("hosts.status", json!({})).await.unwrap();
    assert_eq!((h["missing"].clone(), h["extra"].clone(), h["complete"].clone()), (json!(["two.test"]), json!(["gone.test"]), json!(false)), "{h}");
    c.call("sites.setEnabled", json!({ "name": "two", "enabled": false })).await.unwrap();
    let h = c.call("hosts.status", json!({})).await.unwrap();
    assert_eq!((h["hostnames"].clone(), h["missing"].clone()), (json!(["one.test"]), json!([])), "a disabled site's name isn't wanted: {h}");

    // Names the Electron app wrote (a site called `my_app` answers on `myapp.test`:
    // Electron's siteHostSlug drops the `_`, #215). A real
    // domain is not written by this build but its line is still wanted (never "extra"), and a
    // TLD whose names could not be written is refused instead of saved.
    let root = home.join("Sites").join("my_app");
    std::fs::create_dir_all(&root).unwrap();
    c.call("sites.add", json!({ "name": "my_app", "root": root })).await.unwrap();
    c.call("sites.setDomain", json!({ "name": "one", "domain": "api.example.com", "allowPublic": false })).await.unwrap();
    std::fs::write(&hosts, "127.0.0.1 localhost\n# BEGIN envkit\n127.0.0.1 api.example.com\n127.0.0.1 myapp.test\n127.0.0.1 gone.test\n# END envkit\n").unwrap();
    let h = c.call("hosts.status", json!({})).await.unwrap();
    // A real domain saved without "Use on this computer" (allowPublic false) is not wanted at all
    // since 1.0.12: its old line is extra, so a sync removes it.
    assert_eq!((h["hostnames"].clone(), h["skipped"].clone(), h["missing"].clone(), h["extra"].clone()), (json!(["myapp.test"]), json!([]), json!([]), json!(["api.example.com", "gone.test"])), "{h}");
    for bad in ["com", "io", "example.com"] {
        let e = c.call("general.setTld", json!({ "tld": bad })).await.unwrap_err();
        assert!(e.message.contains(&format!("\".{bad}\" can't be the site TLD")), "{}", e.message);
    }
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("tld = \"test\""), "a refused TLD is not saved");
    let st = c.call("general.setTld", json!({ "tld": ".Dev" })).await.unwrap_or_else(|e| panic!("setTld dev: {}", e.message));
    assert_eq!(st["tld"], "dev", "{st}");
    let h = c.call("hosts.status", json!({})).await.unwrap();
    assert_eq!((h["hostnames"].clone(), h["skipped"].clone()), (json!(["myapp.dev"]), json!([])), "the configured TLD is one the helper writes: {h}");
}

/// The "Open … in editor" buttons: the env editor (NGINX_EDITOR falls back to PHP_EDITOR, and
/// redis.conf goes through NGINX's, as in Electron) gets the rendered file's path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_config_in_the_env_editor() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    // Each call writes "<file>.opened" (two editors start at once, so no shared output file).
    let editor = if cfg!(windows) {
        let p = tmp.path().join("editor.cmd");
        std::fs::write(&p, "@echo %~1> \"%~1.opened\"\r\n").unwrap();
        p
    } else {
        let p = tmp.path().join("editor.sh");
        std::fs::write(&p, "#!/bin/sh\necho \"$1\" > \"$1.opened\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    };
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_PHP_EDITOR", &editor)]).await;

    for kind in ["nginx", "redis"] {
        let r = c.call("config.open", json!({ "kind": kind })).await.unwrap_or_else(|e| panic!("{kind}: {}", e.message));
        let path = r["path"].as_str().unwrap().to_string();
        assert!(std::path::Path::new(&path).is_file() && path.ends_with(&format!("{kind}.conf")), "{r}");
        let marker = format!("{path}.opened");
        let mut got = String::new();
        for _ in 0..100 {
            got = std::fs::read_to_string(&marker).unwrap_or_default();
            if !got.trim().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert_eq!(got.trim(), path, "{kind}");
    }
    let e = c.call("config.open", json!({ "kind": "php", "version": "5.6" })).await.unwrap_err();
    assert!(e.message.contains("not installed"), "{}", e.message);
    let e = c.call("config.open", json!({ "kind": "mysql", "version": "1.0" })).await.unwrap_err();
    assert!(e.message.contains("not installed"), "{}", e.message);
    // Each database's own config file (my.ini, postgresql.conf) should open
    // from the app. PostgreSQL's kind exists; before its first start there is no cluster yet, so the answer says to start it instead of "no config file".
    let e = c.call("config.open", json!({ "kind": "postgres" })).await.unwrap_err();
    assert!(e.message.contains("postgresql.conf not found") && e.message.contains("start PostgreSQL once"), "{}", e.message);
    assert!(c.call("config.open", json!({ "kind": "nope" })).await.unwrap_err().message.contains("no config file"));
}

/// Electron's park() is retired: the API stays and always answers with the same message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn park_is_refused_like_electron() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    for args in [json!({ "directory": home }), json!({})] {
        let e = c.call("park", args).await.unwrap_err();
        assert_eq!(e.message, "Park folder is no longer used. Add projects from Sites → New Laravel or Link existing.");
    }
    assert_eq!(c.call("status", json!({})).await.unwrap()["sites"], json!([]), "nothing was registered");
}

/// Electron's php.cgiWorkers / php.setCgiWorkers: per-version count in
/// `[services.php.cgi_workers]`, 1-32, null back to the default, the table gone when empty.
#[tokio::test]
async fn php_cgi_workers_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = home.join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();

    let info = c.call("php.cgiWorkers", json!({})).await.unwrap();
    assert_eq!(info["workers"], 4);
    assert_eq!((info["default"].clone(), info["min"].clone(), info["max"].clone()), (json!(4), json!(1), json!(32)));
    assert_eq!(info["isDefault"], true);
    assert_eq!(info["custom"], false);
    assert_eq!(info["applies"], cfg!(windows));
    assert_eq!(info["sites"], json!(["shop"]), "an unpinned site uses the default version's pool");

    let set = c.call("php.setCgiWorkers", json!({ "version": "8.4.1", "workers": 12 })).await.unwrap();
    assert_eq!((set["version"].clone(), set["workers"].clone(), set["custom"].clone()), (json!("8.4.1"), json!(12), json!(true)));
    assert_eq!(set["sites"], json!([]), "nothing is pinned to 8.4.1");
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(toml.contains("[services.php.cgi_workers]") && toml.contains("\"8.4.1\" = 12"), "{toml}");

    for bad in [json!(0), json!(33), json!(2.5), json!("8")] {
        let e = c.call("php.setCgiWorkers", json!({ "version": "8.4.1", "workers": bad })).await.unwrap_err();
        assert_eq!(e.message, "PHP workers must be a whole number from 1 to 32.", "{bad}");
    }
    assert_eq!(c.call("php.cgiWorkers", json!({ "version": "8.4.1" })).await.unwrap()["workers"], 12, "a refused value changes nothing");

    let back = c.call("php.setCgiWorkers", json!({ "version": "8.4.1", "workers": null })).await.unwrap();
    assert_eq!((back["workers"].clone(), back["custom"].clone()), (json!(4), json!(false)));
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(!toml.contains("cgi_workers"), "an empty table is removed: {toml}");

    // The MCP tools answer the same.
    let m = c.call("set_php_cgi_workers", json!({ "version": "8.3.2", "workers": 3 })).await.unwrap();
    assert_eq!((m["version"].clone(), m["workers"].clone()), (json!("8.3.2"), json!(3)));
    assert_eq!(c.call("php_cgi_workers", json!({ "version": "8.3.2" })).await.unwrap()["workers"], 3);
    c.call("set_php_cgi_workers", json!({ "version": "8.3.2", "workers": null })).await.unwrap();
}

/// Electron's services:killCompeting with real processes: a web server inside a XAMPP folder
/// is ended; the same name elsewhere and a database server inside the stack keep running.
/// `ENVKIT_TEST_COMPETING_ROOT` keeps it to this test's folder (never a real stack here).
#[tokio::test]
async fn kill_competing_ends_only_a_stack_web_server() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, root) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("stacks"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (sleeper, args): (std::path::PathBuf, Vec<&str>) = if cfg!(windows) {
        (std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32").join("PING.EXE"), vec!["-n", "120", "127.0.0.1"])
    } else {
        (["/bin/sleep", "/usr/bin/sleep"].iter().map(std::path::PathBuf::from).find(|p| p.exists()).unwrap(), vec!["120"])
    };
    let exe = |n: &str| if cfg!(windows) { format!("{n}.exe") } else { n.to_string() };
    let start = |dir: std::path::PathBuf, name: &str| {
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join(exe(name));
        std::fs::copy(&sleeper, &bin).unwrap();
        if cfg!(target_os = "macos") {
            // A copied Apple binary is killed at launch (its signature no longer fits): sign ad hoc.
            assert!(std::process::Command::new("/usr/bin/codesign").args(["-f", "-s", "-"]).arg(&bin).output().unwrap().status.success());
        }
        // Linux: a just-written binary can fail exec with ETXTBSY while another test thread's
        // fork still holds the copy's write handle for a moment (rust-lang/rust#114554).
        let mut tries = 0;
        loop {
            match std::process::Command::new(&bin).args(&args).stdout(std::process::Stdio::null()).spawn() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                r => break r.unwrap(),
            }
        }
    };
    let mut web = start(root.join("xampp").join("nginx"), "nginx");
    let mut db = start(root.join("xampp").join("mysql").join("bin"), "mysqld");
    let mut own = start(root.join("tools").join("nginx"), "nginx");
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_COMPETING_ROOT", &root)]).await;

    let killed = c.call("services.killCompeting", json!({})).await.unwrap();
    let pids: Vec<u64> = killed.as_array().unwrap().iter().map(|k| k["pid"].as_u64().unwrap()).collect();
    assert_eq!(pids, [web.id() as u64], "{killed}");
    assert_eq!(killed[0]["name"], json!(exe("nginx")));
    assert!(killed[0]["path"].as_str().unwrap().to_lowercase().contains("xampp"), "{killed}");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while web.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < until, "the stack's nginx is still running");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(db.try_wait().unwrap().is_none(), "a database server is never ended");
    assert!(own.try_wait().unwrap().is_none(), "the same name outside a stack folder is left");
    assert_eq!(c.call("services.killCompeting", json!({})).await.unwrap(), json!([]), "nothing left to end");
    for ch in [&mut db, &mut own] {
        let _ = ch.kill();
        let _ = ch.wait();
    }
}

/// Electron's sites:setFramework: detected from the files, stored when set (sites.json
/// `framework`), cleared back to detection; an unknown name is refused; the rewrite default follows it.
#[tokio::test]
async fn framework_is_detected_and_can_be_overridden() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = home.join("blog");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("artisan"), "<?php").unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    let row = |v: &serde_json::Value| v.as_array().unwrap().iter().find(|s| s["name"] == "blog").cloned().unwrap();
    let record = || -> serde_json::Value {
        let rec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("sites.json")).unwrap()).unwrap();
        rec.as_array().unwrap().iter().find(|s| s["name"] == "blog").cloned().unwrap()
    };
    c.call("sites.add", json!({ "name": "blog", "root": root })).await.unwrap();
    let v = c.call("sites.list", json!({})).await.unwrap();
    assert_eq!((row(&v)["framework"].clone(), row(&v)["frameworkStored"].clone()), (json!("laravel"), json!(null)));
    let conf = || std::fs::read_to_string(data.join("conf").join("nginx").join("nginx.conf")).unwrap_or_default();

    let v = c.call("sites.setFramework", json!({ "name": "blog", "framework": "wordpress" })).await.unwrap();
    assert_eq!(row(&v)["framework"], "wordpress");
    assert_eq!(record()["framework"], "wordpress");
    if !conf().is_empty() {
        assert!(conf().contains("/index.php?$args;"), "WordPress's try_files once the framework says so");
    }
    let e = c.call("sites.setFramework", json!({ "name": "blog", "framework": "rails" })).await.unwrap_err();
    assert!(e.message.starts_with("Unknown framework: rails"), "{}", e.message);
    assert_eq!(record()["framework"], "wordpress", "unchanged");
    // The window's name for `generic`.
    let m = c.call("set_site_framework", json!({ "name": "blog", "framework": "static" })).await.unwrap();
    assert_eq!(m["framework"], "generic", "{m}");
    let m = c.call("set_site_framework", json!({ "name": "blog", "framework": "" })).await.unwrap();
    assert_eq!(m["framework"], "laravel", "{m}");
    assert!(record().get("framework").is_none(), "{}", record());
    assert!(c.call("sites.setFramework", json!({ "name": "nope", "framework": "node" })).await.is_err());
}

/// Settings → Folders (Electron's getAppPaths, setProjectsDir and the project roots): the
/// paths, a custom projects folder and back, extra roots with every refusal, kept in config.toml.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "# mine\n[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    let path = |v: &serde_json::Value| std::path::PathBuf::from(v.as_str().unwrap());

    let p = c.call("settings.paths", json!({})).await.unwrap();
    assert_eq!((path(&p["dataDir"]), path(&p["configPath"]), path(&p["projectsDir"]), path(&p["logsDir"])), (data.clone(), data.join("config.toml"), data.join("projects"), data.join("logs")), "{p}");
    assert!(p["hostsPath"].as_str().unwrap().ends_with("hosts"), "{p}");

    let work = home.join("Work");
    let p = c.call("settings.setProjectsDir", json!({ "dir": work.join(".").join("www") })).await.unwrap();
    assert_eq!(path(&p["projectsDir"]), work.join("www"));
    assert!(work.join("www").is_dir(), "created");
    let exe_dir = common::envkitd().parent().unwrap().to_path_buf();
    let e = c.call("settings.setProjectsDir", json!({ "dir": exe_dir.join("www") })).await.unwrap_err();
    assert!(e.message.contains("is inside EnvKit's install folder"), "{}", e.message);

    let roots = || async { c.call("settings.listProjectRoots", json!({})).await.unwrap() };
    let (a, b) = (home.join("A"), home.join("B"));
    for d in [&a, &b, &a.join("inner")] {
        std::fs::create_dir_all(d).unwrap();
    }
    c.call("settings.addProjectRoot", json!({ "dir": a })).await.unwrap();
    c.call("settings.addProjectRoot", json!({ "dir": b })).await.unwrap();
    let r = roots().await;
    assert_eq!((path(&r["primary"]), r["extra"].as_array().unwrap().iter().map(path).collect::<Vec<_>>()), (work.join("www"), vec![a.clone(), b.clone()]), "{r}");
    let refuse = |dir: std::path::PathBuf| {
        let c = &c;
        async move { c.call("settings.addProjectRoot", json!({ "dir": dir })).await.unwrap_err().message }
    };
    assert_eq!(refuse(a.clone()).await, "That folder is already a project root.");
    assert_eq!(refuse(a.join("inner")).await, "Project roots cannot nest inside each other.");
    assert_eq!(refuse(work.join("www")).await, "That folder is already a project root.");
    assert!(refuse(home.join("missing")).await.starts_with("Path not found: "));
    std::fs::create_dir_all(data.join("services").join("x")).unwrap();
    assert_eq!(refuse(data.join("services").join("x")).await, "Cannot add a project root inside EnvKit's services directory.");
    let toml = std::fs::read_to_string(data.join("config.toml")).unwrap();
    assert!(toml.starts_with("# mine\n") && toml.contains("extra_project_dirs = [") && toml.contains("projects_dir = "), "{toml}");

    c.call("settings.removeProjectRoot", json!({ "dir": a })).await.unwrap();
    c.call("settings.removeProjectRoot", json!({ "dir": a })).await.unwrap();
    assert_eq!(roots().await["extra"].as_array().unwrap().iter().map(path).collect::<Vec<_>>(), vec![b.clone()]);
    assert_eq!(c.call("settings.removeProjectRoot", json!({ "dir": " " })).await.unwrap_err().message, "Folder path is required.");

    // An extra root is a create target; anything else is refused before anything is made.
    let e = c.call("sites.createNode", json!({ "name": "x", "framework": "node", "targetDir": a })).await.unwrap_err();
    assert!(e.message.starts_with("Not a configured project root"), "{}", e.message);

    let p = c.call("settings.setProjectsDir", json!({ "dir": null })).await.unwrap();
    assert_eq!(path(&p["projectsDir"]), data.join("projects"));
    assert!(!std::fs::read_to_string(data.join("config.toml")).unwrap().contains("projects_dir = "), "the default is not written");
}

/// A site pinned to an older PHP: Composer in its new branch site, Artisan and package.json
/// scripts run on that PHP, not on the default one. A pin whose PHP is gone: Artisan says so,
/// Composer takes the default. Fake PHP installs (envkit-testsvc), nothing downloaded.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn composer_runs_on_the_parents_php() {
    if !common::test_tools::git() {
        return;
    }
    const PINNED: &str = "8.3.20";
    const DEFAULT: &str = "8.5.1";
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.php]\nport = {}\n", common::free_port())).unwrap();
    common::auto_park_off(&data);
    let php = data.join("services").join("php");
    for v in [PINNED, DEFAULT] {
        common::groupc_fake(&php.join(v), "php");
        common::groupc_fake(&php.join(v), "php-cgi");
    }
    let m = json!({ "php": { "version": DEFAULT, "path": php.join(DEFAULT), "installedAt": "2026-12-01T00:00:00.000Z" } });
    std::fs::write(data.join("services").join("manifest.json"), m.to_string()).unwrap();
    let ran = php.join("ran");
    std::fs::write(&ran, "").unwrap();
    let phar = envkit_core::services::composer::phar(&envkit_core::base::paths::DataDir::new(&data));
    std::fs::create_dir_all(phar.parent().unwrap()).unwrap();
    std::fs::write(&phar, "fake").unwrap();

    std::fs::write(root.join("artisan"), "<?php\n").unwrap();
    std::fs::write(root.join("composer.json"), r#"{"require":{"laravel/framework":"^12.0"}}"#).unwrap();
    std::fs::write(root.join("package.json"), r#"{"scripts":{"which-php":"where php > php.txt"}}"#).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(&root).args(["-c", "user.name=T", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);

    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();
    c.call("set_site_php_version", json!({ "name": "shop", "version": PINNED })).await.unwrap();
    let versions = |only: &str| -> Vec<String> { std::fs::read_to_string(&ran).unwrap().lines().filter(|l| l.contains(only)).map(|l| l.split(' ').next().unwrap().to_string()).collect() };

    std::fs::write(&ran, "").unwrap();
    c.call("sites.createWorktree", json!({ "name": "shop", "branch": "feature/login" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(versions("composer.phar"), [PINNED], "{}", std::fs::read_to_string(&ran).unwrap());

    std::fs::write(&ran, "").unwrap();
    c.call("sites.artisan", json!({ "name": "shop", "args": ["about"] })).await.unwrap();
    assert_eq!(versions("artisan about"), [PINNED], "{}", std::fs::read_to_string(&ran).unwrap());

    // A clone runs on the PHP its composer.json asks for, which the clone itself pinned.
    std::fs::write(root.join("composer.json"), r#"{"require":{"php":"~8.3.0","laravel/framework":"^12.0"}}"#).unwrap();
    git(&["commit", "-qam", "PHP 8.3"]);
    std::fs::write(&ran, "").unwrap();
    let url = root.to_string_lossy().replace('\\', "/");
    c.call("sites.cloneGit", json!({ "url": url, "name": "copy" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(versions("composer.phar"), [PINNED], "{}", std::fs::read_to_string(&ran).unwrap());

    c.call("sites.startScriptRun", json!({ "name": "shop", "script": "which-php" })).await.unwrap();
    let found = root.join("php.txt");
    common::until("the script's answer", || std::fs::read_to_string(&found).is_ok_and(|t| t.contains("php.exe"))).await;
    let first = std::fs::read_to_string(&found).unwrap().lines().next().unwrap().to_string();
    assert!(first.contains(PINNED), "the script's php: {first}");

    // The pinned PHP is gone (its folder deleted by hand).
    c.call("services.stop", json!({ "id": format!("php-{PINNED}") })).await.unwrap();
    std::fs::remove_dir_all(php.join(PINNED)).unwrap();
    let e = c.call("sites.artisan", json!({ "name": "shop", "args": ["about"] })).await.unwrap_err();
    assert!(e.message.contains(PINNED) && e.message.contains("is not installed"), "{}", e.message);
    std::fs::write(&ran, "").unwrap();
    c.call("sites.createWorktree", json!({ "name": "shop", "branch": "feature/two" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(versions("composer.phar"), [DEFAULT], "{}", std::fs::read_to_string(&ran).unwrap());
}

/// A Laravel project on Redis: the .env EnvKit copies into a branch gets prefixes of its own; one
/// the branch brought itself stays as it is, and the answer and `doctor_site` say what it means.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_branch_keeps_its_redis_keys_apart() {
    if !common::test_tools::git() {
        return;
    }
    const ENV: &str = "APP_NAME=Shop\nAPP_URL=https://shop.test:28443\nCACHE_STORE=redis\n";
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = home.join("Sites").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nssl_port = 28443\n").unwrap();
    std::fs::write(root.join("artisan"), "<?php\n").unwrap();
    std::fs::write(root.join("composer.json"), r#"{"require":{"laravel/framework":"^12.0"}}"#).unwrap();
    std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(root.join(".env"), ENV).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(&root).args(["-c", "user.name=T", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"]).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "core.autocrlf", "false"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);
    git(&["checkout", "-q", "-b", "own-env"]);
    git(&["add", "-f", ".env"]);
    git(&["commit", "-q", "-m", "its own .env"]);
    git(&["checkout", "-q", "main"]);
    std::fs::write(root.join(".env"), ENV).unwrap();

    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();
    let env_of = |slug: &str| std::fs::read_to_string(root.join(".worktrees").join(slug).join(".env")).unwrap();
    let told = |report: &serde_json::Value| report["checks"].as_array().unwrap().iter().any(|c| c["id"] == "redis-prefix" && c["status"] == "warn");

    let r = c.call("sites.createWorktree", json!({ "name": "shop", "branch": "feature/login" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    let env = env_of("feature-login");
    assert!(env.starts_with(&ENV.replace("shop.test", "feature-login.shop.test")), "its address, with the port: {env}");
    assert!(env.contains("\nREDIS_PREFIX=shop_feature_login_") && env.contains("\nCACHE_PREFIX=shop_feature_login_"), "{env}");
    assert!(r.get("warnings").is_none(), "{r}");
    assert!(!told(&c.call("doctor_site", json!({ "name": "shop-feature-login" })).await.unwrap()));

    let r = c.call("sites.createWorktree", json!({ "name": "shop", "branch": "own-env" })).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(env_of("own-env"), ENV, "the branch's own .env is not edited");
    assert_eq!(r["warnings"], json!(["shared_redis_prefix"]), "{r}");
    let report = c.call("doctor_site", json!({ "name": "shop-own-env" })).await.unwrap();
    assert!(told(&report), "{report}");
    assert!(!told(&c.call("doctor_site", json!({ "name": "shop" })).await.unwrap()), "only a branch");
    assert_eq!(std::fs::read_to_string(root.join(".env")).unwrap(), ENV, "the parent's .env is never changed");
}

/// The variables of a site's commands through the two ops the window uses: saved, read back, kept
/// out of what other clients list, and refused with a reason.
#[tokio::test]
async fn command_env_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let root = home.join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();
    assert_eq!(c.call("sites.commandEnv", json!({ "name": "shop" })).await.unwrap(), json!({}));
    let env = json!({ "APP_ENV": "local", "NOTE": "s3cret-value" });
    assert_eq!(c.call("sites.setCommandEnv", json!({ "name": "shop", "env": env })).await.unwrap(), env);
    assert_eq!(c.call("sites.commandEnv", json!({ "name": "shop" })).await.unwrap(), env);
    for op in ["sites.list", "config", "status"] {
        let listed = c.call(op, json!({})).await.unwrap().to_string();
        assert!(!listed.contains("s3cret-value"), "{op}: {listed}");
    }
    for bad in [json!({ "Path": "s3cret-other" }), json!({ "1A": "s3cret-other" }), json!({ "A": "s3cret-other\nx" })] {
        let e = c.call("sites.setCommandEnv", json!({ "name": "shop", "env": bad })).await.unwrap_err();
        assert!(!e.message.contains("s3cret-other"), "{}", e.message);
    }
    assert!(c.call("sites.setCommandEnv", json!({ "name": "shop" })).await.is_err(), "no variables given is not \"none\"");
    assert_eq!(c.call("sites.commandEnv", json!({ "name": "shop" })).await.unwrap(), env, "a refused save changes nothing");
}
