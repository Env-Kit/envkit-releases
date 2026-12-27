//! .env read/write primitives (Electron's env-file.ts): one quoting and upsert rule.

use std::path::Path;

/// formatEnvLine: always double-quoted, like Laravel's own .env (`VITE_APP_NAME="${APP_NAME}"`).
pub fn format_line(key: &str, value: &str) -> String {
    format!("{key}=\"{}\"", value.replace('"', "\\\""))
}

/// A value for a new .env line, as it is while no .env reader gives one of its characters a
/// meaning. Else between single quotes (read as they are by phpdotenv and Node's dotenv), or
/// double ones for a value with a `'` in it.
pub fn bare_or_quoted(value: &str) -> String {
    if value.chars().all(|c| c.is_alphanumeric() || "-_.:/@%+=,!?*^~&;".contains(c)) {
        value.to_string()
    } else if !value.contains('\'') {
        format!("'{value}'")
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$"))
    }
}

fn parse_value(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let eq = t.find('=').filter(|i| *i > 0)?;
    let mut v = t[eq + 1..].trim();
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        v = &v[1..v.len() - 1];
    }
    Some((t[..eq].trim().to_string(), v.to_string()))
}

/// upsertEnvKeys: replace each key's line (or append it) and write only when a value changed.
/// Returns the keys whose value changed. Like Electron, an appended key goes after the file's
/// last (empty) line.
pub fn upsert(path: &Path, values: &[(&str, String)]) -> Result<Vec<String>, String> {
    let content = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut lines: Vec<String> = content.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
    let mut changed = vec![];
    for (key, value) in values {
        let current = lines.iter().filter_map(|l| parse_value(l)).rfind(|(k, _)| k == key).map(|(_, v)| v);
        let at = lines.iter().position(|l| {
            let t = l.trim();
            t.starts_with(&format!("{key}=")) || t.starts_with(&format!("{key} ="))
        });
        match at {
            Some(i) => lines[i] = format_line(key, value),
            None => lines.push(format_line(key, value)),
        }
        if current.as_deref() != Some(value.as_str()) {
            changed.push(key.to_string());
        }
    }
    if changed.is_empty() {
        return Ok(changed);
    }
    let text = format!("{}\n", lines.join("\n").trim_end_matches('\n'));
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_an_env_reader_would_change_are_quoted() {
        for (v, want) in [("", ""), ("s3cret-1!", "s3cret-1!"), ("a#b", "'a#b'"), (r#"S3cret"x\n"#, r#"'S3cret"x\n'"#), ("a $b", "'a $b'"), (r#"it's "$x" \n"#, r#""it's \"\$x\" \\n""#)] {
            assert_eq!(bare_or_quoted(v), want);
        }
    }

    #[test]
    fn upsert_replaces_appends_and_keeps_the_rest() {
        let d = std::env::temp_dir().join(format!("ek-env-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join(".env");
        std::fs::write(&f, "APP_NAME=Laravel\r\nAPP_URL=http://localhost:8000\r\n# x\r\n").unwrap();
        assert_eq!(upsert(&f, &[("APP_URL", "https://shop.test".into()), ("VITE_X", "a\"b".into())]).unwrap(), ["APP_URL", "VITE_X"]);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "APP_NAME=Laravel\nAPP_URL=\"https://shop.test\"\n# x\n\nVITE_X=\"a\\\"b\"\n", "Electron appends after the last (empty) line");
        assert!(upsert(&f, &[("APP_URL", "https://shop.test".into())]).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
