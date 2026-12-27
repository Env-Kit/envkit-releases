//! Downloads a service archive, checks its sha256, extracts it and makes it the active one.
//!
//! Layout, the Electron app's own: `<data>/services/<id>/<version>/…`, and the active
//! version of each service recorded in `<data>/services/manifest.json` as
//! `{ "<id>": { "version", "path", "installedAt" } }` (src/bundled/registry.ts). A manifest
//! points at `{active:<id>}/<bin>`. No link is made in the service folder: Electron lists
//! every folder there (following links) as an installed version.
//! Every step works in a temp folder next to the target; a failed download, a wrong
//! checksum or a bad archive leaves the existing install exactly as it was.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::base::paths::DataDir;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Artifact {
    pub id: String,
    pub version: String,
    /// `std::env::consts::OS` of the build it is for.
    #[serde(default = "linux")]
    pub os: String,
    pub arch: String,
    pub format: Format,
    pub sha256: String,
    #[serde(default)]
    pub mirror: String,
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
pub enum Format {
    #[serde(rename = "tar.gz")]
    TarGz,
    #[serde(rename = "tar.xz")]
    TarXz,
    /// A single executable, saved under the artifact id.
    #[serde(rename = "raw")]
    Raw,
    #[serde(rename = "zip")]
    Zip,
}

fn linux() -> String {
    "linux".into()
}

#[derive(Deserialize, Default)]
struct CatalogFile {
    artifact: Vec<Artifact>,
    /// Typed versions (remote_catalog.rs): services whose downloads are GitHub release files.
    #[serde(default)]
    template: Vec<crate::services::remote_catalog::Template>,
}

/// The built-in catalog file. It is compiled in and a test parses it, so an error here means
/// a broken build: logged, and nothing is offered for download.
fn builtin() -> &'static CatalogFile {
    // Parsed once: the status poll asks for it a dozen times (every runtime card's find and
    // offered_versions), and the built-in file never changes while the daemon runs.
    static CATALOG: std::sync::OnceLock<CatalogFile> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| match toml::from_str::<CatalogFile>(include_str!("../../catalog.toml")) {
        Ok(f) => f,
        Err(e) => {
            tracing::error!("built-in catalog.toml does not parse: {e}");
            CatalogFile::default()
        }
    })
}

/// The build's own URL templates for typed versions.
pub fn builtin_templates() -> Vec<crate::services::remote_catalog::Template> {
    builtin().template.clone()
}

/// The versions of `id` the build's own catalog lists (any platform).
pub(crate) fn builtin_versions(id: &str) -> Vec<String> {
    builtin().artifact.iter().filter(|a| a.id == id).map(|a| a.version.clone()).collect()
}

/// Every downloadable version: the built-in catalog, then what the signed remote catalog adds
/// (remote_catalog.rs), then what a service's official release index lists (official_index.rs).
/// Neither ever replaces an entry already there.
pub fn catalog() -> Vec<Artifact> {
    // A test hook's entries go first: never the default (the build's last entry).
    let mut all = gate_min_macos(test_extra_artifacts(), macos_major());
    all.extend(gate_min_macos(builtin().artifact.clone(), macos_major()));
    let extra = gate_min_macos(crate::services::remote_catalog::extra_artifacts(&all), macos_major());
    merge_in_order(&mut all, extra);
    let official = crate::services::official_index::extra_artifacts(&all);
    merge_in_order(&mut all, official);
    all
}

/// A macOS download that needs a newer macOS than the app's oldest (12) is listed with
/// `os = "macos<major>"`, e.g. EDB's PostgreSQL 18.7 (minos 13.0) as `macos13`. Builds before
/// this one compare `os` with "macos" and never see such an entry, so an older app on macOS 12
/// is not offered a server that cannot start there; this build offers it as a normal "macos"
/// entry when the running macOS is at least that major, and drops it otherwise (also when the
/// version can't be read). Other entries pass unchanged.
pub(crate) fn gate_min_macos(list: Vec<Artifact>, running: Option<u32>) -> Vec<Artifact> {
    list.into_iter()
        .filter_map(|mut a| match a.os.strip_prefix("macos").filter(|n| !n.is_empty()).map(str::parse::<u32>) {
            None => Some(a),
            Some(Ok(min)) if std::env::consts::OS == "macos" && running.is_some_and(|r| r >= min) => {
                a.os = "macos".into();
                Some(a)
            }
            Some(_) => None,
        })
        .collect()
}

/// The running macOS's major version (`sw_vers -productVersion`), read once; None elsewhere.
fn macos_major() -> Option<u32> {
    static MAJOR: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *MAJOR.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let out = crate::base::process::std_command("sw_vers").arg("-productVersion").output().ok()?;
        String::from_utf8_lossy(&out.stdout).trim().split('.').next()?.parse().ok()
    })
}

/// Puts each remote entry into the lowest-first order of its service and platform (after the
/// last entry with a lower or equal version, else before the first), so a backport (PHP 8.3.x
/// next to a build that ends at 8.5) is not read as the newest by `offered.last()` or the picker.
pub(crate) fn merge_in_order(all: &mut Vec<Artifact>, extra: Vec<Artifact>) {
    for e in extra {
        let same = |a: &Artifact| a.id == e.id && a.os == e.os && a.arch == e.arch;
        let key = numeric_key(&e.version);
        let pos = all
            .iter()
            .rposition(|a| same(a) && numeric_key(&a.version) <= key)
            .map(|i| i + 1)
            .or_else(|| all.iter().position(same))
            .unwrap_or(all.len());
        all.insert(pos, e);
    }
}

/// Test hook (`crate::base::seams`: debug and test-seams builds only): `ENVKIT_TEST_EXTRA_ARTIFACTS`
/// names a TOML file of `[[artifact]]` entries offered BEFORE the built-in ones, so a default
/// (the last entry) never moves. End-to-end tests use it to install a version the catalog no
/// longer lists (an older MariaDB patch, to update from).
fn test_extra_artifacts() -> Vec<Artifact> {
    let Some(path) = crate::base::seams::var_os("ENVKIT_TEST_EXTRA_ARTIFACTS") else { return vec![] };
    match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| toml::from_str::<CatalogFile>(&t).map_err(|e| e.to_string())) {
        Ok(f) => f.artifact,
        Err(e) => {
            tracing::warn!("{}: {e}", std::path::Path::new(&path).display());
            vec![]
        }
    }
}

fn for_me(a: &Artifact, id: &str) -> bool {
    a.id == id && a.os == std::env::consts::OS && a.arch == std::env::consts::ARCH
}

/// The default catalog entry for `id` on this machine's OS and architecture: the version the
/// remote catalog's `[defaults]` names, else the build's own last entry (the catalog lists each
/// service's versions lowest first), else the remote catalog's newest. A version the remote
/// catalog adds is offered but does not become the default unless it says so.
pub fn find(id: &str) -> Option<Artifact> {
    let all = catalog();
    if let Some(v) = crate::services::remote_catalog::default_for(id) {
        if let Some(a) = all.iter().find(|a| for_me(a, id) && a.version == v) {
            return Some(a.clone());
        }
    }
    builtin().artifact.iter().rfind(|a| for_me(a, id)).cloned().or_else(|| all.into_iter().rfind(|a| for_me(a, id)))
}

/// Can a version of `id` that no catalog lists be typed (a URL template for this machine)?
pub fn accepts_typed_version(id: &str) -> bool {
    crate::services::remote_catalog::template(id).is_some() || crate::services::official_index::has_index(id)
}

/// [`find_requested`], then a typed version through its template (the checksum from GitHub,
/// remote_catalog.rs). The error lists what is offered when neither has it.
pub async fn resolve_requested(label: &str, id: &str, requested: Option<&str>) -> Result<Artifact, String> {
    if let Some(a) = find_requested(id, requested) {
        return Ok(a);
    }
    let typed = requested.map(str::trim).filter(|v| !is_default_request(Some(v)));
    if let Some(v) = typed.filter(|_| crate::services::official_index::has_index(id)) {
        return resolve_official(label, id, v).await;
    }
    let (Some(v), Some(t)) = (typed, crate::services::remote_catalog::template(id)) else {
        return Err(not_offered(label, id, requested));
    };
    let (v, label) = (v.to_string(), label.to_string());
    tokio::task::spawn_blocking(move || crate::services::remote_catalog::from_template(&t, &v).map_err(|e| format!("{label} {v}: {e}")))
        .await
        .map_err(|e| e.to_string())?
}

/// A version the official index of `id` has but no catalog lists: the checksum fetched from the
/// upstream now (official_index.rs).
pub async fn resolve_official(label: &str, id: &str, version: &str) -> Result<Artifact, String> {
    let (id, v, label) = (id.to_string(), version.to_string(), label.to_string());
    tokio::task::spawn_blocking(move || crate::services::official_index::resolve_typed(None, &id, &v).map_err(|e| format!("{label} {v}: {e}")))
        .await
        .map_err(|e| e.to_string())?
}

/// One version of `id` for this machine, None = the newest.
pub fn find_version(id: &str, version: Option<&str>) -> Option<Artifact> {
    match version.map(str::trim).filter(|v| !v.is_empty()) {
        None => find(id),
        Some(v) => catalog().into_iter().find(|a| a.id == id && a.version == v && a.os == std::env::consts::OS && a.arch == std::env::consts::ARCH),
    }
}

/// The versions of `id` this machine can download, lowest first.
pub fn offered_versions(id: &str) -> Vec<String> {
    catalog().into_iter().filter(|a| a.id == id && a.os == std::env::consts::OS && a.arch == std::env::consts::ARCH).map(|a| a.version).collect()
}

/// A version's sort key: its numbers (trailing zeros ignored: 8.6 = 8.6.0), then its stage, then
/// the numbers of its suffix. Stages: an unknown prerelease (`-dev`) < alpha < beta < RC < final,
/// and a rebuild (`8.4.27-1`) is final, above the plain release. So `8.6.0alpha1` < `8.6.0beta2`
/// < `8.6.0RC1` < `8.6.0` < `8.6.0-1` < `8.6.1`, and `1.0.0-beta.2` < `1.0.0-beta.10`. A leading
/// `v` is ignored. The renderer and the window bridge use the same rules
/// (shared/version-order.ts, desktop/bridge/envkit-bridge.js versionAbove).
pub(crate) fn numeric_key(v: &str) -> (Vec<u64>, u8, Vec<u64>) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let split = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
    let (head, rest) = v.split_at(split);
    let nums = |s: &str| -> Vec<u64> { s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(0)).collect() };
    let mut main = nums(head);
    while main.last() == Some(&0) {
        main.pop();
    }
    (main, stage(rest), nums(rest))
}

/// The stage of a version suffix (see [`numeric_key`]): 0 an unknown prerelease, 1 alpha, 2 beta,
/// 3 RC, 4 final (no suffix, or a `-N` rebuild).
fn stage(rest: &str) -> u8 {
    let r = rest.trim_start_matches(['-', '.', '_', '+']).to_ascii_lowercase();
    if r.is_empty() || (rest.starts_with('-') && r.bytes().all(|b| b.is_ascii_digit())) {
        return 4;
    }
    let starts = |word: &str| r.starts_with(word) && r[word.len()..].chars().next().is_none_or(|c| !c.is_ascii_alphabetic());
    if starts("rc") || starts("c") {
        3
    } else if starts("beta") || starts("b") {
        2
    } else if starts("alpha") || starts("a") {
        1
    } else {
        0
    }
}

/// `8.6.0RC1`, `1.0.0-beta.2`, `3.6.0alpha2-dev`: not a final release. A rebuild revision
/// (`8.4.27-1`) is final.
pub fn is_prerelease(v: &str) -> bool {
    numeric_key(v).1 < 4
}

/// The ordering key of a version number (`8.10.1` above `8.9.3`, `8.6.0RC1` below `8.6.0`).
pub fn version_key(v: &str) -> (Vec<u64>, u8, Vec<u64>) {
    numeric_key(v)
}

/// The offered version a request means: empty, `latest`, `stable` or `newest` = the newest;
/// an exact version = itself; a branch (`8.4`, `8`) = its newest release. None when nothing
/// offered matches. AI clients and older windows ask for `php latest` / `php 8.4`, which used
/// to fail with "not offered in this build" next to a list holding 8.4.27.
pub fn pick_version(offered: &[String], requested: Option<&str>) -> Option<String> {
    let mut sorted: Vec<&String> = offered.iter().collect();
    sorted.sort_by_key(|v| numeric_key(v));
    let want = requested.map(str::trim).unwrap_or("").trim_start_matches(['v', 'V']);
    if is_default_request(requested) {
        return sorted.last().map(|v| v.to_string());
    }
    if let Some(v) = sorted.iter().find(|v| v.as_str() == want) {
        return Some(v.to_string());
    }
    if want.bytes().all(|b| b.is_ascii_digit() || b == b'.') && !want.ends_with('.') && want.split('.').count() < 3 {
        let prefix = format!("{want}.");
        return sorted.iter().rev().find(|v| v.starts_with(&prefix)).map(|v| v.to_string());
    }
    None
}

/// No version, or `latest` / `stable` / `newest`: the service's default is meant.
pub fn is_default_request(requested: Option<&str>) -> bool {
    let want = requested.map(str::trim).unwrap_or("").trim_start_matches(['v', 'V']);
    want.is_empty() || ["latest", "stable", "newest"].iter().any(|w| want.eq_ignore_ascii_case(w))
}

/// [`find_version`] for what a caller asked for ([`pick_version`]). No version or `latest` is
/// the catalog's default ([`find`], its last entry), not the highest number: Windows lists
/// Mailpit 1.30.3 only so a classic install of it is accepted, and 1.21.8 stays the default.
pub fn find_requested(id: &str, requested: Option<&str>) -> Option<Artifact> {
    let default = find(id).map(|a| a.version);
    let v = pick_requested(&offered_versions(id), default.as_deref(), requested)?;
    find_version(id, Some(&v))
}

/// The version a request means among `offered`, given the service's `default`: no version or
/// `latest` is the default; a branch the default belongs to is the default too (`php 8` is
/// 8.5.x while 8.6.0 is offered but not the default; `8.6` still picks 8.6.0); anything else
/// is [`pick_version`]. The one resolution for installs and the MCP `install_service` tool.
pub fn pick_requested(offered: &[String], default: Option<&str>, requested: Option<&str>) -> Option<String> {
    if is_default_request(requested) {
        return default.map(str::to_string).or_else(|| pick_version(offered, requested));
    }
    if let (Some(prefix), Some(d)) = (branch_prefix(requested), default) {
        if d.starts_with(&prefix) {
            return Some(d.to_string());
        }
    }
    pick_version(offered, requested)
}

/// `8` → `8.`, `8.4` → `8.4.`: a branch request (digits and at most one dot), else None.
fn branch_prefix(requested: Option<&str>) -> Option<String> {
    let want = requested.map(str::trim).unwrap_or("").trim_start_matches(['v', 'V']);
    let branch = !want.is_empty() && want.bytes().all(|b| b.is_ascii_digit() || b == b'.') && !want.ends_with('.') && !want.starts_with('.') && want.split('.').count() < 3;
    branch.then(|| format!("{want}."))
}

/// Why `id` `requested` can't be installed, for the error: the versions there are, or that
/// this build has none for this machine.
pub fn not_offered(label: &str, id: &str, requested: Option<&str>) -> String {
    let offered = offered_versions(id);
    let what = requested.map(str::trim).filter(|v| !v.is_empty()).map(|v| format!("{label} {v}")).unwrap_or_else(|| label.to_string());
    if offered.is_empty() {
        return format!("{what} is not offered in this build: it has no {label} download for {} {}", std::env::consts::OS, std::env::consts::ARCH);
    }
    format!("{what} is not offered in this build (available: {})", offered.join(", "))
}

impl Artifact {
    /// Mirror first, then upstream; a service with an official release index (Node.js,
    /// official_index.rs) the upstream first, then the mirror when it has the same file.
    pub fn candidates(&self) -> Vec<&str> {
        let mirror = std::iter::once(self.mirror.as_str()).filter(|m| !m.is_empty());
        let upstream = self.urls.iter().map(String::as_str);
        if crate::services::official_index::official_first(&self.id) {
            upstream.chain(mirror).collect()
        } else {
            mirror.chain(upstream).collect()
        }
    }
}

/// Where bytes come from. `HttpFetch` in the app; tests use `file://` URLs.
pub trait Fetch: Send + Sync {
    fn fetch(&self, url: &str, out: &mut dyn Write) -> Result<u64, String>;

    /// `fetch`, telling `on` the bytes written so far and the total when the source knows it.
    /// A source that can't say anything just fetches.
    fn fetch_progress(&self, url: &str, out: &mut dyn Write, on: &dyn Fn(u64, Option<u64>)) -> Result<u64, String> {
        let _ = on;
        self.fetch(url, out)
    }

    /// The error to stop with when the install was cancelled (Stop install), None to go on.
    fn cancelled(&self) -> Option<String> {
        None
    }
}

/// A `Fetch` that Stop install can end (Electron's AbortController per install): the
/// download stops at its next write once `flag` is set, and the install fails with
/// Electron's CancelledError message `<id> install cancelled`.
pub struct Cancellable<'a> {
    pub inner: &'a dyn Fetch,
    pub flag: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub id: String,
}

struct StopOnCancel<'a> {
    inner: &'a mut dyn Write,
    flag: &'a std::sync::atomic::AtomicBool,
}

impl Write for StopOnCancel<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.flag.load(std::sync::atomic::Ordering::SeqCst) {
            // Not ErrorKind::Interrupted: write_all and io::copy retry that forever.
            return Err(std::io::Error::other("cancelled"));
        }
        self.inner.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Fetch for Cancellable<'_> {
    fn fetch(&self, url: &str, out: &mut dyn Write) -> Result<u64, String> {
        self.fetch_progress(url, out, &|_, _| {})
    }
    fn fetch_progress(&self, url: &str, out: &mut dyn Write, on: &dyn Fn(u64, Option<u64>)) -> Result<u64, String> {
        if let Some(e) = self.cancelled() {
            return Err(e);
        }
        let mut w = StopOnCancel { inner: out, flag: &self.flag };
        self.inner.fetch_progress(url, &mut w, on).map_err(|e| self.cancelled().unwrap_or(e))
    }
    fn cancelled(&self) -> Option<String> {
        self.flag.load(std::sync::atomic::Ordering::SeqCst).then(|| format!("{} install cancelled", self.id))
    }
}

/// Where an install's steps go: `(message, percent)`, Electron's InstallProgress phases
/// (download 0–70, extract 72, configure 92, done 100).
pub type Report<'a> = &'a dyn Fn(&str, Option<f64>);

fn no_report(_: &str, _: Option<f64>) {}

/// Counts what goes through and tells `on` after each write.
struct Counting<'a> {
    inner: &'a mut dyn Write,
    n: u64,
    total: Option<u64>,
    on: &'a dyn Fn(u64, Option<u64>),
}

impl Write for Counting<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let k = self.inner.write(buf)?;
        self.n += k as u64;
        (self.on)(self.n, self.total);
        Ok(k)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Electron's formatBytes.
pub fn format_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    let n = n as f64;
    if n < KB {
        format!("{n} B")
    } else if n < KB * KB {
        format!("{:.1} KB", n / KB)
    } else {
        format!("{:.1} MB", n / KB / KB)
    }
}

pub struct HttpFetch;

/// Waits between tries of one URL: a 5xx, a timeout or a reset is tried again after these.
pub const RETRY_DELAYS: [std::time::Duration; 3] = [std::time::Duration::from_secs(2), std::time::Duration::from_secs(5), std::time::Duration::from_secs(10)];

/// Whether another try can help: server errors (GitHub answers 5xx now and then) and network
/// hiccups. A 404 or any other 4xx never changes, so it is not tried again.
fn transient(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::Status(code, _) => *code >= 500 || *code == 429 || *code == 408,
        ureq::Error::Transport(_) => true,
    }
}

/// How long connecting may take, and how long one read of the body may wait for bytes. There is
/// no deadline for the whole request: ureq's `timeout` also bounds the body, so a 620 MB archive
/// failed on any line slower than ~1 MB/s.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 3 } else { 60 });

/// The most resumes of one download, however much each of them brought.
const MAX_RESUMES: usize = 100;

/// In the error of a resume the server did not answer with the range asked for (a 200 with the
/// whole file, another offset, another size): nothing more can be appended to what was written,
/// so the caller starts that URL again from byte 0 ([`download_verified_with`]).
pub const RANGE_NOT_HONOURED: &str = "did not honour a byte-range request";

/// The download agent: the proxy and extra CA from Settings (http_client), with a connect and a
/// per-read timeout instead of a whole-request deadline.
fn agent(url: &str) -> ureq::Agent {
    crate::base::http_client::builder(url).timeout_connect(CONNECT_TIMEOUT).timeout_read(READ_TIMEOUT).timeout_write(READ_TIMEOUT).user_agent(concat!("envkitd/", env!("CARGO_PKG_VERSION"))).build()
}

/// How many bytes `art` downloads, asked from the source it would come from first (HEAD); None when
/// no source says so in time. Never needed to install: only shown before it.
pub fn download_size(art: &Artifact) -> Option<u64> {
    let signed = crate::services::signed_mirror::for_artifact(art);
    let urls: Vec<&str> = sources(art, signed.as_ref()).into_iter().map(|(u, _)| u).collect();
    urls.into_iter().take(2).find_map(head_size)
}

fn head_size(url: &str) -> Option<u64> {
    let limit = std::time::Duration::from_secs(4);
    let agent = crate::base::http_client::builder(url).timeout(limit).user_agent(concat!("envkitd/", env!("CARGO_PKG_VERSION"))).build();
    agent.head(url).call().ok()?.header("Content-Length")?.trim().parse().ok().filter(|n| *n > 0)
}

/// `Content-Range: bytes <start>-<end>/<total or *>` as (start, total).
fn content_range(v: &str) -> Option<(u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let start = range.split_once('-')?.0.trim().parse().ok()?;
    let total = match total.trim() {
        "*" => None,
        t => Some(t.parse().ok()?),
    };
    Some((start, total))
}

/// One URL over HTTP with `delays` between the tries. The body is only written once a response with
/// a success status arrived, so a retried try never leaves a half-written file behind it.
pub fn http_fetch(url: &str, out: &mut dyn Write, delays: &[std::time::Duration]) -> Result<u64, String> {
    http_fetch_progress(url, out, delays, &|_, _| {})
}

/// `http_fetch`, telling `on` the bytes so far and the Content-Length when the server sent one.
///
/// A connection that drops or stalls in the middle of the body is resumed: a new request with
/// `Range: bytes=<written>-` for the rest, appended to `out`. The answer must be a 206 whose
/// Content-Range starts at that byte and names the same size, else the error carries
/// [`RANGE_NOT_HONOURED`]. Tries that brought nothing are counted against `delays` (as the tries
/// of the first response are); one that brought bytes starts the count again.
pub fn http_fetch_progress(url: &str, out: &mut dyn Write, delays: &[std::time::Duration], on: &dyn Fn(u64, Option<u64>)) -> Result<u64, String> {
    use std::io::Read as _;
    let agent = agent(url);
    let mut tries = 0usize;
    let mut resumes = 0usize;
    // Bytes written to `out`, the size of the whole file once known, and what names the copy on
    // the server (a strong ETag, else Last-Modified) for If-Range.
    let mut have = 0u64;
    let mut total: Option<u64> = None;
    let mut validator: Option<String> = None;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut req = agent.get(url);
        if have > 0 {
            req = req.set("Range", &format!("bytes={have}-"));
            if let Some(v) = &validator {
                req = req.set("If-Range", v);
            }
        }
        let resp = match req.call() {
            Ok(resp) => resp,
            // The file is not that long (any more).
            Err(ureq::Error::Status(416, _)) if have > 0 => return Err(format!("{url} {RANGE_NOT_HONOURED} (HTTP 416 at byte {have})")),
            Err(e) if transient(&e) && tries < delays.len() => {
                tracing::warn!("{url}: {e}; trying again in {:?}", delays[tries]);
                std::thread::sleep(delays[tries]);
                tries += 1;
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        if have == 0 {
            total = resp.header("Content-Length").and_then(|v| v.trim().parse::<u64>().ok()).filter(|n| *n > 0);
            validator = resp.header("ETag").filter(|e| !e.trim_start().starts_with("W/")).or_else(|| resp.header("Last-Modified")).map(str::to_string);
        } else {
            let range = resp.header("Content-Range").and_then(content_range);
            let same_size = |t: Option<u64>| t.is_none() || total.is_none() || t == total;
            match range {
                Some((start, t)) if resp.status() == 206 && start == have && same_size(t) => total = total.or(t),
                _ => return Err(format!("{url} {RANGE_NOT_HONOURED} (HTTP {} {:?} at byte {have})", resp.status(), resp.header("Content-Range").unwrap_or(""))),
            }
        }
        let before = have;
        let mut reader = resp.into_reader();
        // Reads and writes apart: only a failed READ is the connection; a failed write (disk full,
        // Stop install) ends the download.
        let cut = loop {
            match reader.read(&mut buf) {
                Ok(0) => break None,
                Ok(k) => {
                    out.write_all(&buf[..k]).map_err(|e| format!("{url}: {e}"))?;
                    have += k as u64;
                    on(have, total);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Some(e.to_string()),
            }
        };
        let cut = match (cut, total) {
            (None, None) => return Ok(have),
            (None, Some(t)) if have == t => return Ok(have),
            (None, Some(t)) if have > t => return Err(format!("{url}: received {have} bytes, more than the {t} announced")),
            (None, Some(_)) => "the connection closed early".to_string(),
            (Some(e), _) => e,
        };
        if have > before {
            tries = 0;
        }
        let of = total.map(|t| format!(" of {t}")).unwrap_or_default();
        if tries >= delays.len() || resumes >= MAX_RESUMES {
            return Err(format!("{url}: connection cut at byte {have}{of}: {cut}"));
        }
        tracing::warn!("{url}: connection cut at byte {have}{of} ({cut}); resuming in {:?}", delays[tries]);
        std::thread::sleep(delays[tries]);
        tries += 1;
        resumes += 1;
    }
}

impl Fetch for HttpFetch {
    fn fetch(&self, url: &str, out: &mut dyn Write) -> Result<u64, String> {
        self.fetch_progress(url, out, &|_, _| {})
    }

    fn fetch_progress(&self, url: &str, out: &mut dyn Write, on: &dyn Fn(u64, Option<u64>)) -> Result<u64, String> {
        if let Some(path) = url.strip_prefix("file://") {
            let mut f = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
            let total = f.metadata().ok().map(|m| m.len()).filter(|n| *n > 0);
            let mut w = Counting { inner: out, n: 0, total, on };
            return std::io::copy(&mut f, &mut w).map_err(|e| e.to_string());
        }
        http_fetch_progress(url, out, &RETRY_DELAYS, on)
    }
}

pub fn services_dir(data: &DataDir) -> PathBuf {
    data.root().join("services")
}

pub fn install_dir(data: &DataDir, id: &str, version: &str) -> PathBuf {
    services_dir(data).join(id).join(version)
}

/// `<data>/services/manifest.json`.
pub fn manifest_path(data: &DataDir) -> PathBuf {
    services_dir(data).join("manifest.json")
}

/// Earlier Rust builds marked the active version with this link.
fn legacy_link(data: &DataDir, id: &str) -> PathBuf {
    services_dir(data).join(id).join("current")
}

/// The manifest as stored. A file that doesn't parse is moved aside to `manifest.json.corrupt`
/// and reads as empty, as Electron's loadManifest does.
fn read_manifest(data: &DataDir) -> serde_json::Map<String, serde_json::Value> {
    manifest_to_change(data).unwrap_or_default()
}

/// [`read_manifest`] for a change. A manifest that is there and can't be read (or moved aside) is
/// an error: written back as empty, every installed service would lose its record.
fn manifest_to_change(data: &DataDir) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let path = manifest_path(data);
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let Some(bytes) = crate::base::atomic::read_if_there(&path).map_err(failed)? else { return Ok(Default::default()) };
    match serde_json::from_slice::<serde_json::Value>(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)) {
        Ok(serde_json::Value::Object(o)) => Ok(o),
        _ => {
            std::fs::rename(&path, path.with_file_name("manifest.json.corrupt")).map_err(failed)?;
            tracing::warn!("{} was unreadable; recovered as empty", path.display());
            Ok(Default::default())
        }
    }
}

/// The manifest as stored: service id → its record (`{version, path, installedAt}`).
pub fn manifest_records(data: &DataDir) -> serde_json::Map<String, serde_json::Value> {
    read_manifest(data)
}

/// One service's record (Electron's getInstalledRecord), whether or not its folder exists.
pub fn manifest_record(data: &DataDir, id: &str) -> Option<serde_json::Value> {
    read_manifest(data).get(id).filter(|r| r.is_object()).cloned()
}

/// The active version of `id`: the manifest's record when its folder exists (the folder under
/// this data dir, or the one the record names, see [`active_dir`]), else the version an earlier
/// Rust build linked as `current`.
pub fn active_version(data: &DataDir, id: &str) -> Option<String> {
    active_version_in(&read_manifest(data), data, id)
}

/// [`active_version`] for many ids with one read of the manifest (the status poll).
pub fn active_versions(data: &DataDir) -> impl Fn(&str) -> Option<String> + '_ {
    let m = read_manifest(data);
    move |id| active_version_in(&m, data, id)
}

fn active_version_in(m: &serde_json::Map<String, serde_json::Value>, data: &DataDir, id: &str) -> Option<String> {
    if let Some(r) = m.get(id) {
        if let Some(v) = r.get("version").and_then(|v| v.as_str()) {
            if install_dir(data, id, v).is_dir() || recorded_dir(r).is_some_and(|p| p.is_dir()) {
                return Some(v.to_string());
            }
        }
    }
    let target = std::fs::read_link(legacy_link(data, id)).ok()?;
    let v = target.file_name()?.to_str()?.to_string();
    install_dir(data, id, &v).is_dir().then_some(v)
}

/// The active version's folder, if there is one: [`active_root`]'s answer. A conflict (two
/// copies with data and no record of which one ran last) answers with the recorded folder, the
/// one classic EnvKit ran; starting the service is refused until it is settled
/// ([`root_conflict_message`]).
pub fn active_dir(data: &DataDir, id: &str) -> Option<PathBuf> {
    match active_root(data, id)? {
        Root::Use(p) => Some(p),
        Root::Conflict { recorded, .. } => Some(recorded),
    }
}

/// The folder of one installed version: the active one's from [`active_dir`] (it may run from
/// the folder classic EnvKit recorded, #207), any other's under this data dir.
pub fn version_dir(data: &DataDir, id: &str, version: &str) -> PathBuf {
    if active_version(data, id).as_deref() == Some(version) {
        if let Some(d) = active_dir(data, id) {
            return d;
        }
    }
    install_dir(data, id, version)
}

/// The folder one installed version runs from once it is the default: the active one's
/// ([`active_dir`]), else what was put aside for it when another version took over (a folder
/// classic EnvKit recorded outside this data dir, which [`set_active`] goes back to), else its
/// folder under this data dir.
pub fn run_dir(data: &DataDir, id: &str, version: &str) -> PathBuf {
    let m = read_manifest(data);
    if active_version_in(&m, data, id).as_deref() == Some(version) {
        if let Some(Root::Use(d) | Root::Conflict { recorded: d, .. }) = active_root_in(&m, data, id, version) {
            return d;
        }
    }
    m.get(id)
        .and_then(|r| r.get(OTHER_ROOTS))
        .and_then(|r| r.get(version))
        .and_then(recorded_dir)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| install_dir(data, id, version))
}

/// A service's default from ONE read of services/manifest.json: the active version, the folder
/// it runs from, and whether [`clear_active`] left none.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefaultState {
    pub active: Option<String>,
    pub active_dir: Option<PathBuf>,
    pub cleared: bool,
}

pub fn default_state(data: &DataDir, id: &str) -> DefaultState {
    let m = read_manifest(data);
    let active = active_version_in(&m, data, id);
    let active_dir = active.as_deref().and_then(|v| active_root_in(&m, data, id, v)).map(|r| match r {
        Root::Use(p) | Root::Conflict { recorded: p, .. } => p,
    });
    let cleared = active.is_none() && m.get(id).and_then(|r| r.get(NO_DEFAULT)).and_then(|v| v.as_bool()).unwrap_or(false);
    DefaultState { active, active_dir, cleared }
}

/// Services whose data lives inside the install folder (`<root>/data`): MySQL/MariaDB,
/// PostgreSQL, MongoDB. For them the folder is the data, so which copy runs decides which
/// databases the user sees (envkit-releases #207).
pub const DATA_IN_ROOT: &[&str] = &["mysql", "postgres", "mongodb"];

/// Where a service's active version runs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    Use(PathBuf),
    /// Both folders hold data and nothing says which one ran last.
    Conflict { recorded: PathBuf, derived: PathBuf },
}

/// The record's `path` when it names a folder (classic EnvKit's install root of the active
/// version, kept absolute in services/manifest.json).
fn recorded_dir(record: &serde_json::Value) -> Option<PathBuf> {
    record.get("path").and_then(|p| p.as_str()).map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from)
}

/// The folder this build last started the service from (`ranFrom`, written by
/// [`remember_root`]). Classic EnvKit ignores the key and drops it on its next install.
fn ran_from(record: &serde_json::Value) -> Option<PathBuf> {
    record.get(RAN_FROM).and_then(|p| p.as_str()).filter(|p| !p.is_empty()).map(PathBuf::from)
}

const RAN_FROM: &str = "ranFrom";

/// Two spellings of one folder: on Windows case and `/` vs `\` don't matter.
pub fn same_folder(a: &Path, b: &Path, windows: bool) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy();
        let s = if windows { s.replace('/', "\\").to_lowercase() } else { s.into_owned() };
        s.trim_end_matches(if windows { '\\' } else { '/' }).to_string()
    };
    norm(a) == norm(b)
}

/// The decision behind [`active_root`], with the disk behind `is_dir` / `has_data` (tests pass
/// Windows paths on any OS).
///
/// classic EnvKit runs a service from the absolute `path` in its record; this build derives
/// `<data dir>/services/<id>/<version>`. They differ after a data-dir move that left the old
/// folder behind: classic kept running from the old one (its start-up repair only re-roots a
/// path whose old file is gone), and the copy under the new data dir is whatever the move left
/// there. #207: Windows, data dir D:\envkit, record C:\ProgramData\envkit\services\mysql\8.4.4
/// (live, 8 GB), and D:\envkit\services\mysql\8.4.4 a July copy; 0.34 started MySQL on the copy
/// and every database looked four months old. So:
/// - one folder exists: that one;
/// - the folder that ran last: classic's record while classic owns the data dir (not adopted
///   yet, or handed back), else the one this build last started (`ranFrom`); for a database
///   only while that folder still holds data;
/// - a service without data in its folder: the derived one (its files are this build's to
///   manage: php.ini, PECL, the version switch), the recorded one only when that is all there is;
/// - a database: the one that holds a data folder; when neither does, the recorded one (what
///   classic ran last); when both do, a conflict: never a silent pick, even of the newer one
///   (a copy started once by 0.34 is newer and still the wrong one).
pub fn choose_root(
    derived: &Path,
    record: &serde_json::Value,
    data_in_root: bool,
    classic_ran_last: bool,
    windows: bool,
    is_dir: &dyn Fn(&Path) -> bool,
    has_data: &dyn Fn(&Path) -> bool,
) -> Option<Root> {
    let derived_ok = is_dir(derived);
    let recorded = recorded_dir(record).filter(|r| !same_folder(r, derived, windows) && is_dir(r));
    let Some(recorded) = recorded else { return derived_ok.then(|| Root::Use(derived.to_path_buf())) };
    if !derived_ok {
        return Some(Root::Use(recorded));
    }
    // The folder that ran last: classic's record while classic still owns this data dir (not
    // adopted, or handed back), else the one this build last started.
    let last = if classic_ran_last {
        Some(recorded.clone())
    } else {
        ran_from(record).and_then(|ran| {
            if same_folder(&ran, derived, windows) {
                Some(derived.to_path_buf())
            } else if same_folder(&ran, &recorded, windows) {
                Some(recorded.clone())
            } else {
                None
            }
        })
    };
    if let Some(last) = last {
        let other = if same_folder(&last, derived, windows) { recorded.clone() } else { derived.to_path_buf() };
        // A database's last folder counts while it still holds the data: emptied (its data
        // copied over and renamed away) it would set up a fresh, empty server.
        if !data_in_root || has_data(&last) || !has_data(&other) {
            return Some(Root::Use(last));
        }
    }
    if !data_in_root {
        return Some(Root::Use(derived.to_path_buf()));
    }
    match (has_data(&recorded), has_data(derived)) {
        (true, true) => Some(Root::Conflict { recorded, derived: derived.to_path_buf() }),
        (false, true) => Some(Root::Use(derived.to_path_buf())),
        _ => Some(Root::Use(recorded)),
    }
}

/// The data folder of an install: `<root>/data`, or `<root>/<dir>/data` when the archive keeps
/// the server one folder down (`{active:<id>}/*/bin/…`).
pub fn root_data_folder(root: &Path) -> PathBuf {
    let direct = root.join("data");
    if direct.is_dir() || root.join("bin").is_dir() {
        return direct;
    }
    std::fs::read_dir(root)
        .ok()
        .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.join("bin").is_dir()))
        .map(|p| p.join("data"))
        .unwrap_or(direct)
}

/// The install's data folder exists and is not empty, or (MySQL/MariaDB) its my.ini names a
/// moved data folder that holds a data set.
pub fn root_has_data(root: &Path) -> bool {
    let folder = root_data_folder(root);
    if std::fs::read_dir(&folder).map(|mut rd| rd.next().is_some()).unwrap_or(false) {
        return true;
    }
    let server = folder.parent().unwrap_or(root);
    crate::base::atomic::read_to_edit(&server.join("my.ini"))
        .ok()
        .and_then(|t| crate::databases::mysql_ini::custom_datadir(&t, server, cfg!(windows), &crate::databases::mysql_ini::has_system_tables))
        .is_some()
}

/// Where `id`'s active version runs from (see [`choose_root`]).
pub fn active_root(data: &DataDir, id: &str) -> Option<Root> {
    let m = read_manifest(data);
    let version = active_version_in(&m, data, id)?;
    active_root_in(&m, data, id, &version)
}

/// [`active_root`] on a manifest already read, for its active `version`.
fn active_root_in(m: &serde_json::Map<String, serde_json::Value>, data: &DataDir, id: &str, version: &str) -> Option<Root> {
    let version = version.to_string();
    let record = m.get(id).filter(|r| r.is_object());
    let derived = install_dir(data, id, &version);
    let Some(record) = record.filter(|r| r.get("version").and_then(|v| v.as_str()) == Some(version.as_str())) else {
        // The version came from an earlier Rust build's `current` link.
        return derived.is_dir().then_some(Root::Use(derived));
    };
    let classic_ran_last = !crate::app::migration::is_adopted(data.root());
    choose_root(&derived, record, DATA_IN_ROOT.contains(&id), classic_ran_last, cfg!(windows), &|p: &Path| p.is_dir(), &root_has_data)
}

/// Why `id` won't start while two copies conflict: both folders, when each was last written,
/// and how to settle it. None when there is nothing to settle.
pub fn root_conflict_message(data: &DataDir, id: &str, label: &str) -> Option<String> {
    let Root::Conflict { recorded, derived } = active_root(data, id)? else { return None };
    let when = |dir: &Path| last_written(dir).map(|t| format!("last written {}", iso_of(t))).unwrap_or_else(|| "last write unknown".into());
    let (recorded, derived) = (root_data_folder(&recorded), root_data_folder(&derived));
    Some(format!(
        "{label} was not started: its data exists in two folders and EnvKit won't guess which one is current.\n\
         • {} ({}), the folder EnvKit used before\n\
         • {} ({}), the folder in EnvKit's data directory\n\
         Nothing was moved or deleted. Keep the one with your current databases: rename the other one's \"data\" folder (for example to \"data.old\"), then start {label} again.",
        recorded.display(),
        when(&recorded),
        derived.display(),
        when(&derived),
    ))
}

/// The newest modification time of `dir` and the entries directly in it (and one level below),
/// at most a few thousand entries: enough to tell a folder a server wrote today from a copy.
fn last_written(dir: &Path) -> Option<time::OffsetDateTime> {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut newest = mtime(dir)?;
    let mut budget = 4000usize;
    let mut walk = vec![(dir.to_path_buf(), 0u8)];
    while let Some((d, depth)) = walk.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            if budget == 0 {
                break;
            }
            budget -= 1;
            if let Some(t) = e.metadata().ok().and_then(|m| m.modified().ok()) {
                newest = newest.max(t);
            }
            if depth < 1 && e.file_type().is_ok_and(|t| t.is_dir()) {
                walk.push((e.path(), depth + 1));
            }
        }
    }
    Some(time::OffsetDateTime::from(newest))
}

/// Records the folder `id` is being started from (`ranFrom`, and `path` so classic EnvKit runs
/// the same one after a switch back). Only when this build's choice differs from what the record
/// says; a conflict records nothing.
pub fn remember_root(data: &DataDir, id: &str) -> Result<(), String> {
    let Some(Root::Use(root)) = active_root(data, id) else { return Ok(()) };
    let mut m = manifest_to_change(data)?;
    let Some(record) = m.get_mut(id).and_then(|r| r.as_object_mut()) else { return Ok(()) };
    let windows = cfg!(windows);
    let path_same = record.get("path").and_then(|p| p.as_str()).is_some_and(|p| same_folder(Path::new(p), &root, windows));
    let ran_same = record.get(RAN_FROM).and_then(|p| p.as_str()).is_some_and(|p| same_folder(Path::new(p), &root, windows));
    let derived_same = record.get("version").and_then(|v| v.as_str()).is_some_and(|v| same_folder(&install_dir(data, id, v), &root, windows));
    // The usual case (one folder, recorded where this build would look) writes nothing.
    if path_same && (ran_same || derived_same) {
        return Ok(());
    }
    let s = root.to_string_lossy().into_owned();
    record.insert("path".into(), serde_json::Value::String(s.clone()));
    record.insert(RAN_FROM.into(), serde_json::Value::String(s));
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    let path = manifest_path(data);
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// On taking over a classic install (migration.adopt): the databases' recorded folders are
/// what classic ran, so they are marked as last run (`ranFrom`) where none is marked yet and
/// they differ from this data dir's copy. Without it the first start after adoption would see
/// two copies with data and refuse.
pub fn stamp_classic_roots(data: &DataDir) -> Result<usize, String> {
    let mut m = manifest_to_change(data)?;
    let windows = cfg!(windows);
    let mut n = 0;
    for id in DATA_IN_ROOT {
        let Some(record) = m.get_mut(*id).and_then(|r| r.as_object_mut()) else { continue };
        if record.get(RAN_FROM).is_some() {
            continue;
        }
        let (Some(path), Some(version)) = (record.get("path").and_then(|p| p.as_str()), record.get("version").and_then(|v| v.as_str())) else { continue };
        let path = PathBuf::from(path);
        if path.is_dir() && !same_folder(&path, &install_dir(data, id, version), windows) {
            record.insert(RAN_FROM.into(), serde_json::Value::String(path.to_string_lossy().into_owned()));
            n += 1;
        }
    }
    if n > 0 {
        let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
        let path = manifest_path(data);
        crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(n)
}

/// `recorded` re-rooted onto this data dir after a data-dir move that left it behind: the
/// folder `<old data dir>/services/<id>/<version>` is gone, and `<data>/services/<id>/<version>`
/// is there. A move on a build before the move carried the manifest (envkit-releases
/// #199) left such records; the user then saw the version twice
/// and couldn't update or switch it until they rewrote the paths by hand.
///
/// Never touched (#207): a folder that exists, wherever it is (an install the user keeps
/// outside the data dir, or the old data dir still in place: [`choose_root`] decides between
/// the two); a folder that can't be read (only NotFound counts as gone); a folder not shaped
/// `services/<id>/<version>` (not a data-dir install); a folder whose data dir sat in a place
/// that is gone too (an unplugged drive is not a move: the record must still name it when the
/// drive is back).
fn moved_root(data: &DataDir, id: &str, version: &str, recorded: &Path, windows: bool) -> Option<PathBuf> {
    let derived = install_dir(data, id, version);
    if same_folder(recorded, &derived, windows) || !derived.is_dir() {
        return None;
    }
    if !matches!(std::fs::symlink_metadata(recorded), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return None;
    }
    let name_is = |p: &Path, want: &str| p.file_name().map(|n| n.to_string_lossy()).is_some_and(|n| if windows { n.eq_ignore_ascii_case(want) } else { n == want });
    let id_dir = recorded.parent()?;
    let services = id_dir.parent()?;
    if !name_is(recorded, version) || !name_is(id_dir, id) || !name_is(services, "services") {
        return None;
    }
    let old_data = services.parent()?;
    old_data.parent().filter(|holder| holder.is_dir())?;
    Some(derived)
}

/// At start: every folder services/manifest.json records for a version (`path`, `ranFrom`, and
/// those put aside under `roots`) that a data-dir move left at the old data dir is re-rooted
/// onto this one ([`moved_root`] says when). A version put aside whose folder is now this data
/// dir's own needs nothing put aside, so it leaves `roots`. Returns how many paths changed;
/// writes nothing when none did.
pub fn heal_moved_roots(data: &DataDir) -> Result<usize, String> {
    let path = manifest_path(data);
    if !path.is_file() {
        return Ok(0);
    }
    let windows = cfg!(windows);
    let mut m = manifest_to_change(data)?;
    let mut n = 0;
    // Re-roots `path` and `ranFrom` of one entry; true when its `path` is now `derived`.
    let mut heal = |entry: &mut serde_json::Map<String, serde_json::Value>, id: &str, version: &str| -> bool {
        let mut at_derived = false;
        for key in ["path", RAN_FROM] {
            let Some(p) = entry.get(key).and_then(|p| p.as_str()).map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from) else { continue };
            if let Some(new) = moved_root(data, id, version, &p, windows) {
                entry.insert(key.into(), serde_json::Value::String(new.to_string_lossy().into_owned()));
                n += 1;
                at_derived |= key == "path";
            }
        }
        at_derived
    };
    for (id, record) in m.iter_mut() {
        let Some(record) = record.as_object_mut() else { continue };
        if let Some(version) = record.get("version").and_then(|v| v.as_str()).map(str::to_string) {
            heal(record, id, &version);
        }
        let Some(roots) = record.get_mut(OTHER_ROOTS).and_then(|r| r.as_object_mut()) else { continue };
        let mut home = vec![];
        for (version, entry) in roots.iter_mut() {
            if let Some(entry) = entry.as_object_mut() {
                if heal(entry, id, version) {
                    home.push(version.clone());
                }
            }
        }
        for version in home {
            roots.remove(&version);
        }
        if roots.is_empty() {
            record.remove(OTHER_ROOTS);
        }
    }
    if n == 0 {
        return Ok(0);
    }
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(n)
}

/// Services whose data lives inside each version's folder (`services/<id>/<version>/data`):
/// the ACTIVE version decides which data the user sees, so installing another version next to
/// an active one keeps the active one; switching is an explicit action (set_active_version).
/// Classic's `shared/keep-active-on-install.ts`, by catalog id. Not listed on purpose: Redis (a
/// cache), SILO, and everything without per-version data (see [`install_activates`]).
pub const KEEP_ACTIVE_ON_INSTALL: &[&str] = &["mysql", "postgres", "mongodb", "meilisearch", "minio", "valkey", "typesense", "rustfs"];

/// Services whose lines (PHP 8.4 and 8.5, Node.js 24 and 26) are used side by side, with how many
/// numbers name a line: everything without a version of its own follows the default, so only a
/// newer build of the default's own line replaces it on install.
const DEFAULT_KEEPS_ITS_LINE: &[(&str, usize)] = &[("php", 2), ("nodejs", 1), ("python", 2), ("java", 1)];

/// Whether installing `version` makes it the active one. Always when nothing usable is active yet
/// (a first install, or the recorded version's folder is gone) and when the active version itself
/// is installed again. Otherwise never for a service with data per version
/// ([`KEEP_ACTIVE_ON_INSTALL`]), only for an update of the default's line for the ones in
/// [`DEFAULT_KEEPS_ITS_LINE`], and always for the rest, where another version is an update
/// (web servers, Redis, Mailpit, Go, Bun, Deno, Rust, tools).
pub fn install_activates(data: &DataDir, id: &str, version: &str) -> bool {
    let Some(active) = active_version(data, id).filter(|active| active != version) else { return true };
    if KEEP_ACTIVE_ON_INSTALL.contains(&id) {
        return false;
    }
    DEFAULT_KEEPS_ITS_LINE.iter().find(|(i, _)| *i == id).is_none_or(|(_, parts)| updates_line(&active, version, *parts))
}

/// The first `parts` numbers of a version: `8.5.13` is of the line `[8, 5]`.
fn line(version: &str, parts: usize) -> Vec<u64> {
    let mut n = numeric_key(version).0;
    n.resize(parts, 0);
    n
}

/// `to` is a newer build of `from`'s line; a prerelease never replaces a release.
fn updates_line(from: &str, to: &str, parts: usize) -> bool {
    line(from, parts) == line(to, parts) && numeric_key(to) > numeric_key(from) && (is_prerelease(from) || !is_prerelease(to))
}

/// The newest offered build of the active version's own line, for a service that keeps its line:
/// what an update of it goes to. Another line is installed beside it, so it is none.
pub fn line_update(id: &str, active: &str, offered: &[String]) -> Option<String> {
    let (_, parts) = DEFAULT_KEEPS_ITS_LINE.iter().find(|(i, _)| *i == id)?;
    offered.iter().filter(|v| updates_line(active, v, *parts)).max_by_key(|v| numeric_key(v)).cloned()
}

/// Whether two versions of `id` are of one line: always, for a service without lines.
pub fn same_line(id: &str, a: &str, b: &str) -> bool {
    DEFAULT_KEEPS_ITS_LINE.iter().find(|(i, _)| *i == id).is_none_or(|(_, parts)| line(a, *parts) == line(b, *parts))
}

/// Where the versions that are not active keep the folder their record named (`path`, and
/// `ranFrom`) while they were: a key of the service's record, by version. Classic EnvKit
/// ignores it and drops it on its next install, as it does `ranFrom`.
const OTHER_ROOTS: &str = "roots";

/// Electron's setInstalled: records `version` as the active one (other records and their
/// order kept), written atomically. Drops an earlier Rust build's `current` link.
///
/// A folder a version's record names outside this data dir is never forgotten (#207: after a
/// data-dir move classic kept running from the old folder, and the copy under this data dir is
/// months old). The same version again (a reinstall, "make default") keeps it named; another
/// version made active puts it aside under `roots`, and switching back names it again. Without
/// that, A -> B -> A silently moved A to the stale copy.
pub fn set_active(data: &DataDir, id: &str, version: &str) -> Result<(), String> {
    let mut m = manifest_to_change(data)?;
    let windows = cfg!(windows);
    let mut record = serde_json::json!({
        "version": version,
        "path": install_dir(data, id, version).to_string_lossy(),
        "installedAt": iso_now(),
    });
    let old = m.get(id).cloned();
    let mut roots = old.as_ref().and_then(|o| o.get(OTHER_ROOTS)).and_then(|r| r.as_object()).cloned().unwrap_or_default();
    let old_version = old.as_ref().and_then(|o| o.get("version")).and_then(|v| v.as_str());
    // What is known about `version`'s folder: the record itself when it is the active one,
    // else what was put aside when another version took over.
    let known = if old_version == Some(version) { old.clone() } else { roots.remove(version) };
    if let Some(known) = known {
        if let Some(p) = recorded_dir(&known).filter(|p| p.is_dir()) {
            record["path"] = serde_json::Value::String(p.to_string_lossy().into_owned());
            if let Some(ran) = known.get(RAN_FROM).cloned() {
                record[RAN_FROM] = ran;
            }
        }
    }
    // The version that stops being active: its folder outside this data dir is put aside.
    if let (Some(old), Some(ov)) = (old.as_ref(), old_version.filter(|ov| *ov != version)) {
        match recorded_dir(old).filter(|p| !same_folder(p, &install_dir(data, id, ov), windows)) {
            Some(p) => {
                let mut kept = serde_json::json!({ "path": p.to_string_lossy() });
                if let Some(ran) = old.get(RAN_FROM).cloned() {
                    kept[RAN_FROM] = ran;
                }
                roots.insert(ov.to_string(), kept);
            }
            None => {
                roots.remove(ov);
            }
        }
    }
    if !roots.is_empty() {
        record[OTHER_ROOTS] = serde_json::Value::Object(roots);
    }
    m.insert(id.to_string(), record);
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    let path = manifest_path(data);
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    remove_legacy_link(data, id);
    Ok(())
}

/// Electron's removeInstalled: drops the service's record, keeps the others.
/// No version of `id` is the active one any more (its folders stay installed): the record goes.
/// `why` is the start check's answer that led here; [`cleared_why`] gives it back later.
pub fn clear_active(data: &DataDir, id: &str, stopped_running: bool, why: Option<&str>) -> Result<(), String> {
    let mut m = manifest_to_change(data)?;
    let old = m.get(id).filter(|r| r.is_object()).cloned();
    let mut roots = old.as_ref().and_then(|o| o.get(OTHER_ROOTS)).and_then(|r| r.as_object()).cloned().unwrap_or_default();
    // The version that stops being active: its folder outside this data dir is put aside, as
    // set_active does, so it is found again when it becomes the default later.
    if let Some((old, ov)) = old.as_ref().and_then(|o| o.get("version").and_then(|v| v.as_str()).map(|v| (o, v.to_string()))) {
        if let Some(p) = recorded_dir(old).filter(|p| !same_folder(p, &install_dir(data, id, &ov), cfg!(windows))) {
            let mut kept = serde_json::json!({ "path": p.to_string_lossy() });
            if let Some(ran) = old.get(RAN_FROM).cloned() {
                kept[RAN_FROM] = ran;
            }
            roots.insert(ov, kept);
        }
    }
    let mut record = serde_json::json!({ NO_DEFAULT: true });
    // EnvKit stopped the service on the way into this state: making a version the default
    // starts it again (`stopped_by_clear`).
    if stopped_running || old.as_ref().and_then(|o| o.get(STOPPED_RUNNING)).and_then(|v| v.as_bool()).unwrap_or(false) {
        record[STOPPED_RUNNING] = serde_json::Value::Bool(true);
    }
    // A clear without a new reason keeps the one already recorded.
    let why = why.map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).or_else(|| old.as_ref().and_then(|o| o.get(NO_DEFAULT_WHY)).and_then(|v| v.as_str()).map(str::to_string));
    if let Some(w) = why {
        record[NO_DEFAULT_WHY] = serde_json::Value::String(w);
    }
    if !roots.is_empty() {
        record[OTHER_ROOTS] = serde_json::Value::Object(roots);
    }
    m.insert(id.to_string(), record);
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    let path = manifest_path(data);
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    remove_legacy_link(data, id);
    Ok(())
}

/// The record key [`clear_active`] writes: versions of `id` are installed, but none is the
/// default (a Windows PHP that can't start on this PC, php_runs). [`set_active`] replaces it.
const NO_DEFAULT: &str = "noDefault";

/// Next to [`NO_DEFAULT`]: the service ran when EnvKit left it without a default.
const STOPPED_RUNNING: &str = "stoppedRunning";

/// Next to [`NO_DEFAULT`]: why the start check failed when EnvKit left it without a default.
const NO_DEFAULT_WHY: &str = "noDefaultWhy";

/// In the no-default state: the start check's answer recorded by [`clear_active`], if any.
pub fn cleared_why(data: &DataDir, id: &str) -> Option<String> {
    if !default_cleared(data, id) {
        return None;
    }
    read_manifest(data).get(id).and_then(|r| r.get(NO_DEFAULT_WHY)).and_then(|v| v.as_str()).map(str::to_string)
}

/// Whether [`clear_active`] left `id` without a default (and nothing made one since).
pub fn default_cleared(data: &DataDir, id: &str) -> bool {
    default_state(data, id).cleared
}

/// In the no-default state: whether the service ran when EnvKit entered it, so the version
/// made the default next is started.
pub fn stopped_by_clear(data: &DataDir, id: &str) -> bool {
    default_cleared(data, id) && read_manifest(data).get(id).and_then(|r| r.get(STOPPED_RUNNING)).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn remove_record(data: &DataDir, id: &str) -> Result<(), String> {
    let mut m = manifest_to_change(data)?;
    if m.remove(id).is_none() {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    let path = manifest_path(data);
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Services that keep the user's data inside the version's install folder (`<install>/data`,
/// or one folder down): MySQL/MariaDB, PostgreSQL and MongoDB, classic's Redis, Valkey and
/// Typesense.
const DATA_SERVICES: &[&str] = &["mysql", "postgres", "mongodb", "redis", "valkey", "typesense"];

/// What an uninstall did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Uninstalled {
    /// The version removed; None when the service was not installed.
    pub version: Option<String>,
    /// Where the version's data folder (its databases) was moved, when it held anything.
    pub data_kept: Option<PathBuf>,
    /// The version's data folder that was deleted because the user asked for it (`delete_data`).
    pub data_deleted: Option<PathBuf>,
    /// The version that became active because the removed one was (None when the active one
    /// stayed, or when none could take over).
    pub activated: Option<String>,
    /// For the answer: which version took over and that its data is its own, or that no
    /// version of the same engine is left and the user picks one (data services only).
    pub note: Option<String>,
    /// The other folders in the version's folder that hold databases or may (what a database move
    /// set aside, `data.old`, the one my.ini names), moved out of it, never deleted.
    pub kept_aside: Vec<PathBuf>,
}

/// The folders of an installed database server that hold its programs, not databases (the
/// archives EnvKit installs, lower case).
const PROGRAM_FOLDERS: &[&str] = &[
    "bin", "sbin", "lib", "lib64", "libs", "libexec", "frameworks", "include", "share", "doc", "docs", "man", "etc", "scripts", "licenses", "support-files", "mysql-test", "mariadb-test", "sql-bench",
    "pgadmin 4", "stackbuilder", "symbols", "installer", ".brew", ".bottle",
];

/// The program folders that are not looked into for databases: big, and `mysql-test` has some of
/// its own.
const NEVER_DATA: &[&str] = &["mysql-test", "mariadb-test", "pgadmin 4", "stackbuilder", "symbols", "include", "doc", "docs", "man"];

/// `dir` has a database server's own files directly in it.
fn looks_like_data(dir: &Path) -> bool {
    const FILES: &[&str] = &[
        "ibdata1", "ib_logfile0", "#innodb_redo", "undo_001", "undo001", "aria_log_control", "mysql.ibd", "auto.cnf", "PG_VERSION", "WiredTiger", "dump.rdb", "appendonly.aof", "appendonlydir",
    ];
    // (`mysql/bin`: that `mysql` is a folder of programs.)
    if FILES.iter().any(|f| dir.join(f).exists()) || (crate::databases::mysql_ini::has_system_tables(dir) && !dir.join("mysql/bin").is_dir()) {
        return true;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        // (`PG_17_202406281`: a PostgreSQL tablespace.)
        let tablespace = || name.strip_prefix("PG_").and_then(|r| r.split_once('_')).is_some_and(|(v, c)| [v, c].iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())));
        [".ibd", ".frm", ".myd", ".mad", ".wt"].iter().any(|x| name.to_lowercase().ends_with(x)) || tablespace()
    })
}

/// What is in a version's folder that an uninstall must not delete, next to its own data folder.
#[derive(Debug, Default)]
struct Inside {
    /// The version's folder is a data folder itself (`datadir=.`): it is kept whole.
    whole: bool,
    /// Folders that hold databases, or may.
    folders: Vec<PathBuf>,
}

/// Every folder in `version`'s install folder that holds databases or may: what a database move
/// or upgrade set aside (`data.envkit-*`), one the user renamed (`data.old`), the one my.ini names,
/// one with a server's data files in it, and any folder that is none of the programs' own. An
/// error when a folder can't be read: what is in it is not known then. The version's own data
/// folder ([`root_data_folder`]) is not in the list.
fn databases_inside(data: &DataDir, id: &str, version: &str) -> Result<Inside, String> {
    let root = install_dir(data, id, version);
    let own = root_data_folder(&root);
    let server = own.parent().unwrap_or(&root).to_path_buf();
    let mut found = Inside::default();
    let folders_in = |dir: &Path| -> Result<Vec<PathBuf>, String> {
        let listed = std::fs::read_dir(dir).and_then(|rd| rd.map(|e| e.map(|e| e.path())).collect::<Result<Vec<_>, _>>());
        match listed {
            Ok(all) => Ok(all.into_iter().filter(|p| p.is_dir()).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(format!("Couldn't uninstall {id} {version}: {} can't be read ({e}), so databases in there could be lost. Nothing was removed.", dir.display())),
        }
    };
    let same = |a: &Path, b: &Path| same_folder(a, b, cfg!(windows));
    let ini = match std::fs::read(server.join("my.ini")) {
        // Notepad and MySQL's own tools save it in the computer's code page.
        Ok(bytes) if id == "mysql" => Some(String::from_utf8(bytes).unwrap_or_else(|e| crate::base::process::code_page_text(e.as_bytes()))),
        Err(e) if id == "mysql" && e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("Couldn't uninstall {id} {version}: {} can't be read ({e}), so databases in a folder it names could be lost. Nothing was removed.", server.join("my.ini").display()));
        }
        _ => None,
    };
    if let Some(named) = ini.and_then(|t| crate::databases::mysql_ini::named_datadir(&t, &server, cfg!(windows))) {
        // (`share/../x` and links read as the folder they are.)
        if let (Ok(to), Ok(top)) = (std::fs::canonicalize(&named), std::fs::canonicalize(&root)) {
            if to.starts_with(&top) && std::fs::canonicalize(&server).is_ok_and(|s| s.starts_with(&to)) {
                found.whole = true;
            } else if let Ok(rel) = to.strip_prefix(&top) {
                found.folders.push(root.join(rel));
            }
        }
    }
    // The server programs, and so its data folder, are in the version's folder or one folder down.
    let mut tops = vec![root.clone()];
    if !same(&server, &root) {
        tops.push(server.clone());
    }
    for top in &tops {
        found.whole |= looks_like_data(top);
        for dir in folders_in(top)? {
            if same(&dir, &own) || same(&dir, &server) {
                continue;
            }
            let name = dir.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            if !PROGRAM_FOLDERS.contains(&name.as_str()) {
                // (One that can't be read is kept too.)
                let empty = std::fs::read_dir(&dir).is_ok_and(|mut rd| rd.next().is_none());
                if name.starts_with("data.envkit-") || !empty {
                    found.folders.push(dir);
                }
            } else if !NEVER_DATA.contains(&name.as_str()) {
                let mut level = vec![dir];
                for _ in 0..4 {
                    let (hit, rest): (Vec<_>, Vec<_>) = level.into_iter().partition(|d| looks_like_data(d));
                    found.folders.extend(hit);
                    level = vec![];
                    for d in rest {
                        level.extend(folders_in(&d)?);
                    }
                }
            }
        }
    }
    // One inside another goes with it; what is in the version's own data folder is that folder's.
    let all = found.folders.clone();
    let mut seen: Vec<PathBuf> = vec![];
    found.folders.retain(|f| {
        let within = f.starts_with(&own) || all.iter().any(|o| f.starts_with(o) && f != o);
        let again = seen.iter().any(|s| same(s, f));
        seen.push(f.clone());
        !within && !again
    });
    Ok(found)
}

/// A name in `services/<id>` that is not taken yet: `.<kind>-<version>-<stamp>` (a dot name is
/// never listed as a version).
fn aside_name(data: &DataDir, id: &str, version: &str, kind: &str) -> PathBuf {
    let stamp = iso_now().replace([':', '-'], "").replace('.', "");
    let service_root = services_dir(data).join(id);
    let mut name = service_root.join(format!(".{kind}-{version}-{stamp}"));
    let mut n = 1;
    while std::fs::symlink_metadata(&name).is_ok() {
        n += 1;
        name = service_root.join(format!(".{kind}-{version}-{stamp}-{n}"));
    }
    name
}

/// What an uninstall moved out of a version's folder, or deleted because the user asked.
#[derive(Debug, Default)]
struct Kept {
    data: Option<PathBuf>,
    deleted: Option<PathBuf>,
    aside: Vec<PathBuf>,
}

/// Moves everything that holds databases, or may, out of the install folder that is about to be
/// removed: the version's own data folder to `services/<id>/.data-<version>-<stamp>` (or, with
/// `delete_data`, deletes that one folder), the rest ([`databases_inside`]) to
/// `services/<id>/.kept-<version>-<stamp>/`. All of it or nothing: when one can't be moved (its
/// server still runs), what was moved is put back and the error says that nothing was removed.
fn keep_databases(data: &DataDir, id: &str, version: &str, delete_data: bool) -> Result<Kept, String> {
    if !DATA_SERVICES.contains(&id) {
        return Ok(Kept::default());
    }
    let root = install_dir(data, id, version);
    let inside = databases_inside(data, id, version)?;
    if inside.whole && delete_data {
        return Err(format!(
            "Couldn't uninstall {id} {version}: its databases are in {}, next to the program files, so EnvKit won't delete them. Uninstall without deleting the data instead. Nothing was removed.",
            root.display()
        ));
    }
    let kept_in = aside_name(data, id, version, "kept");
    let mut moved: Vec<(PathBuf, PathBuf)> = vec![];
    let done = move_databases(data, id, version, delete_data, &inside, &kept_in, &mut moved);
    if done.is_err() {
        for (from, to) in moved.iter().rev() {
            if let Err(e) = std::fs::rename(to, from) {
                tracing::error!("uninstall {id} {version}: {} could not be put back from {}: {e}", from.display(), to.display());
            }
        }
        // (Goes only when it is empty.)
        let _ = std::fs::remove_dir(&kept_in);
    }
    done
}

fn move_databases(data: &DataDir, id: &str, version: &str, delete_data: bool, inside: &Inside, kept_in: &Path, moved: &mut Vec<(PathBuf, PathBuf)>) -> Result<Kept, String> {
    let root = install_dir(data, id, version);
    let mut out = Kept::default();
    let mut put = |from: &Path, to: &Path, what: &str| -> Result<(), String> {
        std::fs::rename(from, to).map_err(|e| {
            format!("Couldn't uninstall {id} {version}: {what} {} could not be moved aside ({e}). Stop the server and close anything using its files, then try again. Nothing was removed.", from.display())
        })?;
        moved.push((from.to_path_buf(), to.to_path_buf()));
        Ok(())
    };
    if !inside.whole && !delete_data {
        if let Some(folder) = own_data_folder(data, id, version)? {
            let to = aside_name(data, id, version, "data");
            put(&folder, &to, "its data folder")?;
            out.data = Some(to);
        }
    }
    let folders = if inside.whole { vec![root] } else { inside.folders.clone() };
    if !folders.is_empty() {
        std::fs::create_dir_all(kept_in).map_err(|e| format!("{}: {e}", kept_in.display()))?;
    }
    for f in &folders {
        let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut to = kept_in.join(&name);
        let mut n = 1;
        while std::fs::symlink_metadata(&to).is_ok() {
            n += 1;
            to = kept_in.join(format!("{name}-{n}"));
        }
        put(f, &to, "the folder")?;
        out.aside.push(to);
    }
    // Last: nothing can fail after it.
    if delete_data {
        out.deleted = delete_version_data(data, id, version)?;
    }
    Ok(out)
}

/// The version's own data folder when it holds anything; an error when that can't be read.
fn own_data_folder(data: &DataDir, id: &str, version: &str) -> Result<Option<PathBuf>, String> {
    let folder = root_data_folder(&install_dir(data, id, version));
    match std::fs::read_dir(&folder) {
        Ok(mut rd) => Ok(rd.next().is_some().then_some(folder)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Couldn't uninstall {id} {version}: its data folder {} can't be read ({e}), so its databases could not be kept aside. Nothing was removed.", folder.display())),
    }
}

/// Electron's uninstallService (src/bundled/uninstall.ts): removes ONE version, the given one
/// or (None, as the CLI and MCP send) the active one; never every version at once. A data
/// service's non-empty data folder is moved aside first ([`keep_databases`]), never deleted. A
/// surviving version becomes the active one, the previously active one when it survives; with
/// none left the record goes. When the service folder can't be listed afterwards, the record
/// stays (other versions may be there: #92/#93 wiped siblings).
/// The version an uninstall of `id` removes: `version`, or (None: the CLI, MCP) the active one.
/// Fails, changing nothing, when that version isn't installed, when nothing is, or when no version
/// is named and none is active (the message lists what is there). The engine checks this before
/// it stops anything; [`uninstall`] checks it again.
pub fn uninstall_target(data: &DataDir, id: &str, version: Option<&str>) -> Result<String, String> {
    let active = active_version(data, id);
    let recorded = recorded_version(data, id);
    if let Some(v) = version {
        let there = install_dir(data, id, v).is_dir() || active.as_deref() == Some(v) || recorded.as_deref() == Some(v) || outside_versions(data, id).iter().any(|o| o == v);
        return if there { Ok(v.to_string()) } else { Err(format!("{id} {v} is not installed")) };
    }
    active.ok_or_else(|| {
        let mut left = installed_versions(data, id);
        for v in outside_versions(data, id) {
            if !left.contains(&v) {
                left.push(v);
            }
        }
        if left.is_empty() {
            return format!("{id} is not installed");
        }
        left.sort_by_key(|v| numeric_key(v));
        let missing = recorded.map(|r| format!(" (the recorded {r} is missing from disk)")).unwrap_or_default();
        format!("No {id} version is active{missing}, so there is no default one to uninstall. Name the version to remove: {}", left.join(", "))
    })
}

/// The version the manifest names as active, whether or not its folder is still there. Only
/// for saying that it is missing: "active" itself is [`active_version`] (folder present, or
/// the legacy `current` link).
fn recorded_version(data: &DataDir, id: &str) -> Option<String> {
    read_manifest(data).get(id).and_then(|r| r.get("version")).and_then(|v| v.as_str()).map(str::to_string)
}

pub fn uninstall(data: &DataDir, id: &str, version: Option<&str>) -> Result<Uninstalled, String> {
    uninstall_with(data, id, version, false)
}

/// What an uninstall of `id` `version` would do with its data, for the confirm dialog: the
/// version's own data folder (inside its install folder), whether it holds anything, the folder
/// a kept copy goes under (`services/<id>`), and (MySQL/MariaDB) a data folder its my.ini moved
/// outside the version, which an uninstall never touches; `keepsInside`: the other folders in the
/// version's folder that are moved out and kept. Reads only.
pub fn uninstall_plan(data: &DataDir, id: &str, version: &str) -> serde_json::Value {
    let root = install_dir(data, id, version);
    let is_data = DATA_SERVICES.contains(&id);
    let folder = root_data_folder(&root);
    let mut inside = if is_data { databases_inside(data, id, version).unwrap_or_default() } else { Inside::default() };
    if inside.whole {
        inside.folders = vec![root.clone()];
    }
    // (Not offered for deletion when the databases are next to the programs.)
    let holds = is_data && !inside.whole && std::fs::read_dir(&folder).map(|mut rd| rd.next().is_some()).unwrap_or(false);
    let outside = if id == "mysql" {
        let server = folder.parent().unwrap_or(&root).to_path_buf();
        crate::base::atomic::read_to_edit(&server.join("my.ini"))
            .ok()
            .and_then(|t| crate::databases::mysql_ini::custom_datadir(&t, &server, cfg!(windows), &crate::databases::mysql_ini::has_system_tables))
            .filter(|p| !p.starts_with(&root))
    } else {
        None
    };
    serde_json::json!({
        "dataService": is_data,
        "dataFolder": is_data.then(|| folder.display().to_string()),
        "holdsData": holds,
        "keepUnder": is_data.then(|| services_dir(data).join(id).display().to_string()),
        "outsideDataFolder": outside.map(|p| p.display().to_string()),
        "keepsInside": inside.folders.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    })
}

/// Deletes a data service's data folder inside the version's install folder, for an uninstall
/// the user asked to take the data too (`delete_data`). Never anything outside that install
/// folder: a data folder that is a link (or resolves elsewhere) is refused, nothing removed.
/// None when there was nothing to delete.
fn delete_version_data(data: &DataDir, id: &str, version: &str) -> Result<Option<PathBuf>, String> {
    if !DATA_SERVICES.contains(&id) {
        return Ok(None);
    }
    let root = install_dir(data, id, version);
    let folder = root_data_folder(&root);
    let meta = match std::fs::symlink_metadata(&folder) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Couldn't uninstall {id} {version}: its data folder {} can't be read ({e}). Nothing was removed.", folder.display())),
    };
    let inside = folder.starts_with(&root) && folder != root;
    if meta.file_type().is_symlink() || !meta.is_dir() || !inside {
        return Err(format!(
            "Couldn't uninstall {id} {version}: its data folder {} is not a plain folder inside the version's folder, so EnvKit won't delete it. Uninstall without deleting the data instead. Nothing was removed.",
            folder.display()
        ));
    }
    if std::fs::read_dir(&folder).map(|mut rd| rd.next().is_none()).unwrap_or(false) {
        return Ok(None);
    }
    std::fs::remove_dir_all(&folder).map_err(|e| {
        format!(
            "Couldn't uninstall {id} {version}: its data folder {} could not be deleted ({e}); some of it may be gone already. Stop the server and close anything using its files, then try again. The program files were not removed.",
            folder.display()
        )
    })?;
    Ok(Some(folder))
}

/// [`uninstall`], and with `delete_data` the version's own data folder is deleted instead of
/// moved aside ([`delete_version_data`]: only that folder, never `services/<id>` or another
/// version). Every other folder that may hold databases is still moved out, never deleted.
pub fn uninstall_with(data: &DataDir, id: &str, version: Option<&str>, delete_data: bool) -> Result<Uninstalled, String> {
    let target = uninstall_target(data, id, version)?;
    let active = active_version(data, id);
    let recorded = recorded_version(data, id);
    // The removed one was the active one: the active version, or the recorded one whose folder
    // is already gone.
    let removed_was_active = active.as_deref() == Some(target.as_str()) || (active.is_none() && recorded.as_deref() == Some(target.as_str()));
    let service_root = services_dir(data).join(id);
    let remove_root = install_dir(data, id, &target);
    // Which engine the removed version is, read from its binaries before they go.
    let removed_family = family_label(data, id, &target);
    let Kept { data: data_kept, deleted: data_deleted, aside: kept_aside } = keep_databases(data, id, &target, delete_data)?;
    if remove_root.exists() {
        if let Err(e) = std::fs::remove_dir_all(&remove_root) {
            tracing::warn!("uninstall {id}: some files at {} could not be removed ({e}); still marked uninstalled", remove_root.display());
        }
    }
    let listed = match std::fs::read_dir(&service_root) {
        Ok(_) => Some(installed_versions(data, id)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(vec![]),
        Err(_) => None,
    };
    let Some(listed) = listed else {
        return Err(format!(
            "Removed {id} {target}'s files, but couldn't list {} to see which versions are left, so the service is still registered. Close anything using that folder, then try again.",
            service_root.display()
        ));
    };
    // What is left: the version folders under the data dir, plus versions that live at a folder
    // recorded outside it (the active one's `path`, the others' `roots`): an idle uninstall must
    // not move the active version off its outside folder.
    let mut remaining: Vec<String> = listed.into_iter().filter(|v| *v != target).collect();
    for v in outside_versions(data, id) {
        if v != target && !remaining.contains(&v) {
            remaining.push(v);
        }
    }
    let mut out = Uninstalled { version: Some(target.clone()), data_kept, data_deleted, kept_aside, ..Default::default() };
    if remaining.is_empty() {
        remove_record(data, id)?;
        let _ = std::fs::remove_dir(&service_root);
        return Ok(out);
    }
    if !removed_was_active {
        // An idle version went: nothing else is made active. The active one stays, or, when the
        // recorded one's folder is gone, no version is active and the answer says so.
        match (active.as_ref(), recorded.as_ref()) {
            (Some(a), _) if remaining.contains(a) => set_active(data, id, a)?,
            (Some(a), _) | (None, Some(a)) => {
                drop_active(data, id)?;
                out.note = Some(format!(
                    "The active {} {a} is missing from disk, so no version is active now. Pick the one to use from the service's versions ({}).",
                    family_label(data, id, a),
                    remaining.join(", ")
                ));
            }
            (None, None) => {}
        }
    } else {
        match successor(data, id, &target, &removed_family, &remaining) {
            Some(next) => {
                set_active(data, id, &next)?;
                if KEEP_ACTIVE_ON_INSTALL.contains(&id) {
                    out.note = Some(format!("{} {next} is the active version now. Its data is its own: the databases of {target} are not in it.", family_label(data, id, &next)));
                }
                out.activated = Some(next);
            }
            None => {
                drop_active(data, id)?;
                out.note = Some(format!(
                    "No other {} version is installed, so none was made active (the {} left keep their own data). Pick the one to use from the service's versions.",
                    removed_family,
                    remaining.iter().map(|v| format!("{} {v}", family_label(data, id, v))).collect::<Vec<_>>().join(", ")
                ));
            }
        }
    }
    // The removed version's folder outside this data dir is forgotten:
    // installed again later it is a new install under the data dir.
    forget_root(data, id, &target)?;
    Ok(out)
}

/// Whether `version` of `id` is on disk: its folder under the data dir, or a folder the manifest
/// records outside it (the active one's `path`, another's `roots`: what the classic app installed
/// elsewhere). A leading `v` is ignored.
pub fn is_installed(data: &DataDir, id: &str, version: &str) -> bool {
    let v = version.trim().trim_start_matches(['v', 'V']);
    !v.is_empty() && (install_dir(data, id, v).is_dir() || outside_versions(data, id).iter().any(|o| o == v))
}

/// Versions recorded at a folder outside the data dir that still exists: the active record's
/// `path` and the others put aside under `roots`.
fn outside_versions(data: &DataDir, id: &str) -> Vec<String> {
    let m = read_manifest(data);
    let Some(r) = m.get(id) else { return vec![] };
    let mut out = vec![];
    if let (Some(v), Some(p)) = (r.get("version").and_then(|v| v.as_str()), recorded_dir(r)) {
        if p.is_dir() {
            out.push(v.to_string());
        }
    }
    if let Some(roots) = r.get(OTHER_ROOTS).and_then(|r| r.as_object()) {
        for (v, rec) in roots {
            if recorded_dir(rec).is_some_and(|p| p.is_dir()) {
                out.push(v.clone());
            }
        }
    }
    out
}

/// The engine a version of `id` belongs to: the `mysql` service holds MariaDB and Oracle MySQL,
/// which keep their own, incompatible data. Every other service is one engine.
fn family_label(data: &DataDir, id: &str, version: &str) -> String {
    match id {
        "mysql" => if crate::databases::mysql_instances::is_mariadb_at(&install_dir(data, id, version), version) { "MariaDB" } else { "MySQL" }.to_string(),
        "postgres" => "PostgreSQL".into(),
        "mongodb" => "MongoDB".into(),
        "meilisearch" => "Meilisearch".into(),
        "minio" => "MinIO".into(),
        "valkey" => "Valkey".into(),
        "typesense" => "Typesense".into(),
        "rustfs" => "RustFS".into(),
        other => other.to_string(),
    }
}

/// The version that takes over when the active `removed` one goes. Stable releases before
/// prereleases, the highest first (numerically). A data service (`KEEP_ACTIVE_ON_INSTALL`) only
/// passes to a version of the same engine (MariaDB stays MariaDB): None when there is none, and
/// the caller leaves no version active rather than switching engines silently. A default that
/// keeps its line passes to another build of that line first (8.5.14 to 8.5.13, not to 8.6.0).
fn successor(data: &DataDir, id: &str, removed: &str, removed_family: &str, remaining: &[String]) -> Option<String> {
    let same_family = |v: &&String| !KEEP_ACTIVE_ON_INSTALL.contains(&id) || family_label(data, id, v) == removed_family;
    let candidates: Vec<&String> = remaining.iter().filter(same_family).collect();
    let stable: Vec<&String> = candidates.iter().copied().filter(|v| !is_prerelease(v)).collect();
    let mut pool = if stable.is_empty() { candidates } else { stable };
    if pool.iter().any(|v| same_line(id, removed, v)) {
        pool.retain(|v| same_line(id, removed, v));
    }
    pool.into_iter().max_by_key(|v| numeric_key(v)).cloned()
}

/// An uninstall left no active version: drops it from the record (the versions on disk and
/// their put-aside folders stay) until the user picks one. Unlike [`clear_active`] it writes no
/// `noDefault` marker: that means "no PHP could start on this PC", which is not why this happens.
fn drop_active(data: &DataDir, id: &str) -> Result<(), String> {
    let mut m = manifest_to_change(data)?;
    if let Some(record) = m.get_mut(id).and_then(|r| r.as_object_mut()) {
        for k in ["version", "path", "installedAt", RAN_FROM] {
            record.remove(k);
        }
    }
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    let path = manifest_path(data);
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    remove_legacy_link(data, id);
    Ok(())
}

/// Drops what was put aside for `version` (`roots.<version>`) from the service's record.
fn forget_root(data: &DataDir, id: &str, version: &str) -> Result<(), String> {
    let mut m = manifest_to_change(data)?;
    let Some(record) = m.get_mut(id).and_then(|r| r.as_object_mut()) else { return Ok(()) };
    let Some(roots) = record.get_mut(OTHER_ROOTS).and_then(|r| r.as_object_mut()) else { return Ok(()) };
    if roots.remove(version).is_none() {
        return Ok(());
    }
    if roots.is_empty() {
        record.remove(OTHER_ROOTS);
    }
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(m)).map_err(|e| e.to_string())?;
    let path = manifest_path(data);
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

fn remove_legacy_link(data: &DataDir, id: &str) {
    let link = legacy_link(data, id);
    if std::fs::symlink_metadata(&link).map(|m| m.file_type().is_symlink() || cfg!(windows)).unwrap_or(false) {
        // remove_file on a unix symlink and remove_dir on a Windows junction remove only the link.
        let _ = std::fs::remove_file(&link).or_else(|_| std::fs::remove_dir(&link));
    }
}

/// JavaScript's `new Date().toISOString()`.
pub fn iso_now() -> String {
    iso_of(time::OffsetDateTime::now_utc())
}

/// A unix time in milliseconds as JavaScript's toISOString writes it.
pub fn iso_ms(ms: u64) -> String {
    iso_of(time::OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000).unwrap_or(time::OffsetDateTime::UNIX_EPOCH))
}

fn iso_of(t: time::OffsetDateTime) -> String {
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second(), t.millisecond())
}

/// Installed versions of `id`, sorted.
pub fn installed_versions(data: &DataDir, id: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(services_dir(data).join(id))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter(|n| !n.starts_with('.') && n != "current" && n != "manifest.json")
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

struct HashingWriter<W: Write> {
    inner: W,
    hash: Sha256,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// The install folders being made right now (`one_at_a_time`).
static BUSY: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static BUSY_FREED: std::sync::Condvar = std::sync::Condvar::new();

/// Held while one install makes `key`; dropped, it lets the next one in.
pub(crate) struct OneAtATime(PathBuf);
impl Drop for OneAtATime {
    fn drop(&mut self) {
        let mut busy = BUSY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        busy.retain(|p| p != &self.0);
        BUSY_FREED.notify_all();
    }
}

/// One install of a folder at a time: a second one waits for the first, then sees what it left
/// (most callers find it installed and stop there). Two at once (a double toggle, the Tools page
/// and the Databases page) shared one `.tmp-<version>-<pid>` folder and cleared each other's
/// download: "...\.tmp-5.2.3-13012\download: The system cannot find the path specified. (os
/// error 3)" (phpMyAdmin and pgAdmin).
pub(crate) fn one_at_a_time(key: &Path) -> OneAtATime {
    let mut busy = BUSY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    while busy.iter().any(|p| p == key) {
        busy = BUSY_FREED.wait(busy).unwrap_or_else(std::sync::PoisonError::into_inner);
    }
    busy.push(key.to_path_buf());
    OneAtATime(key.to_path_buf())
}

/// `download_verified_with` into a work folder that something else may take away (antivirus
/// removing the file, a cleanup of the folder): the download whose file or folder is gone the
/// moment it should be there is fetched once more, into the folder made again, and a second
/// loss is explained instead of an os error (as Git's installer does).
pub(crate) fn download_into(art: &Artifact, fetch: &dyn Fetch, dest: &Path, report: Report) -> Result<(), String> {
    let folder = dest.parent().unwrap_or(dest);
    let gone = |detail: &str| {
        format!(
            "The {} download disappeared right after it was downloaded ({detail}). Antivirus software may have removed it: allow {} in your antivirus, then try again.",
            art.id,
            folder.display()
        )
    };
    // Only this download's own files: a fetch error (a file:// source that is missing) is not one.
    let lost = |e: &str| e.starts_with(&dest.display().to_string()) && is_missing_path(e);
    for attempt in 0..2 {
        match download_verified_with(art, fetch, dest, report) {
            Ok(()) if dest.is_file() => return Ok(()),
            Ok(()) if attempt == 1 => return Err(gone("the file is missing")),
            Ok(()) => {}
            Err(e) if lost(&e) && attempt == 0 => tracing::warn!("{e}; downloading {} again", art.id),
            Err(e) if lost(&e) => return Err(gone(&e)),
            Err(e) => return Err(e),
        }
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    Err(gone("the file is missing"))
}

/// An OS "not found" for a file or folder (Windows errors 2 and 3, unix ENOENT).
pub(crate) fn is_missing_path(e: &str) -> bool {
    e.contains("(os error 2)") || e.contains("(os error 3)")
}

/// Removes a temp folder on every exit path.
pub(crate) struct TempDir(pub(crate) PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Deletes the `.tmp-<version>-<pid>` work folders in `services` whose process is gone: an EnvKit
/// that is ended during an install can't clear its own. `alive` is asked right before each delete;
/// another EnvKit may be installing now. This process's own number is left alone too (the install
/// that reuses the name clears it).
pub(crate) fn remove_abandoned_installs(data: &DataDir, alive: &dyn Fn(u32) -> bool) -> Vec<PathBuf> {
    let services = services_dir(data);
    let folders = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    // pgAdmin's is in `services` itself, a service's next to its versions.
    let mut found = folders(&services);
    found.extend(found.clone().iter().flat_map(|d| folders(d)));
    found.retain(|dir| {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        let Some(pid) = name.strip_prefix(".tmp-").and_then(|n| n.rsplit_once('-')).and_then(|(_, pid)| pid.parse::<u32>().ok()) else { return false };
        // Never through a link: a folder of the user's own could be behind it.
        if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) || pid == std::process::id() || alive(pid) {
            return false;
        }
        match std::fs::remove_dir_all(dir) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("{}: a stopped install's folder stays: {e}", dir.display());
                false
            }
        }
    });
    found
}

pub fn install(data: &DataDir, art: &Artifact, fetch: &dyn Fetch) -> Result<PathBuf, String> {
    install_with(data, art, fetch, &no_report)
}

/// `install`, reporting its steps: the download (0–70 %), `Extracting archive…` (72), or
/// `Already installed` (70, the end of the download phase: the caller still configures it) when
/// the version's folder is there. The caller reports the rest. The version becomes the active
/// one unless the service keeps its active version on install ([`install_activates`]).
pub fn install_with(data: &DataDir, art: &Artifact, fetch: &dyn Fetch, report: Report) -> Result<PathBuf, String> {
    let activate = install_activates(data, &art.id, &art.version);
    install_opt(data, art, fetch, report, activate)
}

/// `install_with`, with the choice of making the version active: false leaves the manifest
/// alone, so the active version keeps its record (and the folder it names, #207).
pub fn install_opt(data: &DataDir, art: &Artifact, fetch: &dyn Fetch, report: Report, activate: bool) -> Result<PathBuf, String> {
    let parent = services_dir(data).join(&art.id);
    std::fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let target = install_dir(data, &art.id, &art.version);
    let _one = one_at_a_time(&target);
    if target.is_dir() {
        report("Already installed", Some(70.0));
    } else {
        let tmp = TempDir(parent.join(format!(".tmp-{}-{}", art.version, std::process::id())));
        let _ = std::fs::remove_dir_all(&tmp.0);
        std::fs::create_dir_all(&tmp.0).map_err(|e| e.to_string())?;
        let archive = tmp.0.join("download");
        download_into(art, fetch, &archive, report)?;
        if let Some(e) = fetch.cancelled() {
            return Err(e);
        }
        let unpacked = tmp.0.join("unpacked");
        std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
        report("Extracting archive…", Some(72.0));
        extract(art, &archive, &unpacked)?;
        if art.id == "mysql" {
            patch_install_db_scripts(&unpacked);
        }
        // Like the Electron installer (findExtractedRoot): an archive with one top folder
        // (`pgsql/`, `mariadb-11.8.9-winx64/`) installs its contents, so `bin/` and the data
        // folder sit directly in the version folder, where the Electron app keeps them.
        let root = single_root(&unpacked).unwrap_or(unpacked);
        std::fs::rename(&root, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    if activate {
        set_active(data, &art.id, &art.version)?;
    }
    Ok(target)
}

/// Electron's refreshServiceFiles: downloads an installed version's archive again (checksum
/// checked) and swaps only `subdirs` (PHP's `bin` and `ext`) into its folder; everything else
/// in it stays. Each old folder is moved aside first and put back when a later step fails, so
/// a failed download, a bad archive or a swap that can't finish leaves the install as it was.
/// `rel` is where the program's root sits inside the version folder: empty for a flat install,
/// `php-8.4.27-darwin-arm64` when the archive had a second top entry (a macOS `._` file) and
/// was installed unflattened; the same path is taken from the new archive.
/// Returns the folders swapped (one the archive lacks is skipped).
pub fn refresh_files(data: &DataDir, art: &Artifact, fetch: &dyn Fetch, rel: &Path, subdirs: &[&str]) -> Result<Vec<String>, String> {
    refresh_files_with(data, art, fetch, rel, subdirs, &no_report)
}

/// `refresh_files`, reporting the download (0–70 %), `Extracting archive…` (72) and
/// `Updating files…` (92). The caller reports the end.
pub fn refresh_files_with(data: &DataDir, art: &Artifact, fetch: &dyn Fetch, rel: &Path, subdirs: &[&str], report: Report) -> Result<Vec<String>, String> {
    if rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(format!("{}: not a folder inside the install", rel.display()));
    }
    let version_dir = install_dir(data, &art.id, &art.version);
    let target = version_dir.join(rel);
    let meta = std::fs::symlink_metadata(&version_dir).map_err(|_| format!("{} {} is not installed", art.id, art.version))?;
    if !target.is_dir() {
        return Err(format!("{} {} is not installed", art.id, art.version));
    }
    if meta.file_type().is_symlink() {
        let from = std::fs::read_link(&version_dir).map(|p| p.display().to_string()).unwrap_or_default();
        return Err(format!("{} {} is linked from {from} and isn't managed by EnvKit — update it with its own package manager.", art.id, art.version));
    }
    if art.format == Format::Raw {
        return Err(format!("{} {} is a single binary — nothing to refresh", art.id, art.version));
    }
    let _one = one_at_a_time(&version_dir);
    // Next to the version folders (a dot name is never listed as a version), on the same disk.
    let tmp = TempDir(services_dir(data).join(&art.id).join(format!(".refresh-{}-{}", art.version, std::process::id())));
    let _ = std::fs::remove_dir_all(&tmp.0);
    std::fs::create_dir_all(&tmp.0).map_err(|e| e.to_string())?;
    let archive = tmp.0.join("download");
    download_into(art, fetch, &archive, report)?;
    let unpacked = tmp.0.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
    report("Extracting archive…", Some(72.0));
    extract(art, &archive, &unpacked)?;
    if art.id == "mysql" {
        patch_install_db_scripts(&unpacked);
    }
    let root = single_root(&unpacked).unwrap_or(unpacked).join(rel);
    report("Updating files…", Some(92.0));
    swap_subdirs(&target, &root, &tmp.0, subdirs)
}

/// Moves each `subdirs` folder of `from` into `target`, its old copy parked in `park` (removed
/// with it afterwards). On a failure every folder already swapped is put back.
fn swap_subdirs(target: &Path, from: &Path, park: &Path, subdirs: &[&str]) -> Result<Vec<String>, String> {
    let mut done: Vec<(String, bool)> = vec![];
    let undo = |done: &[(String, bool)]| {
        for (sub, had_old) in done.iter().rev() {
            let _ = std::fs::remove_dir_all(target.join(sub));
            if *had_old {
                let _ = std::fs::rename(park.join(format!("old-{sub}")), target.join(sub));
            }
        }
    };
    for sub in subdirs {
        let new = from.join(sub);
        if !new.is_dir() {
            continue;
        }
        let to = target.join(sub);
        let had_old = to.exists();
        if had_old {
            if let Err(e) = std::fs::rename(&to, park.join(format!("old-{sub}"))) {
                undo(&done);
                return Err(format!("Couldn't replace {} — a file is locked. Stop {} and try again. ({e})", to.display(), target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
            }
        }
        if let Err(e) = std::fs::rename(&new, &to) {
            if had_old {
                let _ = std::fs::rename(park.join(format!("old-{sub}")), &to);
            }
            undo(&done);
            return Err(format!("{}: {e}", to.display()));
        }
        done.push((sub.to_string(), had_old));
    }
    Ok(done.into_iter().map(|(s, _)| s).collect())
}

/// The only entry of `dir` when that entry is a folder.
fn single_root(dir: &Path) -> Option<PathBuf> {
    let mut entries = std::fs::read_dir(dir).ok()?.flatten();
    let only = entries.next()?;
    (entries.next().is_none() && only.file_type().ok()?.is_dir()).then(|| only.path())
}

/// A verified copy of every downloaded archive, by sha256, in `ENVKIT_DOWNLOAD_CACHE` (unset in
/// the app; the end-to-end gates set it so a 300 MB archive is fetched once, not every run).
fn download_cache() -> Option<PathBuf> {
    std::env::var_os("ENVKIT_DOWNLOAD_CACHE").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// MariaDB's `mariadb-install-db` shell script word-splits `$basedir` and the defaults
/// arguments, so a data dir with a space (`~/Library/Application Support/…`) broke it. The
/// same fix as the Electron app's patchMariaDbInstallDbScript.
pub fn patch_install_db(text: &str) -> String {
    text.replace(" $basedir/bin $basedir/extra", " \"$basedir/bin\" \"$basedir/extra\"")
        .replace(" $defaults $defaults_group_suffix", " ${defaults:+\"$defaults\"} ${defaults_group_suffix:+\"$defaults_group_suffix\"}")
}

fn patch_install_db_scripts(root: &Path) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            patch_install_db_scripts(&p);
        } else if p.file_name().and_then(|n| n.to_str()) == Some("mariadb-install-db") {
            if let Ok(text) = std::fs::read_to_string(&p) {
                let next = patch_install_db(&text);
                if next != text {
                    let _ = std::fs::write(&p, next);
                }
            }
        }
    }
}

/// `<dest>.part`, beside `dest`.
fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

/// A download that is not in the catalog (a tool, a module): one checksum for the same file at
/// each of `urls`, the mirror first.
pub(crate) fn pinned(id: &str, version: &str, sha256: &str, urls: &[String]) -> Artifact {
    Artifact { id: id.into(), version: version.into(), os: std::env::consts::OS.into(), arch: std::env::consts::ARCH.into(), format: Format::Raw, sha256: sha256.into(), mirror: String::new(), urls: urls.to_vec() }
}

/// A test seam for a pinned download: the URL in `url_env` (file:// works) replaces `urls`, and
/// it is checked like the real ones, against the checksum in `sha_env`. Without that checksum
/// the replacement is refused: nothing is ever downloaded unchecked.
pub(crate) fn pinned_or_seam(id: &str, version: &str, sha256: &str, urls: &[String], url_env: &str, sha_env: &str) -> Result<Artifact, String> {
    let var = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    match var(url_env) {
        None => Ok(pinned(id, version, sha256, urls)),
        Some(url) => match var(sha_env) {
            Some(sha) => Ok(pinned(id, version, &sha, &[url])),
            None => Err(format!("{url_env} is set without {sha_env}: the download would not be checked")),
        },
    }
}

/// Tries each URL in turn; the first whose bytes match the checksum wins.
pub(crate) fn download_verified(art: &Artifact, fetch: &dyn Fetch, dest: &Path) -> Result<(), String> {
    download_verified_with(art, fetch, dest, &no_report)
}

/// Download steps between two whole percents (or 5 MiB when the size is unknown) are not reported.
const UNSIZED_STEP: u64 = 5 * 1024 * 1024;

/// `on` for a fetch: Electron's `Downloading… <so far> / <total>` line at each whole percent of
/// 0–70 (each 5 MiB when the size is unknown).
pub(crate) fn byte_progress<'a>(report: Report<'a>) -> impl Fn(u64, Option<u64>) + 'a {
    let last = std::cell::Cell::new(None::<u64>);
    move |n: u64, total: Option<u64>| {
        let (step, pct) = match total {
            Some(t) => {
                let pct = (n.min(t) as f64 / t as f64 * 70.0).round();
                (pct as u64, pct)
            }
            None => (n / UNSIZED_STEP, 0.0),
        };
        if last.get() == Some(step) {
            return;
        }
        last.set(Some(step));
        let size = match total {
            Some(t) => format!("{} / {}", format_bytes(n), format_bytes(t)),
            None => format_bytes(n),
        };
        report(&format!("Downloading… {size}"), Some(pct));
    }
}

/// In the error of a source dropped by [`SlowGuard`].
const TOO_SLOW: &str = "download too slow";
/// A guarded source must bring at least this much per [`SLOW_WINDOW`] (100 KB/s).
const SLOW_MIN_BYTES: u64 = if cfg!(test) { 4096 } else { 2 * 1024 * 1024 };
const SLOW_WINDOW: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 300 } else { 20_000 });

/// Ends a source that crawls while another one serves the same file: GitHub hands out a
/// connection now and then that runs at ~40 KB/s while the next one gets MB/s (a WordPress
/// create on macOS: the mirror's 37 MB zip at 44 KB/s, ~14 minutes, while
/// wordpress.org served it at 2.6 MB/s). A write after a window of [`SLOW_WINDOW`] that brought
/// less than [`SLOW_MIN_BYTES`] fails with [`TOO_SLOW`], which ends the fetch; the bytes it had
/// are dropped (the next source starts from 0).
struct SlowGuard<'a> {
    inner: &'a mut dyn Write,
    window_start: std::time::Instant,
    window_bytes: u64,
}

impl<'a> SlowGuard<'a> {
    fn new(inner: &'a mut dyn Write) -> Self {
        Self { inner, window_start: std::time::Instant::now(), window_bytes: 0 }
    }
}

impl Write for SlowGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let elapsed = self.window_start.elapsed();
        if elapsed >= SLOW_WINDOW {
            if self.window_bytes < SLOW_MIN_BYTES {
                let rate = self.window_bytes as f64 / elapsed.as_secs_f64();
                return Err(std::io::Error::other(format!("{TOO_SLOW} ({}/s)", format_bytes(rate as u64))));
            }
            self.window_start = std::time::Instant::now();
            self.window_bytes = 0;
        }
        let k = self.inner.write(buf)?;
        self.window_bytes += k as u64;
        Ok(k)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Whether source `i` may be dropped for being slow: a later source serves the same bytes (same
/// sha256) from another host. Never the last one, and never the signed copy (its bytes differ).
fn has_faster_alternative(sources: &[(&str, String)], i: usize) -> bool {
    let host = |u: &str| u.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or_default().to_ascii_lowercase();
    let (url, sha) = (&sources[i].0, &sources[i].1);
    sources[i + 1..].iter().any(|(u, s)| s == sha && host(u) != host(url) && !u.starts_with("file://"))
}

/// `download_verified`, reporting Electron's download lines: `Downloading <id> <version>…` (0),
/// then `Downloading… <so far> / <total>` at each whole percent of 0–70, and the source when a
/// later one is tried.
///
/// The bytes go to `<dest>.part`; `dest` only appears once the whole file matched the checksum.
/// A URL whose server refused to resume a cut download ([`RANGE_NOT_HONOURED`]) is started again
/// from byte 0, once.
pub(crate) fn download_verified_with(art: &Artifact, fetch: &dyn Fetch, dest: &Path, report: Report) -> Result<(), String> {
    download_sources(art, crate::services::signed_mirror::for_artifact(art).as_ref(), fetch, dest, report)
}

/// Each source with the sha256 its bytes must have: the signed copy of a mirrored Windows archive
/// first (signed_mirror.rs, Smart App Control), then the artifact's own (`candidates`).
fn sources<'a>(art: &'a Artifact, signed: Option<&'a crate::services::signed_mirror::Signed>) -> Vec<(&'a str, String)> {
    let own = art.sha256.to_ascii_lowercase();
    signed
        .map(|s| (s.url.as_str(), s.sha256.to_ascii_lowercase()))
        .into_iter()
        .chain(art.candidates().into_iter().map(|u| (u, own.clone())))
        .collect()
}

fn download_sources(art: &Artifact, signed: Option<&crate::services::signed_mirror::Signed>, fetch: &dyn Fetch, dest: &Path, report: Report) -> Result<(), String> {
    download_sources_with_cache(art, signed, fetch, dest, report, download_cache())
}

fn download_sources_with_cache(art: &Artifact, signed: Option<&crate::services::signed_mirror::Signed>, fetch: &dyn Fetch, dest: &Path, report: Report, cache: Option<PathBuf>) -> Result<(), String> {
    report(&format!("Downloading {} {}…", art.id, art.version), Some(0.0));
    let sources = sources(art, signed);
    // A cached copy of ANY source's file (the signed one first): a machine that only has the
    // original archive cached must reinstall offline.
    for (_, d) in &sources {
        if let Some(c) = cache.as_ref().map(|c| c.join(d)).filter(|c| sha256_file(c).ok().as_deref() == Some(d.as_str())) {
            if std::fs::copy(&c, dest).is_ok() {
                return Ok(());
            }
        }
    }
    let keep = |dest: &Path, want: &str| {
        if let Some(c) = cache.as_ref().map(|c| c.join(want)) {
            let _ = c.parent().map(std::fs::create_dir_all);
            let part = c.with_extension("part");
            if std::fs::copy(dest, &part).is_ok() {
                let _ = std::fs::rename(&part, c);
            }
        }
    };
    let mut errors = vec![];
    let candidates: Vec<&str> = sources.iter().map(|(u, _)| *u).collect();
    let part = part_path(dest);
    let give_up = || {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(dest);
    };
    // Each URL (a slow one dropped for a later source of the same file: [`SlowGuard`]), a second
    // time the one whose resume was refused, and last, without the guard, any that was dropped
    // for being slow: when every other source failed, a slow download still beats none.
    let mut passes: std::collections::VecDeque<(usize, &str, bool, bool)> = candidates.iter().enumerate().map(|(i, url)| (i, *url, false, has_faster_alternative(&sources, i))).collect();
    let mut slow: Vec<usize> = vec![];
    while let Some((i, url, again, guarded)) = passes.pop_front() {
        if passes.is_empty() {
            passes.extend(slow.drain(..).map(|i| (i, candidates[i], true, false)));
        }
        if let Some(e) = fetch.cancelled() {
            give_up();
            return Err(e);
        }
        if i > 0 && !again {
            report(&format!("Downloading {} {} (source {}/{})…", art.id, art.version, i + 1, candidates.len()), Some(0.0));
        }
        let file = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut w = HashingWriter { inner: std::io::BufWriter::new(file), hash: Sha256::new() };
        let on = byte_progress(report);
        let fetched = if guarded {
            let mut g = SlowGuard::new(&mut w);
            fetch.fetch_progress(url, &mut g, &on)
        } else {
            fetch.fetch_progress(url, &mut w, &on)
        };
        let fetched = fetched.and_then(|n| w.flush().map(|_| n).map_err(|e| e.to_string()));
        // Closed before it is renamed or written again (Windows).
        let HashingWriter { inner, hash } = w;
        drop(inner);
        match fetched {
            Ok(_) => {
                let got = hex(&hash.finalize());
                let want = sources[i].1.as_str();
                if got == want {
                    if let Err(e) = std::fs::rename(&part, dest) {
                        give_up();
                        return Err(format!("{}: {e}", dest.display()));
                    }
                    keep(dest, want);
                    return Ok(());
                }
                errors.push(format!("{url}: checksum mismatch (got {got}, expected {want})"));
            }
            Err(e) => {
                // A cancelled install tries no other source.
                if let Some(c) = fetch.cancelled() {
                    give_up();
                    return Err(c);
                }
                if !again && e.contains(RANGE_NOT_HONOURED) {
                    tracing::warn!("{e}; starting the download again");
                    passes.push_front((i, url, true, guarded));
                    continue;
                }
                if guarded && e.contains(TOO_SLOW) {
                    tracing::warn!("{e}; trying the next source");
                    slow.push(i);
                    if passes.is_empty() {
                        passes.extend(slow.drain(..).map(|i| (i, candidates[i], true, false)));
                    }
                    continue;
                }
                errors.push(format!("{url}: {e}"))
            }
        }
    }
    give_up();
    let hint = if !errors.is_empty() && errors.iter().all(|e| network_failure(e)) { NETWORK_HINT } else { "" };
    Err(format!("could not download {} {}: {}{hint}", art.id, art.version, errors.join("; ")))
}

/// A source that failed on the connection itself, not on what it served: a connect or read
/// that timed out, a TLS record that couldn't be decrypted (Windows schannel's "cannot decrypt
/// peer's message", often an HTTPS-inspecting antivirus or proxy), a reset or a name that didn't
/// resolve. "timed out reading response", "connection timed out", "cannot decrypt peer's message".
fn network_failure(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    !e.contains("checksum mismatch")
        && ["timed out", "connection failed", "network error", "cannot decrypt peer's message", "connection reset", "os error 10054", "os error 10060", "dns error", "dns failed", "connection was aborted"].iter().any(|m| e.contains(m))
}

/// What a download that failed on the connection at every source adds: only the user's network
/// (or what sits on it) can change that.
pub(crate) const NETWORK_HINT: &str = ". The connection failed or stalled at every download source: check the internet connection (a VPN, proxy or antivirus that inspects HTTPS can break downloads), then try again.";

fn unpack_tar(reader: impl std::io::Read, into: &Path) -> Result<(), String> {
    // Entry::unpack_in canonicalizes `into` and fails ("failed to create `<into>`") when it is
    // missing, unlike Archive::unpack; the zip branch creates it itself.
    std::fs::create_dir_all(into).map_err(|e| format!("{}: {e}", into.display()))?;
    let mut ar = tar::Archive::new(reader);
    ar.set_preserve_permissions(true);
    for entry in ar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        // unpack_in refuses `..` and absolute paths (returns false).
        if !entry.unpack_in(into).map_err(|e| format!("extract: {e}"))? {
            return Err(format!("archive entry {:?} points outside the install folder", entry.path().ok()));
        }
    }
    Ok(())
}

pub(crate) fn extract(art: &Artifact, archive: &Path, into: &Path) -> Result<(), String> {
    match art.format {
        Format::TarGz => {
            let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
            unpack_tar(flate2::read::GzDecoder::new(f), into)
        }
        Format::TarXz => {
            // Streamed: memory stays at the xz dictionary (tens of MB), whatever the tar's size.
            let f = std::io::BufReader::new(std::fs::File::open(archive).map_err(|e| e.to_string())?);
            unpack_tar(lzma_rust2::XzReader::new(f, true), into).map_err(|e| format!("xz: {e}"))
        }
        Format::Zip => {
            let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
            let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("zip: {e}"))?;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).map_err(|e| format!("zip: {e}"))?;
                // enclosed_name is None for `..`, absolute and drive-letter paths.
                let rel = entry.enclosed_name().ok_or_else(|| format!("archive entry {:?} points outside the install folder", entry.name()))?;
                let dest = into.join(&rel);
                if entry.is_dir() {
                    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                    continue;
                }
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                // A symlink (macOS EDB PostgreSQL: lib/libicudata.68.dylib → .68.2.dylib) is stored
                // as its target path; it may only point inside the install folder.
                #[cfg(unix)]
                if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                    let mut target = String::new();
                    std::io::Read::read_to_string(&mut entry, &mut target).map_err(|e| format!("zip: {e}"))?;
                    let inside = rel.parent().map(|p| p.join(&target)).unwrap_or_else(|| PathBuf::from(&target));
                    if Path::new(&target).is_absolute() || !stays_inside(&inside) {
                        return Err(format!("archive entry {:?} points outside the install folder", entry.name()));
                    }
                    let _ = std::fs::remove_file(&dest);
                    std::os::unix::fs::symlink(&target, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
                    continue;
                }
                let mut out = std::fs::File::create(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
                std::io::copy(&mut entry, &mut out).map_err(|e| format!("extract {}: {e}", dest.display()))?;
                #[cfg(unix)]
                if let Some(mode) = entry.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode & 0o755)).map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        }
        Format::Raw => {
            // A Windows executable keeps its .exe (MinIO's raw mirror asset).
            let dest = into.join(if art.os == "windows" { format!("{}.exe", art.id) } else { art.id.clone() });
            std::fs::copy(archive, &dest).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
            }
            Ok(())
        }
    }
}


/// A relative path that never climbs above where it starts (`a/../b` yes, `a/../../b` no).
#[cfg(unix)]
fn stays_inside(p: &Path) -> bool {
    let mut depth = 0i32;
    for c in p.components() {
        match c {
            std::path::Component::Normal(_) => depth += 1,
            std::path::Component::ParentDir => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            std::path::Component::CurDir => {}
            _ => return false,
        }
    }
    true
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// sha256 of a file, lowercase hex.
pub fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `body`; the first `vanish` times it then removes the download's folder (what a
    /// second install of the same version did, or antivirus taking the file).
    struct Racing {
        body: Vec<u8>,
        dir: PathBuf,
        vanish: std::sync::atomic::AtomicUsize,
    }

    impl Fetch for Racing {
        fn fetch(&self, _url: &str, out: &mut dyn Write) -> Result<u64, String> {
            out.write_all(&self.body).map_err(|e| e.to_string())?;
            if self.vanish.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                self.vanish.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                std::fs::remove_dir_all(&self.dir).map_err(|e| e.to_string())?;
            }
            Ok(self.body.len() as u64)
        }
    }

    /// An EnvKit ended during an install left its work folder for ever (395 MB after two tries).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_next_start_clears_the_installs_of_processes_that_are_gone() {
        let t = tempfile::tempdir().unwrap();
        let services = services_dir(&DataDir::new(t.path().join("data")));
        // Another EnvKit, installing right now.
        let (program, args) = if cfg!(windows) { ("ping", ["-n", "60", "127.0.0.1"].as_slice()) } else { ("sleep", ["60"].as_slice()) };
        let mut other = crate::base::process::std_command(program).args(args).stdout(std::process::Stdio::null()).spawn().unwrap();
        // No system gives out this number.
        let gone = 2_000_000_001;
        let folder = |name: String| {
            let dir = services.join(name);
            std::fs::create_dir_all(dir.join("unpacked/bin")).unwrap();
            std::fs::write(dir.join("download"), "half").unwrap();
            dir
        };
        let left = [folder(format!("mariadb/.tmp-11.8.10-{gone}")), folder(format!("mariadb/.tmp-12.0.0-rc-{gone}")), folder(format!(".tmp-pgadmin-{gone}"))];
        let kept = [
            folder(format!("mariadb/.tmp-11.8.9-{}", other.id())),
            folder(format!("redis/.tmp-8.0.0-{}", std::process::id())),
            folder("mariadb/11.8.8".into()),
            folder("mariadb/.tmp-mine".into()),
            folder(format!("mariadb/data-{gone}")),
        ];
        let e = crate::test_engine::engine(t.path());
        for _ in 0..200 {
            if left.iter().all(|d| !d.exists()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let still = left.iter().filter(|d| d.exists()).collect::<Vec<_>>();
        let lost = kept.iter().filter(|d| !d.join("download").is_file()).collect::<Vec<_>>();
        let _ = other.kill();
        let _ = other.wait();
        assert!(still.is_empty() && lost.is_empty(), "still there: {still:?}, lost: {lost:?}");
        drop(e);
    }

    #[test]
    fn a_download_whose_folder_vanished_is_fetched_again_then_explained() {
        // phpMyAdmin "...\.tmp-5.2.3-13012\download: ... (os error 3)",
        // pgAdmin "...\.tmp-pgadmin-18872\download: ... (os error 2)".
        let d = tempfile::tempdir().unwrap();
        // Unique per run, so a gate's ENVKIT_DOWNLOAD_CACHE never has it.
        let body = format!("archive for {}", d.path().display()).into_bytes();
        let a = art(d.path(), &body, vec!["https://mirror.invalid/a.zip".into()]);
        let work = d.path().join(".tmp-1.0.0-1");
        std::fs::create_dir_all(&work).unwrap();
        let dest = work.join("download");
        let once = Racing { body: body.clone(), dir: work.clone(), vanish: 1.into() };
        download_into(&a, &once, &dest, &no_report).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body, "fetched again into the folder made again");

        let always = Racing { body: body.clone(), dir: work.clone(), vanish: 9.into() };
        let e = download_into(&a, &always, &dest, &no_report).unwrap_err();
        assert!(e.starts_with("The tool download disappeared right after it was downloaded") && e.contains("antivirus"), "{e}");
        assert!(!is_missing_path("could not download tool 1.0.0: https://x: HTTP 404"));
    }

    /// Every source failed on the connection. The error says to check the network, and as the
    /// user's network it is not reported; a source that answered wrong stays as it was.
    #[test]
    fn a_download_that_failed_on_the_connection_everywhere_says_to_check_the_network() {
        struct Fails(&'static str);
        impl Fetch for Fails {
            fn fetch(&self, _: &str, _: &mut dyn Write) -> Result<u64, String> {
                Err(self.0.to_string())
            }
        }
        let d = tempfile::tempdir().unwrap();
        let body = format!("archive for {}", d.path().display()).into_bytes();
        let a = art(d.path(), &body, vec!["https://mirror.invalid/a.zip".into(), "https://upstream.invalid/a.zip".into()]);
        let dest = d.path().join("download");
        for e in ["Network Error: Network Error: Error encountered in the status line: timed out reading response", "Connection Failed: Connect error: connection timed out", "cannot decrypt peer's message"] {
            let m = download_into(&a, &Fails(e), &dest, &no_report).unwrap_err();
            assert!(m.starts_with("could not download ") && m.ends_with(NETWORK_HINT), "{m}");
            assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:services:install': Error: {m}")), "{m}");
        }
        let m = download_into(&a, &Fails("HTTP 404 Not Found"), &dest, &no_report).unwrap_err();
        assert!(!m.contains(NETWORK_HINT), "{m}");
        assert!(!crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:services:install': Error: {m}")), "{m}");
    }

    /// Env-Kit/envkit-releases#136: a mirrored Windows archive's signed copy is downloaded first and
    /// checked against ITS sha256; when it is missing or wrong, the original sources follow with
    /// the original sha256, as before.
    #[test]
    fn the_signed_copy_comes_first_with_its_own_checksum() {
        struct Served(Vec<(&'static str, Vec<u8>)>, std::sync::Mutex<Vec<String>>);
        impl Fetch for Served {
            fn fetch(&self, url: &str, out: &mut dyn Write) -> Result<u64, String> {
                self.1.lock().unwrap().push(url.to_string());
                let body = self.0.iter().find(|(u, _)| *u == url).map(|(_, b)| b.clone()).ok_or("HTTP 404 Not Found")?;
                out.write_all(&body).map_err(|e| e.to_string())?;
                Ok(body.len() as u64)
            }
        }
        let d = tempfile::tempdir().unwrap();
        // Unique per run, so a gate's ENVKIT_DOWNLOAD_CACHE never has them.
        let original = format!("original {}", d.path().display()).into_bytes();
        let signed_body = format!("signed {}", d.path().display()).into_bytes();
        let mut a = art(d.path(), &original, vec!["https://upstream.invalid/a.zip".into()]);
        a.mirror = "https://mirror.invalid/a.zip".into();
        let signed = crate::services::signed_mirror::Signed {
            id: a.id.clone(),
            version: a.version.clone(),
            os: a.os.clone(),
            arch: a.arch.clone(),
            source_sha256: a.sha256.clone(),
            url: "https://mirror.invalid/a-signed.zip".into(),
            sha256: hex(&Sha256::digest(&signed_body)),
            files: 1,
        };
        assert_eq!(sources(&a, Some(&signed)).iter().map(|(u, _)| *u).collect::<Vec<_>>(), ["https://mirror.invalid/a-signed.zip", "https://mirror.invalid/a.zip", "https://upstream.invalid/a.zip"]);

        let dest = d.path().join("download");
        // The signed URL serving the ORIGINAL bytes is a mismatch, not a pass.
        let f = Served(vec![("https://mirror.invalid/a-signed.zip", original.clone())], Default::default());
        let e = download_sources(&a, Some(&signed), &f, &dest, &no_report).unwrap_err();
        assert!(e.contains("a-signed.zip: checksum mismatch"), "{e}");

        // Not uploaded (404): the original mirror asset, checked against the original sha256.
        let f = Served(vec![("https://mirror.invalid/a.zip", original.clone())], Default::default());
        download_sources(&a, Some(&signed), &f, &dest, &no_report).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), original);

        let f = Served(vec![("https://mirror.invalid/a-signed.zip", signed_body.clone()), ("https://mirror.invalid/a.zip", original.clone())], Default::default());
        download_sources(&a, Some(&signed), &f, &dest, &no_report).unwrap();
        assert_eq!((std::fs::read(&dest).unwrap(), f.1.lock().unwrap().len()), (signed_body.clone(), 1));
    }

    /// A source that crawls while another host serves the same file: dropped for the next one
    /// (seen on a WordPress create: the mirror at 44 KB/s, wordpress.org at 2.6 MB/s). When
    /// every other source fails, the slow one is still used to the end.
    #[test]
    fn a_crawling_source_gives_way_to_the_next_and_is_kept_as_the_last_resort() {
        // The mirror drips 64 bytes every 20 ms (3.2 KB/s, under the test floor of 4 KB/0.3 s).
        struct Drip {
            body: Vec<u8>,
            upstream: Option<Vec<u8>>,
            calls: std::sync::Mutex<Vec<String>>,
        }
        impl Fetch for Drip {
            fn fetch(&self, url: &str, out: &mut dyn Write) -> Result<u64, String> {
                self.calls.lock().unwrap().push(url.to_string());
                if url.contains("upstream") {
                    let b = self.upstream.as_ref().ok_or("HTTP 404 Not Found")?;
                    out.write_all(b).map_err(|e| e.to_string())?;
                    return Ok(b.len() as u64);
                }
                for chunk in self.body.chunks(64) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    out.write_all(chunk).map_err(|e| format!("{url}: {e}"))?;
                }
                Ok(self.body.len() as u64)
            }
        }
        let d = tempfile::tempdir().unwrap();
        let body: Vec<u8> = format!("{} ", d.path().display()).bytes().cycle().take(8 * 1024).collect();
        let mut a = art(d.path(), &body, vec!["https://upstream.invalid/a.zip".into()]);
        a.mirror = "https://mirror.invalid/a.zip".into();
        assert!(has_faster_alternative(&sources(&a, None), 0) && !has_faster_alternative(&sources(&a, None), 1));
        let dest = d.path().join("download");

        let f = Drip { body: body.clone(), upstream: Some(body.clone()), calls: Default::default() };
        let t = std::time::Instant::now();
        download_sources_with_cache(&a, None, &f, &dest, &no_report, None).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(*f.calls.lock().unwrap(), ["https://mirror.invalid/a.zip", "https://upstream.invalid/a.zip"]);
        assert!(t.elapsed() < std::time::Duration::from_secs(3), "the mirror was dropped early: {:?}", t.elapsed());

        // The upstream is gone: the slow mirror again, to the end.
        let _ = std::fs::remove_file(&dest);
        let f = Drip { body: body.clone(), upstream: None, calls: Default::default() };
        download_sources_with_cache(&a, None, &f, &dest, &no_report, None).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(*f.calls.lock().unwrap(), ["https://mirror.invalid/a.zip", "https://upstream.invalid/a.zip", "https://mirror.invalid/a.zip"]);
    }

    /// The source a later one can't replace is never dropped: the only one, one on the same host,
    /// a signed copy (its bytes differ from the original's).
    #[test]
    fn only_a_source_with_a_same_file_elsewhere_is_guarded() {
        let s = |v: &[(&'static str, &str)]| v.iter().map(|(u, h)| (*u, h.to_string())).collect::<Vec<_>>();
        assert!(!has_faster_alternative(&s(&[("https://github.com/x/a.zip", "1")]), 0));
        assert!(!has_faster_alternative(&s(&[("https://github.com/x/a.zip", "1"), ("https://github.com/y/a.zip", "1")]), 0));
        assert!(!has_faster_alternative(&s(&[("https://github.com/x/a-signed.zip", "2"), ("https://github.com/x/a.zip", "1"), ("https://example.org/a.zip", "1")]), 0));
        assert!(has_faster_alternative(&s(&[("https://github.com/x/a-signed.zip", "2"), ("https://github.com/x/a.zip", "1"), ("https://example.org/a.zip", "1")]), 1));
    }

    /// Only the ORIGINAL archive in the download cache: a reinstall needs no network.
    #[test]
    fn the_cache_is_checked_for_every_source_before_the_network() {
        let d = tempfile::tempdir().unwrap();
        let original = b"original archive bytes cached".to_vec();
        let mut a = art(d.path(), &original, vec!["https://upstream.invalid/a.zip".into()]);
        a.mirror = "https://mirror.invalid/a.zip".into();
        let signed = crate::services::signed_mirror::Signed {
            id: a.id.clone(),
            version: a.version.clone(),
            os: a.os.clone(),
            arch: a.arch.clone(),
            source_sha256: a.sha256.clone(),
            url: "https://mirror.invalid/a-signed.zip".into(),
            sha256: hex(&Sha256::digest(b"signed")),
            files: 1,
        };
        let cache = d.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join(&a.sha256), &original).unwrap();
        let dest = d.path().join("download");
        struct Offline;
        impl Fetch for Offline {
            fn fetch(&self, url: &str, _: &mut dyn Write) -> Result<u64, String> {
                panic!("network used for {url}")
            }
        }
        download_sources_with_cache(&a, Some(&signed), &Offline, &dest, &no_report, Some(cache)).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), original);
    }

    #[test]
    fn two_installs_of_one_version_at_once_download_it_once() {
        // A double toggle of phpMyAdmin: the second cleared the first's `.tmp-<version>-<pid>`.
        struct Slow {
            body: Vec<u8>,
            calls: std::sync::atomic::AtomicUsize,
        }
        impl Fetch for Slow {
            fn fetch(&self, _url: &str, out: &mut dyn Write) -> Result<u64, String> {
                self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(300));
                out.write_all(&self.body).map_err(|e| e.to_string())?;
                Ok(self.body.len() as u64)
            }
        }
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let marker = d.path().display().to_string();
        let body = tar_gz(&[("tool", marker.as_bytes(), 0o755)]);
        let a = art(d.path(), &body, vec!["https://mirror.invalid/tool.tar.gz".into()]);
        let f = Slow { body, calls: 0.into() };
        let (r1, r2) = std::thread::scope(|s| {
            let one = s.spawn(|| install_opt(&data, &a, &f, &no_report, false));
            let two = s.spawn(|| install_opt(&data, &a, &f, &no_report, false));
            (one.join().unwrap(), two.join().unwrap())
        });
        let (p1, p2) = (r1.unwrap(), r2.unwrap());
        assert_eq!(p1, p2);
        assert_eq!(std::fs::read(p1.join("tool")).unwrap(), marker.as_bytes());
        assert_eq!(f.calls.load(std::sync::atomic::Ordering::SeqCst), 1, "the second waited and found it installed");
    }

    #[test]
    fn an_uninstall_moves_a_database_moves_folders_out_and_never_deletes_them() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let root = install_dir(&data, "mysql", "12.3.4").join("mariadb-12.3.4-winx64");
        for f in ["bin", "data", "data.envkit-unsure-5-1", "data.envkit-original-5", "data.envkit-failed-3"] {
            std::fs::create_dir_all(root.join(f)).unwrap();
        }
        std::fs::write(root.join("data.envkit-unsure-5-1").join("t.ibd"), b"rows").unwrap();
        let kept = keep_databases(&data, "mysql", "12.3.4", false).unwrap().aside;
        assert_eq!(kept.len(), 3, "{kept:?}");
        assert!(kept.iter().all(|p| p.parent().unwrap().file_name().unwrap().to_string_lossy().starts_with(".kept-12.3.4-")));
        assert!(kept.iter().any(|p| p.join("t.ibd").is_file()), "moved with what it holds");
        assert!(root.join("data").is_dir() && !root.join("data.envkit-original-5").exists());
        assert!(keep_databases(&data, "postgres", "17.0", false).unwrap().aside.is_empty());
    }

    /// Moving PostgreSQL to a newer version sets the target's own cluster aside next to its server
    /// programs; an uninstall of that version deleted it with the rest.
    #[test]
    fn uninstall_keeps_the_postgres_cluster_an_upgrade_set_aside() {
        for (delete_data, below) in [(false, ""), (true, ""), (false, "pgsql"), (true, "pgsql")] {
            let d = tempfile::tempdir().unwrap();
            let data = DataDir::new(d.path().join("data"));
            two_versions(&data, "postgres", "17.2", "16.6");
            let version = install_dir(&data, "postgres", "17.2");
            std::fs::remove_dir_all(version.join("bin")).unwrap();
            let bin = version.join(below).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join(if cfg!(windows) { "postgres.exe" } else { "postgres" }), b"x").unwrap();
            // the folder engine_pg_upgrade.rs sets it aside in
            let server = crate::databases::pg_upgrade::server_root(&version).unwrap();
            for (folder, text) in [("data", "17"), ("data.envkit-before-1", "17 own")] {
                std::fs::create_dir_all(server.join(folder)).unwrap();
                std::fs::write(server.join(folder).join("PG_VERSION"), text).unwrap();
            }

            let done = uninstall_with(&data, "postgres", Some("17.2"), delete_data).unwrap();
            assert!(!version.exists());
            assert_eq!(done.kept_aside.len(), 1, "delete_data {delete_data}, {below:?}");
            let kept = &done.kept_aside[0];
            assert!(kept.ends_with("data.envkit-before-1") && !kept.starts_with(&version), "{}", kept.display());
            assert_eq!(std::fs::read(kept.join("PG_VERSION")).unwrap(), b"17 own");
            assert_eq!(done.data_kept.map(|p| std::fs::read(p.join("PG_VERSION")).unwrap()), (!delete_data).then(|| b"17".to_vec()));
            assert_eq!(installed_versions(&data, "postgres"), vec!["16.6".to_string()], "a kept folder is no version");
        }
    }

    /// A MySQL/MariaDB version whose `folders` (relative to where its programs are) hold a file.
    fn mysql_version_with(data: &DataDir, below: &str, ini: &str, folders: &[&str]) -> PathBuf {
        two_versions(data, "mysql", "11.4.2", "10.11.8");
        let version = install_dir(data, "mysql", "11.4.2");
        let server = version.join(below);
        if !below.is_empty() {
            std::fs::remove_dir_all(version.join("bin")).unwrap();
        }
        for f in ["bin", "share", "lib"].iter().chain(folders) {
            std::fs::create_dir_all(server.join(f)).unwrap();
            std::fs::write(server.join(f).join("x.txt"), f.as_bytes()).unwrap();
        }
        std::fs::write(server.join("my.ini"), format!("[mysqld]\n{ini}\n")).unwrap();
        server
    }

    /// my.ini can put the data folder anywhere in the version's folder, under any name, and the
    /// user renames one to `data.old` (root_conflict_message says so): all of that went with the
    /// program files.
    #[test]
    fn uninstall_keeps_every_folder_that_may_hold_databases() {
        for below in ["", "mariadb-11.4.2-winx64"] {
            for delete_data in [false, true] {
                let d = tempfile::tempdir().unwrap();
                let data = DataDir::new(d.path().join("data"));
                let folders = ["data", "mydata", "data.old", "data.broken-5", "share/deep/shop-db", "innodb"];
                let server = mysql_version_with(&data, below, "datadir=mydata", &folders);
                std::fs::create_dir_all(server.join("mydata/mysql")).unwrap();
                std::fs::write(server.join("mydata/mysql/db.frm"), b"x").unwrap();
                std::fs::write(server.join("share/deep/shop-db/ibdata1"), b"x").unwrap();
                std::fs::create_dir_all(server.join("empty")).unwrap();

                let plan = uninstall_plan(&data, "mysql", "11.4.2");
                let planned: Vec<String> = plan["keepsInside"].as_array().map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect()).unwrap_or_default();
                let done = uninstall_with(&data, "mysql", Some("11.4.2"), delete_data).unwrap();
                assert!(!install_dir(&data, "mysql", "11.4.2").exists());
                let mut kept: Vec<String> = done.kept_aside.iter().map(|p| std::fs::read_to_string(p.join("x.txt")).unwrap()).collect();
                kept.sort();
                assert_eq!(kept, ["data.broken-5", "data.old", "innodb", "mydata", "share/deep/shop-db"], "{below:?} delete_data {delete_data}: {done:?}");
                assert_eq!(planned.len(), 5, "the dialog names them: {plan}");
                assert_eq!(done.data_kept.is_some(), !delete_data);
            }
        }
    }

    /// my.ini in the computer's code page: one `é` in it, and the folder it names was not seen.
    #[test]
    fn uninstall_keeps_the_folder_an_ansi_my_ini_names() {
        for (folder, ini) in [("docs/shop-db", &b"# caf\xe9\r\n[mysqld]\r\ndatadir=docs/shop-db\r\n"[..]), ("docs/caf\u{e9}", b"[mysqld]\r\ndatadir=docs/caf\xe9\r\n")] {
            // (The name itself is only `é` where the code page says so.)
            if !folder.is_ascii() && crate::base::process::code_page_text(b"\xe9") != "\u{e9}" {
                continue;
            }
            let d = tempfile::tempdir().unwrap();
            let data = DataDir::new(d.path().join("data"));
            let server = mysql_version_with(&data, "", "", &["data", folder]);
            std::fs::write(server.join("my.ini"), ini).unwrap();
            let done = uninstall(&data, "mysql", Some("11.4.2")).unwrap();
            let kept: Vec<String> = done.kept_aside.iter().map(|p| std::fs::read_to_string(p.join("x.txt")).unwrap()).collect();
            assert_eq!(kept, [folder]);
        }
    }

    /// The databases next to the programs (`datadir=.`): the version's folder is kept whole.
    #[test]
    fn uninstall_keeps_a_version_folder_that_is_the_data_folder() {
        for ini in ["datadir=.", "", "datadir=share/.."] {
            let d = tempfile::tempdir().unwrap();
            let data = DataDir::new(d.path().join("data"));
            let server = mysql_version_with(&data, "", ini, &["shop", "mysql", "data"]);
            std::fs::write(server.join("mysql/db.frm"), b"x").unwrap();
            std::fs::write(server.join("ibdata1"), b"rows").unwrap();
            assert!(uninstall_with(&data, "mysql", Some("11.4.2"), true).unwrap_err().ends_with("Nothing was removed."));
            assert_eq!(std::fs::read(server.join("data/x.txt")).unwrap(), b"data", "{ini:?}");
            let done = uninstall(&data, "mysql", Some("11.4.2")).unwrap();
            assert_eq!(done.kept_aside.len(), 1, "{ini:?}: {done:?}");
            for (file, text) in [("ibdata1", "rows"), ("shop/x.txt", "shop"), ("data/x.txt", "data")] {
                assert_eq!(std::fs::read(done.kept_aside[0].join(file)).unwrap(), text.as_bytes(), "{ini:?} {file}");
            }
            assert_eq!(installed_versions(&data, "mysql"), vec!["10.11.8".to_string()]);
        }
    }

    /// A folder a program still has open stops the uninstall, and everything is where it was.
    #[cfg(windows)]
    #[test]
    fn an_uninstall_that_cannot_keep_a_folder_moves_nothing() {
        for (delete_data, held) in [(false, "data"), (false, "mydata"), (true, "mydata"), (true, "data")] {
            let d = tempfile::tempdir().unwrap();
            let data = DataDir::new(d.path().join("data"));
            let server = mysql_version_with(&data, "", "datadir=mydata", &["data", "data.envkit-original-5", "mydata"]);
            let open = {
                use std::os::windows::fs::OpenOptionsExt;
                std::fs::OpenOptions::new().read(true).share_mode(0).open(server.join(held).join("x.txt")).unwrap()
            };
            let err = uninstall_with(&data, "mysql", Some("11.4.2"), delete_data).unwrap_err();
            drop(open);
            assert!(err.contains("Couldn't uninstall mysql 11.4.2"), "{err}");
            for f in ["data", "data.envkit-original-5", "mydata", "bin"] {
                assert_eq!(std::fs::read(server.join(f).join("x.txt")).unwrap(), f.as_bytes(), "delete_data {delete_data}, {held} held: {f}");
            }
            assert!(!std::fs::read_dir(services_dir(&data).join("mysql")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with('.')), "no empty kept folder is left");
        }
    }

    #[test]
    fn a_branch_holding_the_default_means_the_default() {
        let offered: Vec<String> = ["8.4.28", "8.6.0", "8.5.13"].iter().map(|s| s.to_string()).collect();
        let d = Some("8.5.13");
        for (want, got) in [(None, "8.5.13"), (Some("latest"), "8.5.13"), (Some("8"), "8.5.13"), (Some("v8"), "8.5.13"), (Some("8.5"), "8.5.13"), (Some("8.6"), "8.6.0"), (Some("8.4"), "8.4.28"), (Some("8.6.0"), "8.6.0")] {
            assert_eq!(pick_requested(&offered, d, want).as_deref(), Some(got), "{want:?}");
        }
        // No default known (nothing listed as installable): the highest offered for `latest`.
        assert_eq!(pick_requested(&offered, None, Some("latest")).as_deref(), Some("8.6.0"));
        assert_eq!(pick_requested(&offered, d, Some("9")), None);
    }

    #[test]
    fn a_request_picks_an_offered_version() {
        let offered: Vec<String> = ["8.3.36", "8.4.27", "8.4.3"].iter().map(|s| s.to_string()).collect();
        for (want, got) in [(None, Some("8.4.27")), (Some(""), Some("8.4.27")), (Some("latest"), Some("8.4.27")), (Some("Latest"), Some("8.4.27")), (Some("8.4"), Some("8.4.27")), (Some("8"), Some("8.4.27")), (Some("8.3"), Some("8.3.36")), (Some("8.4.3"), Some("8.4.3")), (Some("v8.3.36"), Some("8.3.36"))] {
            assert_eq!(pick_version(&offered, want).as_deref(), got, "{want:?}");
        }
        for want in ["8.5", "8.5.10", "8.4.20", "8.", "nightly"] {
            assert_eq!(pick_version(&offered, Some(want)), None, "{want}");
        }
        assert_eq!(pick_version(&[], Some("latest")), None);
        // `latest` is what an install with no version gets (find: the catalog's last entry), even
        // where a higher version is listed before it (Windows Mailpit 1.30.3 before 1.21.8).
        for id in catalog().into_iter().map(|a| a.id).collect::<std::collections::BTreeSet<_>>() {
            for want in [None, Some(""), Some("latest"), Some("Stable")] {
                assert_eq!(find_requested(&id, want).map(|a| a.version), find(&id).map(|a| a.version), "{id} {want:?}");
            }
        }
        if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(find_requested("mailpit", None).map(|a| a.version).as_deref(), Some("1.21.8"));
            assert_eq!(find_requested("mailpit", Some("1.30")).map(|a| a.version).as_deref(), Some("1.30.3"), "a branch still means its newest");
        }
        assert!(not_offered("PHP", "no-such-service", Some("latest")).contains("not offered in this build: it has no PHP download for"));
    }

    /// A local HTTP server answering `statuses` in turn (then the last one for every later request).
    fn server(statuses: &'static [u16]) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let n = h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let code = statuses[n.min(statuses.len() - 1)];
                let body = if code == 200 { "payload" } else { "" };
                let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        (url, hits)
    }

    #[test]
    fn a_5xx_is_tried_again_and_a_4xx_is_not() {
        let quick = [std::time::Duration::from_millis(5); 3];
        // 504 twice, then 200: the third try gets the file, and nothing from the failed tries is in it.
        let (url, hits) = server(&[504, 504, 200]);
        let mut out = vec![];
        assert_eq!(http_fetch(&url, &mut out, &quick).unwrap(), 7);
        assert_eq!(out, b"payload");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 3);
        // Always 503: the first try plus three more, then the error.
        let (url, hits) = server(&[503]);
        let err = http_fetch(&url, &mut vec![], &quick).unwrap_err();
        assert!(err.contains("503"), "{err}");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 4);
        // A 404 is final: one request.
        let (url, hits) = server(&[404]);
        assert!(http_fetch(&url, &mut vec![], &quick).unwrap_err().contains("404"));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        // A connection that is refused is tried again too (the port is closed).
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(http_fetch(&format!("http://{closed}/x"), &mut vec![], &quick).is_err());
    }

    /// Two installed versions of `id`, `active` recorded; each with a program file.
    fn two_versions(data: &DataDir, id: &str, active: &str, other: &str) {
        for v in [active, other] {
            std::fs::create_dir_all(install_dir(data, id, v).join("bin")).unwrap();
            std::fs::write(install_dir(data, id, v).join("bin/server"), b"x").unwrap();
        }
        set_active(data, id, active).unwrap();
    }

    #[test]
    fn uninstalling_a_database_version_moves_its_data_aside_never_deletes_it() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        two_versions(&data, "mysql", "11.4.2", "10.11.8");
        let db = install_dir(&data, "mysql", "11.4.2").join("data");
        std::fs::create_dir_all(db.join("shop")).unwrap();
        std::fs::write(db.join("shop/orders.ibd"), b"rows").unwrap();
        // the other version's folder is empty: nothing to keep there
        std::fs::create_dir_all(install_dir(&data, "mysql", "10.11.8").join("data")).unwrap();

        let done = uninstall(&data, "mysql", Some("11.4.2")).unwrap();
        assert_eq!(done.version.as_deref(), Some("11.4.2"));
        let kept = done.data_kept.expect("the data folder is kept");
        assert_eq!(kept.parent().unwrap(), services_dir(&data).join("mysql"));
        assert!(kept.file_name().unwrap().to_string_lossy().starts_with(".data-11.4.2-"), "{}", kept.display());
        assert_eq!(std::fs::read(kept.join("shop/orders.ibd")).unwrap(), b"rows");
        assert!(!install_dir(&data, "mysql", "11.4.2").exists());
        // the kept folder is not a version, and the survivor took over
        assert_eq!(installed_versions(&data, "mysql"), vec!["10.11.8".to_string()]);
        assert_eq!(active_version(&data, "mysql").as_deref(), Some("10.11.8"));

        // the last version: an empty data folder is just removed, the kept one stays
        let done = uninstall(&data, "mysql", Some("10.11.8")).unwrap();
        assert_eq!(done.data_kept, None);
        assert_eq!(active_version(&data, "mysql"), None);
        assert_eq!(std::fs::read(kept.join("shop/orders.ibd")).unwrap(), b"rows");
    }

    #[test]
    fn uninstall_keeps_data_unless_delete_data_and_then_deletes_only_that_versions_folder() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        two_versions(&data, "mysql", "11.4.2", "10.11.8");
        for v in ["11.4.2", "10.11.8"] {
            let db = install_dir(&data, "mysql", v).join("data/shop");
            std::fs::create_dir_all(&db).unwrap();
            std::fs::write(db.join("orders.ibd"), v.as_bytes()).unwrap();
        }
        // an earlier kept copy and a move's leftover sit in the service folder / next to data
        let earlier = services_dir(&data).join("mysql/.data-9.0.0-old");
        std::fs::create_dir_all(&earlier).unwrap();
        std::fs::write(earlier.join("x"), b"old").unwrap();
        let carry = install_dir(&data, "mysql", "11.4.2").join("data.envkit-unsure-1");
        std::fs::create_dir_all(&carry).unwrap();
        std::fs::write(carry.join("y"), b"maybe").unwrap();

        // the plan names the version's own data folder and where a kept copy goes
        let plan = uninstall_plan(&data, "mysql", "11.4.2");
        assert_eq!(plan["holdsData"], true);
        assert_eq!(plan["dataFolder"], install_dir(&data, "mysql", "11.4.2").join("data").display().to_string());
        assert_eq!(plan["keepUnder"], services_dir(&data).join("mysql").display().to_string());

        let done = uninstall_with(&data, "mysql", Some("11.4.2"), true).unwrap();
        assert_eq!(done.data_kept, None, "deleted, not kept");
        assert_eq!(done.data_deleted, Some(install_dir(&data, "mysql", "11.4.2").join("data")));
        assert!(!install_dir(&data, "mysql", "11.4.2").exists());
        // the sibling version, its data, the earlier kept copy and the move's leftover survive
        assert_eq!(std::fs::read(install_dir(&data, "mysql", "10.11.8").join("data/shop/orders.ibd")).unwrap(), b"10.11.8");
        assert_eq!(std::fs::read(earlier.join("x")).unwrap(), b"old");
        assert_eq!(done.kept_aside.len(), 1);
        assert_eq!(std::fs::read(done.kept_aside[0].join("y")).unwrap(), b"maybe");
        assert_eq!(installed_versions(&data, "mysql"), vec!["10.11.8".to_string()]);

        // the default (uninstall) keeps the data
        let done = uninstall(&data, "mysql", Some("10.11.8")).unwrap();
        assert_eq!(done.data_deleted, None);
        assert_eq!(std::fs::read(done.data_kept.unwrap().join("shop/orders.ibd")).unwrap(), b"10.11.8");
    }

    #[test]
    fn delete_data_never_touches_a_service_without_data() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        two_versions(&data, "php", "8.4.1", "8.3.9");
        let done = uninstall_with(&data, "php", Some("8.4.1"), true).unwrap();
        assert_eq!((done.data_kept, done.data_deleted), (None, None));
        assert_eq!(uninstall_plan(&data, "php", "8.3.9")["dataService"], false);
        assert_eq!(installed_versions(&data, "php"), vec!["8.3.9".to_string()]);
    }

    #[test]
    fn uninstall_without_a_version_removes_only_the_active_one() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        two_versions(&data, "postgres", "17.2", "16.6");
        // the server sits one folder down, as some archives unpack
        let nested = install_dir(&data, "postgres", "16.6").join("pgsql");
        std::fs::create_dir_all(nested.join("bin")).unwrap();
        std::fs::remove_dir_all(install_dir(&data, "postgres", "16.6").join("bin")).unwrap();
        std::fs::create_dir_all(nested.join("data/base")).unwrap();
        std::fs::write(nested.join("data/PG_VERSION"), b"16").unwrap();
        let active_data = install_dir(&data, "postgres", "17.2").join("data");
        std::fs::create_dir_all(&active_data).unwrap();
        std::fs::write(active_data.join("PG_VERSION"), b"17").unwrap();

        // None (the CLI, MCP): the active version only; the other one and its cluster stay
        let done = uninstall(&data, "postgres", None).unwrap();
        assert_eq!(done.version.as_deref(), Some("17.2"));
        assert_eq!(std::fs::read(done.data_kept.unwrap().join("PG_VERSION")).unwrap(), b"17");
        assert_eq!(std::fs::read(nested.join("data/PG_VERSION")).unwrap(), b"16");
        assert_eq!(active_version(&data, "postgres").as_deref(), Some("16.6"));

        // the nested data folder is found and kept too
        let done = uninstall(&data, "postgres", None).unwrap();
        assert_eq!(std::fs::read(done.data_kept.unwrap().join("PG_VERSION")).unwrap(), b"16");
        assert_eq!(uninstall(&data, "postgres", None).unwrap_err(), "postgres is not installed", "nothing left: an error, not a silent no-op");
    }

    #[test]
    fn uninstalling_a_service_without_data_removes_its_folder() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        two_versions(&data, "php", "8.4.1", "8.3.9");
        // a folder that merely is called data is not a database: php is not a data service
        std::fs::create_dir_all(install_dir(&data, "php", "8.4.1").join("data")).unwrap();
        std::fs::write(install_dir(&data, "php", "8.4.1").join("data/x"), b"x").unwrap();
        let done = uninstall(&data, "php", None).unwrap();
        assert_eq!((done.version.as_deref(), done.data_kept), (Some("8.4.1"), None));
        assert_eq!(installed_versions(&data, "php"), vec!["8.3.9".to_string()]);
        uninstall(&data, "php", None).unwrap();
        assert!(!services_dir(&data).join("php").exists(), "the empty service folder goes with its last version");
    }

    #[test]
    fn http_fetch_reports_bytes_and_content_length() {
        let (url, _) = server(&[200]);
        let seen = std::sync::Mutex::new(vec![]);
        let mut out = vec![];
        http_fetch_progress(&url, &mut out, &[], &|n, t| seen.lock().unwrap().push((n, t))).unwrap();
        assert_eq!(out, b"payload");
        assert_eq!(seen.lock().unwrap().last(), Some(&(7, Some(7))));
    }

    #[test]
    fn the_size_comes_from_a_head_request() {
        assert_eq!(head_size(&server(&[200]).0), Some(7));
        assert_eq!(head_size(&server(&[404]).0), None);
    }

    /// What one request of [`range_server`] gets: the status line's code, the first byte sent
    /// (with a matching Content-Range when 206), how many bytes of the body go out before the
    /// connection is closed (None: all of it), and a pause before that close.
    #[derive(Clone, Copy)]
    struct Reply {
        code: u16,
        from: u64,
        send: Option<usize>,
        hold: std::time::Duration,
    }

    /// A local HTTP server for `body` at `/file` (and `/start`, which redirects there, as a GitHub
    /// release download does). `plan` picks the reply from the request's number and the start of
    /// its Range header; every request's Range and If-Range are recorded.
    #[allow(clippy::type_complexity)]
    fn range_server(body: Vec<u8>, plan: impl Fn(usize, Option<u64>) -> Reply + Send + Sync + 'static) -> (String, std::sync::Arc<std::sync::Mutex<Vec<(Option<u64>, Option<String>)>>>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let (log, body, plan) = (seen.clone(), std::sync::Arc::new(body), std::sync::Arc::new(plan));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { break };
                let (log, body, plan) = (log.clone(), body.clone(), plan.clone());
                std::thread::spawn(move || {
                    // The whole request is read first: closing with unread bytes resets the
                    // connection and the client loses what was already sent.
                    let mut head = vec![];
                    let mut buf = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&head).into_owned();
                    if head.starts_with("GET /start ") {
                        let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: /file\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        return;
                    }
                    let header = |name: &str| head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()));
                    let range = header("range").and_then(|v| v.strip_prefix("bytes=")?.strip_suffix('-')?.parse::<u64>().ok());
                    let n = {
                        let mut log = log.lock().unwrap();
                        log.push((range, header("if-range")));
                        log.len() - 1
                    };
                    let r = plan(n, range);
                    let rest = &body[(r.from as usize).min(body.len())..];
                    let cr = if r.code == 206 { format!("Content-Range: bytes {}-{}/{}\r\n", r.from, body.len() - 1, body.len()) } else { String::new() };
                    let _ = write!(s, "HTTP/1.1 {} X\r\nContent-Length: {}\r\nETag: \"v1\"\r\n{cr}Connection: close\r\n\r\n", r.code, rest.len());
                    let _ = s.write_all(&rest[..r.send.unwrap_or(rest.len()).min(rest.len())]);
                    let _ = s.flush();
                    std::thread::sleep(r.hold);
                    let _ = s.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        (base, seen)
    }

    fn noise(n: usize) -> Vec<u8> {
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    const NO_HOLD: std::time::Duration = std::time::Duration::ZERO;
    const QUICK: [std::time::Duration; 3] = [std::time::Duration::from_millis(5); 3];

    /// A server that honours Range, and cuts the connection after `cut[n]` bytes of request n.
    fn honest(cut: &'static [Option<usize>]) -> impl Fn(usize, Option<u64>) -> Reply + Send + Sync + 'static {
        move |n, range| Reply { code: if range.is_some() { 206 } else { 200 }, from: range.unwrap_or(0), send: cut.get(n).copied().flatten(), hold: NO_HOLD }
    }

    #[test]
    fn a_connection_dropped_in_the_body_is_resumed_with_a_range_request() {
        // A cut body failed the whole download (and a retry began at 0).
        let body = noise(300_000);
        // Through the redirect, as a GitHub asset: cut after 100 000 bytes, then after 50 000 more.
        let (base, seen) = range_server(body.clone(), honest(&[Some(100_000), Some(50_000), None]));
        let progress = std::sync::Mutex::new(vec![]);
        let mut out = vec![];
        let n = http_fetch_progress(&format!("{base}/start"), &mut out, &QUICK, &|n, t| progress.lock().unwrap().push((n, t))).unwrap();
        assert_eq!(n, 300_000);
        assert!(out == body, "the resumed file is the served file, byte for byte");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.iter().map(|(r, _)| *r).collect::<Vec<_>>(), vec![None, Some(100_000), Some(150_000)], "each resume asks for the bytes still missing");
        assert_eq!(seen[0].1, None);
        assert!(seen[1..].iter().all(|(_, if_range)| if_range.as_deref() == Some("\"v1\"")), "a resume names the copy it continues: {seen:?}");
        let progress = progress.into_inner().unwrap();
        assert!(progress.windows(2).all(|w| w[0].0 < w[1].0) && progress.iter().all(|(_, t)| *t == Some(300_000)), "progress never goes back");
        assert_eq!(progress.last(), Some(&(300_000, Some(300_000))));

        // Without waits (a download inside a start) a cut is final, and says where it was.
        let (base, seen) = range_server(body.clone(), honest(&[Some(100_000), None]));
        let err = http_fetch(&format!("{base}/file"), &mut vec![], &[]).unwrap_err();
        assert!(err.contains("connection cut at byte 100000 of 300000"), "{err}");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_stalled_body_is_resumed_and_a_slow_one_has_no_deadline() {
        // The server sends a third and then goes silent (longer than one read may wait): the
        // read times out and the rest comes over a new connection.
        let body = noise(90_000);
        let (base, seen) = range_server(body.clone(), |n, range| Reply { code: if range.is_some() { 206 } else { 200 }, from: range.unwrap_or(0), send: (n == 0).then_some(30_000), hold: if n == 0 { READ_TIMEOUT * 3 } else { NO_HOLD } });
        let mut out = vec![];
        http_fetch(&format!("{base}/file"), &mut out, &QUICK).unwrap();
        assert!(out == body);
        assert_eq!(seen.lock().unwrap().iter().map(|(r, _)| *r).collect::<Vec<_>>(), vec![None, Some(30_000)]);
    }

    #[test]
    fn resumes_that_bring_nothing_run_out() {
        let body = noise(50_000);
        // 10 000 bytes, then every resume is cut before its first byte.
        let (base, seen) = range_server(body, |_, range| Reply { code: if range.is_some() { 206 } else { 200 }, from: range.unwrap_or(0), send: Some(if range.is_some() { 0 } else { 10_000 }), hold: NO_HOLD });
        let mut out = vec![];
        let err = http_fetch(&format!("{base}/file"), &mut out, &QUICK).unwrap_err();
        assert!(err.contains("connection cut at byte 10000 of 50000"), "{err}");
        assert_eq!(out.len(), 10_000);
        assert_eq!(seen.lock().unwrap().len(), 1 + QUICK.len());
    }

    #[test]
    fn a_resume_the_server_does_not_honour_is_refused_and_the_download_starts_again() {
        let body = noise(120_000);
        let d = tempfile::tempdir().unwrap();
        let sha = hex(&Sha256::digest(&body));
        // The whole file (200) for a Range request: appending it would corrupt the download.
        let ignores_range = |cut_first: bool| move |n: usize, _: Option<u64>| Reply { code: 200, from: 0, send: (cut_first && n == 0).then_some(40_000), hold: NO_HOLD };
        let (base, _) = range_server(body.clone(), ignores_range(true));
        let mut out = vec![];
        let err = http_fetch(&format!("{base}/file"), &mut out, &QUICK).unwrap_err();
        assert!(err.contains(RANGE_NOT_HONOURED) && err.contains("HTTP 200"), "{err}");
        assert_eq!(out.len(), 40_000, "nothing of the refused answer was written");
        // A 206 for another offset is refused the same way.
        let (base, _) = range_server(body.clone(), |n, range| Reply { code: if range.is_some() { 206 } else { 200 }, from: range.map(|r| r - 1).unwrap_or(0), send: (n == 0).then_some(40_000), hold: NO_HOLD });
        let err = http_fetch(&format!("{base}/file"), &mut vec![], &QUICK).unwrap_err();
        assert!(err.contains(RANGE_NOT_HONOURED) && err.contains("bytes 39999-"), "{err}");
        // And a 416.
        let (base, _) = range_server(body.clone(), |n, range| Reply { code: if range.is_some() { 416 } else { 200 }, from: 0, send: (n == 0).then_some(40_000), hold: NO_HOLD });
        let err = http_fetch(&format!("{base}/file"), &mut vec![], &QUICK).unwrap_err();
        assert!(err.contains(RANGE_NOT_HONOURED) && err.contains("416"), "{err}");

        // download_verified starts that URL again from byte 0 (once) and checks the whole file.
        let (base, seen) = range_server(body.clone(), ignores_range(true));
        let dest = d.path().join("tool.zip");
        download_verified(&pinned("tool", "1.0.0", &sha, &[format!("{base}/file")]), &HttpFetch, &dest).unwrap();
        assert!(std::fs::read(&dest).unwrap() == body);
        assert!(!part_path(&dest).exists());
        assert_eq!(seen.lock().unwrap().iter().map(|(r, _)| *r).collect::<Vec<_>>(), vec![None, Some(40_000), None]);
    }

    #[test]
    fn a_resumed_download_is_checked_whole_and_a_wrong_file_is_refused() {
        let body = noise(200_000);
        let d = tempfile::tempdir().unwrap();
        let sha = hex(&Sha256::digest(&body));
        // Resumed twice, then the sha256 of the complete file is the pinned one.
        let (base, _) = range_server(body.clone(), honest(&[Some(70_000), Some(1), None]));
        let dest = d.path().join("ok.bin");
        download_verified(&pinned("tool", "1.0.0", &sha, &[format!("{base}/start")]), &HttpFetch, &dest).unwrap();
        assert_eq!(sha256_file(&dest).unwrap(), sha);
        assert!(!part_path(&dest).exists());

        // Another file under the same URL (a swapped asset, a proxy's page): refused, and neither
        // the file nor its .part is left where a caller could run it.
        let mut other = body.clone();
        other[150_000] ^= 1;
        let (base, _) = range_server(other, honest(&[Some(70_000), None]));
        let dest = d.path().join("bad.exe");
        let err = download_verified(&pinned("tool", "1.0.0", &sha, &[format!("{base}/file")]), &HttpFetch, &dest).unwrap_err();
        assert!(err.contains("checksum mismatch") && err.contains(&format!("expected {sha}")), "{err}");
        assert!(!dest.exists() && !part_path(&dest).exists());
        // The mirror serves the wrong file, upstream the right one: upstream's is kept.
        let (bad, _) = range_server(b"<html>moved</html>".to_vec(), honest(&[]));
        let (good, _) = range_server(body.clone(), honest(&[]));
        download_verified(&pinned("tool", "1.0.0", &sha, &[format!("{bad}/file"), format!("{good}/file")]), &HttpFetch, &dest).unwrap();
        assert_eq!(sha256_file(&dest).unwrap(), sha);
    }

    #[test]
    fn a_replaced_url_is_never_downloaded_unchecked() {
        let d = tempfile::tempdir().unwrap();
        let (url_env, sha_env) = ("ENVKIT_TEST_PINNED_SEAM_URL", "ENVKIT_TEST_PINNED_SEAM_SHA256");
        let real = pinned_or_seam("tool", "1.0.0", &"a".repeat(64), &["https://mirror.example/t.zip".into(), "https://up.example/t.zip".into()], url_env, sha_env).unwrap();
        assert_eq!((real.candidates(), real.sha256.as_str()), (vec!["https://mirror.example/t.zip", "https://up.example/t.zip"], "a".repeat(64).as_str()));
        let fake = d.path().join("fake.zip");
        std::fs::write(&fake, b"PK fake").unwrap();
        std::env::set_var(url_env, format!("file://{}", fake.display()));
        let err = pinned_or_seam("tool", "1.0.0", &"a".repeat(64), &[], url_env, sha_env).unwrap_err();
        assert!(err.contains("would not be checked"), "{err}");
        // With its checksum the replacement is checked like the real file.
        std::env::set_var(sha_env, "b".repeat(64));
        let art = pinned_or_seam("tool", "1.0.0", &"a".repeat(64), &[], url_env, sha_env).unwrap();
        assert!(download_verified(&art, &HttpFetch, &d.path().join("t.zip")).unwrap_err().contains("checksum mismatch"));
        std::env::set_var(sha_env, sha256_file(&fake).unwrap());
        let art = pinned_or_seam("tool", "1.0.0", &"a".repeat(64), &[], url_env, sha_env).unwrap();
        download_verified(&art, &HttpFetch, &d.path().join("t.zip")).unwrap();
        std::env::remove_var(url_env);
        std::env::remove_var(sha_env);
    }

    #[test]
    fn content_range_is_read_strictly() {
        assert_eq!(content_range("bytes 100-299/300"), Some((100, Some(300))));
        assert_eq!(content_range("bytes 100-299/*"), Some((100, None)));
        for bad in ["", "100-299/300", "bytes */300", "bytes 100/300", "bytes x-299/300", "bytes 100-299/abc", "bytes 100-299"] {
            assert_eq!(content_range(bad), None, "{bad}");
        }
    }

    #[test]
    fn install_reports_electrons_steps() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        // Incompressible, so the archive is ~300 KB and arrives in many writes. Seeded from the temp
        // folder, so its checksum is new each run: a gate's ENVKIT_DOWNLOAD_CACHE never has it.
        let mut x: u64 = 0x2545_f491_4f6c_dd1d ^ d.path().to_string_lossy().bytes().fold(0u64, |h, b| h.wrapping_mul(131).wrapping_add(u64::from(b))) | 1;
        let noise: Vec<u8> = (0..300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        let bytes = tar_gz(&[("tool", &noise, 0o755)]);
        let a = art(d.path(), &bytes, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        let seen = std::cell::RefCell::new(Vec::<(String, Option<f64>)>::new());
        let report = |m: &str, p: Option<f64>| seen.borrow_mut().push((m.to_string(), p));
        install_with(&data, &a, &HttpFetch, &report).unwrap();
        let seen = seen.take();
        assert_eq!(seen[0], ("Downloading tool 1.0.0…".to_string(), Some(0.0)), "{seen:?}");
        assert_eq!(seen.last().unwrap(), &("Extracting archive…".to_string(), Some(72.0)), "{seen:?}");
        let ticks = &seen[1..seen.len() - 1];
        assert!(ticks.len() > 3 && ticks.len() <= 71, "one line per whole percent: {ticks:?}");
        let total = format_bytes(bytes.len() as u64);
        assert!(ticks.iter().all(|(m, _)| m.starts_with("Downloading… ") && m.ends_with(&format!(" / {total}"))), "{ticks:?}");
        let pcts: Vec<f64> = ticks.iter().map(|(_, p)| p.unwrap()).collect();
        assert!(pcts.windows(2).all(|w| w[0] < w[1]) && pcts.last() == Some(&70.0), "{pcts:?}");

        // The version's folder is there: nothing is downloaded.
        let again = std::cell::RefCell::new(vec![]);
        install_with(&data, &a, &HttpFetch, &|m: &str, p| again.borrow_mut().push((m.to_string(), p))).unwrap();
        assert_eq!(again.take(), vec![("Already installed".to_string(), Some(70.0))]);
    }

    #[test]
    fn a_cancelled_install_stops_the_download_and_tries_no_other_source() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15 ^ d.path().to_string_lossy().bytes().fold(0u64, |h, b| h.wrapping_mul(131).wrapping_add(u64::from(b))) | 1;
        let noise: Vec<u8> = (0..300_000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        let bytes = tar_gz(&[("tool", &noise, 0o755)]);
        let src = format!("file://{}/src.tar.gz", d.path().display());
        let a = art(d.path(), &bytes, vec![src.clone(), src]);
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let f = Cancellable { inner: &HttpFetch, flag: flag.clone(), id: "tool".into() };
        let lines = std::cell::RefCell::new(vec![]);
        // Stop install after the first progress tick of the download.
        let report = |m: &str, _: Option<f64>| {
            lines.borrow_mut().push(m.to_string());
            if m.starts_with("Downloading… ") {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        };
        assert_eq!(install_with(&data, &a, &f, &report).unwrap_err(), "tool install cancelled");
        let lines = lines.take();
        assert!(!lines.iter().any(|l| l.contains("source 2/2") || l.starts_with("Extracting")), "{lines:?}");
        // Nothing is left: no version folder, no temp folder, and nothing recorded.
        assert!(!install_dir(&data, "tool", "1.0.0").exists());
        let left: Vec<_> = std::fs::read_dir(services_dir(&data).join("tool")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(manifest_record(&data, "tool").is_none());
        // A cancel before the download starts stops at once.
        let pre = Cancellable { inner: &HttpFetch, flag: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)), id: "tool".into() };
        assert_eq!(install_with(&data, &a, &pre, &no_report).unwrap_err(), "tool install cancelled");
    }

    #[test]
    fn bytes_read_like_electrons() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3072.0 MB");
    }

    fn tar_gz(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut b = tar::Builder::new(&mut gz);
            for (name, body, mode) in files {
                let mut h = tar::Header::new_gnu();
                h.set_size(body.len() as u64);
                h.set_mode(*mode);
                h.set_cksum();
                b.append_data(&mut h, name, *body).unwrap();
            }
            b.finish().unwrap();
        }
        gz.finish().unwrap()
    }

    #[test]
    fn tar_xz_extracts_like_tar_gz_and_rejects_other_bytes() {
        // The tar inside the .gz, recompressed as .xz (the mirrored macOS Rust toolchain's format).
        let tar_of = |files: &[(&str, &[u8], u32)]| {
            let mut out = vec![];
            std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&tar_gz(files)[..]), &mut out).unwrap();
            let mut w = lzma_rust2::XzWriter::new(vec![], lzma_rust2::XzOptions::with_preset(6)).unwrap();
            std::io::Write::write_all(&mut w, &out).unwrap();
            w.finish().unwrap()
        };
        let d = tempfile::tempdir().unwrap();
        let archive = d.path().join("download");
        std::fs::write(&archive, tar_of(&[("rust-1.0/bin/rustc", b"rustc", 0o755), ("rust-1.0/lib/rustlib/x", b"std", 0o644)])).unwrap();
        let a = Artifact { format: Format::TarXz, ..art(d.path(), b"", vec![]) };
        let into = d.path().join("out");
        std::fs::create_dir_all(&into).unwrap();
        extract(&a, &archive, &into).unwrap();
        assert_eq!(std::fs::read(into.join("rust-1.0/bin/rustc")).unwrap(), b"rustc");
        assert!(into.join("rust-1.0/lib/rustlib/x").is_file());
        // Not xz at all: an error, nothing extracted.
        std::fs::write(&archive, b"plain bytes").unwrap();
        let into2 = d.path().join("out2");
        std::fs::create_dir_all(&into2).unwrap();
        assert!(extract(&a, &archive, &into2).unwrap_err().starts_with("xz:"));
        assert_eq!(std::fs::read_dir(&into2).unwrap().count(), 0);
    }

    #[test]
    fn tar_xz_extracts_into_a_folder_that_does_not_exist_yet() {
        // A real message (Laravel Rust site): the CLI archive's binary sits at the top
        // level and ensure_laravel_cli extracts into `<work>/x`, which nothing had created.
        const REPORTED: &str = "Error occurred in handler for 'envkit:sites:createLaravelRust': Error: Laravel CLI failed: xz: extract: failed to create `~/Library/Application Support/envkit/tools/.laravel-cli-9775/x`";
        let mut tar = vec![];
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&tar_gz(&[("laravel", b"cli", 0o755)])[..]), &mut tar).unwrap();
        let mut w = lzma_rust2::XzWriter::new(vec![], lzma_rust2::XzOptions::with_preset(6)).unwrap();
        std::io::Write::write_all(&mut w, &tar).unwrap();
        let d = tempfile::tempdir().unwrap();
        let archive = d.path().join("cli.tar.xz");
        std::fs::write(&archive, w.finish().unwrap()).unwrap();
        let a = Artifact { format: Format::TarXz, ..art(d.path(), b"", vec![]) };
        let into = d.path().join(".laravel-cli-9775").join("x");
        let r = extract(&a, &archive, &into);
        assert!(r.is_ok(), "{r:?} (was: {REPORTED})");
        assert_eq!(std::fs::read(into.join("laravel")).unwrap(), b"cli");
    }

    /// The real mirrored macOS Rust toolchain (made by xz, not by the test's encoder): downloaded
    /// with its checksum, then every tar entry read through the streaming decoder (listed, not
    /// unpacked, so it runs on any OS). Opt-in, ~94 MB:
    /// `ENVKIT_LIVE_XZ=1 cargo test -p envkit-core --lib live_mirror_tar_xz -- --ignored`
    #[test]
    #[ignore]
    fn live_mirror_tar_xz_decodes() {
        if std::env::var("ENVKIT_LIVE_XZ").is_err() {
            return;
        }
        let a = catalog().into_iter().find(|a| a.id == "rust" && a.os == "macos" && a.format == Format::TarXz).unwrap();
        let d = tempfile::tempdir().unwrap();
        let dl = d.path().join("download");
        download_verified(&a, &HttpFetch, &dl).unwrap();
        let mut ar = tar::Archive::new(lzma_rust2::XzReader::new(std::io::BufReader::new(std::fs::File::open(&dl).unwrap()), true));
        let (mut files, mut bytes, mut rustc) = (0u64, 0u64, false);
        for e in ar.entries().unwrap() {
            let mut e = e.unwrap();
            let p = e.path().unwrap().to_string_lossy().replace('\\', "/");
            rustc |= p.ends_with("/bin/rustc");
            bytes += std::io::copy(&mut e, &mut std::io::sink()).unwrap();
            files += 1;
        }
        eprintln!("{files} entries, {bytes} bytes uncompressed");
        assert!(rustc && files > 100, "{files} entries, rustc {rustc}");
    }

    #[test]
    fn a_macos_entry_with_a_minimum_major_is_offered_only_on_that_macos_or_newer() {
        let e = |os: &str, v: &str| Artifact {
            id: "postgres".into(),
            version: v.into(),
            os: os.into(),
            arch: "aarch64".into(),
            format: Format::Zip,
            sha256: "0".repeat(64),
            mirror: String::new(),
            urls: vec![],
        };
        let list = || vec![e("macos", "17.2"), e("macos13", "18.7"), e("macos14", "19.0"), e("windows", "18.7"), e("macosx", "1")];
        let kept = |running| gate_min_macos(list(), running).into_iter().map(|a| format!("{} {}", a.os, a.version)).collect::<Vec<_>>();
        if cfg!(target_os = "macos") {
            assert_eq!(kept(Some(12)), ["macos 17.2", "windows 18.7"]);
            assert_eq!(kept(Some(13)), ["macos 17.2", "macos 18.7", "windows 18.7"]);
            assert_eq!(kept(Some(26)), ["macos 17.2", "macos 18.7", "macos 19.0", "windows 18.7"]);
            assert_eq!(kept(None), ["macos 17.2", "windows 18.7"], "an unknown macOS gets none of them");
        } else {
            assert_eq!(kept(Some(26)), ["macos 17.2", "windows 18.7"], "never offered off a Mac");
        }
    }

    fn art(dir: &Path, bytes: &[u8], urls: Vec<String>) -> Artifact {
        let src = dir.join("src.tar.gz");
        std::fs::write(&src, bytes).unwrap();
        Artifact {
            id: "tool".into(),
            version: "1.0.0".into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            format: Format::TarGz,
            sha256: sha256_file(&src).unwrap(),
            mirror: String::new(),
            urls,
        }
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

    #[cfg(unix)]
    #[test]
    fn zip_symlinks_are_links_and_may_not_leave_the_folder() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let link = |target: &str| {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            w.start_file("pgsql/lib/libicudata.68.2.dylib", opts).unwrap();
            w.write_all(b"MACHO").unwrap();
            w.add_symlink("pgsql/lib/libicudata.68.dylib", target, opts).unwrap();
            w.finish().unwrap().into_inner()
        };
        let mut a = art(d.path(), &link("libicudata.68.2.dylib"), vec![]);
        a.format = Format::Zip;
        a.urls = vec![format!("file://{}", d.path().join("src.tar.gz").display())];
        install(&data, &a, &HttpFetch).unwrap();
        let lib = active_dir(&data, "tool").unwrap().join("lib");
        assert!(std::fs::symlink_metadata(lib.join("libicudata.68.dylib")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(lib.join("libicudata.68.dylib")).unwrap(), b"MACHO");
        for evil in ["../../../../etc/passwd", "/etc/passwd"] {
            let mut b = art(d.path(), &link(evil), vec![format!("file://{}", d.path().join("src.tar.gz").display())]);
            b.format = Format::Zip;
            b.version = "2.0.0".into();
            assert!(install(&data, &b, &HttpFetch).unwrap_err().contains("outside"), "{evil}");
        }
    }

    #[test]
    fn zip_installs_one_top_folder_flat_and_refuses_escapes() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let good = zip_of(&[("nginx-1.28.0/nginx.exe", b"MZ"), ("nginx-1.28.0/conf/mime.types", b"types {}")]);
        let mut a = art(d.path(), &good, vec![]);
        a.format = Format::Zip;
        a.urls = vec![format!("file://{}", d.path().join("src.tar.gz").display())];
        install(&data, &a, &HttpFetch).unwrap();
        assert_eq!(std::fs::read(active_dir(&data, "tool").unwrap().join("nginx.exe")).unwrap(), b"MZ", "the one top folder is the version folder");
        assert!(active_dir(&data, "tool").unwrap().join("conf/mime.types").is_file());

        let evil = zip_of(&[("ok.txt", b"x"), ("../escaped.txt", b"x")]);
        let mut b = art(d.path(), &evil, vec![format!("file://{}", d.path().join("src.tar.gz").display())]);
        b.format = Format::Zip;
        b.version = "2.0.0".into();
        let err = install(&data, &b, &HttpFetch).unwrap_err();
        assert!(err.contains("outside"), "{err}");
        assert!(!d.path().join("data/services/escaped.txt").exists());
        assert!(!install_dir(&data, "tool", "2.0.0").exists(), "a refused archive installs nothing");
        assert_eq!(std::fs::read(active_dir(&data, "tool").unwrap().join("nginx.exe")).unwrap(), b"MZ", "the old version stays current");
    }

    #[test]
    fn remote_versions_take_their_place_in_the_order() {
        let a = |id: &str, v: &str| Artifact { id: id.into(), version: v.into(), os: "windows".into(), arch: "x86_64".into(), format: Format::Zip, sha256: String::new(), mirror: String::new(), urls: vec![] };
        let mut all = vec![a("php", "8.3.30"), a("php", "8.5.12"), a("rustfs", "1.0.3")];
        merge_in_order(&mut all, vec![a("php", "8.3.37"), a("php", "8.2.1"), a("rustfs", "1.0.6"), a("caddy", "2.11.4")]);
        let got: Vec<String> = all.iter().map(|x| format!("{} {}", x.id, x.version)).collect();
        assert_eq!(got, ["php 8.2.1", "php 8.3.30", "php 8.3.37", "php 8.5.12", "rustfs 1.0.3", "rustfs 1.0.6", "caddy 2.11.4"]);
    }

    #[test]
    fn catalog_has_windows_and_macos_builds_from_the_mirror() {
        for (os, arch, format) in [("windows", "x86_64", Format::Zip), ("macos", "aarch64", Format::TarGz)] {
            for id in ["nginx", "php", "redis", "mysql", "mailpit"] {
                let a = catalog().into_iter().find(|a| a.id == id && a.os == os && a.arch == arch).unwrap_or_else(|| panic!("no {os} {id}"));
                assert_eq!(a.format, format);
                assert!(a.mirror.starts_with("https://github.com/Env-Kit/envkit-releases/releases/download/services/"), "{}", a.mirror);
                assert_eq!(a.sha256.len(), 64);
            }
            // Each service's versions are listed lowest first, so the default is the newest.
            let php: Vec<String> = catalog().into_iter().filter(|a| a.id == "php" && a.os == os).map(|a| a.version).collect();
            // One per minor line, 7.4 → 8.5, as classic offers them (#214); no 8.0 build for macOS.
            // Both also offer 8.6.0, listed before 8.5.13 so 8.5 stays the default.
            let want: &[&str] = if os == "windows" { &["7.4.33", "8.0.30", "8.1.34", "8.2.36", "8.3.37", "8.4.28", "8.6.0", "8.5.13"] } else { &["7.4.33", "8.1.34", "8.2.36", "8.3.37", "8.4.28", "8.6.0", "8.5.13"] };
            assert_eq!(php, want, "{os}");
            // nginx: the stable line is the default, 1.28.0 stays installable (asked for by a user).
            let nginx: Vec<Artifact> = catalog().into_iter().filter(|a| a.id == "nginx" && a.os == os).collect();
            assert_eq!(nginx.iter().map(|a| a.version.as_str()).collect::<Vec<_>>(), ["1.28.0", "1.30.7"], "{os}");
            for a in &nginx {
                let want = if os == "windows" { format!("nginx-{}.zip", a.version) } else { format!("nginx-{}-darwin-arm64.tar.gz", a.version) };
                assert_eq!(a.mirror.rsplit('/').next(), Some(want.as_str()), "{}", a.mirror);
            }
            for a in catalog().into_iter().filter(|a| a.id == "php" && a.os == os) {
                let name = a.mirror.rsplit('/').next().unwrap_or_default();
                if os == "windows" {
                    assert_eq!(name, format!("php-{}.zip", a.version), "{}", a.mirror);
                } else {
                    // A rebuild of a mirrored version carries a build tag (`-gd2`): a mirrored file
                    // is never replaced in place (its name would stay the same). The
                    // folder inside the archive keeps the plain name either way.
                    let stem = format!("php-{}-darwin-arm64", a.version);
                    let tag = name.strip_prefix(&stem).and_then(|r| r.strip_suffix(".tar.gz")).unwrap_or_else(|| panic!("{}", a.mirror));
                    assert!(tag.is_empty() || (tag.starts_with('-') && tag.len() > 1 && tag[1..].chars().all(|c| c.is_ascii_alphanumeric())), "{}", a.mirror);
                }
            }
        }
        if std::env::consts::OS != "linux" {
            assert_eq!(offered_versions("php").first().map(String::as_str), Some("7.4.33"));
            // Both have php.net's 2026-11-19 patches.
            let (php85, php83, php82) = ("8.5.13", "8.3.37", "8.2.36");
            assert_eq!(find("php").unwrap().version, php85);
            assert_eq!(find_version("php", Some(php83)).unwrap().version, php83);
            assert_eq!(find_requested("php", Some("8.2")).unwrap().version, php82);
            // A branch holding the default means the default; 8.6.0 is offered, not the default.
            assert_eq!(find_requested("php", Some("8")).unwrap().version, php85);
            assert_eq!(find_requested("php", Some("v8")).unwrap().version, php85);
            assert_eq!(find_requested("php", Some("8.6")).unwrap().version, "8.6.0");
            assert_eq!(find_requested("php", Some("8.5")).unwrap().version, php85);
            assert!(find_version("php", Some("5.6.40")).is_none());
            assert_eq!(find_version("php", None).unwrap().version, php85);
            assert_eq!(find("nginx").unwrap().version, "1.30.7");
            assert_eq!(find_requested("nginx", Some("1.28")).unwrap().version, "1.28.0");
            assert_eq!(find_requested("nginx", Some("stable")).unwrap().version, "1.30.7");
        }
    }

    #[test]
    fn frankenphp_is_offered_on_windows_and_macos_only_from_the_mirror() {
        let of = |os: &str| catalog().into_iter().filter(|a| a.id == "frankenphp" && a.os == os).collect::<Vec<_>>();
        assert!(of("linux").is_empty(), "no Linux build in the Electron app either");
        for (os, format, name) in [("windows", Format::Zip, "frankenphp-1.13.0.zip"), ("macos", Format::Raw, "frankenphp-1.13.0-darwin-arm64")] {
            let v = of(os);
            assert_eq!(v.iter().map(|a| a.version.as_str()).collect::<Vec<_>>(), ["1.12.7", "1.13.0"], "{os}");
            let newest = v.last().unwrap();
            assert_eq!((newest.format, newest.mirror.as_str()), (format, format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/{name}").as_str()));
            assert!(v.iter().all(|a| a.sha256.len() == 64 && a.urls.is_empty()), "{os}: the mirror copies differ from upstream");
        }
    }

    #[test]
    fn mysql_offers_oracle_mysql_next_to_mariadb_and_defaults_to_mariadb() {
        let versions = |os: &str| catalog().into_iter().filter(|a| a.id == "mysql" && a.os == os).map(|a| a.version).collect::<Vec<_>>();
        // The classic app's Windows list: Oracle MySQL 5.7–9.7 and every MariaDB line it offers, one
        // entry per line at the patch classic's resolver offers; 11.4/12.3/13.0 sit before 11.8 so
        // the default stays MariaDB 11.8.
        assert_eq!(versions("windows"), ["5.7.44", "8.0.40", "8.4.3", "9.7.2", "10.11.20", "11.4.14", "12.3.4", "13.0.2", "11.8.10"]);
        for a in catalog().into_iter().filter(|a| a.id == "mysql" && a.os == "windows" && crate::databases::mysql_instances::is_mariadb(&a.version)) {
            assert_eq!(a.mirror, format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/mysql-{}.zip", a.version));
            assert_eq!(a.urls, [format!("https://archive.mariadb.org/mariadb-{0}/winx64-packages/mariadb-{0}-winx64.zip", a.version)]);
        }
        assert_eq!(pick_version(&versions("windows"), Some("12")).as_deref(), Some("12.3.4"));
        assert_eq!(pick_version(&versions("windows"), Some("5.7")).as_deref(), Some("5.7.44"));
        // macOS: EnvKit's source builds for macOS 12 only (no Homebrew bottle whose client binds
        // `_vidattr$NCURSES60`), the same entries as the remote catalog.
        assert_eq!(versions("macos"), ["8.4.13", "10.11.20", "12.3.4", "11.8.10"]);
        // A Mac still on one of the old bottle builds is offered the update of its own line from
        // the build's catalog alone (no remote catalog yet): the Update the dyld hint names.
        // MySQL 8.0.46 has no source build, so nothing is named for it.
        let mac = versions("macos");
        for (old, fix) in [("11.8.9", Some("11.8.10")), ("10.11.19", Some("10.11.20")), ("8.4.11", Some("8.4.13")), ("8.0.46", None)] {
            assert_eq!(crate::databases::mysql_upgrade::patch_target(old, &mac).as_deref(), fix, "{old}");
        }
        assert!(versions("linux").is_empty(), "Linux runs the distribution's MariaDB");
        for os in ["windows", "macos"] {
            // `find` takes the last entry: the default (and what an import installs) stays MariaDB.
            // Windows follows classic's resolver; the macOS builds are EnvKit's own.
            let default = "11.8.10";
            assert_eq!(catalog().into_iter().rfind(|a| a.id == "mysql" && a.os == os).unwrap().version, default, "{os}");
            for a in catalog().into_iter().filter(|a| a.id == "mysql" && a.os == os && !crate::databases::mysql_instances::is_mariadb(&a.version)) {
                let name = if os == "windows" { format!("mysql-{}.zip", a.version) } else { format!("mysql-{}-darwin-arm64.tar.gz", a.version) };
                assert_eq!(a.mirror, format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/{name}"));
                assert_eq!(a.sha256.len(), 64);
                if os == "windows" {
                    assert!(a.urls[0].starts_with("https://dev.mysql.com/get/Downloads/MySQL-") && a.urls[0].ends_with(&format!("mysql-{}-winx64.zip", a.version)), "{:?}", a.urls);
                }
            }
        }
        if std::env::consts::OS != "linux" {
            assert_eq!(find("mysql").unwrap().version, "11.8.10");
        }
    }

    #[test]
    fn install_db_script_quotes_a_spaced_basedir() {
        let script = "for dir in $basedir/bin $basedir/extra\nparse_arguments `\"$print_defaults\" $defaults $defaults_group_suffix --mysqld`\n";
        let out = patch_install_db(script);
        assert!(out.contains(r#"for dir in "$basedir/bin" "$basedir/extra""#), "{out}");
        assert!(out.contains(r#"${defaults:+"$defaults"} ${defaults_group_suffix:+"$defaults_group_suffix"}"#), "{out}");
        assert_eq!(patch_install_db(&out), out, "patching twice changes nothing");
    }

    #[test]
    fn catalog_parses_and_has_both_arches() {
        let c = catalog();
        for arch in ["x86_64", "aarch64"] {
            let m = c.iter().find(|a| a.id == "mailpit" && a.arch == arch).unwrap();
            assert_eq!(m.sha256.len(), 64);
            assert!(m.urls[0].starts_with("https://"));
        }
    }

    #[test]
    fn mirror_is_tried_before_upstream() {
        let mut a = catalog().remove(0);
        assert_eq!(a.candidates(), a.urls.iter().map(String::as_str).collect::<Vec<_>>());
        a.mirror = "https://github.com/Env-Kit/envkit-releases/releases/download/services/x".into();
        assert_eq!(a.candidates()[0], a.mirror);
    }

    #[cfg(unix)]
    #[test]
    fn installs_verifies_and_records_the_active_version() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let bytes = tar_gz(&[("tool", b"#!/bin/sh\necho hi\n", 0o755), ("LICENSE", b"x", 0o644)]);
        let missing = format!("file://{}/nope.tar.gz", d.path().display());
        let good = format!("file://{}/src.tar.gz", d.path().display());
        let a = art(d.path(), &bytes, vec![missing, good]);
        let dir = install(&data, &a, &HttpFetch).unwrap();
        assert_eq!(dir, install_dir(&data, "tool", "1.0.0"));
        let bin = active_dir(&data, "tool").unwrap().join("tool");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o111, 0o111);
        assert_eq!(installed_versions(&data, "tool"), ["1.0.0"]);
        // No temp folder left behind; a second install is a no-op that keeps current.
        assert!(std::fs::read_dir(services_dir(&data).join("tool")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".tmp")));
        install(&data, &a, &HttpFetch).unwrap();
        assert!(bin.exists());
    }

    #[test]
    fn checksum_mismatch_installs_nothing() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let bytes = tar_gz(&[("tool", b"real", 0o755)]);
        let mut a = art(d.path(), &bytes, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        a.sha256 = "0".repeat(64);
        let err = install(&data, &a, &HttpFetch).unwrap_err();
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(!install_dir(&data, "tool", "1.0.0").exists());
        assert!(active_dir(&data, "tool").is_none());
        assert!(installed_versions(&data, "tool").is_empty());
    }

    #[test]
    fn path_traversal_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        // tar::Builder refuses `..` names, so write the header by hand.
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut b = tar::Builder::new(&mut gz);
            let mut h = tar::Header::new_old();
            h.as_old_mut().name[..9].copy_from_slice(b"../escape");
            h.set_size(1);
            h.set_mode(0o644);
            h.set_cksum();
            b.append(&h, &b"x"[..]).unwrap();
            b.finish().unwrap();
        }
        let bytes = gz.finish().unwrap();
        let a = art(d.path(), &bytes, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        assert!(install(&data, &a, &HttpFetch).is_err());
        assert!(!services_dir(&data).join("escape").exists());
        assert!(!install_dir(&data, "tool", "1.0.0").exists());
    }

    #[test]
    fn all_sources_failing_names_each() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let a = Artifact {
            id: "tool".into(),
            version: "1".into(),
            os: "x".into(),
            arch: "x".into(),
            format: Format::Raw,
            sha256: "0".repeat(64),
            mirror: "file:///nope/a".into(),
            urls: vec!["file:///nope/b".into()],
        };
        let err = install(&data, &a, &HttpFetch).unwrap_err();
        assert!(err.contains("/nope/a") && err.contains("/nope/b"), "{err}");
    }

    #[test]
    fn refresh_swaps_bin_and_ext_and_keeps_the_rest() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let old = tar_gz(&[("php-1/bin/php", b"old php", 0o755), ("php-1/ext/a.so", b"old a", 0o644), ("php-1/lib/x", b"lib", 0o644)]);
        let a = art(d.path(), &old, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        let dir = install(&data, &a, &HttpFetch).unwrap();
        std::fs::write(dir.join("php.ini"), "memory_limit = 1G").unwrap();
        std::fs::write(dir.join("ext/mine.so"), "user's").unwrap();

        // A wrong checksum or a missing file changes nothing.
        let new = tar_gz(&[("php-1/bin/php", b"new php", 0o755), ("php-1/ext/a.so", b"new a", 0o644), ("php-1/ext/b.so", b"new b", 0o644)]);
        let mut bad = art(d.path(), &new, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        bad.sha256 = "1".repeat(64);
        assert!(refresh_files(&data, &bad, &HttpFetch, Path::new(""), &["bin", "ext"]).unwrap_err().contains("checksum mismatch"));
        let mut gone = bad.clone();
        gone.urls = vec!["file:///nope/x".into()];
        assert!(refresh_files(&data, &gone, &HttpFetch, Path::new(""), &["bin", "ext"]).is_err());
        assert_eq!(std::fs::read(dir.join("bin/php")).unwrap(), b"old php");
        assert!(dir.join("ext/mine.so").is_file());

        let good = art(d.path(), &new, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        assert_eq!(refresh_files(&data, &good, &HttpFetch, Path::new(""), &["bin", "ext", "sbin"]).unwrap(), ["bin", "ext"]);
        assert_eq!(std::fs::read(dir.join("bin/php")).unwrap(), b"new php");
        assert_eq!(std::fs::read(dir.join("ext/b.so")).unwrap(), b"new b");
        assert!(!dir.join("ext/mine.so").exists(), "ext/ is replaced whole, as in the Electron app");
        assert_eq!(std::fs::read_to_string(dir.join("php.ini")).unwrap(), "memory_limit = 1G");
        assert_eq!(std::fs::read(dir.join("lib/x")).unwrap(), b"lib");
        let leftovers: Vec<_> = std::fs::read_dir(services_dir(&data).join("tool")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(leftovers, [std::ffi::OsString::from("1.0.0")], "no temp folder left");
        assert!(refresh_files(&data, &Artifact { version: "9".into(), ..good.clone() }, &HttpFetch, Path::new(""), &["bin"]).unwrap_err().contains("is not installed"));
        assert!(refresh_files(&data, &good, &HttpFetch, Path::new("../x"), &["bin"]).is_err());
    }

    #[test]
    fn refresh_finds_the_root_of_an_unflattened_install() {
        // The macOS PHP tarball carries an AppleDouble `._php-1` next to `php-1/`, so it installs
        // as <version>/php-1/bin/… and the refresh swaps inside php-1.
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let old = tar_gz(&[("._php-1", b"meta", 0o644), ("php-1/bin/php", b"old", 0o755)]);
        let a = art(d.path(), &old, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        let dir = install(&data, &a, &HttpFetch).unwrap();
        assert!(dir.join("php-1/bin/php").is_file());
        let new = tar_gz(&[("._php-1", b"meta", 0o644), ("php-1/bin/php", b"new", 0o755), ("php-1/ext/a.so", b"a", 0o644)]);
        let b = art(d.path(), &new, vec![format!("file://{}/src.tar.gz", d.path().display())]);
        assert_eq!(refresh_files(&data, &b, &HttpFetch, Path::new("php-1"), &["bin", "ext"]).unwrap(), ["bin", "ext"]);
        assert_eq!(std::fs::read(dir.join("php-1/bin/php")).unwrap(), b"new");
        assert!(dir.join("php-1/ext/a.so").is_file() && !dir.join("bin").exists());
    }

    #[test]
    fn a_swap_that_fails_halfway_puts_the_old_folders_back() {
        let d = tempfile::tempdir().unwrap();
        let (target, from, park) = (d.path().join("t"), d.path().join("f"), d.path().join("p"));
        for (dir, tag) in [(&target, "old"), (&from, "new")] {
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::fs::write(dir.join("bin/php"), tag).unwrap();
        }
        std::fs::create_dir_all(target.join("ext")).unwrap();
        std::fs::write(target.join("ext/a.so"), "old").unwrap();
        std::fs::create_dir_all(from.join("ext")).unwrap();
        std::fs::create_dir_all(&park).unwrap();
        // The park already holds an `old-ext` folder with content, so parking ext fails.
        std::fs::create_dir_all(park.join("old-ext/busy")).unwrap();
        assert!(swap_subdirs(&target, &from, &park, &["bin", "ext"]).is_err());
        assert_eq!(std::fs::read_to_string(target.join("bin/php")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(target.join("ext/a.so")).unwrap(), "old");
    }
    // ---- #207: which copy of an install runs ----

    /// The #207 machine, as Windows paths on any OS: data dir D:\envkit, classic's record naming
    /// C:\ProgramData\envkit\services\mysql\8.4.4.
    const LIVE: &str = r"C:\ProgramData\envkit\services\mysql\8.4.4";
    const STALE: &str = r"D:\envkit\services\mysql\8.4.4";

    fn rec(path: &str, ran: Option<&str>) -> serde_json::Value {
        let mut r = serde_json::json!({ "version": "8.4.4", "path": path, "installedAt": "2026-07-13T10:00:00.000Z" });
        if let Some(ran) = ran {
            r["ranFrom"] = serde_json::json!(ran);
        }
        r
    }

    fn pick(record: &serde_json::Value, dirs: &[&str], with_data: &[&str], data_in_root: bool) -> Option<Root> {
        let has = |set: &[&str], p: &Path| set.iter().any(|d| same_folder(Path::new(d), p, true));
        choose_root(Path::new(STALE), record, data_in_root, false, true, &|p| has(dirs, p), &|p| has(with_data, p))
    }

    #[test]
    fn root_207_both_copies_with_data_is_a_conflict_not_the_stale_copy() {
        // 0.34.0 started MySQL on D: (the July copy). Both hold data: never a silent pick.
        let r = pick(&rec(LIVE, None), &[LIVE, STALE], &[LIVE, STALE], true);
        assert_eq!(r, Some(Root::Conflict { recorded: PathBuf::from(LIVE), derived: PathBuf::from(STALE) }));
    }

    #[test]
    fn root_207_the_recorded_folder_runs_when_the_copy_here_has_no_data() {
        // The data dir's copy holds binaries only (a move that left part of it): the live one.
        assert_eq!(pick(&rec(LIVE, None), &[LIVE, STALE], &[LIVE], true), Some(Root::Use(PathBuf::from(LIVE))));
        // No copy under the data dir at all: 0.34 said "not installed"; now the recorded one.
        assert_eq!(pick(&rec(LIVE, None), &[LIVE], &[LIVE], true), Some(Root::Use(PathBuf::from(LIVE))));
        // Neither has data yet: what classic ran last.
        assert_eq!(pick(&rec(LIVE, None), &[LIVE, STALE], &[], true), Some(Root::Use(PathBuf::from(LIVE))));
    }

    #[test]
    fn root_207_workaround_applied_the_copy_here_is_used_when_the_old_one_is_gone_or_empty() {
        // The user copied C:'s data into D: and renamed C:'s data folder: D: is the only data.
        assert_eq!(pick(&rec(LIVE, None), &[LIVE, STALE], &[STALE], true), Some(Root::Use(PathBuf::from(STALE))));
        // C: removed entirely.
        assert_eq!(pick(&rec(LIVE, None), &[STALE], &[STALE], true), Some(Root::Use(PathBuf::from(STALE))));
    }

    #[test]
    fn root_207_the_folder_this_build_last_ran_wins_over_both_having_data() {
        let to_d = rec(LIVE, Some(&STALE.to_lowercase().replace('\\', "/")));
        assert_eq!(pick(&to_d, &[LIVE, STALE], &[LIVE, STALE], true), Some(Root::Use(PathBuf::from(STALE))));
        let to_c = rec(LIVE, Some(LIVE));
        assert_eq!(pick(&to_c, &[LIVE, STALE], &[LIVE, STALE], true), Some(Root::Use(PathBuf::from(LIVE))));
        // A `ranFrom` folder that is gone counts for nothing.
        let gone = rec(LIVE, Some(r"E:\elsewhere\mysql\8.4.4"));
        assert!(matches!(pick(&gone, &[LIVE, STALE], &[LIVE, STALE], true), Some(Root::Conflict { .. })));
    }

    #[test]
    fn root_207_record_naming_this_data_dir_changes_nothing() {
        // The usual install: the record names the folder under the data dir (any spelling).
        let same = rec(&STALE.replace('\\', "/").to_uppercase(), None);
        assert_eq!(pick(&same, &[LIVE, STALE], &[LIVE, STALE], true), Some(Root::Use(PathBuf::from(STALE))));
        assert_eq!(pick(&same, &[], &[], true), None);
        // A record naming a folder that doesn't exist (classic's re-rooted move) neither.
        assert_eq!(pick(&rec(r"Z:\gone\mysql\8.4.4", None), &[STALE], &[STALE], true), Some(Root::Use(PathBuf::from(STALE))));
    }

    #[test]
    fn root_207_services_without_data_keep_the_data_dir_copy() {
        // PHP, nginx…: this build manages their files under the data dir; the recorded copy only
        // when there is no other.
        assert_eq!(pick(&rec(LIVE, None), &[LIVE, STALE], &[LIVE, STALE], false), Some(Root::Use(PathBuf::from(STALE))));
        assert_eq!(pick(&rec(LIVE, None), &[LIVE], &[], false), Some(Root::Use(PathBuf::from(LIVE))));
    }

    #[test]
    fn same_folder_windows_and_unix() {
        assert!(same_folder(Path::new(r"C:\ProgramData\EnvKit\"), Path::new("c:/programdata/envkit"), true));
        assert!(!same_folder(Path::new("/a/B"), Path::new("/a/b"), false));
        assert!(same_folder(Path::new("/a/b/"), Path::new("/a/b"), false));
    }

    /// The same on a real disk: a data dir whose services folder holds a stale copy, and a
    /// record naming another folder (an absolute one outside the data dir).
    fn two_copies(d: &Path, old_data: bool, new_data: bool) -> (DataDir, PathBuf, PathBuf) {
        let data = DataDir::new(d.join("D-envkit"));
        let live = d.join("C-ProgramData-envkit/services/mysql/8.4.4");
        let stale = install_dir(&data, "mysql", "8.4.4");
        for (root, with) in [(&live, old_data), (&stale, new_data)] {
            std::fs::create_dir_all(root.join("bin")).unwrap();
            if with {
                std::fs::create_dir_all(root.join("data/mysql")).unwrap();
                std::fs::write(root.join("data/ibdata1"), "x").unwrap();
            }
        }
        let m = serde_json::json!({ "mysql": { "version": "8.4.4", "path": live.to_string_lossy(), "installedAt": "2026-07-13T10:00:00.000Z" } });
        std::fs::write(manifest_path(&data), serde_json::to_string_pretty(&m).unwrap()).unwrap();
        (data, live, stale)
    }

    #[test]
    fn root_207_on_disk_live_folder_runs_and_is_remembered() {
        let d = tempfile::tempdir().unwrap();
        let (data, live, _stale) = two_copies(d.path(), true, false);
        assert_eq!(active_dir(&data, "mysql"), Some(live.clone()));
        assert_eq!(active_version(&data, "mysql").as_deref(), Some("8.4.4"));
        // The status poll's one-read form answers the same, and None for a service with no record.
        let recorded = active_versions(&data);
        assert_eq!((recorded("mysql").as_deref(), recorded("redis")), (Some("8.4.4"), None));
        assert!(root_conflict_message(&data, "mysql", "MySQL").is_none());
        remember_root(&data, "mysql").unwrap();
        let r = manifest_record(&data, "mysql").unwrap();
        assert_eq!(r["path"], serde_json::json!(live.to_string_lossy()));
        assert_eq!(r["ranFrom"], serde_json::json!(live.to_string_lossy()));
        assert_eq!(r["installedAt"], serde_json::json!("2026-07-13T10:00:00.000Z"), "the rest of the record stays");
        // Later the copy under the data dir gets data too (a start of an older build): the
        // remembered folder still runs, no conflict.
        std::fs::create_dir_all(install_dir(&data, "mysql", "8.4.4").join("data/mysql")).unwrap();
        assert_eq!(active_dir(&data, "mysql"), Some(live));
        assert!(root_conflict_message(&data, "mysql", "MySQL").is_none());
    }

    /// The data dir as 0.34.0 left it: adopted (switch-state.json), no `ranFrom`.
    fn adopted(data: &DataDir) {
        std::fs::write(data.root().join(crate::app::migration::STATE_FILE), r#"{"v":1,"from":"electron"}"#).unwrap();
    }

    #[test]
    fn root_207_classic_ran_last_until_adopted() {
        let (both, rec_c) = (&[LIVE, STALE][..], rec(LIVE, None));
        let has = |set: &[&str], p: &Path| set.iter().any(|d| same_folder(Path::new(d), p, true));
        let pick = |classic: bool, r: &serde_json::Value, data: &[&str]| choose_root(Path::new(STALE), r, true, classic, true, &|p| has(both, p), &|p| has(data, p));
        // Straight from classic (not adopted yet): its record is what ran, even with a copy here.
        assert_eq!(pick(true, &rec_c, both), Some(Root::Use(PathBuf::from(LIVE))));
        // Handed back to classic and updated again: classic ran last, an old `ranFrom` doesn't count.
        assert_eq!(pick(true, &rec(LIVE, Some(STALE)), both), Some(Root::Use(PathBuf::from(LIVE))));
        // Adopted by 0.34.0, which started the copy and recorded nothing: a conflict.
        assert!(matches!(pick(false, &rec_c, both), Some(Root::Conflict { .. })));
        // classic's folder emptied (its data moved here): the copy with data.
        assert_eq!(pick(true, &rec_c, &[STALE]), Some(Root::Use(PathBuf::from(STALE))));
    }

    #[test]
    fn root_207_last_run_folder_emptied_falls_back_to_the_one_with_data() {
        // This build ran C:, then the user copied the data into D: and renamed C:'s data away:
        // C: again would set up a fresh, empty server.
        assert_eq!(pick(&rec(LIVE, Some(LIVE)), &[LIVE, STALE], &[STALE], true), Some(Root::Use(PathBuf::from(STALE))));
        // Neither has data: the last one still.
        assert_eq!(pick(&rec(LIVE, Some(LIVE)), &[LIVE, STALE], &[], true), Some(Root::Use(PathBuf::from(LIVE))));
    }

    #[test]
    fn root_207_a_datadir_moved_in_my_ini_counts_as_data() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("svc/mysql/8.4.4");
        let moved = d.path().join("bigdisk/data");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::create_dir_all(moved.join("mysql")).unwrap();
        std::fs::write(moved.join("mysql/user.frm"), "").unwrap();
        assert!(!root_has_data(&root));
        std::fs::write(root.join("my.ini"), format!("[mysqld]\ndatadir={}\n", moved.display())).unwrap();
        assert!(root_has_data(&root));
    }

    #[test]
    fn root_207_adoption_stamps_classic_folders() {
        let d = tempfile::tempdir().unwrap();
        let (data, live, _stale) = two_copies(d.path(), true, true);
        assert_eq!(stamp_classic_roots(&data).unwrap(), 1);
        adopted(&data);
        assert_eq!(manifest_record(&data, "mysql").unwrap()["ranFrom"], serde_json::json!(live.to_string_lossy()));
        assert_eq!(active_dir(&data, "mysql"), Some(live));
        assert!(root_conflict_message(&data, "mysql", "MySQL").is_none());
        assert_eq!(stamp_classic_roots(&data).unwrap(), 0, "once");
    }

    #[test]
    fn root_207_on_disk_conflict_names_both_folders_and_records_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (data, live, stale) = two_copies(d.path(), true, true);
        adopted(&data);
        let before = std::fs::read_to_string(manifest_path(&data)).unwrap();
        let msg = root_conflict_message(&data, "mysql", "MySQL").expect("a conflict");
        assert!(msg.contains(&live.join("data").display().to_string()), "{msg}");
        assert!(msg.contains(&stale.join("data").display().to_string()), "{msg}");
        assert!(msg.contains("Nothing was moved or deleted"), "{msg}");
        assert!(msg.contains("last written 20"), "{msg}");
        remember_root(&data, "mysql").unwrap();
        assert_eq!(std::fs::read_to_string(manifest_path(&data)).unwrap(), before, "a conflict writes nothing");
        // Settled by renaming one data folder: the other one runs.
        std::fs::rename(live.join("data"), live.join("data.old")).unwrap();
        assert!(root_conflict_message(&data, "mysql", "MySQL").is_none());
        assert_eq!(active_dir(&data, "mysql"), Some(stale.clone()));
        remember_root(&data, "mysql").unwrap();
        assert_eq!(manifest_record(&data, "mysql").unwrap()["path"], serde_json::json!(stale.to_string_lossy()), "classic follows after a switch back");
    }

    #[test]
    fn clearing_the_default_keeps_the_versions_and_what_was_put_aside() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        // Without any record (a first PHP that can't start): none is the default.
        std::fs::create_dir_all(install_dir(&data, "php", "8.6.0")).unwrap();
        assert!(!default_cleared(&data, "php"));
        clear_active(&data, "php", false, None).unwrap();
        assert!(default_cleared(&data, "php"));
        assert_eq!(active_version(&data, "php"), None);
        assert_eq!(installed_versions(&data, "php"), vec!["8.6.0".to_string()]);
        // A version running from outside the data dir is put aside, and found again.
        let outside = d.path().join("classic").join("8.5.13");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(install_dir(&data, "php", "8.5.13")).unwrap();
        set_active(&data, "php", "8.5.13").unwrap();
        assert!(!default_cleared(&data, "php"), "a default again");
        let mut m = read_manifest(&data);
        m.get_mut("php").unwrap()["path"] = serde_json::json!(outside.to_string_lossy());
        crate::base::atomic::write_atomic(&manifest_path(&data), serde_json::to_string(&serde_json::Value::Object(m)).unwrap().as_bytes()).unwrap();
        clear_active(&data, "php", false, None).unwrap();
        assert!(default_cleared(&data, "php"));
        let r = manifest_record(&data, "php").unwrap();
        assert_eq!(r[OTHER_ROOTS]["8.5.13"]["path"], serde_json::json!(outside.to_string_lossy()), "{r}");
        // run_dir: the put-aside folder is where 8.5.13 runs once it is the default again.
        assert_eq!(run_dir(&data, "php", "8.5.13"), outside);
        assert_eq!(run_dir(&data, "php", "8.6.0"), install_dir(&data, "php", "8.6.0"));
        assert_eq!(default_state(&data, "php"), DefaultState { active: None, active_dir: None, cleared: true });
        set_active(&data, "php", "8.5.13").unwrap();
        assert_eq!(active_dir(&data, "php"), Some(outside.clone()));
        assert_eq!(run_dir(&data, "php", "8.5.13"), outside);
        assert_eq!(default_state(&data, "php"), DefaultState { active: Some("8.5.13".into()), active_dir: Some(outside), cleared: false });
        assert!(!default_cleared(&data, "php"));
    }

    #[test]
    fn the_no_default_state_keeps_why_the_start_check_failed() {
        // Start kept answering only the state, never the cause.
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        std::fs::create_dir_all(install_dir(&data, "php", "8.4.28")).unwrap();
        set_active(&data, "php", "8.4.28").unwrap();
        assert_eq!(cleared_why(&data, "php"), None);
        let why = "PHP 8.4.28 can't start on this PC: it needs the Visual C++ runtime 14.50 or newer (aka.ms/vc14).";
        clear_active(&data, "php", true, Some(why)).unwrap();
        assert_eq!(cleared_why(&data, "php").as_deref(), Some(why));
        // A later clear without a reason keeps the one recorded; a new reason replaces it.
        clear_active(&data, "php", false, None).unwrap();
        assert_eq!(cleared_why(&data, "php").as_deref(), Some(why));
        clear_active(&data, "php", false, Some("  ")).unwrap();
        assert_eq!(cleared_why(&data, "php").as_deref(), Some(why), "a blank reason is no reason");
        clear_active(&data, "php", false, Some("other")).unwrap();
        assert_eq!(cleared_why(&data, "php").as_deref(), Some("other"));
        // Making a version the default again drops it.
        set_active(&data, "php", "8.4.28").unwrap();
        assert_eq!(cleared_why(&data, "php"), None);
        assert!(manifest_record(&data, "php").unwrap().get(NO_DEFAULT_WHY).is_none());
    }

    #[test]
    fn the_no_default_state_remembers_that_envkit_stopped_the_service() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        std::fs::create_dir_all(install_dir(&data, "php", "8.6.0")).unwrap();
        set_active(&data, "php", "8.6.0").unwrap();
        clear_active(&data, "php", false, None).unwrap();
        assert!(!stopped_by_clear(&data, "php"));
        // Cleared again (an uninstall in the state) keeps what the first clear recorded.
        clear_active(&data, "php", true, None).unwrap();
        clear_active(&data, "php", false, None).unwrap();
        assert!(stopped_by_clear(&data, "php"));
        // Making a version the default ends the state, and the flag with it.
        set_active(&data, "php", "8.6.0").unwrap();
        assert!(!stopped_by_clear(&data, "php") && !default_cleared(&data, "php"));
    }

    #[test]
    fn root_207_same_version_set_active_keeps_the_recorded_folder() {
        let d = tempfile::tempdir().unwrap();
        let (data, live, stale) = two_copies(d.path(), true, false);
        // A reinstall / "make default" of 8.4.4 must not flip MySQL onto the data dir's copy.
        set_active(&data, "mysql", "8.4.4").unwrap();
        assert_eq!(manifest_record(&data, "mysql").unwrap()["path"], serde_json::json!(live.to_string_lossy()));
        assert_eq!(active_dir(&data, "mysql"), Some(live));
        // Another version is a new install under the data dir, as before.
        std::fs::create_dir_all(install_dir(&data, "mysql", "9.1.0")).unwrap();
        set_active(&data, "mysql", "9.1.0").unwrap();
        assert_eq!(active_dir(&data, "mysql"), Some(install_dir(&data, "mysql", "9.1.0")));
        let _ = stale;
    }

    #[test]
    fn root_207_switching_to_another_version_and_back_keeps_the_recorded_folder() {
        let d = tempfile::tempdir().unwrap();
        // Both copies hold data and this build ran the live one last (`ranFrom`).
        let (data, live, stale) = two_copies(d.path(), true, true);
        adopted(&data);
        stamp_classic_roots(&data).unwrap();
        assert_eq!(active_dir(&data, "mysql"), Some(live.clone()));
        let other = install_dir(&data, "mysql", "9.1.0");
        std::fs::create_dir_all(other.join("bin")).unwrap();
        // A -> B: B runs from its own folder, A's folder is put aside, not forgotten.
        set_active(&data, "mysql", "9.1.0").unwrap();
        assert_eq!(active_dir(&data, "mysql"), Some(other.clone()));
        let r = manifest_record(&data, "mysql").unwrap();
        assert_eq!(r["path"], serde_json::json!(other.to_string_lossy()));
        assert!(r.get("ranFrom").is_none(), "{r}");
        assert_eq!(r["roots"]["8.4.4"], serde_json::json!({ "path": live.to_string_lossy(), "ranFrom": live.to_string_lossy() }));
        // B again (a reinstall) keeps what was put aside.
        set_active(&data, "mysql", "9.1.0").unwrap();
        // B -> A: the live folder again, with `ranFrom`, so no conflict and never the July copy.
        set_active(&data, "mysql", "8.4.4").unwrap();
        let r = manifest_record(&data, "mysql").unwrap();
        assert_eq!(r["path"], serde_json::json!(live.to_string_lossy()));
        assert_eq!(r["ranFrom"], serde_json::json!(live.to_string_lossy()));
        assert!(r.get("roots").is_none(), "nothing left aside: {r}");
        assert_eq!(active_dir(&data, "mysql"), Some(live));
        assert!(root_conflict_message(&data, "mysql", "MySQL").is_none());
        let _ = stale;
    }

    #[test]
    fn root_207_a_record_without_ran_from_survives_the_round_trip_too() {
        let d = tempfile::tempdir().unwrap();
        // The record as classic wrote it, never started by this build: only the live folder holds data.
        let (data, live, _stale) = two_copies(d.path(), true, false);
        std::fs::create_dir_all(install_dir(&data, "mysql", "9.1.0")).unwrap();
        set_active(&data, "mysql", "9.1.0").unwrap();
        set_active(&data, "mysql", "8.4.4").unwrap();
        let r = manifest_record(&data, "mysql").unwrap();
        assert_eq!(r["path"], serde_json::json!(live.to_string_lossy()));
        assert!(r.get("ranFrom").is_none(), "{r}");
        assert_eq!(active_dir(&data, "mysql"), Some(live.clone()));
        // A folder put aside that is gone by the time of the switch back: the copy in the data dir.
        set_active(&data, "mysql", "9.1.0").unwrap();
        std::fs::remove_dir_all(&live).unwrap();
        set_active(&data, "mysql", "8.4.4").unwrap();
        assert_eq!(active_dir(&data, "mysql"), Some(install_dir(&data, "mysql", "8.4.4")));
    }

    #[test]
    fn root_207_uninstalling_a_version_forgets_its_recorded_folder() {
        let d = tempfile::tempdir().unwrap();
        let (data, live, stale) = two_copies(d.path(), true, true);
        adopted(&data);
        stamp_classic_roots(&data).unwrap();
        // B installed side by side, then made active: the folder of A is put aside.
        install(&data, &data_service(d.path(), "mysql", "9.1.0"), &HttpFetch).unwrap();
        set_active(&data, "mysql", "9.1.0").unwrap();
        assert!(manifest_record(&data, "mysql").unwrap()["roots"]["8.4.4"].is_object());
        // A uninstalled: its copy under the data dir goes, and so does what was put aside.
        assert_eq!(uninstall(&data, "mysql", Some("8.4.4")).unwrap().version.as_deref(), Some("8.4.4"));
        assert!(!stale.exists());
        let r = manifest_record(&data, "mysql").unwrap();
        assert_eq!(r["version"], serde_json::json!("9.1.0"));
        assert!(r.get("roots").is_none(), "{r}");
        assert!(live.join("data/ibdata1").is_file(), "the folder outside the data dir is not touched");
        // A installed again and made active: a new install under the data dir.
        let again = install(&data, &data_service(d.path(), "mysql", "8.4.4"), &HttpFetch).unwrap();
        set_active(&data, "mysql", "8.4.4").unwrap();
        let r = manifest_record(&data, "mysql").unwrap();
        assert_eq!(r["path"], serde_json::json!(again.to_string_lossy()));
        assert!(r.get("ranFrom").is_none() && r.get("roots").is_none(), "{r}");
        assert_eq!(active_dir(&data, "mysql"), Some(again));
    }

    #[test]
    fn root_207_uninstalling_the_active_version_forgets_its_recorded_folder_too() {
        let d = tempfile::tempdir().unwrap();
        let (data, _live, _stale) = two_copies(d.path(), true, true);
        adopted(&data);
        stamp_classic_roots(&data).unwrap();
        install(&data, &data_service(d.path(), "mysql", "9.1.0"), &HttpFetch).unwrap();
        // A (active, recorded outside the data dir) removed: B takes over, nothing is put aside.
        uninstall(&data, "mysql", Some("8.4.4")).unwrap();
        let r = manifest_record(&data, "mysql").unwrap();
        assert_eq!(r["version"], serde_json::json!("9.1.0"));
        assert!(r.get("roots").is_none(), "{r}");
        let again = install(&data, &data_service(d.path(), "mysql", "8.4.4"), &HttpFetch).unwrap();
        set_active(&data, "mysql", "8.4.4").unwrap();
        assert_eq!(active_dir(&data, "mysql"), Some(again));
    }

    #[test]
    fn a_version_under_the_data_dir_puts_nothing_aside() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for v in ["1.0.0", "2.0.0"] {
            std::fs::create_dir_all(install_dir(&data, "postgres", v)).unwrap();
        }
        set_active(&data, "postgres", "1.0.0").unwrap();
        set_active(&data, "postgres", "2.0.0").unwrap();
        let r = manifest_record(&data, "postgres").unwrap();
        let mut keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["installedAt", "path", "version"], "the record classic writes, nothing more");
    }

    fn write_manifest(data: &DataDir, m: serde_json::Value) {
        std::fs::create_dir_all(services_dir(data)).unwrap();
        std::fs::write(manifest_path(data), serde_json::to_string_pretty(&m).unwrap()).unwrap();
    }

    #[test]
    fn heal_reroots_a_record_a_move_left_at_the_old_data_dir() {
        // envkit-releases #199: the data folder moved by a build that didn't carry
        // the manifest; the old folder is gone and every version is in the new one.
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("new"));
        let old = d.path().join("old").join("envkit");
        std::fs::create_dir_all(d.path().join("old")).unwrap(); // the drive / parent folder is still there
        for (id, v) in [("php", "8.4.1"), ("php", "8.3.2"), ("postgres", "17.2")] {
            std::fs::create_dir_all(install_dir(&data, id, v).join("bin")).unwrap();
        }
        let at_old = |id: &str, v: &str| old.join("services").join(id).join(v).to_string_lossy().into_owned();
        write_manifest(&data, serde_json::json!({
            "php": { "version": "8.4.1", "path": at_old("php", "8.4.1"), "ranFrom": at_old("php", "8.4.1"), "installedAt": "x",
                     "roots": { "8.3.2": { "path": at_old("php", "8.3.2") } } },
            "postgres": { "version": "17.2", "path": at_old("postgres", "17.2"), "installedAt": "x" }
        }));

        assert_eq!(heal_moved_roots(&data).unwrap(), 4);
        let php = manifest_record(&data, "php").unwrap();
        let here = |id: &str, v: &str| serde_json::json!(install_dir(&data, id, v).to_string_lossy());
        assert_eq!(php["path"], here("php", "8.4.1"));
        assert_eq!(php["ranFrom"], here("php", "8.4.1"));
        assert!(php.get("roots").is_none(), "a version back in the data dir needs nothing put aside: {php}");
        assert_eq!(manifest_record(&data, "postgres").unwrap()["path"], here("postgres", "17.2"));
        assert_eq!(active_dir(&data, "php"), Some(install_dir(&data, "php", "8.4.1")));
        // switching back to 8.3.2 runs the data dir's copy
        set_active(&data, "php", "8.3.2").unwrap();
        assert_eq!(manifest_record(&data, "php").unwrap()["path"], here("php", "8.3.2"));
        // once healed, nothing more to do
        assert_eq!(heal_moved_roots(&data).unwrap(), 0);
    }

    #[test]
    fn heal_leaves_a_deliberate_or_unreachable_folder_alone() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("new"));
        for (id, v) in [("mysql", "8.4.4"), ("mongodb", "8.0.4"), ("redis", "7.4.2"), ("nginx", "1.28.0")] {
            std::fs::create_dir_all(install_dir(&data, id, v).join("data")).unwrap();
        }
        // #207: a folder outside the data dir that is there (the old data dir left in place, or
        // an install the user keeps elsewhere) is the user's, whatever this data dir holds.
        let live = d.path().join("old").join("services").join("mysql").join("8.4.4");
        std::fs::create_dir_all(live.join("data")).unwrap();
        // an old data dir on a drive that isn't plugged in: its parent is gone too
        let unplugged = d.path().join("usb").join("envkit").join("services").join("mongodb").join("8.0.4");
        // a gone folder that isn't `services/<id>/<version>`: not a data-dir install
        let custom = d.path().join("old").join("my-redis");
        // gone, shaped like one, but its version isn't under this data dir
        let other_version = d.path().join("old").join("services").join("nginx").join("1.26.0");
        let m = serde_json::json!({
            "mysql": { "version": "8.4.4", "path": live.to_string_lossy(), "ranFrom": live.to_string_lossy() },
            "mongodb": { "version": "8.0.4", "path": unplugged.to_string_lossy() },
            "redis": { "version": "7.4.2", "path": custom.to_string_lossy() },
            "nginx": { "version": "1.28.0", "path": d.path().join("old").join("services").join("nginx").join("1.28.0").to_string_lossy(),
                       "roots": { "1.26.0": { "path": other_version.to_string_lossy() } } }
        });
        write_manifest(&data, m.clone());
        let before = std::fs::read_to_string(manifest_path(&data)).unwrap();

        // only nginx 1.28.0 (gone, shaped, its copy here) moves
        assert_eq!(heal_moved_roots(&data).unwrap(), 1);
        let after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(manifest_path(&data)).unwrap()).unwrap();
        for id in ["mysql", "mongodb", "redis"] {
            assert_eq!(after[id], m[id], "{id} untouched");
        }
        assert_eq!(after["nginx"]["path"], serde_json::json!(install_dir(&data, "nginx", "1.28.0").to_string_lossy()));
        assert_eq!(after["nginx"]["roots"], m["nginx"]["roots"], "a version with no copy here stays put aside");
        assert_eq!(active_dir(&data, "mysql"), Some(live), "#207: the recorded live folder still runs");
        assert_ne!(before, std::fs::read_to_string(manifest_path(&data)).unwrap());

        // no manifest at all: nothing to do, nothing written
        let empty = DataDir::new(d.path().join("fresh"));
        assert_eq!(heal_moved_roots(&empty).unwrap(), 0);
        assert!(!manifest_path(&empty).exists());
    }

    /// An archive of `id` `version` (its data folder would be `<version>/data`).
    fn data_service(d: &Path, id: &str, version: &str) -> Artifact {
        let bytes = tar_gz(&[("pkg/bin/server", version.as_bytes(), 0o755)]);
        let src = d.join(format!("{id}-{version}.tar.gz"));
        std::fs::write(&src, &bytes).unwrap();
        Artifact { id: id.into(), version: version.into(), urls: vec![format!("file://{}", src.display())], sha256: sha256_file(&src).unwrap(), ..art(d, &bytes, vec![]) }
    }

    #[test]
    fn a_data_service_keeps_its_active_version_on_install() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for id in KEEP_ACTIVE_ON_INSTALL {
            // The first install becomes the active version.
            assert!(install_activates(&data, id, "1.0.0"));
            let first = install(&data, &data_service(d.path(), id, "1.0.0"), &HttpFetch).unwrap();
            assert_eq!(active_version(&data, id).as_deref(), Some("1.0.0"), "{id}");
            std::fs::create_dir_all(first.join("data")).unwrap();
            std::fs::write(first.join("data/mine"), "databases").unwrap();
            let before = std::fs::read_to_string(manifest_path(&data)).unwrap();
            // Another version installs side by side: the manifest is not touched at all.
            assert!(!install_activates(&data, id, "2.0.0"));
            let second = install(&data, &data_service(d.path(), id, "2.0.0"), &HttpFetch).unwrap();
            assert!(second.join("bin/server").is_file());
            assert_eq!(std::fs::read_to_string(manifest_path(&data)).unwrap(), before, "{id}");
            assert_eq!(active_dir(&data, id), Some(first.clone()), "{id}");
            // The active version again (a reinstall) stays active; its data stays.
            assert!(install_activates(&data, id, "1.0.0"));
            install(&data, &data_service(d.path(), id, "1.0.0"), &HttpFetch).unwrap();
            assert_eq!(active_version(&data, id).as_deref(), Some("1.0.0"));
            assert_eq!(std::fs::read_to_string(first.join("data/mine")).unwrap(), "databases");
            // The active version's folder gone: nothing usable is active, the install activates.
            std::fs::remove_dir_all(&first).unwrap();
            assert!(install_activates(&data, id, "2.0.0"));
            install(&data, &data_service(d.path(), id, "2.0.0"), &HttpFetch).unwrap();
            assert_eq!(active_version(&data, id).as_deref(), Some("2.0.0"), "{id}");
        }
    }

    #[test]
    fn removing_the_active_version_activates_the_highest_one_left() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for id in ["nodejs", "php"] {
            for v in ["20.19.0", "24.10.0", "9.1.0", "26.4.0"] {
                install(&data, &data_service(d.path(), id, v), &HttpFetch).unwrap();
            }
            set_active(&data, id, "26.4.0").unwrap();
            uninstall(&data, id, Some("26.4.0")).unwrap();
            assert_eq!(active_version(&data, id).as_deref(), Some("24.10.0"), "{id}: numerically highest, not the first string");
            // A version that isn't active leaves the active one alone.
            let u = uninstall(&data, id, Some("20.19.0")).unwrap();
            assert_eq!(active_version(&data, id).as_deref(), Some("24.10.0"), "{id}");
            assert_eq!((u.activated, u.note), (None, None), "{id}");
        }
    }

    #[test]
    fn a_removed_database_engine_passes_only_to_the_same_engine_and_says_so() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for v in ["8.4.3", "9.7.2", "10.11.19", "11.8.9"] {
            install(&data, &data_service(d.path(), "mysql", v), &HttpFetch).unwrap();
        }
        set_active(&data, "mysql", "11.8.9").unwrap();
        // MariaDB 11.8 goes: MariaDB 10.11 takes over, never MySQL 9.7 (the highest number).
        let u = uninstall(&data, "mysql", Some("11.8.9")).unwrap();
        assert_eq!((active_version(&data, "mysql").as_deref(), u.activated.as_deref()), (Some("10.11.19"), Some("10.11.19")));
        let note = u.note.unwrap();
        assert!(note.contains("MariaDB 10.11.19 is the active version now") && note.contains("data is its own"), "{note}");
        // The last MariaDB goes: no MySQL is made active behind the user's back.
        let u = uninstall(&data, "mysql", Some("10.11.19")).unwrap();
        assert_eq!((active_version(&data, "mysql"), u.activated), (None, None));
        let note = u.note.unwrap();
        assert!(note.starts_with("No other MariaDB version is installed") && note.contains("MySQL 8.4.3") && note.contains("MySQL 9.7.2"), "{note}");
        assert_eq!(installed_versions(&data, "mysql"), vec!["8.4.3", "9.7.2"], "the MySQL versions stay installed");
        // The user picks one; MySQL passes to MySQL.
        set_active(&data, "mysql", "9.7.2").unwrap();
        let u = uninstall(&data, "mysql", None).unwrap();
        assert_eq!(u.activated.as_deref(), Some("8.4.3"));
        // A one-engine data service: the highest left, with the note.
        for v in ["16.4", "17.2", "18.4"] {
            install(&data, &data_service(d.path(), "postgres", v), &HttpFetch).unwrap();
        }
        set_active(&data, "postgres", "18.4").unwrap();
        let u = uninstall(&data, "postgres", Some("18.4")).unwrap();
        assert_eq!(u.activated.as_deref(), Some("17.2"));
        assert!(u.note.unwrap().starts_with("PostgreSQL 17.2 is the active version now"));
    }

    #[test]
    fn an_idle_removal_never_activates_another_version_and_no_version_needs_an_active_one() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for v in ["1.0.0", "2.0.0", "3.0.0"] {
            install(&data, &data_service(d.path(), "nodejs", v), &HttpFetch).unwrap();
        }
        set_active(&data, "nodejs", "3.0.0").unwrap();
        // The active 3.0.0's folder went missing; removing the idle 1.0.0 doesn't hand it to 2.0.0.
        std::fs::remove_dir_all(install_dir(&data, "nodejs", "3.0.0")).unwrap();
        let u = uninstall(&data, "nodejs", Some("1.0.0")).unwrap();
        assert_eq!((active_version(&data, "nodejs"), u.activated), (None, None));
        let note = u.note.unwrap();
        assert!(note.contains("3.0.0 is missing from disk") && note.contains("(2.0.0)"), "{note}");
        // No version named and none active: an error that lists what is there, nothing removed.
        let e = uninstall(&data, "nodejs", None).unwrap_err();
        assert_eq!(e, "No nodejs version is active, so there is no default one to uninstall. Name the version to remove: 2.0.0");
        assert_eq!(installed_versions(&data, "nodejs"), vec!["2.0.0"]);
        // PHP the same way: no version is active, but it is not the "none could start" state.
        for v in ["8.3.1", "8.4.1", "8.5.2"] {
            install(&data, &data_service(d.path(), "php", v), &HttpFetch).unwrap();
        }
        set_active(&data, "php", "8.5.2").unwrap();
        std::fs::remove_dir_all(install_dir(&data, "php", "8.5.2")).unwrap();
        uninstall(&data, "php", Some("8.3.1")).unwrap();
        assert_eq!(active_version(&data, "php"), None);
        assert!(!default_cleared(&data, "php") && !stopped_by_clear(&data, "php"));
    }

    #[test]
    fn the_uninstall_target_is_checked_before_anything_changes() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        assert_eq!(uninstall_target(&data, "php", None).unwrap_err(), "php is not installed");
        for v in ["8.4.1", "8.5.2"] {
            install(&data, &data_service(d.path(), "php", v), &HttpFetch).unwrap();
        }
        set_active(&data, "php", "8.5.2").unwrap();
        assert_eq!(uninstall_target(&data, "php", None).unwrap(), "8.5.2", "the active one");
        assert_eq!(uninstall_target(&data, "php", Some("8.4.1")).unwrap(), "8.4.1");
        assert_eq!(uninstall_target(&data, "php", Some("7.4.0")).unwrap_err(), "php 7.4.0 is not installed");
        // The recorded active one's folder is gone: no version is active (active_version), and
        // the message says the recorded one is missing. Nothing was changed by the checks.
        std::fs::remove_dir_all(install_dir(&data, "php", "8.5.2")).unwrap();
        let before = std::fs::read_to_string(manifest_path(&data)).unwrap();
        assert_eq!(uninstall_target(&data, "php", None).unwrap_err(), "No php version is active (the recorded 8.5.2 is missing from disk), so there is no default one to uninstall. Name the version to remove: 8.4.1");
        assert_eq!(uninstall(&data, "php", None).unwrap_err(), uninstall_target(&data, "php", None).unwrap_err());
        assert_eq!(std::fs::read_to_string(manifest_path(&data)).unwrap(), before);
        assert_eq!(uninstall_target(&data, "php", Some("8.5.2")).unwrap(), "8.5.2", "the recorded one can be named to drop it");
    }

    #[test]
    fn a_prerelease_ranks_below_its_release_and_never_takes_over_from_a_stable_one() {
        assert!(numeric_key("8.6.0RC1") < numeric_key("8.6.0") && numeric_key("8.6.0") < numeric_key("8.6.0-1") && numeric_key("8.6.0-1") < numeric_key("8.6.1"));
        assert!(numeric_key("1.0.0-beta.2") < numeric_key("1.0.0-beta.10") && numeric_key("v26.4.0") == numeric_key("26.4.0"));
        let order = ["8.6.0-dev", "8.6.0alpha1", "8.6.0alpha2", "8.6.0beta1", "8.6.0RC1", "8.6.0RC2", "8.6.0", "8.6.0-1", "8.6.1"];
        for w in order.windows(2) {
            assert!(numeric_key(w[0]) < numeric_key(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(numeric_key("8.6"), numeric_key("8.6.0"));
        assert!(numeric_key("3.6.0alpha2-dev") < numeric_key("3.6.0beta1") && is_prerelease("6.3.0RC2"));
        assert!(is_prerelease("3.6.0alpha2-dev") && is_prerelease("8.6.0RC1") && !is_prerelease("8.4.27-1") && !is_prerelease("26.4.0"));
        let offered: Vec<String> = ["8.5.12", "8.6.0RC1", "8.6.0"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick_version(&offered, None).as_deref(), Some("8.6.0"));
        assert_eq!(pick_version(&offered, Some("8.6")).as_deref(), Some("8.6.0"));
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for v in ["8.5.12", "8.6.1RC1", "8.6.2"] {
            install(&data, &data_service(d.path(), "php", v), &HttpFetch).unwrap();
        }
        set_active(&data, "php", "8.6.2").unwrap();
        let u = uninstall(&data, "php", Some("8.6.2")).unwrap();
        assert_eq!(u.activated.as_deref(), Some("8.5.12"), "a stable release before a higher prerelease");
    }

    #[test]
    fn removing_an_idle_version_keeps_an_active_one_recorded_outside_the_data_dir() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for v in ["1.0.0", "2.0.0"] {
            install(&data, &data_service(d.path(), "nodejs", v), &HttpFetch).unwrap();
        }
        set_active(&data, "nodejs", "2.0.0").unwrap();
        // The active 2.0.0 lives where the classic app put it, outside this data dir.
        let outside = d.path().join("classic").join("nodejs-2.0.0");
        std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
        std::fs::rename(install_dir(&data, "nodejs", "2.0.0"), &outside).unwrap();
        let mut m = read_manifest(&data);
        m.get_mut("nodejs").unwrap()["path"] = serde_json::json!(outside.to_string_lossy());
        crate::base::atomic::write_atomic(&manifest_path(&data), serde_json::to_string_pretty(&serde_json::Value::Object(m)).unwrap().as_bytes()).unwrap();
        assert_eq!(active_dir(&data, "nodejs").as_deref(), Some(outside.as_path()));
        let u = uninstall(&data, "nodejs", Some("1.0.0")).unwrap();
        assert_eq!(u.activated, None);
        assert_eq!(active_version(&data, "nodejs").as_deref(), Some("2.0.0"), "still recorded");
        assert_eq!(active_dir(&data, "nodejs").as_deref(), Some(outside.as_path()), "still at its outside folder");
        // An import finds it installed (no install over it), with or without a leading v.
        assert!(is_installed(&data, "nodejs", "2.0.0") && is_installed(&data, "nodejs", "v2.0.0"));
        assert!(!is_installed(&data, "nodejs", "1.0.0") && !is_installed(&data, "nodejs", "3.0.0") && !is_installed(&data, "nodejs", ""));
    }

    #[test]
    fn another_line_installs_beside_the_default_and_an_update_replaces_it() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let put = |id: &str, v: &str| install(&data, &data_service(d.path(), id, v), &HttpFetch).unwrap();
        for (id, first, beside, update) in [
            ("php", "8.5.13", &["8.3.37", "8.6.0RC1", "8.5.9", "8.5.14RC1"][..], "8.5.14"),
            ("nodejs", "24.10.0", &["22.12.0", "26.4.0"], "24.11.1"),
            ("python", "3.13.5", &["3.12.9", "3.14.2"], "3.13.10"),
            ("java", "21.0.9.10", &["17.0.17.10", "25.0.1.8"], "21.0.10.7"),
        ] {
            put(id, first);
            assert_eq!(active_version(&data, id).as_deref(), Some(first), "{id}: the first one is the default");
            for v in beside {
                assert!(put(id, v).join("bin/server").is_file());
                assert_eq!(active_version(&data, id).as_deref(), Some(first), "{id} {v} installs beside");
            }
            put(id, update);
            assert_eq!(active_version(&data, id).as_deref(), Some(update), "{id}: an update of the default's line");
            // Removing the update goes back within the line, not to the highest number.
            uninstall(&data, id, Some(update)).unwrap();
            assert_eq!(active_version(&data, id).as_deref(), Some(first), "{id}");
        }
        // A prerelease default takes its own release.
        set_active(&data, "php", "8.6.0RC1").unwrap();
        put("php", "8.6.0");
        assert_eq!(active_version(&data, "php").as_deref(), Some("8.6.0"));
    }

    #[test]
    fn an_update_is_a_newer_build_of_the_active_line() {
        let offered = ["8.6.0RC1", "8.5.13", "8.5.14", "8.4.28", "8.4.27"].map(String::from);
        let update = |active: &str| line_update("php", active, &offered);
        assert_eq!(update("8.5.13").as_deref(), Some("8.5.14"));
        assert_eq!(update("8.4.26").as_deref(), Some("8.4.28"));
        assert_eq!(update("8.4.28"), None, "8.5 is another line, not an update");
        assert_eq!(update("8.5.14"), None);
        assert_eq!(line_update("nodejs", "24.1.0", &["26.0.0".into(), "24.9.0".into()]).as_deref(), Some("24.9.0"));
        assert_eq!(line_update("nginx", "1.28.0", &["1.29.0".into()]), None, "no lines");
    }

    #[test]
    fn another_version_of_the_rest_is_an_update() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        for id in ["nginx", "redis", "silo", "mailpit", "go", "bun"] {
            install(&data, &data_service(d.path(), id, "1.0.0"), &HttpFetch).unwrap();
            assert!(install_activates(&data, id, "2.0.0"));
            install(&data, &data_service(d.path(), id, "2.0.0"), &HttpFetch).unwrap();
            assert_eq!(active_version(&data, id).as_deref(), Some("2.0.0"), "{id}");
        }
    }

    #[test]
    fn root_207_a_side_by_side_install_leaves_the_recorded_folder_alone() {
        let d = tempfile::tempdir().unwrap();
        let (data, live, _stale) = two_copies(d.path(), true, true);
        adopted(&data);
        stamp_classic_roots(&data).unwrap();
        let before = std::fs::read_to_string(manifest_path(&data)).unwrap();
        install(&data, &data_service(d.path(), "mysql", "9.1.0"), &HttpFetch).unwrap();
        assert_eq!(std::fs::read_to_string(manifest_path(&data)).unwrap(), before);
        assert_eq!(active_dir(&data, "mysql"), Some(live));
        assert_eq!(installed_versions(&data, "mysql"), ["8.4.4", "9.1.0"]);
    }

    #[test]
    fn root_207_the_usual_install_writes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        std::fs::create_dir_all(install_dir(&data, "mysql", "8.4.4").join("data/mysql")).unwrap();
        set_active(&data, "mysql", "8.4.4").unwrap();
        let before = std::fs::read_to_string(manifest_path(&data)).unwrap();
        remember_root(&data, "mysql").unwrap();
        assert_eq!(std::fs::read_to_string(manifest_path(&data)).unwrap(), before);
        assert_eq!(active_dir(&data, "mysql"), Some(install_dir(&data, "mysql", "8.4.4")));
    }

    #[test]
    fn unreadable_manifest_is_kept_aside_or_an_error() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let path = manifest_path(&data);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{\"php\": {\"version\": \"caf\xe9\"}}").unwrap();
        set_active(&data, "redis", "8.2.2").unwrap();
        assert_eq!(std::fs::read(path.with_file_name("manifest.json.corrupt")).unwrap(), b"{\"php\": {\"version\": \"caf\xe9\"}}");
        assert!(manifest_record(&data, "redis").is_some());
        // A folder stands for "can't be read": an error that names it, nothing written.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(set_active(&data, "redis", "8.2.2").unwrap_err().starts_with(&path.display().to_string()));
        assert!(path.is_dir());
    }

    #[cfg(windows)]
    #[test]
    fn unreadable_for_a_moment_manifest_keeps_the_other_services() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        set_active(&data, "php", "8.4.1").unwrap();
        let held = crate::base::atomic::test_files::hold_for_a_moment(&manifest_path(&data));
        let r = set_active(&data, "redis", "8.2.2");
        held.join().unwrap();
        r.unwrap();
        assert!(manifest_record(&data, "php").is_some() && manifest_record(&data, "redis").is_some());
    }
}
