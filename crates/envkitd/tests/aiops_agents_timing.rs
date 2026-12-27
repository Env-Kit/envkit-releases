//! AI → Connect: how long `aiops.agents` takes (the list the Connect tab waits for).
//! A fake OpenCode whose `models` takes 10 s stands in for a slow model listing (a first
//! run, a network fetch of the model catalog). Prints the timings; asserts the list comes
//! back fast and the slow listing still lands in the cache.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

fn fake_agents(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    #[cfg(windows)]
    {
        std::fs::write(dir.join("claude.cmd"), "@echo off\r\necho 2.0.0\r\n").unwrap();
        std::fs::write(dir.join("codex.cmd"), "@echo off\r\necho 0.50.0\r\n").unwrap();
        let oc = "@echo off\r\nif \"%~1\"==\"--version\" (echo 1.2.3& exit /b 0)\r\nping -n 11 127.0.0.1 >nul\r\necho anthropic/claude-sonnet-4\r\necho openai/gpt-5\r\n";
        std::fs::write(dir.join("opencode.cmd"), oc).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let write = |name: &str, body: &str| {
            let p = dir.join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        write("claude", "#!/bin/sh\necho 2.0.0\n");
        write("codex", "#!/bin/sh\necho 0.50.0\n");
        write("opencode", "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 1.2.3; exit 0; fi\nsleep 10\necho anthropic/claude-sonnet-4\necho openai/gpt-5\n");
    }
}

fn opencode_models(agents: &serde_json::Value) -> usize {
    agents.as_array().unwrap().iter().find(|a| a["id"] == "opencode").map(|a| a["models"].as_array().map_or(0, Vec::len)).unwrap_or(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agents_list_is_fast_with_a_slow_opencode() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let bin = home.join("agents");
    fake_agents(&bin);
    let env: Vec<(&str, &Path)> = vec![("ENVKIT_AGENT_PATH", bin.as_path())];
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;

    let t = Instant::now();
    let first = c.call("aiops.agents", json!({})).await.unwrap();
    let cold = t.elapsed();
    let t = Instant::now();
    let second = c.call("aiops.agents", json!({})).await.unwrap();
    let warm = t.elapsed();
    eprintln!("TIMING slow-opencode cold={cold:?} warm={warm:?} models first={} second={}", opencode_models(&first), opencode_models(&second));
    let a = first.as_array().unwrap();
    assert_eq!(a.len(), 3);
    assert!(a.iter().all(|x| x["installed"] == true), "{first}");
    assert!(cold < Duration::from_secs(2), "the list waited for the model listing: {cold:?}");
    assert!(warm < Duration::from_millis(500), "a second visit waited again: {warm:?}");

    // The listing finishes in the background and the next call has it.
    let t = Instant::now();
    loop {
        let v = c.call("aiops.agents", json!({})).await.unwrap();
        if opencode_models(&v) == 2 {
            let oc = v.as_array().unwrap().iter().find(|a| a["id"] == "opencode").unwrap().clone();
            assert!(oc.get("modelsLoading").is_none(), "{oc}");
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(30), "the model listing never landed: {v}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    eprintln!("TIMING slow-opencode models landed after {:?} more", t.elapsed());
    let t = Instant::now();
    c.call("aiops.agents", json!({})).await.unwrap();
    eprintln!("TIMING slow-opencode cached={:?}", t.elapsed());

    // "Check again" re-lists in the background and answers at once with the list it has.
    let t = Instant::now();
    let v = c.call("aiops.agents", json!({ "fresh": true })).await.unwrap();
    let oc = v.as_array().unwrap().iter().find(|a| a["id"] == "opencode").unwrap().clone();
    assert!(t.elapsed() < Duration::from_millis(500), "{:?}", t.elapsed());
    assert_eq!(oc["modelsLoading"], true, "{oc}");
    assert_eq!(oc["models"].as_array().unwrap().len(), 2, "{oc}");
}

/// This machine's real agents (no seam): what the Connect tab costs here. Opt-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore]
async fn agents_list_timing_on_this_machine() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let home = std::path::PathBuf::from(std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap());
    // An empty seam: the real PATH and install folders.
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_AGENT_PATH", Path::new(""))]).await;
    for i in 0..3 {
        let t = Instant::now();
        let v = c.call("aiops.agents", json!({})).await.unwrap();
        let found: Vec<String> = v.as_array().unwrap().iter().map(|a| format!("{}={}", a["id"].as_str().unwrap(), a["installed"])).collect();
        eprintln!("TIMING real call{i}={:?} {}", t.elapsed(), found.join(" "));
    }
}
