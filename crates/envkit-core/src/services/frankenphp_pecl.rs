//! PECL extensions for FrankenPHP's embedded PHP (Windows only), as Electron's
//! src/engine/pecl-installer.ts (detectFrankenphpBuild, listFrankenphpPeclInstallable,
//! installFrankenphpPeclExtension, verifyFrankenphpExtensionLoads). The macOS release is one
//! static binary with its extensions compiled in, and this build's Linux FrankenPHP is too.

use crate::services::installer::Fetch;
use crate::services::pecl::{dll_name, Attempt, NoRelease, Package, PhpBuild};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Electron's message for a PECL install anywhere but Windows.
pub const WINDOWS_ONLY: &str = "PECL downloads are Windows-only. The macOS FrankenPHP release is a single static binary with its extensions compiled in — see Services → FrankenPHP → Extensions for what it already has.";

/// `<dir of frankenphp(.exe)>/ext`: where its loadable modules live.
pub fn ext_dir(binary: &Path) -> PathBuf {
    binary.parent().map(|p| p.join("ext")).unwrap_or_else(|| PathBuf::from("ext"))
}

/// Removes a folder on every exit path.
struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(prefix: &str) -> Result<Scratch, String> {
    let mut b = [0u8; 6];
    let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b);
    let dir = std::env::temp_dir().join(format!("{prefix}{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(Scratch(dir))
}

/// FrankenPHP's PHP CLI (`php-cli -r <code>`) with PHPRC = `ini_dir` (an empty folder = no
/// php.ini at all): (exit ok, stdout, stderr).
fn run_cli(binary: &Path, code: &str, ini_dir: &Path) -> (bool, String, String) {
    let mut cmd = crate::base::process::std_command(binary);
    cmd.args(["php-cli", "-r", code]).env("PHPRC", ini_dir).env("PHP_INI_SCAN_DIR", "").stdin(std::process::Stdio::null());
    match cmd.output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()),
        Err(e) => (false, String::new(), e.to_string()),
    }
}

/// Electron's detectFrankenphpBuild: version and thread safety from the binary, the module API and
/// the Visual C++ toolset from phpinfo(), as for the PHP CLI ([`crate::services::pecl::detect_build`]).
pub fn detect_build(binary: &Path) -> Result<PhpBuild, String> {
    if !binary.is_file() {
        return Err("FrankenPHP is not installed.".into());
    }
    let ini = scratch("envkit-fp-ini-")?;
    let (ok, out, err) = run_cli(binary, "echo PHP_VERSION,\"|\",(ZEND_THREAD_SAFE?\"ts\":\"nts\");", &ini.0);
    let (_, info, _) = run_cli(binary, "phpinfo();", &ini.0);
    if let Some(b) = ok.then_some(out.as_str()).and_then(|o| crate::services::pecl::parse_build(o, &info)) {
        return Ok(b);
    }
    let detail = [err.trim(), out.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    Err(format!("Cannot read FrankenPHP's PHP build.{}", if detail.is_empty() { String::new() } else { format!("\n{detail}") }))
}

/// Electron's listFrankenphpPeclInstallable: every PECL package with whether its DLL is on
/// disk; `enabled` is always false (the Extensions tab's choice says what is on).
pub fn installable(binary: &Path) -> Vec<Value> {
    let present: Vec<String> = std::fs::read_dir(ext_dir(binary)).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()).unwrap_or_default();
    crate::services::pecl::packages()
        .into_iter()
        .map(|p| {
            let mut row = json!({ "peclName": p.pecl, "label": p.label, "iniName": p.ini, "dllPresent": present.contains(&dll_name(&p.ini).to_lowercase()), "enabled": false });
            if let Some(r) = &p.requires {
                row["requires"] = json!(r);
            }
            row
        })
        .collect()
}

/// Asks PHP for the module by the name it reports (`oci8`), not its file's (`php_oci8_19.dll`).
fn loaded_probe(pkg: &Package) -> String {
    format!("echo extension_loaded({}) ? \"OK\" : \"NO\";", json!(crate::services::pecl::module_name_for(&pkg.ini)))
}

/// Why a downloaded extension was removed again, naming the runtime it needs (the Oracle
/// Instant Client) when that is what PHP couldn't find.
fn load_failure(pkg: &Package, detail: &str) -> String {
    let said = detail.lines().next().map(|l| format!(" PHP said: {l}")).unwrap_or_default();
    crate::services::pecl::install_error_message(pkg, &format!("Couldn’t install “{}” for FrankenPHP: the downloaded build didn’t load, so it has been removed.{said}", pkg.ini))
}

/// Electron's verifyFrankenphpExtensionLoads: load the module through a throwaway php.ini; when
/// PHP doesn't report it, its DLLs are removed again so a bad build never reaches the ini the
/// running server reads.
fn verify_loads(binary: &Path, pkg: &Package, ext: &Path) -> Result<(), String> {
    let ini = scratch("envkit-fp-verify-")?;
    let dll = dll_name(&pkg.ini);
    let body = format!("extension_dir = \"{}\"\n{}={dll}\n", ext.to_string_lossy().replace('\\', "/"), if pkg.zend { "zend_extension" } else { "extension" });
    std::fs::write(ini.0.join("php.ini"), body).map_err(|e| e.to_string())?;
    let (_, out, err) = run_cli(binary, &loaded_probe(pkg), &ini.0);
    if out.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| w == "OK") {
        return Ok(());
    }
    let detail = [err.trim(), out.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    crate::services::pecl::remove_pecl_dlls(ext, &pkg.ini);
    let _ = crate::services::pecl::remove_runtime_dlls(ext, binary.parent().unwrap_or(Path::new(".")), &pkg.ini);
    Err(load_failure(pkg, &detail))
}

/// Electron's installFrankenphpPeclExtension: download the PECL zip for FrankenPHP's PHP build
/// (when its DLL isn't there yet), place it, and prove it loads; a release that doesn't gives
/// way to an older one. Returns the DLL name.
pub fn install(fetch: &dyn Fetch, bases: &[String], binary: &Path, pecl_name: &str, scratch_root: &Path) -> Result<String, String> {
    if !cfg!(windows) {
        return Err(WINDOWS_ONLY.into());
    }
    let pkg = crate::services::pecl::packages().into_iter().find(|p| p.pecl == pecl_name).ok_or_else(|| format!("Unknown PECL package: {pecl_name}"))?;
    let ext = ext_dir(binary);
    std::fs::create_dir_all(&ext).map_err(|e| format!("{}: {e}", ext.display()))?;
    let build = detect_build(binary)?;
    let dll = dll_name(&pkg.ini);
    if !ext.join(&dll).exists() {
        std::fs::create_dir_all(scratch_root).map_err(|e| format!("{}: {e}", scratch_root.display()))?;
        let zip = scratch_root.join(format!("pecl-fp-{pecl_name}-php{}-{}.zip", build.version, build.variant_key()));
        let result = crate::services::pecl::newest_that_loads(fetch, bases, &pkg, &build, |url| {
            let zip_name = url.rsplit('/').next().unwrap_or(url);
            let zip_php = crate::services::pecl::php_version_from_pecl_zip(zip_name, pecl_name);
            if zip_php.as_deref() != Some(build.major_minor.as_str()) {
                return Err(format!("PECL zip {zip_name} targets PHP {}, but FrankenPHP embeds PHP {}.", zip_php.as_deref().unwrap_or("?"), build.version));
            }
            crate::services::pecl::remove_pecl_dlls(&ext, &pkg.ini);
            let _ = std::fs::remove_file(&zip);
            let placed = (|| {
                {
                    use std::io::Write;
                    let mut out = std::io::BufWriter::new(std::fs::File::create(&zip).map_err(|e| e.to_string())?);
                    fetch.fetch(url, &mut out).map_err(|e| format!("{url}: {e}"))?;
                    out.flush().map_err(|e| e.to_string())?;
                }
                if !crate::services::pecl::is_zip_file(&zip) {
                    return Err(format!("{url}: not a zip file"));
                }
                let runtime = binary.parent().unwrap_or(Path::new("."));
                crate::services::pecl::place_pecl_dlls(&zip, &ext, runtime, &pkg.ini)
            })();
            let _ = std::fs::remove_file(&zip);
            if !placed?.extension.iter().any(|d| d.eq_ignore_ascii_case(&dll)) {
                return Err(format!("Downloaded {pecl_name} but {dll} was not in the archive"));
            }
            Ok(match verify_loads(binary, &pkg, &ext) {
                Ok(()) => Attempt::Loaded,
                Err(why) => Attempt::NotLoaded(why),
            })
        });
        return match result {
            Ok(()) => Ok(dll),
            Err(NoRelease::Failed(e) | NoRelease::NoneLoads { why: e, .. }) => Err(e),
        };
    }
    verify_loads(binary, &pkg, &ext)?;
    Ok(dll)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn lists_packages_by_the_dlls_next_to_the_binary() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("frankenphp.exe");
        std::fs::write(&bin, "").unwrap();
        let rows = installable(&bin);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| r["dllPresent"] == false && r["enabled"] == false));
        let first = rows[0]["iniName"].as_str().unwrap().to_string();
        std::fs::create_dir_all(d.path().join("ext")).unwrap();
        std::fs::write(d.path().join("ext").join(dll_name(&first).to_uppercase()), "").unwrap();
        assert_eq!(installable(&bin)[0]["dllPresent"], true);
        assert_eq!(detect_build(&d.path().join("missing")).unwrap_err(), "FrankenPHP is not installed.");
        if !cfg!(windows) {
            assert_eq!(install(&crate::services::installer::HttpFetch, &[], &bin, "redis", d.path()).unwrap_err(), WINDOWS_ONLY);
        }
    }

    #[test]
    fn reads_the_build_of_a_real_frankenphp() {
        let Some([dir]) = crate::test_tools::servers(["frankenphp"]) else { return };
        let b = detect_build(&dir.join(format!("frankenphp{}", std::env::consts::EXE_SUFFIX))).unwrap();
        assert!(b.thread_safe && b.version.starts_with(&b.major_minor), "{b:?}");
        assert!(b.zend_module_api.len() == 8 && b.zend_module_api.bytes().all(|c| c.is_ascii_digit()), "{b:?}");
    }

    fn package(pecl: &str) -> Package {
        crate::services::pecl::packages().into_iter().find(|p| p.pecl == pecl).unwrap()
    }

    #[test]
    fn an_oracle_driver_that_does_not_load_names_the_instant_client() {
        // What FrankenPHP 1.13.0 says for php.net's pdo_oci without an Instant Client.
        let said = r"Warning: PHP Startup: Unable to load dynamic library 'php_pdo_oci.dll' (tried: C:/x/ext\php_pdo_oci.dll (The specified module could not be found), C:/x/ext\php_php_pdo_oci.dll.dll (The specified module could not be found)) in Unknown on line 0";
        let e = load_failure(&package("pdo_oci"), said);
        assert!(e.contains(said) && e.contains("Oracle Instant Client"), "{e}");
        assert!(!load_failure(&package("redis"), said).contains("Oracle"));
        let d = tempfile::tempdir().unwrap();
        let rows = installable(&d.path().join("frankenphp.exe"));
        let row = |n: &str| rows.iter().find(|r| r["peclName"] == n).unwrap().clone();
        assert!(row("pdo_oci")["requires"].as_str().unwrap().contains("Oracle Instant Client"));
        assert!(row("redis").get("requires").is_none());
    }

    #[test]
    fn a_module_is_asked_for_by_the_name_php_reports() {
        assert_eq!(loaded_probe(&package("oci8")), r#"echo extension_loaded("oci8") ? "OK" : "NO";"#);
        assert_eq!(loaded_probe(&package("pdo_oci")), r#"echo extension_loaded("pdo_oci") ? "OK" : "NO";"#);
    }

    /// What FrankenPHP itself answers: 1.13.0 as text, 1.12.7 with phpinfo() as HTML.
    #[test]
    fn frankenphp_s_own_answers_give_its_build() {
        let b = crate::services::pecl::parse_build("8.5.11|ts", "Compiler => Visual C++ 2022\nPHP Extension => 20250925\nPHP Extension Build => API20250925,TS,VS17\n").unwrap();
        assert_eq!((b.version.as_str(), b.zend_module_api.as_str(), b.variant_key().as_str()), ("8.5.11", "20250925", "ts-vs17-x64"));
        let b = crate::services::pecl::parse_build("8.5.10|ts", r#"<tr><td class="e">PHP Extension Build </td><td class="v">API20250925,TS,VS17 </td></tr>"#).unwrap();
        assert_eq!((b.zend_module_api.as_str(), b.variant_key().as_str()), ("20250925", "ts-vs17-x64"));
    }

    /// php.net's apcu and redis into a real Windows FrankenPHP: ENVKIT_TEST_FRANKENPHP_COPY=
    /// <frankenphp.exe in a throwaway folder>, -- --ignored.
    #[test]
    #[ignore]
    fn installs_releases_a_real_frankenphp_loads() {
        let bin = PathBuf::from(std::env::var("ENVKIT_TEST_FRANKENPHP_COPY").unwrap());
        let tmp = tempfile::tempdir().unwrap();
        for p in ["apcu", "redis", "igbinary"] {
            let dll = install(&crate::services::installer::HttpFetch, &crate::services::pecl::bases(), &bin, p, tmp.path()).unwrap();
            assert!(ext_dir(&bin).join(dll).is_file(), "{p}");
        }
    }
}
