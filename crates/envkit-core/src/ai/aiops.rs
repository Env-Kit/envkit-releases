//! AI Ops ("bots", Electron's src/engine/ai-ops): a bot runs one capability against one site
//! through the same pipeline (sandbox → scan → agent → verify → report). This module is the run
//! manager (index.ts): it starts a bot, drives its capability in a background task, persists
//! every run under `<data>/ai-ops/runs/<id>.json`, pushes each change as an `aiops.run` event,
//! and resolves the sandbox afterwards (merge / discard). Settings live in
//! `<data>/ai-ops/settings.json`.
//!
//! Ported bots: Doctor and Packer. Detective (N+1 query crawl) is not ported: `aiops.start`
//! refuses it with a message that names it.

pub mod doctor;
pub mod packer;
pub mod parse;
pub mod runner;
pub mod sandbox;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};

use crate::settings::config::Site;
use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};
use crate::services::supervisor::Event;
use crate::base::sync::Lock;

const P: &[&str] = &[];
pub const OPS: &[OpDef] = &[
    OpDef { name: "aiops.agents", summary: "The coding agents (Claude Code, Codex, OpenCode) on this machine, with their models", mutates: false, entitlement: Entitlement::Free, params: P },
    OpDef { name: "aiops.settings", summary: "The AI settings: the agent AI features run on and a model per agent", mutates: false, entitlement: Entitlement::Free, params: P },
    OpDef { name: "aiops.setSettings", summary: "Change the AI settings ({agent?, models?}); returns them", mutates: true, entitlement: Entitlement::Free, params: &["patch:json"] },
    OpDef { name: "aiops.start", summary: "Start a bot (doctor, packer) on a site; returns the new run at once, updates follow as aiops.run events", mutates: true, entitlement: Entitlement::Free, params: &["bot", "site"] },
    OpDef { name: "aiops.cancel", summary: "Cancel a running bot run", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "aiops.runs", summary: "Every bot run, newest first", mutates: false, entitlement: Entitlement::Free, params: P },
    OpDef { name: "aiops.run", summary: "One bot run, or null", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "aiops.merge", summary: "Merge a run's verified sandbox branch into the branch the site is on, then remove the sandbox", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "aiops.discard", summary: "Throw a run's sandbox (worktree and branch) away", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "aiops.delete", summary: "Delete finished bot runs by id ({ids: [..]}); a running run or one whose sandbox wasn't merged or discarded yet is skipped with the reason. Answers {deleted: [ids], skipped: [{id, reason}]}", mutates: true, entitlement: Entitlement::Free, params: &["ids:json"] },
    OpDef { name: "aiops.openWorktree", summary: "Open a run's sandbox worktree in the site's editor", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "aiops.applyAction", summary: "Apply one of a run's offered fixes (start a service, test Packer's files in Docker)", mutates: true, entitlement: Entitlement::Free, params: &["id", "actionId"] },
];

// ── records ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunStep {
    pub id: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Finding {
    pub kind: String,
    pub target: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Evidence {
    pub ok: bool,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunAction {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub service: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub verb: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiffStat {
    pub files: u64,
    pub added: u64,
    pub removed: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    pub id: String,
    pub bot: String,
    pub site: String,
    pub hostname: String,
    pub pack: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub steps: Vec<RunStep>,
    #[serde(default)]
    pub findings: Vec<Finding>,
    #[serde(default)]
    pub evidence: Vec<Evidence>,
    #[serde(default)]
    pub actions: Vec<RunAction>,
    #[serde(default)]
    pub activity: Vec<Activity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_stat: Option<DiffStat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    /// Keys a newer EnvKit wrote that this one doesn't model.
    #[serde(flatten)]
    pub other: serde_json::Map<String, Value>,
}

pub fn bot_steps(bot: &str) -> &'static [&'static str] {
    match bot {
        "detective" => &["scan", "sandbox", "fix", "verify"],
        "doctor" => &["diagnose", "sandbox", "fix", "verify"],
        _ => &["plan", "sandbox", "generate", "verify"],
    }
}

fn bot_packs(bot: &str) -> &'static [&'static str] {
    match bot {
        "detective" => &["laravel", "wordpress"],
        _ => &["laravel", "wordpress", "node"],
    }
}

const MAX_ACTIVITY: usize = 300;
const MAX_RUNS_KEPT: usize = 100;

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// `YYYYMMDD-HHMMSS-<4 hex>` in local time (newRunId).
pub fn new_run_id() -> String {
    let mut rnd = [0u8; 2];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut rnd);
    format!("{}-{:02x}{:02x}", crate::sites::cron::local_stamp((now_ms() / 1000) as i64), rnd[0], rnd[1])
}

/// packForSite: laravel, wordpress, a Node framework → node; anything else none.
pub fn pack_for_framework(framework: &str) -> Option<&'static str> {
    match framework {
        "laravel" => Some("laravel"),
        "wordpress" => Some("wordpress"),
        "hyde" => None,
        f if crate::sites::framework::NODE_FRAMEWORKS.contains(&f) || f == "node" => Some("node"),
        _ => None,
    }
}

// ── settings ─────────────────────────────────────────────────────────────────

/// A model name passed as one argv token: `provider/model`, aliases, `#variant`.
pub fn valid_model(v: &str) -> bool {
    !v.is_empty() && v.chars().count() <= 120 && v.chars().all(|c| c.is_alphanumeric() || c == '_' || ".:/@#+-".contains(c))
}

/// normalizeSettings: an unknown agent falls back to Claude Code; only well-formed models for
/// known agents survive.
pub fn normalize_settings(raw: &Value) -> Value {
    let mut models = serde_json::Map::new();
    if let Some(m) = raw["models"].as_object() {
        for (k, v) in m {
            let value = v.as_str().map(str::trim).unwrap_or("");
            if runner::is_agent_id(k) && valid_model(value) {
                models.insert(k.clone(), json!(value));
            }
        }
    }
    let agent = raw["agent"].as_str().filter(|a| runner::is_agent_id(a)).unwrap_or("claudeCode");
    json!({ "agent": agent, "models": models })
}

fn settings_path(data: &Path) -> PathBuf {
    data.join("ai-ops").join("settings.json")
}

/// The stored settings, or None before any were saved (or when the file is unreadable).
pub fn read_settings(data: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(settings_path(data)).ok()?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    Some(normalize_settings(&v))
}

/// JSON.stringify(data, null, 1), written atomically.
fn write_json_1(file: &Path, v: &impl Serialize) -> std::io::Result<()> {
    let mut buf = vec![];
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    v.serialize(&mut ser).map_err(std::io::Error::other)?;
    if let Some(p) = file.parent() {
        std::fs::create_dir_all(p)?;
    }
    crate::base::atomic::write_atomic(file, &buf)
}

/// detectAgents: each agent with where its CLI is and the models it offers.
pub fn detect_agents(extra_path: &[String]) -> Vec<Value> {
    let search = runner::search_path(extra_path);
    runner::AGENT_IDS.iter().map(|id| agent_entry(id, runner::find_agent_bin(id, &search))).collect()
}

/// One agent's row: found or not, its path, and the models it offers.
fn agent_entry(id: &str, found: Option<(PathBuf, Option<&'static str>)>) -> Value {
    let mut a = json!({ "id": id, "name": runner::agent_name(id), "installed": found.is_some(), "models": agent_models(id) });
    if let Some((p, via)) = found {
        a["path"] = json!(p.to_string_lossy());
        if let Some(v) = via {
            a["via"] = json!(v);
        }
    }
    a
}

/// How long one agent's lookup may take before its row says "checking" (a slow network home
/// folder, a hung mount). The lookup only stats files, so this is rarely reached.
const AGENT_LOOKUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// How long `aiops.agents` waits for OpenCode's first model listing before answering without
/// it. The listing goes on in the background and lands in the cache for the next call.
const OPENCODE_MODELS_WAIT: std::time::Duration = std::time::Duration::from_millis(800);

/// The Connect tab's list: every agent looked up at the same time, each with its own time
/// limit, and OpenCode's model list from the cache, refreshed in the background. An agent
/// whose lookup ran out of time is `checking`; OpenCode with its listing still running is
/// `modelsLoading`. `fresh` ("Check again") re-lists OpenCode's models even when cached.
pub async fn agents_list(search: String, fresh: bool) -> Vec<Value> {
    let found = lookup_agents(move |id| runner::find_agent_bin(id, &search), AGENT_LOOKUP_TIMEOUT).await;
    let opencode = found.iter().find_map(|(id, f)| if *id == "opencode" { f.clone().flatten().map(|(p, _)| p) } else { None });
    if let Some(bin) = opencode {
        // A cached list (even an old one) answers at once, and so does a call while a listing
        // is already running; only the call that starts the first listing waits a little, so a
        // quick OpenCode shows its models in the same answer.
        let (cached, current) = match OPENCODE_MODELS.guard().as_ref() {
            Some((b, at, _)) => (true, *b == bin && now_ms().saturating_sub(*at) < OPENCODE_MODELS_TTL_MS),
            None => (false, false),
        };
        let started = (fresh || !current) && start_open_code_models_refresh(fresh);
        let limit = if started && !cached { OPENCODE_MODELS_WAIT } else { std::time::Duration::ZERO };
        let wait = std::time::Instant::now();
        while OPENCODE_REFRESHING.load(std::sync::atomic::Ordering::SeqCst) && wait.elapsed() < limit {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }
    let loading = OPENCODE_REFRESHING.load(std::sync::atomic::Ordering::SeqCst);
    found.into_iter().map(|(id, f)| agent_row(id, f, loading)).collect()
}

type Found = Option<(PathBuf, Option<&'static str>)>;

/// Every agent looked up at the same time; an agent whose lookup isn't back within `limit`
/// (counted from the start, for all of them together) is `None`.
async fn lookup_agents<F>(lookup: F, limit: std::time::Duration) -> Vec<(&'static str, Option<Found>)>
where
    F: Fn(&str) -> Found + Send + Sync + 'static,
{
    let lookup = Arc::new(lookup);
    let tasks: Vec<_> = runner::AGENT_IDS
        .iter()
        .map(|id| {
            let lookup = lookup.clone();
            (*id, tokio::task::spawn_blocking(move || lookup(id)))
        })
        .collect();
    let started = std::time::Instant::now();
    let mut found = vec![];
    for (id, task) in tasks {
        let left = limit.saturating_sub(started.elapsed());
        found.push((id, tokio::time::timeout(left, task).await.ok().and_then(Result::ok)));
    }
    found
}

/// A row of the Connect tab's list; `None` = the lookup is still running ("checking").
fn agent_row(id: &str, found: Option<Found>, models_loading: bool) -> Value {
    match found {
        Some(f) => {
            let mut a = agent_entry(id, f);
            if id == "opencode" && models_loading && a["installed"] == true {
                a["modelsLoading"] = json!(true);
            }
            a
        }
        None => json!({ "id": id, "name": runner::agent_name(id), "installed": false, "checking": true, "models": agent_models(id) }),
    }
}

/// OpenCode's model listing running in the background (one at a time).
static OPENCODE_REFRESHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Starts the OpenCode model listing unless one is running. It is never tied to a request:
/// a listing slower than the caller's wait still finishes and fills the cache (before, an
/// 8 s bound dropped it and every visit waited the full 8 s again).
fn start_open_code_models_refresh(force: bool) -> bool {
    if OPENCODE_REFRESHING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            OPENCODE_REFRESHING.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    tokio::spawn(async move {
        let _done = Done;
        refresh_open_code_models(force).await;
    });
    true
}

static OPENCODE_MODELS: Mutex<Option<(PathBuf, u64, Value)>> = Mutex::new(None);
const OPENCODE_MODELS_TTL_MS: u64 = 10 * 60_000;

fn agent_models(id: &str) -> Value {
    match id {
        "claudeCode" => runner::claude_models(),
        "codex" => runner::codex_models(&crate::base::paths::home_dir()),
        _ => OPENCODE_MODELS.guard().as_ref().map(|c| c.2.clone()).unwrap_or_else(|| json!([])),
    }
}

/// refreshOpenCodeModels: `opencode models` (2.x with --standalone), cached for 10 minutes.
async fn refresh_open_code_models(force: bool) {
    let Some((bin, _)) = runner::find_agent_bin("opencode", &runner::search_path(&[])) else {
        *OPENCODE_MODELS.guard() = None;
        return;
    };
    if let Some((b, at, _)) = OPENCODE_MODELS.guard().as_ref() {
        if !force && *b == bin && now_ms().saturating_sub(*at) < OPENCODE_MODELS_TTL_MS {
            return;
        }
    }
    let env = vec![("PATH".to_string(), runner::agent_path(&[])), ("NO_COLOR".to_string(), "1".to_string())];
    let major = runner::open_code_major(&bin, &env).await;
    let mut args = vec!["models".to_string()];
    if major >= 2 {
        args.push("--standalone".into());
    }
    let r = runner::run_command(&bin, &args, runner::CmdOpts { env, timeout: Some(std::time::Duration::from_secs(20)), input: Some(String::new()), ..Default::default() }).await;
    let models = if r.code == Some(0) { runner::parse_open_code_models(&r.stdout, 150) } else { json!([]) };
    let mut g = OPENCODE_MODELS.guard();
    let keep = if models.as_array().is_some_and(|a| !a.is_empty()) { models } else { g.as_ref().map(|c| c.2.clone()).unwrap_or_else(|| json!([])) };
    *g = Some((bin, now_ms(), keep));
}

// ── the run manager ──────────────────────────────────────────────────────────

#[derive(Default)]
struct Inner {
    runs: HashMap<String, RunRecord>,
    loaded: bool,
    cancels: HashMap<String, watch::Sender<bool>>,
    /// Runs with a coalesced (activity) save waiting.
    pending: HashSet<String>,
}

pub struct AiOps {
    data: PathBuf,
    events: broadcast::Sender<Event>,
    inner: Mutex<Inner>,
}

/// How a capability ends early.
#[derive(Debug)]
pub enum Stop {
    Cancelled,
    Failed(String),
}

impl From<String> for Stop {
    fn from(s: String) -> Self {
        Stop::Failed(s)
    }
}

impl AiOps {
    pub fn new(data: PathBuf, events: broadcast::Sender<Event>) -> Self {
        Self { data, events, inner: Mutex::new(Inner::default()) }
    }

    fn runs_dir(&self) -> PathBuf {
        self.data.join("ai-ops").join("runs")
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        sandbox::worktrees_dir(&self.data)
    }

    /// Loads the stored runs once; a run still `running` was cut off by a quit.
    fn load(&self, inner: &mut Inner) {
        if inner.loaded {
            return;
        }
        inner.loaded = true;
        let Ok(rd) = std::fs::read_dir(self.runs_dir()) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            // a corrupt run file must not hide the others
            let Ok(mut run) = std::fs::read_to_string(&p).map_err(|_| ()).and_then(|t| serde_json::from_str::<RunRecord>(&t).map_err(|_| ())) else { continue };
            if run.status == "running" {
                run.status = "cancelled".into();
                run.error = Some("EnvKit was closed while this run was in progress.".into());
                run.finished_at = Some(run.finished_at.unwrap_or_else(now_ms));
                for s in run.steps.iter_mut().filter(|s| s.status == "running") {
                    s.status = "failed".into();
                }
                let _ = write_json_1(&p, &run);
            }
            inner.runs.insert(run.id.clone(), run);
        }
    }

    /// `<runs dir>/<id>.json`, or None for an id that could point outside the runs dir (a
    /// hand-edited run file with a path in its id must never make delete/prune remove other files).
    fn run_path(&self, id: &str) -> Option<PathBuf> {
        if id.is_empty() || id.contains(['/', '\\', ':']) || id.contains("..") {
            return None;
        }
        Some(self.runs_dir().join(format!("{id}.json")))
    }

    fn persist(&self, run: &RunRecord) {
        // disk full / permissions: keep running, the in-memory copy is current
        if let Some(p) = self.run_path(&run.id) {
            let _ = write_json_1(&p, run);
        }
    }

    fn prune(&self, inner: &mut Inner) {
        let mut all: Vec<(u64, String)> = inner.runs.values().map(|r| (r.created_at, r.id.clone())).collect();
        all.sort_by_key(|r| std::cmp::Reverse(r.0));
        for (_, id) in all.into_iter().skip(MAX_RUNS_KEPT) {
            let Some(old) = inner.runs.get(&id) else { continue };
            if old.status == "running" || (old.worktree.is_some() && old.resolution.is_none()) {
                continue;
            }
            inner.runs.remove(&id);
            if let Some(p) = self.run_path(&id) {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    fn flush(&self, inner: &mut Inner, id: &str) {
        inner.pending.remove(id);
        if let Some(run) = inner.runs.get(id) {
            self.persist(run);
            let _ = self.events.send(Event::AiopsRun(json!(run)));
        }
    }

    /// Persist and notify now; or (`immediate` false, activity bursts) within 200 ms.
    fn save(self: &Arc<Self>, id: &str, immediate: bool) {
        let mut inner = self.inner.guard();
        if immediate {
            self.flush(&mut inner, id);
            return;
        }
        if inner.pending.insert(id.to_string()) {
            let (me, id) = (self.clone(), id.to_string());
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    let mut inner = me.inner.guard();
                    if inner.pending.contains(&id) {
                        me.flush(&mut inner, &id);
                    }
                });
            } else {
                self.flush(&mut inner, &id);
            }
        }
    }

    /// Runs `f` on the stored run (no save).
    pub fn update<R>(&self, id: &str, f: impl FnOnce(&mut RunRecord) -> R) -> Option<R> {
        let mut inner = self.inner.guard();
        inner.runs.get_mut(id).map(f)
    }

    pub fn list(&self) -> Vec<RunRecord> {
        let mut inner = self.inner.guard();
        self.load(&mut inner);
        let mut all: Vec<RunRecord> = inner.runs.values().cloned().collect();
        all.sort_by_key(|r| std::cmp::Reverse(r.created_at));
        all
    }

    pub fn get(&self, id: &str) -> Option<RunRecord> {
        let mut inner = self.inner.guard();
        self.load(&mut inner);
        inner.runs.get(id).cloned()
    }

    fn require(&self, id: &str) -> Result<RunRecord, String> {
        self.get(id).ok_or_else(|| "That run no longer exists.".to_string())
    }

    pub fn settings(&self, extra_path: &[String]) -> Value {
        if let Some(s) = read_settings(&self.data) {
            return s;
        }
        let installed = detect_agents(extra_path).into_iter().find(|a| a["installed"] == true).and_then(|a| a["id"].as_str().map(str::to_string));
        json!({ "agent": installed.unwrap_or_else(|| "claudeCode".into()), "models": {} })
    }

    pub fn set_settings(&self, patch: &Value, extra_path: &[String]) -> Result<Value, String> {
        let cur = self.settings(extra_path);
        let agent = patch["agent"].as_str().filter(|a| runner::is_agent_id(a)).map(str::to_string).unwrap_or_else(|| cur["agent"].as_str().unwrap_or("claudeCode").to_string());
        let mut models = cur["models"].as_object().cloned().unwrap_or_default();
        if let Some(p) = patch["models"].as_object() {
            for (k, v) in p {
                models.insert(k.clone(), v.clone());
            }
        }
        let next = normalize_settings(&json!({ "agent": agent, "models": models }));
        write_json_1(&settings_path(&self.data), &next).map_err(|e| e.to_string())?;
        Ok(next)
    }

    pub fn cancel(&self, id: &str) {
        if let Some(tx) = self.inner.guard().cancels.get(id) {
            let _ = tx.send(true);
        }
    }

    /// Stop every running run (daemon shutdown).
    pub fn shutdown(&self) {
        for tx in self.inner.guard().cancels.values() {
            let _ = tx.send(true);
        }
    }

    /// Why a run can't be deleted yet, or None when it can.
    fn delete_refusal(run: &RunRecord, running: bool) -> Option<&'static str> {
        if running || run.status == "running" {
            return Some("The run is still in progress. Cancel it first.");
        }
        if run.worktree.is_some() && run.resolution.is_none() {
            return Some("The run's changes are still in their sandbox. Merge or discard them first.");
        }
        None
    }

    /// Deletes finished runs (file + record) and tells every window which ones went.
    /// A running run, or one whose sandbox is still waiting for Merge / Discard, is skipped.
    pub fn delete(&self, ids: &[String]) -> (Vec<String>, Vec<(String, String)>) {
        let (mut deleted, mut skipped) = (Vec::new(), Vec::new());
        {
            let mut inner = self.inner.guard();
            self.load(&mut inner);
            for id in ids {
                if deleted.contains(id) {
                    continue;
                }
                let Some(run) = inner.runs.get(id) else {
                    skipped.push((id.clone(), "That run no longer exists.".to_string()));
                    continue;
                };
                if let Some(why) = Self::delete_refusal(run, inner.cancels.contains_key(id)) {
                    skipped.push((id.clone(), why.to_string()));
                    continue;
                }
                let Some(file) = self.run_path(id) else {
                    skipped.push((id.clone(), "That run's id isn't valid, so its file wasn't touched.".to_string()));
                    continue;
                };
                // a file that won't go stays a listed run, so the user isn't told it's gone
                if let Err(e) = std::fs::remove_file(&file) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        skipped.push((id.clone(), format!("Couldn't delete the run: {e}")));
                        continue;
                    }
                }
                inner.runs.remove(id);
                inner.pending.remove(id);
                deleted.push(id.clone());
            }
        }
        if !deleted.is_empty() {
            let _ = self.events.send(Event::AiopsRunsRemoved(json!({ "ids": deleted })));
        }
        (deleted, skipped)
    }

    /// Whether a bot runs now.
    pub fn running(&self) -> bool {
        self.inner.guard().runs.values().any(|r| r.status == "running")
    }

    fn busy_on(&self, site: &str) -> Option<RunRecord> {
        self.inner.guard().runs.values().find(|r| r.site == site && r.status == "running").cloned()
    }
}

/// What a capability gets: the run it fills in (by id), the site, the engine.
pub struct Ctx {
    pub engine: Arc<Engine>,
    pub ops: Arc<AiOps>,
    pub id: String,
    pub site: Site,
    pub hostname: String,
    pub pack: &'static str,
    pub settings: Value,
    pub agents_installed: HashMap<String, bool>,
    pub cancel: watch::Receiver<bool>,
}

impl Ctx {
    pub fn step(&self, id: &str, status: &str, detail: Option<&str>) {
        self.ops.update(&self.id, |run| {
            if let Some(s) = run.steps.iter_mut().find(|s| s.id == id) {
                if status == "running" && s.started_at.is_none() {
                    s.started_at = Some(now_ms());
                }
                if status != "running" && status != "todo" {
                    s.finished_at = Some(now_ms());
                }
                s.status = status.into();
                if let Some(d) = detail {
                    s.detail = Some(d.into());
                }
            }
        });
        self.ops.save(&self.id, status != "running");
    }

    pub fn activity(&self, verb: &str, text: &str) {
        self.ops.update(&self.id, |run| {
            run.activity.push(Activity { verb: verb.into(), text: text.into() });
            if run.activity.len() > MAX_ACTIVITY {
                let n = run.activity.len() - MAX_ACTIVITY;
                run.activity.drain(..n);
            }
        });
        self.ops.save(&self.id, false);
    }

    pub fn finding(&self, f: Finding) {
        self.ops.update(&self.id, |run| run.findings.push(f));
    }

    pub fn evidence(&self, ok: bool, label: &str) {
        self.ops.update(&self.id, |run| run.evidence.push(Evidence { ok, label: label.into() }));
    }

    pub fn set(&self, f: impl FnOnce(&mut RunRecord)) {
        self.ops.update(&self.id, f);
    }

    pub fn run(&self) -> Option<RunRecord> {
        self.ops.get(&self.id)
    }

    pub fn save(&self) {
        self.ops.save(&self.id, true);
    }

    pub fn check(&self) -> Result<(), Stop> {
        if *self.cancel.borrow() {
            Err(Stop::Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn agent_installed(&self, id: &str) -> bool {
        self.agents_installed.get(id).copied().unwrap_or(false)
    }

    pub fn data(&self) -> &Path {
        &self.ops.data
    }

    /// EnvKit's runtime PATH entries (PHP, composer, node…).
    pub fn extra_path(&self) -> Vec<String> {
        extra_path(&self.engine)
    }

    pub fn git_exe(&self) -> Option<PathBuf> {
        crate::sites::git::exe(&self.engine.data).ok()
    }
}

/// Daemon stop: cancel every running run (each one then ends as `cancelled`).
pub fn shutdown(engine: &Engine) {
    engine.aiops.shutdown();
}

pub fn extra_path(engine: &Engine) -> Vec<String> {
    crate::os::env_path::collect(&engine.config.get().general, &engine.env_candidates())
}

// ── shared capability steps (capabilities/common.ts) ─────────────────────────

pub const AGENT_RULES: &str = "Rules:\n\
- Work only inside the current directory. Do not touch files outside it.\n\
- Do not run database migrations, seeders, or anything that writes to a database.\n\
- Do not install, update, or remove dependencies; do not touch composer.lock / package-lock files.\n\
- Do not edit .env files or commit anything — EnvKit commits and verifies your change.\n\
- Keep changes minimal and in the existing code style. Do not refactor unrelated code.\n\
- When done, reply with one short paragraph describing what you changed.";

/// fixPrereqs: git, a repository, and (when `need_agent`) the picked agent installed.
pub fn fix_prereqs(ctx: &Ctx, need_agent: bool) -> (Option<PathBuf>, Option<String>, Option<String>) {
    let Some(git) = ctx.git_exe() else {
        return (None, None, Some("Git is not available, so EnvKit cannot make a safe copy to change.".into()));
    };
    if !sandbox::is_git_repo(&git, &ctx.site.root) {
        return (Some(git), None, Some("The project is not a git repository, so EnvKit cannot make a safe copy to change. Run `git init` and commit to enable fixes.".into()));
    }
    if !need_agent {
        return (Some(git), None, None);
    }
    let agent = ctx.settings["agent"].as_str().unwrap_or("claudeCode").to_string();
    if !ctx.agent_installed(&agent) {
        return (Some(git), None, Some(format!("{} isn't installed. Connect an agent in AI → Connect to let bots fix what they find.", runner::agent_name(&agent))));
    }
    (Some(git), Some(agent), None)
}

/// openSandbox: the worktree, the run's branch fields, and a snapshot of the site's databases.
pub async fn open_sandbox(ctx: &Ctx, git: &Path) -> Result<sandbox::Sandbox, Stop> {
    ctx.step("sandbox", "running", Some("Creating an isolated worktree…"));
    let (g, data, root, id, bot) = (git.to_path_buf(), ctx.data().to_path_buf(), ctx.site.root.clone(), ctx.id.clone(), ctx.run().map(|r| r.bot).unwrap_or_default());
    let sb = tokio::task::spawn_blocking(move || sandbox::create_sandbox(&g, &data, &root, &id, &bot)).await.map_err(|e| Stop::Failed(e.to_string()))??;
    ctx.set(|r| {
        r.sandbox_branch = Some(sb.branch.clone());
        r.worktree = Some(sb.dir.to_string_lossy().to_string());
        r.base_branch = Some(sb.base_branch.clone());
    });
    let snaps = snapshot_site_databases(ctx).await;
    if !snaps.is_empty() {
        ctx.evidence(true, &format!("Database snapshot: {}", snaps.join(", ")));
    }
    ctx.step("sandbox", "done", Some(&format!("Worktree on branch {}{}", sb.branch, if snaps.is_empty() { "" } else { " · database snapshot taken" })));
    ctx.check()?;
    Ok(sb)
}

/// The server a site's database is snapshotted on: EnvKit's main MySQL/MariaDB or PostgreSQL
/// ("mariadb" / "postgres") when the config names no port or that server's own port; None for
/// any other port (an extra MySQL instance, a Docker server). A `DATABASE_URL` without a port
/// already carries the engine's default here.
fn snapshot_unit(ports: &crate::settings::config::Ports, engine: &str, port: Option<u16>) -> Option<&'static str> {
    let (unit, ours) = if engine == "mysql" { ("mariadb", ports.mysql) } else { ("postgres", ports.postgres) };
    port.is_none_or(|p| p == ours).then_some(unit)
}

/// The site's databases on EnvKit's main servers, snapshotted (an extra MySQL instance or a
/// foreign server is left alone).
async fn snapshot_site_databases(ctx: &Ctx) -> Vec<String> {
    let app = if ctx.pack == "laravel" { ctx.site.app_dir() } else { ctx.site.root.clone() };
    let Some((engine, name, port)) = crate::sites::doctor::site_database(&app) else { return vec![] };
    let Some(id) = snapshot_unit(&ctx.engine.config.get().ports, engine, port) else { return vec![] };
    match ctx.engine.db_files("create", id, &name, json!({}), None).await {
        Ok(info) => vec![format!("{name} ({})", info["id"].as_str().unwrap_or(""))],
        Err(_) => vec![],
    }
}

/// runFixAgent: the picked agent on `prompt` in the sandbox, its activity shown relative to it.
pub async fn run_fix_agent(ctx: &Ctx, agent: &str, dir: &Path, prompt: &str) -> Result<runner::AgentResult, Stop> {
    ctx.set(|r| r.agent = Some(agent.to_string()));
    let model = ctx.settings["models"][agent].as_str().map(str::to_string);
    let prefix = dir.to_string_lossy().to_string();
    let mut on = |verb: &str, text: &str| {
        let t = text.split(&format!("{prefix}/")).collect::<Vec<_>>().join("").split(&format!("{prefix}\\")).collect::<Vec<_>>().join("");
        ctx.activity(verb, &t);
    };
    let res = runner::run_agent(agent, model.as_deref(), dir, prompt, &ctx.extra_path(), ctx.cancel.clone(), &mut on).await;
    ctx.check()?;
    Ok(res)
}

/// commitAndDiff: commit the sandbox and attach its diff; false when nothing changed.
pub async fn commit_and_diff(ctx: &Ctx, git: &Path, sb: &sandbox::Sandbox, message: &str) -> Result<bool, Stop> {
    let (g, dir, base, msg) = (git.to_path_buf(), sb.dir.clone(), sb.base_sha.clone(), message.to_string());
    let out = tokio::task::spawn_blocking(move || -> Result<Option<sandbox::DiffResult>, String> {
        if !sandbox::commit_sandbox(&g, &dir, &msg)? {
            return Ok(None);
        }
        sandbox::sandbox_diff(&g, &dir, &base).map(Some)
    })
    .await
    .map_err(|e| Stop::Failed(e.to_string()))??;
    let Some(d) = out else { return Ok(false) };
    ctx.set(|r| {
        r.diff = Some(d.diff);
        r.diff_stat = Some(DiffStat { files: d.files, added: d.added, removed: d.removed });
    });
    ctx.save();
    Ok(true)
}

// ── ops ──────────────────────────────────────────────────────────────────────

fn site_of(engine: &Engine, name: &str) -> Option<(Site, String)> {
    let cfg = engine.config.get();
    cfg.sites.iter().find(|s| s.name == name).map(|s| (s.clone(), s.hostname(&cfg.tld)))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn make_ctx(engine: &Arc<Engine>, id: &str, site: Site, hostname: String, pack: &'static str, cancel: watch::Receiver<bool>) -> Ctx {
    let extra = extra_path(engine);
    let agents_installed = detect_agents(&extra).iter().map(|a| (a["id"].as_str().unwrap_or("").to_string(), a["installed"] == true)).collect();
    let settings = engine.aiops.settings(&extra);
    Ctx { engine: engine.clone(), ops: engine.aiops.clone(), id: id.to_string(), site, hostname, pack, settings, agents_installed, cancel }
}

pub fn start(engine: &Arc<Engine>, bot: &str, site_name: &str) -> Result<RunRecord, String> {
    let ops = engine.aiops.clone();
    {
        let mut inner = ops.inner.guard();
        ops.load(&mut inner);
    }
    if !["detective", "doctor", "packer"].contains(&bot) {
        return Err(format!("Unknown bot \"{bot}\"."));
    }
    let (site, hostname) = site_of(engine, site_name).ok_or_else(|| format!("Site \"{site_name}\" not found."))?;
    let framework = site.framework();
    let pack = pack_for_framework(&framework).filter(|p| bot_packs(bot).contains(p)).ok_or_else(|| format!("{} doesn't support {framework} sites yet.", capitalize(bot)))?;
    if bot == "detective" {
        return Err("Detective isn't available in this build of EnvKit yet.".into());
    }
    if let Some(busy) = ops.busy_on(&site.name) {
        return Err(format!("A {} run is already in progress on {hostname}.", busy.bot));
    }
    let run = RunRecord {
        id: new_run_id(),
        bot: bot.into(),
        site: site.name.clone(),
        hostname: hostname.clone(),
        pack: Some(pack.into()),
        status: "running".into(),
        outcome: None,
        summary: None,
        error: None,
        steps: bot_steps(bot).iter().map(|id| RunStep { id: id.to_string(), status: "todo".into(), detail: None, started_at: None, finished_at: None }).collect(),
        findings: vec![],
        evidence: vec![],
        actions: vec![],
        activity: vec![],
        agent: None,
        base_branch: None,
        sandbox_branch: None,
        worktree: None,
        diff: None,
        diff_stat: None,
        resolution: None,
        created_at: now_ms(),
        finished_at: None,
        other: Default::default(),
    };
    let (tx, rx) = watch::channel(false);
    {
        let mut inner = ops.inner.guard();
        inner.runs.insert(run.id.clone(), run.clone());
        ops.prune(&mut inner);
        inner.cancels.insert(run.id.clone(), tx);
    }
    let ctx = make_ctx(engine, &run.id, site, hostname, pack, rx);
    ops.save(&run.id, true);
    tokio::spawn(execute(ctx));
    Ok(run)
}

async fn execute(ctx: Ctx) {
    let bot = ctx.run().map(|r| r.bot).unwrap_or_default();
    let res = match bot.as_str() {
        "doctor" => Box::pin(doctor::run(&ctx)).await,
        _ => Box::pin(packer::run(&ctx)).await,
    };
    // The final status is published only after cleanup, so nobody sees a "done" run whose
    // sandbox is still being removed.
    let cancelled = matches!(res, Err(Stop::Cancelled)) || *ctx.cancel.borrow();
    let final_status = if cancelled { "cancelled" } else { "done" };
    if let Err(e) = &res {
        ctx.set(|r| {
            if let (Stop::Failed(m), false) = (e, cancelled) {
                r.outcome = Some("failed".into());
                r.error = Some(m.clone());
                if r.summary.is_none() {
                    r.summary = Some(m.clone());
                }
            }
            for s in r.steps.iter_mut().filter(|s| s.status == "running") {
                s.status = if cancelled { "skipped" } else { "failed" }.into();
            }
        });
    }
    ctx.ops.inner.guard().cancels.remove(&ctx.id);
    ctx.set(|r| {
        r.finished_at = Some(now_ms());
        for s in r.steps.iter_mut().filter(|s| s.status == "todo") {
            s.status = "skipped".into();
        }
    });
    // A sandbox that holds no change (or a cancelled run's) has nothing to review.
    if let Some(run) = ctx.run() {
        if run.worktree.is_some() && (run.diff.is_none() || cancelled) {
            let _ = drop_sandbox(&ctx.engine, &run.id, None).await;
        }
    }
    ctx.set(|r| r.status = final_status.into());
    ctx.save();
}

/// Removes the run's sandbox. With `resolution`, the same update that clears the worktree also
/// records it (and drops the actions), so a delete can never see the run between "worktree gone"
/// and "resolved" (it would delete the run under a running Discard). Returns the run as that
/// update left it (None when it is gone).
async fn drop_sandbox(engine: &Arc<Engine>, id: &str, resolution: Option<&'static str>) -> Option<RunRecord> {
    let run = engine.aiops.get(id)?;
    let resolve = |r: &mut RunRecord| {
        r.worktree = None;
        if let Some(res) = resolution {
            r.actions = vec![];
            r.resolution = Some(res.into());
        }
        r.clone()
    };
    let (Some(wt), Some(branch)) = (run.worktree.clone(), run.sandbox_branch.clone()) else {
        return if resolution.is_some() { engine.aiops.update(id, resolve) } else { Some(run) };
    };
    let site = site_of(engine, &run.site).map(|(s, _)| s);
    let git = crate::sites::git::exe(&engine.data).ok();
    let _ = tokio::task::spawn_blocking(move || match (site, git) {
        (Some(s), Some(g)) => sandbox::remove_sandbox(&g, &s.root, Path::new(&wt), &branch, true),
        _ => {
            let _ = std::fs::remove_dir_all(&wt);
        }
    })
    .await;
    engine.aiops.update(id, resolve)
}

pub async fn merge(engine: &Arc<Engine>, id: &str) -> Result<RunRecord, String> {
    let run = engine.aiops.require(id)?;
    if run.status == "running" {
        return Err("The run is still in progress.".into());
    }
    let (Some(wt), Some(branch)) = (run.worktree.clone(), run.sandbox_branch.clone()) else { return Err("There is nothing left to merge for this run.".into()) };
    if run.resolution.is_some() {
        return Err("There is nothing left to merge for this run.".into());
    }
    // Packer's files are the user's to take even when their optional Docker test failed.
    let outcome = run.outcome.as_deref().unwrap_or("");
    let mergeable = outcome == "verified" || outcome == "unverified" || (run.bot == "packer" && outcome == "failed" && run.diff.is_some());
    if !mergeable {
        return Err("This run's changes didn't pass verification, so they can't be merged.".into());
    }
    let site = site_of(engine, &run.site).map(|(s, _)| s);
    let git = crate::sites::git::exe(&engine.data).ok();
    let (Some(site), Some(git)) = (site, git) else { return Err("The site or git is no longer available.".into()) };
    let base = run.base_branch.clone().unwrap_or_default();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        sandbox::merge_sandbox(&git, &site.root, &branch, &base)?;
        sandbox::remove_sandbox(&git, &site.root, Path::new(&wt), &branch, true);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    // the snapshot comes from the same update: a delete right after it must not turn a done
    // merge into a "run not found" error
    let done = engine.aiops.update(id, |r| {
        r.worktree = None;
        r.actions = vec![];
        r.resolution = Some("merged".into());
        r.clone()
    });
    engine.aiops.save(id, true);
    done.ok_or_else(|| "That run no longer exists.".to_string())
}

pub async fn discard(engine: &Arc<Engine>, id: &str) -> Result<RunRecord, String> {
    let run = engine.aiops.require(id)?;
    if run.status == "running" {
        return Err("Cancel the run first.".into());
    }
    let done = drop_sandbox(engine, id, Some("discarded")).await;
    engine.aiops.save(id, true);
    done.ok_or_else(|| "That run no longer exists.".to_string())
}

/// Opens the run's worktree in the site's editor (as Sites → Open in editor picks it).
pub fn open_worktree(engine: &Arc<Engine>, id: &str) -> Result<(), String> {
    let run = engine.aiops.require(id)?;
    let wt = run.worktree.clone().filter(|w| Path::new(w).exists()).ok_or("The worktree for this run is gone.")?;
    let (site, _) = site_of(engine, &run.site).ok_or_else(|| format!("Site \"{}\" not found.", run.site))?;
    let cfg = engine.config.get();
    let over = cfg.general.get("preferred_editor_overrides").and_then(|o| o.get(site.framework())).and_then(Value::as_str);
    let pref = cfg.general.get("preferred_editor").and_then(Value::as_str);
    crate::os::editor::open_folder(Path::new(&wt), over, pref, &engine.env_path_dirs()).map(|_| ())
}

pub async fn apply_action(engine: &Arc<Engine>, id: &str, action_id: &str) -> Result<RunRecord, String> {
    let run = engine.aiops.require(id)?;
    let action = run.actions.iter().find(|a| a.id == action_id).cloned().ok_or("That fix is no longer available.")?;
    if action.kind == "docker-verify" {
        return start_docker_test(engine, run);
    }
    if action.kind == "start-service" {
        let unit = runtime_to_unit(&action.service);
        engine.supervisor.start_up(&unit).await?;
    }
    engine.aiops.update(id, |r| {
        r.actions.retain(|a| a.id != action_id);
        r.evidence.push(Evidence { ok: true, label: format!("{} — done", action.label) });
    });
    engine.aiops.save(id, true);
    engine.aiops.require(id)
}

/// Electron's runtime service names → this engine's units.
pub fn runtime_to_unit(name: &str) -> String {
    match name {
        "php-fpm" => "php".into(),
        "mysql" => "mariadb".into(),
        other => other.into(),
    }
}

/// Packer's optional "Test in Docker", on request only.
fn start_docker_test(engine: &Arc<Engine>, run: RunRecord) -> Result<RunRecord, String> {
    if run.bot != "packer" {
        return Err("Only Packer runs can be tested in Docker.".into());
    }
    if run.status == "running" {
        return Err("This run is already busy.".into());
    }
    if run.worktree.is_none() || run.resolution.is_some() {
        return Err("The generated files were merged or discarded, so there is nothing to test.".into());
    }
    let (site, hostname) = site_of(engine, &run.site).ok_or_else(|| format!("Site \"{}\" not found.", run.site))?;
    let pack = run.pack.as_deref().and_then(pack_for_framework).ok_or_else(|| format!("Site \"{}\" not found.", run.site))?;
    if let Some(busy) = engine.aiops.busy_on(&site.name) {
        return Err(format!("A {} run is already in progress on {hostname}.", busy.bot));
    }
    let (tx, rx) = watch::channel(false);
    engine.aiops.update(&run.id, |r| {
        if let Some(v) = r.steps.iter_mut().find(|s| s.id == "verify") {
            *v = RunStep { id: "verify".into(), status: "todo".into(), detail: None, started_at: None, finished_at: None };
        }
        // Keep what the generation step proved; drop the previous test's results.
        r.evidence.retain(|e| e.label.starts_with("Database snapshot"));
        r.actions = vec![];
        r.error = None;
        r.finished_at = None;
        r.status = "running".into();
    });
    engine.aiops.inner.guard().cancels.insert(run.id.clone(), tx);
    let ctx = make_ctx(engine, &run.id, site, hostname, pack, rx);
    engine.aiops.save(&run.id, true);
    tokio::spawn(execute_docker_test(ctx));
    engine.aiops.require(&run.id)
}

async fn execute_docker_test(ctx: Ctx) {
    if let Err(e) = Box::pin(packer::test_in_docker(&ctx)).await {
        let cancelled = matches!(e, Stop::Cancelled) || *ctx.cancel.borrow();
        ctx.set(|r| {
            let verify = r.steps.iter_mut().find(|s| s.id == "verify");
            if cancelled {
                if let Some(v) = verify {
                    v.status = "skipped".into();
                    v.detail = Some("Docker test cancelled".into());
                }
                r.outcome = Some("unverified".into());
                r.summary = Some("The Docker test was cancelled. The generated files are unchanged.".into());
            } else if let Stop::Failed(m) = &e {
                if let Some(v) = verify {
                    v.status = "failed".into();
                    v.detail = Some(m.clone());
                }
                r.outcome = Some("failed".into());
                r.error = Some(m.clone());
                r.summary = Some(format!("The Docker test failed: {m}"));
            }
        });
    }
    ctx.ops.inner.guard().cancels.remove(&ctx.id);
    ctx.set(|r| {
        r.finished_at = Some(now_ms());
        // The files are still there: the user can test again after fixing something.
        if r.worktree.is_some() && r.resolution.is_none() {
            r.actions = vec![packer::docker_test_action()];
        }
        r.status = "done".into();
    });
    ctx.save();
}

fn id_param(params: &Value, key: &str) -> Result<String, OpError> {
    params.get(key).and_then(Value::as_str).map(str::to_string).ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {key:?}")))
}

pub async fn dispatch(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    let failed = |m: String| OpError::new("FAILED", m);
    match name {
        "aiops.agents" => {
            // Fast: the lookups only stat files; OpenCode's model listing (which starts the CLI)
            // runs in the background. `fresh`: "Check again".
            let search = runner::search_path(&extra_path(engine));
            Ok(Value::Array(agents_list(search, params.get("fresh").and_then(Value::as_bool).unwrap_or(false)).await))
        }
        "aiops.settings" => Ok(engine.aiops.settings(&extra_path(engine))),
        "aiops.setSettings" => engine.aiops.set_settings(params.get("patch").unwrap_or(&Value::Null), &extra_path(engine)).map_err(failed),
        "aiops.start" => start(engine, &id_param(&params, "bot")?, &id_param(&params, "site")?).map(|r| json!(r)).map_err(failed),
        "aiops.cancel" => {
            engine.aiops.cancel(&id_param(&params, "id")?);
            Ok(Value::Null)
        }
        "aiops.runs" => Ok(json!(engine.aiops.list())),
        "aiops.run" => Ok(json!(engine.aiops.get(&id_param(&params, "id")?))),
        "aiops.merge" => merge(engine, &id_param(&params, "id")?).await.map(|r| json!(r)).map_err(failed),
        "aiops.discard" => discard(engine, &id_param(&params, "id")?).await.map(|r| json!(r)).map_err(failed),
        "aiops.delete" => {
            let ids: Vec<String> = match params.get("ids") {
                Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                Some(Value::String(s)) => vec![s.clone()],
                _ => return Err(OpError::new("BAD_PARAMS", "missing parameter \"ids\" (an array of run ids)")),
            };
            let (deleted, skipped) = engine.aiops.delete(&ids);
            Ok(json!({ "deleted": deleted, "skipped": skipped.into_iter().map(|(id, reason)| json!({ "id": id, "reason": reason })).collect::<Vec<_>>() }))
        }
        "aiops.openWorktree" => open_worktree(engine, &id_param(&params, "id")?).map(|_| Value::Null).map_err(failed),
        "aiops.applyAction" => apply_action(engine, &id_param(&params, "id")?, &id_param(&params, "actionId")?).await.map(|r| json!(r)).map_err(failed),
        _ => Err(OpError::new("UNKNOWN_OP", format!("no operation {name:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn agents_are_looked_up_at_once_and_a_slow_one_is_left_checking() {
        // Each lookup takes 300 ms, Codex's hangs: all together well under the sum, and only
        // Codex's row is "checking".
        let lookup = |id: &str| -> Found {
            std::thread::sleep(std::time::Duration::from_millis(if id == "codex" { 2_000 } else { 300 }));
            Some((PathBuf::from(format!("/bin/{id}")), None))
        };
        let t = std::time::Instant::now();
        let found = lookup_agents(lookup, std::time::Duration::from_millis(1_000)).await;
        let took = t.elapsed();
        assert!(took < std::time::Duration::from_millis(1_500), "not in parallel / not bounded: {took:?}");
        let rows: Vec<Value> = found.into_iter().map(|(id, f)| agent_row(id, f, false)).collect();
        assert_eq!(rows.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), runner::AGENT_IDS);
        assert_eq!(rows[0]["installed"], true);
        assert_eq!(rows[0]["path"], json!(PathBuf::from("/bin/claudeCode").to_string_lossy()));
        assert!(rows[0].get("checking").is_none());
        assert_eq!(rows[1]["checking"], true);
        assert_eq!(rows[1]["installed"], false);
        assert_eq!(rows[1]["name"], "Codex");
        assert_eq!(rows[2]["installed"], true);
    }

    #[test]
    fn only_a_found_opencode_shows_its_models_loading() {
        let oc = agent_row("opencode", Some(Some((PathBuf::from("/bin/opencode"), None))), true);
        assert_eq!(oc["modelsLoading"], true);
        assert!(agent_row("opencode", Some(Some((PathBuf::from("/bin/opencode"), None))), false).get("modelsLoading").is_none());
        assert!(agent_row("opencode", Some(None), true).get("modelsLoading").is_none(), "not installed");
        assert!(agent_row("claudeCode", Some(Some((PathBuf::from("/bin/claude"), None))), true).get("modelsLoading").is_none());
    }

    #[test]
    fn snapshots_go_to_envkits_own_servers_only() {
        let mut ports = crate::settings::config::Ports::default();
        (ports.mysql, ports.postgres) = (3306, 5433);
        // Stock Laravel names DB_PORT=3306: EnvKit's own MySQL, so it is snapshotted.
        assert_eq!(snapshot_unit(&ports, "mysql", Some(3306)), Some("mariadb"));
        assert_eq!(snapshot_unit(&ports, "mysql", None), Some("mariadb"));
        assert_eq!(snapshot_unit(&ports, "mysql", Some(3307)), None, "an extra version or another server");
        assert_eq!(snapshot_unit(&ports, "postgres", Some(5433)), Some("postgres"));
        assert_eq!(snapshot_unit(&ports, "postgres", None), Some("postgres"));
        // A DATABASE_URL without a port means 5432: EnvKit's Postgres moved to 5433, so 5432 is Docker's.
        assert_eq!(snapshot_unit(&ports, "postgres", Some(5432)), None);
    }

    #[test]
    fn settings_normalize_like_electron() {
        assert_eq!(normalize_settings(&json!({})), json!({ "agent": "claudeCode", "models": {} }));
        assert_eq!(
            normalize_settings(&json!({ "agent": "codex", "models": { "codex": " gpt-5 ", "claudeCode": "bad model; rm", "cursor": "x", "opencode": "anthropic/claude#high" } })),
            json!({ "agent": "codex", "models": { "codex": "gpt-5", "opencode": "anthropic/claude#high" } })
        );
        assert_eq!(normalize_settings(&json!({ "agent": "gemini" }))["agent"], "claudeCode");
    }

    #[test]
    fn run_ids_and_packs() {
        let id = new_run_id();
        assert_eq!(id.len(), 20, "{id}");
        assert_eq!(&id[8..9], "-");
        assert_eq!(pack_for_framework("laravel"), Some("laravel"));
        assert_eq!(pack_for_framework("nextjs"), Some("node"));
        assert_eq!(pack_for_framework("generic"), None);
    }

    #[test]
    fn stored_running_run_becomes_cancelled() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("ai-ops/runs");
        std::fs::create_dir_all(&runs).unwrap();
        std::fs::write(runs.join("a.json"), r#"{"id":"a","bot":"doctor","site":"s","hostname":"s.test","pack":"laravel","status":"running","steps":[{"id":"diagnose","status":"running"}],"findings":[],"evidence":[],"actions":[],"activity":[],"createdAt":1,"future":1}"#).unwrap();
        std::fs::write(runs.join("bad.json"), "{").unwrap();
        let (tx, _) = broadcast::channel(4);
        let ops = AiOps::new(d.path().to_path_buf(), tx);
        let list = ops.list();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].status.as_str(), list[0].steps[0].status.as_str()), ("cancelled", "failed"));
        assert_eq!(list[0].error.as_deref(), Some("EnvKit was closed while this run was in progress."));
        let text = std::fs::read_to_string(runs.join("a.json")).unwrap();
        assert!(text.contains("\n \"id\": \"a\"") && text.contains("\"future\": 1"), "{text}");
    }

    fn run_file(id: &str, extra: &str) -> String {
        format!(r#"{{"id":"{id}","bot":"doctor","site":"s","hostname":"s.test","pack":"laravel","status":"done","steps":[],"createdAt":1{extra}}}"#)
    }

    #[test]
    fn delete_removes_finished_runs_and_skips_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("ai-ops/runs");
        std::fs::create_dir_all(&runs).unwrap();
        std::fs::write(runs.join("done.json"), run_file("done", "")).unwrap();
        std::fs::write(runs.join("merged.json"), run_file("merged", r#","worktree":"x","resolution":"merged""#)).unwrap();
        std::fs::write(runs.join("open.json"), run_file("open", r#","worktree":"x""#)).unwrap();
        std::fs::write(runs.join("live.json"), run_file("live", "")).unwrap();
        let (tx, mut rx) = broadcast::channel(4);
        let ops = AiOps::new(d.path().to_path_buf(), tx);
        ops.list();
        // a run in progress (it has a cancel handle and the running status)
        ops.update("live", |r| r.status = "running".into());
        ops.inner.guard().cancels.insert("live".into(), watch::channel(false).0);

        let ids: Vec<String> = ["done", "merged", "open", "live", "nope", "done"].iter().map(|s| s.to_string()).collect();
        let (deleted, skipped) = ops.delete(&ids);
        assert_eq!(deleted, vec!["done".to_string(), "merged".to_string()]);
        let why: HashMap<String, String> = skipped.into_iter().collect();
        assert!(why["open"].contains("Merge or discard"), "{why:?}");
        assert!(why["live"].contains("in progress"), "{why:?}");
        assert!(why["nope"].contains("no longer exists"), "{why:?}");
        assert!(!runs.join("done.json").exists() && !runs.join("merged.json").exists());
        assert!(runs.join("open.json").exists() && runs.join("live.json").exists());
        let mut left: Vec<String> = ops.list().into_iter().map(|r| r.id).collect();
        left.sort();
        assert_eq!(left, vec!["live".to_string(), "open".to_string()]);
        match rx.try_recv().unwrap() {
            Event::AiopsRunsRemoved(v) => assert_eq!(v, json!({ "ids": ["done", "merged"] })),
            other => panic!("unexpected event {other:?}"),
        }
    }

    #[test]
    fn delete_never_touches_a_file_outside_the_runs_dir() {
        let d = tempfile::tempdir().unwrap();
        let runs = d.path().join("ai-ops/runs");
        std::fs::create_dir_all(&runs).unwrap();
        // a hand-edited run whose id is a path
        std::fs::write(runs.join("evil.json"), run_file("../outside", "")).unwrap();
        let outside = d.path().join("ai-ops/outside.json");
        std::fs::write(&outside, "keep").unwrap();
        let (tx, _) = broadcast::channel(4);
        let ops = AiOps::new(d.path().to_path_buf(), tx);
        ops.list();
        let (deleted, skipped) = ops.delete(&["../outside".to_string()]);
        assert!(deleted.is_empty(), "{deleted:?}");
        assert!(skipped[0].1.contains("isn't valid"), "{skipped:?}");
        assert!(outside.exists() && runs.join("evil.json").exists());
        assert!(ops.run_path("a\\b").is_none() && ops.run_path("a/b").is_none() && ops.run_path("").is_none());
        assert!(ops.run_path("20261204-abcdefghijk").is_some());
    }

    #[test]
    fn delete_of_nothing_sends_no_event() {
        let d = tempfile::tempdir().unwrap();
        let (tx, mut rx) = broadcast::channel(4);
        let ops = AiOps::new(d.path().to_path_buf(), tx);
        let (deleted, skipped) = ops.delete(&["gone".to_string()]);
        assert!(deleted.is_empty() && skipped.len() == 1);
        assert!(rx.try_recv().is_err());
    }
}
