//! Data-safety rules through the real envkitd. Nothing is downloaded: installs are faked on disk (a services/manifest.json
//! record and a folder), because every check here is about what EnvKit does BEFORE a server
//! runs or to files around it.
//! - a data-folder move is refused while a program under `<data>/services` still runs;
//! - so is one out of a whole drive that would leave EnvKit's passwords behind, and the answer of
//!   one that goes through names the folders that stayed;
//! - Redis persistence is on, and an install adopted by an earlier build never imports classic's
//!   old dump (the import belongs to the first adoption: migration.rs unit tests);
//! - a my.ini `datadir` that is missing refuses the start: no new server, my.ini untouched;
//! - uninstalling a database version moves its data folder aside; no version = the active one;
//! - Repair does not make an empty MariaDB data folder;
//! - deleting a site keeps a database another site names;
//! - a backup reports the linked folder it could not archive.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    common::auto_park_off(&data);
    (tmp, data, home)
}

/// Records `versions` of `id` as installed (the first one active), each an empty folder.
fn fake_install(data: &Path, id: &str, versions: &[&str]) {
    let services = data.join("services");
    for v in versions {
        std::fs::create_dir_all(services.join(id).join(v)).unwrap();
    }
    let file = services.join("manifest.json");
    let mut m: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
    m[id] = json!({ "version": versions[0], "path": services.join(id).join(versions[0]).to_string_lossy(), "installedAt": "2026-11-01T00:00:00.000Z" });
    std::fs::write(file, serde_json::to_string_pretty(&m).unwrap()).unwrap();
}

/// What a start that must not happen answered: the op's error, or the failed status's reason.
#[cfg(any(windows, target_os = "macos"))]
async fn refused_start(c: &envkitd::client::Client, id: &str) -> String {
    match c.call("services.start", json!({ "id": id })).await {
        Ok(s) => {
            assert_eq!(s["state"], "failed", "the start must be refused: {s}");
            s["reason"].as_str().unwrap_or_default().to_string()
        }
        Err(e) => e.message,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_data_folder_move_is_refused_while_a_program_under_services_runs() {
    let (tmp, data, home) = dirs();
    // A server the daemon does not know about (started by classic, by hand, or one that
    // survived its stop), running from the data folder.
    let dir = data.join("services").join("fake").join("1.0").join("bin");
    let exe = common::groupc_fake(&dir, "fake-server");
    let port = common::free_port();
    /// Ended on drop, so a failed assertion never leaves it running.
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut server = Server(std::process::Command::new(&exe).arg(port.to_string()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap());
    common::until("the fake server listens", || std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()).await;

    let (_daemon, c) = common::spawn(&data, &home).await;
    let target = tmp.path().join("moved");
    let e = c.call("settings.relocateDataDir", json!({ "dir": target })).await.unwrap_err();
    assert!(e.message.starts_with("Couldn't move the data directory: still running: "), "{}", e.message);
    assert!(e.message.to_lowercase().contains("fake-server"), "names what blocks: {}", e.message);
    assert!(e.message.contains(&format!("pid {}", server.0.id())), "{}", e.message);
    assert!(e.message.contains("Nothing was moved"), "{}", e.message);
    assert!(data.join("config.toml").is_file() && exe.is_file(), "the data folder is untouched");
    assert!(!target.join("config.toml").exists(), "nothing was copied");

    // Once it is gone the same move goes through (the refusal was about that process only).
    server.0.kill().unwrap();
    server.0.wait().unwrap();
    let r = c.call("settings.relocateDataDir", json!({ "dir": target })).await.unwrap_or_else(|e| panic!("move: {e}"));
    assert_eq!(r["restartRequired"], true, "{r}");
    assert!(target.join("config.toml").is_file());
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_off_a_whole_drive_never_leaves_the_passwords_and_says_what_stayed() {
    /// `dir` as a drive of its own, until dropped.
    struct Drive(String);
    impl Drop for Drive {
        fn drop(&mut self) {
            let _ = std::process::Command::new("subst").args([&self.0, "/D"]).status();
        }
    }
    let (tmp, data, home) = dirs();
    let drive = ('P'..='Y').rev().map(|l| format!("{l}:")).find(|l| !Path::new(&format!("{l}\\")).exists() && std::process::Command::new("subst").arg(l).arg(&data).status().unwrap().success());
    let drive = Drive(drive.expect("a free drive letter"));
    let root = PathBuf::from(format!("{}\\", drive.0));
    for f in ["secrets/vault.json", "secrets/notes.txt", "bin/envkit.cmd", "bin/mine.exe", "tmp/mine.txt"] {
        std::fs::create_dir_all(data.join(f).parent().unwrap()).unwrap();
        std::fs::write(data.join(f), "{}").unwrap();
    }
    let pointer = tmp.path().join("pointer");
    let (_daemon, c) = common::spawn_env(&root, &home, &[("ENVKIT_DATADIR_POINTER", &pointer)]).await;
    let target = root.join("EnvKit");
    let e = c.call("settings.relocateDataDir", json!({ "dir": target })).await.unwrap_err();
    assert!(e.message.starts_with("Nothing was moved. ") && e.message.contains(&format!("{} (notes.txt)", root.join("secrets").display())), "{}", e.message);
    assert!(data.join("config.toml").is_file() && !data.join("EnvKit").exists() && !pointer.exists());

    std::fs::rename(data.join("secrets/notes.txt"), data.join("notes.txt")).unwrap();
    let r = c.call("settings.relocateDataDir", json!({ "dir": target })).await.unwrap_or_else(|e| panic!("move: {e}"));
    assert_eq!(r["stayed"], json!([root.join("bin")]), "{r}");
    assert!(r["message"].as_str().unwrap().contains(&format!("{}. If EnvKit misses something", root.join("bin").display())), "{r}");
    assert!(data.join("EnvKit/secrets/vault.json").is_file() && data.join("notes.txt").is_file() && data.join("bin/mine.exe").is_file() && data.join("tmp/mine.txt").is_file());
    assert_eq!(std::fs::read_to_string(&pointer).unwrap(), target.to_string_lossy());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redis_persistence_stays_on_and_an_adopted_install_never_imports_classics_dump() {
    let (_tmp, data, home) = dirs();
    // Classic ran Redis in <install>/data; an earlier build of this app adopted the folder since.
    std::fs::write(data.join("switch-state.json"), r#"{"v":1,"from":"electron","by":"0.34.0-beta.9"}"#).unwrap();
    fake_install(&data, "redis", &["8.2.1"]);
    let classic = data.join("services").join("redis").join("8.2.1").join("data");
    std::fs::create_dir_all(&classic).unwrap();
    std::fs::write(classic.join("dump.rdb"), b"REDIS0012-classic-keys").unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    // Any apply renders redis.conf (a start does, before the server launches). Its answer does
    // not matter here: there is no web server to reload.
    let _ = c.call("apply", json!({})).await;
    let site = data.join("site");
    std::fs::create_dir_all(&site).unwrap();
    let _ = c.call("sites.add", json!({ "name": "one", "root": site })).await;

    let conf = std::fs::read_to_string(data.join("conf").join("redis").join("redis.conf")).unwrap();
    assert!(!conf.lines().any(|l| l.trim_start().starts_with("save")), "Redis's default save rules stay on:\n{conf}");
    let ours = data.join("data").join("redis");
    assert!(conf.contains(&format!("dir \"{}\"", ours.to_string_lossy().replace('\\', "/"))), "{conf}");
    assert!(ours.is_dir() && std::fs::read_dir(&ours).unwrap().next().is_none(), "classic's months-old dump is not imported after the adoption");
    assert_eq!(std::fs::read(classic.join("dump.rdb")).unwrap(), b"REDIS0012-classic-keys", "classic's folder is left as it was");
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_custom_mysql_datadir_refuses_the_start_and_repair_makes_no_empty_data_folder() {
    let (tmp, data, home) = dirs();
    fake_install(&data, "mysql", &["11.4.2"]);
    let root = data.join("services").join("mysql").join("11.4.2");
    // The server binary only has to be found: the refusal comes before anything runs.
    common::groupc_fake(&root.join("bin"), "mariadbd");
    let (_daemon, c) = common::spawn(&data, &home).await;

    // 1. Repair with no data folder yet: it must not make an empty one (the setup would then be
    //    skipped for good). The setup itself can't run here (no mariadb-install-db), and says so.
    let r = c.call("services.repair", json!({ "id": "mariadb" })).await.unwrap();
    assert!(!r["applied"].as_array().unwrap().iter().any(|a| a == "created data directory"), "{r}");
    assert!(!root.join("data").exists(), "Repair made a data folder: {r}");

    // 2. my.ini names a data folder on a drive that is not connected.
    let usb = tmp.path().join("usb").join("mysql-data");
    let ini = format!("[mysqld]\n# my databases live on the external drive\ndatadir={}\nport=3306\n", usb.to_string_lossy().replace('\\', "/"));
    std::fs::write(root.join("my.ini"), &ini).unwrap();
    let why = refused_start(&c, "mariadb").await;
    assert!(why.contains("does not exist right now") && why.contains("my.ini"), "{why}");
    assert!(why.replace('\\', "/").contains(&usb.to_string_lossy().replace('\\', "/")), "names the folder: {why}");
    assert_eq!(std::fs::read_to_string(root.join("my.ini")).unwrap(), ini, "my.ini is left as the user wrote it");
    assert!(!root.join("data").exists() && !usb.exists(), "no new server was set up anywhere");
    // Opening the Settings tab re-asserts EnvKit's own lines, never the user's datadir.
    let _ = c.call("mysql.settings", json!({})).await;
    let after = std::fs::read_to_string(root.join("my.ini")).unwrap();
    assert!(after.contains(&format!("datadir={}", usb.to_string_lossy().replace('\\', "/"))), "{after}");
    assert!(!root.join("data").exists());

    // 3. The folder is there but holds no database files (an empty mount point): refused too.
    std::fs::create_dir_all(&usb).unwrap();
    let why = refused_start(&c, "mariadb").await;
    assert!(why.contains("holds no database files"), "{why}");
    assert!(std::fs::read_dir(&usb).unwrap().next().is_none() && !root.join("data").exists());
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uninstalling_a_database_keeps_its_data_and_no_version_means_the_active_one() {
    let (_tmp, data, home) = dirs();
    fake_install(&data, "postgres", &["17.2", "16.6"]);
    let pg = data.join("services").join("postgres");
    for (v, tag) in [("17.2", "17"), ("16.6", "16")] {
        std::fs::create_dir_all(pg.join(v).join("bin")).unwrap();
        std::fs::create_dir_all(pg.join(v).join("data").join("base")).unwrap();
        std::fs::write(pg.join(v).join("data").join("PG_VERSION"), tag).unwrap();
    }
    let (_daemon, c) = common::spawn(&data, &home).await;

    // No version (what the CLI and MCP send): the active one only.
    let st = c.call("services.uninstall", json!({ "id": "postgres" })).await.unwrap_or_else(|e| panic!("uninstall: {e}"));
    let kept = PathBuf::from(st["dataKept"].as_str().unwrap_or_else(|| panic!("no dataKept: {}", st["warning"])));
    assert_eq!(kept.parent().unwrap(), pg);
    assert!(kept.file_name().unwrap().to_string_lossy().starts_with(".data-17.2-"), "{}", kept.display());
    assert_eq!(std::fs::read_to_string(kept.join("PG_VERSION")).unwrap(), "17", "the cluster was moved, not deleted");
    assert!(st["warning"].as_str().unwrap().contains(&kept.display().to_string()), "the answer says where: {}", st["warning"]);
    assert!(!pg.join("17.2").exists());
    assert_eq!(std::fs::read_to_string(pg.join("16.6").join("data").join("PG_VERSION")).unwrap(), "16", "the other version and its cluster stay");
    let m: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services").join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m["postgres"]["version"], "16.6", "{m}");

    // The MCP tool (the CLI's `envkit uninstall postgres` goes through it) reports it too.
    let r = c.call("uninstall_service", json!({ "id": "postgres", "version": "16.6" })).await.unwrap_or_else(|e| panic!("uninstall_service: {e}"));
    let kept16 = PathBuf::from(r["dataKept"].as_str().unwrap_or_else(|| panic!("no dataKept: {r}")));
    assert_eq!(std::fs::read_to_string(kept16.join("PG_VERSION")).unwrap(), "16");
    assert!(r["services"].is_array() || r["services"].is_object(), "{r}");
    assert_eq!(std::fs::read_to_string(kept.join("PG_VERSION")).unwrap(), "17", "the first kept folder is still there");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_site_keeps_a_database_another_site_names_and_a_backup_reports_a_linked_folder() {
    let (tmp, data, home) = dirs();
    // (A port nobody has: a MySQL on this computer's 3306 would be the user's own, which is a
    // reason of its own to keep the database.)
    let mysql = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {mysql}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let sites = tmp.path().join("Sites");
    for name in ["shop", "shop-staging"] {
        let root = sites.join(name);
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public").join("index.php"), "<?php echo 1;").unwrap();
        std::fs::write(root.join(".env"), format!("DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT={mysql}\nDB_DATABASE=shop\nDB_USERNAME=root\nDB_PASSWORD=\n")).unwrap();
        c.call("sites.add", json!({ "name": name, "root": root, "docRoot": "public" })).await.unwrap_or_else(|e| panic!("add {name}: {e}"));
    }

    // A backup: uploads linked in from outside the project are not followed, and that is said.
    let uploads = tmp.path().join("uploads");
    std::fs::create_dir_all(&uploads).unwrap();
    std::fs::write(uploads.join("photo.jpg"), "jpg").unwrap();
    let link = sites.join("shop-staging").join("public").join("storage");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&uploads, &link).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(&uploads).output().unwrap().status.success(), "mklink /J");
    // (its database is not dumped here: no server is installed, so the site is backed up
    // without one by pointing its config at no database)
    let env = sites.join("shop-staging").join(".env");
    let saved = std::fs::read_to_string(&env).unwrap();
    std::fs::write(&env, "APP_NAME=x\n").unwrap();
    let dest = tmp.path().join("backups");
    let b = c.call("backup.create", json!({ "name": "shop-staging", "destDir": dest })).await.unwrap_or_else(|e| panic!("backup: {e}"));
    assert_eq!(b["leftOut"], json!(["public/storage"]), "{b}");
    assert!(b["skipped"].as_array().unwrap().contains(&json!("public/storage")), "{b}");
    std::fs::write(&env, saved).unwrap();

    // Delete "shop" with its database: "shop-staging" names the same one, so it is kept.
    let p = c.call("sites.deletePlan", json!({ "name": "shop" })).await.unwrap();
    assert_eq!(p["databases"], json!([{ "engine": "mysql", "name": "shop" }]), "{p}");
    let r = c.call("sites.delete", json!({ "name": "shop", "deleteFiles": false, "dropDatabases": true })).await.unwrap_or_else(|e| panic!("delete: {e}"));
    assert_eq!(r["droppedDatabases"], json!([]), "{r}");
    let errors = r["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{r}");
    assert_eq!(errors[0], "Database shop (mysql) was not dropped: site \"shop-staging\" also uses it, so it was kept.");
    assert!(!r["sites"].to_string().contains("\"shop\""), "the site itself is removed: {r}");
}
