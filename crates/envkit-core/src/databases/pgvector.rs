//! pgvector (`CREATE EXTENSION vector;`) for EnvKit's PostgreSQL, as Electron's
//! src/bundled/pgvector.ts: one artifact per Postgres MAJOR and platform, self-hosted on the
//! `services` prerelease (no upstream binary to fall back to). Installing copies the files into
//! the Postgres install and runs no SQL; `CREATE EXTENSION` stays the user's choice.

use crate::services::installer::{Artifact, Fetch, Format};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const PGVECTOR_VERSION: &str = "0.8.7";
const MIRROR_BASE: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services";

/// Postgres major, Electron's PlatformArchKey, asset, sha256 (Electron's PGVECTOR_ARTIFACTS).
const ARTIFACTS: &[(&str, &str, &str, &str)] = &[
    ("13", "win-x64", "pgvector-0.8.7-pg13-win-x64.zip", "ec77748ec9723139e7c9b599891bd35b2a58cd82ee6ae3e4aaf64df1841a2dea"),
    ("14", "win-x64", "pgvector-0.8.7-pg14-win-x64.zip", "bbf6422ce5cf8e0e74458d8789085afb2bd2626a580adb8e387a3c6afbd2035b"),
    ("15", "win-x64", "pgvector-0.8.7-pg15-win-x64.zip", "7511087aadd8877fcc1d734e76f1374855ae2ba7c845f3165163002b15ed13a5"),
    ("16", "win-x64", "pgvector-0.8.7-pg16-win-x64.zip", "db17f06fb13ca4dd9a0716837c0c0d0700a01006ef566c46a31e463ed57eeb94"),
    ("17", "darwin-arm64", "pgvector-0.8.7-pg17-darwin-arm64.tar.gz", "35e9534aa08b9fffdaff40cbe983fde6402b43b4bf968a76fbfdb987b7d0168b"),
    ("17", "win-x64", "pgvector-0.8.7-pg17-win-x64.zip", "e5637493f37c87b30a03dc049734e9156900f2d9e7624c2b780d1b1fa1216e55"),
    ("18", "win-x64", "pgvector-0.8.7-pg18-win-x64.zip", "9eeb509c5a3e041a11d09b00c43f29d67eba8dcf4b1ce2ea506c638d8c53574d"),
];

/// Electron's platformArchKey for this build.
pub fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "windows" => "win",
        "macos" => "darwin",
        o => o,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        a => a,
    };
    format!("{os}-{arch}")
}

/// The release part of a version: EDB names its builds `<version>-<build>` (`19.0-3`), and an
/// install folder added by hand can keep that name.
fn release(version: &str) -> &str {
    match version.split_once('-') {
        Some((v, build)) if !build.is_empty() && build.bytes().all(|b| b.is_ascii_digit()) => v,
        _ => version,
    }
}

/// Electron's assertPgVersion, with EDB's build number allowed. The version names an install
/// folder, so nothing but digits, dots and that one dash passes.
pub fn check_version(version: &str) -> Result<(), String> {
    let parts: Vec<&str> = release(version).split('.').collect();
    let ok = (1..=4).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if ok {
        Ok(())
    } else {
        Err(format!("Invalid PostgreSQL version: {version}"))
    }
}

/// "17.2" → "17", "19.0-3" → "19", "9.6.24" → "9.6" (pre-10 majors were two-part).
pub fn pg_major(version: &str) -> String {
    let parts: Vec<&str> = release(version.trim()).split('.').collect();
    match parts.first().and_then(|p| p.parse::<u32>().ok()) {
        Some(n) if n < 10 && parts.len() > 1 => format!("{}.{}", parts[0], parts[1]),
        _ => parts.first().map(|s| s.to_string()).unwrap_or_default(),
    }
}

/// The artifact for a Postgres version on a platform, or None when none was built.
pub fn select_artifact(pg_version: &str, key: &str) -> Option<Artifact> {
    let major = pg_major(pg_version);
    let (_, _, asset, sha) = ARTIFACTS.iter().find(|(m, k, _, _)| *m == major && *k == key)?;
    Some(Artifact {
        id: "pgvector".into(),
        version: PGVECTOR_VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        format: if asset.ends_with(".zip") { Format::Zip } else { Format::TarGz },
        sha256: (*sha).into(),
        mirror: String::new(),
        urls: vec![format!("{MIRROR_BASE}/{asset}")],
    })
}

/// Postgres majors that have an artifact for this platform, ascending.
pub fn majors_for(key: &str) -> Vec<String> {
    let mut m: Vec<String> = ARTIFACTS.iter().filter(|(_, k, _, _)| *k == key).map(|(m, _, _, _)| m.to_string()).collect();
    m.dedup();
    m.sort_by_key(|s| s.parse::<u32>().unwrap_or(0));
    m
}

/// A Postgres install's library and extension folders, found by the built-in plpgsql
/// extension (EDB macOS: lib/postgresql + share/postgresql/extension; EDB Windows: lib +
/// share/extension). None for an unknown layout.
pub fn extension_dirs(root: &Path) -> Option<(PathBuf, PathBuf)> {
    [(root.join("lib").join("postgresql"), root.join("share").join("postgresql").join("extension")), (root.join("lib"), root.join("share").join("extension"))]
        .into_iter()
        .find(|(lib, ext)| ext.join("plpgsql.control").exists() && lib.exists())
}

/// Linux: the distribution PostgreSQL's library and extension folders for `major`, under `root`
/// (`/` in production), found by its built-in plpgsql extension. Debian/Ubuntu, the PostgreSQL
/// project's RPMs, openSUSE, then the single-version layouts of Fedora/RHEL and Arch.
pub fn system_extension_dirs(root: &Path, major: &str) -> Option<(PathBuf, PathBuf)> {
    [
        (format!("usr/lib/postgresql/{major}/lib"), format!("usr/share/postgresql/{major}/extension")),
        (format!("usr/pgsql-{major}/lib"), format!("usr/pgsql-{major}/share/extension")),
        (format!("usr/lib/postgresql{major}/lib64"), format!("usr/share/postgresql{major}/extension")),
        ("usr/lib64/pgsql".to_string(), "usr/share/pgsql/extension".to_string()),
        ("usr/lib/postgresql".to_string(), "usr/share/postgresql/extension".to_string()),
    ]
    .into_iter()
    .map(|(l, e)| (root.join(l), root.join(e)))
    .find(|(lib, ext)| ext.join("plpgsql.control").exists() && lib.is_dir())
}

/// pgvector in the distribution's PostgreSQL (Linux): the same status shape, with `package`
/// = the distro package Install adds (null when no supported package manager is found).
/// `availableVersion` stays null: the package manager picks the version and keeps it updated.
pub fn status_system(root: &Path, pg_version: &str) -> Value {
    let major = pg_major(pg_version);
    let pkg = envkit_helper::pgvector::PkgManager::detect_in(root).map(|pm| pm.package(&major, root));
    let base = |installed: Option<String>, reason: Option<&str>| {
        json!({ "pgVersion": pg_version, "pgMajor": major, "supportedMajors": [], "installedVersion": installed, "availableVersion": null, "package": pkg, "unavailableReason": reason })
    };
    let Some((lib, ext)) = system_extension_dirs(root, &major) else { return base(None, Some("unknown-layout")) };
    let installed = installed_version(&lib, &ext);
    let reason = (installed.is_none() && pkg.is_none()).then_some("no-artifact");
    base(installed, reason)
}

/// The helper's error for a package the distribution doesn't have, without its marker.
pub fn helper_error(e: &str) -> String {
    e.split_once("no-package: ").or_else(|| e.split_once("no-package-repo: ")).map(|(_, rest)| rest.trim().to_string()).unwrap_or_else(|| e.trim().to_string())
}

const LIB_NAMES: &[&str] = &["vector.dylib", "vector.dll", "vector.so"];

fn is_vector_sql(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.strip_prefix("vector--").and_then(|r| r.strip_suffix(".sql")).is_some_and(|mid| !mid.is_empty() && mid.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')))
}

/// `default_version = '0.8.7'` from a vector.control file.
pub fn control_default_version(control: &str) -> Option<String> {
    control.lines().find_map(|l| {
        let rest = l.trim_start().strip_prefix("default_version")?.trim_start().strip_prefix('=')?.trim_start().strip_prefix('\'')?;
        rest.split('\'').next().filter(|v| !v.is_empty()).map(str::to_string)
    })
}

/// The pgvector version present in the install, None when not installed.
pub fn installed_version(lib: &Path, ext: &Path) -> Option<String> {
    let control = ext.join("vector.control");
    if !control.exists() || !LIB_NAMES.iter().any(|n| lib.join(n).exists()) {
        return None;
    }
    Some(std::fs::read_to_string(&control).ok().and_then(|t| control_default_version(&t)).unwrap_or_else(|| "unknown".into()))
}

/// Electron's getPgvectorStatus: {pgVersion, pgMajor, supportedMajors, installedVersion,
/// availableVersion, unavailableReason}.
pub fn status(root: &Path, pg_version: &str, key: &str) -> Value {
    let base = |installed: Option<String>, available: Option<&str>, reason: Option<&str>| {
        json!({ "pgVersion": pg_version, "pgMajor": pg_major(pg_version), "supportedMajors": majors_for(key), "installedVersion": installed, "availableVersion": available, "unavailableReason": reason })
    };
    if !root.exists() {
        return base(None, None, Some("not-installed"));
    }
    let Some((lib, ext)) = extension_dirs(root) else { return base(None, None, Some("unknown-layout")) };
    let has = select_artifact(pg_version, key).is_some();
    base(installed_version(&lib, &ext), has.then_some(PGVECTOR_VERSION), (!has).then_some("no-artifact"))
}

/// Copy an extracted artifact (lib/ + extension/) into the install: SQL first, the library,
/// then the control file (what makes the extension visible), each written next to its target
/// and renamed so a running server never maps a half-written library. Electron's placePgvectorFiles.
pub fn place_files(staging: &Path, lib_dir: &Path, ext_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let (lib_src, ext_src) = (staging.join("lib"), staging.join("extension"));
    let lib_name = LIB_NAMES.iter().find(|n| lib_src.join(n).exists()).ok_or("pgvector archive is missing the vector library (lib/vector.*).")?;
    if !ext_src.join("vector.control").exists() {
        return Err("pgvector archive is missing extension/vector.control.".into());
    }
    let mut sql: Vec<String> = std::fs::read_dir(&ext_src).map_err(|e| e.to_string())?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| is_vector_sql(n)).collect();
    sql.sort();
    if sql.is_empty() {
        return Err("pgvector archive has no vector--*.sql scripts.".into());
    }
    std::fs::create_dir_all(lib_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(ext_dir).map_err(|e| e.to_string())?;
    let mut placed = vec![];
    let mut copy = |from: PathBuf, to: PathBuf| -> Result<(), String> {
        let tmp = PathBuf::from(format!("{}.envkit-tmp", to.display()));
        std::fs::copy(&from, &tmp).map_err(|e| format!("{}: {e}", to.display()))?;
        std::fs::rename(&tmp, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        placed.push(to);
        Ok(())
    };
    for f in &sql {
        copy(ext_src.join(f), ext_dir.join(f))?;
    }
    copy(lib_src.join(lib_name), lib_dir.join(lib_name))?;
    copy(ext_src.join("vector.control"), ext_dir.join("vector.control"))?;
    Ok(placed)
}

/// Electron's installPgvector: download the artifact, verify its sha256, copy the files into
/// the install. No restart: Postgres reads them on CREATE EXTENSION.
/// `scratch` holds the download and the extracted files while it runs (Electron's services
/// cache); it is removed afterwards.
pub fn install(root: &Path, pg_version: &str, key: &str, fetch: &dyn Fetch, scratch: &Path) -> Result<Value, String> {
    let Some(art) = select_artifact(pg_version, key) else {
        let majors = majors_for(key);
        return Err(format!(
            "pgvector isn't available for PostgreSQL {} on this platform yet{}",
            pg_major(pg_version),
            if majors.is_empty() { ".".to_string() } else { format!(" (available for PostgreSQL {}).", majors.join(", ")) }
        ));
    };
    let (lib, ext) = extension_dirs(root).ok_or_else(|| format!("Could not find the PostgreSQL extension folders under {}.", root.display()))?;
    let staging = crate::services::installer::TempDir(scratch.join(format!("_pgvector_extract_{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&staging.0);
    std::fs::create_dir_all(&staging.0).map_err(|e| format!("{}: {e}", staging.0.display()))?;
    let archive = staging.0.join("download");
    crate::services::installer::download_verified(&art, fetch, &archive).map_err(|e| if e.contains("checksum mismatch") { format!("pgvector download failed verification ({e}).") } else { e })?;
    let unpacked = staging.0.join("unpacked");
    std::fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
    crate::services::installer::extract(&art, &archive, &unpacked)?;
    place_files(&unpacked, &lib, &ext)?;
    Ok(status(root, pg_version, key))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn majors_and_versions_read_like_electrons() {
        assert_eq!(pg_major("17.2"), "17");
        assert_eq!(pg_major("9.6.24"), "9.6");
        assert!(check_version("17.2").is_ok());
        assert_eq!(check_version("17;rm").unwrap_err(), "Invalid PostgreSQL version: 17;rm");
        // A real message: "Error occurred in handler for 'envkit:postgres:pgvectorStatus':
        // Error: Invalid PostgreSQL version: 19.0-3" (EDB's build number in the folder's name).
        assert_eq!(check_version("19.0-3"), Ok(()));
        assert_eq!((pg_major("19.0-3"), pg_major("17-1"), pg_major("9.6-2")), ("19".into(), "17".into(), "9.6".into()));
        for bad in ["19.0-", "-3", "19.0-3-1", "19.0-rc1", "19.0-3/..", "../19.0-3", ""] {
            assert_eq!(check_version(bad).unwrap_err(), format!("Invalid PostgreSQL version: {bad}"));
        }
        assert_eq!(majors_for("win-x64"), ["13", "14", "15", "16", "17", "18"]);
        assert_eq!(majors_for("darwin-arm64"), ["17"]);
        assert!(majors_for("linux-x64").is_empty());
        assert_eq!(control_default_version("comment = 'x'\ndefault_version = '0.8.7'\n").as_deref(), Some("0.8.7"));
        assert!(is_vector_sql("vector--0.8.6--0.8.7.sql") && !is_vector_sql("vector.sql"));
    }

    #[test]
    fn status_and_placement_follow_the_install_layout() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("17.2");
        assert_eq!(status(&root, "17.2", "darwin-arm64")["unavailableReason"], "not-installed");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(status(&root, "17.2", "darwin-arm64")["unavailableReason"], "unknown-layout");
        let (lib, ext) = (root.join("lib/postgresql"), root.join("share/postgresql/extension"));
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("plpgsql.control"), "").unwrap();
        let s = status(&root, "17.2", "darwin-arm64");
        assert_eq!(s["availableVersion"], "0.8.7");
        assert_eq!(s["installedVersion"], Value::Null);
        assert_eq!(s["unavailableReason"], Value::Null);
        assert_eq!(status(&root, "16.1", "darwin-arm64")["unavailableReason"], "no-artifact");

        let st = d.path().join("staging");
        std::fs::create_dir_all(st.join("lib")).unwrap();
        std::fs::create_dir_all(st.join("extension")).unwrap();
        assert_eq!(place_files(&st, &lib, &ext).unwrap_err(), "pgvector archive is missing the vector library (lib/vector.*).");
        std::fs::write(st.join("lib/vector.dylib"), "lib").unwrap();
        std::fs::write(st.join("extension/vector.control"), "default_version = '0.8.7'\n").unwrap();
        assert_eq!(place_files(&st, &lib, &ext).unwrap_err(), "pgvector archive has no vector--*.sql scripts.");
        std::fs::write(st.join("extension/vector--0.8.7.sql"), "--").unwrap();
        assert_eq!(place_files(&st, &lib, &ext).unwrap().len(), 3);
        assert_eq!(status(&root, "17.2", "darwin-arm64")["installedVersion"], "0.8.7");
        let err = install(&root, "16.1", "darwin-arm64", &crate::services::installer::HttpFetch, d.path()).unwrap_err();
        assert_eq!(err, "pgvector isn't available for PostgreSQL 16 on this platform yet (available for PostgreSQL 17).");
        assert_eq!(install(&root, "17.2", "linux-x64", &crate::services::installer::HttpFetch, d.path()).unwrap_err(), "pgvector isn't available for PostgreSQL 17 on this platform yet.");
    }

    #[test]
    fn distro_postgres_reads_its_own_folders() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        assert_eq!(status_system(root, "16.4")["unavailableReason"], "unknown-layout");
        let (lib, ext) = (root.join("usr/lib/postgresql/16/lib"), root.join("usr/share/postgresql/16/extension"));
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("plpgsql.control"), "").unwrap();
        assert_eq!(system_extension_dirs(root, "16"), Some((lib.clone(), ext.clone())));
        assert_eq!(system_extension_dirs(root, "17"), None);
        // No package manager: nothing to install it with.
        let s = status_system(root, "16.4");
        assert_eq!(s["unavailableReason"], "no-artifact");
        assert_eq!(s["package"], Value::Null);
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        std::fs::write(root.join("usr/bin/apt-get"), "").unwrap();
        let s = status_system(root, "16.4");
        assert_eq!((s["unavailableReason"].clone(), s["package"].clone(), s["availableVersion"].clone()), (Value::Null, json!("postgresql-16-pgvector"), Value::Null));
        assert_eq!(s["installedVersion"], Value::Null);
        std::fs::write(lib.join("vector.so"), "").unwrap();
        std::fs::write(ext.join("vector.control"), "default_version = '0.6.0'\n").unwrap();
        assert_eq!(status_system(root, "16.4")["installedVersion"], "0.6.0");
        // Fedora's single-version layout.
        let f = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(f.path().join("usr/lib64/pgsql")).unwrap();
        std::fs::create_dir_all(f.path().join("usr/share/pgsql/extension")).unwrap();
        std::fs::write(f.path().join("usr/share/pgsql/extension/plpgsql.control"), "").unwrap();
        assert!(system_extension_dirs(f.path(), "16").is_some());
        assert_eq!(
            helper_error("envkit-helper: no-package: this distribution has no postgresql-14-pgvector package for PostgreSQL 14."),
            "this distribution has no postgresql-14-pgvector package for PostgreSQL 14."
        );
    }
}
