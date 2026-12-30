//! The port a user sets by hand for a site's dev server (Site → Run → Dev server).

use serde_json::json;

use crate::settings::config::{SavedDev, Site};

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_server_takes_any_port_nothing_of_envkits_has() {
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    e.config
        .update(|c| {
            let site = |name: &str| Site { name: name.into(), root: tmp.path().join(name), ..Default::default() };
            c.sites.push(Site { lan_ports: vec![18001], prod_port: Some(18002), proxy_port: Some(18007), command: Some("node a.js".into()), ..site("app") });
            c.sites.push(Site { proxy_port: Some(18003), command: Some("node b.js".into()), prod_port: Some(18004), lan_ports: vec![18005], octane: Some(json!({ "enabled": true, "port": 8001 })), ..site("other") });
            c.mysql_instances.insert("8.4.0".into(), crate::databases::mysql_instances::Instance { port: 18006, autostart: false });
            Ok(())
        })
        .unwrap();
    let why = |p: u16| e.new_dev_port_problem(&e.config.get(), "app", p);

    // The port a project's own script listens on, inside 5170-5199 or not.
    for free in [1024, 3000, 5171, 43123, 65535] {
        assert_eq!(why(free), None, "{free}");
    }
    assert_eq!(why(18002), None, "its own production port: only one of the two servers runs");
    assert_eq!(why(1023).unwrap(), "Port 1023 is outside the range for a dev server. Enter a port from 1024 to 65535, or leave it empty for a free one.");
    let mysql = e.config.get().ports.mysql;
    for taken in [mysql, 18001, 18003, 18004, 18005, 8001, 18006] {
        let m = why(taken).unwrap_or_else(|| panic!("{taken} is taken"));
        assert!(m.starts_with(&format!("port {taken} can't be used for a dev server")), "{m}");
        assert!(crate::app::error_report::is_benign(&m), "{m}");
    }

    // Tomcat's 8080 counts only once Tomcat is installed: many dev servers use that port.
    let tomcat = crate::services::tomcat::DEFAULT_PORT;
    assert_eq!(why(tomcat), None);
    let program = tmp.path().join("tomcat-program");
    crate::test_engine::program_file(&program);
    e.config.set_raw_values(&[(&["services", "tomcat", "binary"], Some(json!(program)))]).unwrap();
    assert!(why(tomcat).is_some());

    // MinIO and SILO, stopped: the API and the console port, the default ones or the user's.
    e.config.set_raw_values(&[(&["services", "silo", "port"], Some(json!(19510))), (&["services", "silo", "console_port"], Some(json!(19511)))]).unwrap();
    for (id, ports) in [("minio", [9500, 9501]), ("silo", [19510, 19511])] {
        for p in ports {
            assert_eq!(why(p), None, "{id} is not installed: {p}");
        }
        let program = tmp.path().join(format!("{id}-program"));
        crate::test_engine::program_file(&program);
        e.config.set_raw_values(&[(&["services", id, "binary"], Some(json!(program)))]).unwrap();
        for p in ports {
            assert!(why(p).is_some(), "{id}: {p}");
        }
    }
}

/// What runs counts with the port it is on, also one that no setting names.
#[tokio::test(flavor = "multi_thread")]
async fn a_dev_server_cannot_take_the_port_of_a_running_service() {
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    crate::test_engine::stand_in(&e, tmp.path(), "mailpit").await;
    let port = e.supervisor.start("mailpit").await.unwrap().started().unwrap().ports[0];
    assert!(e.new_dev_port_problem(&e.config.get(), "app", port).is_some());
    e.supervisor.stop("mailpit").await.unwrap();
    assert_eq!(e.new_dev_port_problem(&e.config.get(), "app", port), None);
}

/// Start on Site → Run sends the whole form, where a command line that is no script shows as an
/// empty script. The folders don't exist: what is stored is what the start was given.
#[tokio::test(flavor = "multi_thread")]
async fn start_runs_the_command_line_that_was_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    let port = 43140;
    let form = |script: &str| json!({ "enabled": true, "port": port, "script": script, "runtime": "node" });
    for (framework, kept, script, runs) in [
        ("laravel-go", "laravel dev", "", Some("laravel dev")),
        ("node", "./serve.sh", "", Some("./serve.sh")),
        // A script typed, or the shown one cleared, is a choice.
        ("node", "./serve.sh", "watch", None),
        ("node", "npm run serve", "", None),
    ] {
        e.config
            .update(|c| {
                c.sites = vec![Site { name: "app".into(), root: tmp.path().join("app"), framework: Some(framework.into()), saved_dev: Some(SavedDev { port: Some(port), command: kept.into() }), ..Default::default() }];
                Ok(())
            })
            .unwrap();
        e.set_dev_server_patch("app", form(script).as_object().unwrap()).await.unwrap();
        let site = e.config.get().sites[0].clone();
        assert_eq!(site.proxy_port, Some(port), "{kept}");
        match runs {
            Some(command) => assert_eq!((site.command.as_deref(), site.classic_dev), (Some(command), None), "{kept}"),
            None => assert_eq!(site.classic_dev.map(|cd| cd.script.unwrap_or_default()).as_deref(), Some(script), "{kept}"),
        }
    }
}

/// The same form saved while the dev server is on: another field changed keeps the command.
#[tokio::test(flavor = "multi_thread")]
async fn a_running_command_line_stays_when_another_field_is_saved() {
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    let (old, new) = (43141, 43142);
    for (framework, command, script, runtime, stays) in [
        ("laravel-go", "laravel dev", "", "node", true),
        ("node", "./serve.sh", "", "node", true),
        // A script typed, another runtime picked, or the shown script cleared is a choice.
        ("node", "./serve.sh", "watch", "node", false),
        ("node", "./serve.sh", "", "bun", false),
        ("node", "npm run serve", "", "node", false),
    ] {
        e.config
            .update(|c| {
                c.sites = vec![Site { name: "app".into(), root: tmp.path().join("app"), framework: Some(framework.into()), proxy_port: Some(old), command: Some(command.into()), ..Default::default() }];
                Ok(())
            })
            .unwrap();
        let form = json!({ "enabled": true, "port": new, "script": script, "runtime": runtime });
        e.set_dev_server_patch("app", form.as_object().unwrap()).await.unwrap();
        let site = e.config.get().sites[0].clone();
        assert_eq!(site.proxy_port, Some(new), "{command}");
        if stays {
            assert_eq!((site.command.as_deref(), site.classic_dev), (Some(command), None), "{command}");
        } else {
            let cd = site.classic_dev.unwrap_or_else(|| panic!("{command} is replaced by {script:?} with {runtime}"));
            assert_eq!((cd.script.unwrap_or_default().as_str(), cd.runtime.as_deref().unwrap_or("node")), (script, runtime), "{command}");
        }
    }
}

/// The settings saved while "Start with the site" is off: kept on disk for turning it on.
#[tokio::test(flavor = "multi_thread")]
async fn a_dev_server_that_is_off_keeps_what_is_saved() {
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    let saved = |port: u16, command: &str| Some(SavedDev { port: Some(port), command: command.into() });
    let vite = |port: u16| crate::services::node_runtime::dev_command("vite", port);
    e.config
        .update(|c| {
            let site = |name: &str, framework: &str| Site { name: name.into(), root: tmp.path().join(name), framework: Some(framework.into()), ..Default::default() };
            c.sites.push(site("app", "node"));
            c.sites.push(Site { saved_dev: saved(3000, &vite(3000)), ..site("cloned", "vite") });
            c.sites.push(Site { saved_dev: saved(3001, "./serve.sh"), ..site("own", "node") });
            c.sites.push(Site { proxy_port: Some(18003), command: Some("node b.js".into()), ..site("other", "node") });
            c.sites.push(Site { saved_dev: Some(SavedDev { port: None, command: "./serve.sh".into() }), ..site("portless", "node") });
            c.sites.push(Site { proxy_port: Some(18004), ..site("forwarded", "node") });
            c.sites.push(site("go", "laravel-go"));
            Ok(())
        })
        .unwrap();
    let save = async |name: &str, patch: serde_json::Value| e.set_dev_server_patch(name, patch.as_object().unwrap()).await;
    // As the file has it: what a later start of EnvKit reads.
    let stored = |name: &str| {
        let sites: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(e.data.root().join("sites.json")).unwrap()).unwrap();
        sites.into_iter().find(|s| s["name"] == name).unwrap()["dev_server"].clone()
    };

    // Site → Run sends all three fields, and `enabled` only for one that is on.
    save("app", json!({ "port": 43123, "script": "", "runtime": "node" })).await.unwrap();
    assert_eq!(stored("app"), json!({ "enabled": false, "port": 43123 }));
    save("app", json!({ "port": 43123, "script": "serve", "runtime": "bun" })).await.unwrap();
    assert_eq!(stored("app"), json!({ "enabled": false, "port": 43123, "script": "serve", "runtime": "bun" }));
    // One field, with the switch named: the others stay. An empty port is a free one at the start.
    save("app", json!({ "enabled": false, "port": 43124 })).await.unwrap();
    assert_eq!(stored("app"), json!({ "enabled": false, "port": 43124, "script": "serve", "runtime": "bun" }));
    save("app", json!({ "port": null })).await.unwrap();
    assert_eq!(stored("app"), json!({ "enabled": false, "script": "serve", "runtime": "bun" }));
    save("app", json!({ "port": 43125, "script": "dev -- --host ::", "runtime": "node" })).await.unwrap();
    assert_eq!(stored("app"), json!({ "enabled": false, "port": 43125, "script": "npm run dev -- --host ::", "command": "npm run dev -- --host ::" }));

    // The script the form shows, cleared: the default one.
    save("app", json!({ "port": 43125, "script": "", "runtime": "node" })).await.unwrap();
    assert_eq!(stored("app"), json!({ "enabled": false, "port": 43125 }));

    // A command line that is kept stays, also without a port, and one EnvKit made follows the port.
    save("cloned", json!({ "port": 43126, "script": "", "runtime": "node" })).await.unwrap();
    assert_eq!(stored("cloned"), json!({ "enabled": false, "port": 43126, "script": vite(43126), "command": vite(43126) }));
    save("own", json!({ "port": 43127 })).await.unwrap();
    assert_eq!(stored("own"), json!({ "enabled": false, "port": 43127, "script": "./serve.sh", "command": "./serve.sh" }));

    save("portless", json!({ "script": "", "runtime": "node" })).await.unwrap();
    assert_eq!(stored("portless"), json!({ "enabled": false, "script": "./serve.sh", "command": "./serve.sh" }));

    // What can't be used or kept is refused, and changes nothing.
    let taken = save("own", json!({ "port": 18003 })).await.unwrap_err();
    assert!(taken.starts_with("port 18003 can't be used for a dev server"), "{taken}");
    assert_eq!(stored("own")["port"], 43127);
    for (site, says) in [("forwarded", "forwards to port 18004"), ("go", "Prepare the site first")] {
        let why = save(site, json!({ "port": 43128 })).await.unwrap_err();
        assert!(why.contains(says) && crate::app::error_report::is_benign(&why), "{why}");
    }
    assert!(e.config.get().sites.iter().all(|s| s.name == "other" || s.command.is_none()), "nothing was turned on");

    // From an AI app, a runtime alone: the script the command runs stays.
    for command in ["npm run serve", "npm run serve -- --port 43130"] {
        e.config.update_site("own", |s| { s.saved_dev = saved(43130, command); Ok(()) }).unwrap();
        save("own", json!({ "runtime": "node" })).await.unwrap();
        assert_eq!(stored("own"), json!({ "enabled": false, "port": 43130, "script": command, "command": command }));
    }
    // A port alone: not another one than the command names.
    let refused = async |patch: serde_json::Value, says: &str| {
        let before = stored("own");
        let why = save("own", patch).await.unwrap_err();
        assert!(why.contains(says) && crate::app::error_report::is_benign(&why), "{why}");
        assert_eq!(stored("own"), before);
    };
    refused(json!({ "port": 43131 }), "--port 43130 isn't the dev server's port 43131").await;
    refused(json!({ "runtime": "bun" }), "run with the Node runtime only").await;
    save("own", json!({ "port": null })).await.unwrap();
    assert_eq!(stored("own")["port"], 43130);
    // Turned on while another program has that port: no other one is picked.
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let busy = held.local_addr().unwrap().port();
    e.config.update_site("own", |s| { s.saved_dev = saved(busy, &format!("npm run serve -- --port {busy}")); Ok(()) }).unwrap();
    refused(json!({ "enabled": true }), "is used by another program").await;
    drop(held);
    e.config.update_site("own", |s| { s.saved_dev = saved(43130, "npm run serve"); Ok(()) }).unwrap();
    save("own", json!({ "runtime": "bun" })).await.unwrap();
    assert_eq!(stored("own"), json!({ "enabled": false, "port": 43130, "script": "serve", "runtime": "bun" }));
    for command in ["./serve.sh", "npm run serve;echo"] {
        e.config.update_site("own", |s| { (s.classic_dev, s.saved_dev) = (None, saved(43130, command)); Ok(()) }).unwrap();
        refused(json!({ "runtime": "bun" }), &format!("its own command line, `{command}`")).await;
    }

    // Other windows are told what was saved.
    let mut events = e.subscribe();
    save("app", json!({ "port": 43132 })).await.unwrap();
    let mut told = vec![];
    while let Ok(event) = events.try_recv() {
        if let crate::engine::Event::Sites(sites) = event {
            told.push(sites.as_array().unwrap().iter().find(|s| s["name"] == "app").unwrap()["classicDev"]["port"].clone());
        }
    }
    assert_eq!(told, [json!(43132)]);

    // Turned off and changed at once.
    save("other", json!({ "enabled": false, "port": 43129 })).await.unwrap();
    assert_eq!(stored("other"), json!({ "enabled": false, "port": 43129, "script": "node b.js", "command": "node b.js" }));
}
