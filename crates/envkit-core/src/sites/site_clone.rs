//! Sites → Duplicate (`sites.clonePlan` / `sites.clone`), the pure half: what kind of site it
//! is (WordPress, Bedrock, anything else), what refuses a copy (a multisite, the SQLite
//! drop-in), which folders a copy leaves out, the config rewrites (wp-config.php, Bedrock's and
//! Laravel's .env) and the search-replace pairs the bundled PHP script gets. The engine half
//! (copy, database, add) is `engine_site_clone.rs`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Runs with the site's PHP CLI against the copied database (`php <script> <job.json>`).
pub const SEARCH_REPLACE_PHP: &str = include_str!("wp_search_replace.php");

/// The folder a copy is made in before it gets its name: `<target>/<name>.cloning`.
pub const CLONING_SUFFIX: &str = ".cloning";
/// Written into the `.cloning` folder first, so a folder left by a crashed run is known as ours.
pub const MARKER: &str = ".envkit-cloning";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    WordPress,
    /// Roots Bedrock: WordPress in `web/wp`, its settings in `.env`.
    Bedrock,
    /// Anything else: files, plus the database a `.env` names by key.
    Generic,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::WordPress => "wordpress",
            Kind::Bedrock => "bedrock",
            Kind::Generic => "generic",
        }
    }

    pub fn is_wordpress(self) -> bool {
        self != Kind::Generic
    }
}

pub fn detect(root: &Path) -> Kind {
    if root.join("config").join("application.php").is_file() && root.join("web").join("wp-config.php").is_file() {
        Kind::Bedrock
    } else if root.join("wp-config.php").is_file() {
        Kind::WordPress
    } else {
        Kind::Generic
    }
}

/// `wp-content` (WordPress) or `web/app` (Bedrock), relative to the root.
pub fn content_dir(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::WordPress => Some("wp-content"),
        Kind::Bedrock => Some("web/app"),
        Kind::Generic => None,
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

/// Why a WordPress copy can't be made, or None. A multisite keeps its domains in wp_blogs /
/// wp_site and DOMAIN_CURRENT_SITE; the SQLite drop-in keeps the database in a file under
/// wp-content (no server to copy it on).
pub fn refusal(root: &Path, kind: Kind) -> Option<String> {
    let content = content_dir(kind)?;
    let config = match kind {
        Kind::Bedrock => read(&root.join("config").join("application.php")) + &read(&root.join(".env")),
        _ => read(&root.join("wp-config.php")),
    };
    let multisite = regex::Regex::new(r#"(?im)^[ \t]*(?:define|Config::define)\(\s*['"]MULTISITE['"]\s*,\s*true\s*\)|^[ \t]*MULTISITE\s*=\s*['"]?true"#).ok().is_some_and(|re| re.is_match(&config));
    if multisite {
        return Some("This is a WordPress multisite: duplicating one is not supported yet.".into());
    }
    let dropin = read(&root.join(content).join("db.php")).to_ascii_lowercase();
    if dropin.contains("sqlite") || root.join(content).join("database").join(".ht.sqlite").is_file() {
        return Some("This WordPress keeps its database in SQLite (the SQLite drop-in): duplicating it is not supported yet.".into());
    }
    None
}

/// `<name>-copy`, then `<name>-copy-2`, … : the first one `taken` refuses. At most 63 bytes.
pub fn suggest_name(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let base: String = name.chars().take(63 - "-copy-99".len()).collect();
    let base = base.trim_end_matches(['-', '.']);
    let first = format!("{base}-copy");
    if !taken(&first) {
        return first;
    }
    (2..100).map(|n| format!("{base}-copy-{n}")).find(|c| !taken(c)).unwrap_or(first)
}

/// A database name from the copy's site name: lower case, anything but `[a-z0-9_]` as `_`, at
/// most 63 bytes.
pub fn suggest_db_name(site: &str) -> String {
    let mut out = String::new();
    for c in site.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out: String = out.trim_matches('_').chars().take(63).collect();
    if out.is_empty() {
        "site_copy".into()
    } else {
        out
    }
}

/// What a copy leaves out, relative to the root (`/`-separated): version control and EnvKit's
/// own folders, the page cache, and the uploads when asked. `vendor` and `node_modules` stay:
/// the copy runs without an install.
pub fn skipped(rel: &str, kind: Kind, skip_uploads: bool) -> bool {
    if matches!(rel, ".git" | ".worktrees" | ".envkit-backup" | MARKER) {
        return true;
    }
    let Some(content) = content_dir(kind) else { return false };
    rel == format!("{content}/cache") || (skip_uploads && rel == format!("{content}/uploads"))
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Size {
    pub bytes: u64,
    pub files: u64,
    /// Of `bytes`, the uploads folder's (what "Skip uploads" saves).
    pub uploads: u64,
}

/// What a copy would take (the skipped folders not counted, uploads counted apart).
pub fn measure(root: &Path, kind: Kind) -> Size {
    let mut size = Size::default();
    let uploads = content_dir(kind).map(|c| format!("{c}/uploads"));
    walk_size(root, "", kind, uploads.as_deref(), false, &mut size);
    size
}

fn walk_size(dir: &Path, rel: &str, kind: Kind, uploads: Option<&str>, in_uploads: bool, size: &mut Size) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        if skipped(&r, kind, false) {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        let inside = in_uploads || uploads == Some(r.as_str());
        if ft.is_dir() {
            walk_size(&e.path(), &r, kind, uploads, inside, size);
        } else if ft.is_file() {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            size.bytes += len;
            size.files += 1;
            if inside {
                size.uploads += len;
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct CopyReport {
    pub files: u64,
    pub bytes: u64,
    /// Links that could not be made again in the copy (relative paths).
    pub left_out: Vec<String>,
}

/// Copies `from` into `to` (made), leaving out what [`skipped`] names. A symbolic link is made
/// again as a link (never followed, so a link to a folder outside the site is not copied).
/// `on_bytes(copied)` after each file.
pub fn copy_tree(from: &Path, to: &Path, kind: Kind, skip_uploads: bool, on_bytes: &mut dyn FnMut(u64)) -> Result<CopyReport, String> {
    let mut report = CopyReport::default();
    copy_dir(from, to, "", kind, skip_uploads, &mut report, on_bytes)?;
    Ok(report)
}

fn copy_dir(from: &Path, to: &Path, rel: &str, kind: Kind, skip_uploads: bool, report: &mut CopyReport, on_bytes: &mut dyn FnMut(u64)) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let rd = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in rd {
        let e = e.map_err(|e| format!("{}: {e}", from.display()))?;
        let name = e.file_name();
        let r = if rel.is_empty() { name.to_string_lossy().into_owned() } else { format!("{rel}/{}", name.to_string_lossy()) };
        if skipped(&r, kind, skip_uploads) {
            continue;
        }
        let (src, dst) = (e.path(), to.join(&name));
        let ft = e.file_type().map_err(|err| format!("{}: {err}", src.display()))?;
        if ft.is_symlink() || is_junction(&src) {
            if relink(&src, &dst).is_err() {
                report.left_out.push(r);
            }
        } else if ft.is_dir() {
            copy_dir(&src, &dst, &r, kind, skip_uploads, report, on_bytes)?;
        } else {
            let n = std::fs::copy(&src, &dst).map_err(|err| format!("{}: {err}", src.display()))?;
            report.files += 1;
            report.bytes += n;
            on_bytes(report.bytes);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_junction(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_REPARSE_POINT: a junction reads as a plain folder through file_type().
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & 0x400 != 0)
}

#[cfg(not(windows))]
fn is_junction(_: &Path) -> bool {
    false
}

fn relink(src: &Path, dst: &Path) -> std::io::Result<()> {
    let target = std::fs::read_link(src)?;
    #[cfg(windows)]
    {
        let is_dir = std::fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false);
        if is_dir {
            std::os::windows::fs::symlink_dir(&target, dst)
        } else {
            std::os::windows::fs::symlink_file(&target, dst)
        }
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(&target, dst)
    }
}

/// The old site's address and the copy's: `shop.test` → `shop-copy.test`, plus the copy's URL.
#[derive(Debug, Clone)]
pub struct UrlMap {
    pub old_host: String,
    pub new_host: String,
    pub new_url: String,
}

impl UrlMap {
    /// A URL value moved to the copy: the old host (where `//host` is followed by no letter,
    /// digit or '-') becomes the new one; otherwise, one that starts with `old_home` (a URL the
    /// site had before EnvKit) gets the copy's URL in its place. Anything else is kept.
    pub fn map(&self, value: &str, old_home: Option<&str>) -> String {
        let re = regex::Regex::new(&format!(r"//{}([^A-Za-z0-9-]|$)", regex::escape(&self.old_host))).ok();
        if let Some(re) = re.filter(|re| re.is_match(value)) {
            return re.replace_all(value, |c: &regex::Captures| format!("//{}{}", self.new_host, &c[1])).into_owned();
        }
        match old_home.map(|h| h.trim_end_matches('/')).filter(|h| !h.is_empty()) {
            Some(h) if value.starts_with(h) && !value[h.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-') => format!("{}{}", self.new_url, &value[h.len()..]),
            _ => value.to_string(),
        }
    }
}

/// The search-replace pairs: the host in every form a URL is stored in (`https://`, `http://`,
/// scheme-relative `//`, and the JSON-escaped `\/\/`), and the old root folder (with a trailing
/// separator, as `\`, `/` and JSON-escaped) → the copy's. `extra` = a URL the config named that
/// is not on the old host (it maps to the copy's URL).
pub fn pairs(url: &UrlMap, old_root: &Path, new_root: &Path, extra: Option<&str>) -> Vec<Value> {
    let (o, n) = (&url.old_host, &url.new_host);
    let mut out = vec![];
    for scheme in ["https:", "http:", ""] {
        out.push(json!({ "from": format!("{scheme}//{o}"), "to": format!("{scheme}//{n}"), "boundary": true }));
        out.push(json!({ "from": format!("{scheme}\\/\\/{o}"), "to": format!("{scheme}\\/\\/{n}"), "boundary": true }));
    }
    if let Some(e) = extra.map(|e| e.trim_end_matches('/')).filter(|e| !e.is_empty() && !e.contains(&format!("//{o}"))) {
        out.push(json!({ "from": e, "to": url.new_url, "boundary": true }));
        out.push(json!({ "from": e.replace('/', "\\/"), "to": url.new_url.replace('/', "\\/"), "boundary": true }));
    }
    let (old, new) = (old_root.to_string_lossy().trim_end_matches(['/', '\\']).to_string(), new_root.to_string_lossy().trim_end_matches(['/', '\\']).to_string());
    let mut roots = vec![(format!("{old}/"), format!("{new}/")), (format!("{}/", old.replace('\\', "/")), format!("{}/", new.replace('\\', "/")))];
    if old.contains('\\') {
        roots.push((format!("{old}\\"), format!("{new}\\")));
        // JSON: C:\\p\\shop\\
        roots.push((format!("{}\\\\", old.replace('\\', "\\\\")), format!("{}\\\\", new.replace('\\', "\\\\"))));
    }
    // JSON: \/home\/me\/shop\/ (and C:\/p\/shop\/)
    roots.push((format!("{}\\/", old.replace('\\', "/").replace('/', "\\/")), format!("{}\\/", new.replace('\\', "/").replace('/', "\\/"))));
    for (from, to) in roots {
        if !out.iter().any(|p| p["from"] == from.as_str()) {
            out.push(json!({ "from": from, "to": to, "boundary": false }));
        }
    }
    out
}

fn define_re(key: &str) -> regex::Regex {
    #[allow(clippy::expect_used)]
    regex::Regex::new(&format!(r#"(?m)^([ \t]*define\(\s*['"]{key}['"]\s*,\s*)('(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*")(\s*\))"#)).expect("valid define regex")
}

/// The literal a `define('KEY', '…')` line gives (the first one not commented out).
pub fn wp_define(text: &str, key: &str) -> Option<String> {
    define_re(key).captures(text).map(|c| php_literal(&c[2]))
}

/// The text of a PHP quoted literal (with its quotes): a backslash before a backslash or the
/// quote is taken off, any other is kept.
fn php_literal(lit: &str) -> String {
    let q = lit.chars().next().unwrap_or('\'');
    let inner = &lit[1..lit.len().saturating_sub(1).max(1)];
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match (c, chars.clone().next()) {
            ('\\', Some(n)) if n == '\\' || n == q => {
                out.push(n);
                chars.next();
            }
            (c, _) => out.push(c),
        }
    }
    out
}

/// wp-config.php for the copy: DB_NAME set to the copy's database, WP_HOME / WP_SITEURL (when
/// the file sets them as text) moved to the copy's URL. Salts and everything else are kept.
pub fn rewrite_wp_config(text: &str, db_name: Option<&str>, url: &UrlMap) -> Result<String, String> {
    let mut out = text.to_string();
    if let Some(db) = db_name {
        let re = define_re("DB_NAME");
        if !re.is_match(&out) {
            return Err("wp-config.php has no DB_NAME line EnvKit can set.".into());
        }
        let v = crate::sites::wordpress::php_single_quoted(db);
        out = re.replacen(&out, 1, |c: &regex::Captures| format!("{}{}{}", &c[1], v, &c[3])).into_owned();
    }
    let old_home = wp_define(text, "WP_HOME");
    for key in ["WP_HOME", "WP_SITEURL"] {
        let re = define_re(key);
        let Some(value) = wp_define(&out, key) else { continue };
        let moved = url.map(&value, old_home.as_deref());
        if moved != value {
            let v = crate::sites::wordpress::php_single_quoted(&moved);
            out = re.replacen(&out, 1, |c: &regex::Captures| format!("{}{}{}", &c[1], v, &c[3])).into_owned();
        }
    }
    Ok(out)
}

/// A `.env` for the copy: each key in `set` that the file has gets the new value; each key in
/// `urls` that it has is moved like [`UrlMap::map`] (`${WP_HOME}/wp` stays as it is). Nothing
/// is added, comments and order are kept.
pub fn rewrite_env(text: &str, set: &[(&str, String)], urls: &[&str], url: &UrlMap) -> String {
    let value_of = |key: &str| -> Option<String> {
        text.lines().filter_map(env_pair).filter(|(k, _)| k == key).map(|(_, v)| v).next_back()
    };
    let old_home = value_of(urls.first().copied().unwrap_or_default());
    let mut lines: Vec<String> = vec![];
    for line in text.split_inclusive('\n') {
        let (body, end) = match line.strip_suffix("\r\n") {
            Some(b) => (b, "\r\n"),
            None => match line.strip_suffix('\n') {
                Some(b) => (b, "\n"),
                None => (line, ""),
            },
        };
        let Some((key, value)) = env_pair(body) else {
            lines.push(line.to_string());
            continue;
        };
        if let Some((_, new)) = set.iter().find(|(k, _)| *k == key) {
            lines.push(format!("{}{end}", crate::base::env_file::format_line(&key, new)));
        } else if urls.contains(&key.as_str()) && !value.contains("${") {
            let moved = url.map(&value, old_home.as_deref());
            lines.push(if moved == value { line.to_string() } else { format!("{}{end}", crate::base::env_file::format_line(&key, &moved)) });
        } else {
            lines.push(line.to_string());
        }
    }
    lines.concat()
}

/// `KEY=value` (an optional `export `, quotes taken off), or None for a comment / blank line.
fn env_pair(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') {
        return None;
    }
    let t = t.strip_prefix("export ").unwrap_or(t);
    let eq = t.find('=').filter(|i| *i > 0)?;
    let key = t[..eq].trim().to_string();
    let mut v = t[eq + 1..].trim();
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        v = &v[1..v.len() - 1];
    }
    Some((key, v.to_string()))
}

/// A value of the site's `.env`.
pub fn env_value(root: &Path, key: &str) -> Option<String> {
    read(&root.join(".env")).lines().filter_map(env_pair).filter(|(k, _)| k == key).map(|(_, v)| v).next_back()
}

/// The database host a config names: whether it is this machine, and the port it gives
/// (`localhost`, `127.0.0.1:3307`, `localhost:/tmp/mysql.sock`, `[::1]:3306`).
pub fn db_host(host: &str) -> (bool, Option<u16>) {
    let h = host.trim();
    let (name, port) = if let Some(rest) = h.strip_prefix('[') {
        match rest.split_once(']') {
            Some((n, p)) => (n.to_string(), p.strip_prefix(':').and_then(|p| p.parse().ok())),
            None => (rest.to_string(), None),
        }
    } else {
        match h.rsplit_once(':') {
            Some((n, p)) if !n.contains(':') => (n.to_string(), p.parse().ok()),
            _ => (h.to_string(), None),
        }
    };
    let local = matches!(name.to_ascii_lowercase().as_str(), "" | "localhost" | "127.0.0.1" | "::1" | "0.0.0.0");
    (local, port)
}

/// The database host and table prefix a WordPress site's config names: wp-config.php's DB_HOST
/// and `$table_prefix`, or Bedrock's .env DB_HOST and DB_PREFIX.
pub fn wp_db_host_and_prefix(root: &Path, kind: Kind) -> (Option<String>, String) {
    match kind {
        Kind::Bedrock => (env_value(root, "DB_HOST"), env_value(root, "DB_PREFIX").filter(|p| !p.is_empty()).unwrap_or_else(|| "wp_".into())),
        _ => {
            let text = read(&root.join("wp-config.php"));
            (wp_define(&text, "DB_HOST"), crate::sites::blueprint::wp_table_prefix(&text))
        }
    }
}

/// `<target>/<name>` and `<target>/<name>.cloning`.
pub fn target_paths(target_dir: &Path, new_name: &str) -> (PathBuf, PathBuf) {
    (target_dir.join(new_name), target_dir.join(format!("{new_name}{CLONING_SUFFIX}")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ek-clone-{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn url() -> UrlMap {
        UrlMap { old_host: "shop.test".into(), new_host: "shop-copy.test".into(), new_url: "https://shop-copy.test".into() }
    }

    const WP_CONFIG: &str = "<?php\ndefine( 'DB_NAME', 'shop' );\ndefine( 'DB_USER', 'root' );\ndefine( 'DB_PASSWORD', '' );\ndefine( 'DB_HOST', '127.0.0.1:3306' );\ndefine( 'AUTH_KEY', 'keep-this' );\ndefine('WP_HOME', 'https://shop.test');\ndefine(\"WP_SITEURL\", \"https://shop.test/wp\");\n$table_prefix = 'shop_';\n";

    #[test]
    fn wp_config_gets_the_new_database_and_url() {
        let out = rewrite_wp_config(WP_CONFIG, Some("shop_copy"), &url()).unwrap();
        assert!(out.contains("define( 'DB_NAME', 'shop_copy' );"), "{out}");
        assert!(out.contains("define('WP_HOME', 'https://shop-copy.test');"), "{out}");
        assert!(out.contains("define(\"WP_SITEURL\", 'https://shop-copy.test/wp');"), "{out}");
        assert!(out.contains("'AUTH_KEY', 'keep-this'") && out.contains("'DB_HOST', '127.0.0.1:3306'") && out.contains("$table_prefix = 'shop_';"), "{out}");
        // A config without a DB_NAME line is refused; one without WP_HOME just keeps its URLs dynamic.
        assert!(rewrite_wp_config("<?php\n", Some("x"), &url()).is_err());
        assert_eq!(rewrite_wp_config("<?php\ndefine('DB_NAME','a');\n", None, &url()).unwrap(), "<?php\ndefine('DB_NAME','a');\n");
    }

    #[test]
    fn wp_config_home_off_the_old_host_moves_too() {
        let text = "<?php\ndefine('DB_NAME', 'shop');\ndefine('WP_HOME', 'http://localhost/shop');\ndefine('WP_SITEURL', 'http://localhost/shop/wp');\n// define('DB_NAME', 'old');\n";
        let out = rewrite_wp_config(text, Some("shop_copy"), &url()).unwrap();
        assert!(out.contains("define('WP_HOME', 'https://shop-copy.test');") && out.contains("define('WP_SITEURL', 'https://shop-copy.test/wp');"), "{out}");
        assert!(out.contains("// define('DB_NAME', 'old');"), "a commented line is not a setting: {out}");
    }

    #[test]
    fn bedrock_env_gets_db_name_and_home_and_keeps_the_rest() {
        let env = "DB_NAME='shop'\r\nDB_USER='root'\r\nDB_HOST='127.0.0.1:3306'\r\n\r\n# keep me\r\nWP_ENV='development'\r\nWP_HOME='https://shop.test'\r\nWP_SITEURL=\"${WP_HOME}/wp\"\r\nAUTH_KEY='s'\r\n";
        let out = rewrite_env(env, &[("DB_NAME", "shop_copy".into())], &["WP_HOME", "WP_SITEURL"], &url());
        assert_eq!(out, "DB_NAME=\"shop_copy\"\r\nDB_USER='root'\r\nDB_HOST='127.0.0.1:3306'\r\n\r\n# keep me\r\nWP_ENV='development'\r\nWP_HOME=\"https://shop-copy.test\"\r\nWP_SITEURL=\"${WP_HOME}/wp\"\r\nAUTH_KEY='s'\r\n");
        // A key the file doesn't have is not added.
        assert_eq!(rewrite_env("A=1\n", &[("DB_NAME", "x".into())], &["WP_HOME"], &url()), "A=1\n");
    }

    #[test]
    fn laravel_env_gets_db_database_and_app_url() {
        let env = "APP_NAME=Shop\nAPP_URL=https://shop.test\nDB_CONNECTION=mysql\nDB_DATABASE=shop\nASSET_URL=https://shop.testing.example\n";
        let out = rewrite_env(env, &[("DB_DATABASE", "shop_copy".into())], &["APP_URL", "ASSET_URL"], &url());
        assert_eq!(out, "APP_NAME=Shop\nAPP_URL=\"https://shop-copy.test\"\nDB_CONNECTION=mysql\nDB_DATABASE=\"shop_copy\"\nASSET_URL=https://shop.testing.example\n");
    }

    #[test]
    fn url_map_respects_the_host_boundary_and_ports() {
        let u = url();
        assert_eq!(u.map("https://shop.test:8443/wp", None), "https://shop-copy.test:8443/wp");
        assert_eq!(u.map("https://shop.testing.com", None), "https://shop.testing.com");
        assert_eq!(u.map("https://myshop.test", None), "https://myshop.test");
        assert_eq!(u.map("http://localhost/shop/wp", Some("http://localhost/shop/")), "https://shop-copy.test/wp");
    }

    #[test]
    fn pairs_cover_every_url_form_and_the_root() {
        let p = pairs(&url(), Path::new("C:\\p\\shop"), Path::new("C:\\p\\shop-copy"), Some("http://localhost/shop"));
        let from: Vec<&str> = p.iter().map(|x| x["from"].as_str().unwrap()).collect();
        for f in ["https://shop.test", "http://shop.test", "//shop.test", "https:\\/\\/shop.test", "\\/\\/shop.test", "http://localhost/shop", "http:\\/\\/localhost\\/shop", "C:\\p\\shop\\", "C:/p/shop/", "C:\\\\p\\\\shop\\\\", "C:\\/p\\/shop\\/"] {
            assert!(from.contains(&f), "{f} in {from:?}");
        }
        let unix = pairs(&url(), Path::new("/home/me/shop"), Path::new("/home/me/shop-copy"), Some("https://shop.test"));
        let from: Vec<&str> = unix.iter().map(|x| x["from"].as_str().unwrap()).collect();
        assert!(from.contains(&"/home/me/shop/") && from.contains(&"\\/home\\/me\\/shop\\/") && !from.iter().any(|f| f.contains("localhost")), "{from:?}");
        assert_eq!(from.iter().filter(|f| **f == "/home/me/shop/").count(), 1);
    }

    #[test]
    fn kinds_and_refusals() {
        let d = tmp("kinds");
        assert_eq!(detect(&d), Kind::Generic);
        std::fs::write(d.join("wp-config.php"), WP_CONFIG).unwrap();
        assert_eq!(detect(&d), Kind::WordPress);
        assert_eq!(refusal(&d, Kind::WordPress), None);
        std::fs::write(d.join("wp-config.php"), format!("{WP_CONFIG}define( 'MULTISITE', true );\n")).unwrap();
        assert!(refusal(&d, Kind::WordPress).unwrap().contains("multisite"));
        std::fs::write(d.join("wp-config.php"), format!("{WP_CONFIG}// define( 'MULTISITE', true );\ndefine('WP_ALLOW_MULTISITE', true);\n")).unwrap();
        assert_eq!(refusal(&d, Kind::WordPress), None, "commented out, and only allowing a network is not one");
        std::fs::create_dir_all(d.join("wp-content")).unwrap();
        std::fs::write(d.join("wp-content/db.php"), "<?php // SQLite Database Integration drop-in\n").unwrap();
        assert!(refusal(&d, Kind::WordPress).unwrap().contains("SQLite"));
        assert_eq!(refusal(&d, Kind::Generic), None);

        let b = tmp("bedrock");
        std::fs::create_dir_all(b.join("config")).unwrap();
        std::fs::create_dir_all(b.join("web")).unwrap();
        std::fs::write(b.join("config/application.php"), "<?php\nConfig::define('WP_DEBUG', true);\n").unwrap();
        std::fs::write(b.join("web/wp-config.php"), "<?php require '../vendor/autoload.php';\n").unwrap();
        assert_eq!(detect(&b), Kind::Bedrock);
        assert_eq!(refusal(&b, Kind::Bedrock), None);
        std::fs::write(b.join("config/application.php"), "<?php\nConfig::define('MULTISITE', true);\n").unwrap();
        assert!(refusal(&b, Kind::Bedrock).is_some());
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn names() {
        assert_eq!(suggest_name("shop", &|_| false), "shop-copy");
        assert_eq!(suggest_name("shop", &|n| n == "shop-copy" || n == "shop-copy-2"), "shop-copy-3");
        let long = "a".repeat(63);
        assert!(suggest_name(&long, &|_| false).len() <= 63);
        assert_eq!(suggest_db_name("Shop-Copy.2"), "shop_copy_2");
        assert_eq!(suggest_db_name("--"), "site_copy");
        assert!(crate::databases::db::validate_name(&suggest_db_name(&"x".repeat(80))).is_ok());
    }

    #[test]
    fn db_hosts() {
        assert_eq!(db_host("localhost"), (true, None));
        assert_eq!(db_host("127.0.0.1:3307"), (true, Some(3307)));
        assert_eq!(db_host("localhost:/tmp/mysql.sock"), (true, None));
        assert_eq!(db_host("[::1]:3306"), (true, Some(3306)));
        assert_eq!(db_host("db.example.com:3306"), (false, Some(3306)));
    }

    #[test]
    fn copy_leaves_out_vcs_cache_and_uploads_on_request() {
        let src = tmp("src");
        for f in ["index.php", "wp-config.php", ".git/HEAD", ".worktrees/b/x", ".envkit-backup/a", "wp-content/cache/page.html", "wp-content/uploads/2026/a.jpg", "wp-content/plugins/p/p.php", "vendor/autoload.php", "sub/.git/HEAD"] {
            let p = src.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, "x").unwrap();
        }
        let size = measure(&src, Kind::WordPress);
        assert_eq!((size.files, size.uploads), (6, 1), "{size:?}");
        let dst = tmp("dst").join("copy");
        let mut last = 0;
        let r = copy_tree(&src, &dst, Kind::WordPress, true, &mut |b| last = b).unwrap();
        assert_eq!((r.files, last), (5, 5));
        for kept in ["index.php", "wp-config.php", "wp-content/plugins/p/p.php", "vendor/autoload.php", "sub/.git/HEAD"] {
            assert!(dst.join(kept).is_file(), "{kept}");
        }
        for gone in [".git", ".worktrees", ".envkit-backup", "wp-content/cache", "wp-content/uploads"] {
            assert!(!dst.join(gone).exists(), "{gone}");
        }
        // A generic site keeps a folder named wp-content/cache (it is not WordPress's).
        assert!(!skipped("wp-content/cache", Kind::Generic, true));
        assert!(skipped("web/app/uploads", Kind::Bedrock, true) && !skipped("web/app/uploads", Kind::Bedrock, false));
        std::fs::remove_dir_all(&src).unwrap();
        std::fs::remove_dir_all(dst.parent().unwrap()).unwrap();
    }

    /// The bundled script, run with a real PHP when one is there (ENVKIT_TEST_PHP, else the one in
    /// ENVKIT_TEST_SERVERS or on PATH): nested serialized arrays and objects, JSON-escaped URLs, length changes, a host
    /// boundary, a broken serialized value left alone.
    #[test]
    fn search_replace_script_keeps_serialized_values_valid() {
        let php = std::env::var("ENVKIT_TEST_PHP").ok().map(PathBuf::from).or_else(|| crate::test_tools::program("php", "php")).or_else(|| which("php"));
        let Some(php) = php.filter(|p| p.is_file()) else {
            crate::test_tools::skip("no PHP (set ENVKIT_TEST_PHP or ENVKIT_TEST_SERVERS)");
            return;
        };
        let d = tmp("sr");
        let script = d.join("sr.php");
        std::fs::write(&script, SEARCH_REPLACE_PHP).unwrap();
        let job = json!({ "pairs": pairs(&url(), Path::new("C:\\p\\shop"), Path::new("C:\\p\\shop-copy"), None) });
        std::fs::write(d.join("job.json"), job.to_string()).unwrap();
        let run = |input: &str| -> String {
            let f = d.join("in.txt");
            std::fs::write(&f, input).unwrap();
            let o = std::process::Command::new(&php).arg("-n").arg(&script).arg("--value").arg(d.join("job.json")).arg(&f).output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap()
        };
        let nested = r#"a:2:{s:1:"u";s:42:"https://shop.test/wp-content/uploads/a.jpg";s:4:"path";s:20:"C:/p/shop/wp-content";}"#;
        let input = format!(
            r#"a:5:{{s:4:"home";s:17:"https://shop.test";s:6:"nested";s:{}:"{nested}";s:4:"json";s:30:"{{"u":"https:\/\/shop.test\/a"}}";s:4:"keep";s:24:"https://shop.testing.com";s:3:"obj";O:3:"Foo":2:{{s:3:"url";s:19:"https://shop.test/x";s:1:"n";a:1:{{s:1:"a";s:16:"http://shop.test";}}}}}}"#,
            nested.len()
        );
        let nested_new = r#"a:2:{s:1:"u";s:47:"https://shop-copy.test/wp-content/uploads/a.jpg";s:4:"path";s:25:"C:/p/shop-copy/wp-content";}"#;
        let expected = format!(
            r#"a:5:{{s:4:"home";s:22:"https://shop-copy.test";s:6:"nested";s:{}:"{nested_new}";s:4:"json";s:35:"{{"u":"https:\/\/shop-copy.test\/a"}}";s:4:"keep";s:24:"https://shop.testing.com";s:3:"obj";O:3:"Foo":2:{{s:3:"url";s:24:"https://shop-copy.test/x";s:1:"n";a:1:{{s:1:"a";s:21:"http://shop-copy.test";}}}}}}"#,
            nested_new.len()
        );
        assert_eq!(run(&input), expected);
        // No objects: unserialized, replaced, serialized again.
        assert_eq!(run(r#"a:2:{s:1:"x";s:17:"https://shop.test";s:2:"pw";s:17:"C:\p\shop\uploads";}"#), r#"a:2:{s:1:"x";s:22:"https://shop-copy.test";s:2:"pw";s:22:"C:\p\shop-copy\uploads";}"#);
        assert_eq!(run(r#"{"a":"https:\/\/shop.test\/x","p":"C:\\p\\shop\\x"}"#), r#"{"a":"https:\/\/shop-copy.test\/x","p":"C:\\p\\shop-copy\\x"}"#);
        // Broken serialized text (a wrong length) is left as it is rather than broken further.
        let broken = r#"a:1:{s:1:"x";s:99:"https://shop.test";}"#;
        assert_eq!(run(broken), broken);
        assert_eq!(run("see https://shop.test/a and //shop.test."), "see https://shop-copy.test/a and //shop-copy.test.");
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn which(bin: &str) -> Option<PathBuf> {
        let exe = if cfg!(windows) { format!("{bin}.exe") } else { bin.to_string() };
        std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&exe)).find(|p| p.is_file())
    }
}
