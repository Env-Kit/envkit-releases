//! WampServer detection (Windows), following the Electron app's
//! `src/engine/wamp.ts`. Built like `xampp.rs` and reuses its vhost parser, site
//! mapping and php.ini reader, and Laragon's database shape.
//!
//! WampServer's on-disk layout (3.x):
//!  - `<root>` is `C:\wamp64` (64-bit) or `C:\wamp` (32-bit), on any drive.
//!  - `<root>\www\<project>` are the sites. WampServer's own home page lives
//!    there too: the files `index.php`, `add_vhost.php`, `test_sockets.php`,
//!    `testmysql.php`, `favicon.ico` (never listed: only folders are projects)
//!    and the folders `wamplangues` and `wampthemes` (skipped by name).
//!  - Every component is a versioned folder: `bin\php\php<ver>`,
//!    `bin\apache\apache<ver>`, `bin\mysql\mysql<ver>`, `bin\mariadb\mariadb<ver>`.
//!    Other entries sit beside them (`bin\apache\modules_sup`,
//!    `bin\php\DO_NOT_DELETE_<ver>.txt`), so only `<engine><digits…>` counts.
//!  - `<root>\wampmanager.conf` (INI, values in quotes) names the ACTIVE
//!    versions: `[php] phpVersion`, `[apache] apacheVersion`, `[mysql]
//!    mysqlVersion`, `[mariadb] mariadbVersion`; `[options] SupportMySQL` /
//!    `SupportMariaDB` = "on"|"off"; the ports in `[mysqloptions] mysqlPortUsed`
//!    and `[mariadboptions] mariaPortUsed` (sic); the default DBMS's port in
//!    `[php] mysqlDefaultPort`; `[main] installDir` (forward slashes); the
//!    Windows service names in `[service]`. (`wampmanager.ini` is the tray menu
//!    generated from `wampmanager.tpl` — not configuration.)
//!  - WampServer 3 runs MySQL AND MariaDB side by side. The default DBMS takes
//!    3306; the other gets 3307 (MariaDB) or 3308 (MySQL). Each version keeps
//!    its OWN data dir, `bin\<engine>\<engine><ver>\data`, so only the active
//!    version's data is the user's current data.
//!  - `bin\<engine>\<engine><ver>\my.ini` has NO `[mysqld]` section: the server
//!    options live in a group named after the Windows service (`[wampmysqld64]`,
//!    `[wampmariadb64]`; `[wampmysqld]` / `[wampmariadb]` on 32-bit), which
//!    mysqld reads only when it runs as that service — see `wamp_db.rs`.
//!  - `bin\apache\apache<ver>\conf\extra\httpd-vhosts.conf` holds the virtual
//!    hosts. "Add a Virtual Host" (`www\add_vhost.php`) appends blocks like
//!    `<VirtualHost *:80> ServerName myproject  DocumentRoot "c:/wamp64/www/myproject"`
//!    (paths lower-cased, forward slashes, often a bare name without a TLD), and
//!    the stock block serves `"${INSTALL_DIR}/www"` as localhost. Apache's
//!    `Define`s (INSTALL_DIR, SRVROOT, APACHE_DIR, PHPROOT) are listed in
//!    `bin\apache\apache<ver>\wampdefineapache.conf`. A vhost in PHP FCGI mode
//!    carries `Define FCGIPHPVERSION "8.2.13"` — its own PHP version.
//!  - PHP: Apache loads `bin\php\php<ver>\phpForApache.ini` (`php.ini` beside it
//!    is the CLI's), so the extensions come from phpForApache.ini first.
//!
//! The database move is logical (dump from WampServer's own mysqld, import into
//! EnvKit's single MySQL server) — see `wamp_db.rs`. Nothing in the WampServer
//! folder is written. Binary names stay literal (`mysqld.exe`) on every OS.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{json, Value};

use crate::base::winpath::PathApi;
use crate::importing::xampp::{
    exists, first_existing, host_platform, is_virtualhost_close, list_project_dirs, list_user_databases, njoin,
    parse_httpd_vhosts, parse_php_ini_extensions, read_text, split_lines, strip_prefix_ci, strip_scheme_and_port, xampp_sites,
    DbEngineFamily, LaragonDbInfo, ParseVhostsOptions, XamppPhpInfo, XamppSite, XamppVhost,
};

/// WampServer's own folders in www — never a user's project. Compared lower-case.
pub const WAMP_BUILTIN_WWW: &[&str] = &["wamplangues", "wampthemes"];

/// Schemas in a WampServer data dir that are not user data (phpMyAdmin storage).
const WAMP_SYSTEM_SCHEMAS: &[&str] = &["phpmyadmin"];

pub const WAMP_DEFAULT_ROOT: &str = "C:\\wamp64";

/// Where WampServer users stop its servers, for the "stop it and retry" notes
/// (orchestrator.ts `WAMP_STOP_WHERE`).
pub const WAMP_STOP_WHERE: &str = "the WampServer tray menu (Stop All Services)";

/// Thrown by `migrateFromWamp` for a folder that is not WampServer. No path in
/// it: a rejected IPC call reaches error telemetry.
pub const WAMP_NOT_FOUND: &str =
    "WampServer was not found in that folder. Pick the folder WampServer is installed in (usually C:\\wamp64).";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WampEngine {
    Mysql,
    Mariadb,
}

impl WampEngine {
    pub fn as_str(self) -> &'static str {
        match self {
            WampEngine::Mysql => "mysql",
            WampEngine::Mariadb => "mariadb",
        }
    }

    /// `WAMP_ENGINE_LABEL` in wamp-db.ts: `MySQL` / `MariaDB`.
    pub fn label(self) -> &'static str {
        match self {
            WampEngine::Mysql => "MySQL",
            WampEngine::Mariadb => "MariaDB",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WampDbInfo {
    /// The Laragon-shaped part the shared dump pipeline takes.
    #[serde(flatten)]
    pub db: LaragonDbInfo,
    pub engine: WampEngine,
    /// Where this engine listens when WampServer runs it.
    pub port: u16,
    /// The default DBMS (the one on `[php] mysqlDefaultPort`, normally 3306).
    pub is_default: bool,
    /// This version's my.ini, or `None`.
    pub my_ini: Option<String>,
    /// The my.ini group holding the server options (`wampmysqld64`…), or `None`.
    pub service_group: Option<String>,
    /// Databases left out because the default engine has one with the same name:
    /// EnvKit has ONE MySQL server, and the default DBMS's copy is the one sites
    /// connect to without a port.
    pub duplicates: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WampSite {
    #[serde(flatten)]
    pub site: XamppSite,
    /// PHP version of a vhost in FCGI mode (`Define FCGIPHPVERSION`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub php_version: Option<String>,
}

/// `{ version, ini, extensions }`; `ini` is phpForApache.ini, else php.ini.
pub type WampPhpInfo = XamppPhpInfo;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WampApacheInfo {
    pub version: Option<String>,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WampInfo {
    pub root: String,
    pub found: bool,
    pub www: Option<String>,
    /// WampServer's own version from wampmanager.conf, when known.
    pub version: Option<String>,
    /// `[main] installDir` — the prefix WampServer's own files spell paths with.
    pub install_dir: Option<String>,
    /// Project folder NAMES under www (WampServer's own folders excluded).
    pub projects: Vec<String>,
    pub vhosts: Vec<XamppVhost>,
    /// What an import registers: every vhost, then each www project no vhost covers.
    pub sites: Vec<WampSite>,
    pub php: WampPhpInfo,
    pub apache: WampApacheInfo,
    /// Every enabled engine with a data dir, the default DBMS first.
    pub dbs: Vec<WampDbInfo>,
}

/// Lower-cased sections → lower-cased keys → values.
pub type IniSections = BTreeMap<String, BTreeMap<String, String>>;

/// A value's trailing ` ; comment` / ` # comment` (after a blank) removed: the
/// TS `replace(/[ \t]+[;#].*$/, '')`.
pub(crate) fn strip_trailing_comment(value: &str) -> &str {
    let bytes = value.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if (*b == b';' || *b == b'#') && i > 0 && matches!(bytes[i - 1], b' ' | b'\t') {
            let mut start = i;
            while start > 0 && matches!(bytes[start - 1], b' ' | b'\t') {
                start -= 1;
            }
            return &value[..start];
        }
    }
    value
}

/// An ini value: surrounding quotes dropped, else a trailing comment.
fn ini_value(raw: &str) -> String {
    let value = raw.trim();
    if let Some(rest) = value.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    strip_trailing_comment(value).trim().to_string()
}

/// Parse an INI body into lower-cased sections and keys. `;` / `#` comment
/// lines are skipped, a value's surrounding quotes and a trailing `; comment`
/// (outside quotes) are dropped. Keys before any section go under `""`. The
/// first occurrence of a key wins.
pub fn parse_ini_sections(body: &str) -> IniSections {
    let mut sections: IniSections = BTreeMap::new();
    sections.insert(String::new(), BTreeMap::new());
    let mut current = String::new();
    for raw_line in body.split(['\r', '\n']) {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|r| r.find(']').filter(|&i| i > 0).map(|i| &r[..i])) {
            current = name.trim().to_lowercase();
            sections.entry(current.clone()).or_default();
            continue;
        }
        let (key, value) = match line.find('=') {
            Some(eq) => (line[..eq].trim().to_lowercase(), ini_value(&line[eq + 1..])),
            None => (line.to_lowercase(), String::new()),
        };
        if key.is_empty() {
            continue;
        }
        sections.entry(current.clone()).or_default().entry(key).or_insert(value);
    }
    sections
}

fn ini_get(ini: &IniSections, section: &str, key: &str) -> Option<String> {
    ini.get(&section.to_lowercase())?.get(&key.to_lowercase()).filter(|v| !v.is_empty()).cloned()
}

/// A port value (`Number(raw)`), kept only when it is 1–65535.
pub(crate) fn port_of(raw: Option<&str>) -> Option<u16> {
    let n: u32 = raw?.trim().parse().ok()?;
    (1..65536).contains(&n).then_some(n as u16)
}

/// One engine's entry in wampmanager.conf.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WampEngineConf {
    pub version: Option<String>,
    pub enabled: bool,
    pub port: Option<u16>,
    pub service: Option<String>,
}

/// What wampmanager.conf says about the active versions and ports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WampManagerConf {
    pub version: Option<String>,
    pub install_dir: Option<String>,
    pub php: Option<String>,
    pub apache: Option<String>,
    pub apache_port: Option<u16>,
    pub mysql: WampEngineConf,
    pub mariadb: WampEngineConf,
    pub default_db_port: Option<u16>,
}

impl WampManagerConf {
    fn engine(&self, engine: WampEngine) -> &WampEngineConf {
        match engine {
            WampEngine::Mysql => &self.mysql,
            WampEngine::Mariadb => &self.mariadb,
        }
    }
}

pub fn parse_wamp_manager_conf(body: &str) -> WampManagerConf {
    let ini = parse_ini_sections(body);
    // A missing Support* switch means an older WampServer that had the engine on
    // whenever it was installed.
    let on = |key: &str| ini_get(&ini, "options", key).unwrap_or_else(|| "on".into()).to_lowercase() != "off";
    WampManagerConf {
        version: ini_get(&ini, "main", "wampserverVersion"),
        install_dir: ini_get(&ini, "main", "installDir"),
        php: ini_get(&ini, "php", "phpVersion"),
        apache: ini_get(&ini, "apache", "apacheVersion"),
        apache_port: port_of(ini_get(&ini, "apacheoptions", "apachePortUsed").as_deref()),
        mysql: WampEngineConf {
            version: ini_get(&ini, "mysql", "mysqlVersion"),
            enabled: on("SupportMySQL"),
            port: port_of(ini_get(&ini, "mysqloptions", "mysqlPortUsed").as_deref()),
            service: ini_get(&ini, "service", "ServiceMysql"),
        },
        mariadb: WampEngineConf {
            version: ini_get(&ini, "mariadb", "mariadbVersion"),
            enabled: on("SupportMariaDB"),
            port: port_of(ini_get(&ini, "mariadboptions", "mariaPortUsed").as_deref()),
            service: ini_get(&ini, "service", "ServiceMariadb"),
        },
        default_db_port: port_of(ini_get(&ini, "php", "mysqlDefaultPort").as_deref()),
    }
}

/// Defines from wampdefineapache.conf (`INSTALL_DIR = "c:/wamp64"`), upper-case keys.
pub fn parse_wamp_apache_defines(body: &str) -> BTreeMap<String, String> {
    parse_ini_sections(body)
        .remove("")
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (k.to_uppercase(), v))
        .collect()
}

/// A my.ini group: its lower-cased name and raw lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WampServerGroup {
    pub name: String,
    pub lines: Vec<String>,
}

/// `^[ \t]*\[([^\]]+)\][ \t]*$` → the group name, lower-cased.
fn group_header(raw: &str) -> Option<String> {
    let line = raw.trim_matches([' ', '\t']);
    let inner = line.strip_prefix('[')?.strip_suffix(']')?;
    (!inner.is_empty() && !inner.contains(']')).then(|| inner.trim().to_lowercase())
}

/// The my.ini group holding a WampServer server's options: the service group
/// (`[wampmysqld64]`…) when present, else a plain `[mysqld]` (hand-edited or
/// very old installs).
pub fn wamp_server_group(body: &str, preferred: Option<&str>, engine: WampEngine) -> Option<WampServerGroup> {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut current: Option<usize> = None;
    // `/\r?\n|\r/`: CRLF is one break, a lone CR is one too.
    for raw in split_lines(body).flat_map(|l| l.split('\r')) {
        if let Some(name) = group_header(raw) {
            let idx = match groups.iter().position(|(n, _)| *n == name) {
                Some(i) => i,
                None => {
                    groups.push((name, Vec::new()));
                    groups.len() - 1
                }
            };
            current = Some(idx);
            continue;
        }
        if let Some(i) = current {
            groups[i].1.push(raw.to_string());
        }
    }
    let prefix = match engine {
        WampEngine::Mysql => "wampmysqld",
        WampEngine::Mariadb => "wampmariadb",
    };
    let mut candidates: Vec<String> = Vec::new();
    if let Some(p) = preferred {
        candidates.push(p.to_lowercase());
    }
    candidates.push(format!("{prefix}64"));
    candidates.push(prefix.to_string());
    candidates.extend(groups.iter().filter(|(g, _)| g.starts_with(prefix)).map(|(g, _)| g.clone()));
    candidates.push("mysqld".into());
    candidates.iter().find_map(|name| {
        groups.iter().find(|(g, _)| g == name).map(|(g, lines)| WampServerGroup { name: g.clone(), lines: lines.clone() })
    })
}

/// `port` / `datadir` of the server group (see [`wamp_server_group`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WampMyIniSettings {
    pub group: Option<String>,
    pub port: Option<u16>,
    pub datadir: Option<String>,
}

pub fn wamp_my_ini_settings(body: &str, preferred: Option<&str>, engine: WampEngine) -> WampMyIniSettings {
    let Some(group) = wamp_server_group(body, preferred, engine) else {
        return WampMyIniSettings { group: None, port: None, datadir: None };
    };
    let values = parse_ini_sections(&group.lines.join("\n")).remove("").unwrap_or_default();
    WampMyIniSettings {
        group: Some(group.name),
        port: port_of(values.get("port").map(String::as_str)),
        datadir: values.get("datadir").filter(|d| !d.is_empty()).cloned(),
    }
}

/// `${NAME}` references replaced from `defines` (upper-cased names); unknown
/// ones stay as written.
fn expand_defines(value: &str, defines: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let name_len = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
        if name_len > 0 && after[name_len..].starts_with('}') {
            let name = &after[..name_len];
            out.push_str(&rest[..start]);
            match defines.get(&name.to_uppercase()) {
                Some(v) => out.push_str(v),
                None => out.push_str(&rest[start..start + 2 + name_len + 1]),
            }
            rest = &after[name_len + 1..];
        } else {
            out.push_str(&rest[..start + 2]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Point a path from WampServer's config at the folder WampServer is in now.
/// Its files spell absolute paths with the install dir (`c:/wamp64/bin/…`);
/// a WampServer moved to another drive (or a test fixture) still writes the
/// old prefix, so that prefix is swapped for `root`. Other paths are returned
/// in the host's path flavour. `${VAR}` references are expanded from `defines`.
pub fn rebase_wamp_path(
    raw: &str,
    root: &str,
    install_dir: Option<&str>,
    defines: &BTreeMap<String, String>,
) -> String {
    let value = expand_defines(raw.trim(), defines);
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    for prefix in [install_dir, defines.get("INSTALL_DIR").map(String::as_str)].into_iter().flatten() {
        if prefix.is_empty() {
            continue;
        }
        let n = norm(prefix);
        let v = value.replace('\\', "/");
        let lower = v.to_lowercase();
        if lower == n || lower.starts_with(&format!("{n}/")) {
            let rest = v.get(n.len()..).unwrap_or("").trim_start_matches('/');
            if rest.is_empty() {
                return root.to_string();
            }
            let mut parts = vec![root];
            parts.extend(rest.split('/'));
            return njoin(&parts);
        }
    }
    PathApi::native().to_sep(&value)
}

/// A versioned folder under `bin\<engine>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WampVersionDir {
    pub dir: String,
    pub version: String,
}

/// `localeCompare(…, { numeric: true })`-like: digit runs compare as numbers,
/// the rest case-insensitively.
pub(crate) fn numeric_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn runs(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in s.chars() {
            let digit = c.is_ascii_digit();
            match out.last_mut() {
                Some((d, run)) if *d == digit => run.push(c),
                _ => out.push((digit, c.to_string())),
            }
        }
        out
    }
    let (ra, rb) = (runs(a), runs(b));
    for (x, y) in ra.iter().zip(rb.iter()) {
        let ord = match (x.0, y.0) {
            (true, true) => {
                let (tx, ty) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
                tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty))
            }
            _ => x.1.to_lowercase().cmp(&y.1.to_lowercase()),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    ra.len().cmp(&rb.len())
}

/// `<prefix><version>` with a version that starts with a digit and holds only
/// `[a-z0-9.-]` (any case): the TS `^prefix(\d+(?:\.\d+)*[a-z0-9.-]*)$`.
fn version_of(name: &str, prefix: &str) -> Option<String> {
    let rest = strip_prefix_ci(name, prefix)?;
    let first = rest.chars().next()?;
    let ok = first.is_ascii_digit() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    ok.then(|| rest.to_string())
}

/// Versioned folders under `bin\<engine>` (`php8.2.13`, `mariadb11.2.2`),
/// newest first. `modules_sup` and other non-version entries are ignored.
pub fn wamp_version_dirs(parent: &str, prefix: &str) -> Vec<WampVersionDir> {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut dirs: Vec<WampVersionDir> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            version_of(&name, prefix).map(|version| WampVersionDir { dir: njoin(&[parent, &name]), version })
        })
        .collect();
    dirs.sort_by(|a, b| numeric_cmp(&b.version, &a.version));
    dirs
}

/// The active version's folder: the configured one when it exists, else the newest.
fn active_version_dir(parent: &str, prefix: &str, want: Option<&str>) -> Option<WampVersionDir> {
    if let Some(want) = want {
        let dir = njoin(&[parent, &format!("{prefix}{want}")]);
        if exists(&dir) {
            return Some(WampVersionDir { dir, version: want.to_string() });
        }
    }
    wamp_version_dirs(parent, prefix).into_iter().next()
}

/// Where to look for WampServer without asking: `X:\wamp64` then `X:\wamp` on
/// every drive letter, C first. Windows only (`platform` is Node's
/// `process.platform`; pass [`host_platform`]).
pub fn wamp_candidate_roots(platform: &str) -> Vec<String> {
    if platform != "win32" {
        return Vec::new();
    }
    ('C'..='Z').flat_map(|d| [format!("{d}:\\wamp64"), format!("{d}:\\wamp")]).collect()
}

/// A www folder plus WampServer's manager or its bin\apache tree.
pub fn looks_like_wamp(root: &str) -> bool {
    if !exists(&njoin(&[root, "www"])) {
        return false;
    }
    [njoin(&[root, "wampmanager.conf"]), njoin(&[root, "wampmanager.exe"]), njoin(&[root, "bin", "apache"])]
        .iter()
        .any(|p| exists(p))
}

/// First candidate that is a real WampServer install, or `None`. Never fails.
pub fn find_wamp_root(candidates: &[String]) -> Option<String> {
    candidates.iter().find(|c| looks_like_wamp(c)).cloned()
}

/// Project folders under www: directories, no dotfolders, no WampServer folders.
pub fn list_wamp_projects(www: &str) -> Vec<String> {
    list_project_dirs(www, WAMP_BUILTIN_WWW)
}

/// `\d+\.\d+(?:\.\d+)?` at the start of `s`.
fn leading_php_version(s: &str) -> Option<String> {
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let a = digits(s);
    if a == 0 || !s[a..].starts_with('.') {
        return None;
    }
    let b = digits(&s[a + 1..]);
    if b == 0 {
        return None;
    }
    let mut end = a + 1 + b;
    if s[end..].starts_with('.') {
        let c = digits(&s[end + 1..]);
        if c > 0 {
            end += 1 + c;
        }
    }
    Some(s[..end].to_string())
}

/// `<keyword>\s+` (any case) at the start of `line` → what follows the blank.
fn after_keyword<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = strip_prefix_ci(line, keyword)?;
    rest.starts_with(char::is_whitespace).then(|| rest.trim_start())
}

/// The PHP version each vhost in FCGI mode pins (`Define FCGIPHPVERSION "x"`
/// inside its block), keyed by lower-case ServerName.
pub fn parse_wamp_vhost_php(body: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut name: Option<String> = None;
    let mut php: Option<String> = None;
    for raw in body.split(['\r', '\n']) {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let opens = strip_prefix_ci(line, "<VirtualHost")
            .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
        if opens {
            name = None;
            php = None;
        } else if is_virtualhost_close(line) {
            if let (Some(n), Some(p)) = (name.take(), php.take()) {
                out.entry(n).or_insert(p);
            }
            name = None;
            php = None;
        } else {
            if let Some(rest) = after_keyword(line, "ServerName") {
                let rest = rest.strip_prefix('"').unwrap_or(rest);
                let end = rest.find(|c: char| c.is_whitespace() || c == '"').unwrap_or(rest.len());
                if end > 0 {
                    name = Some(strip_scheme_and_port(&rest[..end]).to_lowercase());
                }
            }
            if let Some(rest) = after_keyword(line, "Define").and_then(|r| after_keyword(r, "FCGIPHPVERSION")) {
                let rest = rest.strip_prefix('"').unwrap_or(rest);
                if let Some(v) = leading_php_version(rest) {
                    php = Some(v);
                }
            }
        }
    }
    out
}

/// The sites an import registers. On top of [`xampp_sites`]: a bare
/// single-label ServerName (`myproject`, what add_vhost.php suggests) is not
/// made the site's hostname — the site gets EnvKit's `<name>.test` and the old
/// name is kept as an alias so `http://myproject/` links still resolve.
pub fn wamp_sites(
    www: &str,
    vhosts: &[XamppVhost],
    projects: &[String],
    vhost_php: Option<&BTreeMap<String, String>>,
) -> Vec<WampSite> {
    xampp_sites(www, vhosts, projects)
        .into_iter()
        .map(|site| {
            let php_version = site.hostname.as_ref().and_then(|h| vhost_php.and_then(|m| m.get(h)).cloned());
            let mut out = site.clone();
            if let Some(host) = site.hostname.as_ref().filter(|h| !h.contains('.')) {
                out.hostname = None;
                let mut aliases = vec![host.clone()];
                aliases.extend(site.aliases.iter().filter(|a| *a != host).cloned());
                out.aliases = aliases;
            }
            WampSite { site: out, php_version }
        })
        .collect()
}

/// `fs.realpathSync.native` without Windows' `\\?\` verbatim prefix.
fn real_path_native(p: &str) -> Option<String> {
    let real = std::fs::canonicalize(p).ok()?.to_string_lossy().into_owned();
    Some(match real.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => real.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(real),
    })
}

/// `p` spelled the way it is on disk. add_vhost.php writes DocumentRoot lower-cased
/// (`c:/sites/shop` for `C:\Sites\Shop`), and the site would be registered under
/// that spelling. Uses the real path only when it differs from `p` in case and
/// separators alone — a junction or symlink on the way is not followed, the site
/// stays where WampServer pointed. A path that doesn't exist is returned as is.
pub fn on_disk_casing(p: &str) -> String {
    let Some(real) = real_path_native(p) else {
        return p.to_string();
    };
    let norm = |v: &str| {
        let mut s = String::new();
        let mut prev = false;
        for c in v.chars() {
            let sep = c == '\\' || c == '/';
            if sep && prev {
                continue;
            }
            prev = sep;
            s.push(if sep { '/' } else { c });
        }
        s.strip_suffix('/').map(str::to_string).unwrap_or(s).to_lowercase()
    };
    if norm(&real) == norm(p) {
        real
    } else {
        p.to_string()
    }
}

fn detect_wamp_php(root: &str, want: Option<&str>) -> WampPhpInfo {
    let Some(active) = active_version_dir(&njoin(&[root, "bin", "php"]), "php", want) else {
        return WampPhpInfo { version: want.map(str::to_string), ini: None, extensions: Vec::new() };
    };
    let ini = first_existing(&[&njoin(&[&active.dir, "phpForApache.ini"]), &njoin(&[&active.dir, "php.ini"])]);
    let extensions = ini.as_deref().and_then(read_text).map(|b| parse_php_ini_extensions(&b)).unwrap_or_default();
    WampPhpInfo { version: Some(active.version), ini, extensions }
}

/// WampServer keeps the engines apart by folder, so the folder names the family.
fn family_of(engine: WampEngine) -> DbEngineFamily {
    match engine {
        WampEngine::Mariadb => DbEngineFamily::Mariadb,
        WampEngine::Mysql => DbEngineFamily::Mysql,
    }
}

/// One engine as WampServer runs it (`is_default` / `duplicates` are set by
/// [`order_wamp_dbs`]).
fn detect_wamp_engine(root: &str, engine: WampEngine, conf: &WampManagerConf) -> Option<WampDbInfo> {
    let c = conf.engine(engine);
    if !c.enabled {
        return None;
    }
    let active = active_version_dir(&njoin(&[root, "bin", engine.as_str()]), engine.as_str(), c.version.as_deref())?;
    let my_ini_path = first_existing(&[&njoin(&[&active.dir, "my.ini"])]);
    let settings = my_ini_path
        .as_deref()
        .and_then(read_text)
        .map(|body| wamp_my_ini_settings(&body, c.service.as_deref(), engine))
        .unwrap_or(WampMyIniSettings { group: None, port: None, datadir: None });

    let mut data_dir = settings
        .datadir
        .as_deref()
        .map(|d| rebase_wamp_path(d, root, conf.install_dir.as_deref(), &BTreeMap::new()));
    if !data_dir.as_deref().is_some_and(exists) {
        data_dir = first_existing(&[&njoin(&[&active.dir, "data"])]);
    }
    let data_dir = data_dir?;

    let bin_dir = njoin(&[&active.dir, "bin"]);
    let databases = list_user_databases(&data_dir)
        .into_iter()
        .filter(|db| !WAMP_SYSTEM_SCHEMAS.contains(&db.to_lowercase().as_str()))
        .collect();
    let b = |exe: &str| njoin(&[&bin_dir, exe]);
    Some(WampDbInfo {
        db: LaragonDbInfo {
            version: Some(active.version),
            family: family_of(engine),
            mysqld: first_existing(&[&b("mysqld.exe"), &b("mariadbd.exe")]),
            mysqldump: first_existing(&[&b("mysqldump.exe"), &b("mariadb-dump.exe")]),
            client: first_existing(&[&b("mysql.exe"), &b("mariadb.exe")]),
            data_dir: Some(data_dir),
            bin_dir: Some(bin_dir.clone()),
            databases,
        },
        engine,
        // wampmanager.conf's port is what the tray menu set; my.ini's is what the
        // server actually reads. They agree unless hand-edited; my.ini wins.
        port: settings.port.or(c.port).unwrap_or(match engine {
            WampEngine::Mysql => 3306,
            WampEngine::Mariadb => 3307,
        }),
        is_default: false,
        my_ini: my_ini_path,
        service_group: settings.group,
        duplicates: Vec::new(),
    })
}

/// Order the engines (default DBMS first) and drop, from the others, the
/// databases the default one also has — they would land in the same EnvKit
/// server under the same name. `is_default` / `duplicates` are recomputed.
pub fn order_wamp_dbs(engines: Vec<WampDbInfo>, default_port: Option<u16>) -> Vec<WampDbInfo> {
    let want_port = default_port.unwrap_or(3306);
    let default_idx = engines.iter().position(|e| e.port == want_port).unwrap_or(0);
    let mut ordered = engines;
    if default_idx < ordered.len() {
        let first = ordered.remove(default_idx);
        ordered.insert(0, first);
    }
    let mut taken: Vec<String> = Vec::new();
    ordered
        .into_iter()
        .enumerate()
        .map(|(i, mut e)| {
            let (mut databases, mut duplicates) = (Vec::new(), Vec::new());
            for db in std::mem::take(&mut e.db.databases) {
                if taken.contains(&db.to_lowercase()) {
                    duplicates.push(db);
                } else {
                    databases.push(db);
                }
            }
            taken.extend(databases.iter().map(|d| d.to_lowercase()));
            e.db.databases = databases;
            e.duplicates = duplicates;
            e.is_default = i == 0;
            e
        })
        .collect()
}

/// Detect everything we can about a WampServer install: sites, PHP, databases.
/// `root` `None` (or blank) = the first drive with a `wamp64` / `wamp` folder,
/// else `C:\wamp64`.
pub fn detect_wamp(root: Option<&str>) -> WampInfo {
    let base = root
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_string)
        .or_else(|| find_wamp_root(&wamp_candidate_roots(host_platform())))
        .unwrap_or_else(|| WAMP_DEFAULT_ROOT.to_string());
    if !looks_like_wamp(&base) {
        return WampInfo {
            root: base,
            found: false,
            www: None,
            version: None,
            install_dir: None,
            projects: Vec::new(),
            vhosts: Vec::new(),
            sites: Vec::new(),
            php: WampPhpInfo::default(),
            apache: WampApacheInfo { version: None, port: 80 },
            dbs: Vec::new(),
        };
    }
    let conf = parse_wamp_manager_conf(&read_text(&njoin(&[&base, "wampmanager.conf"])).unwrap_or_default());
    let www = njoin(&[&base, "www"]);
    let projects = list_wamp_projects(&www);

    let apache = active_version_dir(&njoin(&[&base, "bin", "apache"]), "apache", conf.apache.as_deref());
    let mut vhosts: Vec<XamppVhost> = Vec::new();
    let mut vhost_php: BTreeMap<String, String> = BTreeMap::new();
    if let Some(apache) = &apache {
        let defines =
            parse_wamp_apache_defines(&read_text(&njoin(&[&apache.dir, "wampdefineapache.conf"])).unwrap_or_default());
        // Expand to the folder WampServer is in NOW (a moved install keeps its
        // old paths in these files).
        let mut local_defines = defines.clone();
        local_defines.insert("INSTALL_DIR".into(), base.clone());
        local_defines.insert("SRVROOT".into(), apache.dir.clone());
        local_defines.insert("APACHE_DIR".into(), apache.dir.clone());
        if let Some(body) = read_text(&njoin(&[&apache.dir, "conf", "extra", "httpd-vhosts.conf"])) {
            let install_dir = conf.install_dir.clone().or_else(|| defines.get("INSTALL_DIR").cloned());
            let expand = |raw: &str| rebase_wamp_path(raw, &base, install_dir.as_deref(), &local_defines);
            let opts = ParseVhostsOptions {
                htdocs: Some(www.clone()),
                path_api: Some(PathApi::native()),
                expand: Some(&expand),
            };
            vhosts = parse_httpd_vhosts(&body, &apache.dir, &opts)
                .into_iter()
                .map(|v| XamppVhost { doc_root: on_disk_casing(&v.doc_root), ..v })
                .collect();
            vhost_php = parse_wamp_vhost_php(&body);
        }
    }

    let engines: Vec<WampDbInfo> = [WampEngine::Mysql, WampEngine::Mariadb]
        .into_iter()
        .filter_map(|engine| detect_wamp_engine(&base, engine, &conf))
        .collect();

    WampInfo {
        sites: wamp_sites(&www, &vhosts, &projects, Some(&vhost_php)),
        php: detect_wamp_php(&base, conf.php.as_deref()),
        apache: WampApacheInfo {
            version: apache.map(|a| a.version).or_else(|| conf.apache.clone()),
            port: conf.apache_port.unwrap_or(80),
        },
        dbs: order_wamp_dbs(engines, conf.default_db_port),
        root: base,
        found: true,
        www: Some(www),
        version: conf.version,
        install_dir: conf.install_dir,
        projects,
        vhosts,
    }
}

/// A port and the executable listening on it (`None` = unknown / nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortListener {
    pub port: u16,
    pub exe: Option<String>,
}

/// Which of WampServer's ports are held by WampServer's own processes (an exe
/// under its folder), so the wizard can ask the user to stop it first.
pub fn wamp_held_ports(root: &str, listeners: &[PortListener]) -> Vec<u16> {
    let prefix = format!("{}/", root.replace('\\', "/").trim_end_matches('/').to_lowercase());
    let mut out: Vec<u16> = Vec::new();
    for l in listeners {
        let held = l.exe.as_deref().is_some_and(|exe| !exe.is_empty() && exe.replace('\\', "/").to_lowercase().starts_with(&prefix));
        if held && !out.contains(&l.port) {
            out.push(l.port);
        }
    }
    out
}

/// The `import.wamp` analytics payload — counts and a flag, never names or paths.
pub fn wamp_import_event(added: &[String], databases: &[String], engines: usize, ok: bool) -> Value {
    json!({ "sites": added.len(), "databases": databases.len(), "engines": engines, "ok": ok })
}

/// `wampDetect`'s `held` on a database whose port WampServer holds: `port` on
/// EnvKit's own MySQL port (the import refuses it however readable it is),
/// else `live` when root can sign in (the `dump-live` route) or `locked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WampHeld {
    Live,
    Locked,
    Port,
}

/// The orchestrator's `wampDetect` classification for one engine. `is_live` is
/// only called (it probes the server) for a held port that isn't EnvKit's.
pub fn wamp_db_held(
    db_port: u16,
    held_ports: &[u16],
    envkit_mysql_port: u16,
    is_live: impl FnOnce() -> bool,
) -> Option<WampHeld> {
    if !held_ports.contains(&db_port) {
        return None;
    }
    if db_port == envkit_mysql_port {
        return Some(WampHeld::Port);
    }
    Some(if is_live() { WampHeld::Live } else { WampHeld::Locked })
}

/// `wampDetect`'s answer as JSON: the [`WampInfo`] with each db's `held`
/// (aligned with `info.dbs`; `None` leaves the key out) and `heldPorts`.
pub fn wamp_detect_value(info: &WampInfo, held_ports: &[u16], held: &[Option<WampHeld>]) -> Value {
    let mut v = serde_json::to_value(info).unwrap_or(Value::Null);
    if let Some(dbs) = v.get_mut("dbs").and_then(Value::as_array_mut) {
        for (db, h) in dbs.iter_mut().zip(held) {
            if let (Some(h), Some(obj)) = (h, db.as_object_mut()) {
                obj.insert("held".into(), json!(h));
            }
        }
    }
    if let Some(obj) = v.as_object_mut() {
        obj.insert("heldPorts".into(), json!(held_ports));
    }
    v
}

/// The import's first progress line (`migrateFromWamp`):
/// `Detected WampServer: 3 site(s) · PHP 8.2.13 · MySQL 8.2.0 · MariaDB 11.2.2`.
pub fn wamp_detected_line(info: &WampInfo) -> String {
    let mut line = format!(
        "Detected WampServer: {} site(s) · PHP {}",
        info.sites.len(),
        info.php.version.as_deref().unwrap_or("?")
    );
    for d in &info.dbs {
        line.push_str(&format!(" · {} {}", d.engine.label(), d.db.version.as_deref().unwrap_or("?")));
    }
    line
}

/// After the import: databases from an engine on another port now live on
/// EnvKit's MySQL port, so sites with the old `DB_PORT` need the new one.
pub fn wamp_db_port_note(label: &str, port: u16, envkit_port: u16) -> String {
    format!(
        "Databases from WampServer's {label} (port {port}) are now on EnvKit's MySQL port {envkit_port}; sites with DB_PORT={port} in their .env need DB_PORT={envkit_port}."
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    pub(crate) fn crlf(lines: &[&str]) -> String {
        format!("{}\r\n", lines.join("\r\n"))
    }

    #[derive(Default)]
    pub(crate) struct ConfOverrides {
        pub mysql_port: Option<&'static str>,
        pub maria_port: Option<&'static str>,
        pub default_port: Option<&'static str>,
        pub support_mariadb: Option<&'static str>,
    }

    /// wampmanager.conf as WampServer 3.3 writes it (CRLF, quoted values, spaces around =).
    pub(crate) fn wamp_manager_conf(o: &ConfOverrides) -> String {
        crlf(&[
            "[main]",
            "language =\"english\"",
            "wampserverVersion =\"3.3.2\"",
            "installDir =\"c:/wamp64\"",
            ";Path of the Browser used by Wampserver",
            "navigator =\"C:/Program Files/Mozilla Firefox/firefox.exe\"",
            "",
            "[options]",
            "VirtualHostSubMenu = \"on\"",
            "SupportMySQL =\"on\"",
            &format!("SupportMariaDB =\"{}\"", o.support_mariadb.unwrap_or("on")),
            "",
            "[php]",
            "phpVersion = \"8.2.13\"",
            "phpIniDir = \".\"",
            "phpConfFile = \"php.ini\"",
            "phpExeDir = \".\"",
            &format!("mysqlDefaultPort= \"{}\"", o.default_port.unwrap_or("3306")),
            "",
            "[phpCli]",
            "phpCliVersion =\"8.2.13\"",
            "",
            "[apache]",
            "apacheVersion =\"2.4.58\"",
            "apacheExeDir = \"bin\"",
            "apacheServiceInstallParams =\"-n wampapache64 -k install\"",
            "[apacheoptions]",
            "apacheUseOtherPort = \"off\"",
            "apachePortUsed = \"80\"",
            "",
            "[mysql]",
            "mysqlVersion =\"8.2.0\"",
            "mysqlConfFile = \"my.ini\"",
            "mysqlServiceInstallParams =\"--install-manual wampmysqld64\"",
            "[mysqloptions]",
            &format!("mysqlPortUsed =\"{}\"", o.mysql_port.unwrap_or("3306")),
            "mysqlUseOtherPort =\"off\"",
            "mysqlConsolePrompt= \"\\U-MySQL\\v-['\\d']>\"",
            "",
            "[mariadb]",
            "mariadbVersion =\"11.2.2\"",
            "mariadbConfFile = \"my.ini\"",
            "[mariadboptions]",
            &format!("mariaPortUsed =\"{}\"", o.maria_port.unwrap_or("3307")),
            "mariaUseOtherPort =\"on\"",
            "",
            "[service]",
            "ServiceApache =\"wampapache64\"",
            "ServiceMysql =\"wampmysqld64\"",
            "ServiceMariadb =\"wampmariadb64\"",
        ])
    }

    /// A WampServer 3 my.ini: client group + the service group, no [mysqld].
    pub(crate) fn my_ini(engine: WampEngine, version: &str, port: u16) -> String {
        let group = match engine {
            WampEngine::Mysql => "wampmysqld64",
            WampEngine::Mariadb => "wampmariadb64",
        };
        let e = engine.as_str();
        let dir = format!("c:/wamp64/bin/{e}/{e}{version}");
        let mut lines: Vec<String> = vec![
            format!("; {} config file.", engine.label()),
            "[client]".into(),
            format!("port={port}"),
            format!("socket=/tmp/{e}.sock"),
            "".into(),
            "; This [...] section has the name of the service".into(),
            format!("[{group}]"),
            ";skip_grant_tables".into(),
            format!("port={port}"),
            format!("socket=/tmp/{e}.sock"),
            "key_buffer_size=256M".into(),
            "skip_external_locking".into(),
            format!("basedir=\"{dir}\""),
            format!("log_error=\"c:/wamp64/logs/{e}.log\""),
            format!("datadir=\"{dir}/data\""),
            format!("lc_messages_dir=\"{dir}/share\""),
            "lc_messages=en_US".into(),
            "default_storage_engine=MYISAM".into(),
            "secure_file_priv=\"c:/wamp64/tmp\"".into(),
            "tmpdir=\"c:/wamp64/tmp\"".into(),
            ";log_bin=mysql-bin".into(),
            "innodb_buffer_pool_size = 16M ; tuned".into(),
        ];
        if engine == WampEngine::Mysql {
            lines.push("mysqlx=0".into());
        }
        lines.extend(["".into(), "[mysqldump]".into(), "quick".into(), "max_allowed_packet=512M".into()]);
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        crlf(&refs)
    }

    fn vhosts(outside: &str) -> String {
        let o = outside.replace('\\', "/");
        crlf(&[
            "# Virtual Hosts",
            "#",
            "<VirtualHost *:80>",
            "  ServerName localhost",
            "  ServerAlias localhost",
            "  DocumentRoot \"${INSTALL_DIR}/www\"",
            "  <Directory \"${INSTALL_DIR}/www/\">",
            "    Options +Indexes +Includes +FollowSymLinks +MultiViews",
            "    AllowOverride All",
            "    Require local",
            "  </Directory>",
            "</VirtualHost>",
            "#",
            "<VirtualHost *:80>",
            "\tServerName myproject",
            "\tDocumentRoot \"c:/wamp64/www/blog\"",
            "\t<Directory  \"c:/wamp64/www/blog/\">",
            "\t\tOptions +Indexes +Includes +FollowSymLinks +MultiViews",
            "\t\tAllowOverride All",
            "\t\tRequire local",
            "\t</Directory>",
            "  <IfModule fcgid_module>",
            "    Define FCGIPHPVERSION \"8.1.26\"",
            "    FcgidInitialEnv PHPRC ${PHPROOT}${FCGIPHPVERSION}",
            "  </IfModule>",
            "</VirtualHost>",
            "#",
            "<VirtualHost *:80>",
            "\tServerName crm.local",
            "\tServerAlias www.crm.local",
            &format!("\tDocumentRoot \"{o}\""),
            &format!("\t<Directory  \"{o}/\">"),
            "\t\tRequire local",
            "\t</Directory>",
            "</VirtualHost>",
            "#",
        ])
    }

    fn php_for_apache() -> String {
        crlf(&[
            "[PHP]",
            "extension_dir =\"c:/wamp64/bin/php/php8.2.13/ext/\"",
            ";extension=bz2",
            "extension=curl",
            "extension=intl",
            "extension=mbstring",
            "extension=exif      ; Must be after mbstring as it depends on it",
            "extension=mysqli",
            "extension=pdo_mysql",
            "zend_extension=\"c:/wamp64/bin/php/php8.2.13/ext/php_opcache.dll\"",
            "zend_extension=\"c:/wamp64/bin/php/php8.2.13/zend_ext/php_xdebug-3.2.2-8.2-vs16-x86_64.dll\"",
        ])
    }

    fn write(file: &str, body: &str) {
        if let Some(parent) = Path::new(file).parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(file, body).unwrap();
    }

    fn mkdirs(dirs: &[String]) {
        for d in dirs {
            fs::create_dir_all(d).unwrap();
        }
    }

    pub(crate) struct FakeWamp {
        pub _tmp: tempfile::TempDir,
        pub scratch: String,
        pub root: String,
        pub outside: String,
    }

    /// A wamp64 tree in a tmp dir, shaped like a real WampServer 3.3 install.
    pub(crate) fn make_wamp(o: &ConfOverrides) -> FakeWamp {
        let tmp = tempfile::tempdir().unwrap();
        let scratch = tmp.path().to_string_lossy().into_owned();
        let root = njoin(&[&scratch, "wamp64"]);
        let outside = njoin(&[&scratch, "projects", "crm"]);
        let j = |parts: &[&str]| {
            let mut all = vec![root.as_str()];
            all.extend_from_slice(parts);
            njoin(&all)
        };
        write(&j(&["wampmanager.conf"]), &wamp_manager_conf(o));
        write(&j(&["wampmanager.exe"]), "");
        write(&j(&["wampmanager.ini"]), "[Config]\r\n");
        // www: WampServer's own pages + user projects.
        for f in ["index.php", "add_vhost.php", "test_sockets.php", "testmysql.php", "favicon.ico"] {
            write(&j(&["www", f]), "<?php");
        }
        mkdirs(&[
            j(&["www", "wamplangues"]),
            j(&["www", "wampthemes"]),
            j(&["www", "blog"]),
            j(&["www", "api"]),
            j(&["www", ".git"]),
            outside.clone(),
        ]);
        // Apache: the active version + an older one + modules_sup.
        let apache = j(&["bin", "apache", "apache2.4.58"]);
        mkdirs(&[j(&["bin", "apache", "apache2.4.54.2"]), j(&["bin", "apache", "modules_sup"])]);
        write(
            &njoin(&[&apache, "wampdefineapache.conf"]),
            &crlf(&[
                "; Variables defined by Apache - To be used by some PHP scripts.",
                "INSTALL_DIR = \"c:/wamp64\"",
                "APACHE_DIR = \"c:/wamp64/bin/apache/apache2.4.58\"",
                "SRVROOT = \"c:/wamp64/bin/apache/apache2.4.58\"",
                "PHPROOT = \"c:/wamp64/bin/php/php\"",
            ]),
        );
        write(&njoin(&[&apache, "conf", "extra", "httpd-vhosts.conf"]), &vhosts(&outside));
        // PHP: two versions, the active one has phpForApache.ini AND php.ini (CLI).
        write(&j(&["bin", "php", "DO_NOT_DELETE_8.2.13.txt"]), "");
        write(&j(&["bin", "php", "php7.4.33", "php.ini"]), "extension=gd\r\n");
        write(&j(&["bin", "php", "php8.2.13", "phpForApache.ini"]), &php_for_apache());
        write(&j(&["bin", "php", "php8.2.13", "php.ini"]), "extension=sodium\r\n");
        // MySQL 8.2.0 and MariaDB 11.2.2, each with its own data dir.
        let port = |s: Option<&str>, d: u16| s.and_then(|p| p.parse().ok()).unwrap_or(d);
        let mysql = j(&["bin", "mysql", "mysql8.2.0"]);
        write(&njoin(&[&mysql, "my.ini"]), &my_ini(WampEngine::Mysql, "8.2.0", port(o.mysql_port, 3306)));
        for exe in ["mysqld.exe", "mysqldump.exe", "mysql.exe"] {
            write(&njoin(&[&mysql, "bin", exe]), "");
        }
        for d in ["mysql", "sys", "performance_schema", "phpmyadmin", "shop_db", "shared_db", "#innodb_redo"] {
            fs::create_dir_all(njoin(&[&mysql, "data", d])).unwrap();
        }
        let maria = j(&["bin", "mariadb", "mariadb11.2.2"]);
        write(&njoin(&[&maria, "my.ini"]), &my_ini(WampEngine::Mariadb, "11.2.2", port(o.maria_port, 3307)));
        for exe in ["mysqld.exe", "mariadb-dump.exe", "mariadb.exe"] {
            write(&njoin(&[&maria, "bin", exe]), "");
        }
        for d in ["mysql", "phpmyadmin", "wiki", "Shared_DB"] {
            fs::create_dir_all(njoin(&[&maria, "data", d])).unwrap();
        }
        FakeWamp { _tmp: tmp, scratch, root, outside }
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn candidate_roots_wamp64_then_wamp_c_first_windows_only() {
        let roots = wamp_candidate_roots("win32");
        assert_eq!(roots[..4], strs(&["C:\\wamp64", "C:\\wamp", "D:\\wamp64", "D:\\wamp"])[..]);
        assert_eq!(roots.len(), 48);
        assert!(wamp_candidate_roots("darwin").is_empty());
    }

    #[test]
    fn find_root_takes_first_real_install_and_ignores_bare_folder() {
        let w = make_wamp(&ConfOverrides::default());
        let bare = njoin(&[&w.scratch, "empty"]);
        fs::create_dir_all(njoin(&[&bare, "www"])).unwrap();
        assert_eq!(find_wamp_root(&[njoin(&[&w.scratch, "nope"]), bare.clone(), w.root.clone()]), Some(w.root.clone()));
        assert_eq!(find_wamp_root(&[bare]), None);
    }

    #[test]
    fn manager_conf_reads_versions_ports_and_services() {
        assert_eq!(
            parse_wamp_manager_conf(&wamp_manager_conf(&ConfOverrides::default())),
            WampManagerConf {
                version: Some("3.3.2".into()),
                install_dir: Some("c:/wamp64".into()),
                php: Some("8.2.13".into()),
                apache: Some("2.4.58".into()),
                apache_port: Some(80),
                mysql: WampEngineConf {
                    version: Some("8.2.0".into()),
                    enabled: true,
                    port: Some(3306),
                    service: Some("wampmysqld64".into()),
                },
                mariadb: WampEngineConf {
                    version: Some("11.2.2".into()),
                    enabled: true,
                    port: Some(3307),
                    service: Some("wampmariadb64".into()),
                },
                default_db_port: Some(3306),
            }
        );
    }

    #[test]
    fn manager_conf_support_off_turns_engine_off() {
        let o = ConfOverrides { support_mariadb: Some("off"), ..Default::default() };
        assert!(!parse_wamp_manager_conf(&wamp_manager_conf(&o)).mariadb.enabled);
        // No [options] at all: an old WampServer, every engine on.
        assert!(parse_wamp_manager_conf("").mysql.enabled);
    }

    #[test]
    fn ini_sections_keep_section_keys_apart_and_drop_comments() {
        let ini = parse_ini_sections("[a]\r\nport = \"1\" ; one\r\n;port=9\r\n[b]\r\nport=2 # two\r\nport=3\r\nx=a;b\r\n");
        assert_eq!(ini["a"]["port"], "1");
        assert_eq!(ini["b"]["port"], "2");
        assert_eq!(ini["b"]["x"], "a;b");
        assert!(ini.contains_key(""));
    }

    #[test]
    fn my_ini_settings_come_from_service_group_not_client() {
        let body = my_ini(WampEngine::Mariadb, "11.2.2", 3307).replace("[client]\r\nport=3307", "[client]\r\nport=9999");
        assert_eq!(
            wamp_my_ini_settings(&body, Some("wampmariadb64"), WampEngine::Mariadb),
            WampMyIniSettings {
                group: Some("wampmariadb64".into()),
                port: Some(3307),
                datadir: Some("c:/wamp64/bin/mariadb/mariadb11.2.2/data".into()),
            }
        );
    }

    #[test]
    fn my_ini_settings_fall_back_to_32bit_group_then_mysqld() {
        let x86 = my_ini(WampEngine::Mysql, "5.7.31", 3306).replace("[wampmysqld64]", "[wampmysqld]");
        assert_eq!(wamp_my_ini_settings(&x86, None, WampEngine::Mysql).group.as_deref(), Some("wampmysqld"));
        assert_eq!(
            wamp_my_ini_settings("[mysqld]\nport=3308\n", None, WampEngine::Mysql),
            WampMyIniSettings { group: Some("mysqld".into()), port: Some(3308), datadir: None }
        );
        assert_eq!(wamp_my_ini_settings("[client]\nport=1\n", None, WampEngine::Mysql).group, None);
        // A versioned service name (`wampmariadb64-11`) is still found by its prefix.
        let named = "[wampmariadb64-11]\nport=3309\n";
        assert_eq!(wamp_my_ini_settings(named, None, WampEngine::Mariadb).port, Some(3309));
        // CRLF is one line break: no blank lines appear between the group's lines.
        let group = wamp_server_group("[mysqld]\r\na=1\r\nb=2\r\n", None, WampEngine::Mysql).unwrap();
        assert_eq!(group.lines, strs(&["a=1", "b=2", ""]));
    }

    #[test]
    fn rebase_points_install_dir_paths_at_the_current_folder() {
        assert_eq!(
            rebase_wamp_path("c:/wamp64/bin/mysql/mysql8.2.0/data", "D:\\tools\\wamp64", Some("c:/wamp64"), &BTreeMap::new()),
            njoin(&["D:\\tools\\wamp64", "bin", "mysql", "mysql8.2.0", "data"])
        );
        assert_eq!(rebase_wamp_path("C:\\WAMP64\\", "/r", Some("c:/wamp64/"), &BTreeMap::new()), "/r");
    }

    #[test]
    fn rebase_expands_defines_and_leaves_other_paths_alone() {
        let defines = BTreeMap::from([("INSTALL_DIR".to_string(), "c:/wamp64".to_string())]);
        assert_eq!(rebase_wamp_path("${INSTALL_DIR}/www/x", "/r", None, &defines), njoin(&["/r", "www", "x"]));
        let sep = PathApi::native().sep();
        assert_eq!(
            rebase_wamp_path("e:/sites/shop", "/r", Some("c:/wamp64"), &BTreeMap::new()),
            format!("e:{sep}sites{sep}shop")
        );
        assert_eq!(rebase_wamp_path("${NOPE}/x", "/r", None, &BTreeMap::new()), format!("${{NOPE}}{sep}x"));
    }

    #[test]
    fn vhosts_with_wamp_defines_in_win32_paths() {
        let expand = |raw: &str| raw.replace("${INSTALL_DIR}", "C:/wamp64");
        let opts = ParseVhostsOptions {
            htdocs: Some("C:\\wamp64\\www".into()),
            path_api: Some(PathApi::Win32),
            expand: Some(&expand),
        };
        let v = parse_httpd_vhosts(&vhosts("D:\\projects\\crm"), "C:\\wamp64\\bin\\apache\\apache2.4.58", &opts);
        let pairs: Vec<(&str, &str)> = v.iter().map(|v| (v.server_name.as_str(), v.doc_root.as_str())).collect();
        // add_vhost.php writes the folder lower-cased; Windows paths ignore case.
        assert_eq!(pairs, vec![("myproject", "c:\\wamp64\\www\\blog"), ("crm.local", "D:\\projects\\crm")]);
        assert_eq!(v[1].aliases, vec!["www.crm.local"]);
    }

    #[test]
    fn vhost_php_reads_each_fcgi_version() {
        let m = parse_wamp_vhost_php(&vhosts("D:\\x"));
        assert_eq!(m.into_iter().collect::<Vec<_>>(), vec![("myproject".to_string(), "8.1.26".to_string())]);
    }

    #[test]
    fn projects_skip_wamp_folders_and_files() {
        let w = make_wamp(&ConfOverrides::default());
        assert_eq!(list_wamp_projects(&njoin(&[&w.root, "www"])), vec!["api", "blog"]);
    }

    #[test]
    fn detect_maps_vhosts_and_projects_to_sites() {
        let w = make_wamp(&ConfOverrides::default());
        let info = detect_wamp(Some(&w.root));
        assert!(info.found);
        assert_eq!(info.version.as_deref(), Some("3.3.2"));
        assert_eq!(
            info.sites,
            vec![
                // A bare ServerName keeps <name>.test and stays reachable as an alias.
                WampSite {
                    site: XamppSite {
                        name: "blog".into(),
                        root: njoin(&[&w.root, "www", "blog"]),
                        hostname: None,
                        aliases: strs(&["myproject"]),
                    },
                    php_version: Some("8.1.26".into()),
                },
                // A vhost outside www, with its custom hostname.
                WampSite {
                    site: XamppSite {
                        name: "crm".into(),
                        root: w.outside.clone(),
                        hostname: Some("crm.local".into()),
                        aliases: strs(&["www.crm.local"]),
                    },
                    php_version: None,
                },
                // A www project no vhost covers.
                WampSite {
                    site: XamppSite {
                        name: "api".into(),
                        root: njoin(&[&w.root, "www", "api"]),
                        hostname: None,
                        aliases: vec![],
                    },
                    php_version: None,
                },
            ]
        );
        let json = serde_json::to_value(&info.sites[0]).unwrap();
        assert_eq!(
            json,
            json!({ "name": "blog", "root": njoin(&[&w.root, "www", "blog"]), "aliases": ["myproject"], "phpVersion": "8.1.26" })
        );
        assert_eq!(
            wamp_detected_line(&info),
            "Detected WampServer: 3 site(s) · PHP 8.2.13 · MySQL 8.2.0 · MariaDB 11.2.2"
        );
    }

    #[test]
    fn detect_reads_php_from_php_for_apache_ini() {
        let w = make_wamp(&ConfOverrides::default());
        let php = detect_wamp(Some(&w.root)).php;
        assert_eq!(php.version.as_deref(), Some("8.2.13"));
        assert_eq!(php.ini, Some(njoin(&[&w.root, "bin", "php", "php8.2.13", "phpForApache.ini"])));
        assert_eq!(php.extensions, strs(&["curl", "intl", "mbstring", "exif", "mysqli", "pdo_mysql", "opcache"]));
    }

    #[test]
    fn detect_finds_both_engines_default_first_and_drops_duplicates() {
        let w = make_wamp(&ConfOverrides::default());
        let dbs = detect_wamp(Some(&w.root)).dbs;
        assert_eq!(dbs.len(), 2);
        let (mysql, maria) = (&dbs[0], &dbs[1]);
        assert_eq!(mysql.engine, WampEngine::Mysql);
        assert_eq!(mysql.db.family, DbEngineFamily::Mysql);
        assert_eq!(mysql.db.version.as_deref(), Some("8.2.0"));
        assert_eq!(mysql.port, 3306);
        assert!(mysql.is_default);
        assert_eq!(mysql.service_group.as_deref(), Some("wampmysqld64"));
        assert_eq!(mysql.db.data_dir, Some(njoin(&[&w.root, "bin", "mysql", "mysql8.2.0", "data"])));
        assert!(mysql.duplicates.is_empty());
        let mut names = mysql.db.databases.clone();
        names.sort();
        assert_eq!(names, strs(&["shared_db", "shop_db"]));

        let mb = njoin(&[&w.root, "bin", "mariadb", "mariadb11.2.2", "bin"]);
        assert_eq!(maria.engine, WampEngine::Mariadb);
        assert_eq!(maria.db.family, DbEngineFamily::Mariadb);
        assert_eq!(maria.db.version.as_deref(), Some("11.2.2"));
        assert_eq!(maria.port, 3307);
        assert!(!maria.is_default);
        assert_eq!(maria.db.mysqld, Some(njoin(&[&mb, "mysqld.exe"])));
        assert_eq!(maria.db.mysqldump, Some(njoin(&[&mb, "mariadb-dump.exe"])));
        assert_eq!(maria.db.client, Some(njoin(&[&mb, "mariadb.exe"])));
        assert_eq!(maria.db.databases, strs(&["wiki"]));
        assert_eq!(maria.duplicates, strs(&["Shared_DB"]));
        assert_eq!(maria.my_ini, Some(njoin(&[&w.root, "bin", "mariadb", "mariadb11.2.2", "my.ini"])));

        let json = serde_json::to_value(maria).unwrap();
        assert_eq!(json["engine"], "mariadb");
        assert_eq!(json["isDefault"], false);
        assert_eq!(json["serviceGroup"], "wampmariadb64");
        assert_eq!(json["dataDir"], njoin(&[&w.root, "bin", "mariadb", "mariadb11.2.2", "data"]).as_str());
    }

    #[test]
    fn detect_puts_mariadb_first_when_it_is_default() {
        let w = make_wamp(&ConfOverrides { mysql_port: Some("3308"), maria_port: Some("3306"), ..Default::default() });
        let dbs = detect_wamp(Some(&w.root)).dbs;
        let got: Vec<(WampEngine, u16, bool)> = dbs.iter().map(|d| (d.engine, d.port, d.is_default)).collect();
        assert_eq!(got, vec![(WampEngine::Mariadb, 3306, true), (WampEngine::Mysql, 3308, false)]);
        assert_eq!(dbs[1].duplicates, strs(&["shared_db"]));
    }

    #[test]
    fn detect_leaves_out_switched_off_engine() {
        let w = make_wamp(&ConfOverrides { support_mariadb: Some("off"), ..Default::default() });
        let engines: Vec<WampEngine> = detect_wamp(Some(&w.root)).dbs.iter().map(|d| d.engine).collect();
        assert_eq!(engines, vec![WampEngine::Mysql]);
    }

    #[test]
    fn detect_falls_back_to_newest_version_folders_without_manager_conf() {
        let w = make_wamp(&ConfOverrides::default());
        fs::remove_file(njoin(&[&w.root, "wampmanager.conf"])).unwrap();
        let info = detect_wamp(Some(&w.root));
        assert!(info.found);
        assert_eq!(info.php.version.as_deref(), Some("8.2.13"));
        assert_eq!(info.apache.version.as_deref(), Some("2.4.58"));
        let engines: Vec<WampEngine> = info.dbs.iter().map(|d| d.engine).collect();
        assert_eq!(engines, vec![WampEngine::Mysql, WampEngine::Mariadb]);
    }

    #[test]
    fn detect_reports_not_found_for_other_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let info = detect_wamp(Some(&tmp.path().to_string_lossy()));
        assert!(!info.found);
        assert!(info.sites.is_empty() && info.dbs.is_empty());
        assert_eq!(info.apache, WampApacheInfo { version: None, port: 80 });
    }

    #[test]
    fn version_dirs_sort_numerically_and_skip_other_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().to_string_lossy().into_owned();
        for d in ["php7.4.33", "php8.10.0", "php8.2.13", "modules_sup", "phpx", "PHP8.3.0RC1"] {
            fs::create_dir_all(njoin(&[&parent, d])).unwrap();
        }
        fs::write(njoin(&[&parent, "php9.0.0"]), "").unwrap(); // a file, not a folder
        let versions: Vec<String> = wamp_version_dirs(&parent, "php").into_iter().map(|d| d.version).collect();
        assert_eq!(versions, strs(&["8.10.0", "8.3.0RC1", "8.2.13", "7.4.33"]));
        assert!(wamp_version_dirs(&njoin(&[&parent, "missing"]), "php").is_empty());
    }

    #[test]
    fn held_ports_only_for_exes_inside_wamp_folder() {
        let l = |port, exe: Option<&str>| PortListener { port, exe: exe.map(str::to_string) };
        assert_eq!(
            wamp_held_ports(
                "C:\\wamp64",
                &[
                    l(80, Some("C:\\wamp64\\bin\\apache\\apache2.4.58\\bin\\httpd.exe")),
                    l(443, Some("C:\\Program Files\\Skype\\skype.exe")),
                    l(3306, Some("c:/WAMP64/bin/mysql/mysql8.2.0/bin/mysqld.exe")),
                    l(3307, None),
                    l(3308, Some("C:\\wamp64-old\\mysqld.exe")),
                    l(80, Some("C:\\wamp64\\bin\\apache\\httpd.exe")),
                ]
            ),
            vec![80, 3306]
        );
    }

    #[test]
    fn import_event_sends_counts_only() {
        assert_eq!(
            wamp_import_event(&strs(&["a", "b"]), &strs(&["x"]), 2, true),
            json!({ "sites": 2, "databases": 1, "engines": 2, "ok": true })
        );
    }

    #[test]
    fn held_classification_and_detect_json() {
        let mut probed = false;
        assert_eq!(wamp_db_held(3307, &[80], 3306, || unreachable!()), None);
        assert_eq!(wamp_db_held(3306, &[3306], 3306, || unreachable!()), Some(WampHeld::Port));
        assert_eq!(
            wamp_db_held(3307, &[3307], 3306, || {
                probed = true;
                true
            }),
            Some(WampHeld::Live)
        );
        assert!(probed);
        assert_eq!(wamp_db_held(3307, &[3307], 3306, || false), Some(WampHeld::Locked));

        let w = make_wamp(&ConfOverrides::default());
        let info = detect_wamp(Some(&w.root));
        let v = wamp_detect_value(&info, &[3307], &[None, Some(WampHeld::Locked)]);
        assert_eq!(v["heldPorts"], json!([3307]));
        assert!(v["dbs"][0].get("held").is_none());
        assert_eq!(v["dbs"][1]["held"], "locked");
        assert_eq!(v["installDir"], "c:/wamp64");
    }

    #[test]
    fn db_port_note_names_the_old_and_new_port() {
        assert_eq!(
            wamp_db_port_note("MariaDB", 3307, 3306),
            "Databases from WampServer's MariaDB (port 3307) are now on EnvKit's MySQL port 3306; sites with DB_PORT=3307 in their .env need DB_PORT=3306."
        );
    }

    #[test]
    fn on_disk_casing_leaves_missing_and_symlinked_paths_as_given() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = real_path_native(&tmp.path().to_string_lossy()).unwrap();
        let missing = njoin(&[&dir, "nope", "shop"]);
        assert_eq!(on_disk_casing(&missing), missing);
        let target = njoin(&[&dir, "Target"]);
        fs::create_dir_all(&target).unwrap();
        let link = njoin(&[&dir, "link"]);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&target, &link).ok();
        assert_eq!(on_disk_casing(&link), link);
        // A path already spelled as on disk comes back the same.
        assert_eq!(on_disk_casing(&target), target);
    }

    #[test]
    fn on_disk_casing_returns_the_on_disk_spelling() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = real_path_native(&tmp.path().to_string_lossy()).unwrap();
        let real = njoin(&[&dir, "Sites", "Shop"]);
        fs::create_dir_all(&real).unwrap();
        let lower = njoin(&[&dir, "sites", "shop"]);
        if !exists(&lower) {
            return; // case-sensitive file system: nothing to fix
        }
        let want = real_path_native(&real).unwrap();
        assert_eq!(on_disk_casing(&lower), want);
        assert_eq!(on_disk_casing(&lower.replace('\\', "/")), want);
    }

    #[test]
    fn detect_registers_lower_cased_vhost_root_with_real_casing() {
        let w = make_wamp(&ConfOverrides::default());
        let real_root = real_path_native(&w.root).unwrap();
        let sites = njoin(&[&PathApi::native().dirname(&real_root), "Sites", "Shop"]);
        fs::create_dir_all(&sites).unwrap();
        let lower = sites.to_lowercase();
        if !exists(&lower) {
            return;
        }
        let conf = njoin(&[&w.root, "bin", "apache", "apache2.4.58", "conf", "extra", "httpd-vhosts.conf"]);
        fs::write(
            &conf,
            format!(
                "<VirtualHost *:80>\r\n\tServerName shop.local\r\n\tDocumentRoot \"{}\"\r\n</VirtualHost>\r\n",
                lower.replace('\\', "/")
            ),
        )
        .unwrap();
        let info = detect_wamp(Some(&w.root));
        let site = info.sites.iter().find(|s| s.site.hostname.as_deref() == Some("shop.local")).unwrap();
        assert_eq!(site.site.root, real_path_native(&sites).unwrap());
    }

    #[test]
    fn numeric_cmp_orders_versions() {
        use std::cmp::Ordering::*;
        assert_eq!(numeric_cmp("8.10.0", "8.2.13"), Greater);
        assert_eq!(numeric_cmp("2.4.58", "2.4.54.2"), Greater);
        assert_eq!(numeric_cmp("11.2.2", "11.2.2"), Equal);
        assert_eq!(numeric_cmp("5.7", "5.7.31"), Less);
    }
}
