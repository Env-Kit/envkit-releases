//! envkit.json's `services` (envkit-releases#273) through the real envkitd: the plan against what
//! this machine has, an Apply that installs a missing service only when it is named, one that
//! never switches a version or a port, and the export of what a site's .env points at. The
//! downloads are small stand-in archives, offered by ENVKIT_TEST_EXTRA_ARTIFACTS and served by
//! ENVKIT_DOWNLOAD_CACHE: nothing comes from the network and nothing is started.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::Write;
use std::path::Path;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// A zip with one stand-in program, in the cache under its checksum; its catalog entry.
fn stand_in(cache: &Path, id: &str, version: &str) -> String {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    zip.start_file(format!("{id}{}", std::env::consts::EXE_SUFFIX), zip::write::SimpleFileOptions::default().unix_permissions(0o755)).unwrap();
    zip.write_all(format!("stand-in for {id} {version}").as_bytes()).unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    let sha: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(cache.join(&sha), bytes).unwrap();
    format!(
        "[[artifact]]\nid = \"{id}\"\nversion = \"{version}\"\nos = \"{}\"\narch = \"{}\"\nformat = \"zip\"\nsha256 = \"{sha}\"\nmirror = \"\"\nurls = [\"https://mirror.invalid/{id}.zip\"]\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn item(plan: &Value, id: &str) -> Value {
    plan["items"].as_array().unwrap().iter().find(|i| i["key"] == format!("service:{id}")).cloned().unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_projects_services_are_planned_installed_on_request_and_exported() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, cache, shop) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("cache"), tmp.path().join("shop"));
    for d in [&data, &home, &cache, &shop] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (smtp, ui) = (common::free_port(), common::free_port());
    let config = format!("[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n[services.nginx]\nport = {}\nssl_port = {}\n[services.mailpit]\nport = {smtp}\nui_port = {ui}\n", common::free_port(), common::free_port());
    std::fs::write(data.join("config.toml"), config).unwrap();
    let extra = tmp.path().join("extra.toml");
    std::fs::write(&extra, ["1.98.4", "1.99.0", "1.99.2"].map(|v| stand_in(&cache, "mailpit", v)).join("\n")).unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_TEST_EXTRA_ARTIFACTS", &extra), ("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };
    call("add_site", json!({ "path": shop, "name": "shop" })).await;
    let dry = json!({ "name": "shop", "dry_run": true });
    let write = |services: Value| std::fs::write(shop.join("envkit.json"), json!({ "schema": 4, "aliases": ["api.shop.test"], "services": services }).to_string()).unwrap();
    let mailpit_dir = data.join("services").join("mailpit");

    write(json!({ "mailpit": { "version": "1.99", "port": smtp, "password": "x" }, "typesense": { "version": "1.0" }, "elastic": {} }));
    let p = call("apply_project_config", dry.clone()).await;
    assert_eq!(p["errors"], json!([]), "{p}");
    let m = item(&p, "mailpit");
    assert_eq!((m["state"].clone(), m["install"].clone(), m["current"].clone()), (json!("change"), json!("1.99.2"), Value::Null), "{m}");
    let t = item(&p, "typesense");
    let expected = if cfg!(windows) { ("blocked", "serviceNotOnOs") } else { ("blocked", "serviceVersionNotOffered") };
    if !cfg!(target_os = "macos") || t["reasonCode"] != "serviceNotOnOs" {
        assert_eq!((t["state"].as_str().unwrap(), t["reasonCode"].as_str().unwrap()), expected, "{t}");
    }
    assert_eq!(p["notes"].as_array().unwrap().iter().map(|n| (n["code"].clone(), n["params"]["key"].clone())).collect::<Vec<_>>(), [(json!("serviceKeyIgnored"), json!("services.mailpit.password")), (json!("serviceKeyIgnored"), json!("services.elastic"))]);

    // The plain Apply does the rest of the file and downloads nothing.
    let r = call("apply_project_config", json!({ "name": "shop" })).await;
    assert_eq!((r["applied"].clone(), r["errors"].clone()), (json!(["aliases"]), json!([])), "{r}");
    assert!(!mailpit_dir.exists());

    // Named, it is installed: the newest 1.99, not started, the port left alone.
    let r = call("projectConfig.apply", json!({ "name": "shop", "items": ["service:mailpit", "service:typesense"] })).await;
    assert_eq!((r["applied"].clone(), r["skipped"].clone(), r["errors"].clone()), (json!(["service:mailpit"]), json!(["service:typesense"]), json!([])), "{r}");
    assert!(r["progress"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().starts_with("Mailpit: ")), "{r}");
    assert!(mailpit_dir.join("1.99.2").is_dir() && !mailpit_dir.join("1.99.0").exists());
    let status = |st: Value| st["services"].as_array().unwrap().iter().find(|s| s["id"] == "mailpit").cloned().unwrap();
    let st = status(call("status", json!({})).await);
    assert_eq!((st["activeVersion"].clone(), st["state"].clone()), (json!("1.99.2"), json!("stopped")), "{st}");
    assert_eq!(item(&call("apply_project_config", dry.clone()).await, "mailpit")["state"], "same");

    // Another port or version than this machine's: a note, and nothing Apply can be told to do.
    for (entry, code) in [(json!({ "version": "1.99", "port": 1 }), "serviceOtherPort"), (json!({ "version": "1.98" }), "serviceOtherVersion")] {
        write(json!({ "mailpit": entry }));
        let p = call("apply_project_config", dry.clone()).await;
        let m = item(&p, "mailpit");
        assert_eq!((m["state"].clone(), m["reasonCode"].clone(), m.get("install")), (json!("differs"), json!(code), None), "{m}");
        assert_eq!(p["changes"], 0, "{p}");
        let r = call("apply_project_config", json!({ "name": "shop", "items": ["service:mailpit"] })).await;
        assert_eq!((r["applied"].clone(), r["skipped"].clone()), (json!([]), json!(["service:mailpit"])), "{r}");
    }
    assert!(!mailpit_dir.join("1.98.4").exists());
    assert_eq!(status(call("status", json!({})).await)["activeVersion"], "1.99.2");
    assert_eq!(call("ports.get", json!({})).await["mailpitSmtp"], smtp);

    // Export: what the .env points at, never its secrets.
    std::fs::write(shop.join(".env"), format!("MAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT={smtp}\nMAIL_PASSWORD=hunter2\nREDIS_URL=redis://:hunter2@127.0.0.1:{ui}\n")).unwrap();
    call("export_project_config", json!({ "name": "shop", "overwrite": true })).await;
    let text = std::fs::read_to_string(shop.join("envkit.json")).unwrap();
    let out: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((out["schema"].clone(), out["services"].clone()), (json!(4), json!({ "mailpit": { "version": "1.99", "port": smtp } })), "{text}");
    assert!(!text.contains("hunter2"));
    let p = call("apply_project_config", dry.clone()).await;
    assert_eq!((p["errors"].clone(), item(&p, "mailpit")["state"].clone()), (json!([]), json!("same")), "{p}");

    // Installed but not used by the project: not listed, and the file stays readable by older EnvKits.
    std::fs::write(shop.join(".env"), "APP_NAME=shop\n").unwrap();
    call("export_project_config", json!({ "name": "shop", "overwrite": true })).await;
    let out: Value = serde_json::from_str(&std::fs::read_to_string(shop.join("envkit.json")).unwrap()).unwrap();
    assert!(out.get("services").is_none() && out["schema"].as_u64().unwrap() < 4, "{out}");
    drop(c);
    drop(daemon);
}
