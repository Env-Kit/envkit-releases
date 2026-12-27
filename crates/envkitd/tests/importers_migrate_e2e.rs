//! Import from Laragon / XAMPP / WampServer end to end through the real daemon: fake installs in
//! a throwaway dir (no real Laragon, XAMPP or WampServer, no real MySQL), high ports, hosts file
//! untouched, no downloads (`ENVKIT_IMPORT_NO_INSTALL`) and no process ended outside the tmp dir
//! (`ENVKIT_TEST_COMPETING_ROOT`). The source `mysqld.exe` files are empty and not executable,
//! so the database step shows the "could not start" path without waiting.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    _d: common::Daemon,
    c: envkitd::client::Client,
}

async fn start() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let root = envkit_core::base::winpath::real(tmp.path());
    let (data, home) = (root.join("data"), root.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let cfg = format!(
        "[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n[services.mysql]\nport = {}\n",
        common::free_port(),
        common::free_port(),
        common::free_port()
    );
    std::fs::write(data.join("config.toml"), cfg).unwrap();
    let one = PathBuf::from("1");
    let (d, c) = common::spawn_env(&data, &home, &[("ENVKIT_IMPORT_NO_INSTALL", &one), ("ENVKIT_TEST_NO_WEBSERVER_CHECK", &one), ("ENVKIT_TEST_COMPETING_ROOT", &root)]).await;
    Env { _tmp: tmp, root, data, _d: d, c }
}

fn strs(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
    out.sort();
    out
}

fn site<'a>(r: &'a Value, name: &str) -> &'a Value {
    r["sites"].as_array().unwrap().iter().find(|s| s["name"] == name).unwrap_or_else(|| panic!("no site {name}: {r}"))
}

async fn installed(c: &envkitd::client::Client, id: &str) -> bool {
    let st = c.call("status", json!({})).await.unwrap();
    st["services"].as_array().unwrap().iter().any(|s| s["id"] == id && s["installed"] == true)
}

/// Whether the daemon has a PHP of its own here (then extensions can be mirrored).
async fn php_installed(c: &envkitd::client::Client) -> bool {
    installed(c, "php").await
}

/// Whether the daemon has a MySQL/MariaDB to import into (Linux: the distribution's).
async fn mysql_installed(c: &envkitd::client::Client) -> bool {
    installed(c, "mariadb").await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn laragon_projects_folder_import() {
    let e = start().await;
    let www = e.root.join("www");
    for d in ["Shop", "my_app", "___", ".hidden", "linked"] {
        std::fs::create_dir_all(www.join(d)).unwrap();
    }
    std::fs::write(www.join("notes.txt"), "not a folder").unwrap();
    let lar = e.root.join("laragon");
    write(&lar.join("bin/php/php-8.2.12-Win32/php.ini"), "extension=php_curl.dll\nextension=mbstring\nzend_extension=xdebug\n");
    e.c.call("sites.add", json!({ "name": "linked-old", "root": www.join("linked") })).await.unwrap();

    // Through a subscribed connection with an opId: each line goes out live, before the answer
    // (an event already received when the call returns was written first), in the answer's order.
    let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
    let ev = envkitd::client::Client::connect(&envkit_core::DataDir::new(&e.data).socket(), Some(tx)).await.unwrap();
    ev.subscribe().await.unwrap();
    let r = ev.call("sites.migrateLaragon", json!({ "projectsDir": www, "root": lar, "opId": "lar-1" })).await.unwrap();
    let mut live = vec![];
    while let Ok(m) = rx.try_recv() {
        if m["type"] == "progress" && m["data"]["opId"] == "lar-1" {
            assert_eq!(m["data"]["op"], "sites.migrateLaragon", "{m}");
            live.push(m["data"]["message"].as_str().unwrap().to_string());
        }
    }
    let in_order: Vec<String> = r["progress"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
    assert_eq!(live, in_order, "every line went out live before the answer, in order");
    assert!(live.contains(&format!("Found 4 folders in {}", www.display())), "{live:?}");
    drop(ev);
    assert_eq!(strs(&r["added"]), ["my-app", "shop"], "{r}");
    assert_eq!(strs(&r["skipped"]), ["___", "linked"], "invalid name and already registered: {r}");
    assert_eq!(r["databases"], json!([]));
    assert_eq!(r["installedVersions"], json!([]));
    assert!(r.get("dbNote").is_none(), "no database server, no note: {r}");
    let progress = strs(&r["progress"]);
    assert!(progress.contains(&format!("Found 4 folders in {}", www.display())), "{r}");
    assert!(progress.iter().any(|l| l == "Detected Laragon: PHP 8.2.12"), "{r}");
    assert!(progress.iter().any(|l| l == "Done."), "{r}");
    assert_eq!(site(&r, "shop")["root"], json!(www.join("Shop")));
    if php_installed(&e.c).await {
        assert!(r["phpExtensions"].as_array().unwrap().iter().all(|x| x != "xdebug"), "{r}");
    } else {
        assert_eq!(r["phpExtensions"], json!([]), "no PHP here: {r}");
    }

    // A second run adds nothing.
    let again = e.c.call("sites.migrateLaragon", json!({ "projectsDir": www, "root": lar })).await.unwrap();
    assert_eq!(again["added"], json!([]));
    assert_eq!(again["skipped"].as_array().unwrap().len(), 4, "{again}");

    let err = e.c.call("sites.migrateLaragon", json!({ "projectsDir": e.root.join("nope") })).await.unwrap_err();
    assert_eq!(err.message, format!("Folder not found: {}", e.root.join("nope").display()));
}

/// A fake XAMPP: `app` in htdocs (plus XAMPP's own `dashboard`), a vhost outside htdocs with a
/// hostname and an alias, PHP extensions, and (`with_db`) a MariaDB whose server can't run.
fn fake_xampp(root: &Path, with_db: bool, mysql_port: u16) -> PathBuf {
    let xam = root.join(if with_db { "xampp" } else { "xampp-nodb" });
    for d in ["htdocs/app", "htdocs/dashboard"] {
        std::fs::create_dir_all(xam.join(d)).unwrap();
    }
    write(&xam.join("php/php.exe"), "");
    write(&xam.join("php/php.ini"), "extension=curl\n;extension=gd\nextension=mbstring\n");
    write(&xam.join("readme_en.txt"), "+ PHP 8.2.12 (VS16 x64)\n+ MariaDB 10.4.32\n");
    let outside = root.join(if with_db { "shop-src" } else { "shop-src-nodb" });
    std::fs::create_dir_all(&outside).unwrap();
    let host = if with_db { "shop.local" } else { "nodb.local" };
    write(
        &xam.join("apache/conf/extra/httpd-vhosts.conf"),
        &format!(
            "<VirtualHost *:80>\n  ServerName {host}\n  ServerAlias www.{host}\n  DocumentRoot \"{}\"\n</VirtualHost>\n",
            outside.display().to_string().replace('\\', "/")
        ),
    );
    if with_db {
        for f in ["mysqld.exe", "mysqldump.exe", "mysql.exe"] {
            write(&xam.join("mysql/bin").join(f), "");
        }
        write(&xam.join("mysql/bin/my.ini"), &format!("[client]\nport={mysql_port}\n[mysqld]\nport={mysql_port}\n"));
        std::fs::create_dir_all(xam.join("mysql/data/shop_db")).unwrap();
        std::fs::create_dir_all(xam.join("mysql/data/mysql")).unwrap();
    }
    xam
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xampp_import() {
    let e = start().await;
    let xam = fake_xampp(&e.root, true, common::free_port());

    // Sites only: hostnames and aliases kept, databases left alone.
    let r = e.c.call("sites.migrateXampp", json!({ "root": xam, "importDatabases": false })).await.unwrap();
    assert_eq!(r["added"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(r["skipped"], json!([]), "XAMPP's own pages are not sites: {r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    assert_eq!(r["databases"], json!([]));
    let shop = r["sites"].as_array().unwrap().iter().find(|s| s["domain"] == "shop.local").unwrap_or_else(|| panic!("{r}"));
    assert_eq!(shop["hostname"], "shop.local");
    assert_eq!(shop["aliases"], json!(["www.shop.local"]));
    assert!(r["sites"].as_array().unwrap().iter().any(|s| s["name"] == "app" && s["domain"].is_null()), "{r}");
    let progress = strs(&r["progress"]);
    assert!(progress.iter().any(|l| l == "Detected XAMPP: 2 site(s) · PHP 8.2.12 · mariadb 10.4.32"), "{r}");
    assert!(progress.iter().any(|l| l == "Importing PHP extensions from XAMPP…"), "{r}");
    if !php_installed(&e.c).await {
        assert_eq!(r["phpExtensions"], json!([]), "{r}");
    }

    // With databases: XAMPP's mysqld can't start, so the sites stay and the note says why. As in
    // the Electron app, with no EnvKit MySQL to import into that note replaces the dump's.
    let r = e.c.call("sites.migrateXampp", json!({ "root": xam })).await.unwrap();
    assert_eq!(r["added"], json!([]));
    assert_eq!(r["skipped"].as_array().unwrap().len(), 2, "already registered: {r}");
    let note = r["dbNote"].as_str().unwrap_or_else(|| panic!("{r}"));
    if mysql_installed(&e.c).await {
        assert!(note.starts_with("could not open XAMPP's MySQL read-only. Stop MySQL in the XAMPP Control Panel and retry."), "{note}");
    } else {
        assert_eq!(note, "EnvKit has no MySQL installed to import into — install it from Services and retry.");
    }
    assert_eq!(r["databases"], json!([]));
    assert!(strs(&r["progress"]).iter().any(|l| l == &format!("Databases: {note}")), "{r}");
    assert!(strs(&r["progress"]).iter().any(|l| l == "Starting XAMPP MySQL to read databases…"), "{r}");
    // The temp dir goes (no server log was written to point at).
    assert!(!e.data.join("services/.cache/xampp-dbimport").exists());

    // No database server in the source: nothing to install, no note.
    let nodb = fake_xampp(&e.root, false, 0);
    let r = e.c.call("sites.migrateXampp", json!({ "root": nodb })).await.unwrap();
    assert!(r.get("dbNote").is_none(), "{r}");
    assert_eq!(r["installedVersions"], json!([]));
    assert!(r["sites"].as_array().unwrap().iter().any(|s| s["domain"] == "nodb.local"), "{r}");

    let err = e.c.call("sites.migrateXampp", json!({ "root": e.root.join("nope") })).await.unwrap_err();
    assert_eq!(err.message, "XAMPP was not found in that folder. Pick the folder XAMPP is installed in.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wamp_import() {
    let e = start().await;
    let w = e.root.join("wamp64");
    let port = common::free_port();
    std::fs::create_dir_all(w.join("www/blog")).unwrap();
    write(
        &w.join("wampmanager.conf"),
        &format!(
            "[main]\r\nwampserverVersion =\"3.3.2\"\r\ninstallDir =\"c:/wamp64\"\r\n[options]\r\nSupportMySQL =\"on\"\r\nSupportMariaDB =\"off\"\r\n[php]\r\nphpVersion = \"8.2.13\"\r\nmysqlDefaultPort= \"{port}\"\r\n[apache]\r\napacheVersion =\"2.4.58\"\r\n[apacheoptions]\r\napachePortUsed = \"80\"\r\n[mysql]\r\nmysqlVersion =\"8.2.0\"\r\n[mysqloptions]\r\nmysqlPortUsed =\"{port}\"\r\n[service]\r\nServiceMysql =\"wampmysqld64\"\r\n"
        ),
    );
    write(&w.join("bin/php/php8.2.13/phpForApache.ini"), "extension=curl\nextension=intl\n");
    let crm = e.root.join("crm-src");
    std::fs::create_dir_all(&crm).unwrap();
    let crm_s = crm.display().to_string().replace('\\', "/");
    write(
        &w.join("bin/apache/apache2.4.58/conf/extra/httpd-vhosts.conf"),
        &format!(
            "<VirtualHost *:80>\r\n\tServerName crm.local\r\n\tServerAlias www.crm.local\r\n\tDocumentRoot \"{crm_s}\"\r\n  <IfModule fcgid_module>\r\n    Define FCGIPHPVERSION \"7.4.33\"\r\n  </IfModule>\r\n</VirtualHost>\r\n"
        ),
    );
    for f in ["mysqld.exe", "mysqldump.exe", "mysql.exe"] {
        write(&w.join("bin/mysql/mysql8.2.0/bin").join(f), "");
    }
    std::fs::create_dir_all(w.join("bin/mysql/mysql8.2.0/data/shop_db")).unwrap();

    let d = e.c.call("sites.wampDetect", json!({ "root": w })).await.unwrap();
    assert_eq!(d["dbs"][0]["databases"], json!(["shop_db"]), "{d}");

    let r = e.c.call("sites.migrateWamp", json!({ "root": w, "importDatabases": false })).await.unwrap();
    assert_eq!(r["added"].as_array().unwrap().len(), 2, "{r}");
    assert!(r.get("dbNote").is_none(), "{r}");
    let crm_site = r["sites"].as_array().unwrap().iter().find(|s| s["domain"] == "crm.local").unwrap_or_else(|| panic!("{r}"));
    assert_eq!(crm_site["aliases"], json!(["www.crm.local"]));
    // EnvKit has no PHP 7.4 here: not pinned, and the note says what to install.
    assert!(crm_site["php"].is_null(), "{r}");
    assert_eq!(r["note"], "crm.local uses PHP 7.4.33 in WampServer; install it in Services → PHP to pin it.");
    assert!(strs(&r["progress"]).iter().any(|l| l == "Detected WampServer: 2 site(s) · PHP 8.2.13 · MySQL 8.2.0"), "{r}");
    if !php_installed(&e.c).await {
        assert_eq!(r["phpExtensions"], json!([]), "{r}");
    }

    // Databases: WampServer's MySQL can't start. A re-import still notes the PHP it lacks.
    let r = e.c.call("sites.migrateWamp", json!({ "root": w })).await.unwrap();
    assert_eq!(r["added"], json!([]));
    let note = r["dbNote"].as_str().unwrap_or_else(|| panic!("{r}"));
    assert!(note.starts_with("MySQL: could not open WampServer's MySQL read-only. Stop all services in the WampServer tray menu and retry."), "{note}");
    assert_eq!(r["note"], "crm.local uses PHP 7.4.33 in WampServer; install it in Services → PHP to pin it.");
    let progress = strs(&r["progress"]);
    assert!(progress.iter().any(|l| l == "Reading WampServer's MySQL 8.2.0 databases…"), "{r}");
    assert!(!e.data.join("services/.cache/wamp-dbimport-mysql").exists());

    let err = e.c.call("sites.migrateWamp", json!({ "root": e.root.join("nope") })).await.unwrap_err();
    assert_eq!(err.message, "WampServer was not found in that folder. Pick the folder WampServer is installed in (usually C:\\wamp64).");
}
