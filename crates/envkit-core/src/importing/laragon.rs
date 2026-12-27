//! Laragon detection + (safe) database migration, following the Electron app's
//! `src/engine/laragon.ts`.
//!
//! Detection reflects Laragon's real on-disk layout:
//!  - the install root holds `bin\<tool>\<version>` dirs and `usr\laragon.ini`,
//!  - `laragon.ini` carries `DataDir` (e.g. C:\laragon\data) and a `||`-separated
//!    `DocumentRootList` (the project roots — often D:\www, not bin\www),
//!  - each `bin\mysql\<ver>` has a `my.ini` whose `datadir` points at the live database
//!    folder under DataDir (e.g. C:\laragon\data\mysql-9.4).
//!
//! File-level DB migration is only reliable as a whole-datadir move within the SAME
//! engine family (MariaDB↔MariaDB): InnoDB's data dictionary lives in the shared system
//! tablespace, so copying individual `data/<db>` folders corrupts things. Across families
//! (MySQL 8/9 → MariaDB) the data files are unreadable, so a logical mysqldump→import is
//! used instead (see `laragon_db.rs`).
//!
//! Binary names (`mysqld.exe`, `mysql.exe` …) are looked up literally on every OS, as in
//! the TS, so tests can use fake folders anywhere.

use std::cmp::Ordering;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR_STR};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

/// Schemas MariaDB/MySQL ships itself — not user data.
const SYSTEM_SCHEMAS: &[&str] = &["mysql", "performance_schema", "sys", "information_schema", "test"];

/// Default Laragon install root on Windows: the one place this path is hard-coded.
pub const LARAGON_DEFAULT_ROOT: &str = "C:\\laragon";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DbEngineFamily {
    Mariadb,
    Mysql,
    #[default]
    Unknown,
}

impl DbEngineFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            DbEngineFamily::Mariadb => "mariadb",
            DbEngineFamily::Mysql => "mysql",
            DbEngineFamily::Unknown => "unknown",
        }
    }
}

impl fmt::Display for DbEngineFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// LaragonDbInfo. Paths are strings, as the UI receives them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LaragonDbInfo {
    pub version: Option<String>,
    pub family: DbEngineFamily,
    /// The live data directory holding the databases (from my.ini datadir).
    pub data_dir: Option<String>,
    /// Folder containing mysqld.exe / mysqldump.exe / mysql.exe.
    pub bin_dir: Option<String>,
    pub mysqld: Option<String>,
    pub mysqldump: Option<String>,
    pub client: Option<String>,
    /// User (non-system) database names, decoded (e.g. web-store).
    pub databases: Vec<String>,
}

/// LaragonInfo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaragonInfo {
    pub root: String,
    pub found: bool,
    /// Candidate project roots from laragon.ini DocumentRootList (existing dirs).
    pub projects_roots: Vec<String>,
    /// PHP versions under bin\php, newest first.
    pub php: Vec<String>,
    /// Node present under bin\nodejs (dir name), if any.
    pub node: Option<String>,
    pub db: LaragonDbInfo,
}

/// DbCopyResult.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbCopyResult {
    pub copied: bool,
    pub databases: Vec<String>,
    /// Why the copy was skipped (only set when copied is false).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[allow(clippy::unwrap_used)] // a constant pattern
fn version_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d+\.\d+\.\d+)").unwrap())
}

fn version_in(name: &str) -> Option<String> {
    version_re().captures(name).map(|c| c[1].to_string())
}

/// `a.localeCompare(b, undefined, { numeric: true })`, approximated: runs of digits
/// compare as numbers, everything else case-insensitively (then exactly, as a tiebreak).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn chunks(s: &str) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for ch in s.chars() {
            let digit = ch.is_ascii_digit();
            match out.last_mut() {
                Some((d, buf)) if *d == digit => buf.push(ch),
                _ => out.push((digit, ch.to_string())),
            }
        }
        out
    }
    let (ca, cb) = (chunks(a), chunks(b));
    for (x, y) in ca.iter().zip(cb.iter()) {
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
    ca.len().cmp(&cb.len()).then_with(|| a.cmp(b))
}

/// Node's `path.resolve`: absolute, with `.`/`..` folded lexically (no symlink lookups,
/// and the path need not exist — unlike `canonicalize`).
pub(crate) fn resolve_path(p: &Path) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn exists(p: impl AsRef<Path>) -> bool {
    p.as_ref().exists()
}

/// Directory names under `parent`, newest version first.
fn version_dirs_desc(parent: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(parent) else { return Vec::new() };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by(|a, b| natural_cmp(b, a));
    names
}

/// Decode MySQL's filename encoding for db dir names (@002d → "-", etc.).
pub fn decode_db_name(name: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    #[allow(clippy::unwrap_used)]
    let re = RE.get_or_init(|| Regex::new(r"(?i)@([0-9a-f]{4})").unwrap());
    re.replace_all(name, |c: &regex::Captures<'_>| {
        u32::from_str_radix(&c[1], 16)
            .ok()
            .and_then(char::from_u32)
            .map(|ch| ch.to_string())
            // A lone surrogate (JS would keep a broken UTF-16 unit): leave the text as is.
            .unwrap_or_else(|| c[0].to_string())
    })
    .into_owned()
}

/// User (non-system) database names inside a data dir, decoded (read_dir order).
pub fn list_user_databases(data_dir: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(data_dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('#'))
        .map(|n| decode_db_name(&n))
        .filter(|n| !SYSTEM_SCHEMAS.contains(&n.to_lowercase().as_str()))
        .collect()
}

/// Read a single key from a simple INI body (first match wins, unquoted).
pub fn read_ini_value(body: &str, key: &str) -> Option<String> {
    let re = Regex::new(&format!(r#"(?im)^\s*{}\s*=\s*"?([^"\r\n]+)"?\s*$"#, regex::escape(key))).ok()?;
    re.captures(body).map(|c| c[1].trim().to_string())
}

fn first_existing(candidates: &[PathBuf]) -> Option<String> {
    candidates.iter().find(|c| !c.as_os_str().is_empty() && c.exists()).map(|c| path_str(c))
}

/// Classify a MySQL data dir as MySQL 8+ (mysql.ibd / #innodb_redo) vs MariaDB.
fn fingerprint_family(dir_name: &str, data_dir: Option<&Path>) -> DbEngineFamily {
    let lower = dir_name.to_lowercase();
    if lower.contains("maria") {
        return DbEngineFamily::Mariadb;
    }
    if lower.contains("mysql") {
        return DbEngineFamily::Mysql;
    }
    if let Some(dd) = data_dir.filter(|d| d.exists()) {
        if dd.join("mysql.ibd").exists() || dd.join("#innodb_redo").exists() {
            return DbEngineFamily::Mysql; // MySQL 8.0+ data-dictionary fingerprint
        }
        if dd.join("aria_log_control").exists() {
            return DbEngineFamily::Mariadb;
        }
    }
    DbEngineFamily::Unknown
}

/// Whether an import source really has a MySQL/MariaDB: its server binary, or databases
/// to bring over. A real install with an empty data folder counts, because its sites may
/// expect a database server.
pub fn source_has_database_server(db: &LaragonDbInfo) -> bool {
    db.mysqld.is_some() || !db.databases.is_empty()
}

/// Detect the active DB engine of a Laragon install.
fn detect_laragon_db(base: &Path, data_root: &Path) -> LaragonDbInfo {
    let mysql_bin = base.join("bin").join("mysql");
    let mut server_without_data: Option<LaragonDbInfo> = None;
    for name in version_dirs_desc(&mysql_bin) {
        let ver_root = mysql_bin.join(&name);
        let bin_dir = ver_root.join("bin");
        // The datadir is usually declared in the version's my.ini; fall back to the
        // conventional <DataDir>\<engine-major.minor> and <verRoot>\data.
        let my_ini = ver_root.join("my.ini");
        let mut data_dir: Option<PathBuf> = None;
        if let Ok(bytes) = fs::read(&my_ini) {
            if let Some(declared) = read_ini_value(&String::from_utf8_lossy(&bytes), "datadir") {
                data_dir = Some(resolve_path(Path::new(&declared.replace('/', MAIN_SEPARATOR_STR))));
            }
        }
        let version = version_in(&name);
        if !data_dir.as_deref().is_some_and(Path::exists) {
            let mut candidates = Vec::new();
            if let Some(v) = &version {
                let mm = v.split('.').take(2).collect::<Vec<_>>().join(".");
                candidates.push(data_root.join(format!("mysql-{mm}")));
            }
            candidates.push(ver_root.join("data"));
            data_dir = first_existing(&candidates).map(PathBuf::from);
        }
        let Some(data_dir) = data_dir.filter(|d| d.exists()) else {
            // Not the active one, but it does say this Laragon has a server.
            if let Some(mysqld) = first_existing(&[bin_dir.join("mysqld.exe")]) {
                server_without_data.get_or_insert(LaragonDbInfo {
                    bin_dir: Some(path_str(&bin_dir)),
                    mysqld: Some(mysqld),
                    ..LaragonDbInfo::default()
                });
            }
            continue;
        };

        return LaragonDbInfo {
            version,
            family: fingerprint_family(&name, Some(&data_dir)),
            data_dir: Some(path_str(&data_dir)),
            bin_dir: Some(path_str(if bin_dir.exists() { &bin_dir } else { &ver_root })),
            mysqld: first_existing(&[bin_dir.join("mysqld.exe")]),
            mysqldump: first_existing(&[bin_dir.join("mysqldump.exe")]),
            client: first_existing(&[bin_dir.join("mysql.exe"), bin_dir.join("mariadb.exe")]),
            databases: list_user_databases(&data_dir),
        };
    }
    server_without_data.unwrap_or_default()
}

/// Detect everything we can about a Laragon install: projects, PHP, Node, DB.
/// `root` defaults to `C:\laragon` (blank counts as unset).
pub fn detect_laragon(root: Option<&str>) -> LaragonInfo {
    let base_str = root.map(str::trim).filter(|r| !r.is_empty()).unwrap_or(LARAGON_DEFAULT_ROOT);
    let base = Path::new(base_str);
    let found = exists(base.join("bin")) || exists(base.join("laragon.exe"));
    if !found {
        return LaragonInfo {
            root: base_str.to_string(),
            found: false,
            projects_roots: Vec::new(),
            php: Vec::new(),
            node: None,
            db: LaragonDbInfo::default(),
        };
    }

    // laragon.ini → DataDir + DocumentRootList
    let mut data_root = base.join("data");
    let mut projects_roots: Vec<String> = Vec::new();
    if let Ok(bytes) = fs::read(base.join("usr").join("laragon.ini")) {
        let body = String::from_utf8_lossy(&bytes);
        if let Some(dd) = read_ini_value(&body, "DataDir") {
            data_root = resolve_path(Path::new(&dd));
        }
        if let Some(roots) = read_ini_value(&body, "DocumentRootList") {
            for r in roots.split("||").map(str::trim).filter(|s| !s.is_empty()) {
                if exists(r) && !projects_roots.iter().any(|p| p == r) {
                    projects_roots.push(r.to_string());
                }
            }
        }
    }
    // Always consider the conventional www root too.
    let www = path_str(&base.join("www"));
    if exists(&www) && !projects_roots.contains(&www) {
        projects_roots.push(www);
    }

    let php: Vec<String> = version_dirs_desc(&base.join("bin").join("php")).iter().filter_map(|n| version_in(n)).collect();
    let node = version_dirs_desc(&base.join("bin").join("nodejs")).into_iter().next();

    LaragonInfo {
        root: base_str.to_string(),
        found: true,
        projects_roots,
        php,
        node,
        db: detect_laragon_db(base, &data_root),
    }
}

fn is_transient_runtime_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".pid") || lower.ends_with(".err") || lower.ends_with(".sock")
}

/// `fs.cpSync(src, dest, { recursive: true, force: true })`: symlinks are copied as links
/// (unix), files overwrite.
fn copy_recursive(src: &Path, dest: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let target = fs::read_link(src)?;
            let _ = fs::remove_file(dest);
            return std::os::unix::fs::symlink(target, dest);
        }
        #[cfg(not(unix))]
        {
            if fs::metadata(src)?.is_dir() {
                return copy_dir_contents(src, dest);
            }
            fs::copy(src, dest)?;
            return Ok(());
        }
    }
    if meta.is_dir() {
        return copy_dir_contents(src, dest);
    }
    fs::copy(src, dest)?;
    Ok(())
}

fn copy_dir_contents(src: &Path, dest: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        copy_recursive(&entry.path(), &dest.join(entry.file_name()))?;
    }
    Ok(())
}

/// Same-family fast path: copy a MariaDB data directory wholesale into EnvKit's MariaDB
/// (the only reliable file-level move). Conservative — requires the target to be a fresh
/// install (no user databases) and both engines MariaDB; otherwise skips with a reason.
/// Caller MUST stop the target server first. A copy failure is an `Err` (the TS throws).
pub fn copy_laragon_mysql_data(
    source_data_dir: &str,
    target_data_dir: &str,
    source_family: DbEngineFamily,
    target_family: DbEngineFamily,
    on_progress: &mut dyn FnMut(&str),
) -> std::io::Result<DbCopyResult> {
    let skip = |databases: Vec<String>, reason: String| DbCopyResult { copied: false, databases, reason: Some(reason) };
    if source_data_dir.is_empty() || !exists(source_data_dir) {
        return Ok(skip(Vec::new(), "no Laragon database folder found".into()));
    }
    let src = Path::new(source_data_dir);
    let user_dbs = list_user_databases(src);
    if user_dbs.is_empty() {
        return Ok(skip(Vec::new(), "no user databases in Laragon".into()));
    }
    if target_family != DbEngineFamily::Mariadb || source_family == DbEngineFamily::Mysql {
        let reason = format!("engine mismatch (Laragon {source_family} → EnvKit {target_family}); use logical import");
        return Ok(skip(user_dbs, reason));
    }
    let target = Path::new(target_data_dir);
    let existing = list_user_databases(target);
    if !existing.is_empty() {
        let reason = format!("EnvKit already has {} database(s); left untouched to avoid overwriting", existing.len());
        return Ok(skip(user_dbs, reason));
    }

    on_progress(&format!("Copying {} database(s) from Laragon…", user_dbs.len()));
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if is_transient_runtime_file(&name.to_string_lossy()) {
            continue; // transient runtime files
        }
        copy_recursive(&entry.path(), &target.join(&name))?;
    }
    on_progress(&format!("Copied {} database(s).", user_dbs.len()));
    Ok(DbCopyResult { copied: true, databases: user_dbs, reason: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn touch(base: &Path, rel: &str) {
        let p = base.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "").unwrap();
    }

    fn laragon(files: &[&str]) -> TempDir {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("bin")).unwrap();
        for f in files {
            touch(t.path(), f);
        }
        t
    }

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// `base` joined with a `/`-separated relative path, component by component, so the
    /// result compares equal to the detector's own joins on Windows too.
    fn j(base: &Path, rel: &str) -> PathBuf {
        rel.split('/').fold(base.to_path_buf(), |p, c| p.join(c))
    }

    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    #[test]
    fn finds_no_server_in_a_laragon_without_one() {
        let base = laragon(&["bin/php/php-8.2/php.exe"]);
        assert!(!source_has_database_server(&detect_laragon(Some(&s(base.path()))).db));
    }

    #[test]
    fn finds_the_server_of_a_laragon_with_no_data_folder_yet() {
        let base = laragon(&["bin/mysql/mysql-8.0.30/bin/mysqld.exe"]);
        let db = detect_laragon(Some(&s(base.path()))).db;
        assert!(source_has_database_server(&db));
        assert!(db.databases.is_empty());
        assert_eq!(db.mysqld.as_deref(), Some(s(&j(base.path(), "bin/mysql/mysql-8.0.30/bin/mysqld.exe")).as_str()));
        assert_eq!(db.data_dir, None);
        assert_eq!(db.family, DbEngineFamily::Unknown);
    }

    #[test]
    fn decodes_mysql_filename_encoding() {
        assert_eq!(decode_db_name("web@002dstore"), "web-store");
        assert_eq!(decode_db_name("mg@002dmusic@002dsync"), "mg-music-sync");
        assert_eq!(decode_db_name("caf@00E9"), "café");
        assert_eq!(decode_db_name("adplus2"), "adplus2");
        // A lone surrogate is left as written.
        assert_eq!(decode_db_name("x@d800y"), "x@d800y");
    }

    #[test]
    fn reads_ini_values() {
        let body = "[laragon]\r\nDataDir = \"D:\\laragon\\data\"\r\n  documentrootlist=D:\\www||E:\\sites \r\n";
        assert_eq!(read_ini_value(body, "DataDir").as_deref(), Some("D:\\laragon\\data"));
        assert_eq!(read_ini_value(body, "DocumentRootList").as_deref(), Some("D:\\www||E:\\sites"));
        assert_eq!(read_ini_value(body, "Missing"), None);
        assert_eq!(read_ini_value("datadir=/a\ndatadir=/b\n", "datadir").as_deref(), Some("/a"));
        // A key is matched literally, not as a pattern.
        assert_eq!(read_ini_value("a.b=1\naxb=2\n", "a.b").as_deref(), Some("1"));
        assert_eq!(read_ini_value("axb=2\n", "a.b"), None);
    }

    #[test]
    fn natural_order_matches_numeric_locale_compare() {
        let mut v = vec!["mysql-8.0.9", "mysql-8.0.30", "mysql-5.7.44", "mysql-9.4.0"];
        v.sort_by(|a, b| natural_cmp(b, a));
        assert_eq!(v, ["mysql-9.4.0", "mysql-8.0.30", "mysql-8.0.9", "mysql-5.7.44"]);
        assert_eq!(natural_cmp("php-8.10", "PHP-8.9"), Ordering::Greater);
    }

    #[test]
    fn lists_user_databases_without_system_schemas() {
        let t = tempfile::tempdir().unwrap();
        for d in ["mysql", "performance_schema", "sys", "Test", "#innodb_temp", "shop", "web@002dstore"] {
            fs::create_dir_all(t.path().join(d)).unwrap();
        }
        fs::write(t.path().join("ibdata1"), "").unwrap();
        assert_eq!(sorted(list_user_databases(t.path())), ["shop", "web-store"]);
        assert!(list_user_databases(&t.path().join("missing")).is_empty());
    }

    #[test]
    fn not_found_reports_the_root_and_nothing_else() {
        let t = tempfile::tempdir().unwrap();
        let root = s(&t.path().join("nope"));
        let info = detect_laragon(Some(&root));
        assert!(!info.found);
        assert_eq!(info.root, root);
        assert_eq!(info.db, LaragonDbInfo::default());
        // Blank means the default install folder.
        assert_eq!(detect_laragon(Some("  ")).root, "C:\\laragon");
        assert_eq!(detect_laragon(None).root, "C:\\laragon");
    }

    #[test]
    fn detects_projects_php_node_and_the_active_database() {
        let base = laragon(&[
            "bin/php/php-8.1.10-Win32-vs16-x64/php.exe",
            "bin/php/php-8.3.9-Win32-vs16-x64/php.exe",
            "bin/php/php-8.10.1-Win32/php.exe",
            "bin/php/notes/readme.txt",
            "bin/nodejs/node-v18.0.0/node.exe",
            "bin/nodejs/node-v20.11.1/node.exe",
            "bin/mysql/mysql-8.0.30-winx64/bin/mysqld.exe",
            "bin/mysql/mysql-8.0.30-winx64/bin/mysqldump.exe",
            "bin/mysql/mysql-8.0.30-winx64/bin/mysql.exe",
        ]);
        let b = base.path();
        let www_d = b.join("d-www");
        let www_e = b.join("e-sites");
        fs::create_dir_all(&www_d).unwrap();
        fs::create_dir_all(&www_e).unwrap();
        fs::create_dir_all(b.join("www")).unwrap();
        let data = b.join("data");
        let live = data.join("mysql-8.0");
        for d in ["mysql", "shop", "blog@002dv2"] {
            fs::create_dir_all(live.join(d)).unwrap();
        }
        fs::write(
            b.join("usr/laragon.ini").tap_mkdir(),
            format!(
                "[laragon]\r\nDataDir={}\r\nDocumentRootList={}||{}||{}||{}\r\n",
                s(&data),
                s(&www_d),
                s(&b.join("missing")),
                s(&www_e),
                s(&www_d)
            ),
        )
        .unwrap();

        let info = detect_laragon(Some(&s(b)));
        assert!(info.found);
        assert_eq!(info.projects_roots, [s(&www_d), s(&www_e), s(&b.join("www"))]);
        assert_eq!(info.php, ["8.10.1", "8.3.9", "8.1.10"]);
        assert_eq!(info.node.as_deref(), Some("node-v20.11.1"));
        let db = &info.db;
        assert_eq!(db.version.as_deref(), Some("8.0.30"));
        assert_eq!(db.family, DbEngineFamily::Mysql);
        assert_eq!(db.data_dir.as_deref(), Some(s(&live).as_str()));
        let bin = j(b, "bin/mysql/mysql-8.0.30-winx64/bin");
        assert_eq!(db.bin_dir.as_deref(), Some(s(&bin).as_str()));
        assert_eq!(db.mysqld.as_deref(), Some(s(&bin.join("mysqld.exe")).as_str()));
        assert_eq!(db.mysqldump.as_deref(), Some(s(&bin.join("mysqldump.exe")).as_str()));
        assert_eq!(db.client.as_deref(), Some(s(&bin.join("mysql.exe")).as_str()));
        assert_eq!(sorted(db.databases.clone()), ["blog-v2", "shop"]);
    }

    trait TapMkdir {
        fn tap_mkdir(self) -> Self;
    }
    impl TapMkdir for PathBuf {
        fn tap_mkdir(self) -> Self {
            fs::create_dir_all(self.parent().unwrap()).unwrap();
            self
        }
    }

    #[test]
    fn my_ini_datadir_wins_and_family_is_fingerprinted() {
        let base = laragon(&["bin/mysql/10.11.6/bin/mysqld.exe", "bin/mysql/10.11.6/bin/mariadb.exe"]);
        let b = base.path();
        let elsewhere = b.join("elsewhere").join("db");
        fs::create_dir_all(elsewhere.join("crm")).unwrap();
        fs::write(elsewhere.join("aria_log_control"), "").unwrap();
        // Forward slashes, as Laragon writes them.
        let declared = s(&elsewhere).replace('\\', "/");
        fs::write(b.join("bin/mysql/10.11.6/my.ini"), format!("[mysqld]\ndatadir=\"{declared}\"\nport=3306\n")).unwrap();
        let db = detect_laragon(Some(&s(b))).db;
        assert_eq!(db.data_dir.as_deref(), Some(s(&elsewhere).as_str()));
        assert_eq!(db.family, DbEngineFamily::Mariadb);
        assert_eq!(db.client.as_deref(), Some(s(&j(b, "bin/mysql/10.11.6/bin/mariadb.exe")).as_str()));
        assert_eq!(db.mysqldump, None);
        assert_eq!(db.databases, ["crm"]);
    }

    #[test]
    fn mysql8_fingerprint_and_ver_root_data_fallback() {
        let base = laragon(&[]);
        let b = base.path();
        let ver_root = j(b, "bin/mysql/server-8.4.0");
        let data = ver_root.join("data");
        fs::create_dir_all(data.join("app")).unwrap();
        fs::write(data.join("mysql.ibd"), "").unwrap();
        let db = detect_laragon(Some(&s(b))).db;
        assert_eq!(db.family, DbEngineFamily::Mysql);
        assert_eq!(db.data_dir.as_deref(), Some(s(&data).as_str()));
        // No bin folder: binDir falls back to the version root, tools stay unset.
        assert_eq!(db.bin_dir.as_deref(), Some(s(&ver_root).as_str()));
        assert_eq!(db.mysqld, None);
        assert!(source_has_database_server(&db));
    }

    #[test]
    fn newest_version_with_data_wins_over_an_older_one() {
        let base = laragon(&["bin/mysql/mysql-9.4.0/bin/mysqld.exe", "bin/mysql/mysql-8.0.30/bin/mysqld.exe"]);
        let b = base.path();
        fs::create_dir_all(b.join("bin/mysql/mysql-8.0.30/data/old")).unwrap();
        // 9.4 has no data folder; 8.0 is the active one.
        let db = detect_laragon(Some(&s(b))).db;
        assert_eq!(db.version.as_deref(), Some("8.0.30"));
        assert_eq!(db.databases, ["old"]);
    }

    #[test]
    fn laragon_exe_alone_counts_as_found() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("laragon.exe"), "").unwrap();
        let info = detect_laragon(Some(&s(t.path())));
        assert!(info.found);
        assert!(info.php.is_empty());
        assert_eq!(info.node, None);
    }

    #[test]
    fn serialises_with_the_ts_field_names() {
        let info = LaragonInfo {
            root: "C:\\laragon".into(),
            found: true,
            projects_roots: vec!["D:\\www".into()],
            php: vec!["8.3.9".into()],
            node: None,
            db: LaragonDbInfo { family: DbEngineFamily::Mariadb, ..LaragonDbInfo::default() },
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["projectsRoots"][0], "D:\\www");
        assert_eq!(v["node"], serde_json::Value::Null);
        assert_eq!(v["db"]["family"], "mariadb");
        for k in ["version", "dataDir", "binDir", "mysqld", "mysqldump", "client", "databases"] {
            assert!(v["db"].get(k).is_some(), "{k}");
        }
        let copy = serde_json::to_value(DbCopyResult { copied: true, databases: vec![], reason: None }).unwrap();
        assert!(copy.get("reason").is_none());
    }

    #[test]
    fn copy_skips_with_a_reason() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        let dst = t.path().join("dst");
        let mut log = Vec::new();
        let mut p = |m: &str| log.push(m.to_string());
        let r = copy_laragon_mysql_data(&s(&src), &s(&dst), DbEngineFamily::Mariadb, DbEngineFamily::Mariadb, &mut p).unwrap();
        assert_eq!(r.reason.as_deref(), Some("no Laragon database folder found"));
        fs::create_dir_all(src.join("mysql")).unwrap();
        let r = copy_laragon_mysql_data(&s(&src), &s(&dst), DbEngineFamily::Mariadb, DbEngineFamily::Mariadb, &mut p).unwrap();
        assert_eq!(r.reason.as_deref(), Some("no user databases in Laragon"));
        fs::create_dir_all(src.join("shop")).unwrap();
        let r = copy_laragon_mysql_data(&s(&src), &s(&dst), DbEngineFamily::Mysql, DbEngineFamily::Mariadb, &mut p).unwrap();
        assert_eq!(r.reason.as_deref(), Some("engine mismatch (Laragon mysql → EnvKit mariadb); use logical import"));
        assert_eq!(r.databases, ["shop"]);
        let r = copy_laragon_mysql_data(&s(&src), &s(&dst), DbEngineFamily::Unknown, DbEngineFamily::Mysql, &mut p).unwrap();
        assert_eq!(r.reason.as_deref(), Some("engine mismatch (Laragon unknown → EnvKit mysql); use logical import"));
        fs::create_dir_all(dst.join("a")).unwrap();
        fs::create_dir_all(dst.join("b")).unwrap();
        let r = copy_laragon_mysql_data(&s(&src), &s(&dst), DbEngineFamily::Mariadb, DbEngineFamily::Mariadb, &mut p).unwrap();
        assert_eq!(r.reason.as_deref(), Some("EnvKit already has 2 database(s); left untouched to avoid overwriting"));
        assert!(!r.copied);
        assert!(log.is_empty());
    }

    #[test]
    fn copy_moves_the_whole_datadir_except_runtime_files() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        let dst = t.path().join("dst");
        fs::create_dir_all(src.join("shop")).unwrap();
        fs::create_dir_all(src.join("mysql")).unwrap();
        fs::write(src.join("shop/t.ibd"), "rows").unwrap();
        fs::write(src.join("ibdata1"), "sys").unwrap();
        for f in ["host.pid", "host.ERR", "mysql.sock"] {
            fs::write(src.join(f), "x").unwrap();
        }
        fs::create_dir_all(dst.join("mysql")).unwrap();
        fs::write(dst.join("ibdata1"), "old").unwrap();
        let mut log = Vec::new();
        let r = copy_laragon_mysql_data(&s(&src), &s(&dst), DbEngineFamily::Unknown, DbEngineFamily::Mariadb, &mut |m| {
            log.push(m.to_string())
        })
        .unwrap();
        assert!(r.copied);
        assert_eq!(r.databases, ["shop"]);
        assert_eq!(r.reason, None);
        assert_eq!(fs::read_to_string(dst.join("shop/t.ibd")).unwrap(), "rows");
        assert_eq!(fs::read_to_string(dst.join("ibdata1")).unwrap(), "sys");
        for f in ["host.pid", "host.ERR", "mysql.sock"] {
            assert!(!dst.join(f).exists(), "{f}");
        }
        assert_eq!(log, ["Copying 1 database(s) from Laragon…", "Copied 1 database(s)."]);
    }

    #[test]
    fn resolve_path_folds_dots() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("a").join("..").join("b").join(".");
        assert_eq!(resolve_path(&p), t.path().join("b"));
        assert!(resolve_path(Path::new("rel")).is_absolute());
    }
}
