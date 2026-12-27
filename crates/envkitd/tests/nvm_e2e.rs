//! nvm-windows install / use / uninstall against the real daemon, with envkit-testsvc as a
//! fake nvm.exe under the test home's NVM_HOME (versions are folders, `use` a symlink or a
//! junction), never the machine's own nvm: the app's ops (progress lines, the first install
//! made active, the in-use and still-there refusals) and the MCP tools by their Electron names.
#![cfg(any(target_os = "linux", target_os = "macos", windows))]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use serde_json::json;

fn nvm_on_path() -> bool {
    let names: &[&str] = if cfg!(windows) { &["nvm.exe", "nvm.cmd"] } else { &["nvm"] };
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| names.iter().any(|n| d.join(n).is_file())))
}

#[tokio::test(flavor = "multi_thread")]
async fn nvm_install_use_uninstall() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;
    let nvm = home.join("nvm-home");
    let status = || async { c.call("node.nvmStatus", json!({})).await.unwrap() };
    let fails = |op: &'static str, version: &'static str| {
        let c = &c;
        async move { c.call(op, json!({ "version": version })).await.unwrap_err().message }
    };

    // No nvm.exe under NVM_HOME (and none on PATH): every action says so.
    let missing = "nvm is not installed or not on PATH.";
    assert_eq!(fails("node.nvmUninstall", "20.11.0").await, missing);
    if nvm_on_path() {
        eprintln!("SKIP: an nvm on PATH; not-found install/use/available not checked");
    } else {
        assert_eq!(fails("node.nvmInstall", "20.11.0").await, missing);
        assert_eq!(fails("nvm_use", "20.11.0").await, missing);
        assert_eq!(c.call("node.nvmAvailable", json!({})).await.unwrap(), json!([]));
    }
    // On Windows, self-install with no nvm.exe really runs winget: the nvm-windows installer
    // then deletes C:\Program Files\nodejs (it did once). Only the answers that
    // install nothing are called: off Windows, and on Windows once the fake nvm.exe is there.
    #[cfg(not(windows))]
    assert_eq!(c.call("node.nvmInstallSelf", json!({})).await.unwrap_err().message, "Automatic nvm install is only supported on Windows.");

    std::fs::create_dir_all(&nvm).unwrap();
    std::fs::copy(common::bin("envkit-testsvc", env!("CARGO_BIN_EXE_envkit-testsvc")), nvm.join("nvm.exe")).unwrap();
    if cfg!(windows) {
        assert_eq!(status().await["installed"], true, "the fake nvm.exe must be in place before self-install is called");
        let r = c.call("node.nvmInstallSelf", json!({})).await.unwrap();
        assert_eq!(r["output"], "nvm-windows is already installed.", "{r}");
    }

    let avail = c.call("node.nvmAvailable", json!({})).await.unwrap();
    let a = avail.as_array().unwrap();
    assert_eq!((a.len(), a[0].clone(), a[1].clone()), (4, json!({ "version": "25.1.0", "lts": false }), json!({ "version": "24.11.1", "lts": true })), "{avail}");
    assert!(a.contains(&json!({ "version": "22.21.1", "lts": true })), "{avail}");

    // The app's install: streamed lines (stderr too), and the first version becomes active.
    // Each line also goes out live as a `progress` event carrying the caller's opId.
    // Node.js ticked in the Environment Path before any version exists: nothing to write yet.
    c.call("settings.save", json!({ "patch": { "general": { "path_env_selected": ["nodejs:bin"] } } })).await.unwrap();
    let managed = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(data.join("env-paths.json")).unwrap_or_default()).map(|v| v["paths"].clone()).unwrap_or_default();
    assert_eq!(managed(), json!([]));
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::channel(256);
    let events = envkitd::client::Client::connect(&daemon.socket, Some(ev_tx)).await.unwrap();
    events.subscribe().await.unwrap();
    let r = c.call("node.nvmInstall", json!({ "version": "v20.11.0", "progress": true, "opId": "nvm-1" })).await.unwrap();
    let progress: Vec<&str> = r["progress"].as_array().unwrap().iter().filter_map(|l| l.as_str()).collect();
    assert_eq!(progress.first().copied(), Some("Installing Node 20.11.0…"), "{r}");
    assert!(progress.contains(&"Extracting node and npm...") && r["output"].as_str().unwrap().contains("Installation complete."), "{r}");
    let mut live = vec![];
    while live.len() < progress.len() {
        let ev = tokio::time::timeout(std::time::Duration::from_secs(10), ev_rx.recv()).await.expect("a progress event per line").unwrap();
        if ev["type"] == "progress" {
            assert_eq!((ev["data"]["op"].clone(), ev["data"]["opId"].clone()), (json!("node.nvmInstall"), json!("nvm-1")), "{ev}");
            live.push(ev["data"]["message"].as_str().unwrap().to_string());
        }
    }
    assert_eq!(live, progress, "the live lines are the result's lines, in order");
    let s = status().await;
    assert_eq!((s["installedVersions"].clone(), s["current"].clone()), (json!(["20.11.0"]), json!("20.11.0")), "{s}");
    // The install synced the PATH: the active Node's folder is now on it.
    let info = c.call("env.info", json!({})).await.unwrap();
    assert_eq!(info["paths"].as_array().map(|p| p.len()), Some(1), "{info}");
    assert_eq!(managed(), info["paths"], "{info}");
    assert_eq!(fails("node.nvmInstall", "abc").await, "Invalid Node version: abc");
    let e = c.call("node.nvmInstall", json!({ "version": "21", "progress": true })).await.unwrap_err().message;
    assert_eq!(e, "Version 21 is not available.");

    // The MCP tool: stdout only, and an active version stays active.
    let out = c.call("nvm_install", json!({ "version": "18.20.4" })).await.unwrap();
    let out = out.as_str().unwrap();
    assert!(out.starts_with("Downloading node.js version 18.20.4") && !out.contains("Extracting"), "{out}");
    let s = status().await;
    assert_eq!((s["installedVersions"].clone(), s["current"].clone()), (json!(["20.11.0", "18.20.4"]), json!("20.11.0")), "{s}");

    assert_eq!(fails("nvm_uninstall", "20.11.0").await, "Node 20.11.0 is the version in use. Switch to another version first, then uninstall it.");
    // Use and uninstall sync the PATH afterwards too (Electron's orchestrator nvmUse /
    // nvmUninstall → syncEnvironmentPath): the managed list is written again each time.
    let manifest = data.join("env-paths.json");
    // The managed list equals what env.info computes now (the active Node's folder), not empty.
    let synced = || async {
        let info = c.call("env.info", json!({})).await.unwrap();
        assert_eq!(info["paths"].as_array().map(|p| p.len()), Some(1), "{info}");
        info["paths"].clone()
    };
    std::fs::remove_file(&manifest).unwrap();
    assert_eq!(c.call("nvm_use", json!({ "version": "18.20.4" })).await.unwrap(), json!("Now using node v18.20.4 (64-bit)"));
    assert_eq!(status().await["current"], "18.20.4");
    assert!(manifest.is_file(), "nvm_use synced the PATH");
    assert_eq!(managed(), synced().await);
    std::fs::remove_file(&manifest).unwrap();
    let r = c.call("node.nvmUse", json!({ "version": "18.20.4" })).await.unwrap();
    assert_eq!(r["output"], "Now using node v18.20.4 (64-bit)", "{r}");
    assert_eq!(managed(), synced().await, "node.nvmUse synced the PATH");

    // nvm exiting 0 with the folder still there is a failure carrying its output.
    std::fs::write(nvm.join("v20.11.0").join("keep"), "").unwrap();
    let e = fails("node.nvmUninstall", "20.11.0").await;
    assert!(e.starts_with("Uninstalling node v20.11.0..."), "{e}");
    assert!(e.ends_with("\nIf a terminal, editor or dev server is still running Node 20.11.0, close it, then try again."), "{e}");
    // A program still running from the folder ("Error removing node
    // v22.22.0 Manually remove …"): the error names it.
    let held = nvm.join("v20.11.0").join(format!("held{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(common::bin("envkit-testsvc", env!("CARGO_BIN_EXE_envkit-testsvc")), &held).unwrap();
    let mut child = std::process::Command::new(&held).args(["0", "--no-listen"]).stdout(std::process::Stdio::null()).spawn().unwrap();
    let e = fails("node.nvmUninstall", "20.11.0").await;
    let _ = child.kill();
    let _ = child.wait();
    let name = held.file_name().unwrap().to_string_lossy().into_owned();
    assert!(e.starts_with("Uninstalling node v20.11.0..."), "{e}");
    assert!(e.ends_with(&format!("\nNode 20.11.0 is still running: {name} (PID {}). Close what started it (a dev server, an editor or a terminal), then try again.", child.id())), "{e}");
    std::fs::remove_file(&held).unwrap();
    std::fs::remove_file(nvm.join("v20.11.0").join("keep")).unwrap();
    std::fs::remove_file(&manifest).unwrap();
    let r = c.call("node.nvmUninstall", json!({ "version": "v20.11.0" })).await.unwrap();
    assert!(r["output"].as_str().unwrap().contains("done"), "{r}");
    assert_eq!(status().await["installedVersions"], json!(["18.20.4"]));
    assert_eq!(managed(), synced().await, "node.nvmUninstall synced the PATH");
    // The MCP tool: install one more, remove it through nvm_uninstall, the PATH synced again.
    c.call("nvm_install", json!({ "version": "22.21.1" })).await.unwrap();
    std::fs::remove_file(&manifest).unwrap();
    c.call("nvm_uninstall", json!({ "version": "22.21.1" })).await.unwrap();
    assert_eq!(managed(), synced().await, "nvm_uninstall synced the PATH");
    std::fs::remove_file(&manifest).unwrap();
    c.call("nvm_install", json!({ "version": "22.21.1" })).await.unwrap();
    assert_eq!(managed(), synced().await, "nvm_install synced the PATH");
    c.call("nvm_uninstall", json!({ "version": "22.21.1" })).await.unwrap();
    assert_eq!(status().await["installedVersions"], json!(["18.20.4"]));
    assert_eq!(fails("nvm_uninstall", "19.0.0").await, "Node 19.0.0 is not installed.");
    assert_eq!(fails("node.nvmUninstall", "20").await, "Invalid Node version: 20");

    // The junction / symlink lives in the test home; remove it before the folder goes.
    let link = home.join("nvm-link");
    let _ = std::fs::remove_dir(&link).or_else(|_| std::fs::remove_file(&link));
    drop(daemon);
}
