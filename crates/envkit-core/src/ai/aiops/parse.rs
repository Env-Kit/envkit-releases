//! Parsers for the agents' streamed JSON output (Electron's ai-ops/agent/parse.ts): Claude Code
//! (`--output-format stream-json`), Codex (`exec --json`) and OpenCode (`run --format json`).
//! Each line becomes activity for the run log, a final message, or an error.

use regex::Regex;
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LineEvent {
    pub activity: Vec<(String, String)>,
    /// Final assistant text (end of the run).
    pub final_text: Option<String>,
    pub error: Option<String>,
}

const MAX_TEXT: usize = 220;

fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Whitespace collapsed, trimmed, cut at 220 characters with an ellipsis.
pub fn short(v: &Value) -> String {
    short_str(&text_of(v))
}

pub fn short_str(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > MAX_TEXT {
        let cut: String = s.chars().take(MAX_TEXT - 1).collect();
        format!("{cut}…")
    } else {
        s
    }
}

fn act(verb: &str, text: String) -> (String, String) {
    (verb.to_string(), text)
}

fn claude_tool(name: &str, input: &Value) -> (String, String) {
    let file = [&input["file_path"], &input["path"], &input["notebook_path"]].into_iter().find(|v| !v.is_null()).cloned().unwrap_or(Value::Null);
    match name {
        "Read" => act("read", short(&file)),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => act("edit", short(&file)),
        "Bash" => act("run", short(&input["command"])),
        "Grep" | "Glob" => act("search", short(&input["pattern"])),
        _ => act("tool", short_str(name)),
    }
}

fn not_logged_in(text: &str) -> bool {
    let l = text.to_lowercase();
    l.contains("not logged in") || l.contains("please run /login")
}

fn claude_error(text: &str) -> String {
    if not_logged_in(text) {
        return "Claude Code is not logged in. Open a terminal, run `claude`, and use /login — then try again.".into();
    }
    short_str(text)
}

pub fn parse_claude_line(line: &str) -> LineEvent {
    let Ok(d) = serde_json::from_str::<Value>(line) else { return LineEvent::default() };
    match d["type"].as_str() {
        Some("assistant") => {
            let mut activity = vec![];
            for c in d["message"]["content"].as_array().into_iter().flatten() {
                if c["type"] == "tool_use" {
                    activity.push(claude_tool(&text_of(&c["name"]), &c["input"]));
                } else if c["type"] == "text" && !text_of(&c["text"]).trim().is_empty() {
                    activity.push(act("think", short(&c["text"])));
                }
            }
            LineEvent { activity, ..Default::default() }
        }
        Some("result") => {
            let text = text_of(&d["result"]);
            let invalid_key = text.to_lowercase().contains("invalid api key");
            if d["is_error"].as_bool().unwrap_or(false) || not_logged_in(&text) || invalid_key {
                let msg = if text.is_empty() { d["subtype"].as_str().map(str::to_string).unwrap_or_else(|| "Claude Code failed".into()) } else { text };
                return LineEvent { error: Some(claude_error(&msg)), ..Default::default() };
            }
            LineEvent { final_text: Some(text), ..Default::default() }
        }
        _ => LineEvent::default(),
    }
}

/// Codex wraps API errors as JSON strings; pull out the human message.
pub fn codex_error(raw: &str) -> String {
    let msg = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|j| j["error"]["message"].as_str().or(j["message"].as_str()).map(str::to_string))
        .unwrap_or_else(|| raw.to_string());
    if msg.to_lowercase().contains("model is not supported") {
        return format!("{} Pick a supported model for Codex in AI → Connect.", short_str(&msg));
    }
    short_str(&msg)
}

/// `/bin/zsh -lc 'cmd'` → `cmd`.
fn strip_shell(cmd: &str) -> String {
    let re = Regex::new(r#"^\S*(?:sh|zsh|bash|pwsh|powershell)(?:\.exe)?\s+-\w*c\s+(['"])([\s\S]*)(['"])$"#).ok();
    if let Some(c) = re.and_then(|r| r.captures(cmd)) {
        if c.get(1).map(|m| m.as_str()) == c.get(3).map(|m| m.as_str()) {
            return c.get(2).map(|m| m.as_str().to_string()).unwrap_or_default();
        }
    }
    cmd.to_string()
}

pub fn parse_codex_line(line: &str) -> LineEvent {
    let Ok(d) = serde_json::from_str::<Value>(line) else { return LineEvent::default() };
    let item = &d["item"];
    match d["type"].as_str() {
        Some("item.started") if item["type"] == "command_execution" => LineEvent { activity: vec![act("run", short_str(&strip_shell(&text_of(&item["command"]))))], ..Default::default() },
        Some("item.completed") if item.is_object() => match item["type"].as_str() {
            Some("file_change") => LineEvent { activity: item["changes"].as_array().into_iter().flatten().map(|c| act("edit", short(&c["path"]))).collect(), ..Default::default() },
            Some("agent_message") => LineEvent { activity: vec![act("think", short(&item["text"]))], final_text: Some(text_of(&item["text"])), ..Default::default() },
            // Codex reports non-fatal warnings (e.g. missing model metadata) as error items.
            _ => LineEvent::default(),
        },
        Some("turn.failed") => LineEvent { error: Some(codex_error(d["error"]["message"].as_str().unwrap_or("Codex failed"))), ..Default::default() },
        Some("error") => {
            let m = if d["message"].is_null() { "Codex failed".to_string() } else { text_of(&d["message"]) };
            LineEvent { error: Some(codex_error(&m)), ..Default::default() }
        }
        _ => LineEvent::default(),
    }
}

fn open_code_tool(name: &str, input: &Value) -> (String, String) {
    // OpenCode 1 names the path `filePath`, OpenCode 2 `path`; v2 calls bash `shell`.
    let file = if input["filePath"].is_null() { input["path"].clone() } else { input["filePath"].clone() };
    match name {
        "read" | "list" => act("read", if file.is_null() { short_str(name) } else { short(&file) }),
        "edit" | "write" | "multiedit" => act("edit", short(&file)),
        "patch" | "apply_patch" => {
            let patch = if input["patchText"].is_null() { text_of(&input["patch"]) } else { text_of(&input["patchText"]) };
            let files: Vec<String> = Regex::new(r"(?m)^\*\*\* (?:Add|Update|Delete) File: (.+)$")
                .map(|re| re.captures_iter(&patch).filter_map(|c| c.get(1).map(|m| m.as_str().trim().to_string())).collect())
                .unwrap_or_default();
            act("edit", short_str(if files.is_empty() { name.to_string() } else { files.join(", ") }.as_str()))
        }
        "bash" | "shell" => act("run", short(&input["command"])),
        "grep" | "glob" => act("search", short(&input["pattern"])),
        _ => act("tool", short_str(name)),
    }
}

/// OpenCode (1.x and 2.x): `tool_use` (a finished tool call), `text`, `error`; a call our
/// permission rules refused shows as "blocked", not as a failure of the run.
pub fn parse_open_code_line(line: &str) -> LineEvent {
    let Ok(d) = serde_json::from_str::<Value>(line) else { return LineEvent::default() };
    let part = &d["part"];
    match d["type"].as_str() {
        Some("tool_use") => {
            let state = &part["state"];
            let tool = text_of(&part["tool"]);
            if tool == "todowrite" || tool == "todoread" {
                return LineEvent::default();
            }
            let (verb, text) = open_code_tool(&tool, &state["input"]);
            let err = text_of(&state["error"]).to_lowercase();
            if state["status"] == "error" && (err.contains("permission") || err.contains("rule which prevents")) {
                return LineEvent { activity: vec![act("blocked", text)], ..Default::default() };
            }
            LineEvent { activity: vec![(verb, text)], ..Default::default() }
        }
        Some("text") => {
            let text = text_of(&part["text"]).trim().to_string();
            if text.is_empty() {
                return LineEvent::default();
            }
            LineEvent { activity: vec![act("think", short_str(&text))], final_text: Some(text), ..Default::default() }
        }
        Some("error") => {
            // 1.x: { name, data: { message } } · 2.x: { type, message }
            let e = &d["error"];
            let message = [&e["data"]["message"], &e["message"], &e["name"]].into_iter().find(|v| !v.is_null()).map(text_of).unwrap_or_else(|| "OpenCode failed".into());
            let kind = [&e["type"], &e["name"]].into_iter().find(|v| !v.is_null()).map(text_of).unwrap_or_default();
            LineEvent { error: Some(open_code_error(&message, &kind)), ..Default::default() }
        }
        _ => LineEvent::default(),
    }
}

fn re_match(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).map(|r| r.is_match(text)).unwrap_or(false)
}

/// OpenCode's error, with what to do about the two common ones (no credentials, unusable model).
pub fn open_code_error(message: &str, kind: &str) -> String {
    if re_match(r"(?i)provider\.auth|AuthError", kind) || re_match(r"(?i)\b401\b|invalid x-api-key|invalid api key|api key|unauthori[sz]ed|authentication", message) {
        return format!("OpenCode's model provider refused the credentials ({}). Run `opencode auth login` in a terminal, or pick another model in AI → Connect.", short_str(message));
    }
    if re_match(r"(?i)provider\.no-route|ModelNotFound", kind) || re_match(r"(?i)model not found|model unavailable", message) {
        return format!("OpenCode can't use that model ({}). Run `opencode models` to see the ones you can use, or connect its provider with `opencode auth login`.", short_str(message));
    }
    short_str(message)
}

/// OpenCode 1.x reports most failures in JSON only as "Unexpected server error"; the cause is in
/// its log (`--print-logs --log-level ERROR`, on stderr).
pub fn open_code_log_error(stderr: &str) -> Option<String> {
    let re = Regex::new(r#"\berror="((?:[^"\\]|\\.)*)""#).ok()?;
    for line in stderr.lines() {
        if !line.contains("level=ERROR") {
            continue;
        }
        if let Some(m) = re.captures(line).and_then(|c| c.get(1)) {
            return Some(m.as_str().split("\\n").next().unwrap_or("").trim().to_string());
        }
    }
    None
}

pub fn parse_line(agent: &str, line: &str) -> LineEvent {
    match agent {
        "claudeCode" => parse_claude_line(line),
        "codex" => parse_codex_line(line),
        _ => parse_open_code_line(line),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_stream() {
        let e = parse_claude_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Edit","input":{"file_path":"app/Http/Controllers/PostController.php"}},{"type":"text","text":"Looking   at\nthe loop"}]}}"#);
        assert_eq!(e.activity, vec![act("edit", "app/Http/Controllers/PostController.php".into()), act("think", "Looking at the loop".into())]);
        assert_eq!(parse_claude_line(r#"{"type":"result","result":"Added with('author')."}"#).final_text.as_deref(), Some("Added with('author')."));
        let e = parse_claude_line(r#"{"type":"result","is_error":true,"result":"Not logged in · Please run /login"}"#);
        assert!(e.error.unwrap().starts_with("Claude Code is not logged in."));
        assert_eq!(parse_claude_line("not json"), LineEvent::default());
        assert_eq!(parse_claude_line(r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"php -l x.php"}}]}}"#).activity, vec![act("run", "php -l x.php".into())]);
    }

    #[test]
    fn codex_stream() {
        assert_eq!(parse_codex_line(r#"{"type":"item.started","item":{"type":"command_execution","command":"/bin/zsh -lc 'ls app'"}}"#).activity, vec![act("run", "ls app".into())]);
        let e = parse_codex_line(r#"{"type":"item.completed","item":{"type":"file_change","changes":[{"path":"a.php"},{"path":"b.php"}]}}"#);
        assert_eq!(e.activity.len(), 2);
        let e = parse_codex_line(r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done."}}"#);
        assert_eq!(e.final_text.as_deref(), Some("Done."));
        assert_eq!(parse_codex_line(r#"{"type":"item.completed","item":{"type":"error","message":"x"}}"#), LineEvent::default());
        assert_eq!(
            parse_codex_line(r#"{"type":"turn.failed","error":{"message":"{\"error\":{\"message\":\"The model is not supported.\"}}"}}"#).error.as_deref(),
            Some("The model is not supported. Pick a supported model for Codex in AI → Connect.")
        );
    }

    #[test]
    fn open_code_stream() {
        let e = parse_open_code_line(r#"{"type":"tool_use","part":{"tool":"edit","state":{"status":"completed","input":{"filePath":"routes/web.php"}}}}"#);
        assert_eq!(e.activity, vec![act("edit", "routes/web.php".into())]);
        let e = parse_open_code_line(r#"{"type":"tool_use","part":{"tool":"bash","state":{"status":"error","input":{"command":"curl x"},"error":"The user has specified a rule which prevents you from using this"}}}"#);
        assert_eq!(e.activity, vec![act("blocked", "curl x".into())]);
        assert_eq!(parse_open_code_line(r#"{"type":"tool_use","part":{"tool":"todowrite","state":{}}}"#), LineEvent::default());
        let e = parse_open_code_line(r#"{"type":"tool_use","part":{"tool":"apply_patch","state":{"input":{"patchText":"*** Begin Patch\n*** Update File: a.php\n*** Add File: b.php\n"}}}}"#);
        assert_eq!(e.activity, vec![act("edit", "a.php, b.php".into())]);
        let e = parse_open_code_line(r#"{"type":"error","error":{"name":"ProviderAuthError","data":{"message":"401 invalid api key"}}}"#);
        assert!(e.error.unwrap().starts_with("OpenCode's model provider refused the credentials (401 invalid api key)."));
        assert_eq!(open_code_log_error("INFO x\nERROR level=ERROR error=\"ProviderModelNotFoundError: Model not found: x/y.\\nDid you mean\"\n").as_deref(), Some("ProviderModelNotFoundError: Model not found: x/y."));
    }
}
