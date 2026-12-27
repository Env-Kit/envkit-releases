//! The service detail page's ops through the real envkitd (Electron's engine-bridge.ts handlers
//! and the orchestrator methods they call):
//! - Settings tabs: minio.*, mercure.*, valkey.*, typesense.*, rustfs.* read and write the same
//!   config.toml keys as Electron, with its validation messages, keeping the rest of the file;
//! - postgres.pgvectorStatus / installPgvector on an install folder (the real artifact is
//!   downloaded on macOS arm64 and Windows, the only platforms with one; elsewhere the refusal);
//!   Linux: the distribution's PostgreSQL gets the distro's pgvector package through the helper
//!   (needs a throwaway container run as root, ENVKIT_E2E_PGVECTOR_HELPER = the built helper);
//! - frankenphp.extensions / setExtensions / pecl / installPecl without FrankenPHP installed;
//! - mysql.freshRepairCheck / reinitFreshDataDir against the distribution's MariaDB (Linux,
//!   needs a disposable container with it): a fresh folder is moved aside and set up again on start, a folder
//!   with a user schema is refused and nothing moves, a running server is refused.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::Path;

async fn dirs() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    (tmp, data, home)
}

fn config(data: &Path) -> toml::Value {
    toml::from_str(&std::fs::read_to_string(data.join("config.toml")).unwrap()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_tabs_read_and_write_config_toml_like_electron() {
    let (_tmp, data, home) = dirs().await;
    // A hand-written key in each section must survive every save.
    std::fs::write(
        data.join("config.toml"),
        "[general]\ntld = \"test\"\nmanage_hosts = false\n\n[services.valkey]\nenabled = true\nport = 6380\ndata_dir = \"/keep/valkey\"\n\n[services.rustfs]\nport = 9600\nconsole_port = 9601\naccess_key = \"KEEPMEKEEPMEKEEPME12\"\nsecret_key = \"\"\nbucket = \"local\"\n",
    )
    .unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;

    // MinIO: Electron's defaults, root credentials, public buckets saved (invalid names dropped).
    let m = c.call("minio.settings", json!({})).await.unwrap();
    assert_eq!((m["port"].clone(), m["consolePort"].clone(), m["accessKey"].clone()), (json!(9500), json!(9501), json!("minioadmin")), "{m}");
    let r = c.call("minio.saveSettings", json!({ "publicBuckets": ["avatars", "Bad Name", "avatars", "media"] })).await.unwrap();
    assert_eq!(r, json!({ "publicBuckets": ["avatars", "media"], "applied": [] }));
    assert_eq!(c.call("minio.settings", json!({})).await.unwrap()["publicBuckets"], json!(["avatars", "media"]));
    assert_eq!(config(&data)["services"]["minio"]["public_buckets"], toml::Value::try_from(vec!["avatars", "media"]).unwrap());

    // Mercure: the shared secret is made on first read and kept; a port is validated.
    let s = c.call("mercure.settings", json!({})).await.unwrap();
    let secret = s["jwtSecret"].as_str().unwrap().to_string();
    assert_eq!(secret.len(), 64);
    assert_eq!(s["subscriberJwtSecret"], json!(secret));
    assert_eq!(s["url"], "http://127.0.0.1:3700/.well-known/mercure");
    assert_eq!(s["publicUrl"], "http://127.0.0.1:3700/.well-known/mercure", "not installed: no mercure.test vhost");
    assert_eq!(s["defaultHostname"], "mercure.test");
    assert_eq!(c.call("mercure.settings", json!({})).await.unwrap()["jwtSecret"], json!(secret));
    let e = c.call("mercure.saveSettings", json!({ "patch": { "port": 70000 } })).await.unwrap_err();
    assert_eq!(e.message, "Mercure port 70000 is not a valid TCP port (1–65535).");
    let s = c.call("mercure.saveSettings", json!({ "patch": { "port": 3710, "regenerateSecret": true } })).await.unwrap();
    assert_eq!(s["port"], 3710);
    assert_ne!(s["jwtSecret"], json!(secret));
    let cfg = config(&data);
    assert_eq!(cfg["services"]["mercure"]["port"].as_integer(), Some(3710));
    assert_eq!(cfg["services"]["mercure"]["publisher_jwt_key"].as_str(), s["jwtSecret"].as_str());

    // Valkey: a bad port keeps the stored one; the section's other keys stay.
    assert_eq!(c.call("valkey.settings", json!({})).await.unwrap(), json!({ "host": "127.0.0.1", "port": 6380 }));
    assert_eq!(c.call("valkey.saveSettings", json!({ "patch": { "port": 0 } })).await.unwrap()["port"], 6380);
    assert_eq!(c.call("valkey.saveSettings", json!({ "patch": { "port": 6390 } })).await.unwrap(), json!({ "host": "127.0.0.1", "port": 6390 }));
    assert_eq!(config(&data)["services"]["valkey"]["data_dir"].as_str(), Some("/keep/valkey"));

    // Typesense: two different ports; the API key is kept unless a new one is asked for.
    let e = c.call("typesense.saveSettings", json!({ "patch": { "port": 8107 } })).await.unwrap_err();
    assert_eq!(e.message, "Typesense needs two different ports: the API port and the peering port.");
    let t = c.call("typesense.saveSettings", json!({ "patch": { "port": 8200, "peeringPort": 8201 } })).await.unwrap();
    let key = t["apiKey"].as_str().unwrap().to_string();
    assert_eq!((t["port"].clone(), t["peeringPort"].clone(), key.len()), (json!(8200), json!(8201), 48));
    assert_eq!(c.call("typesense.settings", json!({})).await.unwrap()["apiKey"], json!(key));
    let t = c.call("typesense.saveSettings", json!({ "patch": { "regenerateApiKey": true } })).await.unwrap();
    assert_ne!(t["apiKey"], json!(key));
    assert_eq!(config(&data)["services"]["typesense"]["api_key"].as_str(), t["apiKey"].as_str());

    // RustFS: the existing access key is never replaced; a missing secret is made; the bucket is checked.
    let r = c.call("rustfs.settings", json!({})).await.unwrap();
    assert_eq!(r["accessKey"], "KEEPMEKEEPMEKEEPME12");
    assert_eq!(r["secretKey"].as_str().unwrap().len(), 40);
    assert_eq!(r["consoleUrl"], "http://127.0.0.1:9601/rustfs/console/");
    let e = c.call("rustfs.saveSettings", json!({ "patch": { "bucket": "No_Good" } })).await.unwrap_err();
    assert_eq!(e.message, "\"No_Good\" is not a valid bucket name (3–63 lowercase letters, digits, dots or hyphens).");
    let e = c.call("rustfs.saveSettings", json!({ "patch": { "consolePort": 9600 } })).await.unwrap_err();
    assert_eq!(e.message, "RustFS needs two different ports: the S3 API port and the console port.");
    let r = c.call("rustfs.saveSettings", json!({ "patch": { "bucket": " media ", "port": 9700 } })).await.unwrap();
    assert_eq!((r["bucket"].clone(), r["endpoint"].clone()), (json!("media"), json!("http://127.0.0.1:9700")));
    assert!(r["env"].as_str().unwrap().contains("AWS_ACCESS_KEY_ID=KEEPMEKEEPMEKEEPME12\n"), "{r}");
    let cfg = config(&data);
    assert_eq!(cfg["services"]["rustfs"]["bucket"].as_str(), Some("media"));
    assert_eq!(cfg["services"]["rustfs"]["port"].as_integer(), Some(9700));
    assert_eq!(cfg["general"]["tld"].as_str(), Some("test"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pgvector_status_and_install_follow_the_install_folder() {
    let (_tmp, data, home) = dirs().await;
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let e = c.call("postgres.pgvectorStatus", json!({ "version": "17;x" })).await.unwrap_err();
    assert_eq!(e.message, "Invalid PostgreSQL version: 17;x");
    // A folder named like EDB's download.
    let s = c.call("postgres.pgvectorStatus", json!({ "version": "19.0-3" })).await.unwrap();
    assert_eq!((s["pgMajor"].clone(), s["unavailableReason"].clone()), (json!("19"), json!("not-installed")), "{s}");
    let s = c.call("postgres.pgvectorStatus", json!({ "version": "17.2" })).await.unwrap();
    assert_eq!(s["unavailableReason"], "not-installed", "{s}");

    // An install folder laid out as EDB's (macOS: lib/postgresql + share/postgresql/extension;
    // Windows: lib + share/extension), with the built-in plpgsql the layout is found by.
    let root = data.join("services").join("postgres").join("17.2");
    let (lib, ext) = if cfg!(windows) { (root.join("lib"), root.join("share").join("extension")) } else { (root.join("lib").join("postgresql"), root.join("share").join("postgresql").join("extension")) };
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("plpgsql.control"), "").unwrap();
    let s = c.call("postgres.pgvectorStatus", json!({ "version": "17.2" })).await.unwrap();
    assert_eq!(s["installedVersion"], Value::Null, "{s}");
    let has_artifact = (cfg!(target_os = "macos") && cfg!(target_arch = "aarch64")) || (cfg!(windows) && cfg!(target_arch = "x86_64"));
    if !has_artifact {
        assert_eq!((s["unavailableReason"].clone(), s["supportedMajors"].clone()), (json!("no-artifact"), json!([])), "{s}");
        let e = c.call("postgres.installPgvector", json!({ "version": "17.2" })).await.unwrap_err();
        assert_eq!(e.message, "pgvector isn't available for PostgreSQL 17 on this platform yet.");
        return;
    }
    assert_eq!((s["availableVersion"].clone(), s["unavailableReason"].clone()), (json!("0.8.7"), Value::Null), "{s}");
    let s = c.call("postgres.installPgvector", json!({ "version": "17.2" })).await.unwrap_or_else(|e| panic!("install: {e}"));
    assert_eq!(s["installedVersion"], "0.8.7", "{s}");
    assert!(ext.join("vector.control").is_file() && std::fs::read_dir(&ext).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("vector--")));
    let lib_name = if cfg!(windows) { "vector.dll" } else { "vector.dylib" };
    assert!(lib.join(lib_name).is_file());
    // Nothing is left in the services folder but the install itself.
    let left: Vec<_> = std::fs::read_dir(data.join("services")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("_pgvector")).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Linux: the daemon finds the distribution's PostgreSQL, offers its pgvector package, and
/// Install runs the real helper (as root here: ENVKIT_ELEVATE=env) and the package manager,
/// after which CREATE EXTENSION would find the files. Installs a system package, so it only
/// runs in a throwaway container that names the helper.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pgvector_installs_the_distribution_package() {
    let Some(helper) = std::env::var_os("ENVKIT_E2E_PGVECTOR_HELPER").map(std::path::PathBuf::from) else {
        eprintln!("SKIP: needs a throwaway container with a distro PostgreSQL (ENVKIT_E2E_PGVECTOR_HELPER)");
        return;
    };
    let (_tmp, data, home) = dirs().await;
    std::fs::write(data.join("config.toml"), "[general]
tld = \"test\"
manage_hosts = false
").unwrap();
    let elevate = std::path::PathBuf::from("env");
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_HELPER", &helper), ("ENVKIT_ELEVATE", &elevate)]).await;
    let versions = c.call("services.installedVersions", json!({ "id": "postgres" })).await.unwrap();
    let version = versions[0].as_str().unwrap_or_else(|| panic!("no distro PostgreSQL: {versions}")).to_string();
    let major = version.split('.').next().unwrap().to_string();
    let s = c.call("postgres.pgvectorStatus", json!({ "version": version })).await.unwrap();
    assert_eq!(s["installedVersion"], Value::Null, "{s}");
    assert_eq!((s["unavailableReason"].clone(), s["availableVersion"].clone()), (Value::Null, Value::Null), "{s}");
    assert_eq!(s["package"], format!("postgresql-{major}-pgvector"), "{s}");
    let mut s = c.call("postgres.installPgvector", json!({ "version": version })).await.unwrap_or_else(|e| panic!("install: {e}"));
    if s["needsRepository"] == "apt.postgresql.org" {
        // A release without the package (Debian 12, Ubuntu 22.04): nothing changed until the user
        // agrees; then the PostgreSQL project's repository is added and the package installs.
        assert_eq!(s["installedVersion"], Value::Null, "{s}");
        assert!(!Path::new("/etc/apt/sources.list.d/pgdg.list").exists() && !Path::new("/etc/apt/sources.list.d/pgdg.sources").exists());
        s = c.call("postgres.installPgvector", json!({ "version": version, "addRepository": true })).await.unwrap_or_else(|e| panic!("install with the repository: {e}"));
        assert_eq!(s["needsRepository"], Value::Null, "{s}");
    }
    assert!(s["installedVersion"].as_str().is_some_and(|v| v.starts_with("0.")), "{s}");
    assert!(Path::new(&format!("/usr/share/postgresql/{major}/extension/vector.control")).is_file());
    assert!(Path::new(&format!("/usr/lib/postgresql/{major}/lib/vector.so")).is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frankenphp_extension_ops_without_frankenphp() {
    let (_tmp, data, home) = dirs().await;
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    assert_eq!(c.call("frankenphp.extensions", json!({})).await.unwrap(), json!({ "available": [], "enabled": [], "builtin": [], "usingDefaults": true }));
    assert_eq!(c.call("frankenphp.pecl", json!({})).await.unwrap(), json!({ "build": null, "packages": [] }));
    let e = c.call("frankenphp.installPecl", json!({ "peclName": "redis" })).await.unwrap_err();
    assert_eq!(e.message, "FrankenPHP is not installed — install it from the Services page first.");
    // The choice is saved whatever is installed (services.frankenphp.extensions), and null clears it.
    let r = c.call("frankenphp.setExtensions", json!({ "names": [" Curl ", "gd", ""] })).await.unwrap();
    assert_eq!(r["usingDefaults"], false, "{r}");
    assert_eq!(config(&data)["services"]["frankenphp"]["extensions"], toml::Value::try_from(vec!["curl", "gd"]).unwrap());
    let r = c.call("frankenphp.setExtensions", json!({ "names": null })).await.unwrap();
    assert_eq!(r["usingDefaults"], true, "{r}");
    // Clearing it prunes the emptied tables, `[services]` too when nothing else is under it (Windows
    // has no other service key in this config; Linux has the distro services').
    assert!(config(&data).get("services").and_then(|s| s.get("frankenphp")).and_then(|f| f.get("extensions")).is_none());
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mysql_fresh_repair_moves_only_a_fresh_data_folder() {
    if !["/usr/sbin/mariadbd", "/usr/bin/mariadb-install-db"].iter().all(|p| Path::new(p).exists()) {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip");
        eprintln!("SKIP: needs the M3 container (mariadb)");
        return;
    }
    let (_tmp, data, home) = dirs().await;
    let mysql = common::free_port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.mysql]\nport = {mysql}\n")).unwrap();
    let (_daemon, c) = common::spawn(&data, &home).await;
    let dd = data.join("data").join("mariadb");

    // Never started: no folder yet, nothing to move, eligible.
    let k = c.call("mysql.freshRepairCheck", json!({})).await.unwrap();
    assert_eq!((k["running"].clone(), k["userData"].clone(), k["eligible"].clone()), (json!(false), json!([]), json!(true)), "{k}");
    assert_eq!(k["dataDir"].as_str().map(Path::new), Some(dd.as_path()));

    assert_eq!(c.call("services.start", json!({ "id": "mariadb" })).await.unwrap()["state"], "running");
    let e = c.call("mysql.reinitFreshDataDir", json!({})).await.unwrap_err();
    assert_eq!(e.message, "MySQL is running — there is nothing to repair. Stop it first if you really want to reset it.");
    assert_eq!(c.call("mysql.freshRepairCheck", json!({})).await.unwrap()["eligible"], false);
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();

    // A fresh folder (the server's own schemas only) is moved aside and set up again on start.
    let k = c.call("mysql.freshRepairCheck", json!({})).await.unwrap();
    assert_eq!((k["userData"].clone(), k["eligible"].clone(), k.get("guide").cloned()), (json!([]), json!(true), None), "{k}");
    let r = c.call("mysql.reinitFreshDataDir", json!({})).await.unwrap();
    assert_eq!(r["started"], true, "{r}");
    let moved = std::path::PathBuf::from(r["movedTo"].as_str().unwrap());
    assert!(moved.to_string_lossy().starts_with(&format!("{}.broken-", dd.display())), "{moved:?}");
    assert!(moved.join("mysql").is_dir(), "the old folder is kept, never deleted");
    assert!(dd.join("mysql").is_dir(), "a new folder was set up");

    // A user schema: refused with the manual guide, nothing moved.
    c.call("db.create", json!({ "engine": "mariadb", "name": "shop" })).await.unwrap();
    c.call("services.stop", json!({ "id": "mariadb" })).await.unwrap();
    std::fs::write(dd.join("mysql-error.log"), "2026-11-10 [ERROR] InnoDB: something\n").unwrap();
    let k = c.call("mysql.freshRepairCheck", json!({})).await.unwrap();
    assert_eq!((k["userData"].clone(), k["eligible"].clone()), (json!(["shop"]), json!(false)), "{k}");
    assert_eq!(k["lastError"], "2026-11-10 [ERROR] InnoDB: something");
    let guide = k["guide"].as_str().unwrap();
    assert!(guide.starts_with("MySQL's data folder has your databases (shop), so EnvKit will not reset it.\nMySQL's error:\n2026-11-10 [ERROR] InnoDB: something\nTo recover by hand:"), "{guide}");
    let e = c.call("mysql.reinitFreshDataDir", json!({})).await.unwrap_err();
    assert_eq!(e.message, guide);
    assert!(dd.join("shop").is_dir());
    let broken = std::fs::read_dir(dd.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".broken-")).count();
    assert_eq!(broken, 1, "only the first repair moved a folder");
}

/// Fake agents (ENVKIT_AGENT_PATH, aiops's seam, replaces discovery, so no real CLI is reached): each records
/// its argv and stdin and answers in its own JSON stream.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explain_runs_the_picked_agent_without_tools() {
    use std::os::unix::fs::PermissionsExt;
    let (tmp, data, home) = dirs().await;
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let agents = tmp.path().join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    let rec = tmp.path().join("rec");
    let script = |name: &str, answer: &str| {
        let p = agents.join(name);
        std::fs::write(&p, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{rec}/{name}.argv'\ncat > '{rec}/{name}.stdin'\nprintf '%s\\n' '{answer}'\n", rec = rec.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    std::fs::create_dir_all(&rec).unwrap();
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_AGENT_PATH", agents.as_path())]).await;

    // No agent installed.
    let e = c.call("service.explain", json!({ "id": "nginx", "errorText": "x" })).await.unwrap_err();
    assert_eq!(e.message, "No AI agent is connected. Install Claude Code, Codex or OpenCode, then pick it on the AI page (AI → Connect).");

    // Claude Code first when nothing was picked.
    script("claude", r#"{"type":"result","result":"```\nPort 80 is taken: press Repair.\n```"}"#);
    script("codex", r#"{"type":"item.completed","item":{"type":"agent_message","text":"From Codex."}}"#);
    let r = c.call("service.explain", json!({ "id": "nginx", "errorText": "bind() to 0.0.0.0:80 failed" })).await.unwrap();
    assert_eq!(r, json!({ "agent": "Claude Code", "text": "Port 80 is taken: press Repair." }));
    let argv = std::fs::read_to_string(rec.join("claude.argv")).unwrap();
    for flag in ["-p", "--tools", "--strict-mcp-config", "--no-session-persistence", "--disable-slash-commands"] {
        assert!(argv.lines().any(|l| l == flag), "{flag} in {argv}");
    }
    assert!(argv.contains("--tools\n\n--strict-mcp-config"), "no tools: {argv}");
    let stdin = std::fs::read_to_string(rec.join("claude.stdin")).unwrap();
    assert!(stdin.contains("The service \"nginx\" failed to start.") && stdin.contains("bind() to 0.0.0.0:80 failed") && stdin.contains("EnvKit's diagnosis:\nSummary: nginx"), "{stdin}");

    // The agent picked in AI → Connect, with its model.
    std::fs::create_dir_all(data.join("ai-ops")).unwrap();
    std::fs::write(data.join("ai-ops/settings.json"), r#"{"agent":"codex","models":{"codex":"gpt-5"}}"#).unwrap();
    let r = c.call("service.explain", json!({ "id": "nginx" })).await.unwrap();
    assert_eq!(r, json!({ "agent": "Codex", "text": "From Codex." }));
    let argv = std::fs::read_to_string(rec.join("codex.argv")).unwrap();
    assert!(argv.contains("--sandbox\nread-only") && argv.contains("--ignore-user-config") && argv.contains("features.shell_tool=false") && argv.contains("-m\ngpt-5\n-"), "{argv}");

    // A failing agent is named in the error.
    script("codex", r#"{"type":"turn.failed","error":{"message":"quota exceeded"}}"#);
    let e = c.call("service.explain", json!({ "id": "nginx" })).await.unwrap_err();
    assert_eq!(e.message, "Codex could not answer: quota exceeded");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cmd_autorun_status_and_fix() {
    let (tmp, data, home) = dirs().await;
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    // On Windows a JSON file stands in for the registry and cmd.exe (never the real AutoRun).
    let fake = tmp.path().join("autorun.json");
    std::fs::write(&fake, json!({ "HKCU": { "type": "REG_SZ", "value": "\"C:\\gone\\x.bat\" & doskey ls=dir" }, "noise": "The system cannot find the path specified." }).to_string()).unwrap();
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_AUTORUN_FAKE", fake.as_path())]).await;
    let s = c.call("service.cmdAutoRunStatus", json!({})).await.unwrap();
    if !cfg!(windows) {
        assert_eq!(s, json!({ "supported": false, "noisy": false, "probeOutput": "", "values": [], "changes": [] }));
        let r = c.call("service.fixCmdAutoRun", json!({ "expect": [] })).await.unwrap();
        assert_eq!(r, json!({ "ok": false, "changed": [], "stillNoisy": false, "error": "Only Windows has a cmd.exe AutoRun." }));
        return;
    }
    assert_eq!((s["supported"].clone(), s["noisy"].clone()), (json!(true), json!(true)), "{s}");
    assert_eq!(s["changes"][0]["after"], "doskey ls=dir", "{s}");
    let r = c.call("service.fixCmdAutoRun", json!({ "expect": [{ "hive": "HKCU", "before": "stale" }] })).await.unwrap();
    assert_eq!(r["error"], "The AutoRun value changed since it was shown. Open the fix again.");
    let r = c.call("service.fixCmdAutoRun", json!({ "expect": [{ "hive": "HKCU", "before": s["changes"][0]["before"] }] })).await.unwrap();
    assert_eq!(r["ok"], true, "{r}");
    assert!(Path::new(r["backupFile"].as_str().unwrap()).starts_with(data.join("backups").join("cmd-autorun")));
    let left: Value = serde_json::from_str(&std::fs::read_to_string(&fake).unwrap()).unwrap();
    assert_eq!(left["HKCU"]["value"], "doskey ls=dir");
}

/// A service the system's packages provide (Linux's distro PHP-FPM, nginx, MariaDB…) has no
/// download in this build: the status says so, so Service → Settings offers neither Update nor
/// Uninstall for it. The Uninstall it used to offer failed with the message below.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_from_the_system_packages_is_flagged_and_never_uninstalled() {
    let (_tmp, data, home) = dirs().await;
    let (_daemon, c) = common::spawn(&data, &home).await;
    let st = c.call("status", json!({})).await.unwrap();
    let flag = |id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["systemPackages"].clone());
    assert_eq!(flag("php"), Some(json!(cfg!(target_os = "linux"))), "{st}");
    assert_eq!(flag("mailpit"), Some(json!(false)), "{st}");
    if cfg!(target_os = "linux") {
        let e = c.call("services.uninstall", json!({ "id": "php", "version": "8.3" })).await.unwrap_err().message;
        assert_eq!(e, "PHP-FPM comes from the system's packages, not a download");
    }
}

/// Start/Stop/Restart of a service with no unit here (MCP
/// start_service "meilisearch" answered "unknown service"). One this build doesn't run says so;
/// a name EnvKit doesn't know stays unknown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starting_a_service_that_is_not_here_says_why() {
    let (_tmp, data, home) = dirs().await;
    let (_daemon, c) = common::spawn(&data, &home).await;
    for op in ["services.start", "services.stop", "services.restart"] {
        let e = c.call(op, json!({ "id": "meilisearch" })).await.unwrap_err().message;
        assert_eq!(e, "Meilisearch isn't available in this version of EnvKit.", "{op}");
    }
    // MinIO has its unit before it is installed: its own answer, unchanged.
    let s = c.call("services.start", json!({ "id": "minio" })).await.unwrap();
    assert_eq!(s["reason"], json!("minio is not installed yet — install it from the Services page, then start it."));
    let e = c.call("services.start", json!({ "id": "no-such-thing" })).await.unwrap_err().message;
    assert_eq!(e, "unknown service \"no-such-thing\"");
}
