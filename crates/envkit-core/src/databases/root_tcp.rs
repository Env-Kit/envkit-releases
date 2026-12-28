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
use std::time::Duration;

use crate::base::atomic::write_atomic;
use crate::base::paths::DataDir;
use crate::databases::db;
use crate::settings::config::Ports;

/// The statements file of a start that repairs, in the install folder (like oracle_mysql's).
const SQL_FILE: &str = ".envkit-root-tcp.sql";
const TRIED: &str = "tried\n";

/// Adds root@127.0.0.1 and root@::1 where missing, one statement a line (an init file's format).
/// Each gets the rights root@localhost has, by name, and no others. Does nothing when
/// root@localhost isn't an administrator, is restricted in a way the copy would not be (locked,
/// expired, TLS only, a limit, a schema taken away), logs in through a plugin other than the two
/// password ones, or its password can't be read there (MariaDB before 10.4 keeps it in another
/// column, and an empty one would be copied).
pub(crate) fn repair_sql() -> String {
    // The restrictions are columns that differ between versions, so the check is put together from
    // the ones this server has. MariaDB's lock and password lifetime are only in global_priv.
    let eligible = "SET SESSION group_concat_max_len = 65535;\n\
SET @envkit_ok = 0, @envkit_if = (SELECT GROUP_CONCAT(CASE LOWER(COLUMN_NAME) \
WHEN 'account_locked' THEN ' AND u.account_locked = ''N''' \
WHEN 'password_expired' THEN ' AND u.password_expired = ''N''' \
WHEN 'password_lifetime' THEN ' AND IFNULL(u.password_lifetime, @@global.default_password_lifetime) = 0' \
WHEN 'user_attributes' THEN ' AND u.User_attributes IS NULL' \
WHEN 'ssl_type' THEN ' AND u.ssl_type = ''''' \
WHEN 'max_questions' THEN ' AND u.max_questions = 0' \
WHEN 'max_updates' THEN ' AND u.max_updates = 0' \
WHEN 'max_connections' THEN ' AND u.max_connections = 0' \
WHEN 'max_user_connections' THEN ' AND u.max_user_connections = 0' \
WHEN 'max_statement_time' THEN ' AND u.max_statement_time = 0' END SEPARATOR '') \
FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = 'mysql' AND TABLE_NAME = 'user');\n\
SET @envkit_if = CONCAT(@envkit_if, IF((SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'mysql' AND TABLE_NAME = 'global_priv') = 0, '', \
' AND (SELECT COUNT(*) FROM mysql.global_priv g WHERE g.User = ''root'' AND g.Host = ''localhost'' AND REPLACE(g.Priv, '' '', '''') REGEXP ''account_locked.:true|password_lifetime.:[1-9]'') = 0 \
AND (@@global.default_password_lifetime = 0 OR (SELECT COUNT(*) FROM mysql.global_priv g WHERE g.User = ''root'' AND g.Host = ''localhost'' AND REPLACE(g.Priv, '' '', '''') REGEXP ''password_lifetime.:0'') = 1)'));\n\
SET @envkit_sql = IFNULL(CONCAT('SELECT COUNT(*) INTO @envkit_ok FROM mysql.user u WHERE u.User = ''root'' AND u.Host = ''localhost'' AND u.Super_priv = ''Y'' AND u.Grant_priv = ''Y''', @envkit_if), 'DO 0');\n\
PREPARE envkit_stmt FROM @envkit_sql;\n\
EXECUTE envkit_stmt;\n\
SET @envkit_rights = (SELECT GROUP_CONCAT(PRIVILEGE_TYPE SEPARATOR ', ') FROM information_schema.USER_PRIVILEGES WHERE GRANTEE = '''root''@''localhost''' AND IS_GRANTABLE = 'YES');\n";
    let one = |host: &str| {
        let missing = format!("(SELECT COUNT(*) FROM mysql.user o WHERE o.User = 'root' AND o.Host = '{host}')");
        format!(
            "SET @envkit_sql = IFNULL((SELECT CONCAT('CREATE USER ''root''@''{host}'' IDENTIFIED WITH ', IF(u.plugin = '', 'mysql_native_password', u.plugin), ' AS ', \
IF(u.authentication_string = '' OR u.plugin <> 'caching_sha2_password', QUOTE(u.authentication_string), CONCAT('0x', HEX(u.authentication_string)))) \
FROM mysql.user u WHERE u.User = 'root' AND u.Host = 'localhost' AND @envkit_ok = 1 AND @envkit_rights IS NOT NULL \
AND ((u.plugin IN ('', 'mysql_native_password') AND (u.authentication_string = '' OR u.authentication_string LIKE '*%')) OR u.plugin = 'caching_sha2_password') \
AND ((SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = 'mysql' AND TABLE_NAME = 'user' AND COLUMN_NAME = 'Password') = 0 \
OR (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'mysql' AND TABLE_NAME = 'global_priv') = 1) \
AND {missing} = 0), 'DO 0');\n\
PREPARE envkit_stmt FROM @envkit_sql;\n\
EXECUTE envkit_stmt;\n\
SET @envkit_sql = IF(@envkit_sql <> 'DO 0' AND {missing} = 1, CONCAT('GRANT ', @envkit_rights, ' ON *.* TO ''root''@''{host}'' WITH GRANT OPTION'), 'DO 0');\n\
PREPARE envkit_stmt FROM @envkit_sql;\n\
EXECUTE envkit_stmt;\n"
        )
    };
    format!("{eligible}{}{}", one("127.0.0.1"), one("::1"))
}

fn note(data: &DataDir, port: u16) -> PathBuf {
    data.run().join(format!("mysql-root-tcp-{port}"))
}

/// The data folders that had their try, one a line.
fn history(data: &DataDir) -> PathBuf {
    data.run().join("mysql-root-tcp-tried")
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
    // The main server and an extra version may start at the same moment.
    static HISTORY: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    let asked = std::fs::read_to_string(&note).is_ok_and(|t| !t.starts_with(TRIED));
    let folder = datadir.display().to_string();
    let tried = match std::fs::read_to_string(history(data)) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(e) => {
            tracing::warn!("{}: {e}; root@127.0.0.1 is not added", history(data).display());
            None
        }
    };
    if !asked && tried.as_ref().is_some_and(|t| t.lines().all(|l| l != folder)) {
        // Another version or folder had its try on this port; this one still has its own.
        let _ = std::fs::remove_file(&note);
        return None;
    }
    // Before anything that can fail: from here on a refusal gets the steps, not the same promise.
    write_atomic(&note, TRIED.as_bytes()).ok()?;
    let tried = tried?;
    if tried.lines().any(|l| l == folder) {
        return None;
    }
    if let Err(e) = write_atomic(&history(data), format!("{tried}{folder}\n").as_bytes()) {
        tracing::warn!("{}: {e}; root@127.0.0.1 is not added", history(data).display());
        return None;
    }
    if crate::databases::mysql_ini::names_init_file(ini) {
        return None;
    }
    if let Err(e) = std::fs::write(&file, repair_sql()) {
        tracing::warn!("{}: {e}; root@127.0.0.1 is not added", file.display());
        return None;
    }
    Some(format!("--init-file={}", file.display()))
}

/// What a login as root from 127.0.0.1 gave.
enum Login {
    Works,
    /// ERROR 1130, in the server's words.
    Refused(String),
    /// Any other answer.
    Other(String),
    /// None: no connection, none in time, or the client could not run.
    Unknown(String),
}

/// Before an app that logs in as root over TCP gets a database: checks that login, and adds the
/// account through EnvKit's socket when the server refuses it with ERROR 1130. Any other answer is
/// left to the steps that follow; no answer is an error. On Windows EnvKit's own login is the same one ([`ask`]).
pub fn ensure(data: &DataDir, ports: &Ports) -> Result<(), String> {
    if cfg!(windows) || db::mysql_on(ports.mysql) == db::MysqlOn::Unknown {
        return Ok(());
    }
    let said = match login(data, ports) {
        Login::Refused(said) => said,
        Login::Works | Login::Other(_) => return Ok(()),
        Login::Unknown(why) => return Err(format!("EnvKit couldn't check that root can log in to MySQL from 127.0.0.1, which is how the app logs in: {why}. Try again, or restart MySQL in Services first.")),
    };
    // The socket's server must be the one that answered on 127.0.0.1.
    let listens = by_socket(data, ports, "SELECT @@port, @@skip_networking, IFNULL(@@bind_address, '*'), VERSION()")?;
    if !answers_loopback(&listens, ports.mysql) {
        return Err(still_refused(&said));
    }
    if let Err(e) = by_socket(data, ports, &repair_sql()) {
        tracing::warn!("root@127.0.0.1 is not added: {e}");
    }
    match login(data, ports) {
        Login::Works => Ok(()),
        Login::Refused(said) => Err(still_refused(&said)),
        Login::Other(said) | Login::Unknown(said) => Err(format!("MySQL refused root from 127.0.0.1, which is how the app logs in. EnvKit tried to add the missing account and couldn't check that it works: {said}")),
    }
}

/// Whether a server that says this (port, skip_networking, bind_address, version) is the one on
/// 127.0.0.1:`port`. MySQL 8 takes a list of addresses, and its `::` is IPv4 too; MariaDB's is not.
fn answers_loopback(listens: &str, port: u16) -> bool {
    let f: Vec<&str> = listens.trim_end_matches(['\r', '\n']).split('\t').collect();
    let [on, "0", bind, version] = f[..] else { return false };
    let mariadb = version.to_ascii_lowercase().contains("mariadb");
    on == port.to_string() && bind.split(',').any(|a| matches!(a.trim(), "" | "*" | "0.0.0.0" | "127.0.0.1" | "localhost") || (a.trim() == "::" && !mariadb))
}

/// The client's own errors for a connection it didn't get or lost (its `--connect-timeout` too),
/// as opposed to a server's answer.
fn no_connection(said: &str) -> bool {
    ["2002", "2003", "2005", "2006", "2013", "2055"].iter().any(|n| said.lines().any(|l| l.starts_with(&format!("ERROR {n} "))))
}

/// Runs the client with `args` for at most `limit`. Outer error: it gave no answer; inner: what it
/// said when it failed.
fn client(data: &DataDir, ports: &Ports, args: &[String], limit: Duration) -> Result<Result<String, String>, String> {
    use crate::base::process::{output_within, std_command, SetupError};
    let program = db::tool_on(data, ports, "mariadb", "client")?;
    let mut cmd = std_command(&program);
    cmd.args(args);
    db::root_env(&mut cmd, "mariadb", ports);
    let out = output_within(cmd, limit).map_err(|e| match e {
        SetupError::Spawn(e) => db::client_not_started(&program, &e),
        SetupError::TimedOut => format!("no answer within {} seconds", limit.as_secs()),
    })?;
    if out.status.success() {
        return Ok(Ok(String::from_utf8_lossy(&out.stdout).into_owned()));
    }
    Ok(Err(db::strip_client_noise(&db::redact(String::from_utf8_lossy(&out.stderr).trim(), ports.mysql))))
}

fn by_socket(data: &DataDir, ports: &Ports, sql: &str) -> Result<String, String> {
    let mut args = db::conn_args(data, ports, "mariadb", None);
    args.extend(["--connect-timeout=5", "-N", "-B", "-e", sql].map(String::from));
    client(data, ports, &args, Duration::from_secs(30))?
}

fn login(data: &DataDir, ports: &Ports) -> Login {
    let port = ports.mysql.to_string();
    let args = ["--no-defaults", "-u", "root", "--protocol=TCP", "-h", "127.0.0.1", "-P", &port, "--connect-timeout=5", "-N", "-B", "-e", "SELECT 1"].map(String::from);
    match client(data, ports, &args, Duration::from_secs(15)) {
        Ok(Ok(_)) => Login::Works,
        Ok(Err(said)) if db::loopback_host_refused(&said) => Login::Refused(said),
        Ok(Err(said)) if no_connection(&said) => Login::Unknown(said),
        Ok(Err(said)) => Login::Other(said),
        Err(why) => Login::Unknown(why),
    }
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
        assert_eq!(sql.lines().count(), 19, "one statement a line: {sql}");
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
        // And back on the first one: its try stays used.
        assert_eq!(args(&one), None);
        assert!(!ask(&data, 3306));
        assert_eq!(args(&one), None);
    }

    #[test]
    fn a_history_that_cannot_be_kept_means_the_steps() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        // A folder in its place: neither read nor written.
        std::fs::create_dir_all(history(&data)).unwrap();
        assert!(ask(&data, 3306));
        assert_eq!(start_args(&data, 3306, d.path(), &d.path().join("data"), ""), None);
        assert!(!ask(&data, 3306), "not the same promise again");
    }

    #[test]
    fn only_the_server_that_answers_on_loopback_is_repaired() {
        for bind in ["*", "", "0.0.0.0", "::", "127.0.0.1", "localhost", "192.168.1.5,127.0.0.1"] {
            assert!(answers_loopback(&format!("3306\t0\t{bind}\t8.4.3\n"), 3306), "{bind}");
        }
        for said in ["3307\t0\t*\t8.4.3\n", "3306\t1\t*\t8.4.3\n", "3306\t0\t192.168.1.5\t8.4.3\n", "3306\t0\t::1\t8.4.3\n", "3306\n", ""] {
            assert!(!answers_loopback(said, 3306), "{said:?}");
        }
        // MariaDB 10.6 and 11.8 with bind-address=:: refuse 127.0.0.1.
        assert!(!answers_loopback("3306\t0\t::\t11.8.10-MariaDB\n", 3306));
        assert!(answers_loopback("3306\t0\t*\t11.8.10-MariaDB\n", 3306));
    }

    #[test]
    fn a_connection_that_failed_is_not_an_answer() {
        for said in ["ERROR 2003 (HY000): Can't connect to MySQL server on '127.0.0.1:3306' (110)", "ERROR 2002 (HY000): Can't connect to server on '127.0.0.1' (115)", "ERROR 2013 (HY000): Lost connection to MySQL server at 'reading initial communication packet', system error: 110"] {
            assert!(no_connection(said), "{said}");
        }
        for said in ["ERROR 1045 (28000): Access denied for user 'root'@'127.0.0.1' (using password: NO)", "ERROR 1130 (HY000): Host '127.0.0.1' is not allowed to connect to this MySQL server", "ERROR 2059 (HY000): Authentication plugin 'x' cannot be loaded"] {
            assert!(!no_connection(said), "{said}");
        }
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
