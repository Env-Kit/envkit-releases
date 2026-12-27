//! PHP extensions installed beside a PHP version (Electron's src/engine/pecl-installer.ts and
//! the PECL half of orchestrator's getPhpPeclInstallable / installPhpPeclExtension).
//!
//! PECL ships Windows DLLs only, so a PECL install is refused elsewhere with the Electron app's
//! message (macOS PHP has its add-ons in `ext/`; Linux runs the distribution's PHP). On Windows
//! the zip is found by walking php.net's release listings newest first and matching the PHP
//! build (major.minor, thread safety, Visual C++ toolset, x64). The extension DLL goes into
//! `ext\`, the libraries it links against next to `php.exe` (Windows resolves a DLL's imports
//! from the EXE's folder, never from `ext\`), recorded in `ext\.pecl-runtime.json` so a
//! reinstall removes them first. Then the extension is turned on through the managed php.ini
//! block (`set_php_extension`: checked with `php -m`, left off with the reason when it can't
//! load). ionCube and SourceGuardian are loaders, not PECL packages: see `ioncube.rs`.
//!
//! The catalog (`pecl.toml`: the package table, the listing bases and the mirrored loader
//! archives with their sha256) is compiled in and a test parses it.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{apply_files, Engine};
use crate::services::installer::{Artifact, Fetch, Format};

/// The message for a PECL install anywhere but Windows.
/// Linux (no Electron build there): PHP comes from the distribution, and so do its extensions.
pub const PECL_LINUX: &str = "PECL downloads are Windows-only. Here PHP comes from the system's packages: install the extension with the package manager (for example php8.3-redis), then restart PHP.";
pub const PECL_WINDOWS_ONLY: &str = "PECL downloads are Windows-only. On macOS the core extensions are compiled into PHP and the add-ons (Xdebug, APCu, …) ship in its ext/ folder — enable them from Services → PHP → Extensions; any other one has to be compiled into EnvKit's PHP: ask for it at https://github.com/Env-Kit/envkit-releases/issues.";

/// One PECL package EnvKit offers (Electron's PECL_PACKAGES).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Package {
    pub pecl: String,
    pub label: String,
    /// The php.ini / file name (`php_<ini>.dll`), e.g. `oci8_19` for oci8.
    pub ini: String,
    #[serde(default)]
    pub zend: bool,
    /// A key into `[notes]` in the file; the note's text once loaded.
    #[serde(default)]
    pub requires: Option<String>,
}

/// A mirrored loader archive (ionCube, SourceGuardian).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Loader {
    pub kind: String,
    pub name: String,
    pub os: String,
    pub arch: String,
    #[serde(default)]
    pub thread_safe: bool,
    #[serde(default)]
    pub toolset: String,
    #[serde(default)]
    pub version: String,
    pub sha256: String,
    #[serde(default)]
    pub mirror: String,
    #[serde(default)]
    pub urls: Vec<String>,
}

impl Loader {
    /// The archive as an installer artifact: mirror first, every candidate checked against
    /// the sha256.
    pub fn artifact(&self) -> Artifact {
        Artifact {
            id: self.kind.clone(),
            version: if self.version.is_empty() { self.name.clone() } else { self.version.clone() },
            os: self.os.clone(),
            arch: self.arch.clone(),
            format: Format::Zip,
            sha256: self.sha256.clone(),
            mirror: self.mirror.clone(),
            urls: self.urls.clone(),
        }
    }
}

/// A PECL build EnvKit compiled and hosts itself (`[[build]]` in pecl.toml), for a PHP minor
/// php.net has no Windows builds for yet (PHP 8.6 at its release: only mongodb). Checked
/// before the php.net listings; the zip has php.net's layout and must match `sha256`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct HostedBuild {
    pub pecl: String,
    /// The PHP major.minor it is built for.
    pub php: String,
    #[serde(default)]
    pub thread_safe: bool,
    /// The Visual C++ toolset (`vs18`), as the PHP build reports it.
    pub toolset: String,
    pub version: String,
    /// The zip's file name: `php_<pecl>-<version>-<php>-<nts|ts>-<toolset>-x64.zip`.
    pub name: String,
    pub sha256: String,
    pub mirror: String,
    #[serde(default)]
    pub urls: Vec<String>,
}

impl HostedBuild {
    /// The zip as an installer artifact: mirror first, every candidate checked against the sha256.
    pub fn artifact(&self) -> Artifact {
        Artifact {
            id: self.pecl.clone(),
            version: self.version.clone(),
            os: "windows".into(),
            arch: "x86_64".into(),
            format: Format::Zip,
            sha256: self.sha256.clone(),
            mirror: self.mirror.clone(),
            urls: self.urls.clone(),
        }
    }

    fn matches(&self, pecl: &str, build: &PhpBuild) -> bool {
        self.pecl == pecl && self.php == build.major_minor && self.thread_safe == build.thread_safe && self.toolset.eq_ignore_ascii_case(&build.vs)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PeclSection {
    #[serde(default)]
    bases: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct CatalogFile {
    #[serde(default)]
    pecl: PeclSection,
    #[serde(default)]
    notes: BTreeMap<String, String>,
    #[serde(default)]
    package: Vec<Package>,
    #[serde(default)]
    loader: Vec<Loader>,
    #[serde(default)]
    build: Vec<HostedBuild>,
    #[serde(default)]
    no_build: Vec<NoBuild>,
}

/// PECL packages with no Windows build for a PHP minor anywhere (`[[no_build]]` in pecl.toml).
#[derive(Debug, Clone, Default, Deserialize)]
struct NoBuild {
    php: String,
    #[serde(default)]
    pecl: Vec<String>,
}

/// Why `pecl` can't be installed into this PHP build when it is known that no Windows build
/// exists for its minor (`[[no_build]]`), or None. Said in the Extensions tab before Install
/// and returned at once by an install, instead of walking the php.net listings to fail.
pub fn no_build_message(pecl: &str, build: &PhpBuild) -> Option<String> {
    no_build_in(&builtin().no_build, pecl, build)
}

fn no_build_in(list: &[NoBuild], pecl: &str, build: &PhpBuild) -> Option<String> {
    list.iter().any(|n| n.php == build.major_minor && n.pecl.iter().any(|p| p.eq_ignore_ascii_case(pecl))).then(|| {
        format!("{pecl} is not available for PHP {} yet: there is no Windows build of it for that PHP version. Use it on a site that runs an older PHP (Site → PHP version).", build.major_minor)
    })
}

const BUILTIN: &str = include_str!("../../pecl.toml");

fn builtin() -> CatalogFile {
    match toml::from_str::<CatalogFile>(BUILTIN) {
        Ok(c) => c,
        Err(e) => {
            tracing::error!("built-in pecl.toml does not parse: {e}");
            CatalogFile::default()
        }
    }
}

/// The PECL packages, with each `requires` note spelled out.
pub fn packages() -> Vec<Package> {
    let c = builtin();
    c.package
        .into_iter()
        .map(|mut p| {
            p.requires = p.requires.and_then(|k| c.notes.get(&k).cloned());
            p
        })
        .collect()
}

/// The php.net release listings, tried in order.
pub fn bases() -> Vec<String> {
    builtin().pecl.bases
}

/// The loader archives. `ENVKIT_TEST_LOADER_CATALOG` names a TOML file whose `[[loader]]`
/// entries replace the built-in ones while it exists (end-to-end tests: a wrong checksum, a
/// download that fails). Unset in the app.
pub fn loaders() -> Vec<Loader> {
    if let Some(path) = std::env::var_os("ENVKIT_TEST_LOADER_CATALOG").filter(|v| !v.is_empty()).map(PathBuf::from) {
        if let Ok(text) = std::fs::read_to_string(&path) {
            match toml::from_str::<CatalogFile>(&text) {
                Ok(c) => return c.loader,
                Err(e) => tracing::warn!("{}: {e}", path.display()),
            }
        }
    }
    builtin().loader
}

/// EnvKit's own PECL builds. `ENVKIT_TEST_PECL_BUILDS` names a TOML file whose `[[build]]`
/// entries replace the built-in ones while it exists (end-to-end tests serve the zips from a
/// local server). Unset in the app.
pub fn hosted_builds() -> Vec<HostedBuild> {
    if let Some(path) = std::env::var_os("ENVKIT_TEST_PECL_BUILDS").filter(|v| !v.is_empty()).map(PathBuf::from) {
        if let Ok(text) = std::fs::read_to_string(&path) {
            match toml::from_str::<CatalogFile>(&text) {
                Ok(c) => return c.build,
                Err(e) => tracing::warn!("{}: {e}", path.display()),
            }
        }
    }
    builtin().build
}

/// EnvKit's build of `pecl` for this PHP build, if there is one.
pub fn hosted_build(builds: &[HostedBuild], pecl: &str, build: &PhpBuild) -> Option<HostedBuild> {
    builds.iter().find(|b| b.matches(pecl, build)).cloned()
}

/// The loader archive of `kind` for this machine (`name` when the kind has several).
pub fn loader(kind: &str, name: Option<&str>) -> Option<Loader> {
    loaders().into_iter().find(|l| l.kind == kind && l.os == std::env::consts::OS && l.arch == std::env::consts::ARCH && name.is_none_or(|n| l.name == n))
}

// ── the PHP build ────────────────────────────────────────────────────────────────────────

/// What a PECL DLL or a loader has to match (Electron's PhpBuildInfo).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhpBuild {
    pub version: String,
    pub major_minor: String,
    pub zend_module_api: String,
    pub thread_safe: bool,
    /// The Visual C++ toolset the Windows build was made with (`vs18`, `vs17`, `vs16`, `vc15`).
    pub vs: String,
}

impl PhpBuild {
    pub fn variant_key(&self) -> String {
        format!("{}-{}-x64", if self.thread_safe { "ts" } else { "nts" }, self.vs)
    }

    pub fn json(&self) -> Value {
        json!({
            "version": self.version, "majorMinor": self.major_minor, "zendModuleApi": self.zend_module_api,
            "threadSafe": self.thread_safe, "arch": "x64", "vs": self.vs, "variantKey": self.variant_key(),
        })
    }
}

pub fn major_minor(version: &str) -> String {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() >= 2 {
        format!("{}.{}", parts[0], parts[1])
    } else {
        version.to_string()
    }
}

/// The toolsets php.net builds Windows PHP with, newest first (a `phpinfo()` names one: `VS18`).
pub const WINDOWS_TOOLSETS: [&str; 4] = ["vs18", "vs17", "vs16", "vc15"];

/// The toolset php.net uses for a minor, for when `php -i` doesn't say: 8.6+ is VS18 (Visual
/// C++ 2026), 8.4-8.5 VS17, 8.0-8.3 VS16, 7.x VC15.
pub fn default_toolset(major_minor: &str) -> &'static str {
    let mut it = major_minor.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    match (it.next().unwrap_or(0), it.next().unwrap_or(0)) {
        (m, _) if m < 8 => "vc15",
        (8, n) if n <= 3 => "vs16",
        (8, n) if n <= 5 => "vs17",
        _ => "vs18",
    }
}

/// Zend module API by minor, for when `php -i` doesn't say (Electron's ZEND_API_BY_MINOR).
fn zend_api_for(minor: &str) -> &'static str {
    match minor {
        "8.3" => "20230831",
        "8.4" => "20240924",
        "8.5" => "20250925",
        "8.6" => "20261112",
        _ => "",
    }
}

/// Reads the build from `php -n` output: `<version>|<ts|nts>` from `-r` and the `-i` text.
pub fn parse_build(probe: &str, info: &str) -> Option<PhpBuild> {
    let mut parts = probe.trim().split('|');
    let version = parts.next()?.trim().to_string();
    if !version.chars().next().is_some_and(|c| c.is_ascii_digit()) || !version.contains('.') {
        return None;
    }
    let thread_safe = parts.next().map(str::trim) == Some("ts");
    let mm = major_minor(&version);
    let api = info
        .lines()
        .find_map(|l| l.trim().strip_prefix("PHP Extension =>").map(|v| v.trim().to_string()))
        .filter(|v| v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty())
        .unwrap_or_else(|| zend_api_for(&mm).to_string());
    let lower = info.to_lowercase();
    let vs = WINDOWS_TOOLSETS.into_iter().find(|t| lower.contains(t)).unwrap_or_else(|| default_toolset(&mm)).to_string();
    Some(PhpBuild { version, major_minor: mm, zend_module_api: api, thread_safe, vs })
}

/// The build of the PHP CLI `php`. Electron's probe asked for ZEND_MODULE_API_NO, a constant
/// PHP doesn't define, so it always fell back to the `-v` banner; this reads the API from
/// `php -i` instead. `dir_version` (the install folder's name) stands in when PHP can't run.
pub fn detect_build(php: &Path, dir_version: Option<&str>) -> Result<PhpBuild, String> {
    let run = |args: &[&str]| {
        crate::base::process::std_command(php).args(args).env("PHP_INI_SCAN_DIR", "").output().map(|o| (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()))
    };
    let probe = run(&["-n", "-r", "echo PHP_VERSION,\"|\",(ZEND_THREAD_SAFE?\"ts\":\"nts\");"]);
    let info = run(&["-n", "-i"]).map(|(_, out, _)| out).unwrap_or_default();
    match probe {
        Ok((true, out, _)) => {
            if let Some(b) = parse_build(&out, &info) {
                return Ok(b);
            }
        }
        Ok((false, out, err)) if dir_version.is_none() => {
            let detail = format!("{err}\n{out}").trim().to_string();
            return Err(format!("Cannot detect PHP version from {}.{}", php.display(), if detail.is_empty() { String::new() } else { format!("\n{detail}") }));
        }
        Err(e) if dir_version.is_none() => return Err(format!("Cannot detect PHP version from {}: {e}", php.display())),
        _ => {}
    }
    let v = dir_version.filter(|v| v.split('.').count() >= 2 && v.split('.').all(|p| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty()));
    let v = v.ok_or_else(|| format!("Cannot detect PHP version from {}.", php.display()))?;
    let mm = major_minor(v);
    Ok(PhpBuild { version: v.to_string(), zend_module_api: zend_api_for(&mm).to_string(), vs: default_toolset(&mm).into(), major_minor: mm, thread_safe: false })
}

// ── matching zips on the listings ────────────────────────────────────────────────────────

/// `6.3.0RC1`, `2.0.0beta2`: a pre-release.
fn is_prerelease(v: &str) -> bool {
    let lower = v.to_lowercase();
    ["alpha", "beta", "rc", "a", "b"].iter().any(|tag| {
        lower.rfind(tag).is_some_and(|i| i > 0 && lower.as_bytes()[i - 1].is_ascii_digit() && lower[i + tag.len()..].chars().all(|c| c.is_ascii_digit()))
    })
}

fn version_numbers(v: &str) -> Vec<u64> {
    let start = v.find(|c: char| c.is_ascii_digit()).unwrap_or(v.len());
    v[start..].split(['.', '-']).map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect()
}

/// Newest first (Electron's comparePeclVersions as a sort key): higher numbers first, and the
/// stable release before its pre-release (6.3.0 before 6.3.0RC1).
pub fn compare_pecl_versions(a: &str, b: &str) -> Ordering {
    let (pa, pb) = (version_numbers(a), version_numbers(b));
    for i in 0..pa.len().max(pb.len()) {
        let (x, y) = (pa.get(i).copied().unwrap_or(0), pb.get(i).copied().unwrap_or(0));
        if x != y {
            return y.cmp(&x);
        }
    }
    is_prerelease(a).cmp(&is_prerelease(b))
}

/// A PECL version in a zip name: `6.3.0`, or a pre-release such as `6.3.0rc1` (Swoole's only
/// native Windows builds are 6.3.0RC1; refusing them was #131).
const PECL_ZIP_VERSION: &str = r"[\d.]+(?:(?:alpha|beta|a|b|rc)\d*)?";

/// The PHP major.minor a PECL zip is built for: `php_redis-6.3.0-8.5-nts-vs17-x64.zip` → 8.5.
pub fn php_version_from_pecl_zip(zip: &str, pecl: &str) -> Option<String> {
    let re = regex::Regex::new(&format!(r"(?i)^php_{}-{PECL_ZIP_VERSION}-(\d+\.\d+)-", regex::escape(pecl))).ok()?;
    re.captures(zip).map(|c| c[1].to_string())
}

/// Whether `zip` is the build for this PHP with toolset `vs`.
pub fn zip_matches_build(zip: &str, pecl: &str, build: &PhpBuild, vs: &str) -> bool {
    if php_version_from_pecl_zip(zip, pecl).as_deref() != Some(build.major_minor.as_str()) {
        return false;
    }
    let ts = if build.thread_safe { "ts" } else { "nts" };
    let pattern = format!(r"(?i)^php_{}-{PECL_ZIP_VERSION}-{}-{ts}-{}-x64\.zip$", regex::escape(pecl), regex::escape(&build.major_minor), regex::escape(vs));
    regex::Regex::new(&pattern).is_ok_and(|re| re.is_match(zip))
}

/// The PHP major.minor of a zip built for this thread safety on x64, for the error.
fn zip_php_for_variant(zip: &str, pecl: &str, thread_safe: bool) -> Option<String> {
    let php = php_version_from_pecl_zip(zip, pecl)?;
    let ts = if thread_safe { "ts" } else { "nts" };
    let re = regex::Regex::new(&format!(r"(?i)-{}-{ts}-v[sc]\d+-x64\.zip$", regex::escape(&php))).ok()?;
    re.is_match(zip).then_some(php)
}

/// Toolsets to try, the build's own first (Electron's peclVsFallbacks).
pub fn vs_fallbacks(primary: &str) -> Vec<String> {
    let mut out = vec![primary.to_string()];
    // vs18 last: only PHP 8.6+ is built with it, and its own toolset comes first anyway.
    for t in ["vs17", "vs16", "vc15", "vs18"] {
        if !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// "No build for PHP 8.6", and which PHP versions have one (Electron's noPeclBuildMessage).
pub fn no_pecl_build_message(pecl: &str, build: &PhpBuild, with_build: &[String], mirror_errors: &[String]) -> String {
    let variant = if build.thread_safe { "thread-safe" } else { "non-thread-safe" };
    let mut versions: Vec<String> = with_build.to_vec();
    // Electron sorts newest first and then reverses: oldest first.
    versions.sort_by(|a, b| compare_pecl_versions(a, b));
    versions.dedup();
    versions.reverse();
    let has = if versions.is_empty() {
        String::new()
    } else {
        format!(" Windows builds of {pecl} exist for PHP {} — switch this site or the default to one of those to use it.", versions.join(", "))
    };
    let mirrors = if mirror_errors.is_empty() { String::new() } else { format!(" Couldn’t reach: {}", mirror_errors.join("; ")) };
    format!("There is no Windows build of {pecl} for PHP {} ({variant}, x64) on downloads.php.net yet.{has}{mirrors}", build.version)
}

/// The links of an Apache/nginx directory listing (`../` and sort links left out).
pub fn parse_dir_links(html: &str) -> Vec<String> {
    let Ok(re) = regex::Regex::new(r#"(?i)href="([^"]+)""#) else { return vec![] };
    re.captures_iter(html).map(|c| c[1].to_string()).filter(|h| h != "../" && !h.starts_with('?')).collect()
}

fn fetch_text(fetch: &dyn Fetch, url: &str) -> Result<String, String> {
    let mut buf = Vec::new();
    fetch.fetch(url, &mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// The zip URL for `pecl` on this build (Electron's resolvePeclZipUrl). Both bases serve the
/// same tree; one full walk that found other PHP versions is enough.
pub fn resolve_pecl_zip_url(fetch: &dyn Fetch, bases: &[String], pecl: &str, build: &PhpBuild) -> Result<String, String> {
    resolve_pecl_zip_url_after(fetch, bases, pecl, build, &[])
}

/// [`resolve_pecl_zip_url`] without the releases of the zips in `tried`.
fn resolve_pecl_zip_url_after(fetch: &dyn Fetch, bases: &[String], pecl: &str, build: &PhpBuild, tried: &[String]) -> Result<String, String> {
    let vs_list = vs_fallbacks(&build.vs);
    let mut errors = vec![];
    let mut other_php: Vec<String> = vec![];
    for base in bases {
        let listing = match fetch_text(fetch, &format!("{base}/{pecl}/")) {
            Ok(t) => t,
            Err(e) => {
                errors.push(format!("{base}: {e}"));
                continue;
            }
        };
        let mut versions: Vec<String> = parse_dir_links(&listing).into_iter().map(|h| h.trim_end_matches('/').to_string()).filter(|v| v.starts_with(|c: char| c.is_ascii_digit())).collect();
        // Every stable release before any pre-release: a pre-release is taken only when no
        // stable one has this build (Swoole's 6.3.0RC1, #131). redis 6.4.0RC1's PHP 8.4 DLL
        // imports `smart_str_ferealloc`, which PHP 8.4.23's php8.dll doesn't export, so picking
        // it over 6.3.0 broke the install.
        versions.sort_by(|a, b| is_prerelease(a).cmp(&is_prerelease(b)).then_with(|| compare_pecl_versions(a, b)));
        for ver in versions.iter().filter(|v| !tried.iter().any(|u| u.contains(&format!("/{pecl}/{v}/")))) {
            let Ok(page) = fetch_text(fetch, &format!("{base}/{pecl}/{ver}/")) else { continue };
            let zips: Vec<String> = parse_dir_links(&page).into_iter().map(|h| h.rsplit('/').next().unwrap_or(&h).to_string()).filter(|h| h.to_lowercase().ends_with(".zip")).collect();
            for vs in &vs_list {
                if let Some(z) = zips.iter().find(|z| zip_matches_build(z, pecl, build, vs)) {
                    return Ok(format!("{base}/{pecl}/{ver}/{z}"));
                }
            }
            other_php.extend(zips.iter().filter_map(|z| zip_php_for_variant(z, pecl, build.thread_safe)));
        }
        if !other_php.is_empty() {
            break;
        }
    }
    Err(no_pecl_build_message(pecl, build, &other_php, &errors))
}

/// How many releases an install tries before it reports that the newest one doesn't load.
const MAX_RELEASES: usize = 3;

/// What one release did once it was put in place.
pub(crate) enum Attempt {
    Loaded,
    /// Placed, but this PHP doesn't load it: why.
    NotLoaded(String),
}

/// Why no release was installed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoRelease {
    /// Nothing to download, or the newest release couldn't be downloaded or placed.
    Failed(String),
    /// None of the releases tried loads: the newest one's URL and reason.
    NoneLoads { newest: String, why: String },
}

/// Runs `attempt` on the newest release for this build, then on older ones while PHP doesn't
/// load them. php.net compiles against the newest patch of a PHP minor, so its latest zip can
/// import a function an earlier patch doesn't export: redis 6.4.0 and apcu 5.2.0 need
/// `smart_str_ferealloc`, missing from PHP 8.4.23 and FrankenPHP's 8.5.11. A package that
/// needs a runtime of its own (Oracle, SQL Server) gets one try: an older release needs it too.
pub(crate) fn newest_that_loads(fetch: &dyn Fetch, bases: &[String], pkg: &Package, build: &PhpBuild, mut attempt: impl FnMut(&str) -> Result<Attempt, String>) -> Result<(), NoRelease> {
    let mut url = resolve_pecl_zip_url(fetch, bases, &pkg.pecl, build).map_err(NoRelease::Failed)?;
    let newest = url.clone();
    let why = match attempt(&url).map_err(NoRelease::Failed)? {
        Attempt::Loaded => return Ok(()),
        Attempt::NotLoaded(why) => why,
    };
    let mut tried = vec![url];
    while pkg.requires.is_none() && tried.len() < MAX_RELEASES {
        url = match resolve_pecl_zip_url_after(fetch, bases, &pkg.pecl, build, &tried) {
            Ok(u) => u,
            Err(_) => break,
        };
        // An older release that can't be had is no reason to hide why the newest one failed.
        if matches!(attempt(&url), Ok(Attempt::Loaded)) {
            return Ok(());
        }
        tried.push(url);
    }
    Err(NoRelease::NoneLoads { newest, why })
}

// ── names ────────────────────────────────────────────────────────────────────────────────

/// The module PHP reports for an extension file name (Electron's phpModuleNameFor):
/// `oci8_19` → `oci8`, `pdo_sqlsrv_83_nts_x64` → `pdo_sqlsrv`; only trailing version,
/// thread-safety, arch and toolset tags are dropped, so `pdo_pgsql` stays.
pub fn module_name_for(name: &str) -> String {
    let key = name.to_lowercase();
    match key.as_str() {
        "gd2" => return "gd".into(),
        "oci8_19" | "oci8_12c" | "oci8_11g" => return "oci8".into(),
        _ => {}
    }
    let Ok(re) = regex::Regex::new(r"(?:_(?:\d+[a-z]?|nts|ts|x64|x86|vc\d+|vs\d+))+$") else { return key };
    let stripped = re.replace(&key, "").into_owned();
    if stripped.is_empty() {
        key
    } else {
        stripped
    }
}

/// A hand-installed build of the same module under a vendor file name (Microsoft's
/// `php_pdo_sqlsrv_85_nts_x64.dll` beside the PECL `php_pdo_sqlsrv.dll`): its name.
pub fn find_installed_sibling(names: &[String], ini: &str) -> Option<String> {
    let want = ini.to_lowercase();
    let module = module_name_for(&want);
    names.iter().find(|n| {
        let key = n.to_lowercase();
        key != want && module_name_for(&key) == module && key.starts_with(&format!("{module}_"))
    }).cloned()
}

/// A load failure that names the runtime the package needs (Electron's peclInstallErrorMessage).
pub fn install_error_message(pkg: &Package, err: &str) -> String {
    match &pkg.requires {
        Some(note) if !err.contains(note.as_str()) && ["extra runtime libraries", "could not be found", "unable to load dynamic library"].iter().any(|p| err.to_lowercase().contains(p)) => format!("{err} {note}"),
        _ => err.to_string(),
    }
}

/// The same note when an installed package is turned on later from Services → PHP →
/// Extensions (#226: pdo_oci without an Instant Client, on a Chinese Windows whose
/// "找不到指定的模块。" none of the English patterns match; PHP's own "Unable to load
/// dynamic library" does). `name` is the ini name (`pdo_oci`, `oci8_19`) or the module.
pub fn enable_error_message(name: &str, err: &str) -> String {
    let key = name.to_lowercase();
    match packages().into_iter().find(|p| p.ini == key || p.pecl == key || module_name_for(&p.ini) == key) {
        Some(pkg) => install_error_message(&pkg, err),
        None => err.to_string(),
    }
}

/// `php_<ini>.dll` (PECL ships Windows DLLs only).
pub fn dll_name(ini: &str) -> String {
    format!("php_{ini}.dll")
}

// ── putting a PECL zip in place ──────────────────────────────────────────────────────────

/// The ext\ file that records which runtime DLLs each package put next to the PHP binary.
pub const RUNTIME_RECORD: &str = ".pecl-runtime.json";

/// To be changed and written back: a record that can't be read is an error, not an empty one.
fn read_record(ext_dir: &Path) -> Result<BTreeMap<String, Vec<String>>, String> {
    crate::base::atomic::read_json_to_change(&ext_dir.join(RUNTIME_RECORD))
}

fn write_record(ext_dir: &Path, record: &BTreeMap<String, Vec<String>>) -> Result<(), String> {
    let file = ext_dir.join(RUNTIME_RECORD);
    if record.is_empty() {
        let _ = std::fs::remove_file(&file);
        return Ok(());
    }
    let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic(&file, format!("{text}\n").as_bytes()).map_err(|e| format!("{}: {e}", file.display()))
}

/// Deletes the runtime DLLs an earlier install of `ini` placed, unless another package
/// recorded the same file. A DLL a running PHP holds stays (best-effort).
pub(crate) fn remove_runtime_dlls(ext_dir: &Path, runtime_dir: &Path, ini: &str) -> Result<(), String> {
    let mut record = read_record(ext_dir)?;
    let Some(mine) = record.remove(ini) else { return Ok(()) };
    let still: Vec<String> = record.values().flatten().map(|n| n.to_lowercase()).collect();
    for name in mine.iter().filter(|n| !still.contains(&n.to_lowercase())) {
        let _ = std::fs::remove_file(runtime_dir.join(name));
    }
    write_record(ext_dir, &record)
}

/// Deletes the files in ext\ of an earlier build of the same package: `php_<name>.<ext>` whose
/// module is this package's (`php_redis.dll`/`.pdb`, a vendor build such as
/// `php_pdo_sqlsrv_85_nts_x64.dll`), never another package that shares the prefix
/// (installing memcache keeps `php_memcached.dll`, ev keeps `php_event.dll`).
pub fn remove_pecl_dlls(ext_dir: &Path, ini: &str) {
    let module = module_name_for(ini);
    let ini = ini.to_lowercase();
    // oci8 ships one DLL per Oracle client line (php_oci8_19, php_oci8_12c…) that sit side by
    // side: only the exact one is this package's earlier build.
    let exact_only = module == "oci8";
    if let Ok(rd) = std::fs::read_dir(ext_dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_lowercase();
            let Some(rest) = name.strip_prefix("php_") else { continue };
            let stem = rest.split('.').next().unwrap_or_default();
            let same = if exact_only { stem == ini } else { module_name_for(stem) == module };
            if !stem.is_empty() && same {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// What a PECL zip put where.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Placement {
    /// `php_*.dll` copied into ext\.
    pub extension: Vec<String>,
    /// Libraries copied next to the PHP binary.
    pub runtime: Vec<String>,
    /// Libraries NOT copied: a file of that name EnvKit didn't place is already there.
    pub skipped: Vec<String>,
}

/// Unpacks a PECL zip (Electron's placePeclDllsFromZip): `php_*.dll` into ext\, every other
/// DLL next to the PHP binary (`runtime_dir`), never over a library EnvKit didn't place
/// (PHP's own libssh2.dll, libcrypto…).
pub fn place_pecl_dlls(zip_path: &Path, ext_dir: &Path, runtime_dir: &Path, ini: &str) -> Result<Placement, String> {
    remove_runtime_dlls(ext_dir, runtime_dir, ini)?;
    let mut record = read_record(ext_dir)?;
    let ours: Vec<String> = record.values().flatten().map(|n| n.to_lowercase()).collect();
    let f = std::fs::File::open(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("zip: {e}"))?;
    let mut placed = Placement::default();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("zip: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().replace('\\', "/").rsplit('/').next().unwrap_or_default().to_string();
        let lower = name.to_lowercase();
        if !lower.ends_with(".dll") || name.is_empty() {
            continue;
        }
        let target = if lower.starts_with("php_") {
            placed.extension.push(name.clone());
            ext_dir.join(&name)
        } else {
            // A copy an earlier EnvKit left in ext\ is dead weight: nothing loads it from there.
            let _ = std::fs::remove_file(ext_dir.join(&name));
            let target = runtime_dir.join(&name);
            if target.exists() && !ours.contains(&lower) {
                placed.skipped.push(name);
                continue;
            }
            placed.runtime.push(name.clone());
            target
        };
        let mut out = std::fs::File::create(&target).map_err(|e| format!("{}: {e}", target.display()))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", target.display()))?;
        out.flush().map_err(|e| e.to_string())?;
    }
    if !placed.runtime.is_empty() {
        record.insert(ini.to_string(), placed.runtime.clone());
    }
    write_record(ext_dir, &record)?;
    Ok(placed)
}

/// The `php_*.dll` extension names in ext\.
fn ext_dll_names(ext_dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(ext_dir) else { return vec![] };
    let mut v: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let f = e.file_name().to_string_lossy().into_owned();
            let lower = f.to_lowercase();
            lower.strip_prefix("php_").and_then(|r| r.strip_suffix(".dll")).map(str::to_string)
        })
        .collect();
    v.sort();
    v
}

/// The package rows of the PECL list (Electron's listPeclInstallable).
pub fn installable(ext_dir: &Path, ini_text: &str) -> Vec<Value> {
    let names = ext_dll_names(ext_dir);
    let block = crate::services::php_ini::block_states(ini_text);
    let user = crate::services::php_ini::user_loaded(ini_text);
    let on = |n: &str| block.iter().any(|(b, s)| b == n && *s) || user.iter().any(|u| u == n);
    packages()
        .into_iter()
        .map(|p| {
            let own = ext_dir.join(dll_name(&p.ini)).is_file();
            let sibling = if own { None } else { find_installed_sibling(&names, &p.ini) };
            let ini = sibling.clone().unwrap_or_else(|| p.ini.clone());
            let mut row = json!({ "peclName": p.pecl, "label": p.label, "iniName": ini, "dllPresent": own || sibling.is_some(), "enabled": (own || sibling.is_some()) && on(&ini) });
            if let Some(r) = &p.requires {
                row["requires"] = json!(r);
            }
            row
        })
        .collect()
}

/// Marks the rows of packages with no Windows build for this PHP minor (`[[no_build]]`) as
/// `unavailable: { reason: "noBuild", version }`, unless a DLL is already there.
pub fn mark_no_build(rows: &mut [Value], build: &PhpBuild) {
    mark_no_build_in(&builtin().no_build, rows, build);
}

fn mark_no_build_in(list: &[NoBuild], rows: &mut [Value], build: &PhpBuild) {
    for row in rows {
        let name = row["peclName"].as_str().unwrap_or_default().to_string();
        if row["dllPresent"] != json!(true) && no_build_in(list, &name, build).is_some() {
            row["unavailable"] = json!({ "reason": "noBuild", "version": build.major_minor });
        }
    }
}

/// Whether `php` loads `file` from `ext_dir` with no php.ini (Electron's verifyPhpExtensionLoads
/// on an already-present DLL).
fn loads_alone(php: &Path, ext_dir: &Path, file: &str, zend: bool, module: &str) -> bool {
    let key = if zend { "zend_extension" } else { "extension" };
    let dir = format!("extension_dir={}", ext_dir.display());
    let ext = format!("{key}={file}");
    crate::services::php_ini::php_modules(php, &["-n", "-d", &dir, "-d", &ext]).map(|(mods, out)| mods.iter().any(|m| m == module) && !out.to_lowercase().contains("unable to load")).unwrap_or(false)
}

/// Removes a temp folder on every exit path.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether `file` starts with the zip magic `PK`.
pub fn is_zip_file(file: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 2];
    std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == *b"PK"
}

/// Downloads and places the PECL DLLs of `pkg` for the PHP at `root` (Windows layout: php.exe
/// in `root`, extensions in `root\ext`). Nothing changes until the zip is downloaded and is a
/// zip. Returns false when the DLL already there loads and nothing was downloaded.
pub fn fetch_pecl(fetch: &dyn Fetch, bases: &[String], root: &Path, php: &Path, pkg: &Package, build: &PhpBuild) -> Result<bool, String> {
    fetch_pecl_with(fetch, bases, &hosted_builds(), root, php, pkg, build)
}

/// [`fetch_pecl`] with the hosted builds given: EnvKit's own build first (sha256-checked,
/// mirror first), else the php.net listings.
pub fn fetch_pecl_with(fetch: &dyn Fetch, bases: &[String], hosted: &[HostedBuild], root: &Path, php: &Path, pkg: &Package, build: &PhpBuild) -> Result<bool, String> {
    let ext_dir = root.join("ext");
    std::fs::create_dir_all(&ext_dir).map_err(|e| format!("{}: {e}", ext_dir.display()))?;
    let dll = dll_name(&pkg.ini);
    if ext_dir.join(&dll).is_file() {
        if loads_alone(php, &ext_dir, &dll, pkg.zend, &module_name_for(&pkg.ini)) {
            return Ok(false);
        }
    } else if let Some(sibling) = find_installed_sibling(&ext_dll_names(&ext_dir), &pkg.ini) {
        return Err(format!(
            "{} is already installed as {} (a build you added yourself). Enable it from the Extensions list instead; delete that file first if you want the PECL build.",
            pkg.pecl,
            dll_name(&sibling)
        ));
    }
    let tmp = TempDir(root.join(format!(".envkit-pecl-{}-{}", pkg.ini, std::process::id())));
    let _ = std::fs::remove_dir_all(&tmp.0);
    std::fs::create_dir_all(&tmp.0).map_err(|e| e.to_string())?;
    // EnvKit's own build first; when it can't be had (mirror unreachable, checksum), php.net's
    // listings, and both reasons when neither works.
    let hosted_got = hosted_build(hosted, &pkg.pecl, build).map(|h| {
        let zip_path = tmp.0.join(&h.name);
        crate::services::installer::download_verified(&h.artifact(), fetch, &zip_path).map(|()| (zip_path, h.name.clone()))
    });
    let place = |zip_path: &Path, source: &str| -> Result<(), String> {
        if !is_zip_file(zip_path) {
            return Err(format!("{source}: not a zip file"));
        }
        remove_pecl_dlls(&ext_dir, &pkg.ini);
        let placed = place_pecl_dlls(zip_path, &ext_dir, root, &pkg.ini)?;
        if !placed.extension.iter().any(|d| d.eq_ignore_ascii_case(&dll)) {
            return Err(format!("Downloaded {} but {dll} was not in the archive", pkg.pecl));
        }
        Ok(())
    };
    let hosted_err = match hosted_got {
        Some(Ok((zip_path, source))) => return place(&zip_path, &source).map(|()| true),
        Some(Err(e)) => Some(e),
        None => None,
    };
    let zip_of_url = |url: &str| tmp.0.join(url.rsplit('/').next().unwrap_or(url));
    let result = newest_that_loads(fetch, bases, pkg, build, |url| {
        let zip_path = zip_of_url(url);
        let zip_name = url.rsplit('/').next().unwrap_or(url);
        let zip_php = php_version_from_pecl_zip(zip_name, &pkg.pecl);
        if zip_php.as_deref() != Some(build.major_minor.as_str()) {
            return Err(format!("PECL zip {zip_name} targets PHP {}, but this install is PHP {} (API {}).", zip_php.as_deref().unwrap_or("?"), build.version, build.zend_module_api));
        }
        {
            let mut out = std::io::BufWriter::new(std::fs::File::create(&zip_path).map_err(|e| e.to_string())?);
            fetch.fetch(url, &mut out).map_err(|e| format!("{url}: {e}"))?;
            out.flush().map_err(|e| e.to_string())?;
        }
        place(&zip_path, url)?;
        Ok(if loads_alone(php, &ext_dir, &dll, pkg.zend, &module_name_for(&pkg.ini)) { Attempt::Loaded } else { Attempt::NotLoaded(String::new()) })
    });
    match result {
        Ok(()) => Ok(true),
        // A module that needs another extension never loads alone, whatever its release: the
        // newest one goes back in place, and turning it on is what checks it and says why not.
        Err(NoRelease::NoneLoads { newest, .. }) => place(&zip_of_url(&newest), &newest).map(|()| true),
        Err(NoRelease::Failed(e)) => Err(match hosted_err {
            Some(h) => format!("{h}; php.net: {e}"),
            None => e,
        }),
    }
}

// ── the engine side ──────────────────────────────────────────────────────────────────────

/// The PHP root of a version's php-fpm / php-cgi: the binary's folder on Windows, the folder
/// above `bin/` or `sbin/` elsewhere.
pub fn php_root_of(bin: &Path) -> PathBuf {
    let dir = bin.parent().unwrap_or(bin);
    if cfg!(windows) {
        return dir.to_path_buf();
    }
    let in_bin = dir.file_name().is_some_and(|n| n == "bin" || n == "sbin");
    if in_bin {
        dir.parent().unwrap_or(dir).to_path_buf()
    } else {
        dir.to_path_buf()
    }
}

/// Electron's isLegacyStaticPhpBuild: a macOS install from before the ext/ add-ons (no ext/,
/// a php binary) that EnvKit manages (not a linked-in Homebrew PHP). Never on Windows.
pub fn is_legacy_static_build(root: &Path) -> bool {
    if cfg!(windows) || is_symlinked(root) {
        return false;
    }
    !root.join("ext").exists() && (root.join("bin").join("php").is_file() || root.join("php").is_file())
}

pub fn is_symlinked(root: &Path) -> bool {
    std::fs::symlink_metadata(root).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

impl Engine {
    /// The EnvKit-managed folder of an installed PHP version, when the PHP the version runs
    /// lives in it (None for the distribution's PHP on Linux).
    pub(crate) fn php_install_root(&self, ver: &str, bin: &Path) -> Option<PathBuf> {
        let dir = crate::services::installer::install_dir(&self.data, "php", ver);
        let real = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        let bin = std::fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
        (dir.is_dir() && bin.starts_with(&real)).then_some(dir)
    }

    /// `legacyBuild` and `externalPath` of the Extensions tab (Electron's getPhpExtensions):
    /// legacy only when the catalog still offers that version, so a refresh can fetch it.
    pub(crate) fn php_build_flags(&self, ver: &str, bin: &Path) -> (bool, Value) {
        let Some(dir) = self.php_install_root(ver, bin) else { return (false, Value::Null) };
        let external = if is_symlinked(&dir) { json!(crate::base::winpath::real(&dir)) } else { Value::Null };
        let legacy = !is_symlinked(&dir) && is_legacy_static_build(&php_root_of(bin)) && crate::services::installer::find_version("php", Some(ver)).is_some();
        (legacy, external)
    }

    /// The PECL / loader list of the Extensions tab (Electron's getPhpPeclInstallable): on
    /// Windows the PECL packages with the PHP build, then ionCube and SourceGuardian; on macOS
    /// only the SourceGuardian row and no build; null on Linux and for a version that isn't
    /// installed.
    pub fn php_pecl_installable(&self, version: Option<&str>) -> Result<Value, String> {
        if !cfg!(windows) && !cfg!(target_os = "macos") {
            return Ok(Value::Null);
        }
        let Some((ver, ini, bin, _)) = self.php_target(version) else { return Ok(Value::Null) };
        let root = php_root_of(&bin);
        let text = crate::base::atomic::read_to_edit(&ini).unwrap_or_default();
        let build = self.php_cli(Some(&ver)).ok().and_then(|(cli, _)| detect_build(&cli, Some(&ver)).ok());
        let sg = crate::services::ioncube::sg_status(&root, &text, build.as_ref());
        let sg_row = |s: &crate::services::ioncube::LoaderStatus| {
            let mut row = json!({ "peclName": "sourceguardian", "label": "SourceGuardian Loader — run SourceGuardian-encoded PHP", "iniName": "sourceguardian", "dllPresent": s.present, "enabled": s.enabled });
            if let Some(u) = &s.unavailable {
                row["unavailable"] = u.clone();
            }
            row
        };
        if !cfg!(windows) {
            return Ok(json!({ "version": ver, "packages": [sg_row(&sg)] }));
        }
        let ic = crate::services::ioncube::ioncube_status(&root, &text, build.as_ref());
        let mut packages = installable(&root.join("ext"), &text);
        if let Some(b) = &build {
            mark_no_build(&mut packages, b);
        }
        let mut ic_row = json!({ "peclName": "ioncube", "label": "ionCube Loader — run ionCube-encoded PHP", "iniName": "ioncube", "dllPresent": ic.present, "enabled": ic.enabled });
        if let Some(u) = &ic.unavailable {
            ic_row["unavailable"] = u.clone();
        }
        packages.push(ic_row);
        packages.push(sg_row(&sg));
        Ok(json!({ "version": ver, "build": build.map(|b| b.json()).unwrap_or(Value::Null), "packages": packages }))
    }

    /// Installs a PECL extension or a loader into one PHP version and turns it on (Electron's
    /// installPhpPeclExtension): `ioncube` (Windows), `sourceguardian` (Windows x64, macOS
    /// arm64), else a PECL package (Windows). Then that version restarts if it runs, the configs
    /// are rendered and the default PHP restarts if it runs (`pecl_restart_outcome`). Returns `{ name, extensions, pecl }`,
    /// `name` being the php.ini name (or loader file) that was turned on.
    pub async fn php_install_pecl(&self, name: &str, version: Option<&str>) -> Result<Value, String> {
        let name = name.trim().to_lowercase();
        let (ver, ini, bin, unit) = self.php_target(version).ok_or_else(|| format!("PHP {} is not installed", version.unwrap_or("")))?;
        self.ensure_php_ini(&ver, &ini)?;
        let root = php_root_of(&bin);
        let installed = match name.as_str() {
            "ioncube" | "sourceguardian" => {
                let cli = self.php_cli(Some(&ver))?.0;
                let (root, ini, ver, kind) = (root.clone(), ini.clone(), ver.clone(), name.clone());
                tokio::task::spawn_blocking(move || {
                    if kind == "ioncube" {
                        crate::services::ioncube::install_ioncube(&crate::services::installer::HttpFetch, &root, &cli, &ini)
                    } else {
                        crate::services::ioncube::install_sg(&crate::services::installer::HttpFetch, &root, &cli, &ini, &ver)
                    }
                })
                .await
                .map_err(|e| e.to_string())??
            }
            _ => self.install_pecl_package(&name, &ver, &root).await?,
        };
        if unit != "php" {
            self.restart_if_running(&unit).await?;
        }
        apply_files(&self.config.get(), &self.data)?;
        let php = self.supervisor.status("php");
        if php.as_ref().is_some_and(|s| s.state == crate::services::supervisor::State::Running) {
            pecl_restart_outcome(&installed, self.supervisor.restart("php").await?)?;
        }
        Ok(json!({ "name": installed, "extensions": self.php_extensions(Some(&ver))?, "pecl": self.php_pecl_installable(Some(&ver))? }))
    }

    async fn install_pecl_package(&self, name: &str, ver: &str, root: &Path) -> Result<String, String> {
        if cfg!(target_os = "linux") {
            return Err(PECL_LINUX.into());
        }
        if !cfg!(windows) {
            return Err(PECL_WINDOWS_ONLY.into());
        }
        let pkg = packages().into_iter().find(|p| p.pecl == name).ok_or_else(|| format!("Unknown PECL package: {name}"))?;
        let cli = self.php_cli(Some(ver))?.0;
        let (root2, pkg2) = (root.to_path_buf(), pkg.clone());
        tokio::task::spawn_blocking(move || {
            let build = detect_build(&cli, None)?;
            if let Some(why) = no_build_message(&pkg2.pecl, &build) {
                return Err(why);
            }
            fetch_pecl(&crate::services::installer::HttpFetch, &bases(), &root2, &cli, &pkg2, &build)
        })
        .await
        .map_err(|e| e.to_string())??;
        // The managed block picks the new php_<ini>.dll up; turning it on checks it with php -m
        // and leaves it off with PHP's reason when it can't load.
        apply_files(&self.config.get(), &self.data)?;
        self.set_php_extension(&pkg.ini, true, Some(ver)).await.map_err(|e| install_error_message(&pkg, &e))?;
        Ok(pkg.ini)
    }

    /// Turns the ionCube or SourceGuardian loader on or off for a version (Electron's
    /// setIoncubeEnabled / setSourceguardianEnabled from setPhpExtension).
    pub(crate) async fn php_set_loader(&self, kind: &str, enabled: bool, version: Option<&str>) -> Result<Value, String> {
        let (ver, ini, bin, unit) = self.php_target(version).ok_or_else(|| format!("PHP {} is not installed", version.unwrap_or("")))?;
        self.ensure_php_ini(&ver, &ini)?;
        let root = php_root_of(&bin);
        let cli = self.php_cli(Some(&ver))?.0;
        if kind == "ioncube" {
            crate::services::ioncube::set_ioncube_enabled(&root, &cli, &ini, enabled)?;
        } else {
            crate::services::ioncube::set_sg_enabled(&root, &cli, &ini, &ver, enabled)?;
        }
        self.restart_if_running(&unit).await?;
        apply_files(&self.config.get(), &self.data)?;
        self.php_extensions(Some(&ver))
    }

    /// Brings an installed PHP version up to the catalog's build in place (Electron's
    /// refreshPhpBuild): the archive is downloaded and checked again and `bin/` and `ext/` are
    /// swapped in, each with its old copy kept until the swap succeeded (a failure puts the old
    /// folders back). php.ini lives in EnvKit's conf folder, so it and the extension choices in
    /// it stay. That PHP is stopped for the swap, the configs are rendered again and it is
    /// started again when it ran. Returns the version's Extensions tab; the steps (Electron's
    /// install progress for `php`: download, extract, `Updating files…`, `Updated`) go out live
    /// only, as the answer is the Extensions tab.
    pub async fn php_refresh_build(&self, version: Option<&str>) -> Result<Value, String> {
        let (ver, _, bin, unit) = self.php_target(version).ok_or_else(|| format!("PHP {} is not installed", version.unwrap_or("")))?;
        // Linux: the distribution's PHP, updated with its package manager (as updatePhpPatch says).
        if !crate::engine::php_fpm_versions().is_empty() {
            return Err("Here PHP comes from the system's packages; update it with the package manager".into());
        }
        let dir = crate::services::installer::install_dir(&self.data, "php", &ver);
        if self.php_install_root(&ver, &bin).is_none() {
            return Err(format!("php {ver} is not installed"));
        }
        if is_symlinked(&dir) {
            let target = std::fs::read_link(&dir).map(|p| p.display().to_string()).unwrap_or_default();
            return Err(format!("php {ver} is linked from {target} and isn't managed by EnvKit — update it with its own package manager."));
        }
        let art = crate::services::installer::find_version("php", Some(&ver)).ok_or_else(|| {
            format!("php {ver} is not offered in this build (available: {})", crate::services::installer::offered_versions("php").join(", "))
        })?;
        // Where the PHP root sits in the version folder (nested when the archive wasn't flattened).
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let rel = canon(&php_root_of(&bin)).strip_prefix(canon(&dir)).map(Path::to_path_buf).unwrap_or_default();
        let was_running = self.supervisor.status(&unit).is_some_and(|s| s.state == crate::services::supervisor::State::Running);
        if was_running {
            self.supervisor.stop(&unit).await.map_err(|e| e.to_string())?;
        }
        let data = self.data.clone();
        let ext_dir = dir.join(&rel).join("ext");
        let progress = crate::base::progress::Recorder::default();
        let rec = progress.clone();
        let swapped = tokio::task::spawn_blocking(move || {
            // The loaders and PECL builds EnvKit put in ext/ are named in php.ini: they come back
            // after the swap, or PHP would be left loading files that are gone.
            let keep = stash_add_ons(&ext_dir, &data);
            let r = crate::services::installer::refresh_files_with(&data, &art, &crate::services::installer::HttpFetch, &rel, &["bin", "ext"], &|m, p| rec.say(m, p));
            if r.is_ok() {
                restore_add_ons(&ext_dir, keep);
            } else if let Some((tmp, _)) = keep {
                let _ = std::fs::remove_dir_all(tmp);
            }
            r
        })
        .await
        .map_err(|e| e.to_string());
        let rendered = apply_files(&self.config.get(), &self.data);
        let units = self.ensure_php_units();
        let back = if was_running { self.supervisor.start(&unit).await.and_then(crate::engine::restarted_or_stopped) } else { Ok(()) };
        if let Err(e) = &back {
            tracing::warn!("php {ver}: it did not start again after its files were replaced: {e}");
        }
        swapped??;
        rendered?;
        units?;
        back.map_err(|e| format!("The files of PHP {ver} are updated, but PHP {ver} did not start: {e}"))?;
        progress.say("Updated", Some(100.0));
        self.php_extensions(Some(&ver))
    }
}

/// The add-on files EnvKit itself put in `ext/`: the ionCube and SourceGuardian loaders, and the PECL
/// builds it recorded (`.pecl-runtime.json`, then every `php_*.dll` beside it).
fn is_add_on(name: &str, has_pecl_record: bool) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("ioncube_loader") || lower.starts_with("ixed.") || lower == ".pecl-runtime.json" || (has_pecl_record && lower.starts_with("php_") && lower.ends_with(".dll"))
}

/// Copies the add-on files of `ext` to a temp folder under the data dir before `ext/` is replaced.
fn stash_add_ons(ext: &Path, data: &crate::base::paths::DataDir) -> Option<(std::path::PathBuf, Vec<String>)> {
    let record = ext.join(".pecl-runtime.json").is_file();
    let tmp = data.root().join(format!(".ext-keep-{}", std::process::id()));
    let mut kept = vec![];
    for e in std::fs::read_dir(ext).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.path().is_file() && is_add_on(&name, record) {
            std::fs::create_dir_all(&tmp).ok()?;
            std::fs::copy(e.path(), tmp.join(&name)).ok()?;
            kept.push(name);
        }
    }
    if kept.is_empty() {
        let _ = std::fs::remove_dir_all(&tmp);
        return None;
    }
    Some((tmp, kept))
}

/// Puts the stashed files back into the new `ext/` unless the new build has a file of that name.
fn restore_add_ons(ext: &Path, stash: Option<(std::path::PathBuf, Vec<String>)>) {
    let Some((tmp, kept)) = stash else { return };
    for name in kept {
        if !ext.join(&name).exists() {
            let _ = std::fs::copy(tmp.join(&name), ext.join(&name));
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// What the default PHP's restart after an install means for the install. The extension is in
/// place and on by then, so only a restart that failed is the error, saying so. A Stop that
/// arrived while PHP came back up (the user's Stop, Stop all) is that Stop's choice, not a
/// failed install: it answered "php was stopped while it was starting." before.
/// A default PHP that was not running is not started by an
/// install either (the restart is only asked for a running one).
pub(crate) fn pecl_restart_outcome(installed: &str, after: crate::services::supervisor::ServiceStatus) -> Result<(), String> {
    use crate::services::supervisor::State;
    match after.state {
        State::Running | State::Starting | State::Stopped | State::Stopping => Ok(()),
        State::Failed | State::Backoff => {
            let why = after.reason.unwrap_or_else(|| "php did not start.".into());
            Err(format!("{installed} is installed and turned on, but PHP did not start again: {why}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_after_an_install_fails_only_when_php_did_not_start() {
        use crate::services::supervisor::{ServiceStatus, State};
        let with = |state: State, reason: Option<&str>| ServiceStatus { state, reason: reason.map(str::to_string), ..ServiceStatus::stopped("php") };
        assert_eq!(pecl_restart_outcome("redis", with(State::Running, None)), Ok(()));
        assert_eq!(pecl_restart_outcome("redis", with(State::Starting, None)), Ok(()));
        // A Stop during the restart was "php was stopped while it was starting.".
        assert_eq!(pecl_restart_outcome("redis", with(State::Stopped, None)), Ok(()));
        assert_eq!(
            pecl_restart_outcome("redis", with(State::Failed, Some("php-cgi exited with code 255"))),
            Err("redis is installed and turned on, but PHP did not start again: php-cgi exited with code 255".into())
        );
        assert_eq!(pecl_restart_outcome("ioncube", with(State::Backoff, None)), Err("ioncube is installed and turned on, but PHP did not start again: php did not start.".into()));
    }

    #[test]
    fn add_ons_survive_a_replaced_ext_folder() {
        assert!(is_add_on("ioncube_loader_win_8.4.dll", false) && is_add_on("ixed.8.4.dar", false) && is_add_on(".pecl-runtime.json", false));
        assert!(!is_add_on("php_redis.dll", false), "without a PECL record a php_*.dll is the build's own");
        assert!(is_add_on("php_redis.dll", true));
        let tmp = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(tmp.path().join("data"));
        let ext = tmp.path().join("ext");
        std::fs::create_dir_all(&ext).unwrap();
        for f in ["ioncube_loader_win_8.4.dll", "php_curl.dll", ".pecl-runtime.json", "php_redis.dll"] {
            std::fs::write(ext.join(f), f).unwrap();
        }
        let stash = stash_add_ons(&ext, &data);
        // The refresh: ext/ is replaced by the new build's own files.
        std::fs::remove_dir_all(&ext).unwrap();
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("php_curl.dll"), "new curl").unwrap();
        restore_add_ons(&ext, stash);
        let mut names: Vec<String> = std::fs::read_dir(&ext).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, [".pecl-runtime.json", "ioncube_loader_win_8.4.dll", "php_curl.dll", "php_redis.dll"]);
        assert_eq!(std::fs::read_to_string(ext.join("php_curl.dll")).unwrap(), "new curl", "the new build's file wins");
        assert!(!data.root().join(format!(".ext-keep-{}", std::process::id())).exists(), "the stash is removed");
    }

    #[test]
    fn the_catalog_parses_and_names_every_loader_archive() {
        let c: CatalogFile = toml::from_str(BUILTIN).unwrap();
        assert_eq!(c.pecl.bases.len(), 2);
        assert!(c.package.len() >= 37, "{}", c.package.len());
        let pk = packages();
        let oci = pk.iter().find(|p| p.pecl == "oci8").unwrap();
        assert_eq!(oci.ini, "oci8_19");
        assert!(oci.requires.as_deref().unwrap().contains("Oracle Instant Client"));
        assert!(pk.iter().find(|p| p.pecl == "xdebug").unwrap().zend);
        for p in &c.package {
            if let Some(k) = &p.requires {
                assert!(c.notes.contains_key(k), "{k}");
            }
        }
        assert_eq!(c.loader.len(), 8);
        for l in &c.loader {
            assert_eq!(l.sha256.len(), 64, "{}", l.name);
            assert!(l.mirror.ends_with(&format!("/services/{}", l.name)), "{}", l.mirror);
            assert!(!l.urls.is_empty());
            if l.kind == "ioncube" {
                let mm = match l.toolset.as_str() {
                    "vc15" => "7.4",
                    "vc16" => "8.3",
                    _ => "8.4",
                };
                assert_eq!(crate::services::ioncube::ioncube_archive_name(mm, l.thread_safe), l.name);
            } else {
                assert_eq!(l.kind, "sourceguardian");
                let plat = if l.os == "windows" { "win" } else { "dar" };
                assert_eq!(crate::services::ioncube::sg_archive_name(plat), l.name);
            }
        }
    }

    #[test]
    fn versions_sort_newest_first_with_stable_before_its_prerelease() {
        let mut v = vec!["6.0.2", "6.3.0RC1", "6.3.0", "5.3.7", "6.10.0"];
        v.sort_by(|a, b| compare_pecl_versions(a, b));
        assert_eq!(v, ["6.10.0", "6.3.0", "6.3.0RC1", "6.0.2", "5.3.7"]);
        assert!(is_prerelease("6.3.0rc1") && is_prerelease("2.0.0beta2") && !is_prerelease("6.3.0"));
    }

    fn build(mm: &str, ts: bool, vs: &str) -> PhpBuild {
        PhpBuild { version: format!("{mm}.1"), major_minor: mm.into(), zend_module_api: String::new(), thread_safe: ts, vs: vs.into() }
    }

    #[test]
    fn zip_names_match_php_minor_thread_safety_and_toolset() {
        let b = build("8.4", false, "vs17");
        assert_eq!(php_version_from_pecl_zip("php_redis-6.3.0-8.4-nts-vs17-x64.zip", "redis").as_deref(), Some("8.4"));
        assert_eq!(php_version_from_pecl_zip("php_swoole-6.3.0RC1-8.4-nts-vs17-x64.zip", "swoole").as_deref(), Some("8.4"));
        assert!(zip_matches_build("php_redis-6.3.0-8.4-nts-vs17-x64.zip", "redis", &b, "vs17"));
        assert!(zip_matches_build("php_swoole-6.3.0rc1-8.4-nts-vs17-x64.zip", "swoole", &b, "vs17"), "#131 pre-releases");
        assert!(!zip_matches_build("php_redis-6.3.0-8.4-ts-vs17-x64.zip", "redis", &b, "vs17"));
        assert!(!zip_matches_build("php_redis-6.3.0-8.4-nts-vs17-x86.zip", "redis", &b, "vs17"));
        assert!(!zip_matches_build("php_redis-6.3.0-8.3-nts-vs16-x64.zip", "redis", &b, "vs16"));
        assert!(!zip_matches_build("php_pdo_sqlsrv-5.13.0-8.4-nts-vs17-x64.zip", "sqlsrv", &b, "vs17"), "a longer name never matches a shorter package");
        assert_eq!(zip_php_for_variant("php_redis-6.3.0-8.3-nts-vs16-x64.zip", "redis", false).as_deref(), Some("8.3"));
        assert_eq!(zip_php_for_variant("php_redis-6.3.0-8.3-ts-vs16-x64.zip", "redis", false), None);
        assert_eq!(vs_fallbacks("vs16"), ["vs16", "vs17", "vc15", "vs18"]);
        assert_eq!(vs_fallbacks("vs18"), ["vs18", "vs17", "vs16", "vc15"]);
    }

    #[test]
    fn no_build_message_names_the_php_versions_that_have_one() {
        let m = no_pecl_build_message("redis", &build("8.6", false, "vs17"), &["8.3".into(), "8.5".into(), "8.4".into(), "8.5".into()], &[]);
        assert_eq!(m, "There is no Windows build of redis for PHP 8.6.1 (non-thread-safe, x64) on downloads.php.net yet. Windows builds of redis exist for PHP 8.3, 8.4, 8.5 — switch this site or the default to one of those to use it.");
        let m = no_pecl_build_message("redis", &build("8.4", true, "vs17"), &[], &["https://x: offline".into()]);
        assert!(m.contains("(thread-safe, x64)") && m.ends_with(" Couldn’t reach: https://x: offline"), "{m}");
    }

    /// A fake php.net: listing pages and zip bytes by URL.
    struct Pages(Vec<(String, Vec<u8>)>);
    impl Fetch for Pages {
        fn fetch(&self, url: &str, out: &mut dyn Write) -> Result<u64, String> {
            let (_, body) = self.0.iter().find(|(u, _)| u == url).ok_or_else(|| format!("404 {url}"))?;
            out.write_all(body).map_err(|e| e.to_string())?;
            Ok(body.len() as u64)
        }
    }

    fn listing(links: &[&str]) -> Vec<u8> {
        let mut s = String::from("<html><a href=\"../\">../</a><a href=\"?C=M\">sort</a>");
        for l in links {
            s.push_str(&format!("<a href=\"{l}\">{l}</a>\n"));
        }
        s.into_bytes()
    }

    #[test]
    fn the_resolver_walks_versions_newest_first_and_falls_back_on_toolset() {
        let base = "https://pecl.example/releases".to_string();
        let pages = Pages(vec![
            (format!("{base}/redis/"), listing(&["5.3.7/", "6.3.0/", "6.2.0/"])),
            (format!("{base}/redis/6.3.0/"), listing(&["php_redis-6.3.0-8.5-nts-vs17-x64.zip", "php_redis-6.3.0-8.4-ts-vs17-x64.zip"])),
            (format!("{base}/redis/6.2.0/"), listing(&["php_redis-6.2.0-8.4-nts-vs16-x64.zip", "php_redis-6.2.0-8.3-nts-vs16-x64.zip"])),
            (format!("{base}/redis/5.3.7/"), listing(&["php_redis-5.3.7-8.4-nts-vs17-x64.zip"])),
        ]);
        let url = resolve_pecl_zip_url(&pages, std::slice::from_ref(&base), "redis", &build("8.4", false, "vs17")).unwrap();
        assert_eq!(url, format!("{base}/redis/6.2.0/php_redis-6.2.0-8.4-nts-vs16-x64.zip"), "6.3.0 has no NTS 8.4; 6.2.0's vs16 beats the older vs17");
        let err = resolve_pecl_zip_url(&pages, std::slice::from_ref(&base), "redis", &build("8.6", false, "vs17")).unwrap_err();
        assert!(err.contains("exist for PHP 8.3, 8.4, 8.5"), "{err}");
        let err = resolve_pecl_zip_url(&pages, &["https://down.example".to_string()], "redis", &build("8.4", false, "vs17")).unwrap_err();
        assert!(err.contains("Couldn’t reach: https://down.example: 404"), "{err}");
    }

    #[test]
    fn a_stable_build_wins_over_a_newer_pre_release() {
        // PHP 8.4.23 nts-vs17-x64, installing redis from a pre-release build:
        // "No se encuentra el punto de entrada del procedimiento smart_str_ferealloc@@24 en la
        // biblioteca de vínculos dinámicos C:\ProgramData\envkit\services\php\8.4.23\ext\php_redis.dll."
        let base = "https://pecl.example/releases".to_string();
        let pages = Pages(vec![
            (format!("{base}/redis/"), listing(&["6.2.0/", "6.3.0/", "6.4.0RC1/"])),
            (format!("{base}/redis/6.4.0RC1/"), listing(&["php_redis-6.4.0rc1-8.4-nts-vs17-x64.zip", "php_redis-6.4.0rc1-8.6-nts-vs18-x64.zip"])),
            (format!("{base}/redis/6.3.0/"), listing(&["php_redis-6.3.0-8.4-nts-vs17-x64.zip"])),
            (format!("{base}/redis/6.2.0/"), listing(&["php_redis-6.2.0-8.4-nts-vs17-x64.zip"])),
        ]);
        let url = resolve_pecl_zip_url(&pages, std::slice::from_ref(&base), "redis", &build("8.4", false, "vs17")).unwrap();
        assert_eq!(url, format!("{base}/redis/6.3.0/php_redis-6.3.0-8.4-nts-vs17-x64.zip"));
        // With no stable build for this PHP, the pre-release is still used (#131).
        let url = resolve_pecl_zip_url(&pages, std::slice::from_ref(&base), "redis", &build("8.6", false, "vs18")).unwrap();
        assert_eq!(url, format!("{base}/redis/6.4.0RC1/php_redis-6.4.0rc1-8.6-nts-vs18-x64.zip"));
    }

    #[test]
    fn a_release_this_php_does_not_load_gives_way_to_the_one_before() {
        // FrankenPHP 1.13.0 (PHP 8.5.11 ts-vs17-x64), php.net 2026-12-26: apcu 5.2.0 and redis
        // 6.4.0 import smart_str_ferealloc, the releases before them load.
        const SAID: &str = "The specified procedure could not be found";
        let base = "https://pecl.example/releases".to_string();
        let zip = |p: &str, v: &str| format!("php_{p}-{v}-8.5-ts-vs17-x64.zip");
        let mut rows = vec![];
        for (p, versions) in [("apcu", ["5.1.26", "5.1.27", "5.1.28", "5.2.0"]), ("oci8", ["3.2.0", "3.2.1", "3.3.0", "3.4.0"])] {
            rows.push((format!("{base}/{p}/"), listing(&versions.map(|v| format!("{v}/")).iter().map(String::as_str).collect::<Vec<_>>())));
            rows.extend(versions.map(|v| (format!("{base}/{p}/{v}/"), listing(&[&zip(p, v)]))));
        }
        let pages = Pages(rows);
        let bases = [base.clone(), "https://second.example".to_string()];
        let run = |pecl: &str, good: &str, broken_download: &str| {
            let pkg = packages().into_iter().find(|p| p.pecl == pecl).unwrap();
            let mut seen = vec![];
            let r = newest_that_loads(&pages, &bases, &pkg, &build("8.5", true, "vs17"), |url| {
                let v = url.rsplit('/').nth(1).unwrap().to_string();
                seen.push(v.clone());
                if v == broken_download {
                    return Err(format!("{url}: 503"));
                }
                Ok(if v == good { Attempt::Loaded } else { Attempt::NotLoaded(format!("{v}: {SAID}")) })
            });
            (r, seen)
        };
        assert_eq!(run("apcu", "5.2.0", ""), (Ok(()), vec!["5.2.0".to_string()]), "a newest build that loads is the only download");
        assert_eq!(run("apcu", "5.1.28", ""), (Ok(()), vec!["5.2.0".to_string(), "5.1.28".into()]));
        assert_eq!(run("apcu", "5.1.27", "5.1.28").0, Ok(()), "one release that can't be downloaded is passed over");
        // None loads: three tries, and the newest one's reason.
        let none = |p: &str, v: &str| Err(NoRelease::NoneLoads { newest: format!("{base}/{p}/{v}/{}", zip(p, v)), why: format!("{v}: {SAID}") });
        assert_eq!(run("apcu", "", ""), (none("apcu", "5.2.0"), vec!["5.2.0".to_string(), "5.1.28".into(), "5.1.27".into()]));
        // The newest one can't be downloaded: said, not covered by an older one.
        assert!(matches!(run("apcu", "5.1.28", "5.2.0").0, Err(NoRelease::Failed(e)) if e.ends_with("503")));
        // An Oracle driver without its Instant Client: no older release helps.
        assert_eq!(run("oci8", "", ""), (none("oci8", "3.4.0"), vec!["3.4.0".to_string()]));
    }

    #[test]
    fn a_package_no_release_of_which_loads_alone_keeps_the_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("php");
        std::fs::create_dir_all(&root).unwrap();
        let base = "https://pecl.example/releases".to_string();
        let name = |v: &str| format!("php_redis-{v}-8.5-nts-vs17-x64.zip");
        let pages = Pages(vec![
            (format!("{base}/redis/"), listing(&["6.3.0/", "6.4.0/"])),
            (format!("{base}/redis/6.4.0/"), listing(&[&name("6.4.0")])),
            (format!("{base}/redis/6.3.0/"), listing(&[&name("6.3.0")])),
            (format!("{base}/redis/6.4.0/{}", name("6.4.0")), zip_of(&[("php_redis.dll", b"redis 6.4.0")])),
            (format!("{base}/redis/6.3.0/{}", name("6.3.0")), zip_of(&[("php_redis.dll", b"redis 6.3.0"), ("libold.dll", b"old")])),
        ]);
        let redis = packages().into_iter().find(|p| p.pecl == "redis").unwrap();
        assert!(fetch_pecl_with(&pages, std::slice::from_ref(&base), &[], &root, &root.join("php.exe"), &redis, &build("8.5", false, "vs17")).unwrap());
        assert_eq!(std::fs::read(root.join("ext").join("php_redis.dll")).unwrap(), b"redis 6.4.0");
        assert!(!root.join("libold.dll").exists(), "nothing of the older release stays");
    }

    /// php.net's redis into a real Windows PHP without smart_str_ferealloc (8.4.23):
    /// ENVKIT_TEST_OLD_PHP=<folder of php.exe, a throwaway copy>, -- --ignored.
    #[test]
    #[ignore]
    fn installs_a_redis_an_older_php_patch_loads() {
        let root = PathBuf::from(std::env::var("ENVKIT_TEST_OLD_PHP").unwrap());
        let php = root.join("php.exe");
        let redis = packages().into_iter().find(|p| p.pecl == "redis").unwrap();
        let b = detect_build(&php, None).unwrap();
        fetch_pecl_with(&crate::services::installer::HttpFetch, &bases(), &[], &root, &php, &redis, &b).unwrap();
        assert!(loads_alone(&php, &root.join("ext"), "php_redis.dll", false, "redis"));
    }

    #[test]
    fn module_names_drop_build_tags_only() {
        assert_eq!(module_name_for("oci8_19"), "oci8");
        assert_eq!(module_name_for("pdo_sqlsrv_83_nts_x64"), "pdo_sqlsrv");
        assert_eq!(module_name_for("pdo_pgsql"), "pdo_pgsql");
        assert_eq!(module_name_for("Redis"), "redis");
        let names = vec!["pdo_sqlsrv_85_nts_x64".to_string(), "redis".to_string()];
        assert_eq!(find_installed_sibling(&names, "pdo_sqlsrv").as_deref(), Some("pdo_sqlsrv_85_nts_x64"));
        assert_eq!(find_installed_sibling(&names, "redis"), None);
        assert_eq!(find_installed_sibling(&names, "sqlsrv"), None);
    }

    #[test]
    fn a_load_failure_names_the_runtime_the_package_needs() {
        let oci = packages().into_iter().find(|p| p.pecl == "pdo_oci").unwrap();
        let e = install_error_message(&oci, "Couldn’t enable “pdo_oci”: The specified module could not be found.");
        assert!(e.ends_with("instant-client.html"), "{e}");
        assert_eq!(install_error_message(&oci, "other"), "other");
        let redis = packages().into_iter().find(|p| p.pecl == "redis").unwrap();
        assert_eq!(install_error_message(&redis, "could not be found"), "could not be found");
    }

    #[test]
    fn turning_on_an_installed_oracle_driver_names_the_instant_client() {
        // #226, verbatim (a Chinese Windows: the OS part of the message is localized).
        let why = r"Couldn’t enable “pdo_oci”, so it’s been left disabled: Warning: PHP Startup: Unable to load dynamic library 'pdo_oci' (tried: D:/app/envkit/data/services/php/8.5.12/ext\pdo_oci (找不到指定的模块。), D:/app/envkit/data/services/php/8.5.12/ext\php_pdo_oci.dll (找不到指定的模块。)) in Unknown on line 0";
        let e = enable_error_message("pdo_oci", why);
        assert!(e.starts_with(why), "{e}");
        assert!(e.contains("Oracle Instant Client"), "{e}");
        assert!(enable_error_message("oci8_19", why).contains("Oracle Instant Client"));
        // The install path wraps the same error again: the note is added once.
        let oci = packages().into_iter().find(|p| p.pecl == "pdo_oci").unwrap();
        assert_eq!(install_error_message(&oci, &e), e);
        // Not a package with a runtime note, or not a load failure: unchanged.
        assert_eq!(enable_error_message("redis", why), why);
        assert_eq!(enable_error_message("curl", why), why);
        assert_eq!(enable_error_message("pdo_oci", "PHP did not list it after loading"), "PHP did not list it after loading");
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, body) in files {
            w.start_file(*name, opts).unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn dlls_go_to_ext_and_next_to_php_without_overwriting_foreign_libraries() {
        let d = tempfile::tempdir().unwrap();
        let (root, ext) = (d.path().join("php"), d.path().join("php/ext"));
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(root.join("libssh2.dll"), b"php's own").unwrap();
        std::fs::write(ext.join("CORE_RL_old.dll"), b"stale copy").unwrap();
        let z = d.path().join("imagick.zip");
        std::fs::write(&z, zip_of(&[("php_imagick.dll", b"ext"), ("CORE_RL_old.dll", b"lib1"), ("sub\\IM_MOD_x.dll", b"lib2"), ("libssh2.dll", b"theirs"), ("README.md", b"x")])).unwrap();
        let p = place_pecl_dlls(&z, &ext, &root, "imagick").unwrap();
        assert_eq!(p.extension, ["php_imagick.dll"]);
        assert_eq!(p.runtime, ["CORE_RL_old.dll", "IM_MOD_x.dll"]);
        assert_eq!(p.skipped, ["libssh2.dll"]);
        assert_eq!(std::fs::read(root.join("libssh2.dll")).unwrap(), b"php's own");
        assert!(!ext.join("CORE_RL_old.dll").exists() && root.join("IM_MOD_x.dll").is_file());
        let rec: BTreeMap<String, Vec<String>> = serde_json::from_str(&std::fs::read_to_string(ext.join(RUNTIME_RECORD)).unwrap()).unwrap();
        assert_eq!(rec["imagick"], ["CORE_RL_old.dll", "IM_MOD_x.dll"]);

        // A reinstall removes what the last one placed first; a library another package also
        // recorded stays.
        let mut rec2 = rec.clone();
        rec2.insert("gmagick".into(), vec!["IM_MOD_x.dll".into()]);
        write_record(&ext, &rec2).unwrap();
        std::fs::write(&z, zip_of(&[("php_imagick.dll", b"ext2")])).unwrap();
        let p = place_pecl_dlls(&z, &ext, &root, "imagick").unwrap();
        assert!(p.runtime.is_empty());
        assert!(!root.join("CORE_RL_old.dll").exists(), "its own library removed");
        assert!(root.join("IM_MOD_x.dll").is_file(), "still recorded by gmagick");
        let rec: BTreeMap<String, Vec<String>> = serde_json::from_str(&std::fs::read_to_string(ext.join(RUNTIME_RECORD)).unwrap()).unwrap();
        assert_eq!(rec.keys().collect::<Vec<_>>(), ["gmagick"]);

        remove_pecl_dlls(&ext, "imagick");
        assert!(!ext.join("php_imagick.dll").exists());
    }

    #[test]
    fn the_pecl_rows_report_files_and_ini_state() {
        let d = tempfile::tempdir().unwrap();
        let ext = d.path().join("ext");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("php_redis.dll"), b"").unwrap();
        std::fs::write(ext.join("php_pdo_sqlsrv_85_nts_x64.dll"), b"").unwrap();
        let ini = format!("{}\nextension = redis\n;extension = pdo_sqlsrv_85_nts_x64\n{}\n", crate::services::php_ini::EXT_BEGIN, crate::services::php_ini::EXT_END);
        let rows = installable(&ext, &ini);
        let row = |n: &str| rows.iter().find(|r| r["peclName"] == n).unwrap().clone();
        assert_eq!(row("redis")["dllPresent"], true);
        assert_eq!(row("redis")["enabled"], true);
        assert_eq!(row("pdo_sqlsrv")["iniName"], "pdo_sqlsrv_85_nts_x64");
        assert_eq!(row("pdo_sqlsrv")["dllPresent"], true);
        assert_eq!(row("pdo_sqlsrv")["enabled"], false);
        assert_eq!(row("apcu")["dllPresent"], false);
        assert!(row("oci8")["requires"].as_str().unwrap().contains("Oracle"));
        assert!(row("redis").get("requires").is_none());
    }

    #[test]
    fn the_build_is_read_from_php_output() {
        let b = parse_build("8.4.27|nts", "PHP Extension => 20240924\nPHP Extension Build => API20240924,NTS,VS17\n").unwrap();
        assert_eq!((b.major_minor.as_str(), b.zend_module_api.as_str(), b.thread_safe, b.vs.as_str()), ("8.4", "20240924", false, "vs17"));
        assert_eq!(b.variant_key(), "nts-vs17-x64");
        let b = parse_build("8.3.36|ts", "PHP Extension Build => API20230831,TS,VS16").unwrap();
        assert_eq!((b.zend_module_api.as_str(), b.thread_safe, b.vs.as_str()), ("20230831", true, "vs16"));
        // PHP 8.6.0's own lines (php.net's NTS x64 zip, Visual C++ 2026).
        let b = parse_build("8.6.0|nts", "Compiler => Visual C++ 2026
PHP Extension => 20261112
PHP Extension Build => API20261112,NTS,VS18
").unwrap();
        assert_eq!((b.major_minor.as_str(), b.zend_module_api.as_str(), b.vs.as_str()), ("8.6", "20261112", "vs18"));
        assert_eq!(b.variant_key(), "nts-vs18-x64");
        // No toolset in the text: php.net's for that minor.
        assert_eq!(parse_build("8.6.1|nts", "").unwrap().vs, "vs18");
        assert_eq!(parse_build("8.6.1|nts", "").unwrap().zend_module_api, "20261112");
        assert_eq!(parse_build("8.5.12|nts", "").unwrap().vs, "vs17");
        assert_eq!([default_toolset("7.4"), default_toolset("8.3"), default_toolset("8.4"), default_toolset("8.6"), default_toolset("9.0")], ["vc15", "vs16", "vs17", "vs18", "vs18"]);
        assert!(parse_build("Fatal error", "").is_none());
        let missing = detect_build(Path::new("/nonexistent/php"), Some("8.4.27")).unwrap();
        assert_eq!((missing.major_minor.as_str(), missing.thread_safe), ("8.4", false));
        assert!(detect_build(Path::new("/nonexistent/php"), None).is_err());
    }

    #[test]
    fn php_roots_and_legacy_builds() {
        if !cfg!(windows) {
            assert_eq!(php_root_of(Path::new("/d/services/php/8.4/bin/php-fpm")), Path::new("/d/services/php/8.4"));
            assert_eq!(php_root_of(Path::new("/usr/sbin/php-fpm8.3")), Path::new("/usr"));
        }
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("8.4.27");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/php"), b"").unwrap();
        assert_eq!(is_legacy_static_build(&root), !cfg!(windows));
        std::fs::create_dir_all(root.join("ext")).unwrap();
        assert!(!is_legacy_static_build(&root));
    }

    #[test]
    fn zip_magic() {
        let d = tempfile::tempdir().unwrap();
        let (z, h) = (d.path().join("a.zip"), d.path().join("a.html"));
        std::fs::write(&z, zip_of(&[("x", b"y")])).unwrap();
        std::fs::write(&h, b"<html>").unwrap();
        assert!(is_zip_file(&z) && !is_zip_file(&h) && !is_zip_file(&d.path().join("none")));
    }

    #[test]
    fn every_hosted_build_is_a_mirrored_php_8_6_zip_of_an_offered_package() {
        let builds = builtin().build;
        let offered: Vec<String> = packages().into_iter().map(|p| p.pecl).collect();
        // Every package php.net builds for 8.5, minus mongodb (php.net has 8.6) and swoole
        // (no PHP 8.6 support upstream yet).
        assert_eq!(builds.len(), 29, "{}", builds.len());
        let mut seen = std::collections::BTreeSet::new();
        for b in &builds {
            assert!(offered.contains(&b.pecl), "{} is not in the package table", b.pecl);
            assert!(seen.insert(b.pecl.clone()), "{} is listed twice", b.pecl);
            assert_eq!((b.php.as_str(), b.toolset.as_str(), b.thread_safe), ("8.6", "vs18", false), "{}", b.pecl);
            assert_eq!(b.name, format!("php_{}-{}-8.6-nts-vs18-x64.zip", b.pecl, b.version.to_lowercase()));
            assert_eq!(b.mirror, format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/{}", b.name));
            assert!(b.sha256.len() == 64 && b.sha256.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)), "{}", b.pecl);
        }
        assert!(!seen.contains("mongodb") && !seen.contains("swoole"));
        // A package is either built for 8.6 or listed as having no build, never both.
        for n in builtin().no_build {
            for p in &n.pecl {
                assert!(offered.contains(p), "{p} is not in the package table");
                assert!(!builds.iter().any(|b| &b.pecl == p && b.php == n.php), "{p} has a build for {} and is listed as having none", n.php);
            }
        }
    }

    #[test]
    fn packages_with_no_build_for_php_8_6_are_marked_and_refused_up_front() {
        let b86 = build("8.6", false, "vs18");
        for p in ["swoole", "uopz", "gmagick"] {
            let m = no_build_message(p, &b86).unwrap_or_else(|| panic!("{p} has no 8.6 build"));
            assert!(m.starts_with(&format!("{p} is not available for PHP 8.6 yet")), "{m}");
        }
        assert_eq!(no_build_message("swoole", &build("8.5", false, "vs17")), None, "8.5 has one");
        assert_eq!(no_build_message("redis", &b86), None, "EnvKit builds redis for 8.6");
        let mut rows = vec![
            json!({ "peclName": "swoole", "dllPresent": false }),
            json!({ "peclName": "uopz", "dllPresent": true }),
            json!({ "peclName": "redis", "dllPresent": false }),
        ];
        mark_no_build(&mut rows, &b86);
        assert_eq!(rows[0]["unavailable"], json!({ "reason": "noBuild", "version": "8.6" }));
        assert!(rows[1].get("unavailable").is_none(), "a DLL already there stays usable");
        assert!(rows[2].get("unavailable").is_none());
        let mut rows85 = vec![json!({ "peclName": "swoole", "dllPresent": false })];
        mark_no_build(&mut rows85, &build("8.5", false, "vs17"));
        assert!(rows85[0].get("unavailable").is_none());
    }

    #[test]
    fn removing_a_package_never_takes_another_package_with_the_same_prefix() {
        let d = tempfile::tempdir().unwrap();
        let ext = d.path();
        for f in ["php_memcache.dll", "php_memcache.pdb", "php_memcached.dll", "php_ev.dll", "php_event.dll", "php_pdo_sqlsrv_85_nts_x64.dll", "php_sqlsrv.dll", "php_redis.dll", "php_oci8_19.dll", "php_oci8_12c.dll"] {
            std::fs::write(ext.join(f), f).unwrap();
        }
        remove_pecl_dlls(ext, "memcache");
        remove_pecl_dlls(ext, "ev");
        remove_pecl_dlls(ext, "pdo_sqlsrv");
        remove_pecl_dlls(ext, "oci8_19");
        let mut left: Vec<String> = std::fs::read_dir(ext).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["php_event.dll", "php_memcached.dll", "php_oci8_12c.dll", "php_redis.dll", "php_sqlsrv.dll"]);
    }

    #[test]
    fn a_hosted_build_that_can_not_be_downloaded_falls_back_to_php_net() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("php");
        std::fs::create_dir_all(&root).unwrap();
        let zip = zip_of(&[("php_redis.dll", b"php.net redis")]);
        let base = "https://down.example".to_string();
        // The mirror answers nothing; php.net's listing has a build for 8.6.
        let pages = Pages(vec![
            (format!("{base}/redis/"), listing(&["6.3.0/"])),
            (format!("{base}/redis/6.3.0/"), listing(&["php_redis-6.3.0-8.6-nts-vs18-x64.zip"])),
            (format!("{base}/redis/6.3.0/php_redis-6.3.0-8.6-nts-vs18-x64.zip"), zip),
        ]);
        let hosted = vec![HostedBuild { pecl: "redis".into(), php: "8.6".into(), thread_safe: false, toolset: "vs18".into(), version: "6.3.0".into(), name: "php_redis-6.3.0-8.6-nts-vs18-x64.zip".into(), sha256: "0".repeat(64), mirror: "https://mirror.test/gone.zip".into(), urls: vec![] }];
        let redis = packages().into_iter().find(|p| p.pecl == "redis").unwrap();
        assert!(fetch_pecl_with(&pages, std::slice::from_ref(&base), &hosted, &root, &root.join("php.exe"), &redis, &build("8.6", false, "vs18")).unwrap());
        assert_eq!(std::fs::read(root.join("ext").join("php_redis.dll")).unwrap(), b"php.net redis");
        // Neither works: both reasons.
        let root2 = tmp.path().join("php2");
        std::fs::create_dir_all(&root2).unwrap();
        let err = fetch_pecl_with(&Pages(vec![]), std::slice::from_ref(&base), &hosted, &root2, &root2.join("php.exe"), &redis, &build("8.6", false, "vs18")).unwrap_err();
        assert!(err.contains("mirror.test") && err.contains("php.net:"), "{err}");
    }

    #[test]
    fn a_hosted_build_matches_only_its_php_minor_thread_safety_and_toolset() {
        let builds = builtin().build;
        let b = hosted_build(&builds, "redis", &build("8.6", false, "vs18")).unwrap();
        assert_eq!(b.version, "6.3.0");
        assert!(hosted_build(&builds, "redis", &build("8.6", true, "vs18")).is_none(), "no thread-safe builds");
        assert!(hosted_build(&builds, "redis", &build("8.5", false, "vs17")).is_none(), "8.5 stays on php.net");
        assert!(hosted_build(&builds, "mongodb", &build("8.6", false, "vs18")).is_none(), "php.net builds mongodb for 8.6");
        assert_eq!(hosted_build(&builds, "xdebug", &build("8.6", false, "VS18")).unwrap().name, "php_xdebug-3.6.0alpha2-dev-8.6-nts-vs18-x64.zip");
    }

    #[test]
    fn a_hosted_build_is_installed_from_the_mirror_and_refused_when_its_checksum_differs() {
        use sha2::{Digest, Sha256};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("php");
        std::fs::create_dir_all(&root).unwrap();
        let zip = zip_of(&[("php_redis.dll", b"redis dll"), ("libextra.dll", b"runtime"), ("LICENSE", b"PHP License")]);
        let sha = format!("{:x}", Sha256::digest(&zip));
        let mirror = "https://mirror.test/services/php_redis-6.3.0-8.6-nts-vs18-x64.zip".to_string();
        let hosted = |sha: &str| {
            vec![HostedBuild { pecl: "redis".into(), php: "8.6".into(), thread_safe: false, toolset: "vs18".into(), version: "6.3.0".into(), name: "php_redis-6.3.0-8.6-nts-vs18-x64.zip".into(), sha256: sha.into(), mirror: mirror.clone(), urls: vec![] }]
        };
        // Only the mirror answers: the php.net listings must not be needed.
        let pages = Pages(vec![(mirror.clone(), zip.clone())]);
        let redis = packages().into_iter().find(|p| p.pecl == "redis").unwrap();
        let php = root.join("php.exe");
        let placed = fetch_pecl_with(&pages, &["https://down.example".into()], &hosted(&sha), &root, &php, &redis, &build("8.6", false, "vs18")).unwrap();
        assert!(placed);
        assert_eq!(std::fs::read(root.join("ext").join("php_redis.dll")).unwrap(), b"redis dll");
        assert_eq!(std::fs::read(root.join("libextra.dll")).unwrap(), b"runtime", "libraries go next to php.exe");

        let root2 = tmp.path().join("php2");
        std::fs::create_dir_all(&root2).unwrap();
        let err = fetch_pecl_with(&pages, &[], &hosted(&"0".repeat(64)), &root2, &root2.join("php.exe"), &redis, &build("8.6", false, "vs18")).unwrap_err();
        assert!(err.to_lowercase().contains("sha256") || err.to_lowercase().contains("checksum"), "{err}");
        assert!(!root2.join("ext").join("php_redis.dll").exists(), "nothing is placed from a zip that failed its checksum");

        // Another PHP minor still walks the php.net listings.
        let err = fetch_pecl_with(&pages, &["https://down.example".into()], &hosted(&sha), &root2, &root2.join("php.exe"), &redis, &build("8.5", false, "vs17")).unwrap_err();
        assert!(err.contains("down.example"), "{err}");
    }
}
