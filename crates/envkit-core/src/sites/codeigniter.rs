//! CodeIgniter 4 (Electron's codeigniter.ts): recognize a CI4 project and write its `.env` for
//! the local stack. CI4's `.env` has dotted keys, spaces around `=`, single quotes and a stock
//! `env` sample with every setting commented out, so it has its own patcher: an active line
//! keeps its spelling and spacing, a stock commented line is uncommented in place, anything
//! else is appended.

use std::path::Path;

/// isCodeIgniter4Project: composer requires codeigniter4/framework (not a 3.x constraint), or
/// CI4's `spark` CLI with app/Config or public/index.php. CI3 is never prepared.
pub fn is_ci4_project(root: &Path) -> bool {
    let composer: Option<serde_json::Value> = std::fs::read_to_string(root.join("composer.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    let req = |name: &str| composer.as_ref().and_then(|c| c["require"][name].as_str().map(str::to_string));
    if crate::sites::framework::is_bedrock_project(root) {
        return false;
    }
    if let Some(c) = req("codeigniter4/framework") {
        let major = c.trim_start_matches(|ch: char| !ch.is_ascii_digit()).split(|ch: char| !ch.is_ascii_digit()).next().unwrap_or("").to_string();
        return major == "4" || (major != "3" && root.join("spark").exists());
    }
    if req("codeigniter/framework").is_some() {
        return false;
    }
    root.join("spark").exists() && (root.join("app").join("Config").exists() || root.join("public").join("index.php").exists())
}

pub struct EnvOptions<'a> {
    pub hostname: &'a str,
    pub https: bool,
    pub db_host: &'a str,
    pub db_port: u16,
    pub db_name: &'a str,
    pub db_user: &'a str,
    pub db_password: &'a str,
    pub mail_host: &'a str,
    pub mail_port: u16,
}

/// CI4 requires the trailing slash on app.baseURL.
pub fn base_url(hostname: &str, https: bool) -> String {
    format!("{}://{hostname}/", if https { "https" } else { "http" })
}

/// codeIgniterEnvEntries, in the order they are appended.
pub fn env_entries(o: &EnvOptions) -> Vec<(String, String)> {
    [
        ("CI_ENVIRONMENT", "development".to_string()),
        ("app.baseURL", base_url(o.hostname, o.https)),
        ("database.default.hostname", o.db_host.to_string()),
        ("database.default.database", o.db_name.to_string()),
        ("database.default.username", o.db_user.to_string()),
        ("database.default.password", o.db_password.to_string()),
        ("database.default.DBDriver", "MySQLi".to_string()),
        ("database.default.port", o.db_port.to_string()),
        ("email.protocol", "smtp".to_string()),
        ("email.SMTPHost", o.mail_host.to_string()),
        ("email.SMTPPort", o.mail_port.to_string()),
        ("email.SMTPUser", String::new()),
        ("email.SMTPPass", String::new()),
        // CI4 defaults to 'tls' (STARTTLS), which Mailpit does not offer.
        ("email.SMTPCrypto", String::new()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// Bare when it is a plain token (like the stock sample), else single-quoted with CI4's escapes.
pub fn format_value(value: &str) -> String {
    if !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return value.to_string();
    }
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// The value of an active line as CI4's DotEnv reads it.
fn read_value(raw: &str) -> String {
    let v = raw.trim();
    if let Some(q) = v.chars().next().filter(|q| *q == '\'' || *q == '"') {
        if v.len() >= 2 && v.ends_with(q) {
            return v[1..v.len() - 1].replace(&format!("\\{q}"), &q.to_string()).replace("\\\\", "\\");
        }
    }
    v.to_string()
}

/// `^(\s*)(name)(\s*=\s*)(.*)$` for one of `names`: (indent, name, separator, value).
fn active<'a>(line: &'a str, names: &[String]) -> Option<(&'a str, &'a str, &'a str, &'a str)> {
    let rest = line.trim_start();
    let indent = &line[..line.len() - rest.len()];
    let name = names.iter().find(|n| rest.starts_with(n.as_str()))?;
    let after = &rest[name.len()..];
    let eq = after.trim_start();
    let value = eq.strip_prefix('=')?;
    let value_t = value.trim_start();
    let sep_len = after.len() - value_t.len();
    Some((indent, &rest[..name.len()], &after[..sep_len], value_t))
}

fn commented(line: &str, key: &str) -> bool {
    line.trim_start().strip_prefix('#').map(str::trim_start).and_then(|r| r.strip_prefix(key)).is_some_and(|r| r.trim_start().starts_with('='))
}

/// patchCodeIgniterEnv: the new text and the keys whose value changed; text with nothing to
/// change comes back identical. Line endings follow the input.
pub fn patch_env(content: &str, entries: &[(String, String)]) -> (String, Vec<String>) {
    let eol = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = if content.is_empty() { vec![] } else { content.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect() };
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let (mut changed, mut appended) = (vec![], vec![]);
    for (key, value) in entries {
        // CI4 also reads `app_baseURL` for `app.baseURL`.
        let names: Vec<String> = if key.contains('.') { vec![key.clone(), key.replace('.', "_")] } else { vec![key.clone()] };
        let (mut saw, mut key_changed) = (false, false);
        for line in lines.iter_mut() {
            let Some((indent, name, sep, raw)) = active(line, &names) else { continue };
            saw = true;
            if read_value(raw) == *value {
                continue;
            }
            let sep = if sep.chars().any(char::is_whitespace) { " = " } else { "=" };
            *line = format!("{indent}{name}{sep}{}", format_value(value));
            key_changed = true;
        }
        if !saw {
            let line = format!("{key} = {}", format_value(value));
            match lines.iter().position(|l| commented(l, key)) {
                Some(i) => lines[i] = line,
                None => appended.push(line),
            }
            key_changed = true;
        }
        if key_changed {
            changed.push(key.clone());
        }
    }
    if changed.is_empty() {
        return (content.to_string(), changed);
    }
    if !appended.is_empty() {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push("# Local development (written by EnvKit)".into());
        lines.extend(appended);
    }
    (format!("{}{eol}", lines.join(eol)), changed)
}

/// writeCodeIgniterEnv: `.env` from the project's `env` sample when missing, then patched.
/// Returns (envCreated, changed keys); the file is only rewritten when something changed.
pub fn write_env(root: &Path, entries: &[(String, String)]) -> Result<(bool, Vec<String>), String> {
    let path = root.join(".env");
    let created = !path.exists();
    let content = if !created {
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?
    } else {
        std::fs::read_to_string(root.join("env")).unwrap_or_default()
    };
    let (text, changed) = patch_env(&content, entries);
    if created || !changed.is_empty() {
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok((created, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(String, String)> {
        env_entries(&EnvOptions { hostname: "ci.test", https: true, db_host: "127.0.0.1", db_port: 3307, db_name: "ci", db_user: "root", db_password: "p'w", mail_host: "127.0.0.1", mail_port: 1025 })
    }

    #[test]
    fn patches_the_stock_sample_in_place() {
        let sample = "#--------\r\n# ENVIRONMENT\r\n# CI_ENVIRONMENT = production\r\n\r\n# app.baseURL = ''\r\n app_baseURL='http://old/'\r\n# database.default.hostname = localhost\r\n";
        let (text, changed) = patch_env(sample, &entries());
        assert_eq!(changed.len(), 14);
        assert!(text.contains("\r\nCI_ENVIRONMENT = development\r\n"), "{text}");
        assert!(text.contains("\r\n app_baseURL='https://ci.test/'\r\n") && text.contains("\r\n# app.baseURL = ''\r\n"), "an active underscore spelling is the same setting: {text}");
        assert!(text.contains("database.default.hostname = 127.0.0.1\r\n"));
        assert!(text.contains("\r\n\r\n# Local development (written by EnvKit)\r\ndatabase.default.database = ci\r\n"), "{text}");
        assert!(text.contains("database.default.password = 'p\\'w'") && text.contains("email.SMTPCrypto = ''") && text.ends_with("\r\n"));
        let (again, none) = patch_env(&text, &entries());
        assert!(none.is_empty() && again == text, "{none:?}");
    }
}
