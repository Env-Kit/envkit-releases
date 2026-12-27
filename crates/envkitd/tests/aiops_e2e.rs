//! The AI page end to end (Electron's engine/ai-ops and ai-clients.ts): the bots on a git
//! site with scripted fake agents (never a real Claude Code / Codex), the worktree sandbox,
//! merge / discard / cancel / actions, and the MCP setup writing client configs inside the
//! test's throwaway HOME, with the loopback `/mcp` endpoint answering a real HTTP client.
//!
//! `ENVKIT_AGENT_PATH` is the only place agent CLIs, npm and docker are looked up, so nothing
//! on the machine's own PATH is ever run.
//!
//! Windows: the fakes are `.cmd` scripts. findOnPath tries `.exe`, `.cmd`, `.bat` there
//! (runner.rs), and an npm-style `.cmd` runs through cmd.exe with every token quoted
//! (cmdShimLaunch in Electron's ai-ops/proc.ts), so what a fake records is the quoted
//! command line: [`argv_line`] builds the expected text for each OS.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use envkitd::client::Client;
use serde_json::{json, Value};

#[cfg(unix)]
fn write_exec(p: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A fake program `<dir>/<name>` (Windows: `<name>.cmd`), from the body for this OS.
fn fake(dir: &Path, name: &str, sh: &str, cmd: &str) -> PathBuf {
    if cfg!(windows) {
        let p = dir.join(format!("{name}.cmd"));
        std::fs::write(&p, cmd.replace("\r\n", "\n").replace('\n', "\r\n")).unwrap();
        p
    } else {
        let p = dir.join(name);
        #[cfg(unix)]
        write_exec(&p, sh);
        let _ = sh;
        p
    }
}

/// The arguments as a fake records them: `a b c` on unix, `"a" "b" "c"` on Windows (cmdShimLaunch).
fn argv_line(args: &[&str]) -> String {
    if cfg!(windows) {
        args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(" ")
    } else {
        args.join(" ")
    }
}

/// A file a fake wrote, CRLF folded to LF (cmd's echo ends lines with CRLF).
fn read_lf(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap().replace("\r\n", "\n")
}

/// A recorder for ENVKIT_EDITOR_OPENER: `<id>|<dir>` into `record` (cmd: the redirect first, so a
/// path ending in a digit isn't read as a handle number).
fn opener(home: &Path, record: &Path) -> PathBuf {
    let r = record.display();
    fake(home, "editor-opener", &format!("#!/bin/sh\necho \"$1|$2\" > '{r}'\n"), &format!("@>\"{r}\" echo %~1^|%~2\n"))
}

/// The fake programs: `claude` (a scripted stream-json run that edits the Dockerfile; slow
/// while `<home>/agent-slow` exists; `claude mcp …` is recorded), `codex` (always slow),
/// `npm` (records its arguments) and `docker` (installed, but its daemon isn't running).
fn fake_bin(home: &Path) -> PathBuf {
    let bin = home.join("agents");
    std::fs::create_dir_all(&bin).unwrap();
    let h = home.display();
    let sh = r##"#!/bin/sh
if [ "$1" = "mcp" ]; then echo "$*" >> '@H@/claude-mcp.txt'; exit 0; fi
cat > /dev/null
echo '{"type":"system","subtype":"init"}'
if [ -e '@H@/agent-slow' ]; then sleep 60; fi
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Reading the Dockerfile."},{"type":"tool_use","name":"Read","input":{"file_path":"'"$PWD"'/Dockerfile"}}]}}'
echo "# reviewed by the fake agent ($(basename "$PWD"))" >> Dockerfile
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Edit","input":{"file_path":"'"$PWD"'/Dockerfile"}}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"The setup looks right for this project."}'
"##;
    // cmd: every recorded line ends with a quoted token, so `%*>>` is never read as `1>>`;
    // the worktree path goes into JSON with its backslashes doubled.
    let cmd = r##"@echo off
if not "%~1"=="mcp" goto run
echo %*>>"@H@\claude-mcp.txt"
exit /b 0
:run
findstr "^" >nul
echo {"type":"system","subtype":"init"}
if exist "@H@\agent-slow" ping -n 61 127.0.0.1 >nul
set "P=%CD:\=\\%"
for %%I in ("%CD%") do set "N=%%~nxI"
echo {"type":"assistant","message":{"content":[{"type":"text","text":"Reading the Dockerfile."},{"type":"tool_use","name":"Read","input":{"file_path":"%P%\\Dockerfile"}}]}}
echo # reviewed by the fake agent (%N%)>> Dockerfile
echo {"type":"assistant","message":{"content":[{"type":"tool_use","name":"Edit","input":{"file_path":"%P%\\Dockerfile"}}]}}
echo {"type":"result","subtype":"success","is_error":false,"result":"The setup looks right for this project."}
"##;
    let hs = h.to_string();
    fake(&bin, "claude", &sh.replace("@H@", &hs), &cmd.replace("@H@", &hs));
    fake(&bin, "codex", "#!/bin/sh\ncat > /dev/null\nsleep 60\n", "@echo off\nfindstr \"^\" >nul\nping -n 61 127.0.0.1 >nul\n");
    fake(&bin, "npm", &format!("#!/bin/sh\necho \"$*\" > '{h}/npm-args.txt'\necho 'added 1 package in 1s'\n"), &format!("@echo off\necho %*> \"{h}\\npm-args.txt\"\necho added 1 package in 1s\n"));
    let msg = "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?";
    fake(&bin, "docker", &format!("#!/bin/sh\necho '{msg}' >&2\nexit 1\n"), &format!("@echo off\necho {msg} 1>&2\nexit /b 1\n"));
    bin
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(args).current_dir(dir).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A Node site in its own git repo.
fn node_site(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("package.json"), "{\n  \"name\": \"shop\",\n  \"scripts\": { \"start\": \"node server.js\" }\n}\n").unwrap();
    std::fs::write(root.join("server.js"), "require('http').createServer((q, s) => s.end('ok')).listen(process.env.PORT || 3000);\n").unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);
}

async fn settled(c: &Client, id: &str) -> Value {
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        let r = c.call("aiops.run", json!({ "id": id })).await.unwrap();
        if r["status"] != "running" {
            return r;
        }
        assert!(Instant::now() < until, "run {id} never finished: {r}");
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

fn step<'a>(r: &'a Value, id: &str) -> &'a Value {
    r["steps"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("no step {id}: {r}"))
}

fn env_for<'a>(home: &'a Path, bin: &'a Path, opener: &'a Path, port: &'a str) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("ENVKIT_AGENT_PATH", bin.to_path_buf()),
        ("ENVKIT_EDITOR_OPENER", opener.to_path_buf()),
        ("ENVKIT_MCP_PORT", PathBuf::from(port)),
        ("XDG_CONFIG_HOME", home.join(".config")),
        ("CODEX_HOME", home.join(".codex")),
        ("APPDATA", home.join("AppData/Roaming")),
        ("LOCALAPPDATA", home.join("AppData/Local")),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ai_ops_bots_on_a_git_site() {
    let tmp = tempfile::tempdir().unwrap();
    // The real path (macOS: /var → /private/var), as the agent's $PWD sees it. Windows keeps
    // the temp path as is (canonicalize would give a `\\?\` path, which neither git nor cmd takes).
    let base = if cfg!(windows) { tmp.path().to_path_buf() } else { std::fs::canonicalize(tmp.path()).unwrap() };
    let (data, home) = (base.join("data"), base.join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    // Doctor requests the site on the web ports: free ones, never a real EnvKit's 80/443.
    std::fs::write(data.join("config.toml"), format!("[general]\nmanage_hosts = false\n[services.nginx]\nport = {}\nssl_port = {}\n", common::free_port(), common::free_port())).unwrap();
    let bin = fake_bin(&home);
    let record = home.join("editor-opened.txt");
    let opener = opener(&home, &record);
    let port = common::free_port().to_string();
    let env = env_for(&home, &bin, &opener, &port);
    let env: Vec<(&str, &Path)> = env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;

    // Agents: the fakes in the seam folder, nothing else (OpenCode isn't there).
    let agents = c.call("aiops.agents", json!({})).await.unwrap();
    let by = |id: &str| agents.as_array().unwrap().iter().find(|a| a["id"] == id).cloned().unwrap();
    assert_eq!(by("claudeCode")["installed"], true, "{agents}");
    assert_eq!(by("claudeCode")["path"], json!(bin.join(if cfg!(windows) { "claude.cmd" } else { "claude" }).to_string_lossy()));
    assert_eq!(by("claudeCode")["models"][0]["id"], "opus");
    assert_eq!(by("codex")["installed"], true);
    assert_eq!(by("opencode")["installed"], false);
    assert_eq!(by("opencode")["name"], "OpenCode");

    // Settings: defaults, a patch, an unknown agent and a bad model normalised away.
    assert_eq!(c.call("aiops.settings", json!({})).await.unwrap(), json!({ "agent": "claudeCode", "models": {} }));
    let s = c.call("aiops.setSettings", json!({ "patch": { "agent": "codex", "models": { "codex": "gpt-5", "claudeCode": "bad; rm" } } })).await.unwrap();
    assert_eq!(s, json!({ "agent": "codex", "models": { "codex": "gpt-5" } }));
    // An unknown agent keeps the current one (ai-ops/index.ts setSettings).
    let s = c.call("aiops.setSettings", json!({ "patch": { "agent": "gemini" } })).await.unwrap();
    assert_eq!(s["agent"], "codex", "{s}");
    let s = c.call("aiops.setSettings", json!({ "patch": { "agent": "claudeCode" } })).await.unwrap();
    assert_eq!(s, json!({ "agent": "claudeCode", "models": { "codex": "gpt-5" } }));
    assert_eq!(serde_json::from_str::<Value>(&std::fs::read_to_string(data.join("ai-ops/settings.json")).unwrap()).unwrap(), s);

    let root = home.join("Sites").join("shop");
    node_site(&root);
    c.call("sites.add", json!({ "name": "shop", "root": root })).await.unwrap();

    // Unknown bot, unknown site, Detective (not in this build).
    assert_eq!(c.call("aiops.start", json!({ "bot": "nope", "site": "shop" })).await.unwrap_err().message, "Unknown bot \"nope\".");
    assert_eq!(c.call("aiops.start", json!({ "bot": "doctor", "site": "ghost" })).await.unwrap_err().message, "Site \"ghost\" not found.");
    assert!(c.call("aiops.start", json!({ "bot": "detective", "site": "shop" })).await.unwrap_err().message.starts_with("Detective"));

    // Packer: the Docker files in a git worktree, reviewed by the (fake) agent.
    let r = c.call("aiops.start", json!({ "bot": "packer", "site": "shop" })).await.unwrap();
    let id = r["id"].as_str().unwrap().to_string();
    assert_eq!((r["bot"].clone(), r["site"].clone(), r["status"].clone()), (json!("packer"), json!("shop"), json!("running")), "{r}");
    let r = settled(&c, &id).await;
    assert_eq!((r["status"].clone(), r["outcome"].clone(), r["agent"].clone()), (json!("done"), json!("unverified"), json!("claudeCode")), "{r}");
    assert_eq!(step(&r, "generate")["status"], "done", "{r}");
    assert!(step(&r, "generate")["detail"].as_str().unwrap().ends_with("reviewed by the agent"), "{r}");
    assert_eq!(step(&r, "verify")["status"], "skipped");
    let diff = r["diff"].as_str().unwrap();
    assert!(diff.contains("Dockerfile") && diff.contains("+# reviewed by the fake agent"), "{diff}");
    let wt = PathBuf::from(r["worktree"].as_str().unwrap());
    assert!(wt.starts_with(data.join("ai-ops/worktrees")) && wt.join("Dockerfile").is_file(), "{}", wt.display());
    assert!(r["activity"].as_array().unwrap().iter().any(|a| a["text"].as_str().is_some_and(|t| t.contains("Dockerfile") && !t.contains(&*wt.to_string_lossy()))), "{r}");
    assert_eq!(r["actions"], json!([{ "id": "docker-test", "label": "Test in Docker", "kind": "docker-verify", "service": "" }]));
    assert!(data.join(format!("ai-ops/runs/{id}.json")).is_file());
    assert!(!root.join("Dockerfile").exists(), "the site is untouched until a merge");

    // Open in editor: the worktree, through the opener.
    c.call("aiops.openWorktree", json!({ "id": id })).await.unwrap();
    // The whole line, not only the file: the shell creates it before `echo` writes to it.
    let opened = || std::fs::read_to_string(&record).unwrap_or_default();
    common::until("the editor opener ran", || opened().ends_with('\n')).await;
    assert!(opened().trim_end().ends_with(&format!("|{}", wt.display())), "{}", opened());

    // Test in Docker: docker is there, its daemon isn't.
    let t = c.call("aiops.applyAction", json!({ "id": id, "actionId": "docker-test" })).await.unwrap();
    assert_eq!(t["status"], "running", "{t}");
    let t = settled(&c, &id).await;
    assert_eq!(step(&t, "verify")["detail"], "Docker is installed but not running — start it and try again", "{t}");
    assert!(t["evidence"].as_array().unwrap().iter().any(|e| e["ok"] == false && e["label"] == "Docker is installed but not running — start it and try again"), "{t}");
    assert_eq!(c.call("aiops.applyAction", json!({ "id": id, "actionId": "gone" })).await.unwrap_err().message, "That fix is no longer available.");

    // Merge: into the site's branch, the worktree removed.
    let m = c.call("aiops.merge", json!({ "id": id })).await.unwrap();
    assert_eq!(m["resolution"], "merged", "{m}");
    assert!(root.join("Dockerfile").is_file() && std::fs::read_to_string(root.join("Dockerfile")).unwrap().contains("# reviewed by the fake agent"));
    assert!(!wt.exists());
    assert!(git(&root, &["log", "--format=%s", "-3"]).contains("EnvKit Packer: add Docker setup"));
    assert!(c.call("aiops.merge", json!({ "id": id })).await.is_err());

    // Doctor: nothing serves the site, so it's the environment (a Start button), no agent.
    let d = c.call("aiops.start", json!({ "bot": "doctor", "site": "shop" })).await.unwrap();
    let did = d["id"].as_str().unwrap().to_string();
    let d = settled(&c, &did).await;
    assert_eq!((d["status"].clone(), d["outcome"].clone()), (json!("done"), json!("analyzed")), "{d}");
    assert_eq!(step(&d, "fix")["status"], "skipped");
    assert!(d["summary"].as_str().unwrap().starts_with("The site is down because of its environment"), "{d}");
    let start = d["actions"].as_array().unwrap().iter().find(|a| a["kind"] == "start-service").cloned().unwrap_or_else(|| panic!("{d}"));
    assert!(start["label"].as_str().unwrap().starts_with("Start "), "{start}");
    // Start: done → the button goes and the evidence says so; a failed start keeps the button.
    match c.call("aiops.applyAction", json!({ "id": did, "actionId": start["id"] })).await {
        Ok(r) => {
            assert!(!r["actions"].as_array().unwrap().iter().any(|a| a["id"] == start["id"]), "{r}");
            let done = format!("{} — done", start["label"].as_str().unwrap());
            assert!(r["evidence"].as_array().unwrap().iter().any(|e| e["ok"] == true && e["label"] == json!(done)), "{r}");
            let _ = c.call("services.stop", json!({ "id": start["service"] })).await;
        }
        Err(e) => {
            assert!(!e.message.is_empty());
            assert!(c.call("aiops.run", json!({ "id": did })).await.unwrap()["actions"].as_array().unwrap().iter().any(|a| a["id"] == start["id"]));
        }
    }
    assert!(c.call("aiops.openWorktree", json!({ "id": did })).await.unwrap_err().message.contains("worktree"));

    // Cancel: a slow agent, stopped mid-run; its worktree goes.
    std::fs::write(home.join("agent-slow"), "").unwrap();
    let p = c.call("aiops.start", json!({ "bot": "packer", "site": "shop" })).await.unwrap();
    let pid = p["id"].as_str().unwrap().to_string();
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let r = c.call("aiops.run", json!({ "id": pid })).await.unwrap();
        if step(&r, "generate")["status"] == "running" && r["activity"].as_array().is_some_and(|a| !a.is_empty()) || r["agent"] == "claudeCode" {
            break;
        }
        assert!(Instant::now() < until, "{r}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(c.call("aiops.start", json!({ "bot": "doctor", "site": "shop" })).await.unwrap_err().message, "A packer run is already in progress on shop.test.");
    c.call("aiops.cancel", json!({ "id": pid })).await.unwrap();
    let x = settled(&c, &pid).await;
    assert_eq!(x["status"], "cancelled", "{x}");
    assert!(x["worktree"].is_null() || !Path::new(x["worktree"].as_str().unwrap()).exists(), "{x}");
    std::fs::remove_file(home.join("agent-slow")).unwrap();

    // Discard: the worktree and its branch go, the site stays as it was.
    let before = std::fs::read_to_string(root.join("Dockerfile")).unwrap();
    let q = c.call("aiops.start", json!({ "bot": "packer", "site": "shop" })).await.unwrap();
    let qid = q["id"].as_str().unwrap().to_string();
    let q = settled(&c, &qid).await;
    assert_eq!(q["status"], "done", "{q}");
    let qwt = PathBuf::from(q["worktree"].as_str().unwrap());
    let branch = q["sandboxBranch"].as_str().unwrap().to_string();
    assert!(branch.starts_with("envkit/packer-"), "{q}");
    let dq = c.call("aiops.discard", json!({ "id": qid })).await.unwrap();
    assert_eq!(dq["resolution"], "discarded", "{dq}");
    assert!(!qwt.exists());
    assert!(git(&root, &["branch", "--list", &branch]).is_empty());
    assert_eq!(std::fs::read_to_string(root.join("Dockerfile")).unwrap(), before);

    // The list, newest first.
    let runs = c.call("aiops.runs", json!({})).await.unwrap();
    let ids: Vec<&str> = runs.as_array().unwrap().iter().filter_map(|r| r["id"].as_str()).collect();
    assert_eq!(ids, vec![qid.as_str(), pid.as_str(), did.as_str(), id.as_str()], "{runs}");
    assert_eq!(c.call("aiops.run", json!({ "id": "nope" })).await.unwrap(), Value::Null);
}

fn http(port: u16, method: &str, token: Option<&str>, body: &str) -> (u16, Value) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    write!(s, "{method} /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let status = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = out.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    (status, serde_json::from_str(body).unwrap_or(Value::Null))
}

fn rpc(port: u16, token: &str, id: u64, method: &str, params: Value) -> Value {
    let (status, v) = http(port, "POST", Some(token), &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["id"], json!(id));
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_setup_in_the_test_home() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let bin = fake_bin(&home);
    let opener = opener(&home, &home.join("editor-opened.txt"));
    let port = common::free_port();
    let port_s = port.to_string();
    let env = env_for(&home, &bin, &opener, &port_s);
    let env: Vec<(&str, &Path)> = env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;

    // Off by default; nothing listens.
    let s = c.call("mcp.status", json!({})).await.unwrap();
    assert_eq!((s["enabled"].clone(), s["running"].clone(), s["port"].clone(), s["clients"].clone()), (json!(false), json!(false), Value::Null, json!([])), "{s}");
    assert_eq!(s["configPath"], json!(data.join("mcp.json").to_string_lossy()));
    // The stdio entry is the envkit-mcp next to envkitd.
    assert!(s["stdio"]["command"].as_str().unwrap().ends_with(if cfg!(windows) { "\\envkit-mcp.exe" } else { "/envkit-mcp" }), "{s}");
    assert_eq!(s["stdio"]["env"]["ENVKIT_DATA_DIR"], json!(data.to_string_lossy()));

    // The clients this home has: Claude Code (CLI in the seam), Claude Desktop, Cursor,
    // Gemini, OpenCode, Zed (JSONC), Codex; Copilot gets the skill too.
    // Claude Desktop's folder is per OS (claudeDesktopConfigPaths).
    let claude_dir = if cfg!(target_os = "macos") {
        "Library/Application Support/Claude"
    } else if cfg!(windows) {
        "AppData/Roaming/Claude"
    } else {
        ".config/Claude"
    };
    for d in [".cursor", ".gemini", ".codex", ".config/opencode", ".config/zed", claude_dir, ".copilot"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::write(home.join(".config/zed/settings.json"), "{\n  // mine\n  \"theme\": \"One Dark\",\n}\n").unwrap();
    std::fs::write(home.join(".cursor/mcp.json"), "{\"mcpServers\":{\"other\":{\"url\":\"http://x\"}}}").unwrap();
    let clients = c.call("mcp.clients", json!({})).await.unwrap();
    let detected: Vec<&str> = clients.as_array().unwrap().iter().filter(|c| c["detected"] == true).filter_map(|c| c["id"].as_str()).collect();
    assert_eq!(detected, vec!["claudeCode", "claudeDesktop", "cursor", "opencode", "gemini", "zed", "codex"], "{clients}");
    assert_eq!(clients.as_array().unwrap().iter().find(|c| c["id"] == "codex").unwrap()["registered"], false);
    assert!(clients.as_array().unwrap().iter().find(|c| c["id"] == "windsurf").unwrap().get("registered").is_none());

    // Set up every client.
    let out = c.call("mcp.setupClients", json!({})).await.unwrap();
    let rep = &out["report"];
    assert_eq!(rep["failed"], json!([]), "{out}");
    assert_eq!(rep["configured"], json!(["Claude Code", "Claude Desktop", "Cursor", "OpenCode / OpenChamber", "Gemini CLI", "Zed", "Codex"]));
    assert_eq!(rep["skillInstalled"], true);
    let st = &out["status"];
    let url = format!("http://127.0.0.1:{port}/mcp");
    assert_eq!((st["enabled"].clone(), st["running"].clone(), st["port"].clone(), st["url"].clone()), (json!(true), json!(true), json!(port), json!(url)), "{st}");
    let token = st["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 48);
    assert_eq!(st["clients"].as_array().unwrap().iter().find(|c| c["id"] == "codex").unwrap()["registered"], true);
    // Windows has no mode bits (write_config_text keeps none there).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(data.join("mcp.json")).unwrap().permissions().mode() & 0o777;
        assert_eq!(m, 0o600);
    }
    assert_eq!(serde_json::from_str::<Value>(&std::fs::read_to_string(data.join("mcp.json")).unwrap()).unwrap(), json!({ "port": port, "token": token, "url": url }));
    assert!(std::fs::read_to_string(data.join("config.toml")).unwrap().contains("mcp_enabled = true"));

    // Each file as Electron writes it, under this build's own name (identity.rs).
    let me = envkit_core::base::identity::IDENTITY.mcp_server;
    let read = |rel: &str| serde_json::from_str::<Value>(&std::fs::read_to_string(home.join(rel)).unwrap()).unwrap();
    let headers = json!({ "Authorization": format!("Bearer {token}") });
    let header = format!("Authorization: Bearer {token}");
    let expected = [argv_line(&["mcp", "remove", "--scope", "user", me]), argv_line(&["mcp", "remove", me]), argv_line(&["mcp", "add", "--scope", "user", "--transport", "http", me, &url, "--header", &header])];
    assert_eq!(read_lf(&home.join("claude-mcp.txt")), format!("{}\n", expected.join("\n")));
    assert_eq!(read(&format!("{claude_dir}/claude_desktop_config.json"))["mcpServers"][me], st["stdio"]);
    assert_eq!(read(".cursor/mcp.json")["mcpServers"], json!({ "other": { "url": "http://x" }, me: { "url": url, "headers": headers } }));
    assert_eq!(read(".config/opencode/opencode.json"), json!({ "$schema": "https://opencode.ai/config.json", "mcp": { me: { "type": "remote", "url": url, "enabled": true, "headers": headers } } }));
    assert_eq!(read(".gemini/settings.json")["mcpServers"][me], json!({ "httpUrl": url, "headers": headers }));
    assert_eq!(read(".config/zed/settings.json"), json!({ "theme": "One Dark", "context_servers": { me: { "url": url, "headers": headers } } }));
    assert!(std::fs::read_to_string(home.join(".config/zed/settings.json.envkit.bak")).unwrap().contains("// mine"));
    let toml = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
    assert!(toml.contains(&format!("[mcp_servers.{me}]")) && toml.contains(&url), "{toml}");
    for f in [".claude", ".copilot", ".agents"].map(|d| format!("{d}/skills/{me}/SKILL.md")) {
        // read_lf: a Windows checkout (core.autocrlf) gives the bundled SKILL.md CRLF endings.
        assert!(read_lf(&home.join(&f)).starts_with(&format!("---\nname: {me}\n")), "{f}");
    }
    assert!(std::fs::read_to_string(home.join(".gemini/GEMINI.md")).unwrap().contains(envkit_core::base::identity::IDENTITY.guide_begin));
    assert!(std::fs::read_to_string(home.join(".config/opencode/AGENTS.md")).unwrap().contains("## EnvKit (local dev stack)"));

    // The endpoint, as an MCP client sees it.
    assert_eq!(http(port, "POST", None, "{}").0, 401);
    assert_eq!(http(port, "POST", Some("wrong"), "{}").0, 401);
    assert_eq!(http(port, "GET", Some(&token), "").0, 405);
    let init = rpc(port, &token, 1, "initialize", json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }));
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26", "{init}");
    assert!(init["result"]["instructions"].as_str().unwrap().contains("EnvKit"));
    assert_eq!(http(port, "POST", Some(&token), &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string()).0, 202);
    let tools = rpc(port, &token, 2, "tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    // The curated tools only: the raw ops, with this endpoint's own status and its
    // bearer token among them, are not tools.
    assert!(names.contains(&"status") && names.contains(&"list_sites") && names.contains(&"share_status"), "{names:?}");
    assert!(!names.contains(&"aiops_runs") && !names.contains(&"mcp_status") && !names.contains(&"sites_envRead"), "{names:?}");
    assert_eq!(names.len(), envkit_core::api::mcp_tools::TOOLS.len() + envkit_core::api::mcp_setup::PUBLISHED_OPS.len());
    let call = rpc(port, &token, 3, "tools/call", json!({ "name": "paths", "arguments": {} }));
    assert_eq!(call["result"]["isError"], false, "{call}");
    assert!(call["result"]["structuredContent"].is_object(), "{call}");
    let bad = rpc(port, &token, 4, "tools/call", json!({ "name": "start_service", "arguments": {} }));
    assert_eq!((bad["result"]["isError"].clone(), bad["result"]["content"][0]["text"].clone()), (json!(true), json!("missing argument \"name\"")));
    for raw in ["mcp_status", "aiops_settings", "sites_envRead"] {
        let r = rpc(port, &token, 6, "tools/call", json!({ "name": raw, "arguments": {} }));
        assert_eq!(r["result"]["isError"], true, "{raw}: {r}");
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().starts_with("unknown tool"), "{raw}: {r}");
        assert!(!r.to_string().contains(&token), "{raw} gave the bearer token away");
    }
    assert_eq!(rpc(port, &token, 5, "nope", json!({}))["error"]["code"], -32601);

    // A second setup is idempotent (one envkit entry each, the same token).
    let again = c.call("mcp.setupClients", json!({})).await.unwrap();
    assert_eq!(again["status"]["token"], json!(token));
    assert_eq!(std::fs::read_to_string(home.join(".codex/config.toml")).unwrap(), toml);
    assert_eq!(std::fs::read_to_string(home.join(".gemini/GEMINI.md")).unwrap().matches(envkit_core::base::identity::IDENTITY.guide_begin).count(), 1);

    // Install skill / Claude Code (the fake npm).
    std::fs::remove_dir_all(home.join(".claude/skills")).unwrap();
    assert_eq!(c.call("mcp.installSkill", json!({})).await.unwrap(), json!({ "ok": true }));
    assert!(home.join(format!(".claude/skills/{me}/SKILL.md")).is_file());
    let cc = c.call("mcp.installClaudeCode", json!({})).await.unwrap();
    assert_eq!(cc, json!({ "ok": true, "output": "added 1 package in 1s" }));
    assert_eq!(read_lf(&home.join("npm-args.txt")).trim(), argv_line(&["install", "-g", "@anthropic-ai/claude-code"]));

    // Off: the endpoint stops, the token stays for next time.
    let off = c.call("mcp.setEnabled", json!({ "enabled": false })).await.unwrap();
    assert_eq!((off["enabled"].clone(), off["running"].clone(), off["token"].clone()), (json!(false), json!(false), json!(token)), "{off}");
    assert!(!off["clients"].as_array().unwrap().is_empty());
    assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
    assert!(c.call("mcp.setEnabled", json!({ "enabled": "yes" })).await.is_err());
    let on = c.call("mcp.setEnabled", json!({ "enabled": true })).await.unwrap();
    assert_eq!((on["running"].clone(), on["port"].clone(), on["token"].clone()), (json!(true), json!(port), json!(token)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_endpoint_starts_with_the_daemon_when_enabled() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let bin = fake_bin(&home);
    let port = common::free_port();
    std::fs::write(data.join("config.toml"), "[general]\nmcp_enabled = true\n").unwrap();
    std::fs::write(data.join("mcp.json"), json!({ "port": port, "token": "kept-token", "url": "x" }).to_string()).unwrap();
    let opener = opener(&home, &home.join("editor-opened.txt"));
    let unused = common::free_port().to_string();
    let env = env_for(&home, &bin, &opener, &unused);
    let env: Vec<(&str, &Path)> = env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (_daemon, c) = common::spawn_env(&data, &home, &env).await;
    let s = c.call("mcp.status", json!({})).await.unwrap();
    // The persisted port and token win over the preferred port.
    assert_eq!((s["running"].clone(), s["port"].clone(), s["token"].clone()), (json!(true), json!(port), json!("kept-token")), "{s}");
    assert_eq!(rpc(port, "kept-token", 1, "ping", json!({}))["result"], json!({}));
}
