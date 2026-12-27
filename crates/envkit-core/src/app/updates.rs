//! Settings → Updates and the update dialog (Electron's src/main/updater.ts over electron-updater,
//! update-policy.ts, update-failure.ts). The Rust app installs with tauri-plugin-updater, so the
//! feed is Tauri's static JSON: one manifest for every platform, `latest-rust.json` (a
//! rule of the switch: a Rust release must carry no `latest.yml` / `latest-mac.yml`, or
//! every Electron install would move), the counterpart of electron-builder's `latest.yml`:
//!
//! ```json
//! { "version": "0.2.0", "notes": "…", "pub_date": "…",
//!   "platforms": { "linux-x86_64": { "url": "https://…/EnvKit.AppImage", "signature": "…" } } }
//! ```
//!
//! envkitd checks and downloads; the window (desktop) installs: `update.prepareInstall` hands it
//! the downloaded file, the manifest and the key that verified it, and the plugin's
//! `restore_update` + `install` apply it (verifying the signature again).
//!
//! What is kept from Electron, in its order:
//! - The platform-aware feed (prepareFeedForPlatform): the releases list (GitHub's API shape) is
//!   read first, and the manifest comes from the newest release carrying THIS platform's
//!   manifest AND an entry for this platform in it, so the platforms update independently and a
//!   partial release (one platform only) hides nothing from the others. When the list can't be
//!   read (rate-limited, api.github.com blocked) the tags come from `releases.atom`, which is not
//!   the REST API, and the manifest from `/releases/download/<tag>/latest-rust.json`. GitHub's
//!   `/releases/latest/download/latest-rust.json` is never read: a Rust release is never
//!   `/releases/latest` (classic stays there). When neither can be read the
//!   error names why (rate limit, no connection).
//! - Required updates (update-policy.ts): a release whose notes carry `<!-- envkit:required -->`
//!   (or force-update / mandatory) between the running version and the offered one makes the
//!   update mandatory. The window then downloads it at once and restarts on a 60 s countdown.
//! - A check while downloading / downloaded keeps that status (keepStatusInsteadOfCheck); checks
//!   and downloads are single-flight.
//! - Every status goes to every client (`update.status` events, Electron's envkit:update:status).
//! - Failures carry a `reason` and the release page (update-failure.ts's classes that apply).
//!
//! Signing (two keys, as Electron's two-team designated requirement): the update file is signed
//! with minisign (`tauri signer sign --app-version <v>`). The app trusts TRUSTED_KEYS, the current
//! and the next public key, so a release can be signed with the next key once every install
//! carries it, and the old key retired one release later. The signature must
//! name the offered version (its trusted comment's `version:`), as the plugin's
//! `requireSignedVersion`, so a tampered manifest can't pair a new version with an old file.
//!
//! The feed is `ENVKIT_UPDATE_FEED` (a base URL: `<feed>/releases.json`, then `<feed>/releases.atom`
//! with `<feed>/download/<tag>/latest-rust.json`, then `<feed>/latest-rust.json`) when set. Without
//! it a release build uses GitHub (RELEASES_REPO) and a debug build answers as
//! Electron's unpackaged app does: `supported: false`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use serde_json::{json, Value};

use crate::base::sync::Lock;

/// The public releases repo (update-failure.ts RELEASES_REPO).
pub const RELEASES_REPO: &str = "Env-Kit/envkit-releases";

/// The update public keys this build trusts: [current, next]. Each is what
/// `tauri signer generate` writes to `<key>.pub` (base64 of the minisign public key file).
/// The private keys live outside the repository.
///
/// The RELEASE keys are baked in at build time: `ENVKIT_UPDATER_PUBKEY` (current) and
/// `ENVKIT_UPDATER_PUBKEY_NEXT` (next), each the content of a `<key>.pub` (without the next key,
/// the current one fills both places). Without them a build
/// carries the two PLACEHOLDER preview keys below, so a local build still compiles and the tests'
/// committed signature fixture still verifies; our release scripts refuse to make a release
/// with them. [`PLACEHOLDER_KEYS`] says which a build has.
pub const TRUSTED_KEYS: [&str; 2] = [
    match option_env!("ENVKIT_UPDATER_PUBKEY") {
        Some(k) => k,
        None => PLACEHOLDER_PREVIEW_CURRENT_PUBKEY,
    },
    // A release build given only the current key trusts that one alone (twice): never the
    // placeholder next key, whose private half is not a release key.
    match (option_env!("ENVKIT_UPDATER_PUBKEY_NEXT"), option_env!("ENVKIT_UPDATER_PUBKEY")) {
        (Some(k), _) => k,
        (None, Some(current)) => current,
        (None, None) => PLACEHOLDER_PREVIEW_NEXT_PUBKEY,
    },
];
/// True when this build trusts the placeholder preview keys, not the release keys.
pub const PLACEHOLDER_KEYS: bool = option_env!("ENVKIT_UPDATER_PUBKEY").is_none();
/// PLACEHOLDER, not a release key: preview-current, minisign key id 6F5152FA4B6D8CE3.
pub const PLACEHOLDER_PREVIEW_CURRENT_PUBKEY: &str =
    "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDZGNTE1MkZBNEI2RDhDRTMKUldUampHMUwrbEpSYjQ4cUsrT0ZYZElIdG5ROTFtUkpqQTZVVjN4UkU0aFdtNUtuWHpkSzA0TWIK";
/// PLACEHOLDER, not a release key: preview-next, minisign key id 10A6D54E1DD1AD6A.
pub const PLACEHOLDER_PREVIEW_NEXT_PUBKEY: &str =
    "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDEwQTZENTRFMUREMUFENkEKUldScXJkRWRUdFdtRUwxL1pXVWNvSEdyNVBhS1lRYVhGdXVWNnRFb3B1RGEvMUtzTDFBbXRIWkUK";

/// The keys in use: TRUSTED_KEYS, or `ENVKIT_UPDATE_PUBKEYS` (comma-separated, the test seam the
/// e2e tests and UI plans sign their fake releases for). Only in debug and `test-seams` builds: in a
/// shipped build a user-level environment variable must not be able to choose who may sign the
/// installer that a per-machine install runs elevated.
pub fn trusted_keys() -> Vec<String> {
    let seam = if cfg!(any(debug_assertions, feature = "test-seams")) { std::env::var("ENVKIT_UPDATE_PUBKEYS").ok() } else { None };
    match seam {
        Some(v) if !v.trim().is_empty() => v.split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect(),
        _ => TRUSTED_KEYS.iter().map(|k| k.to_string()).collect(),
    }
}

static LAST: Mutex<Option<Value>> = Mutex::new(None);
/// The update the last check found.
static FOUND: Mutex<Option<Found>> = Mutex::new(None);
/// Single-flight guards (Electron's singleFlight around the check; one download at a time).
static CHECKING: Mutex<()> = Mutex::new(());
static DOWNLOADING: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug)]
struct Found {
    version: String,
    url: String,
    signature: String,
    /// The manifest key the entry came from (`linux-x86_64`).
    target: String,
    /// The whole manifest: the window hands it to the plugin's restore_update.
    manifest: Value,
    required: bool,
}

/// An update status sink: every client gets each status (Electron's broadcast).
pub type Emit<'a> = &'a (dyn Fn(&Value) + Sync);

pub fn feed() -> Option<String> {
    std::env::var("ENVKIT_UPDATE_FEED").ok().map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty())
}

/// A Linux package install (the .deb: files under /usr, owned by dpkg, no AppImage): the app
/// can't replace itself, so an update is offered but never downloaded or required; the package
/// manager updates it. `ENVKIT_UPDATE_PACKAGED=1` makes a test daemon one.
pub fn package_install() -> bool {
    if let Some(v) = std::env::var_os("ENVKIT_UPDATE_PACKAGED") {
        return v == "1";
    }
    cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_none_or(|p| p.is_empty()) && std::env::current_exe().is_ok_and(|p| p.starts_with("/usr/"))
}

/// The message a package install gets instead of a download or an install.
pub fn package_message(version: &str) -> String {
    format!("This EnvKit was installed from a package: update it to {version} with your package manager, or download it from the release page.")
}

/// Whether this build updates itself: the official one (identity.rs), else only a build pointed at a
/// feed (`ENVKIT_UPDATE_FEED`) whose keys can sign for it: a test build, or one with keys of its own.
pub fn supported() -> bool {
    supported_in(crate::base::identity::OFFICIAL, feed().is_some(), crate::base::seams::ENABLED || !PLACEHOLDER_KEYS)
}

fn supported_in(official: bool, own_feed: bool, own_keys: bool) -> bool {
    official || (own_feed && own_keys)
}

pub fn last_status() -> Value {
    LAST.guard().clone().unwrap_or_else(|| json!({ "state": "idle" }))
}

fn set(emit: Emit, status: Value) -> Value {
    *LAST.guard() = Some(status.clone());
    emit(&status);
    status
}

/// envkit:update:current.
pub fn current() -> Value {
    json!({ "version": crate::base::broker_protocol::app_version(), "status": last_status(), "supported": supported() })
}

/// The updater's OS name (tauri-plugin-updater's updater_os).
pub fn os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "darwin",
        _ => "linux",
    }
}

/// The plugin's `{os}-{arch}` target, the manifest key this build reads.
pub fn target() -> String {
    let arch = match std::env::consts::ARCH {
        "x86" => "i686",
        "arm" => "armv7",
        a => a,
    };
    format!("{}-{arch}", os_name())
}

/// The Rust app's manifest file on a release (Electron: latest.yml on Windows, latest-mac.yml on
/// macOS). One file with an entry per `{os}-{arch}` target.
pub fn manifest_name() -> String {
    "latest-rust.json".to_string()
}

/// How many releases one list request reads (GitHub's maximum). Classic and Rust releases share
/// the repo, and the required-marker window ([`required_since`]) is this list.
pub const RELEASES_PER_PAGE: usize = 100;

/// The releases list (GitHub's REST API shape) under `feed`, or GitHub's.
pub fn releases_list_url(feed: Option<&str>) -> String {
    match feed {
        Some(f) => format!("{f}/releases.json"),
        None => format!("https://api.github.com/repos/{RELEASES_REPO}/releases?per_page={RELEASES_PER_PAGE}"),
    }
}

/// The releases Atom feed: served by github.com, not the REST API, so the API's rate limit and a
/// blocked api.github.com don't reach it.
pub(crate) fn atom_url(feed: Option<&str>) -> String {
    match feed {
        Some(f) => format!("{f}/releases.atom"),
        None => format!("https://github.com/{RELEASES_REPO}/releases.atom"),
    }
}

/// The manifest of the release tagged `tag`.
fn tag_manifest_url(feed: Option<&str>, tag: &str) -> String {
    match feed {
        Some(f) => format!("{f}/download/{tag}/{}", manifest_name()),
        None => format!("https://github.com/{RELEASES_REPO}/releases/download/{tag}/{}", manifest_name()),
    }
}

/// A custom feed's one manifest (`<feed>/latest-rust.json`). GitHub has no counterpart:
/// `/releases/latest/download/latest-rust.json` can't exist while classic is `/releases/latest`.
fn default_manifest_url(feed: Option<&str>) -> Option<String> {
    feed.map(|f| format!("{f}/{}", manifest_name()))
}

/// The first version of the Rust app: an older tag is a classic (Electron) release.
pub(crate) const FIRST_RUST_VERSION: &str = "0.34.0-0";

// ── update-policy.ts ─────────────────────────────────────────────────────────────────────────

/// cmpVersion: prerelease-aware semver order (a release above its prereleases).
pub fn compare(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let split = |v: &str| {
        let clean = v.trim().trim_start_matches('v');
        let (core, pre) = clean.split_once('-').unwrap_or((clean, ""));
        let core: Vec<u64> = core.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        let pre: Vec<String> = if pre.is_empty() { vec![] } else { pre.split('.').map(str::to_string).collect() };
        (core, pre)
    };
    let (l, r) = (split(a), split(b));
    for i in 0..3 {
        let o = l.0.get(i).unwrap_or(&0).cmp(r.0.get(i).unwrap_or(&0));
        if o != Ordering::Equal {
            return o;
        }
    }
    match (l.1.is_empty(), r.1.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for i in 0..l.1.len().max(r.1.len()) {
        let (Some(x), Some(y)) = (l.1.get(i), r.1.get(i)) else { return if l.1.len() < r.1.len() { Ordering::Less } else { Ordering::Greater } };
        let o = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            _ => x.cmp(y),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

/// REQUIRED_MARKER_RE: `<!-- envkit:required -->` (aliases force-update, mandatory), case and
/// space tolerant.
pub fn is_required_release(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find("<!--") {
        let after = rest[i + 4..].trim_start();
        if let Some(tail) = after.strip_prefix("envkit:") {
            for word in ["required", "force-update", "mandatory"] {
                if let Some(end) = tail.strip_prefix(word) {
                    if end.trim_start().starts_with("-->") {
                        return true;
                    }
                }
            }
        }
        rest = &rest[i + 4..];
    }
    false
}

/// A release as the policy and the platform pick see it (Electron's ReleaseInfo).
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub prerelease: bool,
    /// This platform's manifest asset URL, when the release carries one (hasManifest).
    pub manifest: Option<String>,
    pub body: Option<String>,
}

/// isUpdateRequired: the newest release marked required in (current, target], if any.
pub fn required_since(current: &str, target: &str, releases: &[Release]) -> Option<String> {
    use std::cmp::Ordering::Greater;
    if current.is_empty() || target.is_empty() || compare(target, current) != Greater {
        return None;
    }
    releases
        .iter()
        .filter(|r| !r.version.is_empty() && r.body.as_deref().is_some_and(is_required_release))
        .filter(|r| compare(&r.version, current) == Greater && compare(&r.version, target) != Greater)
        .max_by(|a, b| compare(&a.version, &b.version))
        .map(|r| r.version.clone())
}

/// listReleases: non-draft releases with whether they carry this platform's manifest.
pub fn parse_releases(list: &Value) -> Vec<Release> {
    let name = manifest_name();
    list.as_array()
        .map(|a| {
            a.iter()
                .filter(|r| r["draft"] != json!(true))
                .filter_map(|r| {
                    let tag = r["tag_name"].as_str()?.to_string();
                    let version = tag.trim_start_matches('v').to_string();
                    if version.is_empty() {
                        return None;
                    }
                    let manifest = r["assets"].as_array().and_then(|assets| {
                        assets.iter().find(|a| a["name"].as_str() == Some(name.as_str())).map(|a| {
                            a["browser_download_url"].as_str().map(str::to_string).unwrap_or_else(|| format!("https://github.com/{RELEASES_REPO}/releases/download/{tag}/{name}"))
                        })
                    });
                    Some(Release { tag, version, prerelease: r["prerelease"] == json!(true), manifest, body: r["body"].as_str().map(str::to_string) })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// prepareFeedForPlatform: the newest release carrying this platform's manifest.
pub fn platform_release(releases: &[Release]) -> Option<&Release> {
    releases.iter().filter(|r| r.manifest.is_some()).max_by(|a, b| compare(&a.version, &b.version))
}

/// A release whose manifest may hold the update: its version and the manifest's URL.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub version: String,
    pub url: String,
}

fn newest_first(mut c: Vec<Candidate>) -> Vec<Candidate> {
    c.sort_by(|a, b| compare(&b.version, &a.version));
    c.dedup_by(|a, b| a.version == b.version);
    c
}

/// Every listed release carrying the manifest, newest first.
pub fn listed_candidates(releases: &[Release]) -> Vec<Candidate> {
    newest_first(releases.iter().filter_map(|r| Some(Candidate { version: r.version.clone(), url: r.manifest.clone()? })).collect())
}

/// The release tags of GitHub's `releases.atom` (each entry links `…/releases/tag/<tag>`), in the
/// feed's order.
pub fn atom_tags(xml: &str) -> Vec<String> {
    let Ok(re) = regex::Regex::new(r#"href="[^"]*/releases/tag/([^"/?#]+)""#) else { return vec![] };
    let mut tags: Vec<String> = vec![];
    for c in re.captures_iter(xml) {
        let tag = c[1].to_string();
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}

/// The Rust releases of an Atom feed, newest first. The feed says nothing about assets, so a tag
/// counts when it is a version of the Rust app (0.34 and up; classic is 0.33).
pub fn atom_candidates(xml: &str, feed: Option<&str>) -> Vec<Candidate> {
    let version_like = |v: &str| v.split('.').count() >= 3 && v.starts_with(|c: char| c.is_ascii_digit());
    newest_first(
        atom_tags(xml)
            .into_iter()
            .filter_map(|tag| {
                let version = tag.trim_start_matches('v').to_string();
                (version_like(&version) && compare(&version, FIRST_RUST_VERSION) != std::cmp::Ordering::Less).then(|| Candidate { url: tag_manifest_url(feed, &tag), version })
            })
            .collect(),
    )
}

/// Whether a manifest has an entry for this build's target (a flat manifest is its own entry).
pub fn has_platform_entry(m: &Value) -> bool {
    m.get("platforms").is_none_or(|p| p.get(target()).is_some())
}

/// htmlToText: GitHub release notes (HTML or Markdown with tags) as plain text.
pub fn html_to_text(html: &str) -> String {
    let re = |p: &str| regex::Regex::new(p).ok();
    let mut s = html.to_string();
    for (pat, rep) in [(r"(?i)<\s*(br|/p|/h\d|/li|/div)\s*/?>", "\n"), (r"(?i)<\s*li[^>]*>", "• "), (r"(?i)<\s*h\d[^>]*>", "\n"), (r"<[^>]+>", "")] {
        if let Some(r) = re(pat) {
            s = r.replace_all(&s, rep).into_owned();
        }
    }
    for (from, to) in [("&nbsp;", " "), ("&amp;", "&"), ("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&apos;", "'"), ("&rarr;", "→")] {
        s = s.replace(from, to);
    }
    if let Some(r) = re(r"[ \t]+\n") {
        s = r.replace_all(&s, "\n").into_owned();
    }
    if let Some(r) = re(r"\n{3,}") {
        s = r.replace_all(&s, "\n\n").into_owned();
    }
    s.trim().to_string()
}

// ── update-failure.ts ────────────────────────────────────────────────────────────────────────

/// The `error` status (updateErrorStatus): the first line of the message, the reason class and
/// the release page to download from by hand.
fn error_status(message: &str, reason: &str, version: Option<&str>, required: bool) -> Value {
    let release_url = match version {
        Some(v) => format!("https://github.com/{RELEASES_REPO}/releases/tag/v{v}"),
        None => format!("https://github.com/{RELEASES_REPO}/releases/latest"),
    };
    let mut manual = json!({ "releaseUrl": release_url });
    if let Some(v) = version {
        manual["version"] = json!(v);
    }
    let first = message.lines().next().unwrap_or("").chars().take(200).collect::<String>();
    json!({ "state": "error", "message": first, "required": required, "reason": reason, "manual": manual })
}

/// A failed request: its message, reason class (NETWORK_MESSAGE, RATE_LIMIT_MESSAGE,
/// FEED_MISSING_CODES) and HTTP status.
struct Fetch {
    message: String,
    reason: &'static str,
    status: Option<u16>,
}

impl From<ureq::Error> for Fetch {
    fn from(e: ureq::Error) -> Self {
        let (reason, status) = match &e {
            ureq::Error::Status(404, _) => ("feed-missing", Some(404)),
            ureq::Error::Status(429, _) => ("rate-limit", Some(429)),
            ureq::Error::Status(403, r) if r.header("x-ratelimit-remaining") == Some("0") || r.header("retry-after").is_some() => ("rate-limit", Some(403)),
            ureq::Error::Status(s, _) => ("unknown", Some(*s)),
            ureq::Error::Transport(_) => ("network", None),
        };
        Fetch { message: e.to_string(), reason, status }
    }
}

fn agent(url: &str) -> ureq::Agent {
    crate::base::http_client::builder(url).timeout_connect(std::time::Duration::from_secs(15)).timeout_read(std::time::Duration::from_secs(60)).user_agent(&format!("EnvKit/{}", crate::base::broker_protocol::app_version())).build()
}

fn get_text(url: &str, accept: &str) -> Result<String, Fetch> {
    agent(url).get(url).set("Accept", accept).call()?.into_string().map_err(|e| Fetch { message: e.to_string(), reason: "network", status: None })
}

fn get_json(url: &str) -> Result<Value, Fetch> {
    let text = get_text(url, "application/json")?;
    serde_json::from_str(&text).map_err(|e| Fetch { message: format!("not JSON ({e})"), reason: "feed-missing", status: None })
}

/// Why a feed request failed, for the status text: the class in plain words, then the raw error.
fn describe(e: &Fetch) -> String {
    match e.reason {
        "rate-limit" => format!("GitHub is limiting requests from this network (rate limit), try again in an hour ({})", e.message),
        "network" => format!("no connection to the update server ({})", e.message),
        _ => e.message.clone(),
    }
}

/// The requests a check makes (a seam: the unit tests answer from canned JSON and Atom).
struct Net<'a> {
    json: &'a dyn Fn(&str) -> Result<Value, Fetch>,
    text: &'a dyn Fn(&str) -> Result<String, Fetch>,
}

/// What the feed holds for this platform.
enum Offer {
    /// The manifest to read, the URL it came from, the releases list (empty when it could not be
    /// read) and whether the list was read.
    Manifest { manifest: Value, url: String, releases: Vec<Release>, listed: bool },
    /// No release newer than the running version has an entry for this platform.
    UpToDate,
    /// Nothing could be read: the message and the reason class.
    Failed { message: String, reason: &'static str },
}

/// The newest candidate above `current` whose manifest has this platform's entry. A release
/// without the entry (a partial release: one platform published first) or without the manifest
/// (404) is passed over for the next older one; `Ok(None)` when none is left.
fn walk(candidates: &[Candidate], current: &str, net: &Net) -> Result<Option<(Value, String)>, Fetch> {
    for c in candidates {
        if compare(&c.version, current) != std::cmp::Ordering::Greater {
            break;
        }
        match (net.json)(&c.url) {
            Ok(m) if has_platform_entry(&m) => return Ok(Some((m, c.url.clone()))),
            Ok(_) => tracing::info!("updater: {} has no entry for {}, trying the release before it", c.version, target()),
            Err(e) if e.status == Some(404) => tracing::info!("updater: {} has no {}, trying the release before it", c.version, manifest_name()),
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}

/// prepareFeedForPlatform: the releases list, then `releases.atom` when the list can't be read,
/// then a custom feed's own manifest.
fn find_offer(current: &str, feed: Option<&str>, net: &Net) -> Offer {
    let failed = |e: &Fetch| Offer::Failed { message: format!("Could not check for updates: {}", describe(e)), reason: e.reason };
    let walked = |candidates: &[Candidate], releases: Vec<Release>, listed: bool| match walk(candidates, current, net) {
        Ok(Some((manifest, url))) => Offer::Manifest { manifest, url, releases, listed },
        Ok(None) => Offer::UpToDate,
        Err(e) => failed(&e),
    };
    let list_error = match (net.json)(&releases_list_url(feed)) {
        Ok(list) => {
            let releases = parse_releases(&list);
            let candidates = listed_candidates(&releases);
            if !candidates.is_empty() {
                return walked(&candidates, releases, true);
            }
            None
        }
        Err(e) => Some(e),
    };
    if let Some(e) = &list_error {
        tracing::warn!("updater: the releases list could not be read [{}]: {}; reading releases.atom", e.reason, e.message);
        match (net.text)(&atom_url(feed)).map(|xml| atom_candidates(&xml, feed)) {
            Ok(candidates) if !candidates.is_empty() => return walked(&candidates, vec![], false),
            Ok(_) => tracing::warn!("updater: releases.atom names no release of this app"),
            Err(a) => tracing::warn!("updater: releases.atom could not be read [{}]: {}", a.reason, a.message),
        }
    }
    match default_manifest_url(feed) {
        Some(url) => match (net.json)(&url) {
            Ok(manifest) => Offer::Manifest { manifest, url, releases: vec![], listed: false },
            Err(e) if e.status == Some(404) => Offer::Failed { message: format!("No update feed for this platform yet ({}).", manifest_name()), reason: e.reason },
            Err(e) => failed(&e),
        },
        // GitHub: the list and the Atom feed both failed, so say why the list did.
        None => match &list_error {
            Some(e) => failed(e),
            None => Offer::Failed { message: format!("No update feed for this platform yet ({}).", manifest_name()), reason: "feed-missing" },
        },
    }
}

/// One manifest entry: (version, url, signature, target key, notes).
pub fn parse_manifest(m: &Value) -> Result<(String, String, String, String, Option<String>), String> {
    let version = m["version"].as_str().or_else(|| m["name"].as_str()).map(|v| v.trim_start_matches('v').to_string()).filter(|v| !v.is_empty()).ok_or("it has no version")?;
    let target = target();
    let entry = match m.get("platforms") {
        Some(p) => p.get(&target).ok_or_else(|| format!("it has no entry for {target}"))?,
        None => m,
    };
    let url = entry["url"].as_str().filter(|u| !u.is_empty()).ok_or("its entry has no url")?.to_string();
    let signature = entry["signature"].as_str().filter(|s| !s.is_empty()).ok_or("its entry has no signature")?.to_string();
    let notes = m["notes"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    Ok((version, url, signature, target, notes))
}

/// envkit:update:check. A download in flight or done keeps its status (keepStatusInsteadOfCheck);
/// a check while another runs waits for it and answers its status (singleFlight).
pub fn check(emit: Emit) -> Value {
    if !supported() {
        return set(emit, json!({ "state": "error", "message": "This build does not get updates. Build it again, or download EnvKit from https://envkit.net." }));
    }
    let last = last_status();
    if matches!(last["state"].as_str(), Some("downloading" | "downloaded")) {
        emit(&last);
        return last;
    }
    let Ok(_flight) = CHECKING.try_lock() else {
        let _wait = CHECKING.guard();
        let st = last_status();
        emit(&st);
        return st;
    };
    set(emit, json!({ "state": "checking" }));
    let current = crate::base::broker_protocol::app_version();
    // prepareFeedForPlatform: the list, then this platform's newest release; releases.atom when
    // the list can't be read.
    let net = Net { json: &get_json, text: &|url| get_text(url, "application/atom+xml, application/xml, */*") };
    let (manifest, url, releases, listed) = match find_offer(&current, feed().as_deref(), &net) {
        Offer::Manifest { manifest, url, releases, listed } => (manifest, url, releases, listed),
        Offer::UpToDate => {
            *FOUND.guard() = None;
            return set(emit, json!({ "state": "not-available", "version": current }));
        }
        Offer::Failed { message, reason } => return set(emit, error_status(&message, reason, None, false)),
    };
    let (version, file, signature, target, notes) = match parse_manifest(&manifest) {
        Ok(m) => m,
        Err(why) => return set(emit, error_status(&format!("The update feed's {} could not be read: {why}.", manifest_name()), "feed-missing", None, false)),
    };
    if compare(&version, &current) != std::cmp::Ordering::Greater {
        *FOUND.guard() = None;
        return set(emit, json!({ "state": "not-available", "version": version }));
    }
    // A package install is never forced: it can't install by itself.
    // Without the list (the Atom fallback carries no markers) the offered release's own notes in
    // the manifest decide: a marked release still forces the update.
    let own_marker = || (!listed && manifest["notes"].as_str().is_some_and(is_required_release)).then(|| version.clone());
    let required = required_since(&current, &version, &releases).or_else(own_marker).filter(|_| !package_install());
    if let Some(since) = &required {
        tracing::info!("updater: {version} is a REQUIRED update (since {since})");
    }
    // The manifest's own notes, else the release's (the generic feed's yml carries none).
    let notes = notes.or_else(|| releases.iter().find(|r| r.version == version).and_then(|r| r.body.as_deref()).map(html_to_text).filter(|n| !n.is_empty()));
    let file = if file.contains("://") { file } else { format!("{}/{file}", url.rsplit_once('/').map(|(b, _)| b).unwrap_or(&url)) };
    *FOUND.guard() = Some(Found { version: version.clone(), url: file, signature, target, manifest, required: required.is_some() });
    let mut st = json!({ "state": "available", "version": version });
    if let Some(n) = notes {
        st["notes"] = json!(n);
    }
    st["required"] = json!(required.is_some());
    set(emit, st)
}

pub fn download_dir(data: &Path) -> PathBuf {
    data.join("cache").join("updates")
}

fn pending_file(data: &Path) -> PathBuf {
    download_dir(data).join("pending.json")
}

/// The minisign check (the plugin's verify_signature with requireSignedVersion): `bytes` against
/// `signature` (base64 of the .sig file) under one of `keys`; the signed `version:` must be
/// `version`. Answers the key that verified.
pub fn verify(bytes: &[u8], signature: &str, version: &str, keys: &[String]) -> Result<String, String> {
    verify_with(bytes, signature, keys, |v| {
        if compare(v, version) == std::cmp::Ordering::Equal {
            Ok(())
        } else {
            Err(format!("the signature is for version {v}, not {version}"))
        }
    })
}

/// [`verify`] for a signed file that is not an update (the remote catalog, remote_catalog.rs): the
/// signed `version:` must be exactly `name`, character for character, so a signature made for
/// one kind of file never passes for the other.
pub fn verify_exact(bytes: &[u8], signature: &str, name: &str, keys: &[String]) -> Result<String, String> {
    verify_with(bytes, signature, keys, |v| if v == name { Ok(()) } else { Err(format!("the signature is for {v}, not {name}")) })
}

fn verify_with(bytes: &[u8], signature: &str, keys: &[String], check: impl Fn(&str) -> Result<(), String>) -> Result<String, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let text = |s: &str| b64.decode(s.trim()).ok().and_then(|b| String::from_utf8(b).ok());
    let sig_text = text(signature).ok_or("the signature is not valid base64 text")?;
    let sig = minisign_verify::Signature::decode(&sig_text).map_err(|e| format!("the signature can't be read ({e})"))?;
    let mut last = String::from("no update key is trusted");
    for key in keys {
        let Some(pk) = text(key).and_then(|t| minisign_verify::PublicKey::decode(&t).ok()) else {
            continue;
        };
        match pk.verify(bytes, &sig, true) {
            Ok(()) => {
                let signed = sig.trusted_comment().split('\t').find_map(|f| f.strip_prefix("version:"));
                return match signed {
                    None => Err("the signature names no version".into()),
                    Some(v) => check(v).map(|()| key.clone()),
                };
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(format!("it is not signed by a trusted EnvKit key ({last})"))
}

/// envkit:update:download: the found file into `<data>/cache/updates`, `downloading` statuses as
/// it goes (percent, transferred, total, bytesPerSecond), the signature checked against the
/// trusted keys, then `downloaded`. A failed check deletes the file. Without a found update
/// (Electron's downloadUpdate on nothing) the error says to check first.
pub fn download(data: &Path, emit: Emit) -> Value {
    if !supported() {
        return last_status();
    }
    let Ok(_one) = DOWNLOADING.try_lock() else {
        let _wait = DOWNLOADING.guard();
        return last_status();
    };
    if last_status()["state"] == json!("downloaded") && pending_file(data).is_file() {
        return last_status();
    }
    let Some(found) = FOUND.guard().clone() else {
        return set(emit, error_status("There is no update to download. Check for updates first.", "unknown", None, false));
    };
    let required = found.required;
    if package_install() {
        return set(emit, error_status(&package_message(&found.version), "unknown", Some(&found.version), false));
    }
    let dir = download_dir(data);
    let name = found.url.rsplit('/').next().filter(|n| !n.is_empty() && !n.contains(['\\', ':']) && *n != "pending.json").unwrap_or("update").to_string();
    let dest = dir.join(&name);
    let part = dir.join(format!("{name}.part"));
    let res = (|| -> Result<(), (String, &'static str)> {
        let io = |e: std::io::Error| (e.to_string(), "unknown");
        std::fs::create_dir_all(&dir).map_err(io)?;
        let _ = std::fs::remove_file(pending_file(data));
        let resp = agent(&found.url).get(&found.url).call().map_err(|e| {
            let f = Fetch::from(e);
            (f.message, f.reason)
        })?;
        let total = resp.header("content-length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let mut reader = resp.into_reader();
        let mut out = std::fs::File::create(&part).map_err(io)?;
        let mut bytes = Vec::with_capacity(total as usize);
        let (start, mut buf, mut last_pct) = (std::time::Instant::now(), vec![0u8; 64 * 1024], -1i64);
        loop {
            let n = reader.read(&mut buf).map_err(|e| (e.to_string(), "network"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(io)?;
            bytes.extend_from_slice(&buf[..n]);
            let done = bytes.len() as u64;
            let pct = if total > 0 { (done as f64 / total as f64 * 100.0).min(100.0) } else { 0.0 };
            if pct as i64 != last_pct {
                last_pct = pct as i64;
                let secs = start.elapsed().as_secs_f64().max(0.001);
                set(emit, json!({ "state": "downloading", "percent": pct, "transferred": done, "total": total.max(done), "bytesPerSecond": (done as f64 / secs) as u64, "required": required }));
            }
        }
        out.sync_all().map_err(io)?;
        drop(out);
        let key = verify(&bytes, &found.signature, &found.version, &trusted_keys()).map_err(|why| (format!("The downloaded update failed its signature check: {why}."), "checksum"))?;
        std::fs::rename(&part, &dest).map_err(io)?;
        let pending = json!({ "version": found.version, "file": name, "target": found.target, "manifest": found.manifest, "pubkey": key, "required": required });
        crate::base::atomic::write_atomic(&pending_file(data), serde_json::to_string_pretty(&pending).unwrap_or_default().as_bytes()).map_err(io)?;
        Ok(())
    })();
    match res {
        Ok(()) => set(emit, json!({ "state": "downloaded", "version": found.version, "required": required })),
        Err((e, reason)) => {
            let _ = std::fs::remove_file(&part);
            tracing::warn!("updater: update failed [{reason}]: {e}");
            let msg = if e.starts_with("The downloaded update") { e } else { format!("Update download failed: {e}") };
            set(emit, error_status(&msg, reason, Some(&found.version), required))
        }
    }
}

/// envkit:update:install, the part before the installer: the downloaded update for the window to
/// hand to tauri-plugin-updater: `{ version, file, target, manifest, pubkey, required }`. The file
/// is verified again (it sat on disk), the data directory is pinned in the pointer
/// (pinDataDirBeforeInstall: a reinstall can't move it) and the attempt is recorded in
/// machine-state.json (`UpdateAttempt` = `<from>><to>`, formatUpdateAttempt) so the next launch
/// can tell an install that never applied.
pub fn prepare_install(data: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(pending_file(data)).map_err(|_| "There is no downloaded update to install. Download it first.".to_string())?;
    let mut p: Value = serde_json::from_str(&text).map_err(|e| format!("The downloaded update's record can't be read: {e}"))?;
    let (Some(version), Some(name), Some(key)) = (p["version"].as_str().map(str::to_string), p["file"].as_str().map(str::to_string), p["pubkey"].as_str().map(str::to_string)) else {
        return Err("The downloaded update's record is incomplete. Download it again.".into());
    };
    let file = download_dir(data).join(&name);
    let bytes = std::fs::read(&file).map_err(|e| format!("The downloaded update is gone ({e}). Download it again."))?;
    let signature = entry_signature(&p["manifest"], p["target"].as_str().unwrap_or_default()).unwrap_or_default();
    // Only a key this build still trusts (a record left by a build with other keys is refused).
    let checked = if trusted_keys().contains(&key) { verify(&bytes, &signature, &version, std::slice::from_ref(&key)) } else { Err("its key is no longer trusted".into()) };
    if let Err(why) = checked {
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(pending_file(data));
        return Err(format!("The downloaded update failed its signature check: {why}. Download it again."));
    }
    if let Err(e) = crate::app::data_dir::write_pointer(Some(data)) {
        tracing::warn!("updater: could not pin data dir: {e}");
    }
    crate::base::machine_state::write(data, UPDATE_ATTEMPT_KEY, &format_update_attempt(&crate::base::broker_protocol::app_version(), &version, None));
    ATTEMPT_HANDED_OFF.store(true, std::sync::atomic::Ordering::SeqCst);
    p["file"] = json!(file.to_string_lossy());
    Ok(p)
}

/// An install the window could not finish (updater.rs): its error status becomes everyone's status
/// (Electron's lastStatus after a failed install), so a check runs again instead of answering
/// `downloaded`. The downloaded file stays for the next try.
pub fn install_failed(data: &Path, status: &Value, emit: Emit) -> Value {
    // noteUpdateAttemptFailure: the reason goes with the marker for the next launch's update_failed.
    let reason = status["reason"].as_str().filter(|r| !r.is_empty()).unwrap_or("unknown");
    let code = status["code"].as_str().map(str::to_string).or_else(|| status["code"].as_i64().map(|c| c.to_string()));
    note_update_attempt_failure(data, reason, code.as_deref());
    let mut st = status.clone();
    st["state"] = json!("error");
    set(emit, st)
}

// ── UpdateAttempt (update-install.ts) ────────────────────────────────────────

/// Persisted marker for an install that was just handed to the installer (machine-state key
/// `UpdateAttempt`). If the next launch still runs the `from` version, the install failed.
pub const UPDATE_ATTEMPT_KEY: &str = "UpdateAttempt";
pub const NO_UPDATE_ATTEMPT: &str = "none";

/// UPDATE_FAILED_REASONS: the classified updater error, `no-installer`, or `not-applied` when
/// nothing failed visibly.
pub const UPDATE_FAILED_REASONS: [&str; 12] = [
    "signature",
    "verify-failed",
    "install-blocked",
    "checksum",
    "network",
    "rate-limit",
    "feed-missing",
    "read-only-volume",
    "file-locked",
    "unknown",
    "no-installer",
    "not-applied",
];

/// CODE_RE `^(?:-?\d{1,10}|[A-Z][A-Z0-9_]{0,39})$`.
fn valid_failure_code(code: &str) -> bool {
    let digits = code.strip_prefix('-').unwrap_or(code);
    let numeric = (1..=10).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
    let mut b = code.bytes();
    let symbolic = code.len() <= 40 && b.next().is_some_and(|c| c.is_ascii_uppercase()) && b.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_');
    numeric || symbolic
}

/// cleanFailure: a known reason, and the code only when it is a plain code (no paths, no URLs).
fn clean_failure<'a>(reason: Option<&'a str>, code: Option<&'a str>) -> Option<(&'a str, Option<&'a str>)> {
    let reason = reason.filter(|r| UPDATE_FAILED_REASONS.contains(r))?;
    Some((reason, code.filter(|c| !c.is_empty() && valid_failure_code(c))))
}

/// formatUpdateAttempt: `<from>><to>`, plus `><reason>[><code>]` once something failed.
pub fn format_update_attempt(from: &str, to: &str, failure: Option<(&str, Option<&str>)>) -> String {
    match failure.and_then(|(r, c)| clean_failure(Some(r), c)) {
        None => format!("{from}>{to}"),
        Some((reason, Some(code))) => format!("{from}>{to}>{reason}>{code}"),
        Some((reason, None)) => format!("{from}>{to}>{reason}"),
    }
}

/// withUpdateAttemptFailure: the marker with the failure recorded, unless it already holds one
/// (the first failure wins) or there is no attempt.
pub fn with_update_attempt_failure(marker: Option<&str>, reason: &str, code: Option<&str>) -> Option<String> {
    let mut parts = marker?.split('>');
    let (from, to, prev) = (parts.next().filter(|s| !s.is_empty())?, parts.next().filter(|s| !s.is_empty())?, parts.next());
    if prev.is_some_and(|r| !r.is_empty()) {
        return None;
    }
    Some(format_update_attempt(from, to, Some((reason, code))))
}

/// attemptHandedOff: this process recorded an attempt (prepare_install), so a later failure
/// belongs to it, never to a marker an earlier run left behind.
static ATTEMPT_HANDED_OFF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// noteUpdateAttemptFailure.
pub fn note_update_attempt_failure(data: &Path, reason: &str, code: Option<&str>) {
    if !ATTEMPT_HANDED_OFF.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let marker = crate::base::machine_state::read(data, UPDATE_ATTEMPT_KEY);
    if let Some(next) = with_update_attempt_failure(marker.as_deref(), reason, code) {
        crate::base::machine_state::write(data, UPDATE_ATTEMPT_KEY, &next);
    }
}

/// The window's own note of a failed install, for when the daemon that handed the attempt off
/// (prepare_install) was already stopped for the installer and can't take `update.installFailed`:
/// the daemon started next reports the marker at its launch (telemetry
/// report_failed_update_attempt) and would say `not-applied`, so the reason must be in the marker
/// before that daemon starts. Only an attempt made from `current_version` (this build's, never a
/// marker another version left) that holds no failure yet. True when the marker was written.
pub fn note_handed_off_failure(data: &Path, current_version: &str, reason: &str, code: Option<&str>) -> bool {
    let marker = crate::base::machine_state::read(data, UPDATE_ATTEMPT_KEY);
    if marker.as_deref().and_then(|m| m.split('>').next()) != Some(current_version) {
        return false;
    }
    // The marker must come out changed: an unknown reason is dropped by the format.
    match with_update_attempt_failure(marker.as_deref(), reason, code).filter(|next| Some(next.as_str()) != marker.as_deref()) {
        Some(next) => {
            crate::base::machine_state::write(data, UPDATE_ATTEMPT_KEY, &next);
            true
        }
        None => false,
    }
}

/// failedUpdateAttempt: the `update_failed` props for a marker whose `from` is still the running
/// version: from, to, reason and, when known, `exit_code` (numeric) or `code`. `None` otherwise
/// (no marker, a garbage one, or the update applied).
pub fn failed_update_attempt(marker: Option<&str>, current_version: &str) -> Option<Value> {
    let mut parts = marker?.split('>');
    let (from, to) = (parts.next().filter(|s| !s.is_empty())?, parts.next().filter(|s| !s.is_empty())?);
    let (reason, code) = (parts.next(), parts.next());
    if from != current_version {
        return None;
    }
    let (reason, code) = clean_failure(reason, code).unwrap_or(("not-applied", None));
    let mut out = json!({ "from": from, "to": to, "reason": reason });
    if let Some(code) = code {
        // clean_failure kept only CODE_RE codes: a number is all digits after an optional `-`.
        match code.parse::<i64>() {
            Ok(n) => out["exit_code"] = json!(n),
            Err(_) => out["code"] = json!(code),
        }
    }
    Some(out)
}

/// The signature of `target`'s entry in a manifest.
fn entry_signature(manifest: &Value, target: &str) -> Option<String> {
    let entry = match manifest.get("platforms") {
        Some(p) => p.get(target)?,
        None => manifest,
    };
    entry["signature"].as_str().map(str::to_string)
}

/// An update is mid-flight (updateInProgress): downloading, waiting to install, or a required one
/// about to be fetched or retried.
pub fn in_progress() -> bool {
    let s = last_status();
    match s["state"].as_str() {
        Some("downloading" | "downloaded") => true,
        Some("available" | "error") => s["required"] == json!(true),
        _ => false,
    }
}

/// A minisign signer for test releases (the e2e tests and the UI plans' fake feeds; the real ones
/// are signed with `tauri signer sign`). Legacy (non-prehashed) Ed25519 signatures, which minisign
/// and the plugin both accept, with the version in the trusted comment.
#[doc(hidden)]
pub mod test_signer {
    use base64::Engine as _;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use sha2::Digest;

    fn pair(seed: &str) -> Result<(Ed25519KeyPair, [u8; 8]), String> {
        let digest = sha2::Sha512::digest(seed.as_bytes());
        let pair = Ed25519KeyPair::from_seed_unchecked(&digest[..32]).map_err(|e| e.to_string())?;
        let mut id = [0u8; 8];
        id.copy_from_slice(&digest[32..40]);
        Ok((pair, id))
    }

    /// The public key, as `tauri signer generate` writes it (base64 of the .pub file).
    pub fn public_key(seed: &str) -> Result<String, String> {
        let b64 = base64::engine::general_purpose::STANDARD;
        let (pair, id) = pair(seed)?;
        let mut raw = b"Ed".to_vec();
        raw.extend_from_slice(&id);
        raw.extend_from_slice(pair.public_key().as_ref());
        let hex: String = id.iter().rev().map(|b| format!("{b:02X}")).collect();
        Ok(b64.encode(format!("untrusted comment: minisign public key: {hex}\n{}\n", b64.encode(raw))))
    }

    /// The signature of `bytes` for `version`, as `tauri signer sign --app-version` writes it.
    pub fn sign(seed: &str, bytes: &[u8], file: &str, version: &str) -> Result<String, String> {
        let b64 = base64::engine::general_purpose::STANDARD;
        let (pair, id) = pair(seed)?;
        let mut sig = b"Ed".to_vec();
        sig.extend_from_slice(&id);
        let detached = pair.sign(bytes);
        sig.extend_from_slice(detached.as_ref());
        let comment = format!("timestamp:0\tfile:{file}\tversion:{version}");
        let mut global_msg = detached.as_ref().to_vec();
        global_msg.extend_from_slice(comment.as_bytes());
        let global = pair.sign(&global_msg);
        Ok(b64.encode(format!("untrusted comment: signature from envkit test key\n{}\ntrusted comment: {comment}\n{}\n", b64.encode(sig), b64.encode(global.as_ref()))))
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn update_attempt_marker_decides_failed_or_applied() {
        // Same version as before the install: it did not take, nothing recorded = not-applied.
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0"), "1.0.0"), Some(json!({ "from": "1.0.0", "to": "1.1.0", "reason": "not-applied" })));
        // The recorded reason and code: a number is exit_code, a symbol is code.
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0>checksum"), "1.0.0"), Some(json!({ "from": "1.0.0", "to": "1.1.0", "reason": "checksum" })));
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0>install-blocked>-2"), "1.0.0"), Some(json!({ "from": "1.0.0", "to": "1.1.0", "reason": "install-blocked", "exit_code": -2 })));
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0>file-locked>EBUSY"), "1.0.0"), Some(json!({ "from": "1.0.0", "to": "1.1.0", "reason": "file-locked", "code": "EBUSY" })));
        // An unknown reason is not-applied; a code that is not a plain code is dropped.
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0>weird>5"), "1.0.0"), Some(json!({ "from": "1.0.0", "to": "1.1.0", "reason": "not-applied" })));
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0>network>C:/x"), "1.0.0"), Some(json!({ "from": "1.0.0", "to": "1.1.0", "reason": "network" })));
        // Running the new version (or any other): the update applied.
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0"), "1.1.0"), None);
        assert_eq!(failed_update_attempt(Some("1.0.0>1.1.0>checksum"), "1.2.0"), None);
        // Garbage and no marker.
        for m in [None, Some(""), Some("none"), Some("garbage"), Some(">1.1.0"), Some("1.0.0>")] {
            assert_eq!(failed_update_attempt(m, "1.0.0"), None, "{m:?}");
            assert_eq!(failed_update_attempt(m, "none"), None, "{m:?}");
        }
    }

    // The window notes a failure for a daemon that is already gone: only this
    // version's attempt, only the first failure, and the next launch then reports that reason.
    #[test]
    fn a_failure_after_the_daemon_stopped_goes_into_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let read = || crate::base::machine_state::read(dir.path(), UPDATE_ATTEMPT_KEY);
        assert!(!note_handed_off_failure(dir.path(), "1.0.0", "install-blocked", None), "no attempt");
        crate::base::machine_state::write(dir.path(), UPDATE_ATTEMPT_KEY, NO_UPDATE_ATTEMPT);
        assert!(!note_handed_off_failure(dir.path(), "1.0.0", "install-blocked", None), "cleared marker");
        crate::base::machine_state::write(dir.path(), UPDATE_ATTEMPT_KEY, "0.9.0>1.1.0");
        assert!(!note_handed_off_failure(dir.path(), "1.0.0", "install-blocked", None), "another version's attempt");
        assert_eq!(read().as_deref(), Some("0.9.0>1.1.0"));
        crate::base::machine_state::write(dir.path(), UPDATE_ATTEMPT_KEY, "1.0.0>1.1.0");
        assert!(!note_handed_off_failure(dir.path(), "1.0.0", "not a reason", None), "an unknown reason changes nothing");
        assert!(note_handed_off_failure(dir.path(), "1.0.0", "install-blocked", None));
        assert_eq!(read().as_deref(), Some("1.0.0>1.1.0>install-blocked"));
        assert!(!note_handed_off_failure(dir.path(), "1.0.0", "checksum", None), "the first failure wins");
        assert_eq!(failed_update_attempt(read().as_deref(), "1.0.0"), Some(json!({ "from": "1.0.0", "to": "1.1.0", "reason": "install-blocked" })));
    }

    #[test]
    fn update_attempt_marker_format_and_first_failure_wins() {
        assert_eq!(format_update_attempt("1.0.0", "1.1.0", None), "1.0.0>1.1.0");
        assert_eq!(format_update_attempt("1.0.0", "1.1.0", Some(("network", Some("ECONNRESET")))), "1.0.0>1.1.0>network>ECONNRESET");
        assert_eq!(format_update_attempt("1.0.0", "1.1.0", Some(("nope", None))), "1.0.0>1.1.0");
        assert_eq!(format_update_attempt("1.0.0", "1.1.0", Some(("unknown", Some("a b")))), "1.0.0>1.1.0>unknown");
        assert_eq!(format_update_attempt("1.0.0", "1.1.0", Some(("unknown", Some(&"A".repeat(41))))), "1.0.0>1.1.0>unknown");
        assert_eq!(format_update_attempt("1.0.0", "1.1.0", Some(("unknown", Some("12345678901")))), "1.0.0>1.1.0>unknown");
        assert_eq!(with_update_attempt_failure(Some("1.0.0>1.1.0"), "checksum", None).as_deref(), Some("1.0.0>1.1.0>checksum"));
        assert_eq!(with_update_attempt_failure(Some("1.0.0>1.1.0>checksum"), "network", None), None);
        assert_eq!(with_update_attempt_failure(Some("none"), "checksum", None), None);
        assert_eq!(with_update_attempt_failure(None, "checksum", None), None);
        let dir = tempfile::tempdir().unwrap();
        crate::base::machine_state::write(dir.path(), UPDATE_ATTEMPT_KEY, "1.0.0>1.1.0");
        ATTEMPT_HANDED_OFF.store(true, std::sync::atomic::Ordering::SeqCst);
        note_update_attempt_failure(dir.path(), "install-blocked", Some("5"));
        note_update_attempt_failure(dir.path(), "checksum", None);
        assert_eq!(crate::base::machine_state::read(dir.path(), UPDATE_ATTEMPT_KEY).as_deref(), Some("1.0.0>1.1.0>install-blocked>5"));
    }

    use super::*;

    // Made with tauri-cli 2.12.4 (`signer generate`, `signer sign --app-version 99.0.0`) over
    // "envkit update fixture\n": the real (prehashed) format.
    const FX_PUB: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEJDNTAxRUNFMUUxMEQ3REMKUldUYzF4QWV6aDVRdk90MEVzRzBqNWhRcVdGQnNHK3V1dHpKNklJTnV6ZElUMDVkY1JZTHZlaUUK";
    const FX_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUYzF4QWV6aDVRdkpDaEtBc1FBSjREWlVQcTVzRm9jbVA5VnJNRFVXNTlRTW9way9za2IvMWpkNTM1Z2ZmMmNWK1oyVndUME9nNkVlcmhYeVBRWXNIOXEvK2MxL0FocndJPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk0NDA2NTk1CWZpbGU6YnVuZGxlLmJpbgl2ZXJzaW9uOjk5LjAuMApLVlorbElnNmM2enYyWDdHR0J4eVBFRGd2R1lxMUhYaGRKdHBmRzllb1NuSU9jQk1NZVUxVVJhbHlnZ0RKMFQ0aC83cGpmWFhzSTNCTGJjQ0ZaNUtBZz09Cg==";
    const FX_DATA: &[u8] = b"envkit update fixture\n";

    #[test]
    fn verifies_tauri_cli_signatures_with_either_key() {
        let fx = FX_PUB.to_string();
        let other = test_signer::public_key("other").unwrap();
        // The fixture's key as the current key, and as the next one.
        assert_eq!(verify(FX_DATA, FX_SIG, "99.0.0", &[fx.clone(), other.clone()]).unwrap(), fx);
        assert_eq!(verify(FX_DATA, FX_SIG, "v99.0.0", &[other.clone(), fx.clone()]).unwrap(), fx);
        // Tampered bytes, a key not trusted, another version.
        assert!(verify(b"envkit update fixturE\n", FX_SIG, "99.0.0", std::slice::from_ref(&fx)).unwrap_err().contains("not signed by a trusted EnvKit key"));
        assert!(verify(FX_DATA, FX_SIG, "99.0.0", &[other]).is_err());
        assert_eq!(verify(FX_DATA, FX_SIG, "98.0.0", &[fx]).unwrap_err(), "the signature is for version 99.0.0, not 98.0.0");
        // The shipped keys decode.
        for k in TRUSTED_KEYS {
            let t = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(k).unwrap()).unwrap();
            minisign_verify::PublicKey::decode(&t).unwrap();
        }
    }

    #[test]
    fn test_signer_matches_the_format() {
        let pk = test_signer::public_key("seed-a").unwrap();
        let sig = test_signer::sign("seed-a", b"bundle", "b.bin", "1.2.3").unwrap();
        assert_eq!(verify(b"bundle", &sig, "1.2.3", &[test_signer::public_key("seed-b").unwrap(), pk.clone()]).unwrap(), pk);
        assert!(verify(b"bundlf", &sig, "1.2.3", &[pk]).is_err());
        let unsigned_version = base64::engine::general_purpose::STANDARD.encode(String::from_utf8(base64::engine::general_purpose::STANDARD.decode(&sig).unwrap()).unwrap().replace("\tversion:1.2.3", ""));
        assert!(verify(b"bundle", &unsigned_version, "1.2.3", &[test_signer::public_key("seed-a").unwrap()]).is_err());
    }

    #[test]
    fn version_order() {
        use std::cmp::Ordering::*;
        assert_eq!(compare("0.33.0-beta.70", "0.33.0-beta.9"), Greater);
        assert_eq!(compare("0.33.0", "0.33.0-beta.70"), Greater);
        assert_eq!(compare("0.1.0-m3", "0.1.0-m3"), Equal);
        assert_eq!(compare("0.1.1", "0.1.0-m3"), Greater);
        assert_eq!(compare("1.0.0-1", "1.0.0-a"), Less);
        assert_eq!(compare("v1.0.0", "1.0.0"), Equal);
    }

    fn rel(v: &str, body: Option<&str>, manifest: bool) -> Release {
        Release { tag: format!("v{v}"), version: v.into(), prerelease: false, manifest: manifest.then(|| format!("https://x/{v}/latest.json")), body: body.map(str::to_string) }
    }

    #[test]
    fn required_policy_as_update_policy_ts() {
        assert!(is_required_release("Fixes\n<!-- envkit:required -->"));
        assert!(is_required_release("<!--ENVKIT:Force-Update-->"));
        assert!(is_required_release("<!--  envkit:mandatory  -->"));
        assert!(!is_required_release("envkit:required"));
        assert!(!is_required_release("<!-- envkit:optional -->"));
        let rs = vec![rel("1.0.3", Some("<!-- envkit:required -->"), false), rel("1.0.2", Some("<!-- envkit:required -->"), true), rel("1.0.1", Some("x"), true), rel("1.0.0", Some("<!-- envkit:required -->"), true)];
        assert_eq!(required_since("1.0.0", "1.0.2", &rs).as_deref(), Some("1.0.2"));
        // A marked release newer than the target does not force anything; nor one at/below current.
        assert_eq!(required_since("1.0.0", "1.0.1", &rs), None);
        assert_eq!(required_since("1.0.2", "1.0.3", &rs).as_deref(), Some("1.0.3"));
        assert_eq!(required_since("1.0.2", "1.0.2", &rs), None);
        assert_eq!(platform_release(&rs).map(|r| r.version.as_str()), Some("1.0.2"));
    }

    #[test]
    fn reads_the_releases_list_and_manifest() {
        let name = manifest_name();
        let list = json!([
            { "tag_name": "v2.0.0", "draft": true, "assets": [{ "name": name, "browser_download_url": "https://d/2" }] },
            { "tag_name": "v1.1.0", "prerelease": false, "body": "<p>Hi</p>", "assets": [{ "name": "latest-other.json" }] },
            { "tag_name": "v1.0.0", "assets": [{ "name": name, "browser_download_url": "https://d/1" }] },
        ]);
        let rs = parse_releases(&list);
        assert_eq!(rs.len(), 2);
        assert_eq!((rs[0].version.as_str(), rs[0].manifest.as_deref(), rs[0].body.as_deref()), ("1.1.0", None, Some("<p>Hi</p>")));
        assert_eq!(rs[1].manifest.as_deref(), Some("https://d/1"));
        let t = target();
        let m = json!({ "version": "v1.0.0", "notes": " New ", "platforms": { t.clone(): { "url": "https://d/f", "signature": "c2ln" } } });
        assert_eq!(parse_manifest(&m).unwrap(), ("1.0.0".into(), "https://d/f".into(), "c2ln".into(), t, Some("New".into())));
        assert!(parse_manifest(&json!({ "version": "1.0.0", "platforms": {} })).unwrap_err().starts_with("it has no entry for"));
    }

    /// The releases repo once both apps ship from it: classic (Electron)
    /// releases carry latest.yml / latest-mac.yml, Rust releases latest-rust.json + next.yml. A
    /// 0.34.0-beta.1 install is offered the newest RUST release, never a classic one, and a
    /// classic release marked required below it forces nothing.
    #[test]
    fn rust_releases_next_to_classic_ones() {
        use std::cmp::Ordering::*;
        assert_eq!(compare("0.34.0-beta.2", "0.34.0-beta.1"), Greater);
        assert_eq!(compare("0.34.0-beta.10", "0.34.0-beta.9"), Greater);
        assert_eq!(compare("0.34.0", "0.34.0-beta.10"), Greater);
        assert_eq!(compare("0.34.0-beta.1", "0.33.0-beta.71"), Greater);
        let name = manifest_name();
        let classic = |tag: &str, body: &str| json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": body, "assets": [{ "name": "latest.yml", "browser_download_url": "https://d/c/latest.yml" }, { "name": "latest-mac.yml" }, { "name": "EnvKit-Setup.exe" }] });
        let rust = |tag: &str, body: &str| json!({ "tag_name": tag, "draft": false, "prerelease": false, "body": body, "assets": [{ "name": name, "browser_download_url": format!("https://d/{tag}/{name}") }, { "name": "next.yml" }, { "name": "next-mac.yml" }] });
        let list = json!([
            classic("v0.34.1", "Classic, numbered above the Rust releases"),
            classic("v0.33.0-beta.72", "<!-- envkit:required -->"),
            rust("v0.34.0-beta.2", "Second Rust beta"),
            rust("v0.34.0-beta.1", "First Rust beta"),
            classic("v0.33.0-beta.71", "<!-- envkit:required -->"),
        ]);
        let rs = parse_releases(&list);
        assert_eq!(rs.iter().filter(|r| r.manifest.is_some()).map(|r| r.version.as_str()).collect::<Vec<_>>(), vec!["0.34.0-beta.2", "0.34.0-beta.1"]);
        let pick = platform_release(&rs).unwrap();
        assert_eq!((pick.version.as_str(), pick.manifest.as_deref()), ("0.34.0-beta.2", Some(format!("https://d/v0.34.0-beta.2/{name}").as_str())));
        assert_eq!(required_since("0.34.0-beta.1", "0.34.0-beta.2", &rs), None);
        // Only classic releases: nothing for the Rust app (the check answers "no update feed").
        assert!(platform_release(&parse_releases(&json!([classic("v0.34.1", ""), classic("v0.33.0-beta.71", "")]))).is_none());
    }

    // github.com/Env-Kit/envkit-releases/releases.atom on 2026-11-18, entries cut to id / updated /
    // link / title (it lists the 10 newest by tag: nine Rust releases, then classic beta.73).
    fn atom_fixture() -> String {
        let entry = |tag: &str, title: &str| {
            format!(
                "  <entry>\n    <id>tag:github.com,2008:Repository/1275350891/{tag}</id>\n    <updated>2026-11-18T19:12:56Z</updated>\n    <link rel=\"alternate\" type=\"text/html\" href=\"https://github.com/Env-Kit/envkit-releases/releases/tag/{tag}\"/>\n    <title>{title}</title>\n    <content type=\"html\">&lt;p&gt;See &lt;a href=&quot;https://github.com/Env-Kit/envkit-releases/releases/tag/v0.99.0&quot;&gt;here&lt;/a&gt;&lt;/p&gt;</content>\n  </entry>\n"
            )
        };
        let mut xml = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<feed xmlns=\"http://www.w3.org/2005/Atom\" xmlns:media=\"http://search.yahoo.com/mrss/\" xml:lang=\"en-US\">\n  <id>tag:github.com,2008:https://github.com/Env-Kit/envkit-releases/releases</id>\n  <link type=\"text/html\" rel=\"alternate\" href=\"https://github.com/Env-Kit/envkit-releases/releases\"/>\n  <link type=\"application/atom+xml\" rel=\"self\" href=\"https://github.com/Env-Kit/envkit-releases/releases.atom\"/>\n  <title>Release notes from envkit-releases</title>\n  <updated>2026-10-29T02:50:43Z</updated>\n",
        );
        for n in (1..=9).rev() {
            xml += &entry(&format!("v0.34.0-beta.{n}"), &format!("EnvKit v0.34.0-beta.{n} (new EnvKit, beta)"));
        }
        xml += &entry("v0.33.0-beta.73", "EnvKit v0.33.0-beta.73");
        xml + "</feed>\n"
    }

    const API: &str = "https://api.github.com/repos/Env-Kit/envkit-releases/releases?per_page=100";
    const ATOM: &str = "https://github.com/Env-Kit/envkit-releases/releases.atom";

    fn tag_url(tag: &str) -> String {
        format!("https://github.com/Env-Kit/envkit-releases/releases/download/{tag}/latest-rust.json")
    }

    fn fail(reason: &'static str, status: Option<u16>, message: &str) -> Fetch {
        Fetch { message: message.into(), reason, status }
    }

    /// A manifest with an entry for this platform (or only for another one).
    fn mf(version: &str, mine: bool) -> Value {
        let key = if mine { target() } else { "plan9-mips".to_string() };
        json!({ "version": version, "notes": "n", "platforms": { key: { "url": format!("https://d/{version}/EnvKit.bin"), "signature": "c2ln" } } })
    }

    /// `find_offer` over canned answers (an unlisted URL is a 404); the URLs asked, in order.
    fn offer(current: &str, feed: Option<&str>, json_answers: Vec<(String, Result<Value, Fetch>)>, atom: Result<String, Fetch>) -> (Offer, Vec<String>) {
        let asked = std::cell::RefCell::new(vec![]);
        let again = |e: &Fetch| Fetch { message: e.message.clone(), reason: e.reason, status: e.status };
        let json = |url: &str| {
            asked.borrow_mut().push(url.to_string());
            match json_answers.iter().find(|(u, _)| u == url) {
                Some((_, Ok(v))) => Ok(v.clone()),
                Some((_, Err(e))) => Err(again(e)),
                None => Err(fail("feed-missing", Some(404), "status code 404")),
            }
        };
        let text = |url: &str| {
            asked.borrow_mut().push(url.to_string());
            match &atom {
                Ok(x) => Ok(x.clone()),
                Err(e) => Err(again(e)),
            }
        };
        let o = find_offer(current, feed, &Net { json: &json, text: &text });
        (o, asked.into_inner())
    }

    fn found(o: &Offer) -> Option<(&str, &str, bool)> {
        match o {
            Offer::Manifest { manifest, url, listed, .. } => Some((manifest["version"].as_str().unwrap_or(""), url.as_str(), *listed)),
            _ => None,
        }
    }

    fn failure(o: &Offer) -> Option<(&str, &str)> {
        match o {
            Offer::Failed { message, reason } => Some((message.as_str(), *reason)),
            _ => None,
        }
    }

    /// The REST API rate-limited or blocked. `/releases/latest/download/latest-rust.json`
    /// can't exist (a Rust release is never `/releases/latest`), so the tags come from
    /// releases.atom and the manifest from the newest Rust tag's own download URL.
    #[test]
    fn api_failure_falls_back_to_the_atom_feed() {
        let limited = || fail("rate-limit", Some(403), "https://api.github.com/x: status code 403");
        // The entries' own links only: a link inside the (escaped) notes is not a release.
        let tags = atom_tags(&atom_fixture());
        assert_eq!((tags.len(), tags[0].as_str(), tags[9].as_str()), (10, "v0.34.0-beta.9", "v0.33.0-beta.73"));
        let c = atom_candidates(&atom_fixture(), None);
        assert_eq!(c.len(), 9, "the classic release is not a candidate: {c:?}");
        assert_eq!(c[0], Candidate { version: "0.34.0-beta.9".into(), url: tag_url("v0.34.0-beta.9") });
        assert_eq!(c[8].version, "0.34.0-beta.1");
        assert!(atom_candidates("<feed><entry><link rel=\"alternate\" href=\"https://github.com/x/y/releases/tag/services\"/></entry></feed>", None).is_empty());

        let (o, asked) = offer("0.34.0-beta.7", None, vec![(API.into(), Err(limited())), (tag_url("v0.34.0-beta.9"), Ok(mf("0.34.0-beta.9", true)))], Ok(atom_fixture()));
        assert_eq!(found(&o), Some(("0.34.0-beta.9", tag_url("v0.34.0-beta.9").as_str(), false)));
        assert_eq!(asked, vec![API.to_string(), ATOM.to_string(), tag_url("v0.34.0-beta.9")]);
        assert!(!asked.iter().any(|u| u.contains("/releases/latest/")), "{asked:?}");

        // Already on the newest: up to date, and no manifest is fetched.
        let (o, asked) = offer("0.34.0-beta.9", None, vec![(API.into(), Err(limited()))], Ok(atom_fixture()));
        assert!(matches!(o, Offer::UpToDate));
        assert_eq!(asked, vec![API.to_string(), ATOM.to_string()]);

        // Through the Atom feed too, a partial release (no entry for this platform) and a tag with
        // no manifest (404) are passed over for the release before them.
        let (o, asked) = offer("0.34.0-beta.6", None, vec![(API.into(), Err(limited())), (tag_url("v0.34.0-beta.9"), Ok(mf("0.34.0-beta.9", false))), (tag_url("v0.34.0-beta.7"), Ok(mf("0.34.0-beta.7", true)))], Ok(atom_fixture()));
        assert_eq!(found(&o).map(|f| f.0), Some("0.34.0-beta.7"));
        assert_eq!(asked[2..], [tag_url("v0.34.0-beta.9"), tag_url("v0.34.0-beta.8"), tag_url("v0.34.0-beta.7")]);
    }

    /// When neither the list nor the Atom feed answers, the status says why.
    #[test]
    fn a_failed_check_names_the_real_reason() {
        let (o, asked) = offer("0.34.0-beta.7", None, vec![(API.into(), Err(fail("rate-limit", Some(403), "status code 403")))], Err(fail("unknown", Some(503), "status code 503")));
        let (message, reason) = failure(&o).unwrap();
        assert_eq!(reason, "rate-limit");
        assert!(message.starts_with("Could not check for updates: GitHub is limiting requests from this network (rate limit)"), "{message}");
        assert_eq!(asked, vec![API.to_string(), ATOM.to_string()], "no /releases/latest/download request");

        let offline = || fail("network", None, "Dns Failed: resolve dns name api.github.com:443");
        let (o, _) = offer("0.34.0-beta.7", None, vec![(API.into(), Err(offline()))], Err(offline()));
        let (message, reason) = failure(&o).unwrap();
        assert_eq!(reason, "network");
        assert!(message.starts_with("Could not check for updates: no connection to the update server (Dns Failed"), "{message}");

        // A manifest that fails for another reason than "not there" is an error, not "up to date".
        let (o, _) = offer("0.34.0-beta.7", None, vec![(API.into(), Err(offline())), (tag_url("v0.34.0-beta.9"), Err(fail("unknown", Some(500), "status code 500")))], Ok(atom_fixture()));
        assert_eq!(failure(&o), Some(("Could not check for updates: status code 500", "unknown")));

        // The list read, but no release carries the manifest: the old "no feed yet", with no request
        // to a URL that can't exist.
        let (o, asked) = offer("0.34.0-beta.7", None, vec![(API.into(), Ok(json!([{ "tag_name": "v0.33.0-beta.73", "assets": [{ "name": "latest.yml" }] }])))], Ok(atom_fixture()));
        assert_eq!(failure(&o), Some(("No update feed for this platform yet (latest-rust.json).", "feed-missing")));
        assert_eq!(asked, vec![API.to_string()]);

        // A custom feed keeps its last step: <feed>/latest-rust.json.
        let (o, asked) = offer("1.0.0", Some("http://f"), vec![("http://f/latest-rust.json".into(), Ok(mf("2.0.0", true)))], Err(fail("feed-missing", Some(404), "status code 404")));
        assert_eq!(found(&o), Some(("2.0.0", "http://f/latest-rust.json", false)));
        assert_eq!(asked, vec!["http://f/releases.json", "http://f/releases.atom", "http://f/latest-rust.json"]);
        let (o, _) = offer("1.0.0", Some("http://f"), vec![], Ok("<feed/>".into()));
        assert_eq!(failure(&o), Some(("No update feed for this platform yet (latest-rust.json).", "feed-missing")));
    }

    /// A partial release: the newest release with latest-rust.json has no entry for this
    /// platform (published for one platform first). The release before it is offered; with none,
    /// the app is up to date, not in error.
    #[test]
    fn partial_release_does_not_hide_the_one_before() {
        let rel = |tag: &str, manifest: bool| json!({ "tag_name": tag, "draft": false, "body": "", "assets": if manifest { json!([{ "name": "latest-rust.json", "browser_download_url": tag_url(tag) }]) } else { json!([{ "name": "latest.yml" }]) } });
        let list = json!([rel("v0.34.0-beta.10", true), rel("v0.34.0-beta.9", true), rel("v0.34.0-beta.8", true), rel("v0.33.0-beta.73", false)]);
        let answers = || vec![(API.to_string(), Ok(list.clone())), (tag_url("v0.34.0-beta.10"), Ok(mf("0.34.0-beta.10", false))), (tag_url("v0.34.0-beta.9"), Ok(mf("0.34.0-beta.9", true))), (tag_url("v0.34.0-beta.8"), Ok(mf("0.34.0-beta.8", true)))];

        let (o, asked) = offer("0.34.0-beta.8", None, answers(), Ok(String::new()));
        assert_eq!(found(&o), Some(("0.34.0-beta.9", tag_url("v0.34.0-beta.9").as_str(), true)));
        assert_eq!(asked, vec![API.to_string(), tag_url("v0.34.0-beta.10"), tag_url("v0.34.0-beta.9")]);
        match &o {
            Offer::Manifest { releases, .. } => assert_eq!(releases.len(), 4, "the list stays for the required markers and the notes"),
            _ => panic!("no manifest"),
        }

        // On beta.9 only the partial beta.10 is newer: up to date, and beta.9's manifest is not read.
        let (o, asked) = offer("0.34.0-beta.9", None, answers(), Ok(String::new()));
        assert!(matches!(o, Offer::UpToDate));
        assert_eq!(asked, vec![API.to_string(), tag_url("v0.34.0-beta.10")]);

        assert!(has_platform_entry(&mf("1.0.0", true)) && !has_platform_entry(&mf("1.0.0", false)));
        assert!(has_platform_entry(&json!({ "version": "1.0.0", "url": "u", "signature": "s" })), "a flat manifest is its own entry");
    }

    /// The list is read 100 at a time, so a required release
    /// stays in the window with more than 30 releases above it.
    #[test]
    fn required_marker_window_is_the_100_read() {
        assert_eq!(RELEASES_PER_PAGE, 100);
        assert_eq!(releases_list_url(None), API);
        assert_eq!(releases_list_url(Some("http://f")), "http://f/releases.json");
        let list = Value::Array((1..=100u32).rev().map(|n| json!({ "tag_name": format!("v0.34.0-beta.{n}"), "body": if n == 20 { "Fix\n<!-- envkit:required -->" } else { "x" }, "assets": [{ "name": "latest-rust.json" }] })).collect());
        let rs = parse_releases(&list);
        assert_eq!(rs.len(), 100);
        // beta.20 is the 81st of the list: outside the old 30, inside the 100.
        assert_eq!(required_since("0.34.0-beta.19", "0.34.0-beta.100", &rs).as_deref(), Some("0.34.0-beta.20"));
        assert_eq!(required_since("0.34.0-beta.19", "0.34.0-beta.100", &rs[..30]), None);
        assert_eq!(listed_candidates(&rs)[0].version, "0.34.0-beta.100");
    }

    /// A build with the release key baked in trusts no placeholder key, with or without a next key.
    #[test]
    fn release_keys_replace_every_placeholder() {
        let placeholders = [PLACEHOLDER_PREVIEW_CURRENT_PUBKEY, PLACEHOLDER_PREVIEW_NEXT_PUBKEY];
        // ENVKIT_EXPECT_RELEASE_KEYS=1: the run that builds with ENVKIT_UPDATER_PUBKEY set must
        // really have compiled it in (a cached build without it would pass the other branch).
        let baked = option_env!("ENVKIT_UPDATER_PUBKEY");
        if std::env::var_os("ENVKIT_EXPECT_RELEASE_KEYS").is_some() {
            assert_ne!(baked, None, "this build was compiled without ENVKIT_UPDATER_PUBKEY");
        }
        if PLACEHOLDER_KEYS {
            assert_eq!(TRUSTED_KEYS, placeholders);
        } else {
            assert!(TRUSTED_KEYS.iter().all(|k| !placeholders.contains(k)), "{TRUSTED_KEYS:?}");
            assert_eq!(Some(TRUSTED_KEYS[0]), option_env!("ENVKIT_UPDATER_PUBKEY"));
        }
    }

    #[test]
    fn only_the_official_build_updates_from_us() {
        assert!(supported_in(true, false, false));
        assert!(!supported_in(false, false, true) && !supported_in(false, true, false), "EnvKit Dev");
        assert!(supported_in(false, true, true), "its own feed and keys");
    }

    #[test]
    fn notes_as_text() {
        assert_eq!(html_to_text("<h2>New</h2><ul><li>One &amp; two</li><li>Three</li></ul><!-- envkit:required -->"), "New\n• One & two\n• Three");
    }
}
