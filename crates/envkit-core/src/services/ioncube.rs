//! The encoded-PHP loaders (Electron's src/engine/ioncube.ts and sourceguardian.ts). Neither
//! is a PECL package: each vendor ships one archive with a loader per PHP minor and thread
//! safety. The archive comes from the `services` mirror (vendor URL as the fallback), checked
//! against the sha256 in `pecl.toml`; the matching loader is copied into the PHP's ext folder
//! and loaded by absolute path from that version's php.ini, outside EnvKit's managed
//! extension block (its file names don't match `php_*.dll` / `*.so`, so the block never lists
//! them and never drops their lines).
//!
//! - ionCube Loader: Windows only, a `zend_extension`. PHP refuses to start when it comes after
//!   another zend_extension (OPcache, Xdebug), so its line is kept above every other active one
//!   and above the managed block, which holds `zend_extension = opcache`.
//! - SourceGuardian Loader: Windows x64 and macOS arm64. It exports both entry points, so it
//!   loads with `extension=` and registers its Zend half itself: no ordering to manage.
//!
//! Turning either on is checked with `php -m` (the Electron app doesn't): a loader PHP can't
//! load is put back off, and a file this install copied is removed again.

use std::path::Path;

use serde_json::{json, Value};

use crate::services::installer::Fetch;
use crate::services::pecl::{detect_build, is_legacy_static_build, is_symlinked, PhpBuild};

/// A loader's state for the PECL list and the toggles.
#[derive(Debug, Clone, PartialEq)]
pub struct LoaderStatus {
    pub present: bool,
    pub enabled: bool,
    /// The loader file name for this build.
    pub file: String,
    /// Why no loader exists for this PHP / OS (SourceGuardian only).
    pub unavailable: Option<Value>,
}

// ── ini lines ────────────────────────────────────────────────────────────────────────────

fn split(text: &str) -> (Vec<String>, &'static str) {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    (text.split('\n').map(|l| l.trim_end_matches('\r').to_string()).collect(), nl)
}

/// `key = value` of a line, active or commented (`;`), horizontal whitespace only.
/// Returns (active, value without quotes, lowercase).
fn directive(line: &str, key: &str) -> Option<(bool, String)> {
    let t = line.trim_start_matches([' ', '\t']);
    let (active, rest) = match t.strip_prefix(';') {
        Some(r) => (false, r.trim_start_matches([' ', '\t'])),
        None => (true, t),
    };
    let (k, v) = rest.split_once('=')?;
    if !k.trim_matches([' ', '\t']).eq_ignore_ascii_case(key) {
        return None;
    }
    let v = v.trim_matches([' ', '\t']);
    let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\''))).unwrap_or(v);
    Some((active, v.replace('\\', "/").to_lowercase()))
}

/// Whether `line` loads `file` through `key` (bare name or a path ending in it).
fn line_for(line: &str, key: &str, file: &str) -> Option<bool> {
    let (active, value) = directive(line, key)?;
    let want = file.to_lowercase();
    (value == want || value.ends_with(&format!("/{want}"))).then_some(active)
}

fn quoted_path(ext_dir: &Path, file: &str) -> String {
    let dir = ext_dir.to_string_lossy().replace('\\', "/");
    format!("\"{}/{file}\"", dir.trim_end_matches('/'))
}

/// Keeps exactly ONE active `key` line for `file` (the first match, rewritten in place; later
/// ones dropped), or appends one under `marker`.
fn enable_line(text: &str, key: &str, file: &str, ext_dir: &Path, marker: &str) -> String {
    let (lines, nl) = split(text);
    let line = format!("{key}={}", quoted_path(ext_dir, file));
    let mut found = false;
    let mut out: Vec<String> = vec![];
    for l in lines {
        if line_for(&l, key, file).is_some() {
            if !found {
                found = true;
                out.push(line.clone());
            }
            continue;
        }
        out.push(l);
    }
    if !found {
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        out.extend([String::new(), marker.to_string(), line, String::new()]);
    }
    out.join(nl)
}

/// Comments out every active `key` line for `file`.
fn disable_line(text: &str, key: &str, file: &str) -> String {
    let (lines, nl) = split(text);
    lines.into_iter().map(|l| if line_for(&l, key, file) == Some(true) { format!(";{}", l.trim_start_matches([' ', '\t'])) } else { l }).collect::<Vec<_>>().join(nl)
}

fn enabled_in(text: &str, key: &str, file: &str) -> bool {
    text.lines().any(|l| line_for(l.trim_end_matches('\r'), key, file) == Some(true))
}

/// `php -c <ini> -m` lists `module` with no load warning, or the reason it doesn't.
fn verify_loads(php: &Path, ini: &Path, module: &str, name: &str) -> Result<(), String> {
    let arg = ini.to_string_lossy().into_owned();
    let (mods, out) = crate::services::php_ini::php_modules(php, &["-c", &arg])?;
    let lower = out.to_lowercase();
    if mods.iter().any(|m| m.contains(module)) && !lower.contains("unable to load") && !lower.contains("failed loading") {
        return Ok(());
    }
    let why = out.lines().map(str::trim).find(|l| { let l = l.to_lowercase(); l.contains("warning") || l.contains("failed") || l.contains("error") }).unwrap_or("PHP did not list it after loading");
    Err(format!("Couldn’t enable “{name}”, so it’s been left disabled: {why}"))
}

fn read_ini(ini: &Path) -> Result<String, String> {
    crate::base::atomic::read_to_edit_or_new(ini).map_err(|e| format!("{}: {e}", ini.display()))?.ok_or_else(|| "php.ini not found".to_string())
}

fn write_ini(ini: &Path, text: &str) -> Result<(), String> {
    crate::base::atomic::write_edited(ini, text).map_err(|e| format!("{}: {e}", ini.display()))
}

/// Writes `next`, checks the loader loads, and on failure puts php.ini back (and removes
/// `copied` when this install put it there).
fn enable_checked(ini: &Path, before: &str, next: &str, php: &Path, module: &str, name: &str, copied: Option<&Path>) -> Result<(), String> {
    if next != before {
        write_ini(ini, next)?;
    }
    verify_loads(php, ini, module, name).inspect_err(|_| {
        let _ = write_ini(ini, before);
        if let Some(f) = copied {
            let _ = std::fs::remove_file(f);
        }
    })
}

/// Downloads the loader archive of `kind` (sha256-checked, mirror first) and unpacks it into a
/// temp folder in `root`; returns the folder, removed when dropped.
fn fetch_archive(fetch: &dyn Fetch, kind: &str, name: Option<&str>, root: &Path) -> Result<TempDir, String> {
    let l = crate::services::pecl::loader(kind, name).ok_or_else(|| format!("No {kind} loader archive is listed for {} {}", std::env::consts::OS, std::env::consts::ARCH))?;
    let art = l.artifact();
    let tmp = TempDir(root.join(format!(".envkit-{kind}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&tmp.0);
    std::fs::create_dir_all(&tmp.0).map_err(|e| format!("{}: {e}", tmp.0.display()))?;
    let zip = tmp.0.join(&l.name);
    crate::services::installer::download_verified(&art, fetch, &zip)?;
    if !crate::services::pecl::is_zip_file(&zip) {
        return Err(format!("The {kind} download ({}) is not a zip file", l.name));
    }
    let into = tmp.0.join("unpacked");
    std::fs::create_dir_all(&into).map_err(|e| e.to_string())?;
    crate::services::installer::extract(&art, &zip, &into)?;
    Ok(tmp)
}

struct TempDir(std::path::PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every file under `dir`, recursively.
fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(files_under(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Copies `src` to `ext/<file>`; returns the target when it wasn't there before.
fn copy_in(src: &Path, ext: &Path, file: &str) -> Result<Option<std::path::PathBuf>, String> {
    std::fs::create_dir_all(ext).map_err(|e| format!("{}: {e}", ext.display()))?;
    let target = ext.join(file);
    let fresh = !target.exists();
    // The same file again (a reinstall): nothing to copy. On Windows the loaded DLL of a running
    // PHP can't be overwritten, so an identical one must not be touched.
    if !fresh && std::fs::metadata(src).ok().map(|m| m.len()) == std::fs::metadata(&target).ok().map(|m| m.len()) && std::fs::read(src).ok() == std::fs::read(&target).ok() {
        return Ok(None);
    }
    std::fs::copy(src, &target).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(fresh.then_some(target))
}

// ── ionCube ──────────────────────────────────────────────────────────────────────────────

/// The Electron app's message for ionCube anywhere but Windows.
pub const IONCUBE_WINDOWS_ONLY: &str = "ionCube Loader is Windows-only (a zend_extension .dll). On macOS, PHP is a static build with extensions compiled in — ionCube can't be added this way.";

/// The Visual C++ toolset php.net builds a PHP minor with (and ionCube matches).
pub fn ioncube_toolset(major_minor: &str) -> &'static str {
    let mut it = major_minor.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor) = (it.next().unwrap_or(0), it.next().unwrap_or(0));
    if major < 8 {
        "vc15"
    } else if major == 8 && minor <= 3 {
        "vc16"
    } else {
        "vc17"
    }
}

/// `ioncube_loaders_win_nonts_vc17_x86-64.zip` (NTS) / `ioncube_loaders_win_vc17_x86-64.zip` (TS).
pub fn ioncube_archive_name(major_minor: &str, thread_safe: bool) -> String {
    format!("ioncube_loaders_win_{}{}_x86-64.zip", if thread_safe { "" } else { "nonts_" }, ioncube_toolset(major_minor))
}

/// The loader in ext\: `ioncube_loader_win_8.3.dll` (NTS) / `ioncube_loader_win_8.3_ts.dll`.
pub fn ioncube_dll_name(major_minor: &str, thread_safe: bool) -> String {
    format!("ioncube_loader_win_{major_minor}{}.dll", if thread_safe { "_ts" } else { "" })
}

/// The name inside the archive: the TS zip has no `_ts` suffix.
fn ioncube_archive_dll(major_minor: &str) -> String {
    format!("ioncube_loader_win_{major_minor}.dll")
}

/// The PHP minors an unpacked ionCube archive has loaders for.
fn ioncube_minors(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = files_under(dir).iter().filter_map(|p| {
        let n = file_name(p).to_lowercase();
        n.strip_prefix("ioncube_loader_win_").and_then(|r| r.strip_suffix(".dll")).filter(|m| m.split('.').count() == 2 && m.split('.').all(|x| x.chars().all(|c| c.is_ascii_digit()) && !x.is_empty())).map(str::to_string)
    }).collect();
    v.sort_by_key(|m| m.split('.').map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>());
    v.dedup();
    v
}

pub fn ioncube_enabled_in(text: &str, dll: &str) -> bool {
    enabled_in(text, "zend_extension", dll)
}

/// ionCube's line above every other active zend_extension line and above the managed block
/// (which holds `zend_extension = opcache`), with its marker comment.
pub fn place_ioncube_first(text: &str, dll: &str) -> String {
    let (mut lines, nl) = split(text);
    let is_zend = |l: &str| directive(l, "zend_extension").is_some_and(|(a, _)| a);
    let Some(ion) = lines.iter().position(|l| line_for(l, "zend_extension", dll) == Some(true)) else { return text.to_string() };
    let begin = lines.iter().position(|l| l.trim() == crate::services::php_ini::EXT_BEGIN);
    let first_zend = lines.iter().enumerate().position(|(i, l)| i != ion && is_zend(l));
    let Some(target) = [begin, first_zend].into_iter().flatten().min() else { return text.to_string() };
    if target >= ion {
        return text.to_string();
    }
    let with_marker = ion > 0 && lines[ion - 1].trim() == IONCUBE_MARKER;
    let start = if with_marker { ion - 1 } else { ion };
    let moved: Vec<String> = lines.drain(start..=ion).collect();
    for (k, l) in moved.into_iter().enumerate() {
        lines.insert(target + k, l);
    }
    lines.join(nl)
}

const IONCUBE_MARKER: &str = "; ionCube Loader (EnvKit)";

pub fn enable_ioncube_in(text: &str, dll: &str, ext_dir: &Path) -> String {
    place_ioncube_first(&enable_line(text, "zend_extension", dll, ext_dir, IONCUBE_MARKER), dll)
}

pub fn disable_ioncube_in(text: &str, dll: &str) -> String {
    disable_line(text, "zend_extension", dll)
}

/// The PHP minors the ionCube archives in pecl.toml hold a loader for (vc15: 7.2–7.4, vc16:
/// 8.1–8.3, vc17: 8.4–8.5; checked on the sha256-pinned archives 2026-12-01). ionCube has no
/// loader for PHP 8.0 or 8.6 (no vs18 archive). Update it with the archives.
pub const IONCUBE_MINORS: &[&str] = &["7.2", "7.3", "7.4", "8.1", "8.2", "8.3", "8.4", "8.5"];

pub fn ioncube_status(root: &Path, ini_text: &str, build: Option<&PhpBuild>) -> LoaderStatus {
    let file = build.map(|b| ioncube_dll_name(&b.major_minor, b.thread_safe)).unwrap_or_else(|| "ioncube_loader_win.dll".into());
    let present = root.join("ext").join(&file).is_file();
    // A minor with no loader says so before Install instead of downloading an archive to fail.
    let unavailable = build.filter(|b| !present && !IONCUBE_MINORS.contains(&b.major_minor.as_str())).map(|b| json!({ "reason": "version", "version": b.major_minor, "supported": "7.2–7.4, 8.1–8.5" }));
    LoaderStatus { present, enabled: ioncube_enabled_in(ini_text, &file), file, unavailable }
}

/// Downloads ionCube and turns on the loader for this build (Electron's installIoncube).
/// `php` is the version's CLI, `ini` its php.ini. Returns the DLL name.
pub fn install_ioncube(fetch: &dyn Fetch, root: &Path, php: &Path, ini: &Path) -> Result<String, String> {
    if !cfg!(windows) {
        return Err(IONCUBE_WINDOWS_ONLY.into());
    }
    let build = detect_build(php, None)?;
    if !IONCUBE_MINORS.contains(&build.major_minor.as_str()) {
        return Err(format!(
            "ionCube hasn't released a loader for PHP {} yet (it has loaders for PHP 7.2–7.4 and 8.1–8.5). Switch this site (or your default PHP) to one of those to use ionCube.",
            build.major_minor
        ));
    }
    let dll = ioncube_dll_name(&build.major_minor, build.thread_safe);
    let archive = ioncube_archive_name(&build.major_minor, build.thread_safe);
    let tmp = fetch_archive(fetch, "ioncube", Some(&archive), root).map_err(|e| {
        format!("The ionCube download ({archive}) failed from both GitHub and ioncube.com ({e}). Try again later or install the DLL by hand from ioncube.com.")
    })?;
    let want = ioncube_archive_dll(&build.major_minor).to_lowercase();
    let Some(src) = files_under(&tmp.0.join("unpacked")).into_iter().find(|p| file_name(p).to_lowercase() == want) else {
        let minors = ioncube_minors(&tmp.0);
        let hint = if minors.is_empty() { String::new() } else { format!(" Its {archive} package covers PHP {}; switch this site (or your default PHP) to one of those to use ionCube.", minors.join(", ")) };
        return Err(format!("ionCube hasn't released a loader for PHP {} ({}, x64) yet.{hint}", build.major_minor, if build.thread_safe { "TS" } else { "NTS" }));
    };
    let ext = root.join("ext");
    let copied = copy_in(&src, &ext, &dll)?;
    let before = read_ini(ini)?;
    enable_checked(ini, &before, &enable_ioncube_in(&before, &dll, &ext), php, "ioncube", "ioncube", copied.as_deref())?;
    Ok(dll)
}

/// Turns the ionCube line on or off (no download).
pub fn set_ioncube_enabled(root: &Path, php: &Path, ini: &Path, enabled: bool) -> Result<(), String> {
    let build = detect_build(php, None).ok();
    let before = read_ini(ini)?;
    let status = ioncube_status(root, &before, build.as_ref());
    if enabled && !status.present {
        return Err("ionCube loader is not installed yet.".into());
    }
    if enabled {
        enable_checked(ini, &before, &enable_ioncube_in(&before, &status.file, &root.join("ext")), php, "ioncube", "ioncube", None)
    } else {
        let next = disable_ioncube_in(&before, &status.file);
        if next != before {
            write_ini(ini, &next)?;
        }
        Ok(())
    }
}

// ── SourceGuardian ───────────────────────────────────────────────────────────────────────

/// PHP minors SourceGuardian 17.0.0 ships loaders for on Windows x64 and macOS arm64.
pub const SG_MINORS: &[&str] = &["7.4", "8.0", "8.1", "8.2", "8.3", "8.4", "8.5"];

/// The loader platform of this machine: `win` (Windows x64), `dar` (macOS arm64), else None.
pub fn sg_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("win"),
        ("macos", "aarch64") => Some("dar"),
        _ => None,
    }
}

/// The archive name of a loader platform (the mirror's asset name).
pub fn sg_archive_name(platform: &str) -> String {
    format!("sourceguardian-loaders-17.0.0-{}.zip", if platform == "win" { "windows-x86_64" } else { "macosx-arm64" })
}

/// `ixed.8.3.win` (NTS), `ixed.8.3ts.win`, `ixed.8.4.dar`.
pub fn sg_loader_name(major_minor: &str, thread_safe: bool, platform: &str) -> String {
    format!("ixed.{major_minor}{}.{platform}", if thread_safe { "ts" } else { "" })
}

pub fn sg_enabled_in(text: &str, file: &str) -> bool {
    enabled_in(text, "extension", file)
}

/// One active `extension="<ext>/<loader>"` line (Electron's enableSourceguardianInIni).
pub fn enable_sg_in(text: &str, file: &str, ext_dir: &Path) -> String {
    enable_line(text, "extension", file, ext_dir, "; SourceGuardian Loader (EnvKit)")
}

pub fn disable_sg_in(text: &str, file: &str) -> String {
    disable_line(text, "extension", file)
}

/// Electron's getSourceguardianStatus, `unavailable` being {reason: os | external | legacyBuild
/// | version}.
pub fn sg_status(root: &Path, ini_text: &str, build: Option<&PhpBuild>) -> LoaderStatus {
    let platform = sg_platform();
    let file = match (platform, build) {
        (Some(p), Some(b)) => sg_loader_name(&b.major_minor, b.thread_safe, p),
        _ => "ixed".into(),
    };
    let unavailable = match platform {
        None => Some(json!({ "reason": "os" })),
        Some("dar") if is_symlinked(root) => Some(json!({ "reason": "external" })),
        Some("dar") if is_legacy_static_build(root) => Some(json!({ "reason": "legacyBuild" })),
        Some(_) => build.filter(|b| !SG_MINORS.contains(&b.major_minor.as_str())).map(|b| {
            json!({ "reason": "version", "version": b.major_minor, "supported": format!("{}–{}", SG_MINORS[0], SG_MINORS[SG_MINORS.len() - 1]) })
        }),
    };
    let present = platform.is_some() && root.join("ext").join(&file).is_file();
    LoaderStatus { present, enabled: present && sg_enabled_in(ini_text, &file), file, unavailable }
}

fn sg_build(php: &Path, version: &str, platform: &str) -> Result<PhpBuild, String> {
    // Electron is strict only on Windows; on macOS the folder's version stands in.
    detect_build(php, (platform == "dar").then_some(version))
}

/// Downloads the SourceGuardian loaders and turns on the one for this build (Electron's
/// installSourceguardian). Returns the loader file name.
pub fn install_sg(fetch: &dyn Fetch, root: &Path, php: &Path, ini: &Path, version: &str) -> Result<String, String> {
    let platform = sg_platform().ok_or("SourceGuardian loader is only available for Windows x64 and macOS on Apple Silicon in EnvKit.")?;
    if platform == "dar" && is_symlinked(root) {
        return Err("This PHP is linked from outside EnvKit (Homebrew/system). Install the SourceGuardian loader with that PHP's own tools.".into());
    }
    if platform == "dar" && is_legacy_static_build(root) {
        return Err("This PHP build cannot load the SourceGuardian loader. Update the PHP build from its Extensions tab first.".into());
    }
    let build = sg_build(php, version, platform)?;
    let file = sg_loader_name(&build.major_minor, build.thread_safe, platform);
    let tmp = fetch_archive(fetch, "sourceguardian", None, root)?;
    let unpacked = tmp.0.join("unpacked");
    let all = files_under(&unpacked);
    let Some(src) = all.iter().find(|p| file_name(p).eq_ignore_ascii_case(&file)) else {
        let suffix = format!(".{platform}");
        let mut minors: Vec<String> = all.iter().filter_map(|p| {
            let n = file_name(p).to_lowercase();
            n.strip_prefix("ixed.").and_then(|r| r.strip_suffix(&suffix)).filter(|m| !m.ends_with("ts")).map(str::to_string)
        }).collect();
        minors.sort_by_key(|m| m.split('.').map(|x| x.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>());
        let list = if minors.is_empty() { "none detected".to_string() } else { minors.join(", ") };
        return Err(format!("SourceGuardian has no loader for PHP {} ({}) on this OS. Supported PHP versions: {list}.", build.major_minor, if build.thread_safe { "TS" } else { "NTS" }));
    };
    let ext = root.join("ext");
    let copied = copy_in(src, &ext, &file)?;
    let before = read_ini(ini)?;
    enable_checked(ini, &before, &enable_sg_in(&before, &file, &ext), php, "sourceguardian", "sourceguardian", copied.as_deref())?;
    Ok(file)
}

/// Turns the SourceGuardian line on or off (no download).
pub fn set_sg_enabled(root: &Path, php: &Path, ini: &Path, version: &str, enabled: bool) -> Result<(), String> {
    let build = sg_platform().and_then(|p| sg_build(php, version, p).ok());
    let before = read_ini(ini)?;
    let status = sg_status(root, &before, build.as_ref());
    if enabled && !status.present {
        return Err("SourceGuardian loader is not installed yet.".into());
    }
    if enabled {
        enable_checked(ini, &before, &enable_sg_in(&before, &status.file, &root.join("ext")), php, "sourceguardian", "sourceguardian", None)
    } else {
        let next = disable_sg_in(&before, &status.file);
        if next != before {
            write_ini(ini, &next)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::php_ini::{EXT_BEGIN, EXT_END};

    #[test]
    fn ioncube_names_follow_the_php_toolset() {
        assert_eq!(ioncube_toolset("7.4"), "vc15");
        assert_eq!(ioncube_toolset("8.3"), "vc16");
        assert_eq!(ioncube_toolset("8.4"), "vc17");
        assert_eq!(ioncube_archive_name("8.4", false), "ioncube_loaders_win_nonts_vc17_x86-64.zip");
        assert_eq!(ioncube_archive_name("8.2", true), "ioncube_loaders_win_vc16_x86-64.zip");
        assert_eq!(ioncube_dll_name("8.3", false), "ioncube_loader_win_8.3.dll");
        assert_eq!(ioncube_dll_name("8.3", true), "ioncube_loader_win_8.3_ts.dll");
        assert_eq!(ioncube_archive_dll("8.3"), "ioncube_loader_win_8.3.dll");
    }

    #[test]
    fn ioncube_goes_above_every_zend_extension_and_the_managed_block() {
        let ext = Path::new("C:/envkit/services/php/8.4.27/ext");
        let dll = "ioncube_loader_win_8.4.dll";
        let ini = format!("memory_limit = 256M\r\n{EXT_BEGIN}\r\nextension = curl\r\nzend_extension = opcache\r\n{EXT_END}\r\n");
        let on = enable_ioncube_in(&ini, dll, ext);
        let lines: Vec<&str> = on.split("\r\n").collect();
        let ion = lines.iter().position(|l| l.starts_with("zend_extension=\"C:/envkit")).unwrap();
        let begin = lines.iter().position(|l| *l == EXT_BEGIN).unwrap();
        assert!(ion < begin, "{on}");
        assert_eq!(lines[ion - 1], IONCUBE_MARKER);
        assert!(on.contains("\r\n") && !on.replace("\r\n", "").contains('\n'), "CRLF kept");
        assert!(ioncube_enabled_in(&on, dll));
        // The managed block can be rebuilt without dropping or moving it.
        let rebuilt = crate::services::php_ini::set_extension_states(&on, &[crate::services::php_ini::Ext { name: "opcache".into(), zend: true, on: true }]);
        let lines: Vec<&str> = rebuilt.split("\r\n").collect();
        assert!(lines.iter().position(|l| l.contains(dll)).unwrap() < lines.iter().position(|l| *l == "zend_extension = opcache").unwrap(), "{rebuilt}");
        // Enabling twice keeps one line; a user's zend_extension above it is passed too.
        let user = format!("zend_extension=\"C:/x/php_xdebug.dll\"\n{}", enable_ioncube_in(&on, dll, ext).replace("\r\n", "\n"));
        let again = enable_ioncube_in(&user, dll, ext);
        assert_eq!(again.matches(dll).count(), 1, "{again}");
        let first_zend = again.lines().position(|l| l.starts_with("zend_extension")).unwrap();
        assert!(again.lines().nth(first_zend).unwrap().contains(dll), "{again}");
        let off = disable_ioncube_in(&again, dll);
        assert!(!ioncube_enabled_in(&off, dll) && off.contains(&format!(";zend_extension=\"C:/envkit/services/php/8.4.27/ext/{dll}\"")), "{off}");
        // Turning it back on reuses the commented line.
        assert_eq!(enable_ioncube_in(&off, dll, ext).matches(dll).count(), 1);
    }

    #[test]
    fn sourceguardian_keeps_one_active_line() {
        let ext = Path::new("/d/services/php/8.4.27/ext");
        assert_eq!(sg_loader_name("8.4", false, "dar"), "ixed.8.4.dar");
        assert_eq!(sg_loader_name("8.3", true, "win"), "ixed.8.3ts.win");
        assert_eq!(sg_archive_name("dar"), "sourceguardian-loaders-17.0.0-macosx-arm64.zip");
        let ini = "a = 1\n;extension = ixed.8.4.dar\nextension=\"/old/place/ixed.8.4.dar\"\n";
        let on = enable_sg_in(ini, "ixed.8.4.dar", ext);
        assert_eq!(on, "a = 1\nextension=\"/d/services/php/8.4.27/ext/ixed.8.4.dar\"\n");
        let fresh = enable_sg_in("a = 1\n\n", "ixed.8.4.dar", ext);
        assert_eq!(fresh, "a = 1\n\n; SourceGuardian Loader (EnvKit)\nextension=\"/d/services/php/8.4.27/ext/ixed.8.4.dar\"\n");
        assert!(sg_enabled_in(&fresh, "ixed.8.4.dar") && !sg_enabled_in(&fresh, "ixed.8.3.dar"));
        let off = disable_sg_in(&fresh, "ixed.8.4.dar");
        assert!(!sg_enabled_in(&off, "ixed.8.4.dar"));
        // A line for a longer name doesn't match (`xixed.8.4.dar`), nor a different key.
        assert!(!sg_enabled_in("extension=/x/xixed.8.4.dar\nzend_extension=ixed.8.4.dar\n", "ixed.8.4.dar"));
        // The managed block leaves the line alone.
        let blocked = crate::services::php_ini::set_extension_states(&on, &[crate::services::php_ini::Ext { name: "apcu".into(), zend: false, on: true }]);
        assert!(sg_enabled_in(&blocked, "ixed.8.4.dar"), "{blocked}");
    }

    #[test]
    fn ioncube_says_up_front_that_php_8_6_has_no_loader() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("8.6.0");
        std::fs::create_dir_all(root.join("ext")).unwrap();
        let b86 = PhpBuild { version: "8.6.0".into(), major_minor: "8.6".into(), zend_module_api: String::new(), thread_safe: false, vs: "vs18".into() };
        let s = ioncube_status(&root, "", Some(&b86));
        assert_eq!(s.unavailable, Some(json!({ "reason": "version", "version": "8.6", "supported": "7.2–7.4, 8.1–8.5" })));
        let b85 = PhpBuild { version: "8.5.13".into(), major_minor: "8.5".into(), vs: "vs17".into(), ..b86.clone() };
        assert_eq!(ioncube_status(&root, "", Some(&b85)).unavailable, None);
        // A loader someone put there by hand stays usable.
        std::fs::write(root.join("ext").join(ioncube_dll_name("8.6", false)), b"").unwrap();
        assert_eq!(ioncube_status(&root, "", Some(&b86)).unavailable, None);
    }

    #[test]
    fn sourceguardian_status_reasons() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("8.4.27");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/php"), b"").unwrap();
        let b = PhpBuild { version: "8.4.27".into(), major_minor: "8.4".into(), zend_module_api: String::new(), thread_safe: false, vs: "vs17".into() };
        let s = sg_status(&root, "", Some(&b));
        match sg_platform() {
            None => assert_eq!(s.unavailable, Some(json!({ "reason": "os" }))),
            Some("dar") => assert_eq!(s.unavailable, Some(json!({ "reason": "legacyBuild" }))),
            Some(_) => assert_eq!(s.unavailable, None),
        }
        std::fs::create_dir_all(root.join("ext")).unwrap();
        let old = PhpBuild { major_minor: "7.3".into(), ..b.clone() };
        if sg_platform().is_some() {
            assert_eq!(sg_status(&root, "", Some(&old)).unavailable.unwrap()["supported"], "7.4–8.5");
            let file = sg_loader_name("8.4", false, sg_platform().unwrap());
            std::fs::write(root.join("ext").join(&file), b"").unwrap();
            let ini = enable_sg_in("", &file, &root.join("ext"));
            let s = sg_status(&root, &ini, Some(&b));
            assert!(s.present && s.enabled && s.unavailable.is_none(), "{s:?}");
        }
    }
}
