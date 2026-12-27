//! Import from Laragon / XAMPP / WampServer / Herd through the real daemon on every OS: the
//! read-only detectors against fake installs in a throwaway dir (no real Laragon, XAMPP, Wamp or
//! Herd is looked at) and the Herd site import end to end.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};

fn write(path: &std::path::Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detectors_read_fake_installs() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn(&data, &home).await;

    // Laragon: www + a second root from laragon.ini, two PHPs, MariaDB with a datadir and two databases.
    let lar = tmp.path().join("laragon");
    let docs = tmp.path().join("docs");
    std::fs::create_dir_all(docs.join("blog")).unwrap();
    std::fs::create_dir_all(lar.join("www/shop")).unwrap();
    write(&lar.join("usr/laragon.ini"), &format!("[laragon]\nDataDir={}\nDocumentRootList={}||{}\n", lar.join("data").display(), docs.display(), tmp.path().join("gone").display()));
    std::fs::create_dir_all(lar.join("bin/php/php-8.2.12-Win32")).unwrap();
    std::fs::create_dir_all(lar.join("bin/php/php-8.3.1-Win32")).unwrap();
    std::fs::create_dir_all(lar.join("bin/nodejs/node-v20")).unwrap();
    let mysql = lar.join("bin/mysql/mariadb-11.2.2");
    write(&mysql.join("bin/mysqld.exe"), "");
    write(&mysql.join("my.ini"), &format!("[mysqld]\ndatadir={}\n", lar.join("data/mysql-11.2").display()));
    for d in ["mysql", "shop_db", "web@002dstore", "performance_schema"] {
        std::fs::create_dir_all(lar.join("data/mysql-11.2").join(d)).unwrap();
    }
    write(&lar.join("data/mysql-11.2/aria_log_control"), "");
    let r = c.call("sites.laragonDetect", json!({ "root": lar })).await.unwrap();
    assert_eq!(r["found"], true, "{r}");
    assert_eq!(r["php"], json!(["8.3.1", "8.2.12"]), "newest first: {r}");
    assert_eq!(r["node"], "node-v20");
    let roots: Vec<&str> = r["projectsRoots"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(roots, [docs.to_str().unwrap(), lar.join("www").to_str().unwrap()], "{r}");
    assert_eq!(r["db"]["family"], "mariadb");
    assert_eq!(r["db"]["version"], "11.2.2");
    let mut dbs: Vec<&str> = r["db"]["databases"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    dbs.sort();
    assert_eq!(dbs, ["shop_db", "web-store"], "system schemas dropped, names decoded: {r}");
    // The MCP tool answers with the same report.
    assert_eq!(c.call("laragon_detect", json!({ "root": lar })).await.unwrap(), r);
    assert_eq!(c.call("sites.laragonDetect", json!({ "root": tmp.path().join("nope") })).await.unwrap()["found"], false);

    // XAMPP: htdocs projects without XAMPP's own pages, and a vhost with a custom hostname.
    let xam = tmp.path().join("xampp");
    for d in ["htdocs/app", "htdocs/dashboard", "htdocs/img", "htdocs/.hidden", "mysql/bin"] {
        std::fs::create_dir_all(xam.join(d)).unwrap();
    }
    write(&xam.join("mysql/bin/mysqld.exe"), "");
    write(&xam.join("php/php.exe"), "");
    write(&xam.join("php/php.ini"), "extension=curl\n;extension=gd\nextension=mbstring\n");
    write(&xam.join("readme_en.txt"), "+ PHP 8.2.12 (VS16 x64)\n+ MariaDB 10.4.32\n");
    let outside = tmp.path().join("shop-src");
    std::fs::create_dir_all(&outside).unwrap();
    write(
        &xam.join("apache/conf/extra/httpd-vhosts.conf"),
        &format!("<VirtualHost *:80>\n  ServerName shop.local\n  DocumentRoot \"{}\"\n</VirtualHost>\n", outside.display().to_string().replace('\\', "/")),
    );
    let x = c.call("sites.xamppDetect", json!({ "root": xam })).await.unwrap();
    assert_eq!(x["found"], true, "{x}");
    assert_eq!(x["projects"], json!(["app"]), "{x}");
    assert_eq!(x["php"]["extensions"], json!(["curl", "mbstring"]), "{x}");
    assert_eq!(x["php"]["version"], "8.2.12");
    assert!(x["sites"].as_array().unwrap().iter().any(|s| s["hostname"] == "shop.local"), "{x}");
    assert_eq!(c.call("sites.xamppDetect", json!({ "root": tmp.path().join("nope") })).await.unwrap()["found"], false);

    // WampServer: nothing there. (No ports are held on a fake root.)
    let w = c.call("wamp_detect", json!({ "root": tmp.path().join("wamp64") })).await.unwrap();
    assert_eq!((w["found"].clone(), w["heldPorts"].clone()), (json!(false), json!([])), "{w}");
    assert_eq!(c.call("sites.wampDetect", json!({})).await.unwrap()["dbs"], json!([]));

    // The default Laragon locations are Windows paths: absent here.
    assert_eq!(c.call("sites.laragonDir", json!({})).await.unwrap(), json!(if cfg!(windows) && std::path::Path::new("C:\\laragon").exists() { c.call("sites.laragonDir", json!({})).await.unwrap() } else { json!("") }));
    let default_root = std::path::Path::new(envkit_core::importing::laragon::LARAGON_DEFAULT_ROOT);
    assert_eq!(c.call("sites.laragonRoot", json!({})).await.unwrap(), json!(if default_root.exists() { default_root.display().to_string() } else { String::new() }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn herd_detect_and_import() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let parked = tmp.path().join("Herd");
    for d in ["blog", "Shop_Two", ".hidden"] {
        std::fs::create_dir_all(parked.join(d)).unwrap();
    }
    std::fs::create_dir_all(home.join("x")).unwrap();
    let valet = if cfg!(target_os = "macos") { home.join("Library/Application Support/Herd/config/valet") } else { home.join(".config/herd/config/valet") };
    write(&valet.join("config.json"), &json!({ "tld": "test", "paths": [parked, tmp.path().join("missing")] }).to_string());
    write(&valet.join("Nginx/blog.test"), "# ISOLATED_PHP_VERSION=php83\nserver {}\n");
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_NO_WEBSERVER_CHECK", std::path::Path::new("1"))]).await;

    let d = c.call("sites.herdDetect", json!({})).await.unwrap();
    assert_eq!(d["tld"], "test", "{d}");
    let mut names: Vec<&str> = d["sites"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["Shop_Two", "blog"], "dot folders skipped: {d}");
    let blog = d["sites"].as_array().unwrap().iter().find(|s| s["name"] == "blog").unwrap();
    assert_eq!(blog["isolatedPhp"], "8.3");

    // Importing registers each site (names made valid), skips ones already linked, reports the PHP it lacks.
    c.call("sites.add", json!({ "name": "blog-old", "root": parked.join("blog") })).await.unwrap();
    let r = c.call("sites.migrateHerd", json!({})).await.unwrap();
    assert_eq!(r["imported"], json!(["shop-two"]), "{r}");
    assert_eq!(r["skipped"], json!([{ "name": "blog", "reason": "already registered" }]), "{r}");
    assert_eq!(r["notes"][0], "databases: not imported");
    let sites: Vec<&str> = r["sites"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert!(sites.contains(&"shop-two") && sites.contains(&"blog-old"), "{r}");
    // A second run adds nothing.
    let again = c.call("sites.migrateHerd", json!({})).await.unwrap();
    assert_eq!(again["imported"], json!([]));
    assert_eq!(again["skipped"].as_array().unwrap().len(), 2);
    let _: Value = r;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn herd_missing_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_d, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_NO_WEBSERVER_CHECK", std::path::Path::new("1"))]).await;
    assert!(c.call("sites.herdDetect", json!({})).await.unwrap().is_null());
    let e = c.call("sites.migrateHerd", json!({})).await.unwrap_err();
    assert!(e.message.starts_with("Laravel Herd was not found."), "{}", e.message);
}

/// A fake WampServer 3.3 tree: www projects, an httpd-vhosts.conf with a custom host and an FCGI
/// PHP version, the active PHP's extensions, and MySQL 8.2 + MariaDB 11.2 side by side.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wamp_detect_reads_a_fake_tree() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let wamp = tmp.path().join("wamp64");
    let slash = |p: &std::path::Path| p.display().to_string().replace('\\', "/");
    let crlf = |lines: &[String]| format!("{}\r\n", lines.join("\r\n"));
    let s = |t: &str| t.to_string();
    write(
        &wamp.join("wampmanager.conf"),
        &crlf(&[
            s("[main]"), s("wampserverVersion =\"3.3.2\""), format!("installDir =\"{}\"", slash(&wamp)), s(""),
            s("[options]"), s("SupportMySQL =\"on\""), s("SupportMariaDB =\"on\""), s(""),
            s("[php]"), s("phpVersion = \"8.2.13\""), s("mysqlDefaultPort= \"3306\""), s(""),
            s("[apache]"), s("apacheVersion =\"2.4.58\""), s("[apacheoptions]"), s("apacheUseOtherPort = \"off\""), s("apachePortUsed = \"80\""), s(""),
            s("[mysql]"), s("mysqlVersion =\"8.2.0\""), s("[mysqloptions]"), s("mysqlPortUsed =\"3306\""), s(""),
            s("[mariadb]"), s("mariadbVersion =\"11.2.2\""), s("[mariadboptions]"), s("mariaPortUsed =\"3307\""), s(""),
            s("[service]"), s("ServiceApache =\"wampapache64\""), s("ServiceMysql =\"wampmysqld64\""), s("ServiceMariadb =\"wampmariadb64\""),
        ]),
    );
    write(&wamp.join("wampmanager.exe"), "");
    for f in ["index.php", "add_vhost.php", "test_sockets.php"] {
        write(&wamp.join("www").join(f), "<?php");
    }
    for d in ["wamplangues", "wampthemes", "blog", "api"] {
        std::fs::create_dir_all(wamp.join("www").join(d)).unwrap();
    }
    let crm = tmp.path().join("projects/crm");
    std::fs::create_dir_all(&crm).unwrap();
    let apache = wamp.join("bin/apache/apache2.4.58");
    write(
        &apache.join("wampdefineapache.conf"),
        &crlf(&[format!("INSTALL_DIR = \"{}\"", slash(&wamp)), format!("SRVROOT = \"{}\"", slash(&apache)), format!("PHPROOT = \"{}/bin/php/php\"", slash(&wamp))]),
    );
    write(
        &apache.join("conf/extra/httpd-vhosts.conf"),
        &crlf(&[
            s("<VirtualHost *:80>"), s("  ServerName localhost"), s("  DocumentRoot \"${INSTALL_DIR}/www\""), s("</VirtualHost>"),
            s("<VirtualHost *:80>"), s("  ServerName crm.local"), s("  ServerAlias www.crm.local"), format!("  DocumentRoot \"{}\"", slash(&crm)),
            s("  <IfModule fcgid_module>"), s("    Define FCGIPHPVERSION \"8.1.26\""), s("  </IfModule>"), s("</VirtualHost>"),
        ]),
    );
    write(&wamp.join("bin/php/php8.2.13/phpForApache.ini"), &crlf(&[s("[PHP]"), s("extension=curl"), s(";extension=gd"), s("extension=mbstring")]));
    for (engine, dir, group, port, dbs) in [("mysql", "mysql8.2.0", "wampmysqld64", 3306, ["mysql", "shop_db"]), ("mariadb", "mariadb11.2.2", "wampmariadb64", 3307, ["mysql", "wiki"])] {
        let base = wamp.join("bin").join(engine).join(dir);
        write(&base.join("my.ini"), &crlf(&[s("[client]"), format!("port={port}"), format!("[{group}]"), format!("port={port}"), format!("datadir=\"{}/data\"", slash(&base))]));
        for exe in ["mysqld.exe", "mysqldump.exe", "mysql.exe"] {
            write(&base.join("bin").join(exe), "");
        }
        for d in dbs {
            std::fs::create_dir_all(base.join("data").join(d)).unwrap();
        }
    }
    let (_d, c) = common::spawn(&data, &home).await;
    let w = c.call("sites.wampDetect", json!({ "root": wamp })).await.unwrap();
    assert_eq!(w["found"], true, "{w}");
    assert_eq!(w["apache"]["port"], 80);
    assert_eq!(w["php"]["extensions"], json!(["curl", "mbstring"]), "{w}");
    let sites = w["sites"].as_array().unwrap();
    let names: Vec<&str> = sites.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"blog") && names.contains(&"api") && names.iter().all(|n| !n.starts_with("wamp") && *n != "index.php"), "{w}");
    let crm_site = sites.iter().find(|s| s["hostname"] == "crm.local").unwrap_or_else(|| panic!("{w}"));
    assert_eq!(crm_site["aliases"], json!(["www.crm.local"]));
    assert_eq!(crm_site["phpVersion"], "8.1.26", "{w}");
    // Both engines, each with its port and user databases; nothing is held on a fake root.
    let dbs = w["dbs"].as_array().unwrap();
    assert_eq!(dbs.len(), 2, "{w}");
    let by = |engine: &str| dbs.iter().find(|d| d["engine"] == engine).unwrap_or_else(|| panic!("{w}"));
    assert_eq!((by("mysql")["port"].clone(), by("mysql")["databases"].clone()), (json!(3306), json!(["shop_db"])));
    assert_eq!((by("mariadb")["port"].clone(), by("mariadb")["databases"].clone()), (json!(3307), json!(["wiki"])));
    assert_eq!(w["heldPorts"], json!([]));
    // The MCP tool is the same report.
    assert_eq!(c.call("wamp_detect", json!({ "root": wamp })).await.unwrap(), w);
}
