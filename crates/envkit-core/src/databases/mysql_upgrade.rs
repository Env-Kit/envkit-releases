//! Moving a MySQL/MariaDB user's databases to a newer version (macOS/Windows, where each version
//! keeps its own data in `<install>/data`). Without it an "update" (11.8.9 → 11.8.10) installed
//! the new version next to the old one with an EMPTY data folder: the update dot never cleared,
//! and switching made the databases look gone.
//!
//! The engine side (`Engine::carry_mysql_data`): clean shutdown of the old server, a COPY of its
//! data folder into the new version (the old one stays untouched as the backup until the user
//! removes that version), its my.ini carried with paths re-rooted, the new version made active
//! and started, then `mariadb-upgrade` (MySQL: `mysql_upgrade` only below 8.0.16; newer MySQL
//! upgrades itself at start). Any failure puts the old version back, running on its own data.
//! This file holds the pure parts: what may move where, and the copy.
use std::path::Path;

/// What kind of move `from` → `to` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The same line (11.8.9 → 11.8.10): what an "update" is.
    Patch,
    /// A newer line of the same family (MariaDB 11.8 → 12.3, MySQL 8.0 → 8.4): offered when the
    /// user switches to it.
    Line,
}

fn nums(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.trim().split('.');
    let n = |s: Option<&str>| s.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse().ok());
    let r = (n(it.next())?, n(it.next())?, n(it.next())?);
    it.next().is_none().then_some(r)
}

/// Whether `from`'s databases may be carried to `to`, and how. Same family only (MariaDB and
/// Oracle MySQL data sets are not interchangeable), never a downgrade (an older server can't
/// read what a newer one wrote), and not MySQL 5.7 → 8.x (its data dictionary upgrade needs
/// steps EnvKit doesn't run).
pub fn plan(from: &str, to: &str) -> Result<Kind, String> {
    let label = |v: &str| format!("{} {v}", crate::databases::mysql_instances::engine_label(v));
    let (Some(a), Some(b)) = (nums(from), nums(to)) else {
        return Err(format!("Not a MySQL/MariaDB release version: {}", if nums(from).is_none() { from } else { to }));
    };
    if crate::databases::mysql_instances::is_mariadb(from) != crate::databases::mysql_instances::is_mariadb(to) {
        return Err(format!("{} can't use {}'s databases: MariaDB and MySQL data folders are not interchangeable.", label(to), label(from)));
    }
    if b <= a {
        return Err(format!("{} is not newer than {}: an older server can't open data a newer one wrote.", label(to), label(from)));
    }
    if (a.0, a.1) == (b.0, b.1) {
        return Ok(Kind::Patch);
    }
    if !crate::databases::mysql_instances::is_mariadb(from) && a < (8, 0, 0) {
        return Err(format!("{} can't take over {}'s databases automatically: export them (Databases → Export) and import them into {}.", label(to), label(from), label(to)));
    }
    // Oracle's supported in-place path: 8.0 → 8.4 LTS → 9.x, never 8.0 straight to 9.
    if !crate::databases::mysql_instances::is_mariadb(from) && (a.0, a.1) == (8, 0) && b.0 >= 9 {
        return Err(format!("MySQL {from} can't go straight to {}: move it to MySQL 8.4 first (Oracle's supported upgrade path), then from 8.4 to {}.", label(to), label(to)));
    }
    Ok(Kind::Line)
}

/// What [`scan_data`] found in a data folder: its size, for the free-space check and the copy's
/// progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scan {
    pub bytes: u64,
    pub files: u64,
}

/// Walks the data folder that is about to be copied, refusing what a copy can't carry safely:
/// a symlink, Windows junction or other reparse point anywhere (MyISAM's DATA DIRECTORY
/// symlinks, a database folder linked from another drive: the copy would either miss it or
/// write through it into the original), an InnoDB `.isl` link file (a table created with DATA
/// DIRECTORY, its data lives elsewhere) or a MyISAM `.sym` file. Any entry that can't be read
/// is a failure too, never skipped.
pub fn scan_data(src: &Path) -> Result<Scan, String> {
    let mut scan = Scan::default();
    scan_tree(src, &mut scan)?;
    Ok(scan)
}

/// A symlink, or on Windows a junction / mount point: std reports both as `is_symlink` (name-
/// surrogate reparse tags). Other reparse points (a deduplicated or cloud-tiered file) are
/// ordinary files to read and are not refused.
fn is_link(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn scan_tree(dir: &Path, scan: &mut Scan) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = entry.path();
        // The server may still run while this pre-check scans: a temporary file it removes in
        // the meantime is not an error (the copy itself runs on the stopped server, strictly).
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        if is_link(&meta) {
            return Err(format!("{} is a link to another folder or file (a symlink or junction), so part of the databases lives outside the data folder", path.display()));
        }
        let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if meta.is_dir() {
            scan_tree(&path, scan)?;
        } else if lower.ends_with(".isl") || lower.ends_with(".sym") {
            return Err(format!("{} points to a table stored outside the data folder (created with DATA DIRECTORY)", path.display()));
        } else if meta.is_file() {
            if !skip(&lower) {
                scan.bytes += meta.len();
                scan.files += 1;
            }
        } else {
            return Err(format!("{} is not a regular file or folder", path.display()));
        }
    }
    Ok(())
}

/// my.ini keys whose value is a path where the server keeps data, relative values resolved
/// against the data folder. Anywhere outside it, that part of the databases would not be copied
/// (and the new version would write into the old version's files).
const DATA_PATH_KEYS: &[&str] = &[
    "innodb_data_home_dir",
    "innodb_log_group_home_dir",
    "innodb_undo_directory",
    "innodb_data_file_path",
    "innodb_directories",
    "innodb_doublewrite_dir",
    "aria_log_dir_path",
    "log_bin",
    "log_bin_index",
    "relay_log",
    "relay_log_index",
];

fn norm_key(k: &str) -> String {
    k.trim().trim_start_matches("loose-").trim_start_matches("loose_").replace('-', "_").to_ascii_lowercase()
}

fn unquote(v: &str) -> &str {
    v.trim().trim_matches('"').trim_matches('\'')
}

fn is_absolute(p: &str, windows: bool) -> bool {
    let p = unquote(p);
    p.starts_with('/') || p.starts_with('\\') || (windows && p.len() > 1 && p.as_bytes()[1] == b':')
}

/// `value` as an absolute path with `.` and `..` resolved: as it is when absolute, else against
/// `base`. Forward slashes; lowercase on Windows (its paths ignore case).
pub fn resolve(base: &Path, value: &str, windows: bool) -> String {
    let v = unquote(value).replace('\\', "/");
    let joined = if is_absolute(&v, windows) { v } else { format!("{}/{v}", base.to_string_lossy().replace('\\', "/")) };
    let mut parts: Vec<&str> = vec![];
    let (prefix, rest) = if windows && joined.len() > 1 && joined.as_bytes()[1] == b':' { joined.split_at(2) } else { ("", joined.as_str()) };
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let out = format!("{prefix}/{}", parts.join("/"));
    if windows {
        out.to_ascii_lowercase()
    } else {
        out
    }
}

/// Whether `path` (resolved against `base`) is `dir` or inside it.
fn inside_dir(base: &Path, path: &str, dir: &Path, windows: bool) -> bool {
    let (p, d) = (resolve(base, path, windows), resolve(dir, ".", windows));
    p == d || p.starts_with(&format!("{}/", d.trim_end_matches('/')))
}

/// Whether an absolute path a running server reported is in `dir` on the disk, however it is
/// spelled: one of its folders IS `dir`. A Mac's disk ignores case, so the server can answer
/// `…/EnvKit/…` for the `…/envkit/…` EnvKit started it from, and [`inside_dir`] calls that outside
/// (an upgrade 11.8 → 12.3 was refused over @@plugin_dir). Only for what a server reports: a my.ini
/// path spelled another way isn't rewritten for the copy ([`reroot_ini`]), so it must stay refused.
pub fn on_disk_inside(path: &str, dir: &Path) -> bool {
    let p = Path::new(path);
    if !p.is_absolute() || p.components().any(|c| c == std::path::Component::ParentDir) {
        return false;
    }
    let Ok(dir) = std::fs::canonicalize(dir) else { return false };
    p.ancestors().any(|a| std::fs::canonicalize(a).is_ok_and(|a| a == dir || same_inode(&a, &dir)))
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(a), Ok(b)) if a.dev() == b.dev() && a.ino() == b.ino())
}

#[cfg(not(unix))]
fn same_inode(_: &Path, _: &Path) -> bool {
    false
}

fn is_server_section(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    ["mysqld", "mariadbd", "server", "mariadb"].iter().any(|s| name == *s || name.starts_with(&format!("{s}-")))
}

/// The server sections of a my.ini (`[mysqld]`, `[mariadbd]`, `[server]`, `[mariadb]`, and their
/// `-<version>` forms, which a newer server reads too): (key, value) pairs, keys normalised (`-` →
/// `_`, `loose-` dropped).
fn server_options(content: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut in_server = false;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_server = is_server_section(&t[1..t.len() - 1]);
            continue;
        }
        if !in_server || t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            out.push((norm_key(k), v.trim().to_string()));
        }
    }
    out
}

/// One setting checked against the data folder (`data_dir`) and, for `plugin_dir`, the install
/// (`root`): whether it points outside.
fn path_setting_outside(k: &str, v: &str, root: &Path, data_dir: &Path, windows: bool) -> bool {
    let v = unquote(v);
    if v.is_empty() {
        return false;
    }
    match k {
        // `ibdata1:12M:autoextend`, or file paths (`D:/x/ibdata1:12M`), `;`-separated.
        "innodb_data_file_path" => v.split(';').any(|f| {
            let file = if windows && f.len() > 2 && f.as_bytes()[1] == b':' { f.splitn(3, ':').take(2).collect::<Vec<_>>().join(":") } else { f.split(':').next().unwrap_or("").to_string() };
            !file.is_empty() && !inside_dir(data_dir, &file, data_dir, windows)
        }),
        "innodb_directories" => v.split(';').filter(|d| !d.trim().is_empty()).any(|d| !inside_dir(data_dir, d, data_dir, windows)),
        "datadir" => resolve(root, v, windows) != resolve(data_dir, ".", windows),
        "plugin_dir" => is_absolute(v, windows) && !inside_dir(root, v, root, windows),
        k if DATA_PATH_KEYS.contains(&k) => !inside_dir(data_dir, v, data_dir, windows),
        _ => false,
    }
}

/// my.ini with its `!include <file>` and `!includedir <folder>` lines replaced by those files'
/// text (relative paths against `base`; in a folder the `.cnf` files, and `.ini` on Windows, in
/// name order), recursively up to 5 levels, so the checks see every setting the server reads.
pub fn expand_includes(content: &str, base: &Path) -> String {
    expand_includes_depth(content, base, 0)
}

fn expand_includes_depth(content: &str, base: &Path, depth: u32) -> String {
    let mut out = String::new();
    for line in content.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        let target = |rest: &str| {
            let r = unquote(rest);
            if is_absolute(r, cfg!(windows)) { std::path::PathBuf::from(r) } else { base.join(r) }
        };
        if depth < 5 && lower.starts_with("!includedir") {
            let dir = target(&t["!includedir".len()..]);
            let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
            files.retain(|f| f.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("cnf") || (cfg!(windows) && x.eq_ignore_ascii_case("ini"))));
            files.sort();
            for f in files {
                if let Ok(text) = std::fs::read_to_string(&f) {
                    out.push_str(&expand_includes_depth(&text, f.parent().unwrap_or(base), depth + 1));
                    out.push('\n');
                }
            }
        } else if depth < 5 && lower.starts_with("!include") {
            let f = target(&t["!include".len()..]);
            if let Ok(text) = std::fs::read_to_string(&f) {
                out.push_str(&expand_includes_depth(&text, f.parent().unwrap_or(base), depth + 1));
                out.push('\n');
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// The `!include` / `!includedir` targets of my.ini (its own lines, relative to `root`) that lie
/// in `root` but outside `data_dir`: the copy doesn't take them, so the carried my.ini would
/// point at files the new version doesn't have.
pub fn includes_inside(content: &str, root: &Path, data_dir: &Path, windows: bool) -> Vec<String> {
    let mut out = vec![];
    for line in content.lines() {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        let rest = if lower.starts_with("!includedir") {
            &t["!includedir".len()..]
        } else if lower.starts_with("!include") {
            &t["!include".len()..]
        } else {
            continue;
        };
        let target = unquote(rest.trim());
        if !target.is_empty() && inside_dir(root, target, root, windows) && !inside_dir(root, target, data_dir, windows) {
            out.push(target.to_string());
        }
    }
    out
}

/// The server's own answers (`SELECT @@datadir`, …; read before it stops) checked like my.ini:
/// they also cover `!include` files, SET PERSIST and command-line options. (key, value) pairs
/// with NULL/empty values skipped; `datadir` must be the data folder itself.
pub fn runtime_outside(vars: &[(String, String)], root: &Path, data_dir: &Path, windows: bool) -> Vec<(String, String)> {
    let mut out = vec![];
    for (k, v) in vars {
        let v = v.trim();
        if v.is_empty() || v.eq_ignore_ascii_case("null") {
            continue;
        }
        let key = match k.as_str() {
            "log_bin_basename" => "log_bin",
            "relay_log_basename" => "relay_log",
            other => other,
        };
        if path_setting_outside(key, v, root, data_dir, windows) {
            out.push((format!("@@{k}"), v.to_string()));
        }
    }
    out
}

/// The settings that keep data outside `data_dir` (or point the server at another data folder,
/// or load its plugins from outside `root`): (key, value), each one a reason not to carry. From
/// my.ini's server sections and, for MySQL, the `SET PERSIST` file in the data folder
/// (`mysqld-auto.cnf`). `tmpdir`, `secure_file_priv` and the log files may point anywhere (no
/// data in them).
pub fn external_paths(content: &str, root: &Path, data_dir: &Path, windows: bool) -> Vec<(String, String)> {
    let mut out = vec![];
    for (k, v) in server_options(content) {
        if path_setting_outside(&k, &v, root, data_dir, windows) {
            out.push((k, unquote(&v).to_string()));
        }
    }
    for (k, v) in persisted_options(data_dir) {
        if path_setting_outside(&k, &v, root, data_dir, windows) {
            out.push((format!("{k} (SET PERSIST)"), v));
        }
    }
    out
}

/// MySQL's `SET PERSIST` values (`<data>/mysqld-auto.cnf`, JSON: {"mysql_server": {"name":
/// {"Value": …}}, and "mysql_server_static_options" for read-only ones}).
fn persisted_options(data_dir: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(data_dir.join("mysqld-auto.cnf")) else { return vec![] };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return vec![] };
    let mut out = vec![];
    let mut walk = |obj: Option<&serde_json::Map<String, serde_json::Value>>| {
        for (k, val) in obj.into_iter().flatten() {
            if let Some(s) = val.get("Value").and_then(|x| x.as_str()) {
                out.push((norm_key(k), s.to_string()));
            }
        }
    };
    let server = v.get("mysql_server");
    walk(server.and_then(|s| s.as_object()));
    walk(server.and_then(|s| s.get("mysql_server_static_options")).and_then(|s| s.as_object()));
    out
}

/// Tablespace file paths a running server reports (information_schema) that lie outside its data
/// folder: tables created with DATA DIRECTORY in MySQL 8+ and MariaDB 10.6+, which leave no `.isl`
/// file behind. Relative paths (`./shop/orders.ibd`) are inside.
pub fn outside_tablespaces(paths: &str, data_dir: &Path, windows: bool) -> Vec<String> {
    paths.lines().map(str::trim).filter(|p| !p.is_empty() && *p != "NULL").filter(|p| !inside_dir(data_dir, p, data_dir, windows)).map(str::to_string).collect()
}

/// After the copy: the binary/relay log index files (`*.index` at the top of the copied data
/// folder) list each log by path; absolute ones still name the OLD data folder. Re-pointed to
/// the new one (any case on Windows). Returns the files changed.
pub fn repoint_log_indexes(copied: &Path, old_data: &Path, new_data: &Path, windows: bool) -> Result<Vec<String>, String> {
    let mut changed = vec![];
    for e in std::fs::read_dir(copied).map_err(|e| format!("{}: {e}", copied.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", copied.display()))?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.to_ascii_lowercase().ends_with(".index") {
            continue;
        }
        let bytes = std::fs::read(e.path()).map_err(|err| format!("{}: {err}", e.path().display()))?;
        let (old, new) = (old_data.to_string_lossy().to_string(), new_data.to_string_lossy().to_string());
        let mut next = bytes.clone();
        for (f, t) in [(old.replace('/', "\\"), new.replace('/', "\\")), (old.replace('\\', "/"), new.replace('\\', "/"))] {
            next = replace_bytes(&next, f.as_bytes(), t.as_bytes(), windows);
        }
        if next != bytes {
            std::fs::write(e.path(), next).map_err(|err| format!("{}: {err}", e.path().display()))?;
            changed.push(name);
        }
    }
    Ok(changed)
}

/// my.ini text with every spelling of `old_root` (native, `/` and `\`; any letter case on
/// Windows, whose paths ignore it) replaced by `new_root`, a forward-slash spelling kept
/// forward-slash.
pub fn reroot_ini(content: &str, old_root: &Path, new_root: &Path, windows: bool) -> String {
    let old = old_root.to_string_lossy().to_string();
    let new = new_root.to_string_lossy().to_string();
    let mut out = content.to_string();
    for (from, to) in [(old.replace('/', "\\"), new.replace('/', "\\")), (old.replace('\\', "/"), new.replace('\\', "/"))] {
        out = replace_path(&out, &from, &to, windows);
    }
    out
}

fn replace_path(text: &str, from: &str, to: &str, windows: bool) -> String {
    if from.is_empty() {
        return text.to_string();
    }
    String::from_utf8(replace_bytes(text.as_bytes(), from.as_bytes(), to.as_bytes(), windows)).unwrap_or_else(|_| text.to_string())
}

/// `from` replaced by `to` in `text`, only where the match ends a path segment (the next byte is
/// the end, a separator, a quote, whitespace or `;`: `.../11.8.9` never matches `.../11.8.99`),
/// ignoring ASCII case when `ci`. Bytes, so a file that is not UTF-8 keeps every other byte.
pub fn replace_bytes(text: &[u8], from: &[u8], to: &[u8], ci: bool) -> Vec<u8> {
    if from.is_empty() || text.len() < from.len() {
        return text.to_vec();
    }
    let eq = |a: &[u8]| if ci { a.eq_ignore_ascii_case(from) } else { a == from };
    let boundary = |b: Option<&u8>| b.is_none_or(|c| matches!(c, b'/' | b'\\' | b'"' | b'\'' | b';' | b',' | b':' | b' ' | b'\t' | b'\r' | b'\n'));
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if i + from.len() <= text.len() && eq(&text[i..i + from.len()]) && boundary(text.get(i + from.len())) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    out
}

/// The option a server refused at start-up (`--help --verbose` with the carried my.ini):
/// MariaDB "unknown variable 'expire_logs_days=10'", MySQL "unknown variable
/// 'default_authentication_plugin=…'" or "unknown option '--foo'". The key, normalised.
pub fn refused_option(output: &str) -> Option<String> {
    for line in output.lines() {
        let l = line.to_ascii_lowercase();
        for marker in ["unknown variable '", "unknown option '"] {
            if let Some(i) = l.find(marker) {
                let rest = &line[i + marker.len()..];
                let item = rest.split('\'').next().unwrap_or("");
                let key = item.trim_start_matches('-').split('=').next().unwrap_or("");
                if !key.is_empty() {
                    return Some(norm_key(key));
                }
            }
        }
    }
    None
}

/// The option a my.ini line sets, normalised; None for a comment, a section or an empty line.
pub fn option_key(line: &str) -> Option<String> {
    let t = line.trim();
    (!t.is_empty() && !t.starts_with(['#', ';', '['])).then(|| norm_key(t.split('=').next().unwrap_or(t)))
}

/// my.ini with every line that sets `key` (in any section, normalised) commented out with a
/// note; returns the new text and the lines it commented.
pub fn comment_option(content: &str, key: &str, note: &str) -> (String, Vec<String>) {
    let mut hit = vec![];
    let nl = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let out: Vec<String> = content
        .lines()
        .map(|line| {
            let t = line.trim();
            let k = t.split_once('=').map(|(k, _)| k).unwrap_or(t);
            if !t.starts_with('#') && !t.starts_with(';') && !t.starts_with('[') && !t.is_empty() && norm_key(k) == key {
                hit.push(t.to_string());
                format!("# {note}: {t}")
            } else {
                line.to_string()
            }
        })
        .collect();
    let mut text = out.join(nl);
    if content.ends_with('\n') {
        text.push_str(nl);
    }
    (text, hit)
}

/// `df -Pk` output: the available KB of the last line (POSIX format: one line per file system,
/// "Available" the 4th column), in bytes. None for anything else.
pub fn parse_df(text: &str) -> Option<u64> {
    let line = text.lines().rev().find(|l| !l.trim().is_empty())?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    // A mount name with spaces shifts nothing before "Capacity": take the field after Used.
    let n = cols.iter().position(|c| c.ends_with('%')).filter(|i| *i >= 3).map(|i| i - 1).unwrap_or(3);
    cols.get(n)?.parse::<u64>().ok().map(|kb| kb * 1024)
}

/// `std::fs::rename`, retried for a few seconds on Windows when another process (an indexer, an
/// antivirus scan) has a file of the folder open: a sharing violation there is usually brief.
pub fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..(if cfg!(windows) { 25 } else { 1 }) {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(e),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

/// A file flushed to the disk through a handle opened for writing (Windows flushes only those),
/// retried like [`rename_retry`] while another program (an antivirus scan) holds it.
pub fn sync_retry(path: &Path) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..(if cfg!(windows) { 25 } else { 1 }) {
        match std::fs::OpenOptions::new().write(true).open(path).and_then(|f| f.sync_all()) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(e),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("flush failed")))
}

/// The server error code in a client's message (`ERROR 1045 (28000): Access denied…`).
pub fn error_code(message: &str) -> Option<u32> {
    let i = message.find("ERROR ")?;
    let digits: String = message[i + 6..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// A file removed (gone already is fine), retried like [`rename_retry`] while another program
/// holds it.
pub fn remove_file_retry(path: &Path) -> std::io::Result<()> {
    let mut last = None;
    for _ in 0..(if cfg!(windows) { 25 } else { 1 }) {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("remove failed")))
}

/// A file in `dir` (any depth) changed after `secs` (seconds since 1970), if there is one:
/// the folder was used after that moment. A folder or file that can't be read counts as changed
/// (fail safe: a copy is never taken for current on a guess).
pub fn changed_since(dir: &Path, secs: u64) -> Option<std::path::PathBuf> {
    let since = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { return Some(d) };
        for e in rd {
            let Ok(e) = e else { return Some(d) };
            let Ok(meta) = std::fs::symlink_metadata(e.path()) else { return Some(e.path()) };
            if meta.is_dir() {
                stack.push(e.path());
            } else if meta.modified().is_ok_and(|m| m > since) {
                return Some(e.path());
            }
        }
    }
    None
}

/// The name of the marker file in a copy EnvKit made (`<copy>/.envkit-carry-<stamp>`): the only
/// proof that a folder is the copy and not the target's own data.
pub fn copy_marker(stamp: u64) -> String {
    format!(".envkit-carry-{stamp}")
}

/// A free `data.envkit-unsure-<stamp>-<n>` name in `to_root`: a data folder that may hold the
/// newest databases (EnvKit can't tell), kept for the user to check, never deleted by EnvKit.
pub fn unique_unsure_name(to_root: &Path, stamp: u64) -> std::path::PathBuf {
    (1..10_000).map(|n| to_root.join(format!("data.envkit-unsure-{stamp}-{n}"))).find(|p| !p.exists()).unwrap_or_else(|| to_root.join(format!("data.envkit-unsure-{stamp}-x")))
}

/// What a tombstone says ("finished", "undone", "discarded"), when there is one.
pub fn tombstone_kind(to_root: &Path, stamp: u64) -> Option<String> {
    std::fs::read_to_string(to_root.join(tombstone_name(stamp))).ok().map(|t| t.trim().to_string())
}

/// A free `data.envkit-failed-<stamp>` name in `to_root` (`-2`, `-3`… when taken).
pub fn unique_failed_name(to_root: &Path, stamp: u64) -> std::path::PathBuf {
    let first = to_root.join(format!("data.envkit-failed-{stamp}"));
    if !first.exists() {
        return first;
    }
    (2..1000).map(|n| to_root.join(format!("data.envkit-failed-{stamp}-{n}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// Where a move is: written before each step that changes anything, and after each step of an
/// undo, so a quit, a crash or a power cut in the middle is finished at the next launch
/// (Engine::recover_mysql_carry). Up to "upgrading" a launch undoes the move (the old version
/// active on its untouched data); from "committing" on it rolls forward (the copy was upgraded
/// and checked on the private server before that). Paths are stored relative to the data
/// folder; `version` lets another EnvKit tell what it reads.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default)]
pub struct Journal {
    pub version: u32,
    /// "prepared" (nothing changed yet), "copying", "swapping" (the complete copy becomes the
    /// target's data folder), "upgrading" (a private server may run on it), "committing" (the
    /// target is being made active on the real port), "committed", "rolling-back".
    pub state: String,
    pub cat: String,
    pub from: String,
    pub to: String,
    /// The active version when the move began (`from`): an undo restores it only while the
    /// active one is still `from` or `to`, never over a later choice of the user's.
    pub active_at_start: String,
    pub stamp: u64,
    pub to_root: std::path::PathBuf,
    pub was_running: bool,
    /// The copy being made (`<to>/data.envkit-incoming-<stamp>`).
    pub incoming: std::path::PathBuf,
    /// Informational: whether `<to>/data` was renamed from `incoming`. The undo goes by the
    /// copy's marker file ([`copy_marker`]), never by this flag.
    pub data_is_copy: bool,
    /// The target's own data folder, set aside (`<to>/data.envkit-original-<stamp>`).
    pub original_aside: Option<std::path::PathBuf>,
    /// A copy of the target's my.ini from before the carried one replaced it.
    pub ini_backup: Option<std::path::PathBuf>,
    /// Whether the carried my.ini was written (removed again when the target had none).
    pub ini_written: bool,
    pub to_instance: Option<crate::databases::mysql_instances::Instance>,
    pub to_instance_running: bool,
    /// The private upgrade server, while it runs (ended by an undo: it serves only the copy).
    pub private_pid: Option<u32>,
    /// Where an undo set this move's copy aside (kept: an undo run again never deletes it).
    pub failed_copy: Option<std::path::PathBuf>,
    /// A version the user made active while the move was not finished: a launch never
    /// overrides it.
    pub user_active: Option<String>,
    /// Why a launch or a rollback couldn't finish the move (shown with the refusals).
    pub problem: Option<String>,
    /// When the copy was complete (seconds since 1970): `from` changed after it means the copy
    /// is out of date, and a move that would make `to` active then is not finished.
    pub copied_at: u64,
}

impl Default for Journal {
    fn default() -> Self {
        Journal {
            version: JOURNAL_VERSION, state: String::new(), cat: "mysql".into(), from: String::new(), to: String::new(), active_at_start: String::new(), stamp: 0,
            to_root: Default::default(), was_running: false, incoming: Default::default(), data_is_copy: false, original_aside: None, ini_backup: None, ini_written: false,
            to_instance: None, to_instance_running: false, private_pid: None, failed_copy: None, user_active: None, problem: None, copied_at: 0,
        }
    }
}

pub const JOURNAL_VERSION: u32 = 1;

fn rel(root: &Path, p: &Path) -> std::path::PathBuf {
    p.strip_prefix(root).map(|r| r.to_path_buf()).unwrap_or_else(|_| p.to_path_buf())
}

fn abs(root: &Path, p: &Path) -> std::path::PathBuf {
    if p.as_os_str().is_empty() || p.is_absolute() { p.to_path_buf() } else { root.join(p) }
}

impl Journal {
    pub fn path(data: &crate::base::paths::DataDir) -> std::path::PathBuf {
        data.root().join("mysql-carry.json")
    }

    fn map_paths(&self, f: &dyn Fn(&Path) -> std::path::PathBuf) -> Journal {
        let mut j = self.clone();
        j.to_root = f(&self.to_root);
        j.incoming = f(&self.incoming);
        j.original_aside = self.original_aside.as_deref().map(f);
        j.ini_backup = self.ini_backup.as_deref().map(f);
        j.failed_copy = self.failed_copy.as_deref().map(f);
        j
    }

    /// None when there is no journal; Err when one is there but can't be read (moves are then
    /// refused and the window says so: an unknown state is never guessed at).
    pub fn load(data: &crate::base::paths::DataDir) -> Result<Option<Journal>, String> {
        let path = Self::path(data);
        // A read another program blocks for a moment (an antivirus scan, a backup) is retried
        // before the journal counts as unreadable; only NotFound means there is none.
        let mut tries = 0;
        let text = loop {
            match std::fs::read_to_string(&path) {
                Ok(t) => break t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) if tries < 15 => {
                    tries += 1;
                    let _ = e;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        };
        let j: Journal = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if j.version > JOURNAL_VERSION || j.from.is_empty() || j.to.is_empty() || j.to_root.as_os_str().is_empty() {
            return Err(format!("{}: written by a newer EnvKit or incomplete", path.display()));
        }
        let root = data.root().to_path_buf();
        Ok(Some(j.map_paths(&|p| abs(&root, p))))
    }

    /// What a journal that doesn't parse as a whole still says (each field when its text names
    /// it): enough to hold the target and to match its copy by stamp. None when there is no file.
    pub fn peek(data: &crate::base::paths::DataDir) -> Option<Peek> {
        let text = std::fs::read_to_string(Self::path(data)).ok()?;
        let raw = |key: &str| -> Option<String> {
            let needle = format!("\"{key}\"");
            let mut rest = &text[..];
            while let Some(i) = rest.find(&needle) {
                let after = rest[i + needle.len()..].trim_start();
                if let Some(v) = after.strip_prefix(':').map(str::trim_start) {
                    let v = v.strip_prefix('"').unwrap_or(v);
                    let val: String = v.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-').collect();
                    if !val.is_empty() {
                        return Some(val);
                    }
                }
                rest = &rest[i + needle.len()..];
            }
            None
        };
        Some(Peek { from: raw("from"), to: raw("to"), stamp: raw("stamp").and_then(|s| s.parse().ok()), state: raw("state") })
    }

    pub fn read(data: &crate::base::paths::DataDir) -> Option<Journal> {
        Self::load(data).ok().flatten()
    }

    pub fn write(&self, data: &crate::base::paths::DataDir) -> Result<(), String> {
        let root = data.root().to_path_buf();
        let mut stored = self.map_paths(&|p| rel(&root, p));
        stored.version = JOURNAL_VERSION;
        let text = serde_json::to_string_pretty(&stored).map_err(|e| e.to_string())?;
        crate::base::atomic::write_atomic(&Self::path(data), text.as_bytes()).map_err(|e| format!("{}: {e}", Self::path(data).display()))
    }

    /// Removes the journal (gone already is fine), retried like [`rename_retry`] while another
    /// program holds the file.
    pub fn remove(data: &crate::base::paths::DataDir) -> Result<(), String> {
        let mut last = None;
        for _ in 0..(if cfg!(windows) { 25 } else { 1 }) {
            match std::fs::remove_file(Self::path(data)) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => {
                    last = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            }
        }
        Err(format!("{}: {}", Self::path(data).display(), last.map(|e| e.to_string()).unwrap_or_default()))
    }
}

/// See [`Journal::peek`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Peek {
    pub from: Option<String>,
    pub to: Option<String>,
    pub stamp: Option<u64>,
    pub state: Option<String>,
}

/// The durable proof that the move with `stamp` ended (`<to_root>/.envkit-carry-finished-<stamp>`,
/// holding "finished" or "undone"), written and flushed BEFORE its journal is removed. A
/// `.envkit-carry-<stamp>` marker without a journal is a finished move's leftover only when this
/// exists; otherwise the move is unfinished, whatever happened to its journal.
pub fn tombstone_name(stamp: u64) -> String {
    format!(".envkit-carry-finished-{stamp}")
}

pub fn write_tombstone(to_root: &Path, stamp: u64, kind: &str) -> Result<(), String> {
    let path = to_root.join(tombstone_name(stamp));
    crate::base::atomic::write_atomic(&path, kind.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    sync_retry(&path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn has_tombstone(to_root: &Path, stamp: u64) -> bool {
    to_root.join(tombstone_name(stamp)).is_file()
}

/// The stamp at the end of a `<prefix><stamp>` name (`.envkit-carry-7`, `data.envkit-original-7`,
/// `data.envkit-incoming-7`).
pub fn stamp_of(name: &str, prefix: &str) -> Option<u64> {
    name.strip_prefix(prefix)?.parse().ok()
}

/// Free bytes on the volume holding `path` (its nearest existing ancestor). None when unknown.
pub fn free_bytes(path: &Path) -> Option<u64> {
    let mut p = path.to_path_buf();
    while !p.exists() {
        p = p.parent()?.to_path_buf();
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut free: u64 = 0;
        // SAFETY: a NUL-terminated path and a valid out-pointer; the other outputs are optional.
        let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        if ok != 0 {
            Some(free)
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        let out = crate::base::process::std_command("df").arg("-Pk").arg(&p).output().ok()?;
        parse_df(&String::from_utf8_lossy(&out.stdout))
    }
}

/// The patch the active `active` version can update to: the newest offered version on its own
/// line above it (None when there is none). What the "update available" dot means for MySQL.
pub fn patch_target(active: &str, offered: &[String]) -> Option<String> {
    let mut best: Option<(u32, u32, u32)> = None;
    let mut out = None;
    for v in offered {
        if plan(active, v) == Ok(Kind::Patch) {
            let n = nums(v)?;
            if best.is_none_or(|b| n > b) {
                best = Some(n);
                out = Some(v.clone());
            }
        }
    }
    out
}

/// The program that upgrades the system tables after the new server starts on the old data:
/// MariaDB's `mariadb-upgrade` (older builds: `mysql_upgrade`); MySQL's `mysql_upgrade` below
/// 8.0.16 only, newer MySQL upgrades itself at start (None).
pub fn upgrade_tools(to: &str) -> &'static [&'static str] {
    if crate::databases::mysql_instances::is_mariadb(to) {
        &["mariadb-upgrade", "mysql_upgrade"]
    } else if nums(to).is_some_and(|v| v < (8, 0, 16)) {
        &["mysql_upgrade"]
    } else {
        &[]
    }
}

/// Files a stopped server leaves that must not travel with the data: the pid file and the
/// unix socket.
fn skip(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".pid") || n.ends_with(".sock") || n.ends_with(".sock.lock")
}

/// Copies the data folder `src` into `dst` (which must not exist yet), every file and folder
/// except [`skip`]; `on_progress(bytes, files)` after each file. Any entry that can't be read
/// fails the copy (never skipped), and a link is refused ([`scan_data`] checks the whole tree
/// first). Returns the bytes copied. On an error `dst` is removed again; `src` is only read.
pub fn copy_data(src: &Path, dst: &Path, on_progress: &(dyn Fn(u64, u64) + Sync)) -> Result<u64, String> {
    if dst.exists() {
        return Err(format!("{} already exists", dst.display()));
    }
    let mut done = Scan::default();
    let r = copy_tree(src, dst, &mut done, on_progress);
    if r.is_err() {
        let _ = std::fs::remove_dir_all(dst);
    }
    r.map(|_| done.bytes)
}

fn copy_tree(src: &Path, dst: &Path, done: &mut Scan, on_progress: &(dyn Fn(u64, u64) + Sync)) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    let mut entries = vec![];
    for e in std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
        entries.push(e.map_err(|e| format!("{}: {e}", src.display()))?);
    }
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name();
        let (from, to) = (e.path(), dst.join(&name));
        let meta = std::fs::symlink_metadata(&from).map_err(|err| format!("{}: {err}", from.display()))?;
        if is_link(&meta) {
            return Err(format!("{} is a link (symlink or junction); not copied", from.display()));
        }
        if meta.is_dir() {
            copy_tree(&from, &to, done, on_progress)?;
        } else if meta.is_file() {
            if skip(&name.to_string_lossy()) {
                continue;
            }
            done.bytes += std::fs::copy(&from, &to).map_err(|err| format!("{} → {}: {err}", from.display(), to.display()))?;
            // On the disk before the copy can become the server's data (a power cut must not leave
            // a copy that only looks complete).
            // (Windows flushes only a handle opened for writing; a read-only file, rare in a data
            // folder, is left to the OS.)
            if !meta.permissions().readonly() {
                sync_retry(&to).map_err(|err| format!("{}: {err}", to.display()))?;
            }
            done.files += 1;
            on_progress(done.bytes, done.files);
        } else {
            return Err(format!("{} is not a regular file or folder", from.display()));
        }
    }
    Ok(())
}

/// The folder a version's server lives in: the install folder itself when it holds `bin/`,
/// else the one folder inside it that does (an archive's top folder kept by the install).
pub fn server_root(install_dir: &Path) -> Option<std::path::PathBuf> {
    if install_dir.join("bin").is_dir() {
        return Some(install_dir.to_path_buf());
    }
    std::fs::read_dir(install_dir).ok()?.flatten().map(|e| e.path()).find(|p| p.join("bin").is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_move_is_same_family_newer_only() {
        assert_eq!(plan("11.8.9", "11.8.10"), Ok(Kind::Patch));
        assert_eq!(plan("10.11.19", "10.11.20"), Ok(Kind::Patch));
        assert_eq!(plan("11.4.13", "11.8.10"), Ok(Kind::Line));
        assert_eq!(plan("11.8.10", "12.3.4"), Ok(Kind::Line));
        assert_eq!(plan("8.0.40", "8.4.3"), Ok(Kind::Line));
        assert_eq!(plan("8.4.3", "9.7.2"), Ok(Kind::Line));
        assert!(plan("11.8.10", "11.8.9").unwrap_err().contains("not newer"));
        assert!(plan("12.3.4", "11.8.10").unwrap_err().contains("not newer"));
        assert!(plan("11.8.10", "11.8.10").unwrap_err().contains("not newer"));
        assert!(plan("8.4.3", "11.8.10").unwrap_err().contains("not interchangeable"));
        assert!(plan("11.8.10", "9.7.2").unwrap_err().contains("not interchangeable"));
        assert!(plan("5.7.44", "8.0.40").unwrap_err().contains("export"));
        assert!(plan("11.8", "11.8.10").is_err());
    }

    #[test]
    fn the_update_target_is_the_newest_patch_of_the_active_line() {
        let offered: Vec<String> = ["5.7.44", "8.0.40", "8.4.3", "9.7.2", "10.11.20", "11.4.14", "12.3.4", "13.0.2", "11.8.10"].iter().map(|s| s.to_string()).collect();
        assert_eq!(patch_target("11.8.9", &offered).as_deref(), Some("11.8.10"));
        assert_eq!(patch_target("10.11.19", &offered).as_deref(), Some("10.11.20"));
        assert_eq!(patch_target("11.8.10", &offered), None, "already on it");
        assert_eq!(patch_target("12.3.3", &offered).as_deref(), Some("12.3.4"));
        assert_eq!(patch_target("11.4.5", &offered).as_deref(), Some("11.4.14"));
        assert_eq!(patch_target("8.4.4", &offered), None, "8.4.3 is older");
        assert_eq!(patch_target("11.2.6", &offered), None, "no 11.2 line offered: no dot");
    }

    #[test]
    fn mariadb_and_old_mysql_run_an_upgrade_tool() {
        assert_eq!(upgrade_tools("11.8.10"), ["mariadb-upgrade", "mysql_upgrade"]);
        assert_eq!(upgrade_tools("5.7.44"), ["mysql_upgrade"]);
        assert_eq!(upgrade_tools("8.0.15"), ["mysql_upgrade"]);
        assert!(upgrade_tools("8.0.16").is_empty() && upgrade_tools("8.4.3").is_empty() && upgrade_tools("9.7.2").is_empty());
    }

    #[test]
    fn the_copy_takes_every_data_file_but_the_pid_and_socket() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("data");
        std::fs::create_dir_all(src.join("mysql")).unwrap();
        std::fs::create_dir_all(src.join("shop")).unwrap();
        std::fs::write(src.join("ibdata1"), vec![7u8; 4096]).unwrap();
        std::fs::write(src.join("shop").join("orders.ibd"), b"rows").unwrap();
        std::fs::write(src.join("mysql").join("user.MAD"), b"users").unwrap();
        std::fs::write(src.join("HOST.pid"), b"123").unwrap();
        let dst = t.path().join("new").join("data");
        let n = copy_data(&src, &dst, &|_, _| {}).unwrap();
        assert_eq!(n, 4096 + 4 + 5);
        assert_eq!(std::fs::read(dst.join("shop").join("orders.ibd")).unwrap(), b"rows");
        assert!(dst.join("mysql").join("user.MAD").is_file() && !dst.join("HOST.pid").exists());
        assert!(src.join("HOST.pid").is_file(), "the source is untouched");
        assert!(copy_data(&src, &dst, &|_, _| {}).unwrap_err().contains("already exists"), "never over existing data");
    }

    #[test]
    fn the_server_root_is_the_folder_holding_bin() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("flat").join("bin")).unwrap();
        std::fs::create_dir_all(t.path().join("nested").join("mariadb-11.8.10-winx64").join("bin")).unwrap();
        assert_eq!(server_root(&t.path().join("flat")).unwrap(), t.path().join("flat"));
        assert_eq!(server_root(&t.path().join("nested")).unwrap(), t.path().join("nested").join("mariadb-11.8.10-winx64"));
        assert!(server_root(&t.path().join("none")).is_none());
    }

    #[test]
    fn mysql_8_0_goes_to_9_through_8_4() {
        assert!(plan("8.0.40", "9.7.2").unwrap_err().contains("MySQL 8.4 first"));
        assert_eq!(plan("8.0.40", "8.4.3"), Ok(Kind::Line));
        assert_eq!(plan("8.4.3", "9.7.2"), Ok(Kind::Line));
    }

    fn link_dir(target: &Path, link: &Path) {
        #[cfg(windows)]
        {
            let ok = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap().status.success();
            assert!(ok, "mklink /J");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// A junction is removed as a folder, a unix symlink as a file.
    fn unlink_dir(link: &Path) {
        #[cfg(windows)]
        std::fs::remove_dir(link).unwrap();
        #[cfg(unix)]
        std::fs::remove_file(link).unwrap();
    }

    #[test]
    fn the_scan_refuses_links_and_link_files_and_counts_the_rest() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        std::fs::create_dir_all(data.join("mysql")).unwrap();
        std::fs::write(data.join("ibdata1"), vec![0u8; 100]).unwrap();
        std::fs::write(data.join("mysql").join("user.MAD"), b"u").unwrap();
        std::fs::write(data.join("H.pid"), b"1").unwrap();
        assert_eq!(scan_data(&data).unwrap(), Scan { bytes: 101, files: 2 });
        // A database folder linked from elsewhere (a junction on Windows).
        let elsewhere = t.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        link_dir(&elsewhere, &data.join("shop"));
        assert!(scan_data(&data).unwrap_err().contains("link"), "a linked folder is refused");
        let dst = t.path().join("copy");
        assert!(copy_data(&data, &dst, &|_, _| {}).unwrap_err().contains("link"), "the copy refuses it too");
        assert!(!dst.exists(), "and leaves nothing");
        unlink_dir(&data.join("shop"));
        std::fs::create_dir_all(data.join("shop")).unwrap();
        std::fs::write(data.join("shop").join("orders.isl"), b"D:/x/orders.ibd").unwrap();
        assert!(scan_data(&data).unwrap_err().contains("DATA DIRECTORY"));
        std::fs::remove_file(data.join("shop").join("orders.isl")).unwrap();
        std::fs::write(data.join("shop").join("t.sym"), b"x").unwrap();
        assert!(scan_data(&data).unwrap_err().contains("DATA DIRECTORY"));
    }

    #[test]
    fn data_kept_outside_the_data_folder_is_named() {
        let (root, data) = if cfg!(windows) { (Path::new("C:/envkit/services/mysql/11.8.9"), Path::new("C:/envkit/services/mysql/11.8.9/data")) } else { (Path::new("/e/mysql/11.8.9"), Path::new("/e/mysql/11.8.9/data")) };
        let w = cfg!(windows);
        let abs = |p: &str| if w { format!("D:{p}") } else { p.to_string() };
        let ini = format!(
            "[client]\nport=3306\n[mysqld]\ndatadir={d}\ninnodb_log_group_home_dir={x}\nlog-bin=mysql-bin\nloose-innodb_undo_directory={inside}\ntmpdir={t}\nsecure_file_priv={t}\nplugin_dir={plug}\n[mysqldump]\ninnodb_data_home_dir={x}\n",
            d = data.display(),
            x = abs("/elsewhere/logs"),
            inside = data.join("undo").display(),
            t = abs("/tmp"),
            plug = root.join("lib").join("plugin").display(),
        );
        let out = external_paths(&ini, root, data, w);
        assert_eq!(out, vec![("innodb_log_group_home_dir".to_string(), abs("/elsewhere/logs"))], "relative, inside-data, tmpdir, secure_file_priv, plugin_dir inside the root and other sections are fine");
        let more = format!("[mysqld]\ninnodb_data_file_path={}:12M:autoextend\nplugin_dir={}\n", abs("/big/ibdata1"), abs("/plugins"));
        let keys: Vec<String> = external_paths(&more, root, data, w).into_iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["innodb_data_file_path", "plugin_dir"]);
        assert!(external_paths("[mysqld]\ninnodb_data_file_path=ibdata1:12M:autoextend\n", root, data, w).is_empty());
    }

    #[test]
    fn a_reported_path_is_judged_by_the_folder_it_is() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("envkit").join("mysql");
        std::fs::create_dir_all(root.join("lib").join("plugin")).unwrap();
        std::fs::create_dir_all(d.path().join("other")).unwrap();
        let s = |p: &Path| p.to_string_lossy().into_owned();
        assert!(on_disk_inside(&s(&root.join("lib").join("plugin")), &root));
        assert!(on_disk_inside(&s(&root.join("mysql-bin")), &root), "a file prefix that is no file itself");
        assert!(!on_disk_inside(&s(&d.path().join("other")), &root));
        assert!(!on_disk_inside(&s(&root.join("..").join("..").join("other")), &root));
        assert!(!on_disk_inside("lib/plugin", &root));
        // The disk of a Mac (and Windows): another spelling of the same folder. Linux: another folder.
        let cased = d.path().join("EnvKit").join("mysql");
        assert_eq!(on_disk_inside(&s(&cased.join("lib").join("plugin")), &root), cased.is_dir());
        assert_eq!(cased.is_dir(), cfg!(any(windows, target_os = "macos")));
    }

    #[test]
    fn my_ini_is_rerooted_in_any_case_on_windows() {
        let text = "[mysqld]\ndatadir=c:/EnvKit/services/mysql/11.8.9/data\nlog-error=C:\\envkit\\services\\mysql\\11.8.9\\data\\x.err\nport=3306\n";
        let out = reroot_ini(text, Path::new(r"C:\envkit\services\mysql\11.8.9"), Path::new(r"C:\envkit\services\mysql\11.8.10"), true);
        assert_eq!(out, "[mysqld]\ndatadir=C:/envkit/services/mysql/11.8.10/data\nlog-error=C:\\envkit\\services\\mysql\\11.8.10\\data\\x.err\nport=3306\n");
        let unix = reroot_ini("datadir=/a/11.8.9/data\n", Path::new("/a/11.8.9"), Path::new("/a/11.8.10"), false);
        assert_eq!(unix, "datadir=/a/11.8.10/data\n");
    }

    #[test]
    fn a_refused_option_is_found_and_commented_out() {
        assert_eq!(refused_option("2026-11-21 [ERROR] [MY-000067] [Server] unknown variable 'default_authentication_plugin=mysql_native_password'.").as_deref(), Some("default_authentication_plugin"));
        assert_eq!(refused_option("mariadbd: unknown variable 'innodb-defragment=1'").as_deref(), Some("innodb_defragment"));
        assert_eq!(refused_option("mysqld: unknown option '--expire_logs_days'").as_deref(), Some("expire_logs_days"));
        assert_eq!(refused_option("all fine"), None);
        let (text, lines) = comment_option("[mysqld]\r\nport=3306\r\nexpire-logs-days = 10\r\n# expire_logs_days=3\r\n", "expire_logs_days", "EnvKit: gone");
        assert_eq!(lines, ["expire-logs-days = 10"]);
        assert_eq!(text, "[mysqld]\r\nport=3306\r\n# EnvKit: gone: expire-logs-days = 10\r\n# expire_logs_days=3\r\n");
    }

    #[test]
    fn free_space_is_read_for_an_existing_ancestor() {
        let t = tempfile::tempdir().unwrap();
        assert!(free_bytes(&t.path().join("not").join("yet")).is_some_and(|b| b > 0));
    }

    #[test]
    fn df_output_is_read_from_its_last_line() {
        let out = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/disk3s5    482797652 391019736  91777916      82% /System/Volumes/Data\n";
        assert_eq!(parse_df(out), Some(91_777_916 * 1024));
        assert_eq!(parse_df("Filesystem 1024-blocks Used Available Capacity Mounted on\nmap auto_home 0 0 0 100% /System/Volumes/Data/home\n"), Some(0));
        assert_eq!(parse_df("garbage"), None);
        assert_eq!(parse_df(""), None);
    }

    #[test]
    fn relative_values_and_every_server_section_count() {
        let w = cfg!(windows);
        let (root, data) = if w { (PathBuf::from("C:/e/mysql/11.8.9"), PathBuf::from("C:/e/mysql/11.8.9/data")) } else { (PathBuf::from("/e/mysql/11.8.9"), PathBuf::from("/e/mysql/11.8.9/data")) };
        assert_eq!(resolve(&data, "../logs", w), resolve(&root, "logs", w));
        assert_eq!(resolve(&data, "./a/../b", w), resolve(&data, "b", w));
        let keys = |ini: &str| external_paths(ini, &root, &data, w).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        assert_eq!(keys("[mysqld]\ninnodb_log_group_home_dir=../ib_logs\n"), ["innodb_log_group_home_dir"], "a relative path that climbs out of the data folder");
        assert!(keys("[mysqld]\ninnodb_log_group_home_dir=./ib_logs\nlog-bin=binlogs/mysql-bin\n").is_empty());
        assert_eq!(keys("[mysqld]\ninnodb_directories=./a;../b\n"), ["innodb_directories"]);
        // A datadir in any server section (a newer server reads [mysqld-8.4], [mariadbd], [server]).
        assert_eq!(keys("[mysqld]\ndatadir=data\n[mariadbd]\ndatadir=../other\n"), ["datadir"]);
        assert_eq!(keys("[mysqld-8.4]\ndatadir=../other\n"), ["datadir"]);
        assert!(keys("[client]\ndatadir=../other\n").is_empty());
    }

    #[test]
    fn set_persist_paths_are_checked_too() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("8.4.3");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let elsewhere = t.path().join("elsewhere").to_string_lossy().replace('\\', "/");
        std::fs::write(data.join("mysqld-auto.cnf"), format!(r#"{{"Version": 2, "mysql_server": {{"max_connections": {{"Value": "200"}}, "mysql_server_static_options": {{"innodb_undo_directory": {{"Value": "{elsewhere}"}}}}}}}}"#)).unwrap();
        let out = external_paths("", &root, &data, cfg!(windows));
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].0, "innodb_undo_directory (SET PERSIST)");
    }

    #[test]
    fn tablespaces_outside_the_data_folder_are_named() {
        let w = cfg!(windows);
        let data = if w { PathBuf::from("C:/e/mysql/8.4.3/data") } else { PathBuf::from("/e/mysql/8.4.3/data") };
        let far = if w { "D:\\big\\shop\\orders.ibd" } else { "/big/shop/orders.ibd" };
        let rows = format!("./ibdata1\n./shop/users.ibd\n.\\undo_001\nNULL\n{}\n{far}\n", data.join("mysql.ibd").display());
        assert_eq!(outside_tablespaces(&rows, &data, w), [far]);
    }

    #[test]
    fn log_indexes_are_repointed_to_the_copy() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("11.8.9").join("data"), t.path().join("11.8.10").join("data"));
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("mysql-bin.index"), format!("{}\n{}\n", old.join("mysql-bin.000001").display(), old.join("mysql-bin.000002").display())).unwrap();
        std::fs::write(new.join("relay.index"), "./relay.000001\n").unwrap();
        assert_eq!(repoint_log_indexes(&new, &old, &new, cfg!(windows)).unwrap(), ["mysql-bin.index"]);
        assert_eq!(std::fs::read_to_string(new.join("mysql-bin.index")).unwrap(), format!("{}\n{}\n", new.join("mysql-bin.000001").display(), new.join("mysql-bin.000002").display()));
    }

    #[test]
    fn the_journal_round_trips() {
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path().to_path_buf());
        assert!(Journal::read(&data).is_none());
        let j = Journal {
            state: "copying".into(), from: "11.8.9".into(), to: "11.8.10".into(), active_at_start: "11.8.9".into(), stamp: 7, to_root: t.path().join("to"), was_running: true,
            incoming: t.path().join("to").join("data.envkit-incoming-7"), to_instance: Some(crate::databases::mysql_instances::Instance { port: 3307, autostart: true }), private_pid: Some(42),
            ..Journal::default()
        };
        j.write(&data).unwrap();
        assert_eq!(Journal::read(&data), Some(j));
        let raw = std::fs::read_to_string(Journal::path(&data)).unwrap();
        assert!(raw.contains("\"to_root\": \"to\"") && raw.contains("\"version\": 1"), "paths relative to the data folder: {raw}");
        // An older or partial file: defaults fill the rest; a broken or newer one is an error.
        std::fs::write(Journal::path(&data), r#"{"state":"copying","from":"11.8.9","to":"11.8.10","to_root":"to"}"#).unwrap();
        assert_eq!(Journal::load(&data).unwrap().unwrap().to_root, t.path().join("to"));
        std::fs::write(Journal::path(&data), "{not json").unwrap();
        assert!(Journal::load(&data).is_err() && Journal::read(&data).is_none());
        std::fs::write(Journal::path(&data), r#"{"version":9,"from":"a","to":"b","to_root":"to"}"#).unwrap();
        assert!(Journal::load(&data).unwrap_err().contains("newer EnvKit"));
        Journal::remove(&data).unwrap();
        Journal::remove(&data).unwrap();
        assert!(Journal::read(&data).is_none());
    }
    #[test]
    fn a_path_is_replaced_only_where_a_segment_ends() {
        assert_eq!(replace_bytes(b"d=/a/11.8.9/data e=/a/11.8.99/data f=/A/11.8.9", b"/a/11.8.9", b"/a/11.8.10", false), b"d=/a/11.8.10/data e=/a/11.8.99/data f=/A/11.8.9".to_vec());
        assert_eq!(replace_bytes(br#"C:\A\11.8.9""#, br"c:\a\11.8.9", b"X", true), br#"X""#.to_vec());
        // Bytes that are not UTF-8 stay as they were.
        assert_eq!(replace_bytes(&[0xff, b'/', b'a', b'\n', 0xfe], b"/a", b"/b", false), vec![0xff, b'/', b'b', b'\n', 0xfe]);
        assert_eq!(reroot_ini("x=/a/11.8.99/data\n", Path::new("/a/11.8.9"), Path::new("/a/11.8.10"), false), "x=/a/11.8.99/data\n");
    }

    #[test]
    fn included_files_are_read_into_the_checks() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("conf.d")).unwrap();
        std::fs::write(t.path().join("extra.cnf"), "[mysqld]\ninnodb_data_home_dir=/elsewhere\n").unwrap();
        std::fs::write(t.path().join("conf.d").join("b.cnf"), "[mysqld]\ninnodb_undo_directory=/undo\n").unwrap();
        std::fs::write(t.path().join("conf.d").join("skip.txt"), "[mysqld]\ndatadir=/no\n").unwrap();
        let text = expand_includes("[mysqld]\nport=3306\n!include extra.cnf\n!includedir conf.d\n!include missing.cnf\n", t.path());
        assert!(text.contains("innodb_data_home_dir=/elsewhere") && text.contains("innodb_undo_directory=/undo") && !text.contains("datadir=/no"), "{text}");
        let root = t.path().join("root");
        let outside = external_paths(&text, &root, &root.join("data"), false);
        let keys: Vec<&str> = outside.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"innodb_data_home_dir") && keys.contains(&"innodb_undo_directory"), "{outside:?}");
    }

    #[test]
    fn the_running_servers_answers_are_checked() {
        let root = Path::new("/s/11.8.9");
        let data = root.join("data");
        let vars = |v: &[(&str, &str)]| v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
        assert!(runtime_outside(&vars(&[("datadir", "/s/11.8.9/data/"), ("innodb_data_home_dir", ""), ("log_bin_basename", "/s/11.8.9/data/mysql-bin"), ("aria_log_dir_path", "NULL")]), root, &data, false).is_empty());
        let out = runtime_outside(&vars(&[("datadir", "/other/data"), ("innodb_doublewrite_dir", "/dw"), ("relay_log_basename", "/logs/relay")]), root, &data, false);
        let keys: Vec<&str> = out.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["@@datadir", "@@innodb_doublewrite_dir", "@@relay_log_basename"]);
    }

    #[test]
    fn includes_from_the_version_folder_are_named() {
        let root = Path::new("/s/11.8.9");
        let text = "[mysqld]\n!include conf/extra.cnf\n!includedir /s/11.8.9/conf.d\n!include data/in-data.cnf\n!include /etc/my-shared.cnf\n!include \"../shared.cnf\"\n";
        assert_eq!(includes_inside(text, root, &root.join("data"), false), ["conf/extra.cnf", "/s/11.8.9/conf.d"]);
    }

    #[test]
    fn a_broken_journal_still_names_its_versions() {
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path().to_path_buf());
        std::fs::write(Journal::path(&data), "{\"version\": 1, \"state\": \"upgrading\", \"from\": \"11.8.10\", \"to\": \"12.3.4\", \"to_root\": \"services/mysql/12.3.4\", \"stamp\": 7, garbage").unwrap();
        assert!(Journal::load(&data).is_err());
        assert_eq!(Journal::peek(&data), Some(Peek { from: Some("11.8.10".into()), to: Some("12.3.4".into()), stamp: Some(7), state: Some("upgrading".into()) }));
        std::fs::write(Journal::path(&data), "{not json").unwrap();
        assert_eq!(Journal::peek(&data), Some(Peek::default()));
        std::fs::remove_file(Journal::path(&data)).unwrap();
        assert_eq!(Journal::peek(&data), None);
    }

    #[test]
    fn a_tombstone_proves_a_move_ended() {
        let t = tempfile::tempdir().unwrap();
        assert!(!has_tombstone(t.path(), 7));
        write_tombstone(t.path(), 7, "finished").unwrap();
        assert!(has_tombstone(t.path(), 7) && !has_tombstone(t.path(), 8));
        assert_eq!(stamp_of(".envkit-carry-7", ".envkit-carry-"), Some(7));
        assert_eq!(stamp_of("data.envkit-original-1795", "data.envkit-original-"), Some(1795));
        assert_eq!(stamp_of(".envkit-carry-finished-7", ".envkit-carry-"), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_journal_another_program_holds_for_a_moment_is_still_read() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path().to_path_buf());
        let j = Journal { state: "copying".into(), from: "11.8.9".into(), to: "11.8.10".into(), to_root: t.path().join("to"), ..Journal::default() };
        j.write(&data).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(Journal::path(&data)).unwrap();
        let free = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            drop(lock);
        });
        assert_eq!(Journal::load(&data).unwrap().unwrap().to, "11.8.10", "a transient lock is not an unreadable journal");
        free.join().unwrap();
    }

    #[test]
    fn a_folder_used_after_the_copy_is_found() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("db")).unwrap();
        std::fs::write(t.path().join("db").join("t.ibd"), b"x").unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(changed_since(t.path(), now + 60), None);
        assert_eq!(changed_since(t.path(), now - 60), Some(t.path().join("db").join("t.ibd")));
        let f = t.path().join("gone");
        remove_file_retry(&f).unwrap();
        std::fs::write(&f, b"x").unwrap();
        remove_file_retry(&f).unwrap();
        assert!(!f.exists());
    }

    #[test]
    fn the_servers_error_code_is_read() {
        assert_eq!(error_code("ERROR 1045 (28000): Access denied for user 'root'@'localhost'"), Some(1045));
        assert_eq!(error_code("mysql: [Warning] x\nERROR 1193 (HY000) at line 1: Unknown system variable 'aria_log_dir_path'"), Some(1193));
        assert_eq!(error_code("Access denied, but no code"), None);
        assert_eq!(error_code("ERROR 2003 (HY000): Can't connect"), Some(2003));
    }

    #[test]
    fn a_failed_copy_never_takes_an_existing_name() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(unique_failed_name(t.path(), 5), t.path().join("data.envkit-failed-5"));
        std::fs::create_dir(t.path().join("data.envkit-failed-5")).unwrap();
        assert_eq!(unique_failed_name(t.path(), 5), t.path().join("data.envkit-failed-5-2"));
        std::fs::create_dir(t.path().join("data.envkit-failed-5-2")).unwrap();
        assert_eq!(unique_failed_name(t.path(), 5), t.path().join("data.envkit-failed-5-3"));
        assert_eq!(copy_marker(5), ".envkit-carry-5");
    }
}
