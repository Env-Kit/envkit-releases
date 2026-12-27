//! `sites.icon`: a site's own icon for the site lists (Electron src/engine/site-icon.ts and its
//! `envkit:sites:icon` handler in src/main/engine-bridge.ts). Same order, same answer shape
//! ({src: data URL | null, kind: 'favicon' | 'github' | null}) and the same cache files:
//!   1. a favicon in the project, checked by its bytes, never through a link out of the root;
//!   2. else the avatar of the GitHub owner of `origin`, fetched here through the proxy settings
//!      (Electron's proxyFetch: general.proxy_url, then HTTPS_PROXY/ALL_PROXY, NO_PROXY wins),
//!      cached as `<data>/cache/site-icons/<owner>.png` for 7 days, a failed fetch as
//!      `<owner>.miss` for 1 day; never reported to telemetry;
//!   3. else nulls (the renderer shows the framework logo).

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use serde_json::{json, Value};

use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};

pub const OPS: &[OpDef] = &[OpDef {
    name: "sites.icon",
    summary: "The site's own icon as a data URL: a favicon in the project (≤ 512 KB, checked by its bytes), else its GitHub owner's avatar (cached 7 days), else {src: null, kind: null}",
    mutates: false,
    entitlement: Entitlement::Free,
    params: &["name"],
}];

pub const MAX_ICON_BYTES: u64 = 512 * 1024;
pub const AVATAR_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub const AVATAR_MISS_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const AVATAR_TIMEOUT: Duration = Duration::from_secs(5);

pub fn is_op(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

pub async fn call(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    if name != "sites.icon" {
        return Err(OpError::new("UNKNOWN_OP", format!("{name} is registered but has no handler")));
    }
    let site_name = params.get("name").and_then(Value::as_str).ok_or_else(|| OpError::new("BAD_PARAMS", "missing string parameter \"name\""))?;
    // Electron answers nulls for an unknown site (the list may be a tick behind).
    let Some(site) = engine.config.get().sites.into_iter().find(|s| s.name == site_name) else {
        return Ok(answer(None));
    };
    let deps = AvatarDeps { cache_dir: engine.data.root().join("cache").join("site-icons"), base: avatar_base(), proxy: engine.config.raw_value(&["general", "proxy_url"]).and_then(|v| v.as_str().map(str::to_string)) };
    let root = site.root.clone();
    let doc_root = site.doc_root.clone();
    let found = tokio::task::spawn_blocking(move || site_icon(&root, &doc_root, &deps, &http_get)).await.map_err(|e| OpError::new("FAILED", e.to_string()))?;
    Ok(answer(found))
}

fn answer(found: Option<(String, &'static str)>) -> Value {
    match found {
        Some((src, kind)) => json!({ "src": src, "kind": kind }),
        None => json!({ "src": null, "kind": null }),
    }
}

/// The avatar host: https://github.com; e2e tests and UI plans point it at a local server
/// (`ENVKIT_GITHUB_AVATAR_URL`), only in debug and `test-seams` builds.
fn avatar_base() -> String {
    let seam = if cfg!(any(debug_assertions, feature = "test-seams")) { std::env::var("ENVKIT_GITHUB_AVATAR_URL").ok() } else { None };
    seam.map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "https://github.com".into())
}

pub struct AvatarDeps {
    pub cache_dir: PathBuf,
    pub base: String,
    pub proxy: Option<String>,
}

/// GET `url` (through `proxy` when given): the body, or None for anything but a 200 image-sized body.
pub type Fetch<'a> = &'a dyn Fn(&str, Option<&str>) -> Option<Vec<u8>>;

/// sites.icon: favicon, else the GitHub owner's avatar, else None.
pub fn site_icon(root: &Path, doc_root: &str, deps: &AvatarDeps, fetch: Fetch) -> Option<(String, &'static str)> {
    if let Some(src) = find_favicon(root, doc_root) {
        return Some((src, "favicon"));
    }
    let owner = github_owner(root)?;
    github_avatar(&owner, deps, fetch).map(|src| (src, "github"))
}

/// Names looked for in the site root and in its doc root, in this order.
const ROOT_NAMES: &[&str] = &["favicon.svg", "favicon.ico", "favicon.png", "apple-touch-icon.png"];

/// Then these, relative to the site root (site-icon.ts RELATIVE).
const RELATIVE: &[&str] = &[
    "public/favicon.svg",
    "public/favicon.ico",
    "public/favicon.png",
    "public/apple-touch-icon.png",
    "public/icon.svg",
    "public/icon.png",
    "app/favicon.ico",
    "app/icon.svg",
    "app/icon.png",
    "src/app/favicon.ico",
    "src/favicon.ico",
    "src/assets/favicon.svg",
    "src/assets/favicon.ico",
    "src/assets/favicon.png",
    "static/favicon.svg",
    "static/favicon.ico",
    "static/favicon.png",
    "web/favicon.ico",
    "favicon.ico",
];

pub fn icon_candidates(root: &Path, doc_root: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        if !out.contains(&p) {
            out.push(p);
        }
    };
    let mut dirs = vec![root.to_path_buf()];
    if !doc_root.is_empty() {
        dirs.push(root.join(doc_root));
    }
    for d in &dirs {
        for n in ROOT_NAMES {
            add(d.join(n));
        }
    }
    for rel in RELATIVE {
        add(rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part)));
    }
    out
}

/// The image type of `buf` from its first bytes (sniffImage), or None.
pub fn sniff_image(buf: &[u8]) -> Option<&'static str> {
    if buf.starts_with(&[0, 0, 1, 0]) {
        return Some("image/x-icon");
    }
    if buf.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some("image/png");
    }
    if buf.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if buf.starts_with(b"GIF87a") || buf.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if buf.len() >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    let head = String::from_utf8_lossy(&buf[..buf.len().min(4096)]);
    is_svg_head(head.trim_start_matches('\u{feff}')).then_some("image/svg+xml")
}

/// `\s*(<?xml …?>\s*)?((<!-- … -->|<!DOCTYPE …>)\s*)*<svg[\s>]`, case-insensitive.
fn is_svg_head(s: &str) -> bool {
    let mut rest = s.trim_start();
    if rest.starts_with("<?xml") {
        match rest.find("?>") {
            Some(i) => rest = rest[i + 2..].trim_start(),
            None => return false,
        }
    }
    loop {
        if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(i) => rest = rest[i + 3..].trim_start(),
                None => return false,
            }
        } else if rest.as_bytes().get(..9).is_some_and(|b| b.eq_ignore_ascii_case(b"<!doctype")) {
            match rest.find('>') {
                Some(i) => rest = rest[i + 1..].trim_start(),
                None => return false,
            }
        } else {
            break;
        }
    }
    let b = rest.as_bytes();
    b.len() >= 5 && b[..4].eq_ignore_ascii_case(b"<svg") && (b[4] == b'>' || b[4].is_ascii_whitespace())
}

fn data_url(mime: &str, buf: &[u8]) -> String {
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(buf))
}

/// The first favicon on disk as a data URL. A candidate that resolves outside the site root
/// (a symlink) is skipped.
pub fn find_favicon(root: &Path, doc_root: &str) -> Option<String> {
    let real_root = std::fs::canonicalize(root).ok()?;
    for file in icon_candidates(root, doc_root) {
        let Ok(real) = std::fs::canonicalize(&file) else { continue };
        if !real.starts_with(&real_root) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&real) else { continue };
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_BYTES {
            continue;
        }
        let Ok(buf) = std::fs::read(&real) else { continue };
        if let Some(mime) = sniff_image(&buf) {
            return Some(data_url(mime, &buf));
        }
    }
    None
}

fn valid_owner(owner: &str) -> bool {
    (1..=39).contains(&owner.len()) && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The GitHub owner of a remote URL (ssh, scp-like or https) on github.com, or None.
pub fn github_owner_from_url(url: &str) -> Option<String> {
    let u = url.trim();
    let (host, path) = if let Some(i) = u.find("://") {
        let scheme = u[..i].to_ascii_lowercase();
        if !matches!(scheme.as_str(), "ssh" | "https" | "http" | "git" | "git+ssh" | "ssh+git") {
            return None;
        }
        let after = &u[i + 3..];
        let slash = after.find('/')?;
        let authority = &after[..slash];
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let host = host_port.split(':').next().unwrap_or(host_port);
        (host, &after[slash + 1..])
    } else {
        // scp-like: [user@]host:path
        let colon = u.find(':')?;
        let left = &u[..colon];
        if left.contains('/') || left.chars().any(char::is_whitespace) {
            return None;
        }
        let host = left.rsplit('@').next().unwrap_or(left);
        (host, &u[colon + 1..])
    };
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let owner = path.trim_start_matches('/').split('/').next().unwrap_or("");
    valid_owner(owner).then(|| owner.to_string())
}

/// The `url` of `[remote "origin"]` in a git config text.
pub fn origin_url(config: &str) -> Option<String> {
    let mut in_origin = false;
    for raw in config.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            let inner = line.trim_start_matches('[').trim_end_matches(']').trim();
            let mut parts = inner.splitn(2, char::is_whitespace);
            in_origin = parts.next().is_some_and(|s| s.eq_ignore_ascii_case("remote")) && parts.next().map(str::trim) == Some("\"origin\"");
            continue;
        }
        if !in_origin {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim().eq_ignore_ascii_case("url") {
                let v = v.trim();
                let v = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v);
                return Some(v.to_string());
            }
        }
    }
    None
}

/// The git config of the repository at `root`: a .git folder, or a worktree's .git file
/// (gitdir → commondir → config).
pub fn git_config_path(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    let meta = std::fs::metadata(&dot_git).ok()?;
    if meta.is_dir() {
        return Some(dot_git.join("config"));
    }
    if !meta.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let gitdir = text.lines().find_map(|l| l.trim_start().strip_prefix("gitdir:")).map(str::trim)?;
    let gitdir = root.join(gitdir);
    if let Ok(common) = std::fs::read_to_string(gitdir.join("commondir")) {
        let common = common.trim();
        if !common.is_empty() {
            return Some(gitdir.join(common).join("config"));
        }
    }
    Some(gitdir.join("config"))
}

pub fn github_owner(root: &Path) -> Option<String> {
    let cfg = std::fs::read_to_string(git_config_path(root)?).ok()?;
    github_owner_from_url(&origin_url(&cfg)?)
}

fn fresh(file: &Path, ttl: Duration) -> bool {
    std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|age| age < ttl)
}

/// One lock per owner: many sites share an owner, and only the first caller fetches.
fn owner_lock(key: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let mut map = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    map.entry(key.to_string()).or_default().clone()
}

/// The owner's avatar as a data URL, from the cache or the avatar host; None when it can't be had.
pub fn github_avatar(owner: &str, deps: &AvatarDeps, fetch: Fetch) -> Option<String> {
    if !valid_owner(owner) {
        return None;
    }
    let key = owner.to_ascii_lowercase();
    let lock = owner_lock(&format!("{}|{key}", deps.cache_dir.display()));
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let png = deps.cache_dir.join(format!("{key}.png"));
    let miss = deps.cache_dir.join(format!("{key}.miss"));
    if fresh(&png, AVATAR_TTL) {
        if let Ok(buf) = std::fs::read(&png) {
            if let Some(mime) = sniff_image(&buf).filter(|m| *m != "image/svg+xml") {
                return Some(data_url(mime, &buf));
            }
        }
    }
    if fresh(&miss, AVATAR_MISS_TTL) {
        return None;
    }
    let url = format!("{}/{key}.png?size=96", deps.base);
    let got = fetch(&url, proxy_for(&url, deps.proxy.as_deref()).as_deref()).filter(|b| !b.is_empty() && b.len() as u64 <= MAX_ICON_BYTES).and_then(|b| sniff_image(&b).filter(|m| *m != "image/svg+xml").map(|m| (m, b)));
    // An unwritable cache only costs a refetch.
    let _ = std::fs::create_dir_all(&deps.cache_dir);
    match got {
        Some((mime, buf)) => {
            let _ = std::fs::write(&png, &buf);
            let _ = std::fs::remove_file(&miss);
            Some(data_url(mime, &buf))
        }
        None => {
            let _ = std::fs::write(&miss, b"");
            None
        }
    }
}

fn env_var(names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| std::env::var(n).ok().or_else(|| std::env::var(n.to_lowercase()).ok()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
}

fn no_proxy_matches(host: &str, no_proxy: &str) -> bool {
    let target = host.to_ascii_lowercase();
    no_proxy.split(',').any(|raw| {
        let entry = raw.trim().to_ascii_lowercase();
        let entry = match entry.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => h.to_string(),
            _ => entry,
        };
        if entry.is_empty() {
            return false;
        }
        if entry == "*" {
            return true;
        }
        let suffix = if entry.starts_with('.') { entry.clone() } else { format!(".{entry}") };
        target == entry || target.ends_with(&suffix)
    })
}

/// resolveProxyFor (src/shared/proxy.ts): the setting beats HTTP(S)_PROXY/ALL_PROXY; NO_PROXY
/// and loopback targets always go direct.
pub fn proxy_for(url: &str, configured: Option<&str>) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let https = scheme.eq_ignore_ascii_case("https");
    if !https && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if let Some(h) = host_port.strip_prefix('[') { h.split(']').next().unwrap_or(h) } else { host_port.split(':').next().unwrap_or(host_port) };
    let h = host.to_ascii_lowercase();
    if h == "localhost" || h == "127.0.0.1" || h == "::1" || h.ends_with(".localhost") {
        return None;
    }
    if let Some(np) = env_var(&["NO_PROXY"]) {
        if no_proxy_matches(&h, &np) {
            return None;
        }
    }
    if let Some(c) = configured.map(str::trim).filter(|c| !c.is_empty()) {
        return Some(c.to_string());
    }
    if https {
        env_var(&["HTTPS_PROXY", "ALL_PROXY"])
    } else {
        env_var(&["HTTP_PROXY", "ALL_PROXY"])
    }
}

/// A GET with a 5 s budget through the proxy; at most 512 KB of body is read.
fn http_get(url: &str, proxy: Option<&str>) -> Option<Vec<u8>> {
    // The extra CA bundle comes with the shared builder; the proxy was resolved by the caller.
    let trust = crate::base::http_client::Settings { proxy_url: None, ca_cert_path: crate::base::http_client::settings().ca_cert_path };
    let mut b = crate::base::http_client::builder_with(url, &trust).timeout(AVATAR_TIMEOUT).user_agent(&format!("EnvKit/{}", crate::base::broker_protocol::app_version()));
    // An invalid proxy URL is ignored, as Electron's configureProxy does: a direct connection.
    if let Some(p) = proxy.and_then(|p| ureq::Proxy::new(p).ok()) {
        b = b.proxy(p);
    }
    let res = b.build().get(url).call().ok()?;
    if res.status() != 200 {
        return None;
    }
    if res.header("content-length").and_then(|v| v.trim().parse::<u64>().ok()).is_some_and(|n| n > MAX_ICON_BYTES) {
        return None;
    }
    let mut buf = Vec::new();
    res.into_reader().take(MAX_ICON_BYTES + 1).read_to_end(&mut buf).ok()?;
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const PNG: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
    const ICO: &[u8] = &[0, 0, 1, 0, 1, 0, 16, 16];
    const SVG: &[u8] = b"<?xml version=\"1.0\"?>\n<!-- logo -->\n<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";

    fn write(root: &Path, rel: &str, data: &[u8]) -> PathBuf {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn sniffs_each_image_type_by_its_bytes() {
        assert_eq!(sniff_image(PNG), Some("image/png"));
        assert_eq!(sniff_image(ICO), Some("image/x-icon"));
        assert_eq!(sniff_image(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(sniff_image(b"GIF89a...."), Some("image/gif"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff_image(SVG), Some("image/svg+xml"));
        assert_eq!(sniff_image("\u{feff}  <svg>".as_bytes()), Some("image/svg+xml"));
        assert_eq!(sniff_image(b"<!DOCTYPE svg PUBLIC \"x\">\n<SVG\nwidth=\"1\">"), Some("image/svg+xml"));
        assert_eq!(sniff_image(b"<html><body>404</body></html>"), None);
        assert_eq!(sniff_image(b"<?php echo 1;"), None);
        assert_eq!(sniff_image(b"<svgfoo>"), None);
        assert_eq!(sniff_image(b""), None);
        // Non-ASCII text (a 404 page in Arabic, a captive portal) is no image and never a panic.
        assert_eq!(sniff_image("<h1>مرحبا بالعالم</h1>".as_bytes()), None);
        assert_eq!(sniff_image("مرحبا".as_bytes()), None);
        assert_eq!(sniff_image("<!-- é -->ééééééééé".as_bytes()), None);
    }

    #[test]
    fn candidates_keep_electrons_order() {
        let root = Path::new("/p");
        let c: Vec<String> = icon_candidates(root, "public").iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(&c[..4], &["favicon.svg", "favicon.ico", "favicon.png", "apple-touch-icon.png"]);
        assert_eq!(c[4], "public/favicon.svg");
        for want in ["src/app/favicon.ico", "app/icon.svg", "web/favicon.ico", "src/assets/favicon.png", "static/favicon.ico"] {
            assert!(c.iter().any(|x| x == want), "{want}");
        }
        let mut dedup = c.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(dedup.len(), c.len());
    }

    #[test]
    fn favicon_first_hit_wins_size_cap_and_bytes_checked() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "src/favicon.ico", PNG);
        write(root, "public/favicon.ico", ICO);
        assert_eq!(find_favicon(root, "public"), Some(data_url("image/x-icon", ICO)));
        write(root, "favicon.svg", SVG);
        assert!(find_favicon(root, "public").unwrap().starts_with("data:image/svg+xml;base64,"));
        std::fs::remove_file(root.join("favicon.svg")).unwrap();
        // Over 512 KB, then not an image: both skipped.
        let mut big = ICO.to_vec();
        big.resize(MAX_ICON_BYTES as usize + 1, 0);
        write(root, "public/favicon.svg", &big);
        write(root, "public/favicon.ico", b"<html>not found</html>");
        assert_eq!(find_favicon(root, "public"), Some(data_url("image/png", PNG)));
        assert_eq!(find_favicon(&root.join("gone"), ""), None);
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_a_link_out_of_the_root() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::write(outside.path().join("secret.png"), PNG).unwrap();
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.png"), root.join("public/favicon.png")).unwrap();
        assert_eq!(find_favicon(root, ""), None);
        write(root, "assets/logo.ico", ICO);
        std::os::unix::fs::symlink(root.join("assets/logo.ico"), root.join("favicon.ico")).unwrap();
        assert_eq!(find_favicon(root, ""), Some(data_url("image/x-icon", ICO)));
    }

    #[test]
    fn github_owner_from_remote_forms() {
        assert_eq!(github_owner_from_url("git@github.com:Env-Kit/envkit.git").as_deref(), Some("Env-Kit"));
        assert_eq!(github_owner_from_url("ssh://git@github.com/laravel/framework.git").as_deref(), Some("laravel"));
        assert_eq!(github_owner_from_url("ssh://git@github.com:22/laravel/framework").as_deref(), Some("laravel"));
        assert_eq!(github_owner_from_url("https://github.com/vercel/next.js").as_deref(), Some("vercel"));
        assert_eq!(github_owner_from_url("https://user:tok@GitHub.com/owner/repo.git").as_deref(), Some("owner"));
        assert_eq!(github_owner_from_url("https://gitlab.com/owner/repo.git"), None);
        assert_eq!(github_owner_from_url("https://github.com.evil.io/owner/repo"), None);
        assert_eq!(github_owner_from_url("git@github.com:../../etc/repo"), None);
        assert_eq!(github_owner_from_url("C:\\repos\\x"), None);
    }

    #[test]
    fn origin_url_reads_only_the_origin_remote() {
        let cfg = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = git@github.com:a/b.git\n[remote \"origin\"]\n\turl = https://github.com/me/app.git\n\tfetch = +refs/heads/*\n";
        assert_eq!(origin_url(cfg).as_deref(), Some("https://github.com/me/app.git"));
        assert_eq!(origin_url("[remote \"upstream\"]\nurl = x\n"), None);
    }

    #[test]
    fn worktree_git_file_leads_to_the_common_config() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(root, "main/.git/config", b"[remote \"origin\"]\n\turl = git@github.com:acme/shop.git\n");
        write(root, "main/.git/worktrees/feat/commondir", b"../..\n");
        write(root, "wt/.git", format!("gitdir: {}\n", root.join("main/.git/worktrees/feat").display()).as_bytes());
        assert_eq!(github_owner(&root.join("wt")).as_deref(), Some("acme"));
        assert_eq!(github_owner(&root.join("main")).as_deref(), Some("acme"));
        assert_eq!(github_owner(&root.join("none")), None);
    }

    fn deps(dir: &Path) -> AvatarDeps {
        AvatarDeps { cache_dir: dir.join("cache"), base: "https://github.com".into(), proxy: None }
    }

    fn age(file: &Path, by: Duration) {
        let t = SystemTime::now() - by;
        std::fs::File::options().write(true).open(file).unwrap().set_modified(t).unwrap();
    }

    #[test]
    fn avatar_cache_hit_and_expiry() {
        let d = tempfile::tempdir().unwrap();
        let deps = deps(d.path());
        let calls = Cell::new(0);
        let seen = std::cell::RefCell::new(String::new());
        let fetch = |url: &str, _: Option<&str>| {
            calls.set(calls.get() + 1);
            *seen.borrow_mut() = url.to_string();
            Some(PNG.to_vec())
        };
        assert_eq!(github_avatar("Acme", &deps, &fetch), Some(data_url("image/png", PNG)));
        assert_eq!(*seen.borrow(), "https://github.com/acme.png?size=96");
        assert!(deps.cache_dir.join("acme.png").is_file());
        assert!(github_avatar("acme", &deps, &fetch).is_some());
        assert_eq!(calls.get(), 1);
        age(&deps.cache_dir.join("acme.png"), AVATAR_TTL + Duration::from_secs(60));
        assert!(github_avatar("acme", &deps, &fetch).is_some());
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn avatar_miss_is_cached_for_a_day() {
        let d = tempfile::tempdir().unwrap();
        let deps = deps(d.path());
        let calls = Cell::new(0);
        let ok = Cell::new(false);
        let fetch = |_: &str, _: Option<&str>| {
            calls.set(calls.get() + 1);
            ok.get().then(|| PNG.to_vec())
        };
        assert_eq!(github_avatar("acme", &deps, &fetch), None);
        assert!(deps.cache_dir.join("acme.miss").is_file());
        assert_eq!(github_avatar("acme", &deps, &fetch), None);
        assert_eq!(calls.get(), 1);
        age(&deps.cache_dir.join("acme.miss"), AVATAR_MISS_TTL + Duration::from_secs(60));
        ok.set(true);
        assert!(github_avatar("acme", &deps, &fetch).is_some());
        assert!(!deps.cache_dir.join("acme.miss").exists());
    }

    #[test]
    fn avatar_non_image_svg_oversize_and_bad_owner_are_misses() {
        let mut big = PNG.to_vec();
        big.resize(MAX_ICON_BYTES as usize + 1, 0);
        for body in [b"<html></html>".to_vec(), b"<svg></svg>".to_vec(), "<p>مرحبا يا صديقي</p>".as_bytes().to_vec(), big] {
            let d = tempfile::tempdir().unwrap();
            let b = body.clone();
            assert_eq!(github_avatar("acme", &deps(d.path()), &move |_: &str, _: Option<&str>| Some(b.clone())), None);
        }
        let d = tempfile::tempdir().unwrap();
        let called = Cell::new(false);
        assert_eq!(
            github_avatar("../etc", &deps(d.path()), &|_: &str, _: Option<&str>| {
                called.set(true);
                None
            }),
            None
        );
        assert!(!called.get());
    }

    #[test]
    fn site_icon_order() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        std::fs::create_dir_all(&root).unwrap();
        let deps = deps(d.path());
        let fetch = |_: &str, _: Option<&str>| Some(PNG.to_vec());
        assert_eq!(site_icon(&root, "", &deps, &fetch), None);
        write(&root, ".git/config", b"[remote \"origin\"]\n\turl = git@github.com:acme/site.git\n");
        assert_eq!(site_icon(&root, "", &deps, &fetch).map(|x| x.1), Some("github"));
        write(&root, "public/favicon.ico", ICO);
        assert_eq!(site_icon(&root, "public", &deps, &fetch), Some((data_url("image/x-icon", ICO), "favicon")));
    }

    #[test]
    fn proxy_resolution_matches_electron() {
        // Loopback never proxied, the setting wins, an http(s) URL only.
        assert_eq!(proxy_for("http://127.0.0.1:9/x.png", Some("http://p:3128")), None);
        assert_eq!(proxy_for("https://github.com/a.png", Some("http://p:3128")).as_deref(), Some("http://p:3128"));
        assert_eq!(proxy_for("ftp://github.com/a.png", Some("http://p:3128")), None);
        assert!(no_proxy_matches("api.github.com", "localhost, .github.com"));
        assert!(no_proxy_matches("github.com", "github.com:443"));
        assert!(no_proxy_matches("x.y", "*"));
        assert!(!no_proxy_matches("notgithub.com", "github.com"));
    }
}
