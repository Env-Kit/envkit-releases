//! The port a user sets by hand for a site's dev server (Site → Run → Dev server).

use serde_json::json;

use crate::settings::config::Site;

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
