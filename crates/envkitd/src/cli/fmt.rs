//! The text each command prints, as pure functions of the daemon's JSON (src/cli/index.ts
//! `printStatus` / `printBundled`, src/cli/app-delegate.ts `formatServiceStates` / `formatBundled`,
//! src/shared/env-doctor.ts `formatDoctorReport`).

use std::cmp::Ordering;
use std::path::Path;

use serde_json::Value;

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A site's served folder: the project root, plus its doc root when it has one.
pub fn doc_root(site: &Value) -> String {
    let root = site["root"].as_str().unwrap_or("");
    match site["docRoot"].as_str().filter(|d| !d.is_empty()) {
        Some(d) if Path::new(d).is_absolute() => d.to_string(),
        Some(d) => Path::new(root).join(d).display().to_string(),
        None => root.to_string(),
    }
}

/// `envkit sites`: `hostname<TAB>doc_root<TAB>[framework]`.
pub fn sites_lines(sites: &Value) -> Vec<String> {
    sites.as_array().into_iter().flatten().map(|s| format!("{}\t{}\t[{}]", text(&s["hostname"]), doc_root(s), text(&s["framework"]))).collect()
}

fn service_extra(s: &Value) -> String {
    if let Some(pid) = s["pid"].as_u64().filter(|p| *p != 0) {
        format!(" pid={pid}")
    } else if let Some(m) = s["reason"].as_str().filter(|m| !m.is_empty()) {
        format!(" ({m})")
    } else {
        String::new()
    }
}

/// A service with a process to be running or stopped: not phpMyAdmin (kind tool) and not a
/// language runtime (Node.js, Python, Go, Bun, Deno, Rust: kind language).
fn runs_a_process(s: &Value) -> bool {
    s["kind"] != "tool" && s["kind"] != "language"
}

fn state_name(s: &Value) -> String {
    match s["state"].as_str().unwrap_or("stopped") {
        "failed" => "error".to_string(),
        other => other.to_string(),
    }
}

/// `printStatus`: projects dir, web server, sites, services, bundled.
pub fn status_lines(st: &Value) -> Vec<String> {
    let mut out = vec![format!("Projects dir: {}", text(&st["projectsDir"])), format!("Web server: {}", st["webServer"].as_str().filter(|w| !w.is_empty()).unwrap_or("nginx")), "Sites:".to_string()];
    let sites = st["sites"].as_array().cloned().unwrap_or_default();
    if sites.is_empty() {
        out.push("  (none)".to_string());
    }
    for s in &sites {
        out.push(format!("  {} → {}", text(&s["hostname"]), doc_root(s)));
    }
    out.push("Services:".to_string());
    // phpMyAdmin and the language runtimes run no process: they are under Bundled only, as in Electron.
    for s in st["services"].as_array().into_iter().flatten().filter(|s| s["installed"] == true && runs_a_process(s)) {
        out.push(format!("  {}: {}{}", text(&s["id"]), state_name(s), service_extra(s)));
    }
    out.push("Bundled:".to_string());
    for s in st["services"].as_array().into_iter().flatten() {
        let v = match s["version"].as_str().filter(|v| !v.is_empty()) {
            _ if s["installed"] != true => "not installed".to_string(),
            Some(v) => format!("v{v}"),
            // Part of EnvKit (FTP): no version of its own.
            None if s["builtIn"] == true => "built in".to_string(),
            None => "installed".to_string(),
        };
        out.push(format!("  {}: {v}", text(&s["label"])));
    }
    out
}

/// `formatServiceStates`: one line per installed service (what start/stop print after the app did it).
pub fn service_state_lines(status: &Value) -> Vec<String> {
    status["services"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["installed"] == true && runs_a_process(s))
        .map(|s| format!("  {}: {}{}", text(&s["id"]), state_name(s), service_extra(s)))
        .collect()
}

/// Numeric, dot-separated comparison (8.4.10 > 8.4.9); text parts compare as text.
pub fn cmp_versions(a: &str, b: &str) -> Ordering {
    let (pa, pb): (Vec<&str>, Vec<&str>) = (a.split(['.', '-']).collect(), b.split(['.', '-']).collect());
    for i in 0..pa.len().max(pb.len()) {
        let (x, y) = (pa.get(i).copied().unwrap_or("0"), pb.get(i).copied().unwrap_or("0"));
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            _ => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

struct Bundled {
    id: String,
    name: String,
    installed: bool,
    version: String,
    update_to: Option<String>,
    versions: Vec<String>,
}

fn bundled_rows(list: &Value) -> Vec<Bundled> {
    let rows = list.as_array().or_else(|| list["services"].as_array()).cloned().unwrap_or_default();
    rows.iter()
        .map(|s| {
            let installed = s["installed"] == true;
            let version = text(&s["version"]);
            let latest = s["installable"].as_str().map(str::to_string);
            let update_to = latest.filter(|l| installed && !version.is_empty() && cmp_versions(l, &version) == Ordering::Greater);
            Bundled {
                id: text(&s["id"]),
                name: text(&s["label"]),
                installed,
                version,
                update_to,
                versions: s["installableVersions"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            }
        })
        .collect()
}

fn bundled_line(b: &Bundled) -> String {
    let state = if b.installed { format!("installed {}", b.version) } else { "not installed".to_string() };
    let update = b.update_to.as_ref().map(|u| format!(" (update → {u})")).unwrap_or_default();
    format!("{} ({}): {state}{update}", b.name, b.id)
}

/// `formatBundled`: one line per service.
pub fn bundled_lines(list: &Value) -> Vec<String> {
    bundled_rows(list).iter().map(bundled_line).collect()
}

/// `printBundled`: the same, with the versions a not-yet-installed service offers.
pub fn bundled_catalog_lines(list: &Value) -> Vec<String> {
    let mut out = vec![];
    for b in bundled_rows(list) {
        out.push(bundled_line(&b));
        if !b.installed && !b.versions.is_empty() {
            out.push(format!("  versions: {}", b.versions.join(", ")));
        }
    }
    out
}

/// `formatDoctorReport`.
pub fn doctor_text(report: &Value, cli: &str) -> String {
    let scope = report["scope"].as_str().unwrap_or("stack");
    let where_ = if scope == "stack" {
        "whole stack".to_string()
    } else if report["site"].is_object() {
        format!("site {} ({})", text(&report["site"]["name"]), text(&report["site"]["root"]))
    } else {
        "site".to_string()
    };
    let app = match report["app"].as_str().unwrap_or("running") {
        "running" => "EnvKit is running",
        "control-off" => "EnvKit is running with AI access off, checked from the CLI",
        _ => "EnvKit is not running, checked from the CLI",
    };
    let checks = report["checks"].as_array().cloned().unwrap_or_default();
    let mut lines = vec![format!("{cli} doctor: {where_} ({app})")];
    let width = checks.iter().map(|c| text(&c["id"]).chars().count()).max().unwrap_or(0).min(28);
    for c in &checks {
        let status = c["status"].as_str().unwrap_or("");
        let label = match status {
            "ok" => "ok",
            "warn" => "warn",
            "fail" => "FAIL",
            _ => "skip",
        };
        lines.push(format!("  {label:<4}  {:<width$}  {}", text(&c["id"]), text(&c["message"])));
        if let Some(fix) = c["fix"].as_str().filter(|f| !f.is_empty()) {
            if status == "warn" || status == "fail" {
                lines.push(format!("  {:<4}  {:<width$}  fix: {fix}", "", ""));
            }
        }
    }
    let n = |k: &str| report["summary"][k].as_u64().unwrap_or(0);
    let mut parts = vec![format!("{} ok", n("ok")), format!("{} {}", n("warn"), if n("warn") == 1 { "warning" } else { "warnings" }), format!("{} failed", n("fail"))];
    if n("skipped") > 0 {
        parts.push(format!("{} skipped", n("skipped")));
    }
    lines.push(String::new());
    lines.push(parts.join(", "));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sites_are_tab_separated() {
        let s = json!([{ "hostname": "blog.test", "root": "/srv/blog", "docRoot": "public", "framework": "laravel" }, { "hostname": "a.test", "root": "/srv/a", "docRoot": "", "framework": "generic" }]);
        let blog = Path::new("/srv/blog").join("public");
        assert_eq!(sites_lines(&s), vec![format!("blog.test\t{}\t[laravel]", blog.display()), "a.test\t/srv/a\t[generic]".into()]);
    }

    #[test]
    fn a_built_in_service_has_no_version() {
        let st = json!({ "services": [{ "id": "ftp", "label": "FTP", "installed": true, "builtIn": true, "version": null, "state": "stopped" }] });
        assert_eq!(status_lines(&st).last().unwrap(), "  FTP: built in");
    }

    #[test]
    fn status_block() {
        let st = json!({
            "projectsDir": "/home/u/Sites",
            "sites": [{ "hostname": "blog.test", "root": "/srv/blog", "docRoot": "" }],
            "services": [
                { "id": "nginx", "label": "nginx", "installed": true, "version": "1.28.0", "state": "running", "pid": 4242 },
                { "id": "redis", "label": "Redis", "installed": true, "version": "8.0.1", "state": "failed", "reason": "port busy" },
                { "id": "mailpit", "label": "Mailpit", "installed": false, "state": "stopped" },
                { "id": "deno", "label": "Deno", "kind": "language", "installed": true, "version": "2.9.6", "state": "stopped" }
            ]
        });
        assert_eq!(
            status_lines(&st),
            vec![
                "Projects dir: /home/u/Sites",
                "Web server: nginx",
                "Sites:",
                "  blog.test → /srv/blog",
                "Services:",
                "  nginx: running pid=4242",
                "  redis: error (port busy)",
                "Bundled:",
                "  nginx: v1.28.0",
                "  Redis: v8.0.1",
                "  Mailpit: not installed",
                "  Deno: v2.9.6",
            ]
        );
        assert!(status_lines(&json!({ "projectsDir": "/p", "sites": [], "services": [] })).contains(&"  (none)".to_string()));
        // The active web server, not a fixed nginx.
        assert!(status_lines(&json!({ "projectsDir": "/p", "webServer": "apache", "sites": [], "services": [] })).contains(&"Web server: apache".to_string()));
    }

    #[test]
    fn app_service_states_skip_what_is_not_installed() {
        let st = json!({ "services": [{ "id": "nginx", "installed": true, "state": "running", "pid": 7 }, { "id": "mailpit", "installed": false, "state": "stopped" }, { "id": "php", "installed": true, "state": "stopped" }, { "id": "nodejs", "kind": "language", "installed": true, "state": "stopped" }, { "id": "phpmyadmin", "kind": "tool", "installed": true, "state": "stopped" }] });
        assert_eq!(service_state_lines(&st), vec!["  nginx: running pid=7", "  php: stopped"], "no runtimes or tools among the processes");
    }

    #[test]
    fn bundled_lists() {
        let list = json!([
            { "id": "redis", "label": "Redis", "installed": true, "version": "8.0.1", "installable": "8.2.0", "installableVersions": ["8.2.0"] },
            { "id": "mailpit", "label": "Mailpit", "installed": false, "installableVersions": ["1.33.0", "1.32.0"] },
            { "id": "nginx", "label": "nginx", "installed": true, "version": "1.28.0", "installable": "1.28.0" }
        ]);
        assert_eq!(bundled_lines(&list), vec!["Redis (redis): installed 8.0.1 (update → 8.2.0)", "Mailpit (mailpit): not installed", "nginx (nginx): installed 1.28.0"]);
        assert_eq!(bundled_catalog_lines(&list)[2], "  versions: 1.33.0, 1.32.0");
        assert_eq!(bundled_catalog_lines(&list).len(), 4);
        assert_eq!(cmp_versions("8.4.10", "8.4.9"), Ordering::Greater);
        assert_eq!(cmp_versions("8.4", "8.4.0"), Ordering::Equal);
    }

    #[test]
    fn doctor_report_text() {
        let r = json!({
            "scope": "stack", "app": "not-running",
            "checks": [
                { "id": "service.nginx", "status": "ok", "message": "nginx is running." },
                { "id": "ssl.ca", "status": "warn", "message": "The CA is not trusted.", "fix": "trust it" },
                { "id": "x", "status": "skipped", "message": "skipped (EnvKit not running)" }
            ],
            "summary": { "ok": 1, "warn": 1, "fail": 0, "skipped": 1 }, "ok": true
        });
        let fix = format!("{}fix: trust it", " ".repeat(23));
        assert_eq!(
            doctor_text(&r, "envkit"),
            format!("envkit doctor: whole stack (EnvKit is not running, checked from the CLI)\n  ok    service.nginx  nginx is running.\n  warn  ssl.ca         The CA is not trusted.\n{fix}\n  skip  x              skipped (EnvKit not running)\n\n1 ok, 1 warning, 0 failed, 1 skipped")
        );
    }
}
