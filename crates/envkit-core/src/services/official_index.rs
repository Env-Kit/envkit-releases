//! Service versions straight from the upstream's own release index: a service with an official binary index offers its new releases without an
//! EnvKit release or a catalog publish.
//!
//! Each service is an [`Adapter`]: where its index is, which of its releases EnvKit lists, the
//! file of each release for each platform, and where its checksums are. Node.js is the first
//! ([`Node`]: `https://nodejs.org/dist/index.json` and each version's `SHASUMS256.txt`); Go
//! (`go.dev/dl/?mode=json&include=all`), Rust, MongoDB, MySQL and PHP for Windows
//! (`windows.php.net/downloads/releases/releases.json`) fit the same shape.
//!
//! How it runs:
//! - The daemon reads the kept index at start (`<data>/cache/official-<id>-index.json`, plus the
//!   checksums it took for the listed versions, `official-<id>-sums.json`), then fetches it in the
//!   background when the kept one is 6 hours old or more (20 minutes after a failure). Offline,
//!   a bad answer or no cache: the last good cache stands, else only the built-in and remote
//!   catalogs. Nothing here blocks startup.
//! - The listed versions are ADDED to the catalog (`installer::catalog`): a version the built-in or
//!   remote catalog already has keeps its entry (its mirror, its pinned checksum). The default an
//!   Install picks without a version never comes from here (`installer::find`).
//! - Every listed file carries the sha256 from the upstream's checksum file, fetched over TLS from
//!   the upstream before the version is listed; a typed version ([`resolve_typed`]) fetches it
//!   before the install. No checksum, no install.
//! - Download order for these services is the upstream first, then EnvKit's mirror when it has
//!   the same file (`Artifact::candidates`, [`official_first`]).
//!
//! The URLs are always built from the adapter's fixed base and a version checked to be plain
//! numbers, never read from the cache, so an edited cache file can at most make a checksum fail.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use crate::services::installer::{Artifact, Format};

const REFRESH: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY: Duration = Duration::from_secs(20 * 60);
/// nodejs.org's index.json is ~350 KB.
const MAX_INDEX_BYTES: u64 = 16 * 1024 * 1024;
/// A SHASUMS256.txt is ~5 KB.
const MAX_SUMS_BYTES: u64 = 1024 * 1024;

/// One release in an upstream index.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// Plain numbers (`24.23.0`), no `v`.
    pub version: String,
    /// The upstream's own names for the builds it has (Node: `win-x64-zip`, `osx-arm64-tar`…).
    pub files: Vec<String>,
    /// A long-term-support release (Node: `lts` is a codename).
    pub lts: bool,
}

/// One platform's download of a release.
#[derive(Debug, Clone, PartialEq)]
pub struct PlatformFile {
    pub os: &'static str,
    pub arch: &'static str,
    pub format: Format,
    /// The file name, as the checksum file lists it.
    pub name: String,
}

/// A service whose releases come from its official index.
pub trait Adapter: Send + Sync {
    /// The catalog id (`nodejs`).
    fn id(&self) -> &'static str;
    /// For messages (`Node.js`).
    fn label(&self) -> &'static str;
    /// The download base the index, checksums and files live under.
    fn base(&self) -> &'static str;
    fn index_url(&self, base: &str) -> String;
    /// Every final release in the index (prereleases and unparsable entries left out).
    fn parse_index(&self, bytes: &[u8]) -> Result<Vec<Release>, String>;
    /// The releases EnvKit lists, lowest first. `from_major`: the lowest line the build offers.
    fn select(&self, releases: &[Release], from_major: u64) -> Vec<Release>;
    /// A release's files for the platforms EnvKit supports (only those the index says exist).
    fn files(&self, r: &Release) -> Vec<PlatformFile>;
    fn file_url(&self, base: &str, version: &str, name: &str) -> String;
    fn checksums_url(&self, base: &str, version: &str) -> String;
    /// `file name -> sha256` (lowercase hex).
    fn parse_checksums(&self, text: &str) -> BTreeMap<String, String> {
        parse_sha256sums(text)
    }
}

/// The adapters this build has.
pub fn adapters() -> &'static [&'static dyn Adapter] {
    &[&Node]
}

fn adapter(id: &str) -> Option<&'static dyn Adapter> {
    adapters().iter().copied().find(|a| a.id() == id)
}

/// Downloads for `id` go to the upstream first, the mirror second.
pub fn official_first(id: &str) -> bool {
    adapter(id).is_some()
}

/// Does `id` take a typed version from its official index?
pub fn has_index(id: &str) -> bool {
    adapter(id).is_some()
}

// ---------------------------------------------------------------- Node.js

/// Node.js from nodejs.org. Lines listed: every major from the build's lowest offered line up
/// that has an LTS release, plus the newest even major (the Current line before it turns LTS).
/// Odd majors and prereleases (`27.0.0-alpha…`) are left out. The newest patch of each line.
pub struct Node;

/// The newest releases listed per line.
const NODE_PER_LINE: usize = 1;

impl Adapter for Node {
    fn id(&self) -> &'static str {
        "nodejs"
    }
    fn label(&self) -> &'static str {
        "Node.js"
    }
    fn base(&self) -> &'static str {
        "https://nodejs.org/dist"
    }
    fn index_url(&self, base: &str) -> String {
        format!("{base}/index.json")
    }
    fn parse_index(&self, bytes: &[u8]) -> Result<Vec<Release>, String> {
        let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| format!("index.json does not parse: {e}"))?;
        let list = v.as_array().ok_or("index.json is not a list")?;
        let out: Vec<Release> = list
            .iter()
            .filter_map(|e| {
                let version = plain_version(e["version"].as_str()?.strip_prefix('v')?)?;
                let files = e["files"].as_array()?.iter().filter_map(|f| f.as_str().map(str::to_string)).collect();
                let lts = e["lts"].as_str().is_some_and(|s| !s.is_empty()) || e["lts"].as_bool() == Some(true);
                Some(Release { version, files, lts })
            })
            .collect();
        if out.is_empty() {
            return Err("index.json lists no releases".into());
        }
        Ok(out)
    }
    fn select(&self, releases: &[Release], from_major: u64) -> Vec<Release> {
        let major = |r: &Release| -> u64 { r.version.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(0) };
        let newest_even = releases.iter().map(major).filter(|m| m % 2 == 0).max();
        let mut lines: BTreeMap<u64, Vec<&Release>> = BTreeMap::new();
        for r in releases.iter().filter(|r| major(r) >= from_major) {
            lines.entry(major(r)).or_default().push(r);
        }
        let mut out = vec![];
        for (m, mut rs) in lines {
            let lts = rs.iter().any(|r| r.lts);
            if !(lts || Some(m) == newest_even) {
                continue;
            }
            rs.sort_by_key(|r| crate::services::installer::numeric_key(&r.version));
            let start = rs.len().saturating_sub(NODE_PER_LINE);
            out.extend(rs[start..].iter().map(|r| (*r).clone()));
        }
        out
    }
    fn files(&self, r: &Release) -> Vec<PlatformFile> {
        // The index's build names → the archive EnvKit installs (the same formats as the
        // built-in catalog's Node entries: the root folder `node-v<v>-<platform>/`).
        const MAP: &[(&str, &str, &str, Format, &str)] = &[
            ("win-x64-zip", "windows", "x86_64", Format::Zip, "win-x64.zip"),
            ("osx-arm64-tar", "macos", "aarch64", Format::TarGz, "darwin-arm64.tar.gz"),
            ("linux-x64", "linux", "x86_64", Format::TarGz, "linux-x64.tar.gz"),
            ("linux-arm64", "linux", "aarch64", Format::TarGz, "linux-arm64.tar.gz"),
        ];
        MAP.iter()
            .filter(|(key, ..)| r.files.iter().any(|f| f == key))
            .map(|(_, os, arch, format, suffix)| PlatformFile { os, arch, format: *format, name: format!("node-v{}-{suffix}", r.version) })
            .collect()
    }
    fn file_url(&self, base: &str, version: &str, name: &str) -> String {
        format!("{base}/v{version}/{name}")
    }
    fn checksums_url(&self, base: &str, version: &str) -> String {
        format!("{base}/v{version}/SHASUMS256.txt")
    }
}

// ---------------------------------------------------------------- shared

/// `1.2.3` only (each part digits, no leading junk): what goes into a URL.
fn plain_version(v: &str) -> Option<String> {
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()));
    ok.then(|| v.to_string())
}

/// A `sha256sum` listing: `<hex>  <name>` (or `<hex> *<name>`) per line.
pub fn parse_sha256sums(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(hex), Some(name)) = (it.next(), it.next()) else { continue };
        if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            out.insert(name.trim_start_matches('*').to_string(), hex.to_ascii_lowercase());
        }
    }
    out
}

/// version → (file name → sha256), for the listed versions.
pub type Sums = BTreeMap<String, BTreeMap<String, String>>;

/// What is listed for one adapter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub artifacts: Vec<Artifact>,
    pub releases: Vec<Release>,
}

/// The catalog entries for `selected`, every platform whose file has a checksum.
pub fn artifacts_for(a: &dyn Adapter, base: &str, selected: &[Release], sums: &Sums) -> Vec<Artifact> {
    let mut out = vec![];
    for r in selected {
        let Some(have) = sums.get(&r.version) else { continue };
        for f in a.files(r) {
            let Some(sha) = have.get(&f.name).filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())) else { continue };
            out.push(Artifact {
                id: a.id().into(),
                version: r.version.clone(),
                os: f.os.into(),
                arch: f.arch.into(),
                format: f.format,
                sha256: sha.to_ascii_lowercase(),
                mirror: String::new(),
                urls: vec![a.file_url(base, &r.version, &f.name)],
            });
        }
    }
    out
}

/// The lowest major line the build's own catalog offers for `id` (the floor for new lines).
fn from_major(id: &str) -> u64 {
    crate::services::installer::builtin_versions(id).iter().filter_map(|v| v.split('.').next()?.parse::<u64>().ok()).min().unwrap_or(0)
}

static STATE: RwLock<BTreeMap<&'static str, Arc<Snapshot>>> = RwLock::new(BTreeMap::new());

fn current(id: &str) -> Option<Arc<Snapshot>> {
    STATE.read().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
}

fn set(id: &'static str, s: Snapshot) {
    STATE.write().unwrap_or_else(|e| e.into_inner()).insert(id, Arc::new(s));
}

/// The listed entries the other catalogs lack (same id, version, OS and architecture), lowest
/// version first per service.
pub fn extra_artifacts(known: &[Artifact]) -> Vec<Artifact> {
    let mut out: Vec<Artifact> = vec![];
    for a in adapters() {
        if let Some(s) = current(a.id()) {
            out.extend(extras(known, &s.artifacts));
        }
    }
    out
}

/// [`extra_artifacts`] for given entries.
pub fn extras(known: &[Artifact], listed: &[Artifact]) -> Vec<Artifact> {
    let same = |a: &Artifact, b: &Artifact| a.id == b.id && a.version == b.version && a.os == b.os && a.arch == b.arch;
    let mut out: Vec<Artifact> = vec![];
    for a in listed {
        if !known.iter().any(|k| same(k, a)) && !out.iter().any(|o| same(o, a)) {
            out.push(a.clone());
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| crate::services::installer::numeric_key(&a.version).cmp(&crate::services::installer::numeric_key(&b.version))));
    out
}

fn cache_paths(data: &Path, id: &str) -> (PathBuf, PathBuf) {
    let dir = data.join("cache");
    (dir.join(format!("official-{id}-index.json")), dir.join(format!("official-{id}-sums.json")))
}

fn read_sums(path: &Path) -> Sums {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The kept index and checksums, as a snapshot.
pub fn read_cache(data: &Path, a: &dyn Adapter, base: &str) -> Result<Snapshot, String> {
    let (index, sums) = cache_paths(data, a.id());
    let bytes = std::fs::read(&index).map_err(|e| e.to_string())?;
    let releases = a.parse_index(&bytes)?;
    let selected = a.select(&releases, from_major(a.id()));
    Ok(Snapshot { artifacts: artifacts_for(a, base, &selected, &read_sums(&sums)), releases })
}

/// How long the kept index is still fresh (None = fetch now).
fn fresh_for(data: &Path, id: &str) -> Option<Duration> {
    let modified = std::fs::metadata(cache_paths(data, id).0).and_then(|m| m.modified()).ok()?;
    let age = SystemTime::now().duration_since(modified).unwrap_or_default();
    REFRESH.checked_sub(age).filter(|d| !d.is_zero())
}

fn get(url: &str, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let agent = crate::base::http_client::builder(url)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent(&format!("EnvKit/{}", crate::base::broker_protocol::app_version()))
        .build();
    let resp = match agent.get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => return Err(format!("{url}: HTTP {code}")),
        Err(e) => return Err(format!("{url}: {e}")),
    };
    let mut bytes = Vec::new();
    resp.into_reader().take(max + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(format!("{url}: the answer is too large"));
    }
    Ok(bytes)
}

/// The checksums of `version`'s platform files, from the upstream's checksum file.
fn fetch_sums(a: &dyn Adapter, base: &str, r: &Release) -> Result<BTreeMap<String, String>, String> {
    let text = String::from_utf8(get(&a.checksums_url(base, &r.version), MAX_SUMS_BYTES)?).map_err(|_| "the checksum file is not text".to_string())?;
    let all = a.parse_checksums(&text);
    let wanted: Vec<String> = a.files(r).into_iter().map(|f| f.name).collect();
    Ok(all.into_iter().filter(|(name, _)| wanted.contains(name)).collect())
}

/// Fetches the index and the checksums of newly listed versions, keeps both in `<data>/cache`.
/// A version whose checksums could not be fetched is left out (and the answer is an error, so
/// the next try comes sooner); the others are listed.
pub fn refresh_with(data: &Path, a: &dyn Adapter, base: &str) -> Result<Snapshot, (Option<Snapshot>, String)> {
    let bytes = get(&a.index_url(base), MAX_INDEX_BYTES).map_err(|e| (None, e))?;
    let releases = a.parse_index(&bytes).map_err(|e| (None, e))?;
    let selected = a.select(&releases, from_major(a.id()));
    let (index_path, sums_path) = cache_paths(data, a.id());
    let kept = read_sums(&sums_path);
    let mut sums = Sums::new();
    let mut failed = vec![];
    for r in &selected {
        match kept.get(&r.version).filter(|m| !m.is_empty()) {
            Some(m) => {
                sums.insert(r.version.clone(), m.clone());
            }
            None => match fetch_sums(a, base, r) {
                Ok(m) => {
                    sums.insert(r.version.clone(), m);
                }
                Err(e) => failed.push(format!("{} {}: {e}", a.label(), r.version)),
            },
        }
    }
    if let Some(dir) = index_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| (None, e.to_string()))?;
    }
    // The checksums first; the index's time is when the next fetch is due.
    let json = serde_json::to_vec_pretty(&sums).map_err(|e| (None, e.to_string()))?;
    crate::base::atomic::write_atomic(&sums_path, &json).map_err(|e| (None, e.to_string()))?;
    crate::base::atomic::write_atomic(&index_path, &bytes).map_err(|e| (None, e.to_string()))?;
    let snap = Snapshot { artifacts: artifacts_for(a, base, &selected, &sums), releases };
    if failed.is_empty() {
        Ok(snap)
    } else {
        Err((Some(snap), failed.join("; ")))
    }
}

fn base_for(a: &dyn Adapter) -> String {
    // Test seam (debug and test-seams builds): ENVKIT_OFFICIAL_BASE_<ID> points an adapter at a
    // fixture server.
    let seam = crate::base::seams::var_os(&format!("ENVKIT_OFFICIAL_BASE_{}", a.id().to_ascii_uppercase()));
    seam.map(|u| u.to_string_lossy().trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty()).unwrap_or_else(|| a.base().to_string())
}

/// The kept indexes into use (daemon start).
pub fn load_cached(data: &Path) {
    for a in adapters() {
        match read_cache(data, *a, &base_for(*a)) {
            Ok(s) => {
                tracing::info!(id = a.id(), listed = s.artifacts.len(), "official index loaded from cache");
                set(a.id(), s);
            }
            Err(e) if cache_paths(data, a.id()).0.exists() => tracing::warn!("ignoring the kept {} index: {e}", a.label()),
            Err(_) => {}
        }
    }
}

/// Fetches every adapter's index now (Ok = all fetched in full).
pub fn refresh(data: &Path) -> Result<(), String> {
    let mut errors = vec![];
    for a in adapters() {
        match refresh_with(data, *a, &base_for(*a)) {
            Ok(s) => {
                tracing::info!(id = a.id(), listed = s.artifacts.len(), "official index refreshed");
                set(a.id(), s);
            }
            Err((partial, e)) => {
                if let Some(s) = partial {
                    set(a.id(), s);
                }
                errors.push(e);
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// At daemon start, after the engine set the HTTP settings (proxy, extra CA): the kept indexes
/// now, then a fetch when the kept one is 6 hours old (at most every 6 hours; 20 minutes after a
/// failure), in the background.
pub fn spawn_background(data: &Path) {
    load_cached(data);
    let data = data.to_path_buf();
    let _ = std::thread::Builder::new().name("official-index".into()).spawn(move || loop {
        let wait_fresh = adapters().iter().filter_map(|a| fresh_for(&data, a.id())).min();
        let all_fresh = adapters().iter().all(|a| fresh_for(&data, a.id()).is_some());
        let wait = if all_fresh {
            wait_fresh.unwrap_or(REFRESH)
        } else {
            match refresh(&data) {
                Ok(()) => REFRESH,
                Err(e) => {
                    tracing::info!("official index not refreshed: {e}");
                    RETRY
                }
            }
        };
        std::thread::sleep(wait);
    });
}

/// A version of `id` its index has but nothing lists (`envkit install nodejs 22.12.0`): its file
/// for this machine, the checksum fetched from the upstream now. Blocking.
pub fn resolve_typed(data: Option<&Path>, id: &str, version: &str) -> Result<Artifact, String> {
    let a = adapter(id).ok_or_else(|| format!("{id} has no official index"))?;
    let base = base_for(a);
    resolve_typed_with(a, &base, data, version, std::env::consts::OS, std::env::consts::ARCH)
}

/// [`resolve_typed`] for a given adapter, base and platform.
pub fn resolve_typed_with(a: &dyn Adapter, base: &str, data: Option<&Path>, version: &str, os: &str, arch: &str) -> Result<Artifact, String> {
    let v = plain_version(version.trim().trim_start_matches(['v', 'V'])).ok_or_else(|| format!("{version:?} is not a {} version number (like 22.12.0)", a.label()))?;
    // The index in use, else the kept one, else a fetch now.
    let releases = match current(a.id()).map(|s| s.releases.clone()).filter(|r| !r.is_empty()) {
        Some(r) => r,
        None => match data.map(|d| cache_paths(d, a.id()).0).and_then(|p| std::fs::read(p).ok()).and_then(|b| a.parse_index(&b).ok()) {
            Some(r) => r,
            None => a.parse_index(&get(&a.index_url(base), MAX_INDEX_BYTES).map_err(|e| format!("can't read the {} release list ({e})", a.label()))?)?,
        },
    };
    let r = releases.iter().find(|r| r.version == v).ok_or_else(|| format!("{} {v} is not a release on {}", a.label(), host(base)))?;
    let f = a.files(r).into_iter().find(|f| f.os == os && f.arch == arch).ok_or_else(|| format!("{} {v} has no download for {os} {arch}", a.label()))?;
    let sums = fetch_sums(a, base, r).map_err(|e| format!("can't read the checksums of {} {v} ({e})", a.label()))?;
    let sha = sums.get(&f.name).cloned().ok_or_else(|| format!("{} {v}: {} is not in its checksum file, so EnvKit can't check the download", a.label(), f.name))?;
    Ok(Artifact { id: a.id().into(), version: v.clone(), os: f.os.into(), arch: f.arch.into(), format: f.format, sha256: sha, mirror: String::new(), urls: vec![a.file_url(base, &v, &f.name)] })
}

fn host(base: &str) -> &str {
    base.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from the real nodejs.org/dist/index.json: newest first, a prerelease
    /// on top, odd majors, an LTS line below the floor.
    const INDEX: &str = include_str!("../../tests/fixtures/official-index/node-index.json");
    /// The real SHASUMS256.txt of v24.23.0 (platform lines kept).
    const SUMS_24: &str = include_str!("../../tests/fixtures/official-index/node-v24.23.0-SHASUMS256.txt");

    fn releases() -> Vec<Release> {
        Node.parse_index(INDEX.as_bytes()).unwrap()
    }

    fn versions(rs: &[Release]) -> Vec<&str> {
        rs.iter().map(|r| r.version.as_str()).collect()
    }

    #[test]
    fn index_parses_final_releases_only() {
        let rs = releases();
        assert!(!rs.iter().any(|r| r.version.contains('-')), "the 27 alpha is left out");
        let r = rs.iter().find(|r| r.version == "24.23.0").unwrap();
        assert!(r.lts && r.files.iter().any(|f| f == "win-x64-zip"));
        assert!(!rs.iter().find(|r| r.version == "25.9.0").unwrap().lts);
        assert!(Node.parse_index(b"[]").is_err());
        assert!(Node.parse_index(b"{\"no\":1}").is_err());
    }

    #[test]
    fn newest_patch_of_each_lts_or_current_line_from_the_floor() {
        // Floor 20: 20/22/24/26 (LTS), not 21/23/25 (odd), not 18 (below the floor).
        assert_eq!(versions(&Node.select(&releases(), 20)), ["20.20.2", "22.23.5", "24.23.0", "26.14.0"]);
        assert_eq!(versions(&Node.select(&releases(), 18)), ["18.20.8", "20.20.2", "22.23.5", "24.23.0", "26.14.0"]);
        // A new even major still Current (not LTS yet) is listed; an odd one is not.
        let mut rs = releases();
        rs.push(Release { version: "28.0.0".into(), files: vec!["win-x64-zip".into()], lts: false });
        rs.push(Release { version: "27.3.0".into(), files: vec!["win-x64-zip".into()], lts: false });
        assert_eq!(versions(&Node.select(&rs, 20)).last(), Some(&"28.0.0"));
        assert!(!versions(&Node.select(&rs, 20)).contains(&"27.3.0"));
        // Once 28 is out, 26 stays (it is LTS), and an older Current even major without LTS
        // would not (none here).
    }

    #[test]
    fn platform_files_follow_the_catalog_formats() {
        let r = releases().into_iter().find(|r| r.version == "24.23.0").unwrap();
        let got: Vec<(&str, &str, Format, String)> = Node.files(&r).into_iter().map(|f| (f.os, f.arch, f.format, f.name)).collect();
        assert_eq!(
            got,
            [
                ("windows", "x86_64", Format::Zip, "node-v24.23.0-win-x64.zip".to_string()),
                ("macos", "aarch64", Format::TarGz, "node-v24.23.0-darwin-arm64.tar.gz".to_string()),
                ("linux", "x86_64", Format::TarGz, "node-v24.23.0-linux-x64.tar.gz".to_string()),
                ("linux", "aarch64", Format::TarGz, "node-v24.23.0-linux-arm64.tar.gz".to_string()),
            ]
        );
        // A build the index doesn't list is not offered.
        let none = Release { version: "1.2.3".into(), files: vec!["src".into()], lts: true };
        assert!(Node.files(&none).is_empty());
    }

    #[test]
    fn checksum_files_parse() {
        let s = parse_sha256sums(SUMS_24);
        assert_eq!(s.get("node-v24.23.0-win-x64.zip").map(|h| h.len()), Some(64));
        let t = parse_sha256sums("ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789 *bin.zip\nshort  x\n\n   \nzz  y\n");
        assert_eq!(t.len(), 1);
        assert_eq!(t["bin.zip"], "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789");
    }

    #[test]
    fn artifacts_need_a_checksum_and_keep_known_entries() {
        let rs = releases();
        let sel: Vec<Release> = rs.iter().filter(|r| r.version == "24.23.0").cloned().collect();
        let mut sums = Sums::new();
        sums.insert("24.23.0".into(), parse_sha256sums(SUMS_24).into_iter().filter(|(n, _)| !n.contains("linux-arm64")).collect());
        let arts = artifacts_for(&Node, "https://nodejs.org/dist", &sel, &sums);
        assert_eq!(arts.len(), 3, "linux arm64 has no checksum: not listed");
        let win = arts.iter().find(|a| a.os == "windows").unwrap();
        assert_eq!(win.urls, ["https://nodejs.org/dist/v24.23.0/node-v24.23.0-win-x64.zip"]);
        assert_eq!(win.sha256, parse_sha256sums(SUMS_24)["node-v24.23.0-win-x64.zip"]);
        assert!(win.mirror.is_empty());
        // No checksums for the version at all: nothing.
        assert!(artifacts_for(&Node, "https://nodejs.org/dist", &sel, &Sums::new()).is_empty());
        // A version a catalog already has keeps the catalog's entry (its mirror and checksum).
        let mut known = win.clone();
        known.sha256 = "f".repeat(64);
        known.mirror = "https://github.com/Env-Kit/envkit-releases/releases/download/services/nodejs-24.23.0.zip".into();
        let extra = extras(&[known], &arts);
        assert_eq!(extra.len(), 2);
        assert!(!extra.iter().any(|a| a.os == "windows"));
    }

    #[test]
    fn listed_versions_join_the_catalog_in_order_and_never_move_the_default() {
        // What catalog() does with a snapshot: the build's entries, then the listed ones merged
        // by version (installer::merge_in_order).
        let builtin: Vec<Artifact> = crate::services::installer::catalog().into_iter().filter(|a| a.id == "nodejs").collect();
        let default_before = builtin.iter().rfind(|a| a.os == "windows").unwrap().version.clone();
        let mut sums = Sums::new();
        for v in ["20.20.2", "22.23.5", "24.23.0", "26.14.0"] {
            sums.insert(v.into(), parse_sha256sums(&sums_for(v)));
        }
        let listed = artifacts_for(&Node, Node.base(), &Node.select(&releases(), from_major("nodejs")), &sums);
        let mut all = builtin.clone();
        crate::services::installer::merge_in_order(&mut all, extras(&builtin, &listed));
        let win: Vec<&str> = all.iter().filter(|a| a.os == "windows").map(|a| a.version.as_str()).collect();
        let mut sorted = win.clone();
        sorted.sort_by_key(|v| crate::services::installer::numeric_key(v));
        assert_eq!(win, sorted, "lowest first");
        for v in ["20.20.2", "22.23.5", "24.23.0", "26.14.0", "26.4.0"] {
            assert!(win.contains(&v), "{v} in {win:?}");
        }
        // installer::find takes the build's own last entry, not the newest listed.
        assert_eq!(builtin.iter().rfind(|a| a.os == "windows").unwrap().version, default_before);
        assert_eq!(from_major("nodejs"), 20);
    }

    #[test]
    fn upstream_first_then_mirror_for_official_services() {
        let mut a = Artifact {
            id: "nodejs".into(),
            version: "24.10.0".into(),
            os: "windows".into(),
            arch: "x86_64".into(),
            format: Format::Zip,
            sha256: "a".repeat(64),
            mirror: "https://github.com/Env-Kit/envkit-releases/releases/download/services/nodejs-24.10.0.zip".into(),
            urls: vec!["https://nodejs.org/dist/v24.10.0/node-v24.10.0-win-x64.zip".into()],
        };
        assert_eq!(a.candidates(), [a.urls[0].as_str(), a.mirror.as_str()]);
        // Only mirrored (26.2.0 on Windows): the mirror.
        a.urls.clear();
        assert_eq!(a.candidates(), [a.mirror.as_str()]);
        // Any other service: the mirror first, as before.
        a.id = "mailpit".into();
        a.urls = vec!["https://up.example/x.zip".into()];
        assert_eq!(a.candidates()[0], a.mirror);
    }

    /// A tiny HTTP server answering `path -> body` (404 otherwise) until dropped.
    fn serve(routes: Vec<(String, Vec<u8>)>) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let found = routes.iter().find(|(p, _)| *p == path);
                let (status, body) = found.map(|(_, b)| ("200 OK", b.clone())).unwrap_or(("404 Not Found", vec![]));
                let _ = write!(stream, "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{addr}/dist")
    }

    fn sums_for(v: &str) -> String {
        SUMS_24.replace("24.23.0", v)
    }

    #[test]
    fn refresh_keeps_a_cache_and_falls_back_to_it() {
        let data = tempfile::tempdir().unwrap();
        // Every listed line has its checksums.
        let mut routes = vec![("/dist/index.json".to_string(), INDEX.as_bytes().to_vec())];
        for v in ["20.20.2", "22.23.5", "24.23.0", "26.14.0"] {
            routes.push((format!("/dist/v{v}/SHASUMS256.txt"), sums_for(v).into_bytes()));
        }
        let base = serve(routes);
        let snap = refresh_with(data.path(), &Node, &base).unwrap();
        let win: Vec<&str> = snap.artifacts.iter().filter(|a| a.os == "windows").map(|a| a.version.as_str()).collect();
        assert_eq!(win, ["20.20.2", "22.23.5", "24.23.0", "26.14.0"]);
        assert!(fresh_for(data.path(), "nodejs").is_some());
        // Read back from the cache (offline): the same entries.
        assert_eq!(read_cache(data.path(), &Node, &base).unwrap(), snap);
        // The upstream down: an error, and the cache still answers.
        let down = serve(vec![]);
        assert!(refresh_with(data.path(), &Node, &down).is_err());
        assert_eq!(read_cache(data.path(), &Node, &base).unwrap().artifacts, snap.artifacts);
        // A broken index: refused, the cache untouched.
        let bad = serve(vec![("/dist/index.json".into(), b"<html>".to_vec())]);
        assert!(refresh_with(data.path(), &Node, &bad).is_err());
        assert_eq!(read_cache(data.path(), &Node, &base).unwrap().artifacts, snap.artifacts);
        // Kept checksums are reused: a server with only the index still lists all four.
        let only_index = serve(vec![("/dist/index.json".into(), INDEX.as_bytes().to_vec())]);
        assert_eq!(refresh_with(data.path(), &Node, &only_index).unwrap().artifacts.len(), snap.artifacts.len());
    }

    #[test]
    fn a_version_without_checksums_is_left_out_and_retried() {
        let data = tempfile::tempdir().unwrap();
        let mut routes = vec![("/dist/index.json".to_string(), INDEX.as_bytes().to_vec())];
        for v in ["20.20.2", "22.23.5", "24.23.0"] {
            routes.push((format!("/dist/v{v}/SHASUMS256.txt"), sums_for(v).into_bytes()));
        }
        let (partial, err) = refresh_with(data.path(), &Node, &serve(routes)).unwrap_err();
        assert!(err.contains("26.14.0"), "{err}");
        let listed: Vec<String> = partial.unwrap().artifacts.into_iter().filter(|a| a.os == "linux" && a.arch == "x86_64").map(|a| a.version).collect();
        assert_eq!(listed, ["20.20.2", "22.23.5", "24.23.0"]);
    }

    #[test]
    fn typed_versions_take_their_checksum_before_install() {
        let data = tempfile::tempdir().unwrap();
        let base = serve(vec![("/dist/index.json".to_string(), INDEX.as_bytes().to_vec()), ("/dist/v22.22.0/SHASUMS256.txt".into(), sums_for("22.22.0").into_bytes())]);
        let a = resolve_typed_with(&Node, &base, Some(data.path()), "v22.22.0", "windows", "x86_64").unwrap();
        assert_eq!(a.urls, [format!("{base}/v22.22.0/node-v22.22.0-win-x64.zip")]);
        assert_eq!(a.sha256, parse_sha256sums(&sums_for("22.22.0"))["node-v22.22.0-win-x64.zip"]);
        // Not a release; no checksum file; not a version.
        assert!(resolve_typed_with(&Node, &base, Some(data.path()), "22.99.0", "windows", "x86_64").unwrap_err().contains("not a release"));
        assert!(resolve_typed_with(&Node, &base, Some(data.path()), "22.21.0", "windows", "x86_64").unwrap_err().contains("checksums"));
        for bad in ["latest", "22", "22.1.0/../x", "27.0.0-alpha.0.2.0"] {
            assert!(resolve_typed_with(&Node, &base, Some(data.path()), bad, "windows", "x86_64").is_err(), "{bad}");
        }
    }

    /// Network: the live nodejs.org index and checksums. `cargo test -p envkit-core --lib
    /// official_index -- --ignored --nocapture live_node_index`.
    #[test]
    #[ignore]
    fn live_node_index() {
        let data = tempfile::tempdir().unwrap();
        let snap = refresh_with(data.path(), &Node, Node.base()).map_err(|(_, e)| e).unwrap();
        for a in &snap.artifacts {
            println!("{} {} {}/{} {} {}", a.id, a.version, a.os, a.arch, a.sha256, a.urls[0]);
        }
        assert!(snap.artifacts.iter().any(|a| a.os == "windows"));
    }
}
