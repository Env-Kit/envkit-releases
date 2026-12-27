//! The analytics client (Electron's main/analytics.ts): the telemetry gate, registration with
//! the backend (challenge + proof-of-work, identity in `<data>/analytics.json`), the buffered
//! feature events the heartbeat carries (analytics.rs runs the heartbeat), `launch`,
//! `install`/`update` detection (machine-state.json markers, as telemetry.ts kept them), the
//! renderer's allow-listed events (shared/analytics-events.ts), the UI language, the CLI's
//! queued `cli.run` lines (shared/cli-usage.ts) and the bounded `exit` flush.
//!
//! Gate (initAnalytics): `ENVKIT_NO_TELEMETRY=1` turns everything off, and so does Settings →
//! General → About → "Send usage data and error reports" (`general.telemetry =
//! false`; envkitd applies it at start and on every save, `apply_setting`). Otherwise a packaged
//! build sends; anything else only with `ENVKIT_TELEMETRY_FORCE=1`. "Packaged" here is a
//! release build that carries a release app secret (`ENVKIT_APP_SECRET` at compile time): a dev
//! or debug build never reaches the real backend by default, as Electron's unpackaged app. The
//! backend is `ENVKIT_STATS_URL` (default https://stats.envkit.net). Electron gates on
//! win32/darwin because it ships there; this build ships on Linux too and sends there as well.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::base::broker_protocol as proto;
use crate::base::machine_state as state;
use crate::base::sync::Lock;

pub const MAX_BUFFER: usize = 500;
const MAX_PROPS_BYTES: usize = 4 * 1024;
const PENDING_KEY: &str = "PendingEvent";
pub const EXIT_FLUSH: Duration = Duration::from_millis(1500);
pub const MAX_REGISTER_BACKOFF: Duration = Duration::from_secs(15 * 60);
pub const FIRST_REGISTER_BACKOFF: Duration = Duration::from_secs(5);

fn env_is(name: &str, value: &str) -> bool {
    std::env::var(name).as_deref() == Ok(value)
}

/// `app.isPackaged`: a release build with the release app secret baked in.
pub fn packaged() -> bool {
    !cfg!(debug_assertions) && !proto::app_secret_is_dev()
}

/// Settings → General → About → "Send usage data and error reports"
/// (`general.telemetry`): unset = on, only `false` is written (`true` removes the key).
pub const SETTING_KEY: &str = "telemetry";

/// The user's switch as this process last read it (`apply_setting`): envkitd sets it from
/// config.toml at start and on every Settings save.
static USER_OFF: AtomicBool = AtomicBool::new(false);

/// The switch in a `[general]` table: on unless it is exactly `false`.
pub fn setting_on(general: &BTreeMap<String, Value>) -> bool {
    general.get(SETTING_KEY) != Some(&Value::Bool(false))
}

/// The switch read straight from `<data>/config.toml` (before the engine has its config, and in
/// the CLI). A missing or unreadable file means the default: on.
pub fn setting_on_in_file(data: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(data.join("config.toml")) else { return true };
    setting_on_in_toml(&text)
}

/// `[general] telemetry = false` turns it off; anything else (absent, true, unparsable) is on.
pub fn setting_on_in_toml(text: &str) -> bool {
    let Ok(doc) = text.parse::<toml::Table>() else { return true };
    doc.get("general").and_then(|g| g.get(SETTING_KEY)) != Some(&toml::Value::Boolean(false))
}

/// Takes the user's switch into this process. Off drops what is buffered and not sent yet.
pub fn apply_setting(on: bool) {
    let was_off = USER_OFF.swap(!on, Ordering::SeqCst);
    if !on && !was_off {
        let mut c = client().guard();
        c.buffer.clear();
        c.viewed_routes.clear();
    }
}

/// The user turned sending off in Settings.
pub fn user_opted_out() -> bool {
    USER_OFF.load(Ordering::SeqCst)
}

/// `general.telemetry` in a settings.save patch: default on, so only `false` is written and
/// `true` removes the key again (null = removed).
pub fn normalize_setting(general: &mut Map<String, Value>) -> Result<(), String> {
    match general.get(SETTING_KEY) {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(()),
        Some(Value::Bool(true)) => {
            general.insert(SETTING_KEY.into(), Value::Null);
            Ok(())
        }
        Some(_) => Err(format!("{SETTING_KEY} must be true or false")),
    }
}

/// The gate itself: the env opt-out and the Settings switch beat everything; otherwise a
/// packaged build sends, and any other only when forced.
pub fn gate(env_off: bool, user_off: bool, packaged: bool, forced: bool) -> bool {
    !env_off && !user_off && (packaged || forced)
}

/// Whether this build sends at all, before the user's switch: what decides if the background
/// loop exists (the switch can turn on again without a restart).
pub fn telemetry_possible() -> bool {
    gate(env_is("ENVKIT_NO_TELEMETRY", "1"), false, packaged(), env_is("ENVKIT_TELEMETRY_FORCE", "1"))
}

/// Why this process can or can't send (Rate EnvKit, polls): `"on"`, `"off"` (the user's switch in
/// Settings, which can turn it back on), `"env"` (ENVKIT_NO_TELEMETRY=1) or `"build"` (a dev or
/// test build without the release app secret, which never sends).
pub fn telemetry_status() -> &'static str {
    status_of(env_is("ENVKIT_NO_TELEMETRY", "1"), user_opted_out(), packaged() || env_is("ENVKIT_TELEMETRY_FORCE", "1"))
}

/// [`telemetry_status`] from its inputs; agrees with [`gate`] (only `"on"` sends).
pub fn status_of(env_off: bool, user_off: bool, sends: bool) -> &'static str {
    if env_off {
        "env"
    } else if !sends {
        "build"
    } else if user_off {
        "off"
    } else {
        "on"
    }
}

/// initAnalytics's gate, plus the user's switch (`general.telemetry`).
pub fn telemetry_enabled() -> bool {
    gate(env_is("ENVKIT_NO_TELEMETRY", "1"), user_opted_out(), packaged(), env_is("ENVKIT_TELEMETRY_FORCE", "1"))
}

/// error-reporter.ts enabled() (its own opt-out and force switch), on top of the analytics gate
/// its reportError checks.
pub fn error_reporting_enabled() -> bool {
    telemetry_enabled() && !env_is("ENVKIT_NO_ERROR_REPORTING", "1") && (packaged() || env_is("ENVKIT_ERROR_REPORT_FORCE", "1"))
}

/// `ENVKIT_STATS_URL`: a backend of one's own.
pub fn own_stats_url() -> Option<String> {
    std::env::var("ENVKIT_STATS_URL").ok().map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty())
}

pub fn stats_url() -> String {
    own_stats_url().unwrap_or_else(|| "https://stats.envkit.net".into())
}

pub fn identity_file(data: &Path) -> std::path::PathBuf {
    data.join("analytics.json")
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ── client state ─────────────────────────────────────────────────────────────

struct Client {
    buffer: Vec<Value>,
    session: Option<String>,
    ui_language: Option<String>,
    viewed_routes: HashSet<String>,
    heartbeat_secs: Option<u64>,
    quitting: bool,
}

fn client() -> &'static Mutex<Client> {
    static C: OnceLock<Mutex<Client>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Client { buffer: Vec::new(), session: None, ui_language: None, viewed_routes: HashSet::new(), heartbeat_secs: None, quitting: false }))
}

/// The session id the events and heartbeats carry (one per daemon run).
pub fn session_id() -> String {
    client().guard().session.get_or_insert_with(proto::random_uuid).clone()
}

/// The interval the backend last asked for (register or heartbeat), if any.
pub fn heartbeat_seconds() -> Option<u64> {
    client().guard().heartbeat_secs
}

pub fn set_heartbeat_seconds(v: Option<&Value>) {
    if let Some(s) = v.and_then(Value::as_u64).filter(|s| *s > 0) {
        client().guard().heartbeat_secs = Some(s);
    }
}

pub fn ui_language() -> Option<String> {
    client().guard().ui_language.clone()
}

/// EVENT_NAME_RE `^[a-z][a-z0-9_.]{0,63}$`.
pub fn valid_event_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 64 && chars.next().is_some_and(|c| c.is_ascii_lowercase()) && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
}

/// sanitizeProps: an object of at most 4 KB of JSON, else `{}`.
fn sanitize_props(props: Value) -> Value {
    if !props.is_object() {
        return json!({});
    }
    if props.to_string().len() <= MAX_PROPS_BYTES {
        props
    } else {
        tracing::warn!("analytics: props too large — dropped");
        json!({})
    }
}

fn push_event(name: &str, props: Value, at: u64) {
    if !valid_event_name(name) {
        tracing::warn!("analytics: bad event name \"{name}\"");
        return;
    }
    let mut c = client().guard();
    c.buffer.push(json!({ "name": name, "props": sanitize_props(props), "at": at }));
    let over = c.buffer.len().saturating_sub(MAX_BUFFER);
    c.buffer.drain(..over);
}

/// track (the engine's analytics sink): buffered until the next heartbeat. A no-op while
/// sending is off (Electron installs the sink only when analytics is on).
pub fn track(name: &str, props: Value) {
    if telemetry_enabled() {
        push_event(name, props, now_secs());
    }
}

/// takeBuffer.
pub fn take_buffer() -> Vec<Value> {
    std::mem::take(&mut client().guard().buffer)
}

/// restoreBuffer: failed events go back to the front (the oldest drop past the cap).
pub fn restore_buffer(events: Vec<Value>) {
    let mut c = client().guard();
    let mut merged = events;
    merged.append(&mut c.buffer);
    merged.truncate(MAX_BUFFER);
    c.buffer = merged;
}

/// A copy of the buffer (tests and the `analytics.state` op).
pub fn buffered() -> Vec<Value> {
    client().guard().buffer.clone()
}

// ── the engine's feature events ─────────────────────────────────────────────

/// `service.start_failed` props (Electron's startFailedProps, src/engine/start-failure-code.ts):
/// the service and a short CODE for why, never the reason itself (it quotes paths and names).
pub fn start_failed_props(service: &str, reason: &str) -> Value {
    let ok = !service.is_empty() && service.len() <= 32 && service.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    json!({ "service": if ok { service } else { "other" }, "code": start_failure_code(reason) })
}

/// One of our constant patterns; a bad one is a bug the tests catch (it then matches nothing).
fn rx(pattern: &str) -> regex::Regex {
    regex::Regex::new(pattern).unwrap_or_else(|e| {
        tracing::error!("telemetry: bad pattern {pattern}: {e}");
        regex::Regex::new("$^").unwrap_or_else(|_| unreachable!())
    })
}

/// Electron's startFailureCode, plus the Rust supervisor's own reason shapes. A fixed set of codes:
/// nothing from the message is copied but digits or an errno name.
pub fn start_failure_code(message: &str) -> String {
    use std::sync::LazyLock;
    static RE: LazyLock<[regex::Regex; 7]> = LazyLock::new(|| {
        [
            rx(r"(?i)3221225785|3221225781|0xC00001(?:39|35)|Visual C\+\+|VCRUNTIME[^\n]*not compatible"),
            rx(r"\b(E(?:ACCES|PERM|NOENT|ADDRINUSE|ADDRNOTAVAIL|CONNREFUSED|NOTDIR|ISDIR|BUSY|EXIST|MFILE|NOSPC|ROFS|PIPE|TIMEDOUT|NOMEM|INVAL|NOTEMPTY|NOEXEC|IO))\b"),
            rx(r"(?i)exited with code (-?\d{1,10})\b"),
            rx(r"\((\d{4,5}):\s"),
            rx(r"(?i)exit code:? (-?\d{1,10}|0x[0-9a-f]{1,8})\b"),
            rx(r"\(os error (\d{1,5})\)"),
            rx(r"(?i)10048|\(48: Address already in use\)|address already in use|make_sock: could not bind|Only one usage of each socket address|port \d+ is in use|port \d+ answered, but it is held by"),
        ]
    });
    let [vcredist, errno, exited, win, exit_code, os_error, port] = &*RE;
    let m = message;
    if m.contains("cmd.exe's AutoRun is broken") {
        return "cmd_autorun".into();
    }
    // A leftover of an earlier run the daemon may not end (one running as administrator).
    if m.contains("from an earlier run of EnvKit") || m.contains("from an earlier EnvKit, still running as administrator") {
        return "port_leftover".into();
    }
    if port.is_match(m) {
        return "port_in_use".into();
    }
    if vcredist.is_match(m) {
        return "vcredist".into();
    }
    if m.to_ascii_lowercase().contains("is missing on disk") {
        return "missing_files".into();
    }
    if let Some(c) = errno.captures(m) {
        return c[1].to_string();
    }
    if let Some(c) = exited.captures(m) {
        return format!("exit_{}", &c[1]);
    }
    // A Windows error the program printed (nginx's `(1113: No mapping …)`) says more than its exit code.
    if let Some(c) = win.captures(m) {
        return format!("win_{}", &c[1]);
    }
    if let Some(c) = os_error.captures(m) {
        return format!("os_{}", &c[1]);
    }
    if let Some(c) = exit_code.captures(m) {
        return format!("exit_{}", c[1].to_ascii_lowercase());
    }
    if m.contains("answers connections and its owner couldn't be checked") {
        return "port_unknown_owner".into();
    }
    if m.contains("did not accept connections on port") || m.contains("still running, but not listening") {
        return "not_listening".into();
    }
    if m.contains("no binary found") {
        return "not_installed".into();
    }
    "unknown".into()
}

/// The orchestrator's trackAnalytics calls, at the op funnel: what an op did, never a name,
/// path or message. service.start {service, version}, service.start_failed {service, code}, service.stop
/// {service}, site.create {kind, source?}, site.delete {files, databases}, share.start/stop
/// {provider}, import.<tool> {sites, databases, ok}, mcp.call {tool} (`mcp`: an AI client made the call).
pub fn track_op(op: &str, params: &Value, res: &Result<Value, crate::api::ops::OpError>, mcp: bool) {
    for (name, props) in op_events(op, params, res, mcp) {
        track(&name, props);
    }
}

/// The feature events one finished op stands for (track_op without the send gate).
pub(crate) fn op_events(op: &str, params: &Value, res: &Result<Value, crate::api::ops::OpError>, mcp: bool) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut track = |name: &str, props: Value| out.push((name.to_string(), props));
    if crate::api::mcp_tools::TOOLS.iter().any(|t| t.name == op) {
        // The window and the CLI run a few of these ops too: counted as mcp.call, the window's own
        // `db_connections` reads were the most common "AI call" by far.
        if mcp {
            track("mcp.call", json!({ "tool": op }));
        }
        return out;
    }
    let s = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let source = || Value::Object(site_create_source_props(params.get("meta").unwrap_or(params)));
    let create = |kind: &str| {
        let mut p = source();
        p["kind"] = json!(kind);
        p
    };
    let result = match res {
        Ok(r) => r,
        Err(e) => {
            // Refused because another web server is selected: nothing was started.
            if op == "services.start" && !e.message.contains("is the selected web server") {
                track("service.start_failed", start_failed_props(&s("id"), &e.message));
            }
            return out;
        }
    };
    match op {
        // envkitd answers a start that didn't come up with the failed status, not an error (the
        // window turns it into one): that is a failed start, with the code of its reason.
        // Counted as service.start, a machine whose services never come up would show only
        // successful starts.
        "services.start" if result["state"] == "failed" => {
            track("service.start_failed", start_failed_props(&s("id"), result["reason"].as_str().unwrap_or_default()));
        }
        "services.start" => {
            let version = result.get("version").cloned().filter(|v| v.is_string());
            track("service.start", json!({ "service": s("id"), "version": version }));
        }
        // Start all (the Dashboard button, onboarding): each service that failed.
        "services.startAll" => {
            for st in result.as_array().into_iter().flatten().filter(|st| st["state"] == "failed") {
                track("service.start_failed", start_failed_props(st["id"].as_str().unwrap_or_default(), st["reason"].as_str().unwrap_or_default()));
            }
        }
        "services.stop" => track("service.stop", json!({ "service": s("id") })),
        "sites.create" | "sites.add" => track("site.create", create(if op == "sites.add" { "linked" } else { "empty" })),
        "sites.createLaravel" => track("site.create", create("laravel")),
        "sites.createWordPress" => track("site.create", create("wordpress")),
        // Laravel for Rust / for Go: a new project is a site like any other, and
        // site.create is one of the backend's activation events.
        "sites.createLaravelRust" => track("site.create", create("laravel-rust")),
        "sites.createLaravelGo" => track("site.create", create("laravel-go")),
        "sites.createNode" => {
            let mut p = create("node");
            p["framework"] = json!(s("framework"));
            track("site.create", p);
        }
        "sites.createCodeIgniter" => track("site.create", json!({ "kind": "codeigniter" })),
        "sites.createBedrock" => track("site.create", json!({ "kind": "bedrock" })),
        "sites.createHyde" => track("site.create", json!({ "kind": "hyde" })),
        "sites.createFlarum" => track("site.create", json!({ "kind": "flarum" })),
        "sites.createPhpbb" => track("site.create", json!({ "kind": "phpbb" })),
        "sites.createProxy" => track("site.create", json!({ "kind": "proxy" })),
        "sites.clone" => track("site.create", json!({ "kind": "duplicate", "from": result.get("searchReplace").map(|v| if v.is_null() { "generic" } else { "wordpress" }).unwrap_or("generic"), "skipUploads": params.get("skipUploads").and_then(Value::as_bool).unwrap_or(false) })),
        "sites.cloneGit" => track("site.create", create("git")),
        "sites.createWorktree" => track("site.create", json!({ "kind": "worktree", "database": params.get("ownDatabase").cloned().unwrap_or(json!("shared")) })),
        "blueprints.createSite" => track("site.create", json!({ "kind": "blueprint" })),
        "sites.remove" => track("site.delete", json!({})),
        "sites.delete" => track("site.delete", json!({ "files": params.get("deleteFiles").and_then(Value::as_bool).unwrap_or(false), "databases": result.get("droppedDatabases").and_then(Value::as_array).map_or(0, Vec::len) })),
        "share.start" => track("share.start", json!({ "provider": "envkit" })),
        "share.stop" => track("share.stop", json!({ "provider": "envkit" })),
        "sites.migrateLaragon" | "sites.migrateHerd" | "sites.migrateXampp" | "sites.migrateWamp" => {
            let tool = op.trim_start_matches("sites.migrate").to_lowercase();
            let count = |k: &str| result.get(k).and_then(|v| v.as_array().map(Vec::len).or_else(|| v.as_u64().map(|n| n as usize))).unwrap_or(0);
            track(&format!("import.{tool}"), json!({ "sites": count("imported").max(count("added")), "databases": count("databases"), "ok": true }));
        }
        _ => {}
    }
    out
}

// ── renderer events (shared/analytics-events.ts) ─────────────────────────────

const ONBOARDING_STEPS: &[&str] = &["goal", "install", "site", "import", "laragon", "herd", "xampp", "wamp", "success"];
const ONBOARDING_PATHS: &[&str] = &["laragon", "herd", "xampp", "wamp", "fresh", "backup"];
// `project`: "I have a project on this computer".
const ONBOARDING_GOALS: &[&str] = &["laravel", "wordpress", "node", "python", "rust", "go", "bun", "deno", "mysql", "postgres", "redis", "tools", "project"];
const ONBOARDING_SKIP_STEPS: &[&str] = &["goal", "install"];
const SITE_CREATE_SOURCES: &[&str] = &["onboarding"];
const SITE_CREATE_FAIL_REASONS: &[&str] = &[
    "runtime", "port", "cert", "webserver", "network", "unknown",
    // The renderer's firstSiteFailCode; plus `os_error_<n>`, digits only.
    "exists", "permission", "composer", "git", "npm", "php", "database", "wordpress", "download", "hosts", "exit", "name", "missing",
];

fn site_create_fail_reason(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    let os = s.strip_prefix("os_error_").is_some_and(|n| (1..=6).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()));
    (SITE_CREATE_FAIL_REASONS.contains(&s) || os).then(|| s.to_string())
}
pub const PAGE_ROUTES: &[&str] = &["/", "/sites", "/sites/:name", "/services", "/services/:id", "/databases", "/logs", "/mailpit", "/tools", "/cron", "/monitor", "/dumps", "/ai", "/settings", "/servers"];
const SITE_KINDS: &[&str] = &["laravel", "wordpress", "generic", "nextjs", "nuxtjs", "vite", "angular", "node", "proxy"];
const SETTINGS_CHANGE_KEYS: &[&str] = &[
    "proxy_url", "ca_cert_path", "run_as_user", "startup", "preferred_editor", "editor_overrides", "browser", "cmder_alias", "github_token", "hardware_acceleration", "free_hidden_window", "reduce_effects", "lan_access", "vibrancy", "tray_icon", "sleep_suggest_days", "dns_resolver", "default_site", "services", "tld", "ports", "projects_dir", "project_roots", "data_dir", "serve_mode",
];
const TRUSTPILOT_SOURCES: &[&str] = &["topbar", "settings", "feedback"];
const SUPPORT_PROMPT_SOURCES: &[&str] = &["feedback", "recurring"];
/// The one-time "Star EnvKit on GitHub" card: what showed it, and how a click starred
/// (shared/analytics-events.ts STAR_PROMPT_SOURCES / STAR_PROMPT_METHODS).
pub const STAR_PROMPT_SOURCES: &[&str] = &["rating", "milestone"];
pub const STAR_PROMPT_METHODS: &[&str] = &["gh", "browser"];
/// The Dashboard's "make your first site" prompt: which of its two showings (lib/first-site-nudge.ts).
pub const FIRST_SITE_NUDGE_STAGES: &[&str] = &["day1", "day3"];
const MAX_STACKS: i64 = 32;

fn one_of<'a>(list: &[&str], v: Option<&'a Value>) -> Option<&'a str> {
    v.and_then(Value::as_str).filter(|s| list.contains(s))
}

/// VERSION_RE `^\d{1,4}\.\d{1,4}\.\d{1,6}(?:-[0-9A-Za-z.]{1,24})?$`.
fn is_version(v: Option<&Value>) -> bool {
    let Some(s) = v.and_then(Value::as_str) else { return false };
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (s, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    let digits = |p: &str, max: usize| !p.is_empty() && p.len() <= max && p.bytes().all(|b| b.is_ascii_digit());
    parts.len() == 3 && digits(parts[0], 4) && digits(parts[1], 4) && digits(parts[2], 6) && pre.is_none_or(|p| (1..=24).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
}

/// siteCreateSourceProps.
pub fn site_create_source_props(meta: &Value) -> Map<String, Value> {
    let mut m = Map::new();
    if let Some(s) = one_of(SITE_CREATE_SOURCES, meta.get("source")) {
        m.insert("source".into(), json!(s));
    }
    m
}

/// sanitizeRendererEvent: the clean props of an allow-listed renderer event, or None.
pub fn sanitize_renderer_event(name: &str, props: &Value) -> Option<Value> {
    let p = if props.is_object() { props.clone() } else { json!({}) };
    let g = |k: &str| p.get(k);
    let step = |list: &[&str]| one_of(list, g("step")).map(|s| json!({ "step": s }));
    let support = || one_of(SUPPORT_PROMPT_SOURCES, g("from")).map(|s| json!({ "from": s }));
    let update = || (is_version(g("from")) && is_version(g("to")) && g("required").is_some_and(Value::is_boolean)).then(|| json!({ "from": g("from"), "to": g("to"), "required": g("required") }));
    match name {
        "onboarding.step" | "onboarding.dismiss" => step(ONBOARDING_STEPS),
        "onboarding.skip" => step(ONBOARDING_SKIP_STEPS),
        "onboarding.done" => {
            let path = one_of(ONBOARDING_PATHS, g("path"))?;
            let stacks = g("stacks").and_then(Value::as_i64).filter(|n| (0..=MAX_STACKS).contains(n) && g("stacks").is_some_and(|v| v.is_i64() || v.is_u64()))?;
            Some(json!({ "path": path, "stacks": stacks }))
        }
        "onboarding.goal" => one_of(ONBOARDING_GOALS, g("goal")).map(|s| json!({ "goal": s })),
        "site.open" => {
            let kind = one_of(SITE_KINDS, g("kind"))?;
            let https = g("https").and_then(Value::as_bool)?;
            Some(json!({ "kind": kind, "https": https }))
        }
        "site.create_failed" => {
            let reason = site_create_fail_reason(g("reason"))?;
            let mut m = Map::new();
            m.insert("reason".into(), json!(reason));
            m.extend(site_create_source_props(&p));
            Some(Value::Object(m))
        }
        "debug.open" | "share.nudge_shown" | "share.nudge_clicked" | "share.nudge_dismissed" => Some(json!({})),
        "page.view" => one_of(PAGE_ROUTES, g("route")).map(|r| json!({ "route": r })),
        "star_prompt.shown" | "star_prompt.dismissed" => one_of(STAR_PROMPT_SOURCES, g("source")).map(|s| json!({ "source": s })),
        "star_prompt.clicked" => {
            let source = one_of(STAR_PROMPT_SOURCES, g("source"))?;
            let method = one_of(STAR_PROMPT_METHODS, g("method"))?;
            Some(json!({ "source": source, "method": method }))
        }
        "feedback.trustpilot_click" => one_of(TRUSTPILOT_SOURCES, g("from")).map(|s| json!({ "from": s })),
        "update.prompt" | "update.install_click" => update(),
        "settings.change" => one_of(SETTINGS_CHANGE_KEYS, g("key")).or_else(|| one_of(crate::extensions::active()?.setting_keys, g("key"))).map(|k| json!({ "key": k })),
        "support.prompt_shown" | "support.prompt_dismissed" | "support.click" => support(),
        "first_site.nudge_shown" | "first_site.nudge_clicked" | "first_site.nudge_dismissed" => one_of(FIRST_SITE_NUDGE_STAGES, g("stage")).map(|s| json!({ "stage": s })),
        _ => crate::extensions::active().and_then(|x| (x.event)(name, &p)),
    }
}

/// trackRendererEvent: only allow-listed events with on-list values; page.view once per route
/// per session. Silently dropped otherwise.
pub fn track_renderer(name: &str, props: &Value) {
    if !telemetry_enabled() {
        return;
    }
    let Some(clean) = sanitize_renderer_event(name, props) else { return };
    if name == "page.view" {
        let route = clean["route"].as_str().unwrap_or_default().to_string();
        if !client().guard().viewed_routes.insert(route) {
            return;
        }
    }
    push_event(name, clean, now_secs());
}

/// normalizeUiLanguage: `en`, `ar`, `pt-BR`; at most 8 characters.
pub fn normalize_ui_language(code: &Value) -> Option<String> {
    let t = code.as_str()?.trim();
    let (lang, region) = match t.split_once('-') {
        Some((l, r)) => (l, Some(r)),
        None => (t, None),
    };
    let ok = (2..=3).contains(&lang.len()) && lang.bytes().all(|b| b.is_ascii_lowercase()) && region.is_none_or(|r| (2..=4).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_alphanumeric()));
    (ok && t.len() <= 8).then(|| t.to_string())
}

/// setUiLanguage: sent at register, and on a change with the next heartbeat.
pub fn set_ui_language(code: &Value) {
    if let Some(l) = normalize_ui_language(code) {
        client().guard().ui_language = Some(l);
    }
}

// ── CLI usage queue (shared/cli-usage.ts) ────────────────────────────────────

pub const CLI_USAGE_FILE: &str = "analytics-cli.queue";
const CLI_COMMANDS: &[&str] = &["php", "composer", "artisan", "init", "sites", "sites-link", "sites-remove", "sites-new", "apply", "start", "stop", "status", "catalog-refresh", "install", "activate", "update", "uninstall", "services", "doctor", "boost", "task", "logs"];
const MAX_QUEUE_BYTES: u64 = 32 * 1024;
const MAX_DRAINED_RUNS: usize = 200;

/// queueCliRun: one line per CLI run of a known top-level command; ENVKIT_NO_TELEMETRY and the
/// Settings switch (read from config.toml: this is another process) are honoured here because
/// the CLI never talks to the backend itself.
pub fn queue_cli_run(data: &Path, command: &str) {
    if !env_is("ENVKIT_NO_TELEMETRY", "1") {
        append_cli_run(data, command);
    }
}

fn append_cli_run(data: &Path, command: &str) {
    if !CLI_COMMANDS.contains(&command) || !setting_on_in_file(data) {
        return;
    }
    let file = data.join(CLI_USAGE_FILE);
    if std::fs::metadata(&file).is_ok_and(|m| m.len() >= MAX_QUEUE_BYTES) {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        use std::io::Write;
        let _ = writeln!(f, "{} {command}", now_secs());
    }
}

/// parseCliRuns.
pub fn parse_cli_runs(text: &str) -> Vec<(u64, String)> {
    let mut runs: Vec<(u64, String)> = text
        .lines()
        .filter_map(|l| {
            let (at, cmd) = l.trim().split_once(' ')?;
            let ok_at = (9..=11).contains(&at.len()) && at.bytes().all(|b| b.is_ascii_digit());
            let ok_cmd = (1..=32).contains(&cmd.len()) && cmd.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') && CLI_COMMANDS.contains(&cmd);
            (ok_at && ok_cmd).then(|| (at.parse().ok(), cmd.to_string())).and_then(|(a, c)| Some((a?, c)))
        })
        .collect();
    let over = runs.len().saturating_sub(MAX_DRAINED_RUNS);
    runs.drain(..over);
    runs
}

/// drainCliRuns: the queue is claimed by a rename first, so a CLI appending at the same moment
/// lands either before the claim or in a fresh queue.
pub fn drain_cli_runs(data: &Path) -> Vec<(u64, String)> {
    let file = data.join(CLI_USAGE_FILE);
    let claimed = data.join(format!("{CLI_USAGE_FILE}.{}.draining", std::process::id()));
    // A file written a moment ago can be held briefly on Windows (an antivirus scan): the rename
    // then fails with a sharing/permission error. A missing queue is the normal empty case.
    let mut tries = 0;
    loop {
        match std::fs::rename(&file, &claimed) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(_) if tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(_) => return Vec::new(),
        }
    }
    let runs = std::fs::read_to_string(&claimed).map(|t| parse_cli_runs(&t)).unwrap_or_default();
    let _ = std::fs::remove_file(&claimed);
    runs
}

/// The Settings switch went off: the CLI runs queued so far are never sent.
pub fn drop_cli_queue(data: &Path) {
    let _ = std::fs::remove_file(data.join(CLI_USAGE_FILE));
}

/// takeQueuedCliRuns: into the buffer as `cli.run` events.
pub fn take_queued_cli_runs(data: &Path) {
    let runs = drain_cli_runs(data);
    if runs.is_empty() {
        return;
    }
    let mut c = client().guard();
    for (at, command) in runs {
        c.buffer.push(json!({ "name": "cli.run", "props": { "command": command }, "at": at }));
    }
    let over = c.buffer.len().saturating_sub(MAX_BUFFER);
    c.buffer.drain(..over);
}

// ── system info + locale ─────────────────────────────────────────────────────

fn run_text(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = crate::base::process::std_command(program);
    cmd.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let out = cmd.output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

fn round1(gb: f64) -> Value {
    json!((gb * 10.0).round() / 10.0)
}

/// collectSys: os, osVersion, arch, cpu, gpu, ramGb (the same fields as Electron's).
pub fn collect_sys() -> Value {
    #[cfg(target_os = "linux")]
    let (os_version, cpu, gpu, ram) = {
        let os_version = std::fs::read_to_string("/proc/sys/kernel/version").map(|s| s.trim().to_string()).unwrap_or_default();
        let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let cpu = info.lines().find_map(|l| l.strip_prefix("model name").and_then(|r| r.split_once(':')).map(|(_, v)| v.trim().to_string())).unwrap_or_default();
        let mem = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let ram = mem.lines().find_map(|l| l.strip_prefix("MemTotal:")).and_then(|r| r.split_whitespace().next()?.parse::<f64>().ok()).map(|kb| kb / 1024.0 / 1024.0).unwrap_or(0.0);
        (os_version, cpu, String::new(), ram)
    };
    #[cfg(target_os = "macos")]
    let (os_version, cpu, gpu, ram) = (
        run_text("sw_vers", &["-productVersion"]).unwrap_or_default(),
        run_text("sysctl", &["-n", "machdep.cpu.brand_string"]).unwrap_or_default(),
        String::new(),
        run_text("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.parse::<f64>().ok()).map(|b| b / 1024f64.powi(3)).unwrap_or(0.0),
    );
    #[cfg(windows)]
    let (os_version, cpu, gpu, ram) = {
        // queryWmi, plus the processor name and memory os.cpus()/os.totalmem() give Node.
        let ps = "$g = (Get-CimInstance Win32_VideoController | Select-Object -ExpandProperty Name) -join ', '; $o = Get-CimInstance Win32_OperatingSystem; $c = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name; [pscustomobject]@{ gpu = $g; os = $o.Caption; cpu = $c; ram = $o.TotalVisibleMemorySize } | ConvertTo-Json -Compress";
        match run_text("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", ps]).and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
            Some(v) => {
                let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_string();
                let ram = v.get("ram").and_then(|r| r.as_f64().or_else(|| r.as_str()?.parse().ok())).map(|kb| kb / 1024.0 / 1024.0).unwrap_or(0.0);
                (s("os"), s("cpu"), s("gpu"), ram)
            }
            None => (String::new(), String::new(), String::new(), 0.0),
        }
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let (os_version, cpu, gpu, ram) = (String::new(), String::new(), String::new(), 0.0);
    let _ = run_text;
    let os_version = if os_version.is_empty() { format!("{} {}", proto::node_platform(), std::env::consts::OS) } else { os_version };
    let or_unknown = |s: String| if s.is_empty() { "unknown".to_string() } else { s };
    json!({ "os": proto::node_platform(), "osVersion": os_version, "arch": proto::node_arch(), "cpu": or_unknown(cpu), "gpu": or_unknown(gpu), "ramGb": round1(ram) })
}

/// deviceLocale (`app.getLocale()`): `en-US` from LC_ALL / LC_MESSAGES / LANG on unix, the
/// user's locale name on Windows; only when it fits the backend's 16-character field.
pub fn device_locale() -> Option<String> {
    let raw = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty() && v != "C" && v != "POSIX"));
    #[cfg(windows)]
    let raw = raw.or_else(|| run_text("powershell.exe", &["-NoProfile", "-NonInteractive", "-Command", "(Get-Culture).Name"]));
    #[cfg(target_os = "macos")]
    let raw = raw.or_else(|| run_text("defaults", &["read", "-g", "AppleLocale"]));
    let base = raw?.split(['.', '@']).next()?.replace('_', "-");
    (!base.is_empty() && base != "C" && base != "POSIX" && base.len() <= 16 && base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then_some(base)
}

// ── install source + legacy upgrade (install-source.ts, legacy-install.ts) ────

pub const INSTALL_SOURCE_FILE: &str = "install-source.txt";
const INSTALL_SOURCES: &[&str] = &["winget", "choco", "brew", "script-ps1", "script-sh", "nsis-interactive", "nsis-silent", "dmg", "appx", "unknown"];

/// parseInstallMarker: `<source>[,<campaign>]`, printable ASCII, a known source.
pub fn parse_install_marker(raw: &str) -> Option<(String, Option<String>)> {
    let line = raw.split(['\r', '\n']).next().unwrap_or_default().trim();
    if line.is_empty() || !line.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return None;
    }
    let (source, campaign) = match line.split_once(',') {
        Some((s, c)) => (s.trim(), c.trim()),
        None => (line, ""),
    };
    if !INSTALL_SOURCES.contains(&source) {
        return None;
    }
    let mut cs = campaign.bytes();
    let campaign_ok = !campaign.is_empty() && campaign.len() <= 64 && cs.next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) && cs.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    Some((source.to_string(), campaign_ok.then(|| campaign.to_string())))
}

fn install_marker_paths(data: &Path) -> Vec<std::path::PathBuf> {
    let mut paths = vec![data.join(INSTALL_SOURCE_FILE)];
    if cfg!(windows) {
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
            paths.push(dir.join(INSTALL_SOURCE_FILE));
        }
    }
    paths
}

/// readInstallSource: the marker, else `dmg` on macOS and `unknown` elsewhere.
pub fn read_install_source(data: &Path) -> (String, Option<String>) {
    install_marker_paths(data)
        .iter()
        .find_map(|f| std::fs::read(f).ok().and_then(|b| parse_install_marker(&String::from_utf8_lossy(&b))))
        .unwrap_or_else(|| ((if cfg!(target_os = "macos") { "dmg" } else { "unknown" }).to_string(), None))
}

fn clear_install_source_marker(data: &Path) {
    for f in install_marker_paths(data) {
        let _ = std::fs::remove_file(f);
    }
}

/// update-policy cmpVersion for the legacy cutoff: numeric x.y.z, a prerelease sorts first,
/// `beta.N` compared numerically.
fn cmp_version(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |v: &str| {
        let v = v.trim().trim_start_matches('v');
        let (core, pre) = v.split_once('-').map_or((v, None), |(c, p)| (c, Some(p.to_string())));
        (core.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>(), pre)
    };
    let (ca, pa) = split(a);
    let (cb, pb) = split(b);
    for i in 0..3 {
        let o = ca.get(i).unwrap_or(&0).cmp(cb.get(i).unwrap_or(&0));
        if o.is_ne() {
            return o;
        }
    }
    match (pa, pb) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(x), Some(y)) => {
            let (xs, ys): (Vec<&str>, Vec<&str>) = (x.split('.').collect(), y.split('.').collect());
            for i in 0..xs.len().max(ys.len()) {
                let o = match (xs.get(i), ys.get(i)) {
                    (Some(p), Some(q)) => match (p.parse::<u64>(), q.parse::<u64>()) {
                        (Ok(m), Ok(n)) => m.cmp(&n),
                        _ => p.cmp(q),
                    },
                    (None, Some(_)) => std::cmp::Ordering::Less,
                    (Some(_), None) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                };
                if o.is_ne() {
                    return o;
                }
            }
            std::cmp::Ordering::Equal
        }
    }
}

const FIRST_ANALYTICS_VERSION: &str = "0.33.0-beta.9";
/// Date.UTC(2026, 8, 2) in seconds.
const ANALYTICS_SHIPPED_AT: u64 = 1_788_307_200;

/// isLegacyUpgrade + legacyUpgradeField: EnvKit was here before analytics (the Version marker
/// is older than beta.9, or with no marker the data dir's files predate it).
pub fn legacy_upgrade(version_marker: Option<&str>, data: &Path) -> bool {
    if let Some(v) = version_marker.map(str::trim).filter(|v| !v.is_empty()) {
        return cmp_version(v, FIRST_ANALYTICS_VERSION).is_lt();
    }
    let oldest = ["config.toml", "sites.json"]
        .iter()
        .filter_map(|f| std::fs::metadata(data.join(f)).ok())
        .flat_map(|m| [m.created().ok(), m.modified().ok()])
        .flatten()
        .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs()))
        .min();
    oldest.is_some_and(|t| t < ANALYTICS_SHIPPED_AT)
}

// ── registration ─────────────────────────────────────────────────────────────

fn read_store(data: &Path) -> Map<String, Value> {
    crate::base::json_store::read(&identity_file(data))
}

/// Sets one key of analytics.json next to the identity (uiLanguageSent).
pub fn store_set(data: &Path, key: &str, value: Value) {
    let _ = crate::base::json_store::update(&identity_file(data), Some(0o600), |all| drop(all.insert(key.into(), value)));
}

pub fn ui_language_sent(data: &Path) -> Option<String> {
    read_store(data).get("uiLanguageSent").and_then(Value::as_str).map(str::to_string)
}

fn register_lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(()))
}

/// ensureRegistered: the stored identity, else challenge + proof-of-work + register. One
/// registration at a time; a caller that waited reads what the first one stored.
pub fn ensure_registered(data: &Path, base: &str) -> Option<(String, String)> {
    if user_opted_out() {
        return None;
    }
    if let Some(id) = proto::read_identity(&identity_file(data)) {
        return Some(id);
    }
    let _one = register_lock().guard();
    if let Some(id) = proto::read_identity(&identity_file(data)) {
        return Some(id);
    }
    let ch = proto::send(base, "POST", "/v1/register/challenge", &json!({}), None, 5);
    if !(200..300).contains(&ch.status) {
        tracing::warn!("analytics: challenge failed ({})", ch.status);
        return None;
    }
    let Some(challenge) = ch.json.get("challenge").and_then(Value::as_str).map(str::to_string) else {
        tracing::warn!("analytics: challenge response missing challenge");
        return None;
    };
    let difficulty = ch.json.get("difficulty").and_then(Value::as_u64).filter(|d| *d > 0).unwrap_or(16) as u32;
    let solution = proto::solve_challenge(&challenge, difficulty);
    // Read the pre-analytics markers before anything here writes state.
    let legacy = legacy_upgrade(state::read(data, "Version").as_deref(), data);
    let install_id = proto::random_uuid();
    let (source, campaign) = read_install_source(data);
    let lang = ui_language();
    let mut payload = json!({
        "hwid": state::hwid(data), "installId": install_id, "version": proto::app_version(), "sys": collect_sys(),
        "installSource": source, "installCampaign": campaign, "challenge": challenge, "solution": solution,
    });
    if let Some(l) = device_locale() {
        payload["locale"] = json!(l);
    }
    if let Some(l) = &lang {
        payload["uiLanguage"] = json!(l);
    }
    if legacy {
        payload["legacyUpgrade"] = json!(true);
    }
    let reg = proto::send(base, "POST", "/v1/register", &payload, None, 5);
    if !(200..300).contains(&reg.status) {
        tracing::warn!("analytics: register failed ({})", reg.status);
        return None;
    }
    let Some(secret) = reg.json.get("installSecret").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        tracing::warn!("analytics: register response missing installSecret");
        return None;
    };
    set_heartbeat_seconds(reg.json.get("heartbeatSeconds"));
    // One write, in Electron's order (analytics.ts ensureRegistered): the identity, the seen
    // announcements kept (always written, [] when none), the language just sent; keys a newer
    // build added stay after them.
    crate::base::json_store::update(&identity_file(data), Some(0o600), |all| {
        let old = std::mem::take(all);
        let seen: Vec<Value> = old.get("seenAnnouncements").and_then(Value::as_array).map(|a| a.iter().filter(|v| v.is_string()).cloned().collect()).unwrap_or_default();
        all.insert("installId".into(), json!(install_id));
        all.insert("secret".into(), json!(secret));
        all.insert("registeredAt".into(), json!(proto::iso_now()));
        all.insert("seenAnnouncements".into(), Value::Array(seen));
        if let Some(l) = &lang {
            all.insert("uiLanguageSent".into(), json!(l));
        }
        for (k, v) in old {
            if !["installId", "secret", "registeredAt", "seenAnnouncements", "uiLanguageSent"].contains(&k.as_str()) {
                all.insert(k, v);
            }
        }
    })
    .ok()?;
    clear_install_source_marker(data);
    tracing::info!("analytics: registered ({}…)", install_id.get(..8).unwrap_or_default());
    Some((install_id, secret.to_string()))
}

/// postEvents: true when the backend took them. With no identity the events go back to the
/// buffer; a 401 forgets the identity (the next call registers again) and puts them back too.
pub fn post_events(data: &Path, events: Vec<Value>) -> bool {
    if events.is_empty() {
        return true;
    }
    let base = stats_url();
    let Some((id, secret)) = ensure_registered(data, &base) else {
        restore_buffer(events);
        return false;
    };
    let body = json!({ "hwid": state::hwid(data), "sessionId": session_id(), "version": proto::app_version(), "events": events });
    let r = proto::send(&base, "POST", "/v1/events", &body, Some((&id, &secret)), 5);
    if r.status == 401 {
        crate::app::analytics::clear_identity(data);
        tracing::warn!("analytics: install auth rejected — will re-register");
        if let Some(evs) = body.get("events").and_then(Value::as_array) {
            restore_buffer(evs.clone());
        }
        return false;
    }
    (200..300).contains(&r.status)
}

/// One event now (error reports): `postEvents([event])`.
pub fn post_event(data: &Path, name: &str, props: Value) -> bool {
    post_events(data, vec![json!({ "name": name, "props": props, "at": now_secs() })])
}

/// flush: everything buffered, put back when the post fails.
pub fn flush(data: &Path) -> bool {
    if !telemetry_enabled() {
        return true;
    }
    let events = take_buffer();
    if events.is_empty() {
        return true;
    }
    let keep = events.clone();
    let ok = post_events(data, events);
    if !ok && proto::read_identity(&identity_file(data)).is_some() {
        // A failure that did not already put them back (no identity / 401 restore themselves).
        restore_buffer(keep);
    }
    ok
}

// ── launch, install / update ─────────────────────────────────────────────────

/// isFirstInstall: no Version and no InstalledAt marker.
pub fn is_first_install(prev_version: Option<&str>, installed_at: Option<&str>) -> bool {
    prev_version.is_none() && installed_at.is_none()
}

/// detectInstallOrUpdate (state keys unchanged from telemetry.ts).
pub fn detect_install_or_update(data: &Path) {
    let current = proto::app_version();
    let prev = state::read(data, "Version");
    let first = is_first_install(prev.as_deref(), state::read(data, "InstalledAt").as_deref());
    let hwid = state::hwid(data);
    let now = proto::iso_now();
    if first {
        state::write(data, "HWID", &hwid);
        state::write(data, "Version", &current);
        state::write(data, "InstalledAt", &now);
        let ok = post_event(data, "install", collect_sys());
        state::write(data, PENDING_KEY, if ok { "none" } else { "install" });
        if ok {
            tracing::info!("analytics: reported new install ({hwid})");
        }
        return;
    }
    if let Some(prev) = prev.as_deref().filter(|p| *p != current) {
        state::write(data, "Version", &current);
        state::write(data, "UpdatedAt", &now);
        let ok = post_event(data, "update", json!({ "from": prev, "to": current }));
        state::write(data, PENDING_KEY, &if ok { "none".to_string() } else { format!("update:{prev}") });
        if ok {
            tracing::info!("analytics: reported update {prev} → {current}");
        }
        return;
    }
    if prev.is_none() {
        state::write(data, "Version", &current);
    }
    match state::read(data, PENDING_KEY).as_deref() {
        Some("install") => {
            let ok = post_event(data, "install", collect_sys());
            state::write(data, PENDING_KEY, if ok { "none" } else { "install" });
        }
        Some(p) if p.starts_with("update:") => {
            let from = &p["update:".len()..];
            let ok = post_event(data, "update", json!({ "from": from, "to": current }));
            state::write(data, PENDING_KEY, &if ok { "none".to_string() } else { format!("update:{from}") });
        }
        _ => {}
    }
}

/// reportFailedUpdateAttempt: an in-app install that relaunched on the old version failed
/// (updates.rs UpdateAttempt). The marker is cleared either way; `update_failed` (from, to, a
/// fixed reason and, when the failure carried one, exit_code or code) goes with the next beat.
pub fn report_failed_update_attempt(data: &Path) {
    use crate::app::updates::{failed_update_attempt, NO_UPDATE_ATTEMPT, UPDATE_ATTEMPT_KEY};
    let Some(marker) = state::read(data, UPDATE_ATTEMPT_KEY).filter(|m| !m.is_empty() && m != NO_UPDATE_ATTEMPT) else { return };
    state::write(data, UPDATE_ATTEMPT_KEY, NO_UPDATE_ATTEMPT);
    if let Some(failed) = failed_update_attempt(Some(&marker), &proto::app_version()) {
        push_event("update_failed", failed, now_secs());
    }
}

/// The init sequence after registering: `launch` opens the session, then install/update, then a
/// failed update attempt (initAnalytics).
pub fn launch(data: &Path) {
    post_event(data, "launch", json!({}));
    detect_install_or_update(data);
    report_failed_update_attempt(data);
}

/// flushOnQuit: `exit` plus everything buffered, bounded to 1.5 s by the caller.
pub fn flush_on_quit(data: &Path) {
    if !telemetry_enabled() {
        return;
    }
    {
        let mut c = client().guard();
        if c.quitting {
            return;
        }
        c.quitting = true;
    }
    push_event("exit", json!({}), now_secs());
    flush(data);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_switch_defaults_on_and_only_false_turns_it_off() {
        let mut g = BTreeMap::new();
        assert!(setting_on(&g), "unset = on");
        g.insert(SETTING_KEY.to_string(), json!(true));
        assert!(setting_on(&g));
        g.insert(SETTING_KEY.to_string(), json!("false"));
        assert!(setting_on(&g), "only the boolean false is off");
        g.insert(SETTING_KEY.to_string(), json!(false));
        assert!(!setting_on(&g));
    }

    #[test]
    fn the_switch_is_read_from_config_toml() {
        assert!(setting_on_in_toml(""));
        assert!(setting_on_in_toml("[general]\ntld = \"test\"\n"));
        assert!(setting_on_in_toml("[general]\ntelemetry = true\n"));
        assert!(!setting_on_in_toml("[general]\ntelemetry = false\n"));
        assert!(setting_on_in_toml("telemetry = false\n"), "only [general] counts");
        assert!(setting_on_in_toml("[general\ntelemetry = false"), "an unreadable file is the default");
        let d = tempfile::tempdir().unwrap();
        assert!(setting_on_in_file(d.path()), "no config.toml");
        std::fs::write(d.path().join("config.toml"), "[general]\ntelemetry = false\n").unwrap();
        assert!(!setting_on_in_file(d.path()));
    }

    #[test]
    fn a_save_writes_only_false() {
        let norm = |v: Value| {
            let mut m = Map::new();
            m.insert(SETTING_KEY.into(), v);
            normalize_setting(&mut m).map(|_| m.get(SETTING_KEY).cloned())
        };
        assert_eq!(norm(json!(false)), Ok(Some(json!(false))));
        assert_eq!(norm(json!(true)), Ok(Some(Value::Null)), "back on removes the key");
        assert_eq!(norm(Value::Null), Ok(Some(Value::Null)));
        assert!(norm(json!("no")).is_err());
        assert!(norm(json!(0)).is_err());
        let mut untouched = Map::new();
        assert!(normalize_setting(&mut untouched).is_ok() && untouched.is_empty());
    }

    #[test]
    fn the_env_var_and_the_switch_beat_everything() {
        // (env_off, user_off, packaged, forced)
        assert!(gate(false, false, true, false), "a release build sends by default");
        assert!(gate(false, false, false, true), "a dev build only when forced");
        assert!(!gate(false, false, false, false));
        assert!(!gate(false, true, true, false), "the Settings switch turns a release build off");
        assert!(!gate(false, true, true, true), "and a forced one");
        assert!(!gate(true, false, true, true), "ENVKIT_NO_TELEMETRY still forces off");
        assert!(!gate(true, true, true, true));
    }

    #[test]
    fn the_cli_queues_nothing_with_the_switch_off() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("config.toml"), "[general]\ntelemetry = false\n").unwrap();
        queue_cli_run(d.path(), "status");
        assert!(!d.path().join(CLI_USAGE_FILE).exists());
        std::fs::write(d.path().join(CLI_USAGE_FILE), "1 status\n").unwrap();
        drop_cli_queue(d.path());
        assert!(!d.path().join(CLI_USAGE_FILE).exists());
    }

    #[test]
    fn renderer_events_follow_the_allow_list() {
        assert_eq!(sanitize_renderer_event("page.view", &json!({ "route": "/sites/:name", "x": 1 })), Some(json!({ "route": "/sites/:name" })));
        assert_eq!(sanitize_renderer_event("page.view", &json!({ "route": "/sites/acme" })), None);
        assert_eq!(sanitize_renderer_event("onboarding.done", &json!({ "path": "fresh", "stacks": 3 })), Some(json!({ "path": "fresh", "stacks": 3 })));
        assert_eq!(sanitize_renderer_event("onboarding.done", &json!({ "path": "fresh", "stacks": 33 })), None);
        assert_eq!(sanitize_renderer_event("onboarding.done", &json!({ "path": "fresh", "stacks": 1.5 })), None);
        assert_eq!(sanitize_renderer_event("site.create_failed", &json!({ "reason": "port", "source": "onboarding" })), Some(json!({ "reason": "port", "source": "onboarding" })));
        assert_eq!(sanitize_renderer_event("site.create_failed", &json!({ "reason": "port", "source": "sites" })), Some(json!({ "reason": "port" })));
        assert_eq!(sanitize_renderer_event("site.create_failed", &json!({ "reason": "os_error_32" })), Some(json!({ "reason": "os_error_32" })));
        assert_eq!(sanitize_renderer_event("site.create_failed", &json!({ "reason": "composer" })), Some(json!({ "reason": "composer" })));
        assert_eq!(sanitize_renderer_event("site.create_failed", &json!({ "reason": "os_error_C:/Users" })), None);
        assert_eq!(sanitize_renderer_event("update.prompt", &json!({ "from": "0.33.0-beta.70", "to": "0.34.0", "required": false })), Some(json!({ "from": "0.33.0-beta.70", "to": "0.34.0", "required": false })));
        assert_eq!(sanitize_renderer_event("update.prompt", &json!({ "from": "/etc/passwd", "to": "0.34.0", "required": false })), None);
        assert_eq!(sanitize_renderer_event("settings.change", &json!({ "key": "github_token", "value": "secret" })), Some(json!({ "key": "github_token" })));
        assert_eq!(sanitize_renderer_event("debug.open", &json!(null)), Some(json!({})));
        assert_eq!(sanitize_renderer_event("first_site.nudge_shown", &json!({ "stage": "day1", "site": "shop" })), Some(json!({ "stage": "day1" })));
        assert_eq!(sanitize_renderer_event("first_site.nudge_clicked", &json!({ "stage": "day3" })), Some(json!({ "stage": "day3" })));
        assert_eq!(sanitize_renderer_event("first_site.nudge_dismissed", &json!({ "stage": "day9" })), None);
        assert_eq!(sanitize_renderer_event("site.delete", &json!({})), None);
    }

    #[test]
    fn star_prompt_events_keep_only_source_and_method() {
        for name in ["star_prompt.shown", "star_prompt.dismissed"] {
            for source in STAR_PROMPT_SOURCES {
                assert_eq!(sanitize_renderer_event(name, &json!({ "source": source, "user": "octocat" })), Some(json!({ "source": source })), "{name}");
            }
            assert_eq!(sanitize_renderer_event(name, &json!({ "source": "popup" })), None);
            assert_eq!(sanitize_renderer_event(name, &json!({})), None);
        }
        assert_eq!(sanitize_renderer_event("star_prompt.clicked", &json!({ "source": "rating", "method": "gh", "token": "x" })), Some(json!({ "source": "rating", "method": "gh" })));
        assert_eq!(sanitize_renderer_event("star_prompt.clicked", &json!({ "source": "milestone", "method": "browser" })), Some(json!({ "source": "milestone", "method": "browser" })));
        assert_eq!(sanitize_renderer_event("star_prompt.clicked", &json!({ "source": "milestone" })), None);
        assert_eq!(sanitize_renderer_event("star_prompt.clicked", &json!({ "source": "milestone", "method": "curl" })), None);
        // The old post-rating star link is gone.
        assert_eq!(sanitize_renderer_event("feedback.star_click", &json!({})), None);
    }

    /// The supervisor's reasons on Windows, as codes with nothing of
    /// the message (paths, pids) in them.
    #[test]
    fn start_failure_codes() {
        let code = |m: &str| start_failure_code(m);
        assert_eq!(code("port 80 is in use by pid 4242 (C:\\Users\\me\\x\\nginx.exe)"), "port_in_use");
        assert_eq!(code("port 3306 answered, but it is held by pid(s) [12], not ours"), "port_in_use");
        assert_eq!(code("Port 80 is held by a leftover nginx (PID 77) from an earlier run of EnvKit. It is still running"), "port_leftover");
        assert_eq!(code(&crate::services::supervisor::elevated_leftover_reason(3306, 55144, std::path::Path::new(r"C:\d\services\mysql\bin\mysqld.exe"))), "port_leftover");
        assert_eq!(
            code("nginx exited while starting (exit code: 1): nginx: [alert] could not open error log file: CreateFile() \"C:\\Users\\Zo\u{fffd}\\data/logs/nginx-error.log\" failed (1113: No mapping for the Unicode character exists in the target multi-byte code page)"),
            "win_1113"
        );
        assert_eq!(code("nginx exited while starting (exit code: 1)"), "exit_1");
        assert_eq!(code("mariadb exited while starting (exit code: 0xc0000135)"), "vcredist");
        assert_eq!(code("php exited while starting (exit code: 0xc0000005)"), "exit_0xc0000005");
        assert_eq!(code("open log C:\\data\\logs\\nginx.log: Access is denied. (os error 5)"), "os_5");
        assert_eq!(code("nginx did not accept connections on port 80 within 30s"), "not_listening");
        assert_eq!(code("port 80 answers connections and its owner couldn't be checked (netstat)"), "port_unknown_owner");
        assert_eq!(code("something new"), "unknown");
        assert_eq!(start_failed_props("nginx", "port 80 is in use by pid 4"), json!({ "service": "nginx", "code": "port_in_use" }));
        assert_eq!(start_failed_props("../x", ""), json!({ "service": "other", "code": "unknown" }));
    }

    #[test]
    fn ui_language_and_versions() {
        for ok in ["en", "ar", "pt-BR", "zh-Hans", "fil"] {
            assert_eq!(normalize_ui_language(&json!(ok)).as_deref(), Some(ok));
        }
        for bad in ["EN", "e", "english", "pt-BRAZIL", "en_US", ""] {
            assert_eq!(normalize_ui_language(&json!(bad)), None, "{bad}");
        }
        assert!(is_version(Some(&json!("0.33.0-beta.70"))));
        assert!(!is_version(Some(&json!("0.33"))));
        assert!(valid_event_name("cli.run") && !valid_event_name("Bad") && !valid_event_name("a-b"));
    }

    #[test]
    fn cli_queue_round_trip() {
        let d = tempfile::tempdir().unwrap();
        append_cli_run(d.path(), "sites");
        append_cli_run(d.path(), "rm-rf");
        append_cli_run(d.path(), "logs");
        let runs = drain_cli_runs(d.path());
        assert_eq!(runs.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), vec!["sites", "logs"]);
        assert!(drain_cli_runs(d.path()).is_empty());
        assert_eq!(parse_cli_runs("123 sites\n1700000000 bogus\n1700000000 init\n"), vec![(1_700_000_000, "init".to_string())]);
    }

    #[test]
    fn install_marker_and_legacy() {
        assert_eq!(parse_install_marker("brew,launch-week\n"), Some(("brew".into(), Some("launch-week".into()))));
        assert_eq!(parse_install_marker("winget,BAD CAMPAIGN"), Some(("winget".into(), None)));
        assert_eq!(parse_install_marker("floppy"), None);
        let d = tempfile::tempdir().unwrap();
        assert!(legacy_upgrade(Some("0.33.0-beta.8"), d.path()));
        assert!(!legacy_upgrade(Some("0.33.0-beta.9"), d.path()));
        assert!(!legacy_upgrade(Some("0.33.0"), d.path()));
        assert!(!legacy_upgrade(None, d.path()));
        assert!(is_first_install(None, None) && !is_first_install(Some("1"), None));
    }

    // Activation counts a new device that made a site (backend CORE_FEATURES). Without a
    // site.create, a user whose first project is Laravel for Rust, say, would never count as
    // activated. Every op that makes a site must say so.
    #[test]
    fn every_site_creating_op_sends_site_create() {
        let ok = Ok(json!({}));
        let makes_site = |name: &str| name.starts_with("sites.create") || matches!(name, "sites.add" | "sites.clone" | "sites.cloneGit" | "blueprints.createSite");
        for def in crate::api::ops::OPS.iter().filter(|d| makes_site(d.name)) {
            let ev = op_events(def.name, &json!({}), &ok, false);
            assert!(ev.iter().any(|(n, _)| n == "site.create"), "{} sends no site.create: {ev:?}", def.name);
        }
        assert_eq!(op_events("sites.createLaravelGo", &json!({ "name": "shop" }), &ok, false), vec![("site.create".to_string(), json!({ "kind": "laravel-go" }))]);
        assert_eq!(op_events("sites.createLaravelRust", &json!({ "meta": { "source": "onboarding" } }), &ok, false), vec![("site.create".to_string(), json!({ "source": "onboarding", "kind": "laravel-rust" }))]);
        // A failed create is not a site.
        let failed: Result<Value, crate::api::ops::OpError> = Err(crate::api::ops::OpError::new("failed", "Build failed"));
        assert!(op_events("sites.createLaravelGo", &json!({}), &failed, false).is_empty());
    }

    // The Databases page reads `db_connections` on its own; only an AI client's call is one.
    #[test]
    fn only_an_ai_clients_tool_call_is_an_mcp_call() {
        let ok = Ok(json!({}));
        assert_eq!(op_events("db_connections", &json!({}), &ok, true), vec![("mcp.call".to_string(), json!({ "tool": "db_connections" }))]);
        assert!(op_events("db_connections", &json!({}), &ok, false).is_empty());
    }

    #[test]
    fn buffer_is_capped_and_restored_in_front() {
        take_buffer();
        for i in 0..(MAX_BUFFER + 5) {
            push_event("x.y", json!({ "i": i }), 1);
        }
        let all = take_buffer();
        assert_eq!(all.len(), MAX_BUFFER);
        assert_eq!(all[0]["props"]["i"], json!(5));
        push_event("b.b", json!({}), 1);
        restore_buffer(vec![json!({ "name": "a.a" })]);
        assert_eq!(take_buffer().iter().map(|e| e["name"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>(), vec!["a.a", "b.b"]);
        push_event("big.one", json!({ "s": "x".repeat(5000) }), 1);
        assert_eq!(take_buffer()[0]["props"], json!({}));
    }
}
