//! "Download the latest version": the way out when the engine (envkitd) is not connected.
//!
//! The update check and download run in envkitd (updates.rs), so a machine whose engine can't
//! start (Windows Smart App Control can block envkitd.exe) could
//! never update in-app. The window calls [`find`] itself, with no daemon: it reads the releases
//! list (GitHub's REST API), then `releases.atom` when the list can't be read, and names the
//! installer of the newest release of THIS app for this platform. The last fallback is the
//! releases page ([`RELEASES_PAGE`]).
//!
//! `/releases/latest` is never used: it served classic (0.33) while Rust releases were not
//! `make_latest`, and a classic installer is the wrong way out. A Rust release is one at 0.34 or
//! later that carries `latest-rust.json` (as the updater's own pick, updates.rs).

use std::cmp::Ordering;

use serde_json::{json, Value};

use crate::app::updates::{atom_candidates, atom_url, compare, manifest_name, releases_list_url, FIRST_RUST_VERSION, RELEASES_REPO};

/// Every release, newest first: the fallback when nothing better can be found.
pub const RELEASES_PAGE: &str = "https://github.com/Env-Kit/envkit-releases/releases";

/// Where to send the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub url: String,
    /// The release's version, when one was found.
    pub version: Option<String>,
    /// `url` is the installer itself (else a release page).
    pub direct: bool,
}

impl Found {
    pub fn to_json(&self) -> Value {
        json!({ "url": self.url, "version": self.version, "direct": self.direct })
    }

    fn page() -> Self {
        Found { url: RELEASES_PAGE.to_string(), version: None, direct: false }
    }
}

/// The platform an installer is picked for: `std::env::consts::OS` / `ARCH`, and whether this is
/// a Linux package (.deb) install, which gets the .deb instead of the AppImage.
#[derive(Clone, Copy, Debug)]
pub struct Platform<'a> {
    pub os: &'a str,
    pub arch: &'a str,
    pub deb: bool,
}

impl Platform<'static> {
    pub fn current() -> Self {
        Platform { os: std::env::consts::OS, arch: std::env::consts::ARCH, deb: crate::app::updates::package_install() }
    }
}

/// The installer among a release's asset names for `p`, by the release naming
/// (`EnvKit-Setup-<v>.exe`, `EnvKit-<v>-arm64.dmg`, `EnvKit-<v>-x86_64.AppImage`,
/// `envkit_<v>_amd64.deb`). The `-from-classic` exe is for classic's updater, so it is never
/// picked. None when the release has nothing for this platform.
pub fn installer_asset<'n>(names: &[&'n str], version: &str, p: Platform) -> Option<&'n str> {
    let find = |ok: &dyn Fn(&str) -> bool| names.iter().copied().find(|n| ok(n));
    match p.os {
        "windows" => {
            let exact = format!("EnvKit-Setup-{version}.exe");
            find(&|n| n == exact).or_else(|| find(&|n| n.starts_with("EnvKit-Setup-") && n.ends_with(".exe") && !n.contains("from-classic") && !n.contains("certum")))
        }
        "macos" => {
            let arch = match p.arch {
                "aarch64" => "arm64",
                "x86_64" => "x64",
                a => a,
            };
            let suffix = format!("-{arch}.dmg");
            find(&|n| n.ends_with(&suffix))
        }
        "linux" => {
            let deb_arch = match p.arch {
                "x86_64" => "amd64",
                "aarch64" => "arm64",
                a => a,
            };
            let deb_suffix = format!("_{deb_arch}.deb");
            let appimage_suffix = format!("-{}.AppImage", p.arch);
            let deb = || find(&|n| n.ends_with(&deb_suffix));
            let appimage = || find(&|n| n.ends_with(&appimage_suffix));
            if p.deb {
                deb().or_else(appimage)
            } else {
                appimage().or_else(deb)
            }
        }
        _ => None,
    }
}

fn is_rust_version(v: &str) -> bool {
    v.split('.').count() >= 3 && v.starts_with(|c: char| c.is_ascii_digit()) && compare(v, FIRST_RUST_VERSION) != Ordering::Less
}

/// The pick from a releases list (GitHub's REST shape): the newest non-draft Rust release that
/// carries `latest-rust.json` and an installer for `p`; else the newest Rust release's page.
/// None when the list names no Rust release.
pub fn from_list(list: &Value, p: Platform) -> Option<Found> {
    let manifest = manifest_name();
    let mut rust: Vec<(&Value, String)> = list
        .as_array()?
        .iter()
        .filter(|r| r["draft"] != json!(true))
        .filter_map(|r| {
            let version = r["tag_name"].as_str()?.trim_start_matches('v').to_string();
            let assets = r["assets"].as_array()?;
            let has_manifest = assets.iter().any(|a| a["name"].as_str() == Some(manifest.as_str()));
            (has_manifest && is_rust_version(&version)).then_some((r, version))
        })
        .collect();
    rust.sort_by(|a, b| compare(&b.1, &a.1));
    for (r, version) in &rust {
        let assets: Vec<&Value> = r["assets"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
        let names: Vec<&str> = assets.iter().filter_map(|a| a["name"].as_str()).collect();
        if let Some(name) = installer_asset(&names, version, p) {
            let url = assets.iter().find(|a| a["name"].as_str() == Some(name)).and_then(|a| a["browser_download_url"].as_str()).filter(|u| u.starts_with("https://") || u.starts_with("http://"));
            if let Some(url) = url {
                return Some(Found { url: url.to_string(), version: Some(version.clone()), direct: true });
            }
        }
    }
    let (r, version) = rust.first()?;
    let tag = r["tag_name"].as_str().unwrap_or_default();
    let url = r["html_url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string).unwrap_or_else(|| tag_page(tag));
    Some(Found { url, version: Some(version.clone()), direct: false })
}

/// The pick from `releases.atom`: it says nothing about assets, so the newest Rust tag's page.
pub fn from_atom(xml: &str) -> Option<Found> {
    let newest = atom_candidates(xml, None).into_iter().next()?;
    let tag = crate::app::updates::atom_tags(xml).into_iter().find(|t| t.trim_start_matches('v') == newest.version).unwrap_or_else(|| format!("v{}", newest.version));
    Some(Found { url: tag_page(&tag), version: Some(newest.version), direct: false })
}

fn tag_page(tag: &str) -> String {
    format!("https://github.com/{RELEASES_REPO}/releases/tag/{tag}")
}

/// The list, then the Atom feed, then the releases page. `json` / `text` fetch a URL (a seam).
pub fn find_with(feed: Option<&str>, p: Platform, json: &dyn Fn(&str) -> Option<Value>, text: &dyn Fn(&str) -> Option<String>) -> Found {
    if let Some(found) = json(&releases_list_url(feed)).and_then(|list| from_list(&list, p)) {
        return found;
    }
    if let Some(found) = text(&atom_url(feed)).and_then(|xml| from_atom(&xml)) {
        return found;
    }
    Found::page()
}

fn get(url: &str, accept: &str) -> Option<String> {
    let agent = crate::base::http_client::builder(url)
        .timeout_connect(std::time::Duration::from_secs(8))
        .timeout_read(std::time::Duration::from_secs(15))
        .user_agent(&format!("EnvKit/{}", crate::base::broker_protocol::app_version()))
        .build();
    match agent.get(url).set("Accept", accept).call() {
        Ok(r) => r.into_string().ok(),
        Err(e) => {
            tracing::warn!("latest download: {url} could not be read: {e}");
            None
        }
    }
}

/// Blocking: at most a few seconds per request, and the releases page when offline.
/// `ENVKIT_UPDATE_FEED` points it at a test feed, as the updater.
pub fn find() -> Found {
    let feed = crate::app::updates::feed();
    find_with(
        feed.as_deref(),
        Platform::current(),
        &|url| get(url, "application/vnd.github+json").and_then(|t| serde_json::from_str(&t).ok()),
        &|url| get(url, "application/atom+xml, application/xml, */*"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Platform = Platform { os: "windows", arch: "x86_64", deb: false };
    const MAC: Platform = Platform { os: "macos", arch: "aarch64", deb: false };
    const MAC_INTEL: Platform = Platform { os: "macos", arch: "x86_64", deb: false };
    const LINUX: Platform = Platform { os: "linux", arch: "x86_64", deb: false };
    const LINUX_DEB: Platform = Platform { os: "linux", arch: "x86_64", deb: true };

    fn release(tag: &str, names: &[&str]) -> Value {
        json!({
            "tag_name": tag,
            "draft": false,
            "prerelease": false,
            "html_url": format!("https://github.com/Env-Kit/envkit-releases/releases/tag/{tag}"),
            "assets": names.iter().map(|n| json!({ "name": n, "browser_download_url": format!("https://github.com/Env-Kit/envkit-releases/releases/download/{tag}/{n}") })).collect::<Vec<_>>(),
        })
    }

    // The asset names of the published 1.0.0.
    const V100: [&str; 14] = [
        "envkit-1.0.0-1.x86_64.rpm",
        "EnvKit-1.0.0-arm64.app.tar.gz",
        "EnvKit-1.0.0-arm64.app.tar.gz.sig",
        "EnvKit-1.0.0-arm64.dmg",
        "EnvKit-1.0.0-arm64.zip",
        "EnvKit-1.0.0-x86_64.AppImage",
        "EnvKit-1.0.0-x86_64.AppImage.sig",
        "EnvKit-Setup-1.0.0-from-classic.exe",
        "EnvKit-Setup-1.0.0.exe",
        "EnvKit-Setup-1.0.0.exe.sig",
        "envkit_1.0.0_amd64.deb",
        "latest-rust.json",
        "next-mac.yml",
        "next.yml",
    ];

    #[test]
    fn picks_this_platforms_installer() {
        assert_eq!(installer_asset(&V100, "1.0.0", WIN), Some("EnvKit-Setup-1.0.0.exe"));
        assert_eq!(installer_asset(&V100, "1.0.0", MAC), Some("EnvKit-1.0.0-arm64.dmg"));
        assert_eq!(installer_asset(&V100, "1.0.0", LINUX), Some("EnvKit-1.0.0-x86_64.AppImage"));
        assert_eq!(installer_asset(&V100, "1.0.0", LINUX_DEB), Some("envkit_1.0.0_amd64.deb"));
        // No Intel Mac build: no direct link (the release page instead).
        assert_eq!(installer_asset(&V100, "1.0.0", MAC_INTEL), None);
        // The from-classic exe alone is never the pick.
        assert_eq!(installer_asset(&["EnvKit-Setup-1.0.0-from-classic.exe", "latest-rust.json"], "1.0.0", WIN), None);
        // An exe named differently from the version still counts.
        assert_eq!(installer_asset(&["EnvKit-Setup-1.0.0-from-classic.exe", "EnvKit-Setup-1.0.exe"], "1.0.0", WIN), Some("EnvKit-Setup-1.0.exe"));
        // A deb install with no deb on the release falls back to the AppImage.
        assert_eq!(installer_asset(&["EnvKit-1.0.0-x86_64.AppImage"], "1.0.0", LINUX_DEB), Some("EnvKit-1.0.0-x86_64.AppImage"));
    }

    #[test]
    fn the_newest_rust_release_wins_over_classic_and_drafts() {
        let mut draft = release("v1.1.0", &V100);
        draft["draft"] = json!(true);
        let list = json!([
            draft,
            // Classic: newer-looking position, older version, no latest-rust.json.
            release("v0.33.0-beta.75", &["EnvKit-Setup-0.33.0-beta.75.exe", "latest.yml", "latest-mac.yml"]),
            release("v0.34.0-beta.16", &["EnvKit-Setup-0.34.0-beta.16.exe", "latest-rust.json"]),
            release("v1.0.0", &V100),
        ]);
        let f = from_list(&list, WIN).unwrap();
        assert_eq!(f, Found { url: "https://github.com/Env-Kit/envkit-releases/releases/download/v1.0.0/EnvKit-Setup-1.0.0.exe".into(), version: Some("1.0.0".into()), direct: true });
        let f = from_list(&list, MAC).unwrap();
        assert!(f.direct && f.url.ends_with("/v1.0.0/EnvKit-1.0.0-arm64.dmg"), "{f:?}");
    }

    #[test]
    fn a_release_without_this_platform_is_passed_over() {
        // A partial release (Windows only published first): a Mac gets the one before it.
        let list = json!([release("v1.0.1", &["EnvKit-Setup-1.0.1.exe", "latest-rust.json"]), release("v1.0.0", &V100)]);
        assert!(from_list(&list, MAC).unwrap().url.ends_with("/v1.0.0/EnvKit-1.0.0-arm64.dmg"));
        assert!(from_list(&list, WIN).unwrap().url.ends_with("/v1.0.1/EnvKit-Setup-1.0.1.exe"));
        // Nothing for this platform anywhere: the newest Rust release's page.
        assert_eq!(
            from_list(&list, MAC_INTEL).unwrap(),
            Found { url: "https://github.com/Env-Kit/envkit-releases/releases/tag/v1.0.1".into(), version: Some("1.0.1".into()), direct: false }
        );
    }

    #[test]
    fn a_list_of_classic_releases_only_names_nothing() {
        let list = json!([release("v0.33.0-beta.75", &["EnvKit-Setup-0.33.0-beta.75.exe", "latest.yml"])]);
        assert_eq!(from_list(&list, WIN), None);
        assert_eq!(from_list(&json!({ "message": "API rate limit exceeded" }), WIN), None);
    }

    const ATOM: &str = r#"<feed>
<entry><link rel="alternate" type="text/html" href="https://github.com/Env-Kit/envkit-releases/releases/tag/v0.33.0-beta.75"/></entry>
<entry><link rel="alternate" type="text/html" href="https://github.com/Env-Kit/envkit-releases/releases/tag/v1.0.0"/></entry>
<entry><link rel="alternate" type="text/html" href="https://github.com/Env-Kit/envkit-releases/releases/tag/v0.34.0-beta.16"/></entry>
</feed>"#;

    #[test]
    fn the_atom_feed_names_the_newest_rust_release_page() {
        assert_eq!(from_atom(ATOM), Some(Found { url: "https://github.com/Env-Kit/envkit-releases/releases/tag/v1.0.0".into(), version: Some("1.0.0".into()), direct: false }));
        assert_eq!(from_atom(r#"<a href="https://github.com/Env-Kit/envkit-releases/releases/tag/v0.33.0-beta.75"/>"#), None);
    }

    #[test]
    fn list_then_atom_then_the_releases_page_never_releases_latest() {
        let list = json!([release("v1.0.0", &V100)]);
        let asked = std::cell::RefCell::new(vec![]);
        let none_json = |u: &str| {
            asked.borrow_mut().push(u.to_string());
            None
        };
        let none_text = |u: &str| {
            asked.borrow_mut().push(u.to_string());
            None
        };
        // Offline: the releases page.
        let f = find_with(None, WIN, &none_json, &none_text);
        assert_eq!(f, Found { url: RELEASES_PAGE.into(), version: None, direct: false });
        assert_eq!(*asked.borrow(), vec![releases_list_url(None), atom_url(None)]);
        assert!(asked.borrow().iter().all(|u| !u.contains("/releases/latest")));
        // The list answers: a direct link, the Atom feed is not read.
        let f = find_with(None, WIN, &|_| Some(list.clone()), &|_| panic!("atom read"));
        assert!(f.direct);
        // Rate-limited list: the Atom feed's newest Rust tag.
        let f = find_with(None, WIN, &|_| None, &|_| Some(ATOM.to_string()));
        assert_eq!(f.url, "https://github.com/Env-Kit/envkit-releases/releases/tag/v1.0.0");
        assert!(!RELEASES_PAGE.contains("latest"));
    }

    // The real GitHub feed (network): `cargo test -p envkit-core manual_download -- --ignored`.
    #[test]
    #[ignore]
    fn live_github_names_a_rust_installer() {
        let f = find();
        println!("live: {f:?}");
        let v = f.version.clone().unwrap_or_default();
        assert!(compare(&v, FIRST_RUST_VERSION) != Ordering::Less, "{f:?}");
        assert!(!f.url.contains("/releases/latest"), "{f:?}");
    }
}
