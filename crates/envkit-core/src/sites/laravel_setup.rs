//! One-click Laravel (Sites → New project → Laravel, and Prepare Laravel on an existing
//! project): the pure parts. Which PHP to run, what the .env should say for EnvKit's servers,
//! what an existing .env would change, and whether a folder is a Laravel app (incl. the
//! shared-hosting `public_html/` + `core/` layout). The engine runs the steps
//! (`engine.rs`: `create_laravel_app`, `laravel_prepare_plan`, `laravel_prepare`).

use std::path::{Path, PathBuf};

/// The database a new project uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Db {
    Mysql,
    Pgsql,
    Sqlite,
}

impl Db {
    pub fn parse(s: &str) -> Result<Db, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mysql" | "mariadb" => Ok(Db::Mysql),
            "pgsql" | "postgres" | "postgresql" => Ok(Db::Pgsql),
            "sqlite" => Ok(Db::Sqlite),
            other => Err(format!("Unknown database {other:?} — use mysql, pgsql or sqlite.")),
        }
    }
    /// EnvKit's service id (and supervisor unit) for the server, None for SQLite.
    pub fn service(self) -> Option<&'static str> {
        match self {
            Db::Mysql => Some("mariadb"),
            Db::Pgsql => Some("postgres"),
            Db::Sqlite => None,
        }
    }
    /// Laravel's DB_CONNECTION.
    pub fn connection(self) -> &'static str {
        match self {
            Db::Mysql => "mysql",
            Db::Pgsql => "pgsql",
            Db::Sqlite => "sqlite",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Db::Mysql => "MySQL/MariaDB",
            Db::Pgsql => "PostgreSQL",
            Db::Sqlite => "SQLite",
        }
    }
}

/// The step ids a progress line starts with (`[step:<id>] text`); the dialog's checklist.
pub mod step {
    pub const PHP: &str = "php";
    pub const COMPOSER: &str = "composer";
    pub const DATABASE: &str = "database";
    pub const NODE: &str = "node";
    pub const CREATE: &str = "create";
    pub const INSTALL: &str = "install";
    pub const ENV: &str = "env";
    pub const KEY: &str = "key";
    pub const MIGRATE: &str = "migrate";
    pub const ASSETS: &str = "assets";
    pub const STORAGE: &str = "storage";
    pub const SITE: &str = "site";
}

/// `[step:<id>] <text>`: one progress line the dialog files under its step.
pub fn step_line(id: &str, text: &str) -> String {
    format!("[step:{id}] {text}")
}

/// New Laravel project with no installed PHP new enough on a system EnvKit can't install PHP on
/// (Linux: the distribution's packages provide it). An instruction the window shows.
pub const NO_NEW_PHP_MESSAGE: &str = "No installed PHP is 8.2 or newer, and EnvKit can't install PHP on this system. Install your distribution's PHP 8.2 or newer (with PHP-FPM), then try again.";

/// What a new project asks of PHP: the newest Laravel needs 8.3, the one before 8.2.
pub const NEW_PROJECT_PHP: [&str; 2] = [">=8.3", ">=8.2"];

fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect()
}

/// The newest installed PHP that satisfies `constraint` (composer's `require.php`). A constraint
/// that doesn't parse picks nothing (the caller keeps the default rather than guessing).
pub fn newest_satisfying(installed: &[String], constraint: &str) -> Option<String> {
    let mut ok: Vec<&String> = installed.iter().filter(|v| crate::sites::doctor::php_requirement_satisfied(Some(constraint), Some(v)) == Some(true)).collect();
    ok.sort_by_key(|v| version_key(v));
    ok.last().map(|v| v.to_string())
}

/// The PHP a new project runs on: the newest installed one the newest Laravel supports, else
/// the newest the one before supports. None = nothing installed is new enough (install one).
pub fn pick_new_project_php(installed: &[String]) -> Option<String> {
    NEW_PROJECT_PHP.iter().find_map(|c| newest_satisfying(installed, c))
}

/// The PHP an existing project should run on: `default` when it satisfies the project's
/// `require.php` (or there is none, or it doesn't parse); else the newest installed one that
/// does; None when none does (the doctor reports that).
pub fn pick_existing_php(installed: &[String], default: Option<&str>, constraint: Option<&str>) -> Option<String> {
    let Some(c) = constraint.map(str::trim).filter(|c| !c.is_empty()) else { return default.map(str::to_string) };
    match (default, crate::sites::doctor::php_requirement_satisfied(Some(c), default)) {
        (Some(d), Some(true) | None) => Some(d.to_string()),
        _ => newest_satisfying(installed, c),
    }
}

/// A Laravel app found in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Where artisan, composer.json, vendor/ and .env live (the root, or `core/`).
    pub app_dir: PathBuf,
    /// The served folder (`public/`, or `public_html/` on the shared-hosting layout).
    pub doc_root: PathBuf,
}

/// composer.json `require` (or `require-dev`) names laravel/framework.
pub fn requires_laravel_framework(app: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(app.join("composer.json")) else { return false };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else { return false };
    ["require", "require-dev"].iter().any(|k| json[k].get("laravel/framework").is_some())
}

/// detect: artisan + composer.json requiring laravel/framework, in the root or in the app dir
/// a `public_html/index.php` boots (`../core/bootstrap/app.php`).
pub fn detect(root: &Path) -> Option<Project> {
    let doc = crate::sites::framework::subfolder_laravel_docroot(root);
    let app = crate::sites::framework::laravel_app_base(root, doc.as_deref());
    if !(app.join("artisan").is_file() && requires_laravel_framework(&app)) {
        return None;
    }
    let doc_root = doc.unwrap_or_else(|| app.join("public"));
    Some(Project { app_dir: app, doc_root })
}

/// The settings a project's .env gets for EnvKit's stack.
pub struct EnvTarget<'a> {
    pub app_url: &'a str,
    pub db: Db,
    pub db_host: &'a str,
    pub db_port: u16,
    pub db_name: &'a str,
    pub db_user: &'a str,
    pub db_password: &'a str,
    /// Mailpit's SMTP (host, port) when it is installed.
    pub mail: Option<(&'a str, u16)>,
}

/// The keys and values EnvKit sets. SQLite keeps Laravel's own database/database.sqlite.
pub fn env_entries(t: &EnvTarget) -> Vec<(String, String)> {
    let mut v = vec![("APP_URL".to_string(), t.app_url.trim_end_matches('/').to_string()), ("DB_CONNECTION".into(), t.db.connection().into())];
    if t.db != Db::Sqlite {
        v.extend([
            ("DB_HOST".to_string(), t.db_host.to_string()),
            ("DB_PORT".into(), t.db_port.to_string()),
            ("DB_DATABASE".into(), t.db_name.to_string()),
            ("DB_USERNAME".into(), t.db_user.to_string()),
            ("DB_PASSWORD".into(), t.db_password.to_string()),
        ]);
    }
    if let Some((host, port)) = t.mail {
        v.extend([("MAIL_MAILER".to_string(), "smtp".to_string()), ("MAIL_HOST".into(), host.to_string()), ("MAIL_PORT".into(), port.to_string())]);
    }
    v
}

/// Session/cache drivers that need a server EnvKit may not run (redis, memcached, dynamodb):
/// `file` instead, which always works. `database` is kept: the migration makes its tables.
pub fn driver_fixes(content: &str) -> Vec<(String, String)> {
    ["SESSION_DRIVER", "CACHE_STORE", "CACHE_DRIVER"]
        .iter()
        .filter(|k| env_value(content, k).is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "redis" | "memcached" | "dynamodb")))
        .map(|k| (k.to_string(), "file".to_string()))
        .collect()
}

fn split_line(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    let t = t.strip_prefix("export ").unwrap_or(t);
    let (k, v) = t.split_once('=')?;
    let k = k.trim();
    (!k.is_empty() && !k.starts_with('#') && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then_some((k, v))
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    let quoted = v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')));
    if quoted {
        return v[1..v.len() - 1].to_string();
    }
    // An unquoted value ends at an inline comment.
    v.split(" #").next().unwrap_or(v).trim().to_string()
}

/// The active value of `key` (the last line that sets it), None when no line sets it.
pub fn env_value(content: &str, key: &str) -> Option<String> {
    content.lines().filter_map(split_line).filter(|(k, _)| *k == key).map(|(_, v)| unquote(v)).next_back()
}

/// APP_KEY missing or empty.
pub fn app_key_missing(content: &str) -> bool {
    env_value(content, "APP_KEY").is_none_or(|k| k.trim_start_matches("base64:").trim().is_empty())
}

/// A value the way Laravel's own .env writes it: bare when it is a plain word, quoted otherwise.
pub fn format_value(value: &str) -> String {
    if value.chars().all(|c| c.is_ascii_alphanumeric() || "_.:/@-".contains(c)) {
        value.to_string()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// `# KEY=…` / `#KEY=…`: a commented-out setting Laravel's .env.example ships (Laravel 11+
/// comments DB_HOST… out under SQLite).
fn commented_key(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix('#')?.trim_start();
    split_line(rest).map(|(k, _)| k)
}

/// The .env with `entries` set: an active line is replaced, else a commented-out one is
/// uncommented in place, else the key is appended. Returns the text and the keys whose value
/// changed. Line endings follow the file.
pub fn patch_env(content: &str, entries: &[(String, String)]) -> (String, Vec<String>) {
    let crlf = content.contains("\r\n");
    let mut lines: Vec<String> = content.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let mut changed = vec![];
    for (key, value) in entries {
        let line = format!("{key}={}", format_value(value));
        let current = env_value(&lines.join("\n"), key);
        if current.as_deref() == Some(value.as_str()) {
            continue;
        }
        changed.push(key.clone());
        if let Some(i) = lines.iter().rposition(|l| split_line(l).is_some_and(|(k, _)| k == key)) {
            lines[i] = line;
        } else if let Some(i) = lines.iter().position(|l| commented_key(l) == Some(key.as_str())) {
            lines[i] = line;
        } else {
            lines.push(line);
        }
    }
    let nl = if crlf { "\r\n" } else { "\n" };
    (format!("{}{nl}", lines.join(nl)), changed)
}

/// What setting `entries` would change in an existing .env: (key, current value, new value).
pub fn env_diff(content: &str, entries: &[(String, String)]) -> Vec<(String, Option<String>, String)> {
    entries.iter().filter_map(|(k, v)| {
        let cur = env_value(content, k);
        (cur.as_deref() != Some(v.as_str())).then(|| (k.clone(), cur, v.clone()))
    }).collect()
}

/// The database an .env names: (DB_CONNECTION, DB_DATABASE), defaults as Laravel reads them.
pub fn env_database(content: &str) -> (String, String) {
    let conn = env_value(content, "DB_CONNECTION").filter(|c| !c.is_empty()).unwrap_or_else(|| "sqlite".into());
    let db = env_value(content, "DB_DATABASE").unwrap_or_default();
    (conn, db)
}

/// Which EnvKit server a DB_CONNECTION runs on.
pub fn connection_service(conn: &str) -> Option<&'static str> {
    match conn {
        "mysql" | "mariadb" => Some("mariadb"),
        "pgsql" => Some("postgres"),
        _ => None,
    }
}

/// `storage:link` made: `<doc root>/storage` exists (a link or a folder).
pub fn storage_linked(doc_root: &Path) -> bool {
    std::fs::symlink_metadata(doc_root.join("storage")).is_ok()
}

/// What to do about [`package_list_unreadable`].
pub const PACKAGE_LIST_HINT: &str = "This Laravel version can't read the package list Composer 2 writes in vendor/, so none of its commands start. Update laravel/framework to a release that can (5.5.49, 5.6.40, 5.7.29, 5.8.38, 6.18.7, 7.6 or newer) with `composer update laravel/framework` in the project's folder, then try again. If the version stays the same, composer.json pins it: loosen its laravel/framework constraint (for example `~5.5.0` instead of `5.5.0`) and run the update again.";

/// Laravel's PackageManifest stopped on vendor/composer/installed.json: Composer 2 puts the
/// packages under a `packages` key, and a Laravel from before that looks for them at the top.
pub fn package_list_unreadable(output: &str) -> bool {
    output.contains("PackageManifest.php") && (output.contains("Undefined index: name") || output.contains("Undefined array key \"name\""))
}

/// A failed step's error, with the next step when the project's Laravel is too old for Composer 2.
pub fn step_error(e: String) -> String {
    if package_list_unreadable(&e) { format!("{e}\n\n{PACKAGE_LIST_HINT}") } else { e }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_laravel_too_old_for_composer_2_says_what_to_update() {
        let reported = "In PackageManifest.php line 131:\r\n                         \r\n  Undefined index: name";
        assert_eq!(step_error(reported.into()), format!("{reported}\n\n{PACKAGE_LIST_HINT}"));
        for other in ["In PackageManifest.php line 168:\n\n  The bootstrap/cache directory must be present and writable.", "In Shop.php line 12:\n\n  Undefined index: name"] {
            assert_eq!(step_error(other.into()), other);
        }
    }

    #[test]
    fn new_project_php_is_the_newest_laravel_supports() {
        assert_eq!(pick_new_project_php(&s(&["8.1.31", "8.4.12", "8.3.20"])), Some("8.4.12".into()));
        assert_eq!(pick_new_project_php(&s(&["8.1.31", "8.2.28"])), Some("8.2.28".into()), "falls back to the previous Laravel's floor");
        assert_eq!(pick_new_project_php(&s(&["7.4.33", "8.1.31"])), None, "nothing new enough: install one");
        assert_eq!(pick_new_project_php(&[]), None);
    }

    #[test]
    fn existing_project_php_follows_composer_json() {
        let all = s(&["8.1.31", "8.2.28", "8.4.12"]);
        assert_eq!(pick_existing_php(&all, Some("8.4.12"), Some("^8.2")), Some("8.4.12".into()), "the default satisfies it");
        assert_eq!(pick_existing_php(&all, Some("8.4.12"), Some("^8.1 <8.3")), Some("8.2.28".into()));
        assert_eq!(pick_existing_php(&all, Some("8.4.12"), Some("~8.1.0")), Some("8.1.31".into()));
        assert_eq!(pick_existing_php(&all, Some("8.4.12"), Some("^7.4")), None, "nothing installed fits");
        assert_eq!(pick_existing_php(&all, Some("8.4.12"), None), Some("8.4.12".into()));
        assert_eq!(pick_existing_php(&all, Some("8.4.12"), Some("weird")), Some("8.4.12".into()), "unparsed: keep the default");
    }

    #[test]
    fn env_for_mysql_uncomments_laravel_11_lines() {
        let example = "APP_NAME=Laravel\nAPP_KEY=\nAPP_URL=http://localhost\n\nDB_CONNECTION=sqlite\n# DB_HOST=127.0.0.1\n# DB_PORT=3306\n# DB_DATABASE=laravel\n# DB_USERNAME=root\n# DB_PASSWORD=\n\nSESSION_DRIVER=database\nMAIL_MAILER=log\nMAIL_HOST=127.0.0.1\nMAIL_PORT=2525\n";
        let e = env_entries(&EnvTarget { app_url: "https://shop.test/", db: Db::Mysql, db_host: "127.0.0.1", db_port: 3307, db_name: "shop", db_user: "root", db_password: "", mail: Some(("127.0.0.1", 1025)) });
        let (out, changed) = patch_env(example, &e);
        assert_eq!(
            out,
            "APP_NAME=Laravel\nAPP_KEY=\nAPP_URL=https://shop.test\n\nDB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3307\nDB_DATABASE=shop\nDB_USERNAME=root\nDB_PASSWORD=\n\nSESSION_DRIVER=database\nMAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT=1025\n"
        );
        assert_eq!(changed, ["APP_URL", "DB_CONNECTION", "DB_HOST", "DB_PORT", "DB_DATABASE", "DB_USERNAME", "DB_PASSWORD", "MAIL_MAILER", "MAIL_PORT"]);
        assert_eq!(patch_env(&out, &e).1, Vec::<String>::new(), "a second run changes nothing");
    }

    #[test]
    fn env_for_sqlite_and_crlf_and_appends() {
        let e = env_entries(&EnvTarget { app_url: "https://a.test", db: Db::Sqlite, db_host: "", db_port: 0, db_name: "", db_user: "", db_password: "", mail: None });
        assert_eq!(e.len(), 2);
        let (out, changed) = patch_env("APP_URL=\"http://localhost\"\r\nDB_CONNECTION=mysql\r\n", &e);
        assert_eq!(out, "APP_URL=https://a.test\r\nDB_CONNECTION=sqlite\r\n");
        assert_eq!(changed.len(), 2);
        let (out, _) = patch_env("A=1", &[("DB_PASSWORD".into(), "p w\"x".into())]);
        assert_eq!(out, "A=1\nDB_PASSWORD=\"p w\\\"x\"\n");
    }

    #[test]
    fn reads_values_keys_and_diffs() {
        let env = "APP_KEY=\"\"\nDB_CONNECTION=pgsql # local\nexport DB_DATABASE='blog'\nSESSION_DRIVER=redis\nCACHE_STORE=database\n";
        assert!(app_key_missing(env));
        assert!(app_key_missing("APP_KEY=base64:\n"));
        assert!(app_key_missing("APP_NAME=x\n"));
        assert!(!app_key_missing("APP_KEY=base64:abc=\n"));
        assert_eq!(env_database(env), ("pgsql".into(), "blog".into()));
        assert_eq!(env_database(""), ("sqlite".into(), String::new()));
        assert_eq!(driver_fixes(env), vec![("SESSION_DRIVER".to_string(), "file".to_string())]);
        let d = env_diff(env, &[("DB_DATABASE".into(), "blog".into()), ("DB_PORT".into(), "5433".into())]);
        assert_eq!(d, vec![("DB_PORT".to_string(), None, "5433".to_string())]);
        assert_eq!(connection_service("mariadb"), Some("mariadb"));
        assert_eq!(connection_service("sqlite"), None);
        assert_eq!(Db::parse("PostgreSQL").map(Db::service), Ok(Some("postgres")));
        assert!(Db::parse("oracle").is_err());
    }

    #[test]
    fn detects_laravel_in_the_root_and_the_core_layout() {
        let t = tempfile::tempdir().unwrap();
        let lara = t.path().join("lara");
        std::fs::create_dir_all(lara.join("public")).unwrap();
        std::fs::write(lara.join("artisan"), "").unwrap();
        std::fs::write(lara.join("composer.json"), r#"{"require":{"php":"^8.2","laravel/framework":"^12.0"}}"#).unwrap();
        assert_eq!(detect(&lara), Some(Project { app_dir: lara.clone(), doc_root: lara.join("public") }));

        // Shared-hosting layout: public_html/index.php boots ../core.
        let site = t.path().join("site");
        let core = site.join("core");
        std::fs::create_dir_all(core.join("bootstrap")).unwrap();
        std::fs::create_dir_all(site.join("public_html")).unwrap();
        std::fs::write(core.join("artisan"), "").unwrap();
        std::fs::write(core.join("bootstrap").join("app.php"), "").unwrap();
        std::fs::write(core.join("composer.json"), r#"{"require":{"laravel/framework":"^10.0"}}"#).unwrap();
        std::fs::write(site.join("public_html").join("index.php"), "<?php require __DIR__.'/../core/vendor/autoload.php'; $app = require_once __DIR__.'/../core/bootstrap/app.php';").unwrap();
        let p = detect(&site).unwrap();
        assert_eq!(p.app_dir.canonicalize().unwrap(), core.canonicalize().unwrap());
        assert_eq!(p.doc_root, site.join("public_html"));

        // artisan without laravel/framework (e.g. a Laravel Zero CLI) is not a site to prepare.
        let zero = t.path().join("zero");
        std::fs::create_dir_all(&zero).unwrap();
        std::fs::write(zero.join("artisan"), "").unwrap();
        std::fs::write(zero.join("composer.json"), r#"{"require":{"laravel-zero/framework":"^11"}}"#).unwrap();
        assert_eq!(detect(&zero), None);
        assert_eq!(detect(&t.path().join("missing")), None);
    }
}
