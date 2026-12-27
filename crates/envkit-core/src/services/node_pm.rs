//! Services → Node.js → Package managers (Electron's node-package-managers.ts): npm / pnpm /
//! yarn / bun for the active Node, putting the global pnpm/yarn folder on PATH, and installing
//! or updating pnpm/yarn with that Node's own npm (`<node> <npm-cli.js> install --global`).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::engine::Engine;
use crate::sites::site_scripts::{global_pm_entry, global_pm_version, resolve_bun, resolve_corepack_js, resolve_standalone_pm};

pub const MANAGED: [&str; 2] = ["pnpm", "yarn"];

/// resolveNpmCli: npm-cli.js next to node.exe (Windows) or under ../lib (elsewhere).
pub fn resolve_npm_cli(node_dir: &Path) -> Option<PathBuf> {
    [node_dir.join("node_modules").join("npm").join("bin").join("npm-cli.js"), node_dir.join("..").join("lib").join("node_modules").join("npm").join("bin").join("npm-cli.js")].into_iter().find(|p| p.exists())
}

/// npm for a `node` that may be a launcher (ServBay's `C:\ServBay\bin\node.exe`, a symlink, a
/// version-manager shim): next to it, else next to the real binary it resolves to, else next to
/// the `process.execPath` that node reports.
fn resolve_npm_cli_for(node_dir: &Path, node: &Path, exec_path: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    resolve_npm_cli(node_dir)
        .or_else(|| resolve_npm_cli(crate::base::winpath::real(node).parent()?))
        .or_else(|| exec_path().and_then(|p| p.parent().and_then(resolve_npm_cli)))
}

/// `node -p process.execPath`: where a launcher's real node lives.
fn node_exec_path(node: &Path) -> Option<PathBuf> {
    let mut cmd = crate::base::process::std_command(node);
    cmd.args(["-p", "process.execPath"]);
    let out = crate::base::process::output_within(cmd, std::time::Duration::from_secs(10)).ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !p.is_empty()).then(|| PathBuf::from(p))
}

/// No npm for this Node: what to do about it, and for a Node EnvKit didn't install, where it says
/// it runs from (`reported`, None when it didn't answer), which is what tells a launcher apart.
fn npm_missing(node: &Path, own: bool, reported: Option<&Path>) -> String {
    let at = format!("npm was not found next to {}.", node.display());
    if own {
        return format!("{at} Its npm files are missing: uninstall this version in Services → Node.js, install it again, then retry.");
    }
    let from = match reported {
        Some(p) if p != node => format!(" It runs {}, which has no npm either.", p.display()),
        Some(_) => String::new(),
        None => " It didn't say where it runs from.".into(),
    };
    format!("{at}{from} EnvKit didn't install this Node.js. Install one in Services → Node.js, then retry.")
}

/// `node_modules` under an npm global prefix.
pub fn global_modules_dir(prefix: &Path) -> PathBuf {
    if cfg!(windows) { prefix.join("node_modules") } else { prefix.join("lib").join("node_modules") }
}

/// Where `npm i -g` writes command shims.
pub fn global_bin_dir(prefix: &Path) -> PathBuf {
    if cfg!(windows) { prefix.to_path_buf() } else { prefix.join("bin") }
}

/// globalPmEntryIn: a pnpm/yarn package's JS entry inside a global `node_modules`.
fn entry_in(pm: &str, modules: &Path) -> Option<PathBuf> {
    let rels: &[&[&str]] = if pm == "pnpm" { &[&["pnpm", "bin", "pnpm.cjs"], &["pnpm", "bin", "pnpm.mjs"]] } else { &[&["yarn", "bin", "yarn.js"]] };
    rels.iter().map(|rel| rel.iter().fold(modules.to_path_buf(), |p, r| p.join(r))).find(|p| p.exists())
}

fn canonical(dir: &str) -> String {
    let real = std::fs::canonicalize(dir).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| dir.to_string());
    let real = real.strip_prefix(r"\\?\").unwrap_or(&real).to_string();
    let out = crate::os::env_path::norm(&real).trim_end_matches(['\\', '/']).to_string();
    if cfg!(windows) { out.to_lowercase() } else { out }
}

/// pmPathState: is the global pnpm/yarn folder on EnvKit's PATH, and is it Node's own folder.
pub fn path_state(dir: &str, env_paths: &[String], node_entry: Option<&str>) -> Value {
    let target = canonical(dir);
    json!({
        "dir": dir,
        "onPath": env_paths.iter().any(|p| canonical(p) == target),
        "addable": node_entry.is_some_and(|n| canonical(n) == target),
    })
}

/// pmInstallArgs.
pub fn install_args(pm: &str, force: bool) -> Vec<String> {
    let mut v: Vec<String> = ["install", "--global", &format!("{pm}@latest"), "--no-fund", "--no-audit"].iter().map(|s| s.to_string()).collect();
    if force {
        v.push("--force".into());
    }
    v
}

/// isBinCollision: npm refused to overwrite an existing bin (a corepack shim).
pub fn is_bin_collision(output: &str) -> bool {
    output.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "EEXIST") || output.to_lowercase().contains("file exists:")
}

/// parseVersionOutput: the first `x.y.z[-pre]`.
pub fn parse_version(out: &str) -> String {
    let re = regex::Regex::new(r"(\d+\.\d+\.\d+(?:-[0-9A-Za-z.]+)?)").ok();
    re.and_then(|r| r.captures(out).map(|c| c[1].to_string())).unwrap_or_default()
}

fn npm_version(npm_cli: &Path) -> String {
    let pkg = npm_cli.parent().and_then(Path::parent).map(|d| d.join("package.json"));
    pkg.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["version"].as_str().map(str::to_string)).unwrap_or_default()
}

/// pmCommandPath: the active Node, EnvKit's ticked folders, the inherited PATH.
fn command_path(node_dir: &Path, env_paths: &[String]) -> std::ffi::OsString {
    let dirs = std::iter::once(node_dir.to_path_buf()).chain(env_paths.iter().map(PathBuf::from)).chain(crate::base::user_path::dirs());
    std::env::join_paths(dirs).unwrap_or_default()
}


/// runCapture: trimmed stdout, '' on any failure.
fn capture(bin: &Path, args: &[&std::ffi::OsStr], path: &std::ffi::OsStr) -> String {
    let mut cmd = crate::base::process::std_command(bin);
    cmd.args(args).env("PATH", path).stdin(std::process::Stdio::null());
    match cmd.output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => String::new(),
    }
}

/// packageManagersStatus.
pub fn status(node_dir: Option<&Path>, env_paths: &[String], node_entry: Option<&str>, bun_binary: Option<&Path>) -> Value {
    let node = node_dir.map(|d| d.join(crate::os::env_path::exe_name("node")));
    let has_node = node.as_ref().is_some_and(|n| n.exists());
    let path = match (has_node, node_dir) {
        (true, Some(d)) => command_path(d, env_paths),
        _ => crate::base::user_path::path(),
    };
    let npm_cli = if has_node { node_dir.and_then(resolve_npm_cli) } else { None };
    let (node_version, prefix) = match (&node, has_node) {
        (Some(n), true) => (
            capture(n, &["--version".as_ref()], &path),
            npm_cli.as_ref().map(|c| capture(n, &[c.as_os_str(), "prefix".as_ref(), "--global".as_ref()], &path)).unwrap_or_default(),
        ),
        _ => (String::new(), String::new()),
    };
    let mut tools = vec![json!({
        "id": "npm", "available": npm_cli.is_some(), "version": npm_cli.as_deref().map(npm_version).unwrap_or_default(),
        "source": if npm_cli.is_some() { json!("node") } else { Value::Null }, "path": npm_cli.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
    })];
    let mut global_bin = String::new();
    for pm in MANAGED {
        let in_prefix = (!prefix.is_empty()).then(|| entry_in(pm, &global_modules_dir(Path::new(&prefix)))).flatten();
        let entry = in_prefix.clone().or_else(|| if has_node { node_dir.and_then(|d| global_pm_entry(pm, d)) } else { None });
        if let Some(e) = entry {
            if global_bin.is_empty() {
                global_bin = if in_prefix.is_some() { global_bin_dir(Path::new(&prefix)).to_string_lossy().into_owned() } else { node_dir.map(|d| d.to_string_lossy().into_owned()).unwrap_or_default() };
            }
            tools.push(json!({ "id": pm, "available": true, "version": global_pm_version(&e), "source": "global", "path": e }));
            continue;
        }
        if let Some(s) = resolve_standalone_pm(pm) {
            let v = parse_version(&capture(&s, &["--version".as_ref()], &path));
            tools.push(json!({ "id": pm, "available": true, "version": v, "source": "standalone", "path": s }));
            continue;
        }
        tools.push(json!({ "id": pm, "available": false, "version": "", "source": null, "path": "" }));
    }
    let bun = bun_binary.filter(|b| b.exists()).map(Path::to_path_buf).or_else(resolve_bun);
    tools.push(match bun {
        Some(b) => json!({ "id": "bun", "available": true, "version": parse_version(&capture(&b, &["--version".as_ref()], &path)), "source": "runtime", "path": b }),
        None => json!({ "id": "bun", "available": false, "version": "", "source": null, "path": "" }),
    });
    let nv = parse_version(&node_version);
    json!({
        "nodeDir": if has_node { node_dir.map(|d| json!(d)).unwrap_or(Value::Null) } else { Value::Null },
        "nodeVersion": if nv.is_empty() { Value::Null } else { json!(nv) },
        "globalPrefix": if prefix.is_empty() { Value::Null } else { json!(prefix) },
        "corepack": has_node && node_dir.and_then(resolve_corepack_js).is_some(),
        "tools": tools,
        "pmPath": if global_bin.is_empty() { Value::Null } else { path_state(&global_bin, env_paths, node_entry) },
    })
}

/// The files npm couldn't replace are the installed `pm`'s: Windows refuses that while a program
/// uses one of them.
const IN_USE_HINT: &str = "usually because a program still uses it. Close the terminals, editors and dev servers that run it, then try again.";

/// Why npm failed, from its output: the last lines, plus npm's own log when they hold no error.
/// npm can end with only "A complete log of this run can be found in: <file>",
/// and the error is then in that file.
fn failure(pm: &str, code: i32, output: &str, read: impl Fn(&str) -> Option<String>) -> String {
    const LOG: &str = "A complete log of this run can be found in: ";
    let lines: Vec<&str> = output.trim().lines().collect();
    let mut out = lines[lines.len().saturating_sub(12)..].join("\n");
    if out.is_empty() {
        return format!("npm exited with code {code}");
    }
    let is_error = |l: &str| (l.starts_with("npm error ") || l.starts_with("npm ERR! ")) && !l.contains(LOG.trim_end());
    if !lines.iter().any(|l| is_error(l)) {
        let log = lines.iter().rev().find_map(|l| l.split_once(LOG)).and_then(|(_, p)| read(p.trim()));
        // `123 error code EPERM`, `120 verbose stack Error: EPERM: …`.
        let why: Vec<String> = log
            .iter()
            .flat_map(|t| t.lines())
            .filter_map(|l| l.split_once(' ').filter(|(n, _)| n.parse::<u32>().is_ok()).map(|(_, rest)| rest))
            .filter_map(|l| l.strip_prefix("error ").or_else(|| l.strip_prefix("verbose stack ")))
            .filter(|l| !l.contains(LOG.trim_end()) && !l.trim_start().starts_with("at ") && !l.trim().is_empty())
            .take(8)
            .map(str::to_string)
            .collect();
        if !why.is_empty() {
            out.push_str(&format!("\nFrom npm's log:\n{}", why.join("\n")));
        }
    }
    let locked = |l: &str| ["EPERM", "EBUSY"].iter().any(|c| l.contains(c)) && l.replace('\\', "/").replace("//", "/").contains(&format!("node_modules/{pm}"));
    if out.lines().chain(lines.iter().copied()).any(locked) || lines.contains(&"npm error code EBUSY") {
        out.push_str(&format!("\nnpm couldn't replace the installed {pm}, {IN_USE_HINT}"));
    }
    out
}

async fn run_npm(node: &Path, args: &[String], path: &std::ffi::OsStr, rec: &crate::base::progress::Recorder) -> (i32, String) {
    let mut cmd = crate::base::process::command(node);
    cmd.args(args).env("PATH", path).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    crate::base::process::own_group(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (1, e.to_string()),
    };
    let output = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let pump = |r: Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>| {
        let (rec, output) = (rec.clone(), output.clone());
        async move {
            let Some(r) = r else { return };
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                {
                    let mut o = output.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    o.push_str(&l);
                    o.push('\n');
                }
                if !l.trim().is_empty() {
                    rec.say(l.trim(), None);
                }
            }
        }
    };
    let out = child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
    let err = child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>);
    tokio::join!(pump(out), pump(err));
    let code = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(1);
    let text = output.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    (code, text)
}

impl Engine {
    /// The Node the panel manages: the one a command outside any project runs on.
    fn active_node_dir(&self) -> Option<PathBuf> {
        let projects = self.project_roots().0;
        crate::sites::node_pin::site_dir(&self.data, &projects)
    }

    fn env_paths_and_node_entry(&self) -> (Vec<String>, Option<String>) {
        let candidates = self.env_candidates();
        let node = candidates.iter().find(|c| c.id == "nodejs:bin").map(|c| c.path.clone());
        (crate::os::env_path::collect(&self.config.get().general, &candidates), node)
    }

    /// packageManagers.
    pub async fn node_pm_status(self: &std::sync::Arc<Self>) -> Value {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let (paths, node) = me.env_paths_and_node_entry();
            let bun = me.raw_binary("bun");
            status(me.active_node_dir().as_deref(), &paths, node.as_deref(), (!bun.is_empty()).then(|| PathBuf::from(bun)).as_deref())
        })
        .await
        .unwrap_or(Value::Null)
    }

    /// addNodeToPath: tick Node.js in Environment Path (the global pnpm/yarn live in its folder).
    pub async fn node_pm_add_to_path(self: &std::sync::Arc<Self>) -> Result<Value, String> {
        let mut selected: Vec<String> = self.config.get().general.get("path_env_selected").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        if !selected.iter().any(|s| s == "nodejs:bin") {
            selected.push("nodejs:bin".into());
        }
        self.env_tick(selected).await?;
        Ok(self.node_pm_status().await)
    }

    /// installPackageManager: `<node> <npm-cli.js> install --global <pm>@latest`, once more with
    /// `--force` when a leftover corepack shim blocks the bin link. Each line is a progress line.
    pub async fn node_pm_install(self: &std::sync::Arc<Self>, pm: &str) -> Result<Value, String> {
        if !MANAGED.contains(&pm) {
            return Err(format!("Unsupported package manager: {pm}"));
        }
        let me = self.clone();
        let (dir, paths) = tokio::task::spawn_blocking(move || (me.active_node_dir(), me.env_paths_and_node_entry().0)).await.map_err(|e| e.to_string())?;
        let node = dir.as_ref().map(|d| d.join(crate::os::env_path::exe_name("node")));
        let (Some(dir), Some(node)) = (dir, node.filter(|n| n.exists())) else {
            return Err("No Node.js runtime found. Install one in Services → Node.js first.".into());
        };
        let npm_cli = {
            let (d, n, data) = (dir.clone(), node.clone(), self.data.clone());
            tokio::task::spawn_blocking(move || {
                let mut reported = None;
                resolve_npm_cli_for(&d, &n, || {
                    reported = node_exec_path(&n);
                    reported.clone()
                })
                .ok_or_else(|| npm_missing(&n, crate::sites::node_pin::envkit_versions(&data).iter().any(|(_, x)| *x == d), reported.as_deref()))
            })
            .await
            .map_err(|e| e.to_string())??
        };
        let path = command_path(&dir, &paths);
        let rec = crate::base::progress::Recorder::default();
        let argv = |force: bool| std::iter::once(npm_cli.to_string_lossy().into_owned()).chain(install_args(pm, force)).collect::<Vec<_>>();
        let (mut code, mut output) = run_npm(&node, &argv(false), &path, &rec).await;
        if code != 0 && is_bin_collision(&output) {
            rec.say("Replacing an existing shim (--force)…", None);
            (code, output) = run_npm(&node, &argv(true), &path, &rec).await;
        }
        if code != 0 {
            return Err(failure(pm, code, &output, |p| std::fs::read_to_string(p).ok()));
        }
        Ok(json!({ "output": output.trim(), "progress": rec.lines() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npm_found_behind_a_node_launcher() {
        // "Error occurred in handler for 'envkit:node:pmInstall': Error: npm was not found next to C:\ServBay\bin\node.exe."
        let root = std::env::temp_dir().join(format!("ek-npm-shim-{}", std::process::id()));
        let (shim, real) = (root.join("bin"), root.join("packages").join("node"));
        let cli = real.join("node_modules").join("npm").join("bin").join("npm-cli.js");
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&shim).unwrap();
        std::fs::write(&cli, "").unwrap();
        let node = shim.join(crate::os::env_path::exe_name("node"));
        std::fs::write(&node, "").unwrap();
        assert_eq!(resolve_npm_cli(&shim), None);
        let found = resolve_npm_cli_for(&shim, &node, || Some(real.join(crate::os::env_path::exe_name("node"))));
        assert_eq!(found.as_deref().and_then(|p| std::fs::canonicalize(p).ok()), std::fs::canonicalize(&cli).ok());
        assert_eq!(resolve_npm_cli_for(&shim, &node, || None), None, "no npm anywhere: still the clear error");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_node_without_npm_says_what_to_do() {
        // A real message, up to the full stop.
        let was = r"npm was not found next to D:\tools\node\bin\node.exe.";
        let node = Path::new(r"D:\tools\node\bin\node.exe");
        let next = "EnvKit didn't install this Node.js. Install one in Services → Node.js, then retry.";
        assert_eq!(npm_missing(node, false, Some(node)), format!("{was} {next}"));
        assert_eq!(npm_missing(node, false, None), format!("{was} It didn't say where it runs from. {next}"));
        assert_eq!(npm_missing(node, false, Some(Path::new(r"D:\n\node.exe"))), format!(r"{was} It runs D:\n\node.exe, which has no npm either. {next}"));
        // EnvKit's own Node, its npm gone.
        let own = npm_missing(Path::new(r"C:\ProgramData\envkit\services\nodejs\26.4.0\node.exe"), true, None);
        assert_eq!(own, r"npm was not found next to C:\ProgramData\envkit\services\nodejs\26.4.0\node.exe. Its npm files are missing: uninstall this version in Services → Node.js, install it again, then retry.");
    }

    #[test]
    fn a_failed_npm_says_why() {
        // A real message, its output verbatim: no error in it, only the log's path.
        let out = "npm warn cleanup Failed to remove some directories [\nnpm warn cleanup   [\nnpm warn cleanup     'C:\\\\Users\\\\u\\\\AppData\\\\Roaming\\\\npm\\\\node_modules\\\\pnpm',\nnpm warn cleanup     [Error: EPERM: operation not permitted, rmdir 'C:\\Users\\u\\AppData\\Roaming\\npm\\node_modules\\pnpm\\dist\\node_modules\\node-gyp\\gyp'] {\nnpm warn cleanup       code: 'EPERM',\nnpm warn cleanup     }\nnpm warn cleanup   ]\nnpm warn cleanup ]\nnpm error A complete log of this run can be found in: C:\\Users\\u\\npm-cache\\_logs\\x-debug-0.log\n";
        let log = "0 verbose cli node npm-cli.js\n41 verbose stack Error: EPERM: operation not permitted, unlink 'x'\n41 verbose stack     at async Object.unlink\n42 error code EPERM\n43 error A complete log of this run can be found in: x\n";
        let e = failure("pnpm", 1, out, |p| p.ends_with("x-debug-0.log").then(|| log.to_string()));
        assert!(e.contains("From npm's log:\nError: EPERM: operation not permitted, unlink 'x'\ncode EPERM\n"), "{e}");
        assert!(e.ends_with(IN_USE_HINT), "{e}");
        // The error is in the output: the log is not read, and nothing is said about a program.
        let e = failure("pnpm", 1, "npm error code E404\nnpm error A complete log of this run can be found in: x.log\n", |_| panic!("not read"));
        assert_eq!(e, "npm error code E404\nnpm error A complete log of this run can be found in: x.log");
        assert_eq!(failure("yarn", 7, "", |_| None), "npm exited with code 7");
        assert!(failure("pnpm", 1, "npm error code EBUSY\nnpm error syscall rename\nnpm error path C:\\n\\node_modules\\pnpm", |_| None).ends_with(IN_USE_HINT));
    }

    #[test]
    fn npm_helpers_follow_electron() {
        assert_eq!(install_args("pnpm", true), vec!["install", "--global", "pnpm@latest", "--no-fund", "--no-audit", "--force"]);
        assert!(is_bin_collision("npm error code EEXIST"));
        assert!(is_bin_collision("npm ERR! File exists: /x/pnpm"));
        assert!(!is_bin_collision("added 1 package"));
        assert_eq!(parse_version("pnpm 10.2.1-rc.1\n"), "10.2.1-rc.1");
        assert_eq!(parse_version("nope"), "");
        let d = tempfile::tempdir().unwrap();
        let s = d.path().to_string_lossy().into_owned();
        assert_eq!(path_state(&s, std::slice::from_ref(&s), Some(&s)), json!({ "dir": s, "onPath": true, "addable": true }));
        assert_eq!(path_state(&s, &[], None)["onPath"], false);
    }
}
