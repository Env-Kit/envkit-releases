//! php.ini handling, following the Electron app's PHP rules:
//! - php.ini is seeded once, then only EnvKit-owned keys are upserted; a user's
//!   own edits survive every apply (the model my.ini copies, #107).
//! - There is ONE `auto_prepend_file`. EnvKit sets it only when it is empty or
//!   already ours; a user's own prepend is never overwritten.
//! - Nothing goes on the php-fpm argv as `-d` (a `-d opcache.file_cache` beat
//!   the ini and kept a fatal alive); everything lives in the ini.
//! - `PHP_INI_SCAN_DIR` is emptied (manifest), so extensions come only from the
//!   managed block below, never from a distro `conf.d`.

use std::path::{Path, PathBuf};

pub const EXT_BEGIN: &str = "; BEGIN envkit extensions (managed; edits here are replaced)";
pub const EXT_END: &str = "; END envkit extensions";
const OWNED_HEADER: &str = "; EnvKit settings (managed keys are updated in place)";

/// Load order matters: pdo before pdo_mysql, mysqlnd before mysqli,
/// igbinary/msgpack before redis. Only files present in extension_dir are loaded.
pub const EXTENSION_ORDER: &[&str] = &[
    "opcache", "pdo", "mysqlnd", "igbinary", "msgpack", "ctype", "iconv", "tokenizer", "fileinfo",
    "phar", "posix", "exif", "calendar", "sockets", "xml", "dom", "simplexml", "xmlreader",
    "xmlwriter", "mysqli", "pdo_mysql", "pdo_sqlite", "sqlite3", "mbstring", "intl", "gd", "curl",
    "zip", "bcmath", "redis", "openssl", "sodium",
];

/// An extension's file in `extension_dir`: `redis.so`, or `php_redis.dll` on Windows.
fn ext_file(name: &str) -> String {
    if cfg!(windows) {
        format!("php_{name}.dll")
    } else {
        format!("{name}.so")
    }
}

/// The baseline written the first time only.
pub fn seed() -> String {
    format!(
        "; php.ini for EnvKit. Your own settings here are kept; EnvKit only updates\n\
         ; the keys it manages and the extension block.\n\n\
         [PHP]\nmemory_limit = 256M\nupload_max_filesize = 64M\npost_max_size = 64M\n\
         display_errors = On\nerror_reporting = E_ALL\n\n\
         [Date]\ndate.timezone = UTC\n\n\
         [opcache]\nopcache.enable = 1\nopcache.enable_cli = 0\nopcache.validate_timestamps = 1\n\
         opcache.revalidate_freq = 0\n\n{EXT_BEGIN}\n{EXT_END}\n"
    )
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// `key = value` on an uncommented line. Horizontal whitespace only: `\s` also
/// matches a line break, so a key with no value would take the next line as its value.
fn key_of(line: &str) -> Option<&str> {
    let t = line.trim_start_matches([' ', '\t']);
    if t.starts_with(';') || t.starts_with('#') || t.starts_with('[') {
        return None;
    }
    let (k, _) = t.split_once('=')?;
    let k = k.trim_end_matches([' ', '\t']);
    (!k.is_empty()).then_some(k)
}

fn value_of(line: &str) -> Option<String> {
    let (_, v) = line.split_once('=')?;
    let v = v.trim_matches([' ', '\t', '\r']);
    Some(v.trim_matches('"').to_string())
}

/// Current value of an uncommented `key` (last one wins, like PHP).
/// The Settings tab's keys (PHP_QUICK_KEYS in the Electron app).
pub const QUICK_KEYS: &[&str] = &["memory_limit", "upload_max_filesize", "post_max_size", "max_execution_time", "max_input_time", "display_errors", "error_reporting", "date.timezone"];

/// `key = value` of an active line (not `;`/`#`), as Electron's parseIniLines reads it.
fn active_pair(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
        return None;
    }
    let (k, v) = t.split_once('=')?;
    let k = k.trim();
    (!k.is_empty()).then_some((k, v.trim()))
}

/// The active values of `keys`, matched case-insensitively; the last line wins. A key
/// with no active line is left out.
pub fn read_values(text: &str, keys: &[&str]) -> std::collections::HashMap<String, String> {
    let mut by_lower = std::collections::HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = active_pair(line) {
            by_lower.insert(k.to_ascii_lowercase(), v.to_string());
        }
    }
    keys.iter().filter_map(|k| by_lower.get(&k.to_ascii_lowercase()).map(|v| (k.to_string(), v.clone()))).collect()
}

/// Electron's writePhpIniValues: the last active line of each key (case-insensitive) is
/// replaced in place, a missing key is appended, empty values are skipped, every other
/// line stays as it is. The file's own line ending is kept.
pub fn write_values(text: &str, patch: &[(String, String)]) -> String {
    let nl = newline(text);
    let mut lines: Vec<String> = text.lines().map(|l| l.trim_end_matches('\r').to_string()).collect();
    for (key, value) in patch.iter().filter(|(_, v)| !v.is_empty()) {
        let want = key.to_ascii_lowercase();
        let at = lines.iter().rposition(|l| active_pair(l).is_some_and(|(k, _)| k.to_ascii_lowercase() == want));
        let line = format!("{key} = {value}");
        match at {
            Some(i) => lines[i] = line,
            None => lines.push(line),
        }
    }
    let mut out = lines.join(nl);
    out.push_str(nl);
    out
}

/// Undoes in `text` what [`write_values`] did to `keys` when it made `after` of `before`: each
/// key's line is the one from `before` again, or gone when there was none. A key changed since
/// then is left alone, and so is every other line.
pub fn undo_values(text: &str, before: &str, after: &str, keys: &[&str]) -> String {
    let nl = newline(text);
    let mut lines: Vec<&str> = text.lines().collect();
    for key in keys {
        let sets = |l: &&str| active_pair(l).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key));
        let Some(i) = lines.iter().rposition(sets) else { continue };
        if Some(lines[i]) != after.lines().rfind(sets) {
            continue;
        }
        match before.lines().rfind(sets) {
            Some(old) => lines[i] = old,
            None => {
                lines.remove(i);
            }
        }
    }
    let mut out = lines.join(nl);
    out.push_str(nl);
    out
}

pub fn get(text: &str, key: &str) -> Option<String> {
    text.lines().rfind(|l| key_of(l) == Some(key)).and_then(value_of)
}

/// Sets each owned key in place (every uncommented occurrence), or appends it
/// under an EnvKit header at the end. Other lines are untouched; CRLF is kept.
pub fn upsert(text: &str, owned: &[(&str, String)]) -> String {
    let nl = newline(text);
    let mut lines: Vec<String> = text.lines().map(|l| l.trim_end_matches('\r').to_string()).collect();
    let mut missing = vec![];
    for (key, value) in owned {
        let mut found = false;
        for line in lines.iter_mut() {
            if key_of(line) == Some(key) {
                *line = format!("{key} = {value}");
                found = true;
            }
        }
        if !found {
            missing.push(format!("{key} = {value}"));
        }
    }
    if !missing.is_empty() {
        if !lines.iter().any(|l| l == OWNED_HEADER) {
            lines.push(String::new());
            lines.push(OWNED_HEADER.to_string());
        }
        lines.extend(missing);
    }
    let mut out = lines.join(nl);
    out.push_str(nl);
    out
}

/// `text` without the active lines `gone` names, and with `lines` at its end.
pub fn replace_lines(text: &str, gone: impl Fn(&str) -> bool, lines: &[String]) -> String {
    let nl = newline(text);
    let mut out: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !(key_of(l).is_some() && gone(l))).collect();
    if !lines.is_empty() && !out.contains(&OWNED_HEADER) {
        out.extend(["", OWNED_HEADER]);
    }
    out.extend(lines.iter().map(String::as_str));
    let mut out = out.join(nl);
    out.push_str(nl);
    out
}

/// One extension in the managed block: loaded (`extension = x`) or kept off
/// (`;extension = x`, so the choice survives the next apply).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ext {
    pub name: String,
    pub zend: bool,
    pub on: bool,
}

/// Replaces the managed extension block with every extension loaded.
pub fn set_extensions(text: &str, exts: &[(String, bool)]) -> String {
    let all: Vec<Ext> = exts.iter().map(|(name, zend)| Ext { name: name.clone(), zend: *zend, on: true }).collect();
    set_extension_states(text, &all)
}

/// Replaces the managed extension block. An extension the user loads
/// themselves outside the block is left out of it, so nothing loads twice.
pub fn set_extension_states(text: &str, exts: &[Ext]) -> String {
    let nl = newline(text);
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let begin = lines.iter().position(|l| *l == EXT_BEGIN);
    let end = lines.iter().position(|l| *l == EXT_END);
    let outside: Vec<&str> = match (begin, end) {
        (Some(b), Some(e)) if b < e => lines[..b].iter().chain(lines[e + 1..].iter()).copied().collect(),
        _ => lines.clone(),
    };
    let user_loaded = user_loaded_in(&outside);
    let mut block = vec![EXT_BEGIN.to_string()];
    for e in exts {
        if user_loaded.contains(&e.name) {
            continue;
        }
        let key = if e.zend { "zend_extension" } else { "extension" };
        block.push(format!("{}{key} = {}", if e.on { "" } else { ";" }, e.name));
    }
    block.push(EXT_END.to_string());
    let mut out: Vec<String> = match (begin, end) {
        (Some(b), Some(e)) if b < e => lines[..b]
            .iter()
            .map(|s| s.to_string())
            .chain(block)
            .chain(lines[e + 1..].iter().map(|s| s.to_string()))
            .collect(),
        _ => lines.iter().map(|s| s.to_string()).chain(std::iter::once(String::new())).chain(block).collect(),
    };
    if out.last().map(|l| !l.is_empty()).unwrap_or(true) {
        out.push(String::new());
    }
    out.join(nl)
}

fn user_loaded_in(lines: &[&str]) -> Vec<String> {
    lines
        .iter()
        .filter(|l| matches!(key_of(l), Some("extension") | Some("zend_extension")))
        .filter_map(|l| value_of(l))
        .map(|v| ext_name(&v))
        .collect()
}

/// Extensions the user loads outside the managed block.
pub fn user_loaded(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let begin = lines.iter().position(|l| *l == EXT_BEGIN);
    let end = lines.iter().position(|l| *l == EXT_END);
    match (begin, end) {
        (Some(b), Some(e)) if b < e => user_loaded_in(&lines[..b].iter().chain(lines[e + 1..].iter()).copied().collect::<Vec<_>>()),
        _ => user_loaded_in(&lines),
    }
}

/// The on/off state of each extension the managed block names.
pub fn block_states(text: &str) -> Vec<(String, bool)> {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r').trim()).collect();
    let (Some(b), Some(e)) = (lines.iter().position(|l| *l == EXT_BEGIN), lines.iter().position(|l| *l == EXT_END)) else { return vec![] };
    if b >= e {
        return vec![];
    }
    lines[b + 1..e]
        .iter()
        .filter_map(|l| {
            let (on, rest) = match l.strip_prefix(';') {
                Some(r) => (false, r.trim_start()),
                None => (true, *l),
            };
            matches!(key_of(rest), Some("extension") | Some("zend_extension")).then(|| value_of(rest).map(|v| (ext_name(&v), on)))?
        })
        .collect()
}

/// Every extension file in `ext_dir` (`redis.so`, `php_redis.dll` on Windows), sorted.
pub fn loadable_extensions(ext_dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(ext_dir) else { return vec![] };
    let mut names: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .filter_map(|e| {
            let f = e.file_name().to_string_lossy().into_owned();
            // A dotfile (macOS AppleDouble `._redis.so` from an archive) is never an extension.
            if f.starts_with('.') {
                return None;
            }
            if cfg!(windows) {
                f.strip_prefix("php_").and_then(|r| r.strip_suffix(".dll")).map(str::to_string)
            } else {
                f.strip_suffix(".so").map(str::to_string)
            }
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

fn is_zend(name: &str) -> bool {
    matches!(name, "opcache" | "xdebug")
}

/// The managed block for `ext_dir`: the load-order extensions first, then the rest by
/// name. A choice already in the block is kept; a new load-order extension is on, any
/// other (xdebug, a PECL add-on) starts off, as on the Electron app's fresh install. On
/// macOS everything the app needs is compiled in and ext/ holds only PECL add-ons, which
/// start off there.
pub fn extension_plan(text: &str, ext_dir: &Path) -> Vec<Ext> {
    let files = loadable_extensions(ext_dir);
    let states = block_states(text);
    let mut ordered: Vec<String> = EXTENSION_ORDER.iter().filter(|n| files.iter().any(|f| f == *n)).map(|n| n.to_string()).collect();
    ordered.extend(files.iter().filter(|f| !EXTENSION_ORDER.contains(&f.as_str())).cloned());
    ordered
        .into_iter()
        .map(|name| {
            let on = states.iter().find(|(n, _)| *n == name).map(|(_, on)| *on).unwrap_or_else(|| !cfg!(target_os = "macos") && EXTENSION_ORDER.contains(&name.as_str()));
            Ext { zend: is_zend(&name), on, name }
        })
        .collect()
}

/// The Electron app's recommended set (PHP_RECOMMENDED_EXTENSIONS).
pub const RECOMMENDED: &[&str] = &["curl", "exif", "fileinfo", "gd", "intl", "mbstring", "mysqli", "openssl", "pdo_mysql", "pdo_pgsql", "pdo_sqlite", "sqlite3", "zip"];

/// A module name as `php -m` prints it, the way the Extensions tab names it
/// (`Zend OPcache` → `opcache`); None for headers and the engine itself.
pub fn printed_module(line: &str) -> Option<String> {
    let lower = line.trim().to_lowercase();
    if lower.is_empty() || lower.starts_with('[') || lower == "zend engine" {
        return None;
    }
    Some(if lower == "zend opcache" { "opcache".into() } else { lower })
}

/// Runs `php <args> -m` with no scan dir and returns the module names.
pub fn php_modules(php_binary: &Path, args: &[&str]) -> Result<(Vec<String>, String), String> {
    let out = crate::base::process::std_command(php_binary)
        .args(args)
        .args(["-d", "html_errors=0", "-m"])
        .env("PHP_INI_SCAN_DIR", "")
        .output()
        .map_err(|e| format!("{}: {e}", php_binary.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let all = format!("{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let mut mods: Vec<String> = stdout.lines().filter_map(printed_module).collect();
    mods.sort();
    mods.dedup();
    Ok((mods, all))
}

/// `/usr/lib/php/x/redis.so` or `redis.so` or `redis` → `redis`.
fn ext_name(v: &str) -> String {
    let base = v.rsplit(['/', '\\']).next().unwrap_or(v);
    base.trim_end_matches(".so").trim_end_matches(".dll").trim_start_matches("php_").to_string()
}

/// The extensions to load from `ext_dir`, in load order, with zend flag.
pub fn available_extensions(ext_dir: &Path) -> Vec<(String, bool)> {
    EXTENSION_ORDER
        .iter()
        .filter(|n| ext_dir.join(ext_file(n)).is_file())
        .map(|n| (n.to_string(), *n == "opcache" || *n == "xdebug"))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Prepend {
    /// The directive now points at EnvKit's prepend (or was cleared).
    Ours,
    /// A user's own prepend is set; EnvKit left it alone.
    UserKept(String),
}

/// Sets `auto_prepend_file` to `ours` (or clears it when `ours` is None), but only
/// when it is empty or already one of EnvKit's files (`is_ours`, see `php_prepend::owned`).
pub fn apply_prepend(text: &str, ours: Option<&Path>, is_ours: impl Fn(&str) -> bool) -> (String, Prepend) {
    let current = get(text, "auto_prepend_file").unwrap_or_default();
    let is_ours = current.is_empty() || is_ours(&current);
    if !is_ours {
        return (text.to_string(), Prepend::UserKept(current));
    }
    let value = ours.map(|p| format!("\"{}\"", p.display())).unwrap_or_default();
    (upsert(text, &[("auto_prepend_file", value)]), Prepend::Ours)
}

/// The folder PHP's extensions are in. Windows builds keep them in `ext\` next to the
/// binary, while the compiled-in default there is `C:\php\ext`, so it is never probed.
pub fn extension_dir_for(php_binary: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        return php_binary.parent().map(|d| d.join("ext")).filter(|d| d.is_dir());
    }
    // The macOS mirror build keeps its shared extensions in `<root>/ext` next to `bin/`
    // (its compiled-in extension_dir is the build machine's path).
    if cfg!(target_os = "macos") {
        if let Some(ext) = php_binary.parent().and_then(Path::parent).map(|d| d.join("ext")).filter(|d| d.is_dir()) {
            return Some(ext);
        }
    }
    probe_extension_dir(php_binary)
}

/// `extension_dir` as the PHP binary reports it with no ini at all.
pub fn probe_extension_dir(php_binary: &Path) -> Option<PathBuf> {
    let out = crate::base::process::std_command(php_binary)
        .args(["-n", "-i"])
        .env("PHP_INI_SCAN_DIR", "")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find(|l| l.starts_with("extension_dir"))
        .and_then(|l| l.split("=>").nth(1))
        .map(|v| PathBuf::from(v.trim()))
        .filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_settings_read_and_write_like_electron() {
        let ini = "[PHP]\r\n; memory_limit = 1G\r\nMemory_Limit = 128M\r\nmemory_limit = 256M\r\nupload_max_filesize=2M\r\n";
        let v = read_values(ini, QUICK_KEYS);
        assert_eq!(v.get("memory_limit").map(String::as_str), Some("256M"), "the last active line wins");
        assert_eq!(v.get("upload_max_filesize").map(String::as_str), Some("2M"));
        // Undone: the old line as it was written, no line where there was none, a value changed
        // since then kept, and other lines too.
        let written = write_values(ini, &[("upload_max_filesize".into(), "7M".into()), ("post_max_size".into(), "7M".into())]);
        let keys = ["upload_max_filesize", "post_max_size"];
        assert_eq!(undo_values(&written, ini, &written, &keys), ini);
        let since = written.replace("post_max_size = 7M", "post_max_size = 9M\r\ndisplay_errors = On");
        assert_eq!(undo_values(&since, ini, &written, &keys), format!("{ini}post_max_size = 9M\r\ndisplay_errors = On\r\n"));
        assert!(!v.contains_key("date.timezone"));
        let out = write_values(ini, &[("memory_limit".into(), "512M".into()), ("date.timezone".into(), "UTC".into()), ("post_max_size".into(), String::new())]);
        assert_eq!(out, "[PHP]\r\n; memory_limit = 1G\r\nMemory_Limit = 128M\r\nmemory_limit = 512M\r\nupload_max_filesize=2M\r\ndate.timezone = UTC\r\n");
    }

    #[test]
    fn upsert_replaces_in_place_and_keeps_user_lines() {
        let ini = "[PHP]\nmemory_limit = 128M\n; memory_limit = 1G\nmy_setting = keep\n";
        let out = upsert(ini, &[("memory_limit", "512M".into()), ("date.timezone", "UTC".into())]);
        assert!(out.contains("memory_limit = 512M\n"));
        assert!(out.contains("; memory_limit = 1G\n"), "comments untouched");
        assert!(out.contains("my_setting = keep\n"));
        assert!(out.contains(&format!("{OWNED_HEADER}\ndate.timezone = UTC\n")));
        // Idempotent: a second apply doesn't add another header or line.
        let again = upsert(&out, &[("memory_limit", "512M".into()), ("date.timezone", "UTC".into())]);
        assert_eq!(again, out);
    }

    #[test]
    fn upsert_keeps_crlf_and_never_spans_lines() {
        let ini = "[PHP]\r\nmemory_limit =\r\nnext = 1\r\n";
        let out = upsert(ini, &[("memory_limit", "256M".into())]);
        assert_eq!(out, "[PHP]\r\nmemory_limit = 256M\r\nnext = 1\r\n");
    }

    #[test]
    fn extensions_block_is_replaced_and_skips_user_loaded() {
        let ini = format!("{}\nextension=/opt/custom/redis.so\n", seed());
        let exts = vec![("opcache".to_string(), true), ("mysqli".to_string(), false), ("redis".to_string(), false)];
        let out = set_extensions(&ini, &exts);
        assert!(out.contains("zend_extension = opcache\nextension = mysqli\n"));
        assert!(!out.contains("extension = redis"), "user already loads redis: {out}");
        assert!(out.contains("extension=/opt/custom/redis.so"));
        let again = set_extensions(&out, &exts);
        assert_eq!(again, out);
        assert_eq!(again.matches(EXT_BEGIN).count(), 1);
    }

    #[test]
    fn extensions_block_is_added_when_missing() {
        let out = set_extensions("[PHP]\n", &[("gd".into(), false)]);
        assert!(out.contains(&format!("{EXT_BEGIN}\nextension = gd\n{EXT_END}\n")));
    }

    #[test]
    fn prepend_set_only_when_empty_or_ours() {
        let dir = crate::services::php_prepend::owned;
        let ours = Path::new("/data/envkit/generated/live-reload/prepend.php");
        let (out, r) = apply_prepend("[PHP]\n", Some(ours), dir);
        assert_eq!(r, Prepend::Ours);
        assert_eq!(get(&out, "auto_prepend_file").as_deref(), Some("/data/envkit/generated/live-reload/prepend.php"));
        // switching our own file is fine (the chain, the Dumps prepend)
        let (out2, _) = apply_prepend(&out, Some(Path::new("/data/envkit/generated/php-prepend.php")), dir);
        assert_eq!(get(&out2, "auto_prepend_file").as_deref(), Some("/data/envkit/generated/php-prepend.php"));
        let (out2, _) = apply_prepend(&out2, Some(Path::new("/data/envkit/debug/envkit-dumps.php")), dir);
        assert_eq!(get(&out2, "auto_prepend_file").as_deref(), Some("/data/envkit/debug/envkit-dumps.php"));
        assert_eq!(out2.matches("auto_prepend_file").count(), 1, "one directive only");
        // a user's own prepend is never overwritten
        let user = "[PHP]\nauto_prepend_file = /home/me/prepend.php\n";
        let (out3, r3) = apply_prepend(user, Some(ours), dir);
        assert_eq!(out3, user);
        assert_eq!(r3, Prepend::UserKept("/home/me/prepend.php".into()));
        // clearing ours
        let (out4, _) = apply_prepend(&out, None, dir);
        assert_eq!(get(&out4, "auto_prepend_file").as_deref(), Some(""));
    }

    #[test]
    fn available_extensions_follow_load_order() {
        let d = tempfile::tempdir().unwrap();
        for n in ["redis", "mysqli", "mysqlnd", "opcache", "pdo_mysql", "pdo", "unknown"] {
            std::fs::write(d.path().join(ext_file(n)), "").unwrap();
        }
        let got: Vec<String> = available_extensions(d.path()).into_iter().map(|(n, _)| n).collect();
        assert_eq!(got, ["opcache", "pdo", "mysqlnd", "mysqli", "pdo_mysql", "redis"]);
        assert!(available_extensions(d.path())[0].1, "opcache is a zend_extension");
    }

    #[test]
    fn plan_keeps_choices_and_starts_add_ons_off() {
        let d = tempfile::tempdir().unwrap();
        for n in ["redis", "mysqli", "pdo", "xdebug", "zzz"] {
            std::fs::write(d.path().join(ext_file(n)), "").unwrap();
        }
        std::fs::write(d.path().join("notes.txt"), "").unwrap();
        std::fs::write(d.path().join(format!("._{}", ext_file("redis"))), "").unwrap();
        let fresh = extension_plan(&seed(), d.path());
        let names: Vec<(&str, bool)> = fresh.iter().map(|e| (e.name.as_str(), e.on)).collect();
        let on = !cfg!(target_os = "macos");
        assert_eq!(names, [("pdo", on), ("mysqli", on), ("redis", on), ("xdebug", false), ("zzz", false)]);
        assert!(fresh.iter().find(|e| e.name == "xdebug").unwrap().zend);
        let mut chosen = fresh.clone();
        chosen.iter_mut().for_each(|e| e.on = e.name == "xdebug" || e.name == "pdo");
        let ini = set_extension_states(&seed(), &chosen);
        assert!(ini.contains("extension = pdo\n;extension = mysqli\n;extension = redis\nzend_extension = xdebug\n;extension = zzz\n"), "{ini}");
        assert_eq!(extension_plan(&ini, d.path()), chosen, "a second apply keeps the choices");
        assert_eq!(block_states(&ini).len(), 5);
        assert_eq!(printed_module("Zend OPcache").as_deref(), Some("opcache"));
        assert_eq!(printed_module("[PHP Modules]"), None);
    }

    #[test]
    fn ext_names() {
        assert_eq!(ext_name("/usr/lib/php/20220829/redis.so"), "redis");
        assert_eq!(ext_name("php_redis.dll".trim_end_matches(".dll")), "redis");
        assert_eq!(ext_name("gd"), "gd");
    }
}

/// Electron's clearIniDirective: every active `key = …` line commented out (`; key = …`).
pub fn clear(text: &str, key: &str) -> String {
    let nl = newline(text);
    let mut out: Vec<String> = text
        .lines()
        .map(|l| {
            let t = l.trim_start();
            let is_key = t.strip_prefix(key).map(str::trim_start).is_some_and(|r| r.starts_with('='));
            if is_key { format!("; {}", t.trim_end_matches('\r')) } else { l.trim_end_matches('\r').to_string() }
        })
        .collect();
    if text.ends_with('\n') {
        out.push(String::new());
    }
    out.join(nl)
}

/// PHP's own answer on an ini: `php-cgi -c <ini> -v` (OPcache is off in the CLI, so the CLI
/// accepted folders php-cgi refused), stdout and stderr together; empty when it can't run.
pub fn probe_ini(php_binary: &Path, ini: &Path) -> String {
    let mut cmd = crate::base::process::std_command(php_binary);
    cmd.arg("-c").arg(ini).arg("-v").stdin(std::process::Stdio::null());
    if let Some(dir) = php_binary.parent() {
        cmd.current_dir(dir);
    }
    cmd.output().map(|o| format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))).unwrap_or_default()
}

/// Whether PHP's output says it refuses the configured file-cache folder.
pub fn opcache_rejects(output: &str) -> bool {
    output.to_lowercase().contains("opcache.file_cache must be a full path")
}

/// The key a PHP folder gets in the OPcache cache id and file-cache folder (Electron's
/// opcacheCacheIdForPhpRoot / opcacheFileCachePathForPhpRoot): its name, with anything outside
/// `[A-Za-z0-9._-]` collapsed to `-`.
pub fn opcache_key(php_root: &Path) -> String {
    let name = php_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out
}

/// Electron's configureOpcacheForWindows keys: `opcache.file_cache` (created here; left out
/// when it can't be written, so PHP starts on shared memory alone, like
/// ensureOpcacheFileCacheUsable's drop), `opcache.file_cache_fallback=1` and
/// `opcache.cache_id=envkit-cgi-<folder>`. A non-ASCII folder is written as its 8.3 short name:
/// PHP reads this value in the ANSI code page before default_charset applies.
pub fn windows_opcache(php_root: &Path, file_cache_base: &Path) -> Vec<(&'static str, String)> {
    let key = opcache_key(php_root);
    let mut out = vec![("opcache.cache_id", format!("envkit-cgi-{key}"))];
    let dir = file_cache_base.join(&key);
    let probe = dir.join(format!(".envkit-write-{}", std::process::id()));
    let usable = std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&probe, "").is_ok();
    let _ = std::fs::remove_file(&probe);
    if usable {
        let shown = ascii_safe(&dir);
        out.insert(0, ("opcache.file_cache", format!("\"{}\"", shown.display())));
        out.insert(1, ("opcache.file_cache_fallback", "1".into()));
    }
    out
}

/// asciiSafeWindowsPath: the 8.3 short form of a path with non-ASCII characters, or the path itself
/// when it is ASCII or has no plain short name.
fn ascii_safe(p: &Path) -> PathBuf {
    if p.to_string_lossy().is_ascii() {
        return p.to_path_buf();
    }
    crate::settings::manifest::short_path_name(p).filter(|s| s.to_string_lossy().is_ascii()).unwrap_or_else(|| p.to_path_buf())
}

#[cfg(test)]
mod opcache_tests {
    use super::*;

    /// PHP takes `opcache.file_cache` only as a full path: with `C:\\"C:\\…\\""` it doesn't start.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_other_letters_keeps_a_path_php_can_use() {
        let t = tempfile::tempdir().unwrap();
        for name in ["مجلد", "R&D مشروع", "100%PATH% é"] {
            let dir = t.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let shown = ascii_safe(&dir);
            assert!(shown.is_absolute() && shown.is_dir(), "{name}: {}", shown.display());
            assert_eq!(std::fs::canonicalize(&shown).unwrap(), std::fs::canonicalize(&dir).unwrap(), "{name}");
        }
    }

    #[test]
    fn windows_opcache_keys_match_electron() {
        assert_eq!(opcache_key(Path::new("/d/services/php/8.3.36")), "8.3.36");
        assert_eq!(opcache_key(Path::new("/d/php/php 8.4 (x64)")), "php-8.4-x64-");
        let t = tempfile::tempdir().unwrap();
        let keys = windows_opcache(Path::new("/d/services/php/8.3.30"), &t.path().join("file-cache"));
        let dir = t.path().join("file-cache").join("8.3.30");
        assert!(dir.is_dir());
        assert_eq!(
            keys,
            vec![
                ("opcache.file_cache", format!("\"{}\"", dir.display())),
                ("opcache.file_cache_fallback", "1".to_string()),
                ("opcache.cache_id", "envkit-cgi-8.3.30".to_string()),
            ]
        );
        // A file-cache folder that can't be made: only the cache id.
        let blocker = t.path().join("blocked");
        std::fs::write(&blocker, "").unwrap();
        assert_eq!(windows_opcache(Path::new("/x/8.4.27"), &blocker), vec![("opcache.cache_id", "envkit-cgi-8.4.27".to_string())]);

        // The drop after PHP refuses the folder: both directives commented out, CRLF kept,
        // other keys and an already-commented line untouched.
        let ini = "opcache.file_cache = \"C:\\d\\fc\"\r\nopcache.file_cache_fallback=1\r\n;opcache.file_cache=old\r\nopcache.cache_id=envkit-cgi-8.4.27\r\n";
        let out = clear(&clear(ini, "opcache.file_cache"), "opcache.file_cache_fallback");
        assert_eq!(out, "; opcache.file_cache = \"C:\\d\\fc\"\r\n; opcache.file_cache_fallback=1\r\n;opcache.file_cache=old\r\nopcache.cache_id=envkit-cgi-8.4.27\r\n");
        assert!(opcache_rejects("PHP Fatal error: Opcache.file_cache must be a full path of an accessible directory"));
        assert!(!opcache_rejects("PHP 8.4.27 (cgi-fcgi)"));
    }
}


/// First line of the php.ini EnvKit keeps in a PHP's install folder (#221).
pub const INSTALL_COPY_HEADER: &str = "; EnvKit copy of the php.ini this PHP runs with:";
const COPY_NOTE: &str = "; EnvKit rewrites this copy from it: edit that file (Services -> PHP -> Settings -> Open php.ini).";
/// The copy's own checksum: sha256 of the whole file with these 64 hex digits read as zeros. A
/// copy that no longer matches it was edited (by hand, or by classic EnvKit after a switch back).
const HASH_MARK: &[u8] = b"; envkit-copy-sha256: ";
const SET_ASIDE: &str = "php.ini.before-envkit-copy";

/// One sync at a time: two on the same first run each saw classic's php.ini and the second set
/// the first's fresh copy aside.
static COPY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Held around every read-modify-write of an effective php.ini that can meet a sync: the sync
/// writes the user's carried settings into it (see [`sync_install_copy`]), and an apply that read
/// the file before would write them away again.
pub fn lock() -> std::sync::MutexGuard<'static, ()> {
    COPY_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The install folder of an EnvKit-installed PHP (`<data>/services/php/<ver>`), from its binary
/// (`php-cgi.exe` at the root on Windows, `bin/` or `sbin/` elsewhere). None for a PHP EnvKit
/// didn't install (Linux's distro PHP), whose folder is never written to.
pub fn install_root(services: &Path, bin: &Path) -> Option<PathBuf> {
    let mut dir = bin.parent()?;
    while dir.file_name().is_some_and(|n| n == "bin" || n == "sbin") {
        dir = dir.parent()?;
    }
    (dir.starts_with(services) && dir != services).then(|| dir.to_path_buf())
}

fn sha_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[derive(Debug, PartialEq)]
enum Copy {
    /// EnvKit's copy, as EnvKit wrote it.
    Ours,
    /// EnvKit's header, but the file was changed since.
    Edited,
    /// Not EnvKit's (classic's php.ini, a user's).
    Foreign,
}

/// Works on bytes: a php.ini saved in GBK/ANSI is not UTF-8 and must still be told apart.
fn copy_state(bytes: &[u8]) -> Copy {
    if !bytes.starts_with(INSTALL_COPY_HEADER.as_bytes()) {
        return Copy::Foreign;
    }
    let Some(at) = find_bytes(bytes, HASH_MARK).map(|i| i + HASH_MARK.len()) else { return Copy::Edited };
    let Some(stored) = bytes.get(at..at + 64) else { return Copy::Edited };
    let mut zeroed = bytes.to_vec();
    zeroed[at..at + 64].fill(b'0');
    if stored == sha_hex(&zeroed).as_bytes() {
        Copy::Ours
    } else {
        Copy::Edited
    }
}

fn render_copy(effective: &Path, body: &[u8]) -> Vec<u8> {
    // A UTF-8 BOM at the start of the effective php.ini would land mid-file after the header,
    // where PHP's ini parser reads it as text.
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(body);
    let nl = if find_bytes(body, b"\r\n").is_some() || (body.is_empty() && cfg!(windows)) { "\r\n" } else { "\n" };
    let head = format!("{INSTALL_COPY_HEADER}{nl}; {}{nl}{COPY_NOTE}{nl}", effective.display());
    let mut out = head.into_bytes();
    out.extend_from_slice(HASH_MARK);
    let at = out.len();
    out.extend_from_slice(&[b'0'; 64]);
    // The body's own checksum after it: a hand-edited copy whose effective php.ini still has this
    // body holds nothing but the user's edits (`unchanged_since_copy`).
    out.extend_from_slice(format!(" {}{nl}{nl}", sha_hex(body)).as_bytes());
    out.extend_from_slice(body);
    let hash = sha_hex(&out);
    out[at..at + 64].copy_from_slice(hash.as_bytes());
    out
}

/// Moves `<root>/php.ini` to the first free `php.ini.before-envkit-copy[.N]`.
fn set_aside(root: &Path) -> Result<PathBuf, String> {
    let target = root.join("php.ini");
    let keep = (0..).map(|i| root.join(if i == 0 { SET_ASIDE.to_string() } else { format!("{SET_ASIDE}.{i}") })).find(|p| !p.exists()).unwrap_or_default();
    std::fs::rename(&target, &keep).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(keep)
}

/// Keeps `<install folder>/php.ini` the same as the php.ini EnvKit runs that PHP with (#221).
/// EnvKit 0.34 keeps it under `conf/`, but on Windows the install folder is where "Open folder"
/// leads, where classic EnvKit kept it, and the php.ini `php.exe` on PATH reads (next to itself,
/// or through classic's PHPRC launchers): an extension turned on in the app was off in both.
/// - A php.ini there that isn't EnvKit's unedited copy (classic's, a user's edit, any encoding)
///   is set aside as `php.ini.before-envkit-copy[.N]` first, never overwritten.
/// - One that can't be read may hold the user's edits: an error, and nothing is changed.
/// - No effective php.ini (yet): an unedited copy is removed rather than left naming a file
///   that isn't there; anything else is left alone.
///
/// Returns whether the install folder changed.
pub fn sync_install_copy(effective: &Path, root: &Path, ext_dir: Option<&Path>) -> Result<bool, String> {
    let _one = lock();
    if !root.is_dir() {
        return Ok(false);
    }
    let target = root.join("php.ini");
    let read = |p: &Path| crate::base::atomic::read_if_there(p).map_err(|e| format!("{}: {e}", p.display()));
    let current = read(&target)?;
    // The user's settings in a file about to be set aside go into the effective php.ini first
    // (0.34.0-beta.13 replaced classic's php.ini with a seed-based copy and dropped them).
    let mut carried = false;
    if effective.is_file() {
        heal_set_aside(effective, root, ext_dir)?;
        if let Some(cur) = current.as_deref() {
            let state = copy_state(cur);
            if state != Copy::Ours {
                // A copy edited by hand ("Open folder"): its edits are never lost to the set-aside file.
                let all_edits = state == Copy::Edited && unchanged_since_copy(cur, effective);
                carry_into_effective(effective, cur, &target, all_edits, ext_dir)?;
                carried = true;
            }
        }
    }
    let body = match read(effective)? {
        Some(b) => b,
        None => {
            if current.as_deref().is_some_and(|c| copy_state(c) == Copy::Ours) {
                std::fs::remove_file(&target).map_err(|e| format!("{}: {e}", target.display()))?;
                return Ok(true);
            }
            return Ok(false);
        }
    };
    let next = render_copy(effective, &body);
    if current.as_deref() == Some(&next[..]) {
        return Ok(false);
    }
    if current.as_deref().is_some_and(|c| copy_state(c) != Copy::Ours) {
        let kept = set_aside(root)?;
        // Its settings are in the effective php.ini now: the heal never imports it again.
        if carried {
            mark_imported(root, &kept)?;
        }
    }
    crate::base::atomic::write_atomic(&target, &next).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(true)
}

/// "Switch back to classic EnvKit": classic reads `<install folder>/php.ini` itself, so EnvKit's
/// copy goes. The php.ini set aside for it is put back; without one the copy stays (classic's
/// next apply makes it its own) minus the header telling to edit a file classic ignores. An
/// edited copy is set aside before classic's comes back. Returns whether anything changed.
pub fn restore_classic(root: &Path) -> Result<bool, String> {
    let _one = lock();
    let target = root.join("php.ini");
    let Some(cur) = crate::base::atomic::read_if_there(&target).map_err(|e| format!("{}: {e}", target.display()))? else { return Ok(false) };
    let state = copy_state(&cur);
    if state == Copy::Foreign {
        return Ok(false);
    }
    let kept = root.join(SET_ASIDE);
    if kept.is_file() {
        if state == Copy::Edited {
            set_aside(root)?;
        }
        std::fs::rename(&kept, &target).map_err(|e| format!("{}: {e}", kept.display()))?;
        return Ok(true);
    }
    // Drop the header lines: the title, the path, the note, the checksum, then one empty line.
    let mut rest = &cur[..];
    let mut dropped = 0;
    while dropped < 4 {
        let end = rest.iter().position(|b| *b == b'\n').map_or(rest.len(), |i| i + 1);
        let line = &rest[..end];
        let ours = line.starts_with(INSTALL_COPY_HEADER.as_bytes())
            || line.starts_with(COPY_NOTE.as_bytes())
            || line.starts_with(HASH_MARK)
            || (dropped == 1 && line.starts_with(b"; "));
        if !ours {
            break;
        }
        rest = &rest[end..];
        dropped += 1;
    }
    for blank in [&b"\r\n"[..], b"\n"] {
        if let Some(r) = rest.strip_prefix(blank) {
            rest = r;
            break;
        }
    }
    let rest = rest.to_vec();
    crate::base::atomic::write_atomic(&target, &rest).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(true)
}

/// `restore_classic` for every PHP version under `<services>/php`; the versions it changed.
pub fn restore_classic_all(services: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(services.join("php")) else { return vec![] };
    let mut out: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| match restore_classic(&e.path()) {
            Ok(true) => Some(e.file_name().to_string_lossy().into_owned()),
            Ok(false) => None,
            Err(err) => {
                tracing::warn!("php.ini back to classic: {err}");
                None
            }
        })
        .collect();
    out.sort();
    out
}

/// Written beside the set-aside php.ini once its settings are in the effective php.ini, so a
/// later turn-off by the user is never undone by importing it again.
pub const IMPORTED_MARKER: &str = "php.ini.before-envkit-copy.imported";

/// Never carried from another php.ini: what EnvKit writes itself (apply_php_ini_in, php_ca,
/// php_prepend, the Windows OPcache keys) and keys that name a folder of that other install.
const NOT_CARRIED: &[&str] = &[
    "extension", "zend_extension", "extension_dir", "error_log", "log_errors", "session.save_path", "sendmail_path",
    "auto_prepend_file", "auto_append_file", "opcache.file_cache", "opcache.file_cache_fallback", "opcache.cache_id",
    "curl.cainfo", "openssl.cafile", "openssl.capath", "include_path", "upload_tmp_dir", "sys_temp_dir", "user_dir", "doc_root",
];

/// What a merge took from another php.ini (for the log line).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Carried {
    pub extensions_on: Vec<String>,
    pub extensions_off: Vec<String>,
    pub keys: Vec<String>,
}

impl Carried {
    pub fn is_empty(&self) -> bool {
        self.extensions_on.is_empty() && self.extensions_off.is_empty() && self.keys.is_empty()
    }
}

/// A value without its trailing `; comment`; a quoted value is kept with its quotes.
fn clean_value(v: &str) -> String {
    let v = v.trim_matches([' ', '\t', '\r']);
    if let Some(rest) = v.strip_prefix('"') {
        return match rest.find('"') {
            Some(end) => format!("\"{}\"", &rest[..end]),
            None => v.to_string(),
        };
    }
    v.split(';').next().unwrap_or("").trim_matches([' ', '\t']).to_string()
}

fn unquoted(v: &str) -> &str {
    v.trim_matches('"')
}

/// A drive path (`C:\x`, `"D:/x"`, inside `.;C:\php\pear` too), a rooted or relative path: it
/// points into the other install's folders, never carried.
fn looks_like_path(v: &str) -> bool {
    let v = unquoted(v);
    let b = v.as_bytes();
    let drive = (0..b.len().saturating_sub(2))
        .any(|i| b[i].is_ascii_alphabetic() && b[i + 1] == b':' && matches!(b[i + 2], b'\\' | b'/') && (i == 0 || !b[i - 1].is_ascii_alphanumeric()));
    drive || v.starts_with(['/', '\\']) || v.starts_with("./") || v.starts_with(".\\") || v.starts_with("../") || v.starts_with("..\\")
}

/// The active `key = value` settings of a php.ini in file order (the last line of a key wins,
/// keys matched case-insensitively), extension lines and `[PATH=]`/`[HOST=]` sections left out,
/// and so are the mail lines EnvKit wrote (php_mail).
fn settings_of(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut scoped = false;
    for line in text.lines() {
        let t = line.trim_matches([' ', '\t', '\r', '\u{feff}']);
        if t.starts_with('[') {
            let up = t.to_ascii_uppercase();
            scoped = up.starts_with("[PATH=") || up.starts_with("[HOST=");
            continue;
        }
        let Some((k, v)) = active_pair(t).filter(|(_, v)| !scoped && !crate::services::php_mail::is_ours(v)) else { continue };
        if k.eq_ignore_ascii_case("extension") || k.eq_ignore_ascii_case("zend_extension") {
            continue;
        }
        let v = clean_value(v);
        match out.iter_mut().find(|(o, _)| o.eq_ignore_ascii_case(k)) {
            Some(e) => e.1 = v,
            None => out.push((k.to_string(), v)),
        }
    }
    out
}

/// Every extension an active line loads (`extension=pgsql`, `extension=php_pgsql.dll`,
/// `extension="C:\php\ext\php_pgsql.dll"`, `zend_extension=xdebug`), anywhere in the file.
fn active_extensions(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let t = line.trim_matches([' ', '\t', '\r', '\u{feff}']);
        let Some((k, v)) = active_pair(t) else { continue };
        if !(k.eq_ignore_ascii_case("extension") || k.eq_ignore_ascii_case("zend_extension")) {
            continue;
        }
        let name = ext_name(unquoted(&clean_value(v))).to_ascii_lowercase();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// [`active_extensions`] outside EnvKit's managed block: the lines the user added themselves.
/// The block of an older copy (or of a copy whose header was removed) is EnvKit's state at the
/// time, not the user's intent, so it must not undo a turn-off made in the app since.
fn active_extensions_outside_block(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let pos = |m: &str| lines.iter().position(|l| l.trim_end_matches('\r') == m);
    match (pos(EXT_BEGIN), pos(EXT_END)) {
        (Some(b), Some(e)) if b < e => active_extensions(&lines[..b].iter().chain(lines[e + 1..].iter()).copied().collect::<Vec<_>>().join("\n")),
        _ => active_extensions(text),
    }
}

/// On in a fresh block ([`extension_plan`]'s default for an extension the block doesn't name yet).
fn default_on(name: &str) -> bool {
    !cfg!(target_os = "macos") && EXTENSION_ORDER.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Takes the user's settings from `other` (classic's php.ini, a hand-edited copy) into `conf`,
/// the php.ini EnvKit runs PHP with. Only `conf` changes, through the same helpers every apply
/// uses (`write_values`, `set_extension_states`): no second php.ini writer.
/// - An extension `other` loads that `ext_dir` has is turned on in the managed block (unless the
///   user loads it themselves outside the block). Without `all_edits`, only lines outside
///   `other`'s own managed block count (classic's php.ini has none, so all of its lines do), and an
///   extension on by default that `conf`'s block has off (the user turned it off here) stays off.
/// - A value is taken when `conf` lacks the key or still has the seed's value for it, so a value
///   the user changed in this app is never overwritten. With `all_edits` (a hand-edited copy
///   whose effective php.ini hasn't changed since it was written, so every difference is the
///   user's edit) any differing value is taken, and an extension commented out in the copy's
///   block is turned off.
/// - Never: EnvKit's own keys and path values ([`NOT_CARRIED`], [`looks_like_path`]).
pub fn merge_user_settings(conf: &str, other: &str, ext_dir: Option<&Path>, all_edits: bool) -> (String, Carried) {
    let mut carried = Carried::default();
    let seed = settings_of(&seed());
    let have = settings_of(conf);
    let mut patch: Vec<(String, String)> = vec![];
    for (k, v) in settings_of(other) {
        let lower = k.to_ascii_lowercase();
        if v.is_empty() || NOT_CARRIED.contains(&lower.as_str()) || looks_like_path(&v) || v.contains('\u{fffd}') {
            continue;
        }
        let take = match have.iter().find(|(h, _)| h.eq_ignore_ascii_case(&k)) {
            None => true,
            Some((_, cur)) if unquoted(cur).eq_ignore_ascii_case(unquoted(&v)) => false,
            Some((_, cur)) => all_edits || seed.iter().any(|(s, sv)| s.eq_ignore_ascii_case(&k) && unquoted(sv).eq_ignore_ascii_case(unquoted(cur))),
        };
        if take {
            carried.keys.push(k.clone());
            patch.push((k, v));
        }
    }
    let mut next = if patch.is_empty() { conf.to_string() } else { write_values(conf, &patch) };
    if let Some(dir) = ext_dir {
        let mut plan = extension_plan(&next, dir);
        let outside = user_loaded(&next);
        // Without `all_edits` the effective php.ini changed since: its block holds the app's
        // current choices, so only the user's own lines outside the other file's block count.
        let loads = if all_edits { active_extensions(other) } else { active_extensions_outside_block(other) };
        let mut changed = false;
        for name in &loads {
            if outside.iter().any(|o| o.eq_ignore_ascii_case(name)) {
                continue;
            }
            // An extension that is on by default and off in `conf`'s block was turned off in the
            // app: the older file (classic's php.ini, an earlier copy) never turns it back on.
            // One off by default can't be told apart from untouched, so classic's choice counts.
            if !all_edits && default_on(name) && block_states(&next).iter().any(|(n, on)| n.eq_ignore_ascii_case(name) && !*on) {
                continue;
            }
            if let Some(e) = plan.iter_mut().find(|e| e.name.eq_ignore_ascii_case(name) && !e.on) {
                e.on = true;
                changed = true;
                carried.extensions_on.push(e.name.clone());
            }
        }
        if all_edits {
            for (name, on) in block_states(other) {
                if on || loads.contains(&name.to_ascii_lowercase()) {
                    continue;
                }
                if let Some(e) = plan.iter_mut().find(|e| e.name.eq_ignore_ascii_case(&name) && e.on) {
                    e.on = false;
                    changed = true;
                    carried.extensions_off.push(e.name.clone());
                }
            }
        }
        if changed {
            next = set_extension_states(&next, &plan);
        }
    }
    (next, carried)
}

/// Whether the effective php.ini is still the body this hand-edited copy was written from (the
/// body checksum in its header): then every difference in the copy is the user's own edit.
/// Copies from before the checksum say no.
fn unchanged_since_copy(copy: &[u8], effective: &Path) -> bool {
    let Some(at) = find_bytes(copy, HASH_MARK).map(|i| i + HASH_MARK.len() + 64) else { return false };
    let Some(stored) = copy.get(at..at + 65).and_then(|s| s.strip_prefix(b" ")) else { return false };
    let Ok(Some(body)) = crate::base::atomic::read_if_there(effective) else { return false };
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&body);
    stored == sha_hex(body).as_bytes()
}

/// [`merge_user_settings`] from `other` (the bytes of `from`) into the effective php.ini,
/// written atomically, with one log line saying what was carried. Bytes that aren't UTF-8 (a
/// user's ANSI save) stay as they are in both. An error when the effective php.ini can't be
/// edited (UTF-16, held by another program): nothing is carried, and a later sync does it.
fn carry_into_effective(effective: &Path, other: &[u8], from: &Path, all_edits: bool, ext_dir: Option<&Path>) -> Result<(), String> {
    let conf = crate::base::atomic::read_to_edit(effective).map_err(|e| format!("{}: {e}", effective.display()))?;
    let other = crate::base::atomic::editable(other.to_vec()).unwrap_or_else(|_| String::from_utf8_lossy(other).into_owned());
    let (next, carried) = merge_user_settings(&conf, &other, ext_dir, all_edits);
    if next != conf {
        crate::base::atomic::write_edited(effective, &next).map_err(|e| format!("{}: {e}", effective.display()))?;
    }
    if !carried.is_empty() {
        tracing::info!(
            "php.ini: carried settings from {} into {}: extensions on [{}], extensions off [{}], keys [{}]",
            from.display(),
            effective.display(),
            carried.extensions_on.join(", "),
            carried.extensions_off.join(", "),
            carried.keys.join(", ")
        );
    }
    Ok(())
}

fn mark_imported(root: &Path, file: &Path) -> Result<(), String> {
    use std::io::Write;
    let marker = root.join(IMPORTED_MARKER);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&marker).map_err(|e| format!("{}: {e}", marker.display()))?;
    writeln!(f, "{name}").map_err(|e| format!("{}: {e}", marker.display()))
}

/// The heal for 0.34.0-beta.13/14, which set classic's (or the user's) php.ini aside without
/// carrying its settings: once per install folder, the newest set-aside file that is NOT an
/// EnvKit copy is merged into the effective php.ini, then the marker is written.
///
/// Which file: `php.ini.before-envkit-copy` is the first file ever set aside (classic's php.ini,
/// or the user's own); a higher `.N` is either a hand-edited EnvKit copy (it has our header) or
/// classic's php.ini written again after a switch back to classic and a return. The newest
/// non-copy is the last php.ini the user ran PHP with outside this app, so that one is imported.
/// An edited copy is skipped: it also holds every extension EnvKit had on at the time, and
/// importing those would undo a later turn-off in the app.
fn heal_set_aside(effective: &Path, root: &Path, ext_dir: Option<&Path>) -> Result<(), String> {
    if root.join(IMPORTED_MARKER).exists() {
        return Ok(());
    }
    let kept: Vec<PathBuf> =
        (0..).map(|i| root.join(if i == 0 { SET_ASIDE.to_string() } else { format!("{SET_ASIDE}.{i}") })).take_while(|p| p.is_file()).collect();
    for path in kept.into_iter().rev() {
        // One that can't be read now may be the one to import: a later sync looks again.
        let Ok(Some(bytes)) = crate::base::atomic::read_if_there(&path) else { return Ok(()) };
        if copy_state(&bytes) == Copy::Foreign {
            carry_into_effective(effective, &bytes, &path, false, ext_dir)?;
            return mark_imported(root, &path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod install_copy_tests {
    use super::*;

    fn setup(classic: &[u8]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let (conf, root) = (d.path().join("conf/php"), d.path().join("services/php/8.4.1"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("php.ini"), classic).unwrap();
        (d, conf.join("php.ini"), root)
    }

    fn read(p: &Path) -> Vec<u8> {
        std::fs::read(p).unwrap()
    }

    #[test]
    fn install_root_is_only_an_envkit_install_folder() {
        let s = Path::new("/d/services");
        assert_eq!(install_root(s, Path::new("/d/services/php/8.4.1/php-cgi.exe")).as_deref(), Some(Path::new("/d/services/php/8.4.1")));
        assert_eq!(install_root(s, Path::new("/d/services/php/8.4.1/sbin/php-fpm")).as_deref(), Some(Path::new("/d/services/php/8.4.1")));
        assert_eq!(install_root(s, Path::new("/usr/sbin/php-fpm8.4")), None, "a distro PHP is never written to");
    }

    #[test]
    fn install_copy_follows_the_effective_ini_and_keeps_classics_once() {
        let (_d, ini, root) = setup(b";extension=gd\r\n");
        std::fs::write(&ini, format!("memory_limit = 512M\r\n{EXT_BEGIN}\r\nextension=gd\r\n{EXT_END}\r\n")).unwrap();
        assert!(sync_install_copy(&ini, &root, None).unwrap());
        let copy = String::from_utf8(read(&root.join("php.ini"))).unwrap();
        assert!(copy.starts_with(INSTALL_COPY_HEADER) && copy.contains("\r\nextension=gd\r\n") && copy.contains(&ini.display().to_string()), "{copy}");
        assert_eq!(copy_state(copy.as_bytes()), Copy::Ours);
        assert_eq!(read(&root.join(SET_ASIDE)), b";extension=gd\r\n");
        assert!(!sync_install_copy(&ini, &root, None).unwrap(), "unchanged: not rewritten");

        std::fs::write(&ini, "extension=intl\n").unwrap();
        assert!(sync_install_copy(&ini, &root, None).unwrap());
        assert!(read(&root.join("php.ini")).ends_with(b"\nextension=intl\n"));

        // A BOM at the start of the effective php.ini never lands mid-file in the copy.
        std::fs::write(&ini, b"\xEF\xBB\xBFextension=zip\n").unwrap();
        assert!(sync_install_copy(&ini, &root, None).unwrap());
        let copy = read(&root.join("php.ini"));
        assert!(copy.ends_with(b"\n\nextension=zip\n") && find_bytes(&copy, b"\xEF\xBB\xBF").is_none(), "{copy:?}");
        assert_eq!(copy_state(&copy), Copy::Ours);
        assert!(!root.join(format!("{SET_ASIDE}.1")).exists(), "our own unedited copy is never set aside");
    }

    /// Review 1: a GBK/ANSI php.ini isn't UTF-8; it was overwritten without a backup.
    #[test]
    fn a_non_utf8_php_ini_is_kept_and_a_non_utf8_effective_one_is_copied() {
        let gbk: &[u8] = b"; \xd6\xd0\xce\xc4\r\nextension=gd\r\n";
        let (_d, ini, root) = setup(gbk);
        std::fs::write(&ini, b"; \xc4\xe3\xba\xc3\r\nextension=intl\r\n").unwrap();
        assert!(sync_install_copy(&ini, &root, None).unwrap());
        assert_eq!(read(&root.join(SET_ASIDE)), gbk);
        let copy = read(&root.join("php.ini"));
        assert!(copy.ends_with(b"; \xc4\xe3\xba\xc3\r\nextension=intl\r\n") && copy_state(&copy) == Copy::Ours);
    }

    /// Review 2: a copy edited in place (classic after a switch back, or by hand) keeps our
    /// header line but is not ours any more.
    #[test]
    fn an_edited_copy_is_set_aside_before_it_is_rewritten() {
        let (_d, ini, root) = setup(b"classic\n");
        std::fs::write(&ini, "extension=gd\n").unwrap();
        sync_install_copy(&ini, &root, None).unwrap();
        let mut edited = read(&root.join("php.ini"));
        edited.extend_from_slice(b"memory_limit = 2G\n");
        std::fs::write(root.join("php.ini"), &edited).unwrap();
        assert_eq!(copy_state(&edited), Copy::Edited);
        assert!(sync_install_copy(&ini, &root, None).unwrap());
        assert_eq!(read(&root.join(format!("{SET_ASIDE}.1"))), edited);
        assert_eq!(read(&root.join(SET_ASIDE)), b"classic\n");
    }

    /// Review 3: switching back to classic puts classic's php.ini back, or strips our header.
    #[test]
    fn switching_back_to_classic_restores_its_php_ini() {
        let (_d, ini, root) = setup(b"classic\r\n");
        std::fs::write(&ini, "extension=gd\r\n").unwrap();
        sync_install_copy(&ini, &root, None).unwrap();
        assert!(restore_classic(&root).unwrap());
        assert_eq!(read(&root.join("php.ini")), b"classic\r\n");
        assert!(!root.join(SET_ASIDE).exists());
        assert!(!restore_classic(&root).unwrap(), "classic's own file is left alone");

        // No classic file to put back (a fresh 0.34 install): the copy stays, without our header.
        std::fs::remove_file(root.join("php.ini")).unwrap();
        sync_install_copy(&ini, &root, None).unwrap();
        assert!(restore_classic(&root).unwrap());
        assert_eq!(read(&root.join("php.ini")), b"extension=gd\r\n");
    }

    /// Review 4: no effective php.ini (the old default after php.setDefault, before its
    /// conf/php-<ver>/php.ini exists): the copy must not keep naming conf/php/php.ini.
    #[test]
    fn a_copy_without_an_effective_php_ini_is_removed_unless_edited() {
        let (_d, ini, root) = setup(b"classic\n");
        std::fs::write(&ini, "extension=gd\n").unwrap();
        sync_install_copy(&ini, &root, None).unwrap();
        let other = ini.parent().unwrap().parent().unwrap().join("php-8.4.1/php.ini");
        assert!(sync_install_copy(&other, &root, None).unwrap());
        assert!(!root.join("php.ini").exists());
        // An edited copy is the user's: left alone.
        sync_install_copy(&ini, &root, None).unwrap();
        let mut edited = read(&root.join("php.ini"));
        edited.extend_from_slice(b"x=1\n");
        std::fs::write(root.join("php.ini"), &edited).unwrap();
        assert!(!sync_install_copy(&other, &root, None).unwrap());
        assert_eq!(read(&root.join("php.ini")), edited);
    }

    /// Review 5: concurrent syncs on a first run set aside only classic's php.ini.
    #[test]
    fn concurrent_syncs_set_aside_only_classics() {
        for _ in 0..30 {
            let (_d, ini, root) = setup(b"classic\n");
            std::fs::write(&ini, "extension=gd\n").unwrap();
            let gate = std::sync::Arc::new(std::sync::Barrier::new(8));
            let hs: Vec<_> = (0..8)
                .map(|_| {
                    let (ini, root, gate) = (ini.clone(), root.clone(), gate.clone());
                    std::thread::spawn(move || {
                        gate.wait();
                        sync_install_copy(&ini, &root, None)
                    })
                })
                .collect();
            for h in hs {
                h.join().unwrap().unwrap();
            }
            assert_eq!(read(&root.join(SET_ASIDE)), b"classic\n");
            assert!(!root.join(format!("{SET_ASIDE}.1")).exists(), "our own fresh copy was set aside");
        }
    }
}

/// 0.34.0-beta.13/14 set a user's php.ini aside and ran PHP on the seed: pdo_pgsql/pgsql off,
/// memory_limit 256M ("could not find driver").
#[cfg(test)]
mod carry_tests {
    use super::*;

    fn ext_dir(names: &[&str]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for n in names {
            std::fs::write(d.path().join(ext_file(n)), b"").unwrap();
        }
        d
    }

    fn seeded(ext: &Path) -> String {
        set_extension_states(&seed(), &extension_plan(&seed(), ext))
    }

    fn on(text: &str, name: &str) -> Option<bool> {
        block_states(text).into_iter().find(|(n, _)| n == name).map(|(_, on)| on)
    }

    const CLASSIC: &str = "[PHP]\r\nmemory_limit=1024M ; big apps\r\nupload_max_filesize = \"128M\"\r\nmax_input_vars = 5000\r\n\
        display_errors = Off\r\nerror_log = \"C:\\old\\php_errors.log\"\r\nextension_dir = \"ext\"\r\ncurl.cainfo = \"C:\\x\\cacert.pem\"\r\n\
        session.save_path = C:\\tmp\r\nopcache.cache_id = classic\r\nxdebug.output_dir = \"D:/xd\"\r\ninclude_path = \".;C:\\php\\pear\"\r\n\
        ;extension=mbstring\r\n; post_max_size = 1G\r\nextension=php_pgsql.dll\r\nextension=\"pdo_pgsql\"\r\nextension=C:\\php\\ext\\php_intl.dll\r\n\
        ; zend_extension=xdebug\r\nextension=imagick\r\n[PATH=C:\\site]\r\nmax_execution_time = 999\r\n";

    #[test]
    fn classic_extensions_and_values_are_carried_but_never_envkits_keys() {
        let ext = ext_dir(&["pdo", "mbstring", "intl", "pgsql", "pdo_pgsql", "xdebug"]);
        // The user already changed upload_max_filesize in this app: kept.
        let conf = write_values(&seeded(ext.path()), &[("upload_max_filesize".into(), "32M".into())]);
        let (next, c) = merge_user_settings(&conf, CLASSIC, Some(ext.path()), false);
        assert_eq!(get(&next, "memory_limit").as_deref(), Some("1024M"));
        assert_eq!(get(&next, "upload_max_filesize").as_deref(), Some("32M"), "a value changed in the app is never overwritten");
        assert_eq!(get(&next, "max_input_vars").as_deref(), Some("5000"));
        assert_eq!(get(&next, "display_errors").as_deref(), Some("Off"));
        for k in ["error_log", "extension_dir", "curl.cainfo", "session.save_path", "opcache.cache_id", "xdebug.output_dir", "include_path", "max_execution_time"] {
            assert_eq!(get(&next, k), None, "{k} must not be carried");
        }
        assert_eq!(get(&next, "post_max_size").as_deref(), Some("64M"), "a commented line sets nothing");
        assert_eq!((on(&next, "pgsql"), on(&next, "pdo_pgsql"), on(&next, "intl")), (Some(true), Some(true), Some(true)));
        assert_eq!(on(&next, "xdebug"), Some(false), "a commented line loads nothing");
        assert!(!next.contains("imagick"), "an extension this PHP doesn't have is not added");
        assert_eq!(c.keys, ["memory_limit", "max_input_vars", "display_errors"]);
        assert_eq!(c.extensions_on.len(), if cfg!(target_os = "macos") { 3 } else { 2 }, "{c:?}");
        assert!(c.extensions_on.contains(&"pgsql".to_string()) && c.extensions_on.contains(&"pdo_pgsql".to_string()));
        // Idempotent: a second merge changes nothing.
        let (again, c2) = merge_user_settings(&next, CLASSIC, Some(ext.path()), false);
        assert_eq!((again, c2.is_empty()), (next.clone(), true));
        // The user's file is CRLF, the effective one keeps its own LF.
        assert!(!next.contains('\r'));
    }

    /// A user who turned intl off in the new app before the update that carries classic's
    /// php.ini (still in the install folder, never synced by a build before #221): classic's
    /// `extension=intl` is older than that choice and never turns it back on. pgsql, off by
    /// default and untouched in the app, still comes from classic.
    #[test]
    fn an_extension_turned_off_in_the_app_is_not_turned_back_on_by_classics_php_ini() {
        if cfg!(target_os = "macos") {
            return; // no extension is on by default there
        }
        let ext = ext_dir(&["intl", "mbstring", "pgsql"]);
        let mut plan = extension_plan(&seed(), ext.path());
        plan.iter_mut().filter(|e| e.name == "intl").for_each(|e| e.on = false);
        let conf = set_extension_states(&seed(), &plan);
        let classic = "[PHP]\r\nextension=intl\r\nextension=mbstring\r\nextension=pgsql\r\n";
        let (next, c) = merge_user_settings(&conf, classic, Some(ext.path()), false);
        assert_eq!((on(&next, "intl"), on(&next, "mbstring"), on(&next, "pgsql")), (Some(false), Some(true), Some(true)), "{next}");
        assert_eq!(c.extensions_on, ["pgsql"]);
        // A hand-edited copy that holds nothing but the user's edits (all_edits) still turns it on.
        let (next, _) = merge_user_settings(&conf, classic, Some(ext.path()), true);
        assert_eq!(on(&next, "intl"), Some(true));
    }

    #[test]
    fn crlf_effective_ini_stays_crlf_and_loaded_outside_the_block_is_not_doubled() {
        let ext = ext_dir(&["pgsql", "pdo_pgsql"]);
        let conf = seeded(ext.path()).replace('\n', "\r\n") + "extension=pgsql\r\n";
        let (next, c) = merge_user_settings(&conf, "extension=pgsql\nextension=pdo_pgsql\nmemory_limit = 1G\n", Some(ext.path()), false);
        assert!(next.contains("memory_limit = 1G\r\n") && !next.replace("\r\n", "").contains('\n'), "{next:?}");
        assert_eq!(c.extensions_on, ["pdo_pgsql"]);
        assert_eq!(next.matches("extension = pgsql").count() + next.matches("extension=pgsql").count(), 1, "{next}");
    }

    #[test]
    fn a_hand_edit_wins_only_while_the_effective_ini_is_unchanged() {
        let ext = ext_dir(&["pgsql", "gd"]);
        let plan = [Ext { name: "gd".into(), zend: false, on: true }, Ext { name: "pgsql".into(), zend: false, on: false }];
        let conf = set_extension_states(&write_values(&seed(), &[("memory_limit".into(), "512M".into())]), &plan);
        let mut copy = conf.replace("extension = gd", ";extension = gd");
        copy.push_str("memory_limit = 2G\nextension=pgsql\n");
        let (next, c) = merge_user_settings(&conf, &copy, Some(ext.path()), true);
        assert_eq!(get(&next, "memory_limit").as_deref(), Some("2G"));
        assert_eq!((on(&next, "pgsql"), on(&next, "gd")), (Some(true), Some(false)));
        assert_eq!((c.extensions_on, c.extensions_off), (vec!["pgsql".to_string()], vec!["gd".to_string()]));
        // The effective php.ini changed since (a setting in the app): only the seed rule.
        let (next, c) = merge_user_settings(&conf, &copy, Some(ext.path()), false);
        assert_eq!(get(&next, "memory_limit").as_deref(), Some("512M"));
        assert_eq!((on(&next, "pgsql"), on(&next, "gd")), (Some(true), Some(true)));
        assert!(c.extensions_off.is_empty());
    }

    /// An older copy's managed block is EnvKit's state then, not the user's
    /// intent: an extension turned off in the app since must stay off. Lines the user added
    /// outside the block still count. Same for a copy whose header was removed (Foreign).
    #[test]
    fn an_older_copys_managed_block_never_turns_an_extension_back_on() {
        let ext = ext_dir(&["pgsql", "gd", "intl"]);
        let then = [Ext { name: "gd".into(), zend: false, on: true }, Ext { name: "intl".into(), zend: false, on: false }, Ext { name: "pgsql".into(), zend: false, on: false }];
        let mut copy = set_extension_states(&seed(), &then);
        copy.push_str("extension=pgsql\n");
        let now = [Ext { name: "gd".into(), zend: false, on: false }, Ext { name: "intl".into(), zend: false, on: false }, Ext { name: "pgsql".into(), zend: false, on: false }];
        let conf = set_extension_states(&seed(), &now);
        for other in [format!("{INSTALL_COPY_HEADER}\n{copy}"), copy.clone()] {
            let (next, c) = merge_user_settings(&conf, &other, Some(ext.path()), false);
            assert_eq!((on(&next, "gd"), on(&next, "pgsql")), (Some(false), Some(true)), "{next}");
            assert_eq!(c.extensions_on, ["pgsql"]);
        }
        // A hand edit carried with every edit (effective unchanged since) still reads the block.
        let (next, _) = merge_user_settings(&conf, &copy, Some(ext.path()), true);
        assert_eq!(on(&next, "gd"), Some(true));
    }

    /// A php.ini with a Latin-1 byte takes the user's settings like any other, and keeps its bytes.
    #[test]
    fn settings_are_carried_into_a_php_ini_that_is_not_utf8() {
        let (_d, ini, root, ext) = setup(None);
        let latin1 = [&b"; caf\xe9\n"[..], text(&ini).as_bytes()].concat();
        std::fs::write(&ini, &latin1).unwrap();
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        // The user edits the copy in the install folder ("Open folder"), with a Latin-1 value too.
        let mut copy = std::fs::read(root.join("php.ini")).unwrap();
        copy.extend_from_slice(b"memory_limit = 2G\nextension=pgsql\nmy.label = \"\xe9t\xe9\"\n");
        std::fs::write(root.join("php.ini"), &copy).unwrap();
        assert!(sync_install_copy(&ini, &root, Some(ext.path())).unwrap());
        let now = std::fs::read(&ini).unwrap();
        assert!(now.starts_with(b"; caf\xe9\n"), "its own bytes stay");
        assert!(find_bytes(&now, b"my.label = \"\xe9t\xe9\"").is_some(), "{}", String::from_utf8_lossy(&now));
        let eff = String::from_utf8_lossy(&now);
        assert_eq!((get(&eff, "memory_limit").as_deref(), on(&eff, "pgsql")), (Some("2G"), Some(true)));
        assert_eq!(std::fs::read(root.join(SET_ASIDE)).unwrap(), copy);

        // The same for classic's php.ini, and for one an earlier build set aside.
        for aside in [false, true] {
            let classic: &[u8] = b"extension=pgsql\n";
            let (_d, ini, root, ext) = setup((!aside).then_some(classic));
            std::fs::write(&ini, [&b"; caf\xe9\n"[..], text(&ini).as_bytes()].concat()).unwrap();
            if aside {
                std::fs::write(root.join(SET_ASIDE), classic).unwrap();
            }
            sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
            assert_eq!(on(&String::from_utf8_lossy(&std::fs::read(&ini).unwrap()), "pgsql"), Some(true));
            assert!(root.join(IMPORTED_MARKER).exists());
        }
    }

    /// A carry that couldn't be done (a UTF-16 effective php.ini) must not write
    /// the marker or move the user's file, or the settings are lost. It is done later.
    #[test]
    fn a_carry_that_cannot_be_done_changes_nothing_and_is_retried() {
        let classic: &[u8] = b"memory_limit = 1024M\nextension=pgsql\n";
        let utf16: &[u8] = &[0xFF, 0xFE, b'a', 0, b'=', 0, b'1', 0];
        for aside in [false, true] {
            let (_d, ini, root, ext) = setup((!aside).then_some(classic));
            if aside {
                std::fs::write(root.join(SET_ASIDE), classic).unwrap();
            }
            let good = text(&ini);
            std::fs::write(&ini, utf16).unwrap();
            let e = sync_install_copy(&ini, &root, Some(ext.path())).unwrap_err();
            assert!(e.starts_with(&ini.display().to_string()) && e.contains("UTF-16"), "{e}");
            assert!(!root.join(IMPORTED_MARKER).exists());
            assert_eq!(std::fs::read(root.join(if aside { SET_ASIDE } else { "php.ini" })).unwrap(), classic);
            std::fs::write(&ini, &good).unwrap();
            sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
            let eff = text(&ini);
            assert_eq!((get(&eff, "memory_limit").as_deref(), on(&eff, "pgsql")), (Some("1024M"), Some(true)));
            assert!(root.join(IMPORTED_MARKER).exists());
        }
    }

    /// The user's edit of the copy while another program holds that file: for a moment, and for
    /// good (EnvKit can still rename over it, which is how the edit was lost).
    #[cfg(windows)]
    #[test]
    fn an_edited_copy_that_cannot_be_read_is_never_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_DELETE: u32 = 4;
        let (_d, ini, root, ext) = setup(None);
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        let file = root.join("php.ini");
        let edited = text(&file) + "memory_limit = 2G\n";
        std::fs::write(&file, &edited).unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(SHARE_DELETE).open(&file).unwrap();
        let e = sync_install_copy(&ini, &root, Some(ext.path())).unwrap_err();
        assert!(e.starts_with(&file.display().to_string()), "{e}");
        drop(held);
        assert_eq!(text(&file), edited);

        let held = crate::base::atomic::test_files::hold_for_a_moment(&file);
        assert!(sync_install_copy(&ini, &root, Some(ext.path())).unwrap());
        held.join().unwrap();
        assert_eq!(text(&root.join(SET_ASIDE)), edited, "kept");
        assert_eq!(get(&text(&ini), "memory_limit").as_deref(), Some("2G"), "and in use");
    }

    /// The newest php.ini set aside can't be read: an older one is not imported in its place.
    #[test]
    fn an_older_set_aside_php_ini_does_not_stand_in_for_one_that_cannot_be_read() {
        let (_d, ini, root, ext) = setup(None);
        std::fs::write(root.join(SET_ASIDE), "memory_limit = 512M\n").unwrap();
        let newest = root.join(format!("{SET_ASIDE}.1"));
        std::fs::write(&newest, "memory_limit = 1024M\n").unwrap();
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().read(true).share_mode(0).open(&newest).unwrap()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&newest, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read(&newest).is_ok() {
                return; // root reads everything
            }
        }
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        assert!(!root.join(IMPORTED_MARKER).exists());
        #[cfg(windows)]
        drop(held);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&newest, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        assert_eq!(get(&text(&ini), "memory_limit").as_deref(), Some("1024M"));
    }

    fn setup(install_ini: Option<&[u8]>) -> (tempfile::TempDir, PathBuf, PathBuf, tempfile::TempDir) {
        let d = tempfile::tempdir().unwrap();
        let (conf, root) = (d.path().join("conf/php"), d.path().join("services/php/8.5.12"));
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let ext = ext_dir(&["pdo", "pgsql", "pdo_pgsql"]);
        std::fs::write(conf.join("php.ini"), seeded(ext.path())).unwrap();
        if let Some(b) = install_ini {
            std::fs::write(root.join("php.ini"), b).unwrap();
        }
        (d, conf.join("php.ini"), root, ext)
    }

    fn text(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn classics_php_ini_is_merged_before_it_is_set_aside() {
        let (_d, ini, root, ext) = setup(Some(b"extension=pdo_pgsql\r\nextension=pgsql\r\nmemory_limit=1024M\r\n"));
        assert!(sync_install_copy(&ini, &root, Some(ext.path())).unwrap());
        let eff = text(&ini);
        assert_eq!((get(&eff, "memory_limit").as_deref(), on(&eff, "pgsql"), on(&eff, "pdo_pgsql")), (Some("1024M"), Some(true), Some(true)));
        assert!(root.join(SET_ASIDE).is_file() && text(&root.join(IMPORTED_MARKER)).contains(SET_ASIDE));
        assert!(text(&root.join("php.ini")).contains("memory_limit = 1024M"), "the copy shows the merged php.ini");
        // The user turns pgsql off in the app afterwards: no sync brings it back.
        std::fs::write(&ini, eff.replace("extension = pgsql", ";extension = pgsql")).unwrap();
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        assert_eq!(on(&text(&ini), "pgsql"), Some(false));
    }

    #[test]
    fn the_heal_imports_the_newest_set_aside_php_ini_once() {
        // A beta.13/14 machine: our copy in place, classic's php.ini set aside, and a later
        // hand-edited copy set aside as .2 (skipped: it is one of ours).
        let (_d, ini, root, ext) = setup(None);
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        std::fs::write(root.join(SET_ASIDE), "memory_limit = 512M\nextension=pgsql\n").unwrap();
        std::fs::write(root.join(format!("{SET_ASIDE}.1")), "memory_limit = 1024M\r\nextension=php_pdo_pgsql.dll\r\n").unwrap();
        std::fs::write(root.join(format!("{SET_ASIDE}.2")), format!("{INSTALL_COPY_HEADER}\nmemory_limit = 4G\n")).unwrap();
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        let eff = text(&ini);
        assert_eq!((get(&eff, "memory_limit").as_deref(), on(&eff, "pdo_pgsql"), on(&eff, "pgsql")), (Some("1024M"), Some(true), Some(false)));
        assert_eq!(text(&root.join(IMPORTED_MARKER)), format!("{SET_ASIDE}.1\n"));
        // Once: the user's later turn-off and value stay.
        let changed = write_values(&eff.replace("extension = pdo_pgsql", ";extension = pdo_pgsql"), &[("memory_limit".into(), "256M".into())]);
        std::fs::write(&ini, &changed).unwrap();
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        assert_eq!(text(&ini), changed);
    }

    #[test]
    fn a_hand_edited_copy_is_merged_before_it_is_set_aside() {
        let (_d, ini, root, ext) = setup(None);
        std::fs::write(&ini, write_values(&text(&ini), &[("memory_limit".into(), "512M".into())])).unwrap();
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        let mut copy = text(&root.join("php.ini"));
        copy.push_str("memory_limit = 2G\nextension=pgsql\n");
        std::fs::write(root.join("php.ini"), &copy).unwrap();
        assert!(sync_install_copy(&ini, &root, Some(ext.path())).unwrap());
        let eff = text(&ini);
        assert_eq!((get(&eff, "memory_limit").as_deref(), on(&eff, "pgsql")), (Some("2G"), Some(true)));
        assert_eq!(text(&root.join(SET_ASIDE)), copy);
        // A copy from beta.13/14 (no body checksum) or an effective php.ini changed since: a value
        // the user set in the app stays.
        let mut copy = text(&root.join("php.ini"));
        copy.push_str("memory_limit = 3G\n");
        std::fs::write(root.join("php.ini"), &copy).unwrap();
        std::fs::write(&ini, write_values(&eff, &[("max_input_vars".into(), "3000".into())])).unwrap();
        sync_install_copy(&ini, &root, Some(ext.path())).unwrap();
        assert_eq!(get(&text(&ini), "memory_limit").as_deref(), Some("2G"));
    }
}
