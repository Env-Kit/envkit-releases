//! The Mail page talks to Mailpit through the daemon (its API is on 127.0.0.1 and a
//! webview page can't reach it cross-origin). Only these calls are forwarded, each to
//! a fixed `/api/v1` path; a message id is checked before it becomes part of a URL.

use serde_json::{json, Value};

fn base(port: u16) -> String {
    format!("http://127.0.0.1:{port}/api/v1")
}

fn check_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(format!("invalid message id {id:?}"))
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(10)).build()
}

fn read(r: Result<ureq::Response, ureq::Error>) -> Result<Option<Value>, String> {
    match r {
        Ok(resp) => {
            let text = resp.into_string().map_err(|e| e.to_string())?;
            Ok(Some(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) }))
        }
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(code, resp)) => Err(format!("Mailpit {code}: {}", resp.into_string().unwrap_or_default().trim())),
        Err(e) => Err(unreachable(&e.to_string())),
    }
}

/// The error for a call that got no answer. A read that timed out means Mailpit took the
/// connection but sent nothing for the whole timeout: its process is up but stuck (busy or
/// huge mailbox, suspended), and only a restart helps, so the message says so. It keeps the
/// "Mailpit isn't answering: " prefix that engine::lost_server keys on (which adds whether the
/// port answers and keeps it reported). A real message (os error 10060;
/// 1.0.12, macOS, "timed out reading response").
fn unreachable(e: &str) -> String {
    let low = e.to_ascii_lowercase();
    if low.contains("timed out") || low.contains("os error 10060") {
        format!("Mailpit isn't answering: it accepted the connection but sent nothing back, so it looks stuck. Restart Mailpit in Services. ({e})")
    } else {
        format!("Mailpit isn't answering: {e}")
    }
}

pub fn list(port: u16, query: Option<&str>, start: usize, limit: usize) -> Result<Value, String> {
    let q = query.map(str::trim).filter(|q| !q.is_empty());
    let path = if q.is_some() { "search" } else { "messages" };
    let mut req = agent().get(&format!("{}/{path}", base(port))).query("start", &start.to_string()).query("limit", &limit.clamp(1, 1000).to_string());
    if let Some(q) = q {
        req = req.query("query", q);
    }
    Ok(read(req.call())?.unwrap_or_else(|| json!({ "total": 0, "unread": 0, "messages": [] })))
}

/// null when Mailpit no longer has the message (deleted since the list was read).
pub fn get(port: u16, id: &str) -> Result<Value, String> {
    check_id(id)?;
    Ok(read(agent().get(&format!("{}/message/{id}", base(port))).call())?.unwrap_or(Value::Null))
}

pub fn headers(port: u16, id: &str) -> Result<Value, String> {
    check_id(id)?;
    Ok(read(agent().get(&format!("{}/message/{id}/headers", base(port))).call())?.unwrap_or_else(|| json!({})))
}

/// Empty `ids` = every message.
pub fn mark_read(port: u16, ids: &[String]) -> Result<Value, String> {
    ids.iter().try_for_each(|i| check_id(i))?;
    let body = if ids.is_empty() { json!({ "Read": true }) } else { json!({ "IDs": ids, "Read": true }) };
    Ok(read(agent().put(&format!("{}/messages", base(port))).send_json(body))?.unwrap_or(Value::Null))
}

/// Empty `ids` = the whole inbox.
pub fn delete(port: u16, ids: &[String]) -> Result<Value, String> {
    ids.iter().try_for_each(|i| check_id(i))?;
    let body = if ids.is_empty() { json!({}) } else { json!({ "IDs": ids }) };
    Ok(read(agent().delete(&format!("{}/messages", base(port))).send_json(body))?.unwrap_or(Value::Null))
}

/// Electron's readMailpitNotify: `{ notify }` in mailpit.json, on unless it says false (a
/// missing or unreadable file is on). EnvKit's data folder holds it here (Electron: userData).
pub fn read_notify(data_root: &std::path::Path) -> bool {
    std::fs::read_to_string(data_root.join("mailpit.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_none_or(|v| v["notify"] != Value::Bool(false))
}

/// writeMailpitNotify: best effort, as in Electron.
pub fn write_notify(data_root: &std::path::Path, on: bool) {
    let _ = crate::base::atomic::write_atomic(&data_root.join("mailpit.json"), json!({ "notify": on }).to_string().as_bytes());
}

/// A message id the window may ask to open (the same check as every other id).
pub fn valid_id(id: &str) -> Result<(), String> {
    check_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notify_preference_is_on_unless_saved_off() {
        let d = tempfile::tempdir().unwrap();
        assert!(read_notify(d.path()));
        write_notify(d.path(), false);
        assert!(!read_notify(d.path()));
        assert_eq!(std::fs::read_to_string(d.path().join("mailpit.json")).unwrap(), r#"{"notify":false}"#);
        write_notify(d.path(), true);
        assert!(read_notify(d.path()));
        std::fs::write(d.path().join("mailpit.json"), "not json").unwrap();
        assert!(read_notify(d.path()));
    }

    #[test]
    fn a_stalled_mailpit_says_to_restart_it() {
        // On macOS, verbatim after "Mailpit isn't answering: http://…?… ".
        let mac = "Network Error: Network Error: Error encountered in the status line: timed out reading response";
        let m = unreachable(mac);
        assert!(m.starts_with("Mailpit isn't answering: "), "{m}");
        assert!(m.contains("Restart Mailpit in Services"), "{m}");
        assert!(m.contains(mac), "{m}");
        // On Windows: WSAETIMEDOUT.
        assert!(unreachable("Network Error: A connection attempt failed (os error 10060)").contains("Restart Mailpit"));
        // Nothing listening is not a stall: the plain message stays.
        let refused = "Connection Failed: Connect error: Connection refused (os error 61)";
        assert_eq!(unreachable(refused), format!("Mailpit isn't answering: {refused}"));
    }

    #[test]
    fn a_listener_that_never_answers_is_reported_as_stuck() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        // Accept, then say nothing until the client gave up.
        let hold = std::thread::spawn(move || {
            let conn = l.accept();
            std::thread::sleep(std::time::Duration::from_secs(2));
            drop(conn);
        });
        let agent = ureq::AgentBuilder::new().timeout(std::time::Duration::from_millis(500)).build();
        let err = read(agent.get(&format!("{}/messages", base(port))).call()).unwrap_err();
        assert!(err.contains("Restart Mailpit in Services"), "{err}");
        let _ = hold.join();
    }

    #[test]
    fn ids_never_change_the_path() {
        for bad in ["", "../../x", "a/b", "a?b", "a b", &"x".repeat(65)] {
            assert!(get(1, bad).is_err(), "{bad:?}");
        }
        assert!(delete(1, &["ok".into(), "../x".into()]).unwrap_err().contains("invalid"));
    }
}
