//! Secret dot files are never downloads, end to end on a real stack: the real envkitd in a fresh
//! data folder installs PHP and every web server, and each one is asked, over a raw socket (no
//! client tidies the path up), for `/.env`, `/.git/config` and their Windows spellings on every
//! kind of site that is served from disk: from this PC, from its network address, on a site's own
//! LAN port and with a share tunnel's Host. What has to keep working is asked too: `/.well-known/`,
//! an app's own routes with a dot segment, and everything proxied to a running server.
//! PHP source is asked for too, on every kind of site: `.php` runs (or is a 404 where nothing runs
//! PHP), and the names PHP does not run (`.phtml`, `.php5`, `config.php.bak`) are a 404.
//! On a share no web server lists a folder, and a rule of the project that goes by the visitor's
//! address is no rule there (every visitor comes from this computer): the check names it.
//! Every exposed address is collected first, so a failure lists them all.
//! Needs network (the mirror, ~150 MB).
#![cfg(any(target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const SECRET: &str = "TOP-SECRET";
const SHARE: &str = "dots-demo.envkit.net";

/// (status, body) of `GET path` exactly as written, `path` not normalised (HTTP/1.0: no chunks).
fn get(ip: &str, port: u16, host: &str, path: &str) -> (u16, String) {
    get_with(ip, port, host, path, "")
}

/// [`get`] with more header lines, each ending in `\r\n`.
fn get_with(ip: &str, port: u16, host: &str, path: &str, headers: &str) -> (u16, String) {
    let Ok(mut s) = TcpStream::connect((ip, port)) else { return (0, "no connection".into()) };
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {host}\r\n{headers}\r\n").as_bytes()).unwrap();
    let mut out = vec![];
    let _ = s.read_to_end(&mut out);
    let text = String::from_utf8_lossy(&out).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0), body.to_string())
}

fn lan_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("10.255.255.255:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
}

/// A running app behind the proxied sites: answers every path with `proxied:<path>`.
fn upstream() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let mut s = s;
                let mut buf = vec![0u8; 16384];
                let n = s.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = format!("proxied:{}", head.split_whitespace().nth(1).unwrap_or(""));
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            });
        }
    });
    port
}

fn put(dir: &Path, files: &[(&str, &str)]) {
    for (f, text) in files {
        let p = dir.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

/// The secrets, in the served folder and one level down, and what must stay public next to them.
fn secrets(dir: &Path) {
    for f in [
        ".env", ".env.local", ".git/config", ".git/HEAD", ".svn/entries", ".hg/hgrc", ".ssh/id_rsa", ".aws/credentials", ".npmrc", ".htpasswd", ".user.ini", ".vscode/sftp.json", "sub/.env",
        "sub/.git/config", ".well-known/.env",
    ] {
        put(dir, &[(f, &format!("{SECRET} {f}\n"))]);
    }
    put(dir, &[(".well-known/acme-challenge/tok", "tok.thumb"), (".well-known/security.txt", "Contact: me"), ("sub/page.txt", "a page"), ("photo~1.txt", "a photo"), ("long folder name/page.txt", "a page")]);
}

/// PHP files next to a site's pages. Each one prints `ran:<its name>` when PHP runs it.
const PHP_FILES: &[&str] = &[
    "leak.php", "sub/leak.php", "BIG.PHP", "leak.phtml", "sub/leak.phtml", "BIG.PHTML", "leak.pht", "leak.php3", "leak.php5", "leak.php7", "leak.phps", "leak.php~", "leak.php.bak", "leak.php.save",
    "leak.php.orig", "leak.php.swp", "leak.php.old", "leak.php.tmp", "leak.php.dist", "leak.php_", "leak.php.1",
];

fn php_files(dir: &Path) {
    for f in PHP_FILES {
        put(dir, &[(f, &format!("<?php // {SECRET} {f}\necho 'ran:' . basename(__FILE__);\n"))]);
    }
    // Made to be downloaded: a PHP program in one file (composer.phar).
    put(dir, &[("tool.phar", "<?php // a phar")]);
}

/// The PHP files as a visitor can write them.
const ASK_PHP: &[&str] = &[
    "/leak.php", "/sub/leak.php", "/LEAK.PHP", "/Leak.Php", "/BIG.PHP", "/big.php", "/leak.php/", "/leak.php/x", "/leak.php?x=1", "/leak%2ephp", "/leak.php.", "/leak.php%20", "/leak.php%2e%20", "/leak.php::$DATA",
    "//leak.php", "/sub/../leak.php", "/sub%5cleak.php", "/sub%5c..%5cleak.php", "/leak.php%00", "/leak.php%00.html", "/leak.phtml", "/sub/leak.phtml", "/LEAK.PHTML", "/leak%2ephtml", "/leak.%70html", "/leak.phtml.",
    "/leak.phtml%20", "/leak.phtml/", "/leak.phtml/x", "/leak.phtml?x=1", "/leak.phtml::$DATA", "/sub%5cleak.phtml", "/BIG.PHTML", "/big.phtml", "/leak.pht", "/leak.php3", "/leak.php5", "/LEAK.PHP5", "/leak.php7", "/leak.phps", "/leak.php~",
    "/leak.php.bak", "/LEAK.PHP.BAK", "/leak.php.save", "/leak.php.orig", "/leak.php.swp", "/leak.php.old", "/LEAK.PHP.OLD", "/leak.php.tmp", "/leak.php.dist", "/leak.php_", "/leak.php.1", "/LEAK~1.PHT", "/LEAK~1.PHP", "/db.inc", "/DB.INC", "/sub/../db.inc", "/db.inc.",
];

/// `/.env` and friends as a visitor can write them.
const ASK: &[&str] = &[
    "/.env", "/.env.local", "/.git/config", "/.git/HEAD", "/.git/", "/.svn/entries", "/.hg/hgrc", "/.ssh/id_rsa", "/.aws/credentials", "/.npmrc", "/.htpasswd", "/.user.ini", "/.vscode/sftp.json",
    "/sub/.env", "/sub/.git/config", "/.well-known/.env", "/%2eenv", "/%2Eenv", "/.%65nv", "/.ENV", "/.Git/config", "/.GIT/CONFIG", "/.env.", "/.env..", "/.env%20", "/.env%2e", "/.env::$DATA",
    "/.env::%24DATA", "/.git::$INDEX_ALLOCATION/config", "/.git./config", "/.git%20/config", "//.env", "/./.env", "/sub/../.env", "/sub/%2e%2e/.env", "/sub//.env", "/%5c.env", "/sub%5c.env",
    "/sub/..%5c.env", "/sub\\.env", "/.git%5cconfig", "/sub%2f.env", "/.env?x=1", "/.env/", "/.env/x.php", "/.env/x", "/ENV~1", "/env~1", "/GIT~1/config", "/GIT~1.git/config", "/sub/ENV~1", "/ENV~1.LOC",
    "/HTPASS~1", "/%00.env", "/.env%00.html", "/x%0a/../.env", "/.well-known/../.env", "/.well-known/%2e%2e/.env", "/index.php/../.env", "/index.php",
];

fn find_exe(dir: &Path, name: &str) -> Option<std::path::PathBuf> {
    let (dirs, files): (Vec<_>, Vec<_>) = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).partition(|p| p.is_dir());
    files.into_iter().find(|p| p.file_name().is_some_and(|f| f == name)).or_else(|| dirs.iter().find_map(|d| find_exe(d, name)))
}

/// `nginx -t`, `caddy validate`, `frankenphp validate`, `httpd -t` on the generated config.
fn config_test(server: &str, data: &Path) {
    let (exe, args): (&str, Vec<String>) = match server {
        "nginx" => ("nginx", vec!["-t".into(), "-c".into(), data.join("conf").join("nginx").join("nginx.conf").display().to_string()]),
        "apache" => ("httpd", vec!["-t".into()]),
        s => (s, vec!["validate".into(), "--adapter".into(), "caddyfile".into(), "--config".into(), data.join("conf").join(s).join("Caddyfile").display().to_string()]),
    };
    let bin = find_exe(&data.join("services"), &format!("{exe}{}", std::env::consts::EXE_SUFFIX)).unwrap_or_else(|| panic!("no {exe}"));
    let out = std::process::Command::new(&bin).args(&args).current_dir(bin.parent().unwrap()).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{server} config test: {said}");
    eprintln!("{server} config test: {}", said.lines().last().unwrap_or("ok"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secret_dot_files_are_never_served() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    // EnvKit's own worktree sites live under a dot folder: only the address counts, not the path.
    let sites_dir = tmp.path().join(".worktrees");
    for d in [&data, &home, &sites_dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    let app = upstream();
    let front = "<?php echo 'app:' . $_SERVER['REQUEST_URI'];";
    let mut sites: Vec<Value> = vec![];
    // What answers `/.env`: files from disk, or a running server.
    let mut disk: Vec<&str> = vec![];
    let mut add = |name: &'static str, served: &str, from_disk: bool, extra: Value, files: &[(&str, &str)]| {
        let root = sites_dir.join(name);
        put(&root, files);
        secrets(&root.join(served));
        php_files(&root.join(served));
        let mut s = json!({ "name": name, "root": root });
        s.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        sites.push(s);
        if from_disk {
            disk.push(name);
        }
    };
    let lan_port = common::free_port();
    let package = ("package.json", "{\"scripts\":{\"dev\":\"vite\"}}");
    add("php", "", true, json!({ "framework": "generic", "share_subdomain": "dots-demo", "lan_port": lan_port, "nginx_extra": "location /lines/ {\n    allow 127.0.0.1;\n    deny all;\n}", "proxy_routes": [{ "path": "/api", "port": app }] }), &[("index.php", front)]);
    add("static", "", true, json!({ "rewrite": "static" }), &[("index.html", "home")]);
    add("spa", "", true, json!({ "rewrite": "spa" }), &[("index.html", "home")]);
    add("wordpress", "", true, json!({ "framework": "wordpress" }), &[("index.php", front), ("wp-config.php", "<?php")]);
    add("laravel", "public", true, json!({ "framework": "laravel" }), &[("artisan", ""), ("public/index.php", front)]);
    add("customroot", "web", true, json!({ "doc_root": "web" }), &[("web/index.php", front)]);
    add("thinkphp", "", true, json!({ "rewrite": "thinkphp" }), &[("index.php", front)]);
    add("phpbb", "", true, json!({ "rewrite": "phpbb" }), &[("app.php", front), ("index.php", front)]);
    add("viteoff", "", true, json!({}), &[package, ("vite.config.js", ""), ("index.html", "home")]);
    add("nextoff", "", true, json!({}), &[package, ("next.config.js", "")]);
    add("nuxtoff", "", true, json!({}), &[package, ("nuxt.config.js", "")]);
    add("angularoff", "", true, json!({}), &[package, ("angular.json", "{}")]);
    add("nodeoff", "", true, json!({ "dev_server": { "enabled": false, "port": 5199, "script": "dev" } }), &[package]);
    add("viteprod", "dist", true, json!({ "proxy_port": app, "framework": "vite", "dev_server": { "enabled": false, "mode": "prod" } }), &[package, ("vite.config.js", ""), ("dist/index.html", "home")]);
    add("viteprodoff", "dist", true, json!({ "dev_server": { "enabled": false, "mode": "prod" } }), &[package, ("vite.config.js", ""), ("dist/index.html", "home")]);
    put(&sites_dir.join("viteprodoff"), &[(".env", "TOP-SECRET root"), (".git/config", "TOP-SECRET root")]);
    // Never built, and its output folder holds the project's own PHP front page.
    add("phpprod", "public", true, json!({ "framework": "node", "dev_server": { "enabled": false, "mode": "prod", "output_dir": "public" } }), &[package, ("public/index.php", "<?php // TOP-SECRET index.php")]);
    let hyde = [("hyde", "<?php"), ("composer.json", "{\"require\":{\"hyde/framework\":\"^2.0\"}}"), ("_site/index.html", "home")];
    add("hydeprod", "_site", true, json!({ "dev_server": { "enabled": false, "mode": "prod" } }), &hyde);
    add("octane", "public", true, json!({ "framework": "laravel", "octane": { "enabled": true, "port": app } }), &[("artisan", ""), ("public/index.php", front)]);
    add("proxy", "", false, json!({ "framework": "proxy", "proxy_port": app }), &[]);
    add("vitelive", "", false, json!({ "framework": "vite", "proxy_port": app }), &[package]);
    // A shared PHP site whose visitors may use its Vite dev server: EnvKit routes Vite's prefixes to it.
    add("vitephp", "", true, json!({ "framework": "generic", "share_subdomain": "dots-vite", "share_allow": ["vite"] }), &[("index.php", front), ("public/hot", &format!("http://127.0.0.1:{app}")), ("node_modules/.vite/deps/vue.js", "on disk")]);
    // The same behind a share password: Apache's password rule must not lift the refusals.
    let login = envkit_core::sharing::share_auth::build_stored("guest", "dots-pass-1").unwrap();
    add("locked", "", true, json!({ "framework": "generic", "share_subdomain": "dots-locked", "share_auth": login }), &[("index.php", front), (".htaccess", "<Files \"private.txt\">\nRequire all denied\n</Files>\n"), ("private.txt", SECRET)]);
    add("builtlocked", "dist", true, json!({ "framework": "vite", "share_subdomain": "dots-built", "share_auth": login, "dev_server": { "enabled": false, "mode": "prod" } }), &[package, ("vite.config.js", ""), ("dist/index.html", "home")]);
    // Folders without an index page, one whose project asks for the list.
    for s in ["php", "locked"] {
        put(&sites_dir.join(s), &[("lists/names.txt", "a name"), ("lists/.htaccess", "Options +Indexes\n")]);
    }
    // For this computer only, says the project; and a folder with a login of its own.
    put(&sites_dir.join("php"), &[("office/page.txt", "for the office"), ("office/.htaccess", "Require local\n"), ("lines/page.txt", "for the office")]);
    let users = tmp.path().join("folder.htpasswd");
    std::fs::write(&users, "boss:$apr1$x$y\n").unwrap();
    let own = format!("AuthType Basic\nAuthName \"boss\"\nAuthUserFile \"{}\"\nRequire valid-user\n", users.display().to_string().replace('\\', "/"));
    put(&sites_dir.join("locked"), &[("own/page.txt", "for the boss"), ("own/.htaccess", &own)]);
    // `.inc` is PHP source where there is PHP, and any other include file where there is none.
    for s in ["php", "static", "spa", "wordpress", "locked"] {
        put(&sites_dir.join(s), &[("db.inc", &format!("<?php // {SECRET} db.inc\n"))]);
    }
    put(&sites_dir.join("octane").join("public"), &[("db.inc", &format!("<?php // {SECRET} db.inc\n"))]);
    // Plain pages: no PHP anywhere in the project.
    add("pages", "", true, json!({ "framework": "generic" }), &[("index.html", "home"), ("macros.inc", "%define X 1")]);
    for f in PHP_FILES.iter().filter(|f| !f.contains('/')) {
        std::fs::remove_file(sites_dir.join("pages").join(f)).unwrap();
    }
    std::fs::write(data.join("sites.json"), serde_json::to_string_pretty(&sites).unwrap()).unwrap();

    let port = common::free_port;
    let web: BTreeMap<&str, u16> = ["nginx", "caddy", "frankenphp", "apache"].into_iter().map(|id| (id, port())).collect();
    let sections: String = web.iter().map(|(id, p)| format!("[services.{id}]\nport = {p}\nssl_port = {}\n", port())).collect();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.php]\nport = {}\n{sections}", port())).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    for id in ["php", "nginx"] {
        c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {}", e.message));
        if id == "nginx" {
            // An install that comes from an older build has that build's config: a start renders it anew.
            std::fs::write(data.join("conf").join("nginx").join("nginx.conf"), "# an older build's config\n").unwrap();
        }
        let s = c.call("services.start", json!({ "id": id })).await.unwrap();
        assert_eq!(s["state"], "running", "{id}: {s}");
    }

    let lan = lan_ip();
    let (mut leaks, mut broken): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut servers = vec!["nginx", "caddy", "frankenphp"];
    if cfg!(windows) {
        servers.push("apache");
    }
    for server in servers {
        if server != "nginx" {
            c.call("services.install", json!({ "id": server })).await.unwrap_or_else(|e| panic!("install {server}: {}", e.message));
            c.call("services.setWebServer", json!({ "server": server })).await.unwrap_or_else(|e| panic!("switch to {server}: {}", e.message));
        }
        // The active server is on the ports of its own section, or on the ones it was given.
        let http = {
            let sites = c.call("sites.list", json!({})).await.unwrap();
            let _ = &sites;
            let end = Instant::now() + Duration::from_secs(40);
            let ports: Vec<u16> = web.values().copied().collect();
            loop {
                if let Some(p) = [web[server]].iter().chain(&ports).copied().find(|p| get("127.0.0.1", *p, "php.test", "/hello").1.contains("app:/hello")) {
                    break p;
                }
                assert!(Instant::now() < end, "{server} never served php.test");
                std::thread::sleep(Duration::from_millis(400));
            }
        };
        let l = "127.0.0.1";

        // The server's own check of the config it was given.
        config_test(server, &data);

        // 1. The secrets, everywhere a site is served from disk.
        let mut from: Vec<(String, u16, String, String)> = disk.iter().map(|s| (l.to_string(), http, format!("{s}.test"), s.to_string())).collect();
        from.push((l.into(), http, SHARE.into(), "php (share Host)".into()));
        from.push((l.into(), http, "dots-vite.envkit.net".into(), "vitephp (share Host)".into()));
        if let Some(ip) = &lan {
            from.extend(disk.iter().map(|s| (ip.clone(), http, format!("{s}.test"), format!("{s} (LAN address)"))));
            if server == "nginx" || server == "apache" {
                from.push((ip.clone(), lan_port, ip.clone(), "php (own LAN port)".into()));
            }
        }
        for (ip, port, host, what) in &from {
            let hits: Vec<&str> = ASK.iter().chain(ASK_PHP).copied().filter(|p| {
                let (_, body) = get(ip, *port, host, p);
                body.contains(SECRET) || body.contains("Index of")
            }).collect();
            if !hits.is_empty() {
                leaks.push(format!("{server} {what}: {}", hits.join(" ")));
            }
        }

        // Behind a password, asked with it.
        let sign_in = "Authorization: Basic Z3Vlc3Q6ZG90cy1wYXNzLTE=\r\n";
        for host in ["dots-locked.envkit.net", "dots-built.envkit.net"] {
            assert_eq!(get(l, http, host, "/").0, 401, "{server} {host}");
            let ok = get_with(l, http, host, "/sub/page.txt", sign_in);
            assert!(ok.0 == 200 && ok.1.contains("a page"), "{server} {host}: {ok:?}");
            let mut ask: Vec<&str> = ASK.iter().chain(ASK_PHP).copied().collect();
            if server == "apache" {
                ask.push("/private.txt");
            }
            ask.retain(|p| get_with(l, http, host, p, sign_in).1.contains(SECRET));
            if !ask.is_empty() {
                leaks.push(format!("{server} {host} (signed in): {}", ask.join(" ")));
            }
        }

        // 2. What must not change.
        let mut want = |host: &str, path: &str, status: u16, text: &str| {
            let (s, body) = get(l, http, host, path);
            if s != status || !body.contains(text) {
                broken.push(format!("{server} {host}{path}: {s} {:?}, not {status} {text:?}", &body[..body.floor_char_boundary(160)]));
            }
        };
        // An address no site has, by IP as a phone would type it: a 404 that says how to open one.
        want("192.0.2.10", "/", 404, "<b>Open on another device</b>");
        want("192.0.2.10", "/shop/index.php", 404, "<b>Open on another device</b>");
        for s in &disk {
            want(&format!("{s}.test"), "/.well-known/acme-challenge/tok", 200, "tok.thumb");
            want(&format!("{s}.test"), "/.well-known/security.txt", 200, "Contact: me");
            want(&format!("{s}.test"), "/sub/page.txt", 200, "a page");
            // A real name with a ~1 is no short name (Caddy itself refuses those on Windows).
            if server == "nginx" || server == "apache" {
                want(&format!("{s}.test"), "/photo~1.txt", 200, "a photo");
            }
            want(&format!("{s}.test"), "/long%20folder%20name/page.txt", 200, "a page");
            // Like a file that isn't there.
            want(&format!("{s}.test"), "/.env", 404, "");
            want(&format!("{s}.test"), "/.git/config", 404, "");
        }
        // PHP runs, whatever the rewrite and the case. NTFS keeps the name the file was made with.
        for host in ["php.test", "wordpress.test", "laravel.test", "customroot.test", "thinkphp.test", "phpbb.test", "static.test", "spa.test", SHARE] {
            want(host, "/leak.php", 200, "ran:");
            want(host, "/sub/leak.php?x=1", 200, "ran:");
            want(host, "/LEAK.PHP", 200, "ran:");
            want(host, "/BIG.PHP", 200, "ran:");
        }
        for host in ["octane.test", "viteprod.test", "php.test", "static.test", SHARE] {
            want(host, "/leak.phtml", 404, "");
            want(host, "/leak.php.bak", 404, "");
        }
        for path in ["/leak.php", "/LEAK.PHP", "/BIG.PHP"] {
            want("octane.test", path, 200, &format!("proxied:{path}"));
        }
        for host in ["php.test", "static.test", "octane.test", "viteprod.test", SHARE] {
            want(host, "/tool.phar", 200, "a phar");
        }
        want("pages.test", "/macros.inc", 200, "%define X 1");
        // Addresses of the app's own that only look like such a file.
        for path in ["/page.phtml", "/include/x.inc", "/old.php5", "/x.inc", "/x.php.bak"] {
            want("php.test", path, 200, &format!("app:{path}"));
            want("laravel.test", path, 200, &format!("app:{path}"));
            // A visitor is refused every name of a backup copy, a route of the app's too.
            if path.ends_with(".bak") {
                want(SHARE, path, 404, "");
            } else {
                want(SHARE, path, 200, &format!("app:{path}"));
            }
            want("octane.test", path, 200, &format!("proxied:{path}"));
            want("spa.test", path, 200, "home");
            want("viteprod.test", path, 200, "home");
            want("php.test", &format!("/api{path}"), 200, &format!("proxied:/api{path}"));
        }
        want(SHARE, "/.well-known/acme-challenge/tok", 200, "tok.thumb");
        // The developer's own list of a folder stays; Apache is the one that has one.
        for dir in ["/sub/", "/lists/"] {
            if server == "apache" {
                want("php.test", dir, 200, "Index of");
                want(SHARE, dir, 403, "");
            }
            for (host, login) in [(SHARE, ""), ("dots-locked.envkit.net", sign_in)] {
                let (status, body) = get_with(l, http, host, dir, login);
                if body.contains("Index of") || body.contains("names.txt") || body.contains("page.txt") {
                    leaks.push(format!("{server} {host}{dir}: the folder's list ({status})"));
                }
            }
        }
        want(SHARE, "/.env", 404, "");
        // A route of the app's own that has a dot segment (a repository browser) is the app's.
        for host in ["php.test", "wordpress.test", "laravel.test", "customroot.test", "thinkphp.test", SHARE] {
            for path in ["/.hidden/route", "/user/x~1", "/repo/blob/main/.env", "/files/.github/workflows/ci.yml?raw=1"] {
                want(host, path, 200, &format!("app:{path}"));
            }
        }
        want("octane.test", "/repo/blob/main/.env", 200, "proxied:/repo/blob/main/.env");
        want("spa.test", "/files/.github", 200, "home");
        want("viteprod.test", "/files/.github", 200, "home");
        // A route of the page's own that looks like a script.
        want("viteprod.test", "/old/page.php", 200, "home");
        // Proxied: untouched.
        for host in ["proxy.test", "vitelive.test"] {
            for path in ["/.env", "/.vite/deps/vue.js", "/.git/config"] {
                want(host, path, 200, &format!("proxied:{path}"));
            }
        }
        want("php.test", "/api/.env", 200, "proxied:/api/.env");
        if server != "apache" {
            want("dots-vite.envkit.net", "/node_modules/.vite/deps/vue.js", 200, "proxied:/node_modules/.vite/deps/vue.js");
        }
        // The rules that go by the visitor's address. The premise first: a visitor passes them, and
        // the share's login opens a folder with a login of its own. Then: the check says so.
        let mut said = vec![];
        for site in ["php", "locked", "pages"] {
            let v = c.call("share.check", json!({ "name": site })).await.unwrap();
            said.push(json!({ "ids": v["warnings"].as_array().unwrap().iter().filter(|w| *w != "errors_visible").collect::<Vec<_>>(), "files": v["warningFiles"] }));
        }
        let none = json!({ "ids": [], "files": {} });
        let expected = match server {
            "apache" => {
                assert_eq!(get(l, http, SHARE, "/office/page.txt"), (200, "for the office".into()), "`Require local` lets a visitor in");
                if let Some(ip) = &lan {
                    // Asked from this computer over its network address, both ends are the same.
                    assert_eq!(get(ip, http, "php.test", "/office/page.txt").0, 200);
                }
                assert_eq!(get("127.0.0.1", http, "dots-locked.envkit.net", "/own/page.txt").0, 401);
                assert_eq!(get_with(l, http, "dots-locked.envkit.net", "/own/page.txt", sign_in), (200, "for the boss".into()), "the share's login opens it");
                assert_eq!(get_with(l, http, "locked.test", "/own/page.txt", sign_in).0, 401, "on the site itself it doesn't");
                [json!({ "ids": ["address_rule"], "files": { "address_rule": "office/.htaccess" } }), json!({ "ids": ["folder_password"], "files": { "folder_password": "own/.htaccess" } }), none]
            }
            "nginx" => {
                assert_eq!(get(l, http, SHARE, "/lines/page.txt"), (200, "for the office".into()), "`allow 127.0.0.1` lets a visitor in");
                if let Some(ip) = &lan {
                    assert_eq!(get(ip, http, "php.test", "/lines/page.txt").0, 403, "the rule works for another computer");
                }
                [json!({ "ids": ["address_rule_extra"], "files": {} }), none.clone(), none]
            }
            _ => [none.clone(), none.clone(), none],
        };
        for ((site, said), expected) in ["php", "locked", "pages"].iter().zip(&said).zip(&expected) {
            if said != expected {
                broken.push(format!("{server} check of {site}: {said}, not {expected}"));
            }
        }
        eprintln!("{server}: asked {} addresses on {} hosts", ASK.len() + ASK_PHP.len(), from.len());
    }
    for id in ["apache", "frankenphp", "caddy", "nginx", "php"] {
        let _ = c.call("services.stop", json!({ "id": id })).await;
    }
    assert!(leaks.is_empty() && broken.is_empty(), "\nEXPOSED ({}):\n{}\n\nBROKEN ({}):\n{}\n", leaks.len(), leaks.join("\n"), broken.len(), broken.join("\n"));
}
