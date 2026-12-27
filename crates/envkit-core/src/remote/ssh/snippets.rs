//! Saved command snippets for the SSH terminal (Servers → terminal → Snippets, Ctrl+Shift+P):
//! `<data>/ssh/snippets.json`, next to sessions.json and never inside it, so an older build that
//! rewrites sessions.json can't drop them.
//!
//! A snippet is plain text the window types into a tab (paste, and Enter when "run" is on). Its
//! `{{name}}` / `{{name:default}}` variables are filled in by the window (lib/ssh-snippets.ts);
//! nothing here reads or runs them. Window-only like every `ssh.*` op: MCP never sees them.
//!
//! A file that can't be read as JSON is left alone: every change is refused until the user fixes
//! or removes it (a save never overwrites snippets it couldn't read).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::base::sync::Lock;

/// Name length, in characters.
pub const MAX_NAME: usize = 80;
/// Body size, in bytes (the terminal sends it in 16 KB pieces; one is enough for a snippet).
pub const MAX_BODY: usize = 16 * 1024;
pub const MAX_DESCRIPTION: usize = 200;
const MAX_GROUP: usize = 60;
/// More than anyone types by hand; keeps a runaway import from growing the file.
pub const MAX_SNIPPETS: usize = 2000;

/// Where a snippet is offered: every tab, the tabs of one session group, or one session's tabs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Scope {
    Global,
    Group {
        group: String,
    },
    Session {
        #[serde(rename = "sessionId")]
        session_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub scope: Scope,
    /// Press Enter after inserting (the picker's Enter runs it; Ctrl+Enter only inserts).
    #[serde(default)]
    pub run: bool,
    /// Unix seconds of the last save.
    #[serde(default)]
    pub updated: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetsFile {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub snippets: Vec<Snippet>,
}

pub fn file(data_root: &Path) -> PathBuf {
    super::dir(data_root).join("snippets.json")
}

fn lock() -> &'static Mutex<()> {
    static L: Mutex<()> = Mutex::new(());
    &L
}

const UNREADABLE: &str = "The snippets file (ssh/snippets.json in EnvKit's data folder) can't be read. Fix or remove it, then try again.";

/// The file, or an empty list when there is none yet. An unreadable file is an error, never an
/// empty list (a save would overwrite it).
pub fn load(data_root: &Path) -> Result<SnippetsFile, String> {
    match std::fs::read_to_string(file(data_root)) {
        Ok(t) if t.trim().is_empty() => Ok(SnippetsFile::default()),
        Ok(t) => serde_json::from_str(&t).map_err(|_| UNREADABLE.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SnippetsFile::default()),
        Err(e) => Err(format!("Could not read the snippets ({e}).")),
    }
}

fn save(data_root: &Path, f: &SnippetsFile) -> Result<(), String> {
    let path = file(data_root);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Could not save the snippets: {e}"))?;
    }
    let mut f = f.clone();
    f.version = 1;
    let text = serde_json::to_string_pretty(&f).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic_mode(&path, text.as_bytes(), Some(0o600)).map_err(|e| format!("Could not save the snippets: {e}"))
}

/// Reads the file and changes it under the lock; nothing is written when `f` fails or the file
/// couldn't be read.
pub fn update<T>(data_root: &Path, f: impl FnOnce(&mut SnippetsFile) -> Result<T, String>) -> Result<T, String> {
    let _g = lock().guard();
    let mut file = load(data_root)?;
    let out = f(&mut file)?;
    save(data_root, &file)?;
    Ok(out)
}

pub fn new_id() -> String {
    format!("n{}", crate::base::broker_protocol::random_hex(8))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn valid_id(i: &str) -> bool {
    !i.is_empty() && i.len() <= 40 && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The snippet the window sent, checked and cleaned. `id` empty or missing: a new snippet. The
/// body keeps its text as typed, with Windows line ends made `\n`.
pub fn from_input(v: &Value) -> Result<Snippet, String> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let name = s("name").trim().to_string();
    if name.is_empty() {
        return Err("Give the snippet a name.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("Use a shorter name ({MAX_NAME} characters at most)."));
    }
    let body = s("body").replace("\r\n", "\n").replace('\r', "\n");
    if body.trim().is_empty() {
        return Err("Write the command the snippet types.".into());
    }
    if body.len() > MAX_BODY {
        return Err("The command is too long (16 KB at most).".into());
    }
    let description = Some(s("description").trim().to_string()).filter(|d| !d.is_empty());
    if description.as_ref().is_some_and(|d| d.chars().count() > MAX_DESCRIPTION) {
        return Err(format!("Use a shorter description ({MAX_DESCRIPTION} characters at most)."));
    }
    let scope = scope_from(v.get("scope"))?;
    let id = Some(s("id")).filter(|i| valid_id(i)).unwrap_or_else(new_id);
    Ok(Snippet { id, name, body, description, scope, run: v.get("run").and_then(Value::as_bool).unwrap_or(false), updated: now() })
}

fn scope_from(v: Option<&Value>) -> Result<Scope, String> {
    let Some(v) = v.filter(|v| !v.is_null()) else { return Ok(Scope::Global) };
    let kind = v.get("kind").and_then(Value::as_str).unwrap_or("");
    let field = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    match kind {
        "global" => Ok(Scope::Global),
        "group" => {
            let group = field("group");
            if group.is_empty() || group.chars().count() > MAX_GROUP {
                return Err("Pick the session group the snippet is for.".into());
            }
            Ok(Scope::Group { group })
        }
        "session" => {
            let session_id = field("sessionId");
            if !valid_id(&session_id) {
                return Err("Pick the session the snippet is for.".into());
            }
            Ok(Scope::Session { session_id })
        }
        _ => Err("Pick where the snippet is offered.".into()),
    }
}

/// Adds or replaces (same id) a snippet.
pub fn upsert(data_root: &Path, s: Snippet) -> Result<Snippet, String> {
    update(data_root, |f| {
        if let Some(old) = f.snippets.iter_mut().find(|x| x.id == s.id) {
            *old = s.clone();
        } else {
            if f.snippets.len() >= MAX_SNIPPETS {
                return Err(format!("There are already {MAX_SNIPPETS} snippets: delete some first."));
            }
            f.snippets.push(s.clone());
        }
        Ok(s)
    })
}

pub fn remove(data_root: &Path, id: &str) -> Result<bool, String> {
    update(data_root, |f| {
        let n = f.snippets.len();
        f.snippets.retain(|s| s.id != id);
        Ok(f.snippets.len() != n)
    })
}

/// A session was deleted: its own snippets go with it. How many were removed; the file is not
/// touched (or created) when there were none.
pub fn remove_for_session(data_root: &Path, session_id: &str) -> Result<usize, String> {
    let mine = |s: &Snippet| matches!(&s.scope, Scope::Session { session_id: id } if id == session_id);
    if !file(data_root).exists() || !load(data_root)?.snippets.iter().any(mine) {
        return Ok(0);
    }
    update(data_root, |f| {
        let n = f.snippets.len();
        f.snippets.retain(|s| !mine(s));
        Ok(n - f.snippets.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(name: &str, body: &str) -> Value {
        json!({ "name": name, "body": body })
    }

    #[test]
    fn round_trip_keeps_every_field() {
        let d = tempfile::tempdir().unwrap();
        let s = from_input(&json!({ "name": " Tail nginx ", "body": "tail -f /var/log/nginx/{{site:error}}.log\r\n", "description": "Follow a log", "scope": { "kind": "group", "group": "Prod" }, "run": true })).unwrap();
        assert_eq!(s.name, "Tail nginx");
        assert_eq!(s.body, "tail -f /var/log/nginx/{{site:error}}.log\n");
        assert_eq!(s.scope, Scope::Group { group: "Prod".into() });
        assert!(s.run && s.id.starts_with('n') && s.updated > 0);
        upsert(d.path(), s.clone()).unwrap();
        let f = load(d.path()).unwrap();
        assert_eq!(f.version, 1);
        assert_eq!(f.snippets, vec![s.clone()]);
        // The JSON the window reads: camelCase, the scope tagged by kind.
        let text = std::fs::read_to_string(file(d.path())).unwrap();
        assert!(text.contains("\"kind\": \"group\""), "{text}");
        // Same id replaces.
        let mut changed = s.clone();
        changed.name = "Tail".into();
        upsert(d.path(), changed).unwrap();
        assert_eq!(load(d.path()).unwrap().snippets.len(), 1);
        assert_eq!(load(d.path()).unwrap().snippets[0].name, "Tail");
        assert!(remove(d.path(), &s.id).unwrap());
        assert!(!remove(d.path(), &s.id).unwrap());
        assert!(load(d.path()).unwrap().snippets.is_empty());
    }

    #[test]
    fn session_scope_serializes_as_session_id() {
        let s = from_input(&json!({ "name": "a", "body": "ls", "scope": { "kind": "session", "sessionId": "s0123abcd" } })).unwrap();
        assert_eq!(s.scope, Scope::Session { session_id: "s0123abcd".into() });
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["scope"], json!({ "kind": "session", "sessionId": "s0123abcd" }));
        assert!(v.get("description").is_none());
    }

    #[test]
    fn limits_are_enforced() {
        assert!(from_input(&input("", "ls")).is_err());
        assert!(from_input(&input("   ", "ls")).is_err());
        assert!(from_input(&input(&"x".repeat(MAX_NAME), "ls")).is_ok());
        assert!(from_input(&input(&"x".repeat(MAX_NAME + 1), "ls")).is_err());
        assert!(from_input(&input("a", "")).is_err());
        assert!(from_input(&input("a", " \n ")).is_err());
        assert!(from_input(&input("a", &"x".repeat(MAX_BODY))).is_ok());
        assert!(from_input(&input("a", &"x".repeat(MAX_BODY + 1))).is_err());
        assert!(from_input(&json!({ "name": "a", "body": "ls", "description": "d".repeat(MAX_DESCRIPTION + 1) })).is_err());
        // An id that isn't ours is replaced by a new one.
        let s = from_input(&json!({ "id": "../../etc", "name": "a", "body": "ls" })).unwrap();
        assert!(s.id.starts_with('n') && s.id != "../../etc");
        let s = from_input(&json!({ "id": "n1234", "name": "a", "body": "ls" })).unwrap();
        assert_eq!(s.id, "n1234");
    }

    #[test]
    fn scope_is_validated() {
        let sc = |v: Value| from_input(&json!({ "name": "a", "body": "ls", "scope": v })).map(|s| s.scope);
        assert_eq!(sc(Value::Null).unwrap(), Scope::Global);
        assert_eq!(sc(json!({ "kind": "global" })).unwrap(), Scope::Global);
        assert!(sc(json!({ "kind": "group", "group": " " })).is_err());
        assert!(sc(json!({ "kind": "group", "group": "g".repeat(61) })).is_err());
        assert!(sc(json!({ "kind": "session" })).is_err());
        assert!(sc(json!({ "kind": "session", "sessionId": "a b" })).is_err());
        assert!(sc(json!({ "kind": "everywhere" })).is_err());
        assert!(sc(json!("global")).is_err());
    }

    #[test]
    fn deleting_a_session_removes_its_snippets_only() {
        let d = tempfile::tempdir().unwrap();
        // No file: nothing is created.
        assert_eq!(remove_for_session(d.path(), "s1").unwrap(), 0);
        assert!(!file(d.path()).exists());
        let mk = |name: &str, scope: Value| upsert(d.path(), from_input(&json!({ "name": name, "body": "ls", "scope": scope })).unwrap()).unwrap();
        mk("mine", json!({ "kind": "session", "sessionId": "s1" }));
        mk("other", json!({ "kind": "session", "sessionId": "s2" }));
        mk("global", json!({ "kind": "global" }));
        mk("group", json!({ "kind": "group", "group": "s1" }));
        assert_eq!(remove_for_session(d.path(), "s1").unwrap(), 1);
        let names: Vec<String> = load(d.path()).unwrap().snippets.into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["other", "global", "group"]);
        assert_eq!(remove_for_session(d.path(), "s1").unwrap(), 0);
    }

    #[test]
    fn a_corrupt_file_is_never_overwritten() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(super::super::dir(d.path())).unwrap();
        std::fs::write(file(d.path()), "{ not json").unwrap();
        assert!(load(d.path()).is_err());
        assert!(upsert(d.path(), from_input(&input("a", "ls")).unwrap()).is_err());
        assert!(remove(d.path(), "n1").is_err());
        assert!(remove_for_session(d.path(), "s1").is_err());
        assert_eq!(std::fs::read_to_string(file(d.path())).unwrap(), "{ not json");
    }

    #[test]
    fn unknown_fields_and_missing_flags_are_tolerated() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(super::super::dir(d.path())).unwrap();
        std::fs::write(file(d.path()), r#"{"version":1,"future":true,"snippets":[{"id":"n1","name":"a","body":"ls","scope":{"kind":"global"},"later":1}]}"#).unwrap();
        let f = load(d.path()).unwrap();
        assert_eq!(f.snippets.len(), 1);
        assert!(!f.snippets[0].run);
    }
}
