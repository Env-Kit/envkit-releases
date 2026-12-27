//! Which PHP answers a request while Xdebug runs on demand, on the web servers that choose.

use crate::settings::config::Site;
use crate::test_live as live;

#[tokio::test(flavor = "multi_thread")]
async fn only_a_triggered_request_goes_to_the_xdebug_php() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let mut failed = vec![];
    for server in ["nginx", "caddy"] {
        let Some([program, php]) = crate::test_tools::servers([server, "php"]) else { continue };
        if crate::services::xdebug::find_extension(&php).is_none() {
            return crate::test_tools::skip("no Xdebug in ENVKIT_TEST_SERVERS/php");
        }
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        live::install(&e, server, "8.4.28", &program);
        live::install(&e, "php", "8.4.28", &php);
        let root = tmp.path().join("projects/shop");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("index.php"), "<?php echo extension_loaded('xdebug') ? 'XDEBUG' : 'PLAIN', ' ', $_POST['a'] ?? '-';").unwrap();
        let http = live::use_server(&e, server, |c| {
            c.sites.push(Site { name: "shop".into(), root, share_subdomain: Some("shop-demo".into()), ..Default::default() });
            c.general.insert("xdebug".into(), true.into());
        });
        let units = ["php", crate::engine::XDEBUG_UNIT, server];
        live::start(&e, &units).await;
        let form = "a=1&XDEBUG_TRIGGER=1";
        let post = format!("Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}", form.len());
        for (method, target, headers, want) in [
            ("GET", "/", "", "PLAIN -"),
            ("GET", "/?page=2", "Cookie: laravel_session=abc; theme=dark", "PLAIN -"),
            ("GET", "/", "Cookie: XDEBUG_SESSION=PHPSTORM", "XDEBUG -"),
            ("GET", "/", "Cookie: theme=dark; XDEBUG_SESSION=1; a=b", "XDEBUG -"),
            ("GET", "/?XDEBUG_SESSION_START=1", "", "XDEBUG -"),
            ("GET", "/?page=2&XDEBUG_TRIGGER=yes", "", "XDEBUG -"),
            ("POST", "/?XDEBUG_TRIGGER=1", &post, "XDEBUG 1"),
            ("POST", "/", &format!("{post}\r\nCookie: XDEBUG_SESSION=1"), "XDEBUG 1"),
            // No web server reads the form itself: a trigger in it alone chooses nothing.
            ("POST", "/", &post, "PLAIN 1"),
            // Somebody else, through a tunnel or a proxy.
            ("GET", "/?XDEBUG_TRIGGER=1", "X-Forwarded-For: 203.0.113.5", "PLAIN -"),
        ] {
            let line = if headers.is_empty() { String::new() } else { format!("\r\n{headers}") };
            for (host, want) in [("shop.test", want), ("shop-demo.envkit.net", &*want.replace("XDEBUG", "PLAIN"))] {
                let answer = live::send(http, &format!("{method} {target} HTTP/1.0\r\nHost: {host}{line}"), if method == "POST" { form } else { "" });
                if live::body(&answer) != want {
                    failed.push(format!("{server} {host} {method} {target} {headers:?}: {:?}, not {want:?}", live::body(&answer)));
                }
            }
        }
        live::stop(&e, &units).await;
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
