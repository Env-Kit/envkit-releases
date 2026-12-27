//! `envkit boost [site]`: add EnvKit to a Laravel site's Boost guidelines (src/engine/boost-guideline.ts
//! and src/cli/boost-command.ts). Writes `.ai/guidelines/envkit.md` in the project, then runs
//! `php artisan boost:update --no-interaction` through the daemon on the site's PHP.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// Bump when GUIDELINE_BODY changes so existing files show "Update".
pub const GUIDELINE_VERSION: u32 = 1;
pub const RELPATH: &str = ".ai/guidelines/envkit.md";
pub const UPDATE_ARGS: [&str; 2] = ["boost:update", "--no-interaction"];

const GUIDELINE_BODY: &str = "# EnvKit local environment

Some developers on this project run it with EnvKit (a local web-dev stack). These notes apply only if you use EnvKit; on any other setup, ignore them.

- If you use EnvKit, the app is served at its `.test` address over HTTPS. Don't run `php artisan serve` or start another web server.
- `php` and `composer` in this project run the site's pinned PHP version through EnvKit's launchers; in a terminal opened from EnvKit, `node` and `npm` use the version from `.nvmrc`. Run them as usual; don't switch versions globally.
- Databases (MySQL/MariaDB, PostgreSQL, MongoDB), Redis and Mailpit are EnvKit services. Use the connection values in `.env`; don't start your own database, cache or mail server.
- EnvKit can run this site's queue workers and scheduler. When they are configured there, don't start `queue:work`, `queue:listen` or `schedule:work` by hand; restart them through EnvKit instead.
- EnvKit's MCP server (`envkit`) can report site details (`site_detail`), logs (`list_logs`, `tail_log`), Debug window events such as dumps, queries, mail and jobs (`debug_tail`), services (`status_live`), workers (`get_site_workers`) and databases (`databases_overview`, `db_connections`). Prefer it over guessing local state.
";

pub fn render_guideline(version: u32) -> String {
    format!("<!-- envkit-guideline v{version} — written by EnvKit; EnvKit replaces this file when you update it from the app. -->\n{GUIDELINE_BODY}")
}

/// Marker version in a guideline file, or None when it isn't EnvKit's (`<!--\s*envkit-guideline\s+v(\d+)\b`).
pub fn parse_version(content: &str) -> Option<u32> {
    let mut rest = content;
    while let Some(i) = rest.find("<!--") {
        let after = rest[i + 4..].trim_start();
        if let Some(tail) = after.strip_prefix("envkit-guideline") {
            let t = tail.trim_start();
            if tail.len() != t.len() {
                if let Some(num) = t.strip_prefix('v') {
                    let digits: String = num.chars().take_while(char::is_ascii_digit).collect();
                    let boundary = num[digits.len()..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                    if !digits.is_empty() && boundary {
                        return digits.parse().ok();
                    }
                }
            }
        }
        rest = &rest[i + 4..];
    }
    None
}

fn read_json(file: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(file).ok()?;
    let v: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
    v.is_object().then_some(v)
}

/// laravel/boost in composer.json (require or require-dev) or in vendor/.
pub fn detect_boost(root: &Path) -> bool {
    if let Some(c) = read_json(&root.join("composer.json")) {
        for key in ["require-dev", "require"] {
            if c[key].as_object().is_some_and(|d| d.contains_key("laravel/boost")) {
                return true;
            }
        }
    }
    root.join("vendor/laravel/boost").is_dir()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Unavailable,
    Missing,
    Outdated,
    Current,
    Foreign,
}

pub struct Status {
    pub state: State,
    pub path: PathBuf,
    pub installed: Option<u32>,
}

pub fn status(root: &Path, framework: &str) -> Status {
    // Native separators, like Electron's path.join (the path is printed).
    let path = RELPATH.split('/').fold(root.to_path_buf(), |p, part| p.join(part));
    if framework != "laravel" || !detect_boost(root) {
        return Status { state: State::Unavailable, path, installed: None };
    }
    match envkit_core::base::atomic::read_if_there(&path) {
        Ok(None) => Status { state: State::Missing, path, installed: None },
        // It is there, and nothing says that it is EnvKit's.
        Err(_) => Status { state: State::Foreign, path, installed: None },
        Ok(Some(bytes)) => match parse_version(&String::from_utf8_lossy(&bytes)) {
            None => Status { state: State::Foreign, path, installed: None },
            Some(v) => Status { state: if v < GUIDELINE_VERSION { State::Outdated } else { State::Current }, path, installed: Some(v) },
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum FileChange {
    Created,
    Updated,
    Unchanged,
}

#[derive(Debug)]
pub struct Written {
    pub path: PathBuf,
    pub file: FileChange,
    pub version: u32,
}

/// Writes the guideline file. Refuses (nothing written) when the site isn't Laravel with Boost, or
/// when an envkit.md EnvKit did not write is in the way and `overwrite` isn't set.
pub fn write_guideline(root: &Path, framework: &str, overwrite: bool) -> Result<Written, String> {
    if framework != "laravel" {
        return Err("Not a Laravel project".into());
    }
    let st = status(root, framework);
    if st.state == State::Unavailable {
        return Err("Laravel Boost is not installed in this project (laravel/boost in composer.json).".into());
    }
    if st.state == State::Foreign && !overwrite {
        return Err(format!("{RELPATH} already exists and was not written by EnvKit — pass overwrite to replace it."));
    }
    let mut file = FileChange::Unchanged;
    // A newer EnvKit's file is left alone (never downgrade); ours is only rewritten when it differs.
    if st.state != State::Current {
        if let Some(dir) = st.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&st.path, render_guideline(GUIDELINE_VERSION)).map_err(|e| format!("{}: {e}", st.path.display()))?;
        file = if st.state == State::Missing { FileChange::Created } else { FileChange::Updated };
    }
    Ok(Written { path: st.path, file, version: st.installed.unwrap_or(0).max(GUIDELINE_VERSION) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laravel_with_boost() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("composer.json"), r#"{"require-dev":{"laravel/boost":"^1.0"}}"#).unwrap();
        d
    }

    #[test]
    fn marker_versions() {
        assert_eq!(parse_version(&render_guideline(1)), Some(1));
        assert_eq!(parse_version(&render_guideline(12)), Some(12));
        assert_eq!(parse_version("<!--envkit-guideline v3 -->"), Some(3));
        assert_eq!(parse_version("# my own notes"), None);
        assert_eq!(parse_version("<!-- envkit-guideline vx -->"), None);
        assert_eq!(parse_version("<!-- envkit-guideline v2x -->"), None, "needs a word boundary after the digits");
        assert_eq!(parse_version("text <!-- other --> <!-- envkit-guideline v4 -->"), Some(4));
    }

    #[test]
    fn detection() {
        let d = tempfile::tempdir().unwrap();
        assert!(!detect_boost(d.path()));
        std::fs::write(d.path().join("composer.json"), "\u{feff}{\"require\":{\"laravel/boost\":\"*\"}}").unwrap();
        assert!(detect_boost(d.path()), "a BOM is tolerated");
        let v = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(v.path().join("vendor/laravel/boost")).unwrap();
        assert!(detect_boost(v.path()));
    }

    #[test]
    fn writes_updates_and_refuses() {
        let d = laravel_with_boost();
        assert!(write_guideline(d.path(), "generic", false).unwrap_err().contains("Not a Laravel"));
        assert!(write_guideline(tempfile::tempdir().unwrap().path(), "laravel", false).unwrap_err().starts_with("Laravel Boost is not installed"));

        let w = write_guideline(d.path(), "laravel", false).unwrap();
        assert_eq!((w.file, w.version), (FileChange::Created, 1));
        assert_eq!(std::fs::read_to_string(d.path().join(RELPATH)).unwrap(), render_guideline(1));
        // Already current: left alone.
        assert_eq!(write_guideline(d.path(), "laravel", false).unwrap().file, FileChange::Unchanged);
        // An older marker is replaced; a newer one never downgraded.
        std::fs::write(d.path().join(RELPATH), "<!-- envkit-guideline v0 -->\nold").unwrap();
        assert_eq!(write_guideline(d.path(), "laravel", false).unwrap().file, FileChange::Updated);
        std::fs::write(d.path().join(RELPATH), "<!-- envkit-guideline v9 -->\nnewer").unwrap();
        let w = write_guideline(d.path(), "laravel", false).unwrap();
        assert_eq!((w.file, w.version), (FileChange::Unchanged, 9));
        assert!(std::fs::read_to_string(d.path().join(RELPATH)).unwrap().contains("newer"));
        // The user's own file: refused, unless overwrite.
        std::fs::write(d.path().join(RELPATH), "mine").unwrap();
        let e = write_guideline(d.path(), "laravel", false).unwrap_err();
        assert_eq!(e, ".ai/guidelines/envkit.md already exists and was not written by EnvKit — pass overwrite to replace it.");
        assert_eq!(std::fs::read_to_string(d.path().join(RELPATH)).unwrap(), "mine");
        assert_eq!(write_guideline(d.path(), "laravel", true).unwrap().file, FileChange::Updated);
    }

    #[test]
    fn unreadable_as_utf8_guideline_is_not_ours() {
        let d = laravel_with_boost();
        std::fs::create_dir_all(d.path().join(RELPATH).parent().unwrap()).unwrap();
        std::fs::write(d.path().join(RELPATH), b"my notes, caf\xe9").unwrap();
        assert!(write_guideline(d.path(), "laravel", false).unwrap_err().contains("was not written by EnvKit"));
        assert_eq!(std::fs::read(d.path().join(RELPATH)).unwrap(), b"my notes, caf\xe9");
    }
}
