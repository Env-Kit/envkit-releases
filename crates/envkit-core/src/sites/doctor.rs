//! The environment doctor behind the MCP tool `doctor_site` (a port of src/engine/env-doctor:
//! checks.ts, the pure rules, with the messages and fixes kept; the engine gathers the facts).
//! Checks this build can't make yet are left out rather than guessed: PATH sync (no PATH
//! management here), Windows Smart App Control and cmd AutoRun, the site's own PHP pool, a stale
//! `public/hot`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub const CLI: &str = "envkit";

pub fn check(id: impl Into<String>, status: &str, message: impl Into<String>) -> Value {
    json!({ "id": id.into(), "status": status, "message": message.into() })
}

pub fn with_fix(id: impl Into<String>, status: &str, message: impl Into<String>, fix: impl Into<String>) -> Value {
    json!({ "id": id.into(), "status": status, "message": message.into(), "fix": fix.into() })
}

/// `cd <dir> && <cmd>`, quoting the folder when it needs it.
pub fn in_dir(dir: &Path, cmd: &str) -> String {
    let d = dir.display().to_string();
    let q = if d.contains([' ', '\t', '"', '\'', '&', '(', ')']) { format!("\"{d}\"") } else { d };
    format!("cd {q} && {cmd}")
}

/// Electron's buildDoctorReport.
pub fn report(scope: &str, checks: Vec<Value>, site: Option<Value>) -> Value {
    let mut summary = BTreeMap::from([("ok", 0), ("warn", 0), ("fail", 0), ("skipped", 0)]);
    for c in &checks {
        if let Some(n) = c["status"].as_str().and_then(|s| summary.get_mut(s)) {
            *n += 1;
        }
    }
    let ok = summary["fail"] == 0;
    let mut r = json!({ "scope": scope, "app": "running", "checks": checks, "summary": summary, "ok": ok });
    if let Some(s) = site {
        r["site"] = s;
    }
    r
}

// ── stack ──

pub struct ServiceFact {
    /// Electron's runtime name: nginx, php-fpm, mysql, postgres, redis, mailpit.
    pub name: String,
    pub label: String,
    /// running | stopped | error | not_configured | …
    pub state: String,
    pub message: Option<String>,
    pub needed_by: Option<String>,
    /// diagnose_service's issues, for a service that isn't running.
    pub issues: Vec<Value>,
}

/// How to get a service that isn't there. On Linux the servers come from the distribution, and
/// `envkit install nginx` answers "not offered in this build": name the package instead.
pub fn install_fix(id: &str, version: Option<&str>) -> String {
    install_fix_on(cfg!(target_os = "linux"), id, version)
}

fn install_fix_on(linux: bool, id: &str, version: Option<&str>) -> String {
    let package = match catalog_id(id) {
        _ if !linux => None,
        "nginx" => Some("nginx".to_string()),
        // "8.3" and "8.3.6" are the package php8.3-fpm.
        "php" => {
            let minor: Vec<&str> = version.unwrap_or("").split('.').take(2).filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).collect();
            Some(if minor.len() == 2 { format!("php{0}-fpm php{0}-cli", minor.join(".")) } else { "php-fpm php-cli".to_string() })
        }
        "mysql" | "mariadb" => Some("mariadb-server".to_string()),
        "postgres" => Some("postgresql".to_string()),
        "redis" => Some("redis-server".to_string()),
        _ => None,
    };
    match (package, version) {
        (Some(p), _) => format!("install your distribution's package (for example: sudo apt install {p})"),
        (None, Some(v)) => format!("{CLI} install {id} {v}"),
        (None, None) => format!("{CLI} install {id} <version> (versions: {CLI} services)"),
    }
}

fn catalog_id(name: &str) -> &str {
    if name == "php-fpm" {
        "php"
    } else {
        name
    }
}

/// `closed`: EnvKit isn't open, only a command started the daemon. A stopped service is no fault then.
pub fn service_check_when(closed: bool, s: &ServiceFact) -> Value {
    if closed && s.state == "stopped" && s.issues.is_empty() {
        return check(format!("service.{}", s.name), "skipped", format!("{} isn't running, because EnvKit is closed", s.label));
    }
    service_check(s)
}

/// Electron's serviceCheck, inside the app (`app: running`): a stopped service fails.
pub fn service_check(s: &ServiceFact) -> Value {
    let id = format!("service.{}", s.name);
    let need = s.needed_by.as_ref().map(|n| format!(" ({n} needs it)")).unwrap_or_default();
    if s.state == "running" {
        return check(id, "ok", format!("{} is running{need}.", s.label));
    }
    let cid = catalog_id(&s.name);
    if s.state == "not_configured" {
        return with_fix(id, "fail", format!("{} is not installed{need}.", s.label), install_fix(cid, None));
    }
    let cause = if s.issues.is_empty() {
        s.message.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| "no obvious cause found".into())
    } else {
        s.issues.iter().filter_map(|i| i["message"].as_str()).collect::<Vec<_>>().join("; ")
    };
    let verb = if s.state == "error" { "failed" } else { "isn't running" };
    let conflict = s.issues.iter().find(|i| i["kind"] == "port-conflict" && i["conflictPid"].as_u64().is_some_and(|p| p > 0));
    let binary = s.issues.iter().any(|i| i["kind"] == "missing-binary");
    let fixable = s.issues.iter().any(|i| i["fixable"] == true);
    let fix = if let Some(c) = conflict {
        format!(
            "stop {} (PID {}) holding port {}, or run the MCP tool repair_service {cid} with killConflicting; then {CLI} start {}",
            c["conflictProcess"].as_str().unwrap_or("the program"),
            c["conflictPid"],
            c["port"],
            s.name
        )
    } else if let Some(stop) = s.issues.iter().find_map(|i| i["stopCommand"].as_str()) {
        format!("{stop}; then {CLI} start {}", s.name)
    } else if binary {
        format!("reinstall it: {}", install_fix(cid, None))
    } else if fixable {
        format!("repair it in the app (Services → {} → Repair) or with the MCP tool repair_service, then {CLI} start {}", s.label, s.name)
    } else {
        format!("{CLI} start {}", s.name)
    };
    with_fix(id, "fail", format!("{} {verb}{need}: {cause}.", s.label), fix)
}

/// Write + delete a probe file: the real test (an ACL can deny what a mode check allows).
pub fn data_dir_check(dir: &Path) -> Value {
    let probe = dir.join(format!(".doctor-{}.tmp", std::process::id()));
    match std::fs::write(&probe, "ok").and_then(|_| std::fs::remove_file(&probe)) {
        Ok(()) => check("data_dir.writable", "ok", format!("The data folder is writable ({}).", dir.display())),
        Err(e) => with_fix(
            "data_dir.writable",
            "fail",
            format!("The data folder is not writable ({}): {e}.", dir.display()),
            format!("give your user write access to {}, or move it in the app (Settings → Data directory)", dir.display()),
        ),
    }
}

/// Windows, a data folder outside the user's profile: other accounts must not get in
/// (data_dir_acl.rs). None where that does not apply.
pub fn data_dir_private_check(dir: &Path) -> Option<Value> {
    if !cfg!(windows) || !crate::os::data_dir_acl::outside_profile(dir, std::env::var_os("USERPROFILE").map(PathBuf::from).as_deref()) {
        return None;
    }
    Some(match crate::os::data_dir_acl::problem(dir) {
        None => check("data_dir.private", "ok", format!("Only you, SYSTEM and Administrators can open the data folder ({}).", dir.display())),
        Some(why) => with_fix("data_dir.private", "warn", why, crate::os::data_dir_acl::repair_hint(dir)),
    })
}

/// Windows: the classic EnvKit's folders left in the SYSTEM Path (env_path::machine_leftovers).
/// Windows reads the system Path before the user Path, so an old PHP there wins over the default
/// picked in the app.
pub fn system_path_check(leftovers: &[String]) -> Value {
    if leftovers.is_empty() {
        return check("path.system", "ok", "The system Path has no old EnvKit folders.");
    }
    with_fix(
        "path.system",
        "warn",
        format!(
            "The system Path still has {} folder{} from the classic EnvKit, and Windows reads it before your user Path, so these win over the versions you pick in EnvKit: {}.",
            leftovers.len(),
            if leftovers.len() == 1 { "" } else { "s" },
            leftovers.join("; ")
        ),
        "in EnvKit: Tools → Environment Path → Clean up the System Path (one administrator prompt); or remove those lines by hand: Windows → Edit the system environment variables → Environment Variables → System variables → Path",
    )
}

/// A web port held by a program whose pid this user can't see: (message, fix).
pub fn unseen_port_holder(port: u16, web: &str, server: Option<&crate::os::system_server::SystemServer>) -> (String, String) {
    match server {
        Some(s) => (format!("Port {port} is in use by {}, a system service, not EnvKit {web}.", s.name), format!("{}; then {CLI} start {}", s.stop_command(), web.to_lowercase())),
        None => (format!("Port {port} is in use by a program of another user, not EnvKit {web}."), "stop that program, or pick another port in Settings → Ports".into()),
    }
}

/// `conflict` = (message, fix).
pub fn port_conflict_check(conflict: Option<(String, String)>, http: u16, https: u16) -> Value {
    match conflict {
        None => check("ports.web", "ok", format!("Web ports {http}/{https} are free or held by EnvKit.")),
        Some((message, fix)) => with_fix("ports.web", "fail", message, fix),
    }
}

/// `trusted` None = the trust store couldn't be read.
pub fn ca_trust_check(ca_path: &Path, exists: bool, trusted: Option<bool>) -> Value {
    if !exists {
        return with_fix("ssl.ca", "warn", "No local certificate authority yet, so .test sites have no HTTPS.", format!("{CLI} apply"));
    }
    match trusted {
        None => check("ssl.ca", "skipped", format!("skipped (could not read the system trust store for {})", ca_path.display())),
        Some(true) => check("ssl.ca", "ok", "The EnvKit local CA is trusted, so .test HTTPS is green."),
        Some(false) => with_fix(
            "ssl.ca",
            "warn",
            "The EnvKit local CA is not trusted, so browsers warn on https://*.test.",
            "in the app: Settings → HTTPS → \"Trust SSL certificate\", then restart the browser",
        ),
    }
}

pub fn php_installed_check(installed: &[String], default: Option<&str>) -> Value {
    match default {
        Some(d) if !installed.is_empty() => check("php.installed", "ok", format!("PHP {d} is the default ({} installed).", installed.len())),
        _ => with_fix("php.installed", "warn", "No PHP version is installed.", install_fix("php", None)),
    }
}

// ── site ──

/// The project's kind as the doctor needs it (Electron's packForSite, from the folder here:
/// this build keeps no framework per site).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pack {
    Laravel,
    Wordpress,
    Node,
    Other,
}

/// Laravel's app folder: the root, or `core/` when the app lives there.
pub fn laravel_app_dir(root: &Path) -> PathBuf {
    if !root.join("artisan").exists() && root.join("core").join("artisan").exists() {
        root.join("core")
    } else {
        root.to_path_buf()
    }
}

pub fn pack_of(root: &Path, proxied: bool) -> Pack {
    if proxied {
        Pack::Node
    } else if laravel_app_dir(root).join("artisan").exists() {
        Pack::Laravel
    } else if root.join("wp-config.php").exists() || root.join("web").join("wp-config.php").exists() || root.join("wp-config-sample.php").exists() {
        Pack::Wordpress
    } else {
        Pack::Other
    }
}

/// The inside of a value that starts with a quote, up to the next one without a `\` in front:
/// what follows it is a comment.
fn quoted_value(v: &str) -> Option<&str> {
    let quote = v.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let mut escaped = false;
    for (i, c) in v.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return Some(&v[1..i]),
            _ => {}
        }
    }
    None
}

/// `.env` values (`KEY=value`, quotes and `export ` removed, comments skipped).
pub fn env_values(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let l = l.strip_prefix("export ").unwrap_or(l);
        if let Some((k, v)) = l.split_once('=') {
            let v = v.trim();
            let v = if let Some(quoted) = quoted_value(v) {
                quoted.to_string()
            } else if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
                v[1..v.len() - 1].to_string()
            } else {
                v.split(" #").next().unwrap_or("").trim().to_string()
            };
            out.insert(k.trim().to_string(), v);
        }
    }
    out
}

fn read_json(p: &Path) -> Value {
    std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()).unwrap_or(Value::Null)
}

/// package.json declares dependencies but node_modules/ is missing.
pub fn node_modules_missing(root: &Path) -> bool {
    let pkg = read_json(&root.join("package.json"));
    let n = |k: &str| pkg[k].as_object().map(|o| o.len()).unwrap_or(0);
    n("dependencies") + n("devDependencies") > 0 && !root.join("node_modules").exists()
}

/// The package manager a project's lock file names (Electron's readProjectFacts).
pub fn package_manager(root: &Path) -> &'static str {
    if root.join("bun.lock").exists() || root.join("bun.lockb").exists() {
        "bun"
    } else if root.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if root.join("yarn.lock").exists() {
        "yarn"
    } else {
        "npm"
    }
}

const PROBLEM: [(&str, &str, &str); 4] = [
    ("vendorMissing", "site.vendor", "Composer dependencies are not installed."),
    ("envMissing", "site.env", "The project has no .env file."),
    ("appKeyMissing", "site.app_key", "APP_KEY is empty."),
    ("nodeModulesMissing", "site.node_modules", "Node dependencies are not installed."),
];

fn ok_text(key: &str) -> &'static str {
    match key {
        "envMissing" => "The project has a .env file.",
        "appKeyMissing" => "APP_KEY is set.",
        "vendorMissing" => "Composer dependencies are installed.",
        _ => "Node dependencies are installed.",
    }
}

/// projectChecks + projectFileChecks: vendor, .env, APP_KEY, node_modules, in the AI Doctor's order.
pub fn project_file_checks(site_root: &Path, pack: Pack, windows: bool) -> Vec<Value> {
    let root = if pack == Pack::Laravel { laravel_app_dir(site_root) } else { site_root.to_path_buf() };
    let has = |rel: &str| root.join(rel).exists();
    let mut found: BTreeMap<&str, bool> = BTreeMap::new();
    match pack {
        Pack::Laravel => {
            let env = std::fs::read_to_string(root.join(".env")).ok();
            found.insert("vendorMissing", !has("vendor/autoload.php"));
            found.insert("envMissing", env.is_none());
            found.insert("appKeyMissing", env.is_some_and(|t| env_values(&t).get("APP_KEY").is_none_or(|k| k.trim().is_empty())));
        }
        Pack::Wordpress => {
            found.insert("vendorMissing", has("composer.json") && has("web/wp-config.php") && !has("vendor/autoload.php"));
        }
        Pack::Node => {
            found.insert("nodeModulesMissing", node_modules_missing(&root));
        }
        Pack::Other => return vec![],
    }
    let copy = if windows { "copy .env.example .env" } else { "cp .env.example .env" };
    let fix = |key: &str| match key {
        "envMissing" if has(".env.example") => in_dir(&root, copy),
        "envMissing" => format!("create {}/.env (the project has no .env.example)", root.display()),
        "appKeyMissing" => in_dir(&root, &format!("{CLI} artisan key:generate")),
        "vendorMissing" => in_dir(&root, &format!("{CLI} composer install")),
        _ => in_dir(&root, &format!("{} install", package_manager(&root))),
    };
    let mut out = vec![];
    for (key, id, problem) in PROBLEM {
        let Some(missing) = found.get(key) else { continue };
        if key == "appKeyMissing" && found.get("envMissing") == Some(&true) {
            out.push(check(id, "skipped", "skipped (no .env file)"));
        } else if *missing {
            out.push(with_fix(id, "fail", problem, fix(key)));
        } else {
            out.push(check(id, "ok", ok_text(key)));
        }
    }
    if pack == Pack::Laravel {
        out.push(if node_modules_missing(&root) {
            with_fix("site.node_modules", "warn", "Node dependencies are not installed. Vite assets won't build until they are.", fix("nodeModulesMissing"))
        } else {
            check("site.node_modules", "ok", ok_text("nodeModulesMissing"))
        });
    }
    out
}

// composer require.php matching (shared/php-requirement.ts)

type Ver = [u64; 3];

fn parse_ver(v: &str) -> Option<Ver> {
    let mut it = v.trim().split('.');
    let num = |s: Option<&str>| -> Option<u64> {
        let d: String = s?.chars().take_while(char::is_ascii_digit).collect();
        d.parse().ok()
    };
    let a = num(it.next())?;
    Some([a, num(it.next()).unwrap_or(0), num(it.next()).unwrap_or(0)])
}

fn is_ver(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    (1..=3).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn upper(lo: Ver, parts: usize) -> Ver {
    match parts {
        1 => [lo[0] + 1, 0, 0],
        2 => [lo[0], lo[1] + 1, 0],
        _ => [lo[0], lo[1], lo[2] + 1],
    }
}

fn part_satisfied(part: &str, v: Ver) -> Option<bool> {
    let p = part.trim();
    if p.is_empty() || p == "*" {
        return Some(true);
    }
    let within = |lo: Ver, hi: Ver| v >= lo && v < hi;
    if let Some(r) = p.strip_prefix('^').filter(|r| is_ver(r)) {
        let lo = parse_ver(r)?;
        return Some(within(lo, if lo[0] == 0 { [0, lo[1] + 1, 0] } else { [lo[0] + 1, 0, 0] }));
    }
    if let Some(r) = p.strip_prefix('~').filter(|r| is_ver(r)) {
        let lo = parse_ver(r)?;
        return Some(within(lo, if r.split('.').count() >= 3 { [lo[0], lo[1] + 1, 0] } else { [lo[0] + 1, 0, 0] }));
    }
    if let Some(r) = p.strip_suffix(".*").filter(|r| is_ver(r) && r.split('.').count() <= 2) {
        let lo = parse_ver(r)?;
        return Some(within(lo, if r.contains('.') { [lo[0], lo[1] + 1, 0] } else { [lo[0] + 1, 0, 0] }));
    }
    for op in [">=", "<=", "!=", "==", ">", "<", "="] {
        if let Some(r) = p.strip_prefix(op).map(str::trim).filter(|r| is_ver(r)) {
            let t = parse_ver(r)?;
            return Some(match op {
                ">=" => v >= t,
                "<=" => v <= t,
                ">" => v > t,
                "<" => v < t,
                "!=" => v != t,
                _ => v == t,
            });
        }
    }
    if is_ver(p) {
        let lo = parse_ver(p)?;
        return Some(within(lo, upper(lo, p.split('.').count())));
    }
    None
}

/// Does PHP `version` satisfy a composer `require.php` constraint? None = syntax not parsed.
pub fn php_requirement_satisfied(constraint: Option<&str>, version: Option<&str>) -> Option<bool> {
    let (c, v) = (constraint.filter(|c| !c.is_empty())?, parse_ver(version?)?);
    let mut saw_unknown = false;
    for alt in c.split('|').map(str::trim).filter(|a| !a.is_empty()) {
        if let Some((a, b)) = alt.split_once(" - ").filter(|(a, b)| is_ver(a.trim()) && is_ver(b.trim())) {
            let (lo, hi) = (parse_ver(a)?, upper(parse_ver(b)?, b.trim().split('.').count()));
            if v >= lo && v < hi {
                return Some(true);
            }
            continue;
        }
        let mut ok = true;
        for part in alt.split([' ', ',']).filter(|p| !p.is_empty()) {
            match part_satisfied(part, v) {
                None => {
                    saw_unknown = true;
                    ok = false;
                    break;
                }
                Some(false) => {
                    ok = false;
                    break;
                }
                Some(true) => {}
            }
        }
        if ok {
            return Some(true);
        }
    }
    if saw_unknown {
        None
    } else {
        Some(false)
    }
}

pub use crate::services::site_php::pin_match;

/// A branch site that keeps cache, queue or sessions in Redis under its parent's keys: its .env
/// came with the branch, or an older EnvKit copied it. EnvKit doesn't change either.
pub fn redis_prefix_check(site: &str, parent: &str, env_file: &Path, parent_env: Option<&str>) -> Option<Value> {
    let env = std::fs::read_to_string(env_file).ok()?;
    if !crate::sites::worktree::shares_redis(&env, parent_env) {
        return None;
    }
    let p = crate::sites::worktree::env_prefix(site);
    Some(with_fix(
        "redis-prefix",
        "warn",
        format!("{site} uses the same Redis keys as {parent}, the site it is a branch of, so they share cache, queue and sessions."),
        format!("set REDIS_PREFIX={p}_ and CACHE_PREFIX={p}_cache_ in {}", env_file.display()),
    ))
}

pub fn site_php_check(site: &str, installed: &[String], default: Option<&str>, pinned: Option<&str>, constraint: Option<&str>) -> Value {
    let id = "site.php";
    let resolved = pinned
        .and_then(|p| pin_match(installed, p))
        .cloned()
        .or_else(|| default.filter(|d| installed.iter().any(|v| v == d)).map(str::to_string));
    let Some(resolved) = resolved else {
        return with_fix(id, "fail", "No PHP version is installed, so PHP pages cannot run.", install_fix("php", pinned));
    };
    if let Some(p) = pinned.filter(|p| pin_match(installed, p).is_none()) {
        return with_fix(
            id,
            "fail",
            format!("{site} is pinned to PHP {p}, which isn't installed; it falls back to {resolved}."),
            format!("{}, or pick an installed version in the app (Sites → {site} → PHP version)", install_fix("php", Some(p))),
        );
    }
    if let (Some(c), Some(false)) = (constraint, php_requirement_satisfied(constraint, Some(&resolved))) {
        return with_fix(
            id,
            "fail",
            format!("composer.json requires php {c}, but {site} runs PHP {resolved}."),
            format!("get a matching version: {}, and pin it: Sites → {site} → PHP version (MCP set_site_php_version)", install_fix("php", None)),
        );
    }
    let req = constraint.map(|c| format!(", matches composer.json php {c}")).unwrap_or_default();
    check(id, "ok", format!("Runs PHP {resolved}{}{req}.", if pinned.is_some() { " (pinned)" } else { " (default)" }))
}

/// `ext-zend-opcache` / `Zend OPcache` / `opcache` → one comparable key.
pub fn extension_key(name: &str) -> String {
    let l = name.to_lowercase();
    let l = l.strip_prefix("zend").map(|r| r.trim_start_matches([' ', '_', '-'])).unwrap_or(&l).to_string();
    l.chars().filter(|c| !matches!(c, ' ' | '_' | '-')).collect()
}

/// `state` = (version, enabled, available).
pub fn site_extensions_check(required: &[String], state: Option<(&str, Vec<String>, Vec<String>)>) -> Option<Value> {
    if required.is_empty() {
        return None;
    }
    let id = "site.php_extensions";
    let Some((version, enabled, available)) = state else {
        return Some(check(id, "skipped", "skipped (no PHP installed to check against)"));
    };
    let enabled: Vec<String> = enabled.iter().map(|e| extension_key(e)).collect();
    let available: Vec<String> = available.iter().map(|e| extension_key(e)).collect();
    let missing: Vec<&String> = required.iter().filter(|e| !enabled.contains(&extension_key(e))).collect();
    if missing.is_empty() {
        return Some(check(id, "ok", format!("PHP {version} has every extension composer.json requires ({}).", required.join(", "))));
    }
    let (disabled, absent): (Vec<&String>, Vec<&String>) = missing.into_iter().partition(|e| available.contains(&extension_key(e)));
    let join = |l: &[&String]| l.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
    let (mut parts, mut fixes) = (vec![], vec![]);
    if !disabled.is_empty() {
        parts.push(format!("turned off: {}", join(&disabled)));
        fixes.push(format!("enable {} in the app (Services → PHP {version} → Extensions; MCP set_php_extension)", join(&disabled)));
    }
    if !absent.is_empty() {
        parts.push(format!("not available: {}", join(&absent)));
        fixes.push(format!("install {} from Services → PHP → Extensions (MCP install_php_extension)", join(&absent)));
    }
    Some(with_fix(id, "fail", format!("PHP {version} is missing extensions composer.json requires: {}.", parts.join("; ")), fixes.join("; ")))
}

/// composer.json: (require.php, the `ext-*` it requires).
pub fn composer_requirements(root: &Path) -> (Option<String>, Vec<String>) {
    let c = read_json(&root.join("composer.json"));
    let req = c["require"].as_object();
    let php = req.and_then(|r| r.get("php")).and_then(Value::as_str).map(str::to_string);
    let ext = req.map(|r| r.keys().filter_map(|k| k.strip_prefix("ext-")).map(str::to_lowercase).collect()).unwrap_or_default();
    (php, ext)
}

/// detectSiteDatabases: (engine "mysql"|"postgres", name, the port the config names).
pub fn site_database(root: &Path) -> Option<(&'static str, String, Option<u16>)> {
    site_database_with_source(root).map(|(e, n, p, _)| (e, n, p))
}

/// [`site_database`] plus the file that named the database: ".env", ".env.local" (Symfony's
/// override of `DATABASE_URL`) or "wp-config.php".
pub fn site_database_with_source(root: &Path) -> Option<(&'static str, String, Option<u16>, &'static str)> {
    site_database_detail(root).map(|d| (d.engine, d.name, d.port, d.source))
}

/// A site's database as its config names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteDb {
    /// "mysql" | "postgres".
    pub engine: &'static str,
    pub name: String,
    /// The port the config names. A `DATABASE_URL` without one gets the engine's default (3306 /
    /// 5432): that is where its client connects, so a moved EnvKit server is not it.
    pub port: Option<u16>,
    /// ".env", ".env.local", "wp-config.php" or "config.php" (phpBB, Flarum).
    pub source: &'static str,
    /// Named by a `DATABASE_URL` (Symfony / Doctrine, Prisma): a stock project ships one for a
    /// database that may not exist here, so callers treat it as a guess, not a fact.
    pub from_url: bool,
}

/// [`site_database_with_source`] with whether a `DATABASE_URL` named it.
pub fn site_database_detail(root: &Path) -> Option<SiteDb> {
    detect_site_database(root, true)
}

/// [`site_database`] from the named keys only (`DB_CONNECTION` + `DB_DATABASE`, Bedrock's
/// `DB_NAME`, wp-config.php), never a `DATABASE_URL`. For anything that drops a database: a stock
/// Symfony `.env` ships `postgresql://app:!ChangeMe!@127.0.0.1:5432/app`, which may name an
/// unrelated `app` database.
pub fn site_database_without_url(root: &Path) -> Option<(&'static str, String, Option<u16>)> {
    detect_site_database(root, false).map(|d| (d.engine, d.name, d.port))
}

fn detect_site_database(root: &Path, with_url: bool) -> Option<SiteDb> {
    let named = |engine: &'static str, name: String, port: Option<u16>, source: &'static str| Some(SiteDb { engine, name, port, source, from_url: false });
    let env = std::fs::read_to_string(root.join(".env")).ok().map(|t| env_values(&t));
    let conn = env.as_ref().and_then(|e| e.get("DB_CONNECTION").cloned()).unwrap_or_default();
    let engine = match conn.as_str() {
        "mysql" | "mariadb" => Some("mysql"),
        "pgsql" | "postgres" | "postgresql" => Some("postgres"),
        _ => None,
    };
    if let Some(env) = &env {
        let name = env.get("DB_DATABASE").map(|s| s.trim().to_string()).unwrap_or_default();
        let port = env.get("DB_PORT").and_then(|p| p.trim().parse().ok());
        if let (Some(e), false) = (engine, name.is_empty()) {
            return named(e, name, port, ".env");
        }
        let bedrock = env.get("DB_NAME").map(|s| s.trim().to_string()).unwrap_or_default();
        if conn.is_empty() && !bedrock.is_empty() && bedrock != "database_name" {
            return named("mysql", bedrock, port, ".env");
        }
    }
    // Symfony / Doctrine, Prisma, Bedrock, Rails-style projects: one URL. `.env.local` wins
    // over `.env` the way Symfony loads them (and counts without a `.env`). With DB_CONNECTION
    // set, only a URL for that same engine counts (a Laravel app on sqlite with a stray
    // DATABASE_URL has no dump); a `.env` with DB_DATABASE is a Laravel-style config and its
    // URL is not read.
    let has_db_database = env.as_ref().is_some_and(|e| e.contains_key("DB_DATABASE"));
    if with_url && !has_db_database {
        let local = std::fs::read_to_string(root.join(".env.local")).map(|t| env_values(&t)).unwrap_or_default();
        let url = local.get("DATABASE_URL").map(|u| (u, ".env.local")).or_else(|| env.as_ref().and_then(|e| e.get("DATABASE_URL")).map(|u| (u, ".env")));
        if let Some((e, n, p, src)) = url.and_then(|(u, src)| database_url(u).map(|(e, n, p)| (e, n, p, src))) {
            if conn.is_empty() || engine == Some(e) {
                let port = p.or(Some(if e == "mysql" { 3306 } else { 5432 }));
                return Some(SiteDb { engine: e, name: n, port, source: src, from_url: true });
            }
        }
    }
    if !conn.is_empty() || has_db_database {
        return None;
    }
    if let Ok(wp) = std::fs::read_to_string(root.join("wp-config.php")) {
        let i = wp.find("DB_NAME")?;
        let rest = &wp[i + 7..];
        let rest = rest.trim_start_matches(|c: char| c == '\'' || c == '"' || c.is_whitespace() || c == ',');
        let name: String = rest.chars().take_while(|c| *c != '\'' && *c != '"').collect();
        let name = name.trim().to_string();
        if name.is_empty() || name == "database_name_here" {
            return None;
        }
        return named("mysql", name, None, "wp-config.php");
    }
    // phpBB and Flarum keep theirs in config.php (Sites → New project → phpBB / Flarum).
    let config = std::fs::read_to_string(root.join("config.php")).ok()?;
    let (engine, name, port) = phpbb_config_database(&config).or_else(|| if root.join("flarum").is_file() { flarum_config_database(&config) } else { None })?;
    named(engine, name, port, "config.php")
}

/// A local host as a PHP config names it ("" = the driver's default, the local server).
fn local_db_host(host: &str) -> bool {
    matches!(host.trim().to_ascii_lowercase().as_str(), "" | "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
}

/// A database name a config may name for a drop: not empty, no option-like or path-like
/// characters, not a system database.
fn config_database_name(engine: &'static str, name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty() && name.len() <= 63 && !name.starts_with('-') && !name.contains(['/', '\\', '$', '{', '}']) && !crate::databases::db_users::is_system_database(engine, name)).then(|| name.to_string())
}

/// A PHP single- or double-quoted string literal at the start of `s` (after blanks): its text.
pub(crate) fn php_string_at(s: &str) -> Option<String> {
    let s = s.trim_start();
    let q = s.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let mut out = String::new();
    let mut chars = s[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            // PHP: a backslash escapes only another backslash or the quote; `'a\b'` keeps it.
            '\\' => match chars.next()? {
                n if n == '\\' || n == q => out.push(n),
                n => {
                    out.push('\\');
                    out.push(n);
                }
            },
            c if c == q => return Some(out),
            c => out.push(c),
        }
    }
    None
}

/// `$var = 'value';` in a PHP file (the first assignment, not a comparison).
fn php_var(text: &str, var: &str) -> Option<String> {
    let needle = format!("${var}");
    let mut from = 0;
    while let Some(i) = text[from..].find(&needle) {
        let at = from + i + needle.len();
        from = at;
        if text[at..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let rest = text[at..].trim_start();
        if let Some(rest) = rest.strip_prefix('=').filter(|r| !r.starts_with('=')) {
            return php_string_at(rest);
        }
    }
    None
}

/// phpBB's config.php (`$dbms`, `$dbhost`, `$dbport`, `$dbname`): (engine, database, port).
/// Only its MySQL/MariaDB and PostgreSQL drivers on this machine; sqlite / a remote host give None.
pub fn phpbb_config_database(text: &str) -> Option<(&'static str, String, Option<u16>)> {
    let dbms = php_var(text, "dbms")?.to_ascii_lowercase();
    let driver = dbms.rsplit(['\\', '/']).next().unwrap_or(&dbms).to_string();
    let engine = match driver.as_str() {
        "mysqli" | "mysql" => "mysql",
        "postgres" => "postgres",
        _ => return None,
    };
    if !local_db_host(&php_var(text, "dbhost").unwrap_or_default()) {
        return None;
    }
    let name = config_database_name(engine, &php_var(text, "dbname")?)?;
    let port = php_var(text, "dbport").and_then(|p| p.trim().parse().ok());
    Some((engine, name, port))
}

/// The `'key' => value` in `block` (the first one): a quoted string or a bare number.
fn php_array_value(block: &str, key: &str) -> Option<String> {
    let mut from = 0;
    while from < block.len() {
        let rest = &block[from..];
        let i = rest.find(&format!("'{key}'")).or_else(|| rest.find(&format!("\"{key}\"")))?;
        let after = rest[i + key.len() + 2..].trim_start();
        from += i + key.len() + 2;
        let Some(v) = after.strip_prefix("=>") else { continue };
        let v = v.trim_start();
        if let Some(s) = php_string_at(v) {
            return Some(s);
        }
        let n: String = v.chars().take_while(char::is_ascii_digit).collect();
        return (!n.is_empty()).then_some(n);
    }
    None
}

/// The text inside the bracket that opens at the start of `s` (`array (` or `[`), strings skipped.
fn php_bracket_body(s: &str) -> Option<&str> {
    let s = s.trim_start();
    let (s, open, close) = if let Some(r) = s.strip_prefix("array") {
        (r.trim_start().strip_prefix('(')?, '(', ')')
    } else {
        (s.strip_prefix('[')?, '[', ']')
    };
    let (mut depth, mut quote) = (1usize, None::<char>);
    let mut esc = false;
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => quote = Some(c),
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[..i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Flarum's config.php (`'database' => ['driver', 'host', 'port', 'database', …]`): (engine,
/// database, port). MySQL/MariaDB and PostgreSQL on this machine only.
pub fn flarum_config_database(text: &str) -> Option<(&'static str, String, Option<u16>)> {
    let mut from = 0;
    let block = loop {
        let i = text[from..].find("'database'")?;
        let after = text[from + i + 10..].trim_start();
        from += i + 10;
        if let Some(body) = after.strip_prefix("=>").and_then(php_bracket_body) {
            break body;
        }
    };
    let engine = match php_array_value(block, "driver")?.to_ascii_lowercase().as_str() {
        "mysql" | "mariadb" => "mysql",
        "pgsql" | "postgres" => "postgres",
        _ => return None,
    };
    if !local_db_host(&php_array_value(block, "host").unwrap_or_default()) {
        return None;
    }
    let name = config_database_name(engine, &php_array_value(block, "database")?)?;
    let port = php_array_value(block, "port").and_then(|p| p.trim().parse().ok());
    Some((engine, name, port))
}

/// A `DATABASE_URL` (`mysql://user:pass@127.0.0.1:3306/shop?charset=utf8mb4`): (engine, database,
/// port). Only MySQL/MariaDB and PostgreSQL URLs on this machine count: sqlite and other
/// engines, a remote host (its database isn't one EnvKit serves) and an unresolved `${VAR}` give
/// None.
pub fn database_url(url: &str) -> Option<(&'static str, String, Option<u16>)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let engine = match scheme.to_ascii_lowercase().as_str() {
        "mysql" | "mysql2" | "mariadb" => "mysql",
        "postgres" | "postgresql" | "pgsql" => "postgres",
        _ => return None,
    };
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    // The password may hold an unencoded '@': the host follows the last one.
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
        let (h, after) = v6.split_once(']')?;
        (h, after.strip_prefix(':'))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (hostport, None),
        }
    };
    let host = percent_decode(host)?.to_ascii_lowercase();
    if !matches!(host.as_str(), "" | "localhost" | "127.0.0.1" | "::1" | "0.0.0.0") {
        return None;
    }
    let port = match port.filter(|p| !p.is_empty()) {
        Some(p) => Some(p.parse::<u16>().ok()?),
        None => None,
    };
    let name = percent_decode(path.trim_end_matches('/'))?;
    // A leading '-' would read as a dump tool's option; a system database is never the site's;
    // 63 is the longest name the servers keep (PostgreSQL's NAMEDATALEN - 1).
    if name.is_empty() || name.len() > 63 || name.starts_with('-') || name.contains(['/', '$', '{', '}']) || crate::databases::db_users::is_system_database(engine, &name) {
        return None;
    }
    Some((engine, name, port))
}

/// `%xx` escapes of a URL part; None for a broken escape or bytes that aren't UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub enum DbLookup {
    Known(Vec<String>),
    ForeignPort(u16),
    NotInstalled,
    Stopped,
    Error(String),
}

pub fn site_database_check(engine: &str, name: &str, lookup: DbLookup) -> Value {
    let id = format!("site.database.{engine}");
    let label = if engine == "mysql" { "MySQL / MariaDB" } else { "PostgreSQL" };
    match lookup {
        DbLookup::Known(names) if names.iter().any(|n| n == name) => check(id, "ok", format!("Database {name} exists on {label}.")),
        DbLookup::Known(_) => with_fix(
            id,
            "fail",
            format!("The database {name} the project config names does not exist on {label}."),
            format!("create it in the app (Databases → {label} → New database) or with the MCP tool create_db"),
        ),
        DbLookup::Stopped => check(id, "skipped", format!("skipped ({label} isn't running, so {name} can't be looked up)")),
        DbLookup::NotInstalled => with_fix(id, "fail", format!("The project uses {label} (database {name}), which isn't installed."), install_fix(engine, None)),
        DbLookup::ForeignPort(p) => with_fix(
            id,
            "warn",
            format!("The project connects to port {p}, which no EnvKit {label} server uses; {name} wasn't checked."),
            "point DB_PORT at an EnvKit server (see the MCP tool db_connections), or start that server",
        ),
        DbLookup::Error(e) => check(id, "warn", format!("Could not list {label} databases: {e}")),
    }
}

/// The answer of the home page at `url`: Ok(status) / Err(why it didn't answer); None = web server down.
pub fn site_http_check(url: &str, probe: Option<Result<u16, String>>) -> Value {
    let id = "site.http";
    let fix = format!("if the checks above pass, the cause is likely in the code: read the logs ({CLI} logs list) or run Doctor on the app's AI page");
    match probe {
        None => check(id, "skipped", "skipped (the web server isn't running)"),
        Some(Ok(s)) if (200..400).contains(&s) => check(id, "ok", format!("{url}/ answers HTTP {s}.")),
        Some(Ok(s)) => with_fix(id, if (400..500).contains(&s) { "warn" } else { "fail" }, format!("{url}/ answers HTTP {s}."), fix),
        Some(Err(e)) => with_fix(id, "fail", format!("{url}/ answers no response ({e})."), fix),
    }
}

/// GET `{url}/` on this computer, whatever the name resolves to: the address the report names, not
/// a plain HTTP answer in its place (that is only the redirect when Force HTTPS is on). A redirect
/// is an answer. Returns the status code.
pub fn probe_site(url: &str, ca_pem: Option<&str>, timeout: std::time::Duration) -> Result<u16, String> {
    let page = format!("{url}/");
    match crate::base::http_client::loopback_agent(ca_pem, timeout)?.get(&page).set("User-Agent", "envkit-doctor").call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => Ok(r.status()),
        Err(e) => Err(e.to_string().trim_start_matches(&format!("{page}: ")).to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composer_php_constraints_like_php_requirement_ts() {
        let t = |c: &str, v: &str| php_requirement_satisfied(Some(c), Some(v));
        assert_eq!(t("^8.1", "8.3.4"), Some(true));
        assert_eq!(t("^8.1", "9.0.0"), Some(false));
        assert_eq!(t("^7.4 || ^8.0", "8.2.1"), Some(true));
        assert_eq!(t(">=8.2", "8.1.9"), Some(false));
        assert_eq!(t(">=7.4 <8.3", "8.2.0"), Some(true));
        assert_eq!(t("8.1.*", "8.1.20"), Some(true));
        assert_eq!(t("~8.1", "8.9"), Some(true));
        assert_eq!(t("~8.1.2", "8.2.0"), Some(false));
        assert_eq!(t("7.4 - 8.2", "8.2.9"), Some(true));
        assert_eq!(t("dev-main", "8.2"), None);
        assert_eq!(php_requirement_satisfied(None, Some("8.2")), None);
    }

    #[test]
    fn a_missing_service_on_linux_comes_from_the_distribution() {
        assert_eq!(install_fix_on(false, "mysql", None), "envkit install mysql <version> (versions: envkit services)");
        assert_eq!(install_fix_on(false, "php", Some("8.3")), "envkit install php 8.3");
        assert_eq!(install_fix_on(true, "php-fpm", None), "install your distribution's package (for example: sudo apt install php-fpm php-cli)");
        assert_eq!(install_fix_on(true, "php", Some("8.3.6")), "install your distribution's package (for example: sudo apt install php8.3-fpm php8.3-cli)");
        assert_eq!(install_fix_on(true, "mysql", None), "install your distribution's package (for example: sudo apt install mariadb-server)");
        assert_eq!(install_fix_on(true, "mailpit", None), "envkit install mailpit <version> (versions: envkit services)", "EnvKit downloads this one on Linux too");
    }

    #[test]
    fn service_and_stack_checks() {
        let fact = |state: &str, issues: Vec<Value>| ServiceFact { name: "mysql".into(), label: "MariaDB".into(), state: state.into(), message: None, needed_by: Some("shop".into()), issues };
        assert_eq!(service_check_when(true, &fact("stopped", vec![]))["status"], "skipped");
        assert_eq!(service_check_when(false, &fact("stopped", vec![]))["status"], "fail");
        assert_eq!(service_check(&fact("running", vec![]))["message"], "MariaDB is running (shop needs it).");
        let c = service_check(&fact("not_configured", vec![]));
        assert_eq!((c["status"].as_str(), c["fix"].as_str()), (Some("fail"), Some(install_fix("mysql", None).as_str())));
        let c = service_check(&fact("stopped", vec![json!({ "kind": "port-conflict", "message": "port 3306 is held by mysqld (PID 9)", "fixable": true, "port": 3306, "conflictPid": 9, "conflictProcess": "mysqld" })]));
        assert_eq!(c["message"], "MariaDB isn't running (shop needs it): port 3306 is held by mysqld (PID 9).");
        assert!(c["fix"].as_str().unwrap().starts_with("stop mysqld (PID 9) holding port 3306"), "{c}");
        assert_eq!(service_check(&fact("stopped", vec![]))["fix"], "envkit start mysql");
        let c = service_check(&fact("stopped", vec![json!({ "kind": "port-conflict", "message": "m", "fixable": false, "port": 80, "conflictPid": 0, "stopCommand": "sudo systemctl disable --now nginx" })]));
        assert_eq!(c["fix"], "sudo systemctl disable --now nginx; then envkit start mysql");
        let (message, fix) = unseen_port_holder(80, "nginx", None);
        assert_eq!(message, "Port 80 is in use by a program of another user, not EnvKit nginx.");
        assert!(![&message, &fix].iter().any(|t| t.contains("PID") || t.contains("Herd")));
        assert_eq!(ca_trust_check(Path::new("/c/ca.crt"), true, None)["status"], "skipped");
        assert_eq!(ca_trust_check(Path::new("/c/ca.crt"), false, None)["status"], "warn");
        assert_eq!(php_installed_check(&[], None)["status"], "warn");
        let r = report("stack", vec![check("a", "ok", "x"), check("b", "fail", "y")], None);
        assert_eq!((r["summary"]["fail"].clone(), r["ok"].clone()), (json!(1), json!(false)));
    }

    #[test]
    fn laravel_project_files_php_and_database() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("my app");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::write(root.join(".env.example"), "").unwrap();
        std::fs::write(root.join("package.json"), r#"{"devDependencies":{"vite":"^6"}}"#).unwrap();
        assert_eq!(pack_of(&root, false), Pack::Laravel);
        let ids = |cs: &[Value]| cs.iter().map(|c| format!("{}={}", c["id"].as_str().unwrap(), c["status"].as_str().unwrap())).collect::<Vec<_>>();
        let cs = project_file_checks(&root, Pack::Laravel, false);
        assert_eq!(ids(&cs), ["site.vendor=fail", "site.env=fail", "site.app_key=skipped", "site.node_modules=warn"]);
        assert_eq!(cs[1]["fix"], format!("cd \"{}\" && cp .env.example .env", root.display()));
        std::fs::write(root.join(".env"), "APP_KEY=\nDB_CONNECTION=mysql\nDB_DATABASE=\"shop\"\nREDIS_CLIENT=x # note\n").unwrap();
        assert_eq!(ids(&project_file_checks(&root, Pack::Laravel, false))[2], "site.app_key=fail");
        assert_eq!(site_database(&root), Some(("mysql", "shop".to_string(), None)));
        assert_eq!(site_database_check("mysql", "shop", DbLookup::Known(vec!["shop".into()]))["status"], "ok");
        assert_eq!(site_database_check("mysql", "shop", DbLookup::Known(vec![]))["status"], "fail");

        let inst = vec!["8.2.29".to_string(), "8.4.12".to_string()];
        assert_eq!(site_php_check("shop", &inst, Some("8.4.12"), Some("8.2"), Some("^8.1"))["message"], "Runs PHP 8.2.29 (pinned), matches composer.json php ^8.1.");
        let c = site_php_check("shop", &inst, Some("8.4.12"), None, Some("^8.5"));
        assert_eq!((c["status"].as_str(), c["message"].as_str()), (Some("fail"), Some("composer.json requires php ^8.5, but shop runs PHP 8.4.12.")));
        assert_eq!(site_php_check("shop", &inst, Some("8.4.12"), Some("7.4"), None)["status"], "fail");

        let ext = site_extensions_check(&["intl".into(), "zend-opcache".into(), "redis".into()], Some(("8.4", vec!["Zend OPcache".into()], vec!["intl".into(), "opcache".into()]))).unwrap();
        assert_eq!(ext["message"], "PHP 8.4 is missing extensions composer.json requires: turned off: intl; not available: redis.");
        assert!(site_extensions_check(&[], None).is_none());
    }

    #[test]
    fn database_url_parts() {
        let s = |n: &str| n.to_string();
        assert_eq!(database_url("mysql://root:@127.0.0.1:3306/shop?serverVersion=8.0&charset=utf8mb4"), Some(("mysql", s("shop"), Some(3306))));
        assert_eq!(database_url("mariadb://app:p%40ss@localhost/my%2Dapp"), Some(("mysql", s("my-app"), None)));
        assert_eq!(database_url("mysql2://u:p@w@localhost:3307/blog"), Some(("mysql", s("blog"), Some(3307))));
        assert_eq!(database_url("postgresql://app:!ChangeMe!@127.0.0.1:5432/app?serverVersion=16&charset=utf8"), Some(("postgres", s("app"), Some(5432))));
        assert_eq!(database_url("postgres://postgres@[::1]:5433/crm#x"), Some(("postgres", s("crm"), Some(5433))));
        assert_eq!(database_url("PostgreSQL://localhost/Shop_1/"), Some(("postgres", s("Shop_1"), None)));
        for none in [
            "sqlite:///%kernel.project_dir%/var/data.db",
            "file:./dev.db",
            "mongodb://localhost/app",
            "mysql://root@db.example.com:3306/shop",
            "mysql://root@localhost:3306/",
            "mysql://root@localhost:notaport/shop",
            "mysql://root@localhost/${DB_NAME}",
            "mysql://root@localhost/bad%zz",
            "mysql://root@localhost/-shop",
            "postgres://u@localhost/--help",
            "mysql://root@localhost/mysql",
            "mysql://root@localhost/INFORMATION_SCHEMA",
            "postgresql://postgres@localhost:5432/postgres",
            "postgres://u@localhost/template1",
            "",
        ] {
            assert_eq!(database_url(none), None, "{none}");
        }
        assert_eq!(database_url(&format!("mysql://root@localhost/{}", "a".repeat(64))), None);
    }

    #[test]
    fn a_quoted_env_value_ends_at_its_quote() {
        let v = env_values("A=\"ops\" # it's \"internal\"\nB='a # b' # c\nC=\"C:\\dir\\\"\nD=\"x \\\" y\" # z\nE=\"open\nF=plain # c\nG=\"\"\n");
        let get = |k: &str| v.get(k).map(String::as_str);
        assert_eq!((get("A"), get("B"), get("C"), get("D")), (Some("ops"), Some("a # b"), Some("C:\\dir\\"), Some("x \\\" y")));
        assert_eq!((get("E"), get("F"), get("G")), (Some("\"open"), Some("plain"), Some("")));
    }

    #[test]
    fn database_url_in_env_files() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let s = |n: &str| n.to_string();
        std::fs::write(root.join(".env"), "APP_ENV=dev\nDATABASE_URL=\"postgresql://app:pw@127.0.0.1:5432/app?serverVersion=16\"\n").unwrap();
        assert_eq!(site_database_with_source(root), Some(("postgres", s("app"), Some(5432), ".env")));
        std::fs::write(root.join(".env.local"), "DATABASE_URL=mysql://root@127.0.0.1:3306/symfony_shop\n").unwrap();
        assert_eq!(site_database_with_source(root), Some(("mysql", s("symfony_shop"), Some(3306), ".env.local")));
        std::fs::remove_file(root.join(".env.local")).unwrap();
        // DB_CONNECTION + DB_DATABASE still come first.
        std::fs::write(root.join(".env"), "DB_CONNECTION=mysql\nDB_DATABASE=laravel\nDATABASE_URL=mysql://root@localhost/other\n").unwrap();
        assert_eq!(site_database_with_source(root), Some(("mysql", s("laravel"), None, ".env")));
        // A URL for another engine than DB_CONNECTION, or with sqlite, is not the site's database.
        std::fs::write(root.join(".env"), "DB_CONNECTION=sqlite\nDATABASE_URL=mysql://root@localhost/other\n").unwrap();
        assert_eq!(site_database(root), None);
        std::fs::write(root.join(".env"), "DB_CONNECTION=pgsql\nDATABASE_URL=postgres://localhost:5433/crm\n").unwrap();
        assert_eq!(site_database(root), Some(("postgres", s("crm"), Some(5433))));
        // Bedrock's DB_NAME before its DATABASE_URL; a remote URL is nothing.
        std::fs::write(root.join(".env"), "DB_NAME=wp\nDATABASE_URL=mysql://u@localhost/other\n").unwrap();
        assert_eq!(site_database(root), Some(("mysql", s("wp"), None)));
        std::fs::write(root.join(".env"), "DATABASE_URL=mysql://u@db.internal/shop\n").unwrap();
        assert_eq!(site_database(root), None);
        std::fs::write(root.join("wp-config.php"), "<?php define('DB_NAME', 'wp_blog');").unwrap();
        assert_eq!(site_database_with_source(root), Some(("mysql", s("wp_blog"), None, "wp-config.php")));
    }

    #[test]
    fn phpbb_config_php_names_its_database() {
        let cfg = "<?php\n// phpBB 3.3.x auto-generated configuration file\n$dbms = 'phpbb\\db\\driver\\mysqli';\n$dbhost = '127.0.0.1';\n$dbport = '3307';\n$dbname = 'board';\n$dbuser = 'root';\n$dbpasswd = '';\n$table_prefix = 'phpbb_';\n";
        assert_eq!(phpbb_config_database(cfg), Some(("mysql", "board".to_string(), Some(3307))));
        let pg = "<?php $dbms = 'phpbb\\db\\driver\\postgres'; $dbhost = 'localhost'; $dbport = ''; $dbname = 'forum';";
        assert_eq!(phpbb_config_database(pg), Some(("postgres", "forum".to_string(), None)));
        // sqlite, a remote host, no name, a system database: nothing to drop.
        assert_eq!(phpbb_config_database("<?php $dbms = 'phpbb\\db\\driver\\sqlite3'; $dbhost = ''; $dbname = 'x';"), None);
        assert_eq!(phpbb_config_database("<?php $dbms = 'phpbb\\db\\driver\\mysqli'; $dbhost = 'db.example.com'; $dbname = 'x';"), None);
        assert_eq!(phpbb_config_database("<?php $dbms = 'phpbb\\db\\driver\\mysqli'; $dbhost = ''; $dbname = '';"), None);
        assert_eq!(phpbb_config_database("<?php $dbms = 'phpbb\\db\\driver\\mysqli'; $dbhost = ''; $dbname = 'mysql';"), None);
        // An unrelated config.php with no $dbms.
        assert_eq!(phpbb_config_database("<?php $dbname = 'app';"), None);
    }

    #[test]
    fn flarum_config_php_names_its_database() {
        let cfg = "<?php return array (\n  'debug' => false,\n  'offline' => false,\n  'database' => \n  array (\n    'driver' => 'mysql',\n    'host' => '127.0.0.1',\n    'port' => 3306,\n    'database' => 'forum',\n    'username' => 'root',\n    'password' => 'p)a\\'ss',\n    'charset' => 'utf8mb4',\n    'prefix' => '',\n  ),\n  'url' => 'https://forum.test',\n);\n";
        assert_eq!(flarum_config_database(cfg), Some(("mysql", "forum".to_string(), Some(3306))));
        let short = "<?php return ['database' => ['driver' => 'pgsql', 'host' => 'localhost', 'database' => 'f2', 'port' => 5433], 'url' => 'x'];";
        assert_eq!(flarum_config_database(short), Some(("postgres", "f2".to_string(), Some(5433))));
        assert_eq!(flarum_config_database("<?php return ['database' => ['driver' => 'sqlite', 'database' => 'x']];"), None);
        assert_eq!(flarum_config_database("<?php return ['database' => ['driver' => 'mysql', 'host' => '10.0.0.5', 'database' => 'x']];"), None);
    }

    #[test]
    fn site_database_reads_phpbb_and_flarum_config_php() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::write(root.join("config.php"), "<?php $dbms = 'phpbb\\db\\driver\\mysqli'; $dbhost = 'localhost'; $dbport = ''; $dbname = 'board_db';").unwrap();
        assert_eq!(site_database_with_source(root), Some(("mysql", "board_db".to_string(), None, "config.php")));
        assert_eq!(site_database_without_url(root), Some(("mysql", "board_db".to_string(), None)));
        // Flarum's config.php counts only in a Flarum folder (its `flarum` console file).
        let flarum = "<?php return array ('database' => array ('driver' => 'mysql', 'host' => '127.0.0.1', 'port' => 3306, 'database' => 'forum_db'));";
        std::fs::write(root.join("config.php"), flarum).unwrap();
        assert_eq!(site_database(root), None);
        std::fs::write(root.join("flarum"), "#!/usr/bin/env php").unwrap();
        assert_eq!(site_database_with_source(root), Some(("mysql", "forum_db".to_string(), Some(3306), "config.php")));
        // A .env that names one still wins.
        std::fs::write(root.join(".env"), "DB_CONNECTION=mysql\nDB_DATABASE=app\n").unwrap();
        assert_eq!(site_database(root), Some(("mysql", "app".to_string(), None)));
    }

    #[test]
    fn database_url_without_a_port_is_the_engine_default() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::write(root.join(".env"), "DATABASE_URL=postgresql://app@localhost/app\n").unwrap();
        let db = site_database_detail(root).unwrap();
        assert_eq!((db.engine, db.name.as_str(), db.port, db.source, db.from_url), ("postgres", "app", Some(5432), ".env", true));
        std::fs::write(root.join(".env"), "DATABASE_URL=mysql://root@127.0.0.1/shop\n").unwrap();
        assert_eq!(site_database(root), Some(("mysql", "shop".to_string(), Some(3306))));
        // An explicit port stays; a named key never gets a default.
        std::fs::write(root.join(".env"), "DATABASE_URL=mysql://root@127.0.0.1:3310/shop\n").unwrap();
        assert_eq!(site_database(root), Some(("mysql", "shop".to_string(), Some(3310))));
        std::fs::write(root.join(".env"), "DB_CONNECTION=mysql\nDB_DATABASE=shop\n").unwrap();
        let db = site_database_detail(root).unwrap();
        assert_eq!((db.port, db.from_url), (None, false));
        // 63 characters is still a name.
        let long = "a".repeat(63);
        assert_eq!(database_url(&format!("mysql://root@localhost/{long}")), Some(("mysql", long, None)));
    }

    #[test]
    fn env_local_without_env_and_db_database_without_connection() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let s = |n: &str| n.to_string();
        // `.env.local` alone still names the database.
        std::fs::write(root.join(".env.local"), "DATABASE_URL=mysql://root@127.0.0.1:3306/shop
").unwrap();
        assert_eq!(site_database_with_source(root), Some(("mysql", s("shop"), Some(3306), ".env.local")));
        // ... and still wins over `.env`.
        std::fs::write(root.join(".env"), "DATABASE_URL=postgresql://app@127.0.0.1:5432/app
").unwrap();
        assert_eq!(site_database_with_source(root), Some(("mysql", s("shop"), Some(3306), ".env.local")));
        std::fs::remove_file(root.join(".env.local")).unwrap();
        // DB_DATABASE without DB_CONNECTION: no database, as before DATABASE_URL was read.
        std::fs::write(root.join(".env"), "DB_DATABASE=laravel
DATABASE_URL=mysql://root@localhost/other
").unwrap();
        assert_eq!(site_database(root), None);
        std::fs::write(root.join(".env.local"), "DATABASE_URL=mysql://root@localhost/other
").unwrap();
        assert_eq!(site_database(root), None);
    }

    #[test]
    fn database_without_url_ignores_database_url() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let s = |n: &str| n.to_string();
        std::fs::write(root.join(".env"), "DATABASE_URL=\"postgresql://app:!ChangeMe!@127.0.0.1:5432/app\"
").unwrap();
        assert_eq!(site_database_without_url(root), None);
        std::fs::write(root.join(".env.local"), "DATABASE_URL=mysql://root@127.0.0.1/shop
").unwrap();
        assert_eq!(site_database_without_url(root), None);
        std::fs::write(root.join("wp-config.php"), "<?php define('DB_NAME', 'wp_blog');").unwrap();
        assert_eq!(site_database_without_url(root), Some(("mysql", s("wp_blog"), None)));
        std::fs::write(root.join(".env"), "DB_CONNECTION=pgsql
DB_DATABASE=crm
DB_PORT=5433
DATABASE_URL=mysql://u@localhost/x
").unwrap();
        assert_eq!(site_database_without_url(root), Some(("postgres", s("crm"), Some(5433))));
        std::fs::write(root.join(".env"), "DB_NAME=wp
DATABASE_URL=mysql://u@localhost/x
").unwrap();
        assert_eq!(site_database_without_url(root), Some(("mysql", s("wp"), None)));
    }

    #[test]
    fn a_branch_on_its_parents_redis_keys_is_told() {
        let tmp = tempfile::tempdir().unwrap();
        let env = tmp.path().join(".env");
        assert!(redis_prefix_check("shop-b", "shop", &env, None).is_none(), "no .env");
        std::fs::write(&env, "CACHE_STORE=redis\n").unwrap();
        assert!(redis_prefix_check("shop-b", "shop", &env, None).is_none(), "the parent's keys are not known");
        assert!(redis_prefix_check("shop-b", "shop", &env, Some("CACHE_STORE=redis\nREDIS_PREFIX=shop_\n")).is_none(), "the parent has a prefix of its own");
        let c = redis_prefix_check("shop-b", "shop", &env, Some("CACHE_STORE=redis\n")).unwrap();
        assert_eq!((c["id"].as_str(), c["status"].as_str()), (Some("redis-prefix"), Some("warn")), "{c}");
        assert!(c["fix"].as_str().unwrap().contains(&format!("REDIS_PREFIX={}_", crate::sites::worktree::env_prefix("shop-b"))), "{c}");
        std::fs::write(&env, "CACHE_STORE=redis\nREDIS_PREFIX=shop_\n").unwrap();
        assert!(redis_prefix_check("shop-b", "shop", &env, Some("CACHE_STORE=redis\nREDIS_PREFIX=shop_\n")).is_some(), "the parent's own prefix");
        assert!(redis_prefix_check("shop-b", "shop", &env, Some("CACHE_STORE=redis\n")).is_none());
        std::fs::write(&env, "CACHE_STORE=file\n").unwrap();
        assert!(redis_prefix_check("shop-b", "shop", &env, Some("CACHE_STORE=redis\n")).is_none(), "no Redis");
    }

    /// The home page is asked at the address the line names: with Force HTTPS on, plain HTTP is
    /// only the redirect, whatever the site itself answers.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_real_site_is_asked_over_the_address_it_prints() {
        use crate::test_live as live;
        let _one = live::ONE_AT_A_TIME.lock().await;
        let Some([nginx, php]) = crate::test_tools::servers(["nginx", "php"]) else { return };
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        live::install(&e, "nginx", "8.4.28", &nginx);
        live::install(&e, "php", "8.4.28", &php);
        for (name, page) in [("broken", "<?php http_response_code(500);"), ("fine", "<?php echo 'hi';")] {
            let root = tmp.path().join("projects").join(name);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("index.php"), page).unwrap();
        }
        let http = live::use_server(&e, "nginx", |c| {
            for name in ["broken", "fine"] {
                c.sites.push(crate::settings::config::Site { name: name.into(), root: tmp.path().join("projects").join(name), force_https: Some(name == "broken"), ..Default::default() });
            }
        });
        let units = live::units("nginx");
        live::start(&e, &units).await;
        let https = e.config.get().ports.https;
        let line = |r: &Value| r["checks"].as_array().unwrap().iter().find(|c| c["id"] == "site.http").cloned().unwrap();
        let got = line(&e.doctor(Some("broken")).await.unwrap());
        assert_eq!((got["status"].as_str(), got["message"].as_str().unwrap()), (Some("fail"), format!("https://broken.test:{https}/ answers HTTP 500.").as_str()));
        let got = line(&e.doctor(Some("fine")).await.unwrap());
        assert_eq!((got["status"].as_str(), got["message"].as_str().unwrap()), (Some("ok"), format!("https://fine.test:{https}/ answers HTTP 200.").as_str()));
        // No CA: the sites are plain HTTP, and so is the address.
        let ca = crate::os::ca::ca_paths(&e.data).0;
        std::fs::rename(&ca, ca.with_extension("away")).unwrap();
        let got = line(&e.doctor(Some("fine")).await.unwrap());
        assert_eq!(got["message"], format!("http://fine.test:{http}/ answers HTTP 200."));
        live::stop(&e, &units).await;
        // Nothing listens: the reason, without the address a second time.
        let why = probe_site(&format!("https://fine.test:{https}"), None, std::time::Duration::from_secs(2)).unwrap_err();
        assert!(!why.contains("fine.test"), "{why}");
    }

    #[test]
    fn wordpress_database_and_http_lines() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("wp-config.php"), "<?php\ndefine( 'DB_NAME', 'wp_blog' );\n").unwrap();
        assert_eq!(pack_of(d.path(), false), Pack::Wordpress);
        assert_eq!(site_database(d.path()), Some(("mysql", "wp_blog".to_string(), None)));
        assert_eq!(site_http_check("https://blog.test", Some(Ok(301)))["message"], "https://blog.test/ answers HTTP 301.");
        assert_eq!(site_http_check("https://blog.test:8443", Some(Ok(404)))["status"], "warn");
        assert_eq!(site_http_check("https://blog.test", Some(Ok(502)))["status"], "fail");
        assert_eq!(site_http_check("https://blog.test", None)["status"], "skipped");
    }
}
