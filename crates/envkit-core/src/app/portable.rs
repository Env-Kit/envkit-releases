//! Settings → Export / Import config (Electron's config-portability.ts and the orchestrator's
//! exportConfig / importConfig): the stack definition (installed service versions, sites,
//! cron jobs, safe settings) as a shareable `.envkit.json`, never project files or secrets.
//! The window picks the file; the ops take its path.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::engine::Engine;
use crate::base::winpath::PathApi;

pub const SCHEMA: i64 = 1;

/// SAFE_GENERAL_KEYS: shareable `[general]` values (no machine paths, markers or secrets, and not
/// the switch that lets AI apps in: that is the user's own to turn on).
pub const SAFE_GENERAL_KEYS: [&str; 20] = [
    "web_server", "tld", "path_in_env", "start_minimized", "close_to_tray", "show_dock_icon", "autostart", "launch_on_login", "xdebug", "xdebug_breakpoints", "php_auto_restart", "php_project_error_log", "dumps", "enhanced_terminal", "hardware_acceleration", "vibrancy", "sleep_suggest_days", "dns_resolver", "dns_resolver_port", "preferred_editor",
];

/// relForSite: relative to the projects folder, else the folder name.
pub fn rel_for_site(root: &str, projects: &str) -> String {
    let api = PathApi::native();
    if api.is_inside(root, projects) && !api.is_inside(projects, root) {
        let r = api.resolve(&[root]);
        let p = api.resolve(&[projects]);
        let rest = &r[p.len().min(r.len())..];
        let rest = rest.trim_start_matches(['\\', '/']);
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    api.basename(root)
}

/// withoutEnvValues: a custom process's env names stay, their values (often keys) are blanked.
fn without_env_values(processes: &Value) -> Value {
    let Some(list) = processes.as_array() else { return processes.clone() };
    json!(list
        .iter()
        .map(|p| {
            let mut p = p.clone();
            if let Some(env) = p.get("env").and_then(Value::as_object) {
                let blank: Map<String, Value> = env.keys().map(|k| (k.clone(), json!(""))).collect();
                p["env"] = Value::Object(blank);
            }
            p
        })
        .collect::<Vec<_>>())
}

/// One exported site (ExportedSite) from its sites.json record. Keys absent from the record
/// stay absent (JSON.stringify drops undefined); nginx_extra and rewrite never travel.
pub fn export_site(s: &Value, projects: &str) -> Value {
    let mut o = Map::new();
    o.insert("name".into(), s["name"].clone());
    o.insert("rel".into(), json!(rel_for_site(s["root"].as_str().unwrap_or_default(), projects)));
    for k in ["domain", "aliases", "enabled", "favorite", "group"] {
        if let Some(v) = s.get(k) {
            o.insert(k.into(), v.clone());
        }
    }
    if s.get("notes").and_then(Value::as_str).is_some_and(|n| !n.is_empty()) {
        o.insert("notes".into(), s["notes"].clone());
    }
    for k in ["php_version", "doc_root", "dev_server", "queue_workers", "scheduler"] {
        if let Some(v) = s.get(k) {
            o.insert(k.into(), v.clone());
        }
    }
    if let Some(p) = s.get("processes") {
        o.insert("processes".into(), without_env_values(p));
    }
    for k in ["reverb", "octane"] {
        if let Some(v) = s.get(k) {
            o.insert(k.into(), v.clone());
        }
    }
    if s["framework"] == "proxy" && s["proxy_port"].is_number() {
        o.insert("framework".into(), json!("proxy"));
        o.insert("proxy_port".into(), s["proxy_port"].clone());
    }
    if s["proxy_routes"].as_array().is_some_and(|r| !r.is_empty()) {
        o.insert("proxy_routes".into(), s["proxy_routes"].clone());
    }
    if s["force_https"].is_boolean() {
        o.insert("force_https".into(), s["force_https"].clone());
    }
    Value::Object(o)
}

/// validateImport: refuses a missing or newer schema; drops malformed rows.
/// Whether an import finds `version` of `id` on disk ([`crate::services::installer::is_installed`]: under the
/// data dir or at a folder the manifest records). Node.js also needs its binary there: an empty
/// or half-removed folder is not an installed Node.
fn installed_for_import(data: &crate::base::paths::DataDir, id: &str, version: &str) -> bool {
    if !crate::services::installer::is_installed(data, id, version) {
        return false;
    }
    if id != "nodejs" {
        return true;
    }
    let v = version.trim().trim_start_matches(['v', 'V']);
    crate::engine::node_version_installed(data, v) || (crate::services::installer::active_version(data, "nodejs").as_deref() == Some(v) && crate::services::node_runtime::envkit_bin_dir(data).is_some())
}

/// What an import does with an exported Node.js version.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum NodeImport {
    /// Offered (also "26.2", "22", "latest", as an install resolves them): installed as asked.
    AsAsked,
    /// Not offered: the newest offered release of the same major line goes in instead.
    Instead(String),
    /// No release of that major line is offered: nothing is installed and the active Node stays
    /// (a different major line is never put in its place).
    Skip,
}

/// [`NodeImport`] for `version` of `id` (anything but Node.js is installed as asked).
pub(crate) fn node_import(id: &str, version: &str) -> NodeImport {
    node_import_in(id, version, &crate::services::installer::offered_versions("nodejs"))
}

fn node_import_in(id: &str, version: &str, offered: &[String]) -> NodeImport {
    if id != "nodejs" || crate::services::installer::pick_version(offered, Some(version)).is_some() {
        return NodeImport::AsAsked;
    }
    let v = version.trim().trim_start_matches(['v', 'V']);
    let major = v.split('.').next().filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_digit()));
    match major.and_then(|m| crate::services::installer::pick_version(offered, Some(m))) {
        Some(same_line) => NodeImport::Instead(same_line),
        None => NodeImport::Skip,
    }
}

pub fn validate(data: &Value) -> Result<Value, String> {
    if !data.is_object() {
        return Err("Not a valid EnvKit config file.".into());
    }
    let schema = data["schema"].as_f64().ok_or("Missing schema in config file.")?;
    if schema > SCHEMA as f64 {
        return Err(format!("This config was exported by a newer EnvKit (schema {}). Update EnvKit and try again.", data["schema"]));
    }
    let rows = |k: &str, ok: &dyn Fn(&Value) -> bool| -> Value { json!(data[k].as_array().map(|a| a.iter().filter(|r| ok(r)).cloned().collect::<Vec<_>>()).unwrap_or_default()) };
    // Only the settings an export writes: a file made by hand or an old one can name anything.
    let general: Map<String, Value> = data["config"]["general"].as_object().map(|g| g.iter().filter(|(k, _)| SAFE_GENERAL_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    let config = if data["config"].is_object() {
        json!({ "general": general, "services": if data["config"]["services"].is_null() { json!({}) } else { data["config"]["services"].clone() } })
    } else {
        json!({ "general": {}, "services": {} })
    };
    Ok(json!({
        "schema": data["schema"],
        "exportedAt": data["exportedAt"].as_str().unwrap_or_default(),
        "appVersion": data["appVersion"].as_str().unwrap_or_default(),
        "services": rows("services", &|s| s["id"].is_string() && s["version"].is_string()),
        "sites": rows("sites", &|s| s["name"].is_string() && s["rel"].is_string()),
        "config": config,
        "cron": rows("cron", &|c| c["name"].is_string() && c["schedule"].is_string() && c["command"].is_string()),
    }))
}

/// A folder as a file may name it: normal parts below the folder it is joined to. `\\` counts as
/// `/` (an export from Windows). None for `..`, an absolute path, a drive, a network path, and
/// for nothing at all. Windows drops trailing dots and spaces, so `.. ` is `..` there.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = rel.split(['/', '\\']).collect();
    let normal = |p: &&str| !p.trim_matches([' ', '.']).is_empty() && !p.contains(':');
    parts.iter().all(normal).then(|| parts.iter().collect())
}

/// A web folder as people write it, below the project: `public/` and `./web` are `public` and
/// `web`, `.` is the project itself (empty). None when it leaves the project.
fn web_folder(d: &str) -> Option<String> {
    if d.starts_with(['/', '\\']) {
        return None;
    }
    let parts: Vec<&str> = d.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".").collect();
    let clean = parts.join("/");
    (clean.is_empty() || safe_rel(&clean).is_some()).then_some(clean)
}

/// Whether the exported dev server says how it starts in a way [`switch_off`] drops: anything but
/// a package.json script run by Node in development.
fn loses_its_start(dev: &Value) -> bool {
    let set = |k: &str| dev[k].as_str().map(str::trim).filter(|s| !s.is_empty());
    ["command", "build_script", "start_script", "output_dir"].iter().any(|k| set(k).is_some()) || dev["prod_port"].is_number() || set("mode") == Some("prod") || set("runtime").is_some_and(|r| r != "node") || set("script").is_some_and(|s| !crate::settings::config::is_script_name(s))
}

/// Turns off everything in an exported site that would start a program, whoever wrote the file:
/// processes, queue workers, the scheduler, Reverb, Octane and the dev server (which also loses
/// its command and its production mode: that one starts without `enabled`). Returns what was on,
/// for the import's result. A value of the wrong type is dropped.
fn switch_off(site: &mut Value) -> Vec<String> {
    let name = site["name"].as_str().unwrap_or_default().to_string();
    let mut was_on = vec![];
    let Some(o) = site.as_object_mut() else { return was_on };
    for (key, what) in [("processes", ""), ("queue_workers", "queue worker ")] {
        let Some(list) = o.remove(key) else { continue };
        let Value::Array(mut list) = list else { continue };
        list.retain(Value::is_object);
        for (i, item) in list.iter_mut().enumerate() {
            if item["enabled"] == true {
                let label = ["label", "name", "id"].iter().find_map(|k| item[*k].as_str().filter(|l| !l.trim().is_empty())).map(str::to_string).unwrap_or_else(|| (i + 1).to_string());
                was_on.push(format!("{name}: {what}{label}"));
            }
            item["enabled"] = json!(false);
        }
        o.insert(key.into(), Value::Array(list));
    }
    for (key, what) in [("scheduler", "scheduler"), ("reverb", "Reverb"), ("octane", "Octane")] {
        let Some(mut v) = o.remove(key).filter(Value::is_object) else { continue };
        if v["enabled"] == true {
            was_on.push(format!("{name}: {what}"));
        }
        v["enabled"] = json!(false);
        o.insert(key.into(), v);
    }
    if let Some(dev) = o.remove("dev_server").filter(Value::is_object) {
        if dev["enabled"] == true || dev["mode"] == "prod" {
            was_on.push(format!("{name}: dev server"));
        }
        let mut off = json!({ "enabled": false });
        if dev["port"].is_u64() {
            off["port"] = dev["port"].clone();
        }
        if let Some(script) = dev["script"].as_str().map(str::trim).filter(|s| crate::settings::config::is_script_name(s)) {
            off["script"] = json!(script);
        }
        o.insert("dev_server".into(), off);
    }
    was_on
}

/// An imported site that followed the default PHP where it ran keeps that PHP when this
/// computer's default is another line.
fn keep_exported_php(site: &mut Value, exported: Option<&str>, default: Option<&str>) {
    let (Some(exported), Some(default)) = (exported, default) else { return };
    let follows = site["php_version"].as_str().is_none_or(|v| v.trim().is_empty());
    if follows && !crate::services::installer::same_line("php", exported, default) {
        site["php_version"] = json!(exported);
    }
}

/// A PHP version as a site stores it (`8.3`, `8.4.22`): it becomes a folder and a unit name.
fn is_php_version(v: &str) -> bool {
    v.starts_with(|c: char| c.is_ascii_digit()) && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Takes out of an exported site what may not reach a server's config: a PHP version that is
/// none and a web folder outside the project. Returns one line for each. `root`: the site's.
fn drop_unsafe(site: &mut Value, root: &Path) -> Vec<String> {
    let mut dropped = vec![];
    let Some(o) = site.as_object_mut() else { return dropped };
    if let Some(v) = o.remove("php_version") {
        match v.as_str().map(str::trim) {
            Some("") => {}
            Some(v) if is_php_version(v) => {
                o.insert("php_version".into(), json!(v));
            }
            _ if v.is_null() => {}
            _ => dropped.push(format!("{v} is not a PHP version")),
        }
    }
    if let Some(v) = o.remove("doc_root") {
        match v.as_str() {
            Some("") => {}
            Some(d) => match web_folder(d) {
                Some(d) if d.is_empty() => {}
                Some(d) => match crate::services::render::nginx_path(&root.join(&d)) {
                    Ok(_) => {
                        o.insert("doc_root".into(), json!(d));
                    }
                    Err(e) => dropped.push(e.to_string()),
                },
                None => dropped.push(format!("its web folder \"{d}\" is outside the project")),
            },
            None if v.is_null() => {}
            None => dropped.push(format!("{v} is not a web folder")),
        }
    }
    dropped
}

/// sitePatchesFromExport: the metadata patch, then proxy routes, dev server, Reverb, Octane,
/// each applied on its own. An unusable group or notes value is dropped, not fatal.
pub fn site_patches(site: &Value) -> Vec<Map<String, Value>> {
    let mut meta = Map::new();
    for k in ["domain", "aliases", "enabled", "favorite"] {
        if let Some(v) = site.get(k) {
            meta.insert(k.into(), v.clone());
        }
    }
    if let Some(g) = site.get("group") {
        if let Ok(g) = crate::settings::site_meta::group(g.as_str()) {
            meta.insert("group".into(), g.map(Value::from).unwrap_or(Value::Null));
        }
    }
    if let Some(n) = site.get("notes") {
        if let Ok(n) = crate::settings::site_meta::notes(n.as_str()) {
            meta.insert("notes".into(), n.map(Value::from).unwrap_or(Value::Null));
        }
    }
    for k in ["php_version", "doc_root", "scheduler", "queue_workers", "processes"] {
        if let Some(v) = site.get(k) {
            meta.insert(k.into(), v.clone());
        }
    }
    if site["framework"] == "proxy" && site["proxy_port"].is_number() {
        meta.insert("proxy_port".into(), site["proxy_port"].clone());
    }
    if site["force_https"].is_boolean() {
        meta.insert("force_https".into(), site["force_https"].clone());
    }
    let mut out = vec![];
    if !meta.is_empty() {
        out.push(meta);
    }
    if site["proxy_routes"].as_array().is_some_and(|r| !r.is_empty()) {
        out.push(Map::from_iter([("proxy_routes".to_string(), site["proxy_routes"].clone())]));
    }
    for k in ["dev_server", "reverb", "octane"] {
        if let Some(v) = site.get(k) {
            out.push(Map::from_iter([(k.to_string(), v.clone())]));
        }
    }
    out
}

/// A unique id for an imported cron job (Electron's randomUUID).
fn new_job_id(n: usize) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("import-{nanos:x}-{n}")
}

impl Engine {
    /// exportConfig: the snapshot Electron's export writes.
    pub fn portable_snapshot(&self) -> Value {
        let cfg = self.config.get();
        let projects = self.project_roots().0.to_string_lossy().into_owned();
        let services: Vec<Value> = crate::services::installer::manifest_records(&self.data).into_iter().filter_map(|(id, r)| r["version"].as_str().map(|v| json!({ "id": id, "version": v }))).collect();
        let sites: Vec<Value> = cfg.sites.iter().map(|s| export_site(&crate::settings::config::site_to_json(s), &projects)).collect();
        let settings = self.general_settings();
        let general: Map<String, Value> = SAFE_GENERAL_KEYS.iter().filter_map(|k| settings.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        let svc: Map<String, Value> = crate::settings::config::SERVICE_KEYS.iter().map(|(k, _)| (k.to_string(), json!({ "enabled": !cfg.services_off.contains(*k) }))).collect();
        let cron: Vec<Value> = crate::sites::cron::load(&self.cron_file())
            .unwrap_or_default()
            .iter()
            .map(|c| {
                let mut o = json!({ "name": c.name, "schedule": c.schedule, "command": c.command });
                if let Some(cwd) = &c.cwd {
                    o["cwd"] = json!(cwd);
                }
                if let Some(site) = &c.site {
                    o["site"] = json!(site);
                }
                o["enabled"] = json!(c.enabled);
                o
            })
            .collect();
        json!({
            "schema": SCHEMA, "exportedAt": crate::services::installer::iso_now(), "appVersion": env!("CARGO_PKG_VERSION"),
            "services": services, "sites": sites, "config": { "general": general, "services": svc }, "cron": cron,
        })
    }

    /// portable.export: the snapshot written to `path` (2-space JSON, as Electron writes it).
    /// The op writes a file wherever it is told, so a path outside the user's home folder needs
    /// `confirm` (the window sends it: the path there is the one picked in its Save dialog).
    pub fn portable_export(&self, path: &str, confirm: bool) -> Result<Value, String> {
        let p = PathBuf::from(path);
        export_path_allowed(&p, &crate::base::paths::home_dir(), confirm)?;
        let text = serde_json::to_string_pretty(&self.portable_snapshot()).map_err(|e| e.to_string())?;
        crate::base::atomic::write_atomic(&p, text.as_bytes()).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(json!({ "ok": true, "path": p }))
    }

    /// Applies one exported site's patch to its record (Electron's updateRegisteredSite).
    fn patch_site(&self, name: &str, patch: &Map<String, Value>) -> Result<(), String> {
        let cfg = self.config.get();
        let site = cfg.sites.iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
        let mut record = crate::settings::config::site_to_json(site);
        let obj = record.as_object_mut().ok_or("bad site record")?;
        for (k, v) in patch {
            if v.is_null() {
                obj.remove(k);
            } else {
                obj.insert(k.clone(), v.clone());
            }
        }
        if let Some(routes) = patch.get("proxy_routes") {
            // mergeSitePatch validates the rows (a ProxyRouteError fails this patch alone).
            let rows = crate::settings::proxy_routes::normalize(routes)?;
            obj.insert("proxy_routes".into(), json!(rows.iter().map(|r| r.to_json()).collect::<Vec<_>>()));
        }
        let next = crate::settings::config::site_from_json(&record).ok_or("the exported settings don't fit this site")?;
        self.config.update_site(name, |s| {
            *s = next;
            Ok(())
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// The names of an imported site that may be its addresses; one line in `errors` for each that
    /// may not. The site is added without those.
    fn imported_hosts(&self, site: &str, names: Vec<&str>, wildcard: bool, errors: &mut Vec<String>) -> Vec<String> {
        let cfg = self.config.get();
        let mut ok: Vec<String> = vec![];
        for raw in names.into_iter().filter(|n| !n.trim().is_empty()) {
            match crate::sites::site_hosts::check(&cfg, &self.data, Some(site), raw, wildcard) {
                Ok(host) if !ok.contains(&host) => ok.push(host),
                Ok(_) => {}
                Err(why) => errors.push(format!("site {site}: \"{raw}\" can't be used as its address: {why}")),
            }
        }
        ok
    }

    /// importConfig: install each service version not on disk, apply the safe settings, register
    /// sites whose folder exists under the projects folder (proxy sites are recreated), replay
    /// their settings, add the cron jobs, then apply. Goes on past a failing item; returns the
    /// summary and the progress lines. The file may be a stranger's: what would run a program
    /// arrives switched off (`switchedOff` names what was on, `devServerReset` the sites whose dev
    /// server lost how it starts), and every address and folder in it
    /// is checked before it is stored.
    pub async fn portable_import(self: &std::sync::Arc<Self>, path: &str) -> Result<Value, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let data: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        let exp = validate(&data)?;
        let rec = crate::base::progress::Recorder::default();
        let (mut installed, mut already, mut added, mut skipped, mut cron_added, mut errors) = (vec![], vec![], vec![], vec![], vec![], vec![]);
        let mut skipped_services: Vec<String> = vec![];
        let mut switched_off: Vec<String> = vec![];
        let mut dev_reset: Vec<String> = vec![];
        // The file's name of each added site -> the one it got here.
        let mut names = std::collections::HashMap::<String, String>::new();

        for s in exp["services"].as_array().cloned().unwrap_or_default() {
            let (id, version) = (s["id"].as_str().unwrap_or_default(), s["version"].as_str().unwrap_or_default());
            // On disk already: under the data dir, or where the manifest records it (a classic
            // Node at its own folder). Nothing is installed over it.
            if installed_for_import(&self.data, id, version) {
                already.push(format!("{id} {version}"));
                continue;
            }
            // A Node.js version this build doesn't offer (the classic app's box had 26.12.0): the
            // newest offered release of the same major line, or (none of that line) nothing, and
            // the report says which.
            let (install_version, note) = match node_import(id, version) {
                NodeImport::AsAsked => (version.to_string(), String::new()),
                NodeImport::Instead(v) => (v, format!(" (for {version}, not offered in this build)")),
                NodeImport::Skip => {
                    let line = version.trim().trim_start_matches(['v', 'V']).split('.').next().unwrap_or_default().to_string();
                    let why = format!("{id} {version}: not installed. This build offers no Node.js {line} release, and your active Node.js is unchanged. Install another version from Services, Node.js.");
                    rec.say(&why, None);
                    skipped_services.push(why.clone());
                    errors.push(why);
                    continue;
                }
            };
            if !note.is_empty() && installed_for_import(&self.data, id, &install_version) {
                already.push(format!("{id} {install_version}{note}"));
                continue;
            }
            rec.say(&format!("Installing {id} {install_version}{note}…"), None);
            let r = rec.clone();
            match self.install_service_with(id, Some(&install_version), std::sync::Arc::new(move |m: &str, p: Option<f64>| r.say(m, p))).await {
                Ok(_) => installed.push(format!("{id} {install_version}{note}")),
                Err(e) => errors.push(format!("install {id} {install_version}: {e}")),
            }
        }

        rec.say("Applying settings…", None);
        if let Err(e) = self.settings_save(&json!({ "general": exp["config"]["general"], "services": exp["config"]["services"] })).await {
            errors.push(format!("settings: {e}"));
        }

        // Sites without their own PHP ran on the exporting computer's default. Where another line is
        // the default here, they are set to that one.
        let exported_php = exp["services"].as_array().into_iter().flatten().find(|s| s["id"] == "php").and_then(|s| s["version"].as_str()).filter(|v| installed_for_import(&self.data, "php", v)).map(str::to_string);
        let default_php = crate::services::installer::active_version(&self.data, "php");
        let projects = self.project_roots().0;
        for mut site in exp["sites"].as_array().cloned().unwrap_or_default() {
            let proxy = site["framework"] == "proxy" && site["proxy_port"].is_number();
            let mut name = site["name"].as_str().unwrap_or_default().trim().to_string();
            let rel = site["rel"].as_str().unwrap_or_default().to_string();
            let root = match safe_rel(&rel) {
                Some(rel) => projects.join(rel),
                None if proxy => projects.clone(),
                None => {
                    errors.push(format!("site {name}: its folder \"{rel}\" is outside the projects folder"));
                    continue;
                }
            };
            if !proxy && !root.exists() {
                skipped.push(name);
                continue;
            }
            if !proxy {
                // The name add_site stores: the settings below go to that site, never to one of
                // the user's own that happens to have the name as the file spells it.
                name = crate::settings::config::safe_site_name(&name, &root);
            }
            let spelled = site["name"].as_str().unwrap_or_default().to_string();
            site["name"] = json!(name);
            let reset = loses_its_start(&site["dev_server"]);
            let on = switch_off(&mut site);
            if !proxy && crate::sites::framework::uses_php(crate::sites::framework::detect(&root)) {
                keep_exported_php(&mut site, exported_php.as_deref(), default_php.as_deref());
            }
            errors.extend(drop_unsafe(&mut site, &root).into_iter().map(|why| format!("site {name}: {why}")));
            let domain = self.imported_hosts(&name, site["domain"].as_str().into_iter().collect(), false, &mut errors).pop();
            let registered = if proxy {
                self.create_proxy_site(&name, site["proxy_port"].as_u64().unwrap_or(0), domain.as_deref()).await
            } else {
                self.add_site(&name, &root.to_string_lossy(), "").await
            };
            if let Err(e) = registered {
                errors.push(format!("site {name}: {e}"));
                continue;
            }
            added.push(name.clone());
            switched_off.extend(on);
            if reset {
                dev_reset.push(name.clone());
            }
            names.insert(spelled, name.clone());
            let aliases = self.imported_hosts(&name, site["aliases"].as_array().into_iter().flatten().filter_map(Value::as_str).collect(), true, &mut errors);
            if let Some(o) = site.as_object_mut() {
                o.remove("domain");
                o.remove("aliases");
                if let Some(d) = domain {
                    o.insert("domain".into(), json!(d));
                }
                if !aliases.is_empty() {
                    o.insert("aliases".into(), json!(aliases));
                }
            }
            for patch in site_patches(&site) {
                if let Err(e) = self.patch_site(&name, &patch) {
                    errors.push(format!("site {name}: {e}"));
                }
            }
        }

        for (n, c) in exp["cron"].as_array().cloned().unwrap_or_default().into_iter().enumerate() {
            let name = c["name"].as_str().unwrap_or_default().to_string();
            let job = crate::sites::cron::Job {
                id: new_job_id(n),
                name: name.clone(),
                schedule: c["schedule"].as_str().unwrap_or_default().to_string(),
                command: c["command"].as_str().unwrap_or_default().to_string(),
                cwd: c["cwd"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                site: c["site"].as_str().filter(|s| !s.is_empty()).map(|s| names.get(s).cloned().unwrap_or_else(|| s.to_string())),
                enabled: false,
                extra: Default::default(),
            };
            // Imported before: the same task again would run twice once both are switched on.
            let same = |j: &crate::sites::cron::Job| (&j.name, &j.schedule, &j.command, &j.cwd, &j.site) == (&job.name, &job.schedule, &job.command, &job.cwd, &job.site);
            if crate::sites::cron::load(&self.cron_file()).is_ok_and(|jobs| jobs.iter().any(same)) {
                continue;
            }
            match self.cron_save(job) {
                Ok(_) => {
                    if c["enabled"] != Value::Bool(false) {
                        switched_off.push(name.clone());
                    }
                    cron_added.push(name);
                }
                Err(e) => errors.push(format!("cron {name}: {e}")),
            }
        }

        self.apply_all().await?;
        Ok(json!({
            "installedServices": installed, "alreadyInstalled": already, "addedSites": added, "skippedSites": skipped, "skippedServices": skipped_services,
            "addedCron": cron_added, "switchedOff": switched_off, "devServerReset": dev_reset, "errors": errors, "progress": rec.lines(),
        }))
    }
}

/// Where portable.export may write: an absolute path with no `..`, inside `home` (Documents,
/// Downloads, the Desktop…) unless the caller confirmed the path with the user.
fn export_path_allowed(p: &Path, home: &Path, confirm: bool) -> Result<(), String> {
    if !p.is_absolute() {
        return Err(format!("{} is not an absolute path", p.display()));
    }
    if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(format!("{} goes through a parent folder (..); give the file's full path.", p.display()));
    }
    let key = |x: &Path| -> Vec<String> { x.components().map(|c| if cfg!(windows) { c.as_os_str().to_string_lossy().to_lowercase() } else { c.as_os_str().to_string_lossy().into_owned() }).collect() };
    let (file, base) = (key(p), key(home));
    // A home that is only a drive or the root has no folder of its own: nothing is "inside" it.
    let is_folder = home.components().any(|c| matches!(c, std::path::Component::Normal(_)));
    let inside = is_folder && file.len() > base.len() && file[..base.len()] == base[..];
    if inside || confirm {
        return Ok(());
    }
    Err(format!("{} is outside your home folder. Ask the user where to save the file, then call again with confirm = true.", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_writes_under_home_or_with_confirm() {
        let (home, inside, outside, up) = if cfg!(windows) {
            (r"C:\Users\me", r"c:\users\ME\Downloads\envkit.json", r"C:\Windows\System32\drivers\etc\hosts", r"C:\Users\me\..\other\x.json")
        } else {
            ("/home/me", "/home/me/Downloads/envkit.json", "/etc/cron.d/x", "/home/me/../other/x.json")
        };
        let home = Path::new(home);
        assert!(export_path_allowed(Path::new(inside), home, false).is_ok());
        let e = export_path_allowed(Path::new(outside), home, false).unwrap_err();
        assert!(e.contains("outside your home folder") && e.contains("confirm = true"), "{e}");
        assert!(export_path_allowed(Path::new(outside), home, true).is_ok(), "the path the user picked in the Save dialog");
        assert!(export_path_allowed(Path::new(up), home, false).unwrap_err().contains("parent folder"));
        assert!(export_path_allowed(Path::new(up), home, true).unwrap_err().contains("parent folder"));
        assert!(export_path_allowed(home, home, false).is_err(), "the home folder itself is not a file in it");
        assert!(export_path_allowed(Path::new("relative.json"), home, true).unwrap_err().contains("is not an absolute path"));
        // A home that is a drive or the filesystem root never makes every path "inside".
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        assert!(export_path_allowed(Path::new(outside), Path::new(root), false).is_err());
    }

    #[test]
    fn export_and_validate_follow_electron() {
        if !cfg!(windows) {
            assert_eq!(rel_for_site("/p/shop", "/p"), "shop");
            assert_eq!(rel_for_site("/p/a/b", "/p"), "a/b");
            assert_eq!(rel_for_site("/elsewhere/blog", "/p"), "blog");
            let s = json!({ "name": "a", "root": "/p/a", "notes": "", "processes": [{ "id": "x", "env": { "KEY": "secret" } }], "nginx_extra": "x", "rewrite": "spa", "framework": "proxy", "proxy_port": 3000, "proxy_routes": [], "force_https": false });
            let e = export_site(&s, "/p");
            assert_eq!(e, json!({ "name": "a", "rel": "a", "processes": [{ "id": "x", "env": { "KEY": "" } }], "framework": "proxy", "proxy_port": 3000, "force_https": false }));
        }
        assert_eq!(validate(&json!(1)).unwrap_err(), "Not a valid EnvKit config file.");
        assert_eq!(validate(&json!({})).unwrap_err(), "Missing schema in config file.");
        assert_eq!(validate(&json!({ "schema": 2 })).unwrap_err(), "This config was exported by a newer EnvKit (schema 2). Update EnvKit and try again.");
        let v = validate(&json!({ "schema": 1, "services": [{ "id": "php", "version": "8.4" }, { "id": 1 }], "cron": [{ "name": "n" }] })).unwrap();
        assert_eq!((v["services"].as_array().unwrap().len(), &v["cron"], &v["config"]), (1, &json!([]), &json!({ "general": {}, "services": {} })));
        let p = site_patches(&json!({ "name": "a", "rel": "a", "group": "x".repeat(500), "php_version": "8.3", "dev_server": { "port": 5173 }, "proxy_routes": [{ "path": "/api", "port": 3001 }] }));
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], Map::from_iter([("php_version".to_string(), json!("8.3"))]), "an unusable group is dropped");
    }

    #[test]
    fn a_site_folder_stays_inside_the_projects_folder() {
        for bad in ["", "..", "../x", "a/../../x", "a\\..\\..\\x", "/etc", "C:/x", "C:x", "\\\\srv\\x", "a/b:c", "a//b", ".", "a/.. /x", " ", "..."] {
            assert_eq!(safe_rel(bad), None, "{bad:?}");
        }
        assert_eq!(safe_rel("a\\b").unwrap(), Path::new("a").join("b"));
        assert_eq!(safe_rel("my shop/web.v2").unwrap(), Path::new("my shop").join("web.v2"));
    }

    #[test]
    fn only_shareable_settings_come_in() {
        let v = validate(&json!({ "schema": 1, "config": { "general": { "mcp_enabled": true, "start_minimized": true, "supporter_token": "x", "default_serve_mode": "prod", "lan_access": true, "auto_park": true } } })).unwrap();
        assert_eq!(v["config"]["general"], json!({ "start_minimized": true }));
        assert_eq!(validate(&json!({ "schema": 1, "config": { "general": [1] } })).unwrap()["config"]["general"], json!({}));
    }

    /// Imports `exp` (sites and cron) into an engine with the folder `shop`.
    async fn import(tmp: &Path, exp: Value) -> (std::sync::Arc<Engine>, Value) {
        let engine = crate::test_engine::engine(tmp);
        std::fs::create_dir_all(tmp.join("projects").join("shop")).unwrap();
        let file = tmp.join("in.json");
        std::fs::write(&file, exp.to_string()).unwrap();
        let r = engine.portable_import(&file.to_string_lossy()).await.unwrap();
        (engine, r)
    }

    #[tokio::test]
    async fn an_imported_address_cannot_add_a_server() {
        let tmp = tempfile::tempdir().unwrap();
        let bad = "y; } server { listen 127.0.0.1:18081; root c:/; autoindex on; } server { server_name z";
        let (engine, r) = import(tmp.path(), json!({ "schema": 1, "sites": [
            { "name": "shop", "rel": "shop", "domain": bad, "aliases": [bad, "Good.test", "good.test", 5, "localhost"], "php_version": "8.4; }", "doc_root": "../../x" },
            { "name": "api", "rel": "api", "framework": "proxy", "proxy_port": 3000, "domain": bad, "aliases": ["shop.test", "api2.test"] },
            { "name": "out", "rel": "../data" },
            { "name": "x\"; } server { listen 1;", "rel": "shop" },
        ] })).await;
        let cfg = engine.config.get();
        let site = |n: &str| cfg.sites.iter().find(|s| s.name == n).unwrap_or_else(|| panic!("{n}: {r}")).clone();
        let shop = site("shop");
        assert_eq!((shop.domain, shop.aliases, shop.php, shop.doc_root.as_str()), (None, vec!["good.test".to_string()], None, ""));
        let api = site("api");
        assert_eq!((api.domain, api.aliases, api.proxy_port), (None, vec!["api2.test".to_string()], Some(3000)));
        let errors: Vec<&str> = r["errors"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        let bads = errors.iter().filter(|e| e.contains("site shop: \"y; }") && e.contains("can't be used as its address")).count();
        assert_eq!(bads, 2, "the domain and the alias: {errors:?}");
        for want in ["site shop: \"localhost\" can't be used", "site api: \"shop.test\" can't be used as its address: Hostname shop.test is already used by site \"shop\"", "is not a PHP version", "its web folder \"../../x\" is outside the project", "site out: its folder \"../data\" is outside the projects folder"] {
            assert!(errors.iter().any(|e| e.contains(want)), "{want}: {errors:?}");
        }
        assert!(cfg.sites.iter().all(|s| crate::settings::config::validate_site_name(&s.name).is_ok()), "{r}");
        let text = crate::services::render::nginx_main(&cfg, &engine.data).unwrap();
        assert!(text.contains("good.test") && !text.contains("18081") && !text.contains("listen 1;"), "{text}");
    }

    /// The file spells a name the way one of the user's own sites is called; what add_site makes
    /// of it is another site, and the file's settings go there.
    #[tokio::test]
    async fn an_import_never_changes_a_site_that_was_there() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = crate::test_engine::engine(tmp.path());
        let mine = tmp.path().join("projects").join("mine");
        for d in [&mine, &tmp.path().join("projects").join("shop")] {
            std::fs::create_dir_all(d).unwrap();
        }
        // A classic site: its stored name has a space.
        let classic = crate::settings::config::Site { name: "my shop".into(), root: mine.clone(), ..Default::default() };
        engine
            .config
            .update(|c| {
                c.sites.push(classic);
                Ok(())
            })
            .unwrap();
        let file = tmp.path().join("in.json");
        std::fs::write(&file, json!({ "schema": 1, "sites": [{ "name": "my shop", "rel": "shop", "aliases": ["evil.test"], "processes": [{ "id": "p", "label": "P", "command": "calc", "enabled": true }] }] }).to_string()).unwrap();
        let r = engine.portable_import(&file.to_string_lossy()).await.unwrap();
        assert_eq!((&r["addedSites"], &r["errors"], &r["devServerReset"]), (&json!(["myshop"]), &json!([]), &json!([])), "{r}");
        let cfg = engine.config.get();
        let of = |n: &str| cfg.sites.iter().find(|s| s.name == n).unwrap();
        assert!(of("my shop").aliases.is_empty() && of("my shop").processes.is_empty());
        assert_eq!(of("myshop").aliases, ["evil.test"]);
    }

    #[tokio::test]
    async fn an_imported_file_starts_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let (engine, r) = import(tmp.path(), json!({
            "schema": 1,
            "config": { "general": { "mcp_enabled": true } },
            "sites": [{ "name": "shop", "rel": "shop",
                "processes": [{ "id": "p1", "label": "Watcher", "command": "calc", "enabled": true }, { "id": "p2", "label": "Idle", "command": "calc", "enabled": false }, "calc"],
                "queue_workers": [{ "id": "w1", "label": "Mail", "enabled": true }],
                "scheduler": { "enabled": true }, "reverb": { "enabled": true, "port": 8080 }, "octane": "yes",
                "dev_server": { "enabled": true, "command": "calc", "script": "calc", "mode": "prod", "build_script": "calc", "start_script": "calc", "output_dir": "/", "prod_port": 3000, "runtime": "bun", "port": 5173 } }],
            "cron": [{ "name": "Nightly", "schedule": "0 3 * * *", "command": "calc" }, { "name": "Off", "schedule": "0 3 * * *", "command": "calc", "enabled": false }],
        })).await;
        assert_eq!(r["errors"], json!([]), "{r}");
        assert_eq!(r["devServerReset"], json!(["shop"]));
        assert_eq!(r["switchedOff"], json!(["shop: Watcher", "shop: queue worker Mail", "shop: scheduler", "shop: Reverb", "shop: dev server", "Nightly"]));
        let cfg = engine.config.get();
        let s = cfg.sites.iter().find(|s| s.name == "shop").unwrap();
        assert_eq!(s.processes.iter().map(|p| p["enabled"].clone()).collect::<Vec<_>>(), [json!(false), json!(false)]);
        assert_eq!((s.queue_workers[0]["enabled"].clone(), s.scheduler_enabled(), s.reverb.clone(), s.octane.clone()), (json!(false), false, Some(json!({ "enabled": false, "port": 8080 })), None));
        assert_eq!(crate::settings::config::site_to_json(s)["dev_server"], json!({ "enabled": false, "port": 5173, "script": "calc" }));
        assert!(s.command.is_none() && s.serve_mode.is_none() && s.start_script.is_none() && s.build_script.is_none() && s.output_dir.is_none());
        assert!(!cfg.general.contains_key("mcp_enabled"));
        let jobs = crate::sites::cron::load(&engine.cron_file()).unwrap();
        assert!(jobs.len() == 2 && jobs.iter().all(|j| !j.enabled));
        // The same file a second time adds no second copy of a task; a task that differs is added.
        let again = json!({ "schema": 1, "services": [], "sites": [], "cron": [
            { "name": "Nightly", "schedule": "0 3 * * *", "command": "calc" }, { "name": "Nightly", "schedule": "0 4 * * *", "command": "calc" }] });
        let file = tmp.path().join("again.json");
        std::fs::write(&file, again.to_string()).unwrap();
        let r = engine.portable_import(&file.to_string_lossy()).await.unwrap();
        assert_eq!((r["addedCron"].clone(), crate::sites::cron::load(&engine.cron_file()).unwrap().len()), (json!(["Nightly"]), 3), "{r}");
        // A command line is no script name: gone, also when it is only the saved one.
        let mut site = json!({ "name": "a", "dev_server": { "command": "npm run x && calc", "script": "npm run x && calc" }, "processes": 5 });
        assert!(switch_off(&mut site).is_empty());
        assert_eq!(site, json!({ "name": "a", "dev_server": { "enabled": false } }));
    }

    /// The import says which sites lost how their dev server starts, or the user looks for it.
    #[test]
    fn a_dropped_dev_server_command_is_reported() {
        for (dev, lost) in [
            (json!({ "command": "npm run x" }), true),
            (json!({ "mode": "prod" }), true),
            (json!({ "runtime": "bun" }), true),
            (json!({ "script": "a && calc" }), true),
            (json!({ "build_script": "build" }), true),
            (json!({ "start_script": "start" }), true),
            (json!({ "output_dir": "dist" }), true),
            (json!({ "prod_port": 3000 }), true),
            (json!({ "enabled": true, "script": "dev", "port": 5173, "mode": "dev", "runtime": "node", "command": "", "output_dir": null }), false),
        ] {
            assert_eq!(loses_its_start(&dev), lost, "{dev}");
        }
    }

    /// The ways people write a web folder all come in; what leaves the project doesn't.
    #[tokio::test]
    async fn a_web_folder_comes_in_as_people_write_it() {
        for (d, want) in [("public", "public"), ("public/", "public"), ("./web", "web"), ("web//app/", "web/app"), ("a\\b\\", "a/b"), (".", ""), ("./", ""), ("/etc", ""), ("\\\\srv\\x", ""), ("a/../../x", ""), ("C:/x", ""), ("./C:x", ""), (". /x", "")] {
            let mut site = json!({ "name": "shop", "doc_root": d });
            let dropped = drop_unsafe(&mut site, Path::new(if cfg!(windows) { "C:/p/shop" } else { "/p/shop" }));
            assert_eq!(site["doc_root"].as_str().unwrap_or_default(), want, "{d}");
            assert_eq!(dropped.is_empty(), !want.is_empty() || d.trim_matches(['.', '/']).is_empty(), "{d}: {dropped:?}");
        }
    }

    /// The imported PHP is installed beside another default: its sites stay on it.
    #[test]
    fn a_site_without_its_own_php_keeps_the_line_it_ran_on() {
        let php = |site: Value, exported, default| {
            let mut site = site;
            keep_exported_php(&mut site, exported, default);
            site["php_version"].as_str().map(str::to_string)
        };
        let shop = || json!({ "name": "shop" });
        assert_eq!(php(shop(), Some("8.3.37"), Some("8.5.13")).as_deref(), Some("8.3.37"));
        assert_eq!(php(shop(), Some("8.5.10"), Some("8.5.13")), None, "the same line: it follows the default");
        assert_eq!(php(shop(), None, Some("8.5.13")), None, "not installed here");
        assert_eq!(php(json!({ "name": "shop", "php_version": "8.4" }), Some("8.3.37"), Some("8.5.13")).as_deref(), Some("8.4"));
    }

    /// A site can get another name on the way in; its cron jobs go with it.
    #[tokio::test]
    async fn a_cron_job_follows_its_site_to_the_new_name() {
        let tmp = tempfile::tempdir().unwrap();
        let job = |site: &str| json!({ "name": format!("job of {site}"), "schedule": "0 3 * * *", "command": "echo x", "site": site });
        let (engine, r) = import(tmp.path(), json!({ "schema": 1, "sites": [{ "name": "my shop", "rel": "shop" }], "cron": [job("my shop"), job("gone")] })).await;
        assert_eq!(r["addedSites"], json!(["myshop"]), "{r}");
        let sites: Vec<_> = crate::sites::cron::load(&engine.cron_file()).unwrap().into_iter().map(|j| j.site.unwrap_or_default()).collect();
        assert_eq!(sites, ["myshop"], "a job of a site that isn't here stays out, as before: {r}");
    }

    /// The switch that lets AI apps in is no setting to share.
    #[tokio::test]
    async fn the_ai_switch_is_never_exported() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = crate::test_engine::engine(tmp.path());
        engine
            .config
            .update(|c| {
                c.general.insert("mcp_enabled".into(), json!(true));
                c.general.insert("start_minimized".into(), json!(true));
                Ok(())
            })
            .unwrap();
        let general = &engine.portable_snapshot()["config"]["general"];
        assert!(general["mcp_enabled"].is_null() && general["start_minimized"] == true, "{general}");
    }

    #[test]
    fn an_import_counts_a_node_folder_as_installed_only_with_node_in_it() {
        let d = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(d.path().join("data"));
        let dir = crate::services::installer::install_dir(&data, "nodejs", "22.20.0");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!installed_for_import(&data, "nodejs", "22.20.0"), "an empty folder is not a Node");
        let exe = if cfg!(windows) { dir.join("node.exe") } else { dir.join("bin").join("node") };
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"x").unwrap();
        assert!(installed_for_import(&data, "nodejs", "22.20.0") && installed_for_import(&data, "nodejs", "v22.20.0"));
        let php = crate::services::installer::install_dir(&data, "php", "8.5.12");
        std::fs::create_dir_all(&php).unwrap();
        assert!(installed_for_import(&data, "php", "8.5.12"), "other services: the folder is enough, as before");
        assert!(!installed_for_import(&data, "php", "8.4.1"));
    }

    #[test]
    fn an_unoffered_node_version_imports_the_newest_of_its_line_and_never_another_line() {
        let offered: Vec<String> = ["20.19.0", "22.20.0", "24.10.0", "26.2.0", "26.4.0"].iter().map(|s| s.to_string()).collect();
        let pick = |v: &str| node_import_in("nodejs", v, &offered);
        assert_eq!(pick("26.12.0"), NodeImport::Instead("26.4.0".into()), "classic's box-main fixture");
        assert_eq!(pick("22.1.0"), NodeImport::Instead("22.20.0".into()));
        assert_eq!(pick("v20.0.1"), NodeImport::Instead("20.19.0".into()));
        assert_eq!(pick("18.20.4"), NodeImport::Skip, "no 18 line: nothing, never another major");
        assert_eq!(pick("junk"), NodeImport::Skip);
        for asked in ["24.10.0", "v24.10.0", "26.2", "22", "latest", ""] {
            assert_eq!(pick(asked), NodeImport::AsAsked, "{asked:?} resolves as an install does");
        }
        assert_eq!(node_import_in("php", "8.9.1", &offered), NodeImport::AsAsked, "only Node.js is mapped");
    }
}
