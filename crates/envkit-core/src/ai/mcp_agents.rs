//! The AI agents connected to EnvKit over MCP (AI → Connect → Connected agents): per session the
//! client's name and version (from `initialize.clientInfo`), the transport, when it connected,
//! its last activity, and its last tool calls.
//!
//! Only names, times and outcomes are kept. A tool's arguments and its answer are never stored:
//! they can hold passwords, SQL and file contents. The recording calls below take the tool's
//! name (or the tools/call params, of which only `name` is read), never the arguments.
//!
//! Sessions:
//! - stdio (`envkit-mcp`): the bin says `mcp.agentHello` on its daemon connection; the session
//!   ends when that connection closes (the AI client stopped the process).
//! - http (the loopback endpoint): `initialize` hands out an `Mcp-Session-Id`; a `DELETE /mcp`
//!   with it ends the session, otherwise it counts as gone after `HTTP_GONE_MS` without a request
//!   (HTTP has no connection to watch).
//!
//! Disconnected sessions stay listed for `KEEP_GONE_MS` (at most `MAX_GONE`) so the user sees
//! what ran. Everything is in memory: a daemon restart starts an empty list.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::base::sync::Lock;

/// The last tool calls kept per session.
pub const MAX_CALLS: usize = 50;
/// No request for this long: the session reads "idle".
pub const IDLE_MS: u64 = 5 * 60 * 1000;
/// An HTTP session without a request for this long counts as disconnected.
pub const HTTP_GONE_MS: u64 = 30 * 60 * 1000;
/// Disconnected sessions stay listed this long…
pub const KEEP_GONE_MS: u64 = 60 * 60 * 1000;
/// …and at most this many of them.
pub const MAX_GONE: usize = 20;
/// Live sessions at most (a client that initializes in a loop can't grow the list forever).
pub const MAX_LIVE: usize = 50;
const MAX_ERROR: usize = 160;
const MAX_NAME: usize = 80;

pub const UNKNOWN_CLIENT: &str = "Unknown client";

#[derive(Debug, Clone)]
struct Call {
    id: u64,
    tool: String,
    started: u64,
    duration_ms: Option<u64>,
    ok: Option<bool>,
    error: Option<String>,
}

#[derive(Debug, Clone)]
struct Session {
    id: String,
    client: String,
    version: String,
    transport: &'static str,
    connected_at: u64,
    last_activity: u64,
    disconnected_at: Option<u64>,
    calls: VecDeque<Call>,
    total_calls: u64,
}

#[derive(Default)]
struct Inner {
    sessions: Vec<Session>,
    next_session: u64,
    next_call: u64,
}

#[derive(Default)]
pub struct Registry {
    inner: Mutex<Inner>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// One line of printable text, at most `max` characters.
fn clean(s: &str, max: usize) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let mut out: String = line.chars().filter(|c| !c.is_control()).take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    out
}

/// `initialize.params.clientInfo` → (name, version); "Unknown client" when it is missing.
fn client_of(client_info: &Value) -> (String, String) {
    let name = client_info.get("name").and_then(Value::as_str).map(|s| clean(s, MAX_NAME)).filter(|s| !s.is_empty());
    let version = client_info.get("version").and_then(Value::as_str).map(|s| clean(s, 40)).unwrap_or_default();
    (name.unwrap_or_else(|| UNKNOWN_CLIENT.to_string()), version)
}

impl Inner {
    fn find(&mut self, id: &str) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// HTTP sessions quiet past `HTTP_GONE_MS` are disconnected; old disconnected ones go.
    fn prune(&mut self, now: u64) {
        for s in &mut self.sessions {
            if s.disconnected_at.is_none() && s.transport == "http" && now.saturating_sub(s.last_activity) > HTTP_GONE_MS {
                s.disconnected_at = Some(s.last_activity + HTTP_GONE_MS);
            }
        }
        self.sessions.retain(|s| s.disconnected_at.is_none_or(|d| now.saturating_sub(d) <= KEEP_GONE_MS));
        let mut gone: Vec<(u64, String)> = self.sessions.iter().filter_map(|s| s.disconnected_at.map(|d| (d, s.id.clone()))).collect();
        if gone.len() > MAX_GONE {
            gone.sort();
            let drop: Vec<String> = gone[..gone.len() - MAX_GONE].iter().map(|(_, id)| id.clone()).collect();
            self.sessions.retain(|s| !drop.contains(&s.id));
        }
        // Too many live ones: the quietest go first.
        let live = self.sessions.iter().filter(|s| s.disconnected_at.is_none()).count();
        if live > MAX_LIVE {
            let mut by_activity: Vec<(u64, String)> = self.sessions.iter().filter(|s| s.disconnected_at.is_none()).map(|s| (s.last_activity, s.id.clone())).collect();
            by_activity.sort();
            let drop: Vec<String> = by_activity[..live - MAX_LIVE].iter().map(|(_, id)| id.clone()).collect();
            self.sessions.retain(|s| !drop.contains(&s.id));
        }
    }
}

impl Registry {
    /// A new session (or, with an id already listed, that session renamed after a repeated
    /// `initialize`). With no id one is made up. Returns the id.
    pub fn open(&self, id: Option<&str>, transport: &'static str, client_info: &Value) -> String {
        self.open_at(now_ms(), id, transport, client_info)
    }

    pub fn open_at(&self, now: u64, id: Option<&str>, transport: &'static str, client_info: &Value) -> String {
        let (client, version) = client_of(client_info);
        let mut g = self.inner.guard();
        g.prune(now);
        if let Some(s) = id.and_then(|id| g.find(id)) {
            s.client = client;
            s.version = version;
            s.last_activity = now;
            s.disconnected_at = None;
            return s.id.clone();
        }
        g.next_session += 1;
        let id = id.map(str::to_string).unwrap_or_else(|| format!("{transport}-{}", g.next_session));
        g.sessions.push(Session { id: id.clone(), client, version, transport, connected_at: now, last_activity: now, disconnected_at: None, calls: VecDeque::new(), total_calls: 0 });
        g.prune(now);
        id
    }

    /// A request on a session: the session's last activity. An id this registry doesn't know
    /// (the daemon restarted under a running client) becomes an "Unknown client" session.
    pub fn touch(&self, id: &str, transport: &'static str) {
        self.touch_at(now_ms(), id, transport)
    }

    pub fn touch_at(&self, now: u64, id: &str, transport: &'static str) {
        let known = {
            let mut g = self.inner.guard();
            match g.find(id) {
                Some(s) => {
                    s.last_activity = now;
                    s.disconnected_at = None;
                    true
                }
                None => false,
            }
        };
        if !known {
            self.open_at(now, Some(id), transport, &Value::Null);
        }
    }

    /// A tool call starts on a session; None when the session isn't listed.
    pub fn begin(&self, id: &str, tool: &str) -> Option<u64> {
        self.begin_at(now_ms(), id, tool)
    }

    pub fn begin_at(&self, now: u64, id: &str, tool: &str) -> Option<u64> {
        let mut g = self.inner.guard();
        g.next_call += 1;
        let call = g.next_call;
        let s = g.find(id)?;
        s.last_activity = now;
        s.total_calls += 1;
        s.calls.push_back(Call { id: call, tool: clean(tool, MAX_NAME), started: now, duration_ms: None, ok: None, error: None });
        while s.calls.len() > MAX_CALLS {
            s.calls.pop_front();
        }
        Some(call)
    }

    /// A tools/call request starts: only its `name` is read, never its `arguments`.
    pub fn begin_from_params(&self, id: &str, params: &Value) -> Option<u64> {
        let tool = params.get("name").and_then(Value::as_str).unwrap_or("?");
        self.begin(id, tool)
    }

    /// A tool call ended: how long it took, and a short error when it failed.
    pub fn finish(&self, id: &str, call: u64, ok: bool, error: Option<&str>) {
        self.finish_at(now_ms(), id, call, ok, error)
    }

    pub fn finish_at(&self, now: u64, id: &str, call: u64, ok: bool, error: Option<&str>) {
        let mut g = self.inner.guard();
        let Some(s) = g.find(id) else { return };
        s.last_activity = now;
        if let Some(c) = s.calls.iter_mut().find(|c| c.id == call) {
            c.duration_ms = Some(now.saturating_sub(c.started));
            c.ok = Some(ok);
            c.error = if ok { None } else { error.map(|e| clean(e, MAX_ERROR)).filter(|e| !e.is_empty()) };
        }
    }

    /// The session's transport closed.
    pub fn close(&self, id: &str) {
        self.close_at(now_ms(), id)
    }

    pub fn close_at(&self, now: u64, id: &str) {
        let mut g = self.inner.guard();
        if let Some(s) = g.find(id) {
            if s.disconnected_at.is_none() {
                s.disconnected_at = Some(now);
            }
            // A call still running when the client went away has no outcome.
            for c in s.calls.iter_mut().filter(|c| c.ok.is_none()) {
                c.duration_ms = Some(now.saturating_sub(c.started));
            }
        }
        g.prune(now);
    }

    /// What the window shows (`mcp.agents`): newest activity first.
    pub fn snapshot(&self) -> Value {
        self.snapshot_at(now_ms())
    }

    pub fn snapshot_at(&self, now: u64) -> Value {
        let mut g = self.inner.guard();
        g.prune(now);
        let mut list: Vec<&Session> = g.sessions.iter().collect();
        list.sort_by_key(|s| std::cmp::Reverse(s.last_activity));
        let sessions: Vec<Value> = list
            .into_iter()
            .map(|s| {
                let running = s.calls.iter().filter(|c| c.ok.is_none() && c.duration_ms.is_none()).count();
                let status = if s.disconnected_at.is_some() {
                    "disconnected"
                } else if running == 0 && now.saturating_sub(s.last_activity) > IDLE_MS {
                    "idle"
                } else {
                    "connected"
                };
                let calls: Vec<Value> = s
                    .calls
                    .iter()
                    .rev()
                    .map(|c| json!({ "tool": c.tool, "at": c.started, "durationMs": c.duration_ms, "ok": c.ok, "error": c.error }))
                    .collect();
                json!({
                    "id": s.id,
                    "client": s.client,
                    "version": s.version,
                    "transport": s.transport,
                    "status": status,
                    "connectedAt": s.connected_at,
                    "lastActivity": s.last_activity,
                    "disconnectedAt": s.disconnected_at,
                    "running": running,
                    "totalCalls": s.total_calls,
                    "calls": calls,
                })
            })
            .collect();
        json!({ "now": now, "sessions": sessions })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const T0: u64 = 1_000_000_000;

    #[test]
    fn client_info_and_unknown() {
        let r = Registry::default();
        let a = r.open_at(T0, None, "stdio", &json!({ "name": "claude-code", "version": "2.1.0" }));
        let b = r.open_at(T0, None, "http", &Value::Null);
        let c = r.open_at(T0, None, "http", &json!({ "name": "   ", "version": 3 }));
        let snap = r.snapshot_at(T0);
        let by = |id: &str| snap["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
        assert_eq!(by(&a)["client"], "claude-code");
        assert_eq!(by(&a)["version"], "2.1.0");
        assert_eq!(by(&a)["transport"], "stdio");
        assert_eq!(by(&b)["client"], UNKNOWN_CLIENT);
        assert_eq!(by(&c)["client"], UNKNOWN_CLIENT);
        assert_eq!(by(&c)["version"], "");
    }

    #[test]
    fn ring_buffer_keeps_the_last_calls_newest_first() {
        let r = Registry::default();
        let s = r.open_at(T0, None, "stdio", &json!({ "name": "cursor" }));
        for i in 0..(MAX_CALLS as u64 + 7) {
            let c = r.begin_at(T0 + i, &s, &format!("tool_{i}")).unwrap();
            r.finish_at(T0 + i + 3, &s, c, i % 2 == 0, Some("boom\nsecond line"));
        }
        let snap = r.snapshot_at(T0 + 100);
        let sess = &snap["sessions"][0];
        let calls = sess["calls"].as_array().unwrap();
        assert_eq!(calls.len(), MAX_CALLS);
        assert_eq!(sess["totalCalls"], MAX_CALLS as u64 + 7);
        assert_eq!(calls[0]["tool"], format!("tool_{}", MAX_CALLS + 6));
        assert_eq!(calls[MAX_CALLS - 1]["tool"], "tool_7");
        assert_eq!(calls[0]["durationMs"], 3);
        // tool_56 is even: ok, no error kept. tool_55 failed: the first line only.
        assert_eq!(calls[0]["ok"], true);
        assert!(calls[0]["error"].is_null());
        assert_eq!(calls[1]["ok"], false);
        assert_eq!(calls[1]["error"], "boom");
    }

    #[test]
    fn arguments_are_never_stored() {
        let r = Registry::default();
        let s = r.open_at(T0, Some("sid"), "http", &json!({ "name": "agent" }));
        let params = json!({ "name": "create_db_user", "arguments": { "user": "app", "password": "hunter2-secret", "sql": "DROP TABLE users" } });
        let c = r.begin_from_params(&s, &params).unwrap();
        r.finish(&s, c, true, None);
        let text = r.snapshot().to_string();
        assert!(text.contains("create_db_user"), "{text}");
        for secret in ["hunter2-secret", "DROP TABLE", "\"app\"", "arguments"] {
            assert!(!text.contains(secret), "{secret} stored: {text}");
        }
        // A long error is cut short.
        let c = r.begin(&s, "run_artisan").unwrap();
        r.finish(&s, c, false, Some(&"x".repeat(1000)));
        let snap = r.snapshot();
        let err = snap["sessions"][0]["calls"][0]["error"].as_str().unwrap();
        assert!(err.chars().count() <= MAX_ERROR + 1, "{}", err.len());
    }

    #[test]
    fn status_idle_disconnected_and_retention() {
        let r = Registry::default();
        let stdio = r.open_at(T0, None, "stdio", &json!({ "name": "a" }));
        let http = r.open_at(T0, Some("h1"), "http", &json!({ "name": "b" }));
        let status = |snap: &Value, id: &str| snap["sessions"].as_array().unwrap().iter().find(|s| s["id"] == id).map(|s| s["status"].as_str().unwrap().to_string());
        let s = r.snapshot_at(T0 + 1000);
        assert_eq!(status(&s, &stdio).as_deref(), Some("connected"));
        // A running call keeps it "connected" past the idle mark.
        let c = r.begin_at(T0, &stdio, "apply").unwrap();
        let s = r.snapshot_at(T0 + IDLE_MS + 1);
        assert_eq!(status(&s, &stdio).as_deref(), Some("connected"));
        assert_eq!(s["sessions"].as_array().unwrap().iter().find(|x| x["id"] == stdio).unwrap()["running"], 1);
        assert_eq!(status(&s, &http).as_deref(), Some("idle"));
        r.finish_at(T0 + 10, &stdio, c, true, None);
        assert_eq!(status(&r.snapshot_at(T0 + IDLE_MS + 11), &stdio).as_deref(), Some("idle"));
        // stdio: idle until its connection closes. http: gone after HTTP_GONE_MS.
        let s = r.snapshot_at(T0 + HTTP_GONE_MS + 1);
        assert_eq!(status(&s, &stdio).as_deref(), Some("idle"));
        assert_eq!(status(&s, &http).as_deref(), Some("disconnected"));
        r.close_at(T0 + HTTP_GONE_MS + 2, &stdio);
        assert_eq!(status(&r.snapshot_at(T0 + HTTP_GONE_MS + 3), &stdio).as_deref(), Some("disconnected"));
        // Kept an hour after disconnecting, then dropped.
        let s = r.snapshot_at(T0 + HTTP_GONE_MS + KEEP_GONE_MS);
        assert!(status(&s, &stdio).is_some());
        let s = r.snapshot_at(T0 + HTTP_GONE_MS + KEEP_GONE_MS + 10);
        assert!(status(&s, &stdio).is_none() && status(&s, &http).is_none(), "{s}");
        // A request on an unknown id (daemon restarted): an "Unknown client" session.
        r.touch_at(T0, "lost", "http");
        assert_eq!(r.snapshot_at(T0)["sessions"][0]["client"], UNKNOWN_CLIENT);
    }

    #[test]
    fn disconnected_sessions_are_capped() {
        let r = Registry::default();
        for i in 0..(MAX_GONE as u64 + 5) {
            let s = r.open_at(T0 + i, None, "stdio", &json!({ "name": format!("c{i}") }));
            r.close_at(T0 + i, &s);
        }
        let snap = r.snapshot_at(T0 + 100);
        let list = snap["sessions"].as_array().unwrap();
        assert_eq!(list.len(), MAX_GONE);
        assert_eq!(list[0]["client"], format!("c{}", MAX_GONE + 4));
        for i in 0..(MAX_LIVE + 3) {
            r.open_at(T0 + 200 + i as u64, None, "http", &Value::Null);
        }
        let live = r.snapshot_at(T0 + 300)["sessions"].as_array().unwrap().iter().filter(|s| s["status"] != "disconnected").count();
        assert_eq!(live, MAX_LIVE);
    }
}
