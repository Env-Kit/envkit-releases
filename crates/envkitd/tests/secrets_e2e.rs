//! Secrets (vault.rs) through the real daemon, with the in-memory key store
//! (`ENVKIT_KEYSTORE=memory`):
//! - every secrets.* op is refused on a connection without the window's token (CLI, MCP);
//! - set / list (never a value) / get / edit / delete on the window's connection;
//! - a .env import (preview, then apply) and an export merged into an existing file;
//! - an encrypted backup restored into a second daemon on another data folder;
//! - no value is in any file of the data folder (vault.json holds them sealed) or the log.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};

use envkitd::client::Client;
use serde_json::json;

const SECRET: &str = "sk_live_E2E-very-secret";
const ENV_SECRET: &str = "pg-E2E-pass word";

async fn window_client(data: &Path) -> Client {
    let c = Client::connect(&envkit_core::DataDir::new(data).socket(), None).await.unwrap();
    let token = std::fs::read_to_string(data.join("run").join("window.token")).unwrap();
    c.call("shell.hello", json!({ "token": token.trim() })).await.unwrap();
    c
}

fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            all_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn secrets_end_to_end() {
    let (data, home, work) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let memory = [("ENVKIT_KEYSTORE", Path::new("memory"))];
    let (_daemon, plain) = common::spawn_env(data.path(), home.path(), &memory).await;

    // Not the window (the CLI, envkit-mcp): refused, every op.
    for o in envkit_core::app::vault::OPS {
        let e = plain.call(o.name, json!({ "id": "x", "project": "p", "environment": "local", "path": "x" })).await.unwrap_err();
        assert_eq!(e.code, "NOT_FOR_THIS_CLIENT", "{}", o.name);
    }
    // Nor are they MCP tools.
    assert!(envkit_core::api::mcp_setup::prepare_call(&json!({ "name": "secrets_get", "arguments": { "id": "x" } })).is_err());

    let c = window_client(data.path()).await;
    assert_eq!(c.call("secrets.status", json!({})).await.unwrap()["backend"], "memory");
    let a = c.call("secrets.set", json!({ "item": { "name": "STRIPE_SECRET", "project": "shop", "environment": "production", "type": "token" }, "value": SECRET })).await.unwrap();
    let id = a["id"].as_str().unwrap().to_string();
    assert!(!a.to_string().contains(SECRET));
    let l = c.call("secrets.list", json!({})).await.unwrap();
    assert_eq!(l["items"].as_array().unwrap().len(), 1);
    assert!(!l.to_string().contains(SECRET));
    assert_eq!(c.call("secrets.get", json!({ "id": id })).await.unwrap()["value"], SECRET);
    // A duplicate name in the same project + environment.
    let dup = c.call("secrets.set", json!({ "item": { "name": "STRIPE_SECRET", "project": "shop", "environment": "production" }, "value": "x" })).await.unwrap_err();
    assert_eq!(dup.code, "CONFLICT");

    // .env import: preview writes nothing, apply adds.
    let env_text = format!("# shop\nAPP_KEY=base64:abc\nexport DB_PASSWORD=\"{ENV_SECRET}\"\n");
    let pre = c.call("secrets.importEnv", json!({ "project": "shop", "environment": "local", "text": env_text })).await.unwrap();
    assert_eq!(pre["entries"].as_array().unwrap().len(), 2);
    assert!(!pre.to_string().contains(ENV_SECRET));
    assert_eq!(c.call("secrets.list", json!({ "project": "shop" })).await.unwrap()["items"].as_array().unwrap().len(), 1);
    let env_file = work.path().join("source.env");
    std::fs::write(&env_file, &env_text).unwrap();
    let done = c.call("secrets.importEnv", json!({ "project": "shop", "environment": "local", "path": env_file, "apply": true })).await.unwrap();
    assert_eq!(done["added"], 2);

    // Export, merged into an existing .env: the preview names, then the write.
    let out = work.path().join(".env");
    std::fs::write(&out, "APP_NAME=Shop\nDB_PASSWORD=old\n").unwrap();
    let pre = c.call("secrets.exportEnv", json!({ "project": "shop", "environment": "local", "path": out })).await.unwrap();
    assert!(!pre.to_string().contains(ENV_SECRET));
    let ch: Vec<(String, String)> = pre["changes"].as_array().unwrap().iter().map(|x| (x["name"].as_str().unwrap().to_string(), x["change"].as_str().unwrap().to_string())).collect();
    assert!(ch.contains(&("DB_PASSWORD".into(), "change".into())) && ch.contains(&("APP_KEY".into(), "add".into())) && ch.contains(&("APP_NAME".into(), "keep".into())), "{ch:?}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "APP_NAME=Shop\nDB_PASSWORD=old\n");
    c.call("secrets.exportEnv", json!({ "project": "shop", "environment": "local", "path": out, "apply": true })).await.unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), format!("APP_NAME=Shop\nDB_PASSWORD='{ENV_SECRET}'\nAPP_KEY=base64:abc\n"));

    // Backup, restored on a second daemon (its own data folder and key).
    let bk = work.path().join("secrets.ekx");
    assert_eq!(c.call("secrets.backup", json!({ "path": bk, "passphrase": "short" })).await.unwrap_err().code, "BAD_PARAMS");
    assert_eq!(c.call("secrets.backup", json!({ "path": bk, "passphrase": "a long enough passphrase" })).await.unwrap()["count"], 3);
    assert!(!std::fs::read_to_string(&bk).unwrap().contains(SECRET));
    let (data2, home2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_daemon2, _plain2) = common::spawn_env(data2.path(), home2.path(), &memory).await;
    let c2 = window_client(data2.path()).await;
    assert_eq!(c2.call("secrets.restore", json!({ "path": bk, "passphrase": "not the passphrase" })).await.unwrap_err().message, envkit_core::base::ekx::DAMAGED);
    let r = c2.call("secrets.restore", json!({ "path": bk, "passphrase": "a long enough passphrase" })).await.unwrap();
    assert_eq!(r, json!({ "added": 3, "replaced": 0, "skipped": 0 }));
    assert_eq!(c2.call("secrets.get", json!({ "id": id })).await.unwrap()["value"], SECRET);
    assert_eq!(c2.call("secrets.restore", json!({ "path": bk, "passphrase": "a long enough passphrase" })).await.unwrap()["skipped"], 3);

    // Delete.
    assert_eq!(c.call("secrets.delete", json!({ "id": id })).await.unwrap()["removed"], true);
    assert_eq!(c.call("secrets.get", json!({ "id": id })).await.unwrap_err().code, "NOT_FOUND");

    // No value in any file of either data folder (the daemon's log included).
    for root in [data.path(), data2.path()] {
        let mut found = Vec::new();
        all_files(root, &mut found);
        for f in &found {
            let text = String::from_utf8_lossy(&std::fs::read(f).unwrap_or_default()).to_string();
            assert!(!text.contains(SECRET) && !text.contains(ENV_SECRET), "{} holds a secret", f.display());
        }
    }
}
