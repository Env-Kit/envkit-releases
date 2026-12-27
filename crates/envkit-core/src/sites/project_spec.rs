//! envkit.json as `apply_project_config` reads it (#144): the full validator and the merge of
//! envkit.local.json over it (Electron's validateProjectConfig / parseProjectConfig /
//! mergeProjectConfigs / projectConfigReferenceErrors in shared/project-config.ts).
//!
//! Every problem is collected with its path (`queue_workers[0].label: …`), in Electron's words and
//! order, so the file can be fixed in one pass. Unknown keys at any level are errors, except
//! inside `services` (noted in the plan, `project_services`); a file for a newer schema is one error. `tasks` and `hooks` are validated by the same code `envkit task`
//! uses (`project_tasks`), so the two never drift.
//!
//! envkit.local.json may leave `schema` out and is merged over envkit.json: scalars (name, php,
//! node, web_server, domain, scheduler) — local wins; aliases, php.extensions, logs — union;
//! databases — union by engine+name; services — by id, field by field; queue_workers/processes — matched by label (ignoring case),
//! the local entry's fields win (env merged key by key), new labels are added; php.ini — key by
//! key (case-insensitive), local wins; tasks — by name, replaced whole; hooks — per hook. The
//! plan item keys the local file decided come back so the plan can mark them `origin: "local"`.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::sites::project_services::{Service, SERVICES_SCHEMA};
use crate::sites::project_tasks::{as_integer, describe, Collector, Hooks, Task};

pub const CONFIG_FILE: &str = crate::sites::project_tasks::CONFIG_FILE;
pub const LOCAL_FILE: &str = crate::sites::project_tasks::LOCAL_FILE;
pub const SCHEMA: i64 = 4;
const PHP_OBJECT_SCHEMA: i64 = 2;
const TASKS_SCHEMA: i64 = 3;
pub const HOOKS: [&str; 1] = ["post-setup"];

const TOP_KEYS: [&str; 16] = ["$schema", "schema", "name", "php", "node", "web_server", "domain", "aliases", "services", "databases", "scheduler", "queue_workers", "processes", "tasks", "hooks", "logs"];
const DATABASE_KEYS: [&str; 2] = ["engine", "name"];
const WORKER_KEYS: [&str; 12] = ["label", "enabled", "mode", "connection", "queue", "tries", "timeout", "sleep", "memory", "maxJobs", "processes", "extraArgs"];
const WORKER_COUNT_KEYS: [&str; 5] = ["tries", "timeout", "sleep", "memory", "maxJobs"];
const PROCESS_KEYS: [&str; 6] = ["label", "command", "enabled", "cwd", "restart", "env"];
const PHP_KEYS: [&str; 3] = ["version", "extensions", "ini"];
pub const WEB_SERVERS: [&str; 4] = ["nginx", "apache", "caddy", "frankenphp"];
pub const DB_ENGINES: [&str; 3] = ["mysql", "postgres", "mongodb"];
const RESTARTS: [&str; 3] = ["always", "on-failure", "never"];
const WORKER_MODES: [&str; 2] = ["work", "listen"];
const MAX_EXTRA_ARGS: usize = 500;
const MAX_COMMAND: usize = 1000;
const MAX_WORKER_PROCESSES: i64 = 10;
const MAX_INI_VALUE: usize = 500;
const MAX_HOSTNAME: usize = 253;

/// php.ini keys EnvKit writes itself: a project file may not set them (planned as blocked).
const MANAGED_INI_KEYS: [&str; 16] = [
    "extension",
    "zend_extension",
    "extension_dir",
    "auto_prepend_file",
    "auto_append_file",
    "opcache.file_cache",
    "opcache.file_cache_fallback",
    "opcache.file_cache_only",
    "opcache.cache_id",
    "curl.cainfo",
    "openssl.cafile",
    "openssl.capath",
    "error_log",
    "session.save_path",
    "upload_tmp_dir",
    "sys_temp_dir",
];

/// isManagedPhpIniKey: compared case-insensitively; every `xdebug.*` key too.
pub fn is_managed_ini_key(key: &str) -> bool {
    let k = key.trim().to_lowercase();
    MANAGED_INI_KEYS.contains(&k.as_str()) || k.starts_with("xdebug.")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Database {
    pub engine: String,
    pub name: String,
}

/// A parsed envkit.json (Electron's ProjectConfig). Workers and processes keep the file's
/// camelCase fields as JSON objects (only the keys the file set), which is what the plan
/// overlays on the site's own entries.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProjectConfig {
    pub schema: i64,
    pub name: Option<String>,
    /// The PHP version spec (the string form of "php", or "php.version").
    pub php: Option<String>,
    /// "php.extensions": lowercase, de-duplicated.
    pub php_extensions: Option<Vec<String>>,
    /// "php.ini" in file order, values as strings (booleans already On/Off).
    pub php_ini: Option<Vec<(String, String)>>,
    pub node: Option<String>,
    pub web_server: Option<String>,
    pub domain: Option<String>,
    pub aliases: Option<Vec<String>>,
    /// "services" (schema 4), in file order.
    pub services: Option<Vec<Service>>,
    /// Keys inside "services" this build does not know, by path: noted in the plan, not errors.
    pub ignored: Vec<String>,
    pub databases: Option<Vec<Database>>,
    pub scheduler: Option<bool>,
    pub queue_workers: Option<Vec<Map<String, Value>>>,
    pub processes: Option<Vec<Map<String, Value>>>,
    pub tasks: Option<Vec<Task>>,
    pub hooks: Option<Hooks>,
    pub logs: Option<Vec<String>>,
}

impl ProjectConfig {
    /// The tasks a hook suggests (empty when none).
    pub fn hook(&self, hook: &str) -> &[String] {
        self.hooks.iter().flatten().find(|(h, _)| h == hook).map(|(_, l)| l.as_slice()).unwrap_or_default()
    }
}

fn file_name(local: bool) -> &'static str {
    if local {
        LOCAL_FILE
    } else {
        CONFIG_FILE
    }
}

/// `"a" | "b"`.
fn quoted_list(values: &[&str]) -> String {
    values.iter().map(|v| format!("\"{v}\"")).collect::<Vec<_>>().join(" | ")
}

fn json_str(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

fn boolean(c: &mut Collector, v: &Value, path: &str) -> Option<bool> {
    let b = v.as_bool();
    if b.is_none() {
        c.add(path, format!("expected true or false, got {}", describe(v)));
    }
    b
}

fn integer(c: &mut Collector, v: &Value, path: &str, min: i64, max: Option<i64>) -> Option<i64> {
    let Some(n) = as_integer(v) else {
        c.add(path, format!("expected an integer, got {}", describe(v)));
        return None;
    };
    if n < min || max.is_some_and(|m| n > m) {
        c.add(path, match max {
            None => format!("must be {min} or more"),
            Some(m) => format!("must be between {min} and {m}"),
        });
        return None;
    }
    Some(n)
}

fn one_of(c: &mut Collector, v: &Value, allowed: &[&str], path: &str) -> Option<String> {
    match v.as_str().filter(|s| allowed.contains(s)) {
        Some(s) => Some(s.to_string()),
        None => {
            c.add(path, format!("expected {}, got {}", quoted_list(allowed), describe(v)));
            None
        }
    }
}

fn array<'a>(c: &mut Collector, v: &'a Value, path: &str) -> Option<&'a Vec<Value>> {
    let a = v.as_array();
    if a.is_none() {
        c.add(path, format!("expected an array, got {}", describe(v)));
    }
    a
}

/// VERSION_SPEC_RE: `^\d+(\.\d+){0,2}$`.
pub fn version_spec_ok(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() <= 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn version_spec(c: &mut Collector, v: &Value, path: &str) -> Option<String> {
    let s = c.string(v, path, 1, None)?;
    if !version_spec_ok(&s) {
        c.add(path, format!("expected a version like \"8.3\" or \"8.3.30\", got {}", json_str(&s)));
        return None;
    }
    Some(s)
}

fn host_label(l: &str) -> bool {
    let b = l.as_bytes();
    !b.is_empty() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-') && b[0] != b'-' && b[b.len() - 1] != b'-'
}

fn hostname(c: &mut Collector, v: &Value, path: &str, wildcard: bool) -> Option<String> {
    let s = c.string(v, path, 1, None)?;
    let h = s.to_lowercase();
    let rest = match h.strip_prefix("*.") {
        Some(r) if wildcard => r,
        _ => h.as_str(),
    };
    if h.len() > MAX_HOSTNAME || !rest.split('.').all(host_label) {
        c.add(path, format!("invalid hostname {}", json_str(&s)));
        return None;
    }
    Some(h)
}

fn db_name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b == b'-')
}

fn databases(c: &mut Collector, raw: &Value) -> Option<Vec<Database>> {
    let list = array(c, raw, "databases")?;
    let mut out: Vec<Database> = vec![];
    for (i, entry) in list.iter().enumerate() {
        let path = format!("databases[{i}]");
        let Some(obj) = c.object(entry, &path) else { continue };
        c.unknown_keys(obj, &DATABASE_KEYS, &path);
        let engine = one_of(c, obj.get("engine").unwrap_or(&Value::Null), &DB_ENGINES, &format!("{path}.engine"));
        let name = c.string(obj.get("name").unwrap_or(&Value::Null), &format!("{path}.name"), 1, None);
        if let Some(n) = name.as_deref().filter(|n| !db_name_ok(n)) {
            c.add(&format!("{path}.name"), format!("invalid database name {} (letters, digits, _ $ -; at most 64)", json_str(n)));
            continue;
        }
        let (Some(engine), Some(name)) = (engine, name) else { continue };
        if out.iter().any(|d| d.engine == engine && d.name == name) {
            c.add(&path, format!("duplicate database {} for {engine}", json_str(&name)));
            continue;
        }
        out.push(Database { engine, name });
    }
    Some(out)
}

/// WORKER_LABEL_RE: `^[a-zA-Z0-9][a-zA-Z0-9 _.-]{0,63}$`.
fn worker_label_ok(l: &str) -> bool {
    let mut chars = l.chars();
    chars.next().is_some_and(|f| f.is_ascii_alphanumeric()) && l.chars().count() <= 64 && chars.all(|x| x.is_ascii_alphanumeric() || " _.-".contains(x))
}

#[allow(clippy::too_many_arguments)]
fn check_label(c: &mut Collector, v: &Value, path: &str, ok: fn(&str) -> bool, max: usize, seen: &mut Vec<String>, noun: &str, hint: &str) -> Option<String> {
    let label = c.string(v, path, 1, Some(max))?;
    if !ok(&label) {
        c.add(path, format!("invalid label {} — {hint}", json_str(&label)));
        return None;
    }
    let key = label.to_lowercase();
    if seen.contains(&key) {
        c.add(path, format!("duplicate {noun} label {}", json_str(&label)));
        return None;
    }
    seen.push(key);
    Some(label)
}

fn queue_workers(c: &mut Collector, raw: &Value) -> Option<Vec<Map<String, Value>>> {
    let list = array(c, raw, "queue_workers")?;
    let mut out = vec![];
    let mut labels = vec![];
    for (i, entry) in list.iter().enumerate() {
        let path = format!("queue_workers[{i}]");
        let Some(obj) = c.object(entry, &path) else { continue };
        c.unknown_keys(obj, &WORKER_KEYS, &path);
        let before = c.errors.len();
        let label = check_label(c, obj.get("label").unwrap_or(&Value::Null), &format!("{path}.label"), worker_label_ok, 64, &mut labels, "queue worker", "use letters, digits, spaces, dots, dashes, underscores");
        let mut w = Map::new();
        w.insert("label".into(), Value::from(label.unwrap_or_default()));
        if let Some(v) = obj.get("enabled") {
            if let Some(b) = boolean(c, v, &format!("{path}.enabled")) {
                w.insert("enabled".into(), Value::Bool(b));
            }
        }
        if let Some(v) = obj.get("mode") {
            if let Some(m) = one_of(c, v, &WORKER_MODES, &format!("{path}.mode")) {
                w.insert("mode".into(), Value::from(m));
            }
        }
        for k in ["connection", "queue"] {
            if let Some(v) = obj.get(k) {
                if let Some(s) = c.string(v, &format!("{path}.{k}"), 0, None) {
                    w.insert(k.into(), Value::from(s));
                }
            }
        }
        for k in WORKER_COUNT_KEYS {
            if let Some(v) = obj.get(k) {
                if let Some(n) = integer(c, v, &format!("{path}.{k}"), 0, None) {
                    w.insert(k.into(), Value::from(n));
                }
            }
        }
        if let Some(v) = obj.get("processes") {
            if let Some(n) = integer(c, v, &format!("{path}.processes"), 1, Some(MAX_WORKER_PROCESSES)) {
                w.insert("processes".into(), Value::from(n));
            }
        }
        if let Some(v) = obj.get("extraArgs") {
            let p = format!("{path}.extraArgs");
            match c.string(v, &p, 0, Some(MAX_EXTRA_ARGS)) {
                Some(a) if a.contains(['\r', '\n']) => c.add(&p, "must not contain newlines"),
                Some(a) => {
                    w.insert("extraArgs".into(), Value::from(a));
                }
                None => {}
            }
        }
        if c.errors.len() == before {
            out.push(w);
        }
    }
    Some(out)
}

fn env(c: &mut Collector, raw: &Value, path: &str) -> Option<Map<String, Value>> {
    let obj = c.object(raw, path)?;
    let mut out = Map::new();
    for (key, value) in obj {
        if key.trim().is_empty() {
            c.add(path, "variable names must not be empty");
            continue;
        }
        let Some(s) = value.as_str() else {
            c.add(&format!("{path}.{key}"), format!("expected a string, got {}", describe(value)));
            continue;
        };
        if s.contains(['\r', '\n', '\0']) {
            c.add(&format!("{path}.{key}"), "must not contain newlines");
            continue;
        }
        out.insert(key.trim().to_string(), Value::from(s));
    }
    Some(out)
}

fn processes(c: &mut Collector, raw: &Value) -> Option<Vec<Map<String, Value>>> {
    let list = array(c, raw, "processes")?;
    let mut out = vec![];
    let mut labels = vec![];
    for (i, entry) in list.iter().enumerate() {
        let path = format!("processes[{i}]");
        let Some(obj) = c.object(entry, &path) else { continue };
        c.unknown_keys(obj, &PROCESS_KEYS, &path);
        let before = c.errors.len();
        let label = check_label(
            c,
            obj.get("label").unwrap_or(&Value::Null),
            &format!("{path}.label"),
            crate::sites::site_processes::label_ok,
            40,
            &mut labels,
            "process",
            "start with a letter or digit, and don't use : \" < > \\ | or line breaks",
        );
        let command = c.string(obj.get("command").unwrap_or(&Value::Null), &format!("{path}.command"), 1, Some(MAX_COMMAND));
        if command.as_deref().is_some_and(|c| c.contains(['\r', '\n'])) {
            c.add(&format!("{path}.command"), "must not contain newlines");
        }
        let mut p = Map::new();
        p.insert("label".into(), Value::from(label.unwrap_or_default()));
        p.insert("command".into(), Value::from(command.unwrap_or_default()));
        if let Some(v) = obj.get("enabled") {
            if let Some(b) = boolean(c, v, &format!("{path}.enabled")) {
                p.insert("enabled".into(), Value::Bool(b));
            }
        }
        if let Some(v) = obj.get("cwd") {
            if let Some(cwd) = c.relative_cwd(v, &format!("{path}.cwd")) {
                p.insert("cwd".into(), Value::from(cwd));
            }
        }
        if let Some(v) = obj.get("restart") {
            if let Some(r) = one_of(c, v, &RESTARTS, &format!("{path}.restart")) {
                p.insert("restart".into(), Value::from(r));
            }
        }
        if let Some(v) = obj.get("env") {
            if let Some(e) = env(c, v, &format!("{path}.env")) {
                p.insert("env".into(), Value::Object(e));
            }
        }
        if c.errors.len() == before {
            out.push(p);
        }
    }
    Some(out)
}

fn extension_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn php_extensions(c: &mut Collector, raw: &Value) -> Option<Vec<String>> {
    let list = array(c, raw, "php.extensions")?;
    let mut out: Vec<String> = vec![];
    for (i, entry) in list.iter().enumerate() {
        let path = format!("php.extensions[{i}]");
        let Some(name) = c.string(entry, &path, 1, None) else { continue };
        let lower = name.to_lowercase();
        if !extension_ok(&lower) {
            c.add(&path, format!("invalid extension name {} (letters, digits and _, as in \"pdo_mysql\")", json_str(&name)));
            continue;
        }
        if !out.contains(&lower) {
            out.push(lower);
        }
    }
    Some(out)
}

/// INI_KEY_RE: `^[A-Za-z_][A-Za-z0-9_.-]{0,99}$`.
fn ini_key_ok(k: &str) -> bool {
    let b = k.as_bytes();
    !b.is_empty() && b.len() <= 100 && (b[0].is_ascii_alphabetic() || b[0] == b'_') && b.iter().all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(c))
}

/// JS String(number): integers without a fraction.
fn number_text(n: &serde_json::Number) -> String {
    match n.as_f64() {
        Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
        _ => n.to_string(),
    }
}

fn php_ini(c: &mut Collector, raw: &Value) -> Option<Vec<(String, String)>> {
    let obj = c.object(raw, "php.ini")?;
    let mut out: Vec<(String, String)> = vec![];
    for (raw_key, value) in obj {
        let key = raw_key.trim();
        let path = format!("php.ini.{raw_key}");
        if !ini_key_ok(key) {
            c.add(&path, format!("invalid php.ini setting name {}", json_str(raw_key)));
            continue;
        }
        let text = match value {
            Value::Bool(b) => if *b { "On" } else { "Off" }.to_string(),
            Value::Number(n) => number_text(n),
            Value::String(s) => s.trim().to_string(),
            other => {
                c.add(&path, format!("expected a string, number or true/false, got {}", describe(other)));
                continue;
            }
        };
        if text.is_empty() {
            c.add(&path, "must not be empty");
            continue;
        }
        if text.chars().count() > MAX_INI_VALUE {
            c.add(&path, format!("must be at most {MAX_INI_VALUE} characters"));
            continue;
        }
        if text.contains(['\r', '\n', '\0']) {
            c.add(&path, "must not contain newlines");
            continue;
        }
        if out.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            c.add(&path, format!("duplicate php.ini setting {}", json_str(key)));
            continue;
        }
        out.push((key.to_string(), text));
    }
    Some(out)
}

fn php(c: &mut Collector, raw: &Value, schema: i64, config: &mut ProjectConfig) {
    let Some(obj) = raw.as_object() else {
        config.php = version_spec(c, raw, "php");
        return;
    };
    if schema < PHP_OBJECT_SCHEMA {
        c.add("php", format!("the object form (version, extensions, ini) needs \"schema\": {PHP_OBJECT_SCHEMA}"));
        return;
    }
    c.unknown_keys(obj, &PHP_KEYS, "php");
    if let Some(v) = obj.get("version") {
        config.php = version_spec(c, v, "php.version");
    }
    if let Some(v) = obj.get("extensions") {
        config.php_extensions = php_extensions(c, v);
    }
    if let Some(v) = obj.get("ini") {
        config.php_ini = php_ini(c, v);
    }
}

/// normalizeLogPaths with LogPathError's `logs[i]` / `logs` path.
fn logs(c: &mut Collector, raw: &Value) -> Option<Vec<String>> {
    use crate::settings::log_paths as lp;
    let rows = match raw {
        Value::Null => return Some(vec![]),
        Value::Array(rows) => rows,
        _ => {
            c.add("logs", lp::message("required"));
            return None;
        }
    };
    if rows.len() > lp::MAX_LOG_PATHS {
        c.add("logs", lp::message("tooMany"));
        return None;
    }
    let mut out: Vec<String> = vec![];
    for (i, row) in rows.iter().enumerate() {
        let text = row.as_str().unwrap_or("");
        if let Some(p) = lp::problem(text) {
            c.add(&format!("logs[{i}]"), lp::message(p));
            return None;
        }
        let p = lp::normalize(text);
        if out.contains(&p) {
            c.add(&format!("logs[{i}]"), lp::message("duplicate"));
            return None;
        }
        out.push(p);
    }
    Some(out)
}

/// projectConfigReferenceErrors: every hook names a task the (effective) file defines.
pub fn reference_errors(config: &ProjectConfig) -> Vec<String> {
    let names: Vec<&str> = config.tasks.iter().flatten().map(|t| t.name.as_str()).collect();
    let mut errors = vec![];
    for hook in HOOKS {
        for (i, name) in config.hook(hook).iter().enumerate() {
            if !names.contains(&name.as_str()) {
                errors.push(format!("hooks.{hook}[{i}]: no task named {} in \"tasks\"", json_str(name)));
            }
        }
    }
    errors
}

/// validateProjectConfig: the object-level checks after JSON parsing.
pub fn validate(value: &Value, local: bool) -> Result<ProjectConfig, Vec<String>> {
    let Some(obj) = value.as_object() else { return Err(vec![format!("{}: expected an object, got {}", file_name(local), describe(value))]) };
    let mut c = Collector::default();
    let schema = match obj.get("schema") {
        None if local => Some(SCHEMA),
        None => {
            // Suggest 1: a plain file stays readable by builds that only know schema 1.
            c.add("schema", format!("required (use 1, or {PHP_OBJECT_SCHEMA} when \"php\" lists extensions or ini)"));
            None
        }
        Some(v) => integer(&mut c, v, "schema", 1, None),
    };
    if let Some(n) = schema.filter(|n| *n > SCHEMA) {
        // A newer file may use keys this build does not know: only the one real problem.
        return Err(vec![format!("schema: this file needs a newer EnvKit (schema {n})")]);
    }
    c.unknown_keys(obj, &TOP_KEYS, "");
    let s = schema.unwrap_or(1);
    let mut config = ProjectConfig { schema: schema.unwrap_or(SCHEMA), ..Default::default() };
    if let Some(v) = obj.get("name") {
        config.name = c.string(v, "name", 1, Some(64));
    }
    if let Some(v) = obj.get("php") {
        php(&mut c, v, s, &mut config);
    }
    if let Some(v) = obj.get("node") {
        config.node = version_spec(&mut c, v, "node");
    }
    if let Some(v) = obj.get("web_server") {
        config.web_server = one_of(&mut c, v, &WEB_SERVERS, "web_server");
    }
    if let Some(v) = obj.get("domain") {
        config.domain = hostname(&mut c, v, "domain", false);
    }
    if let Some(v) = obj.get("aliases") {
        if let Some(list) = array(&mut c, v, "aliases") {
            config.aliases = Some(list.iter().enumerate().filter_map(|(i, a)| hostname(&mut c, a, &format!("aliases[{i}]"), true)).collect());
        }
    }
    if let Some(v) = obj.get("services") {
        if s < SERVICES_SCHEMA {
            c.add("services", format!("needs \"schema\": {SERVICES_SCHEMA}"));
        } else {
            (config.services, config.ignored) = crate::sites::project_services::parse(&mut c, v);
        }
    }
    if let Some(v) = obj.get("databases") {
        config.databases = databases(&mut c, v);
    }
    if let Some(v) = obj.get("scheduler") {
        config.scheduler = boolean(&mut c, v, "scheduler");
    }
    if let Some(v) = obj.get("queue_workers") {
        config.queue_workers = queue_workers(&mut c, v);
    }
    if let Some(v) = obj.get("processes") {
        config.processes = processes(&mut c, v);
    }
    for key in ["tasks", "hooks"] {
        let Some(v) = obj.get(key) else { continue };
        if s < TASKS_SCHEMA {
            c.add(key, format!("needs \"schema\": {TASKS_SCHEMA}"));
            continue;
        }
        if key == "tasks" {
            config.tasks = c.tasks(v);
        } else {
            config.hooks = c.hooks(v);
        }
    }
    // "logs" (#143) arrived with the same schema bump.
    if let Some(v) = obj.get("logs") {
        if s < TASKS_SCHEMA {
            c.add("logs", format!("needs \"schema\": {TASKS_SCHEMA}"));
        } else {
            config.logs = logs(&mut c, v);
        }
    }
    if !c.errors.is_empty() {
        return Err(c.errors);
    }
    // A local file's hooks may name a shared task: checked after the merge instead.
    if !local {
        let refs = reference_errors(&config);
        if !refs.is_empty() {
            return Err(refs);
        }
    }
    Ok(config)
}

/// parseProjectConfig: invalid JSON is one error (a leading BOM is fine).
pub fn parse(text: &str, local: bool) -> Result<ProjectConfig, Vec<String>> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| vec![format!("{} is not valid JSON: {e}", file_name(local))])?;
    validate(&value, local)
}

fn same_label(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn label_of(m: &Map<String, Value>) -> &str {
    m.get("label").and_then(Value::as_str).unwrap_or("")
}

/// mergeByLabel: the local entry's fields on top of the shared one (env key by key, the shared
/// label kept); new labels appended.
fn merge_by_label(base: Option<Vec<Map<String, Value>>>, local: &Option<Vec<Map<String, Value>>>, prefix: &str, keys: &mut BTreeSet<String>) -> Option<Vec<Map<String, Value>>> {
    let local = local.as_ref().filter(|l| !l.is_empty())?;
    let mut out = base.unwrap_or_default();
    for entry in local {
        match out.iter().position(|b| same_label(label_of(b), label_of(entry))) {
            Some(i) => {
                let label = label_of(&out[i]).to_string();
                let base_env = out[i].get("env").and_then(Value::as_object).cloned();
                let mut merged = out[i].clone();
                for (k, v) in entry {
                    merged.insert(k.clone(), v.clone());
                }
                merged.insert("label".into(), Value::from(label.clone()));
                let local_env = entry.get("env").and_then(Value::as_object);
                if base_env.is_some() || local_env.is_some() {
                    let mut env = base_env.unwrap_or_default();
                    for (k, v) in local_env.into_iter().flatten() {
                        env.insert(k.clone(), v.clone());
                    }
                    merged.insert("env".into(), Value::Object(env));
                }
                out[i] = merged;
                keys.insert(format!("{prefix}:{label}"));
            }
            None => {
                keys.insert(format!("{prefix}:{}", label_of(entry)));
                out.push(entry.clone());
            }
        }
    }
    Some(out)
}

/// mergeProjectConfigs: envkit.local.json over envkit.json (both validated), and the plan item
/// keys the local file decided.
pub fn merge(base: &ProjectConfig, local: &ProjectConfig) -> (ProjectConfig, BTreeSet<String>) {
    let mut keys = BTreeSet::new();
    let mut config = ProjectConfig { schema: base.schema.max(local.schema), ..base.clone() };
    if local.name.is_some() {
        config.name = local.name.clone();
    }
    if local.php.is_some() {
        config.php = local.php.clone();
        keys.insert("php".to_string());
    }
    if local.node.is_some() {
        config.node = local.node.clone();
        keys.insert("node".to_string());
    }
    if local.web_server.is_some() {
        config.web_server = local.web_server.clone();
        keys.insert("web_server".to_string());
    }
    if local.domain.is_some() {
        config.domain = local.domain.clone();
        keys.insert("domain".to_string());
    }
    if local.scheduler.is_some() {
        config.scheduler = local.scheduler;
        keys.insert("scheduler".to_string());
    }
    if let Some(la) = local.aliases.as_ref().filter(|l| !l.is_empty()) {
        let have = base.aliases.clone().unwrap_or_default();
        let added: Vec<String> = la.iter().filter(|a| !have.contains(a)).cloned().collect();
        if !added.is_empty() {
            keys.insert("aliases".to_string());
            for h in &added {
                keys.insert(format!("alias:{h}"));
            }
            config.aliases = Some(have.into_iter().chain(added).collect());
        }
    }
    if let Some(ls) = local.services.as_ref().filter(|l| !l.is_empty()) {
        let (services, ids) = crate::sites::project_services::merge(base.services.clone(), ls);
        config.services = Some(services);
        keys.extend(ids.iter().map(|id| format!("service:{id}")));
    }
    config.ignored.extend(local.ignored.iter().map(|k| format!("{LOCAL_FILE}: {k}")));
    if let Some(ld) = local.databases.as_ref().filter(|l| !l.is_empty()) {
        let mut dbs = base.databases.clone().unwrap_or_default();
        for db in ld {
            if dbs.contains(db) {
                continue;
            }
            keys.insert(format!("database:{}:{}", db.engine, db.name));
            dbs.push(db.clone());
        }
        config.databases = Some(dbs);
    }
    if let Some(ll) = local.logs.as_ref().filter(|l| !l.is_empty()) {
        let mut logs = base.logs.clone().unwrap_or_default();
        for p in ll {
            if !logs.contains(p) {
                logs.push(p.clone());
            }
        }
        config.logs = Some(logs);
    }
    config.queue_workers = merge_by_label(base.queue_workers.clone(), &local.queue_workers, "queue_worker", &mut keys).or(config.queue_workers);
    config.processes = merge_by_label(base.processes.clone(), &local.processes, "process", &mut keys).or(config.processes);
    if let Some(le) = local.php_extensions.as_ref().filter(|l| !l.is_empty()) {
        let mut exts = base.php_extensions.clone().unwrap_or_default();
        for e in le {
            if !exts.contains(e) {
                keys.insert(format!("php_extension:{e}"));
                exts.push(e.clone());
            }
        }
        config.php_extensions = Some(exts);
    }
    if let Some(li) = local.php_ini.as_ref().filter(|l| !l.is_empty()) {
        let mut ini = base.php_ini.clone().unwrap_or_default();
        for (key, value) in li {
            // ini keys are case-insensitive to PHP: a local "Memory_Limit" replaces "memory_limit",
            // moving to the end under the shared spelling (as Electron's delete + set does).
            let name = match ini.iter().position(|(k, _)| k.eq_ignore_ascii_case(key)) {
                Some(i) => ini.remove(i).0,
                None => key.clone(),
            };
            keys.insert(format!("php_ini:{name}"));
            ini.push((name, value.clone()));
        }
        config.php_ini = Some(ini);
    }
    if let Some(lt) = local.tasks.as_ref().filter(|l| !l.is_empty()) {
        let mut tasks = base.tasks.clone().unwrap_or_default();
        for t in lt {
            match tasks.iter().position(|x| x.name == t.name) {
                Some(i) => tasks[i] = t.clone(),
                None => tasks.push(t.clone()),
            }
            keys.insert(format!("task:{}", t.name));
        }
        config.tasks = Some(tasks);
    }
    if let Some(lh) = &local.hooks {
        let mut hooks = base.hooks.clone().unwrap_or_default();
        for hook in HOOKS {
            let Some((_, list)) = lh.iter().find(|(h, _)| h == hook) else { continue };
            match hooks.iter().position(|(h, _)| h == hook) {
                Some(i) => hooks[i].1 = list.clone(),
                None => hooks.push((hook.to_string(), list.clone())),
            }
            keys.insert(format!("hook:{hook}"));
        }
        config.hooks = Some(hooks);
    }
    (config, keys)
}

/// What the plan reads from a project: the effective config (envkit.json merged with
/// envkit.local.json) and the keys the local file decided.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub config: ProjectConfig,
    pub local_keys: BTreeSet<String>,
    pub local_present: bool,
}

/// A project's files, read: Ok(None) when envkit.json is missing; Err(problems) for an unreadable
/// or invalid file (a broken envkit.local.json is reported with its name, never ignored).
pub fn load(root: &std::path::Path) -> Result<Option<Loaded>, Vec<String>> {
    let read = |name: &str| match std::fs::read_to_string(root.join(name)) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(20) => Ok(None),
        Err(e) => Err(vec![format!("{name} could not be read: {e}")]),
    };
    let Some(text) = read(CONFIG_FILE)? else { return Ok(None) };
    let local_text = read(LOCAL_FILE)?;
    let parsed = parse(&text, false);
    let parsed_local = local_text.as_deref().map(|t| parse(t, true));
    let mut errors: Vec<String> = parsed.as_ref().err().cloned().unwrap_or_default();
    if let Some(Err(e)) = &parsed_local {
        errors.extend(e.iter().map(|e| if e.starts_with(LOCAL_FILE) { e.clone() } else { format!("{LOCAL_FILE}: {e}") }));
    }
    let base = match parsed {
        Ok(c) if errors.is_empty() => c,
        _ => return Err(errors),
    };
    let Some(Ok(local)) = parsed_local else { return Ok(Some(Loaded { config: base, local_keys: BTreeSet::new(), local_present: false })) };
    let (config, local_keys) = merge(&base, &local);
    // A local hook may name a shared task (and vice versa): check the result.
    let refs = reference_errors(&config);
    if !refs.is_empty() {
        return Err(refs.into_iter().map(|e| format!("{LOCAL_FILE}: {e}")).collect());
    }
    Ok(Some(Loaded { config, local_keys, local_present: true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn errors_of(doc: Value) -> Vec<String> {
        parse(&doc.to_string(), false).err().unwrap_or_default()
    }

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    fn full_example() -> Value {
        json!({
            "$schema": "https://envkit.net/schema/envkit.json",
            "schema": 1, "name": "shop", "php": "8.3", "node": "22", "web_server": "nginx", "domain": "shop.test",
            "aliases": ["admin.shop.test", "*.shop.test"],
            "databases": [{ "engine": "mysql", "name": "shop" }, { "engine": "postgres", "name": "analytics" }],
            "scheduler": true,
            "queue_workers": [{ "label": "emails", "enabled": true, "connection": "redis", "queue": "emails,default", "tries": 3, "timeout": 60, "sleep": 3, "memory": 128, "maxJobs": 500, "processes": 2, "extraArgs": "--backoff=10" }],
            "processes": [{ "label": "vite", "command": "npm run dev", "enabled": true, "cwd": "frontend", "restart": "on-failure", "env": { "NODE_ENV": "development" } }]
        })
    }

    #[test]
    fn accepts_every_key() {
        let c = parse(&full_example().to_string(), false).unwrap();
        assert_eq!(c.schema, 1);
        assert_eq!(c.name.as_deref(), Some("shop"));
        assert_eq!(c.php.as_deref(), Some("8.3"));
        assert_eq!(c.node.as_deref(), Some("22"));
        assert_eq!(c.web_server.as_deref(), Some("nginx"));
        assert_eq!(c.domain.as_deref(), Some("shop.test"));
        assert_eq!(c.aliases, Some(vec!["admin.shop.test".into(), "*.shop.test".into()]));
        assert_eq!(c.databases, Some(vec![Database { engine: "mysql".into(), name: "shop".into() }, Database { engine: "postgres".into(), name: "analytics".into() }]));
        assert_eq!(c.scheduler, Some(true));
        assert_eq!(Value::Object(c.queue_workers.unwrap()[0].clone()), full_example()["queue_workers"][0]);
        assert_eq!(Value::Object(c.processes.unwrap()[0].clone()), full_example()["processes"][0]);
    }

    #[test]
    fn invalid_json_bom_and_schema() {
        let e = parse("{ \"schema\": 1,", false).unwrap_err();
        assert_eq!(e.len(), 1);
        assert!(e[0].starts_with("envkit.json is not valid JSON: "), "{e:?}");
        assert!(parse("\u{feff}{\"schema\":1}", false).is_ok());
        assert_eq!(errors_of(json!({})), ["schema: required (use 1, or 2 when \"php\" lists extensions or ini)"]);
        assert_eq!(errors_of(json!({ "schema": 1.5 })), ["schema: expected an integer, got 1.5"]);
        assert_eq!(errors_of(json!({ "schema": 5, "futureKey": true })), ["schema: this file needs a newer EnvKit (schema 5)"]);
    }

    #[test]
    fn services_need_schema_4_and_merge_with_the_local_file() {
        let file = |schema: i64| json!({ "schema": schema, "services": { "redis": { "version": "7.4", "port": 6379, "auth": true }, "bogus": {} } });
        for schema in 1..4 {
            assert_eq!(errors_of(file(schema)), ["services: needs \"schema\": 4"]);
        }
        let base = validate(&file(4), false).unwrap();
        assert_eq!(base.services.as_ref().unwrap().len(), 1);
        assert_eq!(base.ignored, ["services.redis.auth", "services.bogus"]);
        // Files without the section read as before, at every schema.
        for schema in 1..=4 {
            let c = validate(&json!({ "schema": schema, "name": "shop" }), false).unwrap();
            assert_eq!((c.services, c.ignored.len()), (None, 0));
        }
        let local = validate(&json!({ "services": { "redis": { "port": 6390 }, "x": {} } }), true).unwrap();
        let (merged, keys) = merge(&base, &local);
        let redis = &merged.services.unwrap()[0];
        assert_eq!((redis.version.as_deref(), redis.port), (Some("7.4"), Some(6390)));
        assert!(keys.contains("service:redis"));
        assert_eq!(merged.ignored.last().unwrap(), "envkit.local.json: services.x");
    }

    #[test]
    fn unknown_keys_and_worker_mode() {
        assert_eq!(errors_of(json!({ "schema": 1, "unknownKey": 1 })), ["unknownKey: unknown field"]);
        assert_eq!(errors_of(json!({ "schema": 1, "queue_workers": [{ "label": "a", "tries_count": 3 }] })), ["queue_workers[0].tries_count: unknown field"]);
        let c = parse(&json!({ "schema": 1, "queue_workers": [{ "label": "a", "mode": "listen" }] }).to_string(), false).unwrap();
        assert_eq!(c.queue_workers.unwrap()[0]["mode"], "listen");
        assert_eq!(errors_of(json!({ "schema": 1, "queue_workers": [{ "label": "a", "mode": "horizon" }] })), ["queue_workers[0].mode: expected \"work\" | \"listen\", got \"horizon\""]);
    }

    #[test]
    fn collects_every_wrong_type() {
        assert_eq!(
            errors_of(json!({ "schema": 1, "php": 8.3, "aliases": "a.test", "scheduler": "yes" })),
            ["php: expected a string, got 8.3", "aliases: expected an array, got \"a.test\"", "scheduler: expected true or false, got \"yes\""]
        );
    }

    #[test]
    fn versions_hostnames_databases() {
        for php in ["8", "8.3", "8.3.30"] {
            assert_eq!(errors_of(json!({ "schema": 1, "php": php })), Vec::<String>::new());
        }
        assert_eq!(errors_of(json!({ "schema": 1, "php": "v8.3" })), ["php: expected a version like \"8.3\" or \"8.3.30\", got \"v8.3\""]);
        assert_eq!(errors_of(json!({ "schema": 1, "php": "8.3.x" })).len(), 1);
        assert_eq!(errors_of(json!({ "schema": 1, "domain": "*.shop.test" })), ["domain: invalid hostname \"*.shop.test\""]);
        assert_eq!(errors_of(json!({ "schema": 1, "aliases": ["*.shop.test"] })), Vec::<String>::new());
        assert_eq!(errors_of(json!({ "schema": 1, "aliases": ["*.*.x"] })), ["aliases[0]: invalid hostname \"*.*.x\""]);
        assert_eq!(errors_of(json!({ "schema": 1, "databases": [{ "engine": "sqlite", "name": "x" }] })), ["databases[0].engine: expected \"mysql\" | \"postgres\" | \"mongodb\", got \"sqlite\""]);
        assert_eq!(errors_of(json!({ "schema": 1, "databases": [{ "engine": "mysql", "name": "my db" }] })).len(), 1);
        assert_eq!(
            errors_of(json!({ "schema": 1, "databases": [{ "engine": "mysql", "name": "shop" }, { "engine": "mysql", "name": "shop" }, { "engine": "postgres", "name": "shop" }] })),
            ["databases[1]: duplicate database \"shop\" for mysql"]
        );
    }

    #[test]
    fn labels_and_processes() {
        assert_eq!(errors_of(json!({ "schema": 1, "queue_workers": [{ "label": "Emails" }, { "label": "emails" }] })), ["queue_workers[1].label: duplicate queue worker label \"emails\""]);
        assert_eq!(
            errors_of(json!({ "schema": 1, "processes": [
                { "label": "a", "command": "npm run\ndev" },
                { "label": "b", "command": "x", "restart": "sometimes" },
                { "label": "c", "command": "x", "cwd": "../x" },
                { "label": "d", "command": "x", "env": { "PORT": 3000 } }
            ] })),
            [
                "processes[0].command: must not contain newlines",
                "processes[1].restart: expected \"always\" | \"on-failure\" | \"never\", got \"sometimes\"",
                "processes[2].cwd: must stay inside the project root",
                "processes[3].env.PORT: expected a string, got 3000",
            ]
        );
        // A 64-character worker label is fine (the engine's own limit).
        let long = format!("w{}", "x".repeat(63));
        assert_eq!(errors_of(json!({ "schema": 1, "queue_workers": [{ "label": long }] })), Vec::<String>::new());
    }

    #[test]
    fn php_object_form() {
        let c = parse(&json!({ "schema": 2, "php": { "version": "8.3", "extensions": ["intl", "PDO_PGSQL", "intl"], "ini": { "memory_limit": "512M", "display_errors": false, "max_execution_time": 120 } } }).to_string(), false).unwrap();
        assert_eq!(
            c,
            ProjectConfig {
                schema: 2,
                php: Some("8.3".into()),
                php_extensions: Some(vec!["intl".into(), "pdo_pgsql".into()]),
                php_ini: Some(vec![("memory_limit".into(), "512M".into()), ("display_errors".into(), "Off".into()), ("max_execution_time".into(), "120".into())]),
                ..Default::default()
            }
        );
        assert_eq!(parse(r#"{"schema":1,"php":"8.3"}"#, false).unwrap(), ProjectConfig { schema: 1, php: Some("8.3".into()), ..Default::default() });
        assert_eq!(parse(r#"{"schema":2,"php":"8.3"}"#, false).unwrap(), ProjectConfig { schema: 2, php: Some("8.3".into()), ..Default::default() });
        assert_eq!(errors_of(json!({ "schema": 1, "php": { "version": "8.3" } })), ["php: the object form (version, extensions, ini) needs \"schema\": 2"]);
        assert_eq!(
            errors_of(json!({ "schema": 2, "php": { "versions": "8.3", "extensions": ["in tl", 7], "ini": { "bad key": "1", "memory_limit": "", "upload": { "a": 1 }, "x.y": "a\nb", "upload2": "2", "UPLOAD2": "3" } } })),
            [
                "php.versions: unknown field",
                "php.extensions[0]: invalid extension name \"in tl\" (letters, digits and _, as in \"pdo_mysql\")",
                "php.extensions[1]: expected a string, got 7",
                "php.ini.bad key: invalid php.ini setting name \"bad key\"",
                "php.ini.memory_limit: must not be empty",
                "php.ini.upload: expected a string, number or true/false, got an object",
                "php.ini.x.y: must not contain newlines",
                "php.ini.UPLOAD2: duplicate php.ini setting \"UPLOAD2\"",
            ]
        );
    }

    #[test]
    fn managed_ini_keys() {
        for key in ["auto_prepend_file", "OPCACHE.FILE_CACHE", "extension", "xdebug.mode", "curl.cainfo"] {
            assert!(is_managed_ini_key(key), "{key}");
        }
        assert!(!is_managed_ini_key("memory_limit"));
        assert!(!is_managed_ini_key("opcache.enable"));
    }

    #[test]
    fn local_file_may_leave_schema_out() {
        assert_eq!(parse(r#"{"php":{"ini":{"memory_limit":"1G"}}}"#, true).unwrap(), ProjectConfig { schema: SCHEMA, php_ini: Some(vec![("memory_limit".into(), "1G".into())]), ..Default::default() });
        assert!(parse("{", true).unwrap_err()[0].starts_with("envkit.local.json is not valid JSON"));
    }

    #[test]
    fn merge_local_over_shared() {
        let base = ProjectConfig {
            schema: 1,
            php: Some("8.3".into()),
            domain: Some("shop.test".into()),
            aliases: Some(vec!["a.shop.test".into()]),
            databases: Some(vec![Database { engine: "mysql".into(), name: "shop".into() }]),
            php_extensions: Some(vec!["intl".into()]),
            php_ini: Some(vec![("memory_limit".into(), "256M".into()), ("date.timezone".into(), "UTC".into())]),
            queue_workers: Some(vec![obj(json!({ "label": "emails", "queue": "emails", "tries": 3 }))]),
            processes: Some(vec![obj(json!({ "label": "vite", "command": "npm run dev", "env": { "A": "1", "B": "2" } }))]),
            ..Default::default()
        };
        let over = ProjectConfig {
            schema: 2,
            php: Some("8.4".into()),
            aliases: Some(vec!["a.shop.test".into(), "b.shop.test".into()]),
            databases: Some(vec![Database { engine: "mysql".into(), name: "shop".into() }, Database { engine: "postgres".into(), name: "logs".into() }]),
            php_extensions: Some(vec!["intl".into(), "redis".into()]),
            php_ini: Some(vec![("MEMORY_LIMIT".into(), "1G".into())]),
            queue_workers: Some(vec![obj(json!({ "label": "EMAILS", "enabled": false }))]),
            processes: Some(vec![obj(json!({ "label": "reverb", "command": "php artisan reverb:start" })), obj(json!({ "label": "vite", "command": "npm run dev", "env": { "B": "x" } }))]),
            ..Default::default()
        };
        let (c, keys) = merge(&base, &over);
        assert_eq!(c.schema, 2);
        assert_eq!(c.php.as_deref(), Some("8.4"));
        assert_eq!(c.domain.as_deref(), Some("shop.test"));
        assert_eq!(c.aliases, Some(vec!["a.shop.test".into(), "b.shop.test".into()]));
        assert_eq!(c.databases.as_ref().map(Vec::len), Some(2));
        assert_eq!(c.php_extensions, Some(vec!["intl".into(), "redis".into()]));
        let ini: Map<String, Value> = c.php_ini.clone().unwrap().into_iter().map(|(k, v)| (k, Value::from(v))).collect();
        assert_eq!(Value::Object(ini), json!({ "memory_limit": "1G", "date.timezone": "UTC" }));
        assert_eq!(Value::Object(c.queue_workers.clone().unwrap()[0].clone()), json!({ "label": "emails", "queue": "emails", "tries": 3, "enabled": false }));
        let procs: Vec<Value> = c.processes.clone().unwrap().into_iter().map(Value::Object).collect();
        assert_eq!(procs, [json!({ "label": "vite", "command": "npm run dev", "env": { "A": "1", "B": "x" } }), json!({ "label": "reverb", "command": "php artisan reverb:start" })]);
        let want: BTreeSet<String> = ["php", "aliases", "alias:b.shop.test", "database:postgres:logs", "php_extension:redis", "php_ini:memory_limit", "queue_worker:emails", "process:vite", "process:reverb"].iter().map(|s| s.to_string()).collect();
        assert_eq!(keys, want);
    }

    #[test]
    fn merge_that_adds_nothing() {
        let base = ProjectConfig { schema: 1, php: Some("8.3".into()), aliases: Some(vec!["a.test".into()]), ..Default::default() };
        let (c, keys) = merge(&base, &ProjectConfig { schema: 2, aliases: Some(vec!["a.test".into()]), ..Default::default() });
        assert_eq!(c, ProjectConfig { schema: 2, ..base });
        assert!(keys.is_empty());
    }

    #[test]
    fn tasks_and_hooks() {
        let c = parse(
            &json!({ "schema": 3, "tasks": {
                "setup": { "description": "Install and migrate", "commands": ["composer install", "php artisan migrate"], "cwd": "app", "timeout": 900 },
                "assets": "npm run build",
                "check": ["php -v", "node -v"]
            }, "hooks": { "post-setup": ["setup", "assets", "setup"] } })
            .to_string(),
            false,
        )
        .unwrap();
        let names: Vec<&str> = c.tasks.iter().flatten().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["setup", "assets", "check"]);
        assert_eq!(c.tasks.as_ref().unwrap()[0], Task { name: "setup".into(), description: Some("Install and migrate".into()), commands: vec!["composer install".into(), "php artisan migrate".into()], cwd: Some("app".into()), timeout: Some(900) });
        assert_eq!(c.hooks, Some(vec![("post-setup".to_string(), vec!["setup".to_string(), "assets".to_string()])]));
        assert_eq!(errors_of(json!({ "schema": 2, "tasks": { "a": "x" }, "hooks": {} })), ["tasks: needs \"schema\": 3", "hooks: needs \"schema\": 3"]);
        assert_eq!(
            errors_of(json!({ "schema": 3, "tasks": {
                "Bad Name": "x", "empty": [], "multi": "a\nb", "typed": 42,
                "obj": { "commands": ["ok"], "cwd": "../outside", "timeout": 0, "shell": "bash", "description": "" },
                "nocmd": { "description": "nothing to run" }
            } })),
            [
                "tasks.Bad Name: invalid task name \"Bad Name\" — use lowercase letters, digits, - and _ (at most 40)",
                "tasks.empty: must list at least one command",
                "tasks.multi: must not contain newlines (list each command separately)",
                "tasks.typed: expected a command string or an array of them, got 42",
                "tasks.obj.shell: unknown field",
                "tasks.obj.description: must not be empty",
                "tasks.obj.cwd: must stay inside the project root",
                "tasks.obj.timeout: must be between 1 and 86400",
                "tasks.nocmd.commands: required",
            ]
        );
        assert_eq!(
            errors_of(json!({ "schema": 3, "tasks": { "setup": "x" }, "hooks": { "pre-start": ["setup"], "weird": [] } })),
            ["hooks.pre-start: not supported yet (supported: \"post-setup\") — run the task by hand instead", "hooks.weird: unknown hook (supported: \"post-setup\")"]
        );
        assert_eq!(errors_of(json!({ "schema": 3, "tasks": { "setup": "x" }, "hooks": { "post-setup": ["seed"] } })), ["hooks.post-setup[0]: no task named \"seed\" in \"tasks\""]);
    }

    #[test]
    fn local_hook_may_name_a_shared_task() {
        let base = parse(r#"{"schema":3,"tasks":{"setup":"composer install"}}"#, false).unwrap();
        let local = parse(r#"{"hooks":{"post-setup":["setup"]},"tasks":{"seed":"php artisan db:seed"}}"#, true).unwrap();
        let (c, keys) = merge(&base, &local);
        assert!(reference_errors(&c).is_empty());
        assert_eq!(c.tasks.iter().flatten().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["setup", "seed"]);
        assert_eq!(c.hook("post-setup"), ["setup"]);
        assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["hook:post-setup", "task:seed"]);
    }

    #[test]
    fn logs_need_schema_3_and_stay_inside() {
        assert_eq!(parse(r#"{"schema":3,"logs":["var/log/*.log","./logs/app.txt"]}"#, false).unwrap().logs, Some(vec!["var/log/*.log".into(), "logs/app.txt".into()]));
        assert_eq!(errors_of(json!({ "schema": 2, "logs": ["a.log"] })), ["logs: needs \"schema\": 3"]);
        let e = errors_of(json!({ "schema": 3, "logs": ["ok.log", "../../.ssh/id_rsa.log"] }));
        assert!(e[0].starts_with("logs[1]"), "{e:?}");
        assert!(parse(r#"{"schema":3,"logs":[".env"]}"#, false).is_err());
        let (c, _) = merge(&ProjectConfig { schema: 1, logs: Some(vec!["a.log".into()]), ..Default::default() }, &ProjectConfig { schema: 1, logs: Some(vec!["b.log".into(), "a.log".into()]), ..Default::default() });
        assert_eq!(c.logs, Some(vec!["a.log".into(), "b.log".into()]));
    }

    #[test]
    fn an_export_parses_back() {
        let site = crate::settings::config::site_from_json(&json!({
            "name": "shop", "root": "/p/shop", "php_version": "8.3.1", "aliases": ["a.test"], "scheduler": { "enabled": true },
            "queue_workers": [{ "id": "w1", "label": "default", "enabled": true, "queue": "default", "tries": 3, "processes": 1 }],
            "processes": [{ "id": "p1", "label": "vite", "command": "npm run dev", "enabled": true, "restart": "always", "env": { "TOKEN": "x" } }],
            "log_paths": ["storage/logs/x.log"]
        }))
        .unwrap();
        let files = crate::sites::project_config::Files { php_extensions: vec!["redis".into()], ..Default::default() };
        let c = parse(&crate::sites::project_config::export(&site, &files), false).unwrap();
        assert_eq!((c.schema, c.php.as_deref(), c.php_extensions.clone()), (3, Some("8.3"), Some(vec!["redis".to_string()])));
        assert_eq!(c.processes.unwrap()[0]["env"], json!({ "TOKEN": "" }));
    }

    #[test]
    fn load_reads_and_merges_both_files() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Ok(None));
        std::fs::write(dir.path().join(CONFIG_FILE), r#"{"schema":3,"php":"8.3","tasks":{"setup":"x"}}"#).unwrap();
        let l = load(dir.path()).unwrap().unwrap();
        assert!(!l.local_present && l.local_keys.is_empty());
        std::fs::write(dir.path().join(LOCAL_FILE), r#"{"php":"8.4","hooks":{"post-setup":["setup"]}}"#).unwrap();
        let l = load(dir.path()).unwrap().unwrap();
        assert_eq!((l.config.php.as_deref(), l.local_present), (Some("8.4"), true));
        std::fs::write(dir.path().join(LOCAL_FILE), r#"{"hooks":{"post-setup":["nope"]}}"#).unwrap();
        assert_eq!(load(dir.path()), Err(vec!["envkit.local.json: hooks.post-setup[0]: no task named \"nope\" in \"tasks\"".to_string()]));
        std::fs::write(dir.path().join(LOCAL_FILE), r#"{"bogus":1}"#).unwrap();
        assert_eq!(load(dir.path()), Err(vec!["envkit.local.json: bogus: unknown field".to_string()]));
    }
}
