//! Laravel queue workers and the scheduler (Electron's queue-workers.ts and
//! site-processes/queue.ts): the stored shape, its validation, and the command each runs.
//! Workers are kept in sites.json `queue_workers` as Electron writes them (camelCase keys).

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

const MAX_PROCESSES: u64 = 10;
const MAX_EXTRA_ARGS: usize = 500;

/// "Worker 1", "Worker 2", … the first not in `existing` (case-insensitive).
pub fn next_label(existing: &[String]) -> String {
    let taken: Vec<String> = existing.iter().map(|l| l.trim().to_lowercase()).collect();
    (1..).map(|n| format!("Worker {n}")).find(|c| !taken.contains(&c.to_lowercase())).unwrap_or_default()
}

/// 8 hex characters (Electron: the first 8 of a random UUID).
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    format!("{:08x}", h.finish() as u32)
}

fn valid_label(l: &str) -> bool {
    let mut c = l.chars();
    l.chars().count() <= 64 && c.next().is_some_and(|f| f.is_ascii_alphanumeric()) && c.all(|x| x.is_ascii_alphanumeric() || " _.-".contains(x))
}

fn optional_number(raw: &Map<String, Value>, field: &str) -> Result<Option<Value>, String> {
    match raw.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) if n.as_f64().is_some_and(|f| f.is_finite() && f >= 0.0) => Ok(Some(Value::Number(n.clone()))),
        Some(_) => Err(format!("{field} must be a non-negative number")),
    }
}

fn text(raw: &Map<String, Value>, k: &str) -> Option<String> {
    raw.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// normalizeQueueWorkers: validated, defaults filled, keys Electron leaves out omitted.
pub fn normalize(workers: &[Value]) -> Result<Vec<Value>, String> {
    let (mut labels, mut ids): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut out = vec![];
    for raw in workers.iter().filter_map(Value::as_object) {
        let label = text(raw, "label").unwrap_or_else(|| next_label(&labels));
        if !valid_label(&label) {
            return Err(format!("Invalid queue worker label \"{label}\" — use letters, digits, spaces, dots, dashes, underscores"));
        }
        if labels.iter().any(|l| l.eq_ignore_ascii_case(&label)) {
            return Err(format!("Duplicate queue worker label: {label}"));
        }
        labels.push(label.clone());
        let id = text(raw, "id").unwrap_or_else(new_id);
        if ids.contains(&id) {
            return Err(format!("Duplicate queue worker id: {id}"));
        }
        ids.push(id.clone());
        let mut w = Map::new();
        w.insert("id".into(), json!(id));
        w.insert("label".into(), json!(label));
        w.insert("enabled".into(), json!(raw.get("enabled") == Some(&Value::Bool(true))));
        if raw.get("mode").and_then(Value::as_str) == Some("listen") {
            w.insert("mode".into(), json!("listen"));
        }
        for k in ["connection", "queue"] {
            if let Some(v) = text(raw, k) {
                w.insert(k.into(), json!(v));
            }
        }
        for k in ["tries", "timeout", "sleep", "memory", "maxJobs"] {
            if let Some(v) = optional_number(raw, k)? {
                w.insert(k.into(), v);
            }
        }
        let processes = raw.get("processes").and_then(Value::as_f64).filter(|f| f.is_finite()).map(|f| (f.floor().max(1.0) as u64).min(MAX_PROCESSES)).unwrap_or(1);
        w.insert("processes".into(), json!(processes));
        if let Some(extra) = raw.get("extraArgs").filter(|v| !v.is_null()) {
            let extra = extra.as_str().map(str::to_string).unwrap_or_else(|| extra.to_string());
            let extra = extra.trim();
            if extra.contains(['\r', '\n']) {
                return Err("extraArgs must not contain newlines".into());
            }
            if extra.chars().count() > MAX_EXTRA_ARGS {
                return Err(format!("extraArgs must be at most {MAX_EXTRA_ARGS} characters"));
            }
            if !extra.is_empty() {
                w.insert("extraArgs".into(), json!(extra));
            }
        }
        out.push(Value::Object(w));
    }
    Ok(out)
}

/// A new process becomes enabled (Electron's enablesNewProcess): an enabled worker whose id
/// wasn't enabled before.
pub fn enables_new_process(current: &[Value], next: &[Value]) -> bool {
    let was_on = |id: &Value| current.iter().any(|w| w["id"] == *id && w["enabled"] == true);
    next.iter().any(|w| w["enabled"] == true && !was_on(&w["id"]))
}

/// splitArgs: whitespace-separated, double quotes group (and are dropped).
pub fn split_args(input: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (vec![], String::new(), false);
    for ch in input.chars() {
        if ch == '"' {
            quoted = !quoted;
        } else if !quoted && ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

const QUEUE_WORK_ONLY_FLAGS: &[&str] = &["--max-jobs", "--max-time", "--stop-when-empty", "--once", "--daemon"];

fn num(v: &Value) -> Option<String> {
    let f = v.as_f64().filter(|f| *f >= 0.0)?;
    Some(if f.fract() == 0.0 { format!("{}", f as i64) } else { f.to_string() })
}

/// buildQueueWorkArgs.
pub fn queue_args(worker: &Value) -> Vec<String> {
    let listen = worker["mode"] == "listen";
    let mut args = vec!["artisan".to_string(), if listen { "queue:listen" } else { "queue:work" }.to_string()];
    if let Some(c) = worker["connection"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        args.push(c.to_string());
    }
    if let Some(q) = worker["queue"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        args.push(format!("--queue={q}"));
    }
    for k in ["tries", "timeout", "sleep", "memory"] {
        if let Some(n) = num(&worker[k]) {
            args.push(format!("--{k}={n}"));
        }
    }
    if !listen && worker["maxJobs"].as_f64().is_some_and(|f| f > 0.0) {
        args.push(format!("--max-jobs={}", num(&worker["maxJobs"]).unwrap_or_default()));
    }
    if let Some(extra) = worker["extraArgs"].as_str().filter(|s| !s.trim().is_empty()) {
        let extra = split_args(extra);
        args.extend(extra.into_iter().filter(|a| !listen || !QUEUE_WORK_ONLY_FLAGS.contains(&a.split('=').next().unwrap_or(""))));
    }
    args
}

/// queueWorkerSignature: a worker restarts only when something it runs with changed.
pub fn worker_signature(php: Option<&str>, worker: &Value) -> String {
    json!({
        "php": php.unwrap_or(""), "mode": worker["mode"].as_str().unwrap_or("work"), "connection": worker["connection"], "queue": worker["queue"],
        "tries": worker["tries"], "timeout": worker["timeout"], "sleep": worker["sleep"], "memory": worker["memory"], "maxJobs": worker["maxJobs"],
        "processes": worker["processes"].as_u64().unwrap_or(1), "extraArgs": worker["extraArgs"], "enabled": worker["enabled"] == true,
    })
    .to_string()
}

/// `schedule:work` exists from Laravel 8 (its command class is in vendor/).
pub fn supports_schedule_work(app: &Path) -> bool {
    app.join("vendor/laravel/framework/src/Illuminate/Console/Scheduling/ScheduleWorkCommand.php").exists()
}

/// buildSchedulerSpawn: `php artisan schedule:work`, or `schedule:run` every 60 s through the
/// platform shell on an app without it. On Windows the loop runs in cmd.exe, not PowerShell:
/// Windows PowerShell clears SEM_NOGPFAULTERRORBOX for what it starts, so a php.exe crash under
/// it got a modal "has stopped working" box nobody sees (envkit_platform::error_mode).
pub fn scheduler_command(php: &Path, ini: Option<&Path>, app: &Path) -> (PathBuf, Vec<String>) {
    let mut php_args: Vec<String> = ini.map(|i| vec!["-c".to_string(), i.to_string_lossy().into_owned()]).unwrap_or_default();
    if supports_schedule_work(app) {
        php_args.extend(["artisan".into(), "schedule:work".into()]);
        return (php.to_path_buf(), php_args);
    }
    if cfg!(windows) {
        return crate::base::process::shell_program(&windows_schedule_loop(php, &php_args));
    }
    let php = php.to_string_lossy();
    let ini = php_args.iter().map(|a| format!(" \"{a}\"")).collect::<String>();
    (PathBuf::from("/bin/sh"), vec!["-c".into(), format!("while true; do \"{php}\"{ini} artisan schedule:run; sleep 60; done")])
}

/// The cmd.exe line for `schedule:run` every 60 s: an endless `for /l`, ping as the sleep
/// (`timeout` refuses a redirected stdin).
fn windows_schedule_loop(php: &Path, php_args: &[String]) -> String {
    use crate::base::process::cmd_word;
    let ini = php_args.iter().map(|a| format!(" {}", cmd_word(a))).collect::<String>();
    format!("for /l %i in (0,0,1) do @({}{ini} artisan schedule:run & ping -n 61 127.0.0.1 >nul 2>&1)", cmd_word(&php.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows PowerShell clears SEM_NOGPFAULTERRORBOX for what it starts: the schedule:run
    /// loop runs in cmd.exe, which keeps EnvKit's quiet error mode for php.exe.
    #[test]
    fn the_windows_schedule_loop_runs_php_from_cmd_not_powershell() {
        let line = windows_schedule_loop(Path::new(r"C:\envkit\php 8.4\php.exe"), &["-c".into(), r"C:\envkit\php.ini".into()]);
        assert_eq!(line, r#"for /l %i in (0,0,1) do @("C:\envkit\php 8.4\php.exe" "-c" "C:\envkit\php.ini" artisan schedule:run & ping -n 61 127.0.0.1 >nul 2>&1)"#);
        let t = tempfile::tempdir().unwrap();
        let (program, args) = scheduler_command(Path::new("php"), None, t.path());
        if cfg!(windows) {
            assert!(!program.to_string_lossy().to_lowercase().contains("powershell"), "{program:?}");
            assert_eq!(&args[..3], &["/d", "/s", "/c"]);
            assert!(args[3].contains("artisan schedule:run"), "{args:?}");
        } else {
            assert_eq!(program, PathBuf::from("/bin/sh"));
        }
    }

    #[test]
    fn normalizes_like_electron() {
        let w = normalize(&[
            json!({ "label": "", "enabled": true, "processes": 25, "queue": " emails ", "tries": 3, "extraArgs": "  --max-time=60  " }),
            json!({ "id": "abc", "label": "Mail", "mode": "listen", "processes": 0.4, "connection": "", "maxJobs": null }),
            json!({ "label": "", "processes": "two" }),
        ])
        .unwrap();
        assert_eq!(w[0], json!({ "id": w[0]["id"], "label": "Worker 1", "enabled": true, "queue": "emails", "tries": 3, "processes": 10, "extraArgs": "--max-time=60" }));
        assert_eq!(w[0]["id"].as_str().unwrap().len(), 8);
        assert_eq!(w[1], json!({ "id": "abc", "label": "Mail", "enabled": false, "mode": "listen", "processes": 1 }));
        assert_eq!(w[2]["label"], "Worker 2");
        assert_eq!(w[2]["processes"], 1);
        assert!(normalize(&[json!({ "label": "a" }), json!({ "label": "A" })]).unwrap_err().starts_with("Duplicate queue worker label: A"));
        assert!(normalize(&[json!({ "id": "x", "label": "a" }), json!({ "id": "x", "label": "b" })]).unwrap_err().starts_with("Duplicate queue worker id: x"));
        assert!(normalize(&[json!({ "label": "-bad" })]).unwrap_err().starts_with("Invalid queue worker label \"-bad\""));
        assert_eq!(normalize(&[json!({ "label": "a", "tries": -1 })]).unwrap_err(), "tries must be a non-negative number");
        assert_eq!(normalize(&[json!({ "label": "a", "extraArgs": "a\nb" })]).unwrap_err(), "extraArgs must not contain newlines");
        assert!(normalize(&[]).unwrap().is_empty());
    }

    #[test]
    fn work_and_listen_args() {
        let w = json!({ "connection": "redis", "queue": "high,default", "tries": 3, "timeout": 60, "sleep": 3, "memory": 128, "maxJobs": 500, "extraArgs": "--max-time=3600 --name=\"my worker\"" });
        assert_eq!(
            queue_args(&w),
            ["artisan", "queue:work", "redis", "--queue=high,default", "--tries=3", "--timeout=60", "--sleep=3", "--memory=128", "--max-jobs=500", "--max-time=3600", "--name=my worker"]
        );
        let mut l = w.clone();
        l["mode"] = json!("listen");
        assert_eq!(queue_args(&l), ["artisan", "queue:listen", "redis", "--queue=high,default", "--tries=3", "--timeout=60", "--sleep=3", "--memory=128", "--name=my worker"]);
        assert_eq!(queue_args(&json!({})), ["artisan", "queue:work"]);
    }

    #[test]
    fn new_processes_and_labels() {
        assert!(enables_new_process(&[json!({ "id": "a", "enabled": false })], &[json!({ "id": "a", "enabled": true })]));
        assert!(!enables_new_process(&[json!({ "id": "a", "enabled": true })], &[json!({ "id": "a", "enabled": true })]));
        assert_eq!(next_label(&["worker 1".into(), "Worker 3".into()]), "Worker 2");
        assert_ne!(new_id(), new_id());
    }
}
