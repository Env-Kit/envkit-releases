//! A developer tool that moves while its site is shared, on the real web servers: what a visitor
//! gets once the minute check ran, whatever else wrote the servers' files before it.

use crate::settings::config::Site;
use crate::test_live as live;

const SHARED: &str = "shop-demo.envkit.net";

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_tool_is_hidden_whatever_wrote_the_files_first() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let mut failed = vec![];
    for server in live::WEB_SERVERS {
        let Some([program, php]) = crate::test_tools::servers([server, "php"]) else { continue };
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        live::install(&e, server, "8.4.28", &program);
        live::install(&e, "php", "8.4.28", &php);
        let root = tmp.path().join("projects/shop");
        let own = tmp.path().join("projects/own");
        for dir in [&root.join("public"), &own] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("index.php"), "<?php echo 'REACHED ' . $_SERVER['REQUEST_URI'];").unwrap();
        }
        std::fs::write(root.join("artisan"), "").unwrap();
        let telescope_at = |path: &str| std::fs::write(root.join(".env"), format!("TELESCOPE_PATH={path}\n")).unwrap();
        telescope_at("first");
        let http = live::use_server(&e, server, |c| {
            c.sites.push(Site { name: "shop".into(), root: root.clone(), share_subdomain: Some("shop-demo".into()), ..Default::default() });
            c.sites.push(Site { name: "own".into(), root: own.clone(), custom_config: true, ..Default::default() });
        });
        let mut check = |target: &str, open: bool, when: &str| {
            let mut answer = String::new();
            // An old nginx worker takes connections until it is gone, on a busy machine for seconds.
            for _ in 0..100 {
                answer = live::get(http, SHARED, target);
                if if open { live::body(&answer).starts_with("REACHED") } else { answer.contains(" 404 ") } {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            failed.push(format!("{server} {target} {when}: {}", answer.lines().next().unwrap_or("no answer")));
        };
        let units: Vec<&str> = if live::units(server).contains(&"php") { live::units(server) } else { vec!["php", server] };
        live::start(&e, &units).await;
        e.shares.test_live("shop", "envkit", SHARED);
        e.share_paths_tick().await;
        check("/first", false, "at the start");
        check("/second", true, "at the start");

        // PHP comes back on its own: its start writes every file, and no web server reads them.
        telescope_at("second");
        e.supervisor.restart_up("php").await.unwrap();
        e.share_paths_tick().await;
        check("/second", false, "after PHP restarted");
        check("/about", true, "after PHP restarted");

        // Another site's own file is broken: the files are written, the server refuses them.
        let custom = match server {
            "nginx" => crate::services::render::custom_vhost_path(&e.data, "own"),
            "apache" => crate::services::apache::custom_dir(&e.data).join("own.conf"),
            "caddy" => crate::services::caddy::custom_vhost_path(&e.data, crate::services::caddy::Engine::Caddy, "own"),
            _ => crate::services::caddy::custom_vhost_path(&e.data, crate::services::caddy::Engine::FrankenPhp, "own"),
        };
        let good = std::fs::read(&custom).unwrap();
        std::fs::write(&custom, "<Broken {\n").unwrap();
        telescope_at("third");
        assert!(e.apply_all().await.is_err(), "{server} took a broken file");
        check("/about", true, "after a refused apply");
        std::fs::write(&custom, good).unwrap();
        e.share_paths_tick().await;
        check("/third", false, "after a refused apply");
        check("/second", true, "after a refused apply");
        live::stop(&e, &units).await;
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
