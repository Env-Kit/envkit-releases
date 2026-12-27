//! Project blueprints through the real daemon: blueprints.list / add / update / remove /
//! inspect / createSite (Electron's `envkit.blueprints.*`). The blueprint is a static generic
//! zip, so nothing is downloaded, no database is made and nothing is installed.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// A zip with these (name, content) entries; a name ending in `/` is a folder.
fn write_zip(path: &Path, entries: &[(&str, &str)]) {
    let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in entries {
        if name.ends_with('/') {
            w.add_directory(*name, opts).unwrap();
        } else {
            w.start_file(*name, opts).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
    }
    w.finish().unwrap();
}

fn config(data: &Path) {
    let p = common::free_port;
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n[services.php]\nport = {}\n", p(), p(), p()),
    )
    .unwrap();
}

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    config(&data);
    (tmp, data, home)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blueprint_registry_inspect_and_create() {
    let (tmp, data, home) = dirs();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_NO_WEBSERVER_CHECK", Path::new("1"))]).await;
    let zips = tmp.path().join("zips");
    std::fs::create_dir_all(&zips).unwrap();
    let starter = zips.join("starter.zip");
    write_zip(&starter, &[("starter/", ""), ("starter/index.php", "<?php echo 'starter';\n"), ("starter/assets/app.css", "body{}")]);
    let lara = zips.join("lara.zip");
    write_zip(&lara, &[("artisan", "<?php\n"), ("composer.json", "{}"), ("public/index.php", "<?php\n"), ("db/seed.sql", "SELECT 1;")]);

    // Empty registry.
    assert_eq!(c.call("blueprints.list", json!({})).await.unwrap(), json!([]));

    // inspect: kind, the stripped top folder, a db/*.sql dump; a missing zip is named.
    let info = c.call("blueprints.inspect", json!({ "zipPath": starter })).await.unwrap();
    assert_eq!(info, json!({ "kind": "generic", "stripTopLevelFolder": "starter", "hasSqlDump": false }));
    let info = c.call("blueprints.inspect", json!({ "zipPath": lara })).await.unwrap();
    assert_eq!(info, json!({ "kind": "laravel", "stripTopLevelFolder": null, "hasSqlDump": true }));
    let missing = zips.join("none.zip");
    let e = c.call("blueprints.inspect", json!({ "zipPath": missing })).await.unwrap_err();
    assert_eq!(e.message, format!("Blueprint zip not found: {}", missing.display()));

    // add: a v4 UUID id, defaults filled in (createDatabase on, an unknown kind is generic).
    let made = c.call("blueprints.add", json!({ "name": "  Starter ", "zipPath": starter, "kind": "odd", "createDatabase": false })).await.unwrap();
    let id = made["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 36, "{made}");
    assert_eq!(&id[14..15], "4", "{made}");
    assert_eq!((made["name"].clone(), made["kind"].clone(), made["createDatabase"].clone()), (json!("Starter"), json!("generic"), json!(false)));
    let created_at = made["createdAt"].clone();
    assert!(created_at.as_str().unwrap().ends_with('Z'), "{made}");
    let other = c.call("blueprints.add", json!({ "name": "Lara", "zipPath": lara, "kind": "laravel" })).await.unwrap();
    assert_eq!(other["createDatabase"], true);
    assert!(c.call("blueprints.add", json!({ "name": " ", "zipPath": lara })).await.unwrap_err().message.contains("Blueprint name and zip path are required"));

    // The file on disk: Electron's shape and key order.
    let file: Value = serde_json::from_str(&std::fs::read_to_string(data.join("blueprints.json")).unwrap()).unwrap();
    let keys: Vec<&str> = file["blueprints"][0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["id", "name", "zipPath", "kind", "createDatabase", "createdAt"]);

    // update: fields replaced, omitted ones kept, createdAt unchanged; unknown ids refused.
    let upd = c.call("blueprints.update", json!({ "id": id, "name": "Starter 2", "zipPath": starter, "postCreate": "echo hi" })).await.unwrap();
    assert_eq!((upd["name"].clone(), upd["createDatabase"].clone(), upd["createdAt"].clone(), upd["postCreate"].clone()), (json!("Starter 2"), json!(false), created_at, json!("echo hi")));
    let upd = c.call("blueprints.update", json!({ "id": id, "name": "Starter 2", "zipPath": starter, "postCreate": "" })).await.unwrap();
    assert!(upd.get("postCreate").is_none(), "{upd}");
    let e = c.call("blueprints.update", json!({ "id": "nope", "name": "x", "zipPath": starter })).await.unwrap_err();
    assert_eq!(e.message, "Blueprint not found: nope");
    let list = c.call("blueprints.list", json!({})).await.unwrap();
    assert_eq!(list.as_array().unwrap().iter().map(|b| b["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Starter 2", "Lara"]);

    // createSite: refusals before anything is unpacked.
    let projects = PathBuf::from(c.call("settings.paths", json!({})).await.unwrap()["projectsDir"].as_str().unwrap());
    assert_eq!(c.call("blueprints.createSite", json!({ "blueprintId": "zzz", "name": "x" })).await.unwrap_err().message, "Blueprint not found: zzz");
    assert_eq!(c.call("blueprints.createSite", json!({ "blueprintId": id, "name": "!!!" })).await.unwrap_err().message, "Project name is required");
    assert_eq!(
        c.call("blueprints.createSite", json!({ "blueprintId": id, "name": "x", "dbName": "bad name" })).await.unwrap_err().message,
        "Invalid database name \"bad name\" — use letters, digits and _ (not starting with a digit, max 63)."
    );
    assert!(!projects.join("x").exists());

    // createSite: unpacked without its top folder, linked, the result Electron's shape. Each step
    // also goes out live with the caller's opId (the Create dialog's site.onCreateProgress).
    let (_events, mut rx) = common::event_stream(&data).await;
    let r = c.call("blueprints.createSite", json!({ "blueprintId": id, "name": "first", "opId": "bp-first" })).await.unwrap();
    let first_line = common::next_event(&mut rx, "progress", 10, |d| d["opId"] == "bp-first").await;
    assert_eq!((first_line["op"].clone(), first_line["message"].clone()), (json!("blueprints.createSite"), json!("Unpacking blueprint…")), "{first_line}");
    common::next_event(&mut rx, "progress", 10, |d| d["opId"] == "bp-first" && d["message"] == "Done").await;
    let bp = &r["blueprint"];
    assert_eq!((bp["name"].clone(), bp["hostname"].clone(), bp["kind"].clone(), bp["dbName"].clone(), bp["notes"].clone()), (json!("first"), json!("first.test"), json!("generic"), Value::Null, json!([])), "{r}");
    let url = bp["url"].as_str().unwrap();
    assert!(url.starts_with("https://first.test") && url.ends_with('/'), "{r}");
    assert!(bp.get("wordpress").is_none(), "{r}");
    assert!(r["sites"].as_array().unwrap().iter().any(|s| s["name"] == "first"), "{r}");
    assert_eq!(r["progress"][0], "Unpacking blueprint…");
    assert_eq!(r["progress"].as_array().unwrap().last().unwrap(), "Done");
    let first = projects.join("first");
    assert!(first.join("index.php").is_file() && first.join("assets").join("app.css").is_file() && !first.join("starter").exists());
    let leftovers: Vec<_> = std::fs::read_dir(&projects).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".extract-")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let e = c.call("blueprints.createSite", json!({ "blueprintId": id, "name": "first" })).await.unwrap_err();
    assert_eq!(e.message, "A folder named \"first\" already exists in your projects directory.");

    // remove: the record goes, the zip stays; an unknown id is refused.
    assert_eq!(c.call("blueprints.remove", json!({ "id": id })).await.unwrap(), json!({ "ok": true }));
    assert_eq!(c.call("blueprints.remove", json!({ "id": id })).await.unwrap_err().message, format!("Blueprint not found: {id}"));
    let list = c.call("blueprints.list", json!({})).await.unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(starter.is_file());
    drop(c);
    drop(daemon);
}

/// Electron's ensureWebServerInstalled runs before anything else of a blueprint create.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blueprint_create_needs_a_web_server() {
    let (tmp, data, home) = dirs();
    let (daemon, c) = common::spawn(&data, &home).await;
    let installed = c.call("status", json!({})).await.unwrap()["services"].as_array().unwrap().iter().any(|s| s["id"] == "nginx" && s["installed"] == true);
    let zip = tmp.path().join("s.zip");
    write_zip(&zip, &[("index.php", "<?php\n")]);
    let bp = c.call("blueprints.add", json!({ "name": "S", "zipPath": zip, "createDatabase": false })).await.unwrap();
    if !installed {
        let e = c.call("blueprints.createSite", json!({ "blueprintId": bp["id"], "name": "s" })).await.unwrap_err();
        assert_eq!(e.message, "Install a web server first — open Services and install Nginx, then add or share a site.");
        let projects = PathBuf::from(c.call("settings.paths", json!({})).await.unwrap()["projectsDir"].as_str().unwrap());
        assert!(!projects.join("s").exists());
    }
    drop(c);
    drop(daemon);
}
