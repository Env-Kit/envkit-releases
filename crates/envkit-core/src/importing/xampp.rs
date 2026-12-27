//! XAMPP detection (Windows), following the Electron app's `src/engine/xampp.ts`.
//! Mirrors Laragon's importer for the other big legacy stack.
//!
//! XAMPP's on-disk layout is flat — one of everything, no version folders:
//!  - `<root>\htdocs\<project>` are the sites. XAMPP ships its own welcome pages
//!    there too (`dashboard`, `img`, `webalizer`, `xampp`), which are skipped.
//!  - `<root>\php\php.ini` is the single PHP config; `readme_en.txt` names the
//!    bundled PHP / MariaDB versions ("+ PHP 8.2.12 (VS16 …)").
//!  - `<root>\mysql\bin\my.ini` declares `datadir="C:/xampp/mysql/data"` (forward
//!    slashes, quoted). XAMPP has bundled MariaDB since 2015, and that data dir
//!    also holds phpMyAdmin's own `phpmyadmin` storage schema — not user data.
//!  - `<root>\apache\conf\extra\httpd-vhosts.conf` holds the virtual hosts users
//!    add for custom hostnames (`shop.local`) or projects outside htdocs.
//!
//! The database move itself is logical (dump from XAMPP's own mysqld, import into
//! EnvKit's server) — see `xampp_db.rs`. macOS XAMPP (/Applications/XAMPP) is not
//! handled here yet. The binary names (`mysqld.exe`…) stay literal on every OS so
//! tests can build fake installs anywhere.
//!
//! Paths are strings, spelled the way Electron's `path` would spell them: the
//! Apache config parser takes a [`PathApi`] (Win32 in tests, the host's in
//! [`detect_xampp`]), everything that touches the disk uses the host's flavour.

use std::path::Path;

use serde::Serialize;
use serde_json::{json, Value};

use crate::base::winpath::PathApi;

pub const XAMPP_DEFAULT_ROOT: &str = "C:\\xampp";

/// XAMPP's own htdocs pages — never a user's project. Compared lower-case.
pub const XAMPP_BUILTIN_HTDOCS: &[&str] =
    &["dashboard", "img", "webalizer", "xampp", "restricted", "forbidden", "cgi-bin"];

/// XAMPP-owned schemas in its data dir (phpMyAdmin configuration storage).
const XAMPP_SYSTEM_SCHEMAS: &[&str] = &["phpmyadmin"];

/// Where XAMPP users stop its MySQL, for the "stop it and retry" notes
/// (orchestrator.ts `claimMysqlPortForImport`'s default for the XAMPP label).
pub const XAMPP_STOP_WHERE: &str = "the XAMPP Control Panel";

/// Thrown by `migrateFromXampp` for a folder that is not XAMPP. No path in it:
/// a rejected IPC call reaches error telemetry.
pub const XAMPP_NOT_FOUND: &str = "XAMPP was not found in that folder. Pick the folder XAMPP is installed in.";

// ─── Laragon pieces ─────────────────────────────────────────────────────────

pub use crate::importing::laragon::{DbEngineFamily, LaragonDbInfo};
#[allow(unused_imports)]
pub(crate) use crate::importing::laragon::{decode_db_name, read_ini_value};

/// User (non-system) database names inside a data dir, decoded.
pub(crate) fn list_user_databases(data_dir: &str) -> Vec<String> {
    crate::importing::laragon::list_user_databases(std::path::Path::new(data_dir))
}

// ─── Shapes returned to the UI ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XamppVhost {
    /// Primary hostname; empty when the block has none (or only `localhost`).
    pub server_name: String,
    pub aliases: Vec<String>,
    pub doc_root: String,
    pub ports: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XamppSite {
    pub name: String,
    pub root: String,
    /// Custom hostname from a vhost; `None` → EnvKit's default `<name>.test`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XamppPhpInfo {
    /// Bundled PHP version from readme_en.txt (or just the major, from php<N>ts.dll).
    pub version: Option<String>,
    pub ini: Option<String>,
    /// Extensions php.ini loads (`extension=` / `zend_extension=`), normalized names.
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XamppInfo {
    pub root: String,
    pub found: bool,
    pub htdocs: Option<String>,
    /// Project folder NAMES under htdocs (XAMPP's own pages excluded).
    pub projects: Vec<String>,
    /// Virtual hosts from apache\conf\extra\httpd-vhosts.conf (custom hostnames).
    pub vhosts: Vec<XamppVhost>,
    /// What an import registers: every vhost, then each htdocs project no vhost covers.
    pub sites: Vec<XamppSite>,
    pub php: XamppPhpInfo,
    /// Same shape as Laragon's, so the shared dump pipeline takes it as-is.
    pub db: LaragonDbInfo,
}

// ─── Small helpers shared with wamp.rs ──────────────────────────────────────

/// Node's `process.platform` for this build (`win32`, `darwin`, `linux`).
pub fn host_platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

pub(crate) fn exists(p: &str) -> bool {
    Path::new(p).exists()
}

pub(crate) fn read_text(file: &str) -> Option<String> {
    std::fs::read(file).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

pub(crate) fn first_existing(candidates: &[&str]) -> Option<String> {
    candidates.iter().find(|c| exists(c)).map(|c| c.to_string())
}

/// Host-flavoured `path.join`.
pub(crate) fn njoin(parts: &[&str]) -> String {
    PathApi::native().join(parts)
}

/// `localeCompare`-like order for folder names: case-insensitive first, then
/// the original spelling, so `Dashboard2` sorts between `blog` and `shop`.
pub(crate) fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| b.cmp(a))
}

/// Directory names (no dotfolders) under `dir`, sorted with [`locale_cmp`],
/// leaving out `builtin` (compared lower-case).
pub(crate) fn list_project_dirs(dir: &str, builtin: &[&str]) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .filter(|n| !builtin.contains(&n.to_lowercase().as_str()))
        .collect();
    names.sort_by(|a, b| locale_cmp(a, b));
    names
}

/// Lines of a body split like JS `split(/\r?\n/)`.
pub(crate) fn split_lines(body: &str) -> impl Iterator<Item = &str> {
    body.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l))
}

/// Case-insensitive ASCII prefix strip.
pub(crate) fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &s[prefix.len()..])
}

/// `^[a-z]+://` (case-insensitive) removed, then `:\d+$` removed.
pub(crate) fn strip_scheme_and_port(s: &str) -> &str {
    let mut v = s;
    if let Some(idx) = v.find("://") {
        if idx > 0 && v[..idx].chars().all(|c| c.is_ascii_alphabetic()) {
            v = &v[idx + 3..];
        }
    }
    if let Some(idx) = v.rfind(':') {
        let digits = &v[idx + 1..];
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            v = &v[..idx];
        }
    }
    v
}

// ─── Detection ──────────────────────────────────────────────────────────────

/// Where to look for XAMPP without asking: `X:\xampp` on every drive letter,
/// C first. Windows only (`platform` is Node's `process.platform`; pass
/// [`host_platform`]) — the macOS layout is a follow-up.
pub fn xampp_candidate_roots(platform: &str) -> Vec<String> {
    if platform != "win32" {
        return Vec::new();
    }
    ('C'..='Z').map(|d| format!("{d}:\\xampp")).collect()
}

/// An htdocs folder plus at least one of XAMPP's own binaries.
pub fn looks_like_xampp(root: &str) -> bool {
    if !exists(&njoin(&[root, "htdocs"])) {
        return false;
    }
    [njoin(&[root, "xampp-control.exe"]), njoin(&[root, "php", "php.exe"]), njoin(&[root, "mysql", "bin", "mysqld.exe"])]
        .iter()
        .any(|p| exists(p))
}

/// First candidate that is a real XAMPP install, or `None`. Never fails: an
/// unreadable drive (disconnected network share…) reads as "not here".
pub fn find_xampp_root(candidates: &[String]) -> Option<String> {
    candidates.iter().find(|c| looks_like_xampp(c)).cloned()
}

/// Project folders under htdocs: directories, no dotfolders, no XAMPP pages.
pub fn list_xampp_projects(htdocs: &str) -> Vec<String> {
    list_project_dirs(htdocs, XAMPP_BUILTIN_HTDOCS)
}

/// `parseHttpdVhosts`' options.
#[derive(Default)]
pub struct ParseVhostsOptions<'a> {
    /// XAMPP's htdocs; default `<serverRoot>\..\htdocs`. A vhost serving it is skipped.
    pub htdocs: Option<String>,
    /// Path flavour of the paths in the file — Win32 (the default) for a real XAMPP.
    pub path_api: Option<PathApi>,
    /// Rewrites a DocumentRoot value (unquoted, `${SRVROOT}` already expanded)
    /// before it is resolved — WampServer uses it for `${INSTALL_DIR}` and for an
    /// install that moved since the file was written.
    pub expand: Option<&'a dyn Fn(&str) -> String>,
}

fn unquote(value: &str) -> &str {
    let v = value.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        &v[1..v.len() - 1]
    } else {
        v
    }
}

/// Normalize a config path to `api`'s form, resolving it against `base`.
fn resolve_config_path(raw: &str, base: &str, api: PathApi) -> String {
    api.resolve(&[base, &api.to_sep(raw)])
}

/// `https://Shop.local:443` → `shop.local`.
fn host_from_server_name(raw: &str) -> String {
    strip_scheme_and_port(unquote(raw)).trim().to_lowercase()
}

fn ports_from_addresses(addresses: &str) -> Vec<u32> {
    let mut ports: Vec<u32> = Vec::new();
    for token in addresses.split_whitespace() {
        let port = token
            .rfind(':')
            .map(|i| &token[i + 1..])
            .filter(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit()))
            .and_then(|d| d.parse::<u32>().ok())
            .unwrap_or(80);
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    if ports.is_empty() {
        vec![80]
    } else {
        ports
    }
}

struct RawBlock {
    ports: Vec<u32>,
    server_name: String,
    aliases: Vec<String>,
    doc_root: Option<String>,
}

fn same_path(a: &str, b: &str, api: PathApi) -> bool {
    api.resolve(&[a]).to_lowercase() == api.resolve(&[b]).to_lowercase()
}

/// `${SRVROOT}` (any case) replaced by `server_root`.
fn expand_srvroot(value: &str, server_root: &str) -> String {
    const VAR: &str = "${srvroot}";
    let lower = value.to_lowercase();
    let mut out = String::new();
    let mut i = 0;
    while let Some(off) = lower.get(i..).and_then(|s| s.find(VAR)) {
        out.push_str(&value[i..i + off]);
        out.push_str(server_root);
        i += off + VAR.len();
    }
    out.push_str(&value[i..]);
    out
}

fn is_dummy_host(name: &str) -> bool {
    matches!(name.to_lowercase().as_str(), "dummy-host.example.com" | "dummy-host2.example.com")
}

/// `^(localhost|127\.0\.0\.1|\[?::1\]?)$`, case-insensitive.
fn is_local_only_host(name: &str) -> bool {
    let n = name.to_lowercase();
    if n == "localhost" || n == "127.0.0.1" {
        return true;
    }
    let n = n.strip_prefix('[').unwrap_or(&n);
    let n = n.strip_suffix(']').unwrap_or(n);
    n == "::1"
}

/// The `<VirtualHost …>` opener's addresses (`^<VirtualHost\s+([^>]*)>`, any case).
pub(crate) fn virtualhost_open(line: &str) -> Option<&str> {
    let rest = strip_prefix_ci(line, "<VirtualHost")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let end = rest.find('>')?;
    Some(&rest[..end])
}

pub(crate) fn is_virtualhost_close(line: &str) -> bool {
    strip_prefix_ci(line, "</VirtualHost>").is_some()
}

/// `^(\w+)\s+(.+)$` → `(key, value)`.
fn directive(line: &str) -> Option<(&str, &str)> {
    let end = line.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
    if end == 0 {
        return None;
    }
    let rest = &line[end..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let value = rest.trim_start();
    if value.is_empty() {
        return None;
    }
    Some((&line[..end], value))
}

/// Parse an Apache httpd-vhosts.conf into the virtual hosts it defines. Comment
/// lines (the stock file's `##<VirtualHost …>` examples) are ignored. Blocks for
/// the same ServerName (typically `*:80` + `*:443`) merge into one vhost.
pub fn parse_httpd_vhosts(body: &str, server_root: &str, opts: &ParseVhostsOptions<'_>) -> Vec<XamppVhost> {
    let api = opts.path_api.unwrap_or(PathApi::Win32);
    let htdocs = opts.htdocs.clone().unwrap_or_else(|| api.join(&[&api.dirname(server_root), "htdocs"]));
    let mut blocks: Vec<RawBlock> = Vec::new();
    let mut current: Option<RawBlock> = None;

    for raw_line in split_lines(body) {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(addresses) = virtualhost_open(line) {
            current = Some(RawBlock {
                ports: ports_from_addresses(addresses),
                server_name: String::new(),
                aliases: Vec::new(),
                doc_root: None,
            });
            continue;
        }
        if is_virtualhost_close(line) {
            if let Some(block) = current.take() {
                blocks.push(block);
            }
            continue;
        }
        let Some(block) = current.as_mut() else { continue };
        let Some((key, value)) = directive(line) else { continue };
        match key.to_lowercase().as_str() {
            "servername" => block.server_name = host_from_server_name(value),
            "serveralias" => {
                for alias in value.split_whitespace() {
                    let host = host_from_server_name(alias);
                    if !host.is_empty() && !block.aliases.contains(&host) {
                        block.aliases.push(host);
                    }
                }
            }
            "documentroot" => {
                let with_srv_root = expand_srvroot(unquote(value), server_root);
                let expanded = match opts.expand {
                    Some(f) => f(&with_srv_root),
                    None => with_srv_root,
                };
                block.doc_root = Some(resolve_config_path(&expanded, server_root, api));
            }
            _ => {}
        }
    }

    let mut merged: Vec<(String, XamppVhost)> = Vec::new();
    for block in blocks {
        let Some(doc_root) = block.doc_root else { continue };
        if is_dummy_host(&block.server_name) {
            continue;
        }
        // The catch-all people add for http://localhost/ serves htdocs itself.
        if same_path(&doc_root, &htdocs, api) {
            continue;
        }
        let server_name = if is_local_only_host(&block.server_name) { String::new() } else { block.server_name };
        let key = if server_name.is_empty() { format!("root:{}", doc_root.to_lowercase()) } else { server_name.clone() };
        if let Some((_, existing)) = merged.iter_mut().find(|(k, _)| *k == key) {
            for p in block.ports {
                if !existing.ports.contains(&p) {
                    existing.ports.push(p);
                }
            }
            for a in block.aliases {
                if !existing.aliases.contains(&a) {
                    existing.aliases.push(a);
                }
            }
            continue;
        }
        merged.push((key, XamppVhost { server_name, aliases: block.aliases, doc_root, ports: block.ports }));
    }
    merged.into_iter().map(|(_, v)| v).collect()
}

/// A vhost serving a framework's `public/` maps to the project folder above it:
/// EnvKit detects the framework there and points its own docroot at public/.
fn project_root_for_doc_root(doc_root: &str) -> String {
    let api = PathApi::native();
    if api.basename(doc_root).to_lowercase() != "public" {
        return doc_root.to_string();
    }
    let parent = api.dirname(doc_root);
    let is_project = exists(&njoin(&[&parent, "artisan"])) || exists(&njoin(&[&parent, "composer.json"]));
    if is_project {
        parent
    } else {
        doc_root.to_string()
    }
}

/// The site name for a vhost: its folder, or — when that folder is a bare
/// `public/` that stayed the root (no framework above it) — the folder above
/// it, or the ServerName's first label when that folder is htdocs itself.
/// Otherwise every such vhost would be named `public` and all but the first
/// would collide.
fn vhost_site_name(root: &str, server_name: &str, htdocs: &str) -> String {
    let api = PathApi::native();
    let base = api.basename(root);
    if base.to_lowercase() != "public" {
        return base;
    }
    let parent_dir = api.dirname(root);
    let parent = api.basename(&parent_dir);
    let parent_is_htdocs = api.resolve(&[&parent_dir]).to_lowercase() == api.resolve(&[htdocs]).to_lowercase();
    if !parent.is_empty() && !parent_is_htdocs {
        return parent;
    }
    // `*.shop.local` → `shop`: the first label that is a usable name.
    server_name
        .split('.')
        .find(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .map(str::to_string)
        .unwrap_or(base)
}

/// The sites an import would register: one per vhost, then one per htdocs
/// project no vhost already covers. Folders missing on disk are left out.
pub fn xampp_sites(htdocs: &str, vhosts: &[XamppVhost], projects: &[String]) -> Vec<XamppSite> {
    let api = PathApi::native();
    let mut sites: Vec<XamppSite> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut vhost_roots: Vec<String> = Vec::new();

    for vhost in vhosts {
        let root = project_root_for_doc_root(&vhost.doc_root);
        let key = api.resolve(&[&root]).to_lowercase();
        if seen.contains(&key) || !exists(&root) {
            continue;
        }
        seen.push(key);
        vhost_roots.push(root.clone());
        sites.push(XamppSite {
            name: vhost_site_name(&root, &vhost.server_name, htdocs),
            root,
            hostname: (!vhost.server_name.is_empty()).then(|| vhost.server_name.clone()),
            aliases: vhost.aliases.clone(),
        });
    }

    for project in projects {
        let root = njoin(&[htdocs, project]);
        let key = api.resolve(&[&root]).to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        let root_lower = root.to_lowercase();
        if vhost_roots.iter().any(|vr| api.is_inside(&vr.to_lowercase(), &root_lower)) {
            continue;
        }
        seen.push(key);
        sites.push(XamppSite { name: project.clone(), root, hostname: None, aliases: Vec::new() });
    }
    sites
}

/// One `extension=` / `zend_extension=` line's value (the TS
/// `EXTENSION_LINE_RE`), or `None` for any other line.
fn extension_line_value(line: &str) -> Option<&str> {
    let s = line.trim_start_matches([' ', '\t']);
    let s = strip_prefix_ci(s, "zend_").unwrap_or(s);
    let s = strip_prefix_ci(s, "extension")?;
    let s = s.trim_start_matches([' ', '\t']).strip_prefix('=')?;
    let s = s.trim_start_matches([' ', '\t']);
    let s = s.strip_prefix('"').unwrap_or(s);
    let end = s.find(['"', '\r', '\n', ';']).unwrap_or(s.len());
    let value = s[..end].trim_end_matches([' ', '\t']);
    if value.is_empty() {
        return None;
    }
    let rest = &s[end..];
    let rest = rest.strip_prefix('"').unwrap_or(rest).trim_start_matches([' ', '\t']);
    (rest.is_empty() || rest.starts_with(';')).then_some(value)
}

/// Extensions an ini loads, as bare lower-case names: `extension=bz2`,
/// `extension=php_bz2.dll`, `zend_extension="C:\xampp\php\ext\php_xdebug.dll"`
/// → `bz2`, `bz2`, `xdebug`. Commented lines are ignored; CRLF bodies are fine.
pub fn parse_php_ini_extensions(body: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in split_lines(body) {
        let Some(value) = extension_line_value(line) else { continue };
        let file = value.trim().rsplit(['\\', '/']).next().unwrap_or("");
        let lower = file.to_lowercase();
        let stem = lower.strip_suffix(".dll").or_else(|| lower.strip_suffix(".so")).unwrap_or(&lower);
        let name = stem.strip_prefix("php_").unwrap_or(stem).to_string();
        let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if valid && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The bundled database from readme_en.txt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct XamppReadmeDb {
    pub family: DbEngineFamily,
    pub version: String,
}

/// PHP + database versions from XAMPP's readme_en.txt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct XamppReadme {
    pub php: Option<String>,
    pub db: Option<XamppReadmeDb>,
}

/// `\d+\.\d+\.\d+` at the start of `s`.
fn leading_semver(s: &str) -> Option<String> {
    let mut parts = 0;
    let mut end = 0;
    let bytes = s.as_bytes();
    loop {
        let start = end;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == start {
            return None;
        }
        parts += 1;
        if parts == 3 {
            return Some(s[..end].to_string());
        }
        if end < bytes.len() && bytes[end] == b'.' {
            end += 1;
        } else {
            return None;
        }
    }
}

/// `^[ \t]*\+[ \t]*<name>[ \t]+(\d+\.\d+\.\d+)` on one line, `name` any case.
fn readme_version(line: &str, name: &str) -> Option<String> {
    let s = line.trim_start_matches([' ', '\t']).strip_prefix('+')?;
    let s = strip_prefix_ci(s.trim_start_matches([' ', '\t']), name)?;
    if !s.starts_with([' ', '\t']) {
        return None;
    }
    leading_semver(s.trim_start_matches([' ', '\t']))
}

/// PHP + database versions from XAMPP's readme_en.txt ("  + PHP 8.2.12 (…)").
pub fn parse_xampp_readme(body: &str) -> XamppReadme {
    let lines: Vec<&str> = body.split(['\r', '\n']).collect();
    let php = lines.iter().find_map(|l| readme_version(l, "PHP"));
    let db = lines.iter().find_map(|l| {
        if let Some(v) = readme_version(l, "MariaDB") {
            return Some(XamppReadmeDb { family: DbEngineFamily::Mariadb, version: v });
        }
        readme_version(l, "MySQL").map(|v| XamppReadmeDb { family: DbEngineFamily::Mysql, version: v })
    });
    XamppReadme { php, db }
}

/// `php<N>.dll` / `php<N>ts.dll` (any case) → `N`.
fn php_major_from_dll(file: &str) -> Option<String> {
    let lower = file.to_lowercase();
    let rest = lower.strip_prefix("php")?.strip_suffix(".dll")?;
    let rest = rest.strip_suffix("ts").unwrap_or(rest);
    (!rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())).then(|| rest.to_string())
}

fn detect_xampp_php(root: &str, readme_php: Option<String>) -> XamppPhpInfo {
    let php_dir = njoin(&[root, "php"]);
    if !exists(&php_dir) {
        return XamppPhpInfo::default();
    }
    let mut version = readme_php;
    if version.is_none() {
        // No readme (hand-trimmed install): the runtime DLL still names the major.
        let mut files: Vec<String> = std::fs::read_dir(&php_dir)
            .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        files.sort();
        version = files.iter().find_map(|f| php_major_from_dll(f));
    }
    let ini = first_existing(&[&njoin(&[&php_dir, "php.ini"])]);
    let extensions = ini.as_deref().and_then(read_text).map(|b| parse_php_ini_extensions(&b)).unwrap_or_default();
    XamppPhpInfo { version, ini, extensions }
}

fn detect_xampp_db(root: &str, readme_db: Option<XamppReadmeDb>) -> LaragonDbInfo {
    let api = PathApi::native();
    let mysql_root = njoin(&[root, "mysql"]);
    let bin_dir = njoin(&[&mysql_root, "bin"]);
    if !exists(&bin_dir) {
        return LaragonDbInfo::default();
    }

    let mut data_dir: Option<String> = None;
    if let Some(my_ini) = read_text(&njoin(&[&bin_dir, "my.ini"])) {
        if let Some(declared) = read_ini_value(&my_ini, "datadir") {
            data_dir = Some(api.resolve(&[&api.to_sep(&declared)]));
        }
    }
    if !data_dir.as_deref().is_some_and(exists) {
        data_dir = first_existing(&[&njoin(&[&mysql_root, "data"])]);
    }
    let mysqld = first_existing(&[&njoin(&[&bin_dir, "mysqld.exe"])]);
    let Some(data_dir) = data_dir else {
        return LaragonDbInfo { bin_dir: Some(bin_dir), mysqld, ..LaragonDbInfo::default() };
    };

    // A MySQL 8 data dictionary is the only thing that says "not MariaDB"; every
    // XAMPP since 2015 ships MariaDB, so that is the default when unsure.
    let mysql8 = exists(&njoin(&[&data_dir, "mysql.ibd"])) || exists(&njoin(&[&data_dir, "#innodb_redo"]));
    let family = match &readme_db {
        Some(db) => db.family,
        None if mysql8 => DbEngineFamily::Mysql,
        None => DbEngineFamily::Mariadb,
    };
    let databases = list_user_databases(&data_dir)
        .into_iter()
        .filter(|db| !XAMPP_SYSTEM_SCHEMAS.contains(&db.to_lowercase().as_str()))
        .collect();

    LaragonDbInfo {
        version: readme_db.map(|d| d.version),
        family,
        mysqld,
        mysqldump: first_existing(&[&njoin(&[&bin_dir, "mysqldump.exe"])]),
        client: first_existing(&[&njoin(&[&bin_dir, "mysql.exe"]), &njoin(&[&bin_dir, "mariadb.exe"])]),
        data_dir: Some(data_dir),
        bin_dir: Some(bin_dir),
        databases,
    }
}

/// Detect everything we can about an XAMPP install: projects, PHP, database.
/// `root` `None` (or blank) = the first drive with an `xampp` folder, else
/// `C:\xampp`.
pub fn detect_xampp(root: Option<&str>) -> XamppInfo {
    let base = root
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .or_else(|| find_xampp_root(&xampp_candidate_roots(host_platform())))
        .unwrap_or_else(|| XAMPP_DEFAULT_ROOT.to_string());
    if !looks_like_xampp(&base) {
        return XamppInfo {
            root: base,
            found: false,
            htdocs: None,
            projects: Vec::new(),
            vhosts: Vec::new(),
            sites: Vec::new(),
            php: XamppPhpInfo::default(),
            db: LaragonDbInfo::default(),
        };
    }
    let htdocs = njoin(&[&base, "htdocs"]);
    let readme = parse_xampp_readme(&read_text(&njoin(&[&base, "readme_en.txt"])).unwrap_or_default());
    let projects = list_xampp_projects(&htdocs);
    let server_root = njoin(&[&base, "apache"]);
    let vhosts = read_text(&njoin(&[&server_root, "conf", "extra", "httpd-vhosts.conf"]))
        .map(|body| {
            let opts = ParseVhostsOptions {
                htdocs: Some(htdocs.clone()),
                path_api: Some(PathApi::native()),
                expand: None,
            };
            parse_httpd_vhosts(&body, &server_root, &opts)
        })
        .unwrap_or_default();
    let sites = xampp_sites(&htdocs, &vhosts, &projects);
    XamppInfo {
        php: detect_xampp_php(&base, readme.php),
        db: detect_xampp_db(&base, readme.db),
        root: base,
        found: true,
        htdocs: Some(htdocs),
        projects,
        vhosts,
        sites,
    }
}

/// The `import.xampp` analytics payload — counts and a flag, never names or paths.
pub fn xampp_import_event(added: &[String], databases: &[String], ok: bool) -> Value {
    json!({ "sites": added.len(), "databases": databases.len(), "ok": ok })
}

/// The import's first progress line (`migrateFromXampp`):
/// `Detected XAMPP: 3 site(s) · PHP 8.2.12 · mariadb 10.4.32`.
pub fn xampp_detected_line(info: &XamppInfo) -> String {
    let mut line = format!(
        "Detected XAMPP: {} site(s) · PHP {}",
        info.sites.len(),
        info.php.version.as_deref().unwrap_or("?")
    );
    if let Some(v) = &info.db.version {
        line.push_str(&format!(" · {} {v}", info.db.family.as_str()));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(file: &str, body: &str) {
        let p = Path::new(file);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    fn crlf(lines: &[&str]) -> String {
        format!("{}\r\n", lines.join("\r\n"))
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// The php.ini shape XAMPP 8.2 ships (CRLF, commented defaults, extension_dir).
    fn xampp_php_ini() -> String {
        crlf(&[
            "[PHP]",
            "extension_dir=\"C:\\xampp\\php\\ext\"",
            "extension=bz2",
            "extension=curl",
            ";extension=ffi",
            "extension=fileinfo",
            ";extension=ldap",
            "extension=mysqli",
            "extension=php_pdo_mysql.dll",
            "extension = \"php_gd.dll\" ; image functions",
            "   ;zend_extension=opcache",
            "[XDebug]",
            "zend_extension=\"C:\\xampp\\php\\ext\\php_xdebug.dll\"",
        ])
    }

    fn xampp_readme() -> String {
        crlf(&[
            "###### ApacheFriends XAMPP Version 8.2.12 ######",
            "",
            "  + Apache 2.4.58",
            "  + MariaDB 10.4.32",
            "  + PHP 8.2.12 (VS16 X86 64bit thread safe) + PEAR",
            "  + phpMyAdmin 5.2.1",
        ])
    }

    /// A minimal but faithful XAMPP tree under a temp root.
    fn fake_xampp(tmp: &tempfile::TempDir, my_ini_data_dir: Option<&str>) -> String {
        let root = s(tmp.path());
        let j = |parts: &[&str]| {
            let mut all = vec![root.as_str()];
            all.extend_from_slice(parts);
            njoin(&all)
        };
        write(&j(&["xampp-control.exe"]), "");
        write(&j(&["readme_en.txt"]), &xampp_readme());
        for builtin in ["dashboard", "img", "webalizer", "xampp"] {
            write(&j(&["htdocs", builtin, "index.html"]), "");
        }
        write(&j(&["htdocs", "index.php"]), "");
        write(&j(&["htdocs", "shop", "index.php"]), "");
        write(&j(&["htdocs", "blog", "wp-config.php"]), "");
        write(&j(&["htdocs", ".git", "HEAD"]), "");
        write(&j(&["php", "php.exe"]), "");
        write(&j(&["php", "php8ts.dll"]), "");
        write(&j(&["php", "php.ini"]), &xampp_php_ini());
        let data_dir = j(&["mysql", "data"]);
        for db in ["mysql", "performance_schema", "phpmyadmin", "test", "shop", "my@002dblog"] {
            fs::create_dir_all(njoin(&[&data_dir, db])).unwrap();
        }
        write(&njoin(&[&data_dir, "aria_log_control"]), "");
        for exe in ["mysqld.exe", "mysqldump.exe", "mysql.exe"] {
            write(&j(&["mysql", "bin", exe]), "");
        }
        let declared = my_ini_data_dir.unwrap_or(&data_dir).replace('\\', "/");
        write(
            &j(&["mysql", "bin", "my.ini"]),
            &crlf(&[
                "[client]",
                "port=3306",
                "[mysqld]",
                "port=3306",
                &format!("datadir=\"{declared}\""),
                "innodb_log_file_size=5M",
            ]),
        );
        root
    }

    const SERVER_ROOT: &str = "C:\\xampp\\apache";

    fn win() -> ParseVhostsOptions<'static> {
        ParseVhostsOptions::default()
    }

    /// XAMPP 8.2's stock apache\conf\extra\httpd-vhosts.conf (CRLF, examples commented out).
    fn stock_vhosts() -> String {
        crlf(&[
            "# Virtual Hosts",
            "#",
            "# Required modules: mod_log_config",
            "",
            "##NameVirtualHost *:80",
            "#",
            "# VirtualHost example:",
            "##<VirtualHost *:80>",
            "    ##ServerAdmin webmaster@dummy-host.example.com",
            "    ##DocumentRoot \"C:/xampp/htdocs/dummy-host.example.com\"",
            "    ##ServerName dummy-host.example.com",
            "    ##ServerAlias www.dummy-host.example.com",
            "    ##ErrorLog \"logs/dummy-host.example.com-error.log\"",
            "##</VirtualHost>",
            "",
            "##<VirtualHost *:80>",
            "    ##DocumentRoot \"C:/xampp/htdocs/dummy-host2.example.com\"",
            "    ##ServerName dummy-host2.example.com",
            "##</VirtualHost>",
        ])
    }

    #[test]
    fn vhosts_stock_file_has_none() {
        assert!(parse_httpd_vhosts(&stock_vhosts(), SERVER_ROOT, &win()).is_empty());
    }

    #[test]
    fn vhosts_merge_80_and_443_blocks_of_one_server_name() {
        let body = crlf(&[
            "<VirtualHost *:80>",
            "    documentroot \"C:/xampp/htdocs/shop\"",
            "    ServerName shop.local",
            "    ServerAlias www.shop.local api.shop.local",
            "</VirtualHost>",
            "<VirtualHost *:443>",
            "    DocumentRoot \"C:/xampp/htdocs/other\"",
            "    ServerName shop.local",
            "    ServerAlias admin.shop.local",
            "    SSLEngine on",
            "</VirtualHost>",
        ]);
        assert_eq!(
            parse_httpd_vhosts(&body, SERVER_ROOT, &win()),
            vec![XamppVhost {
                server_name: "shop.local".into(),
                aliases: vec!["www.shop.local".into(), "api.shop.local".into(), "admin.shop.local".into()],
                doc_root: "C:\\xampp\\htdocs\\shop".into(),
                ports: vec![80, 443],
            }]
        );
    }

    #[test]
    fn vhosts_skip_uncommented_stock_examples() {
        let body = crlf(&[
            "<VirtualHost *:80>",
            "    DocumentRoot \"C:/xampp/htdocs/dummy-host.example.com\"",
            "    ServerName dummy-host.example.com",
            "</VirtualHost>",
            "<VirtualHost *:80>",
            "    DocumentRoot \"C:/xampp/htdocs/dummy-host2.example.com\"",
            "    ServerName dummy-host2.example.com",
            "</VirtualHost>",
        ]);
        assert!(parse_httpd_vhosts(&body, SERVER_ROOT, &win()).is_empty());
    }

    #[test]
    fn vhosts_skip_block_without_document_root() {
        let body = crlf(&["<VirtualHost *:80>", "    ServerName nodocroot.local", "</VirtualHost>"]);
        assert!(parse_httpd_vhosts(&body, SERVER_ROOT, &win()).is_empty());
    }

    #[test]
    fn vhosts_resolve_relative_and_driveless_document_roots() {
        let body = crlf(&[
            "<VirtualHost *:80>",
            "    DocumentRoot htdocs/app",
            "    ServerName app.local",
            "</VirtualHost>",
            "<VirtualHost *:80>",
            "    DocumentRoot \"/xampp/htdocs/legacy\"",
            "    ServerName legacy.local",
            "</VirtualHost>",
        ]);
        let roots: Vec<String> = parse_httpd_vhosts(&body, SERVER_ROOT, &win()).into_iter().map(|v| v.doc_root).collect();
        assert_eq!(roots, vec!["C:\\xampp\\apache\\htdocs\\app", "C:\\xampp\\htdocs\\legacy"]);
    }

    #[test]
    fn vhosts_skip_localhost_catch_all_serving_htdocs() {
        let body = crlf(&[
            "<VirtualHost *:80>",
            "    DocumentRoot \"C:/xampp/htdocs/\"",
            "    ServerName localhost",
            "</VirtualHost>",
        ]);
        assert!(parse_httpd_vhosts(&body, SERVER_ROOT, &win()).is_empty());
    }

    #[test]
    fn vhosts_scheme_port_srvroot_and_local_only_names() {
        let body = crlf(&[
            "<VirtualHost 127.0.0.1:8080 *:8443>",
            "    ServerName https://Shop.Local:443",
            "    ServerAlias \"WWW.shop.local\" www.shop.local",
            "    DocumentRoot \"${SRVROOT}/../sites/shop\"",
            "</VirtualHost>",
            "<VirtualHost *>",
            "    ServerName [::1]",
            "    DocumentRoot D:/elsewhere",
            "</VirtualHost>",
        ]);
        let v = parse_httpd_vhosts(&body, SERVER_ROOT, &win());
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].server_name, "shop.local");
        assert_eq!(v[0].aliases, vec!["www.shop.local"]);
        assert_eq!(v[0].doc_root, "C:\\xampp\\sites\\shop");
        assert_eq!(v[0].ports, vec![8080, 8443]);
        assert_eq!(v[1].server_name, "");
        assert_eq!(v[1].doc_root, "D:\\elsewhere");
        assert_eq!(v[1].ports, vec![80]);
    }

    #[test]
    fn vhosts_json_uses_the_ts_field_names() {
        let v = XamppVhost { server_name: "a".into(), aliases: vec![], doc_root: "r".into(), ports: vec![80] };
        assert_eq!(
            serde_json::to_value(&v).unwrap(),
            json!({ "serverName": "a", "aliases": [], "docRoot": "r", "ports": [80] })
        );
        let site = XamppSite { name: "n".into(), root: "r".into(), hostname: None, aliases: vec![] };
        assert_eq!(serde_json::to_value(&site).unwrap(), json!({ "name": "n", "root": "r", "aliases": [] }));
        let db = serde_json::to_value(LaragonDbInfo::default()).unwrap();
        assert_eq!(db["family"], "unknown");
        assert!(db.get("dataDir").is_some() && db.get("binDir").is_some());
    }

    #[test]
    fn sites_register_laravel_project_folder_once() {
        let tmp = tempfile::tempdir().unwrap();
        let htdocs = s(tmp.path());
        write(&njoin(&[&htdocs, "blog", "artisan"]), "");
        fs::create_dir_all(njoin(&[&htdocs, "blog", "public"])).unwrap();
        fs::create_dir_all(njoin(&[&htdocs, "shop"])).unwrap();
        let sites = xampp_sites(
            &htdocs,
            &[XamppVhost {
                server_name: "blog.local".into(),
                aliases: vec!["www.blog.local".into()],
                doc_root: njoin(&[&htdocs, "blog", "public"]),
                ports: vec![80],
            }],
            &["blog".into(), "shop".into()],
        );
        assert_eq!(
            sites,
            vec![
                XamppSite {
                    name: "blog".into(),
                    root: njoin(&[&htdocs, "blog"]),
                    hostname: Some("blog.local".into()),
                    aliases: vec!["www.blog.local".into()],
                },
                XamppSite { name: "shop".into(), root: njoin(&[&htdocs, "shop"]), hostname: None, aliases: vec![] },
            ]
        );
    }

    #[test]
    fn sites_keep_bare_public_docroot_named_after_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let htdocs = s(tmp.path());
        let public = njoin(&[&htdocs, "static", "public"]);
        fs::create_dir_all(&public).unwrap();
        let sites = xampp_sites(
            &htdocs,
            &[XamppVhost { server_name: "static.local".into(), aliases: vec![], doc_root: public.clone(), ports: vec![80] }],
            &[],
        );
        assert_eq!(sites[0].root, public);
        assert_eq!(sites[0].name, "static");
    }

    #[test]
    fn sites_name_public_under_htdocs_after_server_name() {
        let tmp = tempfile::tempdir().unwrap();
        let htdocs = s(tmp.path());
        fs::create_dir_all(njoin(&[&htdocs, "public"])).unwrap();
        let sites = xampp_sites(
            &htdocs,
            &[XamppVhost {
                server_name: "*.shop.local".into(),
                aliases: vec![],
                doc_root: njoin(&[&htdocs, "public"]),
                ports: vec![80],
            }],
            &[],
        );
        assert_eq!(sites[0].name, "shop");
    }

    #[test]
    fn sites_leave_out_missing_folders_and_projects_holding_a_vhost() {
        let tmp = tempfile::tempdir().unwrap();
        let htdocs = s(tmp.path());
        fs::create_dir_all(njoin(&[&htdocs, "suite", "admin"])).unwrap();
        let sites = xampp_sites(
            &htdocs,
            &[
                XamppVhost {
                    server_name: "gone.local".into(),
                    aliases: vec![],
                    doc_root: njoin(&[&htdocs, "gone"]),
                    ports: vec![80],
                },
                XamppVhost {
                    server_name: "admin.local".into(),
                    aliases: vec![],
                    doc_root: njoin(&[&htdocs, "suite", "admin"]),
                    ports: vec![80],
                },
            ],
            &["suite".into()],
        );
        // `suite` holds the admin vhost's folder, so it is not a second site.
        assert_eq!(sites.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["admin"]);
    }

    #[test]
    fn php_ini_extensions_read_every_active_form() {
        assert_eq!(
            parse_php_ini_extensions(&xampp_php_ini()),
            vec!["bz2", "curl", "fileinfo", "mysqli", "pdo_mysql", "gd", "xdebug"]
        );
    }

    #[test]
    fn php_ini_extensions_ignore_extension_dir_and_comments() {
        let names = parse_php_ini_extensions(&xampp_php_ini());
        assert!(!names.contains(&"ffi".to_string()));
        assert!(!names.contains(&"opcache".to_string()));
        assert!(!names.iter().any(|n| n.contains("dir")));
    }

    #[test]
    fn php_ini_extensions_list_a_repeat_once() {
        assert_eq!(parse_php_ini_extensions("extension=curl\nextension=php_curl.dll\n"), vec!["curl"]);
        // A versioned file name is not a usable extension name.
        assert!(parse_php_ini_extensions("zend_extension=php_xdebug-3.2.2-8.2.dll\n").is_empty());
        assert_eq!(parse_php_ini_extensions("extension=\"redis.so\"   \n"), vec!["redis"]);
    }

    #[test]
    fn readme_versions() {
        assert_eq!(
            parse_xampp_readme(&xampp_readme()),
            XamppReadme {
                php: Some("8.2.12".into()),
                db: Some(XamppReadmeDb { family: DbEngineFamily::Mariadb, version: "10.4.32".into() }),
            }
        );
        assert_eq!(
            parse_xampp_readme("  + MySQL 5.6.21\r\n").db,
            Some(XamppReadmeDb { family: DbEngineFamily::Mysql, version: "5.6.21".into() })
        );
        assert_eq!(parse_xampp_readme("hello"), XamppReadme { php: None, db: None });
    }

    #[test]
    fn projects_skip_builtins_dotfolders_and_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fake_xampp(&tmp, None);
        write(&njoin(&[&root, "htdocs", "Dashboard2", "index.php"]), "");
        fs::rename(njoin(&[&root, "htdocs", "img"]), njoin(&[&root, "htdocs", "IMG"])).unwrap();
        assert_eq!(list_xampp_projects(&njoin(&[&root, "htdocs"])), vec!["blog", "Dashboard2", "shop"]);
    }

    #[test]
    fn projects_of_missing_htdocs_are_none() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(list_xampp_projects(&njoin(&[&s(tmp.path()), "htdocs"])).is_empty());
    }

    #[test]
    fn candidate_roots_c_first_windows_only() {
        let roots = xampp_candidate_roots("win32");
        assert_eq!(roots[0], "C:\\xampp");
        assert!(roots.contains(&"D:\\xampp".to_string()));
        assert!(roots.contains(&"Z:\\xampp".to_string()));
        assert!(!roots.contains(&"A:\\xampp".to_string()));
        assert!(xampp_candidate_roots("darwin").is_empty());
    }

    #[test]
    fn find_root_returns_first_real_install() {
        let empty = tempfile::tempdir().unwrap();
        let only_htdocs = tempfile::tempdir().unwrap();
        fs::create_dir_all(only_htdocs.path().join("htdocs")).unwrap();
        let real_tmp = tempfile::tempdir().unwrap();
        let real = fake_xampp(&real_tmp, None);
        let cands = vec![njoin(&[&s(empty.path()), "nope"]), s(only_htdocs.path()), real.clone()];
        assert_eq!(find_xampp_root(&cands), Some(real));
        assert_eq!(find_xampp_root(&[s(empty.path()), s(only_htdocs.path())]), None);
    }

    #[test]
    fn detect_maps_projects_php_and_mariadb() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fake_xampp(&tmp, None);
        let info = detect_xampp(Some(&root));
        assert!(info.found);
        assert_eq!(info.htdocs.as_deref(), Some(njoin(&[&root, "htdocs"]).as_str()));
        assert_eq!(info.projects, vec!["blog", "shop"]);
        assert_eq!(info.php.version.as_deref(), Some("8.2.12"));
        assert!(info.php.extensions.contains(&"pdo_mysql".to_string()));
        assert_eq!(info.php.ini.as_deref(), Some(njoin(&[&root, "php", "php.ini"]).as_str()));
        let db = &info.db;
        assert_eq!(db.version.as_deref(), Some("10.4.32"));
        assert_eq!(db.family, DbEngineFamily::Mariadb);
        assert_eq!(db.data_dir.as_deref(), Some(njoin(&[&root, "mysql", "data"]).as_str()));
        assert_eq!(db.mysqld.as_deref(), Some(njoin(&[&root, "mysql", "bin", "mysqld.exe"]).as_str()));
        assert_eq!(db.mysqldump.as_deref(), Some(njoin(&[&root, "mysql", "bin", "mysqldump.exe"]).as_str()));
        assert_eq!(db.client.as_deref(), Some(njoin(&[&root, "mysql", "bin", "mysql.exe"]).as_str()));
        // phpMyAdmin's storage schema and the system schemas are not user data.
        let mut dbs = db.databases.clone();
        dbs.sort();
        assert_eq!(dbs, vec!["my-blog", "shop"]);
        assert_eq!(info.sites.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["blog", "shop"]);
        assert_eq!(xampp_detected_line(&info), "Detected XAMPP: 2 site(s) · PHP 8.2.12 · mariadb 10.4.32");
    }

    #[test]
    fn detect_falls_back_to_mysql_data_when_my_ini_points_nowhere() {
        let tmp = tempfile::tempdir().unwrap();
        let moved = tempfile::tempdir().unwrap();
        let gone = njoin(&[&s(moved.path()), "envkit-xampp-moved", "data"]);
        let root = fake_xampp(&tmp, Some(&gone));
        assert_eq!(detect_xampp(Some(&root)).db.data_dir, Some(njoin(&[&root, "mysql", "data"])));
    }

    #[test]
    fn detect_takes_php_major_from_dll_without_readme() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fake_xampp(&tmp, None);
        fs::remove_file(njoin(&[&root, "readme_en.txt"])).unwrap();
        let info = detect_xampp(Some(&root));
        assert_eq!(info.php.version.as_deref(), Some("8"));
        // Without the readme, a data dir with no MySQL 8 dictionary is taken as MariaDB.
        assert_eq!(info.db.family, DbEngineFamily::Mariadb);
        assert_eq!(info.db.version, None);
        assert_eq!(xampp_detected_line(&info), "Detected XAMPP: 2 site(s) · PHP 8");
    }

    #[test]
    fn detect_reads_mysql8_from_its_dictionary_without_readme() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fake_xampp(&tmp, None);
        fs::remove_file(njoin(&[&root, "readme_en.txt"])).unwrap();
        write(&njoin(&[&root, "mysql", "data", "mysql.ibd"]), "");
        assert_eq!(detect_xampp(Some(&root)).db.family, DbEngineFamily::Mysql);
    }

    #[test]
    fn detect_registers_vhost_outside_htdocs_under_its_hostname() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fake_xampp(&tmp, None);
        let other = tempfile::tempdir().unwrap();
        let api = njoin(&[&s(other.path()), "api"]);
        write(&njoin(&[&api, "index.php"]), "");
        write(
            &njoin(&[&root, "apache", "conf", "extra", "httpd-vhosts.conf"]),
            &crlf(&[
                "<VirtualHost *:80>",
                &format!("    DocumentRoot \"{}\"", api.replace('\\', "/")),
                "    ServerName api.local",
                "    ServerAlias www.api.local",
                "</VirtualHost>",
            ]),
        );
        let info = detect_xampp(Some(&root));
        assert_eq!(info.vhosts.iter().map(|v| v.server_name.as_str()).collect::<Vec<_>>(), vec!["api.local"]);
        assert!(info.sites.contains(&XamppSite {
            name: "api".into(),
            root: api.clone(),
            hostname: Some("api.local".into()),
            aliases: vec!["www.api.local".into()],
        }));
        let names: Vec<&str> = info.sites.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"blog") && names.contains(&"shop"));
    }

    #[test]
    fn detect_reports_not_found_for_other_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let info = detect_xampp(Some(&s(tmp.path())));
        assert!(!info.found);
        assert!(info.projects.is_empty());
        assert!(info.db.databases.is_empty());
        assert_eq!(info.htdocs, None);
    }

    #[test]
    fn import_event_sends_counts_only() {
        let event = xampp_import_event(&["shop".into(), "blog".into()], &["shop".into()], true);
        assert_eq!(event, json!({ "sites": 2, "databases": 1, "ok": true }));
        assert!(!event.to_string().contains("shop"));
    }

    #[test]
    fn laragon_copies_decode_and_read_ini() {
        assert_eq!(decode_db_name("my@002dblog"), "my-blog");
        assert_eq!(decode_db_name("a@zz"), "a@zz");
        assert_eq!(read_ini_value("[mysqld]\r\n  DataDir = \"C:/x/data\"\r\n", "datadir").as_deref(), Some("C:/x/data"));
        assert_eq!(read_ini_value("datadir_x=1\ndatadir=2\n", "datadir").as_deref(), Some("2"));
        assert_eq!(read_ini_value("port=\n", "port"), None);
    }
}
