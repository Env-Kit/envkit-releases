//! One-click Laravel through the real daemon, without a PHP of EnvKit's (on Linux the
//! distribution's may be there): the Prepare Laravel plan (incl. the shared-hosting `core/`
//! layout), and its roll-back when a step fails.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::json;

fn laravel_app(dir: &std::path::Path, env_example: &str) {
    std::fs::create_dir_all(dir.join("public")).unwrap();
    std::fs::create_dir_all(dir.join("vendor")).unwrap();
    std::fs::create_dir_all(dir.join("bootstrap")).unwrap();
    std::fs::write(dir.join("artisan"), "<?php\nexit(1);\n").unwrap();
    std::fs::write(dir.join("bootstrap").join("app.php"), "<?php\n").unwrap();
    std::fs::write(dir.join("vendor").join("autoload.php"), "<?php\n").unwrap();
    std::fs::write(dir.join("composer.json"), r#"{"require":{"php":"^8.2","laravel/framework":"^12.0"}}"#).unwrap();
    std::fs::write(dir.join(".env.example"), env_example).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prepare_laravel_plans_and_rolls_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let example = "APP_NAME=Laravel\nAPP_KEY=\nAPP_URL=http://localhost\n\nDB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3306\nDB_DATABASE=shop_db\nDB_USERNAME=root\nDB_PASSWORD=\n";
    let shop = home.join("Sites").join("shop");
    laravel_app(&shop, example);
    let (_d, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "shop", "root": shop })).await.unwrap();

    // No .env yet: it would be made from .env.example; the database is the one it names.
    let plan = c.call("sites.laravelPreparePlan", json!({ "name": "shop" })).await.unwrap();
    assert_eq!(plan["laravel"], json!(true), "{plan}");
    assert_eq!((plan["envExists"].clone(), plan["envExampleExists"].clone(), plan["composerInstall"].clone(), plan["keyGenerate"].clone()), (json!(false), json!(true), json!(false), json!(true)), "{plan}");
    assert_eq!((plan["database"]["service"].clone(), plan["database"]["name"].clone()), (json!("mariadb"), json!("shop_db")), "{plan}");
    assert_eq!(plan["storageLink"], json!(true), "{plan}");
    assert_eq!(plan["php"]["constraint"], json!("^8.2"), "{plan}");

    // A failing step (no PHP, or key:generate with this artisan) takes away the .env it made.
    let php = common::has_service(&c, "php").await;
    let failed = if php { "key:generate failed" } else { "No PHP version is installed" };
    let e = c.call("sites.laravelPrepare", json!({ "name": "shop", "migrate": true })).await.unwrap_err();
    assert!(e.message.contains(failed), "{}", e.message);
    assert!(!shop.join(".env").exists(), "the .env this run made is gone");

    // An existing .env: the plan lists what would change; a failed run puts it back byte for byte.
    let mine = "APP_KEY=\r\nAPP_URL=http://shop.local\r\nDB_CONNECTION=mysql\r\nDB_DATABASE=mine\r\n";
    std::fs::write(shop.join(".env"), mine).unwrap();
    let plan = c.call("sites.laravelPreparePlan", json!({ "name": "shop" })).await.unwrap();
    let keys: Vec<&str> = plan["envChanges"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap()).collect();
    assert!(keys.contains(&"APP_URL") && keys.contains(&"DB_PORT") && !keys.contains(&"DB_DATABASE") && !keys.contains(&"DB_CONNECTION"), "{plan}");
    let app_url = plan["envChanges"].as_array().unwrap().iter().find(|c| c["key"] == "APP_URL").unwrap().clone();
    assert_eq!((app_url["current"].clone(), app_url["value"].clone()), (json!("http://shop.local"), json!("https://shop.test")));
    assert!(c.call("sites.laravelPrepare", json!({ "name": "shop", "setEnv": true })).await.is_err());
    assert_eq!(std::fs::read_to_string(shop.join(".env")).unwrap(), mine, "an existing .env is restored");

    // The shared-hosting layout: public_html/ boots ../core.
    let site = home.join("Sites").join("hosted");
    let core = site.join("core");
    laravel_app(&core, "APP_KEY=base64:abc=\nDB_CONNECTION=sqlite\n");
    std::fs::create_dir_all(site.join("public_html")).unwrap();
    std::fs::write(site.join("public_html").join("index.php"), "<?php require __DIR__.'/../core/vendor/autoload.php'; $app = require_once __DIR__.'/../core/bootstrap/app.php';").unwrap();
    c.call("sites.add", json!({ "name": "hosted", "root": site })).await.unwrap();
    let plan = c.call("sites.laravelPreparePlan", json!({ "name": "hosted" })).await.unwrap();
    let app_dir = std::path::PathBuf::from(plan["appDir"].as_str().unwrap());
    assert_eq!(app_dir.canonicalize().unwrap(), core.canonicalize().unwrap(), "{plan}");
    assert!(plan["docRoot"].as_str().unwrap().ends_with("public_html"), "{plan}");
    assert_eq!((plan["keyGenerate"].clone(), plan["database"]["service"].clone()), (json!(false), json!(null)), "{plan}");

    // Not Laravel: the plan says so (no error, the Site page explains it); Prepare itself refuses.
    let plain = home.join("Sites").join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    c.call("sites.add", json!({ "name": "plain", "root": plain })).await.unwrap();
    assert_eq!(c.call("sites.laravelPreparePlan", json!({ "name": "plain" })).await.unwrap(), json!({ "laravel": false }));
    assert!(c.call("sites.laravelPrepare", json!({ "name": "plain" })).await.unwrap_err().message.contains("not a Laravel project"));
    // artisan without laravel/framework in composer.json: the Site page calls it Laravel, the plan doesn't.
    let half = home.join("Sites").join("half");
    std::fs::create_dir_all(&half).unwrap();
    std::fs::write(half.join("artisan"), "<?php
").unwrap();
    std::fs::write(half.join("composer.json"), r#"{"require":{"php":"^8.2"}}"#).unwrap();
    c.call("sites.add", json!({ "name": "half", "root": half })).await.unwrap();
    assert_eq!(c.call("sites.laravelPreparePlan", json!({ "name": "half" })).await.unwrap(), json!({ "laravel": false }));

    // The new-project dialog's facts, with nothing installed.
    let p = c.call("sites.laravelCreatePlan", json!({})).await.unwrap();
    assert_eq!((p["php"]["willInstall"].clone(), p["databases"]["sqlite"]["installed"].clone()), (json!(!php), json!(true)), "{p}");
    // A bad database is refused before anything is made.
    assert!(c.call("sites.createLaravel", json!({ "name": "x", "database": "oracle" })).await.unwrap_err().message.contains("Unknown database"));
    assert!(!home.join("Sites").join("x").exists());
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// The real thing, opt-in (network, real services, ~10 min): `ENVKIT_LARAVEL_REAL=1 cargo test -p
/// envkitd --test laravel_setup_e2e -- --ignored --nocapture`. A scratch data dir and home
/// (ENVKIT_LARAVEL_REAL_DIR, default a temp dir) on free ports: one-click Laravel with MySQL and
/// with SQLite, a failing create that leaves nothing, and Prepare Laravel on a cloned
/// laravel/laravel; each app is requested over HTTPS and its migrations checked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "network and real services; ENVKIT_LARAVEL_REAL=1"]
async fn laravel_one_click_real() {
    if std::env::var_os("ENVKIT_LARAVEL_REAL").is_none() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let base = std::env::var_os("ENVKIT_LARAVEL_REAL_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| tmp.path().to_path_buf());
    let (data, home) = (base.join("data"), base.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let (mysql, pg, http, https, fpm) = (free_port(), free_port(), free_port(), free_port(), free_port());
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {mysql}\n[services.postgres]\nport = {pg}\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n"),
    )
    .unwrap();
    let (_d, c) = common::spawn(&data, &home).await;
    let ca = data.join("certs").join("ca.crt");
    let until_has = |host: &str, want: &str| -> String {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            // Windows' curl (Schannel) can't check a local CA's revocation: --ssl-no-revoke.
            let mut cmd = std::process::Command::new("curl");
            if cfg!(windows) {
                cmd.arg("--ssl-no-revoke");
            }
            let out = cmd.args(["-sS", "--max-time", "30", "--cacert"]).arg(&ca).args(["--resolve", &format!("{host}:{https}:127.0.0.1"), &format!("https://{host}:{https}/")]).output().unwrap();
            let page = String::from_utf8_lossy(&out.stdout).to_string();
            if page.contains(want) || std::time::Instant::now() > end {
                if !page.contains(want) {
                    eprintln!("GET {host}: {}", String::from_utf8_lossy(&out.stderr));
                }
                return page;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    };
    let root_of = |sites: &serde_json::Value, name: &str| -> std::path::PathBuf {
        std::path::PathBuf::from(sites.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap_or_else(|| panic!("{name} listed: {sites}"))["root"].as_str().unwrap())
    };

    eprintln!("create plan before anything: {}", c.call("sites.laravelCreatePlan", json!({})).await.unwrap());

    // 1. MySQL: installs PHP, Composer, nginx and MariaDB on the way.
    let t = std::time::Instant::now();
    let r = c.call("sites.createLaravel", json!({ "name": "MyShop", "database": "mysql", "opId": "real-1" })).await.unwrap_or_else(|e| panic!("create mysql: {}", e.message));
    eprintln!("mysql app in {:.0}s: {}", t.elapsed().as_secs_f32(), r["laravel"]);
    assert_eq!(r["laravel"]["url"], json!(format!("https://myshop.test:{https}")), "{r}");
    let l = &r["laravel"];
    assert_eq!((l["name"].as_str(), l["database"].as_str(), l["dbName"].as_str()), (Some("myshop"), Some("mysql"), Some("myshop")), "{r}");
    let root = std::path::PathBuf::from(l["root"].as_str().unwrap());
    let env = std::fs::read_to_string(root.join(".env")).unwrap();
    assert!(env.contains(&format!("APP_URL=https://myshop.test:{https}
")) && env.contains("DB_CONNECTION=mysql") && env.contains(&format!("DB_PORT={mysql}")) && env.contains("DB_DATABASE=myshop"), "{env}");
    assert!(c.call("db.list", json!({ "engine": "mariadb" })).await.unwrap().as_array().unwrap().iter().any(|d| d == "myshop"));
    let page = until_has("myshop.test", "Laravel");
    eprintln!("GET https://myshop.test/ -> {} bytes", page.len());
    assert!(page.contains("Laravel"), "welcome page: {}", &page[..page.len().min(400)]);
    let status = c.call("sites.artisan", json!({ "name": "myshop", "args": ["migrate:status"] })).await.unwrap_or_else(|e| panic!("migrate:status: {}", e.message));
    eprintln!("myshop migrate:status: {status}");
    assert!(status.to_string().contains("create_users_table") && status.to_string().contains("Ran"), "{status}");

    // 2. SQLite.
    let t = std::time::Instant::now();
    let r = c.call("sites.createLaravel", json!({ "name": "LiteApp", "database": "sqlite" })).await.unwrap_or_else(|e| panic!("create sqlite: {}", e.message));
    eprintln!("sqlite app in {:.0}s: {}", t.elapsed().as_secs_f32(), r["laravel"]);
    let lite = std::path::PathBuf::from(r["laravel"]["root"].as_str().unwrap());
    assert!(lite.join("database").join("database.sqlite").metadata().unwrap().len() > 0, "migrated into the sqlite file");
    let page = until_has("liteapp.test", "Laravel");
    eprintln!("GET https://liteapp.test/ -> {} bytes", page.len());
    assert!(page.contains("Laravel"));
    let status = c.call("sites.artisan", json!({ "name": "liteapp", "args": ["migrate:status"] })).await.unwrap();
    eprintln!("liteapp migrate:status: {status}");
    assert!(status.to_string().contains("Ran"), "{status}");

    // 3. A failing create (no such starter kit) leaves no folder and no site.
    let e = c.call("sites.createLaravel", json!({ "name": "BadKit", "database": "mysql", "starterKit": "envkit-test/no-such-kit-xyz" })).await.unwrap_err();
    eprintln!("bad kit: {}", e.message);
    assert!(e.message.starts_with("composer create-project failed"), "{}", e.message);
    let sites = c.call("sites.list", json!({})).await.unwrap();
    assert!(!sites.as_array().unwrap().iter().any(|s| s["name"] == "badkit"), "{sites}");
    assert!(!root.parent().unwrap().join("BadKit").exists());

    // 4. An existing project: laravel/laravel cloned, then Prepare Laravel.
    let clone = json!({ "url": "https://github.com/laravel/laravel.git", "name": "cloned" });
    if let Err(e) = c.call("sites.cloneGit", clone.clone()).await {
        eprintln!("clone without EnvKit's git: {}", e.message);
        c.call("git.install", json!({})).await.unwrap_or_else(|e| panic!("git.install: {}", e.message));
        c.call("sites.cloneGit", clone).await.unwrap_or_else(|e| panic!("clone: {}", e.message));
    }
    let plan = c.call("sites.laravelPreparePlan", json!({ "name": "cloned" })).await.unwrap_or_else(|e| panic!("plan: {}", e.message));
    eprintln!("prepare plan: {plan}");
    assert_eq!((plan["envExists"].clone(), plan["keyGenerate"].clone()), (json!(false), json!(true)), "{plan}");
    let p = c.call("sites.laravelPrepare", json!({ "name": "cloned", "migrate": true, "opId": "real-prep" })).await.unwrap_or_else(|e| panic!("prepare: {}", e.message));
    eprintln!("prepared: {}", p["done"]);
    let cloned = root_of(&c.call("sites.list", json!({})).await.unwrap(), "cloned");
    let env = std::fs::read_to_string(cloned.join(".env")).unwrap();
    assert!(env.contains(&format!("APP_URL=https://cloned.test:{https}")) && !env.lines().any(|l| l.trim() == "APP_KEY="), "{env}");
    let page = until_has("cloned.test", "Laravel");
    eprintln!("GET https://cloned.test/ -> {} bytes", page.len());
    assert!(page.contains("Laravel"));
    let status = c.call("sites.artisan", json!({ "name": "cloned", "args": ["migrate:status"] })).await.unwrap();
    eprintln!("cloned migrate:status: {status}");
    assert!(status.to_string().contains("Ran"), "{status}");
    let again = c.call("sites.laravelPreparePlan", json!({ "name": "cloned" })).await.unwrap();
    assert_eq!((again["composerInstall"].clone(), again["envExists"].clone(), again["keyGenerate"].clone()), (json!(false), json!(true), json!(false)), "{again}");
    let _ = c.call("services.stopAll", json!({})).await;
}
