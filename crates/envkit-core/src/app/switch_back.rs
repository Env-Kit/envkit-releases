//! Settings → Updates → "Switch back to classic EnvKit": the newest classic
//! (Electron) installer is found, downloaded and verified here; the window then hands the install
//! back (`migration.unadopt`) and runs it the way electron-updater would.
//!
//! - Which release: the newest non-draft release of Env-Kit/envkit-releases that carries the
//!   classic manifest for this platform, `latest.yml` (Windows) or `latest-mac.yml` (macOS), as
//!   the Electron app's own prepareFeedForPlatform (src/main/updater.ts). A Rust release carries
//!   neither, so it is never picked. Linux has no classic EnvKit. The list is read 100 at a time
//!   (Rust releases sort above the classic ones). When it holds no classic release, or can't be
//!   read (rate limit), the manifest comes from `/releases/latest/download/<manifest>`: classic
//!   stays `/releases/latest` (a Rust release is published with make_latest=false).
//! - Which file: the manifest's `files:` entry electron-updater installs from: the `.exe` on
//!   Windows, the `.zip` on macOS (electron-builder's latest*.yml: `url`, `sha512` base64, `size`).
//! - Verified before anything is replaced: size and sha512 against the manifest, then the
//!   publisher: Windows the Authenticode signer's thumbprint (EnvKit's committed self-signed
//!   certificate, the one every classic installer is signed with), macOS
//!   `codesign --verify --deep --strict` and a Team ID of one of EnvKit's two teams ([`APPLE_TEAMS`]).
//!
//! `ENVKIT_UPDATE_FEED` replaces GitHub as for updates (`<feed>/releases.json`), so tests never
//! reach the real releases.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha512};

use crate::app::updates::{compare, feed, RELEASES_REPO};

/// SHA-1 thumbprint of the certificate that signs the classic Windows installers
/// (packaging/windows/hooks.nsh ENVKIT_CODESIGN_THUMB).
pub const CODESIGN_THUMBPRINT: &str = "61415C1558382E34E8FD57578C2327A1569BE73D";
/// The Apple teams a classic EnvKit.app may be signed by.
pub const APPLE_TEAMS: [&str; 2] = ["47ZPU8PCQ6", "96AT2Y44U3"];

/// Where a person finds the classic installers, for the scripts below: whoever opens one because the
/// switch stopped halfway can finish it by hand.
const CLASSIC_DOWNLOADS: &str = "https://github.com/Env-Kit/envkit-releases/releases";

/// The classic manifest for this platform; None where there is no classic EnvKit (Linux).
pub fn classic_manifest_name() -> Option<&'static str> {
    match std::env::consts::OS {
        "windows" => Some("latest.yml"),
        "macos" => Some("latest-mac.yml"),
        _ => None,
    }
}

/// Whether "Switch back" is offered at all on this OS (never in EnvKit Dev: identity.rs).
pub fn supported() -> bool {
    classic_manifest_name().is_some() && crate::base::identity::acts_as_installed()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassicRelease {
    pub tag: String,
    pub version: String,
    pub manifest_url: String,
}

/// The newest non-draft release carrying `manifest` (GitHub's releases list shape).
pub fn pick_release(list: &Value, manifest: &str) -> Option<ClassicRelease> {
    list.as_array()?
        .iter()
        .filter(|r| r["draft"] != json!(true))
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?.to_string();
            let version = tag.trim_start_matches('v').to_string();
            let asset = r["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(manifest))?;
            let manifest_url =
                asset["browser_download_url"].as_str().map(str::to_string).unwrap_or_else(|| format!("https://github.com/{RELEASES_REPO}/releases/download/{tag}/{manifest}"));
            (!version.is_empty()).then_some(ClassicRelease { tag, version, manifest_url })
        })
        .max_by(|a, b| compare(&a.version, &b.version))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassicFile {
    pub url: String,
    pub sha512: String,
    pub size: Option<u64>,
}

/// One `files:` entry of an electron-builder `latest*.yml` whose url ends in `ext` (`.exe`,
/// `.zip`). The format is fixed (`  - url: …` then indented `sha512:` / `size:` lines), so this
/// reads lines instead of pulling in a YAML parser.
pub fn pick_file(yml: &str, ext: &str) -> Option<ClassicFile> {
    let clean = |v: &str| v.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    let mut files: Vec<ClassicFile> = vec![];
    let mut in_files = false;
    for line in yml.lines() {
        let t = line.trim_end();
        if !t.starts_with(' ') && !t.starts_with('-') {
            in_files = t.trim() == "files:";
            continue;
        }
        if !in_files {
            continue;
        }
        let item = t.trim_start();
        if let Some(v) = item.strip_prefix("- url:") {
            files.push(ClassicFile { url: clean(v), sha512: String::new(), size: None });
        } else if let (Some(v), Some(last)) = (item.strip_prefix("sha512:"), files.last_mut()) {
            last.sha512 = clean(v);
        } else if let (Some(v), Some(last)) = (item.strip_prefix("size:"), files.last_mut()) {
            last.size = clean(v).parse().ok();
        }
    }
    files.into_iter().find(|f| f.url.to_ascii_lowercase().ends_with(ext) && !f.sha512.is_empty())
}

/// A manifest `url` is a file name next to the manifest (electron-builder) or absolute.
pub fn resolve_url(manifest_url: &str, file: &str) -> String {
    if file.starts_with("https://") || file.starts_with("http://") {
        return file.to_string();
    }
    match manifest_url.rsplit_once('/') {
        Some((base, _)) => format!("{base}/{file}"),
        None => file.to_string(),
    }
}

/// The file name a download is kept under: the URL's last segment, only when it is a plain
/// EnvKit artifact name (never a path a manifest could steer elsewhere).
pub fn safe_name(url: &str) -> Option<String> {
    let name = url.rsplit('/').next()?.split(['?', '#']).next()?.to_string();
    let ok = !name.is_empty() && name.len() <= 120 && name.starts_with("EnvKit") && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    ok.then_some(name)
}

/// base64 sha512 of a file, as electron-builder writes it.
pub fn sha512_base64(path: &Path) -> Result<(String, u64), String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = Sha512::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
    }
    Ok((base64::engine::general_purpose::STANDARD.encode(h.finalize()), total))
}

fn get(url: &str, timeout_s: u64) -> Result<ureq::Response, String> {
    crate::base::http_client::builder(url)
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(timeout_s))
        .build()
        .get(url)
        .set("User-Agent", &crate::base::broker_protocol::user_agent(&crate::base::broker_protocol::app_version()))
        .set("Accept", "application/vnd.github+json, application/octet-stream, */*")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("{url} answered HTTP {code}"),
            other => format!("Could not reach the release server: {other}"),
        })
}

/// The manifest of `/releases/latest`, which stays a classic release; a
/// custom feed's `<feed>/<manifest>`.
fn latest_manifest_url(feed: Option<&str>, manifest: &str) -> String {
    match feed {
        Some(f) => format!("{f}/{manifest}"),
        None => format!("https://github.com/{RELEASES_REPO}/releases/latest/download/{manifest}"),
    }
}

/// The top-level `version:` of an electron-builder `latest*.yml`.
pub fn yml_version(yml: &str) -> Option<String> {
    let v = yml.lines().find_map(|l| l.strip_prefix("version:"))?.trim().trim_matches(|c| c == '"' || c == '\'').trim_start_matches('v').to_string();
    (!v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))).then_some(v)
}

/// The release behind a manifest read from `/releases/latest/download/`: its version is the
/// manifest's, and on GitHub its files are read from that version's own tag.
pub fn release_of_latest(yml: &str, manifest: &str, fetched_from: &str, feed: Option<&str>) -> Option<ClassicRelease> {
    let version = yml_version(yml)?;
    let tag = format!("v{version}");
    let manifest_url = match feed {
        Some(_) => fetched_from.to_string(),
        None => format!("https://github.com/{RELEASES_REPO}/releases/download/{tag}/{manifest}"),
    };
    Some(ClassicRelease { tag, version, manifest_url })
}

/// switch.check: the classic release a switch back would install: {supported, version, tag, file,
/// size}. Reads the releases list and the manifest; downloads nothing.
pub fn check() -> Result<Value, String> {
    let Some(manifest) = classic_manifest_name() else {
        return Ok(json!({ "supported": false, "reason": "There is no classic EnvKit for this operating system." }));
    };
    let (rel, file) = find_classic(manifest)?;
    Ok(json!({ "supported": true, "version": rel.version, "tag": rel.tag, "file": safe_name(&file.url), "size": file.size }))
}

fn find_classic(manifest: &str) -> Result<(ClassicRelease, ClassicFile), String> {
    let text = |url: &str| get(url, 30)?.into_string().map_err(|e| format!("{url} could not be read: {e}"));
    find_classic_in(manifest, feed().as_deref(), &text)
}

/// [`find_classic`] over `text` (the GET; a seam for the tests): the newest classic release of the
/// list, else the one behind `/releases/latest`.
fn find_classic_in(manifest: &str, feed: Option<&str>, text: &dyn Fn(&str) -> Result<String, String>) -> Result<(ClassicRelease, ClassicFile), String> {
    let listed = text(&crate::app::updates::releases_list_url(feed)).and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| format!("The release list could not be read: {e}")));
    let (rel, yml) = match listed.as_ref().ok().and_then(|list| pick_release(list, manifest)) {
        Some(rel) => {
            let yml = text(&rel.manifest_url)?;
            (rel, yml)
        }
        None => {
            let url = latest_manifest_url(feed, manifest);
            let latest = text(&url).and_then(|yml| release_of_latest(&yml, manifest, &url, feed).map(|rel| (rel, yml)).ok_or_else(|| format!("{url} names no version")));
            match (latest, listed) {
                (Ok(found), _) => found,
                // Neither answered: why the list did not is the reason worth showing.
                (Err(_), Err(list_error)) => return Err(list_error),
                (Err(_), Ok(_)) => return Err("No classic EnvKit release was found.".into()),
            }
        }
    };
    let ext = if cfg!(windows) { ".exe" } else { ".zip" };
    let mut file = pick_file(&yml, ext).ok_or_else(|| format!("{manifest} of {} names no {ext} file.", rel.tag))?;
    file.url = resolve_url(&rel.manifest_url, &file.url);
    Ok((rel, file))
}

/// switch.prepare: downloads the classic installer into `<data>/cache/switch-back/` and verifies
/// it (size, sha512, publisher): {version, tag, file, kind (`nsis` | `zip`), app? (macOS: the
/// unpacked, verified EnvKit.app)}. A file already there with the right sha512 is reused.
pub fn prepare(data: &Path) -> Result<Value, String> {
    let manifest = classic_manifest_name().ok_or("There is no classic EnvKit for this operating system.")?;
    let (rel, file) = find_classic(manifest)?;
    let name = safe_name(&file.url).ok_or_else(|| format!("{manifest} of {} names an unexpected file.", rel.tag))?;
    let dir = data.join("cache").join("switch-back");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dest = dir.join(&name);
    let good = |p: &Path| sha512_base64(p).is_ok_and(|(sum, size)| sum == file.sha512 && file.size.is_none_or(|s| s == size));
    if !good(&dest) {
        let part = dir.join(format!("{name}.part"));
        let mut out = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut body = get(&file.url, 120)?.into_reader();
        std::io::copy(&mut body, &mut out).and_then(|_| out.flush()).map_err(|e| format!("The download stopped: {e}"))?;
        drop(out);
        if !good(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{name} does not match the checksum in {manifest}; nothing was changed."));
        }
        let _ = std::fs::remove_file(&dest);
        std::fs::rename(&part, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    let mut res = json!({ "version": rel.version, "tag": rel.tag, "file": dest, "kind": if cfg!(windows) { "nsis" } else { "zip" } });
    if cfg!(windows) {
        verify_authenticode(&dest)?;
    } else {
        res["app"] = json!(unpack_and_verify_app(&dest, &dir)?);
    }
    Ok(res)
}

/// The installer carries an intact Authenticode signature by EnvKit's code-signing certificate
/// (the thumbprint). That certificate is self-signed: Electron's installer trusts it in the
/// machine Root store, so there a good file reads `Valid`. Since 1.0.2 this app's installer no
/// longer adds it (and removes the one an earlier EnvKit installer added), so on most machines
/// the same file reads `UnknownError` with a chain that stops at an untrusted root; the classic
/// installer trusts it again once it runs.
fn verify_authenticode(file: &Path) -> Result<(), String> {
    if let Ok(seam) = std::env::var("ENVKIT_SWITCH_BACK_THUMBPRINT") {
        if cfg!(any(debug_assertions, feature = "test-seams")) && seam == "skip" {
            return Ok(());
        }
    }
    let out = crate::base::process::std_command("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", AUTHENTICODE_SCRIPT])
        .env("ENVKIT_VERIFY_FILE", file)
        .output()
        .map_err(|e| format!("powershell.exe: {e}"))?;
    if authenticode_ok(&String::from_utf8_lossy(&out.stdout)) {
        Ok(())
    } else {
        Err("The classic installer is not signed by EnvKit; nothing was changed.".into())
    }
}

/// Prints `<Status>|<Thumbprint>|<chain status flags>`: Get-AuthenticodeSignature's verdict, the
/// signer's thumbprint, and the X509ChainStatusFlags of the signer's chain (comma-separated, empty
/// when the chain is trusted). The flags are enum names, so the check never reads a localized
/// message.
const AUTHENTICODE_SCRIPT: &str = "$s = Get-AuthenticodeSignature -LiteralPath $env:ENVKIT_VERIFY_FILE; $f = ''; if ($s.SignerCertificate) { $c = New-Object System.Security.Cryptography.X509Certificates.X509Chain; $c.ChainPolicy.RevocationMode = 'NoCheck'; [void]$c.Build($s.SignerCertificate); $f = (@($c.ChainStatus | ForEach-Object { $_.Status.ToString() }) -join ',') }; \"$($s.Status)|$($s.SignerCertificate.Thumbprint)|$f\"";

/// `<Status>|<Thumbprint>[|<chain flags>]` (AUTHENTICODE_SCRIPT): the signer must be EnvKit's
/// certificate and the signature intact. `Valid` (the certificate is trusted, as Electron's
/// installer made it), or `UnknownError` whose ONLY chain problem is the untrusted self-signed
/// root (no Root import, the default since 1.0.2): WinVerifyTrust checks the file's hash before
/// the chain, so a modified installer reads `HashMismatch` either way. Any other status or chain
/// flag (expired, revoked, a different signer) is refused. The file's sha512 has already been
/// checked against the classic manifest.
pub fn authenticode_ok(line: &str) -> bool {
    let mut parts = line.trim().splitn(3, '|');
    let (Some(status), Some(thumb)) = (parts.next(), parts.next()) else { return false };
    if !thumb.trim().eq_ignore_ascii_case(CODESIGN_THUMBPRINT) {
        return false;
    }
    match status.trim() {
        "Valid" => true,
        "UnknownError" => {
            let flags: Vec<&str> = parts.next().unwrap_or("").split(',').map(str::trim).filter(|f| !f.is_empty()).collect();
            flags == ["UntrustedRoot"]
        }
        _ => false,
    }
}

/// Unpacks the zip next to it (`ditto`, as Squirrel.Mac) and checks EnvKit.app's signature and team.
fn unpack_and_verify_app(zip: &Path, dir: &Path) -> Result<PathBuf, String> {
    let stage = dir.join("app");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| format!("{}: {e}", stage.display()))?;
    let run = |cmd: &str, args: &[&std::ffi::OsStr]| -> Result<std::process::Output, String> { crate::base::process::std_command(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}")) };
    let o = run("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), zip.as_os_str(), stage.as_os_str()])?;
    if !o.status.success() {
        return Err(format!("The classic EnvKit archive could not be unpacked: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let app = stage.join("EnvKit.app");
    if !app.is_dir() {
        return Err("The classic EnvKit archive holds no EnvKit.app; nothing was changed.".into());
    }
    let v = run("/usr/bin/codesign", &["--verify".as_ref(), "--deep".as_ref(), "--strict".as_ref(), app.as_os_str()])?;
    let d = run("/usr/bin/codesign", &["-dv".as_ref(), app.as_os_str()])?;
    let team = team_of(&String::from_utf8_lossy(&d.stderr));
    if !v.status.success() || !team.as_deref().is_some_and(|t| APPLE_TEAMS.contains(&t)) {
        let _ = std::fs::remove_dir_all(&stage);
        return Err("The classic EnvKit app is not signed by EnvKit; nothing was changed.".into());
    }
    Ok(app)
}

/// `TeamIdentifier=…` from `codesign -dv`.
pub fn team_of(codesign_dv: &str) -> Option<String> {
    codesign_dv.lines().find_map(|l| l.trim().strip_prefix("TeamIdentifier=")).map(|t| t.trim().to_string()).filter(|t| !t.is_empty() && t != "not set")
}

// ── the hand-over scripts (run by the window after it has stopped the daemon) ────────────────

/// Windows: a .cmd that, elevated and once this app's processes are gone, removes this build with
/// its own uninstaller in update mode (`/UPDATE`: shortcuts, the certificate trust and the Defender
/// exclusion stay, as for an update; the data folder is never in the install folder) and then runs
/// the classic installer exactly as electron-updater does: `--updated /S --force-run`
/// (electron-updater NsisUpdater.doInstall), which installs into the same folder and starts it.
pub fn windows_script(install_dir: &Path, installer: &Path, wait_pid: u32) -> String {
    let text = |p: &Path| crate::base::process::batch_text(&p.to_string_lossy());
    let (dir, setup) = (text(install_dir), text(installer));
    let lines = [
        "@echo off".to_string(),
        format!("rem EnvKit made this file to put classic EnvKit back. If it did not come back, install it by hand: {CLASSIC_DOWNLOADS}"),
        "setlocal".to_string(),
        format!("set \"EK_DIR={dir}\""),
        format!("set \"EK_SETUP={setup}\""),
        // `!…!` is put in after cmd has read the line: `_?=` has to stand without quotes, and a
        // folder named `R&D` would end the command there, as administrator.
        "setlocal EnableDelayedExpansion".to_string(),
        // By full path: with Git's own tools first on PATH, `find` and `timeout` are other programs,
        // and the script would not wait for the app.
        "set \"EK_SYS=%SystemRoot%\\System32\"".to_string(),
        "set /a EK_N=0".to_string(),
        ":wait".to_string(),
        format!("\"%EK_SYS%\\tasklist.exe\" /FI \"PID eq {wait_pid}\" /NH 2>nul | \"%EK_SYS%\\find.exe\" \"{wait_pid}\" >nul"),
        "if errorlevel 1 goto gone".to_string(),
        "set /a EK_N+=1".to_string(),
        "if %EK_N% GEQ 30 goto gone".to_string(),
        "\"%EK_SYS%\\timeout.exe\" /t 1 /nobreak >nul".to_string(),
        "goto wait".to_string(),
        ":gone".to_string(),
        "if exist \"!EK_DIR!\\uninstall.exe\" start \"\" /wait \"!EK_DIR!\\uninstall.exe\" /S /UPDATE _?=!EK_DIR!".to_string(),
        "if exist \"!EK_DIR!\\uninstall.exe\" del /f /q \"!EK_DIR!\\uninstall.exe\"".to_string(),
        "start \"\" \"!EK_SETUP!\" --updated /S --force-run".to_string(),
        "endlocal".to_string(),
        String::new(),
    ];
    crate::base::process::batch_file(lines.join("\r\n"))
}

/// macOS: a sh script that, once this app is gone, swaps the bundle for the verified classic
/// EnvKit.app (kept aside until the new one is in place, put back if the copy fails) and opens it.
pub fn macos_script(bundle: &Path, new_app: &Path, wait_pid: u32) -> String {
    let q = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    format!(
        "#!/bin/sh\n# EnvKit made this file to put classic EnvKit back. If it did not come back, install it by hand: {CLASSIC_DOWNLOADS}\nBUNDLE={}\nNEW={}\nn=0\nwhile kill -0 {wait_pid} 2>/dev/null && [ $n -lt 30 ]; do sleep 1; n=$((n+1)); done\nOLD=\"$BUNDLE.switch-old\"\nrm -rf \"$OLD\"\nmv \"$BUNDLE\" \"$OLD\" || exit 1\nif /usr/bin/ditto \"$NEW\" \"$BUNDLE\"; then\n  rm -rf \"$OLD\"\nelse\n  rm -rf \"$BUNDLE\"\n  mv \"$OLD\" \"$BUNDLE\"\nfi\n/usr/bin/open \"$BUNDLE\"\n",
        q(bundle),
        q(new_app)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const YML: &str = "version: 0.33.0-beta.68\nfiles:\n  - url: EnvKit-0.33.0-beta.68-arm64.zip\n    sha512: QUJD\n    size: 114000000\n  - url: EnvKit-0.33.0-beta.68-arm64.dmg\n    sha512: REVG\n    size: 118000000\npath: EnvKit-0.33.0-beta.68-arm64.zip\nsha512: QUJD\nreleaseDate: '2026-11-13T00:00:00.000Z'\n";

    /// The script itself, run without elevation on two stand-ins that write down what they were
    /// started with: the old app's folder, and the installer's, with cmd's own letters in the name.
    #[cfg(windows)]
    #[test]
    fn the_switch_back_script_runs_in_any_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("said.exe");
        let source = tmp.path().join("said.cs");
        std::fs::write(&source, "class P { static void Main() { System.IO.File.WriteAllText(System.Reflection.Assembly.GetExecutingAssembly().Location + \".txt\", System.Environment.CommandLine); } }").unwrap();
        let csc = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"Microsoft.NET\Framework64\v4.0.30319\csc.exe");
        let mut cmd = crate::base::process::std_command(csc);
        cmd.args(["/nologo", "/target:winexe"]).arg(format!("/out:{}", exe.display())).arg(&source);
        assert!(cmd.status().unwrap().success());
        for name in crate::base::process::HARD_NAMES {
            let (app, cache) = (tmp.path().join("app").join(name), tmp.path().join("cache").join(name));
            for d in [&app, &cache] {
                std::fs::create_dir_all(d).unwrap();
            }
            let (uninstall, setup, script) = (app.join("uninstall.exe"), cache.join("Setup.exe"), cache.join("switch-back.cmd"));
            std::fs::copy(&exe, &uninstall).unwrap();
            std::fs::copy(&exe, &setup).unwrap();
            // No process has this id, so it goes on at once.
            std::fs::write(&script, windows_script(&app, &setup, 4_294_967_291)).unwrap();
            let out = crate::base::process::std_shell(&crate::base::process::shell_word(&script)).output().unwrap();
            let said = |exe: &Path| {
                let file = PathBuf::from(format!("{}.txt", exe.display()));
                let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
                loop {
                    match std::fs::read_to_string(&file) {
                        Ok(t) if !t.is_empty() => return t,
                        _ if std::time::Instant::now() > until => return String::new(),
                        _ => std::thread::sleep(std::time::Duration::from_millis(50)),
                    }
                }
            };
            assert!(out.stderr.is_empty(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
            let printed = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
            assert!(said(&uninstall).ends_with(&format!(" /S /UPDATE _?={}", app.display())), "{name}: {} {printed}", said(&uninstall));
            assert!(!uninstall.exists(), "{name}");
            assert!(said(&setup).trim_end().ends_with(" --updated /S --force-run"), "{name}: {} {printed}", said(&setup));
        }
    }

    #[test]
    fn the_file_electron_updater_installs_from() {
        let f = pick_file(YML, ".zip").unwrap();
        assert_eq!(f, ClassicFile { url: "EnvKit-0.33.0-beta.68-arm64.zip".into(), sha512: "QUJD".into(), size: Some(114000000) });
        assert_eq!(pick_file(YML, ".exe"), None);
        let win = "version: 0.33.0-beta.68\r\nfiles:\r\n  - url: EnvKit-Setup-0.33.0-beta.68.exe\r\n    sha512: \"WFla\"\r\n    size: 99\r\npath: EnvKit-Setup-0.33.0-beta.68.exe\r\nstagingPercentage: 10\r\n";
        assert_eq!(pick_file(win, ".exe").unwrap().sha512, "WFla");
        // Top-level `sha512:` / `path:` are not file entries.
        assert_eq!(pick_file("version: 1\npath: a.exe\nsha512: QQ==\n", ".exe"), None);
    }

    #[test]
    fn newest_release_with_the_classic_manifest() {
        let list = json!([
            { "tag_name": "v0.34.0-beta.1", "draft": false, "assets": [{ "name": "latest-rust.json" }, { "name": "next.yml" }, { "name": "next-mac.yml" }] },
            { "tag_name": "v0.33.0-beta.68", "draft": false, "assets": [{ "name": "latest.yml", "browser_download_url": "https://x/dl/v0.33.0-beta.68/latest.yml" }, { "name": "latest-mac.yml" }] },
            { "tag_name": "v0.33.0-beta.70", "draft": true, "assets": [{ "name": "latest.yml" }] },
            { "tag_name": "v0.33.0-beta.9", "draft": false, "assets": [{ "name": "latest.yml" }] },
            { "tag_name": "services", "draft": false, "prerelease": true, "assets": [] }
        ]);
        let r = pick_release(&list, "latest.yml").unwrap();
        assert_eq!((r.version.as_str(), r.manifest_url.as_str()), ("0.33.0-beta.68", "https://x/dl/v0.33.0-beta.68/latest.yml"));
        let m = pick_release(&list, "latest-mac.yml").unwrap();
        assert_eq!(m.manifest_url, "https://github.com/Env-Kit/envkit-releases/releases/download/v0.33.0-beta.68/latest-mac.yml");
        assert_eq!(pick_release(&list, "latest-linux.yml"), None);
        assert_eq!(resolve_url(&r.manifest_url, "EnvKit-Setup-0.33.0-beta.68.exe"), "https://x/dl/v0.33.0-beta.68/EnvKit-Setup-0.33.0-beta.68.exe");
        assert_eq!(resolve_url(&r.manifest_url, "https://y/z.exe"), "https://y/z.exe");
    }

    // The live feeds on 2026-11-18 (`/releases/latest/download/latest.yml` and `latest-mac.yml`).
    const LATEST_WIN: &str = "version: 0.33.0-beta.73\nfiles:\n  - url: EnvKit-Setup-0.33.0-beta.73.exe\n    sha512: QxKDZtkcvwO3ZlAYknhJzo7d/PLWRor2cJx4AnhNAmrJwd/zeus/53rRMfzQan5Z7uSAfjS5mU1cjsSRD8VTow==\n    size: 99843080\n    isAdminRightsRequired: true\npath: EnvKit-Setup-0.33.0-beta.73.exe\nsha512: QxKDZtkcvwO3ZlAYknhJzo7d/PLWRor2cJx4AnhNAmrJwd/zeus/53rRMfzQan5Z7uSAfjS5mU1cjsSRD8VTow==\nreleaseDate: '2026-11-17T19:34:54.620Z'\n";
    const LATEST_MAC: &str = "version: 0.33.0-beta.73\nfiles:\n  - url: EnvKit-0.33.0-beta.73-arm64.zip\n    sha512: MW1T3IGb78OVDdEBun3KL6h798mBMj5WhAWrrY+5ItphWIaQO7B1Hp8PDhhtww86DIfF8PgroTh9ztzSSbwtBA==\n    size: 109323539\n  - url: EnvKit-0.33.0-beta.73-arm64.dmg\n    sha512: SHwp7rcxw8L2K66u7CtpWqwgg0XO7ia8VddhLNLFtPLsUkAqsXl/frFoNmTpdNSyahDrrDYEVHazIKZwuF8WAw==\n    size: 113179925\npath: EnvKit-0.33.0-beta.73-arm64.zip\nsha512: MW1T3IGb78OVDdEBun3KL6h798mBMj5WhAWrrY+5ItphWIaQO7B1Hp8PDhhtww86DIfF8PgroTh9ztzSSbwtBA==\nreleaseDate: '2026-11-17T19:38:15.399Z'\n";
    const API: &str = "https://api.github.com/repos/Env-Kit/envkit-releases/releases?per_page=100";
    const DL: &str = "https://github.com/Env-Kit/envkit-releases/releases";

    fn rust_release(n: u32) -> Value {
        json!({ "tag_name": format!("v0.34.0-beta.{n}"), "draft": false, "assets": [{ "name": "latest-rust.json" }, { "name": "next.yml" }, { "name": "next-mac.yml" }] })
    }

    /// `find_classic_in` over canned answers; the URLs asked, in order.
    fn find(manifest: &str, answers: &[(&str, Result<&str, &str>)]) -> (Result<(ClassicRelease, ClassicFile), String>, Vec<String>) {
        let asked = std::cell::RefCell::new(vec![]);
        let text = |url: &str| {
            asked.borrow_mut().push(url.to_string());
            match answers.iter().find(|(u, _)| *u == url) {
                Some((_, Ok(body))) => Ok(body.to_string()),
                Some((_, Err(e))) => Err(e.to_string()),
                None => Err(format!("{url} answered HTTP 404")),
            }
        };
        let res = find_classic_in(manifest, None, &text);
        (res, asked.into_inner())
    }

    /// Rust releases sort above the classic ones. With 100 of them listed (or 30, the old
    /// page) the list holds no classic release, and the one behind `/releases/latest` is used.
    #[test]
    fn classic_release_behind_a_page_of_rust_releases() {
        let (manifest, yml, ext) = if cfg!(windows) { ("latest.yml", LATEST_WIN, ".exe") } else { ("latest-mac.yml", LATEST_MAC, ".zip") };
        let name = if cfg!(windows) { "EnvKit-Setup-0.33.0-beta.73.exe" } else { "EnvKit-0.33.0-beta.73-arm64.zip" };
        let latest = format!("{DL}/latest/download/{manifest}");
        let rust_only = Value::Array((1..=100).rev().map(rust_release).collect()).to_string();
        let (res, asked) = find(manifest, &[(API, Ok(&rust_only)), (&latest, Ok(yml))]);
        let (rel, file) = res.unwrap();
        assert_eq!(asked, vec![API.to_string(), latest.clone()]);
        assert_eq!((rel.tag.as_str(), rel.version.as_str()), ("v0.33.0-beta.73", "0.33.0-beta.73"));
        // The file comes from the version's own tag, not from whatever `latest` is a minute later.
        assert_eq!(file.url, format!("{DL}/download/v0.33.0-beta.73/{name}"));
        assert!(file.url.ends_with(ext) && file.size.is_some() && !file.sha512.is_empty());

        // The list can't be read (rate limit): the same fallback.
        let (res, asked) = find(manifest, &[(API, Err("https://api.github.com/… answered HTTP 403")), (&latest, Ok(yml))]);
        assert_eq!(res.unwrap().0.version, "0.33.0-beta.73");
        assert_eq!(asked.len(), 2);

        // A classic release in the list wins, and the fallback is not asked.
        let mut list: Vec<Value> = (1..=40).rev().map(rust_release).collect();
        let listed_manifest = format!("{DL}/download/v0.33.0-beta.73/{manifest}");
        list.push(json!({ "tag_name": "v0.33.0-beta.73", "draft": false, "assets": [{ "name": manifest, "browser_download_url": listed_manifest }] }));
        let list = Value::Array(list).to_string();
        let (res, asked) = find(manifest, &[(API, Ok(&list)), (&listed_manifest, Ok(yml))]);
        assert_eq!(res.unwrap().1.url, format!("{DL}/download/v0.33.0-beta.73/{name}"));
        assert_eq!(asked, vec![API.to_string(), listed_manifest.clone()]);

        // Neither answers: the list's own error; a readable list with nothing classic says so.
        let (res, _) = find(manifest, &[(API, Err("Could not reach the release server: dns"))]);
        assert_eq!(res.unwrap_err(), "Could not reach the release server: dns");
        let (res, _) = find(manifest, &[(API, Ok(&rust_only))]);
        assert_eq!(res.unwrap_err(), "No classic EnvKit release was found.");
    }

    #[test]
    fn version_of_a_latest_yml() {
        assert_eq!(yml_version(LATEST_WIN).as_deref(), Some("0.33.0-beta.73"));
        assert_eq!(yml_version("version: '0.33.0'\r\nfiles:\r\n").as_deref(), Some("0.33.0"));
        assert_eq!(yml_version("files:\n  - url: a.exe\n    version: 9\n"), None);
        assert_eq!(yml_version("version: ../x\n"), None);
        // A custom feed keeps the URL the manifest was read from.
        let r = release_of_latest(LATEST_MAC, "latest-mac.yml", "http://f/latest-mac.yml", Some("http://f")).unwrap();
        assert_eq!((r.tag.as_str(), r.manifest_url.as_str()), ("v0.33.0-beta.73", "http://f/latest-mac.yml"));
    }

    #[test]
    fn only_plain_envkit_file_names() {
        assert_eq!(safe_name("https://x/dl/EnvKit-Setup-0.33.0-beta.68.exe?x=1").as_deref(), Some("EnvKit-Setup-0.33.0-beta.68.exe"));
        assert_eq!(safe_name("https://x/dl/..%2Fevil.exe"), None);
        assert_eq!(safe_name("https://x/dl/other.exe"), None);
        assert_eq!(safe_name("https://x/dl/"), None);
    }

    #[test]
    fn sha512_as_electron_builder_writes_it() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        std::fs::write(&p, b"abc").unwrap();
        let (sum, size) = sha512_base64(&p).unwrap();
        assert_eq!(size, 3);
        assert_eq!(sum, "3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==");
    }

    #[test]
    fn authenticode_must_be_valid_and_envkits() {
        assert!(authenticode_ok("Valid|61415C1558382E34E8FD57578C2327A1569BE73D\r\n"));
        assert!(authenticode_ok("Valid|61415c1558382e34e8fd57578c2327a1569be73d"));
        assert!(!authenticode_ok("HashMismatch|61415C1558382E34E8FD57578C2327A1569BE73D"), "a modified file keeps the signer");
        assert!(!authenticode_ok("Valid|0000000000000000000000000000000000000000"));
        assert!(!authenticode_ok("NotSigned|") && !authenticode_ok("") && !authenticode_ok("61415C1558382E34E8FD57578C2327A1569BE73D"));
    }

    #[test]
    fn authenticode_accepts_envkits_cert_without_the_root_import() {
        // 1.0.2+: the self-signed cert is not in the Root store; that is the chain's only problem.
        assert!(authenticode_ok("UnknownError|61415C1558382E34E8FD57578C2327A1569BE73D|UntrustedRoot\r\n"));
        // Trusted (Electron's installer imported it): no chain flags.
        assert!(authenticode_ok("Valid|61415C1558382E34E8FD57578C2327A1569BE73D|"));
        // A modified file keeps the signer, but its hash fails first.
        assert!(!authenticode_ok("HashMismatch|61415C1558382E34E8FD57578C2327A1569BE73D|UntrustedRoot"));
        // Any other chain problem, or none reported, is refused.
        assert!(!authenticode_ok("UnknownError|61415C1558382E34E8FD57578C2327A1569BE73D|UntrustedRoot,NotTimeValid"));
        assert!(!authenticode_ok("UnknownError|61415C1558382E34E8FD57578C2327A1569BE73D|Revoked"));
        assert!(!authenticode_ok("UnknownError|61415C1558382E34E8FD57578C2327A1569BE73D|"));
        assert!(!authenticode_ok("UnknownError|61415C1558382E34E8FD57578C2327A1569BE73D"));
        // Someone else's self-signed cert.
        assert!(!authenticode_ok("UnknownError|0000000000000000000000000000000000000000|UntrustedRoot"));
        assert!(!authenticode_ok("NotTrusted|61415C1558382E34E8FD57578C2327A1569BE73D|UntrustedRoot"));
    }

    #[test]
    fn team_and_scripts() {
        assert_eq!(team_of("Executable=/x\nIdentifier=com.envkit.app\nTeamIdentifier=96AT2Y44U3\n").as_deref(), Some("96AT2Y44U3"));
        assert_eq!(team_of("TeamIdentifier=not set\n"), None);
        let w = windows_script(Path::new(r"C:\Program Files\EnvKit"), Path::new(r"C:\ProgramData\envkit\cache\switch-back\EnvKit-Setup-0.33.0-beta.68.exe"), 4242);
        assert!(w.contains("\"!EK_DIR!\\uninstall.exe\" /S /UPDATE _?=!EK_DIR!\r\n") && w.contains("start \"\" \"!EK_SETUP!\" --updated /S --force-run\r\n"), "{w}");
        assert!(w.contains("set \"EK_DIR=C:\\Program Files\\EnvKit\"\r\n") && w.contains("PID eq 4242"), "{w}");
        assert!(!w.replace("\r\n", "").contains('\n'), "CRLF only");
        let m = macos_script(Path::new("/Applications/EnvKit.app"), Path::new("/Users/o'b/Library/Application Support/envkit/cache/switch-back/app/EnvKit.app"), 77);
        assert!(m.starts_with("#!/bin/sh\n") && m.contains("BUNDLE='/Applications/EnvKit.app'\n") && m.contains("NEW='/Users/o'\\''b/Library/"), "{m}");
        assert!(m.contains("kill -0 77") && m.ends_with("/usr/bin/open \"$BUNDLE\"\n"), "{m}");
        // Whoever opens one after a switch that stopped halfway reads what to do next.
        assert!([&w, &m].iter().all(|s| s.contains(CLASSIC_DOWNLOADS)), "{w}{m}");
    }
}
