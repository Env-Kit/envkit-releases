//! Reading WampServer's databases for the import, following the Electron app's
//! `src/engine/wamp-db.ts` (dump side only — the import into EnvKit's server is
//! laragon-db's `importDumps`, unchanged). Works like `xampp_db.rs`, once per
//! engine: WampServer 3 often runs MySQL and MariaDB at the same time, each with
//! its own data dir and port.
//!
//! The one real difference from XAMPP is my.ini. WampServer keeps the server
//! options in a group named after its Windows service (`[wampmysqld64]`,
//! `[wampmariadb64]`), and mysqld reads that group only when it runs AS that
//! service. EnvKit's temp server runs from the command line, where
//! `--defaults-file=<wamp>\my.ini` would give it none of WampServer's settings
//! (InnoDB sizes, lc_messages_dir…). So the temp server gets a defaults file of
//! its own, written to the dump's temp dir: a `[mysqld]` group holding the
//! service group's lines, minus the ones the temp server sets itself (port,
//! socket, logs, pid file, tmpdir) and the binary log (never written for a read).
//! WampServer's my.ini is only read.
//!
//! Everything else is the XAMPP read-only temp server: `--innodb-read-only`,
//! pid file / error log / tmpdir in our temp dir, `--skip-grant-tables` on
//! MariaDB (127.0.0.1 only, for the length of the dump), a running WampServer
//! MySQL that lets root in is dumped live, and one that doesn't is refused
//! until the user stops it in the WampServer tray menu.

use crate::importing::wamp::{strip_trailing_comment, wamp_server_group, WampDbInfo, WampEngine};
use crate::importing::xampp::{njoin, read_text, DbEngineFamily};
use crate::importing::xampp_db::{
    find_running_server, DumpResult, DumpSourceOptions, MysqlPortOwner, XamppDbPlan, XamppDbRoute,
};

/// Keys the temp server sets on its own argv, or that would write files.
const DROPPED_KEYS: &[&str] = &[
    "port",
    "socket",
    "bind_address",
    "log_error",
    "pid_file",
    "tmpdir",
    "log_bin",
    "general_log",
    "general_log_file",
    "slow_query_log",
    "slow_query_log_file",
    "skip_grant_tables",
    "secure_file_priv",
    "shared_memory",
    "named_pipe",
    "enable_named_pipe",
];

/// `WAMP_ENGINE_LABEL[engine]`: `MySQL` / `MariaDB`.
pub fn wamp_engine_label(engine: WampEngine) -> &'static str {
    engine.label()
}

/// `^[a-z]:[\\/]` (any case): a Windows absolute path.
fn is_windows_abs(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// The temp server's defaults file: `[mysqld]` + the WampServer service
/// group's lines (see the module comment). `rebase` rewrites path values
/// (`basedir="c:/wamp64/bin/…"`) for an install that moved. Comments and
/// blank lines are dropped. CRLF line ends. Pure.
pub fn build_wamp_temp_defaults(
    my_ini_body: &str,
    engine: WampEngine,
    service_group: Option<&str>,
    rebase: &dyn Fn(&str) -> String,
) -> Option<String> {
    let group = wamp_server_group(my_ini_body, service_group, engine)?;
    let mut out = vec!["[mysqld]".to_string()];
    for raw in &group.lines {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        let eq = line.find('=');
        let key = eq.map_or(line, |i| &line[..i]).trim();
        if DROPPED_KEYS.contains(&key.to_lowercase().replace('-', "_").as_str()) {
            continue;
        }
        let Some(eq) = eq else {
            out.push(key.to_string());
            continue;
        };
        let raw_value = line[eq + 1..].trim();
        let mut value = match raw_value.strip_prefix('"').and_then(|r| r.find('"').map(|i| &r[..i])) {
            Some(quoted) => quoted.to_string(),
            None => strip_trailing_comment(raw_value).trim().to_string(),
        };
        // A Windows absolute path (`c:/wamp64/…`): point it at where WampServer is now.
        if is_windows_abs(&value) {
            value = rebase(&value).replace('\\', "/");
        }
        let needs_quotes = value.chars().any(|c| c.is_whitespace() || c == ';' || c == '#');
        out.push(if needs_quotes { format!("{key}=\"{value}\"") } else { format!("{key}={value}") });
    }
    Some(format!("{}\r\n", out.join("\r\n")))
}

fn defaults_path(db: &WampDbInfo, tmp_dir: &str) -> String {
    njoin(&[tmp_dir, &format!("wamp-{}.ini", db.engine.as_str())])
}

/// How the WampServer temp server is started (exported for tests).
pub fn wamp_dump_options(db: &WampDbInfo, tmp_dir: &str, defaults_file: Option<String>) -> DumpSourceOptions {
    let label = db.engine.label();
    let mut server_args = vec![
        "--innodb-read-only=1".to_string(),
        format!("--pid-file={}", njoin(&[tmp_dir, &format!("wamp-{}.pid", db.engine.as_str())])),
        format!("--tmpdir={tmp_dir}"),
        // MySQL 8 turns the binary log ON by default (WampServer's my.ini never
        // sets it): without this the read would write binlog files into
        // WampServer's data dir.
        "--skip-log-bin".to_string(),
        // Empty = no restriction. The copied group drops WampServer's value, and a
        // configured-but-missing directory stops mysqld from starting.
        "--secure-file-priv=".to_string(),
    ];
    if db.db.family == DbEngineFamily::Mariadb {
        server_args.push("--skip-grant-tables".into());
    }
    DumpSourceOptions {
        label: Some(format!("WampServer {label}")),
        // "Starting WampServer's MariaDB…", not "Starting WampServer MariaDB MySQL…".
        server_name: Some(format!("WampServer's {label}")),
        port: Some(db.port),
        defaults_file,
        server_args,
        start_failure_hint: Some(format!(
            "could not open WampServer's {label} read-only. Stop all services in the WampServer tray menu and retry. If it crashed or was closed abruptly last time, start and stop it there once first."
        )),
        ..Default::default()
    }
}

/// Write the temp server's defaults file for `db` into `tmp_dir`, or `None`
/// when this version has no my.ini / no server group, or the write failed (the
/// temp server then starts on mysqld's built-in defaults).
pub fn write_wamp_temp_defaults(db: &WampDbInfo, tmp_dir: &str, rebase: &dyn Fn(&str) -> String) -> Option<String> {
    let body = read_text(db.my_ini.as_deref()?)?;
    let defaults = build_wamp_temp_defaults(&body, db.engine, db.service_group.as_deref(), rebase)?;
    std::fs::create_dir_all(tmp_dir).ok()?;
    let file = defaults_path(db, tmp_dir);
    std::fs::write(&file, defaults).ok()?;
    Some(file)
}

/// Phase 1 for one WampServer engine: write the temp server's defaults file
/// (when this version has a my.ini) and dump every user database, leaving
/// WampServer's data untouched. `dump` is laragon-db's `dumpLaragonDatabases`
/// (see [`LaragonDumper`]); it gets the engine's Laragon-shaped part.
pub fn dump_wamp_databases(
    db: &WampDbInfo,
    tmp_dir: &str,
    rebase: &dyn Fn(&str) -> String,
    on_progress: &mut dyn FnMut(&str),
) -> DumpResult {
    let defaults_file = write_wamp_temp_defaults(db, tmp_dir, rebase);
    let opts = wamp_dump_options(db, tmp_dir, defaults_file);
    crate::importing::laragon_db::dump_laragon_databases(&db.db, std::path::Path::new(tmp_dir), on_progress, &opts)
}

/// True when this WampServer engine is running on its port and lets root in.
/// Blocking (spawns the client).
pub fn wamp_server_is_live(db: &WampDbInfo) -> bool {
    match (&db.db.client, &db.db.data_dir) {
        (Some(client), Some(data_dir)) => find_running_server(client, data_dir, db.port),
        _ => false,
    }
}

/// What [`plan_wamp_db_move`] decides from (the caller probes the ports).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WampDbMoveInput {
    pub engine: WampEngine,
    pub live: bool,
    pub port: u16,
    /// Whoever listens on this engine's port.
    pub port_owner: MysqlPortOwner,
    /// Whoever listens on EnvKit's MySQL port.
    pub envkit_port_owner: MysqlPortOwner,
}

/// Which way one engine's move may go, decided before anything is stopped —
/// the XAMPP decision with WampServer's wording. Pure.
pub fn plan_wamp_db_move(s: WampDbMoveInput) -> XamppDbPlan {
    let label = s.engine.label();
    // Live on the port EnvKit's MySQL needs: the dump would work, but the import
    // into EnvKit could not claim the port and refuses the whole batch afterwards.
    if s.live && s.envkit_port_owner == MysqlPortOwner::Source {
        return XamppDbPlan {
            route: XamppDbRoute::Refuse,
            stop_envkit_mysql: false,
            note: Some(format!(
                "WampServer's {label} is running on port {}, the port EnvKit's MySQL uses, so its databases can't be imported while it runs. Stop all services in the WampServer tray menu and retry.",
                s.port
            )),
        };
    }
    if s.live {
        return XamppDbPlan { route: XamppDbRoute::DumpLive, stop_envkit_mysql: false, note: None };
    }
    if s.port_owner == MysqlPortOwner::Source {
        return XamppDbPlan {
            route: XamppDbRoute::Refuse,
            stop_envkit_mysql: false,
            note: Some(format!(
                "WampServer's {label} is running on port {} but did not let EnvKit sign in as root (a password set in phpMyAdmin?). Stop all services in the WampServer tray menu and retry — EnvKit then reads its data folder directly.",
                s.port
            )),
        };
    }
    XamppDbPlan {
        route: XamppDbRoute::TempServer,
        stop_envkit_mysql: s.envkit_port_owner == MysqlPortOwner::Envkit,
        note: None,
    }
}

/// "foo exists in both …" / "foo, bar exist in both …" — the note for the
/// databases a second engine left out, or `None` when there are none.
pub fn wamp_duplicates_note(dbs: &[WampDbInfo]) -> Option<String> {
    let primary = dbs.iter().find(|d| d.is_default).map_or("MySQL", |d| d.engine.label());
    let parts: Vec<String> = dbs
        .iter()
        .filter(|d| !d.duplicates.is_empty())
        .map(|d| {
            format!(
                "{} {} in both {primary} and {}; EnvKit takes the copy from {primary}, WampServer's default.",
                d.duplicates.join(", "),
                if d.duplicates.len() == 1 { "exists" } else { "exist" },
                d.engine.label()
            )
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::importing::wamp::detect_wamp;
    use crate::importing::wamp::tests::{make_wamp, my_ini, ConfOverrides};

    fn no_rebase() -> impl Fn(&str) -> String {
        |v: &str| v.to_string()
    }

    #[test]
    fn temp_defaults_turn_service_group_into_mysqld_without_owned_keys() {
        let rebase = |v: &str| v.replace("c:/wamp64", "D:/w");
        let out = build_wamp_temp_defaults(&my_ini(WampEngine::Mysql, "8.2.0", 3306), WampEngine::Mysql, Some("wampmysqld64"), &rebase)
            .unwrap();
        assert!(out.ends_with("\r\n"));
        let lines: Vec<&str> = out.split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(lines[0], "[mysqld]");
        for want in [
            "basedir=D:/w/bin/mysql/mysql8.2.0",
            "datadir=D:/w/bin/mysql/mysql8.2.0/data",
            "skip_external_locking",
            "innodb_buffer_pool_size=16M",
            "mysqlx=0",
            "lc_messages=en_US",
        ] {
            assert!(lines.contains(&want), "missing {want} in {lines:?}");
        }
        for dropped in ["port", "socket", "log_error", "tmpdir", "secure_file_priv", "log_bin", "skip_grant_tables"] {
            assert!(!lines.iter().any(|l| l.starts_with(&format!("{dropped}=")) || *l == dropped), "{dropped} kept");
        }
        // The [mysqldump] group of the same file is not mixed in.
        assert!(!lines.contains(&"quick"));
    }

    #[test]
    fn temp_defaults_quote_values_with_blanks_and_drop_dashed_keys() {
        let body = "[wampmariadb64]\r\nlc-messages-dir=\"C:\\Program Files\\x\"\r\nlog-bin=on\r\nbind-address=0.0.0.0\r\n";
        let rebase = |v: &str| v.to_string();
        let out = build_wamp_temp_defaults(body, WampEngine::Mariadb, None, &rebase).unwrap();
        assert_eq!(out, "[mysqld]\r\nlc-messages-dir=\"C:/Program Files/x\"\r\n");
    }

    #[test]
    fn temp_defaults_none_without_server_group() {
        assert_eq!(build_wamp_temp_defaults("[client]\r\nport=3306\r\n", WampEngine::Mariadb, None, &no_rebase()), None);
    }

    #[test]
    fn dump_options_start_mariadb_read_only_without_grant_tables() {
        let w = make_wamp(&ConfOverrides::default());
        let maria = detect_wamp(Some(&w.root)).dbs[1].clone();
        let opts = wamp_dump_options(&maria, "T:\\tmp", Some("T:\\tmp\\wamp-mariadb.ini".into()));
        assert_eq!(opts.label.as_deref(), Some("WampServer MariaDB"));
        assert_eq!(opts.server_name.as_deref(), Some("WampServer's MariaDB"));
        assert_eq!(opts.port, Some(3307));
        assert_eq!(opts.defaults_file.as_deref(), Some("T:\\tmp\\wamp-mariadb.ini"));
        assert_eq!(opts.server_args[0], "--innodb-read-only=1");
        for want in ["--skip-grant-tables", "--tmpdir=T:\\tmp", "--skip-log-bin", "--secure-file-priv="] {
            assert!(opts.server_args.contains(&want.to_string()), "missing {want}");
        }
        assert!(!opts.server_args.iter().any(|a| a.contains("mysqlx")));
        assert_eq!(
            opts.start_failure_hint.as_deref(),
            Some("could not open WampServer's MariaDB read-only. Stop all services in the WampServer tray menu and retry. If it crashed or was closed abruptly last time, start and stop it there once first.")
        );
    }

    #[test]
    fn dump_options_keep_mysql_grant_tables() {
        let w = make_wamp(&ConfOverrides::default());
        let mysql = detect_wamp(Some(&w.root)).dbs[0].clone();
        let opts = wamp_dump_options(&mysql, "T", None);
        assert!(!opts.server_args.contains(&"--skip-grant-tables".to_string()));
        assert_eq!(opts.defaults_file, None);
        assert_eq!(opts.server_args[1], format!("--pid-file={}", njoin(&["T", "wamp-mysql.pid"])));
    }

    #[test]
    fn writes_the_defaults_file_for_the_temp_server() {
        let w = make_wamp(&ConfOverrides::default());
        let maria = detect_wamp(Some(&w.root)).dbs[1].clone();
        let tmp = tempfile::tempdir().unwrap();
        let tmp_dir = njoin(&[&tmp.path().to_string_lossy(), "dump"]);
        let rebase = |v: &str| v.replace("c:/wamp64", "E:/moved");
        let file = write_wamp_temp_defaults(&maria, &tmp_dir, &rebase).unwrap();
        assert_eq!(file, njoin(&[&tmp_dir, "wamp-mariadb.ini"]));
        let opts = wamp_dump_options(&maria, &tmp_dir, Some(file.clone()));
        assert_eq!(opts.defaults_file.as_deref(), Some(file.as_str()));
        let body = std::fs::read_to_string(&file).unwrap();
        assert!(body.starts_with("[mysqld]\r\n"));
        assert!(body.contains("datadir=E:/moved/bin/mariadb/mariadb11.2.2/data\r\n"));
        // WampServer's my.ini is only read.
        assert!(std::fs::read_to_string(maria.my_ini.unwrap()).unwrap().contains("[wampmariadb64]"));
    }

    #[test]
    fn no_my_ini_means_builtin_defaults() {
        let w = make_wamp(&ConfOverrides::default());
        let mut maria = detect_wamp(Some(&w.root)).dbs[1].clone();
        maria.my_ini = None;
        assert_eq!(write_wamp_temp_defaults(&maria, "/nonexistent-envkit-test", &no_rebase()), None);
    }

    #[test]
    fn server_not_live_when_client_cannot_run() {
        let w = make_wamp(&ConfOverrides::default());
        let mut db = detect_wamp(Some(&w.root)).dbs[0].clone();
        assert!(!wamp_server_is_live(&db));
        db.db.client = None;
        assert!(!wamp_server_is_live(&db));
    }

    fn input(engine: WampEngine, port: u16, live: bool, po: MysqlPortOwner, eo: MysqlPortOwner) -> WampDbMoveInput {
        WampDbMoveInput { engine, live, port, port_owner: po, envkit_port_owner: eo }
    }

    #[test]
    fn plan_dumps_running_engine_live_and_stops_nothing() {
        let p = plan_wamp_db_move(input(WampEngine::Mariadb, 3307, true, MysqlPortOwner::Source, MysqlPortOwner::Envkit));
        assert_eq!(p, XamppDbPlan { route: XamppDbRoute::DumpLive, stop_envkit_mysql: false, note: None });
    }

    #[test]
    fn plan_refuses_live_engine_on_envkits_port() {
        let p = plan_wamp_db_move(input(WampEngine::Mysql, 3306, true, MysqlPortOwner::Source, MysqlPortOwner::Source));
        assert_eq!(p.route, XamppDbRoute::Refuse);
        assert_eq!(
            p.note.as_deref(),
            Some("WampServer's MySQL is running on port 3306, the port EnvKit's MySQL uses, so its databases can't be imported while it runs. Stop all services in the WampServer tray menu and retry.")
        );
    }

    #[test]
    fn plan_refuses_running_engine_root_cannot_sign_in_to() {
        let p = plan_wamp_db_move(input(WampEngine::Mariadb, 3307, false, MysqlPortOwner::Source, MysqlPortOwner::None));
        assert_eq!(p.route, XamppDbRoute::Refuse);
        assert!(!p.stop_envkit_mysql);
        assert_eq!(
            p.note.as_deref(),
            Some("WampServer's MariaDB is running on port 3307 but did not let EnvKit sign in as root (a password set in phpMyAdmin?). Stop all services in the WampServer tray menu and retry — EnvKit then reads its data folder directly.")
        );
    }

    #[test]
    fn plan_temp_server_stops_envkit_only_when_it_is_envkits() {
        let p = plan_wamp_db_move(input(WampEngine::Mariadb, 3307, false, MysqlPortOwner::None, MysqlPortOwner::Envkit));
        assert_eq!(p, XamppDbPlan { route: XamppDbRoute::TempServer, stop_envkit_mysql: true, note: None });
        let p = plan_wamp_db_move(input(WampEngine::Mariadb, 3307, false, MysqlPortOwner::None, MysqlPortOwner::Foreign));
        assert!(!p.stop_envkit_mysql);
    }

    #[test]
    fn duplicates_note_names_skipped_databases_and_kept_copy() {
        let w = make_wamp(&ConfOverrides::default());
        let dbs = detect_wamp(Some(&w.root)).dbs;
        assert_eq!(
            wamp_duplicates_note(&dbs).as_deref(),
            Some("Shared_DB exists in both MySQL and MariaDB; EnvKit takes the copy from MySQL, WampServer's default.")
        );
        let many: Vec<WampDbInfo> = dbs
            .iter()
            .cloned()
            .map(|mut d| {
                if !d.duplicates.is_empty() {
                    d.duplicates = vec!["a".into(), "b".into()];
                }
                d
            })
            .collect();
        assert!(wamp_duplicates_note(&many).unwrap().starts_with("a, b exist in both MySQL and MariaDB;"));
        let none: Vec<WampDbInfo> = dbs.into_iter().map(|d| WampDbInfo { duplicates: vec![], ..d }).collect();
        assert_eq!(wamp_duplicates_note(&none), None);
    }

    #[test]
    fn engine_labels() {
        assert_eq!(wamp_engine_label(WampEngine::Mysql), "MySQL");
        assert_eq!(wamp_engine_label(WampEngine::Mariadb), "MariaDB");
    }
}
