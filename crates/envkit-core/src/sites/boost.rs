//! The Laravel Boost guideline (Electron's boost-guideline.ts): `.ai/guidelines/envkit.md`
//! describing how the project runs under EnvKit, then `php artisan boost:update --no-interaction`
//! so Boost regenerates its agent files. Written only when asked, never on detection.

use std::path::Path;

use serde_json::{json, Value};

/// Bump when the body changes so existing files show "Update".
pub const VERSION: u64 = 1;
pub const RELPATH: &str = ".ai/guidelines/envkit.md";
pub const UPDATE_ARGS: &[&str] = &["boost:update", "--no-interaction"];

const BODY: &str = "# EnvKit local environment

Some developers on this project run it with EnvKit (a local web-dev stack). These notes apply only if you use EnvKit; on any other setup, ignore them.

- If you use EnvKit, the app is served at its `.test` address over HTTPS. Don't run `php artisan serve` or start another web server.
- `php` and `composer` in this project run the site's pinned PHP version through EnvKit's launchers; in a terminal opened from EnvKit, `node` and `npm` use the version from `.nvmrc`. Run them as usual; don't switch versions globally.
- Databases (MySQL/MariaDB, PostgreSQL, MongoDB), Redis and Mailpit are EnvKit services. Use the connection values in `.env`; don't start your own database, cache or mail server.
- EnvKit can run this site's queue workers and scheduler. When they are configured there, don't start `queue:work`, `queue:listen` or `schedule:work` by hand; restart them through EnvKit instead.
- EnvKit's MCP server (`envkit`) can report site details (`site_detail`), logs (`list_logs`, `tail_log`), Debug window events such as dumps, queries, mail and jobs (`debug_tail`), services (`status_live`), workers (`get_site_workers`) and databases (`databases_overview`, `db_connections`). Prefer it over guessing local state.
";

/// The whole file (machine-independent).
pub fn render(version: u64) -> String {
    format!("<!-- envkit-guideline v{version} — written by EnvKit; EnvKit replaces this file when you update it from the app. -->\n{BODY}")
}

/// The marker's version, or None when the file isn't EnvKit's.
pub fn parse_version(content: &str) -> Option<u64> {
    let re = regex::Regex::new(r"<!--\s*envkit-guideline\s+v(\d+)\b").ok()?;
    re.captures(content)?.get(1)?.as_str().parse().ok()
}

fn read_json(file: &Path) -> Option<serde_json::Map<String, Value>> {
    let raw = std::fs::read_to_string(file).ok()?;
    serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')).ok()?.as_object().cloned()
}

/// laravel/boost in composer.json (require or require-dev), or vendor/laravel/boost.
pub fn detect(root: &Path) -> bool {
    if let Some(c) = read_json(&root.join("composer.json")) {
        if ["require-dev", "require"].iter().any(|k| c.get(*k).and_then(Value::as_object).is_some_and(|d| d.contains_key("laravel/boost"))) {
            return true;
        }
    }
    root.join("vendor").join("laravel").join("boost").is_dir()
}

/// boost.json: missing (boost:update refuses), guidelines-off (it does nothing), or ok.
fn config_state(root: &Path) -> &'static str {
    let file = root.join("boost.json");
    if !file.exists() {
        return "missing";
    }
    match read_json(&file) {
        None => "ok",
        Some(c) if c.get("guidelines") == Some(&Value::Bool(true)) => "ok",
        Some(_) => "guidelines-off",
    }
}

/// getBoostGuidelineStatus: unavailable / missing / outdated / current / foreign (an envkit.md
/// without EnvKit's marker, never overwritten unless asked).
pub fn status(root: &Path, framework: &str) -> Value {
    let file = root.join(RELPATH);
    let boost = framework == "laravel" && detect(root);
    let base = |state: &str, installed: Option<u64>, cfg: &str| json!({ "state": state, "boost": boost, "path": file, "installedVersion": installed, "currentVersion": VERSION, "boostConfig": cfg });
    if !boost {
        return base("unavailable", None, "ok");
    }
    let cfg = config_state(root);
    let content = match crate::base::atomic::read_if_there(&file) {
        Ok(None) => return base("missing", None, cfg),
        Ok(Some(bytes)) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => return base("foreign", None, cfg),
    };
    match parse_version(&content) {
        None => base("foreign", None, cfg),
        Some(v) => base(if v < VERSION { "outdated" } else { "current" }, Some(v), cfg),
    }
}

/// addBoostGuideline's file step: refuses (nothing written) without Boost, or over a foreign
/// file unless `overwrite`. A newer EnvKit's file is left alone. Returns (status, file action).
pub fn write(root: &Path, framework: &str, overwrite: bool) -> Result<(Value, &'static str), String> {
    if framework != "laravel" {
        return Err("Not a Laravel project".into());
    }
    let st = status(root, framework);
    match st["state"].as_str() {
        Some("unavailable") => return Err("Laravel Boost is not installed in this project (laravel/boost in composer.json).".into()),
        Some("foreign") if !overwrite => return Err(format!("{RELPATH} already exists and was not written by EnvKit — pass overwrite to replace it.")),
        _ => {}
    }
    if st["state"] == "current" {
        return Ok((st, "unchanged"));
    }
    let file = root.join(RELPATH);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&file, render(VERSION)).map_err(|e| format!("{}: {e}", file.display()))?;
    let action = if st["state"] == "missing" { "created" } else { "updated" };
    Ok((st, action))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_and_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(status(root, "laravel")["state"], "unavailable");
        assert_eq!(write(root, "laravel", false).unwrap_err(), "Laravel Boost is not installed in this project (laravel/boost in composer.json).");
        assert_eq!(write(root, "wordpress", false).unwrap_err(), "Not a Laravel project");
        std::fs::write(root.join("composer.json"), "\u{feff}{\"require-dev\":{\"laravel/boost\":\"^1.0\"}}").unwrap();
        assert_eq!(status(root, "laravel")["state"], "missing");
        assert_eq!(status(root, "laravel")["boostConfig"], "missing");
        assert_eq!(status(root, "symfony")["state"], "unavailable");
        std::fs::write(root.join("boost.json"), r#"{"guidelines":false}"#).unwrap();
        let (_, action) = write(root, "laravel", false).unwrap();
        assert_eq!(action, "created");
        let st = status(root, "laravel");
        assert_eq!((st["state"].clone(), st["installedVersion"].clone(), st["boostConfig"].clone()), (json!("current"), json!(1), json!("guidelines-off")));
        assert_eq!(write(root, "laravel", false).unwrap().1, "unchanged");
        std::fs::write(root.join(RELPATH), "<!-- envkit-guideline v0 -->\nold").unwrap();
        assert_eq!(status(root, "laravel")["state"], "outdated");
        assert_eq!(write(root, "laravel", false).unwrap().1, "updated");
        std::fs::write(root.join(RELPATH), "my own notes").unwrap();
        assert_eq!(write(root, "laravel", false).unwrap_err(), ".ai/guidelines/envkit.md already exists and was not written by EnvKit — pass overwrite to replace it.");
        assert_eq!(write(root, "laravel", true).unwrap().1, "updated");
        assert!(std::fs::read_to_string(root.join(RELPATH)).unwrap().starts_with("<!-- envkit-guideline v1 — written by EnvKit;"));
        assert_eq!(parse_version("<!--envkit-guideline v7 -->"), Some(7));
    }

    #[test]
    fn unreadable_as_utf8_guideline_is_not_ours() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("composer.json"), r#"{"require-dev":{"laravel/boost":"^1.0"}}"#).unwrap();
        std::fs::create_dir_all(d.path().join(RELPATH).parent().unwrap()).unwrap();
        std::fs::write(d.path().join(RELPATH), b"my notes, caf\xe9").unwrap();
        assert!(write(d.path(), "laravel", false).unwrap_err().contains("was not written by EnvKit"));
        assert_eq!(std::fs::read(d.path().join(RELPATH)).unwrap(), b"my notes, caf\xe9");
    }
}
