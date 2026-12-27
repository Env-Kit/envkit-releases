//! Codex's `~/.codex/config.toml` (`$CODEX_HOME/config.toml`) `[mcp_servers.envkit]` table
//! (Electron's engine/codex-config.ts). The file is hand-written TOML, so it is never regenerated
//! from a parse: install/remove are targeted line edits of the envkit table and its sub-tables,
//! and a parse checks that nothing else changed (anything unsafe throws instead of writing).

use std::path::{Path, PathBuf};

use toml::Value as Toml;

const SERVER: &str = crate::base::identity::IDENTITY.mcp_server;

pub fn config_path(home: &Path, codex_home: Option<&str>) -> PathBuf {
    match codex_home.map(str::trim).filter(|s| !s.is_empty()) {
        Some(h) => PathBuf::from(h).join("config.toml"),
        None => home.join(".codex").join("config.toml"),
    }
}

/// A TOML basic string (JSON's escapes are valid TOML basic-string escapes).
fn toml_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

/// codexTomlLines: the table as lines without line endings.
pub fn toml_lines(url: &str, token: &str) -> Vec<String> {
    vec![format!("[mcp_servers.{SERVER}]"), format!("url = {}", toml_string(url)), format!("http_headers = {{ Authorization = {} }}", toml_string(&format!("Bearer {token}")))]
}

fn entry(url: &str, token: &str) -> Toml {
    let mut headers = toml::map::Map::new();
    headers.insert("Authorization".into(), Toml::String(format!("Bearer {token}")));
    let mut t = toml::map::Map::new();
    t.insert("url".into(), Toml::String(url.into()));
    t.insert("http_headers".into(), Toml::Table(headers));
    Toml::Table(t)
}

fn parse(text: &str, label: &str) -> Result<toml::map::Map<String, Toml>, String> {
    text.parse::<toml::Table>().map_err(|e| format!("{label} is not valid TOML ({}) — fix it, or add the envkit server by hand.", e.message().lines().next().unwrap_or("")))
}

fn envkit_of(doc: &toml::map::Map<String, Toml>) -> Option<&Toml> {
    doc.get("mcp_servers").and_then(Toml::as_table).and_then(|s| s.get(SERVER))
}

fn without_envkit(doc: &toml::map::Map<String, Toml>) -> toml::map::Map<String, Toml> {
    let mut out = doc.clone();
    if let Some(Toml::Table(servers)) = out.get_mut("mcp_servers") {
        servers.remove(SERVER);
        if servers.is_empty() {
            out.remove("mcp_servers");
        }
    }
    out
}

/// For each line: does it start outside any multi-line string and any open array / inline table?
fn header_eligible(lines: &[&str]) -> Vec<bool> {
    #[derive(PartialEq)]
    enum Mode {
        Normal,
        MlBasic,
        MlLiteral,
    }
    let (mut mode, mut depth) = (Mode::Normal, 0usize);
    let mut out = vec![];
    for line in lines {
        out.push(mode == Mode::Normal && depth == 0);
        let b = line.as_bytes();
        let mut i = 0;
        let at = |i: usize, s: &[u8]| b.len() >= i + s.len() && &b[i..i + s.len()] == s;
        while i < b.len() {
            let c = b[i];
            match mode {
                Mode::MlBasic => {
                    if c == b'\\' {
                        i += 2;
                    } else if at(i, b"\"\"\"") {
                        i += 3;
                        for _ in 0..2 {
                            if b.get(i) == Some(&b'"') {
                                i += 1;
                            }
                        }
                        mode = Mode::Normal;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                Mode::MlLiteral => {
                    if at(i, b"'''") {
                        i += 3;
                        for _ in 0..2 {
                            if b.get(i) == Some(&b'\'') {
                                i += 1;
                            }
                        }
                        mode = Mode::Normal;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                Mode::Normal => {}
            }
            if c == b'#' {
                break;
            }
            if at(i, b"\"\"\"") {
                mode = Mode::MlBasic;
                i += 3;
                continue;
            }
            if at(i, b"'''") {
                mode = Mode::MlLiteral;
                i += 3;
                continue;
            }
            if c == b'"' {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                continue;
            }
            if c == b'\'' {
                i += 1;
                while i < b.len() && b[i] != b'\'' {
                    i += 1;
                }
                i += 1;
                continue;
            }
            if c == b'[' || c == b'{' {
                depth += 1;
            } else if (c == b']' || c == b'}') && depth > 0 {
                depth -= 1;
            }
            i += 1;
        }
    }
    out
}

/// A `[a.b]` / `[[a.b]]` header line's key path, or None.
pub fn parse_table_header(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let is_array = trimmed.starts_with("[[");
    if !trimmed.starts_with('[') {
        return None;
    }
    let mut rest = &trimmed[if is_array { 2 } else { 1 }..];
    let mut keys = vec![];
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if let Some(r) = rest.strip_prefix('"') {
            let mut raw = String::from("\"");
            let mut chars = r.char_indices();
            let mut end = None;
            while let Some((i, ch)) = chars.next() {
                if ch == '\\' {
                    raw.push(ch);
                    if let Some((_, n)) = chars.next() {
                        raw.push(n);
                    }
                    continue;
                }
                if ch == '"' {
                    end = Some(i);
                    break;
                }
                raw.push(ch);
            }
            let end = end?;
            keys.push(serde_json::from_str::<String>(&format!("{raw}\"")).ok()?);
            rest = &r[end + 1..];
        } else if let Some(r) = rest.strip_prefix('\'') {
            let j = r.find('\'')?;
            keys.push(r[..j].to_string());
            rest = &r[j + 1..];
        } else {
            let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).unwrap_or(rest.len());
            if n == 0 {
                return None;
            }
            keys.push(rest[..n].to_string());
            rest = &rest[n..];
        }
        rest = rest.trim_start_matches([' ', '\t']);
        if let Some(r) = rest.strip_prefix('.') {
            rest = r;
            continue;
        }
        break;
    }
    let close = if is_array { "]]" } else { "]" };
    let tail = rest.strip_prefix(close)?;
    is_blank_or_comment(tail).then_some(keys)
}

fn is_blank_or_comment(l: &str) -> bool {
    let t = l.trim_end_matches('\r').trim_start_matches([' ', '\t']);
    t.is_empty() || t.starts_with('#')
}

fn is_blank(l: &str) -> bool {
    l.trim_end_matches('\r').trim_matches([' ', '\t']).is_empty()
}

/// Line ranges [start, end) of every `[mcp_servers.envkit…]` table (trailing blank / comment
/// lines stay with the next table).
fn envkit_blocks(lines: &[&str]) -> Vec<(usize, usize)> {
    let eligible = header_eligible(lines);
    let headers: Vec<(usize, bool)> = lines.iter().enumerate().filter(|(n, _)| eligible[*n]).filter_map(|(n, l)| parse_table_header(l).map(|k| (n, k.first().map(String::as_str) == Some("mcp_servers") && k.get(1).map(String::as_str) == Some(SERVER)))).collect();
    let mut blocks = vec![];
    for (idx, (line, ours)) in headers.iter().enumerate() {
        if !ours {
            continue;
        }
        let mut end = headers.get(idx + 1).map(|h| h.0).unwrap_or(lines.len());
        while end > line + 1 && is_blank_or_comment(lines[end - 1]) {
            end -= 1;
        }
        blocks.push((*line, end));
    }
    blocks
}

fn cut_lines(lines: &mut Vec<String>, s: usize, e: usize) {
    let next_blank_or_end = e >= lines.len() || is_blank(&lines[e]);
    let from = if s > 0 && is_blank(&lines[s - 1]) && next_blank_or_end { s - 1 } else { s };
    lines.drain(from..e);
}

const UNSAFE: &str = "defines mcp_servers.envkit in a form EnvKit can't edit safely (inline or dotted keys)";

fn verify(before: &toml::map::Map<String, Toml>, after_text: &str, expected: Option<&Toml>, label: &str) -> Result<(), String> {
    let after = after_text.parse::<toml::Table>().map_err(|_| format!("{label}: EnvKit could not add its server without breaking the file (is mcp_servers an inline table?) — add the envkit server by hand."))?;
    let ok = without_envkit(&after) == without_envkit(before) && envkit_of(&after) == expected;
    if !ok {
        return Err(format!("{label} {UNSAFE} — update it by hand."));
    }
    Ok(())
}

/// upsertCodexEnvkit: `text` with `[mcp_servers.envkit]` set to url + bearer, every other byte kept.
pub fn upsert(text: &str, url: &str, token: &str, label: &str) -> Result<String, String> {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = if body.len() != text.len() { "\u{feff}" } else { "" };
    let before = if text.trim().is_empty() { Default::default() } else { parse(body, label)? };
    let eol_crlf = body.contains("\r\n");
    let split: Vec<&str> = body.split('\n').collect();
    let block: Vec<String> = toml_lines(url, token).into_iter().map(|l| if eol_crlf { format!("{l}\r") } else { l }).collect();
    let blocks = envkit_blocks(&split);
    let mut lines: Vec<String> = split.iter().map(|s| s.to_string()).collect();
    if blocks.is_empty() && envkit_of(&before).is_some() {
        return Err(format!("{label} {UNSAFE} — update it by hand."));
    }
    if let Some((s0, e0)) = blocks.first().copied() {
        for (s, e) in blocks[1..].iter().rev() {
            cut_lines(&mut lines, *s, *e);
        }
        lines.splice(s0..e0, block);
    } else if text.trim().is_empty() {
        lines = block;
        lines.push(String::new());
    } else {
        if lines.last().map(String::as_str) != Some("") {
            lines.push(String::new());
        }
        let last = lines.len() as isize - 2;
        let mut ins: Vec<String> = if last >= 0 && is_blank(&lines[last as usize]) { vec![] } else { vec![if eol_crlf { "\r".into() } else { String::new() }] };
        ins.extend(block);
        let at = lines.len() - 1;
        lines.splice(at..at, ins);
    }
    let out = format!("{bom}{}", lines.join("\n"));
    verify(&before, out.trim_start_matches('\u{feff}'), Some(&entry(url, token)), label)?;
    Ok(out)
}

/// removeCodexEnvkit: `text` without `[mcp_servers.envkit]` and its sub-tables.
pub fn remove(text: &str, label: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Ok(text.to_string());
    }
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = if body.len() != text.len() { "\u{feff}" } else { "" };
    let before = parse(body, label)?;
    if envkit_of(&before).is_none() {
        return Ok(text.to_string());
    }
    let split: Vec<&str> = body.split('\n').collect();
    let blocks = envkit_blocks(&split);
    if blocks.is_empty() {
        return Err(format!("{label} {UNSAFE} — remove it by hand."));
    }
    let mut lines: Vec<String> = split.iter().map(|s| s.to_string()).collect();
    for (s, e) in blocks.iter().rev() {
        cut_lines(&mut lines, *s, *e);
    }
    let out = format!("{bom}{}", lines.join("\n"));
    verify(&before, out.trim_start_matches('\u{feff}'), None, label)?;
    Ok(out)
}

/// codexEnvkitStatus: (registered, current for the given endpoint).
pub fn status(text: &str, expected: Option<(&str, &str)>, label: &str) -> Result<(bool, bool), String> {
    let body = text.trim_start_matches('\u{feff}');
    let doc = if text.trim().is_empty() { Default::default() } else { parse(body, label)? };
    let e = envkit_of(&doc);
    let current = e.is_some() && expected.is_some_and(|(u, t)| e == Some(&entry(u, t)));
    Ok((e.is_some(), current))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected text under this build's name (identity.rs).
    fn me(text: &str) -> String {
        text.replace("mcp_servers.envkit", &format!("mcp_servers.{SERVER}"))
    }

    #[test]
    fn appends_replaces_and_removes() {
        let text = "# my config\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"x\"\n";
        let out = upsert(text, "http://127.0.0.1:47600/mcp", "tok", "config.toml").unwrap();
        assert_eq!(out, me("# my config\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"x\"\n\n[mcp_servers.envkit]\nurl = \"http://127.0.0.1:47600/mcp\"\nhttp_headers = { Authorization = \"Bearer tok\" }\n"));
        assert_eq!(status(&out, Some(("http://127.0.0.1:47600/mcp", "tok")), "c").unwrap(), (true, true));
        assert_eq!(status(&out, Some(("http://127.0.0.1:1/mcp", "tok")), "c").unwrap(), (true, false));
        let again = upsert(&out, "http://127.0.0.1:47601/mcp", "t2", "config.toml").unwrap();
        assert!(again.contains("url = \"http://127.0.0.1:47601/mcp\"") && !again.contains("47600"));
        assert_eq!(remove(&again, "config.toml").unwrap(), text);
        assert_eq!(upsert("", "u", "t", "c").unwrap(), me("[mcp_servers.envkit]\nurl = \"u\"\nhttp_headers = { Authorization = \"Bearer t\" }\n"));
    }

    #[test]
    fn unsafe_forms_are_refused() {
        assert!(upsert(&me("mcp_servers.envkit.url = \"x\"\n"), "u", "t", "c").unwrap_err().contains("can't edit safely"));
        assert!(upsert("x = [\n", "u", "t", "c").unwrap_err().contains("is not valid TOML"));
        assert!(upsert("mcp_servers = { a = { command = \"x\" } }\n", "u", "t", "c").is_err());
    }

    #[test]
    fn headers_and_strings() {
        assert_eq!(parse_table_header("  [ mcp_servers . \"envkit\" ] # c"), Some(vec!["mcp_servers".into(), "envkit".into()]));
        assert_eq!(parse_table_header("[[a.b]]"), Some(vec!["a".into(), "b".into()]));
        assert_eq!(parse_table_header("[a] x"), None);
        // A header-looking line inside a multi-line string is not a header.
        let text = &me("s = \"\"\"\n[mcp_servers.envkit]\n\"\"\"\n");
        let out = upsert(text, "u", "t", "c").unwrap();
        assert!(out.starts_with(text));
    }

    #[test]
    fn crlf_is_kept() {
        let out = upsert("a = 1\r\n", "u", "t", "c").unwrap();
        assert_eq!(out, me("a = 1\r\n\r\n[mcp_servers.envkit]\r\nurl = \"u\"\r\nhttp_headers = { Authorization = \"Bearer t\" }\r\n"));
    }
}
