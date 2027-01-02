//! A site's package.json scripts (Electron's site-scripts.ts, package-manager.ts and
//! script-runs.ts): which scripts there are, the package manager that runs them and the
//! exact command, and scripts run inside the app with their output kept for the UI.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::AsyncReadExt;

/// What a site's package.json says about its scripts: no file, invalid JSON and no
/// scripts are told apart so the UI can hide, warn or show an empty state.
#[derive(Debug, Default, PartialEq)]
pub struct PackageScripts {
    pub exists: bool,
    pub valid: bool,
    /// String-valued scripts, in file order.
    pub scripts: Vec<(String, String)>,
}

pub fn read_package_scripts(root: &Path) -> PackageScripts {
    let Ok(raw) = std::fs::read_to_string(root.join("package.json")) else { return PackageScripts::default() };
    let parsed: Value = match serde_json::from_str(raw.trim_start_matches('\u{feff}')) {
        Ok(v @ Value::Object(_)) => v,
        _ => return PackageScripts { exists: true, ..Default::default() },
    };
    let scripts = parsed["scripts"].as_object().map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect()).unwrap_or_default();
    PackageScripts { exists: true, valid: true, scripts }
}

/// Script names EnvKit puts on a command line: `build:prod`, `test:e2e`, `@scope/x`, …
/// Anything else (spaces, quotes, `&`, `$`, `%`) is listed but not runnable.
pub fn is_safe_script_name(name: &str) -> bool {
    (1..=100).contains(&name.len()) && !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || ":._@/+-".contains(c))
}

fn package_json(root: &Path) -> Value {
    std::fs::read_to_string(root.join("package.json")).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or(Value::Null)
}

/// The project's package manager from its lock file, then package.json's
/// `packageManager` field, else npm (detectPackageManager).
pub fn detect_package_manager(root: &Path) -> &'static str {
    let lock = crate::sites::doctor::package_manager(root);
    if lock != "npm" {
        return lock;
    }
    let pkg = package_json(root);
    match pkg["packageManager"].as_str().and_then(|s| s.split('@').next()).map(str::trim) {
        Some("pnpm") => "pnpm",
        Some("yarn") => "yarn",
        Some("bun") => "bun",
        _ => "npm",
    }
}

/// The corepack pin (`"packageManager": "pnpm@9.1.0+sha512…"`) without its hash suffix.
pub fn package_manager_pin(root: &Path) -> Option<(String, String)> {
    let pkg = package_json(root);
    let (name, rest) = pkg["packageManager"].as_str()?.trim_start().split_once('@')?;
    if !["npm", "pnpm", "yarn", "bun"].contains(&name) {
        return None;
    }
    let version: String = rest.chars().take_while(|c| *c != '+' && !c.is_whitespace()).collect();
    let mut parts = version.splitn(3, '.');
    let numeric = |p: Option<&str>, whole: bool| p.is_some_and(|p| {
        let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
        !digits.is_empty() && (!whole || digits.len() == p.len())
    });
    (numeric(parts.next(), true) && numeric(parts.next(), true) && numeric(parts.next(), false)).then(|| (name.to_string(), version))
}

/// The npm package that provides a pinned pnpm/yarn (Yarn 2+ ships as @yarnpkg/cli-dist).
pub fn pinned_pm_package(pm: &str, version: &str) -> String {
    if pm == "yarn" && !version.starts_with("1.") {
        format!("@yarnpkg/cli-dist@{version}")
    } else {
        format!("{pm}@{version}")
    }
}

/// Same major version: a pnpm-8 binary can't drive a pnpm-9 lockfile.
pub fn same_major(a: &str, b: &str) -> bool {
    let major = |v: &str| v.trim().split_once('.').map(|(m, _)| m.to_string()).filter(|m| !m.is_empty() && m.chars().all(|c| c.is_ascii_digit()));
    major(a).is_some() && major(a) == major(b)
}

fn first_existing(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|p| p.exists())
}

/// corepack.js shipped with a Node: next to node.exe on Windows, under lib/ elsewhere.
pub fn resolve_corepack_js(node_dir: &Path) -> Option<PathBuf> {
    let rel = ["node_modules", "corepack", "dist", "corepack.js"];
    first_existing([rel.iter().fold(node_dir.to_path_buf(), |p, r| p.join(r)), rel.iter().fold(node_dir.join("..").join("lib"), |p, r| p.join(r))])
}

/// A pnpm/yarn installed globally into that Node (`npm i -g pnpm`): its JS entry.
pub fn global_pm_entry(pm: &str, node_dir: &Path) -> Option<PathBuf> {
    let rels: &[&[&str]] = if pm == "pnpm" { &[&["pnpm", "bin", "pnpm.cjs"], &["pnpm", "bin", "pnpm.mjs"]] } else { &[&["yarn", "bin", "yarn.js"]] };
    [node_dir.join("node_modules"), node_dir.join("..").join("lib").join("node_modules")]
        .into_iter()
        .find_map(|modules| first_existing(rels.iter().map(|rel| rel.iter().fold(modules.clone(), |p, r| p.join(r)))))
}

/// The version of a globally installed pnpm/yarn (its package.json above bin/).
pub fn global_pm_version(entry: &Path) -> String {
    let pkg = entry.parent().and_then(Path::parent).map(|d| d.join("package.json")).and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok());
    pkg.and_then(|p| p["version"].as_str().map(str::to_string)).unwrap_or_default()
}

fn runnable_file(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// A standalone pnpm (pnpm.io's installer, Homebrew, scoop) or a unix yarn script: PATH
/// first, then pnpm's default home. A Windows `.cmd` shim doesn't count.
pub fn resolve_standalone_pm(pm: &str) -> Option<PathBuf> {
    if pm == "yarn" && cfg!(windows) {
        return None;
    }
    let exe = exe(pm);
    let from_path = crate::base::user_path::dirs().into_iter().map(|d| d.join(&exe)).find(|p| runnable_file(p));
    if from_path.is_some() || pm != "pnpm" {
        return from_path;
    }
    let defaults: Vec<PathBuf> = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("pnpm").join(&exe)).into_iter().collect()
    } else {
        std::env::var_os("HOME").map(PathBuf::from).map(|h| vec![h.join("Library").join("pnpm").join(&exe), h.join(".local").join("share").join("pnpm").join(&exe)]).unwrap_or_default()
    };
    defaults.into_iter().find(|p| runnable_file(p))
}

/// `bun` from PATH or ~/.bun/bin.
pub fn resolve_bun() -> Option<PathBuf> {
    let exe = exe("bun");
    crate::base::user_path::dirs()
        .into_iter()
        .map(|d| d.join(&exe))
        .find(|p| p.exists())
        .or_else(|| std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| PathBuf::from(h).join(".bun").join("bin").join(&exe)).filter(|p| p.exists()))
}

/// How a site's scripts run: the runner and, for pnpm/yarn, which copy of the tool
/// (`corepack` with a pin and a corepack, `own` global or standalone install, `fetch`
/// the pinned version through npm, `bare` the shell's PATH).
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptTool {
    pub runner: &'static str,
    pub reach: Option<&'static str>,
    pub pinned: Option<String>,
    /// A directory to put on PATH (bun, a standalone pnpm).
    pub bin_dir: Option<PathBuf>,
}

pub fn resolve_script_tool(root: &Path, node_dir: Option<&Path>) -> ScriptTool {
    let pm = detect_package_manager(root);
    let tool = |reach, pinned, bin_dir| ScriptTool { runner: pm, reach, pinned, bin_dir };
    match pm {
        "bun" => return tool(None, None, resolve_bun().and_then(|b| b.parent().map(Path::to_path_buf))),
        "npm" => return tool(None, None, None),
        _ => {}
    }
    let pinned = package_manager_pin(root).filter(|(name, _)| name == pm).map(|(_, v)| v);
    if let Some(dir) = node_dir {
        if pinned.is_some() && resolve_corepack_js(dir).is_some() {
            return tool(Some("corepack"), pinned, None);
        }
        if let Some(entry) = global_pm_entry(pm, dir) {
            if pinned.as_deref().is_none_or(|p| same_major(&global_pm_version(&entry), p)) {
                // Its shim sits in the Node bin dir, already on PATH.
                return tool(Some("own"), pinned, None);
            }
        }
    }
    if pinned.is_none() {
        // A shim in the Node folder itself (`corepack enable`, an npm-installed one's link):
        // that folder is first on PATH already.
        if node_dir.is_some_and(|d| runnable_file(&d.join(exe(pm)))) {
            return tool(Some("own"), None, None);
        }
        if let Some(standalone) = resolve_standalone_pm(pm) {
            return tool(Some("own"), None, standalone.parent().map(Path::to_path_buf));
        }
        // Electron's `pmSpawn(pm) ?? pmSpawn('npm')`: an unpinned project whose pnpm/yarn isn't
        // installed anywhere runs its scripts with npm, instead of a shell line that fails with
        // "yarn: command not found" (#208).
        return ScriptTool { runner: "npm", reach: None, pinned: None, bin_dir: None };
    }
    tool(Some("fetch"), pinned, None)
}

/// The command line for an install (`script` None) or one script; `win` prefixes `call`
/// so a `.cmd` shim returns to a Windows launcher.
pub fn render_script_command(tool: &ScriptTool, script: Option<&str>, win: bool) -> String {
    let line = match tool.runner {
        "bun" => script.map(|s| format!("bun run {s}")).unwrap_or_else(|| "bun install".into()),
        "npm" => script.map(|s| format!("npm run {s}")).unwrap_or_else(|| "npm install".into()),
        pm => {
            let args = script.map(|s| format!("run {s}")).unwrap_or_else(|| "install".into());
            match (tool.reach, &tool.pinned) {
                (Some("corepack"), _) => format!("corepack {pm} {args}"),
                (Some("fetch"), Some(pinned)) => format!("npm exec --yes --package={} -- {pm} {args}", pinned_pm_package(pm, pinned)),
                _ => format!("{pm} {args}"),
            }
        }
    };
    if win { format!("call {line}") } else { line }
}

/// Terminal output as plain text: ANSI codes removed, CRLF → LF, and a line redrawn
/// with lone `\r` (progress bars) keeps only its last non-empty state.
pub fn plain_output(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                while chars.next_if(|c| ('0'..='?').contains(c)).is_some() {}
                while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
                chars.next_if(|c| ('@'..='~').contains(c));
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => out.push(c),
        }
    }
    out.replace("\r\n", "\n").split('\n').map(|line| line.rsplit('\r').find(|p| !p.is_empty()).unwrap_or("")).collect::<Vec<_>>().join("\n")
}

/// Output kept per run; older text is dropped from the front.
pub const OUTPUT_BYTES: usize = 256 * 1024;

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

struct Run {
    info: Value,
    output: String,
    pid: Option<u32>,
    stop_requested: bool,
    /// Where a Vite of this run keeps its `hot` file.
    publics: Vec<PathBuf>,
    /// What a Stop found there, for when the run has ended.
    hot: Vec<crate::services::vite_hot::HotFile>,
}

impl Run {
    fn append(&mut self, text: &str) {
        self.output.push_str(text);
        if self.output.len() > OUTPUT_BYTES {
            let mut cut = self.output.len() - OUTPUT_BYTES;
            while !self.output.is_char_boundary(cut) {
                cut += 1;
            }
            let start = match self.output[cut..].find('\n') {
                Some(nl) if nl < 4096 => cut + nl + 1,
                _ => cut,
            };
            self.output.drain(..start);
        }
    }

    fn finish(&mut self, state: &str, code: Option<i32>) {
        if self.info["state"] != "running" {
            return;
        }
        self.info["state"] = json!(if self.stop_requested { "stopped" } else { state });
        self.info["exitCode"] = json!(code);
        self.info["endedAt"] = json!(now_ms());
        self.pid = None;
    }
}

/// package.json scripts run inside the app: one child per (site, script), its output in a
/// capped buffer, Stop ends the whole tree. Not supervised: a build that exits is done.
#[derive(Default, Clone)]
pub struct ScriptRuns {
    runs: Arc<Mutex<HashMap<(String, String), Run>>>,
}

impl ScriptRuns {
    /// `note`: a line for the user above the output. `env`: the site's variables (`command_env`).
    /// `publics`: the site's `public` folders (see vite_hot.rs).
    #[allow(clippy::too_many_arguments)]
    pub fn start(&self, site: &str, script: &str, command: &str, note: Option<&str>, cwd: &Path, path: &std::ffi::OsStr, env: &crate::sites::command_env::Vars, publics: Vec<PathBuf>) -> Result<Value, String> {
        let key = (site.to_string(), script.to_string());
        let mut runs = self.runs.lock().map_err(|e| e.to_string())?;
        if runs.get(&key).is_some_and(|r| r.info["state"] == "running") {
            return Err(format!("\"{script}\" is already running."));
        }
        let info = json!({ "site": site, "script": script, "command": command, "state": "running", "exitCode": null, "startedAt": now_ms(), "endedAt": null });
        let mut run = Run { info, output: format!("{}$ {command}\n", note.map(|n| format!("[EnvKit] {n}\n")).unwrap_or_default()), pid: None, stop_requested: false, publics, hot: vec![] };
        let (program, args) = crate::base::process::shell_program(command);
        let mut cmd = crate::base::process::command(program);
        crate::base::process::set_args(&mut cmd, &args);
        cmd.current_dir(cwd).envs(env).env("PATH", path).env("FORCE_COLOR", "0").env("NO_COLOR", "1").env_remove("ELECTRON_RUN_AS_NODE");
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        crate::base::process::own_group(&mut cmd);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                run.append(&format!("\n{e}\n"));
                run.finish("failed", None);
                let info = run.info.clone();
                runs.insert(key, run);
                return Ok(info);
            }
        };
        run.pid = child.id();
        if let Some(pid) = run.pid {
            let _ = envkit_platform::shared().adopt(pid);
        }
        let info = run.info.clone();
        runs.insert(key.clone(), run);
        drop(runs);
        let readers: Vec<_> = [child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|s| Box::new(s) as _)]
            .into_iter()
            .flatten()
            .map(|mut stream| {
                let (runs, key) = (self.runs.clone(), key.clone());
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    while let Ok(n) = stream.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        if let Some(run) = runs.lock().ok().as_mut().and_then(|r| r.get_mut(&key)) {
                            run.append(&String::from_utf8_lossy(&buf[..n]));
                        }
                    }
                })
            })
            .collect();
        let runs = self.runs.clone();
        let pid = child.id();
        tokio::spawn(async move {
            let status = child.wait().await;
            // Reaped: its group is forgotten (Windows kept one job handle per run). What a Stop
            // ended is already gone from the platform's table.
            if let Some(pid) = pid {
                envkit_platform::shared().release(pid);
            }
            for r in readers {
                let _ = r.await;
            }
            // Before the run counts as stopped: a new one may start right after.
            let hot = runs.lock().ok().as_mut().and_then(|r| r.get_mut(&key)).map(|r| std::mem::take(&mut r.hot)).unwrap_or_default();
            if !hot.is_empty() {
                let _ = tokio::task::spawn_blocking(move || crate::services::vite_hot::remove_left(&*envkit_platform::shared(), &hot)).await;
            }
            if let Some(run) = runs.lock().ok().as_mut().and_then(|r| r.get_mut(&key)) {
                match status {
                    Ok(s) => run.finish(if s.success() { "exited" } else { "failed" }, s.code()),
                    Err(e) => {
                        run.append(&format!("\n{e}\n"));
                        run.finish("failed", None);
                    }
                }
            }
        });
        Ok(info)
    }

    /// Stops a running script's tree: SIGTERM so watchers clean up, SIGKILL 3 s later
    /// (Windows ends the job at once). False when it isn't running.
    pub fn stop(&self, site: &str, script: &str) -> bool {
        let key = (site.to_string(), script.to_string());
        let (pid, publics) = {
            let Ok(mut runs) = self.runs.lock() else { return false };
            let Some(run) = runs.get_mut(&key).filter(|r| r.info["state"] == "running") else { return false };
            run.stop_requested = true;
            (run.pid, run.publics.clone())
        };
        if let Some(pid) = pid {
            // The instance that adopted it: only that one knows the run's job (Windows).
            let platform = envkit_platform::shared();
            let hot = crate::services::vite_hot::written_by(&*platform, pid, &publics);
            // A second Stop finds the port closed: what the first one saw stays.
            if !hot.is_empty() {
                if let Some(run) = self.runs.lock().ok().as_mut().and_then(|r| r.get_mut(&key)).filter(|r| r.pid == Some(pid)) {
                    run.hot = hot;
                }
            }
            if cfg!(windows) || platform.signal_group(pid, envkit_platform::Signal::Term).is_err() {
                let _ = platform.signal_group(pid, envkit_platform::Signal::Kill);
            } else {
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    let _ = envkit_platform::shared().signal_group(pid, envkit_platform::Signal::Kill);
                });
            }
        }
        true
    }

    /// True once the run has ended (or never existed), false after `timeout`.
    pub async fn wait_for_exit(&self, site: &str, script: &str, timeout: std::time::Duration) -> bool {
        let end = std::time::Instant::now() + timeout;
        loop {
            let running = self.runs.lock().ok().is_some_and(|r| r.get(&(site.to_string(), script.to_string())).is_some_and(|r| r.info["state"] == "running"));
            if !running {
                return true;
            }
            if std::time::Instant::now() >= end {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// One site's scripts that run right now, with their pids.
    pub fn running_pids(&self, site: &str) -> Vec<(String, u32)> {
        let Ok(runs) = self.runs.lock() else { return vec![] };
        let mut out: Vec<(String, u32)> = runs.iter().filter(|((s, _), r)| s == site && r.info["state"] == "running").filter_map(|((_, script), r)| Some((script.clone(), r.pid?))).collect();
        out.sort();
        out
    }

    /// One site's runs, newest first.
    pub fn list(&self, site: &str) -> Vec<Value> {
        let mut out: Vec<Value> = self.runs.lock().map(|r| r.values().filter(|r| r.info["site"] == site).map(|r| r.info.clone()).collect()).unwrap_or_default();
        out.sort_by_key(|i| std::cmp::Reverse(i["startedAt"].as_u64().unwrap_or(0)));
        out
    }

    pub fn output(&self, site: &str, script: &str) -> Value {
        self.runs.lock().ok().and_then(|r| r.get(&(site.to_string(), script.to_string())).map(|r| json!({ "info": r.info, "text": plain_output(&r.output) }))).unwrap_or(Value::Null)
    }

    /// Forgets a finished run (the output panel's Clear).
    pub fn clear(&self, site: &str, script: &str) {
        if let Ok(mut runs) = self.runs.lock() {
            let key = (site.to_string(), script.to_string());
            if runs.get(&key).is_some_and(|r| r.info["state"] != "running") {
                runs.remove(&key);
            }
        }
    }

    /// Stops every run of `site` (site removed), or of every site.
    pub fn stop_all(&self, site: Option<&str>) {
        let keys: Vec<(String, String)> = self.runs.lock().map(|r| r.keys().filter(|(s, _)| site.is_none_or(|w| w == s)).cloned().collect()).unwrap_or_default();
        for (s, script) in keys {
            self.stop(&s, &script);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_scripts_tell_missing_invalid_and_empty_apart() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read_package_scripts(d.path()), PackageScripts::default());
        std::fs::write(d.path().join("package.json"), "{ nope").unwrap();
        assert_eq!(read_package_scripts(d.path()), PackageScripts { exists: true, valid: false, scripts: vec![] });
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"z":"vite","build":"vite build","n":1}}"#).unwrap();
        let s = read_package_scripts(d.path());
        assert_eq!(s.scripts, vec![("z".to_string(), "vite".to_string()), ("build".to_string(), "vite build".to_string())], "file order, strings only");
    }

    #[test]
    fn only_plain_script_names_are_runnable() {
        for ok in ["build", "build:prod", "test:e2e", "lint.fix", "@scope/x", "pre+post"] {
            assert!(is_safe_script_name(ok), "{ok}");
        }
        for bad in ["", "-x", "a b", "a&b", "a;b", "$x", "%x%", "\"q\"", &"a".repeat(101)] {
            assert!(!is_safe_script_name(bad), "{bad}");
        }
    }

    #[test]
    fn package_manager_from_lock_then_field() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(detect_package_manager(d.path()), "npm");
        std::fs::write(d.path().join("package.json"), r#"{"packageManager":"pnpm@9.1.0+sha512.abc"}"#).unwrap();
        assert_eq!(detect_package_manager(d.path()), "pnpm");
        assert_eq!(package_manager_pin(d.path()), Some(("pnpm".into(), "9.1.0".into())));
        std::fs::write(d.path().join("yarn.lock"), "").unwrap();
        assert_eq!(detect_package_manager(d.path()), "yarn");
        std::fs::write(d.path().join("package.json"), r#"{"packageManager":"yarn@latest"}"#).unwrap();
        assert_eq!(package_manager_pin(d.path()), None);
        std::fs::write(d.path().join("package.json"), r#"{"packageManager":"yarn@4.1.0-rc.1"}"#).unwrap();
        assert_eq!(package_manager_pin(d.path()), Some(("yarn".into(), "4.1.0-rc.1".into())));
    }

    #[test]
    fn commands_match_electron() {
        let t = |runner, reach, pinned: Option<&str>| ScriptTool { runner, reach, pinned: pinned.map(str::to_string), bin_dir: None };
        assert_eq!(render_script_command(&t("npm", None, None), Some("build"), false), "npm run build");
        assert_eq!(render_script_command(&t("npm", None, None), None, true), "call npm install");
        assert_eq!(render_script_command(&t("bun", None, None), Some("dev"), false), "bun run dev");
        assert_eq!(render_script_command(&t("pnpm", Some("corepack"), Some("9.1.0")), Some("dev"), false), "corepack pnpm run dev");
        assert_eq!(render_script_command(&t("yarn", Some("fetch"), Some("4.1.0")), None, false), "npm exec --yes --package=@yarnpkg/cli-dist@4.1.0 -- yarn install");
        assert_eq!(render_script_command(&t("yarn", Some("fetch"), Some("1.22.19")), None, false), "npm exec --yes --package=yarn@1.22.19 -- yarn install");
        assert_eq!(render_script_command(&t("pnpm", Some("bare"), None), Some("x"), false), "pnpm run x");
    }

    #[test]
    fn pnpm_reach_prefers_corepack_then_global_then_fetch() {
        let d = tempfile::tempdir().unwrap();
        let (root, node) = (d.path().join("p"), d.path().join("node"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(root.join("package.json"), r#"{"packageManager":"pnpm@9.1.0"}"#).unwrap();
        let entry = node.join("node_modules").join("pnpm").join("bin");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("pnpm.cjs"), "").unwrap();
        std::fs::write(entry.parent().unwrap().join("package.json"), r#"{"version":"8.15.0"}"#).unwrap();
        assert_eq!(resolve_script_tool(&root, Some(&node)).reach, Some("fetch"), "pnpm 8 can't drive a pnpm 9 pin");
        std::fs::write(entry.parent().unwrap().join("package.json"), r#"{"version":"9.4.0"}"#).unwrap();
        assert_eq!(resolve_script_tool(&root, Some(&node)).reach, Some("own"));
        let cp = node.join("node_modules").join("corepack").join("dist");
        std::fs::create_dir_all(&cp).unwrap();
        std::fs::write(cp.join("corepack.js"), "").unwrap();
        assert_eq!(resolve_script_tool(&root, Some(&node)).reach, Some("corepack"));
    }

    /// #208: an unpinned yarn project. A shim in the Node folder runs as `yarn`; with no yarn
    /// anywhere the scripts run with npm (Electron's fallback), never a bare `yarn` line.
    #[cfg(unix)]
    #[test]
    fn a_missing_yarn_falls_back_to_npm() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (root, node) = (d.path().join("p"), d.path().join("node"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&node).unwrap();
        std::fs::write(root.join("yarn.lock"), "").unwrap();
        std::fs::write(root.join("package.json"), r#"{"scripts":{"start":"node index.js"}}"#).unwrap();
        if resolve_standalone_pm("yarn").is_none() {
            let t = resolve_script_tool(&root, Some(&node));
            assert_eq!(render_script_command(&t, Some("start"), false), "npm run start");
        }
        let shim = node.join("yarn");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let t = resolve_script_tool(&root, Some(&node));
        assert_eq!((t.runner, t.reach), ("yarn", Some("own")));
        assert_eq!(render_script_command(&t, Some("start"), false), "yarn run start");
    }

    #[test]
    fn output_is_plain_text() {
        assert_eq!(plain_output("\x1b[32mok\x1b[0m\r\nnext"), "ok\nnext");
        assert_eq!(plain_output("10%\r50%\r100%\rdone\n"), "done\n");
        assert_eq!(plain_output("a\r\n\x1b]0;title\x07b"), "a\nb");
        assert_eq!(plain_output("x\r"), "x");
    }

    /// #431: Windows ends the run at once, so Vite never deletes its `public/hot`.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_stopped_vite_leaves_no_hot_file() {
        let d = tempfile::tempdir().unwrap();
        let public = d.path().join("public");
        std::fs::create_dir_all(&public).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let exe = crate::base::process::shell_word(&std::env::current_exe().unwrap());
        let vite = format!("{exe} {}", crate::services::supervisor::fake::args(&format!("slow:{port}:0")).join(" "));
        let runs = ScriptRuns::default();
        let path = std::env::var_os("PATH").unwrap_or_default();
        runs.start("shop", "dev", &vite, None, d.path(), &path, &Default::default(), vec![public.clone()]).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(std::time::Instant::now() < end, "it never listened: {}", runs.output("shop", "dev"));
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        std::fs::write(public.join("hot"), format!("http://127.0.0.1:{port}")).unwrap();
        assert!(runs.stop("shop", "dev"));
        assert!(runs.wait_for_exit("shop", "dev", std::time::Duration::from_secs(20)).await);
        assert_eq!(runs.list("shop")[0]["state"], "stopped");
        assert!(!public.join("hot").exists(), "the pages would load their styles from a Vite that is gone");
    }

    #[test]
    fn output_buffer_drops_from_a_line_start() {
        let mut run = Run { info: json!({ "state": "running" }), output: String::new(), pid: None, stop_requested: false, publics: vec![], hot: vec![] };
        for i in 0..40_000 {
            run.append(&format!("line {i}\n"));
        }
        assert!(run.output.len() <= OUTPUT_BYTES);
        assert!(run.output.starts_with("line ") && run.output.ends_with("line 39999\n"));
    }
}
