//! pgvector for the distribution's PostgreSQL (Linux). EnvKit runs the distro's server there,
//! so the extension comes from the distro's own package, installed by its package manager:
//! the files land where that server looks, and the system's updates keep them in step with it.
//! The caller passes only the PostgreSQL major; the manager and the package name are worked out
//! here from the fixed system paths.

use crate::{HelperError, Result};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PkgManager {
    Apt,
    Dnf,
    Pacman,
    Zypper,
}

impl PkgManager {
    /// The system's package manager, looked up under `root` (`/` in production).
    pub fn detect_in(root: &Path) -> Option<Self> {
        [("usr/bin/apt-get", PkgManager::Apt), ("usr/bin/dnf", PkgManager::Dnf), ("usr/bin/pacman", PkgManager::Pacman), ("usr/bin/zypper", PkgManager::Zypper)]
            .into_iter()
            .find(|(p, _)| root.join(p).exists())
            .map(|(_, m)| m)
    }

    /// The package that carries pgvector for PostgreSQL `major`. dnf: the PostgreSQL project's
    /// repository names it per major (`pgvector_16`, its server in /usr/pgsql-16); Fedora's own
    /// is `pgvector`, built for the distro's one PostgreSQL.
    pub fn package(self, major: &str, root: &Path) -> String {
        match self {
            PkgManager::Apt => format!("postgresql-{major}-pgvector"),
            PkgManager::Dnf if root.join(format!("usr/pgsql-{major}")).is_dir() => format!("pgvector_{major}"),
            PkgManager::Dnf | PkgManager::Pacman => "pgvector".into(),
            PkgManager::Zypper => format!("postgresql{major}-pgvector"),
        }
    }

    /// The package is built for the distribution's one PostgreSQL, whatever its major
    /// (Fedora's own `pgvector`, Arch's): the caller's major must be that one.
    pub fn single_version(self, major: &str, root: &Path) -> bool {
        match self {
            PkgManager::Dnf => !root.join(format!("usr/pgsql-{major}")).is_dir(),
            PkgManager::Pacman => true,
            PkgManager::Apt | PkgManager::Zypper => false,
        }
    }

    /// What to tell the user when the distribution has no package for this major.
    pub fn missing_hint(self, pkg: &str, major: &str) -> String {
        let how = match self {
            PkgManager::Apt => "Add the PostgreSQL project's apt repository (sudo /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh) or install pgvector for it by hand, then click Install again.",
            PkgManager::Dnf => "Add the PostgreSQL project's repository (yum.postgresql.org) or install pgvector for it by hand, then click Install again.",
            PkgManager::Pacman | PkgManager::Zypper => "Install pgvector for it by hand, then check again.",
        };
        format!("this distribution has no {pkg} package for PostgreSQL {major}. {how}")
    }

    /// The non-interactive install command (program, args).
    pub fn install_argv(self, pkg: &str) -> (&'static str, Vec<String>) {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).chain([pkg.to_string()]).collect();
        match self {
            PkgManager::Apt => ("/usr/bin/apt-get", v(&["-o", "DPkg::Lock::Timeout=120", "install", "-y", "--no-install-recommends"])),
            PkgManager::Dnf => ("/usr/bin/dnf", v(&["install", "-y"])),
            PkgManager::Pacman => ("/usr/bin/pacman", v(&["-S", "--noconfirm", "--needed"])),
            PkgManager::Zypper => ("/usr/bin/zypper", v(&["--non-interactive", "install"])),
        }
    }
}

/// pacman's download of a package failed because the local sync database names a file the
/// mirror no longer has (a system not upgraded for a while).
fn pacman_stale_sync(out: &str) -> bool {
    out.contains("failed retrieving file") || (out.contains("error: failed to commit transaction") && out.contains("404"))
}

/// A PostgreSQL major as the caller names it: 10 and up, digits only.
pub fn validate_pg_major(major: &str) -> Result<()> {
    if (2..=3).contains(&major.len()) && major.bytes().all(|b| b.is_ascii_digit()) && !major.starts_with('0') {
        Ok(())
    } else {
        Err(HelperError::Invalid(format!("not a PostgreSQL major: {major:?}")))
    }
}

/// The major of `postgres --version` ("postgres (PostgreSQL) 16.9" -> "16").
pub fn postgres_major(version_out: &str) -> Option<String> {
    let v = version_out.split_whitespace().find(|w| w.as_bytes().first().is_some_and(u8::is_ascii_digit))?;
    let m: String = v.chars().take_while(char::is_ascii_digit).collect();
    (!m.is_empty()).then_some(m)
}

/// The PostgreSQL project's own script (postgresql-common, a dependency of every Debian/Ubuntu
/// PostgreSQL) that adds apt.postgresql.org to the apt sources with its signing key.
pub const PGDG_APT_SCRIPT: &str = "usr/share/postgresql-common/pgdg/apt.postgresql.org.sh";

/// The PostgreSQL project's apt repository can be added here (apt, and the script is present).
pub fn pgdg_offerable(pm: PkgManager, root: &Path) -> bool {
    pm == PkgManager::Apt && root.join(PGDG_APT_SCRIPT).is_file()
}

/// apt's answer for a package its lists don't have (stale lists, or none in this release).
fn apt_not_found(out: &str) -> bool {
    out.contains("Unable to locate package") || out.contains("has no installation candidate")
}

/// Install pgvector for PostgreSQL `major` with the system's package manager. apt retries once
/// after refreshing its lists when they don't know the package. `add_repository` (only after the
/// user confirmed it in the app): first add the PostgreSQL project's apt repository, for a
/// Debian/Ubuntu release that has no pgvector package of its own. A missing package where that
/// repository could be added answers `no-package-repo:` so the app can ask.
pub fn pgvector_install(major: &str, add_repository: bool) -> Result<String> {
    validate_pg_major(major)?;
    let root = Path::new("/");
    let pm = PkgManager::detect_in(root).ok_or_else(|| HelperError::Command("no supported package manager (apt, dnf, pacman, zypper) on this system".into()))?;
    let pkg = pm.package(major, root);
    if add_repository && !pgdg_offerable(pm, root) {
        return Err(HelperError::Invalid("the PostgreSQL apt repository can only be added on Debian/Ubuntu with postgresql-common".into()));
    }
    if pm.single_version(major, root) {
        let out = std::process::Command::new("/usr/bin/postgres").arg("--version").output().map_err(|e| HelperError::Command(format!("/usr/bin/postgres: {e}")))?;
        let have = postgres_major(&String::from_utf8_lossy(&out.stdout));
        if have.as_deref() != Some(major) {
            return Err(HelperError::Command(format!("no-package: {}", pm.missing_hint(&pkg, major))));
        }
    }
    let run = |prog: &str, args: &[String]| -> Result<(bool, String)> {
        let out = std::process::Command::new(prog)
            .args(args)
            .env("DEBIAN_FRONTEND", "noninteractive")
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| HelperError::Command(format!("{prog}: {e}")))?;
        Ok((out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))))
    };
    if add_repository {
        let script = root.join(PGDG_APT_SCRIPT);
        let (ok, out) = run(&script.to_string_lossy(), &["-y".to_string()])?;
        if !ok {
            let tail: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
            return Err(HelperError::Command(format!("adding the PostgreSQL apt repository failed:
{}", tail[tail.len().saturating_sub(6)..].join("
"))));
        }
    }
    let (prog, args) = pm.install_argv(&pkg);
    let (mut ok, mut out) = run(prog, &args)?;
    if !ok && pm == PkgManager::Apt && apt_not_found(&out) {
        let _ = run("/usr/bin/apt-get", &["-o".into(), "DPkg::Lock::Timeout=120".into(), "update".into()])?;
        (ok, out) = run(prog, &args)?;
    }
    if ok {
        return Ok(format!("installed {pkg}"));
    }
    let missing = apt_not_found(&out) || out.contains("No match for argument") || out.contains("target not found") || out.contains("not found in package names");
    let tail: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = tail[tail.len().saturating_sub(6)..].join("\n");
    Err(HelperError::Command(if pm == PkgManager::Pacman && pacman_stale_sync(&out) {
        // Arch has no partial upgrades (pacman -Sy <pkg>), so the fix is the user's full -Syu.
        format!("installing {pkg} failed: the package lists are out of date. Run sudo pacman -Syu, then try again.
{tail}")
    } else if missing && !add_repository && pgdg_offerable(pm, root) {
        format!("no-package-repo: {}", pm.missing_hint(&pkg, major))
    } else if missing {
        format!("no-package: {}", pm.missing_hint(&pkg, major))
    } else {
        format!("installing {pkg} failed:\n{tail}")
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn pacman_stale_sync_is_told_apart() {
        assert!(pacman_stale_sync("error: failed retrieving file 'postgresql-pgvector-0.8.0-1-x86_64.pkg.tar.zst' from mirror : The requested URL returned error: 404
warning: failed to retrieve some files"));
        assert!(!pacman_stale_sync("error: target not found: postgresql-pgvector"));
    }

    #[test]
    fn package_names_and_commands_follow_the_manager() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(PkgManager::detect_in(d.path()), None);
        std::fs::create_dir_all(d.path().join("usr/bin")).unwrap();
        std::fs::write(d.path().join("usr/bin/dnf"), "").unwrap();
        assert_eq!(PkgManager::detect_in(d.path()), Some(PkgManager::Dnf));
        std::fs::write(d.path().join("usr/bin/apt-get"), "").unwrap();
        assert_eq!(PkgManager::detect_in(d.path()), Some(PkgManager::Apt));

        assert_eq!(PkgManager::Apt.package("16", d.path()), "postgresql-16-pgvector");
        assert_eq!(PkgManager::Dnf.package("16", d.path()), "pgvector");
        assert!(PkgManager::Dnf.single_version("16", d.path()) && !PkgManager::Apt.single_version("16", d.path()));
        std::fs::create_dir_all(d.path().join("usr/pgsql-16")).unwrap();
        assert_eq!(PkgManager::Dnf.package("16", d.path()), "pgvector_16");
        assert!(!PkgManager::Dnf.single_version("16", d.path()));
        assert_eq!(PkgManager::Pacman.package("17", d.path()), "pgvector");
        assert_eq!(PkgManager::Zypper.package("17", d.path()), "postgresql17-pgvector");

        let (prog, args) = PkgManager::Apt.install_argv("postgresql-16-pgvector");
        assert_eq!(prog, "/usr/bin/apt-get");
        assert_eq!(args.last().map(String::as_str), Some("postgresql-16-pgvector"));
        assert!(args.contains(&"-y".to_string()));
        assert_eq!(PkgManager::Pacman.install_argv("pgvector").1, ["-S", "--noconfirm", "--needed", "pgvector"]);
    }

    #[test]
    fn only_a_plain_major_is_accepted() {
        for ok in ["10", "16", "18", "100"] {
            assert!(validate_pg_major(ok).is_ok(), "{ok}");
        }
        for bad in ["", "9", "016", "16.4", "16;rm", "1600", "-1", "16 x"] {
            assert!(validate_pg_major(bad).is_err(), "{bad}");
        }
        assert_eq!(postgres_major("postgres (PostgreSQL) 16.9").as_deref(), Some("16"));
        assert_eq!(postgres_major("postgres (PostgreSQL) 18beta1").as_deref(), Some("18"));
        assert_eq!(postgres_major("nothing here"), None);
        assert!(PkgManager::Apt.missing_hint("postgresql-15-pgvector", "15").contains("apt.postgresql.org.sh"));
        let d = tempfile::tempdir().unwrap();
        assert!(!pgdg_offerable(PkgManager::Apt, d.path()));
        std::fs::create_dir_all(d.path().join("usr/share/postgresql-common/pgdg")).unwrap();
        std::fs::write(d.path().join(PGDG_APT_SCRIPT), "").unwrap();
        assert!(pgdg_offerable(PkgManager::Apt, d.path()) && !pgdg_offerable(PkgManager::Dnf, d.path()));
        assert!(apt_not_found("E: Unable to locate package postgresql-14-pgvector"));
    }
}
