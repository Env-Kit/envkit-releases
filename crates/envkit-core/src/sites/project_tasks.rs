//! Tasks and hooks of a project's envkit.json (#144): parsing, validation and the runner, shared by
//! `envkit task` (the CLI) and the `run_project_task` tool (src/engine/project-tasks.ts, and the
//! tasks/hooks part of shared/project-config.ts).
//!
//! Safety model, as in Electron: a cloned repo's envkit.json is untrusted input. Nothing runs
//! unasked: the commands are printed first and confirmed (`--yes` skips the question; with no
//! terminal to ask on the command refuses), they run one at a time with stdin closed, and the
//! first command that fails (or times out, or is cancelled) stops the task. The caller decides what
//! cancels: Ctrl+C in the CLI, the operation's cancel in the daemon.
//!
//! Only `schema`, `tasks` and `hooks` of the file are checked here (the other sections belong to
//! `apply_project_config`: the full validator is `project_spec`, which reuses this one for them).

use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value};

pub const CONFIG_FILE: &str = "envkit.json";
pub const LOCAL_FILE: &str = "envkit.local.json";
/// The newest schema this build reads, and the one `tasks` and `hooks` arrived with.
const SCHEMA: i64 = 4;
const TASKS_SCHEMA: i64 = 3;
pub const DEFAULT_TIMEOUT: u64 = 600;
const MAX_COMMAND: usize = 1000;
const MAX_TASKS: usize = 30;
const MAX_TASK_COMMANDS: usize = 20;
const MAX_TASK_DESCRIPTION: usize = 200;
const MAX_TASK_TIMEOUT: i64 = 86_400;
const TOP_KEYS: [&str; 16] = ["$schema", "schema", "name", "php", "node", "web_server", "domain", "aliases", "services", "databases", "scheduler", "queue_workers", "processes", "tasks", "hooks", "logs"];
const TASK_KEYS: [&str; 4] = ["description", "commands", "cwd", "timeout"];
const HOOKS: [&str; 1] = ["post-setup"];
const UNSUPPORTED_HOOKS: [&str; 6] = ["pre-start", "post-start", "pre-setup", "post-database-import", "post-import-db", "post-apply"];

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub name: String,
    pub description: Option<String>,
    pub commands: Vec<String>,
    pub cwd: Option<String>,
    pub timeout: Option<u64>,
}

/// A task as `envkit task` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskInfo {
    pub name: String,
    pub description: Option<String>,
    pub commands: Vec<String>,
    pub cwd: Option<String>,
    pub timeout: u64,
    pub hooks: Vec<String>,
    /// Defined (or replaced) by envkit.local.json: the plan's `origin: "local"`.
    pub local: bool,
}

impl TaskInfo {
    /// The plan's ProjectConfigTaskInfo.
    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("name".into(), Value::from(self.name.clone()));
        if let Some(d) = &self.description {
            o.insert("description".into(), Value::from(d.clone()));
        }
        o.insert("commands".into(), Value::from(self.commands.clone()));
        if let Some(c) = &self.cwd {
            o.insert("cwd".into(), Value::from(c.clone()));
        }
        o.insert("timeout".into(), Value::from(self.timeout));
        o.insert("hooks".into(), Value::from(self.hooks.clone()));
        if self.local {
            o.insert("origin".into(), Value::from("local"));
        }
        Value::Object(o)
    }
}

/// A task by name, or the error naming the ones that exist (findProjectTask).
pub fn find_task<'a>(tasks: &'a [TaskInfo], name: &str) -> Result<&'a TaskInfo, String> {
    tasks.iter().find(|t| t.name == name).ok_or_else(|| {
        if tasks.is_empty() {
            "envkit.json defines no tasks (add a \"tasks\" section, schema 3)".to_string()
        } else {
            format!("envkit.json has no task named \"{name}\" (tasks: {})", tasks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", "))
        }
    })
}

/// Refuses a run whose commands differ from the ones the user was shown (assertTaskUnchanged);
/// `None` (the CLI, which prints them right before running) has nothing to compare.
pub fn assert_unchanged(task: &TaskInfo, expected: Option<&[String]>) -> Result<(), String> {
    match expected {
        Some(e) if e != task.commands.as_slice() => Err(format!("The \"{}\" task in envkit.json changed since its commands were shown. Review the new commands and run it again.", task.name)),
        _ => Ok(()),
    }
}

/// How much combined output a run keeps for its result (the live stream is not capped).
pub const OUTPUT_CAP: usize = 64 * 1024;

/// The last `cap` bytes of a text (cut on a character boundary).
pub fn tail_of(text: &str, cap: usize) -> &str {
    if text.len() <= cap {
        return text;
    }
    let mut start = text.len() - cap;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// A bounded tail buffer for a run's `output` (OutputTail).
#[derive(Default)]
pub struct OutputTail(String);

impl OutputTail {
    pub fn push(&mut self, chunk: &str) {
        self.0.push_str(chunk);
        if self.0.len() > 2 * OUTPUT_CAP {
            self.0 = tail_of(&self.0, OUTPUT_CAP).to_string();
        }
    }

    pub fn text(&self) -> &str {
        tail_of(&self.0, OUTPUT_CAP)
    }
}

#[derive(Default)]
struct Config {
    tasks: Option<Vec<Task>>,
    hooks: Option<Vec<(String, Vec<String>)>>,
}

pub(crate) fn describe(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Array(_) => "an array".into(),
        Value::String(s) => Value::String(s.clone()).to_string(),
        Value::Object(_) => "an object".into(),
        other => other.to_string(),
    }
}

fn task_name_ok(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty() && b.len() <= 40 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_' || *c == b'-')
}

pub(crate) fn as_integer(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9e15).map(|f| f as i64))
}

/// Collects `path: message` errors while a validator walks the document (shared with the full
/// envkit.json validator in `project_spec`).
#[derive(Default)]
pub(crate) struct Collector {
    pub(crate) errors: Vec<String>,
}

impl Collector {
    pub(crate) fn add(&mut self, path: &str, message: impl std::fmt::Display) {
        self.errors.push(format!("{path}: {message}"));
    }

    pub(crate) fn string(&mut self, v: &Value, path: &str, min: usize, max: Option<usize>) -> Option<String> {
        let Some(s) = v.as_str() else {
            self.add(path, format!("expected a string, got {}", describe(v)));
            return None;
        };
        let s = s.trim();
        if s.chars().count() < min {
            self.add(path, if min == 1 { "must not be empty".to_string() } else { format!("must be at least {min} characters") });
            return None;
        }
        if let Some(max) = max.filter(|m| s.chars().count() > *m) {
            self.add(path, format!("must be at most {max} characters"));
            return None;
        }
        Some(s.to_string())
    }

    pub(crate) fn object<'a>(&mut self, v: &'a Value, path: &str) -> Option<&'a Map<String, Value>> {
        let o = v.as_object();
        if o.is_none() {
            self.add(path, format!("expected an object, got {}", describe(v)));
        }
        o
    }

    pub(crate) fn unknown_keys(&mut self, o: &Map<String, Value>, allowed: &[&str], path: &str) {
        for k in o.keys().filter(|k| !allowed.contains(&k.as_str())) {
            self.add(&if path.is_empty() { k.clone() } else { format!("{path}.{k}") }, "unknown field");
        }
    }

    fn command(&mut self, v: &Value, path: &str) -> Option<String> {
        let c = self.string(v, path, 1, Some(MAX_COMMAND))?;
        if c.contains(['\r', '\n', '\0']) {
            self.add(path, "must not contain newlines (list each command separately)");
            return None;
        }
        Some(c)
    }

    fn commands(&mut self, raw: &Value, path: &str) -> Option<Vec<String>> {
        if raw.is_string() {
            return self.command(raw, path).map(|c| vec![c]);
        }
        let Some(list) = raw.as_array() else {
            self.add(path, format!("expected a command string or an array of them, got {}", describe(raw)));
            return None;
        };
        if list.is_empty() {
            self.add(path, "must list at least one command");
            return None;
        }
        if list.len() > MAX_TASK_COMMANDS {
            self.add(path, format!("at most {MAX_TASK_COMMANDS} commands"));
            return None;
        }
        let out: Vec<String> = list.iter().enumerate().filter_map(|(i, e)| self.command(e, &format!("{path}[{i}]"))).collect();
        (out.len() == list.len()).then_some(out)
    }

    /// A folder relative to the project root that stays inside it.
    pub(crate) fn relative_cwd(&mut self, v: &Value, path: &str) -> Option<String> {
        let s = self.string(v, path, 0, None)?;
        if s.is_empty() || s == "." || s == "./" {
            return None;
        }
        let norm = s.replace('\\', "/");
        let b = norm.as_bytes();
        if norm.starts_with('/') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') {
            self.add(path, "must be relative to the project root");
            return None;
        }
        let mut depth = 0i32;
        for part in norm.split('/') {
            if part.is_empty() || part == "." {
                continue;
            }
            depth += if part == ".." { -1 } else { 1 };
            if depth < 0 {
                self.add(path, "must stay inside the project root");
                return None;
            }
        }
        Some(norm)
    }

    pub(crate) fn tasks(&mut self, raw: &Value) -> Option<Vec<Task>> {
        let obj = self.object(raw, "tasks")?;
        if obj.len() > MAX_TASKS {
            self.add("tasks", format!("at most {MAX_TASKS} tasks"));
            return None;
        }
        let mut out = vec![];
        for (name, value) in obj {
            let path = format!("tasks.{name}");
            if !task_name_ok(name) {
                self.add(&path, format!("invalid task name {} — use lowercase letters, digits, - and _ (at most 40)", Value::String(name.clone())));
                continue;
            }
            let before = self.errors.len();
            let Some(o) = value.as_object() else {
                if let Some(commands) = self.commands(value, &path).filter(|_| self.errors.len() == before) {
                    out.push(Task { name: name.clone(), description: None, commands, cwd: None, timeout: None });
                }
                continue;
            };
            self.unknown_keys(o, &TASK_KEYS, &path);
            let mut task = Task { name: name.clone(), description: None, commands: vec![], cwd: None, timeout: None };
            match o.get("commands") {
                None => self.add(&format!("{path}.commands"), "required"),
                Some(c) => task.commands = self.commands(c, &format!("{path}.commands")).unwrap_or_default(),
            }
            if let Some(d) = o.get("description") {
                task.description = self.string(d, &format!("{path}.description"), 1, Some(MAX_TASK_DESCRIPTION));
            }
            if let Some(c) = o.get("cwd") {
                task.cwd = self.relative_cwd(c, &format!("{path}.cwd"));
            }
            if let Some(t) = o.get("timeout") {
                let p = format!("{path}.timeout");
                match as_integer(t) {
                    None => self.add(&p, format!("expected an integer, got {}", describe(t))),
                    Some(n) if !(1..=MAX_TASK_TIMEOUT).contains(&n) => self.add(&p, format!("must be between 1 and {MAX_TASK_TIMEOUT}")),
                    Some(n) => task.timeout = Some(n as u64),
                }
            }
            if self.errors.len() == before {
                out.push(task);
            }
        }
        Some(out)
    }

    pub(crate) fn hooks(&mut self, raw: &Value) -> Option<Vec<(String, Vec<String>)>> {
        let obj = self.object(raw, "hooks")?;
        let mut out = vec![];
        for (hook, value) in obj {
            let path = format!("hooks.{hook}");
            if !HOOKS.contains(&hook.as_str()) {
                let supported = HOOKS.iter().map(|h| format!("\"{h}\"")).collect::<Vec<_>>().join(" | ");
                self.add(
                    &path,
                    if UNSUPPORTED_HOOKS.contains(&hook.as_str()) { format!("not supported yet (supported: {supported}) — run the task by hand instead") } else { format!("unknown hook (supported: {supported})") },
                );
                continue;
            }
            let Some(list) = value.as_array() else {
                self.add(&path, format!("expected an array, got {}", describe(value)));
                continue;
            };
            let mut names: Vec<String> = vec![];
            for (i, e) in list.iter().enumerate() {
                let Some(name) = self.string(e, &format!("{path}[{i}]"), 1, None) else { continue };
                if !task_name_ok(&name) {
                    self.add(&format!("{path}[{i}]"), format!("invalid task name {}", Value::String(name)));
                } else if !names.contains(&name) {
                    names.push(name);
                }
            }
            out.push((hook.clone(), names));
        }
        Some(out)
    }
}

fn validate(value: &Value, local: bool) -> Result<Config, Vec<String>> {
    let file = if local { LOCAL_FILE } else { CONFIG_FILE };
    let Some(obj) = value.as_object() else { return Err(vec![format!("{file}: expected an object, got {}", describe(value))]) };
    let mut c = Collector::default();
    let schema = match obj.get("schema") {
        None => {
            if local {
                Some(SCHEMA)
            } else {
                c.add("schema", "required (use 1, or 2 when \"php\" lists extensions or ini)");
                None
            }
        }
        Some(v) => match as_integer(v) {
            None => {
                c.add("schema", format!("expected an integer, got {}", describe(v)));
                None
            }
            Some(n) if n < 1 => {
                c.add("schema", "must be 1 or more");
                None
            }
            Some(n) => Some(n),
        },
    };
    if let Some(n) = schema.filter(|n| *n > SCHEMA) {
        return Err(vec![format!("schema: this file needs a newer EnvKit (schema {n})")]);
    }
    c.unknown_keys(obj, &TOP_KEYS, "");
    let mut config = Config::default();
    for key in ["tasks", "hooks"] {
        let Some(v) = obj.get(key) else { continue };
        if schema.unwrap_or(1) < TASKS_SCHEMA {
            c.add(key, format!("needs \"schema\": {TASKS_SCHEMA}"));
            continue;
        }
        if key == "tasks" {
            config.tasks = c.tasks(v);
        } else {
            config.hooks = c.hooks(v);
        }
    }
    if !c.errors.is_empty() {
        return Err(c.errors);
    }
    // A local file's hooks may name a shared task: checked after the merge instead.
    if !local {
        let errors = reference_errors(&config);
        if !errors.is_empty() {
            return Err(errors);
        }
    }
    Ok(config)
}

fn reference_errors(config: &Config) -> Vec<String> {
    let names: Vec<&str> = config.tasks.iter().flatten().map(|t| t.name.as_str()).collect();
    let mut errors = vec![];
    for hook in HOOKS {
        let list = config.hooks.iter().flatten().find(|(h, _)| h == hook).map(|(_, l)| l.as_slice()).unwrap_or_default();
        for (i, name) in list.iter().enumerate() {
            if !names.contains(&name.as_str()) {
                errors.push(format!("hooks.{hook}[{i}]: no task named {} in \"tasks\"", Value::String(name.clone())));
            }
        }
    }
    errors
}

fn read_text(file: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(file) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(20) => Ok(None),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

fn parse(text: &str, local: bool) -> Result<Config, Vec<String>> {
    let file = if local { LOCAL_FILE } else { CONFIG_FILE };
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| vec![format!("{file} is not valid JSON: {e}")])?;
    validate(&value, local)
}

/// Hook name → the tasks it suggests, in file order.
pub type Hooks = Vec<(String, Vec<String>)>;

/// The tasks and hooks an envkit.json declares (that file alone), when it reads and validates;
/// None for a missing, unreadable or invalid file. Export keeps them across an overwrite.
pub fn declared(root: &Path) -> Option<(Vec<Task>, Hooks)> {
    let text = read_text(&root.join(CONFIG_FILE)).ok()??;
    let config = parse(&text, false).ok()?;
    Some((config.tasks.unwrap_or_default(), config.hooks.unwrap_or_default()))
}

/// The effective (envkit.json merged with envkit.local.json) tasks of a project; the file problems
/// are the error, in the words the app shows.
pub fn load_tasks(root: &Path) -> Result<Vec<TaskInfo>, String> {
    let text = read_text(&root.join(CONFIG_FILE))?.ok_or("envkit.json is missing from this project.")?;
    let base = parse(&text, false).map_err(|e| format!("envkit.json has problems — fix the file first: {}", e.join("; ")))?;
    let mut config = base;
    let mut local_names: Vec<String> = vec![];
    if let Some(local_text) = read_text(&root.join(LOCAL_FILE))? {
        let local = parse(&local_text, true).map_err(|e| format!("{LOCAL_FILE} has problems — fix the file first: {}", e.join("; ")))?;
        let mut tasks = config.tasks.take().unwrap_or_default();
        for t in local.tasks.into_iter().flatten() {
            local_names.push(t.name.clone());
            match tasks.iter().position(|x| x.name == t.name) {
                Some(i) => tasks[i] = t,
                None => tasks.push(t),
            }
        }
        config.tasks = Some(tasks);
        let mut hooks = config.hooks.take().unwrap_or_default();
        for (h, list) in local.hooks.into_iter().flatten() {
            match hooks.iter().position(|(x, _)| *x == h) {
                Some(i) => hooks[i].1 = list,
                None => hooks.push((h, list)),
            }
        }
        config.hooks = Some(hooks);
        let refs = reference_errors(&config);
        if !refs.is_empty() {
            return Err(format!("{LOCAL_FILE}: {}", refs.join("; ")));
        }
    }
    let hooks = config.hooks.unwrap_or_default();
    Ok(config
        .tasks
        .unwrap_or_default()
        .into_iter()
        .map(|t| TaskInfo {
            hooks: HOOKS.iter().filter(|h| hooks.iter().any(|(x, l)| x == *h && l.contains(&t.name))).map(|h| h.to_string()).collect(),
            timeout: t.timeout.unwrap_or(DEFAULT_TIMEOUT),
            local: local_names.contains(&t.name),
            name: t.name,
            description: t.description,
            commands: t.commands,
            cwd: t.cwd,
        })
        .collect())
}

/// path.resolve: absolute, with `.` and `..` folded, symlinks untouched.
pub fn resolve_path(cwd: &Path, p: &str) -> PathBuf {
    let joined = if Path::new(p).is_absolute() { PathBuf::from(p) } else { cwd.join(p) };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The folder a task runs in: the site root, or `cwd` under it, symlinks resolved so a link inside
/// the repo can't point the task elsewhere.
pub fn resolve_task_cwd(root: &Path, cwd: Option<&str>) -> Result<PathBuf, String> {
    let target = resolve_path(root, cwd.unwrap_or("."));
    let (Ok(real_root), Ok(real_target)) = (std::fs::canonicalize(root), std::fs::canonicalize(&target)) else {
        return Err(format!("The task folder {} does not exist.", target.display()));
    };
    if real_target.strip_prefix(&real_root).is_err() {
        return Err(format!("The task folder {} is outside the project.", cwd.unwrap_or(".")));
    }
    if !real_target.is_dir() {
        return Err(format!("The task folder {} is not a folder.", target.display()));
    }
    Ok(target)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Ok,
    Failed,
    Timeout,
    Cancelled,
    Skipped,
}

#[derive(Debug)]
pub struct RunResult {
    pub ok: bool,
    pub cancelled: bool,
    pub steps: Vec<(String, StepStatus, Option<i32>)>,
}

impl StepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            StepStatus::Ok => "ok",
            StepStatus::Failed => "failed",
            StepStatus::Timeout => "timeout",
            StepStatus::Cancelled => "cancelled",
            StepStatus::Skipped => "skipped",
        }
    }
}

impl RunResult {
    /// ProjectTaskStep[]: `{command, status, exitCode}`.
    pub fn steps_json(&self) -> Value {
        Value::Array(self.steps.iter().map(|(command, status, code)| serde_json::json!({ "command": command, "status": status.as_str(), "exitCode": code })).collect())
    }
}

#[cfg(unix)]
fn kill_tree(pid: u32) {
    use nix::sys::signal::{killpg, Signal};
    let _ = killpg(nix::unistd::Pid::from_raw(pid as i32), Signal::SIGKILL);
}

/// A future that resolves when the running task should be cancelled; one is made per command.
pub type CancelFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Never cancels.
pub fn never_cancel() -> CancelFuture {
    Box::pin(std::future::pending())
}

/// Runs the commands in order with stdin closed; see the module comment for the failure policy.
/// `emit` gets the live output (stdout and stderr, and the `$ command` header lines); `cancel`
/// makes the future that stops the running command.
pub async fn run_commands<E: FnMut(&str) + ?Sized>(commands: &[String], cwd: &Path, env: &[(String, String)], timeout: Duration, emit: &mut E, cancel: &(dyn Fn() -> CancelFuture + Sync)) -> RunResult {
    let mut steps = vec![];
    let (mut stopped, mut cancelled) = (false, false);
    for command in commands {
        if stopped {
            steps.push((command.clone(), StepStatus::Skipped, None));
            continue;
        }
        emit(&format!("$ {command}\n"));
        let (status, code) = run_one(command, cwd, env, timeout, emit, cancel()).await;
        steps.push((command.clone(), status, code));
        if status != StepStatus::Ok {
            stopped = true;
            if status == StepStatus::Cancelled {
                cancelled = true;
            }
            emit(&match status {
                StepStatus::Timeout => format!("\n[stopped: the command ran longer than {}s]\n", timeout.as_secs_f64()),
                StepStatus::Cancelled => "\n[cancelled]\n".to_string(),
                _ => format!("\n[exit code {} — the remaining commands were not run]\n", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())),
            });
        }
    }
    RunResult { ok: steps.iter().all(|s| s.1 == StepStatus::Ok), cancelled, steps }
}

async fn run_one<E: FnMut(&str) + ?Sized>(command: &str, cwd: &Path, env: &[(String, String)], timeout: Duration, emit: &mut E, cancel: CancelFuture) -> (StepStatus, Option<i32>) {
    use tokio::io::AsyncReadExt;
    #[cfg(unix)]
    let mut cmd = {
        let mut c = crate::base::process::command("/bin/sh");
        c.arg("-c").arg(command).process_group(0);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = crate::base::process::command(std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()));
        c.arg("/C").raw_arg(command);
        c
    };
    cmd.current_dir(cwd).envs(env.iter().map(|(k, v)| (k, v))).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            emit(&format!("spawn failed: {e}\n"));
            return (StepStatus::Failed, None);
        }
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)].into_iter().flatten() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut stream = stream;
            let mut buf = vec![0u8; 8192];
            while let Ok(n) = stream.read(&mut buf).await {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let pid = child.id();
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    let mut cancel = cancel;
    let mut reason: Option<StepStatus> = None;
    let mut exit: Option<std::process::ExitStatus> = None;
    loop {
        tokio::select! {
            chunk = rx.recv() => match chunk {
                Some(c) => emit(&String::from_utf8_lossy(&c)),
                // Both pipes closed: the command and everything it started has finished writing.
                None => break,
            },
            status = child.wait(), if exit.is_none() => {
                exit = status.ok();
                // The shell is gone; its output may still be in the pipes (and held by a background child).
                if reason.is_none() {
                    let drain = tokio::time::timeout(Duration::from_millis(200), async {
                        while let Some(c) = rx.recv().await {
                            emit(&String::from_utf8_lossy(&c));
                        }
                    });
                    let _ = drain.await;
                    break;
                }
            }
            _ = &mut deadline, if reason.is_none() => {
                reason = Some(StepStatus::Timeout);
                if let Some(pid) = pid { kill_pid(pid); }
            }
            _ = &mut cancel, if reason.is_none() => {
                reason = Some(StepStatus::Cancelled);
                if let Some(pid) = pid { kill_pid(pid); }
            }
        }
        if reason.is_some() && exit.is_some() {
            break;
        }
    }
    if exit.is_none() {
        exit = child.wait().await.ok();
    }
    let code = exit.and_then(|s| s.code());
    match reason {
        Some(r) => (r, code),
        None if code == Some(0) => (StepStatus::Ok, code),
        None => (StepStatus::Failed, code),
    }
}

#[cfg(unix)]
fn kill_pid(pid: u32) {
    kill_tree(pid);
}

#[cfg(windows)]
fn kill_pid(pid: u32) {
    let _ = crate::base::process::std_command("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).output();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tasks(v: Value) -> Result<Vec<TaskInfo>, String> {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(CONFIG_FILE), v.to_string()).unwrap();
        load_tasks(d.path())
    }

    #[test]
    fn the_three_task_forms() {
        let t = tasks(json!({
            "schema": 3,
            "tasks": {
                "setup": "composer install",
                "build": ["npm ci", "npm run build"],
                "seed": { "description": "Seed", "commands": "php artisan db:seed", "cwd": "app", "timeout": 30 }
            },
            "hooks": { "post-setup": ["setup"] }
        }))
        .unwrap();
        assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["setup", "build", "seed"], "file order");
        assert_eq!((t[0].commands.clone(), t[0].timeout, t[0].hooks.clone()), (vec!["composer install".to_string()], 600, vec!["post-setup".to_string()]));
        assert_eq!(t[1].commands, ["npm ci", "npm run build"]);
        assert_eq!((t[2].description.as_deref(), t[2].cwd.as_deref(), t[2].timeout, t[2].hooks.len()), (Some("Seed"), Some("app"), 30, 0));
    }

    #[test]
    fn problems_are_reported_in_the_apps_words() {
        let err = |v: Value| tasks(v).unwrap_err();
        assert_eq!(tasks(json!({ "schema": 3 })).unwrap(), vec![]);
        // A file with `services` (schema 4) still runs its tasks.
        assert_eq!(tasks(json!({ "schema": 4, "services": { "redis": { "port": 6379 } }, "tasks": { "a": "x" } })).unwrap().len(), 1);
        assert_eq!(err(json!({ "tasks": { "a": "x" } })), "envkit.json has problems — fix the file first: schema: required (use 1, or 2 when \"php\" lists extensions or ini); tasks: needs \"schema\": 3");
        assert_eq!(err(json!({ "schema": 5 })), "envkit.json has problems — fix the file first: schema: this file needs a newer EnvKit (schema 5)");
        assert_eq!(err(json!({ "schema": 3, "bogus": 1 })), "envkit.json has problems — fix the file first: bogus: unknown field");
        assert_eq!(err(json!([])), "envkit.json has problems — fix the file first: envkit.json: expected an object, got an array");
        assert!(err(json!({ "schema": 3, "tasks": { "Bad Name": "x" } })).ends_with("tasks.Bad Name: invalid task name \"Bad Name\" — use lowercase letters, digits, - and _ (at most 40)"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": { "description": "d" } } })).ends_with("tasks.a.commands: required"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": [] } })).ends_with("tasks.a: must list at least one command"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": "x\ny" } })).ends_with("tasks.a: must not contain newlines (list each command separately)"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": 5 } })).ends_with("tasks.a: expected a command string or an array of them, got 5"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": { "commands": "x", "cwd": "../up" } } })).ends_with("tasks.a.cwd: must stay inside the project root"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": { "commands": "x", "cwd": "/abs" } } })).ends_with("tasks.a.cwd: must be relative to the project root"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": { "commands": "x", "timeout": 0 } } })).ends_with("tasks.a.timeout: must be between 1 and 86400"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": { "commands": "x", "colour": 1 } } })).ends_with("tasks.a.colour: unknown field"));
        assert!(err(json!({ "schema": 3, "tasks": { "a": "x" }, "hooks": { "post-setup": ["nope"] } })).ends_with("hooks.post-setup[0]: no task named \"nope\" in \"tasks\""));
        assert!(err(json!({ "schema": 3, "hooks": { "pre-start": [] } })).contains("hooks.pre-start: not supported yet (supported: \"post-setup\") — run the task by hand instead"));
        assert!(err(json!({ "schema": 3, "hooks": { "whenever": [] } })).contains("hooks.whenever: unknown hook (supported: \"post-setup\")"));
        let d = tempfile::tempdir().unwrap();
        assert_eq!(load_tasks(d.path()).unwrap_err(), "envkit.json is missing from this project.");
        std::fs::write(d.path().join(CONFIG_FILE), "{ nope").unwrap();
        assert!(load_tasks(d.path()).unwrap_err().starts_with("envkit.json has problems — fix the file first: envkit.json is not valid JSON: "));
    }

    #[test]
    fn local_file_overrides_by_name() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(CONFIG_FILE), json!({ "schema": 3, "tasks": { "a": "one", "b": "two" } }).to_string()).unwrap();
        // The local file may leave `schema` out, replaces a task by name, adds new ones and hooks naming shared tasks.
        std::fs::write(d.path().join(LOCAL_FILE), json!({ "tasks": { "a": "local-one", "c": "three" }, "hooks": { "post-setup": ["b"] } }).to_string()).unwrap();
        let t = load_tasks(d.path()).unwrap();
        assert_eq!(t.iter().map(|t| (t.name.as_str(), t.commands[0].as_str(), t.hooks.len())).collect::<Vec<_>>(), [("a", "local-one", 0), ("b", "two", 1), ("c", "three", 0)]);
        std::fs::write(d.path().join(LOCAL_FILE), json!({ "hooks": { "post-setup": ["zzz"] } }).to_string()).unwrap();
        assert_eq!(load_tasks(d.path()).unwrap_err(), "envkit.local.json: hooks.post-setup[0]: no task named \"zzz\" in \"tasks\"");
        std::fs::write(d.path().join(LOCAL_FILE), "[]").unwrap();
        assert_eq!(load_tasks(d.path()).unwrap_err(), "envkit.local.json has problems — fix the file first: envkit.local.json: expected an object, got an array");
    }

    #[test]
    fn task_folder_stays_inside() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("app")).unwrap();
        std::fs::write(d.path().join("file"), "").unwrap();
        assert_eq!(resolve_task_cwd(d.path(), None).unwrap(), d.path());
        assert_eq!(resolve_task_cwd(d.path(), Some("app")).unwrap(), d.path().join("app"));
        assert!(resolve_task_cwd(d.path(), Some("missing")).unwrap_err().ends_with("missing does not exist."));
        assert!(resolve_task_cwd(d.path(), Some("file")).unwrap_err().ends_with("file is not a folder."));
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), d.path().join("escape")).unwrap();
            assert_eq!(resolve_task_cwd(d.path(), Some("escape")).unwrap_err(), "The task folder escape is outside the project.");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn commands_run_in_order_and_the_first_failure_stops() {
        let d = tempfile::tempdir().unwrap();
        let mut out = String::new();
        let cmds: Vec<String> = ["echo one", "echo err >&2; exit 3", "echo never"].iter().map(|s| s.to_string()).collect();
        let r = run_commands(&cmds, d.path(), &[], Duration::from_secs(30), &mut |c| out.push_str(c), &never_cancel).await;
        assert!(!r.ok && !r.cancelled);
        assert_eq!(r.steps.iter().map(|s| (s.1, s.2)).collect::<Vec<_>>(), [(StepStatus::Ok, Some(0)), (StepStatus::Failed, Some(3)), (StepStatus::Skipped, None)]);
        assert_eq!(out, "$ echo one\none\n$ echo err >&2; exit 3\nerr\n\n[exit code 3 — the remaining commands were not run]\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_past_its_timeout_is_killed_with_what_it_started() {
        let d = tempfile::tempdir().unwrap();
        let mut out = String::new();
        let started = std::time::Instant::now();
        let r = run_commands(&["sleep 30 & sleep 30".to_string()], d.path(), &[], Duration::from_millis(300), &mut |c| out.push_str(c), &never_cancel).await;
        assert_eq!(r.steps[0].1, StepStatus::Timeout);
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(out.ends_with("\n[stopped: the command ran longer than 0.3s]\n"), "{out}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stdin_is_closed_and_the_environment_is_given() {
        let d = tempfile::tempdir().unwrap();
        let mut out = String::new();
        let env = vec![("EK_TEST_VAR".to_string(), "hello".to_string())];
        let r = run_commands(&["cat; echo \"$EK_TEST_VAR in $(basename \"$PWD\")\"".to_string()], d.path(), &env, Duration::from_secs(30), &mut |c| out.push_str(c), &never_cancel).await;
        assert!(r.ok, "{out}");
        assert!(out.ends_with(&format!("hello in {}\n", d.path().file_name().unwrap().to_string_lossy())), "{out}");
    }
}
