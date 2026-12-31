//! The rendered nginx.conf in a real nginx: file types and many open connections, with
//! the same `ENVKIT_TEST_SERVERS` folder as share_guard_live.rs (only its `nginx` is used).

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::settings::config::Site;

/// Proxied requests held open at once: two connections each, under the 1024 of nginx.conf.
const OPEN: usize = 480;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn open(port: u16, host: &str, target: &str) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(format!("GET {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    s
}

async fn content_type(port: u16, host: &str, target: &str) -> String {
    let mut got = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(20), open(port, host, target).await.read_to_string(&mut got)).await;
    assert!(got.starts_with("HTTP/1.1 200"), "{host}{target}: {got}");
    let line = got.lines().find(|l| l.to_ascii_lowercase().starts_with("content-type:"));
    line.map_or(String::new(), |l| l[13..].trim().to_string())
}

/// A dev server that starts an answer and keeps it open. On both loopback addresses, as nginx
/// tries both and a refused one takes 2 s on Windows.
async fn streaming_server() -> u16 {
    let (l4, l6) = loop {
        let l4 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        if let Ok(l6) = TcpListener::bind(("::1", l4.local_addr().unwrap().port())).await {
            break (l4, l6);
        }
    };
    let port = l4.local_addr().unwrap().port();
    for l in [l4, l6] {
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nX-Accel-Buffering: no\r\n\r\ndata: one\n\n").await;
                    while s.read(&mut buf).await.is_ok_and(|n| n > 0) {}
                });
            }
        });
    }
    port
}

/// A PHP that answers with the names and values nginx sent it.
async fn php_that_tells() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let mut params = vec![];
            loop {
                let mut head = [0u8; 8];
                if s.read_exact(&mut head).await.is_err() {
                    break;
                }
                let mut body = vec![0u8; usize::from(u16::from_be_bytes([head[4], head[5]])) + usize::from(head[6])];
                s.read_exact(&mut body).await.unwrap();
                match head[1] {
                    4 => params.extend_from_slice(&body[..body.len() - usize::from(head[6])]),
                    5 => break,
                    _ => {}
                }
            }
            let (mut at, mut said) = (0, String::from("Content-Type: text/plain\r\n\r\n"));
            let len = |at: &mut usize| {
                let n = usize::from(params[*at]);
                if n < 128 {
                    *at += 1;
                    return n;
                }
                *at += 4;
                u32::from_be_bytes([params[*at - 4] & 127, params[*at - 3], params[*at - 2], params[*at - 1]]) as usize
            };
            while at < params.len() {
                let (n, v) = (len(&mut at), len(&mut at));
                said += &format!("{}=<{}>\n", String::from_utf8_lossy(&params[at..at + n]), String::from_utf8_lossy(&params[at + n..at + n + v]));
                at += n + v;
            }
            let mut out = vec![1u8, 6, 0, 1];
            out.extend((said.len() as u16).to_be_bytes());
            out.extend([0, 0]);
            out.extend(said.as_bytes());
            out.extend([1, 3, 0, 1, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            let _ = s.write_all(&out).await;
        }
    });
    port
}

/// Symfony before 2018 routes by these two headers whenever they are there, an empty one too: it
/// would show its home page for every address.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_site_never_sees_the_rewrite_headers() {
    let Some([nginx]) = crate::test_tools::servers(["nginx"]) else { return };
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    crate::test_tools::copy_dir(&nginx, &crate::services::installer::install_dir(&e.data, "nginx", "1.30.7"));
    crate::services::installer::set_active(&e.data, "nginx", "1.30.7").unwrap();
    let root = tmp.path().join("projects").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "").unwrap();
    let shop = Site { name: "shop".into(), root, share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()), ..Default::default() };
    let (http, https, php) = (free_port(), free_port(), php_that_tells().await);
    e.config
        .update(|c| {
            (c.ports.http, c.ports.https, c.ports.php_fpm) = (http, https, php);
            c.web_server = "nginx".into();
            c.lan_access = false;
            c.sites.push(shop);
            Ok(())
        })
        .unwrap();
    e.config.set_ephemeral_hosts([("shop".to_string(), "fuzzy-cats.trycloudflare.com".to_string())].into());
    crate::engine::apply_current(&e.config, &e.data).unwrap();
    if let Err(err) = e.supervisor.start_up("nginx").await {
        panic!("nginx did not start: {err}\n{}", std::fs::read_to_string(e.data.log_for("nginx-error")).unwrap_or_default());
    }
    let ask = async |host: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", http)).await.unwrap();
        s.write_all(format!("GET /products HTTP/1.1\r\nHost: {host}\r\nX-Original-URL: /admin\r\nX-Rewrite-URL: /admin\r\nX-Mine: 1\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut got = String::new();
        let _ = tokio::time::timeout(Duration::from_secs(20), s.read_to_string(&mut got)).await;
        got
    };
    // (On its own address the site gets what was sent.)
    let own = ask("shop.test").await;
    assert!(own.contains("HTTP_X_ORIGINAL_URL=</admin>") && own.contains("HTTP_X_REWRITE_URL=</admin>"), "{own}");
    let shared = ask("fuzzy-cats.trycloudflare.com").await;
    assert!(shared.contains("HTTP_X_MINE=<1>") && shared.contains("REQUEST_URI=</products>"), "{shared}");
    assert!(!shared.contains("HTTP_X_ORIGINAL_URL") && !shared.contains("HTTP_X_REWRITE_URL"), "{shared}");
    let _ = e.supervisor.stop("nginx").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nginx_knows_the_types_and_holds_many_connections() {
    let Some([nginx]) = crate::test_tools::servers(["nginx"]) else { return };
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    crate::test_tools::copy_dir(&nginx, &crate::services::installer::install_dir(&e.data, "nginx", "1.30.7"));
    crate::services::installer::set_active(&e.data, "nginx", "1.30.7").unwrap();
    let site = |name: &str| {
        let root = tmp.path().join("projects").join(name);
        std::fs::create_dir_all(&root).unwrap();
        for ext in ["mjs", "wasm", "webp", "avif", "woff2", "webmanifest", "map", "json", "svg", "mp4", "pdf", "css", "own", "mine"] {
            std::fs::write(root.join(format!("a.{ext}")), "x").unwrap();
        }
        Site { name: name.into(), root, ..Default::default() }
    };
    let shop = site("shop");
    // nginx itself: a site's own `types` block takes the place of the shared list.
    let own = Site { nginx_extra: Some("types { application/x-own own; text/css css; image/webp webp; }".into()), ..site("own") };
    let dev = Site { proxy_port: Some(streaming_server().await), ..site("dev") };
    // What a user may have in a vhost file of their own, on the level of the shared list.
    let vhosts = super::custom_vhost_dir(&e.data);
    std::fs::create_dir_all(&vhosts).unwrap();
    std::fs::write(vhosts.join("mine.conf"), "types { text/x-mine mine; application/x-pdf-mine pdf; }\n").unwrap();
    let (http, https) = (free_port(), free_port());
    e.config
        .update(|c| {
            (c.ports.http, c.ports.https) = (http, https);
            c.web_server = "nginx".into();
            c.lan_access = false;
            c.sites.extend([shop, own, dev]);
            Ok(())
        })
        .unwrap();
    crate::engine::apply_current(&e.config, &e.data).unwrap();
    if let Err(err) = e.supervisor.start_up("nginx").await {
        panic!("nginx did not start: {err}\n{}", std::fs::read_to_string(e.data.log_for("nginx-error")).unwrap_or_default());
    }

    for (host, file, want) in [
        ("shop.test", "a.mjs", "application/javascript"),
        ("shop.test", "a.wasm", "application/wasm"),
        ("shop.test", "a.webp", "image/webp"),
        ("shop.test", "a.avif", "image/avif"),
        ("shop.test", "a.woff2", "font/woff2"),
        ("shop.test", "a.webmanifest", "application/manifest+json"),
        ("shop.test", "a.map", "application/json"),
        ("shop.test", "a.json", "application/json"),
        ("shop.test", "a.svg", "image/svg+xml"),
        ("shop.test", "a.mp4", "video/mp4"),
        ("shop.test", "a.mine", "text/x-mine"),
        ("shop.test", "a.pdf", "application/x-pdf-mine"),
        ("own.test", "a.own", "application/x-own"),
        ("own.test", "a.css", "text/css"),
        ("own.test", "a.webp", "image/webp"),
    ] {
        assert_eq!(content_type(http, host, &format!("/{file}")).await, want, "{host} {file}");
    }

    let mut held = vec![];
    for i in 0..OPEN {
        let mut s = open(http, "dev.test", "/events").await;
        let (mut got, mut buf) = (String::new(), [0u8; 1024]);
        while !got.contains("data: one") {
            let n = tokio::time::timeout(Duration::from_secs(20), s.read(&mut buf)).await.unwrap_or_else(|_| panic!("stream {i}: no answer")).unwrap();
            assert!(n > 0, "stream {i} was closed: {got}");
            got.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        held.push(s);
    }
    assert_eq!(content_type(http, "shop.test", "/a.css").await, "text/css", "a page still loads next to {OPEN} open streams");
    drop(held);
    let log = std::fs::read_to_string(e.data.log_for("nginx-error")).unwrap_or_default();
    assert!(!log.contains("worker_connections are not enough") && !log.contains("types_hash") && !log.contains("[emerg]"), "{log}");
    eprintln!("nginx-error.log:\n{log}");
    e.supervisor.stop("nginx").await.unwrap();
}

/// An app of the user's own (a "Reverse proxy" site) on one loopback address: which one, EnvKit
/// can't know. Windows takes 2 s to say that nothing listens on the other, and every second
/// request waited for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_proxied_app_answers_at_once_whichever_loopback_address_it_has() {
    let Some([nginx]) = crate::test_tools::servers(["nginx"]) else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    crate::test_tools::copy_dir(&nginx, &crate::services::installer::install_dir(&e.data, "nginx", "1.30.7"));
    crate::services::installer::set_active(&e.data, "nginx", "1.30.7").unwrap();
    let app = async |name: &str, address: &str| {
        let l = TcpListener::bind((address, 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let _ = s.read(&mut [0u8; 4096]).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await;
                });
            }
        });
        let root = tmp.path().join("projects").join(name);
        std::fs::create_dir_all(&root).unwrap();
        Site { name: name.into(), root, proxy_port: Some(port), ..Default::default() }
    };
    let mut sites = vec![app("four", "127.0.0.1").await];
    if TcpListener::bind("[::1]:0").await.is_ok() {
        sites.push(app("six", "::1").await);
    }
    let hosts: Vec<String> = sites.iter().map(|s| format!("{}.test", s.name)).collect();
    let (http, https) = (free_port(), free_port());
    e.config
        .update(|c| {
            (c.ports.http, c.ports.https) = (http, https);
            c.web_server = "nginx".into();
            c.lan_access = false;
            c.sites.extend(sites);
            Ok(())
        })
        .unwrap();
    crate::engine::apply_current(&e.config, &e.data).unwrap();
    if let Err(err) = e.supervisor.start_up("nginx").await {
        panic!("nginx did not start: {err}\n{}", std::fs::read_to_string(e.data.log_for("nginx-error")).unwrap_or_default());
    }
    for host in &hosts {
        let began = std::time::Instant::now();
        for _ in 0..6 {
            let mut got = String::new();
            let _ = tokio::time::timeout(Duration::from_secs(20), open(http, host, "/").await.read_to_string(&mut got)).await;
            assert!(got.starts_with("HTTP/1.1 200") && got.ends_with("ok"), "{host}: {got}");
        }
        // Before: three of the six took 2 s each.
        assert!(began.elapsed() < Duration::from_secs(4), "{host}: 6 requests took {:?}", began.elapsed());
    }
    let _ = e.supervisor.stop("nginx").await;
}

/// A Laravel site with a route `/web` and its assets in `public/web/assets`: the folder is there,
/// an index file is not, and `/web` was a 403 while `/web/resources` worked.
#[tokio::test(flavor = "multi_thread")]
async fn a_route_that_is_also_a_folder_reaches_the_app() {
    let Some([nginx]) = crate::test_tools::servers(["nginx"]) else { return };
    let tmp = tempfile::tempdir().unwrap();
    let e = crate::test_engine::engine(tmp.path());
    crate::test_tools::copy_dir(&nginx, &crate::services::installer::install_dir(&e.data, "nginx", "1.30.7"));
    crate::services::installer::set_active(&e.data, "nginx", "1.30.7").unwrap();
    let root = tmp.path().join("projects").join("mary");
    for (file, text) in [("index.php", ""), ("web/assets/site.css", "a{}"), ("docs/index.html", "the docs")] {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let listed = tmp.path().join("projects").join("listed");
    std::fs::create_dir_all(listed.join("files")).unwrap();
    std::fs::write(listed.join("files").join("one.txt"), "1").unwrap();
    let (http, https, php) = (free_port(), free_port(), php_that_tells().await);
    e.config
        .update(|c| {
            (c.ports.http, c.ports.https, c.ports.php_fpm) = (http, https, php);
            c.web_server = "nginx".into();
            c.lan_access = false;
            c.sites.push(Site { name: "mary".into(), root, ..Default::default() });
            c.sites.push(Site { name: "listed".into(), root: listed, nginx_extra: Some("autoindex on;".into()), ..Default::default() });
            Ok(())
        })
        .unwrap();
    crate::engine::apply_current(&e.config, &e.data).unwrap();
    if let Err(err) = e.supervisor.start_up("nginx").await {
        panic!("nginx did not start: {err}\n{}", std::fs::read_to_string(e.data.log_for("nginx-error")).unwrap_or_default());
    }
    let ask = async |host: &str, target: &str| {
        let mut got = String::new();
        let _ = tokio::time::timeout(Duration::from_secs(20), open(http, host, target).await.read_to_string(&mut got)).await;
        got
    };
    let mut wrong = vec![];
    let mut check = |what: &str, got: String, wanted: &[&str]| {
        if !wanted.iter().all(|w| got.contains(w)) {
            wrong.push(format!("{what}: {got}"));
        }
    };
    check("without the slash", ask("mary.test", "/web").await, &["HTTP/1.1 301", "/web/"]);
    check("the folder", ask("mary.test", "/web/?page=2").await, &["HTTP/1.1 200", "REQUEST_URI=</web/?page=2>", "SCRIPT_NAME=</index.php>", "QUERY_STRING=<page=2>"]);
    check("below it", ask("mary.test", "/web/resources").await, &["HTTP/1.1 200", "REQUEST_URI=</web/resources>"]);
    check("a file", ask("mary.test", "/web/assets/site.css").await, &["HTTP/1.1 200", "a{}"]);
    check("a folder with its own index", ask("mary.test", "/docs/").await, &["HTTP/1.1 200", "the docs"]);
    check("a listing the user turned on", ask("listed.test", "/files/").await, &["HTTP/1.1 200", "one.txt"]);
    let _ = e.supervisor.stop("nginx").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}
