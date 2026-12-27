//! root@127.0.0.1 for a MySQL/MariaDB data folder that lacks it (ERROR 1130, "Host '127.0.0.1' is
//! not allowed to connect"). EnvKit makes the account when it sets a folder up; one that came from
//! another tool, or lost it, has root@localhost alone, and my.ini's `skip-name-resolve` keeps
//! 127.0.0.1 from counting as localhost. Apps log in over TCP everywhere, and on Windows EnvKit's
//! own tools do too.
//!
//! - Linux and macOS: EnvKit is root@localhost through the socket, so [`ensure`] adds the account
//!   to the running server before a new project's database is made.
//! - Windows: nothing can log in, so [`ask`] leaves a note and the next start runs the same
//!   statements through `--init-file` ([`start_args`]). One try per data folder: the note is
//!   marked before the server starts, so a start that fails is not given the file again.
//!
//! The new account is a copy of root@localhost's login ([`repair_sql`]): never a passwordless one
//! next to a root that has a password, never more rights than that account has, and only for this
//! computer's addresses.

use std::path::{Path, PathBuf};

use crate::base::paths::DataDir;
use crate::databases::db;
use crate::settings::config::Ports;

/// The statements file of a start that repairs, in the install folder (like oracle_mysql's).
const SQL_FILE: &str = ".envkit-root-tcp.sql";
const TRIED: &str = "tried\n";

/// Adds root@127.0.0.1 and root@::1 where missing, one statement a line (an init file's format).
/// Does nothing when root@localhost isn't a full administrator, logs in through a plugin other
/// than the two password ones, or its password can't be read there (MariaDB before 10.4 keeps it
/// in another column, and an empty one would be copied).
pub(crate) fn repair_sql() -> String {
    let one = |host: &str| {
        let missing = format!("(SELECT COUNT(*) FROM mysql.user o WHERE o.User = 'root' AND o.Host = '{host}')");
        format!(
            "SET @envkit_sql = IFNULL((SELECT CONCAT('CREATE USER ''root''@''{host}'' IDENTIFIED WITH ', IF(u.plugin = '', 'mysql_native_password', u.plugin), ' AS ', \
IF(u.authentication_string = '' OR u.plugin <> 'caching_sha2_password', QUOTE(u.authentication_string), CONCAT('0x', HEX(u.authentication_string)))) \
FROM mysql.user u WHERE u.User = 'root' AND u.Host = 'localhost' AND u.Super_priv = 'Y' AND u.Grant_priv = 'Y' \
AND ((u.plugin IN ('', 'mysql_native_password') AND (u.authentication_string = '' OR u.authentication_string LIKE '*%')) OR u.plugin = 'caching_sha2_password') \
AND ((SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = 'mysql' AND TABLE_NAME = 'user' AND COLUMN_NAME = 'Password') = 0 \
OR (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'mysql' AND TABLE_NAME = 'global_priv') = 1) \
AND {missing} = 0), 'DO 0');\n\
PREPARE envkit_stmt FROM @envkit_sql;\n\
EXECUTE envkit_stmt;\n\
SET @envkit_sql = IF(@envkit_sql <> 'DO 0' AND {missing} = 1, 'GRANT ALL PRIVILEGES ON *.* TO ''root''@''{host}'' WITH GRANT OPTION', 'DO 0');\n\
PREPARE envkit_stmt FROM @envkit_sql;\n\
EXECUTE envkit_stmt;\n"
        )
    };
    format!("{}{}", one("127.0.0.1"), one("::1"))
}

fn note(data: &DataDir, port: u16) -> PathBuf {
    data.run().join(format!("mysql-root-tcp-{port}"))
}

/// Asks the next start of the server on `port` to add the account. False when that start would not
/// (it was tried already, or the note can't be written): the user gets the steps instead.
pub(crate) fn ask(data: &DataDir, port: u16) -> bool {
    let note = note(data, port);
    match std::fs::read_to_string(&note) {
        Ok(t) => !t.starts_with(TRIED),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::write(&note, "asked\n").is_ok(),
        Err(_) => false,
    }
}

/// The extra argument of a start that was asked to add the account. `ini`: my.ini's text; one that
/// names an init file of the user's own keeps it, since the server takes only one.
pub(crate) fn start_args(data: &DataDir, port: u16, root: &Path, datadir: &Path, ini: &str) -> Option<String> {
    let file = root.join(SQL_FILE);
    let _ = std::fs::remove_file(&file);
    let note = note(data, port);
    let text = std::fs::read_to_string(&note).ok()?;
    let tried = format!("{TRIED}{}", datadir.display());
    if text.starts_with(TRIED) {
        // Another version or folder on this port gets its own try.
        if text != tried {
            let _ = std::fs::remove_file(&note);
        }
        return None;
    }
    std::fs::write(&note, tried).ok()?;
    if crate::databases::mysql_ini::names_init_file(ini) {
        return None;
    }
    if let Err(e) = std::fs::write(&file, repair_sql()) {
        tracing::warn!("{}: {e}; root@127.0.0.1 is not added", file.display());
        return None;
    }
    Some(format!("--init-file={}", file.display()))
}

/// Before an app that logs in as root over TCP gets a database: checks that login, and adds the
/// account through EnvKit's socket when the server refuses it with ERROR 1130. Any other answer is
/// left to the steps that follow. On Windows EnvKit's own login is the same one ([`ask`]).
pub fn ensure(data: &DataDir, ports: &Ports) -> Result<(), String> {
    if cfg!(windows) || db::mysql_on(ports.mysql) == db::MysqlOn::Unknown {
        return Ok(());
    }
    if refusal(data, ports).is_none() {
        return Ok(());
    }
    // The socket's server must be the one on the port.
    let port = db::sql(data, ports, "mariadb", None, "SELECT @@port")?;
    if port.trim() == ports.mysql.to_string() {
        if let Err(e) = db::sql(data, ports, "mariadb", None, &repair_sql()) {
            tracing::warn!("root@127.0.0.1 is not added: {e}");
        }
    }
    match refusal(data, ports) {
        Some(said) => Err(still_refused(&said)),
        None => Ok(()),
    }
}

/// The server's words when it refuses root from 127.0.0.1 with ERROR 1130; None for any other answer.
fn refusal(data: &DataDir, ports: &Ports) -> Option<String> {
    let mut cmd = crate::base::process::std_command(db::tool_on(data, ports, "mariadb", "client").ok()?);
    cmd.args(["--no-defaults", "-u", "root", "--protocol=TCP", "-h", "127.0.0.1", "-P", &ports.mysql.to_string(), "--connect-timeout=5", "-N", "-B", "-e", "SELECT 1"]);
    db::root_env(&mut cmd, "mariadb", ports);
    let out = crate::base::process::output_within(cmd, std::time::Duration::from_secs(15)).ok()?;
    let said = db::strip_client_noise(&db::redact(String::from_utf8_lossy(&out.stderr).trim(), ports.mysql));
    (!out.status.success() && db::loopback_host_refused(&said)).then_some(said)
}

fn still_refused(said: &str) -> String {
    format!(
        "MySQL refuses root from 127.0.0.1, which is how the app logs in: this data folder has a root account for localhost only, and EnvKit couldn't add the missing one. \
Add it in a SQL client, then try again: CREATE USER 'root'@'127.0.0.1' IDENTIFIED BY '' (or root's password); GRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION; MySQL said: {said}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_a_copy_of_localhosts_and_only_for_this_computer() {
        let sql = repair_sql();
        assert_eq!(sql.lines().count(), 12, "one statement a line: {sql}");
        assert!(sql.lines().all(|l| l.ends_with(';')));
        assert!(sql.contains("''root''@''127.0.0.1''") && sql.contains("''root''@''::1''") && !sql.contains("''%''"));
        assert!(!sql.contains("IDENTIFIED BY"), "never a password of its own, empty or not");
        assert!(sql.is_ascii() && !sql.contains('"'), "valid under ANSI_QUOTES");
    }

    #[test]
    fn a_start_repairs_once_per_data_folder() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let root = d.path().join("mysql");
        std::fs::create_dir_all(data.run()).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let (one, two) = (root.join("data"), root.join("other"));
        let args = |dir: &Path| start_args(&data, 3306, &root, dir, "[mysqld]\nskip-name-resolve\n");
        assert_eq!(args(&one), None, "nobody asked");

        assert!(ask(&data, 3306) && ask(&data, 3306));
        assert_eq!(start_args(&data, 3307, &root, &one, ""), None, "another server's start");
        assert_eq!(args(&one), Some(format!("--init-file={}", root.join(SQL_FILE).display())));
        assert_eq!(std::fs::read_to_string(root.join(SQL_FILE)).unwrap(), repair_sql());

        // Still refused afterwards: the steps, not the same promise again.
        assert!(!ask(&data, 3306));
        assert_eq!(args(&one), None);
        assert!(!root.join(SQL_FILE).exists());
        // Another data folder on the port has its own try.
        assert_eq!(args(&two), None);
        assert!(ask(&data, 3306) && args(&two).is_some());
    }

    #[test]
    fn an_init_file_of_the_users_own_stays() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        std::fs::create_dir_all(data.run()).unwrap();
        assert!(ask(&data, 3306));
        assert_eq!(start_args(&data, 3306, d.path(), &d.path().join("data"), "[mysqld]\ninit_file=C:/mine.sql\n"), None);
        assert!(!ask(&data, 3306), "and the user gets the steps");
    }
}
