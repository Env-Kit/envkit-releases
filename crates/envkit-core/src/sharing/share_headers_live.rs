//! What an app behind a share is told about the address it is on. The tunnel comes from this
//! computer, so an app that trusts its proxy believes every forwarding header a visitor sends.

use std::io::{Read, Write};

use crate::settings::config::Site;
use crate::engine::Engine;
use crate::test_live as live;

const EVIL: &str = "X-Forwarded-Host: evil.example\r\nX_Forwarded_Host: evil.example\r\nX-Forwarded-Prefix: /evil\r\nX_Forwarded-Prefix: /evil\r\nX-Forwarded-Port: 80\r\nX_Forwarded_Port: 80\r\nX-Forwarded-Proto: http\r\nX_Forwarded_Proto: http\r\nForwarded: for=1.2.3.4;host=evil.example;proto=http";
/// What the tunnel itself adds.
const TUNNEL: &str = "X-Forwarded-Proto: https\r\nX-Forwarded-For: 203.0.113.5\r\nCf-Ray: test";

/// Answers every request with the request it got.
fn echo() -> u16 {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut s in server.incoming().flatten() {
            let (mut head, mut byte) = (vec![], [0u8; 1]);
            while !head.ends_with(b"\r\n\r\n") && s.read(&mut byte).is_ok_and(|n| n == 1) {
                head.push(byte[0]);
            }
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n");
            let _ = s.write_all(&head);
        }
    });
    port
}

/// The request's forwarding headers as the app saw them, `name=value`, sorted.
fn seen(answer: &str) -> Vec<String> {
    let mut out: Vec<String> = live::body(answer)
        .lines()
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_lowercase().replace('_', "-"), v.trim()))
        .filter(|(k, _)| k == "forwarded" || (k.starts_with("x-forwarded-") && !matches!(k.as_str(), "x-forwarded-for" | "x-forwarded-server")))
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    out.sort();
    out
}

fn ask(e: &Engine, host: &str, target: &str, headers: &str) -> String {
    live::send_tls(e, host, &format!("GET {target} HTTP/1.0\r\nHost: {host}\r\n{headers}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_visitor_does_not_name_the_address_of_a_share() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let mut failed = vec![];
    for server in live::WEB_SERVERS {
        let Some([program, php]) = crate::test_tools::servers([server, "php"]) else { continue };
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        live::install(&e, server, "8.4.28", &program);
        live::install(&e, "php", "8.4.28", &php);
        let port = echo();
        let site = |name: &str| {
            let root = tmp.path().join("projects").join(name);
            std::fs::create_dir_all(root.join("public")).unwrap();
            std::fs::write(root.join("artisan"), "").unwrap();
            std::fs::write(root.join("public/index.php"), "<?php header('Content-Type: text/plain'); foreach ($_SERVER as $k => $v) if (str_starts_with($k, 'HTTP_')) echo substr($k, 5), ': ', $v, \"\\n\";").unwrap();
            Site { name: name.into(), root, share_subdomain: Some(format!("{name}-demo")), ..Default::default() }
        };
        let mut shop = site("shop");
        shop.proxy_routes = serde_json::from_value(serde_json::json!([{ "path": "/api", "port": port }])).unwrap();
        let mut octane = site("octane");
        octane.octane = Some(serde_json::json!({ "enabled": true, "port": port }));
        let mut proxy = site("proxy");
        (proxy.framework, proxy.proxy_port) = (Some("proxy".into()), Some(port));
        let mut vite = site("vite");
        (vite.framework, vite.proxy_port) = (Some("vite".into()), Some(port));
        live::use_server(&e, server, |c| c.sites.extend([shop, octane, proxy, vite]));
        let units = live::units(server);
        live::start(&e, &units).await;
        for (name, target) in [("shop", "/"), ("shop", "/api/x"), ("octane", "/"), ("proxy", "/"), ("vite", "/")] {
            let host = format!("{name}-demo.envkit.net");
            let normal = ask(&e, &host, target, TUNNEL);
            let (usual, forged) = (seen(&normal), seen(&ask(&e, &host, target, &format!("{EVIL}\r\n{TUNNEL}"))));
            let right = |h: &String| [format!("x-forwarded-host={host}"), "x-forwarded-port=443".into(), "x-forwarded-proto=https".into()].contains(h);
            eprintln!("{server} {name}{target}: {usual:?} / {forged:?}");
            if usual != forged || !usual.iter().all(right) || !usual.contains(&"x-forwarded-proto=https".into()) {
                failed.push(format!("{server} {name}{target}: {usual:?}, with a visitor's own: {forged:?}\n{normal}"));
            }
        }
        // The developer's own address: a proxy of theirs in front of it still says where it is.
        let own = seen(&ask(&e, "shop.test", "/", EVIL));
        eprintln!("{server} shop.test: {own:?}");
        for h in ["x-forwarded-port=80", "x-forwarded-prefix=/evil", "forwarded=for=1.2.3.4;host=evil.example;proto=http"] {
            if !own.contains(&h.to_string()) {
                failed.push(format!("{server} shop.test lost {h}: {own:?}"));
            }
        }
        live::stop(&e, &units).await;
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
