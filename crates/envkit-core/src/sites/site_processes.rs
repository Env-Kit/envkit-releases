//! A site's custom processes (Electron's site-processes/custom.ts): long-running commands
//! the user defines per site (a queue worker of another framework, a websocket server, a
//! file watcher). Stored as Electron stores them: `{id, label, enabled, command, cwd?,
//! restart, env?}`.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::settings::manifest::Restart;

const MAX_LABEL: usize = 40;
const MAX_COMMAND: usize = 1000;
const RESTARTS: [&str; 3] = ["always", "on-failure", "never"];

/// nextSiteProcessLabel: the first free "Process N" (case-insensitive).
pub fn next_label(taken: &[String]) -> String {
    let taken: HashSet<String> = taken.iter().map(|l| l.trim().to_lowercase()).collect();
    (1..).map(|n| format!("Process {n}")).find(|c| !taken.contains(&c.to_lowercase())).unwrap_or_default()
}

/// PROCESS_LABEL_RE: starts with a letter or digit; then letters, marks, digits, space and
/// `_ . - ( ) [ ] & + , # @ ! / '`.
pub(crate) fn label_ok(label: &str) -> bool {
    let mut chars = label.chars();
    let Some(first) = chars.next() else { return false };
    first.is_alphanumeric()
        && chars.all(|c| c.is_alphanumeric() || is_mark(c) || " _.-()[]&+,#@!/'".contains(c))
}

/// Unicode combining marks (\p{M}) in the ranges a label realistically uses.
fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05C7 | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06ED | 0x0900..=0x0903 | 0x093A..=0x094F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

fn cwd_outside(cwd: &str) -> String {
    format!("Process working folder \"{cwd}\" is outside the site folder — use a path relative to the site root (e.g. \"frontend\").")
}

/// assertCwdStaysInsideSite: None for the root; an absolute path or one that climbs out of
/// the root is refused; backslashes become slashes.
pub fn cwd_inside(cwd: Option<&str>) -> Result<Option<String>, String> {
    let Some(trimmed) = cwd.map(str::trim).filter(|c| !c.is_empty() && *c != "." && *c != "./") else { return Ok(None) };
    let unified = trimmed.replace('\\', "/");
    if Path::new(trimmed).is_absolute() || unified.starts_with('/') || (unified.len() > 1 && unified.as_bytes()[1] == b':') {
        return Err(cwd_outside(trimmed));
    }
    let mut depth = 0i32;
    for part in unified.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return Err(cwd_outside(trimmed));
                }
            }
            _ => depth += 1,
        }
    }
    Ok(Some(unified))
}

/// relativizeProcessCwd: an absolute folder inside the site root becomes the relative form
/// the list stores; anything else is returned unchanged for [`normalize`] to judge.
pub fn relativize_cwd(root: &Path, cwd: &Value) -> Value {
    let Some(c) = cwd.as_str().map(str::trim).filter(|c| !c.is_empty() && Path::new(c).is_absolute()) else { return cwd.clone() };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    match canon(Path::new(c)).strip_prefix(canon(root)) {
        Ok(rel) if rel.as_os_str().is_empty() => json!("."),
        Ok(rel) => json!(rel.components().filter_map(|p| match p {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        }).collect::<Vec<_>>().join("/")),
        Err(_) => cwd.clone(),
    }
}

fn new_id() -> String {
    crate::sites::queue_workers::new_id()
}

fn normalize_env(raw: &Value) -> Result<Option<Map<String, Value>>, String> {
    let Some(o) = raw.as_object() else { return Ok(None) };
    let mut out = Map::new();
    for (k, v) in o {
        let key = k.trim();
        if key.is_empty() {
            continue;
        }
        let v = v.as_str().ok_or_else(|| format!("Process env \"{key}\" must be a string"))?;
        if v.contains(['\r', '\n', '\0']) {
            return Err(format!("Process env \"{key}\" must not contain newlines"));
        }
        out.insert(key.to_string(), json!(v));
    }
    Ok((!out.is_empty()).then_some(out))
}

/// normalizeSiteProcesses: validated and filled in before it is saved.
pub fn normalize(processes: &[Value]) -> Result<Vec<Value>, String> {
    let (mut labels, mut ids) = (Vec::<String>::new(), HashSet::<String>::new());
    let mut out = vec![];
    for raw in processes.iter().filter(|p| p.is_object()) {
        let label = raw["label"].as_str().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).unwrap_or_else(|| next_label(&labels));
        if label.chars().count() > MAX_LABEL {
            return Err(format!("Process label must be ≤{MAX_LABEL} characters"));
        }
        if !label_ok(&label) {
            return Err(format!("Invalid process label \"{label}\" — start with a letter or digit, and don't use : \" < > \\ | or line breaks"));
        }
        if labels.iter().any(|l| l.to_lowercase() == label.to_lowercase()) {
            return Err(format!("Duplicate process label: {label}"));
        }
        labels.push(label.clone());
        let id = raw["id"].as_str().map(str::trim).filter(|i| !i.is_empty()).map(str::to_string).unwrap_or_else(new_id);
        if !ids.insert(id.clone()) {
            return Err(format!("Duplicate process id: {id}"));
        }
        let command = raw["command"].as_str().unwrap_or_default().trim().to_string();
        if command.is_empty() {
            return Err("Process command cannot be empty".into());
        }
        if command.contains(['\r', '\n']) {
            return Err("Process command must not contain newlines".into());
        }
        if command.chars().count() > MAX_COMMAND {
            return Err(format!("Process command must be ≤{MAX_COMMAND} characters"));
        }
        let cwd = cwd_inside(raw["cwd"].as_str())?;
        let restart = raw["restart"].as_str().map(str::trim).filter(|r| RESTARTS.contains(r)).unwrap_or("always");
        let mut p = json!({ "id": id, "label": label, "enabled": raw["enabled"] == true, "command": command, "restart": restart });
        if let Some(c) = cwd {
            p["cwd"] = json!(c);
        }
        if let Some(env) = normalize_env(&raw["env"])? {
            p["env"] = Value::Object(env);
        }
        out.push(p);
    }
    Ok(out)
}

pub fn restart_policy(p: &Value) -> Restart {
    match p["restart"].as_str() {
        Some("on-failure") => Restart::OnFailure,
        Some("never") => Restart::Never,
        _ => Restart::Always,
    }
}

/// customProcessSignature: what makes a running process restart when it changes.
pub fn signature(php: Option<&str>, p: &Value) -> String {
    json!({
        "php": php.unwrap_or_default(),
        "command": p["command"].as_str().unwrap_or_default(),
        "cwd": p["cwd"].as_str().unwrap_or("."),
        "restart": p["restart"].as_str().unwrap_or("always"),
        "enabled": p["enabled"] == true,
        "env": p.get("env").cloned().unwrap_or(Value::Null),
    })
    .to_string()
}

/// unchangedProcessIds: processes a save left as they were (a new label doesn't count). One
/// stopped by hand stays stopped through such a save (#189).
pub fn unchanged_ids(php: Option<&str>, before: &[Value], after: &[Value]) -> HashSet<String> {
    after
        .iter()
        .filter(|p| before.iter().any(|b| b["id"] == p["id"] && signature(php, b) == signature(php, p)))
        .filter_map(|p| p["id"].as_str().map(str::to_string))
        .collect()
}

/// resolveCustomProcessCwd plus the spawn-time check that the folder exists.
pub fn resolve_cwd(root: &Path, label: &str, cwd: Option<&str>) -> Result<PathBuf, String> {
    let dir = match cwd_inside(cwd)? {
        Some(rel) => root.join(rel),
        None => root.to_path_buf(),
    };
    if !dir.is_dir() {
        return Err(format!("The working folder of process \"{label}\" does not exist: {}. Create it or change the process's folder.", dir.display()));
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_fills_in_and_refuses_like_electron() {
        let out = normalize(&[json!({ "command": " node ws.js ", "enabled": true, "cwd": "./" }), json!({ "label": "Watcher", "command": "npm run watch", "restart": "bogus", "cwd": "frontend\\app", "env": { " A ": "1", "": "x" } })]).unwrap();
        assert_eq!(out[0]["label"], "Process 1");
        assert_eq!(out[0]["command"], "node ws.js");
        assert_eq!(out[0]["id"].as_str().unwrap().len(), 8);
        assert!(out[0].get("cwd").is_none());
        assert_eq!((out[1]["restart"].clone(), out[1]["cwd"].clone(), out[1]["enabled"].clone()), (json!("always"), json!("frontend/app"), json!(false)));
        assert_eq!(out[1]["env"], json!({ "A": "1" }));
        let err = |v: Value| normalize(&[v]).unwrap_err();
        assert_eq!(err(json!({ "command": "" })), "Process command cannot be empty");
        assert_eq!(err(json!({ "command": "a\nb" })), "Process command must not contain newlines");
        assert!(err(json!({ "command": "x", "cwd": "../up" })).starts_with("Process working folder \"../up\" is outside"));
        assert!(err(json!({ "command": "x", "cwd": "/etc" })).contains("outside the site folder"));
        assert!(err(json!({ "command": "x", "label": "a:b" })).starts_with("Invalid process label \"a:b\""));
        assert_eq!(err(json!({ "command": "x", "env": { "A": 1 } })), "Process env \"A\" must be a string");
        assert!(normalize(&[json!({ "command": "x", "label": "Cabal (nanobot)" }), json!({ "command": "y", "label": "Nhắc tôi API & reminders" })]).is_ok());
        let dup = normalize(&[json!({ "command": "x", "label": "Web" }), json!({ "command": "y", "label": "web" })]).unwrap_err();
        assert_eq!(dup, "Duplicate process label: web");
        let dup = normalize(&[json!({ "command": "x", "id": "a" }), json!({ "command": "y", "id": "a" })]).unwrap_err();
        assert_eq!(dup, "Duplicate process id: a");
        assert_eq!(next_label(&["Process 1".into(), "process 2".into()]), "Process 3");
    }

    #[test]
    fn cwd_inside_the_root_is_kept_relative() {
        let root = std::env::temp_dir().join(format!("ek-proc-{}", std::process::id()));
        std::fs::create_dir_all(root.join("web")).unwrap();
        assert_eq!(relativize_cwd(&root, &json!(root.join("web").to_string_lossy())), json!("web"));
        assert_eq!(relativize_cwd(&root, &json!(root.to_string_lossy())), json!("."));
        assert_eq!(relativize_cwd(&root, &json!("web")), json!("web"));
        let elsewhere = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(relativize_cwd(&root, &json!(elsewhere)), json!(elsewhere));
        assert_eq!(resolve_cwd(&root, "W", Some("web")).unwrap(), root.join("web"));
        assert!(resolve_cwd(&root, "W", Some("gone")).unwrap_err().starts_with("The working folder of process \"W\" does not exist"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_changed_process_is_restarted() {
        let a = json!({ "id": "a", "label": "A", "enabled": true, "command": "x", "restart": "always" });
        let b = json!({ "id": "b", "label": "B", "enabled": true, "command": "y", "restart": "always" });
        let mut renamed = a.clone();
        renamed["label"] = json!("Renamed");
        let mut edited = b.clone();
        edited["command"] = json!("z");
        assert_eq!(unchanged_ids(Some("8.4"), &[a, b], &[renamed, edited]), HashSet::from(["a".to_string()]));
        assert_eq!(restart_policy(&json!({ "restart": "on-failure" })), Restart::OnFailure);
    }
}
