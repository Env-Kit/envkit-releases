//! The environment variables a user sets for a site (Site → Run): every command EnvKit starts for
//! the site gets them (workers, scheduler, processes, Reverb, Octane, dev server, scripts, cron
//! jobs, artisan, terminals), and web requests served by PHP never do. Not the project's `.env`
//! files: those are `site_env`. Kept in sites.json as `env: { NAME: value }`. The values can be
//! secrets: they never go into a log line, an error, `sites.list` or envkit.json.
//!
//! [`vars`] is the one way to read them for a command, and [`under`] puts EnvKit's own on top.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::settings::config::Site;

pub type Vars = BTreeMap<String, String>;

pub const MAX_VARS: usize = 100;
const MAX_NAME: usize = 128;
/// cmd reads no batch line over 8191 characters, and a terminal's launcher writes a `%` twice.
const MAX_VALUE: usize = 4000;

/// What a command needs to find its programs and the site's PHP settings: EnvKit sets these.
const RESERVED: [&str; 8] = ["PATH", "PATHEXT", "COMSPEC", "SYSTEMROOT", "WINDIR", "PHPRC", "PHP_INI_SCAN_DIR", "ZDOTDIR"];

/// Names are compared as Windows does, on every system: a site's settings can move between them.
fn reserved(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    RESERVED.contains(&upper.as_str()) || upper.starts_with("ENVKIT_")
}

fn valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn check(name: &str, value: &str) -> Result<(), String> {
    if !valid_name(name) {
        // A line pasted into the name box can hold a secret: only the part before `=` is repeated.
        let shown: String = name.split('=').next().unwrap_or_default().chars().take(40).collect();
        return Err(format!("Invalid variable name \"{shown}\" — use letters, digits and underscores, and don't start with a digit (at most {MAX_NAME} characters)"));
    }
    if reserved(name) {
        return Err(format!("{name} is set by EnvKit and can't be changed here: commands need it to find the site's PHP, Node.js and other programs"));
    }
    if value.contains(['\r', '\n', '\0']) {
        return Err(format!("The value of {name} must be one line"));
    }
    if value.chars().count() > MAX_VALUE {
        return Err(format!("The value of {name} must be at most {MAX_VALUE} characters"));
    }
    Ok(())
}

/// `raw` (`{ NAME: value }`) as it is stored, or why it is refused. An error names a variable,
/// never its value.
pub fn normalize(raw: &Value) -> Result<Vars, String> {
    let o = raw.as_object().ok_or("The variables must be an object of names and values")?;
    let mut out = Vars::new();
    for (k, v) in o {
        let name = k.trim();
        let value = v.as_str().ok_or_else(|| format!("The value of {} must be text", name.split('=').next().unwrap_or_default()))?;
        check(name, value)?;
        if out.keys().any(|n| same_name(n, name)) {
            return Err(format!("{name} is set twice"));
        }
        out.insert(name.to_string(), value.to_string());
    }
    if out.len() > MAX_VARS {
        return Err(format!("A site can have at most {MAX_VARS} variables"));
    }
    Ok(out)
}

/// The same variable: Windows doesn't tell `Path` from `PATH`.
fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// The site's variables for a command. What a save would refuse (a sites.json edited by hand) is
/// left out.
pub fn vars(site: &Site) -> Vars {
    site.env.iter().filter(|(k, v)| check(k, v).is_ok()).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// A command's environment: the site's variables, and over them `own`, what EnvKit sets for this
/// command (or a process's own `env`).
pub fn under(site: &Site, own: impl IntoIterator<Item = (String, String)>) -> Vars {
    let mut out = vars(site);
    for (k, v) in own {
        // One name in another case would be a second entry, and Windows would pick one of them.
        out.retain(|n, _| !same_name(n, &k));
        out.insert(k, v);
    }
    out
}

/// A running unit's signature with the variables in it: it starts again when they change.
pub fn signature(site: &Site, sig: String) -> String {
    let vars = vars(site);
    if vars.is_empty() { sig } else { format!("{sig}{VARS}{}", Value::from_iter(vars)) }
}

/// Between a command's own signature and its site's variables. A signature is JSON text, which has
/// no line break of its own.
const VARS: &str = "\nenv ";

/// Whether two signatures of a unit differ in the site's variables at most.
pub fn same_command(a: &str, b: &str) -> bool {
    let own = |sig: &str| sig.split_once(VARS).map_or(sig, |(own, _)| own).to_string();
    own(a) == own(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn site(env: Value) -> Site {
        Site { env: serde_json::from_value(env).unwrap(), ..Default::default() }
    }

    #[test]
    fn names_are_checked() {
        let ok = normalize(&json!({ "LARAVEL_ENV": ".env.local", " _x9 ": "", "app_name": "a b \"c\" % $d" })).unwrap();
        assert_eq!(json!(ok), json!({ "LARAVEL_ENV": ".env.local", "_x9": "", "app_name": "a b \"c\" % $d" }));
        assert!(normalize(&json!({})).unwrap().is_empty());
        for bad in ["", " ", "9A", "A-B", "A B", "A=B", "É", "A\n", "A.B"] {
            let bad_inside = format!("{bad}x-");
            for name in [bad, bad_inside.as_str()] {
                if name.trim() == "A" {
                    continue; // surrounding white space is trimmed
                }
                assert!(normalize(&json!({ name: "v" })).unwrap_err().starts_with("Invalid variable name"), "{name:?}");
            }
        }
        assert!(normalize(&json!({ "A".repeat(129): "v" })).is_err());
        assert!(normalize(&json!([])).is_err());
    }

    #[test]
    fn what_envkit_sets_is_refused_in_any_case() {
        for name in ["PATH", "Path", "PHPRC", "PHP_INI_SCAN_DIR", "php_ini_scan_dir", "ComSpec", "SystemRoot", "ENVKIT_DATA_DIR", "envkit_x"] {
            let e = normalize(&json!({ name: "v" })).unwrap_err();
            assert!(e.starts_with(&format!("{name} is set by EnvKit")), "{e}");
        }
        assert!(normalize(&json!({ "PATH_PREFIX": "v", "MY_ENVKIT_X": "v" })).is_ok());
    }

    #[test]
    fn values_are_one_line_and_never_in_an_error() {
        for v in ["s3cret\nB=1", "s3cret\r", "s3cret\0"] {
            let e = normalize(&json!({ "KEY": v })).unwrap_err();
            assert_eq!(e, "The value of KEY must be one line");
        }
        let e = normalize(&json!({ "KEY": "s3cret".repeat(1000) })).unwrap_err();
        assert!(!e.contains("s3cret"), "{e}");
        assert_eq!(normalize(&json!({ "KEY": 5 })).unwrap_err(), "The value of KEY must be text");
        let e = normalize(&json!({ "API_KEY=s3cret": "" })).unwrap_err();
        assert!(e.contains("API_KEY") && !e.contains("s3cret"), "{e}");
        let many: serde_json::Map<String, Value> = (0..=MAX_VARS).map(|i| (format!("V{i}"), json!(""))).collect();
        assert!(normalize(&Value::Object(many)).unwrap_err().contains("at most 100"));
    }

    #[test]
    fn one_name_in_two_cases_is_one_variable_on_windows() {
        assert_eq!(normalize(&json!({ "Foo": "1", "FOO": "2" })).is_err(), cfg!(windows));
        let out = under(&site(json!({ "Foo": "site" })), [("FOO".to_string(), "own".to_string())]);
        assert_eq!((out.get("FOO").map(String::as_str), out.contains_key("Foo")), (Some("own"), !cfg!(windows)));
    }

    #[test]
    fn a_commands_own_win_and_a_bad_stored_one_is_left_out() {
        let s = site(json!({ "A": "site", "B": "site", "PATH": "/nowhere", "bad name": "x", "C": "1\n2" }));
        assert_eq!(json!(vars(&s)), json!({ "A": "site", "B": "site" }));
        assert_eq!(json!(under(&s, [("B".to_string(), "own".to_string()), ("PATH".to_string(), "/bin".to_string())])), json!({ "A": "site", "B": "own", "PATH": "/bin" }));
    }

    #[test]
    fn a_site_without_variables_keeps_its_signature() {
        assert_eq!(signature(&Site::default(), "s".into()), "s");
        let (a, b) = (signature(&site(json!({ "A": "1" })), "s".into()), signature(&site(json!({ "A": "2" })), "s".into()));
        assert!(a != b && a != "s", "{a} {b}");
        assert!(same_command(&a, &b) && same_command(&a, "s"));
        // A command and a value may have the separator's words in them.
        let own = |command: &str| json!({ "command": command }).to_string();
        let with = |command: &str| signature(&site(json!({ "A": "\\nenv x" })), own(command));
        assert!(same_command(&with("a\nenv 1"), &own("a\nenv 1")) && !same_command(&with("a\nenv 1"), &with("a\nenv 2")));
    }
}
