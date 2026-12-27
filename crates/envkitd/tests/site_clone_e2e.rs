//! Sites → Duplicate through the real envkitd, with nothing downloaded: the plan (suggested
//! name, URL, size, blockers), a copy of a site without a database (files, `.env` APP_URL, same
//! PHP version and document root, .git and the WordPress cache left out), and the refusals (a
//! multisite, an existing folder or site, a WordPress whose MySQL isn't installed). The database
//! half (dump, import, search-replace) needs a real MariaDB + PHP: the search-replace script has
//! its own test in envkit-core (site_clone.rs).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};

fn dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    common::auto_park_off(&data);
    (tmp, data, home)
}

fn write(root: &std::path::Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicate_plans_copies_and_refuses() {
    let (tmp, data, home) = dirs();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let sites = tmp.path().join("Sites");

    // A site without a database: a static/PHP project with an APP_URL.
    let shop = sites.join("shop");
    write(&shop, "public/index.php", "<?php echo 1;");
    write(&shop, ".env", "APP_NAME=Shop\nAPP_URL=https://shop.test\n");
    write(&shop, ".git/HEAD", "ref: refs/heads/main\n");
    write(&shop, "vendor/autoload.php", "<?php");
    c.call("sites.add", json!({ "name": "shop", "root": shop, "docRoot": "public" })).await.unwrap_or_else(|e| panic!("add: {e}"));

    let plan = c.call("sites.clonePlan", json!({ "name": "shop" })).await.unwrap_or_else(|e| panic!("plan: {e}"));
    assert_eq!(plan["newName"], "shop-copy", "{plan}");
    assert_eq!(plan["kind"], "generic", "{plan}");
    assert_eq!(plan["blockers"], json!([]), "{plan}");
    assert_eq!(plan["database"], Value::Null, "{plan}");
    assert!(plan["newUrl"].as_str().unwrap().starts_with("https://shop-copy.test"), "{plan}");
    assert_eq!(plan["files"], 3, "index.php, .env, vendor/autoload.php; .git is left out: {plan}");

    let r = c.call("sites.clone", json!({ "name": "shop", "newName": "shop-two" })).await.unwrap_or_else(|e| panic!("clone: {e}"));
    let copy = sites.join("shop-two");
    assert_eq!(r["name"], "shop-two", "{r}");
    assert!(copy.join("public/index.php").is_file() && copy.join("vendor/autoload.php").is_file());
    assert!(!copy.join(".git").exists() && !sites.join("shop-two.cloning").exists());
    assert!(!copy.join(".envkit-cloning").exists());
    let env = std::fs::read_to_string(copy.join(".env")).unwrap();
    assert!(env.contains("APP_URL=\"https://shop-two.test") && env.contains("APP_NAME=Shop"), "{env}");
    let listed = r["sites"].as_array().unwrap().iter().find(|s| s["name"] == "shop-two").cloned().unwrap_or_else(|| panic!("{r}"));
    assert_eq!(listed["docRoot"], "public", "{listed}");
    assert_eq!(std::fs::read_to_string(shop.join(".env")).unwrap(), "APP_NAME=Shop\nAPP_URL=https://shop.test\n", "the original is untouched");

    // Refusals: the same name again (site and folder), an empty name.
    let e = c.call("sites.clone", json!({ "name": "shop", "newName": "shop-two" })).await.unwrap_err();
    assert!(e.message.contains("already a site named shop-two"), "{}", e.message);
    std::fs::create_dir_all(sites.join("taken")).unwrap();
    let e = c.call("sites.clone", json!({ "name": "shop", "newName": "taken" })).await.unwrap_err();
    assert!(e.message.contains("A folder named taken already exists"), "{}", e.message);
    assert!(c.call("sites.clone", json!({ "name": "shop", "newName": " " })).await.is_err());
    assert!(c.call("sites.clone", json!({ "name": "nope", "newName": "x" })).await.unwrap_err().message.contains("Site not found"));

    // A WordPress multisite is refused, and so is a WordPress whose MySQL EnvKit doesn't have.
    let wp = sites.join("blog");
    write(&wp, "index.php", "<?php");
    write(&wp, "wp-config.php", "<?php\ndefine( 'DB_NAME', 'blog' );\ndefine( 'DB_HOST', '127.0.0.1' );\ndefine( 'MULTISITE', true );\n$table_prefix = 'wp_';\n");
    c.call("sites.add", json!({ "name": "blog", "root": wp })).await.unwrap_or_else(|e| panic!("add blog: {e}"));
    let plan = c.call("sites.clonePlan", json!({ "name": "blog" })).await.unwrap();
    assert_eq!(plan["kind"], "wordpress", "{plan}");
    assert!(plan["blockers"].to_string().contains("multisite"), "{plan}");
    write(&wp, "wp-config.php", "<?php\ndefine( 'DB_NAME', 'blog' );\ndefine( 'DB_HOST', 'db.example.com' );\n$table_prefix = 'wp_';\n");
    let plan = c.call("sites.clonePlan", json!({ "name": "blog", "dbName": "blog_copy" })).await.unwrap();
    assert_eq!(plan["database"], json!({ "engine": "mysql", "source": "blog", "target": "blog_copy" }), "{plan}");
    let blockers = plan["blockers"].to_string();
    assert!(blockers.contains("another server"), "{plan}");
    // On Linux MariaDB is there when the distribution's package is.
    let mysql = common::has_service(&c, "mariadb").await || common::has_service(&c, "mysql").await;
    assert_eq!(blockers.contains("not installed"), !mysql, "{plan}");
    let e = c.call("sites.clone", json!({ "name": "blog", "newName": "blog-copy" })).await.unwrap_err();
    assert!(e.message.contains("another server"), "{}", e.message);
    assert!(!sites.join("blog-copy").exists() && !sites.join("blog-copy.cloning").exists());

    // The MCP tool: without a new name it answers the plan; with one it makes the copy.
    let p = c.call("clone_site", json!({ "name": "shop" })).await.unwrap_or_else(|e| panic!("mcp plan: {e}"));
    assert_eq!(p["newName"], "shop-copy", "{p}");
    let r = c.call("clone_site", json!({ "name": "shop", "new_name": "shop-three", "skip_uploads": true })).await.unwrap_or_else(|e| panic!("mcp clone: {e}"));
    assert_eq!(r["name"], "shop-three", "{r}");
    assert!(sites.join("shop-three/public/index.php").is_file());
}
