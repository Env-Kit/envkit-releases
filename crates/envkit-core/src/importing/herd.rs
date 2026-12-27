//! Laravel Herd detection (Valet-compatible config on Windows + macOS), following the
//! Electron app's `src/engine/herd.ts`.
//!
//! Herd parks every immediate subdirectory of each `paths[]` entry as a site (including
//! linked sites as symlinks/junctions). Per-site PHP isolation is a Valet convention:
//! `# ISOLATED_PHP_VERSION=php83` in the site's nginx conf.
//!
//! Databases (Herd Pro / DBngin) are out of scope — the migrate result only notes that
//! they were not imported.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::importing::laragon::{natural_cmp, resolve_path};

/// HerdSite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HerdSite {
    pub name: String,
    pub root: String,
    /// Major.minor when the site's Valet nginx conf pins an isolated PHP.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isolated_php: Option<String>,
}

/// HerdInfo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HerdInfo {
    pub config_dir: String,
    pub tld: String,
    pub paths: Vec<String>,
    pub sites: Vec<HerdSite>,
    /// Major.minor PHP builds Herd ships under its bin/ folder.
    pub php_versions: Vec<String>,
}

/// Node's `process.platform` values the detection tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HerdPlatform {
    /// `darwin`
    Darwin,
    /// `win32`
    Win32,
    /// Anything else (Linux): gets the Windows config candidates and the mac binary check,
    /// exactly as the TS branches.
    Other,
}

impl HerdPlatform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            HerdPlatform::Darwin
        } else if cfg!(windows) {
            HerdPlatform::Win32
        } else {
            HerdPlatform::Other
        }
    }
}

/// DetectHerdOptions.
#[derive(Debug, Clone, Default)]
pub struct DetectHerdOptions {
    /// Fake home (USERPROFILE / ~) so tests never touch the real machine.
    pub home: Option<PathBuf>,
    pub platform: Option<HerdPlatform>,
}

/// ValetConfig.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValetConfig {
    pub tld: String,
    pub paths: Vec<String>,
}

#[allow(clippy::unwrap_used)] // constant patterns
fn php_dir_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^php(\d)(?:\.?(\d+))?").unwrap())
}

#[allow(clippy::unwrap_used)] // constant patterns
fn isolated_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?im)^\s*#\s*ISOLATED_PHP_VERSION\s*=\s*(\S+)").unwrap())
}

#[allow(clippy::unwrap_used)] // constant patterns
fn arch_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)-(arm64|x64|x86)$").unwrap())
}

/// Parse Valet/Herd config.json — tolerant of missing/invalid fields.
pub fn parse_valet_config(json: &str) -> ValetConfig {
    let Ok(raw) = serde_json::from_str::<Value>(json) else {
        return ValetConfig { tld: "test".into(), paths: Vec::new() };
    };
    let tld = raw
        .get("tld")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("test")
        .to_string();
    let paths = raw
        .get("paths")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter(|p| !p.trim().is_empty()).map(str::to_string).collect())
        .unwrap_or_default();
    ValetConfig { tld, paths }
}

/// Map a Herd PHP folder/binary name to major.minor.
/// `php83` / `php83-arm64` / `php8.3` → `8.3`.
pub fn herd_php_version_from_dir_name(name: &str) -> Option<String> {
    let base = arch_suffix_re().replace(name, "");
    let m = php_dir_re().captures(&base)?;
    let major = m.get(1)?.as_str();
    let minor = m.get(2)?.as_str();
    Some(format!("{major}.{minor}"))
}

/// Read `# ISOLATED_PHP_VERSION=php83` from a Valet nginx conf body.
pub fn parse_isolated_php(nginx_conf: &str) -> Option<String> {
    let m = isolated_re().captures(nginx_conf)?;
    herd_php_version_from_dir_name(&m[1])
}

fn resolve_home(opts: &DetectHerdOptions) -> PathBuf {
    opts.home
        .clone()
        .filter(|h| !h.to_string_lossy().trim().is_empty())
        .unwrap_or_else(crate::base::paths::home_dir)
}

fn resolve_platform(opts: &DetectHerdOptions) -> HerdPlatform {
    opts.platform.unwrap_or_else(HerdPlatform::current)
}

/// Herd's config/valet directory for the given home + platform, if present.
pub fn herd_config_dir(opts: &DetectHerdOptions) -> Option<PathBuf> {
    let home = resolve_home(opts);
    let candidates = if resolve_platform(opts) == HerdPlatform::Darwin {
        vec![home.join("Library").join("Application Support").join("Herd").join("config").join("valet")]
    } else {
        vec![
            home.join(".config").join("herd").join("config").join("valet"),
            // Older / alternate Windows layouts — only used when present.
            home.join("AppData").join("Roaming").join("Herd").join("config").join("valet"),
        ]
    };
    candidates.into_iter().find(|dir| dir.join("config.json").exists())
}

fn herd_bin_dir(config_dir: &Path) -> PathBuf {
    // config/valet → ../../bin (Node's path.join folds the `..`).
    match config_dir.parent().and_then(Path::parent) {
        Some(herd) => herd.join("bin"),
        None => config_dir.join("..").join("..").join("bin"),
    }
}

fn list_herd_php_versions(bin_dir: &Path, platform: HerdPlatform) -> Vec<String> {
    let Ok(rd) = fs::read_dir(bin_dir) else { return Vec::new() };
    let mut versions: Vec<String> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(ver) = herd_php_version_from_dir_name(&name) else { continue };
        let full = bin_dir.join(&name);
        let Ok(ft) = entry.file_type() else { continue };
        if platform == HerdPlatform::Win32 {
            // Windows: php83/php.exe inside a version directory.
            if !ft.is_dir() || !full.join("php.exe").exists() {
                continue;
            }
        } else {
            // macOS: php83-arm64 is the executable itself (file, not a dir).
            let is_file = ft.is_file() || fs::metadata(&full).map(|m| m.is_file()).unwrap_or(false);
            if !is_file {
                continue;
            }
        }
        if !versions.contains(&ver) {
            versions.push(ver);
        }
    }
    versions.sort_by(|a, b| natural_cmp(b, a));
    versions
}

/// A directory, or a symlink/junction to one.
fn is_dir_or_link_to_dir(full: &Path, entry: &fs::DirEntry) -> bool {
    if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
        return true;
    }
    fs::metadata(full).map(|m| m.is_dir()).unwrap_or(false)
}

fn read_isolated_for_site(config_dir: &Path, site_name: &str, tld: &str) -> Option<String> {
    let body = fs::read(config_dir.join("Nginx").join(format!("{site_name}.{tld}"))).ok()?;
    parse_isolated_php(&String::from_utf8_lossy(&body))
}

/// Detect a Laravel Herd install. `None` when no Valet config.json is found.
/// Pass `home` (and optionally `platform`) so unit tests can use temp fixtures.
pub fn detect_herd(opts: &DetectHerdOptions) -> Option<HerdInfo> {
    let platform = resolve_platform(opts);
    let config_dir = herd_config_dir(opts)?;
    let body = fs::read(config_dir.join("config.json")).ok()?;
    let ValetConfig { tld, paths: raw_paths } = parse_valet_config(&String::from_utf8_lossy(&body));
    let paths: Vec<String> = raw_paths.into_iter().filter(|p| Path::new(p).is_dir()).collect();

    let mut sites = Vec::new();
    let mut seen_roots: HashSet<String> = HashSet::new();
    for parked in &paths {
        let Ok(rd) = fs::read_dir(parked) else { continue };
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let root = Path::new(parked).join(&name);
            if !is_dir_or_link_to_dir(&root, &entry) {
                continue;
            }
            let key = resolve_path(&root).to_string_lossy().to_lowercase();
            if !seen_roots.insert(key) {
                continue;
            }
            let isolated_php = read_isolated_for_site(&config_dir, &name, &tld);
            sites.push(HerdSite { name, root: root.to_string_lossy().into_owned(), isolated_php });
        }
    }

    let php_versions = list_herd_php_versions(&herd_bin_dir(&config_dir), platform);
    Some(HerdInfo { config_dir: config_dir.to_string_lossy().into_owned(), tld, paths, sites, php_versions })
}

/// Closest installed EnvKit PHP matching a major.minor (newest first list).
/// `8.3` matches `8.3.30` or exact `8.3`.
pub fn match_installed_php(want_mm: &str, installed: &[String]) -> Option<String> {
    let want = want_mm.trim();
    if want.is_empty() {
        return None;
    }
    let prefix = format!("{want}.");
    installed.iter().find(|v| v.as_str() == want || v.starts_with(&prefix)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    fn opts(home: &Path, platform: HerdPlatform) -> DetectHerdOptions {
        DetectHerdOptions { home: Some(home.to_path_buf()), platform: Some(platform) }
    }

    #[test]
    fn parses_valet_config() {
        let c = parse_valet_config(r#"{"tld":"test","paths":["C:\\Users\\x\\Herd","D:\\Sites"]}"#);
        assert_eq!(c, ValetConfig { tld: "test".into(), paths: vec!["C:\\Users\\x\\Herd".into(), "D:\\Sites".into()] });
        let c = parse_valet_config(r#"{ "paths": ["ok", 1, null, "  "] }"#);
        assert_eq!(c, ValetConfig { tld: "test".into(), paths: vec!["ok".into()] });
        assert_eq!(parse_valet_config("not-json"), ValetConfig { tld: "test".into(), paths: vec![] });
        assert_eq!(parse_valet_config(r#"{"tld":"  local "}"#).tld, "local");
        assert_eq!(parse_valet_config(r#"{"tld":"  "}"#).tld, "test");
        assert_eq!(parse_valet_config("[1]"), ValetConfig { tld: "test".into(), paths: vec![] });
    }

    #[test]
    fn maps_php_dir_names() {
        assert_eq!(herd_php_version_from_dir_name("php83").as_deref(), Some("8.3"));
        assert_eq!(herd_php_version_from_dir_name("php84-arm64").as_deref(), Some("8.4"));
        assert_eq!(herd_php_version_from_dir_name("PHP82-x64").as_deref(), Some("8.2"));
        assert_eq!(herd_php_version_from_dir_name("php8.3").as_deref(), Some("8.3"));
        assert_eq!(herd_php_version_from_dir_name("php810").as_deref(), Some("8.10"));
        assert_eq!(herd_php_version_from_dir_name("nginx"), None);
        assert_eq!(herd_php_version_from_dir_name("php"), None);
        assert_eq!(herd_php_version_from_dir_name("php8"), None);
    }

    #[test]
    fn parses_isolated_php() {
        let conf = "\nserver {\n  # ISOLATED_PHP_VERSION=php83\n  listen 80;\n}\n";
        assert_eq!(parse_isolated_php(conf).as_deref(), Some("8.3"));
        assert_eq!(parse_isolated_php("#isolated_php_version = php8.2\r\n").as_deref(), Some("8.2"));
        assert_eq!(parse_isolated_php("server { listen 80; }"), None);
        assert_eq!(parse_isolated_php("# ISOLATED_PHP_VERSION=nginx"), None);
    }

    #[test]
    fn windows_layout_without_config_is_none() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(detect_herd(&opts(home.path(), HerdPlatform::Win32)), None);
        assert_eq!(detect_herd(&opts(home.path(), HerdPlatform::Darwin)), None);
    }

    #[test]
    fn windows_layout_detects_parked_linked_and_isolated_sites() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        let herd_root = home.join("Herd");
        let linked_target = home.join("elsewhere").join("linked-app");
        fs::create_dir_all(herd_root.join("blog")).unwrap();
        fs::create_dir_all(herd_root.join("shop")).unwrap();
        fs::create_dir_all(herd_root.join(".hidden")).unwrap();
        fs::write(herd_root.join("notes.txt"), "").unwrap();
        fs::create_dir_all(&linked_target).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&linked_target, herd_root.join("linked-app")).unwrap();
        // A junction, as Herd links make (symlink_dir would need Developer Mode).
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(herd_root.join("linked-app"))
            .arg(&linked_target)
            .status()
            .unwrap()
            .success());

        let config_dir = home.join(".config").join("herd").join("config").join("valet");
        fs::create_dir_all(config_dir.join("Nginx")).unwrap();
        let cfg = serde_json::json!({ "tld": "test", "paths": [s(&herd_root), s(&home.join("gone"))] });
        fs::write(config_dir.join("config.json"), cfg.to_string()).unwrap();
        fs::write(config_dir.join("Nginx").join("shop.test"), "# ISOLATED_PHP_VERSION=php83\nserver {}\n").unwrap();

        let bin = home.join(".config").join("herd").join("bin");
        for v in ["php83", "php84"] {
            fs::create_dir_all(bin.join(v)).unwrap();
            fs::write(bin.join(v).join("php.exe"), "").unwrap();
        }
        // A php dir without php.exe, and a php file, don't count on Windows.
        fs::create_dir_all(bin.join("php82")).unwrap();
        fs::write(bin.join("php81"), "").unwrap();

        let info = detect_herd(&opts(home, HerdPlatform::Win32)).unwrap();
        assert_eq!(info.config_dir, s(&config_dir));
        assert_eq!(info.tld, "test");
        assert_eq!(info.paths, [s(&herd_root)]);
        assert_eq!(info.php_versions, ["8.4", "8.3"]);
        assert_eq!(info.sites.len(), 3);
        let by = |n: &str| info.sites.iter().find(|x| x.name == n).unwrap().clone();
        assert_eq!(by("blog").root, s(&herd_root.join("blog")));
        assert_eq!(by("blog").isolated_php, None);
        assert_eq!(by("shop").isolated_php.as_deref(), Some("8.3"));
        assert_eq!(by("linked-app").root, s(&herd_root.join("linked-app")));
    }

    #[test]
    fn appdata_roaming_layout_is_a_fallback() {
        let t = tempfile::tempdir().unwrap();
        let config_dir = t.path().join("AppData").join("Roaming").join("Herd").join("config").join("valet");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(config_dir.join("config.json"), "{}").unwrap();
        let info = detect_herd(&opts(t.path(), HerdPlatform::Win32)).unwrap();
        assert_eq!(info.config_dir, s(&config_dir));
        assert!(info.sites.is_empty());
        assert!(info.php_versions.is_empty());
    }

    #[test]
    fn same_root_parked_twice_is_one_site() {
        let t = tempfile::tempdir().unwrap();
        let parked = t.path().join("Herd");
        fs::create_dir_all(parked.join("api")).unwrap();
        let config_dir = t.path().join(".config/herd/config/valet");
        fs::create_dir_all(&config_dir).unwrap();
        let dotted = s(&parked.join(".").join(""));
        let cfg = serde_json::json!({ "paths": [s(&parked), dotted] });
        fs::write(config_dir.join("config.json"), cfg.to_string()).unwrap();
        let info = detect_herd(&opts(t.path(), HerdPlatform::Other)).unwrap();
        assert_eq!(info.paths.len(), 2);
        assert_eq!(info.sites.len(), 1);
    }

    #[test]
    fn macos_layout_detects_arm64_binaries() {
        let t = tempfile::tempdir().unwrap();
        let home = t.path();
        let parked = home.join("Herd");
        fs::create_dir_all(parked.join("api")).unwrap();
        let herd = home.join("Library").join("Application Support").join("Herd");
        let config_dir = herd.join("config").join("valet");
        fs::create_dir_all(config_dir.join("Nginx")).unwrap();
        fs::write(config_dir.join("config.json"), serde_json::json!({ "tld": "test", "paths": [s(&parked)] }).to_string())
            .unwrap();
        fs::write(config_dir.join("Nginx").join("api.test"), "# ISOLATED_PHP_VERSION=php84\n").unwrap();
        let bin = herd.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("php83-arm64"), "").unwrap();
        fs::write(bin.join("php84-arm64"), "").unwrap();
        fs::write(bin.join("php84"), "").unwrap(); // same version twice: listed once
        fs::create_dir_all(bin.join("php82")).unwrap(); // a dir doesn't count on a Mac

        let info = detect_herd(&opts(home, HerdPlatform::Darwin)).unwrap();
        assert_eq!(info.config_dir, s(&config_dir));
        assert_eq!(info.php_versions, ["8.4", "8.3"]);
        assert_eq!(
            info.sites,
            [HerdSite { name: "api".into(), root: s(&parked.join("api")), isolated_php: Some("8.4".into()) }]
        );
        // The Windows layout is not looked at on a Mac and vice versa.
        assert_eq!(detect_herd(&opts(home, HerdPlatform::Win32)), None);
    }

    #[test]
    fn serialises_with_the_ts_field_names() {
        let info = HerdInfo {
            config_dir: "c".into(),
            tld: "test".into(),
            paths: vec![],
            sites: vec![
                HerdSite { name: "a".into(), root: "r".into(), isolated_php: Some("8.3".into()) },
                HerdSite { name: "b".into(), root: "r2".into(), isolated_php: None },
            ],
            php_versions: vec!["8.3".into()],
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["configDir"], "c");
        assert_eq!(v["phpVersions"][0], "8.3");
        assert_eq!(v["sites"][0]["isolatedPhp"], "8.3");
        assert!(v["sites"][1].get("isolatedPhp").is_none());
    }

    #[test]
    fn matches_installed_php() {
        let installed: Vec<String> = ["8.4.1", "8.3.30", "8.3.21", "8.2.0"].iter().map(|v| v.to_string()).collect();
        assert_eq!(match_installed_php("8.3", &installed).as_deref(), Some("8.3.30"));
        assert_eq!(match_installed_php(" 8.4 ", &installed).as_deref(), Some("8.4.1"));
        assert_eq!(match_installed_php("8.5", &installed[..2]), None);
        assert_eq!(match_installed_php("", &installed), None);
        assert_eq!(match_installed_php("8.3", &["8.3".to_string()]).as_deref(), Some("8.3"));
        // 8.3 is not a prefix of 8.30.
        assert_eq!(match_installed_php("8.3", &["8.30.1".to_string()]), None);
    }
}
