//! FrankenPHP worker mode for a site (Electron's src/engine/frankenphp-worker.ts): the app boots
//! once and serves requests from memory, inside EnvKit's own FrankenPHP (`php_server { worker }`).
//! A Laravel site runs Octane's own worker script with APP_BASE_PATH (no `octane:start`).
//!
//! A worker that throws at boot stops the whole FrankenPHP ("failed to initialize workers"), often a
//! moment after its port already answered. So every start and reload with workers waits for the log's
//! verdict ([`verdict`]), and a site whose worker didn't boot is served without it ([`take_out`])
//! until the next start somebody asks for, or the next save of its worker settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value};

use crate::settings::config::Site;
use crate::base::sync::Lock;

/// Worker script when a non-Laravel site doesn't name one (Symfony's front controller).
pub const DEFAULT_FILE: &str = "public/index.php";
/// Octane's FrankenPHP worker, relative to the Laravel app folder.
pub const OCTANE_FILE: &str = "vendor/laravel/octane/bin/frankenphp-worker.php";
pub const MAX_NUM: i64 = 256;
/// Threads per worker when the site doesn't say (FrankenPHP's own default is 2 × CPU cores per
/// block, and a site's block loads for HTTP and HTTPS).
pub const DEFAULT_NUM: i64 = 2;
/// How long a start or reload waits for the workers' verdict.
pub const BOOT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
/// The same for a worker the sites wait for already: PHP gives a database that doesn't answer 60 s.
pub const SLOW_BOOT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(70);
/// Folders whose PHP files are the app's code; a save there restarts the worker. Never the whole
/// root: compiled Blade views and Symfony's var/cache would restart it in a loop.
const WATCH_DIRS: [&str; 8] = ["app", "src", "config", "routes", "resources", "templates", "lib", "bootstrap/app.php"];

/// The worker settings as patched by `set_frankenphp_worker`: `file`/`num` None = keep,
/// Some(None) = remove.
pub struct Patch {
    pub enabled: Option<bool>,
    pub file: Option<Option<String>>,
    pub num: Option<Option<f64>>,
}

fn app_dir(site: &Site) -> PathBuf {
    if site.framework() == "laravel" {
        site.app_dir()
    } else {
        site.root.clone()
    }
}

/// workerFilePath: the worker script's absolute path, or None when it would leave the project.
pub fn file_path(site: &Site, file: Option<&str>) -> Option<PathBuf> {
    let root = crate::sites::project_tasks::resolve_path(Path::new("/"), &site.root.to_string_lossy());
    let given = file.unwrap_or("").trim();
    let abs = if !given.is_empty() {
        crate::sites::project_tasks::resolve_path(&root, given)
    } else if site.framework() == "laravel" {
        crate::sites::project_tasks::resolve_path(&app_dir(site), OCTANE_FILE)
    } else {
        crate::sites::project_tasks::resolve_path(&root, DEFAULT_FILE)
    };
    match abs.strip_prefix(&root) {
        Ok(rel) if !rel.as_os_str().is_empty() => Some(abs),
        _ => None,
    }
}

/// workerEnableRefusal: why worker mode can't be turned on for this site.
pub fn enable_refusal(site: &Site, file: Option<&str>, num: Option<f64>) -> Option<String> {
    let framework = site.framework();
    if framework == "proxy" || crate::sites::framework::NODE_FRAMEWORKS.contains(&framework.as_str()) {
        return Some("Worker mode is only available for PHP sites".into());
    }
    if site.custom_config {
        return Some("Turn off Custom config first — the vhost is user-owned".into());
    }
    if site.octane.as_ref().is_some_and(|o| o["enabled"] == true) {
        return Some("Turn off Octane first — it already runs this site".into());
    }
    if let Some(n) = num {
        if n.fract() != 0.0 || !(1.0..=MAX_NUM as f64).contains(&n) {
            return Some(format!("Worker threads must be a whole number from 1 to {MAX_NUM}"));
        }
    }
    let Some(abs) = file_path(site, file) else { return Some("The worker script must be inside the project folder".into()) };
    if !abs.to_string_lossy().to_lowercase().ends_with(".php") {
        return Some("The worker script must be a .php file".into());
    }
    if !abs.exists() {
        if framework == "laravel" && file.unwrap_or("").trim().is_empty() {
            return Some("Laravel runs in worker mode through Laravel Octane. Install it first: composer require laravel/octane".into());
        }
        return Some(format!("Worker script not found: {}", abs.display()));
    }
    None
}

fn stored_file(w: &Value) -> Option<&str> {
    w.get("file").and_then(Value::as_str)
}

fn stored_num(w: &Value) -> Option<f64> {
    w.get("num").and_then(Value::as_f64)
}

/// setSiteFrankenphpWorker's check and mergeSitePatch: the new `frankenphp_worker` value (None
/// = the key goes), refused with Electron's reason when it would be on and can't be.
pub fn apply_patch(site: &Site, patch: &Patch) -> Result<Option<Value>, String> {
    let current = site.frankenphp_worker.clone().unwrap_or(Value::Object(Map::new()));
    let file = match &patch.file {
        None => stored_file(&current).map(str::to_string),
        Some(f) => f.clone(),
    };
    let num = match patch.num {
        None => stored_num(&current),
        Some(n) => n,
    };
    if patch.enabled.unwrap_or(current["enabled"] == true) {
        if let Some(r) = enable_refusal(site, file.as_deref(), num) {
            return Err(r);
        }
    }
    let mut w = current.as_object().cloned().unwrap_or_default();
    if let Some(on) = patch.enabled {
        w.insert("enabled".into(), Value::Bool(on));
    }
    match &patch.file {
        Some(None) => {
            w.remove("file");
        }
        Some(Some(f)) if f.trim().is_empty() => {
            w.remove("file");
        }
        Some(Some(f)) => {
            w.insert("file".into(), Value::from(f.trim()));
        }
        None => {}
    }
    match patch.num {
        Some(None) => {
            w.remove("num");
        }
        Some(Some(n)) => {
            let v = if n.fract() == 0.0 && n.abs() < 1e15 { Value::from(n as i64) } else { serde_json::Number::from_f64(n).map(Value::Number).unwrap_or(Value::Null) };
            w.insert("num".into(), v);
        }
        None => {}
    }
    let truthy = |v: Option<&Value>| match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        _ => false,
    };
    Ok((truthy(w.get("enabled")) || truthy(w.get("file")) || truthy(w.get("num"))).then_some(Value::Object(w)))
}

/// renderableWorker: the worker to render.
#[derive(Debug, PartialEq)]
pub struct Rendered {
    pub file: PathBuf,
    pub num: i64,
    pub env: Vec<(String, String)>,
    pub watch: Vec<String>,
    /// `match *`: every non-static request goes to the worker, needed when it isn't the
    /// document root's index.php (php_server routes only to index.php).
    pub match_all: bool,
}

/// A share block can serve this site without its worker, so the app boots per request and a
/// visitor's request can have debug off. FrankenPHP before 1.12.7 finds a worker by its script for
/// every address of the process, and a site without an index.php has nothing else to serve.
/// `version`: the FrankenPHP that runs, None when it isn't known.
pub fn share_without_worker(site: &Site, version: Option<&str>) -> bool {
    let new_enough = version.is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()) && crate::services::installer::version_key(v) >= crate::services::installer::version_key("1.12.7"));
    new_enough && site.served_dir().join("index.php").is_file()
}

/// The version of the installed FrankenPHP a render is for.
pub fn installed_version(data: &crate::base::paths::DataDir) -> Option<String> {
    crate::services::installer::active_dir(data, "frankenphp")?.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// Sites whose worker didn't boot (by folder and name) and why: served without it.
static SUSPENDED: Mutex<BTreeMap<(PathBuf, String), String>> = Mutex::new(BTreeMap::new());

fn key(site: &Site) -> (PathBuf, String) {
    (site.root.clone(), site.name.clone())
}

/// Why this site's worker was taken out, while worker mode is on for it.
pub fn suspension(site: &Site) -> Option<String> {
    site.frankenphp_worker.as_ref().filter(|w| w["enabled"] == true)?;
    SUSPENDED.guard().get(&key(site)).cloned()
}

/// The next render has this site's worker again.
pub fn resume(site: &Site) {
    SUSPENDED.guard().remove(&key(site));
}

/// Whether the log written since a start or reload says how the workers did: Some(true) = they are
/// up, Some(false) = one didn't boot, None = not known yet.
pub fn verdict(log: &str) -> Option<bool> {
    if log.to_ascii_lowercase().contains(INIT_FAILED) {
        return Some(false);
    }
    log.contains("\"msg\":\"FrankenPHP started").then_some(true)
}

const INIT_FAILED: &str = "failed to initialize workers";

/// One spelling for a path in a log line: JSON doubles its backslashes, once per nesting.
fn flat(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let c = if c == '\\' { '/' } else { c };
        if c != '/' || !out.ends_with('/') {
            out.push(c);
        }
    }
    if cfg!(windows) { out.to_lowercase() } else { out }
}

/// The sites whose worker FrankenPHP says didn't boot. All of them when it names no script; none
/// when it names one of nobody's (a worker in a Custom config vhost).
fn boot_failures<'a>(log: &str, sites: &'a [Site]) -> Vec<&'a Site> {
    let said: Vec<String> = log.lines().filter_map(|l| Some(flat(&l[l.to_ascii_lowercase().find(INIT_FAILED)?..]))).collect();
    if said.is_empty() {
        return vec![];
    }
    let with_worker: Vec<&Site> = sites.iter().filter(|s| runs(s)).collect();
    if !said.iter().any(|t| t.to_lowercase().contains(".php")) {
        return with_worker;
    }
    let named = |s: &&Site| {
        let Some(file) = worker_file(s) else { return false };
        // FrankenPHP may name the file a link leads to.
        let real = crate::services::ftp::dunce_canon(&file);
        std::iter::once(file).chain(real).map(|f| flat(&f.to_string_lossy())).any(|f| said.iter().any(|t| says_path(t, &f)))
    };
    with_worker.into_iter().filter(named).collect()
}

/// Whether `text` has this path from its start: `/app/x.php` is not in `/srv/app/x.php`.
fn says_path(text: &str, path: &str) -> bool {
    text.match_indices(path).any(|(at, _)| !text[..at].ends_with(|c: char| c.is_alphanumeric() || "._-".contains(c)))
}

fn worker_file(site: &Site) -> Option<PathBuf> {
    file_path(site, site.frankenphp_worker.as_ref().and_then(stored_file))
}

/// After a start or reload that ended in "failed to initialize workers": the sites it is about are
/// served without their worker from the next render on. Their names; empty when the failure isn't
/// about a site's worker, and then nothing changed.
pub fn take_out(log: &str, sites: &[Site]) -> Vec<String> {
    let failed = boot_failures(log, sites);
    let found: Vec<(&Site, String)> = failed.iter().map(|s| (*s, failure_message(s, boot_error(log, s, sites).as_deref(), &own_reason(log)))).collect();
    let mut all = SUSPENDED.guard();
    found
        .into_iter()
        .map(|(s, why)| {
            all.insert(key(s), why);
            s.name.clone()
        })
        .collect()
}

/// FrankenPHP's own words: "worker … has not reached frankenphp_handle_request()".
fn own_reason(log: &str) -> String {
    let line = |l: &str| {
        let v: Value = serde_json::from_str(l).ok()?;
        ["msg", "error"].iter().find_map(|k| v[*k].as_str()?.split_once(INIT_FAILED).map(|(_, r)| r.trim_start_matches(':').trim().to_string()))
    };
    let why = log.lines().find_map(line).unwrap_or_default();
    why.strip_prefix("too many consecutive failures:").unwrap_or(&why).trim().chars().take(400).collect()
}

const NO_LOOP: &str = "has not reached frankenphp_handle_request";

/// What the site's page says. A script of the user's own that ends without an error and without the
/// request loop (a plain index.php) is told what a worker script needs; "fix it" says nothing there.
fn failure_message(site: &Site, php_error: Option<&str>, own: &str) -> String {
    let name = &site.name;
    let again = "Then restart FrankenPHP, or turn worker mode off and on.";
    let plain = |why: &str| {
        let why = if why.is_empty() { "its script did not start (see FrankenPHP's log)" } else { why };
        let stop = if why.ends_with(['.', '!', '?']) { "" } else { "." };
        format!("The FrankenPHP worker for {name} failed to start: {why}{stop} The site runs without its worker until you fix this. {again}")
    };
    if let Some(e) = php_error {
        return plain(e);
    }
    let octane = crate::sites::project_tasks::resolve_path(&app_dir(site), OCTANE_FILE);
    match worker_file(site).filter(|f| *f != octane && own.contains(NO_LOOP)) {
        Some(file) => {
            let script = file.strip_prefix(&site.root).unwrap_or(&file).to_string_lossy().replace('\\', "/");
            let laravel = if site.framework() == "laravel" { " For Laravel, leave Worker script empty to use Octane's." } else { "" };
            format!("The FrankenPHP worker for {name} failed to start: {script} ended without calling frankenphp_handle_request(), so FrankenPHP can't use it as a worker. A worker script needs that loop (Symfony 7.4 and later have it built in, a plain index.php does not).{laravel} The site runs without its worker until you pick a script that has it, or turn worker mode off.")
        }
        None => plain(own),
    }
}

/// The PHP error this site's worker ended in, when the log has one that is surely its own.
fn boot_error(log: &str, site: &Site, sites: &[Site]) -> Option<String> {
    let root = |s: &Site| format!("{}/", flat(&s.root.to_string_lossy()).trim_end_matches('/'));
    let mine = root(site);
    let others: Vec<String> = sites.iter().filter(|s| s.name != site.name && s.frankenphp_worker.is_some()).map(root).filter(|r| *r != mine).collect();
    let errors = php_errors(log);
    if let Some((e, _)) = errors.iter().find(|(_, all)| flat(all).contains(&mine)) {
        return Some(e.clone());
    }
    let mut rest: Vec<&String> = errors.iter().filter(|(_, all)| !others.iter().any(|o| flat(all).contains(o))).map(|(e, _)| e).collect();
    rest.dedup();
    match rest[..] {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// The PHP errors in FrankenPHP's log, each with all it was printed with: PHP's own ("<b>Fatal
/// error</b>:  Uncaught …"), Octane's JSON line, and Laravel's console page ("In web.php line 16:").
fn php_errors(log: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let lines: Vec<&str> = log.lines().collect();
    let short = |s: &str| s.trim().chars().take(400).collect::<String>();
    for (i, line) in lines.iter().enumerate() {
        let json = serde_json::from_str::<Value>(line).ok();
        let text = json.as_ref().and_then(|v| v["msg"].as_str()).unwrap_or(line);
        if let Some(t) = serde_json::from_str::<Value>(text).ok().filter(|t| t["class"].is_string() && t["message"].is_string()) {
            let said = |k: &str| t[k].as_str().unwrap_or_default().to_string();
            out.push((short(&format!("{}: {} in {} on line {}", said("class"), said("message"), said("file"), t["line"])), text.to_string()));
        } else if let Some(at) = ["Fatal error", "Parse error"].iter().filter_map(|k| text.find(k)).min() {
            let rest = text[at + "Fatal error".len()..].trim_start_matches("</b>").trim_start_matches(':');
            let first = rest.split(['\n', '\r']).find(|l| !l.trim().is_empty()).unwrap_or_default();
            // (0 is no limit: this is how FrankenPHP ends the old workers at a reload.)
            if !first.contains("Maximum execution time of 0 seconds") {
                out.push((short(&without_html(first)), text.to_string()));
            }
        } else if let Some(place) = json.is_none().then(|| console_place(line)).flatten() {
            if let Some(m) = console_message(&lines[i + 1..]) {
                out.push((short(&format!("{m} ({place})")), m));
            }
        }
    }
    out
}

fn without_html(s: &str) -> String {
    let mut out = s.to_string();
    for tag in ["<b>", "</b>", "<br />"] {
        out = out.replace(tag, "");
    }
    for (code, c) in [("&quot;", "\""), ("&#039;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")] {
        out = out.replace(code, c);
    }
    out
}

/// "In web.php line 16:" → "web.php line 16".
fn console_place(line: &str) -> Option<&str> {
    let place = line.trim().strip_prefix("In ")?.strip_suffix(':')?;
    let (_, n) = place.rsplit_once(" line ")?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then_some(place)
}

/// The message under it: an indented block, cut to the console's width. Two threads that fail at
/// once print their lines in between each other's, so a line seen already is left out.
fn console_message(after: &[&str]) -> Option<String> {
    let mut block: Vec<&str> = vec![];
    for l in after.iter().take(40).filter(|l| console_place(l).is_none()).skip_while(|l| l.trim().is_empty()) {
        if l.trim().is_empty() || !l.starts_with("  ") {
            break;
        }
        if !block.contains(l) {
            block.push(l);
        }
    }
    let last = block.len().checked_sub(1)?;
    let part = |(i, l): (usize, &&str)| if i == last { l[2..].to_string() } else { l[2..].strip_suffix("  ").unwrap_or(&l[2..]).to_string() };
    Some(block.iter().enumerate().map(part).collect::<String>().trim().to_string())
}

/// The worker to render for a site, or None when worker mode is off, unusable, or its worker
/// didn't boot ([`take_out`]).
pub fn renderable(site: &Site) -> Option<Rendered> {
    let w = site.frankenphp_worker.as_ref()?;
    if w["enabled"] != true || suspension(site).is_some() {
        return None;
    }
    let (file, num) = (stored_file(w), stored_num(w));
    if enable_refusal(site, file, num).is_some() {
        return None;
    }
    let path = file_path(site, file)?;
    let base = app_dir(site);
    let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let mut env = vec![];
    if site.framework() == "laravel" {
        // Octane's bootstrap.php finds the app through APP_BASE_PATH.
        env.push(("APP_BASE_PATH".to_string(), slashes(&base)));
        env.push(("APP_PUBLIC_PATH".to_string(), slashes(&base.join("public"))));
        env.push(("LARAVEL_OCTANE".to_string(), "1".to_string()));
    }
    let mut watch = vec![format!("{}/*.php", slashes(path.parent().unwrap_or(&base)))];
    for d in WATCH_DIRS.iter().filter(|d| base.join(d).exists()) {
        watch.push(if d.ends_with(".php") { slashes(&base.join(d)) } else { format!("{}/**/*.{{php,yaml,yml,twig,xml}}", slashes(&base.join(d))) });
    }
    watch.push(slashes(&base.join(".env")));
    let mut seen = vec![];
    watch.retain(|p| {
        let fresh = !seen.contains(p);
        seen.push(p.clone());
        fresh
    });
    let index = site.served_dir().join("index.php");
    let match_all = slashes(&path).to_lowercase() != slashes(&index).to_lowercase();
    Some(Rendered { file: path, num: num.map(|n| n as i64).unwrap_or(DEFAULT_NUM), env, watch, match_all })
}

/// Whether FrankenPHP's config has a worker for this site.
pub fn runs(site: &Site) -> bool {
    !site.disabled && !site.asleep && renderable(site).is_some()
}

/// workerBlock: the `worker { … }` directive inside `php_server`.
pub fn block(w: &Rendered) -> String {
    let mut lines = vec![format!("file {}", crate::services::caddy::path_literal(&w.file)), format!("num {}", w.num)];
    for (k, v) in &w.env {
        lines.push(format!("env {k} \"{}\"", v.replace('\\', "/").replace('"', "\\\"")));
    }
    for p in &w.watch {
        lines.push(format!("watch \"{}\"", p.replace('"', "\\\"")));
    }
    if w.match_all {
        lines.push("match *".into());
    }
    format!("worker {{\n{}\n\t\t}}", lines.iter().map(|l| format!("\t\t\t{l}")).collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn site(root: &Path, extra: Value) -> Site {
        let mut v = json!({ "name": "app", "root": root });
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        crate::settings::config::site_from_json(&v).unwrap()
    }

    #[test]
    fn a_share_can_be_served_without_worker_from_1_12_7() {
        let d = tempfile::tempdir().unwrap();
        let site = site(d.path(), json!({}));
        assert!(!share_without_worker(&site, Some("1.13.0")), "no index.php: only the worker can serve it");
        std::fs::write(d.path().join("index.php"), "").unwrap();
        assert!(!share_without_worker(&site, Some("1.12.6")) && !share_without_worker(&site, None) && !share_without_worker(&site, Some("latest")));
        assert!(share_without_worker(&site, Some("1.12.7")) && share_without_worker(&site, Some("1.13.0")));
    }

    #[test]
    fn refusals_in_electrons_order() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        assert_eq!(enable_refusal(&site(root, json!({ "custom_config": true })), None, None).unwrap(), "Turn off Custom config first — the vhost is user-owned");
        assert_eq!(enable_refusal(&site(root, json!({ "octane": { "enabled": true, "port": 8000 } })), None, None).unwrap(), "Turn off Octane first — it already runs this site");
        assert_eq!(enable_refusal(&site(root, json!({})), None, Some(0.0)).unwrap(), "Worker threads must be a whole number from 1 to 256");
        assert_eq!(enable_refusal(&site(root, json!({})), None, Some(2.5)).unwrap(), "Worker threads must be a whole number from 1 to 256");
        assert_eq!(enable_refusal(&site(root, json!({})), Some("../x.php"), None).unwrap(), "The worker script must be inside the project folder");
        assert_eq!(enable_refusal(&site(root, json!({})), Some("worker.txt"), None).unwrap(), "The worker script must be a .php file");
        assert!(enable_refusal(&site(root, json!({})), None, None).unwrap().starts_with("Worker script not found: "));
        std::fs::write(root.join("artisan"), "").unwrap();
        assert_eq!(enable_refusal(&site(root, json!({ "framework": "laravel" })), None, None).unwrap(), "Laravel runs in worker mode through Laravel Octane. Install it first: composer require laravel/octane");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/index.php"), "<?php").unwrap();
        std::fs::remove_file(root.join("artisan")).unwrap();
        assert_eq!(enable_refusal(&site(root, json!({})), None, None), None);
    }

    #[test]
    fn patch_merge_and_render() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("public/index.php"), "<?php").unwrap();
        std::fs::write(root.join("worker.php"), "<?php").unwrap();
        let s = site(root, json!({ "doc_root": "public" }));
        let on = apply_patch(&s, &Patch { enabled: Some(true), file: None, num: Some(Some(4.0)) }).unwrap().unwrap();
        assert_eq!(on, json!({ "enabled": true, "num": 4 }));
        let s = site(root, json!({ "doc_root": "public", "frankenphp_worker": on }));
        let r = renderable(&s).unwrap();
        assert_eq!((r.num, r.match_all), (4, false));
        let rs = |p: &Path| p.to_string_lossy().replace('\\', "/");
        assert_eq!(r.watch, [format!("{}/public/*.php", rs(root)), format!("{}/src/**/*.{{php,yaml,yml,twig,xml}}", rs(root)), format!("{}/.env", rs(root))]);
        // Another script: `match *`; an empty file goes back to the default; off keeps the rest.
        let s2 = site(root, json!({ "doc_root": "public", "frankenphp_worker": { "enabled": true, "file": "worker.php" } }));
        assert!(renderable(&s2).unwrap().match_all);
        assert!(block(&renderable(&s2).unwrap()).contains("\t\t\tnum 2\n") && block(&renderable(&s2).unwrap()).ends_with("\t\t\tmatch *\n\t\t}"));
        assert_eq!(apply_patch(&s2, &Patch { enabled: None, file: Some(Some(" ".into())), num: None }).unwrap(), Some(json!({ "enabled": true })));
        assert_eq!(apply_patch(&s2, &Patch { enabled: Some(false), file: Some(None), num: None }).unwrap(), None, "nothing left: the key goes");
        assert_eq!(apply_patch(&s2, &Patch { enabled: Some(false), file: None, num: None }).unwrap(), Some(json!({ "enabled": false, "file": "worker.php" })));
        // Turning it off never checks the script.
        let gone = site(root, json!({ "frankenphp_worker": { "enabled": true, "file": "missing.php" } }));
        assert!(apply_patch(&gone, &Patch { enabled: Some(true), file: None, num: None }).unwrap_err().starts_with("Worker script not found: "));
        assert!(apply_patch(&gone, &Patch { enabled: Some(false), file: None, num: None }).is_ok());
        assert_eq!(renderable(&gone), None);
    }

    fn worker_site(root: &Path, name: &str, extra: Value) -> Site {
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/index.php"), "<?php").unwrap();
        let mut s = site(root, json!({ "name": name, "frankenphp_worker": { "enabled": true } }));
        if let Some(f) = extra["file"].as_str() {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "<?php").unwrap();
            s.frankenphp_worker = Some(json!({ "enabled": true, "file": f }));
        }
        s
    }

    fn line(msg: &str) -> String {
        json!({ "level": "info", "logger": "http.handlers.php", "msg": msg }).to_string()
    }

    fn init_failed(file: &Path) -> String {
        json!({ "level": "error", "msg": format!("loading initial config: loading new config: frankenphp app module: start: failed to initialize workers: too many consecutive failures: worker {} has not reached frankenphp_handle_request()", file.display()) }).to_string()
    }

    #[test]
    fn the_log_says_which_worker_did_not_boot_and_why() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        let sites = [worker_site(&a, "a", json!({})), worker_site(&b, "b", json!({ "file": "bin/worker.php" }))];
        let (fa, fb) = (a.join("public").join("index.php"), b.join("bin").join("worker.php"));
        let started = json!({ "msg": "FrankenPHP started 🐘" }).to_string();
        assert_eq!((verdict(&started), verdict("{}"), verdict(&format!("{started}\n{}", init_failed(&fa)))), (Some(true), None, Some(false)));

        // PHP's own page, of both apps: each gets its own.
        let fatal = |f: &Path, what: &str| line(&format!("<br />\n<b>Fatal error</b>:  Uncaught Exception: {what} &quot;x&quot; in {}:2\nStack trace:\n#0 {{main}}\n  thrown in <b>f</b>", f.display()));
        // (At a reload FrankenPHP ends the old workers first, in these words.)
        let ended = line(&format!("<br />\n<b>Fatal error</b>:  Maximum execution time of 0 seconds exceeded in <b>{}</b> on line <b>1</b>", fb.display()));
        let log = [ended, fatal(&fa, "one"), fatal(&fb, "two"), init_failed(&fb)].join("\n");
        assert_eq!(take_out(&log, &sites), ["b"]);
        assert_eq!(suspension(&sites[0]), None);
        let why = suspension(&sites[1]).unwrap();
        assert!(why.starts_with(&format!("The FrankenPHP worker for b failed to start: Uncaught Exception: two \"x\" in {}:2. The site runs without", fb.display())), "{why}");
        assert!(renderable(&sites[1]).is_none() && renderable(&sites[0]).is_some());
        // Taken out already: nothing left to take out for the same words.
        assert!(take_out(&log, &sites).is_empty());
        resume(&sites[1]);
        assert!(renderable(&sites[1]).is_some());

        // An error of the other app's is not this one's.
        take_out(&[fatal(&fa, "one"), init_failed(&fb)].join("\n"), &sites);
        let why = suspension(&sites[1]).unwrap();
        assert!(why.contains("bin/worker.php ended without calling frankenphp_handle_request()"), "{why}");
        resume(&sites[1]);

        // `caddy reload` quotes the server's answer: one more round of escapes.
        let reload = json!({ "msg": format!("caddy responded with error: HTTP 400: {}", json!({ "error": init_failed(&fa) })) }).to_string();
        assert_eq!(take_out(&reload, &sites), ["a"]);
        resume(&sites[0]);
        // A script of nobody's (Custom config), and another failure: nothing.
        assert!(take_out(&init_failed(&d.path().join("c.php")), &sites).is_empty());
        assert!(take_out("listen tcp :80: bind: address already in use", &sites).is_empty());
        // No script named: every worker.
        assert_eq!(take_out("{\"msg\":\"failed to initialize workers: no threads\"}", &sites), ["a", "b"]);
        sites.iter().for_each(resume);
    }

    #[test]
    fn a_path_inside_a_longer_one_is_another_file() {
        let said = "worker /srv/app/public/index.php has not reached";
        assert!(says_path(said, "/srv/app/public/index.php") && !says_path(said, "/app/public/index.php"));
        assert!(says_path("worker /srv/app/x.php, worker \"/app/x.php\"", "/app/x.php"));
        assert!(says_path("worker /?/c:/p/x.php", "c:/p/x.php"));
    }

    #[test]
    fn laravels_and_octanes_own_words() {
        let octane = json!({ "type": "throwable", "class": "RuntimeException", "code": 0, "file": "/p/app.php", "line": 3, "message": "boot broke", "trace": [] }).to_string();
        assert_eq!(php_errors(&line(&octane))[0].0, "RuntimeException: boot broke in /p/app.php on line 3");
        // Two threads at once, and a message cut to the console's width.
        let console = "\n\nIn web.php line 16:\nIn web.php line 16:\n                   \n                   \n  Unclosed '(' on   \n  Unclosed '(' on   \n  line 15           \n  line 15           \n                   \n";
        let e = php_errors(console);
        assert_eq!(e[0].0, "Unclosed '(' on line 15 (web.php line 16)");
        assert!(php_errors("  In the middle of a line:\n{\"msg\":\"In x line 2:\"}\n").is_empty());
        assert_eq!(php_errors(&line("<b>Parse error</b>: syntax error, unexpected token in <b>/p/a.php</b> on line <b>2</b><br />"))[0].0, "syntax error, unexpected token in /p/a.php on line 2");
    }
}
