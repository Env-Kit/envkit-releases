//! One-click WordPress (Electron's engine/wordpress.ts + shared/wordpress.ts): the release zip
//! from EnvKit's mirror (wordpress.org as the fallback), checked by sha256 and cached; unpacked
//! beside the target and moved into place; wp-config.php rendered from the shipped sample with
//! fresh salts; and, when admin details are given, WordPress's own install step run through
//! the site's real vhost.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::{Artifact, Fetch, Format};
use crate::base::paths::DataDir;

/// Bumping it = download the new zip once, verify it against wordpress.org's .sha1, upload it
/// to the `services` prerelease, and update both constants (as in Electron).
pub const VERSION: &str = "7.1.4";
pub const SHA256: &str = "a147146c159362778ecbbbfb07bb20ddf4e85b130f971c824e656a8f938c5f87";

pub fn zip_name() -> String {
    format!("wordpress-{VERSION}.zip")
}

fn artifact() -> Artifact {
    Artifact {
        id: "wordpress".into(),
        version: VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        format: Format::Zip,
        sha256: SHA256.into(),
        mirror: format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/{}", zip_name()),
        urls: vec![format!("https://downloads.wordpress.org/release/{}", zip_name())],
    }
}

/// A database name made from a site name: lower case, anything but letters, digits and `_`
/// (so `-` too) becomes `_`, runs collapse, a leading digit gets `db_`, 63 characters; never
/// empty (`wordpress`). Always accepted by [`valid_db_name`].
pub fn sanitize_db_name(site: &str) -> String {
    let mut out = String::new();
    for c in site.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        return "wordpress".into();
    }
    let out = if out.as_bytes()[0].is_ascii_digit() { format!("db_{out}") } else { out };
    out.chars().take(63).collect::<String>().trim_end_matches('_').to_string()
}

/// The same rule db.rs enforces when the database is created (letters, digits, `_`, not
/// starting with a digit, at most 63), so an invalid name is refused before any download.
pub fn valid_db_name(name: &str) -> bool {
    crate::databases::db::validate_name(name).is_ok()
}

/// The folder name the user typed, as Electron keeps it: `[^\w.-]` removed.
pub fn safe_folder_name(name: &str) -> String {
    name.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')).collect()
}

/// The `$table_prefix` a create may ask for (issue #262): what WordPress itself accepts
/// (`[A-Za-z0-9_]`), at most 32 characters so `<prefix>term_relationships` and plugin tables
/// stay under MySQL's 64. `wp_` is WordPress's own default.
pub fn valid_table_prefix(p: &str) -> bool {
    (1..=32).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The create's table prefix: none / blank = WordPress's default (`None`); else trimmed and
/// checked, so a bad one is refused before anything is made.
pub fn table_prefix_param(p: Option<&str>) -> Result<Option<String>, String> {
    match p.map(str::trim).filter(|p| !p.is_empty()) {
        None => Ok(None),
        Some(p) if valid_table_prefix(p) => Ok(Some(p.to_string())),
        Some(p) => Err(format!("Invalid table prefix \"{p}\" — use letters, digits and _ only (max 32 characters), e.g. wp_ or shop_.")),
    }
}

/// `$table_prefix = '...';` (the first assignment at the start of a line) set to `prefix`.
/// A sample without one is refused.
pub fn set_table_prefix(text: &str, prefix: &str) -> Result<String, String> {
    let re = regex::Regex::new(r#"(?m)^([ \t]*\$table_prefix\s*=\s*)(?:'[^'\r\n]*'|"[^"\r\n]*")"#).map_err(|e| e.to_string())?;
    if !re.is_match(text) {
        return Err("wp-config-sample.php: could not find the $table_prefix setting".into());
    }
    Ok(re.replacen(text, 1, |c: &regex::Captures| format!("{}{}", &c[1], php_single_quoted(prefix))).into_owned())
}

/// The characters WordPress's own secret-key service uses (no quote or backslash).
const SALT_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!@#$%^&*()-_ []{}<>~`+=,.;:/?|";

pub fn generate_salt() -> String {
    let mut bytes = [0u8; 64];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes);
    bytes.iter().map(|b| SALT_ALPHABET[*b as usize % SALT_ALPHABET.len()] as char).collect()
}

/// A PHP single-quoted string literal.
pub fn php_single_quoted(v: &str) -> String {
    format!("'{}'", v.replace('\\', "\\\\").replace('\'', "\\'"))
}

pub struct Db<'a> {
    pub name: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    pub host: &'a str,
    pub port: u16,
}

/// renderWpConfig: the four DB defines, the eight salts and EnvKit's local defaults above the
/// "That's all, stop editing!" marker. A sample without them is refused.
pub fn render_wp_config(sample: &str, db: &Db, salts: &[String]) -> Result<String, String> {
    if salts.len() < 8 {
        return Err("renderWpConfig needs 8 salts".into());
    }
    let host = if db.port != 0 { format!("{}:{}", db.host, db.port) } else { db.host.to_string() };
    let mut out = sample.to_string();
    for (key, placeholder, value) in [("DB_NAME", "database_name_here", db.name), ("DB_USER", "username_here", db.user), ("DB_PASSWORD", "password_here", db.password), ("DB_HOST", "localhost", host.as_str())] {
        out = replace_define(&out, key, placeholder, value).ok_or_else(|| format!("wp-config-sample.php: could not find the {key} setting"))?;
    }
    const SALT: &str = "'put your unique phrase here'";
    let count = out.matches(SALT).count();
    if count != 8 {
        return Err(format!("wp-config-sample.php: expected 8 salt placeholders, found {count}"));
    }
    for salt in salts.iter().take(8) {
        out = out.replacen(SALT, &php_single_quoted(salt), 1);
    }
    const STOP: &str = "/* That's all, stop editing!";
    // At the start of a line; the shipped sample has CRLF line ends, so offsets come from the
    // text itself, never from counting lines.
    let at = out.match_indices(STOP).map(|(i, _)| i).find(|i| *i == 0 || out.as_bytes()[i - 1] == b'\n').ok_or("wp-config-sample.php: missing the \"That's all, stop editing!\" marker")?;
    out.insert_str(at, "/* EnvKit local development defaults */\ndefine( 'WP_ENVIRONMENT_TYPE', 'local' );\ndefine( 'FS_METHOD', 'direct' );\n\n");
    Ok(out)
}

/// `define( 'KEY', 'placeholder' )` with any spacing inside the parentheses.
fn replace_define(text: &str, key: &str, placeholder: &str, value: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = text[from..].find("define(").map(|i| i + from) {
        let rest = &text[i + "define(".len()..];
        let close = rest.find(')')?;
        let inner: String = rest[..close].chars().filter(|c| !c.is_whitespace()).collect();
        if inner == format!("'{key}','{placeholder}'") {
            let end = i + "define(".len() + close + 1;
            return Some(format!("{}define( '{key}', {} ){}", &text[..i], php_single_quoted(value), &text[end..]));
        }
        from = i + 1;
    }
    None
}

/// writeWpConfig: from the folder's wp-config-sample.php; an existing wp-config.php is kept.
/// `prefix`: the `$table_prefix` to write (None keeps the sample's `wp_`).
pub fn write_wp_config(root: &Path, db: &Db, prefix: Option<&str>) -> Result<PathBuf, String> {
    let sample = root.join("wp-config-sample.php");
    let text = std::fs::read_to_string(&sample).map_err(|_| format!("Not a WordPress folder (no wp-config-sample.php): {}", root.display()))?;
    let target = root.join("wp-config.php");
    if target.exists() {
        return Err(format!("wp-config.php already exists in {}", root.display()));
    }
    let salts: Vec<String> = (0..8).map(|_| generate_salt()).collect();
    let mut rendered = render_wp_config(&text, db, &salts)?;
    if let Some(p) = prefix {
        rendered = set_table_prefix(&rendered, p)?;
    }
    crate::base::atomic::write_atomic(&target, rendered.as_bytes()).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(target)
}

/// downloadWordPress: `<services>/.cache/wordpress-<v>.zip`, reused while its sha256 matches.
pub fn download(data: &DataDir, fetch: &dyn Fetch) -> Result<PathBuf, String> {
    download_reporting(data, fetch, &|_, _| {})
}

/// [`download`], telling `report` how far the download is (`Downloading… <so far> / <total>`).
pub fn download_reporting(data: &DataDir, fetch: &dyn Fetch, report: crate::services::installer::Report) -> Result<PathBuf, String> {
    let dir = crate::services::installer::services_dir(data).join(".cache");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let zip = dir.join(zip_name());
    if crate::services::installer::sha256_file(&zip).ok().as_deref() == Some(SHA256) {
        return Ok(zip);
    }
    let _ = std::fs::remove_file(&zip);
    crate::services::installer::download_verified_with(&artifact(), fetch, &zip, report).map_err(|e| format!("Could not download WordPress: {e}"))?;
    Ok(zip)
}

/// The version a create asks for: nothing, "" or the pinned version = the pinned, mirrored zip.
pub const LATEST: &str = "latest";

/// wordpress.org's list of each supported branch's newest release (the same feed WordPress's
/// own update check reads).
pub const VERSION_CHECK_URL: &str = "https://api.wordpress.org/core/version-check/1.7/";

/// How many releases the New project dialog offers next to the pinned one.
const LISTED: usize = 12;

/// A release number as wordpress.org names its zips: 2 to 4 dot-separated numbers ("7.1",
/// "6.9.12"). Anything else (a path, a pre-release, a URL) is refused before a request.
pub fn valid_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    (2..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.len() <= 4 && p.bytes().all(|b| b.is_ascii_digit()))
}

fn version_key(v: &str) -> Vec<u32> {
    v.split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn upstream_url(version: &str) -> String {
    format!("https://downloads.wordpress.org/release/wordpress-{version}.zip")
}

/// wordpress.org publishes `<zip>.sha1` (and .md5) next to every release zip; there is no
/// .sha256 there (404), so sha1 is the strongest checksum it signs off on.
pub fn sha1_url(version: &str) -> String {
    format!("{}.sha1", upstream_url(version))
}

/// version-check/1.7: `offers[].version`, deduplicated, valid ones only, newest first; and the
/// newest of them (the `upgrade` offer's `current` when there is one).
pub fn parse_version_check(body: &str) -> Result<(String, Vec<String>), String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("wordpress.org answered something that is not JSON ({e})"))?;
    let offers = v["offers"].as_array().ok_or("wordpress.org's version list has no offers")?;
    let mut list: Vec<String> = offers.iter().filter_map(|o| o["version"].as_str()).filter(|s| valid_version(s)).map(str::to_string).collect();
    list.sort_by_key(|s| std::cmp::Reverse(version_key(s)));
    list.dedup();
    let latest = offers
        .iter()
        .find(|o| o["response"] == "upgrade")
        .and_then(|o| o["current"].as_str())
        .filter(|s| valid_version(s))
        .map(str::to_string)
        .or_else(|| list.first().cloned())
        .ok_or("wordpress.org's version list is empty")?;
    Ok((latest, list))
}

/// What the New project dialog offers: the pinned version always; wordpress.org's newest and
/// the recent releases when the list could be read. Never fails: offline is `latest: null`, the
/// pinned version only, and `error` saying why.
pub fn versions(get: &dyn Fn(&str) -> Result<String, String>) -> Value {
    match get(VERSION_CHECK_URL).and_then(|b| parse_version_check(&b)) {
        Ok((latest, list)) => json!({ "pinned": VERSION, "latest": latest, "versions": list.into_iter().take(LISTED).collect::<Vec<_>>() }),
        Err(e) => json!({ "pinned": VERSION, "latest": Value::Null, "versions": [], "error": e }),
    }
}

/// A short GET for the version list (one try, 10 s), through Settings → Network's proxy.
pub fn http_text(url: &str) -> Result<String, String> {
    let agent = crate::base::http_client::builder(url).timeout(std::time::Duration::from_secs(10)).user_agent(concat!("envkitd/", env!("CARGO_PKG_VERSION"))).build();
    agent.get(url).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())
}

/// The version a request means: none, "" or the pinned one → the pinned; "latest" → whatever
/// `latest` says wordpress.org's newest is; else the number as given, when it is one.
pub fn resolve_version(requested: Option<&str>, latest: &dyn Fn() -> Result<String, String>) -> Result<String, String> {
    match requested.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(VERSION.into()),
        Some(v) if v.eq_ignore_ascii_case(LATEST) => latest().map_err(|e| format!("Could not find the latest WordPress release: {e}")),
        Some(v) if valid_version(v) => Ok(v.into()),
        Some(v) => Err(format!("\"{v}\" is not a WordPress version — use a release number like {VERSION}, or \"latest\".")),
    }
}

/// The `version` parameter of a create (op or MCP): absent or null = the pinned release; a
/// string as given (checked later by [`resolve_version`]); anything else refused, never read as
/// "the pinned release".
pub fn version_param(v: Option<&Value>) -> Result<Option<&str>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err("version must be a string like \"6.9.12\" or \"latest\"".into()),
    }
}

/// The largest `.sha1` body read (the file is 40 hex characters and a newline).
const SHA1_MAX: usize = 1024;

/// The first 40-hex word of a `.sha1` file, lower case.
pub fn parse_sha1(text: &str) -> Option<String> {
    text.split_whitespace().next().filter(|w| w.len() == 40 && w.bytes().all(|b| b.is_ascii_hexdigit())).map(|w| w.to_ascii_lowercase())
}

fn sha1_file(p: &Path) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(p)?;
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(ctx.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

/// The zip for `version`: the pinned one through [`download`] (mirror first, sha256); any other
/// straight from downloads.wordpress.org, checked against the `.sha1` wordpress.org publishes
/// for it. No checksum, no zip: a version whose .sha1 can't be read is refused, never unpacked
/// unchecked. Cached as `<services>/.cache/wordpress-<v>.zip`, reused while it matches.
pub fn download_version(data: &DataDir, fetch: &dyn Fetch, version: &str) -> Result<PathBuf, String> {
    download_version_reporting(data, fetch, version, &|_, _| {})
}

/// [`download_version`], telling `report` how far the download is. The create dialog showed
/// only "Starting…" for the whole download before (14 minutes on a slow line, 2026-12-17).
pub fn download_version_reporting(data: &DataDir, fetch: &dyn Fetch, version: &str, report: crate::services::installer::Report) -> Result<PathBuf, String> {
    if version == VERSION {
        return download_reporting(data, fetch, report);
    }
    if !valid_version(version) {
        return Err(format!("\"{version}\" is not a WordPress version."));
    }
    let mut sum = Capped { buf: Vec::new(), max: SHA1_MAX };
    fetch.fetch(&sha1_url(version), &mut sum).map_err(|e| format!("Could not get wordpress.org's checksum for WordPress {version} (is it a WordPress release?): {e}"))?;
    let want = parse_sha1(&String::from_utf8_lossy(&sum.buf)).ok_or_else(|| format!("wordpress.org's checksum file for WordPress {version} is not a sha1."))?;
    let dir = crate::services::installer::services_dir(data).join(".cache");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let zip = dir.join(format!("wordpress-{version}.zip"));
    if sha1_file(&zip).ok().as_deref() == Some(want.as_str()) {
        return Ok(zip);
    }
    let _ = std::fs::remove_file(&zip);
    let part = dir.join(format!("wordpress-{version}.zip.part"));
    report(&format!("Downloading WordPress {version} from wordpress.org…"), Some(0.0));
    match fetch_to(fetch, &upstream_url(version), &part, report).map_err(|e| format!("Could not download WordPress {version}: {e}")).and_then(|()| sha1_file(&part).map_err(|e| e.to_string())) {
        Ok(sha1) if sha1 == want => std::fs::rename(&part, &zip).map(|_| zip).map_err(|e| format!("{}: {e}", part.display())),
        Ok(sha1) => {
            let _ = std::fs::remove_file(&part);
            Err(format!("The WordPress {version} download did not match wordpress.org's checksum (sha1 {sha1}, expected {want}); nothing was unpacked."))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

/// A writer that refuses more than `max` bytes (a .sha1 is never more than a line).
struct Capped {
    buf: Vec<u8>,
    max: usize,
}

impl std::io::Write for Capped {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.buf.len() + b.len() > self.max {
            return Err(std::io::Error::other(format!("checksum file is larger than {} bytes", self.max)));
        }
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn fetch_to(fetch: &dyn Fetch, url: &str, path: &Path, report: crate::services::installer::Report) -> Result<(), String> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?);
    fetch.fetch_progress(url, &mut f, &crate::services::installer::byte_progress(report))?;
    std::io::Write::flush(&mut f).map_err(|e| e.to_string())
}

/// Where an archive is unpacked before it moves to `target`: beside it, so the move is a rename
/// on the same volume, and hidden (a leading dot), so auto-park does not take the half-unpacked
/// folder for a new project and link it as a site ("auto-parked
/// my-shop-extract-1345c8ae" during a WordPress create).
pub fn staging_beside(target: &Path) -> PathBuf {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    target.with_file_name(format!(".{name}.extract-{}", crate::sites::queue_workers::new_id()))
}

/// unpackWordPress: extracted beside the target, then its `wordpress/` folder moved into
/// place, so a half-extracted tree never sits at the final path.
pub fn unpack(zip: &Path, target: &Path) -> Result<(), String> {
    if target.exists() {
        return Err(format!("Folder already exists: {}", target.display()));
    }
    let staging = crate::sites::wordpress::staging_beside(target);
    std::fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let res = crate::services::installer::extract(&artifact(), zip, &staging).and_then(|_| {
        let inner = staging.join("wordpress");
        if !inner.join("wp-config-sample.php").is_file() {
            return Err("The WordPress archive did not contain the expected wordpress/ folder.".to_string());
        }
        std::fs::rename(&inner, target).map_err(|e| format!("{}: {e}", target.display()))
    });
    let _ = std::fs::remove_dir_all(&staging);
    res
}

pub struct Admin {
    pub title: String,
    pub user: String,
    pub password: String,
    pub email: String,
}

/// wordPressAdminFromFields: user, password and email all set, else None (the browser wizard).
pub fn admin_from(fields: &Value, fallback_title: &str) -> Option<Admin> {
    let get = |k: &str| fields[k].as_str().unwrap_or_default();
    let (user, password, email) = (get("user").trim(), get("password"), get("email").trim());
    if user.is_empty() || password.is_empty() || email.is_empty() {
        return None;
    }
    let title = Some(get("title").trim()).filter(|t| !t.is_empty()).unwrap_or(fallback_title);
    Some(Admin { title: title.into(), user: user.into(), password: password.into(), email: email.into() })
}

/// buildInstallForm.
pub fn install_form(a: &Admin) -> Vec<(&'static str, String)> {
    vec![
        ("weblog_title", a.title.clone()),
        ("user_name", a.user.clone()),
        ("admin_password", a.password.clone()),
        ("admin_password2", a.password.clone()),
        ("pw_weak", "on".into()),
        ("admin_email", a.email.clone()),
        ("blog_public", "0".into()),
        ("language", String::new()),
        ("Submit", "Install WordPress".into()),
    ]
}

/// classifyInstallResponse: (outcome, detail, reason, status).
pub fn classify(status: u16, body: &str) -> Value {
    let lower = body.to_lowercase();
    if lower.contains("already installed") {
        return json!({ "outcome": "already-installed" });
    }
    let success = {
        let squashed: String = lower.split_whitespace().collect::<Vec<_>>().join(" ");
        squashed.contains("<h1> success! </h1>") || squashed.contains("<h1>success!</h1>") || lower.contains("wordpress has been installed")
    };
    if status == 200 && success {
        return json!({ "outcome": "installed" });
    }
    if status != 200 {
        return json!({ "outcome": "install-failed", "detail": format!("HTTP {status} from wp-admin/install.php"), "reason": "install-status", "status": status });
    }
    let message = between(body, "class=\"message\"", "</p>").map(|m| m.split_once('>').map(|x| x.1).unwrap_or(m)).or_else(|| between(body, "<strong>Error", "</p>").map(|m| m.trim_start_matches(':').trim_start_matches("</strong>").trim_start_matches(':')));
    let text = message.map(strip_tags).unwrap_or_default();
    if text.is_empty() {
        json!({ "outcome": "install-failed", "detail": "WordPress did not confirm the installation.", "reason": "install-unconfirmed" })
    } else {
        json!({ "outcome": "install-failed", "detail": text, "reason": "install-rejected" })
    }
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = text.find(start)? + start.len();
    let j = text[i..].find(end)? + i;
    Some(&text[i..j])
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in s.chars() {
        match c {
            '<' => inside = true,
            '>' if inside => {
                inside = false;
                out.push(' ');
            }
            c if !inside => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A client for `https://<host>:<port>` that connects to 127.0.0.1 and trusts EnvKit's CA
/// (Electron skips the check instead; this request never leaves the machine either way).
fn loopback_agent(ca_pem: &str) -> Result<ureq::Agent, String> {
    let mut roots = rustls::RootCertStore::empty();
    for block in pem::parse_many(ca_pem).map_err(|e| e.to_string())? {
        roots.add(rustls::pki_types::CertificateDer::from(block.contents().to_vec())).map_err(|e| e.to_string())?;
    }
    let tls = crate::base::http_client::client_config(roots).map_err(|e| e.to_string())?;
    Ok(ureq::AgentBuilder::new()
        .tls_config(tls)
        .resolver(|addr: &str| -> std::io::Result<Vec<std::net::SocketAddr>> {
            let port = addr.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(443);
            Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))])
        })
        .timeout(std::time::Duration::from_secs(60))
        .user_agent(concat!("EnvKit/", env!("CARGO_PKG_VERSION")))
        .build())
}

fn response(r: Result<ureq::Response, ureq::Error>) -> Result<(u16, String), String> {
    match r {
        Ok(resp) | Err(ureq::Error::Status(_, resp)) => {
            let status = resp.status();
            Ok((status, resp.into_string().unwrap_or_default()))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// completeWordPressInstall: probe the setup page, post the form, classify. Never fails: the
/// files and database are in place, so a failure only sends the user to the wizard.
pub fn complete_install(base_url: &str, ca_pem: &str, admin: &Admin) -> Value {
    let failed = |detail: String, reason: &str| json!({ "outcome": "install-failed", "detail": detail, "reason": reason });
    let agent = match loopback_agent(ca_pem) {
        Ok(a) => a,
        Err(e) => return failed(e, "unknown"),
    };
    let net_reason = |e: &str| if e.contains("timed out") || e.contains("Timeout") { "timeout" } else { "unreachable" };
    let (status, body) = match response(agent.get(&format!("{base_url}wp-admin/install.php")).set("Accept", "text/html").call()) {
        Ok(r) => r,
        Err(e) => return failed(e.clone(), net_reason(&e)),
    };
    if body.to_lowercase().contains("already installed") {
        return json!({ "outcome": "already-installed" });
    }
    if status != 200 || !(body.contains("weblog_title") || body.contains("install.php?step=1")) {
        let reason = if status == 200 { "probe-not-setup" } else { "probe-status" };
        return json!({ "outcome": "install-failed", "detail": format!("The site answered HTTP {status} instead of the WordPress setup page."), "reason": reason, "status": status });
    }
    let form = install_form(admin);
    let pairs: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    match response(agent.post(&format!("{base_url}wp-admin/install.php?step=2")).set("Accept", "text/html").send_form(&pairs)) {
        Ok((status, body)) => classify(status, &body),
        Err(e) => failed(e.clone(), net_reason(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "<?php\ndefine( 'DB_NAME', 'database_name_here' );\ndefine('DB_USER','username_here');\ndefine( 'DB_PASSWORD', 'password_here' );\ndefine( 'DB_HOST', 'localhost' );\ndefine( 'AUTH_KEY', 'put your unique phrase here' );\ndefine( 'A2', 'put your unique phrase here' );\ndefine( 'A3', 'put your unique phrase here' );\ndefine( 'A4', 'put your unique phrase here' );\ndefine( 'A5', 'put your unique phrase here' );\ndefine( 'A6', 'put your unique phrase here' );\ndefine( 'A7', 'put your unique phrase here' );\ndefine( 'A8', 'put your unique phrase here' );\n/* That's all, stop editing! Happy publishing. */\n";

    #[test]
    fn wp_config_is_rendered_like_electron() {
        let salts: Vec<String> = (0..8).map(|i| format!("s{i}'\\")).collect();
        let db = Db { name: "blog", user: "root", password: "p'w", host: "127.0.0.1", port: 3307 };
        let out = render_wp_config(SAMPLE, &db, &salts).unwrap();
        assert!(out.contains("define( 'DB_NAME', 'blog' )") && out.contains("define( 'DB_USER', 'root' )"), "{out}");
        assert!(out.contains("define( 'DB_PASSWORD', 'p\\'w' )") && out.contains("define( 'DB_HOST', '127.0.0.1:3307' )"), "{out}");
        assert!(out.contains("define( 'AUTH_KEY', 's0\\'\\\\' )") && out.contains("'s7\\'\\\\'") && !out.contains("put your unique phrase here"));
        assert!(out.contains("define( 'FS_METHOD', 'direct' );\n\n/* That's all, stop editing!"), "{out}");
        assert!(render_wp_config(&SAMPLE.replace("username_here", "x"), &db, &salts).unwrap_err().contains("DB_USER"));
        assert!(render_wp_config(&SAMPLE.replacen("'put your unique phrase here'", "'x'", 1), &db, &salts).unwrap_err().contains("expected 8 salt placeholders, found 7"));
        let crlf = render_wp_config(&SAMPLE.replace('\n', "\r\n"), &db, &salts).unwrap();
        assert!(crlf.contains("define( 'A8', 's7\\'\\\\' );\r\n/* EnvKit local development defaults */"), "{crlf}");
        let salt = generate_salt();
        assert!(salt.len() == 64 && !salt.contains(['\'', '\\']));
    }

    /// Issue #262: "Add table prefix option when creating WordPress project".
    #[test]
    fn table_prefix_is_written_and_checked() {
        let sample = "<?php\r\ndefine( 'DB_NAME', 'x' );\r\n$table_prefix = 'wp_';\r\n/* That's all */\r\n";
        let out = set_table_prefix(sample, "shop_").unwrap();
        assert_eq!(out, "<?php\r\ndefine( 'DB_NAME', 'x' );\r\n$table_prefix = 'shop_';\r\n/* That's all */\r\n");
        assert_eq!(crate::sites::blueprint::wp_table_prefix(&out), "shop_");
        assert!(set_table_prefix("<?php\n", "shop_").unwrap_err().contains("$table_prefix"));
        assert_eq!(table_prefix_param(None).unwrap(), None);
        assert_eq!(table_prefix_param(Some("  ")).unwrap(), None);
        assert_eq!(table_prefix_param(Some(" Shop_2 ")).unwrap().as_deref(), Some("Shop_2"));
        for bad in ["wp-", "a b", "x';", "é_", &"a".repeat(33)] {
            assert!(table_prefix_param(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn write_wp_config_sets_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("wp-config-sample.php"), format!("{SAMPLE}$table_prefix = 'wp_';\n")).unwrap();
        let db = Db { name: "blog", user: "root", password: "", host: "127.0.0.1", port: 3306 };
        let path = write_wp_config(dir.path(), &db, Some("blog_")).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("$table_prefix = 'blog_';"));
        std::fs::remove_file(&path).unwrap();
        let path = write_wp_config(dir.path(), &db, None).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("$table_prefix = 'wp_';"));
    }

    /// version-check/1.7 as wordpress.org answers it (trimmed): the upgrade offer, then one
    /// autoupdate offer per supported branch, the newest twice.
    const VERSION_CHECK: &str = r#"{"offers":[
        {"response":"upgrade","current":"7.1.5","version":"7.1.5"},
        {"response":"autoupdate","current":"7.1.5","version":"7.1.5"},
        {"response":"autoupdate","current":"7.0.9","version":"7.0.9"},
        {"response":"autoupdate","current":"6.9.12","version":"6.9.12"},
        {"response":"autoupdate","current":"6.10.1","version":"6.10.1"},
        {"response":"autoupdate","version":"../../evil"},
        {"response":"autoupdate","version":"7.2-RC1"}
    ],"translations":[]}"#;

    #[test]
    fn the_version_list_is_parsed_newest_first_and_fails_soft() {
        let (latest, list) = parse_version_check(VERSION_CHECK).unwrap();
        assert_eq!(latest, "7.1.5");
        // numeric order (6.10 above 6.9), no duplicates, nothing that isn't a release number
        assert_eq!(list, ["7.1.5", "7.0.9", "6.10.1", "6.9.12"]);
        // no upgrade offer: the newest listed one
        let (latest, _) = parse_version_check(r#"{"offers":[{"response":"autoupdate","version":"6.9.12"},{"response":"autoupdate","version":"7.0.9"}]}"#).unwrap();
        assert_eq!(latest, "7.0.9");
        assert!(parse_version_check("<html>").is_err() && parse_version_check(r#"{"offers":[]}"#).is_err());

        let ok = versions(&|url| {
            assert_eq!(url, VERSION_CHECK_URL);
            Ok(VERSION_CHECK.to_string())
        });
        assert_eq!((ok["pinned"].as_str(), ok["latest"].as_str()), (Some(VERSION), Some("7.1.5")));
        assert_eq!(ok["versions"].as_array().map(Vec::len), Some(4));
        assert!(ok.get("error").is_none());
        // offline: the pinned version alone, with the reason
        let off = versions(&|_| Err("dns error".into()));
        assert_eq!((off["pinned"].as_str(), off["latest"].clone(), off["versions"].clone()), (Some(VERSION), Value::Null, json!([])));
        assert_eq!(off["error"], "dns error");
        let many = format!(r#"{{"offers":[{}]}}"#, (0..30).map(|i| format!(r#"{{"version":"5.{i}.1"}}"#)).collect::<Vec<_>>().join(","));
        assert_eq!(versions(&|_| Ok(many.clone()))["versions"].as_array().map(Vec::len), Some(LISTED));
    }

    #[test]
    fn a_requested_version_resolves_to_the_pinned_one_latest_or_a_release_number() {
        let latest = || Ok::<_, String>("7.1.5".to_string());
        assert_eq!(resolve_version(None, &latest).unwrap(), VERSION);
        assert_eq!(resolve_version(Some("  "), &latest).unwrap(), VERSION);
        assert_eq!(resolve_version(Some("latest"), &latest).unwrap(), "7.1.5");
        assert_eq!(resolve_version(Some("Latest"), &latest).unwrap(), "7.1.5");
        assert_eq!(resolve_version(Some(" 6.9.12 "), &latest).unwrap(), "6.9.12");
        assert!(resolve_version(Some("latest"), &|| Err("offline".into())).unwrap_err().contains("offline"));
        for bad in ["7", "../7.1", "7.1-beta1", "7..1", "https://x/7.1", "1.2.3.4.5"] {
            assert!(resolve_version(Some(bad), &latest).is_err(), "{bad}");
        }
        assert!(valid_version("7.1") && valid_version("6.9.12") && valid_version("1.5.1.3"));
        assert_eq!(upstream_url("6.9.12"), "https://downloads.wordpress.org/release/wordpress-6.9.12.zip");
        assert_eq!(sha1_url("6.9.12"), "https://downloads.wordpress.org/release/wordpress-6.9.12.zip.sha1");
        assert_eq!(parse_sha1("B552C39CD95D89895B4E7A55AF53A03687AFF4F6\n").as_deref(), Some("b552c39cd95d89895b4e7a55af53a03687aff4f6"));
        assert!(parse_sha1("<html>404</html>").is_none() && parse_sha1("").is_none());
        assert_eq!(version_param(None), Ok(None));
        assert_eq!(version_param(Some(&Value::Null)), Ok(None));
        assert_eq!(version_param(Some(&json!("6.9.12"))), Ok(Some("6.9.12")));
        for bad in [json!(6.9), json!(true), json!(["6.9.12"]), json!({ "v": "latest" })] {
            assert!(version_param(Some(&bad)).unwrap_err().contains("version must be a string"), "{bad}");
        }
    }

    /// Answers from a map of URL → bytes and records every request.
    struct MapFetch {
        files: std::collections::HashMap<String, Vec<u8>>,
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl Fetch for MapFetch {
        fn fetch(&self, url: &str, out: &mut dyn std::io::Write) -> Result<u64, String> {
            self.calls.lock().unwrap().push(url.to_string());
            let body = self.files.get(url).ok_or_else(|| format!("HTTP 404 for {url}"))?;
            out.write_all(body).map_err(|e| e.to_string())?;
            Ok(body.len() as u64)
        }
    }

    fn sha1_hex(b: &[u8]) -> String {
        ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, b).as_ref().iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn another_version_comes_from_wordpress_org_and_must_match_its_sha1() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let zip = b"PK fake 6.9.12 zip".to_vec();
        let mut files = std::collections::HashMap::new();
        files.insert(upstream_url("6.9.12"), zip.clone());
        files.insert(sha1_url("6.9.12"), format!("{}\n", sha1_hex(&zip)).into_bytes());
        // 7.0.9: the zip on the server does not match its .sha1
        files.insert(upstream_url("7.0.9"), b"tampered".to_vec());
        files.insert(sha1_url("7.0.9"), sha1_hex(b"the real one").into_bytes());
        // 6.8.13: a zip but no .sha1
        files.insert(upstream_url("6.8.13"), b"zip".to_vec());
        // 6.7.12: a "checksum" page far larger than a .sha1 (an HTML error page, say)
        files.insert(upstream_url("6.7.12"), b"zip".to_vec());
        files.insert(sha1_url("6.7.12"), vec![b'a'; 4096]);
        let f = MapFetch { files, calls: Default::default() };

        let got = download_version(&data, &f, "6.9.12").unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), zip);
        assert!(got.ends_with("wordpress-6.9.12.zip"));
        assert_eq!(*f.calls.lock().unwrap(), [sha1_url("6.9.12"), upstream_url("6.9.12")], "never the mirror for a non-pinned version");
        // cached: only the checksum is asked again
        f.calls.lock().unwrap().clear();
        assert_eq!(download_version(&data, &f, "6.9.12").unwrap(), got);
        assert_eq!(*f.calls.lock().unwrap(), [sha1_url("6.9.12")]);

        let e = download_version(&data, &f, "7.0.9").unwrap_err();
        assert!(e.contains("did not match wordpress.org's checksum"), "{e}");
        let cache = crate::services::installer::services_dir(&data).join(".cache");
        assert!(!cache.join("wordpress-7.0.9.zip").exists() && !cache.join("wordpress-7.0.9.zip.part").exists());

        f.calls.lock().unwrap().clear();
        let e = download_version(&data, &f, "6.8.13").unwrap_err();
        assert!(e.contains("checksum for WordPress 6.8.13"), "{e}");
        assert_eq!(*f.calls.lock().unwrap(), [sha1_url("6.8.13")], "no checksum, no download");
        assert!(!cache.join("wordpress-6.8.13.zip").exists());

        f.calls.lock().unwrap().clear();
        assert!(download_version(&data, &f, "6.7.12").unwrap_err().contains("larger than 1024 bytes"));
        assert_eq!(*f.calls.lock().unwrap(), [sha1_url("6.7.12")], "an oversized checksum file stops before the zip");

        assert!(download_version(&data, &f, "../x").is_err());
        assert!(f.calls.lock().unwrap().len() == 1, "an invalid version makes no request");
    }

    /// Against the real wordpress.org (network): the list parses and its oldest listed release
    /// downloads and matches the published .sha1. `cargo test -p envkit-core live_wordpress_org -- --ignored`.
    #[test]
    #[ignore = "network: wordpress.org"]
    fn live_wordpress_org_list_and_a_sha1_checked_download() {
        let list = versions(&http_text);
        assert!(list.get("error").is_none(), "{list}");
        let v = list["versions"].as_array().and_then(|a| a.last()).and_then(Value::as_str).unwrap().to_string();
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let zip = download_version(&data, &crate::services::installer::HttpFetch, &v).unwrap();
        let target = d.path().join("site");
        unpack(&zip, &target).unwrap();
        assert!(target.join("wp-includes/version.php").is_file());
        let text = std::fs::read_to_string(target.join("wp-includes/version.php")).unwrap();
        assert!(text.contains(&format!("$wp_version = '{v}'")), "{v}");
    }

    #[test]
    fn the_pinned_version_still_goes_through_the_mirror() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let f = MapFetch { files: Default::default(), calls: Default::default() };
        // (a gate's ENVKIT_DOWNLOAD_CACHE may hold the pinned zip, then nothing is fetched)
        let served_from_cache = download_version(&data, &f, VERSION).is_ok();
        let calls = f.calls.lock().unwrap();
        assert!(served_from_cache || calls.first().is_some_and(|u| u.starts_with("https://github.com/Env-Kit/envkit-releases/releases/download/services/")), "{calls:?}");
        assert!(!calls.iter().any(|u| u.ends_with(".sha1")), "{calls:?}");
    }

    #[test]
    fn names_and_the_install_verdict() {
        assert_eq!(sanitize_db_name(" My Blog!! "), "my_blog");
        assert_eq!(sanitize_db_name("***"), "wordpress");
        assert!(valid_db_name("my_blog") && !valid_db_name("a b") && !valid_db_name(""));
        assert_eq!(sanitize_db_name("uitest-wp7"), "uitest_wp7");
        assert_eq!(sanitize_db_name("2048-site"), "db_2048_site");
        assert!(!valid_db_name("uitest-wp7") && !valid_db_name("a$b") && !valid_db_name("1abc"));
        for s in ["uitest-wp7", "My App.test", "9-lives", "a$b", "-", "x".repeat(80).as_str()] {
            assert!(valid_db_name(&sanitize_db_name(s)), "{s}");
        }
        assert_eq!(safe_folder_name(" my blog/../x "), "myblog..x");
        assert_eq!(classify(200, "<h1>Success!</h1>")["outcome"], "installed");
        assert_eq!(classify(200, "You appear to have already installed WordPress")["outcome"], "already-installed");
        assert_eq!(classify(500, "")["reason"], "install-status");
        let rejected = classify(200, "<p class=\"message\"><strong>Error:</strong> Please provide a valid email address.</p>");
        assert_eq!((rejected["reason"].clone(), rejected["detail"].clone()), (json!("install-rejected"), json!("Error: Please provide a valid email address.")));
        assert_eq!(classify(200, "<html></html>")["reason"], "install-unconfirmed");
        assert!(admin_from(&json!({ "user": "a", "password": "p", "email": "" }), "t").is_none());
        let a = admin_from(&json!({ "user": " a ", "password": "p", "email": "e@x" }), "blog").unwrap();
        assert_eq!((a.title.as_str(), a.user.as_str()), ("blog", "a"));
        assert_eq!(install_form(&a).iter().find(|(k, _)| *k == "blog_public").unwrap().1, "0");
    }
}
