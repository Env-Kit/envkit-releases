//! Roots Bedrock (Electron's bedrock.ts): its `.env` for the local stack. A missing `.env` (or
//! an untouched copy of `.env.example`) is written; a user's own `.env` is never modified, the
//! lines to set come back as suggestions instead.

use std::path::Path;

use serde_json::{json, Value};

pub const ENV_EXAMPLE: &str = "DB_NAME='database_name'\nDB_USER='database_user'\nDB_PASSWORD='database_password'\n\n# Optionally, you can use a data source name (DSN)\n# When using a DSN, you can remove the DB_NAME, DB_USER, DB_PASSWORD, and DB_HOST variables\n# DATABASE_URL='mysql://database_user:database_password@database_host:database_port/database_name'\n\n# Optional database variables\n# DB_HOST='localhost'\n# DB_HOST='127.0.0.1' # Use if you encounter mysqli 2002 / socket connection issues\n# DB_PREFIX='wp_'\n\nWP_ENV='development'\nWP_HOME='http://example.com'\nWP_SITEURL=\"${WP_HOME}/wp\"\n\n# Specify optional debug.log path\n# WP_DEBUG_LOG='/path/to/debug.log'\n\n# Generate your keys here: https://roots.io/salts.html\nAUTH_KEY='generateme'\nSECURE_AUTH_KEY='generateme'\nLOGGED_IN_KEY='generateme'\nNONCE_KEY='generateme'\nAUTH_SALT='generateme'\nSECURE_AUTH_SALT='generateme'\nLOGGED_IN_SALT='generateme'\nNONCE_SALT='generateme'\n";

pub const SALT_KEYS: [&str; 8] = ["AUTH_KEY", "SECURE_AUTH_KEY", "LOGGED_IN_KEY", "NONCE_KEY", "AUTH_SALT", "SECURE_AUTH_SALT", "LOGGED_IN_SALT", "NONCE_SALT"];
const PLACEHOLDERS: [&str; 5] = ["database_name", "database_user", "database_password", "generateme", "http://example.com"];
const SALT_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@%^&*()-_[]{}<>~+=,.;:/?|";
pub const MIN_PHP: &str = "8.3";

pub fn generate_salt() -> String {
    let mut bytes = [0u8; 64];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes);
    bytes.iter().map(|b| SALT_ALPHABET[*b as usize % SALT_ALPHABET.len()] as char).collect()
}

pub fn home_url(hostname: &str) -> String {
    format!("https://{hostname}")
}

fn meets_min_php(version: &str) -> bool {
    let mut it = version.trim().split('.').map(|p| p.parse::<u32>().ok());
    match (it.next().flatten(), it.next().flatten()) {
        (Some(a), Some(b)) => (a, b) >= (8, 3),
        _ => false,
    }
}

/// bedrockPhpBlocker: Bedrock needs PHP 8.3 or newer as the default.
pub fn php_blocker(default_php: Option<&str>, installed: &[String]) -> Option<String> {
    let default_php = default_php.filter(|d| !meets_min_php(d))?;
    let mut newer: Vec<&String> = installed.iter().filter(|v| meets_min_php(v)).collect();
    let key = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    newer.sort_by_key(|v| std::cmp::Reverse(key(v)));
    let fix = match newer.first() {
        Some(v) => format!("Make PHP {v} the default in Services → PHP, then try again."),
        None => format!("Install PHP {MIN_PHP} or newer in Services → PHP and make it the default, then try again."),
    };
    Some(format!("Bedrock needs PHP {MIN_PHP} or newer, and your default PHP is {default_php}. {fix}"))
}

pub struct Db<'a> {
    pub host: &'a str,
    pub port: u16,
    pub name: &'a str,
    pub user: &'a str,
    pub password: &'a str,
}

pub fn env_entries(hostname: &str, db: &Db, salts: Option<Vec<String>>) -> Vec<(String, String)> {
    let salts = salts.unwrap_or_else(|| SALT_KEYS.iter().map(|_| generate_salt()).collect());
    let mut out = vec![
        ("DB_NAME".to_string(), db.name.to_string()),
        ("DB_USER".into(), db.user.to_string()),
        ("DB_PASSWORD".into(), db.password.to_string()),
        ("DB_HOST".into(), format!("{}:{}", db.host, db.port)),
        ("WP_ENV".into(), "development".into()),
        ("WP_HOME".into(), home_url(hostname)),
        ("WP_SITEURL".into(), "${WP_HOME}/wp".into()),
    ];
    out.extend(SALT_KEYS.iter().zip(salts).map(|(k, s)| (k.to_string(), s)));
    out
}

pub fn format_line(key: &str, value: &str) -> String {
    if key == "WP_SITEURL" && value.contains("${") {
        return format!("{key}=\"{}\"", value.replace('"', "\\\""));
    }
    if !value.contains('\'') {
        return format!("{key}='{value}'");
    }
    format!("{key}=\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$"))
}

/// `^[ \t]*(?:export[ \t]+)?KEY[ \t]*=` (or with `#` before KEY when `commented`).
fn sets(line: &str, key: &str, commented: bool) -> bool {
    let hws = |s: &str| s.trim_start_matches([' ', '\t']).to_string();
    let mut rest = hws(line);
    if commented {
        let Some(r) = rest.strip_prefix('#') else { return false };
        rest = hws(r);
    } else if let Some(r) = rest.strip_prefix("export").filter(|r| r.starts_with([' ', '\t'])) {
        rest = hws(r);
    }
    rest.strip_prefix(key).is_some_and(|r| r.trim_start_matches([' ', '\t']).starts_with('='))
}

/// renderBedrockEnv: the example with `entries` set (a duplicate active line commented out, a
/// commented stock line used in place, the rest appended).
pub fn render_env(example: &str, entries: &[(String, String)]) -> String {
    let eol = if example.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = if example.is_empty() { vec![] } else { example.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect() };
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let mut appended = vec![];
    for (key, value) in entries {
        let line = format_line(key, value);
        let mut replaced = false;
        for l in lines.iter_mut() {
            if !sets(l, key, false) {
                continue;
            }
            *l = if replaced { format!("# {l}") } else { line.clone() };
            replaced = true;
        }
        if replaced {
            continue;
        }
        match lines.iter().position(|l| sets(l, key, true)) {
            Some(i) => lines[i] = line,
            None => appended.push(line),
        }
    }
    if !appended.is_empty() {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push("# Local development (written by EnvKit)".into());
        lines.extend(appended);
    }
    format!("{}{eol}", lines.join(eol))
}

/// parseEnvLines' values: last one wins, matching quotes removed.
fn values(content: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let Some(eq) = t.find('=').filter(|i| *i > 0) else { continue };
        let mut v = t[eq + 1..].trim();
        if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
            v = &v[1..v.len() - 1];
        }
        out.insert(t[..eq].trim().to_string(), v.to_string());
    }
    out
}

pub fn suggestions(content: &str, entries: &[(String, String)]) -> Vec<Value> {
    let current = values(content);
    entries
        .iter()
        .filter(|(k, v)| match current.get(k) {
            Some(c) if SALT_KEYS.contains(&k.as_str()) => c.is_empty() || c == "generateme",
            None if SALT_KEYS.contains(&k.as_str()) => true,
            c => c != Some(v),
        })
        .map(|(k, v)| json!({ "key": k, "line": format_line(k, v) }))
        .collect()
}

pub fn env_db_name(content: &str) -> Option<String> {
    values(content).get("DB_NAME").map(|n| n.trim().to_string()).filter(|n| !n.is_empty() && !PLACEHOLDERS.contains(&n.as_str()))
}

/// bedrockEnvState: writable when `.env` is missing or an untouched copy of `.env.example`;
/// otherwise the user's own text. A `.env` that can't be read is an error, not a missing one.
pub fn env_state(root: &Path) -> Result<(bool, Option<String>), String> {
    let env = root.join(".env");
    let Some(current) = crate::base::atomic::read_if_there(&env).map_err(|e| format!("{}: {e}", env.display()))? else { return Ok((true, None)) };
    if std::fs::read(root.join(".env.example")).is_ok_and(|e| e == current) {
        return Ok((true, None));
    }
    Ok((false, Some(String::from_utf8_lossy(&current).into_owned())))
}

/// prepareBedrockEnv: (envCreated, suggestions).
pub fn prepare_env(root: &Path, entries: &[(String, String)]) -> Result<(bool, Vec<Value>), String> {
    let (writable, existing) = env_state(root)?;
    if !writable {
        return Ok((false, suggestions(existing.as_deref().unwrap_or(""), entries)));
    }
    let example = std::fs::read_to_string(root.join(".env.example")).unwrap_or_else(|_| ENV_EXAMPLE.to_string());
    let path = root.join(".env");
    std::fs::write(&path, render_env(&example, entries)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((true, vec![]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<(String, String)> {
        env_entries("bed.test", &Db { host: "127.0.0.1", port: 3307, name: "bed", user: "root", password: "" }, Some((0..8).map(|i| format!("s{i}'x")).collect()))
    }

    #[test]
    fn renders_the_example_and_suggests_for_a_users_env() {
        let text = render_env(ENV_EXAMPLE, &entries());
        assert!(text.starts_with("DB_NAME='bed'\nDB_USER='root'\nDB_PASSWORD=''\n"), "{text}");
        assert!(text.contains("\n# DB_HOST='localhost'\n") || text.contains("\nDB_HOST='127.0.0.1:3307'\n"), "{text}");
        assert!(text.contains("\nDB_HOST='127.0.0.1:3307'\n# DB_HOST='127.0.0.1'"), "the first commented stock line is used: {text}");
        assert!(text.contains("\nWP_HOME='https://bed.test'\nWP_SITEURL=\"${WP_HOME}/wp\"\n") && text.contains("\nAUTH_KEY=\"s0'x\"\n"), "{text}");
        assert!(!text.contains("Local development"), "{text}");
        let s = suggestions("DB_NAME='mine'\nAUTH_KEY='keep'\nWP_ENV='development'\n", &entries());
        let keys: Vec<&str> = s.iter().map(|v| v["key"].as_str().unwrap()).collect();
        assert!(keys.contains(&"DB_NAME") && !keys.contains(&"AUTH_KEY") && !keys.contains(&"WP_ENV") && keys.contains(&"NONCE_SALT"), "{keys:?}");
        assert_eq!(env_db_name("DB_NAME='database_name'\n"), None);
        assert_eq!(env_db_name("DB_NAME=\"shop\"\n").as_deref(), Some("shop"));
        assert_eq!(php_blocker(Some("8.2.20"), &["8.2.20".into(), "8.4.1".into(), "8.3.9".into()]).unwrap(), "Bedrock needs PHP 8.3 or newer, and your default PHP is 8.2.20. Make PHP 8.4.1 the default in Services → PHP, then try again.");
        assert_eq!(php_blocker(Some("8.4.1"), &[]), None);
    }

    #[test]
    fn unreadable_as_utf8_env_is_the_users() {
        let d = tempfile::tempdir().unwrap();
        let env = d.path().join(".env");
        let mine: &[u8] = b"DB_NAME='mine'\n# caf\xe9\nSECRET=1\n";
        std::fs::write(&env, mine).unwrap();
        let (created, suggestions) = prepare_env(d.path(), &entries()).unwrap();
        assert_eq!(std::fs::read(&env).unwrap(), mine);
        assert!(!created && !suggestions.is_empty());
        std::fs::remove_file(&env).unwrap();
        std::fs::create_dir(&env).unwrap();
        assert!(prepare_env(d.path(), &entries()).unwrap_err().starts_with(&env.display().to_string()));
    }
}
