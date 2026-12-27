//! Why a service won't start (a port of src/engine/service-doctor.ts): the MCP tools
//! `diagnose_service` (read-only) and `repair_service` (the engine applies the fixes). The checks
//! and messages are the Electron app's; the probe comes from the service's launch spec.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// What is known about a service before diagnosing it (Electron's ServiceProbe).
#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub service: String,
    pub port: Option<u16>,
    pub binary: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub pid_path: Option<PathBuf>,
    /// The pid EnvKit runs this service as, while it runs.
    pub own_pid: Option<u32>,
    pub log_tail: String,
}

/// The OS answers the diagnosis needs, injectable for tests.
pub struct Os<'a> {
    /// Pids listening on a port; `Err` = the port scan failed.
    pub port_pids: &'a dyn Fn(u16) -> Result<Vec<u32>, String>,
    pub is_alive: &'a dyn Fn(u32) -> bool,
    /// Executable file name of a pid.
    pub exe_name: &'a dyn Fn(u32) -> Option<String>,
    /// The system's own web server on a port whose holder has no visible pid (Linux).
    pub system_server: &'a dyn Fn(u16) -> Option<crate::os::system_server::SystemServer>,
}

/// Electron's LOG_PATTERNS, as lowercase alternatives (`bind` … `fail` is in order on one line).
fn log_kind(tail: &str) -> Vec<(&'static str, &'static str)> {
    let t = tail.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| t.contains(w));
    let bind_fail = t.lines().any(|l| l.find("bind").is_some_and(|i| l[i..].contains("fail")));
    let mut out = vec![];
    if any(&["address already in use", "already in use"]) || bind_fail {
        out.push(("port-conflict", "port already in use"));
    }
    if any(&["not writable", "permission denied", "can't open the", "cant open the", "cannot create", "access is denied"]) {
        out.push(("missing-datadir", "data directory not writable"));
    }
    if any(&["can't open config", "cant open config", "fatal config", "bad directive", "unknown directive", "invalid argument"]) {
        out.push(("missing-config", "configuration error"));
    }
    out
}

/// Inspect a service and list the problems blocking it (no changes made). `label`: its name.
pub fn diagnose(p: &Probe, label: &str, os: &Os) -> Value {
    let mut issues: Vec<Value> = vec![];
    let has = |issues: &[Value], kind: &str| issues.iter().any(|i| i["kind"] == kind);
    let shown = |p: &Path| p.display().to_string();
    if let Some(b) = p.binary.as_deref().filter(|b| !b.exists()) {
        issues.push(json!({ "kind": "missing-binary", "message": format!("binary not found: {}", shown(b)), "fixable": false }));
    }
    if let Some(c) = p.config_path.as_deref().filter(|c| !c.exists()) {
        issues.push(json!({ "kind": "missing-config", "message": format!("config not found: {}", shown(c)), "fixable": true }));
    }
    if let Some(d) = p.data_dir.as_deref().filter(|d| !d.exists()) {
        issues.push(json!({ "kind": "missing-datadir", "message": format!("data directory missing: {}", shown(d)), "fixable": true }));
    }

    let mut running = false;
    if let Some(port) = p.port {
        match (os.port_pids)(port) {
            Err(_) => issues.push(json!({
                "kind": "port-unchecked",
                "message": format!("could not check port {port} (the port scan failed); whether {} is running is unknown", p.service),
                "fixable": false, "port": port,
            })),
            Ok(pids) if pids.is_empty() => {}
            // Ours: EnvKit runs it (the listener may be a child of the pid it started, as with
            // pg_ctl's restricted launcher on Windows).
            Ok(_) if p.own_pid.is_some() => running = true,
            // 0: a program of another user.
            Ok(pids) if pids[0] == 0 => {
                let server = (os.system_server)(port);
                issues.push(json!({
                    "kind": "port-conflict",
                    "message": match &server {
                        Some(s) => format!("port {port} is held by {}, a system service", s.name),
                        None => format!("port {port} is held by a program of another user"),
                    },
                    "fixable": false, "port": port, "conflictPid": 0, "conflictProcess": server.as_ref().map(|s| s.name.clone()), "stopCommand": server.map(|s| s.stop_command()),
                }));
            }
            Ok(pids) => {
                let pid = pids[0];
                let name = (os.exe_name)(pid);
                issues.push(json!({
                    "kind": "port-conflict",
                    "message": format!("port {port} is held by {} (PID {pid})", name.clone().unwrap_or_else(|| "another process".into())),
                    "fixable": true, "port": port, "conflictPid": pid, "conflictProcess": name,
                }));
            }
        }
    }

    if !running {
        if let Some(pid) = p.pid_path.as_deref().and_then(crate::base::pid_file::read_pid) {
            if pid > 0 && !(os.is_alive)(pid) {
                issues.push(json!({ "kind": "stale-pid", "message": format!("stale PID file (process {pid} not running)"), "fixable": true }));
            }
        }
    }

    // Windows' application control (Smart App Control) refused a program or DLL: the log names
    // it (PHP's "Unable to load dynamic library ... (An Application Control policy has blocked
    // this file.)"), Env-Kit/envkit-releases#136.
    let tail = if p.service == "apache" { crate::os::app_control::unescape_bytes(&p.log_tail) } else { p.log_tail.as_str().into() };
    if crate::os::app_control::mentions_block(&tail) {
        let file = crate::os::app_control::blocked_file(&tail);
        issues.push(json!({ "kind": "app-control", "message": crate::os::app_control::hint(file.as_deref()), "fixable": false, "file": file }));
    }
    // The line the server named. Not while it runs: the log is of an earlier start.
    let read = |f: &Path| std::fs::read_to_string(f).ok();
    if let Some(r) = crate::services::config_error::find(&p.log_tail, p.config_path.as_deref(), &read).filter(|_| !running && !has(&issues, "missing-config")) {
        let message = crate::services::config_error::message(&r, label, &read);
        issues.push(json!({ "kind": "missing-config", "message": message, "fixable": false, "file": shown(&r.file), "line": r.line }));
    }
    for (kind, message) in log_kind(&p.log_tail) {
        if !has(&issues, kind) {
            issues.push(json!({ "kind": kind, "message": format!("log indicates {message}"), "fixable": kind != "log-error" }));
        }
    }
    json!({ "service": p.service, "running": running, "port": p.port, "issues": issues, "logTail": p.log_tail })
}

/// Arguments that name a file or folder: `--defaults-file=X`, `-c X` / a `*.conf` (config) and
/// `-D X` / `--datadir=X` (data folder).
pub fn paths_from_args(args: &[String]) -> (Option<PathBuf>, Option<PathBuf>) {
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let eq = |flag: &str| args.iter().find_map(|a| a.strip_prefix(flag)).map(PathBuf::from);
    let config = eq("--defaults-file=")
        .or_else(|| after("-c").filter(|p| p.extension().is_some_and(|e| e == "conf")))
        .or_else(|| args.iter().find(|a| a.ends_with(".conf") && !a.starts_with('-')).map(PathBuf::from));
    let data = after("-D").or_else(|| eq("--datadir="));
    (config, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os<'a>(pids: &'a dyn Fn(u16) -> Result<Vec<u32>, String>) -> Os<'a> {
        Os { port_pids: pids, is_alive: &|pid| pid == 1, exe_name: &|_| Some("nginx.exe".into()), system_server: &|_| None }
    }

    #[test]
    fn missing_files_conflict_and_stale_pid_like_electron() {
        let d = tempfile::tempdir().unwrap();
        let pid = d.path().join("redis.pid");
        std::fs::write(&pid, "999999\n").unwrap();
        let p = Probe {
            service: "redis".into(),
            port: Some(6379),
            binary: Some(d.path().join("redis-server")),
            config_path: Some(d.path().join("redis.conf")),
            data_dir: Some(d.path().join("data")),
            pid_path: Some(pid),
            own_pid: None,
            log_tail: "Warning: Could not create server TCP listening socket *:6379: bind: Address already in use".into(),
        };
        let r = diagnose(&p, "Redis", &os(&|_| Ok(vec![4321])));
        let kinds: Vec<&str> = r["issues"].as_array().unwrap().iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["missing-binary", "missing-config", "missing-datadir", "port-conflict", "stale-pid"]);
        assert_eq!(r["issues"][3]["message"], "port 6379 is held by nginx.exe (PID 4321)");
        assert_eq!(r["issues"][3]["conflictPid"], 4321);
        let r = diagnose(&p, "Redis", &os(&|_| Ok(vec![0])));
        assert_eq!((&r["issues"][3]["message"], &r["issues"][3]["fixable"]), (&json!("port 6379 is held by a program of another user"), &json!(false)));
        assert_eq!(r["running"], false);
    }

    #[test]
    fn running_unchecked_and_log_patterns() {
        let p = Probe { service: "mariadb".into(), port: Some(3306), own_pid: Some(7), ..Default::default() };
        let r = diagnose(&p, "Redis", &os(&|_| Ok(vec![7])));
        assert_eq!((r["running"].clone(), r["issues"].as_array().unwrap().len()), (json!(true), 0));
        let r = diagnose(&Probe { own_pid: None, ..p.clone() }, "MariaDB", &os(&|_| Err("netstat".into())));
        assert_eq!(r["issues"][0]["kind"], "port-unchecked");
        let p = Probe { service: "nginx".into(), log_tail: "nginx: [emerg] unknown directive \"foo\"\nopen() failed (13: Permission denied)".into(), ..Default::default() };
        let kinds: Vec<Value> = diagnose(&p, "Redis", &os(&|_| Ok(vec![])))["issues"].as_array().unwrap().iter().map(|i| i["kind"].clone()).collect();
        assert_eq!(kinds, [json!("missing-datadir"), json!("missing-config")]);
    }

    #[test]
    fn the_line_the_server_names_is_in_the_diagnosis() {
        let d = tempfile::tempdir().unwrap();
        let ini = d.path().join("my.ini");
        std::fs::write(&ini, "[mysqld]\nport=3306\nmade_up_option=1\n").unwrap();
        let p = Probe { service: "mariadb".into(), config_path: Some(ini.clone()), log_tail: "[ERROR] mariadbd: unknown variable 'made_up_option=1'\n[ERROR] Aborting".into(), ..Default::default() };
        let r = diagnose(&p, "MariaDB", &os(&|_| Ok(vec![])));
        assert_eq!((r["issues"][0]["file"].clone(), r["issues"][0]["line"].clone()), (json!(ini.display().to_string()), json!(3)), "{r}");
        assert!(r["issues"][0]["message"].as_str().unwrap().ends_with("my.ini: made_up_option=1\nCorrect or remove that line, then start MariaDB again."), "{r}");
        std::fs::write(&ini, "[mysqld]\nport=3306\n").unwrap();
        assert_eq!(diagnose(&p, "MariaDB", &os(&|_| Ok(vec![])))["issues"], json!([]), "corrected since");
    }

    #[test]
    fn config_and_data_paths_from_arguments() {
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(paths_from_args(&v(&["--defaults-file=/x/my.ini", "--socket=/r"])), (Some("/x/my.ini".into()), None));
        assert_eq!(paths_from_args(&v(&["-D", "/pg/data", "-p", "5432"])), (None, Some("/pg/data".into())));
        assert_eq!(paths_from_args(&v(&["-p", "/n", "-c", "/n/nginx.conf"])), (Some("/n/nginx.conf".into()), None));
        assert_eq!(paths_from_args(&v(&["/r/redis.conf", "--port", "6379"])), (Some("/r/redis.conf".into()), None));
    }
}
