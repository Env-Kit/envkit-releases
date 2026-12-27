//! Running a coding agent the user already has (Claude Code, Codex or OpenCode) headless in a
//! sandbox worktree, streaming its tool calls as activity (Electron's ai-ops/agent/runner.ts and
//! ai-ops/proc.ts). The agent only gets the worktree: EnvKit scans, verifies and merges.
//!
//! Test seam: `ENVKIT_AGENT_PATH` (folders, the OS path separator) is then the ONLY place agent
//! CLIs, `npm` and AI client programs are looked up; the usual install folders and absolute
//! system locations (/opt/homebrew/bin, /Applications, OpenChamber) are skipped, so a run on a
//! machine with real agents installed only ever starts the fake one.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::watch;

use super::parse;
use crate::base::paths::home_dir;

pub const AGENT_IDS: [&str; 3] = ["claudeCode", "codex", "opencode"];

pub fn is_agent_id(v: &str) -> bool {
    AGENT_IDS.contains(&v)
}

pub fn agent_name(id: &str) -> &'static str {
    match id {
        "claudeCode" => "Claude Code",
        "codex" => "Codex",
        _ => "OpenCode",
    }
}

fn bin_of(id: &str) -> &'static str {
    match id {
        "claudeCode" => "claude",
        "codex" => "codex",
        _ => "opencode",
    }
}

const DELIM: char = if cfg!(windows) { ';' } else { ':' };

/// The seam's folders, when set.
pub fn seam_dirs() -> Option<Vec<PathBuf>> {
    let v = std::env::var_os("ENVKIT_AGENT_PATH").filter(|v| !v.is_empty())?;
    Some(std::env::split_paths(&v).collect())
}

/// Extra folders a GUI-launched app's PATH usually lacks (commonBinDirs).
pub fn common_bin_dirs(windows: bool, home: &Path, env: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let h = home.to_string_lossy().to_string();
    if windows {
        let j = |parts: &[&str]| parts.join("\\");
        let app_data = env("APPDATA").unwrap_or_else(|| j(&[&h, "AppData", "Roaming"]));
        let local = env("LOCALAPPDATA").unwrap_or_else(|| j(&[&h, "AppData", "Local"]));
        let program_data = env("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into());
        return vec![
            j(&[&h, ".local", "bin"]),
            j(&[&app_data, "npm"]),
            j(&[&local, "Programs", "codex"]),
            j(&[&h, ".opencode", "bin"]),
            j(&[&env("SCOOP").unwrap_or_else(|| j(&[&h, "scoop"])), "shims"]),
            j(&[&env("ChocolateyInstall").unwrap_or_else(|| j(&[&program_data, "chocolatey"])), "bin"]),
            j(&[&local, "mise", "shims"]),
        ];
    }
    let j = |rel: &str| format!("{h}/{rel}");
    vec![j(".local/bin"), j(".claude/local"), j(".opencode/bin"), j(".npm-global/bin"), j(".bun/bin"), j(".volta/bin"), "/opt/homebrew/bin".into(), "/usr/local/bin".into(), "/usr/bin".into()]
}

fn dedup_join(parts: Vec<String>) -> String {
    let mut seen = std::collections::HashSet::new();
    parts.into_iter().filter(|p| !p.is_empty() && seen.insert(p.clone())).collect::<Vec<_>>().join(&DELIM.to_string())
}

/// PATH with the common user bin folders appended (agentPath): the child's PATH, and (without
/// the seam) where agents are looked for. With the seam its folders come first.
pub fn agent_path(extra: &[String]) -> String {
    let mut parts: Vec<String> = seam_dirs().unwrap_or_default().iter().map(|d| d.to_string_lossy().to_string()).collect();
    parts.extend(std::env::var("PATH").unwrap_or_default().split(DELIM).map(str::to_string));
    parts.extend(extra.iter().cloned());
    if seam_dirs().is_none() {
        parts.extend(common_bin_dirs(cfg!(windows), &home_dir(), &|k| std::env::var(k).ok()));
    }
    dedup_join(parts)
}

/// Where binaries are looked up: the seam alone when set, else [`agent_path`].
pub fn search_path(extra: &[String]) -> String {
    match seam_dirs() {
        Some(dirs) => dedup_join(dirs.iter().map(|d| d.to_string_lossy().to_string()).collect()),
        None => agent_path(extra),
    }
}

/// findOnPath: the first `<dir>/<bin>` (Windows: `.exe`, `.cmd`, `.bat`, bare) that is a file.
pub fn find_on_path(bin: &str, search: &str) -> Option<PathBuf> {
    find_on_path_where(bin, search, |_| true)
}

/// A folder whose program isn't `ok` is passed over whole: npm puts a shell script without an
/// extension beside its `.cmd`, which is just as dead, and Windows can't start it at all.
fn find_on_path_where(bin: &str, search: &str, ok: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    let in_dir = |dir: &str| exts.iter().map(|ext| Path::new(dir).join(format!("{bin}{ext}"))).find(|p| p.is_file());
    search.split(DELIM).filter(|d| !d.is_empty()).filter_map(in_dir).find(|p| ok(p))
}

/// The OpenCode CLI the OpenChamber desktop app ships (never with the seam set).
pub fn open_chamber_paths() -> Vec<PathBuf> {
    if seam_dirs().is_some() {
        return vec![];
    }
    let home = home_dir();
    if cfg!(windows) {
        let local = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| home.join("AppData").join("Local"));
        let pf = std::env::var("ProgramFiles").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("C:\\Program Files"));
        return [local.join("Programs").join("OpenChamber"), pf.join("OpenChamber")].iter().map(|r| r.join("resources").join("opencode-cli").join("opencode.exe")).collect();
    }
    if cfg!(target_os = "macos") {
        return [PathBuf::from("/Applications"), home.join("Applications")].iter().map(|a| a.join("OpenChamber.app/Contents/Resources/opencode-cli/opencode")).collect();
    }
    vec![]
}

/// npm's Windows `opencode.cmd` only forwards to the package's native exe; run that directly.
fn npm_shim_target(shim: &Path) -> Option<PathBuf> {
    if !cfg!(windows) || !shim.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd")) {
        return None;
    }
    let dir = shim.parent()?;
    [dir.join("node_modules").join("opencode-ai"), dir.join("node_modules").join("@opencode").join("cli")].into_iter().map(|p| p.join("bin").join("opencode.exe")).find(|p| p.is_file())
}

/// A `.cmd` shim (npm, pnpm) whose program is gone: a half-finished or partly removed install.
/// cmd.exe answers for it with only "The system cannot find the path specified."
pub fn broken_shim(shim: &Path) -> bool {
    if !shim.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat")) || std::fs::metadata(shim).map_or(true, |m| m.len() > 16 * 1024) {
        return false;
    }
    let (Some(dir), Ok(text)) = (shim.parent(), std::fs::read_to_string(shim)) else { return false };
    // `"%dp0%\node_modules\…"` (npm) and `"%~dp0\..\…"` (pnpm); node.exe beside the shim is optional.
    let Ok(target) = regex::Regex::new(r#""%(?:dp0%|~dp0)\\?([^"%]+)""#) else { return false };
    let gone = target.captures_iter(&text).any(|c| {
        let rel = c[1].replace('\\', "/");
        // cmd.exe finds `bin/tool.exe` for a target written as `bin/tool`.
        !rel.to_ascii_lowercase().ends_with("node.exe") && !dir.join(&rel).exists() && !["exe", "cmd", "bat"].iter().any(|x| dir.join(format!("{rel}.{x}")).is_file())
    });
    gone
}

/// What to tell the user instead of running a [`broken_shim`].
pub fn broken_install(id: &str, bin: &Path) -> Option<String> {
    let name = agent_name(id);
    broken_shim(bin).then(|| format!("{name}'s install is broken: {} points at a file that no longer exists. Reinstall {name}, or pick another agent in AI → Connect.", bin.display()))
}

/// findAgentBin: PATH and the usual install folders, then (OpenCode) OpenChamber's copy. A
/// [`broken_shim`] is passed over, and returned only when there is nothing else to run.
pub fn find_agent_bin(id: &str, search: &str) -> Option<(PathBuf, Option<&'static str>)> {
    let names: &[&str] = if id == "opencode" { &["opencode", "opencode2"] } else { &[bin_of(id)] };
    let run = |p: PathBuf| if id == "opencode" { npm_shim_target(&p).unwrap_or(p) } else { p };
    if let Some(p) = names.iter().find_map(|n| find_on_path_where(n, search, |p| !broken_shim(p))) {
        return Some((run(p), None));
    }
    if id == "opencode" {
        if let Some(b) = open_chamber_paths().into_iter().find(|p| p.is_file()) {
            return Some((b, Some("openchamber")));
        }
    }
    names.iter().find_map(|n| find_on_path(n, search)).map(|p| (run(p), None))
}

/// Claude Code's model aliases.
pub fn claude_models() -> Value {
    json!([
        { "id": "opus", "label": "Opus", "description": "Most capable" },
        { "id": "sonnet", "label": "Sonnet", "description": "Balanced speed and quality" },
        { "id": "fable", "label": "Fable", "description": "Fastest" },
    ])
}

/// Codex's own model list, from the cache the CLI keeps (~/.codex/models_cache.json).
pub fn codex_models(home: &Path) -> Value {
    let dir = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex"));
    let Ok(raw) = std::fs::read_to_string(dir.join("models_cache.json")) else { return json!([]) };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else { return json!([]) };
    let mut models: Vec<&Value> = v["models"].as_array().into_iter().flatten().filter(|m| m["slug"].as_str().is_some_and(|s| !s.is_empty()) && m["visibility"] != "hide").collect();
    models.sort_by_key(|m| m["priority"].as_f64().map(|p| (p * 1000.0) as i64).unwrap_or(99_000));
    Value::Array(
        models
            .into_iter()
            .map(|m| {
                let slug = m["slug"].as_str().unwrap_or("").to_string();
                let label = m["display_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(&slug).to_string();
                let mut o = json!({ "id": slug, "label": label });
                if let Some(d) = m["description"].as_str() {
                    o["description"] = json!(d);
                }
                o
            })
            .collect(),
    )
}

/// `--version` prints "1.19.3" or "opencode v2.1.1". OpenCode 2's previews are numbered 0.0.0
/// ("opencode2 v0.0.0-beta-17823"); only the name tells them from a 1.x dev build, which prints
/// the bare "0.0.0-dev-202611170722" and takes 1.x's flags.
pub fn parse_open_code_major(out: &str) -> Option<u32> {
    let preview = regex::Regex::new(r"(?m)^\s*opencode2?\s+v0\.0\.0-").ok()?;
    if preview.is_match(out) {
        return Some(2);
    }
    let re = regex::Regex::new(r"(?:^|\s|v)(\d+)\.\d+\.\d+").ok()?;
    re.captures(out).and_then(|c| c.get(1)).and_then(|m| m.as_str().parse().ok())
}

/// `opencode models` prints one `provider/model` per line.
pub fn parse_open_code_models(out: &str, max: usize) -> Value {
    let Ok(re) = regex::Regex::new(r"^[\w.@-]+/[\w.:/@+-]+$") else { return json!([]) };
    let mut seen = std::collections::HashSet::new();
    Value::Array(out.lines().map(str::trim).filter(|l| re.is_match(l)).filter(|l| seen.insert(l.to_string())).take(max).map(|id| json!({ "id": id, "label": id })).collect())
}

/// What a finished command gave back (proc.ts RunResult).
#[derive(Debug, Default)]
pub struct CmdResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub aborted: bool,
}

#[derive(Default)]
pub struct CmdOpts<'a> {
    pub cwd: Option<&'a Path>,
    pub env: Vec<(String, String)>,
    pub input: Option<String>,
    pub timeout: Option<Duration>,
    pub cancel: Option<watch::Receiver<bool>>,
    pub on_line: Option<&'a mut (dyn FnMut(&str) + Send)>,
    /// Bytes kept per stream (default 256 KB).
    pub max_bytes: Option<usize>,
    /// Windows: the arguments go to the program exactly as given (cmdShimLaunch).
    pub verbatim: bool,
}

fn keep_tail(buf: &mut String, add: &str, max: usize) {
    buf.push_str(add);
    if buf.len() > max {
        let mut cut = buf.len() - max;
        while !buf.is_char_boundary(cut) {
            cut += 1;
        }
        buf.drain(..cut);
    }
}

/// Kill a child and everything it started (its process group on unix, its tree on Windows).
pub fn stop_tree(pid: u32) {
    #[cfg(unix)]
    {
        use nix::sys::signal::{killpg, Signal};
        let _ = killpg(nix::unistd::Pid::from_raw(pid as i32), Signal::SIGKILL);
    }
    #[cfg(windows)]
    {
        let mut c = crate::base::process::std_command("taskkill");
        c.args(["/T", "/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null());
        let _ = c.status();
    }
}

/// runCommand: spawn in its own group, write `input` to stdin, stream stdout lines, keep the
/// tails, stop the whole tree on cancel or timeout.
pub async fn run_command(program: &Path, args: &[String], mut opts: CmdOpts<'_>) -> CmdResult {
    let max = opts.max_bytes.unwrap_or(256 * 1024);
    let mut cmd = crate::base::process::command(program);
    #[cfg(windows)]
    if opts.verbatim {
        for a in args {
            cmd.raw_arg(a);
        }
    } else {
        cmd.args(args);
    }
    #[cfg(not(windows))]
    {
        let _ = opts.verbatim;
        cmd.args(args);
    }
    crate::base::process::own_group(&mut cmd);
    if let Some(cwd) = opts.cwd {
        cmd.current_dir(cwd);
    }
    cmd.envs(opts.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    cmd.stdin(if opts.input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return CmdResult { code: Some(-1), stderr: e.to_string(), ..Default::default() },
    };
    let pid = child.id().unwrap_or(0);
    if let (Some(input), Some(mut stdin)) = (opts.input.take(), child.stdin.take()) {
        tokio::spawn(async move {
            let _ = stdin.write_all(input.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }
    let mut out = String::new();
    let stderr_task = child.stderr.take().map(|mut e| {
        tokio::spawn(async move {
            let mut buf = vec![];
            let _ = e.read_to_end(&mut buf).await;
            buf
        })
    });
    let mut lines = child.stdout.take().map(|s| BufReader::new(s).lines());
    let deadline = opts.timeout.map(|t| tokio::time::Instant::now() + t);
    let mut cancel = opts.cancel.take();
    let (mut timed_out, mut aborted) = (false, false);
    if cancel.as_ref().is_some_and(|c| *c.borrow()) {
        aborted = true;
        stop_tree(pid);
    }
    while let Some(reader) = lines.as_mut() {
        let sleep = async {
            match deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending().await,
            }
        };
        let cancelled = async {
            match cancel.as_mut() {
                Some(c) => {
                    while !*c.borrow() {
                        if c.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            line = reader.next_line() => match line {
                Ok(Some(l)) => {
                    keep_tail(&mut out, &l, max);
                    keep_tail(&mut out, "\n", max);
                    if let Some(f) = opts.on_line.as_mut() {
                        if !l.is_empty() {
                            f(l.trim_end_matches('\r'));
                        }
                    }
                }
                _ => break,
            },
            _ = sleep, if !timed_out && !aborted => { timed_out = true; stop_tree(pid); }
            _ = cancelled, if !aborted && !timed_out => { aborted = true; stop_tree(pid); }
        }
    }
    let status = child.wait().await.ok();
    let mut err = String::new();
    if let Some(t) = stderr_task {
        if let Ok(buf) = t.await {
            keep_tail(&mut err, &String::from_utf8_lossy(&buf), max);
        }
    }
    CmdResult { code: status.and_then(|s| s.code()), stdout: out, stderr: err, timed_out, aborted }
}

/// Tools Claude Code may use inside the worktree (no network, no git push).
pub const CLAUDE_TOOLS: [&str; 14] = [
    "Read",
    "Edit",
    "MultiEdit",
    "Write",
    "Glob",
    "Grep",
    "Bash(php:*)",
    "Bash(composer dump-autoload:*)",
    "Bash(ls:*)",
    "Bash(cat:*)",
    "Bash(git diff:*)",
    "Bash(git status:*)",
    "Bash(npm run build:*)",
    "Bash(node --check:*)",
];

pub const OPENCODE_AGENT: &str = "envkit-bot";

/// OpenCode's counterpart of CLAUDE_TOOLS, passed inline in `OPENCODE_CONFIG_CONTENT`.
pub fn open_code_config() -> Value {
    let mut bash = serde_json::Map::new();
    bash.insert("*".into(), json!("deny"));
    for c in ["php", "composer dump-autoload", "ls", "cat", "git diff", "git status", "npm run build", "node --check"] {
        bash.insert(c.into(), json!("allow"));
        bash.insert(format!("{c} *"), json!("allow"));
    }
    json!({
        "autoupdate": false,
        "agent": {
            OPENCODE_AGENT: {
                "mode": "primary",
                "description": "EnvKit bot: fixes one problem inside a disposable copy of the project.",
                "permission": {
                    "*": "deny",
                    "read": { "*": "allow", "*.env": "deny", "*.env.*": "deny", "*.env.example": "allow" },
                    "edit": "allow",
                    "glob": "allow",
                    "grep": "allow",
                    "list": "allow",
                    "lsp": "allow",
                    "todowrite": "allow",
                    "todoread": "allow",
                    "bash": Value::Object(bash),
                },
            },
        },
    })
}

/// How to start the agent for a bot task (agentLaunch, mode `bot`): the prompt goes on stdin,
/// the argv holds only fixed tokens plus a validated model and path.
pub fn agent_launch(agent: &str, model: Option<&str>, cwd: &Path, open_code_major: u32) -> (Vec<String>, Vec<(String, String)>) {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let model_args = |flag: &str| model.map(|m| vec![flag.to_string(), m.to_string()]).unwrap_or_default();
    match agent {
        "claudeCode" => {
            let mut a = s(&["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "acceptEdits", "--strict-mcp-config", "--allowedTools"]);
            a.extend(s(&CLAUDE_TOOLS));
            a.extend(model_args("--model"));
            (a, vec![])
        }
        "opencode" => {
            let mut a = s(&["run", "--format", "json", "--agent", OPENCODE_AGENT]);
            a.extend(if open_code_major >= 2 { s(&["--standalone"]) } else { s(&["--print-logs", "--log-level", "ERROR"]) });
            a.extend(model_args("--model"));
            (a, vec![("PWD".into(), cwd.to_string_lossy().to_string()), ("OPENCODE_CONFIG_CONTENT".into(), open_code_config().to_string())])
        }
        _ => {
            let mut a = s(&["exec", "--json", "--skip-git-repo-check", "--sandbox", "workspace-write", "-C"]);
            a.push(cwd.to_string_lossy().to_string());
            a.extend(model_args("-m"));
            a.push("-".into());
            (a, vec![])
        }
    }
}

/// cmdShimLaunch: an npm `.cmd` shim through cmd.exe, every token quoted, one outer pair for /s.
pub fn cmd_shim_launch(comspec: &str, bin: &Path, args: &[String]) -> (PathBuf, Vec<String>) {
    let line = std::iter::once(bin.to_string_lossy().to_string()).chain(args.iter().cloned()).map(|a| crate::base::process::cmd_word(&a)).collect::<Vec<_>>().join(" ");
    (PathBuf::from(comspec), vec!["/d".into(), "/s".into(), "/c".into(), format!("\"{line}\"")])
}

/// `bin` with `args`, a `.cmd` or `.bat` through cmd.exe. The last value is [`CmdOpts::verbatim`].
pub fn program_launch(bin: &Path, args: Vec<String>) -> (PathBuf, Vec<String>, bool) {
    let is_cmd = cfg!(windows) && bin.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    if !is_cmd {
        return (bin.to_path_buf(), args, false);
    }
    let (program, args) = cmd_shim_launch(&std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into()), bin, &args);
    (program, args, true)
}

/// The environment every agent run gets: this process's, PATH widened, CI and NO_COLOR set.
pub fn base_env(path: &str) -> Vec<(String, String)> {
    vec![("PATH".into(), path.to_string()), ("CI".into(), "1".into()), ("NO_COLOR".into(), "1".into())]
}

/// OpenCode 1 and 2 take different `run` flags; unknown output means 2.
pub async fn open_code_major(bin: &Path, env: &[(String, String)]) -> u32 {
    let r = run_command(bin, &["--version".to_string()], CmdOpts { env: env.to_vec(), timeout: Some(Duration::from_secs(15)), input: Some(String::new()), ..Default::default() }).await;
    parse_open_code_major(&format!("{}\n{}", r.stdout, r.stderr)).unwrap_or(2)
}

pub struct AgentResult {
    pub ok: bool,
    pub final_text: String,
    pub error: Option<String>,
}

/// runAgent: the agent on `prompt` in `cwd`, its activity streamed to `on_activity`.
pub async fn run_agent(agent: &str, model: Option<&str>, cwd: &Path, prompt: &str, extra_path: &[String], cancel: watch::Receiver<bool>, on_activity: &mut (dyn FnMut(&str, &str) + Send)) -> AgentResult {
    let Some((bin, _)) = find_agent_bin(agent, &search_path(extra_path)) else {
        return AgentResult { ok: false, final_text: String::new(), error: Some(format!("{} isn't installed. Install it, or pick another agent in AI → Connect.", agent_name(agent))) };
    };
    if let Some(why) = broken_install(agent, &bin) {
        return AgentResult { ok: false, final_text: String::new(), error: Some(why) };
    }
    let env = base_env(&agent_path(extra_path));
    let major = if agent == "opencode" { open_code_major(&bin, &env).await } else { 2 };
    let (args, extra_env) = agent_launch(agent, model, cwd, major);
    let (program, args, verbatim) = program_launch(&bin, args);
    let (mut final_text, mut error) = (String::new(), None::<String>);
    let mut on_line = |line: &str| {
        let ev = parse::parse_line(agent, line);
        for (verb, text) in &ev.activity {
            on_activity(verb, text);
        }
        if let Some(f) = ev.final_text {
            final_text = f;
        }
        if let Some(e) = ev.error {
            error = Some(e);
        }
    };
    let mut env_all = env;
    env_all.extend(extra_env);
    let res = run_command(
        &program,
        &args,
        CmdOpts { cwd: Some(cwd), env: env_all, input: Some(prompt.to_string()), timeout: Some(Duration::from_secs(30 * 60)), cancel: Some(cancel), on_line: Some(&mut on_line), verbatim, ..Default::default() },
    )
    .await;
    if res.aborted {
        return AgentResult { ok: false, final_text, error: Some("Cancelled.".into()) };
    }
    if res.timed_out {
        return AgentResult { ok: false, final_text, error: Some(format!("{} took too long and was stopped.", agent_name(agent))) };
    }
    if agent == "opencode" && error.as_deref().is_some_and(|e| e.to_lowercase().contains("unexpected server error")) {
        if let Some(cause) = parse::open_code_log_error(&res.stderr) {
            error = Some(parse::open_code_error(&cause, ""));
        }
    }
    if let Some(e) = error {
        return AgentResult { ok: false, final_text, error: Some(e) };
    }
    if res.code != Some(0) {
        let src = if res.stderr.is_empty() { &res.stdout } else { &res.stderr };
        let lines: Vec<&str> = src.trim().split('\n').collect();
        let tail = lines[lines.len().saturating_sub(2)..].join(" ");
        let code = res.code.map(|c| c.to_string()).unwrap_or_else(|| "null".into());
        return AgentResult { ok: false, final_text, error: Some(format!("{} exited with code {code}{}", agent_name(agent), if tail.is_empty() { String::new() } else { format!(": {tail}") })) };
    }
    AgentResult { ok: true, final_text, error: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_args_match_electron() {
        let (a, env) = agent_launch("claudeCode", Some("opus"), Path::new("/w"), 2);
        assert_eq!(&a[..8], &["-p", "--output-format", "stream-json", "--verbose", "--permission-mode", "acceptEdits", "--strict-mcp-config", "--allowedTools"]);
        assert_eq!(&a[a.len() - 2..], &["--model", "opus"]);
        assert!(env.is_empty());
        let (a, _) = agent_launch("codex", None, Path::new("/w"), 2);
        assert_eq!(a, vec!["exec", "--json", "--skip-git-repo-check", "--sandbox", "workspace-write", "-C", "/w", "-"]);
        let (a, env) = agent_launch("opencode", Some("a/b"), Path::new("/w"), 1);
        assert_eq!(a, vec!["run", "--format", "json", "--agent", "envkit-bot", "--print-logs", "--log-level", "ERROR", "--model", "a/b"]);
        assert_eq!(env[0], ("PWD".into(), "/w".into()));
        let cfg: Value = serde_json::from_str(&env[1].1).unwrap();
        assert_eq!(cfg["agent"]["envkit-bot"]["permission"]["bash"]["git diff *"], "allow");
        assert_eq!(agent_launch("opencode", None, Path::new("/w"), 2).0[5], "--standalone");
    }

    /// npm writes three files for a program: `opencode.cmd`, `opencode.ps1` and a shell script
    /// `opencode`. With the package gone, the shell script was taken for the agent.
    #[cfg(windows)]
    #[test]
    fn a_leftover_npm_shim_is_not_an_installed_agent() {
        const SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\"%dp0%\\node_modules\\opencode-ai\\bin\\opencode.exe\"   %*\r\n";
        let (npm, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let shim = npm.path().join("opencode.cmd");
        std::fs::write(&shim, SHIM).unwrap();
        std::fs::write(npm.path().join("opencode"), "#!/bin/sh\n").unwrap();
        let search = format!("{};{}", npm.path().display(), other.path().display());
        let run = std::process::Command::new(&shim).output().unwrap();
        assert_eq!(run.status.code(), Some(1), "the shim fails");
        // Nothing else to run: the `.cmd`, which broken_install then names.
        assert_eq!(find_agent_bin("opencode", &npm.path().display().to_string()).unwrap().0, shim);

        // A working copy further down PATH is used instead.
        let exe = other.path().join("opencode.exe");
        std::fs::write(&exe, "").unwrap();
        assert_eq!(find_agent_bin("opencode", &search).unwrap().0, exe);

        // With its package back, the shim counts again.
        let bin = npm.path().join("node_modules").join("opencode-ai").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("opencode.exe"), "").unwrap();
        assert_eq!(find_agent_bin("opencode", &search).unwrap().0, bin.join("opencode.exe"));

        // A script that isn't npm's is never judged.
        std::fs::write(&shim, "@echo off\r\n\"C:\\tools\\oc\\opencode.exe\" %*\r\n").unwrap();
        assert!(!broken_shim(&shim));
    }

    #[test]
    fn cmd_shim_quotes_every_token() {
        let (p, a) = cmd_shim_launch("cmd.exe", Path::new("C:\\Users\\Jane Doe\\npm\\codex.cmd"), &["exec".into(), "-".into()]);
        assert_eq!(p, PathBuf::from("cmd.exe"));
        assert_eq!(a, vec!["/d", "/s", "/c", "\"\"C:\\Users\\Jane Doe\\npm\\codex.cmd\" \"exec\" \"-\"\""]);
    }

    /// `Invalid value for flag --log-level: "ERROR". Expected: "all" | "trace"
    /// | "debug" | "info" | "warn" | "warning" | "error" | "fatal" | "none"`.
    #[test]
    fn open_code_2_preview_gets_the_2_flags() {
        let major = parse_open_code_major("opencode2 v0.0.0-beta-19271\n").unwrap();
        let bot = agent_launch("opencode", None, Path::new("/w"), major).0;
        let explain = crate::ai::ai_explain::answer_args("opencode", None, Path::new("/w"), None, major).0;
        let answer = crate::ai::ai_answer::answer_args("opencode", None, Path::new("/w"), None, major).0;
        for a in [bot, explain, answer] {
            assert!(a.iter().any(|x| x == "--standalone"), "{a:?}");
            assert!(!a.iter().any(|x| x == "--log-level" || x == "--print-logs"), "{a:?}");
        }
    }

    #[test]
    fn open_code_version_and_models() {
        assert_eq!(parse_open_code_major("1.19.3"), Some(1));
        assert_eq!(parse_open_code_major("opencode v2.1.1"), Some(2));
        assert_eq!(parse_open_code_major("??"), None);
        // Both as the real builds print them.
        assert_eq!(parse_open_code_major("0.0.0-dev-202611170722\n"), Some(0));
        assert_eq!(parse_open_code_major("opencode2 v0.0.0-beta-17823\n"), Some(2));
        assert_eq!(parse_open_code_models("anthropic/claude-x\nnoise line\nopencode/free:1\nanthropic/claude-x\n", 150), json!([{ "id": "anthropic/claude-x", "label": "anthropic/claude-x" }, { "id": "opencode/free:1", "label": "opencode/free:1" }]));
    }

    #[test]
    fn common_dirs_per_os() {
        let none = |_: &str| None;
        let w = common_bin_dirs(true, Path::new("C:\\Users\\a"), &none);
        assert_eq!(w[1], "C:\\Users\\a\\AppData\\Roaming\\npm");
        assert_eq!(w[5], "C:\\ProgramData\\chocolatey\\bin");
        let u = common_bin_dirs(false, Path::new("/home/a"), &none);
        assert_eq!(u[0], "/home/a/.local/bin");
        assert_eq!(u.last().map(String::as_str), Some("/usr/bin"));
    }

    // "OpenCode exited with code 1: The system cannot find the path
    // specified." An npm shim whose program is gone.
    #[cfg(windows)]
    #[test]
    fn a_broken_shim_is_skipped_and_named() {
        let d = tempfile::tempdir().unwrap();
        let (broken, good) = (d.path().join("broken"), d.path().join("good"));
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::create_dir_all(good.join("node_modules")).unwrap();
        let shim = "@ECHO off\r\nIF EXIST \"%~dp0\\node.exe\" (SET p=1)\r\n\"%dp0%\\node_modules\\cli.js\"   %*\r\n";
        std::fs::write(broken.join("opencode.cmd"), shim).unwrap();
        std::fs::write(good.join("opencode.cmd"), shim).unwrap();
        std::fs::write(good.join("node_modules/cli.js"), "").unwrap();
        let search = format!("{};{}", broken.display(), good.display());
        assert_eq!(find_agent_bin("opencode", &search).unwrap().0, good.join("opencode.cmd"));
        assert_eq!(broken_install("opencode", &good.join("opencode.cmd")), None);
        std::fs::write(good.join("native.cmd"), "\"%dp0%\\node_modules\\tool\" %*\r\n").unwrap();
        assert!(broken_shim(&good.join("native.cmd")));
        std::fs::write(good.join("node_modules/tool.exe"), "").unwrap();
        assert!(!broken_shim(&good.join("native.cmd")));
        let only = find_agent_bin("opencode", &broken.display().to_string()).unwrap().0;
        assert!(broken_install("opencode", &only).unwrap().starts_with("OpenCode's install is broken: "));
    }

    #[test]
    fn codex_model_cache() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".codex")).unwrap();
        std::fs::write(d.path().join(".codex/models_cache.json"), r#"{"models":[{"slug":"b","priority":2},{"slug":"a","display_name":"A","description":"x","priority":1},{"slug":"h","visibility":"hide"}]}"#).unwrap();
        if std::env::var_os("CODEX_HOME").is_none() {
            assert_eq!(codex_models(d.path()), json!([{ "id": "a", "label": "A", "description": "x" }, { "id": "b", "label": "b" }]));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_command_streams_and_cancels() {
        let (tx, rx) = watch::channel(false);
        let mut got = vec![];
        let mut on = |l: &str| got.push(l.to_string());
        let r = run_command(Path::new("/bin/sh"), &["-c".into(), "read x; echo got:$x; echo err >&2".into()], CmdOpts { input: Some("hi\n".into()), on_line: Some(&mut on), ..Default::default() }).await;
        assert_eq!((r.code, r.stderr.trim()), (Some(0), "err"));
        assert_eq!(got, vec!["got:hi"]);
        let t = tokio::spawn(async move { run_command(Path::new("/bin/sh"), &["-c".into(), "sleep 30 & sleep 30".into()], CmdOpts { cancel: Some(rx), ..Default::default() }).await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        tx.send(true).unwrap();
        let r = tokio::time::timeout(Duration::from_secs(10), t).await.unwrap().unwrap();
        assert!(r.aborted);
    }
}
