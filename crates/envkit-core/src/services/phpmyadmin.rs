//! phpMyAdmin's `config.inc.php` (Electron's phpmyadmin-configure.ts): written once with the
//! local-dev defaults (auto-login as the passwordless root on 127.0.0.1), then left alone except
//! for the marker-delimited region listing the extra MySQL/MariaDB servers (#126). A Settings
//! save rewrites the whole file on purpose (Electron's `force`).

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

const EXTRA_BEGIN: &str = "// envkit-extra-servers:begin";
const EXTRA_END: &str = "// envkit-extra-servers:end";

/// One entry in phpMyAdmin's server picker.
#[derive(Debug, Clone, PartialEq)]
pub struct Server {
    pub label: String,
    pub port: u16,
}

pub fn defaults(mysql_port: u16) -> Map<String, Value> {
    let v = json!({
        "mysql_host": "127.0.0.1",
        "mysql_port": mysql_port,
        // Local-only tool talking to a passwordless root: auto-login (#119).
        "auth_type": "config",
        "allow_no_password": true,
        "mysql_user": "root",
        "mysql_password": "",
        "max_size": "1024M",
        "memory_limit": "256M",
        "exec_time_limit": 300,
        "login_cookie_validity": 1440,
        "default_lang": "en",
    });
    v.as_object().cloned().unwrap_or_default()
}

/// The defaults with `partial` over them (Electron's mergePhpMyAdminOptions).
pub fn merge(partial: &Map<String, Value>, mysql_port: u16) -> Map<String, Value> {
    let mut out = defaults(mysql_port);
    for (k, v) in partial {
        out.insert(k.clone(), v.clone());
    }
    out
}

/// The folder holding phpMyAdmin's index.php: the install folder or its one top folder.
pub fn resolve_root(install: &Path) -> Option<PathBuf> {
    if install.join("index.php").is_file() {
        return Some(install.to_path_buf());
    }
    std::fs::read_dir(install).ok()?.flatten().map(|e| e.path()).find(|p| p.is_dir() && p.join("index.php").is_file())
}

pub fn config_path(install: &Path) -> Option<PathBuf> {
    resolve_root(install).map(|r| r.join("config.inc.php"))
}

fn php_string(v: &str) -> String {
    v.replace('\\', "\\\\").replace('\'', "\\'")
}

fn s(o: &Map<String, Value>, k: &str) -> String {
    match o.get(k) {
        Some(Value::String(v)) => v.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    }
}

fn n(o: &Map<String, Value>, k: &str) -> i64 {
    o.get(k).and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).unwrap_or(0)
}

/// A PHP literal as Electron's parsePhpConfigValue reads it.
fn parse_value(raw: &str) -> Value {
    let v = raw.trim();
    if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") {
        return json!(v.eq_ignore_ascii_case("true"));
    }
    if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
        return v.parse::<i64>().map(|n| json!(n)).unwrap_or_else(|_| json!(v));
    }
    let b = v.as_bytes();
    if b.len() >= 2 && matches!(b[0], b'\'' | b'"') && matches!(b[b.len() - 1], b'\'' | b'"') {
        return json!(&v[1..v.len() - 1]);
    }
    json!(v)
}

/// The value of the first `<needle> = <value>;` in `content`.
fn first(content: &str, needle: &str) -> Option<Value> {
    let mut from = 0;
    while let Some(i) = content[from..].find(needle) {
        let rest = &content[from + i + needle.len()..];
        if let Some(after) = rest.trim_start().strip_prefix('=') {
            if let Some(end) = after.find(';') {
                return Some(parse_value(&after[..end]));
            }
        }
        from += i + needle.len();
    }
    None
}

/// The form's values found in a config.inc.php (Electron's readPhpMyAdminOptions).
pub fn read_options(content: &str) -> Map<String, Value> {
    let mut out = Map::new();
    let as_str = |v: Value| match v {
        Value::String(s) => json!(s),
        other => json!(other.to_string()),
    };
    let as_num = |v: Value| match v {
        Value::Number(n) => json!(n),
        Value::String(s) => s.parse::<i64>().map(|n| json!(n)).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    if let Some(v) = first(content, "['host']") {
        out.insert("mysql_host".into(), as_str(v));
    }
    if let Some(v) = first(content, "['port']").map(as_num).filter(|v| !v.is_null()) {
        out.insert("mysql_port".into(), v);
    }
    if let Some(Value::String(t)) = first(content, "['auth_type']") {
        if t == "cookie" || t == "config" {
            out.insert("auth_type".into(), json!(t));
        }
    }
    if let Some(v) = first(content, "['AllowNoPassword']") {
        out.insert("allow_no_password".into(), json!(v.as_bool().unwrap_or(!matches!(&v, Value::String(s) if s.is_empty()) && v != json!(0))));
    }
    if let Some(v) = first(content, "['user']") {
        out.insert("mysql_user".into(), as_str(v));
    }
    if let Some(v) = first(content, "['password']") {
        out.insert("mysql_password".into(), as_str(v));
    }
    for (needle, key, num) in [
        ("$cfg['MaxSize']", "max_size", false),
        ("$cfg['MemoryLimit']", "memory_limit", false),
        ("$cfg['ExecTimeLimit']", "exec_time_limit", true),
        ("$cfg['LoginCookieValidity']", "login_cookie_validity", true),
        ("$cfg['DefaultLang']", "default_lang", false),
    ] {
        if let Some(v) = first(content, needle) {
            let v = if num { as_num(v) } else { as_str(v) };
            if !v.is_null() {
                out.insert(key.into(), v);
            }
        }
    }
    out
}

fn server_block(o: &Map<String, Value>, label: Option<&str>, host: &str, port: i64) -> String {
    let mut lines = vec!["$i++;".to_string()];
    if let Some(l) = label {
        lines.push(format!("$cfg['Servers'][$i]['verbose'] = '{}';", php_string(l)));
    }
    let auth = s(o, "auth_type");
    lines.extend([
        format!("$cfg['Servers'][$i]['auth_type'] = '{}';", php_string(&auth)),
        format!("$cfg['Servers'][$i]['host'] = '{}';", php_string(host)),
        format!("$cfg['Servers'][$i]['port'] = '{port}';"),
        "$cfg['Servers'][$i]['connect_type'] = 'tcp';".into(),
        "$cfg['Servers'][$i]['compress'] = false;".into(),
        format!("$cfg['Servers'][$i]['AllowNoPassword'] = {};", if o.get("allow_no_password").and_then(Value::as_bool).unwrap_or(false) { "true" } else { "false" }),
        "$cfg['Servers'][$i]['extension'] = 'mysqli';".into(),
    ]);
    if auth == "config" {
        lines.push(format!("$cfg['Servers'][$i]['user'] = '{}';", php_string(&s(o, "mysql_user"))));
        lines.push(format!("$cfg['Servers'][$i]['password'] = '{}';", php_string(&s(o, "mysql_password"))));
    }
    lines.join("\n")
}

/// The marker-delimited region with every extra server, or "" when there is none.
pub fn extra_region(o: &Map<String, Value>, extra: &[Server]) -> String {
    if extra.is_empty() {
        return String::new();
    }
    let host = s(o, "mysql_host");
    let mut parts = vec![EXTRA_BEGIN.to_string()];
    parts.extend(extra.iter().map(|x| server_block(o, Some(&x.label), &host, i64::from(x.port))));
    parts.push(EXTRA_END.into());
    parts.join("\n")
}

/// The whole file (Electron's renderPhpMyAdminConfigContent). The main server is labelled only
/// when there is something to pick between.
pub fn render(o: &Map<String, Value>, secret: &str, extra: &[Server], main_label: Option<&str>) -> String {
    let main = server_block(o, if extra.is_empty() { None } else { main_label }, &s(o, "mysql_host"), n(o, "mysql_port"));
    let region = extra_region(o, extra);
    format!(
        "<?php\n/**\n * Generated by EnvKit for local development only.\n */\n$cfg['blowfish_secret'] = '{}';\n$cfg['DefaultLang'] = '{}';\n$cfg['MaxSize'] = '{}';\n$cfg['MemoryLimit'] = '{}';\n$cfg['ExecTimeLimit'] = {};\n$cfg['LoginCookieValidity'] = {};\n\n$i = 0;\n{main}\n{}",
        php_string(secret),
        php_string(&s(o, "default_lang")),
        php_string(&s(o, "max_size")),
        php_string(&s(o, "memory_limit")),
        n(o, "exec_time_limit"),
        n(o, "login_cookie_validity"),
        if region.is_empty() { String::new() } else { format!("\n{region}\n") },
    )
}

/// Refreshes only the extra-server region of an existing file (Electron's upsertExtraServers).
pub fn upsert_extra(content: &str, o: &Map<String, Value>, extra: &[Server]) -> String {
    let region = extra_region(o, extra);
    if let (Some(b), Some(e)) = (content.find(EXTRA_BEGIN), content.find(EXTRA_END)) {
        if e > b {
            let (before, after) = (&content[..b], &content[e + EXTRA_END.len()..]);
            if !region.is_empty() {
                return format!("{before}{region}{after}");
            }
            // Dropping the last server removes the region and the blank lines around it
            // (Electron: `[ \t]*\n+$` off the head, `^[ \t]*\n+` off the tail).
            let nl = before.trim_end_matches('\n');
            let head = if nl.len() < before.len() { nl.trim_end_matches([' ', '\t']) } else { before };
            let sp = after.trim_start_matches([' ', '\t']);
            let tail = if sp.starts_with('\n') { sp.trim_start_matches('\n') } else { after };
            return if !head.is_empty() && !tail.is_empty() { format!("{head}\n\n{tail}") } else { format!("{head}{tail}") };
        }
    }
    if region.is_empty() {
        return content.to_string();
    }
    if let Some(close) = content.rfind("?>") {
        let head = content[..close].trim_end();
        return format!("{head}\n\n{region}\n\n{}", &content[close..]);
    }
    format!("{}\n\n{region}\n", content.trim_end())
}

fn random_secret() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 16];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b.copy_from_slice(&t.to_le_bytes());
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The blowfish secret already in the file, else a new random one.
fn existing_secret(content: &str) -> Option<String> {
    let i = content.find("blowfish_secret")?;
    let rest = &content[i + "blowfish_secret".len()..];
    let rest = rest.trim_start_matches(['\'', '"', ']', ' ', '\t']).strip_prefix('=')?.trim_start();
    let q = rest.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let body = &rest[1..];
    Some(body[..body.find(q)?].to_string()).filter(|s| !s.is_empty())
}

/// Electron's ensurePhpMyAdminConfig: writes the file when missing (or `force`), else only
/// refreshes the extra-server region. False when phpMyAdmin's index.php isn't there.
pub fn ensure(install: &Path, options: &Map<String, Value>, mysql_port: u16, force: bool, extra: &[Server], main_label: Option<&str>) -> Result<bool, String> {
    let Some(file) = config_path(install) else { return Ok(false) };
    let o = merge(options, options.get("mysql_port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).unwrap_or(mysql_port));
    let failed = |e: std::io::Error| format!("{}: {e}", file.display());
    let current = crate::base::atomic::read_to_edit_or_new(&file).map_err(failed)?;
    let next = match (&current, force) {
        (Some(c), false) => upsert_extra(c, &o, extra),
        _ => render(&o, &current.as_deref().and_then(existing_secret).unwrap_or_else(random_secret), extra, main_label),
    };
    if current.as_deref() != Some(next.as_str()) {
        crate::base::atomic::write_edited(&file, &next).map_err(failed)?;
    }
    if let Some(dir) = file.parent() {
        ensure_user_ini(dir)?;
    }
    Ok(true)
}

/// The first line of the `.user.ini` EnvKit writes next to phpMyAdmin's index.php.
const USER_INI_MARKER: &str = "; Written by EnvKit for phpMyAdmin.";

/// phpMyAdmin's own `.user.ini` (php-cgi and php-fpm read it for its folder only): its pages
/// print no PHP notices or deprecations. EnvKit's php.ini has `display_errors = On` and
/// `error_reporting = E_ALL` for the sites, and phpMyAdmin 5.2.3 on PHP 8.6 printed a deprecation
/// (`is_integer()` in vendor/slim/psr7) before its headers: every page was "Error during session
/// start" and phpmyadmin.test never worked. The sites keep php.ini's settings.
pub fn user_ini() -> String {
    format!(
        "{USER_INI_MARKER} Its pages print no PHP notices or deprecations: one printed before\n; the headers (phpMyAdmin 5.2.3 on PHP 8.6) broke every page. Sites keep php.ini's settings.\ndisplay_errors = Off\nerror_reporting = E_ALL & ~E_DEPRECATED & ~E_NOTICE\n"
    )
}

/// Writes [`user_ini`] into `root` when the file is missing or still EnvKit's; a `.user.ini` of
/// the user's own (without the marker line) is left alone.
pub fn ensure_user_ini(root: &Path) -> Result<(), String> {
    let file = root.join(".user.ini");
    let current = crate::base::atomic::read_if_there(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    if current.as_deref().is_some_and(|c| !c.starts_with(USER_INI_MARKER.as_bytes())) {
        return Ok(());
    }
    let next = user_ini();
    if current.as_deref() != Some(next.as_bytes()) {
        crate::base::atomic::write_atomic(&file, next.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(())
}

/// What phpmyadmin.test still lacks once it is turned on, for the window's warning toast.
/// phpMyAdmin is PHP code the web server serves through the default PHP, signed in to
/// MySQL/MariaDB: with PHP or the web server not installed, turning it on said "on" and the page
/// was a 502 or "can't be reached", with nothing in the app saying why.
/// `mysql`: Ok when it runs, Err(None) when MySQL/MariaDB isn't installed, Err(Some(why)) when it
/// didn't start. `down`: a sentence for each installed one of the web server and PHP that didn't.
pub fn stack_warning(host: &str, php_missing: bool, web_missing: Option<&str>, down: &[String], mysql: Result<(), Option<String>>) -> Option<String> {
    let mut install: Vec<String> = Vec::new();
    if php_missing {
        install.push("PHP (Services → PHP)".into());
    }
    if let Some(web) = web_missing {
        install.push(format!("{web} (Services → {web})"));
    }
    let mut parts: Vec<String> = Vec::new();
    if !install.is_empty() {
        parts.push(format!("{host} won't open until you install {}.", install.join(" and ")));
    }
    parts.extend_from_slice(down);
    match mysql {
        Ok(()) => {}
        Err(None) => parts.push("there is no MySQL or MariaDB for it to sign in to: install one in Services.".into()),
        Err(Some(why)) => parts.push(format!("MySQL/MariaDB did not start, so it can't sign in: {why}")),
    }
    // "phpMyAdmin is on, but <first>" and the others as sentences of their own.
    let sentences: Vec<String> = parts.iter().enumerate().map(|(i, p)| if i == 0 { p.clone() } else { p[..1].to_uppercase() + &p[1..] }).collect();
    (!sentences.is_empty()).then(|| format!("phpMyAdmin is on, but {}", sentences.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_config_logs_in_as_root_and_reads_back() {
        let o = defaults(3306);
        let text = render(&o, "s3cret", &[], Some("MariaDB 11.8.9"));
        assert!(text.contains("$cfg['Servers'][$i]['auth_type'] = 'config';") && text.contains("$cfg['Servers'][$i]['port'] = '3306';"), "{text}");
        assert!(!text.contains("verbose") && !text.contains(EXTRA_BEGIN), "one server: no label, no region");
        assert_eq!(read_options(&text), o);
        assert_eq!(existing_secret(&text).as_deref(), Some("s3cret"));
        let cookie = merge(&json!({ "auth_type": "cookie", "max_size": "64M", "mysql_password": "it's" }).as_object().cloned().unwrap_or_default(), 3307);
        let text = render(&cookie, "x", &[], None);
        assert!(!text.contains("['user']") && text.contains("'64M'"));
        assert_eq!(read_options(&text)["auth_type"], "cookie");
    }

    #[test]
    fn the_extra_server_region_is_added_and_removed_exactly() {
        let o = defaults(3306);
        let base = render(&o, "s", &[], None);
        let extra = [Server { label: "MariaDB 10.11.19".into(), port: 3307 }];
        let with = upsert_extra(&base, &o, &extra);
        assert!(with.contains(EXTRA_BEGIN) && with.contains("'verbose'] = 'MariaDB 10.11.19'") && with.contains("['port'] = '3307'"), "{with}");
        assert_eq!(upsert_extra(&with, &o, &extra), with, "unchanged when nothing changed");
        assert_eq!(upsert_extra(&with, &o, &[]), base.trim_end(), "removing drops the region and its blank lines");
        // A hand-written file with a closing tag keeps its lines; the region lands inside PHP.
        let hand = "<?php\n$cfg['X'] = 1;\n?>\n";
        let w = upsert_extra(hand, &o, &extra);
        assert!(w.find(EXTRA_END) < w.find("?>") && w.starts_with("<?php\n$cfg['X'] = 1;"), "{w}");
        // A full render with servers labels the main one.
        assert!(render(&o, "s", &extra, Some("MariaDB 11.8.9")).contains("'verbose'] = 'MariaDB 11.8.9'"));
    }

    #[test]
    fn its_pages_print_no_php_notices_and_a_users_user_ini_is_kept() {
        // phpMyAdmin 5.2.3 on PHP 8.6 with EnvKit's display_errors = On: "Deprecated: Function
        // is_integer() is deprecated" before the headers, then "Error during session start".
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("phpMyAdmin-5.2.3");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("index.php"), "<?php").unwrap();
        assert!(ensure(d.path(), &Map::new(), 3306, false, &[], None).unwrap());
        let ini = std::fs::read_to_string(root.join(".user.ini")).unwrap();
        assert!(ini.contains("\ndisplay_errors = Off\n") && ini.contains("~E_DEPRECATED"), "{ini}");
        assert!(ini.lines().all(|l| l.starts_with(';') || l.contains(" = ")), "an ini PHP parses: {ini}");
        // An older EnvKit text is replaced; the user's own file is not.
        std::fs::write(root.join(".user.ini"), format!("{USER_INI_MARKER}\nold = 1\n")).unwrap();
        ensure_user_ini(&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join(".user.ini")).unwrap(), user_ini());
        std::fs::write(root.join(".user.ini"), "memory_limit = 2G\n").unwrap();
        ensure(d.path(), &Map::new(), 3306, false, &[], None).unwrap();
        assert_eq!(std::fs::read_to_string(root.join(".user.ini")).unwrap(), "memory_limit = 2G\n");
    }

    #[test]
    fn turning_it_on_says_what_the_page_still_needs() {
        assert_eq!(stack_warning("phpmyadmin.test", false, None, &[], Ok(())), None, "everything there: no warning");
        let w = stack_warning("phpmyadmin.test", true, None, &[], Ok(())).unwrap();
        assert_eq!(w, "phpMyAdmin is on, but phpmyadmin.test won't open until you install PHP (Services → PHP).");
        let w = stack_warning("db.test", true, Some("Nginx"), &[], Err(None)).unwrap();
        assert_eq!(w, "phpMyAdmin is on, but db.test won't open until you install PHP (Services → PHP) and Nginx (Services → Nginx). There is no MySQL or MariaDB for it to sign in to: install one in Services.");
        let w = stack_warning("phpmyadmin.test", false, None, &[], Err(Some("port 3306 is in use".into()))).unwrap();
        assert_eq!(w, "phpMyAdmin is on, but MySQL/MariaDB did not start, so it can't sign in: port 3306 is in use");
        let w = stack_warning("phpmyadmin.test", false, None, &["PHP did not start, so phpmyadmin.test won't open: php.ini is broken".into()], Ok(())).unwrap();
        assert_eq!(w, "phpMyAdmin is on, but PHP did not start, so phpmyadmin.test won't open: php.ini is broken");
    }

    #[test]
    fn unreadable_as_utf8_config_and_user_ini_keep_their_bytes() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("index.php"), "").unwrap();
        ensure(d.path(), &Map::new(), 3306, false, &[], None).unwrap();
        let file = config_path(d.path()).unwrap();
        let mut mine = std::fs::read(&file).unwrap();
        let at = mine.windows(5).position(|w| w == b"<?php").unwrap() + 5;
        mine.splice(at..at, b"\n// caf\xe9\n$cfg['MaxRows'] = 777;\n".iter().copied());
        std::fs::write(&file, &mine).unwrap();
        std::fs::write(d.path().join(".user.ini"), b"; caf\xe9\nmemory_limit = 2G\n").unwrap();
        ensure(d.path(), &Map::new(), 3306, false, &[], None).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), mine);
        assert_eq!(std::fs::read(d.path().join(".user.ini")).unwrap(), b"; caf\xe9\nmemory_limit = 2G\n");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(ensure(d.path(), &Map::new(), 3306, false, &[], None).unwrap_err().starts_with(&file.display().to_string()));
    }
}
