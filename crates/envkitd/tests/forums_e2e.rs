//! Sites → New project → Flarum / phpBB (Env-Kit/envkit-releases#233), end to end on a real
//! stack: the real envkitd in a fresh data folder installs PHP, MariaDB and nginx from EnvKit's
//! mirror, then each create installs what is missing, turns on the extensions, makes the
//! database, runs the forum's own installer with the admin account and links the site; the home
//! pages are fetched over HTTPS through the site's vhost. phpBB's routes (app.php/…) and its
//! refused private folders are checked through nginx too.
//! Needs network (the mirror, Packagist for Flarum, ~200 MB).
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn status_of(curl: &[&str], ca: &std::path::Path, host: &str, https: u16, path: &str) -> String {
    let out = std::process::Command::new(curl[0])
        .args(&curl[1..])
        .args(["-s", "-o", "NUL", "-w", "%{http_code}", "--max-time", "15", "--cacert"])
        .arg(ca)
        .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), &format!("https://{host}:{https}{path}")])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn flarum_and_phpbb_are_created_installed_and_served() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (mysql, http, https, fpm) = (free_port(), free_port(), free_port(), free_port());
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {mysql}\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n"),
    )
    .unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    for id in ["php", "mariadb", "nginx"] {
        let r = c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
        eprintln!("installed {id} {}", r["service"]["version"]);
    }
    let ca = data.join("certs").join("ca.crt");
    let curl: &[&str] = if cfg!(windows) { &["curl.exe", "--ssl-no-revoke"] } else { &["/usr/bin/curl"] };
    let get = |host: &str, path: &str| common::get_body(curl, &ca, host, https, path);
    let until_has = |host: &str, path: &str, want: &str| -> String {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let page = get(host, path);
            if page.contains(want) || Instant::now() > end {
                return page;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    };
    let root_of = |list: &Value, name: &str| list.as_array().unwrap().iter().find(|s| s["name"] == name).map(|s| std::path::PathBuf::from(s["root"].as_str().unwrap()));
    let admin = json!({ "title": "Envkit Board", "user": "admin", "password": "s3cret-pass!", "email": "admin@example.com" });

    // Refusals before anything is made.
    let e = c.call("sites.createPhpbb", json!({ "name": "board" })).await.unwrap_err();
    assert!(e.message.contains("admin account"), "{}", e.message);
    let e = c.call("sites.createFlarum", json!({ "name": "forum", "admin": { "user": "admin", "password": "short", "email": "a@b.c" } })).await.unwrap_err();
    assert!(e.message.contains("8 characters"), "{}", e.message);

    // phpBB.
    let t = Instant::now();
    let r = c.call("sites.createPhpbb", json!({ "name": "board", "admin": admin })).await.unwrap_or_else(|e| panic!("createPhpbb: {}", e.message));
    eprintln!("phpBB created in {:.1}s: {}", t.elapsed().as_secs_f32(), r["forum"]);
    assert_eq!((r["forum"]["kind"].clone(), r["forum"]["dbName"].clone(), r["forum"]["version"].clone()), (json!("phpbb"), json!("board"), json!("3.3.19")), "{r}");
    let board = root_of(&r["sites"], "board").expect("listed");
    let site = r["sites"].as_array().unwrap().iter().find(|s| s["name"] == "board").unwrap();
    assert_eq!(site["rewrite"], "phpbb", "{site}");
    assert!(!board.join("install").exists(), "install/ removed after the install");
    assert!(std::fs::read_to_string(board.join("config.php")).unwrap().contains("PHPBB_INSTALLED"));
    let index = until_has("board.test", "/", "Envkit Board");
    assert!(index.contains("Envkit Board") && index.contains("phpBB"), "the board index: {}", &index[..index.len().min(2000)]);
    assert!(!index.contains("Please delete, move or rename the install directory"), "{}", &index[..index.len().min(2000)]);
    assert!(!index.contains("Deprecated:") && !index.contains("Fatal error"), "no PHP notices on the index: {}", &index[..index.len().min(2000)]);
    // A route through app.php with a PATH_INFO, and the private folders refused.
    let faq = get("board.test", "/app.php/help/faq");
    assert!(faq.contains("Frequently Asked Questions"), "app.php/help/faq: {}", &faq[..faq.len().min(2000)]);
    // The admin account from the dialog logs in (the login form's token, then the post).
    let jar = tmp.path().join("phpbb-cookies.txt");
    let phpbb = |extra: &[&str], path: &str| -> String {
        let out = std::process::Command::new(curl[0])
            .args(&curl[1..])
            .args(["-sS", "-L", "--max-time", "20", "--cacert"])
            .arg(&ca)
            .arg("-b")
            .arg(&jar)
            .arg("-c")
            .arg(&jar)
            .args(["--resolve", &format!("board.test:{https}:127.0.0.1")])
            .args(extra)
            .arg(format!("https://board.test:{https}{path}"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let form = phpbb(&[], "/ucp.php?mode=login");
    let input = |n: &str| -> String {
        let at = form.find(&format!("name=\"{n}\" value=\"")).unwrap_or_else(|| panic!("{n} in the login form: {}", &form[..form.len().min(3000)]));
        let rest = &form[at + n.len() + 15..];
        rest[..rest.find('"').unwrap()].to_string()
    };
    let (token, created, sid) = (input("form_token"), input("creation_time"), input("sid"));
    let body = format!("username=admin&password=s3cret-pass%21&login=Login&redirect=.%2Findex.php&form_token={token}&creation_time={created}&sid={sid}");
    // phpBB refuses a form posted in the same second it was made.
    std::thread::sleep(Duration::from_secs(2));
    let after = phpbb(&["--data", &body], &format!("/ucp.php?mode=login&sid={sid}"));
    assert!(after.contains("mode=logout"), "admin logged in to phpBB: {}", &after[..after.len().min(3000)]);
    assert_eq!(status_of(curl, &ca, "board.test", https, "/config.php"), "403");
    assert_eq!(status_of(curl, &ca, "board.test", https, "/store/"), "403");
    // Case-insensitive filesystems: the same folders under another spelling are refused too.
    assert_eq!(status_of(curl, &ca, "board.test", https, "/STORE/"), "403");
    assert_eq!(status_of(curl, &ca, "board.test", https, "/Config.php"), "403");

    // Flarum (Composer is installed by the flow).
    let t = Instant::now();
    let r = c
        .call("sites.createFlarum", json!({ "name": "forum", "admin": { "title": "Envkit Forum", "user": "admin", "password": "s3cret-pass!", "email": "admin@example.com" } }))
        .await
        .unwrap_or_else(|e| panic!("createFlarum: {}", e.message));
    eprintln!("Flarum created in {:.1}s: {}", t.elapsed().as_secs_f32(), r["forum"]);
    assert_eq!((r["forum"]["kind"].clone(), r["forum"]["dbName"].clone()), (json!("flarum"), json!("forum")), "{r}");
    let forum = root_of(&r["sites"], "forum").expect("listed");
    assert!(forum.join("config.php").is_file(), "flarum install wrote config.php");
    assert!(!forum.join(".envkit-flarum-install.json").exists(), "the install file (admin password) is gone");
    let page = until_has("forum.test", "/", "Envkit Forum");
    assert!(page.contains("Envkit Forum") && page.contains("flarum"), "the forum page: {}", &page[..page.len().min(2000)]);
    let api = get("forum.test", "/api");
    assert!(api.contains("\"title\":\"Envkit Forum\""), "Flarum's API through the front controller: {}", &api[..api.len().min(1000)]);
    assert!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap().as_array().unwrap().iter().any(|d| d == "forum"));
    // The admin account from the dialog logs in (Flarum's token endpoint).
    let out = std::process::Command::new(curl[0])
        .args(&curl[1..])
        .args(["-sS", "--max-time", "15", "--cacert"])
        .arg(&ca)
        .args(["--resolve", &format!("forum.test:{https}:127.0.0.1"), "-H", "Content-Type: application/json", "-d", r#"{"identification":"admin","password":"s3cret-pass!"}"#])
        .arg(format!("https://forum.test:{https}/api/token"))
        .output()
        .unwrap();
    let token = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(token.contains("\"token\"") && token.contains("\"userId\":1"), "admin login: {token}");

    // A failed create rolls back: the folder exists already.
    let e = c.call("sites.createPhpbb", json!({ "name": "board2", "admin": admin, "targetDir": tmp.path().join("nope").to_string_lossy() })).await.unwrap_err();
    assert!(e.message.contains("Not a configured project root"), "{}", e.message);

    for id in ["nginx", "php", "mariadb"] {
        let _ = c.call("services.stop", json!({ "id": id })).await;
    }
}
