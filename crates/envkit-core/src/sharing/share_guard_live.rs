//! What a visitor gets from the real web servers for a developer tool's address. The
//! programs come from `ENVKIT_TEST_SERVERS`, a folder with `nginx`, `caddy`, `frankenphp`, `apache`
//! (with `Apache24/modules/mod_fcgid.so`) and `php` as their zips unpack (docs/building.md).

use crate::settings::config::Site;
use crate::test_live as live;

const SHARED: &str = "shop-demo.envkit.net";

/// The front controller of every test site: it only says that the app was reached, and for what.
const INDEX: &str = "<?php echo 'REACHED ' . $_SERVER['REQUEST_URI'] . ' ' . ($_SERVER['HTTP_X_ORIGINAL_URL'] ?? 'none') . ' ' . (getenv('APP_DEBUG') ?: $_SERVER['APP_DEBUG'] ?? 'unset');";

/// The address exactly as given, which no HTTP client would send for `..` and `#`.
fn get(port: u16, host: &str, target: &str) -> String {
    live::send(port, &format!("GET {target} HTTP/1.0\r\nHost: {host}\r\nX-Original-URL: /telescope\r\nCf-Ray: test"), "")
}

#[tokio::test(flavor = "multi_thread")]
async fn visitors_never_reach_a_developer_tool_on_any_web_server() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let mut failed = vec![];
    for server in live::WEB_SERVERS {
        let Some([program, php]) = crate::test_tools::servers([server, "php"]) else { continue };
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        live::install(&e, server, "8.4.28", &program);
        live::install(&e, "php", "8.4.28", &php);
        if server == "apache" {
            let conf = crate::services::installer::install_dir(&e.data, "apache", "8.4.28").join("Apache24/conf/httpd.conf");
            let text = std::fs::read_to_string(&conf).unwrap();
            std::fs::write(&conf, format!("{text}\nErrorDocument 404 /index.php\nErrorDocument 403 /index.php\n")).unwrap();
        }
        let site = |name: &str, front: &str, share: &str| {
            let root = tmp.path().join("projects").join(name);
            let front = root.join(front);
            std::fs::create_dir_all(front.parent().unwrap()).unwrap();
            std::fs::write(&front, INDEX).unwrap();
            // The site's own error page: a 404 for a tool must not come back in through it.
            let nginx_extra = Some("error_page 403 404 405 /index.php;".to_string());
            Site { name: name.into(), root, share_subdomain: Some(share.into()), nginx_extra, ..Default::default() }
        };
        let shop = site("shop", "public/index.php", "shop-demo");
        std::fs::write(shop.root.join("artisan"), "").unwrap();
        std::fs::write(shop.root.join(".env"), "HORIZON_PATH=\"my ops\" # it's \"internal\"\n").unwrap();
        // The address of the Vite dev server, and where a share parks it.
        for hot in ["hot", "hot.envkit-local", "hot.envkit-dev-local"] {
            std::fs::write(shop.root.join("public").join(hot), "REACHED http://127.0.0.1:5173").unwrap();
        }
        let mut think = site("think", "public/index.php", "think-demo");
        std::fs::write(think.root.join("artisan"), "").unwrap();
        think.rewrite = Some("thinkphp".into());
        let all = site("all", "blog/public/index.php", "all-demo");
        std::fs::write(all.root.join("index.php"), INDEX).unwrap();
        let gone = Site { name: "gone".into(), root: tmp.path().join("projects/gone"), share_subdomain: Some("gone-demo".into()), ..Default::default() };
        // A login that lost its hashes, or is no login at all: nobody can sign in, so nobody gets in.
        let damaged = |name: &str, login: serde_json::Value| {
            Site { share_auth: Some(login), aliases: vec![format!("*.{name}.example")], ..site(name, "public/index.php", &format!("{name}-demo")) }
        };
        let hashless = damaged("hashless", serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw" }));
        let garbage = damaged("garbage", serde_json::json!("guest"));
        let http = live::use_server(&e, server, |c| c.sites.extend([shop, think, all, gone, hashless, garbage]));
        e.config.set_ephemeral_hosts(["hashless", "garbage"].map(|name| (name.to_string(), format!("demo.{name}.example"))).into());
        let units = live::units(server);
        live::start(&e, &units).await;
        let mut check = |host: &str, target: &str, open: bool, say: &str| {
            let answer = get(http, host, target);
            let ok = if open { answer.contains(say) } else { matches!(answer.split(' ').nth(1), Some("404" | "400")) && !answer.contains("REACHED") };
            let line = format!("{server} {host} {target}: {}", answer.lines().next().unwrap_or("no answer"));
            eprintln!("{} {line}", if ok { "ok  " } else { "FAIL" });
            if !ok {
                failed.push(format!("{line}\n{answer}"));
            }
        };
        for target in [
            "/telescope/requests",
            "/_dusk/login/1",
            "/my%20ops/api/stats",
            "/index.php/telescope",
            "/index.phptelescope",
            "/%74elescope",
            "//telescope",
            "/telescope/../about",
            "/telescope/%2e%2e/about",
            "/telescope/..#x",
            "/__envkit/live-reload/events",
            "/@fs/etc/passwd",
        ] {
            check(SHARED, target, false, "REACHED");
            check("think-demo.envkit.net", &target.replace("my%20ops", "horizon"), false, "REACHED");
        }
        for target in ["/blog/public/index.php/_dusk/login/1", "/blog/public/index.php/telescope", "/blog/public/telescope"] {
            check("all-demo.envkit.net", target, false, "REACHED");
        }
        for target in ["/hot", "//HOT", "/hot.envkit-local", "/hot.envkit-dev-local"] {
            check(SHARED, target, false, "REACHED");
        }
        // The app's own page of that name.
        check("think-demo.envkit.net", "/hot", true, "REACHED /hot");
        check("shop.test", "/hot", true, "REACHED http://127.0.0.1:5173");
        if server == "nginx" {
            check(SHARED, "/__envkit-not-found", false, "REACHED");
        }
        check("gone-demo.envkit.net", "/", false, "REACHED");
        for name in ["hashless", "garbage"] {
            check(&format!("{name}-demo.envkit.net"), "/", false, "REACHED");
            check(&format!("demo.{name}.example"), "/", false, "REACHED");
            check(&format!("{name}.test"), "/", true, "REACHED");
        }
        // The page itself is there for a visitor, without the header old Symfony would route by.
        check(SHARED, "/about", true, "REACHED /about none false");
        check("think-demo.envkit.net", "/about", true, "REACHED");
        check("all-demo.envkit.net", "/index.php", true, "REACHED");
        // The developer's own address keeps every tool.
        for host in ["shop.test", "think.test"] {
            check(host, "/telescope/requests", true, "REACHED");
            check(host, "/_dusk/login/1", true, "REACHED");
        }
        // Apache answers TRACE with the request itself, before it asks for a share's password.
        for host in [SHARED, "shop.test"] {
            let answer = live::send(http, &format!("TRACE / HTTP/1.0\r\nHost: {host}\r\nX-Mine: secret"), "");
            if answer.contains("X-Mine: secret") {
                failed.push(format!("{server} {host} TRACE: {answer}"));
            }
        }
        live::stop(&e, &units).await;
    }
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}
