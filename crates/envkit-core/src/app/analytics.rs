//! The window's other calls to the analytics backend (stats.envkit.net), next to Rate EnvKit
//! (feedback.rs):
//! - polls (Electron's main/polls.ts): the device list with the user's own vote, else the
//!   public list; a vote needs this install's identity.
//! - the support card (main/support.ts + shared/support.ts): the backend's `/public/support`,
//!   then the releases-repo file, validated strictly and cached in `<data>/support.json`; a
//!   changed config goes out as `support.changed`.
//! - announcements (main/analytics.ts): the heartbeat brings them; the unseen ones go out as
//!   `announcements.changed`, and a seen id is kept in analytics.json (`seenAnnouncements`).
//! - renderer error reports (main/logger.ts envkit:diagnostics:report): a line in the app log,
//!   and an `error` event through error_report.rs; the window shell's own errors the same way
//!   (`diagnostics.reportMain`).
//! - the renderer's usage events and UI language (envkit:analytics:track / setUiLanguage), which
//!   the heartbeat carries with the engine's own feature events (telemetry.rs).
//!
//! Network gate: nothing here reaches the network unless `telemetry::telemetry_enabled()` (a
//! packaged build, else ENVKIT_TELEMETRY_FORCE=1; ENVKIT_NO_TELEMETRY=1 or the Settings switch `general.telemetry = false` turns it off). With it off: polls answer `network` (the panel stays hidden), the
//! support card keeps its cached value (disabled on a fresh install), no heartbeat runs. The
//! backend is ENVKIT_STATS_URL; the support fallback file ENVKIT_SUPPORT_CONFIG_URL (the
//! releases repo by default), so tests point both at a fake backend.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::base::broker_protocol as proto;
use crate::engine::Engine;
use crate::app::telemetry::{self, ensure_registered, identity_file, stats_url, telemetry_enabled};
use crate::api::ops::{Entitlement, OpDef, OpError};
use crate::services::supervisor::Event;
use crate::base::sync::Lock;

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub static OPS: &[OpDef] = &[
    op("polls.list", "The Polls panel: {ok, polls, canVote} (device list with your vote, else the public list) or {ok: false, reason: 'network' | 'telemetry_off' (switched off in Settings)}", false, &[]),
    op("polls.vote", "Vote on a poll (1 up, -1 down, 0 none): {ok, poll} or {ok: false, reason: telemetry_off | not_found | network}", true, &["id", "value:integer"]),
    op("polls.suggest", "Suggest a poll (the EnvKit team reviews it before anyone else sees it): {ok, suggestion} or {ok: false, reason: telemetry_off | invalid | too_many | network}", true, &["title", "body?"]),
    op("polls.suggestions", "This install's own poll suggestions with their review status: {ok, suggestions} or {ok: false, reason: telemetry_off | network}", false, &[]),
    op("support.get", "The Support EnvKit card: the last good config {enabled, url, goal, raised, currency} (a stale one is fetched again in the background; a change goes out as support.changed)", false, &[]),
    op("announcements.list", "The announcements the last heartbeat brought that are not marked seen", false, &[]),
    op("announcements.markSeen", "Hide an announcement for good (kept in analytics.json)", true, &["id"]),
    op("diagnostics.report", "A renderer error: written to the app log, and sent as an error event when sending is on", false, &["source?", "message?", "stack?", "componentStack?", "url?"]),
    op("diagnostics.reportMain", "An error of the window shell (console.error / uncaughtException in Electron's main): sent as an error event when sending is on, through the same filters", false, &["source?", "message?", "stack?"]),
    op("analytics.track", "A renderer usage event (envkit:analytics:track): only the allow-listed events and values are kept, buffered until the next heartbeat; page.view once per route", false, &["name", "props?"]),
    op("analytics.setUiLanguage", "The UI language the window uses: sent at register and with the next heartbeat after a change", false, &["code"]),
];

pub fn handles(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

fn failed(m: String) -> OpError {
    OpError::new("FAILED", m)
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, OpError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| failed(e.to_string()))
}

/// One of the ops above. Boxed by the caller (ops.rs).
pub async fn call(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    let data = engine.data.root().to_path_buf();
    match name {
        "polls.list" => blocking(move || list_polls(&data)).await,
        "polls.vote" => blocking(move || vote_poll(&data, params.get("id").unwrap_or(&Value::Null), params.get("value").unwrap_or(&Value::Null))).await,
        "polls.suggest" => {
            let (title, body) = (params.get("title").cloned().unwrap_or(Value::Null), params.get("body").cloned().unwrap_or(Value::Null));
            blocking(move || suggest_poll(&data, &title, &body)).await
        }
        "polls.suggestions" => blocking(move || own_suggestions(&data)).await,
        "support.get" => Ok(support_get(engine)),
        "announcements.list" => Ok(json!(announcements().guard().last.clone())),
        "announcements.markSeen" => {
            mark_seen(engine, params.get("id").and_then(Value::as_str).unwrap_or_default());
            Ok(Value::Null)
        }
        "diagnostics.report" => {
            report(engine, &params);
            Ok(Value::Null)
        }
        "diagnostics.reportMain" => {
            let s = |k: &str| params.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
            let report = crate::app::error_report::Report { source: s("source").unwrap_or_else(|| "console.error".into()), message: s("message").unwrap_or_default(), stack: s("stack"), ..Default::default() };
            let line = format!("[{}] [shell] [{}] {}\n", proto::iso_now(), report.source, report.message);
            append_log(engine, &line);
            let _ = crate::app::error_report::report_to(engine.data.root(), report);
            Ok(Value::Null)
        }
        "analytics.track" => {
            telemetry::track_renderer(params.get("name").and_then(Value::as_str).unwrap_or_default(), params.get("props").unwrap_or(&Value::Null));
            Ok(Value::Null)
        }
        "analytics.setUiLanguage" => {
            telemetry::set_ui_language(params.get("code").unwrap_or(&Value::Null));
            Ok(Value::Null)
        }
        _ => Err(OpError::new("UNKNOWN_OP", format!("unknown op {name}"))),
    }
}

/// The identity and whether the device endpoints can be used (polls.ts canUseDevice).
fn device(data: &Path) -> Option<(String, String)> {
    if !telemetry_enabled() {
        return None;
    }
    proto::read_identity(&identity_file(data))
}

// ── polls ────────────────────────────────────────────────────────────────────

fn clamp_count(v: Option<&Value>) -> u64 {
    let n = v.and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).unwrap_or(0.0).floor();
    if n.is_finite() && n > 0.0 { n as u64 } else { 0 }
}

/// toPollItem: anything malformed is dropped, not shown half-broken.
pub fn to_poll_item(raw: &Value) -> Option<Value> {
    let r = raw.as_object()?;
    let id = match r.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let title = r.get("title").and_then(Value::as_str).map(str::trim).unwrap_or_default();
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let body = r.get("body").and_then(Value::as_str).filter(|b| !b.trim().is_empty());
    let vote = r.get("myVote").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).unwrap_or(0.0);
    Some(json!({
        "id": id,
        "title": title,
        "body": body,
        "createdAt": r.get("createdAt").and_then(Value::as_str).unwrap_or_default(),
        "up": clamp_count(r.get("up")),
        "down": clamp_count(r.get("down")),
        "myVote": if vote == 1.0 { 1 } else if vote == -1.0 { -1 } else { 0 },
    }))
}

fn to_poll_list(json: &Value) -> Option<Vec<Value>> {
    Some(json.get("polls")?.as_array()?.iter().filter_map(to_poll_item).collect())
}

/// listPolls. Off the network gate the panel has nothing to show: `telemetry_off` when the user
/// turned sending off in Settings (the window then drops the list it had), else `network`.
pub fn list_polls(data: &Path) -> Value {
    if !telemetry_enabled() {
        let reason = if telemetry::user_opted_out() { "telemetry_off" } else { "network" };
        return json!({ "ok": false, "reason": reason });
    }
    let base = stats_url();
    if let Some((id, secret)) = device(data) {
        let r = proto::send(&base, "GET", "/v1/polls", &Value::Null, Some((&id, &secret)), 5);
        if let Some(polls) = (200..300).contains(&r.status).then(|| to_poll_list(&r.json)).flatten() {
            return json!({ "ok": true, "polls": polls, "canVote": true });
        }
        // A rejected device call (401 after a reset, an older backend) still has the public list.
    }
    let r = proto::send(&base, "GET", "/public/polls", &Value::Null, None, 5);
    match (200..300).contains(&r.status).then(|| to_poll_list(&r.json)).flatten() {
        Some(polls) => json!({ "ok": true, "polls": polls, "canVote": true }),
        None => json!({ "ok": false, "reason": "network" }),
    }
}

/// encodeURIComponent.
fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// votePoll.
pub fn vote_poll(data: &Path, id: &Value, value: &Value) -> Value {
    if !telemetry_enabled() {
        return json!({ "ok": false, "reason": "telemetry_off" });
    }
    let poll_id = match id {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let v = value.as_f64().or_else(|| value.as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(f64::NAN);
    if poll_id.is_empty() || !(v == 1.0 || v == -1.0 || v == 0.0) {
        return json!({ "ok": false, "reason": "network" });
    }
    // Sending is on but the install hasn't registered yet: a passing failure.
    let Some((iid, secret)) = device(data) else { return json!({ "ok": false, "reason": "network" }) };
    let r = proto::send(&stats_url(), "POST", &format!("/v1/polls/{}/vote", encode_component(&poll_id)), &json!({ "value": v as i64 }), Some((&iid, &secret)), 5);
    if r.status == 404 {
        return json!({ "ok": false, "reason": "not_found" });
    }
    if !(200..300).contains(&r.status) {
        return json!({ "ok": false, "reason": "network" });
    }
    match r.json.get("poll").and_then(to_poll_item) {
        Some(poll) => json!({ "ok": true, "poll": poll }),
        None => json!({ "ok": false, "reason": "network" }),
    }
}

/// The limits of the statistics server; checked here too so a bad
/// entry never leaves the machine.
pub const SUGGEST_TITLE_MIN: usize = 5;
pub const SUGGEST_TITLE_MAX: usize = 200;
pub const SUGGEST_BODY_MAX: usize = 1000;

/// A title on one line with single spaces; control characters dropped.
pub fn clean_suggest_title(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Details keep their line breaks (CRLF/CR → LF); other control characters become spaces.
pub fn clean_suggest_body(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n").chars().map(|c| if c != '\n' && c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

/// One suggestion as the panel shows it; anything malformed is dropped.
pub fn to_suggestion_item(raw: &Value) -> Option<Value> {
    let r = raw.as_object()?;
    let id = r.get("id").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    let title = r.get("title").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())?;
    let status = match r.get("status").and_then(Value::as_str) {
        Some("approved") => "approved",
        Some("rejected") => "rejected",
        Some("done") => "done",
        _ => "pending",
    };
    Some(json!({
        "id": id,
        "title": title,
        "body": r.get("body").and_then(Value::as_str).filter(|b| !b.trim().is_empty()),
        "status": status,
        "createdAt": r.get("createdAt").and_then(Value::as_str).unwrap_or_default(),
    }))
}

/// Send a poll suggestion for review. Needs this install's identity (sending on, registered).
pub fn suggest_poll(data: &Path, title: &Value, body: &Value) -> Value {
    if !telemetry_enabled() {
        return json!({ "ok": false, "reason": "telemetry_off" });
    }
    let title = clean_suggest_title(title.as_str().unwrap_or_default());
    let body = clean_suggest_body(body.as_str().unwrap_or_default());
    let n = title.chars().count();
    if !(SUGGEST_TITLE_MIN..=SUGGEST_TITLE_MAX).contains(&n) || body.chars().count() > SUGGEST_BODY_MAX {
        return json!({ "ok": false, "reason": "invalid" });
    }
    let Some((iid, secret)) = device(data) else { return json!({ "ok": false, "reason": "network" }) };
    let payload = json!({ "title": title, "body": if body.is_empty() { Value::Null } else { json!(body) } });
    let r = proto::send(&stats_url(), "POST", "/v1/polls/suggestions", &payload, Some((&iid, &secret)), 8);
    match r.status {
        429 => return json!({ "ok": false, "reason": "too_many" }),
        400 => return json!({ "ok": false, "reason": "invalid" }),
        s if !(200..300).contains(&s) => return json!({ "ok": false, "reason": "network" }),
        _ => {}
    }
    match r.json.get("suggestion").and_then(to_suggestion_item) {
        Some(suggestion) => json!({ "ok": true, "suggestion": suggestion }),
        None => json!({ "ok": false, "reason": "network" }),
    }
}

/// This install's suggestions, newest first.
pub fn own_suggestions(data: &Path) -> Value {
    if !telemetry_enabled() {
        return json!({ "ok": false, "reason": "telemetry_off" });
    }
    let Some((iid, secret)) = device(data) else { return json!({ "ok": true, "suggestions": [] }) };
    // `statuses=done`: this app shows "Already in EnvKit"; the backend sends older apps 'pending' instead.
    let r = proto::send(&stats_url(), "GET", "/v1/polls/suggestions?statuses=done", &Value::Null, Some((&iid, &secret)), 5);
    let list = (200..300).contains(&r.status).then(|| r.json.get("suggestions").and_then(Value::as_array).map(|a| a.iter().filter_map(to_suggestion_item).collect::<Vec<_>>())).flatten();
    match list {
        Some(suggestions) => json!({ "ok": true, "suggestions": suggestions }),
        None => json!({ "ok": false, "reason": "network" }),
    }
}

// ── support card ─────────────────────────────────────────────────────────────

const SUPPORT_CONFIG_URL: &str = "https://raw.githubusercontent.com/Env-Kit/envkit-releases/main/support.json";
/// `/public/support`'s max-age: a sooner fetch gets the same answer.
const SUPPORT_STALE: Duration = Duration::from_secs(5 * 60);
const SUPPORT_REFRESH: Duration = Duration::from_secs(30 * 60);

pub fn disabled_support() -> Value {
    json!({ "enabled": false, "url": "", "goal": 0, "raised": 0, "currency": "USD" })
}

const DONATION_HOSTS: &[&str] = &["ko-fi.com", "buymeacoffee.com", "patreon.com", "polar.sh", "opencollective.com", "liberapay.com", "paypal.com", "paypal.me", "payoneer.com", "lemonsqueezy.com"];
const DONATION_SUBDOMAIN_HOSTS: &[&str] = &["lemonsqueezy.com"];

/// isAllowedSupportUrl: https, no credentials or explicit port, an allow-listed donation host;
/// on github.com only Sponsors pages and the Env-Kit org.
pub fn is_allowed_support_url(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("https://").or_else(|| raw.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &raw[8..])) else { return false };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.is_empty() || authority.contains('@') || authority.contains(':') || authority.contains(char::is_whitespace) {
        return false;
    }
    let host = authority.to_lowercase();
    if host == "github.com" {
        let path = tail.split(['?', '#']).next().unwrap_or_default().to_lowercase();
        if path.starts_with("/sponsors/") && path.len() > "/sponsors/".len() {
            return true;
        }
        return path == "/env-kit" || path.starts_with("/env-kit/");
    }
    let bare = host.strip_prefix("www.").unwrap_or(&host);
    DONATION_HOSTS.contains(&bare) || DONATION_SUBDOMAIN_HOSTS.iter().any(|d| host.ends_with(&format!(".{d}")))
}

/// validateSupportConfig: anything malformed turns the card off.
pub fn validate_support(input: &Value) -> Value {
    let Some(o) = input.as_object() else { return disabled_support() };
    if o.get("enabled") != Some(&Value::Bool(true)) {
        return disabled_support();
    }
    let Some(url) = o.get("url").and_then(Value::as_str).filter(|u| is_allowed_support_url(u)) else { return disabled_support() };
    let amount = |k: &str| o.get(k).and_then(Value::as_f64).filter(|v| v.is_finite() && *v >= 0.0);
    let (Some(goal), Some(raised)) = (amount("goal"), amount("raised")) else { return disabled_support() };
    let currency = match o.get("currency") {
        None => "USD".to_string(),
        Some(Value::String(c)) if c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()) => c.clone(),
        _ => return disabled_support(),
    };
    let raised = if goal > 0.0 { raised.min(goal) } else { raised };
    let num = |v: f64| if v.fract() == 0.0 && v.abs() < 9e15 { json!(v as i64) } else { json!(v) };
    let mut out = json!({ "enabled": true, "url": url, "goal": num(goal), "raised": num(raised), "currency": currency });
    // Only "month" passes (the backend's SUPPORT_PERIOD=month); the UI says "this month" only then.
    if o.get("period").and_then(Value::as_str) == Some("month") {
        out["period"] = json!("month");
    }
    out
}

#[derive(Default)]
struct Support {
    current: Option<Value>,
    last_fetch: Option<Instant>,
    in_flight: bool,
}

fn support() -> &'static Mutex<Support> {
    static S: OnceLock<Mutex<Support>> = OnceLock::new();
    S.get_or_init(Mutex::default)
}

fn support_cache(data: &Path) -> std::path::PathBuf {
    data.join("support.json")
}

fn current_support(data: &Path) -> Value {
    let mut s = support().guard();
    s.current
        .get_or_insert_with(|| std::fs::read_to_string(support_cache(data)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).map(|v| validate_support(&v)).unwrap_or_else(disabled_support))
        .clone()
}

/// store(): the cache is written, then a changed config reaches the window.
fn store_support(engine: &Engine, config: Value) {
    let changed = {
        let mut s = support().guard();
        let changed = s.current.as_ref() != Some(&config);
        s.current = Some(config.clone());
        changed
    };
    let text = format!("{}\n", serde_json::to_string_pretty(&config).unwrap_or_default());
    if let Err(e) = crate::base::atomic::write_atomic(&support_cache(engine.data.root()), text.as_bytes()) {
        tracing::warn!("[support] could not write cache: {e}");
    }
    if changed {
        engine.emit(Event::SupportChanged(config));
    }
}

/// One GET: (status, body); status 0 = no answer.
fn fetch_text(url: &str) -> (u16, String) {
    let agent = crate::base::http_client::builder(url).timeout(Duration::from_secs(15)).build();
    match agent.get(url).set("Cache-Control", "no-cache").call() {
        Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
        Err(_) => (0, String::new()),
    }
}

/// fetchAndStore: the backend's live total, else the releases-repo file. A 200 is
/// authoritative (invalid JSON = disabled); a 404 from the file disables the card; anything
/// else keeps the last value.
fn fetch_support(engine: &Engine) {
    let from_body = |body: &str| validate_support(&serde_json::from_str::<Value>(body).unwrap_or(Value::Null));
    let (status, body) = fetch_text(&format!("{}/public/support", stats_url()));
    if (200..300).contains(&status) {
        return store_support(engine, from_body(&body));
    }
    let fallback = std::env::var("ENVKIT_SUPPORT_CONFIG_URL").ok().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| SUPPORT_CONFIG_URL.into());
    match fetch_text(fallback.trim()) {
        (404, _) => store_support(engine, disabled_support()),
        (s, body) if (200..300).contains(&s) => store_support(engine, from_body(&body)),
        (0, _) => tracing::warn!("[support] config fetch failed; keeping the last value"),
        (s, _) => tracing::warn!("[support] config fetch returned HTTP {s}; keeping the last value"),
    }
}

/// refreshSupportConfig in the background, once at a time.
fn refresh_support(engine: &Arc<Engine>) {
    {
        let mut s = support().guard();
        if s.in_flight {
            return;
        }
        s.in_flight = true;
        s.last_fetch = Some(Instant::now());
    }
    let engine = engine.clone();
    tokio::task::spawn_blocking(move || {
        fetch_support(&engine);
        support().guard().in_flight = false;
    });
}

/// envkit:support:get: the last good config; a stale one (never fetched, or over 5 minutes)
/// is fetched again in the background (refreshSupportIfStale). Electron also delays the first
/// fetch 20 s after launch; here the daemon's launch is not the window's, so the window's
/// first read fetches.
fn support_get(engine: &Arc<Engine>) -> Value {
    let config = current_support(engine.data.root());
    let stale = support().guard().last_fetch.is_none_or(|t| t.elapsed() >= SUPPORT_STALE);
    if telemetry_enabled() && stale {
        refresh_support(engine);
    }
    config
}

// ── announcements + heartbeat ────────────────────────────────────────────────

const DEFAULT_HEARTBEAT_SEC: u64 = 90;
const JITTER_SEC: u64 = 15;
const MAX_SEEN: usize = 200;
/// Electron's initAnalytics waits this long after launch before the first call.
const FIRST_BEAT: Duration = Duration::from_secs(10);
/// While the Settings switch is off, how often the background loop looks whether it went on.
const SWITCH_OFF_RECHECK: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Announcements {
    last: Vec<Value>,
}

fn announcements() -> &'static Mutex<Announcements> {
    static A: OnceLock<Mutex<Announcements>> = OnceLock::new();
    A.get_or_init(Mutex::default)
}

fn read_store(data: &Path) -> Map<String, Value> {
    crate::base::json_store::read(&identity_file(data))
}

fn read_seen(data: &Path) -> Vec<String> {
    read_store(data).get("seenAnnouncements").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// clearIdentity: a 401 forgets the identity but keeps the seen ids, so announcements don't
/// come back after the re-register.
pub fn clear_identity(data: &Path) {
    let file = identity_file(data);
    let kept = crate::base::json_store::update(&file, Some(0o600), |all| all.retain(|k, v| k == "seenAnnouncements" && v.as_array().is_some_and(|a| !a.is_empty())));
    if kept.is_ok_and(|all| all.is_empty()) {
        let _ = std::fs::remove_file(file);
    }
}

/// persistSeen: the last 200 ids, next to the identity when there is one.
fn persist_seen(data: &Path, ids: &[String]) {
    let capped = &ids[ids.len().saturating_sub(MAX_SEEN)..];
    // The install's identity is in the same file: one that can't be read is not written over.
    if let Err(e) = crate::base::json_store::update(&identity_file(data), Some(0o600), |all| drop(all.insert("seenAnnouncements".into(), json!(capped)))) {
        tracing::warn!("seen announcements not saved: {e}");
    }
}

/// markAnnouncementSeen.
fn mark_seen(engine: &Engine, id: &str) {
    if id.is_empty() {
        return;
    }
    let data = engine.data.root();
    let mut seen = read_seen(data);
    if seen.iter().any(|s| s == id) {
        return;
    }
    seen.push(id.to_string());
    persist_seen(data, &seen);
    let list = {
        let mut a = announcements().guard();
        a.last.retain(|x| x.get("id").and_then(Value::as_str) != Some(id));
        a.last.clone()
    };
    engine.emit(Event::Announcements(json!(list)));
}

/// postHeartbeat: carries the buffered events (and the CLI's queued runs) and the UI language
/// when it changed; the unseen announcements it brings go out to the window. A failed beat puts
/// the events back for the next one.
fn heartbeat(engine: &Engine) {
    if !telemetry_enabled() {
        return;
    }
    let data = engine.data.root();
    let base = stats_url();
    let Some((id, secret)) = ensure_registered(data, &base) else { return };
    let session = telemetry::session_id();
    telemetry::take_queued_cli_runs(data);
    let events = telemetry::take_buffer();
    let seen = read_seen(data);
    let language = telemetry::ui_language().filter(|l| Some(l) != telemetry::ui_language_sent(data).as_ref());
    let mut body = json!({ "hwid": crate::base::machine_state::hwid(data), "sessionId": session, "version": proto::app_version(), "events": events, "seenAnnouncements": seen });
    if let Some(l) = &language {
        body["uiLanguage"] = json!(l);
    }
    let r = proto::send(&base, "POST", "/v1/heartbeat", &body, Some((&id, &secret)), 5);
    let events = || body.get("events").and_then(Value::as_array).cloned().unwrap_or_default();
    if r.status == 401 {
        telemetry::restore_buffer(events());
        clear_identity(data);
        tracing::warn!("analytics: install auth rejected — will re-register");
        return;
    }
    if !(200..300).contains(&r.status) {
        telemetry::restore_buffer(events());
        return;
    }
    if let Some(l) = language {
        telemetry::store_set(data, "uiLanguageSent", json!(l));
    }
    telemetry::set_heartbeat_seconds(r.json.get("heartbeatSeconds"));
    let unseen: Vec<Value> = r.json.get("announcements").and_then(Value::as_array).into_iter().flatten().filter(|a| a.get("id").and_then(Value::as_str).is_some_and(|id| !seen.iter().any(|s| s == id))).cloned().collect();
    announcements().guard().last = unseen.clone();
    if !unseen.is_empty() {
        engine.emit(Event::Announcements(json!(unseen)));
    }
}

/// ± JITTER_SEC around `every`, at least 5 s (scheduleHeartbeat), from the clock.
fn next_beat(every: u64) -> Duration {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let jitter = u64::from(nanos) % (2 * JITTER_SEC + 1);
    Duration::from_secs((every + jitter).saturating_sub(JITTER_SEC).max(5))
}

/// initAnalytics, while sending is on: 10 s after launch register (retrying with a doubling
/// backoff up to 15 minutes), send `launch` and any install/update, then heartbeat every ~90 s
/// (or what the backend asks for); plus the 30-minute support refresh. Started once by envkitd.
pub fn spawn_background(engine: &Arc<Engine>) {
    // The build's own gate (ENVKIT_NO_TELEMETRY, a dev build): no loop at all. The Settings
    // switch can go on and off while the daemon runs, so the loop waits while it is off.
    if !telemetry::telemetry_possible() {
        return;
    }
    let weak = Arc::downgrade(engine);
    tokio::spawn(async move {
        tokio::time::sleep(FIRST_BEAT).await;
        let mut backoff = telemetry::FIRST_REGISTER_BACKOFF;
        loop {
            if !telemetry_enabled() {
                tokio::time::sleep(SWITCH_OFF_RECHECK).await;
                continue;
            }
            let Some(engine) = weak.upgrade() else { return };
            let data = engine.data.root().to_path_buf();
            drop(engine);
            let registered = tokio::task::spawn_blocking(move || ensure_registered(&data, &stats_url()).is_some()).await.unwrap_or(false);
            if registered {
                break;
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(telemetry::MAX_REGISTER_BACKOFF);
        }
        if let Some(engine) = weak.upgrade() {
            let data = engine.data.root().to_path_buf();
            let _ = tokio::task::spawn_blocking(move || telemetry::launch(&data)).await;
        }
        loop {
            if !telemetry_enabled() {
                tokio::time::sleep(SWITCH_OFF_RECHECK).await;
                continue;
            }
            let Some(engine) = weak.upgrade() else { break };
            let _ = tokio::task::spawn_blocking(move || heartbeat(&engine)).await;
            tokio::time::sleep(next_beat(telemetry::heartbeat_seconds().unwrap_or(DEFAULT_HEARTBEAT_SEC))).await;
        }
    });
    let weak = Arc::downgrade(engine);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SUPPORT_REFRESH).await;
            let Some(engine) = weak.upgrade() else { break };
            if telemetry_enabled() {
                refresh_support(&engine);
            }
        }
    });
}

/// flushOnQuit for the daemon's shutdown: `exit` and the buffer, at most 1.5 s.
pub async fn flush_on_quit(engine: &Arc<Engine>) {
    if !telemetry_enabled() {
        return;
    }
    let data = engine.data.root().to_path_buf();
    let _ = tokio::time::timeout(telemetry::EXIT_FLUSH, tokio::task::spawn_blocking(move || telemetry::flush_on_quit(&data))).await;
}

// ── renderer error reports ───────────────────────────────────────────────────

fn append_log(engine: &Engine, line: &str) {
    let log = engine.data.log_for("envkitd");
    if let Some(dir) = log.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
        use std::io::Write;
        let _ = f.write_all(line.as_bytes());
    }
}

/// envkit:diagnostics:report: `[<iso>] [renderer] [<source>] @ <url> <message>` (plus the stack
/// and component stack) in the app log, then reportErrorToWebhook with `renderer:<source>`.
fn report(engine: &Arc<Engine>, r: &Value) {
    let s = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let source = Some(s("source")).filter(|x| !x.is_empty()).unwrap_or_else(|| "renderer".into());
    let (message, stack, component, url) = (s("message"), s("stack"), s("componentStack"), s("url"));
    let at = &if url.is_empty() { String::new() } else { format!(" @ {url}") };
    let mut line = format!("[{}] [renderer] [{source}]{at} {message}", proto::iso_now());
    if !stack.is_empty() {
        line.push_str(&format!("\n{stack}"));
    }
    if !component.is_empty() {
        line.push_str(&format!("\nComponent stack:{component}"));
    }
    line.push('\n');
    append_log(engine, &line);
    let some = |v: String| Some(v).filter(|x| !x.is_empty());
    let report = crate::app::error_report::Report {
        source: format!("renderer:{}", some(s("source")).unwrap_or_else(|| "unknown".into())),
        message,
        stack: some(stack),
        component_stack: some(component),
        url: some(url),
    };
    let _ = crate::app::error_report::report_to(engine.data.root(), report);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without its identity this would be a new device for the statistics.
    #[cfg(windows)]
    #[test]
    fn unreadable_for_a_moment_identity_survives_a_seen_announcement() {
        let t = tempfile::tempdir().unwrap();
        let file = identity_file(t.path());
        std::fs::write(&file, "{\"installId\":\"mine\"}").unwrap();
        let held = crate::base::atomic::test_files::hold_for_a_moment(&file);
        persist_seen(t.path(), &["a1".into()]);
        held.join().unwrap();
        let after = read_store(t.path());
        assert_eq!((after["installId"].as_str(), after["seenAnnouncements"][0].as_str()), (Some("mine"), Some("a1")));
    }

    #[test]
    fn poll_items_are_checked() {
        assert_eq!(to_poll_item(&json!({ "id": 7, "title": " Linux? ", "body": "  ", "up": "3", "down": -2, "myVote": "-1" })), Some(json!({ "id": "7", "title": "Linux?", "body": null, "createdAt": "", "up": 3, "down": 0, "myVote": -1 })));
        assert_eq!(to_poll_item(&json!({ "id": "", "title": "x" })), None);
        assert_eq!(to_poll_item(&json!({ "id": "a", "title": "  " })), None);
        assert_eq!(to_poll_list(&json!({ "polls": [{ "id": "a", "title": "A", "body": "b" }, 3] })), Some(vec![json!({ "id": "a", "title": "A", "body": "b", "createdAt": "", "up": 0, "down": 0, "myVote": 0 })]));
        assert_eq!(to_poll_list(&json!({})), None);
        assert_eq!(encode_component("a b/é"), "a%20b%2F%C3%A9");
    }

    #[test]
    fn suggestions_are_cleaned_and_checked() {
        assert_eq!(clean_suggest_title("  Valkey\tas a\n service \u{7}"), "Valkey as a service");
        assert_eq!(clean_suggest_body(" one\r\ntwo\rthree\u{0}four "), "one\ntwo\nthree four");
        assert_eq!(
            to_suggestion_item(&json!({ "id": "s1", "title": " FTP ", "body": " ", "status": "approved", "createdAt": "2026-11-20T10:00:00.000Z" })),
            Some(json!({ "id": "s1", "title": "FTP", "body": null, "status": "approved", "createdAt": "2026-11-20T10:00:00.000Z" }))
        );
        assert_eq!(to_suggestion_item(&json!({ "id": "s2", "title": "x", "status": "weird" })).unwrap()["status"], "pending");
        assert_eq!(to_suggestion_item(&json!({ "id": "s4", "title": "PHP 8.6", "status": "done" })).unwrap()["status"], "done");
        assert_eq!(to_suggestion_item(&json!({ "id": "", "title": "x" })), None);
        assert_eq!(to_suggestion_item(&json!({ "id": "s3", "title": "  " })), None);
    }

    #[test]
    fn support_urls_follow_the_allow_list() {
        for ok in ["https://ko-fi.com/envkit", "https://www.ko-fi.com/x", "https://envkit.lemonsqueezy.com/buy", "https://github.com/sponsors/x", "https://github.com/Env-Kit", "https://github.com/env-kit/envkit"] {
            assert!(is_allowed_support_url(ok), "{ok}");
        }
        for bad in ["http://ko-fi.com/x", "https://ko-fi.com:8443/x", "https://u:p@ko-fi.com/x", "https://evil.com/x", "https://github.com/sponsors/", "https://github.com/other", "https://ko-fi.com.evil.com/", "ko-fi.com"] {
            assert!(!is_allowed_support_url(bad), "{bad}");
        }
    }

    #[test]
    fn support_config_is_validated_strictly() {
        assert_eq!(validate_support(&json!({ "enabled": true, "url": "https://ko-fi.com/envkit", "goal": 350, "raised": 400 })), json!({ "enabled": true, "url": "https://ko-fi.com/envkit", "goal": 350, "raised": 350, "currency": "USD" }));
        assert_eq!(validate_support(&json!({ "enabled": true, "url": "https://ko-fi.com/envkit", "goal": 0, "raised": 12.5, "currency": "EUR" }))["raised"], json!(12.5));
        assert_eq!(validate_support(&json!({ "enabled": true, "url": "https://ko-fi.com/envkit", "goal": 150, "raised": 20, "period": "month" }))["period"], json!("month"));
        assert!(validate_support(&json!({ "enabled": true, "url": "https://ko-fi.com/envkit", "goal": 150, "raised": 20, "period": "week" })).get("period").is_none());
        for bad in [json!(null), json!([]), json!({ "enabled": "yes" }), json!({ "enabled": true, "url": "https://evil.com", "goal": 1, "raised": 0 }), json!({ "enabled": true, "url": "https://ko-fi.com/x", "goal": -1, "raised": 0 }), json!({ "enabled": true, "url": "https://ko-fi.com/x", "goal": 1, "raised": 0, "currency": "usd" })] {
            assert_eq!(validate_support(&bad), disabled_support(), "{bad}");
        }
    }

    /// The identity, the seen ids and the language sent share one file and are written from
    /// different places: none of them may undo another.
    #[test]
    fn writers_of_the_analytics_file_keep_each_others_values() {
        let d = tempfile::tempdir().unwrap();
        proto::write_identity(&identity_file(d.path()), "i", "s").unwrap();
        for round in 0..40 {
            std::thread::scope(|s| {
                s.spawn(|| persist_seen(d.path(), &[format!("a{round}")]));
                s.spawn(|| crate::app::telemetry::store_set(d.path(), "uiLanguageSent", json!(format!("l{round}"))));
            });
            assert_eq!(proto::read_identity(&identity_file(d.path())), Some(("i".into(), "s".into())));
            assert_eq!((read_seen(d.path()), crate::app::telemetry::ui_language_sent(d.path())), (vec![format!("a{round}")], Some(format!("l{round}"))));
        }
    }

    #[test]
    fn a_401_keeps_the_seen_ids() {
        let d = tempfile::tempdir().unwrap();
        proto::write_identity(&identity_file(d.path()), "i", "s").unwrap();
        clear_identity(d.path());
        assert!(!identity_file(d.path()).exists());
        proto::write_identity(&identity_file(d.path()), "i", "s").unwrap();
        persist_seen(d.path(), &["a".into()]);
        assert_eq!(proto::read_identity(&identity_file(d.path())), Some(("i".into(), "s".into())));
        clear_identity(d.path());
        assert_eq!(proto::read_identity(&identity_file(d.path())), None);
        assert_eq!(read_seen(d.path()), vec!["a".to_string()]);
    }
}
