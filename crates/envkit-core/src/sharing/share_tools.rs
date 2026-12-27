//! The developer tools of a site (Telescope, Horizon, …) that a share keeps from its visitors.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::settings::config::{Config, Site};

/// One tool of the site, and whether visitors of its share may open it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolState {
    pub id: &'static str,
    pub label: &'static str,
    pub path: String,
    pub found: bool,
    pub allowed: bool,
}

/// The site's Vite: running, or the build visitors get instead.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViteState {
    pub running: bool,
    /// Unix ms of the newest build; None = no build.
    pub built_at: Option<i64>,
    pub build_command: Option<String>,
}

/// What a share of the site shows visitors.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareCheck {
    pub tools: Vec<ToolState>,
    pub vite: Option<ViteState>,
    pub warnings: Vec<&'static str>,
    /// The project's file a warning is about, by the warning's id.
    pub warning_files: BTreeMap<&'static str, String>,
    /// The site's saved list of email addresses a share lets in.
    pub allowed_mail: Vec<String>,
    /// The site's saved choices that are no tool: `debug` (full error pages) and `vite` (its dev
    /// server's addresses).
    pub debug_allowed: bool,
    pub vite_allowed: bool,
}

/// A developer tool and the addresses it answers.
pub struct Tool {
    pub id: &'static str,
    pub label: &'static str,
    /// The addresses are ordinary words a real page can use: blocked only in a Laravel app. One
    /// that starts with `_` is never ordinary.
    pub plain: bool,
    /// First segments of the path.
    pub paths: &'static [&'static str],
    pub packages: &'static [&'static str],
    /// The `.env` key of Laravel's own config file that moves the tool.
    pub env_path: Option<&'static str>,
    /// The key in `config/<id>.php` that holds its address.
    pub config_path: Option<&'static str>,
}

impl Tool {
    /// Where the project's values ([`Project::envs`]) have its address.
    fn key(&self) -> &'static str {
        self.env_path.unwrap_or(self.id)
    }
}

const fn tool(id: &'static str, label: &'static str, plain: bool, paths: &'static [&'static str], packages: &'static [&'static str], env_path: Option<&'static str>, config_path: Option<&'static str>) -> Tool {
    Tool { id, label, plain, paths, packages, env_path, config_path }
}

pub const TOOLS: &[Tool] = &[
    tool("telescope", "Telescope", true, &["telescope", "telescope-api"], &["laravel/telescope"], Some("TELESCOPE_PATH"), Some("path")),
    tool("horizon", "Horizon", true, &["horizon"], &["laravel/horizon"], Some("HORIZON_PATH"), Some("path")),
    tool("pulse", "Pulse", true, &["pulse"], &["laravel/pulse"], Some("PULSE_PATH"), Some("path")),
    tool("log-viewer", "Log Viewer", true, &["log-viewer"], &["opcodesio/log-viewer"], None, Some("route_path")),
    // Runs PHP code.
    tool("web-tinker", "Web Tinker", true, &["tinker"], &["spatie/laravel-web-tinker"], None, Some("path")),
    tool("clockwork", "Clockwork", true, &["clockwork", "__clockwork"], &["itsgoingd/clockwork"], None, None),
    // Signs a visitor in as any user (/_dusk/login/1).
    tool("dusk", "Dusk", false, &["_dusk"], &["laravel/dusk"], None, None),
    tool("debugbar", "Debugbar", false, &["_debugbar"], &["barryvdh/laravel-debugbar", "fruitcake/laravel-debugbar"], None, Some("route_prefix")),
    tool("ignition", "Ignition", false, &["_ignition"], &["spatie/laravel-ignition"], None, None),
    tool("boost", "Boost", false, &["_boost"], &["laravel/boost"], None, None),
    tool("profiler", "Symfony profiler", false, &["_profiler", "_wdt"], &["symfony/web-profiler-bundle"], None, None),
];

/// A `..` segment in the address as it was sent (`$request_uri`), encoded or not. The web server
/// resolves `/telescope/../x` to `/x`, so `blocked_regex` does not see it, while Laravel routes the
/// sent address, whose first segment is the tool's. A browser resolves a plain `..` itself; an
/// address with an encoded one in it (`%2f..%2f`) is a 404 on a share as well.
pub const DOT_DOT: &str = r"^[^?]*(?:[/\x5c]|%2f|%5c)(?:\.|%2e)(?:\.|%2e)(?:[/\x5c?#\s]|%2f|%5c|$)";

pub(crate) fn allowed(site: &Site, id: &str) -> bool {
    site.share_allow.iter().any(|a| a == id)
}

/// What the project's files say about its developer tools.
#[derive(Default)]
struct Project {
    /// The plain addresses are blocked: a Laravel app is in the folder, or the site says Laravel.
    laravel: bool,
    /// Where below the root its Laravel apps are (`core`).
    folders: Vec<String>,
    /// The `.env` values of each Laravel app, and what its config files say as `.env` would.
    envs: Vec<BTreeMap<String, String>>,
}

/// Addresses a dev server answers for the developer alone: they open a file in the editor of this
/// computer, show source code or restart the server. Closed whatever the site allows.
const DEV_SERVER_ONLY: &[&str] = &[
    // Vite and its plugins. The dev server also takes a dot behind the name.
    r"__open-in-editor(?:\.[^/]*)?",
    r"__inspect(?:\.[^/]*)?",
    r"__devtools__(?:\.[^/]*)?",
    "__nuxt_devtools__",
    // webpack-dev-server, Create React App and Next.js.
    "webpack-dev-server",
    "__open-stack-frame-in-editor",
    "__nextjs_[a-z0-9_-]+",
];

/// Reads the project, or says what can't be read (three tries: an editor or a virus scanner holds
/// a file for a moment). A site that only forwards to a port has no project, unless its folder is
/// there: the framework is only a setting, which must not show what the folder's app has.
fn project(site: &Site) -> Result<Project, PathBuf> {
    if site.framework() == "proxy" && !site.root.is_dir() {
        return Ok(Project::default());
    }
    let mut tries = 1;
    loop {
        match read_project(site) {
            Err(_) if tries < 3 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            r => return r,
        }
    }
}

fn read_project(site: &Site) -> Result<Project, PathBuf> {
    let apps = crate::sharing::share_apps::find(site)?.laravel;
    let below = |app: &PathBuf| app.strip_prefix(&site.root).ok().map(|p| p.to_string_lossy().replace('\\', "/")).filter(|p| !p.is_empty());
    let mut envs = vec![];
    for app in &apps {
        // The cached one first: it is where the tools answer now, `.env` where they will.
        envs.extend(read_cached_paths(app)?);
        let env = read_env(app)?;
        envs.push(read_config_paths(app, &env)?);
        envs.push(env);
    }
    Ok(Project { laravel: !apps.is_empty(), folders: apps.iter().filter_map(below).collect(), envs })
}

/// A file's text; None when there is none.
fn read_text(file: PathBuf) -> Result<Option<String>, PathBuf> {
    match std::fs::read(&file) {
        Ok(b) => Ok(Some(String::from_utf8_lossy(&b).into_owned())),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) || file.is_dir() => Ok(None),
        Err(_) => Err(file),
    }
}

fn read_env(app: &Path) -> Result<BTreeMap<String, String>, PathBuf> {
    let text = read_text(app.join(".env"))?.unwrap_or_default();
    // phpdotenv ends a line at a lone `\r` too.
    Ok(crate::sites::doctor::env_values(&text.trim_start_matches('\u{feff}').replace('\r', "\n")))
}

/// Where the tools are in the app's cached config, as `.env` would say it. With a cache Laravel
/// doesn't read `.env`, and a changed `TELESCOPE_PATH` there waits for the next `config:cache`.
fn read_cached_paths(app: &Path) -> Result<Option<BTreeMap<String, String>>, PathBuf> {
    let Some(text) = read_text(app.join("bootstrap").join("cache").join("config.php"))? else { return Ok(None) };
    Ok(Some(TOOLS.iter().filter_map(|t| Some((t.key().to_string(), cached_path(&text, t.id, t.config_path?)?))).collect()))
}

/// Where the tools' own config files put them. One that says nothing about the address, or the
/// package's own, is left out.
fn read_config_paths(app: &Path, env: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>, PathBuf> {
    let mut out = BTreeMap::new();
    for t in TOOLS {
        let Some(key) = t.config_path else { continue };
        let Some(text) = read_text(app.join("config").join(format!("{}.php", t.id)))? else { continue };
        let Some(value) = config_value(&text, key) else { continue };
        // What only PHP can work out counts as an address that can't be hidden.
        let path = config_path(&value, env).unwrap_or_default();
        if !t.paths.contains(&path.trim_matches('/')) {
            out.insert(t.key().to_string(), path);
        }
    }
    Ok(out)
}

/// The value of `key` in the array a config file returns, as it is written there; empty when the
/// file returns something else, None when the array has no such key.
fn config_value(text: &str, key: &str) -> Option<String> {
    let code = without_comments(text);
    let start = regex::Regex::new(r"\breturn\s*(?:\[|array\s*\()").ok().and_then(|re| re.find(&code).map(|m| m.end()));
    let Some(start) = start else { return Some(String::new()) };
    let (mut depth, mut item, mut rest) = (1, String::new(), &code[start..]);
    while let Some(c) = rest.chars().next() {
        let len = if matches!(c, '\'' | '"') { string_len(rest) } else { c.len_utf8() };
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 || (depth == 1 && c == ',') {
            if let Some(value) = item.split_once("=>").filter(|(k, _)| literal(k).as_deref() == Some(key)).map(|(_, v)| v.trim().to_string()) {
                return Some(value);
            }
            item.clear();
        } else {
            item.push_str(&rest[..len]);
        }
        if depth == 0 {
            break;
        }
        rest = &rest[len..];
    }
    None
}

/// The bytes of the PHP string at the start of `s`, quotes included.
fn string_len(s: &str) -> usize {
    let quote = s.chars().next();
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if Some(c) == quote => return i + c.len_utf8(),
            _ => {}
        }
    }
    s.len()
}

/// PHP source without its comments; what is in a string stays.
fn without_comments(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(c) = rest.chars().next() {
        let mut len = c.len_utf8();
        if matches!(c, '\'' | '"') {
            len = string_len(rest);
            out.push_str(&rest[..len]);
        } else if rest.starts_with("/*") {
            len = rest.find("*/").map_or(rest.len(), |e| e + 2);
        } else if rest.starts_with("//") || (c == '#' && !rest.starts_with("#[")) {
            len = rest.find(['\r', '\n']).unwrap_or(rest.len());
        } else {
            out.push(c);
        }
        rest = &rest[len..];
    }
    out
}

/// The text of `value` when it is one PHP string and nothing else.
fn literal(value: &str) -> Option<String> {
    let v = value.trim();
    (v.starts_with('\'') || (v.starts_with('"') && !v.contains('$'))).then_some(())?;
    (string_len(v) == v.len()).then(|| crate::sites::doctor::php_string_at(v)).flatten()
}

/// The address a config value gives: a string, or `env('KEY', 'default')`.
fn config_path(value: &str, env: &BTreeMap<String, String>) -> Option<String> {
    if let Some(path) = literal(value) {
        return Some(path);
    }
    let args = value.trim().strip_prefix("env")?.trim_start().strip_prefix('(')?.strip_suffix(')')?;
    let (key, default) = args.split_once(',').unwrap_or((args, ""));
    match env.get(&literal(key)?) {
        Some(set) => Some(resolved(set, env)),
        None => literal(default.trim().trim_end_matches(',')),
    }
}

/// `key` of the section `id`, as `config:cache` writes it (var_export); empty for `NULL`.
fn cached_path(text: &str, id: &str, key: &str) -> Option<String> {
    let section = text.split_once(&format!("\n  '{id}' =>"))?.1;
    let section = section.split("\n  )").next().unwrap_or(section);
    let value = section.split_once(&format!("\n    '{key}' => "))?.1.lines().next()?.trim_end().trim_end_matches(',');
    let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) else { return Some(String::new()) };
    Some(inner.replace("\\'", "'").replace("\\\\", "\\"))
}

/// The file or folder of the project that can't be read, so nobody knows which addresses its
/// developer tools have: a share of the site is closed.
pub fn unreadable(site: &Site) -> Option<PathBuf> {
    project(site).err()
}

/// `path` with every `${KEY}` replaced by that value of the same file, as phpdotenv does.
fn resolved(path: &str, env: &BTreeMap<String, String>) -> String {
    let mut out = path.to_string();
    // A value can name another one; more than a few rounds is a circle.
    for _ in 0..5 {
        let Some(start) = out.find("${") else { break };
        let Some(end) = out[start..].find('}').map(|e| start + e) else { break };
        let value = env.get(&out[start + 2..end]).cloned().unwrap_or_default();
        out.replace_range(start..=end, &value);
    }
    out
}

/// Where the project's values move the tool to. None: it doesn't, or not to an address that can be hidden
/// ([`unhideable`]).
fn moved_to(tool: &Tool, env: &BTreeMap<String, String>) -> Option<String> {
    let path = resolved(env.get(tool.key())?, env);
    let path = path.trim_matches(|c: char| c == '/' || c.is_whitespace());
    (1..=200).contains(&path.len()).then(|| path.to_string())
}

/// They move the tool to the site's root, to an address only PHP knows, or to one too long to be one.
fn unhideable(tool: &Tool, env: &BTreeMap<String, String>) -> bool {
    env.contains_key(tool.key()) && moved_to(tool, env).is_none()
}

/// `path` as a regex all four web servers read the same: no space, quote, `;`, brace, `#` or `\\`
/// (they mean something in a config file), and ASCII only.
fn path_regex(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        let part = match c {
            '/' => "/+".to_string(),
            c if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') => c.to_string(),
            c if c.is_ascii() => format!(r"\x{:02x}", c as u32),
            _ => r"[^\x00-\x7f]+".to_string(),
        };
        if !(out.ends_with(&part) && part.ends_with('+')) {
            out.push_str(&part);
        }
    }
    out
}

/// The projects a config file was written for while they could not be read. Their share answers
/// 404 for everything until the files are written again.
static CLOSED: std::sync::Mutex<BTreeSet<PathBuf>> = std::sync::Mutex::new(BTreeSet::new());

/// True when a share was closed because its project could not be read, and it can be read now: the
/// web server's files have to be written once more. Each project is reported once.
pub fn reopened(cfg: &Config) -> bool {
    let closed = CLOSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    let open: Vec<&PathBuf> = closed.iter().filter(|root| cfg.sites.iter().any(|s| s.root == **root && unreadable(s).is_none())).collect();
    let mut left = CLOSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    open.iter().filter(|root| left.remove(**root)).count() > 0
}

/// Files nobody means to publish that lie in a served folder: database dumps and SQLite databases,
/// also compressed, and the copies editors and people make (`.bak`, `.old`, `config.js~`). With the
/// names Windows opens them by too: `x.sql.`, `x.sql::$DATA`, and the 8.3 names whose ending no
/// longer says it (`BACKUP~1.GZ` is `backup-2026.sql.gz`). No `{}`: Caddy reads those itself.
const BACKUPS: &str = r"(?:\.(?:sql|sqlite3?|db3?|dump|bak|old|orig|save|sw[op])(?:\.(?:gz|bz2|xz|zst|zip|7z|rar))?|~|~[0-9]+\.(?:dum|ori|sav|gz|bz2|xz|zst|zip|7z|rar))[.\x20]*(?:\x3a[^/]*)?/*$";

/// The path regex (matched without case) a share answers with 404: `__envkit` always, every tool
/// that `site.share_allow` does not name, WordPress's debug.log, Vite's hot file and [`BACKUPS`]. Addresses that are nobody's
/// ordinary page (`/_dusk`) are blocked in every folder, since an app can sit in a subfolder. The
/// plain ones are blocked at the front of a site with a Laravel app (share_apps) and of that app's
/// folder, and on every site below a subfolder's front controller or `public` folder. A front controller's name may stand in front, with or
/// without a `/` after it: old Symfony takes `/index.phptelescope` for `telescope`. `\x5c` and the
/// trailing dots and spaces are names Windows opens as the same file. A project that can't be read
/// is closed as a whole. It has no space, quote or `\\`, so all four web servers read it the same.
pub fn blocked_regex(site: &Site) -> String {
    let re = match project(site) {
        Ok(p) => regex_for(site, &p),
        Err(path) => {
            tracing::warn!("share {}: {} can't be read, so its share is closed", site.name, path.display());
            CLOSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(site.root.clone());
            "^/".into()
        }
    };
    RENDERING.with_borrow_mut(|r| {
        r.entry(key(site)).or_insert_with(|| re.clone());
    });
    re
}

type Hidden = BTreeMap<(String, PathBuf), String>;

thread_local! {
    /// What the render on this thread hides on each share. The first look at a project counts: a
    /// file written from a later one is then written again.
    static RENDERING: std::cell::RefCell<Hidden> = const { std::cell::RefCell::new(BTreeMap::new()) };
}

/// What the files on disk hide, and what the web servers that run have loaded. Every start of a
/// service writes the files, but no web server reads them for that.
static ON_DISK: std::sync::Mutex<Hidden> = std::sync::Mutex::new(BTreeMap::new());
static LOADED: std::sync::Mutex<Hidden> = std::sync::Mutex::new(BTreeMap::new());

fn key(site: &Site) -> (String, PathBuf) {
    (site.name.clone(), site.root.clone())
}

/// The render on this thread wrote all its files. A site it wrote nothing for (one with a config
/// of its own) has nothing to keep up to date.
pub fn rendered(cfg: &Config) {
    let hidden = RENDERING.with_borrow_mut(std::mem::take);
    let mut files = ON_DISK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for site in &cfg.sites {
        files.remove(&key(site));
    }
    files.extend(hidden);
}

/// What the files hide now on these sites: taken before a reload, given to [`loaded`] after it.
pub fn on_disk(cfg: &Config) -> Hidden {
    let files = ON_DISK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    cfg.sites.iter().filter_map(|s| files.get_key_value(&key(s))).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Every web server that runs reads files at least as new as these.
pub fn loaded(files: Hidden) {
    LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).extend(files);
}

/// The project changed since the web servers read their files (a tool moved in `.env`, a package
/// was added): they have to be written and loaded again. Not while the project can't be read.
pub fn outdated(site: &Site) -> bool {
    if !ON_DISK.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&key(site)) {
        return false;
    }
    let Ok(now) = project(site).map(|p| regex_for(site, &p)) else { return false };
    LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&key(site)) != Some(&now)
}

fn regex_for(site: &Site, project: &Project) -> String {
    let (mut own, mut plain) = (vec!["__envkit".to_string()], vec![]);
    for t in TOOLS.iter().filter(|t| !allowed(site, t.id)) {
        for p in t.paths {
            if t.plain && !p.starts_with('_') { &mut plain } else { &mut own }.push(p.to_string());
        }
        for p in project.envs.iter().filter_map(|env| moved_to(t, env)) {
            // An unquoted value ends at a `#` for phpdotenv.
            let before = p.split('#').next().unwrap_or_default().trim_matches('/');
            if !before.is_empty() && before != p {
                plain.push(path_regex(before));
            }
            plain.push(path_regex(&p));
        }
        if project.envs.iter().any(|env| unhideable(t, env)) {
            tracing::warn!("share {}: {} is at an address that can't be hidden", site.name, t.label);
        }
    }
    own.extend(DEV_SERVER_ONLY.iter().map(|p| p.to_string()));
    if !allowed(site, "vite") {
        own.push("@fs".into());
    }
    let mut front = String::new();
    if !project.folders.is_empty() {
        front = format!("(?:(?:{})/+)?", project.folders.iter().map(|f| path_regex(f)).collect::<Vec<_>>().join("|"));
    }
    // Windows drops the dots and spaces at a name's end, and what follows a `:`: `/index.php./telescope`.
    let entry = r"(?:[^\x00]*\.php(?:[.\x20]*(?:\x3a[^/]*)?/+)?|(?:[^\x00]*/)?public[.\x20]*/+)";
    front += &if project.laravel { format!("{entry}?") } else { format!("[^/]+/{entry}") };
    let plain = if plain.is_empty() { String::new() } else { format!("|^/+{front}(?:{})(?:/|$)", plain.join("|")) };
    let log = if allowed(site, "wp-debug-log") { "" } else { r"|[/\x5c]debug\.log[.\x20/]*$" };
    // Only while the file is there: `/hot` can be a page of the app.
    let hot = if crate::sharing::share_vite::has_hot_file(site) { r"|^/+(?:(?:[^\x00]*/)?public[.\x20]*/+)?hot(?:\.envkit(?:-dev)?-local)?[.\x20/]*$" } else { "" };
    format!(r"(?:/|\.php)(?:{})(?:/|$){plain}{log}{hot}|{BACKUPS}", own.join("|"))
}

/// The tools whose package is in an app's composer.lock (read up to 10 MB).
pub fn found(site: &Site) -> Vec<&'static Tool> {
    const MAX: u64 = 10 * 1024 * 1024;
    let mut apps = crate::sharing::share_apps::find(site).unwrap_or_default().laravel;
    apps.extend([site.app_dir(), site.root.clone()]);
    let mut names = std::collections::HashSet::new();
    for lock in apps.iter().map(|a| a.join("composer.lock")) {
        if !std::fs::metadata(&lock).is_ok_and(|m| m.is_file() && m.len() <= MAX) {
            continue;
        }
        let Some(lock) = std::fs::read(&lock).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { continue };
        names.extend(["packages", "packages-dev"].iter().filter_map(|k| lock[*k].as_array()).flatten().filter_map(|p| p["name"].as_str()).map(str::to_string));
    }
    TOOLS.iter().filter(|t| t.packages.iter().any(|p| names.contains(*p))).collect()
}

/// What the dialog lists: the tools of the project, then (Laravel) every plain address that is
/// blocked too, then what the site allows without having it.
fn tool_states(site: &Site) -> Vec<ToolState> {
    let (Project { laravel, envs, .. }, found) = (project(site).unwrap_or_default(), found(site));
    let is_found = |t: &Tool| found.iter().any(|f| f.id == t.id);
    let rest = TOOLS.iter().filter(|t| !is_found(t));
    let (plain, other): (Vec<&Tool>, Vec<&Tool>) = rest.partition(|t| laravel && t.plain);
    let listed = found.iter().copied().chain(plain).chain(other.into_iter().filter(|t| allowed(site, t.id)));
    listed
        .map(|t| ToolState {
            id: t.id,
            label: t.label,
            path: format!("/{}", envs.iter().find_map(|env| moved_to(t, env)).unwrap_or_else(|| t.paths[0].to_string())),
            found: is_found(t),
            allowed: allowed(site, t.id),
        })
        .collect()
}

/// Reads files of the project: call it off the async threads. `frankenphp`: its active version when
/// it is the web server. `nginx_conf`: the folder of nginx.conf. Fills `tools` and `warnings`; `vite` stays None (share_vite::state).
pub fn check(cfg: &Config, site: &Site, frankenphp: Option<&str>, nginx_conf: &Path) -> ShareCheck {
    let mut out = ShareCheck { tools: tool_states(site), warnings: warnings(cfg, site, frankenphp), ..Default::default() };
    for (id, file) in crate::sharing::share_rules::find(site, crate::services::web_server::unit(&cfg.web_server), nginx_conf) {
        out.warnings.push(id);
        out.warning_files.extend(file.map(|f| (id, f)));
    }
    out
}

/// What the user opened for visitors, in words for an assistant.
pub fn opened(check: &ShareCheck) -> Vec<String> {
    let by_user = "the user allowed it in EnvKit, Site → Share online";
    let mut out: Vec<String> = check.tools.iter().filter(|t| t.found && t.allowed).map(|t| format!("Visitors can open {} at {}: {by_user}.", t.label, t.path)).collect();
    if check.debug_allowed {
        out.push(format!("Visitors see full error pages with code, paths and settings: {by_user}."));
    }
    if check.vite_allowed && check.vite.is_some() {
        out.push(format!("Visitors reach the Vite dev server and the files it serves: {by_user}."));
    }
    out
}

/// What a visitor can still see although the share hides it, as ids the window has a text for.
fn warnings(cfg: &Config, site: &Site, frankenphp: Option<&str>) -> Vec<&'static str> {
    let framework = site.framework();
    let mut out = vec![];
    // A dev server answers visitors itself. An app of Laravel for Rust or Go has no Production mode
    // to point at, but reads APP_DEBUG.
    let dev = crate::sites::framework::NODE_FRAMEWORKS.contains(&framework.as_str()) && site.upstream_port().is_some() && crate::sites::prod_serve::mode(site, cfg.default_serve_mode.as_deref()) != "prod";
    let own_debug = dev && matches!(framework.as_str(), "laravel-rust" | "laravel-go");
    if !allowed(site, "debug") {
        if own_debug {
            out.push("process_debug");
        } else if crate::sites::debug::php_site(site) || (site.upstream_port().is_none() && crate::sharing::share_apps::find(site).is_ok_and(|a| a.main || !a.laravel.is_empty())) {
            // A Node or proxy site with nothing to forward to: the web server hands it to PHP.
            php_warnings(site, frankenphp, &mut out);
        }
    }
    if site.custom_config {
        out.push("custom_config");
    }
    match project(site) {
        Err(_) => out.push("project_unreadable"),
        Ok(p) if TOOLS.iter().any(|t| !allowed(site, t.id) && p.envs.iter().any(|env| unhideable(t, env))) => out.push("tool_path"),
        Ok(_) => {}
    }
    if dev && !own_debug {
        out.push("dev_server");
    }
    out
}

fn php_warnings(site: &Site, frankenphp: Option<&str>, out: &mut Vec<&'static str>) {
    // Octane and a worker boot the app once for everybody, so a value per request comes too late.
    let worker = frankenphp.is_some() && crate::services::frankenphp_worker::renderable(site).is_some() && !crate::services::frankenphp_worker::share_without_worker(site, frankenphp);
    // Not readable: the whole share is closed, and `project_unreadable` says so.
    let Ok(apps) = crate::sharing::share_apps::find(site) else { return };
    // Laravel doesn't read APP_DEBUG once its config is cached.
    let cached = |app: &PathBuf| match std::fs::read(app.join("bootstrap").join("cache").join("config.php")) {
        Ok(b) => cached_debug(&String::from_utf8_lossy(&b)),
        Err(e) => e.kind() != ErrorKind::NotFound,
    };
    if apps.laravel.iter().any(cached) {
        out.push("config_cached_debug");
    }
    if (apps.symfony || !apps.laravel.is_empty()) && (crate::sites::octane::port(site).is_some() || worker) {
        out.push("process_debug");
    }
    // Symfony builds a second container for visitors and never refreshes it.
    if apps.symfony {
        out.push("symfony_cache");
    }
    if !apps.main && !matches!(site.rewrite.as_deref(), Some("static" | "spa")) {
        out.push("errors_visible");
    }
}

/// `'debug' => true` of the `app` section, as `config:cache` writes it (a package can have a
/// `debug` of its own); in a file with another layout, any.
fn cached_debug(text: &str) -> bool {
    let app = text.split_once("\n  'app' =>").map(|(_, rest)| rest.split("\n  )").next().unwrap_or(rest));
    let text = app.unwrap_or(text);
    text.split("'debug'").skip(1).any(|rest| rest.trim_start().strip_prefix("=>").is_some_and(|v| v.trim_start().starts_with("true")))
}

#[cfg(test)]
#[path = "share_guard_live.rs"]
mod live;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn developer_tools_regex_follows_the_project_and_the_allow_list() {
        let t = tempfile::tempdir().unwrap();
        let mut s = Site { name: "shop".into(), root: t.path().into(), ..Default::default() };
        let re = |s: &Site| regex::RegexBuilder::new(&blocked_regex(s)).case_insensitive(true).build().unwrap();
        for p in ["/_dusk/login/1", "/__clockwork/latest", "/__envkit/live-reload/events", "/@fs/etc/passwd", "/logs/debug.log", "/index.php/_debugbar/open"] {
            assert!(re(&s).is_match(p), "{p}");
        }
        let editors = ["/__open-in-editor", "/__Open-In-Editor", "/_nuxt/__open-in-editor", "/__open-in-editor.x", "/__open-stack-frame-in-editor", "/__nextjs_launch-editor", "/__inspect/", "/webpack-dev-server/open-editor"];
        s.share_allow = vec!["vite".into(), "debug".into()];
        for p in editors {
            assert!(re(&s).is_match(p), "{p}");
        }
        s.share_allow = vec![];
        for p in ["/pulse", "/horizon", "/clockwork", "/my_dusk", "/debug.log.txt", "/@vite/client", "/_next/static/x.js", "/open-in-editor"] {
            assert!(!re(&s).is_match(p), "not Laravel: {p}");
        }
        std::fs::write(t.path().join("artisan"), "").unwrap();
        std::fs::write(t.path().join(".env"), "TELESCOPE_PATH=/admin/telescope\nHORIZON_PATH=a;b\n").unwrap();
        for p in ["/Telescope/requests", "//telescope", "/INDEX.php/telescope", "/telescope-api/x", "/admin/telescope", "/tinker", "/pulse"] {
            assert!(re(&s).is_match(p), "{p}");
        }
        // Old Symfony reads "/index.phptelescope" as the path "telescope" (CVE-2025-64500); another
        // script's name in front is cut off the same way as index.php's.
        for p in ["/index.phptelescope", "/app_dev.php/_profiler/open"] {
            assert!(re(&s).is_match(p), "{p}");
        }
        // Names Windows opens as the same file or folder.
        for p in ["/index.php./telescope", "/index.php ./telescope/requests", "/INDEX.PHP.//Telescope", "/index.php::$DATA/telescope", "/index.php.:x/horizon", "/public./telescope", "/public /index.php./telescope", "/a/index.php./b/index.php /pulse"] {
            assert!(re(&s).is_match(p), "{p}");
        }
        for p in ["/index.php.telescope", "/index.php.bak/telescope", "/index.php./my-telescope", "/public.x/telescope", "/wiki/Telescope", "/tag/größe. /telescope"] {
            assert!(!re(&s).is_match(p), "{p}");
        }
        // Dumps, databases and copies, in every folder and whatever the share allows.
        for p in ["/backup.sql", "/a/b/Dump.SQL.gz", "/shop.sqlite", "/data.sqlite3", "/app.db", "/config.js.bak", "/style.css~", "/index.html.old", "/größe 1.sql", "/x.dump.7z", "/.notes.txt.swp",
            "/backup.sql.", "/backup.sql ", "/backup.sql::$DATA", "/BACKUP~1.SQL", "/BACKUP~1.GZ", "/X~12.DUM", "/index.php/backup.sql", "/backup.sql/"] {
            assert!(re(&s).is_match(p), "{p}");
        }
        for p in ["/sql", "/learn-sql", "/sql/intro", "/backup.sql.html", "/post/what-is.sql-injection", "/old", "/x.bakery", "/photo~1.jpg", "/~user/page", "/files.zip", "/report.gz", "/thumbs.dbx", "/@scope~x/y.js", "/a.old/b.css"] {
            assert!(!re(&s).is_match(p), "{p}");
        }
        // Names Windows opens as debug.log.
        for p in ["/wp-content\\debug.log", "/wp-content/debug.log.", "/wp-content/DEBUG.LOG "] {
            assert!(re(&s).is_match(p), "{p}");
        }
        assert!(!re(&s).is_match("/telescopes") && !blocked_regex(&s).contains(';'));
        assert!(re(&s).is_match("/a;b/api"));
        // At the root of the site nothing can be hidden, so the check says it.
        std::fs::write(t.path().join(".env"), "TELESCOPE_PATH=/admin/telescope\nHORIZON_PATH=/\n").unwrap();
        assert!(!re(&s).is_match("/") && check(&Config::default(), &s, None, Path::new("")).warnings == ["tool_path"]);
        s.share_allow = vec!["telescope".into(), "vite".into(), "wp-debug-log".into()];
        assert!(!re(&s).is_match("/telescope") && !re(&s).is_match("/admin/telescope") && !re(&s).is_match("/@fs/x") && !re(&s).is_match("/debug.log"));
        assert!(re(&s).is_match("/horizon") && re(&s).is_match("/__envkit/x"));
        // Vite's hot file, whatever the share allows; without one, `/hot` is the app's.
        assert!(!re(&s).is_match("/hot"));
        std::fs::create_dir(t.path().join("public")).unwrap();
        // Parked by the official EnvKit or by EnvKit Dev: neither may serve the other's.
        for file in ["hot", "hot.envkit-local", "hot.envkit-dev-local"] {
            std::fs::write(t.path().join("public").join(file), "http://127.0.0.1:5173").unwrap();
            for p in ["/hot", "/public/hot", "/hot.envkit-local", "/hot.envkit-dev-local", "/hot."] {
                assert!(re(&s).is_match(p), "{file}: {p}");
            }
            assert!(!re(&s).is_match("/hot/deals") && !re(&s).is_match("/hotels") && !re(&s).is_match("/shop/hot"), "{file}");
            std::fs::remove_file(t.path().join("public").join(file)).unwrap();
        }
    }

    #[test]
    fn developer_tools_cannot_be_reached_over_a_dot_dot_path() {
        // The web server reads `/telescope/../x` as `/x`, Laravel routes it to Telescope.
        let re = regex::RegexBuilder::new(DOT_DOT).case_insensitive(true).build().unwrap();
        for p in ["/telescope/../x", "/%74elescope/%2E%2e/x?a=1", "/telescope%2f..%2Fx", "/telescope/..", "/a\\..\\b", "/a%5c..%5Cb", "/telescope/..#x"] {
            assert!(re.is_match(p), "{p}");
        }
        for p in ["/", "/a..b/c", "/..a/x", "/files/v1...v2", "/go?next=/a/../b", "/a/.well-known/x"] {
            assert!(!re.is_match(p), "{p}");
        }
    }

    /// Whether the share's 404 answers `path`.
    fn hidden(s: &Site, path: &str) -> bool {
        regex::RegexBuilder::new(&blocked_regex(s)).case_insensitive(true).build().unwrap().is_match(path)
    }

    /// Laravel reads no `.env` once its config is cached: the address in the cache is the real one,
    /// the one in `.env` the next one.
    #[test]
    fn a_tool_moved_by_the_cached_config_is_hidden() {
        let t = tempfile::tempdir().unwrap();
        let s = laravel_with_env(t.path(), b"HORIZON_PATH=ops\n");
        std::fs::create_dir_all(t.path().join("bootstrap/cache")).unwrap();
        let cache = |horizon: &str| {
            let text = format!("<?php return array (\n  'app' => \n  array (\n    'debug' => false,\n    'path' => 'nobody',\n  ),\n  'horizon' => \n  array (\n    'domain' => NULL,\n    'path' => {horizon},\n    'waits' => \n    array (\n      'path' => 'inner',\n    ),\n  ),\n  'telescope' => \n  array (\n    'path' => 'it\\'s/tel',\n  ),\n);\n");
            std::fs::write(t.path().join("bootstrap/cache/config.php"), text).unwrap();
        };
        cache("'back/horizon'");
        for p in ["/back/horizon/api/stats", "/ops", "/horizon", "/it's/tel/requests"] {
            assert!(hidden(&s, p), "{p} in {}", blocked_regex(&s));
        }
        assert!(!hidden(&s, "/nobody") && !hidden(&s, "/inner") && !hidden(&s, "/back"));
        assert!(check(&Config::default(), &s, None, Path::new("")).tools.iter().any(|t| t.id == "horizon" && t.path == "/back/horizon"), "the address that answers now");
        for nothing in ["NULL", "''", "'/'"] {
            cache(nothing);
            assert_eq!(check(&Config::default(), &s, None, Path::new("")).warnings, ["tool_path"], "{nothing}: at the root nothing can be hidden");
        }
    }

    /// Web Tinker and Log Viewer are moved in their own config file, not in `.env`.
    #[test]
    fn a_tool_moved_by_its_config_file_is_hidden() {
        let t = tempfile::tempdir().unwrap();
        let s = laravel_with_env(t.path(), b"ADMIN=back\nLOGS=\"${ADMIN}/logs\"\n");
        std::fs::create_dir_all(t.path().join("config")).unwrap();
        std::fs::create_dir_all(t.path().join("bootstrap/cache")).unwrap();
        let config = |file: &str, body: &str| std::fs::write(t.path().join("config").join(file), format!("<?php\n\nuse App\\Http\\Gate;\n\n{body}\n")).unwrap();
        config("log-viewer.php", "return [\n    'route_path' => 'support/logs', // was 'route_path' => 'x'\n    'path' => 'no-page',\n];");
        config("web-tinker.php", "return array(\n    /* 'path' => '/old', */\n    'middleware' => ['path' => 'inner', Gate::class],\n    'url' => 'http://x.test',\n    # 'path' => '/older',\n    'path' => '/it\\'s-code',\n);");
        config("telescope.php", "return [ 'path' => 'spy' ];");
        for p in ["/support/logs/api/files", "/it's-code", "/spy/requests", "/log-viewer", "/tinker", "/telescope"] {
            assert!(hidden(&s, p), "{p} in {}", blocked_regex(&s));
        }
        for p in ["/no-page", "/inner", "/old", "/older", "/support", "/x"] {
            assert!(!hidden(&s, p), "{p} in {}", blocked_regex(&s));
        }
        let warned = || check(&Config::default(), &s, None, Path::new("")).warnings.contains(&"tool_path");
        assert!(!warned());
        assert!(check(&Config::default(), &s, None, Path::new("")).tools.iter().any(|t| t.id == "log-viewer" && t.path == "/support/logs"));
        // `env()`, with the project's value and with its own.
        for (value, path) in [("env('LOGS', 'x')", "/back/logs"), ("env( \"NOT_SET\", 'their/logs' )", "/their/logs")] {
            config("log-viewer.php", &format!("return ['route_path' => {value}];"));
            assert!(hidden(&s, path) && !hidden(&s, "/support/logs") && !warned(), "{value}: {}", blocked_regex(&s));
        }
        // An address that only PHP knows, and the site's root: said, not guessed.
        for value in ["env('NOT_SET')", "null", "''", "'/'", "$prefix.'/logs'", "'a'.'b'", "\"$prefix/logs\"", "config('app.logs')"] {
            config("log-viewer.php", &format!("return ['route_path' => {value}];"));
            assert!(warned(), "{value}");
        }
        config("log-viewer.php", "$c = ['route_path' => 'x'];\nreturn $c;");
        assert!(warned());
        // The package's own address, or none in the file.
        for body in ["return ['route_path' => 'log-viewer'];", "return [];", "return ['enabled' => true];"] {
            config("log-viewer.php", body);
            assert!(!warned() && hidden(&s, "/log-viewer"), "{body}");
        }
        // The cached config is where it answers now.
        std::fs::write(t.path().join("bootstrap/cache/config.php"), "<?php return array (\n  'log-viewer' => \n  array (\n    'path' => 'nobody',\n    'route_path' => 'cached/logs',\n  ),\n);\n").unwrap();
        assert!(hidden(&s, "/cached/logs") && !hidden(&s, "/nobody"), "{}", blocked_regex(&s));
    }

    fn laravel_with_env(root: &std::path::Path, env: &[u8]) -> Site {
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::write(root.join(".env"), env).unwrap();
        Site { name: "shop".into(), root: root.into(), ..Default::default() }
    }

    #[test]
    fn a_tool_moved_by_the_env_file_is_hidden_however_it_is_written() {
        let t = tempfile::tempdir().unwrap();
        for (env, path) in [
            (&b"HORIZON_PATH=\"ops\" # internal\n"[..], "/ops/api/stats"),
            (b"HORIZON_PATH='ops' # internal\n", "/ops"),
            (b"HORIZON_PATH=ops#internal\n", "/ops"),
            (b"HORIZON_PATH=ops.horizon\n", "/ops.horizon"),
            (b"TELESCOPE_PATH=~dev/tools\n", "/~dev/tools/requests"),
            (b"TELESCOPE_PATH=\"my tools\"\n", "/my tools"),
            (b"TELESCOPE_PATH=\"a;b{c}$d\"\n", "/a;b{c}$d"),
            (b"ADMIN=back\nPULSE_PATH=\"${ADMIN}/pulse\"\n", "/back/pulse"),
            (b"# caf\xe9\nHORIZON_PATH=ops\n", "/ops"),
            (b"\xef\xbb\xbfHORIZON_PATH=ops\n", "/ops"),
            ("HORIZON_PATH=b\u{fc}ro\n".as_bytes(), "/b\u{fc}ro"),
        ] {
            let s = laravel_with_env(t.path(), env);
            let re = blocked_regex(&s);
            assert!(hidden(&s, path), "{path}: {re}");
            assert!(!hidden(&s, "/opsx") && !hidden(&s, "/opsxhorizon") && !hidden(&s, "/back"), "{re}");
            assert!(!re.contains([' ', '"', ';', '{', '}', '#']) && !re.contains("\\\\") && re.is_ascii(), "it goes into four kinds of config: {re}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_closed() {
        let t = tempfile::tempdir().unwrap();
        // The project's drive isn't there.
        let gone = Site { name: "gone".into(), root: t.path().join("gone"), ..Default::default() };
        for p in ["/", "/telescope", "/ops", "/css/app.css"] {
            assert!(hidden(&gone, p), "{p}");
        }
        assert_eq!(crate::sharing::share_render::debug_off_env(&gone), [("APP_DEBUG", "false".to_string()), ("DEBUGBAR_ENABLED", "false".to_string())]);
        assert!(check(&Config::default(), &gone, None, Path::new("")).warnings.contains(&"project_unreadable"));
        // A site that only forwards to a port has no project to read.
        assert!(!hidden(&Site { framework: Some("proxy".into()), proxy_port: Some(3000), ..gone.clone() }, "/"));
        // Another framework name on a Laravel folder (an assistant can set one) hides as before.
        let app = tempfile::tempdir().unwrap();
        std::fs::write(app.path().join("artisan"), "").unwrap();
        for framework in ["proxy", "generic", "wordpress", "node"] {
            assert!(hidden(&Site { name: "app".into(), root: app.path().into(), framework: Some(framework.into()), ..Default::default() }, "/telescope"), "{framework}");
        }
        // An `.env` that another program holds.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let s = laravel_with_env(t.path(), b"HORIZON_PATH=ops\n");
            let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(t.path().join(".env")).unwrap();
            assert!(hidden(&s, "/ops") && hidden(&s, "/"), "{}", blocked_regex(&s));
            drop(held);
            assert!(hidden(&s, "/ops") && !hidden(&s, "/"));
        }
    }

    #[test]
    fn a_laravel_site_without_its_artisan_file_hides_the_tools_too() {
        let t = tempfile::tempdir().unwrap();
        let s = Site { name: "shop".into(), root: t.path().into(), framework: Some("laravel".into()), ..Default::default() };
        assert!(hidden(&s, "/telescope") && hidden(&s, "/horizon/api/stats") && !hidden(&s, "/about"));
        assert_eq!(crate::sharing::share_render::debug_off_env(&s), [("APP_DEBUG", "false".to_string()), ("DEBUGBAR_ENABLED", "false".to_string())]);
    }

    /// What a share hides doesn't follow the framework setting (an assistant can change it), only
    /// what is in the folder. Here the app lies outside the root, on all four web servers.
    #[test]
    fn an_app_outside_the_root_is_hidden_whatever_the_framework_says() {
        let t = tempfile::tempdir().unwrap();
        let put = |f: &str, text: &str| {
            let f = t.path().join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        };
        let boots = |dir: &str| format!("<?php $app = require_once __DIR__.'/{dir}/bootstrap/app.php';");
        for app in ["index/core", "public/core", "two/core", "two/shop", "sub/blog"] {
            put(&format!("{app}/artisan"), "");
            put(&format!("{app}/bootstrap/app.php"), "<?php");
            put(&format!("{app}/.env"), "HORIZON_PATH=ops\n");
            put(&format!("{app}/bootstrap/cache/config.php"), "<?php return ['app' => ['debug' => true]];");
            put(&format!("{app}/composer.lock"), r#"{"packages":[{"name":"laravel/telescope"}]}"#);
        }
        // index.php in the root; in public/; two apps next to each other; a plain root with an app
        // in a folder of its own.
        put("index/index.php", &boots("core"));
        put("public/public/index.php", &boots("../core"));
        put("two/index.php", &boots("core"));
        put("sub/index.php", "<?php echo 1;");
        let data = crate::DataDir::new(t.path().join("data"));
        let php = crate::services::apache::PhpSet { default: Some(crate::services::apache::Php { cgi: "C:/php/php-cgi.exe".into(), ini_dir: "C:/php".into(), fpm_port: None, blocked: false }), ..Default::default() };
        for layout in ["index", "public", "two", "sub"] {
            for framework in [Some("generic"), Some("laravel"), Some("wordpress"), Some("proxy"), Some("node"), Some("vite"), None] {
                let mut s = Site { name: "shop".into(), root: t.path().join(layout), framework: framework.map(str::to_string), share_subdomain: Some("shop-demo".into()), dumps: true, ..Default::default() };
                let at = format!("{layout} {framework:?}");
                for p in ["/telescope/requests", "/horizon", "/ops", "/index.php/pulse", "/public/telescope", "/core/public/telescope", "/blog/public/index.php/telescope"] {
                    assert!(hidden(&s, p), "{at}: {p} in {}", blocked_regex(&s));
                }
                assert!(!hidden(&s, "/about") && !hidden(&s, "/") && !hidden(&s, "/telescopes") && !hidden(&s, "/opsx"), "{at}");
                let env = crate::sharing::share_render::debug_off_env(&s);
                assert!(env.contains(&("APP_DEBUG", "false".to_string())), "{at}: {env:?}");
                assert_eq!(found(&s).iter().map(|t| t.id).collect::<Vec<_>>(), ["telescope"], "{at}");
                let c = check(&Config::default(), &s, None, Path::new(""));
                assert!(c.warnings.contains(&"config_cached_debug"), "{at}: {:?}", c.warnings);
                assert!(c.tools.iter().any(|t| t.id == "horizon" && t.path == "/ops"), "{at}: {:?}", c.tools);
                // The web servers: PHP answers the share, so it gets the switch and says it's a visitor.
                if framework == Some("proxy") {
                    continue;
                }
                let render = |s: &Site| {
                    let cfg = Config { sites: vec![s.clone()], ..Default::default() };
                    [
                        ("nginx", crate::services::render::nginx_main(&cfg, &data).unwrap()),
                        ("caddy", crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::Caddy)),
                        ("frankenphp", crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::FrankenPhp)),
                        ("apache", crate::services::apache::render(&cfg, &data, &php, &|s: &str| s.to_string())),
                    ]
                };
                for (server, out) in render(&s) {
                    let node = matches!(framework, Some("node" | "vite"));
                    assert!(out.contains("shop-demo.envkit.net"), "{at} {server}");
                    if server == "apache" && node {
                        assert!(out.contains("<FilesMatch \"(?i)\\.php$\">\n    Require all denied"), "{at} {server}: PHP is never served as source\n{out}");
                        continue;
                    }
                    for (k, v) in [("APP_DEBUG", "false"), ("ENVKIT_VISITOR", "share"), ("ENVKIT_DUMPS", "drop")] {
                        assert!(out.lines().any(|l| l.contains(k) && l.contains(v)), "{at} {server}: {k}\n{out}");
                    }
                }
                s.share_allow = vec!["debug".into(), "telescope".into()];
                assert!(!crate::sharing::share_render::debug_off_env(&s).iter().any(|(k, _)| *k == "APP_DEBUG") && !hidden(&s, "/telescope") && hidden(&s, "/ops"), "{at}: the user opened them");
            }
        }
    }

    /// WordPress reads EnvKit's own switch, also when the site is called something else; a Laravel
    /// app called WordPress keeps its own.
    #[test]
    fn debug_goes_off_by_the_files_not_by_the_framework() {
        let t = tempfile::tempdir().unwrap();
        let site = |name: &str, files: &[&str], framework: &str| {
            for f in files {
                let f = t.path().join(name).join(f);
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, "").unwrap();
            }
            Site { name: name.into(), root: t.path().join(name), framework: Some(framework.into()), ..Default::default() }
        };
        for framework in ["generic", "wordpress", "laravel", "node", "proxy"] {
            for (name, files) in [("wp", ["wp-config.php", "wp-content/x"]), ("bed", ["web/wp-config.php", "web/app/x"]), ("wpub", ["public/wp-config.php", "public/wp-content/x"])] {
                let s = site(name, &files, framework);
                let env = crate::sharing::share_render::debug_off_env(&s);
                assert!(env.contains(&("ENVKIT_SHARE_DEBUG", "0".to_string())), "{name} {framework}: {env:?}");
                assert!(crate::sharing::share_render::app_url_env(&s, "https://x").iter().any(|(k, _)| *k == "ENVKIT_SHARE_URL"), "{name} {framework}: EnvKit's plugin does nothing without it");
            }
            let env = crate::sharing::share_render::debug_off_env(&site("sf", &["bin/console", "public/index.php"], framework));
            let want = if framework == "laravel" { "false" } else { "0" };
            assert!(env.contains(&("APP_DEBUG", want.to_string())), "{framework}: {env:?}");
        }
        // A Laravel app in a folder of a CodeIgniter site: its own errors stay visible.
        let s = site("ci", &["spark", "public/index.php", "blog/artisan"], "generic");
        assert_eq!(check(&Config::default(), &s, None, Path::new("")).warnings, ["errors_visible"]);
        assert_eq!(crate::sharing::share_render::debug_off_env(&s), [("APP_DEBUG", "false".to_string()), ("DEBUGBAR_ENABLED", "false".to_string())]);
    }

    #[test]
    fn tools_of_an_app_in_a_subfolder_are_hidden() {
        let t = tempfile::tempdir().unwrap();
        let s = Site { name: "all".into(), root: t.path().into(), ..Default::default() };
        for p in ["/blog/public/index.php/_dusk/login/1", "/blog/public/index.php/_debugbar/open", "/blog/public/index.php/telescope", "/blog/public/index.phptelescope", "/blog/public/_dusk/login/1", "/blog/public/telescope/requests", "/app/@fs/etc/passwd", "/blog/__clockwork/latest"] {
            assert!(hidden(&s, p), "{p}: {}", blocked_regex(&s));
        }
        for p in ["/", "/pulse", "/index.php/pulse", "/blog/pulse", "/docs/horizon", "/my_dusk/login", "/blog/_duskx", "/public/index.php", "/blog/public/telescopes"] {
            assert!(!hidden(&s, p), "{p}: {}", blocked_regex(&s));
        }
    }

    #[test]
    fn check_lists_found_tools_first() {
        let t = tempfile::tempdir().unwrap();
        let mut s = Site { name: "shop".into(), root: t.path().into(), ..Default::default() };
        let lock = r#"{"packages":[{"name":"laravel/horizon"}],"packages-dev":[{"name":"fruitcake/laravel-debugbar"}]}"#;
        std::fs::write(t.path().join("composer.lock"), lock).unwrap();
        s.share_allow = vec!["dusk".into()];
        let ids = |s: &Site| check(&Config::default(), s, None, Path::new("")).tools.iter().map(|t| (t.id, t.found, t.allowed)).collect::<Vec<_>>();
        assert_eq!(ids(&s), [("horizon", true, false), ("debugbar", true, false), ("dusk", false, true)], "not Laravel: only what is there or allowed");
        std::fs::write(t.path().join("artisan"), "").unwrap();
        std::fs::write(t.path().join(".env"), "HORIZON_PATH=\"/ops/horizon/\"\n").unwrap();
        assert_eq!(
            ids(&s),
            [("horizon", true, false), ("debugbar", true, false), ("telescope", false, false), ("pulse", false, false), ("log-viewer", false, false), ("web-tinker", false, false), ("clockwork", false, false), ("dusk", false, true)]
        );
        let c = check(&Config::default(), &s, None, Path::new(""));
        assert_eq!((c.tools[0].path.as_str(), c.tools[1].path.as_str()), ("/ops/horizon", "/_debugbar"));
        assert_eq!(c.vite, None);
        std::fs::write(t.path().join("composer.lock"), "not json").unwrap();
        assert!(found(&s).is_empty());
    }

    #[test]
    fn check_says_what_stays_open() {
        let t = tempfile::tempdir().unwrap();
        let mk = |name: &str, files: &[&str]| {
            let root = t.path().join(name);
            for f in files {
                let f = root.join(f);
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(&f, "<?php return ['app' => ['debug' => true]];").unwrap();
            }
            Site { name: name.into(), root, ..Default::default() }
        };
        let cfg = Config::default();
        let ids = |s: &Site, v: Option<&str>| check(&cfg, s, v, Path::new("")).warnings;
        let laravel = mk("laravel", &["artisan", "public/index.php"]);
        assert!(ids(&laravel, None).is_empty());
        let cached = mk("cached", &["artisan", "bootstrap/cache/config.php"]);
        assert_eq!(ids(&cached, None), ["config_cached_debug"]);
        std::fs::write(cached.root.join("bootstrap/cache/config.php"), "<?php return ['app' => ['debug' => false]];").unwrap();
        assert!(ids(&cached, None).is_empty());
        // As config:cache writes it: a package's own `debug` is not the app's.
        let config = |app: bool, other: bool| format!("<?php return array (\n  'app' => \n  array (\n    'name' => 'Shop',\n    'debug' => {app},\n  ),\n  'pusher' => \n  array (\n    'debug' => {other},\n  ),\n);\n");
        std::fs::write(cached.root.join("bootstrap/cache/config.php"), config(false, true)).unwrap();
        assert!(ids(&cached, None).is_empty(), "the package's");
        std::fs::write(cached.root.join("bootstrap/cache/config.php"), config(true, false)).unwrap();
        assert_eq!(ids(&cached, None), ["config_cached_debug"]);
        std::fs::remove_file(cached.root.join("bootstrap/cache/config.php")).unwrap();
        std::fs::create_dir(cached.root.join("bootstrap/cache/config.php")).unwrap();
        assert_eq!(ids(&cached, None), ["config_cached_debug"], "not readable: not said to be fine");
        let octane = Site { octane: Some(serde_json::json!({ "enabled": true, "port": 8001 })), ..laravel.clone() };
        assert_eq!(ids(&octane, None), ["process_debug"]);
        let worker = Site { frankenphp_worker: Some(serde_json::json!({ "enabled": true })), ..mk("worker", &["artisan", "public/index.php", crate::services::frankenphp_worker::OCTANE_FILE]) };
        assert_eq!(ids(&worker, Some("1.12.6")), ["process_debug"]);
        assert!(ids(&worker, Some("1.12.7")).is_empty() && ids(&worker, None).is_empty(), "left out of the share, or another web server");
        let codeigniter = mk("ci", &["spark", "public/index.php"]);
        assert_eq!(ids(&codeigniter, None), ["errors_visible"]);
        let symfony = mk("symfony", &["bin/console"]);
        assert_eq!(ids(&symfony, None), ["symfony_cache"]);
        assert_eq!(ids(&Site { custom_config: true, ..laravel.clone() }, None), ["custom_config"]);
        let dev = Site { framework: Some("vite".into()), command: Some("npm run dev".into()), proxy_port: Some(5173), ..mk("dev", &["package.json"]) };
        assert_eq!(ids(&dev, None), ["dev_server"]);
        assert!(ids(&Site { serve_mode: Some("prod".into()), ..dev.clone() }, None).is_empty(), "its production build");
        for s in [&cached, &octane, &codeigniter, &symfony] {
            assert!(ids(&Site { share_allow: vec!["debug".into()], ..s.clone() }, None).is_empty(), "{}: the user shows debug pages", s.name);
        }
        // A page of plain files has no PHP errors.
        assert!(ids(&Site { rewrite: Some("static".into()), ..mk("page", &["index.html"]) }, None).is_empty());
    }
}
