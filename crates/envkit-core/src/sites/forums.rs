//! Forum software in Sites → New project (Env-Kit/envkit-releases#233): Flarum
//! (`composer create-project flarum/flarum`, installed with `php flarum install --file=…`) and
//! phpBB (the official release zip from EnvKit's mirror, download.phpbb.com as the fallback,
//! checked by sha256, installed with `php install/phpbbcli.php install …`). The pure parts live
//! here: the install files, the extensions each one needs, the phpBB download and unpack, and
//! the admin details check. Engine::create_flarum / create_phpbb (engine_forums.rs) run them.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::{Artifact, Fetch, Format};
use crate::base::paths::DataDir;

/// Bumping it = download the new zip once, check it against download.phpbb.com's .sha256,
/// upload it to the `services` prerelease, and update both constants.
pub const PHPBB_VERSION: &str = "3.3.19";
pub const PHPBB_SHA256: &str = "1530e5cabf7ecc9ecfaed3fa13da79f9e8a514623beafababc8800b5ce966de9";

/// Flarum 2 requires PHP 8.3 (flarum/core ^2.0), and its laminas/laminas-stratigility ^3.10
/// stops at PHP 8.5 (3.14: ~8.2–~8.5), so Composer refuses PHP 8.6 ("your php version (8.6.0)
/// does not satisfy that requirement"). Checked against Packagist 2026-12-06; raise the cap when
/// a stratigility 3.x release adds the next PHP.
pub const FLARUM_PHP: &str = ">=8.3 <8.6";
/// The branch installed when no PHP in [`FLARUM_PHP`] is.
pub const FLARUM_PHP_INSTALL: &str = "8.5";
/// [`FLARUM_PHP`] in words, for the error when none is installed.
pub const FLARUM_PHP_NEED: &str = "between 8.3 and 8.5 (Flarum 2 and its libraries need it)";
/// phpBB 3.3 runs on PHP 7.2 and newer; its own docs list up to 8.3/8.4, so a newer PHP is
/// used only when nothing in range is installed.
pub const PHPBB_PHP: [&str; 2] = [">=7.2 <8.5", ">=7.2"];

/// The newest installed PHP in the first of `ranges` that has one (Composer constraints).
pub fn pick_php(installed: &[String], ranges: &[&str]) -> Option<String> {
    ranges.iter().find_map(|r| crate::sites::laravel_setup::newest_satisfying(installed, r))
}

/// What Flarum's installer checks (Installation::prerequisites) plus pdo_mysql for EnvKit's
/// MariaDB and intl (#233). Turned on when the PHP has them; the ones PHP builds in are
/// skipped by the extension list.
pub const FLARUM_EXTENSIONS: &[&str] = &["curl", "fileinfo", "gd", "intl", "mbstring", "openssl", "pdo_mysql", "zip"];
/// phpBB's required mbstring, its mysqli driver and GD (optional: CAPTCHA images, thumbnails).
pub const PHPBB_EXTENSIONS: &[&str] = &["gd", "mbstring", "mysqli"];

/// The forum one-click flows' admin account.
#[derive(Debug)]
pub struct Admin {
    pub title: String,
    pub user: String,
    pub password: String,
    pub email: String,
}

/// The admin details from the dialog: user, password and email required, the password at
/// least 8 characters (Flarum's own minimum; phpBB's is 6), the user name 3 to 20 characters
/// (phpBB's default limits). The title falls back to the folder name.
pub fn admin_from(fields: Option<&Value>, fallback_title: &str) -> Result<Admin, String> {
    let empty = json!({});
    let f = fields.unwrap_or(&empty);
    let get = |k: &str| f[k].as_str().unwrap_or_default();
    let (user, password, email) = (get("user").trim(), get("password"), get("email").trim());
    // A newline or control character would be folded by the YAML single-quoted scalar phpBB's
    // installer reads (and is never what someone means in these fields).
    for (label, v) in [("user name", user), ("password", password), ("title", get("title"))] {
        if v.chars().any(char::is_control) {
            return Err(format!("The admin {label} cannot contain line breaks or control characters."));
        }
    }
    if user.is_empty() || password.is_empty() || email.is_empty() {
        return Err("The forum needs an admin account: user name, password and email.".into());
    }
    let len = user.chars().count();
    if !(3..=20).contains(&len) {
        return Err("The admin user name must be 3 to 20 characters.".into());
    }
    if password.chars().count() < 8 {
        return Err("The admin password must be at least 8 characters.".into());
    }
    if !email.contains('@') || email.contains(char::is_whitespace) {
        return Err(format!("\"{email}\" is not an email address."));
    }
    let title = Some(get("title").trim()).filter(|t| !t.is_empty()).unwrap_or(fallback_title);
    Ok(Admin { title: title.into(), user: user.into(), password: password.into(), email: email.into() })
}

/// The database a new forum gets: the site name made safe for MariaDB.
pub fn db_name(site: &str) -> String {
    crate::sites::wordpress::sanitize_db_name(site)
}

pub struct Db<'a> {
    pub host: &'a str,
    pub port: u16,
    pub name: &'a str,
    pub user: &'a str,
    pub password: &'a str,
}

/// Flarum's `install --file` input (JSON is read before YAML, so no quoting rules to get
/// wrong). Driver `mysql` works for MariaDB and MySQL alike.
pub fn flarum_install_json(base_url: &str, db: &Db, admin: &Admin) -> String {
    let v = json!({
        "debug": false,
        "baseUrl": base_url.trim_end_matches('/'),
        "databaseConfiguration": {
            "driver": "mysql", "host": db.host, "port": db.port, "database": db.name,
            "username": db.user, "password": db.password, "prefix": "",
        },
        "adminUser": { "username": admin.user, "password": admin.password, "email": admin.email },
        "settings": { "forum_title": admin.title },
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// A file holding secrets (an installer config with the admin and database passwords): created
/// private (0600 on unix, new file only) and deleted when the guard drops, also when the
/// future that owns it is cancelled.
pub struct SecretFile(pub PathBuf);

impl SecretFile {
    pub fn create(path: PathBuf, content: &str) -> Result<SecretFile, String> {
        use std::io::Write;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        // The guard exists before the content is written, so a failed write still removes the file.
        let f = o.open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let guard = SecretFile(path);
        let mut f = f;
        f.write_all(content.as_bytes()).map_err(|e| format!("{}: {e}", guard.0.display()))?;
        Ok(guard)
    }
}

impl Drop for SecretFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A YAML single-quoted scalar: only `'` needs escaping (doubled).
fn yq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// phpBB's `install` config (docs/install-config.sample.yml), for EnvKit's MariaDB and the
/// site's HTTPS host; mail goes to Mailpit when it is installed, else mail is off.
pub fn phpbb_install_yaml(host: &str, https_port: u16, db: &Db, admin: &Admin, smtp: Option<u16>) -> String {
    let email = match smtp {
        Some(port) => format!("        enabled: true\n        smtp_delivery: true\n        smtp_host: '127.0.0.1'\n        smtp_port: {port}\n        smtp_auth: ~\n        smtp_user: ~\n        smtp_pass: ~\n"),
        None => "        enabled: false\n        smtp_delivery: ~\n        smtp_host: ~\n        smtp_port: ~\n        smtp_auth: ~\n        smtp_user: ~\n        smtp_pass: ~\n".to_string(),
    };
    format!(
        "installer:\n    admin:\n        name: {user}\n        password: {pw}\n        email: {mail}\n\n    board:\n        lang: en\n        name: {title}\n        description: {desc}\n\n    database:\n        dbms: mysqli\n        dbhost: {dbhost}\n        dbport: {dbport}\n        dbuser: {dbuser}\n        dbpasswd: {dbpw}\n        dbname: {dbname}\n        table_prefix: phpbb_\n\n    email:\n{email}\n    server:\n        cookie_secure: false\n        server_protocol: https://\n        force_server_vars: false\n        server_name: {host}\n        server_port: {https_port}\n        script_path: /\n\n    extensions: ['phpbb/viglink']\n",
        user = yq(&admin.user),
        pw = yq(&admin.password),
        mail = yq(&admin.email),
        title = yq(&admin.title),
        desc = yq("A phpBB board on EnvKit"),
        dbhost = yq(db.host),
        dbport = db.port,
        dbuser = yq(db.user),
        dbpw = yq(db.password),
        dbname = yq(db.name),
        host = yq(host),
    )
}

/// The host and port a site URL is served on (443 / 80 when the URL names none).
pub fn url_host_port(url: &str) -> (String, u16) {
    let (rest, default) = match url.split_once("://") {
        Some(("http", r)) => (r, 80),
        Some((_, r)) => (r, 443),
        None => (url, 443),
    };
    let authority = rest.split('/').next().unwrap_or_default();
    match authority.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().unwrap_or(default)),
        _ => (authority.to_string(), default),
    }
}

pub fn phpbb_zip_name() -> String {
    format!("phpBB-{PHPBB_VERSION}.zip")
}

fn phpbb_artifact() -> Artifact {
    let (major_minor, _) = PHPBB_VERSION.rsplit_once('.').unwrap_or((PHPBB_VERSION, ""));
    Artifact {
        id: "phpbb".into(),
        version: PHPBB_VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        format: Format::Zip,
        sha256: PHPBB_SHA256.into(),
        mirror: format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/{}", phpbb_zip_name()),
        urls: vec![format!("https://download.phpbb.com/pub/release/{major_minor}/{PHPBB_VERSION}/{}", phpbb_zip_name())],
    }
}

/// `<services>/.cache/phpBB-<v>.zip`, reused while its sha256 matches.
pub fn download_phpbb(data: &DataDir, fetch: &dyn Fetch) -> Result<PathBuf, String> {
    let dir = crate::services::installer::services_dir(data).join(".cache");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let zip = dir.join(phpbb_zip_name());
    if crate::services::installer::sha256_file(&zip).ok().as_deref() == Some(PHPBB_SHA256) {
        return Ok(zip);
    }
    let _ = std::fs::remove_file(&zip);
    crate::services::installer::download_verified(&phpbb_artifact(), fetch, &zip).map_err(|e| format!("Could not download phpBB: {e}"))?;
    Ok(zip)
}

/// The release's `phpBB3/` folder unpacked beside the target and moved into place.
pub fn unpack_phpbb(zip: &Path, target: &Path) -> Result<(), String> {
    if target.exists() {
        return Err(format!("Folder already exists: {}", target.display()));
    }
    let staging = crate::sites::wordpress::staging_beside(target);
    std::fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let res = crate::services::installer::extract(&phpbb_artifact(), zip, &staging).and_then(|_| {
        let inner = staging.join("phpBB3");
        if !inner.join("install").join("phpbbcli.php").is_file() {
            return Err("The phpBB archive did not contain the expected phpBB3/ folder.".to_string());
        }
        std::fs::rename(&inner, target).map_err(|e| format!("{}: {e}", target.display()))
    });
    let _ = std::fs::remove_dir_all(&staging);
    res
}

/// A phpBB board's folder: viewtopic.php plus includes/constants.php.
pub fn is_phpbb(root: &Path) -> bool {
    root.join("viewtopic.php").is_file() && root.join("includes").join("constants.php").is_file()
}

/// `define('PHPBB_VERSION', '3.3.19');` in includes/constants.php.
pub fn phpbb_version(root: &Path) -> Option<String> {
    let src = std::fs::read_to_string(root.join("includes").join("constants.php")).ok()?;
    let at = src.find("'PHPBB_VERSION'")?;
    let rest = &src[at + "'PHPBB_VERSION'".len()..];
    let start = rest.find('\'')? + 1;
    let end = rest[start..].find('\'')?;
    Some(rest[start..start + end].to_string()).filter(|v| !v.is_empty())
}

/// The last lines of an installer's output, for an error.
pub fn output_tail(stdout: &[u8], stderr: &[u8]) -> String {
    let text = format!("{}\n{}", String::from_utf8_lossy(stdout), String::from_utf8_lossy(stderr));
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(6)..].join(" — ")
}

/// A finished install: phpBB writes `@define('PHPBB_INSTALLED', true);` into config.php as its
/// last step (the CLI's exit code alone doesn't prove it: some installer errors are only
/// printed).
pub fn phpbb_installed(root: &Path) -> bool {
    std::fs::read_to_string(root.join("config.php")).is_ok_and(|c| c.contains("PHPBB_INSTALLED"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admin() -> Admin {
        Admin { title: "It's a board".into(), user: "admin".into(), password: "pa'ss: w0rd#1".into(), email: "a@b.test".into() }
    }
    fn db() -> Db<'static> {
        Db { host: "127.0.0.1", port: 3307, name: "forum", user: "root", password: "" }
    }

    #[test]
    fn flarum_runs_on_the_newest_php_its_libraries_allow() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // The 1.0.7 test machine: 8.6.0 is the default, Composer refuses it (laminas-stratigility).
        assert_eq!(pick_php(&v(&["8.4.26", "8.5.6", "8.5.11", "8.6.0"]), &[FLARUM_PHP]), Some("8.5.11".into()));
        assert_eq!(pick_php(&v(&["8.3.20", "8.6.0"]), &[FLARUM_PHP]), Some("8.3.20".into()));
        assert_eq!(pick_php(&v(&["8.6.0", "8.2.1"]), &[FLARUM_PHP]), None);
        assert!(FLARUM_PHP_INSTALL.starts_with("8.5"));
        // phpBB: in its range first, then any 7.2+.
        assert_eq!(pick_php(&v(&["8.4.26", "8.6.0"]), &PHPBB_PHP), Some("8.4.26".into()));
        assert_eq!(pick_php(&v(&["8.6.0"]), &PHPBB_PHP), Some("8.6.0".into()));
    }

    #[test]
    fn admin_fields_with_line_breaks_are_refused() {
        let ok = |k: &str, v: &str| {
            let mut f = json!({ "user": "admin", "password": "12345678", "email": "a@b.c" });
            f[k] = json!(v);
            admin_from(Some(&f), "f")
        };
        assert!(ok("password", "12345678
x: y").unwrap_err().contains("password"));
        assert!(ok("user", "ad
min").unwrap_err().contains("user name"));
        assert!(ok("title", "My
board").unwrap_err().contains("title"));
        assert!(ok("password", "tab	pass1").is_err());
        assert!(ok("password", "pa ss: w0rd#'\"").is_ok());
    }

    #[test]
    fn secret_file_is_removed_on_drop_even_without_a_run() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join(".cache").join("x.yml");
        let g = SecretFile::create(p.clone(), "secret").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "secret");
        assert!(SecretFile::create(p.clone(), "again").is_err(), "never reuses an existing file");
        drop(g);
        assert!(!p.exists());
    }

    #[test]
    fn admin_details_are_required_and_checked() {
        assert!(admin_from(None, "f").is_err());
        let ok = admin_from(Some(&json!({ "user": " admin ", "password": "12345678", "email": "a@b.c" })), "forum").unwrap();
        assert_eq!((ok.user.as_str(), ok.title.as_str()), ("admin", "forum"));
        assert!(admin_from(Some(&json!({ "user": "ad", "password": "12345678", "email": "a@b.c" })), "f").unwrap_err().contains("3 to 20"));
        assert!(admin_from(Some(&json!({ "user": "admin", "password": "1234567", "email": "a@b.c" })), "f").unwrap_err().contains("8 characters"));
        assert!(admin_from(Some(&json!({ "user": "admin", "password": "12345678", "email": "nope" })), "f").unwrap_err().contains("not an email"));
        assert_eq!(admin_from(Some(&json!({ "title": "My board", "user": "admin", "password": "12345678", "email": "a@b.c" })), "f").unwrap().title, "My board");
    }

    #[test]
    fn flarum_install_file_is_json_with_the_stack() {
        let v: Value = serde_json::from_str(&flarum_install_json("https://forum.test/", &db(), &admin())).unwrap();
        assert_eq!(v["baseUrl"], "https://forum.test");
        assert_eq!(v["databaseConfiguration"]["port"], 3307);
        assert_eq!(v["databaseConfiguration"]["driver"], "mysql");
        assert_eq!(v["adminUser"]["password"], "pa'ss: w0rd#1");
        assert_eq!(v["settings"]["forum_title"], "It's a board");
    }

    #[test]
    fn phpbb_install_yaml_quotes_values_and_wires_mailpit() {
        let y = phpbb_install_yaml("forum.test", 8443, &db(), &admin(), Some(1025));
        assert!(y.contains("        password: 'pa''ss: w0rd#1'\n"), "{y}");
        assert!(y.contains("        name: 'It''s a board'\n"), "{y}");
        assert!(y.contains("        dbms: mysqli\n        dbhost: '127.0.0.1'\n        dbport: 3307\n"), "{y}");
        assert!(y.contains("        dbpasswd: ''\n"), "{y}");
        assert!(y.contains("smtp_delivery: true\n        smtp_host: '127.0.0.1'\n        smtp_port: 1025\n"), "{y}");
        assert!(y.contains("        server_name: 'forum.test'\n        server_port: 8443\n"), "{y}");
        let off = phpbb_install_yaml("forum.test", 443, &db(), &admin(), None);
        assert!(off.contains("        enabled: false\n"), "{off}");
    }

    #[test]
    fn site_urls_give_host_and_port() {
        assert_eq!(url_host_port("https://forum.test/"), ("forum.test".to_string(), 443));
        assert_eq!(url_host_port("https://forum.test:8443/"), ("forum.test".to_string(), 8443));
        assert_eq!(url_host_port("http://forum.test"), ("forum.test".to_string(), 80));
    }

    #[test]
    fn phpbb_download_is_mirrored_first() {
        let a = phpbb_artifact();
        assert_eq!(a.mirror, "https://github.com/Env-Kit/envkit-releases/releases/download/services/phpBB-3.3.19.zip");
        assert_eq!(a.urls, vec!["https://download.phpbb.com/pub/release/3.3/3.3.19/phpBB-3.3.19.zip".to_string()]);
    }

    #[test]
    fn phpbb_folder_and_version_are_read() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_phpbb(tmp.path()));
        std::fs::create_dir_all(tmp.path().join("includes")).unwrap();
        std::fs::write(tmp.path().join("viewtopic.php"), "<?php").unwrap();
        std::fs::write(tmp.path().join("includes/constants.php"), "<?php\n@define('PHPBB_VERSION', '3.3.19');\n").unwrap();
        assert!(is_phpbb(tmp.path()));
        assert_eq!(phpbb_version(tmp.path()).as_deref(), Some("3.3.19"));
    }

    #[test]
    fn phpbb_install_is_proven_by_config_php() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!phpbb_installed(tmp.path()));
        std::fs::write(tmp.path().join("config.php"), "").unwrap();
        assert!(!phpbb_installed(tmp.path()), "the release ships an empty config.php");
        std::fs::write(tmp.path().join("config.php"), "<?php\n@define('PHPBB_INSTALLED', true);\n").unwrap();
        assert!(phpbb_installed(tmp.path()));
    }
}
