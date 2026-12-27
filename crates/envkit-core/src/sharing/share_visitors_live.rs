//! What a visitor of a share gets from the real web servers for a redirect, for a folder without
//! its slash, and for a PHP file under the other names Windows opens it by.

use std::io::{Read, Write};

use crate::settings::config::Site;
use crate::engine::Engine;
use crate::test_live as live;

/// Says that PHP ran, and for what; `?to=` answers with a redirect there.
const INDEX: &str = "<?php if (isset($_GET['to'])) { header('Location: ' . $_GET['to'], true, 302); exit; } echo 'REACHED ' . $_SERVER['REQUEST_URI'] . ' ' . $_SERVER['SERVER_PORT'];";

/// An app that redirects to what `?to=` says, as it came.
fn redirecting_app() -> u16 {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in server.incoming().flatten() {
            let (mut head, mut byte) = (vec![], [0u8; 1]);
            while !head.ends_with(b"\r\n\r\n") && s.read(&mut byte).is_ok_and(|n| n == 1) {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let to = head.split(' ').nth(1).and_then(|t| t.split_once("?to=")).map_or("/", |(_, to)| to);
            let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    port
}

fn ask(e: &Engine, host: &str, target: &str) -> String {
    live::send_tls(e, host, &format!("GET {target} HTTP/1.0\r\nHost: {host}\r\nCf-Ray: test"))
}

fn location(answer: &str) -> String {
    let head = answer.split("\r\n\r\n").next().unwrap_or_default();
    let all: Vec<&str> = head.lines().filter_map(|l| l.split_once(": ")).filter(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v).collect();
    all.join(" + ")
}

#[tokio::test(flavor = "multi_thread")]
async fn redirects_and_odd_names_on_every_web_server() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let mut failed = vec![];
    for server in live::WEB_SERVERS {
        let Some([program, php]) = crate::test_tools::servers([server, "php"]) else { continue };
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        live::install(&e, server, "8.4.28", &program);
        live::install(&e, "php", "8.4.28", &php);
        let app = redirecting_app();
        let site = |name: &str, front: &str, more: Site| {
            let root = tmp.path().join("projects").join(name);
            let served = root.join(front);
            for (file, text) in [("index.php", INDEX), ("info.php", INDEX), ("größe.php", INDEX), ("my file.php", INDEX), ("up/index.html", "a page"), ("größe/index.html", "a page"), ("backup.sql", "SECRET"), ("up/größe 1.SQL.gz", "SECRET"), ("data.sqlite", "SECRET"), ("style.css~", "SECRET"), ("notes.bak", "SECRET"), ("learn-sql.txt", "a page")] {
                std::fs::create_dir_all(served.join(file).parent().unwrap()).unwrap();
                std::fs::write(served.join(file), text).unwrap();
            }
            Site { name: name.into(), root, share_subdomain: Some(format!("{name}-demo")), ..more }
        };
        let shop = site("shop", "public", Site::default());
        std::fs::write(shop.root.join("artisan"), "").unwrap();
        // The site's own lines, with nginx's switch for the same thing on another level.
        let plain = site("plain", "", Site { nginx_extra: Some("absolute_redirect on;\nlocation /own { absolute_redirect on; }".into()), ..Default::default() });
        let octane = site("octane", "public", Site { octane: Some(serde_json::json!({ "enabled": true, "port": app })), ..Default::default() });
        std::fs::write(octane.root.join("artisan"), "").unwrap();
        let built = site("built", "dist", Site { framework: Some("vite".into()), serve_mode: Some("prod".into()), ..Default::default() });
        // (Without one, the build is looked for in a subfolder.)
        std::fs::write(built.root.join("dist/index.html"), "a page").unwrap();
        let proxy = site("proxy", "", Site { framework: Some("proxy".into()), proxy_port: Some(app), ..Default::default() });
        live::use_server(&e, server, |c| c.sites.extend([shop, plain, octane, built, proxy]));
        let https = e.config.get().ports.https;
        let units = live::units(server);
        live::start(&e, &units).await;
        let mut check = |what: String, ok: bool, answer: &str| {
            eprintln!("{} {server} {what}", if ok { "ok  " } else { "FAIL" });
            if !ok {
                failed.push(format!("{server} {what}\n{}\n", answer.chars().take(700).collect::<String>()));
            }
        };

        for name in ["shop", "octane", "proxy"] {
            let (shared, own) = (format!("{name}-demo.envkit.net"), format!("{name}.test"));
            for (to, visitor) in [
                (format!("https://{own}/a/b?c=1&d=%2F#e"), format!("https://{shared}/a/b?c=1&d=%2F#e")),
                (format!("https://{own}:{https}/a"), format!("https://{shared}/a")),
                (format!("http://{}?x", own.to_uppercase()), format!("https://{shared}?x")),
                (format!("http://{own}"), format!("https://{shared}")),
                // Somebody else's address stays as it is.
                (format!("https://{own}.evil.example/"), format!("https://{own}.evil.example/")),
                (format!("https://{own}@evil.example/"), format!("https://{own}@evil.example/")),
                (format!("https://evil.example/?back=https://{own}/"), format!("https://evil.example/?back=https://{own}/")),
                (format!("https://x{own}/"), format!("https://x{own}/")),
            ] {
                // (An app behind a proxy gets the address as sent, and no server passes a `#` on.)
                if name != "shop" && to.contains('#') {
                    continue;
                }
                let encoded = if name == "shop" { to.replace('%', "%25").replace('&', "%26").replace('#', "%23") } else { to.clone() };
                let target = format!("/go?to={encoded}");
                let answer = ask(&e, &shared, &target);
                check(format!("{shared} -> {to}: {}", location(&answer)), location(&answer) == visitor, &answer);
                let answer = ask(&e, &own, &target);
                check(format!("{own} -> {to}: {}", location(&answer)), location(&answer) == to, &answer);
            }
        }

        // A folder without its slash: an address the visitor can open, never one with our port.
        for (name, target) in [("shop", "/up"), ("plain", "/up"), ("built", "/up"), ("octane", "/up"), ("shop", "/gr%C3%B6%C3%9Fe")] {
            // (The others ask Octane for it.)
            if name == "octane" && server != "nginx" {
                continue;
            }
            let host = format!("{name}-demo.envkit.net");
            let answer = ask(&e, &host, target);
            let to = location(&answer);
            let same = to.replace("größe", "gr%C3%B6%C3%9Fe").to_lowercase();
            check(format!("{host}{target}: {} {to}", answer.lines().next().unwrap_or_default()), [format!("{target}/"), format!("https://{host}{target}/")].iter().any(|r| r.to_lowercase() == same) || (to.is_empty() && answer.contains(" 200 ")), &answer);
            if server == "nginx" && name != "built" {
                let answer = ask(&e, &format!("{name}.test"), target);
                check(format!("{name}.test{target}: {}", location(&answer)), location(&answer) == format!("https://{name}.test:{https}{target}/"), &answer);
            }
        }

        // A name no site has: a 404 everywhere (Caddy's own answer is an empty 200).
        for host in ["nobody.example", "192.0.2.7", "nobody.test"] {
            let head = format!("GET / HTTP/1.0\r\nHost: {host}");
            for answer in [live::send_tls(&e, "localhost", &head), live::send(e.config.get().ports.http, &head, "")] {
                check(format!("{host}: {}", answer.lines().next().unwrap_or("no answer")), answer.contains(" 404 "), &answer);
            }
        }

        let shared = |name: &str| format!("{name}-demo.envkit.net");
        // Dumps and backups in the served folder: only this computer gets them.
        for name in ["shop", "plain", "built"] {
            for target in ["/backup.sql", "/up/gr%C3%B6%C3%9Fe%201.SQL.gz", "/data.sqlite", "/style.css~", "/notes.bak"] {
                let answer = ask(&e, &shared(name), target);
                check(format!("{}{target}: {}", shared(name), answer.lines().next().unwrap_or_default()), answer.contains(" 404 ") && !answer.contains("SECRET"), &answer);
                let answer = live::send_tls(&e, &format!("{name}.test"), &format!("GET {target} HTTP/1.0\r\nHost: {name}.test"));
                // (Caddy itself refuses every name with a `~` on Windows.)
                let refused = cfg!(windows) && server == "caddy" && target.contains('~');
                check(format!("{name}.test{target} stays open here"), refused || answer.contains("SECRET"), &answer);
            }
            for target in ["/BACKUP.SQL", "/backup%2esql", "//backup.sql", "/up/../backup.sql", "/backup.sql.", "/backup.sql%20", "/backup.sql::$DATA", "/backup.sql/", "/index.php/../backup.sql"] {
                let answer = ask(&e, &shared(name), target);
                check(format!("{}{target}: {}", shared(name), answer.lines().next().unwrap_or_default()), !answer.contains("SECRET"), &answer);
            }
            let answer = ask(&e, &shared(name), "/learn-sql.txt");
            check(format!("{}/learn-sql.txt", shared(name)), answer.contains("a page"), &answer);
        }
        // Windows opens these names as the PHP file.
        for name in ["shop", "plain"] {
            for (target, at_the_end) in [
                ("/index.php.", true),
                ("/info.php.", true),
                ("/info.php%20", true),
                ("/info.php.%20.", true),
                ("/INFO.PHP.", true),
                ("/up/../info.php.", true),
                ("/gr%C3%B6%C3%9Fe.php.", true),
                ("/my%20file.php%20", true),
                ("/info.php./more", false),
                ("/info.php%20/more", false),
                ("/info.php::$DATA", false),
                ("/info.php::$DATA/more", false),
                ("/info.php.::$DATA", false),
            ] {
                let answer = ask(&e, &shared(name), target);
                let leaks = answer.contains("projects") || answer.contains("Fatal") || answer.contains("<?php");
                let refused = answer.split(' ').nth(1).is_some_and(|s| s.starts_with('4'));
                // nginx drops the dots itself and runs the file. Elsewhere, and with more behind it,
                // the address is the app's.
                let ok = refused || (answer.contains("REACHED") && !(at_the_end && cfg!(windows) && server != "nginx"));
                check(format!("{}{target}: {}", shared(name), answer.lines().next().unwrap_or("no answer")), ok && !leaks, &answer);
            }
        }
        for target in ["/index.php./telescope", "/index.php%20/telescope", "/index.php.%20./telescope", "/index.php.//telescope", "/INDEX.PHP./Telescope/x", "/index.php::$DATA/telescope", "/public./telescope", "/public%20/index.php./telescope", "/index.php./_dusk/login/1"] {
            let answer = ask(&e, &shared("shop"), target);
            check(format!("{}{target}: {}", shared("shop"), answer.lines().next().unwrap_or("no answer")), !answer.contains("REACHED") && answer.split(' ').nth(1).is_some_and(|s| s.starts_with('4')), &answer);
        }
        // Everything else is reached as before.
        for (name, target) in [
            ("shop", "/"),
            ("shop", "/index.php"),
            ("shop", "/info.php"),
            ("shop", "/info.php/more"),
            ("shop", "/gr%C3%B6%C3%9Fe.php"),
            ("shop", "/my%20file.php"),
            ("shop", "/tag/Acme%20Inc."),
            ("shop", "/a%20b/%C3%BC%20.%20c"),
            ("shop", "/what-is-setup.php."),
            ("shop", "/docs/setup.php./more"),
            ("shop", "/telescopes"),
            ("shop", "/index.php.telescope"),
            ("plain", "/index.php"),
            ("plain", "/tag/Acme%20Inc."),
        ] {
            // nginx itself drops the dot on Windows.
            if server == "nginx" && target.ends_with(".php.") && cfg!(windows) {
                continue;
            }
            let answer = ask(&e, &shared(name), target);
            check(format!("{}{target}: {}", shared(name), answer.lines().next().unwrap_or("no answer")), answer.contains("REACHED"), &answer);
            check(format!("{}{target}: port {}", shared(name), live::body(&answer)), live::body(&answer).ends_with(" 443"), &answer);
        }
        live::stop(&e, &units).await;
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
