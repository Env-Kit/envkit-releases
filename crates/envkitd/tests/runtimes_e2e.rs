//! Language runtimes through the real envkitd: Node.js, Python, Go, Bun, Deno and Rust are
//! Services cards again (kind `language`, no process), and an install downloads from the
//! catalog (EnvKit's mirror on macOS/Windows, upstream on Linux), records the binary in
//! `services.<id>.binary` as Electron does, follows the Environment Path switch and is undone by
//! an uninstall. PATH goes to the ENVKIT_PATH_TARGET stand-in, never the real one.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::{json, Value};
use std::path::Path;

fn service(st: &Value, id: &str) -> Value {
    st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_else(|| panic!("no {id} in {st}"))
}

/// Everything EnvKit wrote as PATH (Windows: user.path / machine.path; elsewhere the profiles).
fn written_path(target: &Path) -> String {
    fn walk(p: &Path, out: &mut String) {
        for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
            let path = e.path();
            if path.is_dir() {
                walk(&path, out);
            } else if let Ok(t) = std::fs::read_to_string(&path) {
                out.push_str(&t);
                out.push('\n');
            }
        }
    }
    let mut s = String::new();
    walk(target, &mut s);
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runtimes_are_cards_install_follow_path_and_uninstall() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\nauto_park = false\n").unwrap();
    // A user PATH that already holds something: EnvKit never writes an empty one (Windows would
    // delete the variable), so the stand-in starts as a real one does.
    let target = home.join("path-target");
    if cfg!(windows) {
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("user.path"), r"C:\Windows").unwrap();
    }
    let (_daemon, c) = common::spawn(&data, &home).await;

    let st = c.call("status", json!({})).await.unwrap();
    for id in ["nodejs", "python", "go", "bun", "deno", "rust"] {
        let s = service(&st, id);
        assert_eq!((s["kind"].clone(), s["installed"].clone(), s["state"].clone()), (json!("language"), json!(false), json!("stopped")), "{s}");
    }
    for id in ["go", "bun", "deno", "rust"] {
        assert!(service(&st, id)["installable"].is_string(), "{id} downloadable here: {st}");
    }
    assert_eq!(service(&st, "python")["installable"].is_string(), cfg!(windows), "Python downloads only on Windows");

    // Deno: the smallest single-binary runtime on every OS.
    let out = c.call("services.install", json!({ "id": "deno" })).await.unwrap();
    assert_eq!(out["service"]["installed"], true, "{out}");
    let toml: toml::Table = std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap();
    let deno = &toml["services"]["deno"];
    let bin = Path::new(deno["binary"].as_str().unwrap()).to_path_buf();
    assert!(bin.is_file() && bin.starts_with(data.join("services").join("deno")), "{toml}");
    assert_eq!(deno["installed_version"].as_str(), out["service"]["version"].as_str(), "{toml}");
    let probe = c.call("runtimeTool.probe", json!({ "id": "deno" })).await.unwrap();
    assert!(probe.as_str().unwrap().starts_with("deno "), "{probe}");

    // The Environment Path switch puts its folder on PATH; an uninstall takes it off again.
    let dir = bin.parent().unwrap().to_string_lossy().to_string();
    let info = c.call("runtimeTool.setOnPath", json!({ "id": "deno", "onPath": true })).await.unwrap();
    assert_eq!((info["installed"].clone(), info["onPath"].clone()), (json!(true), json!(true)), "{info}");
    assert!(written_path(&target).contains(&dir), "deno on PATH: {}", written_path(&target));
    c.call("services.uninstall", json!({ "id": "deno" })).await.unwrap();
    let toml: toml::Table = std::fs::read_to_string(data.join("config.toml")).unwrap().parse().unwrap();
    // Nothing of the user's own was in the section: it goes, no empty `[services.deno]` stays.
    assert!(toml.get("services").and_then(|s| s.get("deno")).is_none(), "{toml}");
    assert!(!written_path(&target).contains(&dir), "off PATH after the uninstall: {}", written_path(&target));
    if cfg!(windows) {
        assert_eq!(std::fs::read_to_string(target.join("user.path")).unwrap(), r"C:\Windows", "the user's own entry stays");
    }
    let st = c.call("status", json!({})).await.unwrap();
    assert_eq!(service(&st, "deno")["installed"], false, "{st}");

    // An update (Service → Settings → version) moves PATH with it, not only install/uninstall.
    c.call("services.install", json!({ "id": "go", "version": "1.26.8" })).await.unwrap();
    c.call("runtimeTool.setOnPath", json!({ "id": "go", "onPath": true })).await.unwrap();
    let old = data.join("services").join("go").join("1.26.8").join("bin").to_string_lossy().to_string();
    assert!(written_path(&target).contains(&old), "go 1.26.8 on PATH: {}", written_path(&target));
    c.call("services.update", json!({ "id": "go", "version": "1.27.1" })).await.unwrap();
    let new = data.join("services").join("go").join("1.27.1").join("bin").to_string_lossy().to_string();
    let path = written_path(&target);
    assert!(path.contains(&new) && !path.contains(&old), "PATH follows the update: {path}");
    let probe = c.call("runtimeTool.probe", json!({ "id": "go" })).await.unwrap();
    assert!(probe.as_str().unwrap().contains("go1.27.1"), "{probe}");

    // Node.js's card offers the classic app's lines (20, 22, 24 LTS, 26); an older line installs
    // and runs, and the card reads it as the active version.
    let node = service(&st, "nodejs");
    let offered: Vec<String> = node["installableVersions"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    let lts = if cfg!(target_os = "macos") { "22.11.0" } else { "22.20.0" };
    if !cfg!(target_os = "macos") {
        for line in ["20.", "22.", "24.", "26."] {
            assert!(offered.iter().any(|v| v.starts_with(line)), "Node {line}x offered: {offered:?}");
        }
    }
    assert!(offered.iter().any(|v| v == lts), "{offered:?}");
    // The default is EnvKit's pick; nodejs.org's index offers newer ones next to it.
    assert!(offered.iter().any(|v| Some(v.as_str()) == node["installable"].as_str()), "the default is offered: {node}");
    let out = c.call("services.install", json!({ "id": "nodejs", "version": lts })).await.unwrap_or_else(|e| panic!("install node {lts}: {}", e.message));
    assert_eq!((out["service"]["installed"].clone(), out["service"]["version"].clone()), (json!(true), json!(lts)), "{out}");
    let st = c.call("status", json!({})).await.unwrap();
    let card = service(&st, "nodejs");
    assert_eq!(card["activeVersion"], lts, "{card}");
    let dir = Path::new(card["binary"].as_str().unwrap()).to_path_buf();
    let exe = dir.join(if cfg!(windows) { "node.exe" } else { "node" });
    let v = std::process::Command::new(&exe).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), format!("v{lts}"), "{}", exe.display());
    // EnvKit's Node ticked in Environment Path (nodejs:bin is nvm's folder when nvm-windows is
    // installed: then PATH doesn't follow EnvKit's Node, by design).
    let node_dir = |v: &str| data.join("services").join("nodejs").join(v).join(if cfg!(windows) { "" } else { "bin" }).to_string_lossy().trim_end_matches(['\\', '/']).to_string();
    let env = c.call("env.info", json!({})).await.unwrap();
    let ours = env.to_string().contains(&node_dir(lts).replace('\\', "\\\\"));
    if ours {
        c.call("env.addToPath", json!({ "ids": ["nodejs:bin"] })).await.unwrap();
        assert!(written_path(&target).contains(&node_dir(lts)), "node {lts} on PATH: {}", written_path(&target));
    } else {
        eprintln!("nodejs:bin is not EnvKit's Node here (nvm?): PATH-follows-update not checked: {env}");
    }
    // Another line is installed beside the active Node; made active, PATH follows it.
    let next = if cfg!(target_os = "macos") { "26.2.0" } else { "24.10.0" };
    c.call("services.update", json!({ "id": "nodejs", "version": next })).await.unwrap_or_else(|e| panic!("update node {next}: {}", e.message));
    assert_eq!(service(&c.call("status", json!({})).await.unwrap(), "nodejs")["activeVersion"], lts);
    c.call("set_active_version", json!({ "id": "nodejs", "version": next })).await.unwrap();
    let card = service(&c.call("status", json!({})).await.unwrap(), "nodejs");
    assert_eq!(card["activeVersion"], next, "{card}");
    let exe = Path::new(card["binary"].as_str().unwrap()).join(if cfg!(windows) { "node.exe" } else { "node" });
    let v = std::process::Command::new(&exe).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), format!("v{next}"));
    if ours {
        let path = written_path(&target);
        assert!(path.contains(&node_dir(next)) && !path.contains(&node_dir(lts)), "PATH follows the Node update: {path}");
    }
    // Installed but not offered: the v-prefixed request, the active one, a folder with Node.
    let r = c.call("services.install", json!({ "id": "nodejs", "version": format!("v{next}") })).await.unwrap();
    assert_eq!(r["service"]["version"], next, "{r}");
    let old = data.join("services").join("nodejs").join("1.2.3");
    std::fs::create_dir_all(&old).unwrap();
    let e = c.call("services.install", json!({ "id": "nodejs", "version": "1.2.3" })).await.unwrap_err();
    assert!(e.message.contains("1.2.3"), "an empty folder is not an installed Node: {}", e.message);
    std::fs::copy(&exe, old.join(if cfg!(windows) { "node.exe" } else { "node" })).ok();
    if !cfg!(windows) {
        std::fs::create_dir_all(old.join("bin")).unwrap();
        std::fs::copy(&exe, old.join("bin").join("node")).unwrap();
    }
    let r = c.call("services.install", json!({ "id": "nodejs", "version": "v1.2.3" })).await.unwrap();
    assert_eq!((r["alreadyInstalled"].clone(), r["version"].clone()), (json!(true), json!("1.2.3")), "{r}");
    c.call("set_active_version", json!({ "id": "nodejs", "version": "1.2.3" })).await.unwrap();
    assert_eq!(service(&c.call("status", json!({})).await.unwrap(), "nodejs")["activeVersion"], "1.2.3");
    if ours {
        assert!(written_path(&target).contains(&node_dir("1.2.3")), "PATH follows a switch to an installed version: {}", written_path(&target));
    }
    let r = c.call("services.install", json!({ "id": "nodejs", "version": "1.2.3" })).await.unwrap();
    assert_eq!(r["alreadyInstalled"], true, "the active one: {r}");
    // Removing the active one: the highest version left takes over, and PATH with it.
    c.call("services.uninstall", json!({ "id": "nodejs", "version": "1.2.3" })).await.unwrap();
    assert_eq!(service(&c.call("status", json!({})).await.unwrap(), "nodejs")["activeVersion"], next);
    if ours {
        assert!(written_path(&target).contains(&node_dir(next)), "PATH back on {next}: {}", written_path(&target));
    }
    let e = c.call("services.install", json!({ "id": "nodejs", "version": "9.9.9" })).await.unwrap_err();
    assert!(e.message.contains("9.9.9"), "{}", e.message);

    // Windows: the embeddable Python comes with pip and replaces the system one in Environment Path.
    #[cfg(windows)]
    {
        let out = c.call("services.install", json!({ "id": "python" })).await.unwrap();
        assert_eq!(out["service"]["installed"], true, "{out}");
        let root = data.join("services").join("python").join(out["service"]["version"].as_str().unwrap());
        assert!(root.join("Lib").join("site-packages").join("pip").is_dir(), "pip set up");
        let cands = c.call("env.info", json!({})).await.unwrap();
        let py = cands.to_string();
        assert!(py.contains(&root.to_string_lossy().replace('\\', "\\\\")), "EnvKit's Python is the python:bin candidate: {cands}");
    }
}
