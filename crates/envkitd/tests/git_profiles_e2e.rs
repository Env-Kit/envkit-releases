//! Git profiles (#212) against a real daemon and real git: a profile with a generated SSH key is
//! applied to a site's `git init` repository, a commit there has the profile's author, the key is
//! what git's ssh uses, revert leaves `.git/config` byte for byte as it was, and the default
//! profile previews before it writes `~/.gitconfig` (the test HOME) and puts it back after.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

fn system_git() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())
}

/// git in `dir` with the test HOME (so `--global` is the test's `~/.gitconfig`).
fn git(exe: &Path, home: &Path, dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(exe).arg("-C").arg(dir).args(args).env("HOME", home).env("GIT_TERMINAL_PROMPT", "0").env_remove("GIT_CONFIG_GLOBAL").env_remove("GIT_SSH_COMMAND").env_remove("GIT_SSH").output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_profiles_with_real_git() {
    let Some(exe) = system_git() else {
        common::test_tools::skip("no git on PATH");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let repo = home.join("Sites").join("app");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("config.toml"), format!("[general]\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n", common::free_port(), common::free_port())).unwrap();
    common::auto_park_off(&data);
    let global = home.join(".gitconfig");
    std::fs::write(&global, "[user]\n\tname = Global Me\n\temail = me@home.example\n").unwrap();
    let global_before = std::fs::read(&global).unwrap();

    assert!(git(&exe, &home, &repo, &["init", "-q"]).0);
    assert!(git(&exe, &home, &repo, &["remote", "add", "origin", "git@github.com:acme/app.git"]).0);
    let cfg = repo.join(".git").join("config");
    let cfg_before = std::fs::read(&cfg).unwrap();

    let (_daemon, c) = common::spawn(&data, &home).await;
    c.call("sites.add", json!({ "name": "app", "root": repo })).await.unwrap();
    let call = |op: &'static str, p: Value| {
        let c = &c;
        async move { c.call(op, p).await.unwrap_or_else(|e| panic!("{op}: {}", e.message)) }
    };

    // A new key in ~/.ssh: the private file, and the public line shown with the profile.
    let key = call("gitProfiles.generateKey", json!({ "label": "Work", "comment": "dev@acme.example" })).await;
    let key_path = PathBuf::from(key["path"].as_str().unwrap());
    assert_eq!(key_path, home.join(".ssh").join("envkit_work_ed25519"));
    assert!(key["publicKey"].as_str().unwrap().starts_with("ssh-ed25519 "), "{key}");
    let list = call("gitProfiles.save", json!({ "profile": { "label": "Work", "userName": "Acme Dev", "userEmail": "dev@acme.example", "sshKey": key_path, "pattern": "github.com/acme/*" } })).await;
    let p = &list["profiles"][0];
    let id = p["id"].as_str().unwrap().to_string();
    assert_eq!((p["publicKey"].clone(), p["sshKeyExists"].clone()), (key["publicKey"].clone(), json!(true)), "{list}");
    assert!(!std::fs::read_to_string(data.join("git-profiles.json")).unwrap().contains("PRIVATE KEY"), "no key contents in the profiles file");

    // The remote matches: offered, nothing written yet; the identity is the global one.
    let ident = call("gitProfiles.siteIdentity", json!({ "name": "app" })).await;
    assert_eq!((ident["suggestion"]["id"].as_str(), ident["source"].as_str(), ident["userEmail"].as_str()), (Some(id.as_str()), Some("global"), Some("me@home.example")), "{ident}");
    assert_eq!(std::fs::read(&cfg).unwrap(), cfg_before);

    // Apply: a commit has the profile's author; core.sshCommand names the key.
    let ident = call("gitProfiles.applyToSite", json!({ "name": "app", "id": id })).await;
    assert_eq!((ident["applied"]["id"].as_str(), ident["source"].as_str(), ident["suggestion"].clone()), (Some(id.as_str()), Some("local"), Value::Null), "{ident}");
    std::fs::write(repo.join("README.md"), "hi\n").unwrap();
    assert!(git(&exe, &home, &repo, &["add", "README.md"]).0);
    let (ok, out) = git(&exe, &home, &repo, &["commit", "-q", "-m", "first"]);
    assert!(ok, "{out}");
    assert_eq!(git(&exe, &home, &repo, &["log", "-1", "--format=%an <%ae>|%cn <%ce>"]).1, "Acme Dev <dev@acme.example>|Acme Dev <dev@acme.example>");
    let (_, ssh_cmd) = git(&exe, &home, &repo, &["config", "--local", "--get", "core.sshCommand"]);
    assert!(ssh_cmd.starts_with("ssh -i '") && ssh_cmd.ends_with("' -o IdentitiesOnly=yes") && ssh_cmd.contains("envkit_work_ed25519"), "{ssh_cmd}");
    // git runs it for real: ssh finds the key file (a mangled path is "Identity file … not
    // accessible") and then fails only on the closed port.
    let (ok, out) = git(&exe, &home, &repo, &["ls-remote", "ssh://git@127.0.0.1:9/acme/app.git"]);
    assert!(!ok && !out.contains("not accessible") && !out.to_lowercase().contains("no such file"), "{out}");
    assert!(out.contains("refused") || out.contains("Could not read from remote"), "{out}");

    // In use: the profile can't be removed.
    assert!(c.call("gitProfiles.remove", json!({ "id": id })).await.unwrap_err().message.contains("app"));

    // Revert: the repo config is as before (the commit stays).
    let r = call("gitProfiles.revertSite", json!({ "name": "app" })).await;
    assert!(r["keys"].as_array().unwrap().iter().all(|k| k["restored"] == true), "{r}");
    assert_eq!(String::from_utf8_lossy(&std::fs::read(&cfg).unwrap()), String::from_utf8_lossy(&cfg_before));
    assert_eq!(r["identity"]["source"], "global");

    // Default profile: a preview first (nothing written), then the write, then back.
    let pv = call("gitProfiles.setDefault", json!({ "id": id })).await;
    assert_eq!(pv["applied"], false);
    let rows = pv["changes"].as_array().unwrap();
    assert!(rows.contains(&json!({ "key": "user.email", "before": "me@home.example", "after": "dev@acme.example" })), "{pv}");
    assert!(rows.iter().any(|r| r["key"] == "core.sshCommand" && r["before"].is_null()), "{pv}");
    assert_eq!(std::fs::read(&global).unwrap(), global_before, "a preview writes nothing");
    let set = call("gitProfiles.setDefault", json!({ "id": id, "confirm": true })).await;
    assert_eq!(set["applied"], true);
    assert_eq!(git(&exe, &home, &repo, &["config", "--global", "--get", "user.email"]).1, "dev@acme.example");
    assert_eq!(call("gitProfiles.list", json!({})).await["defaultProfile"].as_str(), Some(id.as_str()));
    call("gitProfiles.clearDefault", json!({ "confirm": true })).await;
    assert_eq!(String::from_utf8_lossy(&std::fs::read(&global).unwrap()), String::from_utf8_lossy(&global_before));

    // MCP tools: list and apply on the same ops.
    let tools = call("git_profiles", json!({})).await;
    assert_eq!(tools["profiles"][0]["id"].as_str(), Some(id.as_str()));
    let ident = call("apply_git_profile", json!({ "name": "app", "profile": id })).await;
    assert_eq!(ident["userEmail"], "dev@acme.example");
    call("revert_git_profile", json!({ "name": "app" })).await;
    assert_eq!(std::fs::read(&cfg).unwrap(), cfg_before);
    call("gitProfiles.remove", json!({ "id": id })).await;
    assert!(key_path.is_file(), "removing a profile keeps its key");
}
