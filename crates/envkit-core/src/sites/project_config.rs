//! envkit.json export (#144): a site's current setup written as a project file teammates can
//! apply (Electron's projectConfigFromSite in src/engine/project-config.ts and
//! serializeProjectConfig in shared/project-config.ts). Plan and apply: `project_plan`, `project_apply`.

use std::path::Path;

use serde_json::{Map, Value};

use crate::sites::project_services::{Service, SERVICES_SCHEMA};
use crate::sites::project_tasks::Task;

const TOP_KEYS: [&str; 15] = ["schema", "name", "php", "node", "web_server", "domain", "aliases", "services", "databases", "scheduler", "queue_workers", "processes", "tasks", "hooks", "logs"];
const DATABASE_KEYS: [&str; 2] = ["engine", "name"];
const WORKER_KEYS: [&str; 12] = ["label", "enabled", "mode", "connection", "queue", "tries", "timeout", "sleep", "memory", "maxJobs", "processes", "extraArgs"];
const PROCESS_KEYS: [&str; 6] = ["label", "command", "enabled", "cwd", "restart", "env"];
const PHP_KEYS: [&str; 3] = ["version", "extensions", "ini"];
const TASK_KEYS: [&str; 4] = ["description", "commands", "cwd", "timeout"];
const HOOKS: [&str; 1] = ["post-setup"];
const PHP_OBJECT_SCHEMA: u64 = 2;
const TASKS_SCHEMA: u64 = 3;

/// What an export reads besides the site record.
#[derive(Default)]
pub struct Files {
    /// The project's .nvmrc text.
    pub nvmrc: Option<String>,
    /// The default PHP a site without its own version runs (None when it is not what serves it).
    pub default_php: Option<String>,
    /// (engine "mysql"|"postgres", name) the project's config names.
    pub databases: Vec<(String, String)>,
    /// The EnvKit services the project uses (`project_services::exported`).
    pub services: Vec<Service>,
    /// The site's PHP extensions to declare (see [`exportable_extensions`]).
    pub php_extensions: Vec<String>,
    /// The tasks and hooks of the envkit.json being replaced (kept: they are not site state).
    pub tasks: Vec<Task>,
    pub hooks: Vec<(String, Vec<String>)>,
}

/// exportablePhpExtensions: the extensions switched on that a fresh EnvKit PHP does not
/// already have on (compiled-in, the recommended set and opcache say nothing about the
/// project), from a `php_extensions` list.
pub fn exportable_extensions(list: &[Value]) -> Vec<String> {
    let mut out: Vec<String> = list
        .iter()
        .filter(|e| e["enabled"] == true && e["builtin"] != true && e["recommended"] != true)
        .filter_map(|e| e["name"].as_str().map(str::to_lowercase))
        .filter(|n| n != "opcache")
        .collect();
    out.sort();
    out.dedup();
    out
}

/// VERSION_SPEC_RE: `^\d+(\.\d+){0,2}$`.
fn version_spec(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() <= 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// majorMinor: `8.4.22` → `8.4`; anything that isn't a dotted version stays as it is.
fn major_minor(v: &str) -> String {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() >= 2 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        format!("{}.{}", parts[0], parts[1])
    } else {
        v.to_string()
    }
}

fn empty(v: &Value) -> bool {
    matches!(v, Value::Array(a) if a.is_empty()) || matches!(v, Value::Object(o) if o.is_empty())
}

/// ordered(): the keys in this order, the rest dropped, and empty arrays/objects omitted.
fn ordered(src: &Map<String, Value>, keys: &[&str]) -> Value {
    let mut out = Map::new();
    for k in keys {
        if let Some(v) = src.get(*k).filter(|v| !empty(v)) {
            out.insert((*k).to_string(), v.clone());
        }
    }
    Value::Object(out)
}

fn without_id(v: &Value) -> Map<String, Value> {
    let mut o = v.as_object().cloned().unwrap_or_default();
    o.remove("id");
    o
}

/// Refuses an export into a project folder that is gone: the atomic write would make the folder
/// again, with nothing but envkit.json in it.
pub fn check_folder(root: &Path) -> Result<(), String> {
    match std::fs::metadata(root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("The project folder is missing: {}. Restore it, or point the site at its new place, then export again.", root.display()))
        }
        _ => Ok(()),
    }
}

/// Why envkit.json was not written: the file, the system's reason and what to do about it.
/// Windows' controlled folder access refuses a new file with "cannot find the file specified"
/// (2), not with "access denied", so the bare reason sends the user looking for a missing file.
pub fn write_failed(file: &Path, e: &std::io::Error, windows: bool, macos: bool) -> String {
    let note = if windows && e.raw_os_error() == Some(2) {
        ". The folder is there, so a security program probably keeps EnvKit from writing in it. If Windows Security's controlled folder access is on, allow envkitd.exe under Ransomware protection → Allow an app through Controlled folder access, then try again."
    } else {
        crate::sites::site_env::mac_privacy_note(e, macos)
    };
    format!("Couldn't write {}: {e}{note}", file.display())
}

/// projectConfigFromSite + serializeProjectConfig: the envkit.json text for a site (fixed key
/// order at every level, 2-space indent, trailing newline). Never `web_server` (a machine-wide
/// preference) and never credentials: process env variables are written by name, empty.
pub fn export(site: &crate::settings::config::Site, files: &Files) -> String {
    let framework = site.framework();
    let proxy = framework == "proxy";
    let node_site = !proxy && !crate::sites::framework::uses_php(&framework);
    let mut doc = Map::new();
    let mut schema = 1;
    if site.name.chars().count() <= 64 {
        doc.insert("name".into(), Value::from(site.name.clone()));
    }
    // A site on the default PHP names it too: a teammate's default can be another version.
    let default_php = files.default_php.as_deref().filter(|v| !proxy && version_spec(v));
    let php = site.php.as_deref().or(default_php).filter(|_| !node_site).map(major_minor);
    let mut extensions: Vec<String> = files.php_extensions.iter().map(|e| e.to_lowercase()).filter(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')).collect();
    extensions.sort();
    extensions.dedup();
    if node_site || proxy {
        extensions.clear();
    }
    if !extensions.is_empty() {
        schema = PHP_OBJECT_SCHEMA;
        let mut o = Map::new();
        if let Some(v) = &php {
            o.insert("version".into(), Value::from(v.clone()));
        }
        o.insert("extensions".into(), Value::from(extensions));
        doc.insert("php".into(), ordered(&o, &PHP_KEYS));
    } else if let Some(v) = php {
        doc.insert("php".into(), Value::from(v));
    }
    if let Some(node) = files.nvmrc.as_deref().map(str::trim).map(|n| n.strip_prefix(['v', 'V']).unwrap_or(n)).filter(|n| version_spec(n)) {
        doc.insert("node".into(), Value::from(node));
    }
    if let Some(d) = site.domain.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        doc.insert("domain".into(), Value::from(d.to_lowercase()));
    }
    let aliases = crate::settings::site_meta::normalize_aliases(site.aliases.iter().map(String::as_str).collect());
    if !aliases.is_empty() {
        doc.insert("aliases".into(), Value::from(aliases));
    }
    if !files.services.is_empty() {
        let services: Map<String, Value> = files.services.iter().map(|s| (s.id.to_string(), s.to_json())).collect();
        doc.insert("services".into(), Value::Object(services));
    }
    let mut databases: Vec<Value> = vec![];
    for (engine, name) in &files.databases {
        let mut o = Map::new();
        o.insert("engine".into(), Value::from(engine.clone()));
        o.insert("name".into(), Value::from(name.clone()));
        let v = ordered(&o, &DATABASE_KEYS);
        if !databases.contains(&v) {
            databases.push(v);
        }
    }
    if !databases.is_empty() {
        doc.insert("databases".into(), Value::from(databases));
    }
    if site.scheduler.as_ref().is_some_and(|s| s["enabled"] == true) {
        doc.insert("scheduler".into(), Value::Bool(true));
    }
    if !site.queue_workers.is_empty() {
        doc.insert("queue_workers".into(), Value::from(site.queue_workers.iter().map(|w| ordered(&without_id(w), &WORKER_KEYS)).collect::<Vec<_>>()));
    }
    if !site.processes.is_empty() && !proxy {
        let list = site.processes.iter().map(|p| {
            let mut o = without_id(p);
            // Names only: env values are often tokens, and this file gets committed.
            if let Some(env) = o.get("env").and_then(Value::as_object) {
                let names: Map<String, Value> = env.keys().map(|k| (k.clone(), Value::from(""))).collect();
                o.insert("env".into(), Value::Object(names));
            }
            ordered(&o, &PROCESS_KEYS)
        });
        doc.insert("processes".into(), Value::from(list.collect::<Vec<_>>()));
    }
    if !files.tasks.is_empty() {
        let mut tasks = Map::new();
        for t in &files.tasks {
            let mut o = Map::new();
            if let Some(d) = &t.description {
                o.insert("description".into(), Value::from(d.clone()));
            }
            o.insert("commands".into(), Value::from(t.commands.clone()));
            if let Some(c) = &t.cwd {
                o.insert("cwd".into(), Value::from(c.clone()));
            }
            if let Some(s) = t.timeout {
                o.insert("timeout".into(), Value::from(s));
            }
            tasks.insert(t.name.clone(), ordered(&o, &TASK_KEYS));
        }
        doc.insert("tasks".into(), Value::Object(tasks));
    }
    if !files.hooks.is_empty() {
        let hooks: Map<String, Value> = files.hooks.iter().map(|(h, l)| (h.clone(), Value::from(l.clone()))).collect();
        doc.insert("hooks".into(), ordered(&hooks, &HOOKS));
    }
    if !site.log_paths.is_empty() {
        doc.insert("logs".into(), Value::from(site.log_paths.clone()));
    }
    let has_tasks = !files.tasks.is_empty() || files.hooks.iter().any(|(_, l)| !l.is_empty());
    if has_tasks || !site.log_paths.is_empty() {
        schema = schema.max(TASKS_SCHEMA);
    }
    if !files.services.is_empty() {
        schema = schema.max(SERVICES_SCHEMA as u64);
    }
    doc.insert("schema".into(), Value::from(schema));
    let out = ordered(&doc, &TOP_KEYS);
    format!("{}\n", serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn site(v: Value) -> crate::settings::config::Site {
        crate::settings::config::site_from_json(&v).unwrap()
    }

    #[test]
    fn a_failed_write_names_the_file_and_what_to_do() {
        let file = Path::new("/home/me/shop/envkit.json");
        let blocked = std::io::Error::from_raw_os_error(2);
        let m = write_failed(file, &blocked, true, false);
        assert!(m.starts_with(&format!("Couldn't write /home/me/shop/envkit.json: {blocked}. The folder is there")), "{m}");
        assert!(m.contains("controlled folder access"), "{m}");
        // As it was shown: "The system cannot find the file specified. (os error 2)", and nothing else.
        assert_ne!(m, blocked.to_string());
        // Any other reason, and any other system: no guess about a security program.
        let full = std::io::Error::from_raw_os_error(112);
        assert_eq!(write_failed(file, &full, true, false), format!("Couldn't write /home/me/shop/envkit.json: {full}"));
        assert_eq!(write_failed(file, &blocked, false, false), format!("Couldn't write /home/me/shop/envkit.json: {blocked}"));
        let denied = std::io::Error::from_raw_os_error(1);
        assert!(write_failed(file, &denied, false, true).contains("Files and Folders"));
    }

    #[test]
    fn a_missing_project_folder_is_refused_not_made() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(check_folder(tmp.path()), Ok(()));
        let gone = tmp.path().join("shop");
        let e = check_folder(&gone).unwrap_err();
        assert!(e.starts_with(&format!("The project folder is missing: {}.", gone.display())), "{e}");
        assert!(!gone.exists());
    }

    #[test]
    fn a_plain_php_site() {
        let s = site(json!({ "name": "shop", "root": "/p/shop", "php_version": "8.4.22" }));
        assert_eq!(export(&s, &Files::default()), "{\n  \"schema\": 1,\n  \"name\": \"shop\",\n  \"php\": \"8.4\"\n}\n");
    }

    /// A site on the default PHP 8.5: its export must name the version next to the extensions
    /// (herd.yml has `php: '8.5'`).
    #[test]
    fn a_site_on_the_default_php_names_its_version() {
        let reported = r#"{
  "schema": 2,
  "name": "website",
  "php": {
    "extensions": [
      "brotli",
      "ffi",
      "igbinary",
      "imagick",
      "xsl",
      "xz",
      "yaml",
      "zstd"
    ]
  },
  "databases": [
    {
      "engine": "mysql",
      "name": "content_system"
    }
  ]
}
"#;
        let s = site(json!({ "name": "website", "root": "/p/website" }));
        let files = |default_php: Option<&str>| Files {
            default_php: default_php.map(str::to_string),
            databases: vec![("mysql".into(), "content_system".into())],
            php_extensions: ["brotli", "ffi", "igbinary", "imagick", "xsl", "xz", "yaml", "zstd"].map(String::from).to_vec(),
            ..Files::default()
        };
        assert_eq!(export(&s, &files(None)), reported);
        assert_eq!(export(&s, &files(Some("8.5.1"))), reported.replace("\"php\": {\n", "\"php\": {\n    \"version\": \"8.5\",\n"));
        let plain = |s: &crate::settings::config::Site, v: &str| -> Value { serde_json::from_str(&export(s, &Files { default_php: Some(v.into()), ..Files::default() })).unwrap() };
        assert_eq!(plain(&s, "8.5.1")["php"], "8.5");
        // Its own version wins, and a version the file format can't hold is left out.
        assert_eq!(plain(&site(json!({ "name": "a", "root": "/p/a", "php_version": "8.3.9" })), "8.5.1")["php"], "8.3");
        assert!(plain(&s, "system").get("php").is_none());
        assert!(plain(&site(json!({ "name": "n", "root": "/p/n", "framework": "nextjs" })), "8.5.1").get("php").is_none());
    }

    #[test]
    fn everything_in_order_with_env_names_only() {
        let s = site(json!({
            "name": "shop", "root": "/p/shop", "php_version": "8.3.1", "domain": " Shop.Test ", "aliases": ["a.test", "A.test"],
            "scheduler": { "enabled": true },
            "queue_workers": [{ "id": "w1", "label": "default", "enabled": true, "queue": "default", "tries": 3, "extraArgs": [] }],
            "processes": [{ "id": "p1", "label": "vite", "command": "npm run dev", "enabled": true, "env": { "TOKEN": "secret" } }],
            "log_paths": ["storage/logs/x.log"]
        }));
        let files = Files {
            nvmrc: Some("v20.11\n".into()),
            default_php: Some("8.5.1".into()),
            databases: vec![("mysql".into(), "shop".into()), ("mysql".into(), "shop".into())],
            services: vec![
                Service { id: "mariadb", version: Some("12.3".into()), port: Some(3307) },
                Service { id: "minio", version: None, port: Some(9500) },
            ],
            php_extensions: vec!["Redis".into(), "bad-name".into()],
            tasks: vec![Task { name: "setup".into(), description: None, commands: vec!["composer install".into()], cwd: None, timeout: Some(60) }],
            hooks: vec![("post-setup".into(), vec!["setup".into()])],
        };
        let out: Value = serde_json::from_str(&export(&s, &files)).unwrap();
        let keys: Vec<&String> = out.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["schema", "name", "php", "node", "domain", "aliases", "services", "databases", "scheduler", "queue_workers", "processes", "tasks", "hooks", "logs"]);
        assert_eq!(out["schema"], 4);
        assert_eq!(out["services"], json!({ "mariadb": { "version": "12.3", "port": 3307 }, "minio": { "port": 9500 } }));
        assert_eq!(out["php"], json!({ "version": "8.3", "extensions": ["redis"] }));
        assert_eq!(out["node"], "20.11");
        assert_eq!(out["domain"], "shop.test");
        assert_eq!(out["aliases"], json!(["a.test"]));
        assert_eq!(out["databases"], json!([{ "engine": "mysql", "name": "shop" }]));
        assert_eq!(out["queue_workers"], json!([{ "label": "default", "enabled": true, "queue": "default", "tries": 3 }]));
        assert_eq!(out["processes"], json!([{ "label": "vite", "command": "npm run dev", "enabled": true, "env": { "TOKEN": "" } }]));
        assert_eq!(out["tasks"], json!({ "setup": { "commands": ["composer install"], "timeout": 60 } }));
        assert_eq!(out["hooks"], json!({ "post-setup": ["setup"] }));
    }

    #[test]
    fn extension_list_filter() {
        let list = vec![
            json!({ "name": "redis", "enabled": true, "recommended": false, "builtin": false }),
            json!({ "name": "curl", "enabled": true, "recommended": true, "builtin": false }),
            json!({ "name": "Core", "enabled": true, "recommended": false, "builtin": true }),
            json!({ "name": "opcache", "enabled": true, "recommended": false, "builtin": false }),
            json!({ "name": "xdebug", "enabled": false, "recommended": false, "builtin": false }),
        ];
        assert_eq!(exportable_extensions(&list), ["redis"]);
    }
}
