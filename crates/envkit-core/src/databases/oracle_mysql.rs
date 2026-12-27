//! Oracle MySQL (8.x/9.x) as a version of the `mysql` service, next to MariaDB (Electron's
//! MYSQL_ORACLE_VERSIONS, services/mysql.ts `runInitialize` + `grantRemoteRoot`). macOS and Windows
//! only: Linux runs the distribution's MariaDB and its catalog has no `mysql` entries.
//!
//! - Setup: no mariadb-install-db ships with it; its data folder is made by
//!   `mysqld --initialize-insecure` (root with an empty password, as in the Electron app), only
//!   while the folder is missing. That creates `root@localhost` alone, and EnvKit (Windows) and
//!   apps connect as root over TCP, which my.ini's `skip-name-resolve` turns into
//!   root@127.0.0.1: "Host '127.0.0.1' is not allowed" (ERROR 1130). Electron fixes it with a
//!   second one-shot server and an `--init-file` ending in SHUTDOWN; here the grants go in
//!   the initialising run's own `--init-file`, so no second server (and no socket) is involved.
//!   Only this computer's addresses get one: the server listens on loopback, so a passwordless
//!   `root@'%'` would serve nobody but a stranger, the day the server listens on more.
//! - X Plugin: MySQL 8+ also listens on 33060 (and `/tmp/mysqlx.sock`), which two versions, or
//!   another MySQL on the machine, would fight over. It follows Electron's rule, port × 10
//!   (3306 → 33060); a port above 6553 has no ×10, and then the plugin is turned off instead of
//!   falling back to 33060. Its own bind address is `*` by default, whatever `bind-address` says,
//!   so it is told to listen on loopback. These go on the command line, where they win over a
//!   my.ini of any age, and MariaDB's my.ini and arguments stay exactly as they were.

use std::path::Path;

/// Root over TCP from this computer, for a new data folder (the initialising run stops on its own).
pub const ROOT_TCP_GRANT_SQL: &str = "CREATE USER IF NOT EXISTS 'root'@'127.0.0.1' IDENTIFIED BY '';\n\
GRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION;\n\
CREATE USER IF NOT EXISTS 'root'@'::1' IDENTIFIED BY '';\n\
GRANT ALL PRIVILEGES ON *.* TO 'root'@'::1' WITH GRANT OPTION;\n\
FLUSH PRIVILEGES;\n";

/// The grant file, in the install folder (never the data folder: `--initialize` refuses a data
/// folder with anything in it).
const GRANT_FILE: &str = ".envkit-grant-root.sql";

/// Is this version of the downloaded `mysql` service Oracle MySQL (not MariaDB)? Only a
/// downloaded install counts (`downloaded`: the manifest has a catalog id), so Linux, whose
/// distribution server may be named `/usr/sbin/mysqld`, never takes this path.
pub fn applies(downloaded: bool, version: Option<&str>) -> bool {
    downloaded && version.is_some_and(|v| !crate::databases::mysql_instances::is_mariadb(v))
}

/// The arguments of the initialising run.
pub fn initialize_args(root: &Path, datadir: &Path, grant_file: &Path) -> Vec<String> {
    vec![
        "--no-defaults".into(),
        format!("--basedir={}", root.display()),
        format!("--datadir={}", datadir.display()),
        "--initialize-insecure".into(),
        format!("--init-file={}", grant_file.display()),
    ]
}

/// Makes `datadir` with `mysqld --initialize-insecure` (plus the TCP root grants) when it is
/// missing. An existing folder is never touched, whatever it holds. A failed run leaves nothing
/// behind, so the next start tries again from scratch.
pub fn initialize_if_missing(mysqld: &Path, root: &Path, datadir: &Path) -> Result<(), String> {
    initialize_if_missing_within(mysqld, root, datadir, crate::settings::manifest::SETUP_TIMEOUT)
}

/// [`initialize_if_missing`] with the run's deadline given (tests).
pub fn initialize_if_missing_within(mysqld: &Path, root: &Path, datadir: &Path, timeout: std::time::Duration) -> Result<(), String> {
    if datadir.exists() {
        return Ok(());
    }
    if let Some(parent) = datadir.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let grant = root.join(GRANT_FILE);
    std::fs::write(&grant, ROOT_TCP_GRANT_SQL).map_err(|e| format!("{}: {e}", grant.display()))?;
    let mut cmd = crate::base::process::std_command(mysqld);
    cmd.args(initialize_args(root, datadir, &grant));
    if let Some(dir) = mysqld.parent() {
        cmd.current_dir(dir);
    }
    let out = crate::base::process::output_within(cmd, timeout);
    let _ = std::fs::remove_file(&grant);
    let out = match out {
        Ok(out) => out,
        Err(crate::base::process::SetupError::Spawn(e)) => return Err(crate::base::process::spawn_failure(mysqld, &e)),
        Err(crate::base::process::SetupError::TimedOut) => {
            // Ended half-way: the folder it was making is not a data folder yet (it did not exist
            // before this run), so the next start begins again from nothing.
            let _ = std::fs::remove_dir_all(datadir);
            return Err(format!(
                "MySQL data directory initialization did not finish within {}s and was stopped ({}). Start it again; if it keeps happening, an antivirus or a slow disk may be holding it up.",
                timeout.as_secs(),
                mysqld.display()
            ));
        }
    };
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(datadir);
        let text = format!("{}\n{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
        let tail: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(5)..].join("\n");
        return Err(format!("MySQL data directory initialization failed ({}): {tail}", out.status));
    }
    Ok(())
}

/// Keeps the X Plugin on this computer.
pub const X_LOOPBACK: &str = "--loose-mysqlx-bind-address=127.0.0.1";

/// Is `program` a mysqld that is not MariaDB under its old name (a link to mariadbd)? A Linux
/// distribution's MySQL has the X Plugin too.
pub fn is_mysqld(program: &Path) -> bool {
    let real = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    cfg!(target_os = "linux") && real.file_stem().is_some_and(|n| n == "mysqld")
}

/// The X Plugin's place for a server on `port` (see the module docs). `x_socket`: the unix socket
/// it gets (None on Windows, where it has none).
pub fn x_plugin_args(port: u16, x_socket: Option<&Path>) -> Vec<String> {
    let mut a = match u16::try_from(u32::from(port) * 10) {
        Ok(x) => vec![format!("--loose-mysqlx-port={x}"), X_LOOPBACK.to_string()],
        Err(_) => vec!["--loose-mysqlx=0".to_string()],
    };
    if let Some(s) = x_socket {
        a.push(format!("--loose-mysqlx-socket={}", s.display()));
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_downloaded_oracle_version_takes_this_path() {
        assert!(applies(true, Some("8.4.11")) && applies(true, Some("9.7.2")) && applies(true, Some("5.7.44")));
        assert!(!applies(true, Some("11.8.9")) && !applies(true, Some("10.11.19")));
        assert!(!applies(false, Some("8.0.40")), "the distribution's server (Linux) never does");
        assert!(!applies(true, None));
    }

    #[test]
    fn the_x_plugin_follows_the_port_or_is_turned_off() {
        assert_eq!(x_plugin_args(3306, None), ["--loose-mysqlx-port=33060", X_LOOPBACK]);
        assert_eq!(x_plugin_args(3307, Some(Path::new("/d/run/mysqlx-8.4.11.sock"))), ["--loose-mysqlx-port=33070", X_LOOPBACK, "--loose-mysqlx-socket=/d/run/mysqlx-8.4.11.sock"]);
        assert_eq!(x_plugin_args(6553, None), ["--loose-mysqlx-port=65530", X_LOOPBACK]);
        assert_eq!(x_plugin_args(6554, None), ["--loose-mysqlx=0"], "never the default 33060");
    }

    #[test]
    fn grants_cover_tcp_root_and_never_shut_down() {
        assert!(!ROOT_TCP_GRANT_SQL.contains("'%'"), "no root from another computer");
        for host in ["'127.0.0.1'", "'::1'"] {
            assert!(ROOT_TCP_GRANT_SQL.contains(&format!("'root'@{host} IDENTIFIED BY ''")), "{host}");
        }
        assert!(!ROOT_TCP_GRANT_SQL.contains("SHUTDOWN"));
        let a = initialize_args(Path::new("/i"), Path::new("/i/data"), Path::new("/i/.envkit-grant-root.sql"));
        assert_eq!(a[0], "--no-defaults");
        assert!(a.contains(&"--initialize-insecure".to_string()) && a.contains(&"--init-file=/i/.envkit-grant-root.sql".to_string()));
    }

    #[test]
    fn an_existing_data_folder_is_never_initialised() {
        let d = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let data = d.path().join("data");
        std::fs::create_dir_all(data.join("shop")).unwrap_or_else(|e| panic!("{e}"));
        // The program does not even exist: an existing folder returns before running anything.
        initialize_if_missing(&d.path().join("bin/mysqld"), d.path(), &data).unwrap_or_else(|e| panic!("{e}"));
        assert!(data.join("shop").is_dir());
        let err = initialize_if_missing(&d.path().join("bin/mysqld"), d.path(), &d.path().join("new")).unwrap_err();
        assert!(!d.path().join("new").exists() && !d.path().join(GRANT_FILE).exists(), "{err}");
    }
}
