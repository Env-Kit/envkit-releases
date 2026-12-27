//! Service versions added after a build: the remote catalog, and versions a user types.
//!
//! The built-in catalog (`catalog.toml`, compiled in) only changes with a release. Two ways add to
//! it without one:
//!
//! 1. **The remote catalog.** `catalog-rust.toml` on the `services` release of envkit-releases,
//!    next to the mirrored archives, with `catalog-rust.toml.sig`: a minisign signature made with
//!    the UPDATER key (`tauri signer sign --app-version catalog-<serial>`), checked against the
//!    same trusted keys as an update ([`crate::app::updates::trusted_keys`]). Its `version:` must be
//!    `catalog-<serial>` of the file itself, so an update's signature can't pass for a catalog
//!    and a catalog's can't pass for an update. The daemon reads it at start and every 6 hours
//!    and keeps the last good one in `<data>/cache/` (checked again when read back). A catalog
//!    with a lower serial than the one kept is refused: an old file can't be replayed to hide
//!    versions or bring back a template. It can only ADD: an entry the build already has (same
//!    id, version, OS and architecture) is ignored, so a remote file can't change what a known
//!    version downloads. `[defaults]` picks the version an install without one gets; otherwise
//!    that stays the build's own. Every entry carries its sha256, checked at install like any.
//!
//! 2. **A typed version** (Service → Settings → Custom version, `envkit install rustfs 1.0.5`):
//!    for a service whose downloads are GitHub release assets with a stable name, a `[[template]]`
//!    (built-in or remote) gives the URL for `{v}`. The checksum is the asset's `digest` from
//!    GitHub's API (the upstream's own, over TLS); a file GitHub gives no digest for is refused,
//!    as nothing is installed unchecked.
//!
//! Nothing here is required: offline, rate-limited or a bad file, the built-in catalog stands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::Deserialize;

use crate::services::installer::{Artifact, Format};

/// Where the published catalog lives: the `services` prerelease that holds the mirrored archives.
pub const CATALOG_URL: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services/catalog-rust.toml";
const FILE: &str = "catalog-rust.toml";
const REFRESH: Duration = Duration::from_secs(6 * 60 * 60);
/// After a failed fetch (offline at start, a proxy not set yet): try again sooner.
const RETRY: Duration = Duration::from_secs(20 * 60);
/// A catalog is a few KB; anything far larger is not ours.
const MAX_BYTES: u64 = 1024 * 1024;

/// A download whose URL follows the version: `{v}` is replaced (a leading `v` the user typed is
/// dropped first, so `{v}` is always the bare number).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Template {
    pub id: String,
    #[serde(default = "linux")]
    pub os: String,
    pub arch: String,
    pub format: Format,
    pub url: String,
}

fn linux() -> String {
    "linux".into()
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct RemoteFile {
    pub serial: u64,
    #[serde(default)]
    pub artifact: Vec<Artifact>,
    #[serde(default)]
    pub template: Vec<Template>,
    /// id → the version an install without a version gets.
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
}

static REMOTE: RwLock<Option<Arc<RemoteFile>>> = RwLock::new(None);

fn current() -> Option<Arc<RemoteFile>> {
    REMOTE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set(file: RemoteFile) {
    *REMOTE.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(file));
}

fn mine(os: &str, arch: &str) -> bool {
    os == std::env::consts::OS && arch == std::env::consts::ARCH
}

/// The remote catalog's entries the built-in one lacks, lowest version first per service.
pub fn extra_artifacts(builtin: &[Artifact]) -> Vec<Artifact> {
    current().map(|r| extras(builtin, &r)).unwrap_or_default()
}

/// [`extra_artifacts`] for a given remote file.
pub fn extras(builtin: &[Artifact], remote: &RemoteFile) -> Vec<Artifact> {
    let known = |a: &Artifact| builtin.iter().any(|b| b.id == a.id && b.version == a.version && b.os == a.os && b.arch == a.arch);
    let mut out: Vec<Artifact> = Vec::new();
    for a in remote.artifact.iter().cloned() {
        if !known(&a) && !out.iter().any(|b| b.id == a.id && b.version == a.version && b.os == a.os && b.arch == a.arch) {
            out.push(a);
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| crate::services::installer::numeric_key(&a.version).cmp(&crate::services::installer::numeric_key(&b.version))));
    out
}

/// The remote catalog's default version for `id`, if it names one.
pub fn default_for(id: &str) -> Option<String> {
    current().and_then(|r| r.defaults.get(id).cloned())
}

/// The template for `id` on this machine: the remote catalog's first (it can fix a renamed
/// asset), then the build's own.
pub fn template(id: &str) -> Option<Template> {
    let remote = current().map(|r| r.template.clone()).unwrap_or_default();
    remote
        .into_iter()
        .chain(crate::services::installer::builtin_templates())
        .find(|t| t.id == id && mine(&t.os, &t.arch))
}

/// The serial of the catalog in use (0 = none), for diagnostics.
pub fn serial() -> u64 {
    current().map(|r| r.serial).unwrap_or(0)
}

/// Parses `bytes` and checks `signature` (base64 of the .sig file) against `keys`: the signed
/// version must be `catalog-<serial>` of this very file.
pub fn parse_verified(bytes: &[u8], signature: &str, keys: &[String]) -> Result<RemoteFile, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the catalog is not UTF-8 text".to_string())?;
    let file: RemoteFile = toml::from_str(text).map_err(|e| format!("the catalog does not parse: {e}"))?;
    if file.serial == 0 {
        return Err("the catalog has no serial".into());
    }
    crate::app::updates::verify_exact(bytes, signature, &format!("catalog-{}", file.serial), keys)?;
    let id_ok = |id: &str| !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    for a in &file.artifact {
        if !id_ok(&a.id) || clean_version(&a.version).as_deref() != Ok(a.version.as_str()) {
            return Err(format!("{:?} {:?}: not a valid id and version", a.id, a.version));
        }
        let hex = a.sha256.len() == 64 && a.sha256.bytes().all(|b| b.is_ascii_hexdigit());
        if !hex {
            return Err(format!("{} {}: no valid sha256", a.id, a.version));
        }
        if a.urls.iter().chain(std::iter::once(&a.mirror)).any(|u| !u.is_empty() && !u.starts_with("https://")) {
            return Err(format!("{} {}: a download that is not https", a.id, a.version));
        }
    }
    if let Some(t) = file.template.iter().find(|t| !id_ok(&t.id) || !t.url.contains("{v}") || github_asset(&t.url.replace("{v}", "1.0.0")).is_none()) {
        return Err(format!("template for {}: the URL must be a GitHub release file with {{v}}", t.id));
    }
    if let Some((id, v)) = file.defaults.iter().find(|(id, v)| !id_ok(id) || clean_version(v).as_deref() != Ok(v.as_str())) {
        return Err(format!("default {id:?} = {v:?}: not a valid id and version"));
    }
    Ok(file)
}

fn cache_paths(data: &Path) -> (PathBuf, PathBuf) {
    let dir = data.join("cache");
    (dir.join(FILE), dir.join(format!("{FILE}.sig")))
}

/// The kept catalog, checked again (the data folder is writable by the user).
pub fn read_cache(data: &Path, keys: &[String]) -> Result<RemoteFile, String> {
    let (file, sig) = cache_paths(data);
    let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
    let sig = std::fs::read_to_string(&sig).map_err(|e| e.to_string())?;
    parse_verified(&bytes, &sig, keys)
}

/// [`read_cache`] into use, at daemon start.
pub fn load_cached(data: &Path) {
    match read_cache(data, &crate::app::updates::trusted_keys()) {
        Ok(f) => {
            tracing::info!(serial = f.serial, artifacts = f.artifact.len(), "remote catalog loaded from cache");
            set(f);
        }
        Err(e) if cache_paths(data).0.exists() => tracing::warn!("ignoring the kept remote catalog: {e}"),
        Err(_) => {}
    }
}

fn url() -> String {
    let seam = if cfg!(any(debug_assertions, feature = "test-seams")) { std::env::var("ENVKIT_CATALOG_URL").ok() } else { None };
    seam.filter(|u| !u.trim().is_empty()).unwrap_or_else(|| CATALOG_URL.to_string())
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let agent = crate::base::http_client::builder(url)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent(&format!("EnvKit/{}", crate::base::broker_protocol::app_version()))
        .build();
    let resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    resp.into_reader().take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("the catalog is too large".into());
    }
    Ok(bytes)
}

/// Fetches `<base>` and `<base>.sig`, checks them, and keeps them in `<data>/cache` when the
/// serial is above `have`. `Ok(None)`: the same catalog as the one in use.
pub fn fetch_and_keep(data: &Path, base: &str, keys: &[String], have: u64) -> Result<Option<RemoteFile>, String> {
    let bytes = get(base)?;
    let sig = String::from_utf8(get(&format!("{base}.sig"))?).map_err(|_| "the signature is not text".to_string())?;
    let file = parse_verified(&bytes, &sig, keys)?;
    if file.serial < have {
        return Err(format!("refusing catalog {} older than the one in use ({have})", file.serial));
    }
    if file.serial == have {
        return Ok(None);
    }
    let (path, sig_path) = cache_paths(data);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // The signature first: a crash between the two leaves a pair that fails the check (and is
    // fetched again), never an unsigned file that passes.
    crate::base::atomic::write_atomic(&sig_path, sig.as_bytes()).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(Some(file))
}

/// Fetches the published catalog. `Ok(true)` when a newer one is now in use.
pub fn refresh(data: &Path) -> Result<bool, String> {
    match fetch_and_keep(data, &url(), &crate::app::updates::trusted_keys(), serial())? {
        None => Ok(false),
        Some(file) => {
            tracing::info!(serial = file.serial, artifacts = file.artifact.len(), "remote catalog updated");
            set(file);
            Ok(true)
        }
    }
}

/// At daemon start, after the engine set the HTTP settings (proxy, extra CA): the kept catalog
/// now, then a fetch, then one every 6 hours (20 minutes after a failure).
pub fn spawn_background(data: &Path) {
    load_cached(data);
    let data = data.to_path_buf();
    let _ = std::thread::Builder::new().name("remote-catalog".into()).spawn(move || loop {
        let wait = match refresh(&data) {
            Ok(_) => REFRESH,
            Err(e) => {
                tracing::info!("remote catalog not refreshed: {e}");
                RETRY
            }
        };
        std::thread::sleep(wait);
    });
}

/// A version as the user typed it, made safe for a URL: `v1.0.5` → `1.0.5`.
pub fn clean_version(v: &str) -> Result<String, String> {
    let v = v.trim();
    let v = v.strip_prefix(['v', 'V']).unwrap_or(v);
    let ok = !v.is_empty()
        && v.len() <= 40
        && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
        && v.as_bytes()[0].is_ascii_digit()
        && v.as_bytes()[v.len() - 1].is_ascii_alphanumeric();
    if ok {
        Ok(v.to_string())
    } else {
        Err(format!("{v:?} is not a version number"))
    }
}

/// `https://github.com/<owner>/<repo>/releases/download/<tag>/<name>` → its parts.
fn github_asset(url: &str) -> Option<(&str, &str, &str, &str)> {
    let rest = url.strip_prefix("https://github.com/")?;
    let mut p = rest.splitn(6, '/');
    let (owner, repo, releases, download, tag, name) = (p.next()?, p.next()?, p.next()?, p.next()?, p.next()?, p.next()?);
    (releases == "releases" && download == "download" && !name.contains('/')).then_some((owner, repo, tag, name))
}

/// The sha256 GitHub records for an asset of `release` (the JSON of `GET /repos/{o}/{r}/releases/tags/{tag}`).
pub fn asset_digest(release: &serde_json::Value, name: &str) -> Result<String, String> {
    let assets = release["assets"].as_array().ok_or("the release lists no files")?;
    let asset = assets.iter().find(|a| a["name"] == name).ok_or_else(|| format!("the release has no file {name}"))?;
    let digest = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    digest.map(|h| h.to_ascii_lowercase()).ok_or_else(|| format!("GitHub gives no checksum for {name}, so EnvKit can't check the download"))
}

/// The artifact for `version` from `t`: the URL, and the checksum from GitHub's API. Blocking.
pub fn from_template(t: &Template, version: &str) -> Result<Artifact, String> {
    let v = clean_version(version)?;
    let url = t.url.replace("{v}", &v);
    let (owner, repo, tag, name) = github_asset(&url).ok_or("this service's downloads are not GitHub release files")?;
    let api = std::env::var("ENVKIT_GITHUB_API").ok().filter(|_| cfg!(any(debug_assertions, feature = "test-seams"))).unwrap_or_else(|| "https://api.github.com".into());
    let api_url = format!("{api}/repos/{owner}/{repo}/releases/tags/{tag}");
    let agent = crate::base::http_client::builder(&api_url)
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .user_agent(&format!("EnvKit/{}", crate::base::broker_protocol::app_version()))
        .build();
    let release: serde_json::Value = match agent.get(&api_url).set("Accept", "application/vnd.github+json").call() {
        Ok(r) => r.into_json().map_err(|e| e.to_string())?,
        Err(ureq::Error::Status(404, _)) => return Err(format!("{owner}/{repo} has no release {tag} on GitHub")),
        Err(ureq::Error::Status(403 | 429, _)) => return Err("GitHub is limiting requests from this network right now; try again in a few minutes".into()),
        Err(e) => return Err(format!("can't reach GitHub ({e})")),
    };
    let sha256 = asset_digest(&release, name)?;
    Ok(Artifact { id: t.id.clone(), version: v, os: t.os.clone(), arch: t.arch.clone(), format: t.format, sha256, mirror: String::new(), urls: vec![url] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::updates::test_signer;

    const SEED: &str = "remote-catalog-test";

    fn keys() -> Vec<String> {
        vec![test_signer::public_key(SEED).unwrap()]
    }

    fn body(serial: u64) -> String {
        format!(
            "serial = {serial}\n\n[defaults]\nrustfs = \"1.0.5\"\n\n[[artifact]]\nid = \"rustfs\"\nversion = \"1.0.5\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\nsha256 = \"{}\"\nurls = [\"https://github.com/rustfs/rustfs/releases/download/1.0.5/rustfs-windows-x86_64-v1.0.5.zip\"]\n",
            "a".repeat(64)
        )
    }

    #[test]
    fn a_catalog_signed_for_its_serial_is_accepted() {
        let b = body(7);
        let sig = test_signer::sign(SEED, b.as_bytes(), FILE, "catalog-7").unwrap();
        let f = parse_verified(b.as_bytes(), &sig, &keys()).unwrap();
        assert_eq!((f.serial, f.artifact.len(), f.defaults.get("rustfs").map(String::as_str)), (7, 1, Some("1.0.5")));
    }

    #[test]
    fn wrong_serial_update_signature_tamper_or_key_are_refused() {
        let b = body(7);
        // Signed for another serial (a replay of an older signature on a newer file).
        let other = test_signer::sign(SEED, b.as_bytes(), FILE, "catalog-6").unwrap();
        assert!(parse_verified(b.as_bytes(), &other, &keys()).unwrap_err().contains("catalog-6"));
        // An update's signature (version 0.34.0) can't pass for a catalog.
        let update = test_signer::sign(SEED, b.as_bytes(), FILE, "0.34.0").unwrap();
        assert!(parse_verified(b.as_bytes(), &update, &keys()).is_err());
        // One changed byte.
        let sig = test_signer::sign(SEED, b.as_bytes(), FILE, "catalog-7").unwrap();
        let tampered = b.replace("1.0.5/rustfs", "1.0.6/rustfs");
        assert!(parse_verified(tampered.as_bytes(), &sig, &keys()).is_err());
        // Another key.
        assert!(parse_verified(b.as_bytes(), &sig, &[test_signer::public_key("someone-else").unwrap()]).is_err());
    }

    #[test]
    fn a_catalog_signature_does_not_pass_as_an_update() {
        let b = body(7);
        let sig = test_signer::sign(SEED, b.as_bytes(), FILE, "catalog-7").unwrap();
        assert!(crate::app::updates::verify(b.as_bytes(), &sig, "0.34.0", &keys()).is_err());
    }

    #[test]
    fn bad_entries_are_refused() {
        let no_sha = body(3).replace(&"a".repeat(64), "abc");
        let sig = test_signer::sign(SEED, no_sha.as_bytes(), FILE, "catalog-3").unwrap();
        assert!(parse_verified(no_sha.as_bytes(), &sig, &keys()).unwrap_err().contains("sha256"));
        let http = body(3).replace("https://github.com", "http://github.com");
        let sig = test_signer::sign(SEED, http.as_bytes(), FILE, "catalog-3").unwrap();
        assert!(parse_verified(http.as_bytes(), &sig, &keys()).unwrap_err().contains("https"));
    }

    #[test]
    fn the_remote_catalog_only_adds_versions() {
        let a = |v: &str, sha: char| Artifact { id: "rustfs".into(), version: v.into(), os: "windows".into(), arch: "x86_64".into(), format: Format::Zip, sha256: sha.to_string().repeat(64), mirror: String::new(), urls: vec![] };
        let builtin = vec![a("1.0.3", 'a')];
        // 1.0.3 again with another checksum: ignored (the build's own entry stands).
        let remote = RemoteFile { serial: 1, artifact: vec![a("1.0.10", 'c'), a("1.0.3", 'f'), a("1.0.5", 'b'), a("1.0.5", 'b')], ..Default::default() };
        let got: Vec<String> = extras(&builtin, &remote).into_iter().map(|x| x.version).collect();
        assert_eq!(got, ["1.0.5", "1.0.10"]);
    }

    /// A tiny HTTP server answering `path -> body`, for as many requests as `hits`.
    fn serve(routes: Vec<(String, Vec<u8>)>, hits: usize) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(hits) {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let found = routes.iter().find(|(p, _)| *p == path);
                let (status, body) = found.map(|(_, b)| ("200 OK", b.clone())).unwrap_or(("404 Not Found", vec![]));
                let _ = write!(stream, "HTTP/1.1 {status}
content-length: {}
connection: close

", body.len());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{addr}/{FILE}")
    }

    fn published(serial: u64) -> Vec<(String, Vec<u8>)> {
        let b = body(serial);
        let sig = test_signer::sign(SEED, b.as_bytes(), FILE, &format!("catalog-{serial}")).unwrap();
        vec![(format!("/{FILE}"), b.into_bytes()), (format!("/{FILE}.sig"), sig.into_bytes())]
    }

    #[test]
    fn fetched_catalog_is_kept_read_back_and_never_rolled_back() {
        let data = tempfile::tempdir().unwrap();
        // A newer catalog than the one in use (none): kept on disk, read back verified.
        let base = serve(published(20), 2);
        let got = fetch_and_keep(data.path(), &base, &keys(), 0).unwrap().unwrap();
        assert_eq!(got.serial, 20);
        assert_eq!(read_cache(data.path(), &keys()).unwrap(), got);
        // The same serial: nothing to do.
        let base = serve(published(20), 2);
        assert_eq!(fetch_and_keep(data.path(), &base, &keys(), 20).unwrap(), None);
        // An older one (a replayed file): refused, the kept one stays.
        let base = serve(published(19), 2);
        assert!(fetch_and_keep(data.path(), &base, &keys(), 20).unwrap_err().contains("older"));
        assert_eq!(read_cache(data.path(), &keys()).unwrap().serial, 20);
        // A kept file edited on disk no longer verifies.
        let (file, _) = cache_paths(data.path());
        std::fs::write(&file, std::fs::read_to_string(&file).unwrap().replace("1.0.5/rustfs", "6.6.6/rustfs")).unwrap();
        assert!(read_cache(data.path(), &keys()).is_err());
        // No signature published: refused.
        let base = serve(vec![published(21).remove(0)], 2);
        assert!(fetch_and_keep(data.path(), &base, &keys(), 20).is_err());
    }

    /// What `catalog.py publish` makes: signed by the real `tauri signer sign --app-version
    /// catalog-5` (tauri-cli 2.12.4, a throwaway key whose .pub is committed next to it).
    #[test]
    fn a_catalog_signed_by_the_tauri_cli_verifies() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/remote-catalog");
        let bytes = std::fs::read(dir.join(FILE)).unwrap();
        let sig = std::fs::read_to_string(dir.join(format!("{FILE}.sig"))).unwrap();
        let key = vec![std::fs::read_to_string(dir.join("throwaway.key.pub")).unwrap().trim().to_string()];
        let f = parse_verified(&bytes, &sig, &key).unwrap();
        assert_eq!((f.serial, f.artifact[0].version.as_str()), (5, "1.0.6"));
        // Not with the update keys this build trusts.
        assert!(parse_verified(&bytes, &sig, &crate::app::updates::trusted_keys()).is_err());
    }

    #[test]
    fn traversal_and_foreign_templates_are_refused() {
        for (from, to) in [("version = \"1.0.5\"", "version = \"../x\""), ("id = \"rustfs\"", "id = \"../rustfs\""), ("rustfs = \"1.0.5\"", "rustfs = \"1.0.5/..\"")] {
            let b = body(4).replacen(from, to, 1);
            let sig = test_signer::sign(SEED, b.as_bytes(), FILE, "catalog-4").unwrap();
            assert!(parse_verified(b.as_bytes(), &sig, &keys()).is_err(), "{to}");
        }
        let b = format!("{}\n[[template]]\nid = \"rustfs\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\nurl = \"https://example.com/{{v}}/x.zip\"\n", body(4));
        let sig = test_signer::sign(SEED, b.as_bytes(), FILE, "catalog-4").unwrap();
        assert!(parse_verified(b.as_bytes(), &sig, &keys()).unwrap_err().contains("GitHub"));
    }

    #[test]
    fn typed_versions_are_cleaned() {
        assert_eq!(clean_version(" v1.0.5 ").unwrap(), "1.0.5");
        assert_eq!(clean_version("1.0.0-alpha.3").unwrap(), "1.0.0-alpha.3");
        for bad in ["", "latest", "1.0/../x", "1.0?x=1", "1 0", "v", "vv1.0", "1.0.", "1.0-", ".."] {
            assert!(clean_version(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn github_asset_urls_split_and_digests_are_read() {
        assert_eq!(
            github_asset("https://github.com/rustfs/rustfs/releases/download/1.0.5/rustfs-windows-x86_64-v1.0.5.zip"),
            Some(("rustfs", "rustfs", "1.0.5", "rustfs-windows-x86_64-v1.0.5.zip"))
        );
        assert_eq!(github_asset("https://go.dev/dl/go1.27.1.windows-amd64.zip"), None);
        let hex = "B".repeat(64);
        let rel = serde_json::json!({ "assets": [
            { "name": "a.zip", "digest": format!("sha256:{hex}") },
            { "name": "old.zip", "digest": null },
        ]});
        assert_eq!(asset_digest(&rel, "a.zip").unwrap(), "b".repeat(64));
        assert!(asset_digest(&rel, "old.zip").unwrap_err().contains("no checksum"));
        assert!(asset_digest(&rel, "missing.zip").unwrap_err().contains("no file"));
    }

    /// Network: a typed version resolves to the checksum the built-in catalog already pins for it
    /// (GitHub's digest = what we checked by hand). `cargo test -- --ignored typed_version_matches`.
    #[test]
    #[ignore]
    fn typed_version_matches_the_builtin_checksum() {
        for t in crate::services::installer::builtin_templates().into_iter().filter(|t| t.id == "rustfs") {
            let got = from_template(&t, "v1.0.3").unwrap();
            let pinned = crate::services::installer::catalog().into_iter().find(|a| a.id == "rustfs" && a.version == "1.0.3" && a.os == t.os && a.arch == t.arch).unwrap();
            assert_eq!((got.sha256, got.urls[0].as_str()), (pinned.sha256, pinned.urls[0].as_str()), "{} {}", t.os, t.arch);
        }
    }

    /// Network: a version no catalog lists (RustFS 1.0.6), typed, installed for this machine:
    /// resolved through the template, downloaded, checked against GitHub's digest, extracted.
    /// `cargo test -- --ignored typed_version_installs`.
    #[test]
    #[ignore]
    fn typed_version_installs() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let art = rt.block_on(crate::services::installer::resolve_requested("RustFS", "rustfs", Some("v1.0.6"))).unwrap();
        assert_eq!(art.version, "1.0.6");
        let tmp = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(tmp.path());
        let dir = crate::services::installer::install(&data, &art, &crate::services::installer::HttpFetch).unwrap();
        assert!(dir.exists(), "{}", dir.display());
        assert_eq!(crate::services::installer::active_version(&data, "rustfs").as_deref(), Some("1.0.6"));
        // A version upstream never released: a clear error, nothing installed.
        let err = rt.block_on(crate::services::installer::resolve_requested("RustFS", "rustfs", Some("9.9.9"))).unwrap_err();
        assert!(err.contains("no release 9.9.9"), "{err}");
    }

    #[test]
    fn every_builtin_template_expands_to_a_github_asset() {
        let all = crate::services::installer::builtin_templates();
        assert!(all.iter().any(|t| t.id == "rustfs"));
        for t in all {
            let url = t.url.replace("{v}", "1.2.3");
            assert!(github_asset(&url).is_some(), "{}: {url}", t.id);
        }
    }
}
