//! Reading XAMPP's databases for the import, following the Electron app's
//! `src/engine/xampp-db.ts` (dump side only — the import into EnvKit's server is
//! laragon-db's `importDumps`, unchanged).
//!
//! XAMPP's MySQL and EnvKit's both default to port 3306, and EnvKit's stop kills
//! whatever listens on its port. So before anything is stopped, the orchestrator
//! asks [`plan_xampp_db_move`] which of three routes is safe:
//!
//!  - `dump-live`: XAMPP's MySQL is running and lets root in — dump from it and
//!    touch nothing (EnvKit's server cannot be on that port, XAMPP holds it);
//!  - `temp-server`: XAMPP's MySQL is not running — start XAMPP's OWN mysqld on a
//!    free temp port (below), stopping EnvKit's MySQL first only when the
//!    listener on EnvKit's port is EnvKit's own binary;
//!  - `refuse`: XAMPP's mysqld is running but won't let root in (a password set
//!    in phpMyAdmin) — its data dir is locked, so nothing can be read until the
//!    user stops it in the XAMPP Control Panel.
//!
//! The temp server differs from Laragon's in how it is started:
//!
//!  - `--defaults-file=<xampp>\mysql\bin\my.ini` first, so the server sees the
//!    same InnoDB settings XAMPP uses (a different `innodb_log_file_size` would
//!    otherwise make it try to resize the redo log);
//!  - `--innodb-read-only`: the InnoDB files (every table, the redo log) are
//!    opened read-only — only MariaDB's small Aria log files are touched, as on
//!    any start — so the hard kill at the end cannot leave the data dir needing
//!    recovery. A data dir that ALREADY needs recovery (XAMPP's famous "MySQL
//!    shutdown unexpectedly") refuses to open this way — the note then says to
//!    start and stop MySQL in XAMPP once, which recovers it;
//!  - pid file and error log go to our temp dir instead of the data dir;
//!  - `--skip-grant-tables` on MariaDB, where (unlike MySQL 8) it keeps TCP on:
//!    many XAMPP users set a root password in phpMyAdmin. With grant tables off
//!    ANY local client is root without a password, which is only acceptable
//!    because the temp server binds 127.0.0.1 and lives for the length of the
//!    dump — never widen its bind address.
//!
//! The dump pipeline itself (`dumpLaragonDatabases`) lives in `laragon_db.rs`,
//! ported separately: [`dump_xampp_databases`] takes it as a parameter until the
//! merge. Process calls are synchronous; async callers wrap them in
//! `spawn_blocking`.

use serde::Serialize;

use crate::importing::xampp::{exists, njoin, read_ini_value, read_text, split_lines, LaragonDbInfo, XAMPP_STOP_WHERE};

// ─── laragon-db pieces ──────────────────────────────────────────────────────

pub use crate::importing::laragon_db::{DumpResult, DumpSourceOptions, DumpedDb, FailedDb as DumpFailure, MysqlPortOwner};

/// True when `client` can sign in to a server on `port` that serves `data_dir`.
pub(crate) fn find_running_server(client: &str, data_dir: &str, port: u16) -> bool {
    crate::importing::laragon_db::find_running_server(client, data_dir, port, &crate::importing::laragon_db::SystemIo)
}

fn is_mysqld_header(line: &str) -> bool {
    line.trim_matches([' ', '\t']).eq_ignore_ascii_case("[mysqld]")
}

/// The `port` of my.ini's `[mysqld]` section — where XAMPP's MySQL listens when
/// it's running. (`[client]` has a `port` too, so the section matters.)
pub fn mysqld_port_from_my_ini(body: &str) -> Option<u16> {
    let mut lines = split_lines(body);
    lines.by_ref().find(|l| is_mysqld_header(l))?;
    let section: Vec<&str> = lines.take_while(|l| !l.trim_start_matches([' ', '\t']).starts_with('[')).collect();
    let port = read_ini_value(&section.join("\n"), "port")?.parse::<u32>().ok()?;
    (1..65536).contains(&port).then_some(port as u16)
}

/// XAMPP's my.ini, or `None` when the install has none.
fn xampp_my_ini(db: &LaragonDbInfo) -> Option<String> {
    let my_ini = njoin(&[db.bin_dir.as_deref()?, "my.ini"]);
    exists(&my_ini).then_some(my_ini)
}

/// The port XAMPP's MySQL listens on when it's running (my.ini, else 3306).
pub fn xampp_mysql_port(db: &LaragonDbInfo) -> u16 {
    xampp_my_ini(db)
        .and_then(|f| read_text(&f))
        .and_then(|body| mysqld_port_from_my_ini(&body))
        .unwrap_or(3306)
}

/// How the XAMPP temp server is started (reads my.ini; exported for tests).
pub fn xampp_dump_options(db: &LaragonDbInfo, tmp_dir: &str) -> DumpSourceOptions {
    let mut server_args =
        vec!["--innodb-read-only=1".to_string(), format!("--pid-file={}", njoin(&[tmp_dir, "xampp-mysqld.pid"]))];
    if db.family == crate::importing::xampp::DbEngineFamily::Mariadb {
        server_args.push("--skip-grant-tables".into());
    }
    DumpSourceOptions {
        label: Some("XAMPP".into()),
        port: Some(xampp_mysql_port(db)),
        defaults_file: xampp_my_ini(db),
        server_args,
        // A running XAMPP MySQL that we couldn't sign in to holds its data dir's
        // locks, so the temp server fails the same way as on a crashed data dir.
        start_failure_hint: Some(
            "could not open XAMPP's MySQL read-only. Stop MySQL in the XAMPP Control Panel and retry. If it crashed or was closed abruptly last time, start and stop it there once first."
                .into(),
        ),
        server_name: None,
        ..Default::default()
    }
}

/// Phase 1 for XAMPP: dump every user database, leaving XAMPP's data untouched.
/// `dump` is laragon-db's `dumpLaragonDatabases` (see [`LaragonDumper`]).
pub fn dump_xampp_databases(db: &LaragonDbInfo, tmp_dir: &str, on_progress: &mut dyn FnMut(&str)) -> DumpResult {
    let opts = xampp_dump_options(db, tmp_dir);
    crate::importing::laragon_db::dump_laragon_databases(db, std::path::Path::new(tmp_dir), on_progress, &opts)
}

/// True when XAMPP's MySQL is running on `port` and lets root in (dump from it).
/// Blocking (spawns the client).
pub fn xampp_server_is_live(db: &LaragonDbInfo, port: u16) -> bool {
    match (&db.client, &db.data_dir) {
        (Some(client), Some(data_dir)) => find_running_server(client, data_dir, port),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum XamppDbRoute {
    DumpLive,
    TempServer,
    Refuse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XamppDbPlan {
    pub route: XamppDbRoute,
    /// Stop EnvKit's MySQL before the temp server — only ever when it IS EnvKit's.
    pub stop_envkit_mysql: bool,
    /// Why the move is refused (`Refuse` only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// What [`plan_xampp_db_move`] decides from (the caller probes the ports).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XamppDbMoveInput {
    pub xampp_live: bool,
    pub xampp_port: u16,
    /// Whoever listens on XAMPP's my.ini port — `Source` when it is XAMPP's own mysqld.
    pub xampp_port_owner: MysqlPortOwner,
    /// Whoever listens on EnvKit's MySQL port (the same listener when both share a port).
    pub envkit_port_owner: MysqlPortOwner,
}

/// Which way the database move may go, decided BEFORE anything is stopped. Pure.
pub fn plan_xampp_db_move(s: XamppDbMoveInput) -> XamppDbPlan {
    if s.xampp_live {
        return XamppDbPlan { route: XamppDbRoute::DumpLive, stop_envkit_mysql: false, note: None };
    }
    if s.xampp_port_owner == MysqlPortOwner::Source {
        return XamppDbPlan {
            route: XamppDbRoute::Refuse,
            stop_envkit_mysql: false,
            note: Some(format!(
                "XAMPP's MySQL is running on port {} but did not let EnvKit sign in as root (a password set in phpMyAdmin?). Stop MySQL in the XAMPP Control Panel and retry — EnvKit then reads its data folder directly.",
                s.xampp_port
            )),
        };
    }
    XamppDbPlan {
        route: XamppDbRoute::TempServer,
        stop_envkit_mysql: s.envkit_port_owner == MysqlPortOwner::Envkit,
        note: None,
    }
}

/// The orchestrator's `claimMysqlPortForImport` note when the source stack's
/// mysqld holds EnvKit's MySQL port. `where_` is where the user stops it
/// (WampServer passes its tray menu); `None` = the XAMPP Control Panel for
/// XAMPP, else the label itself.
pub fn import_port_held_note(label: &str, where_: Option<&str>, port: u16) -> String {
    let where_ = where_.unwrap_or(if label == "XAMPP" { XAMPP_STOP_WHERE } else { label });
    format!(
        "{label}'s MySQL is running on port {port}, the port EnvKit's MySQL uses. Stop MySQL in {where_} and retry the import."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::importing::xampp::{detect_xampp, DbEngineFamily};
    use std::fs;
    use std::path::Path;

    fn crlf(lines: &[&str]) -> String {
        format!("{}\r\n", lines.join("\r\n"))
    }

    /// The XAMPP bits the dump side reads: mysql\bin with my.ini, a data dir, htdocs.
    fn fake_xampp(tmp: &tempfile::TempDir) -> String {
        let root = tmp.path().to_string_lossy().into_owned();
        let bin = njoin(&[&root, "mysql", "bin"]);
        fs::create_dir_all(njoin(&[&root, "htdocs"])).unwrap();
        fs::create_dir_all(njoin(&[&root, "mysql", "data", "shop"])).unwrap();
        fs::create_dir_all(&bin).unwrap();
        for exe in ["mysqld.exe", "mysqldump.exe", "mysql.exe"] {
            fs::write(Path::new(&bin).join(exe), "").unwrap();
        }
        fs::write(Path::new(&root).join("readme_en.txt"), "  + MariaDB 10.4.32\r\n").unwrap();
        fs::write(Path::new(&bin).join("my.ini"), crlf(&["[client]", "port=3306", "[mysqld]", "port=3306"])).unwrap();
        root
    }

    #[test]
    fn dump_options_start_mariadb_read_only_with_its_my_ini_and_no_grant_tables() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fake_xampp(&tmp);
        let db = detect_xampp(Some(&root)).db;
        let opts = xampp_dump_options(&db, "/tmp/dump");
        assert_eq!(opts.label.as_deref(), Some("XAMPP"));
        assert_eq!(opts.port, Some(3306));
        assert_eq!(opts.defaults_file, Some(njoin(&[&root, "mysql", "bin", "my.ini"])));
        assert_eq!(
            opts.server_args,
            vec![
                "--innodb-read-only=1".to_string(),
                format!("--pid-file={}", njoin(&["/tmp/dump", "xampp-mysqld.pid"])),
                "--skip-grant-tables".to_string(),
            ]
        );
        assert!(opts.start_failure_hint.unwrap().contains("Stop MySQL in the XAMPP Control Panel"));
    }

    #[test]
    fn dump_options_keep_grant_tables_for_old_mysql_xampp() {
        let tmp = tempfile::tempdir().unwrap();
        let db = LaragonDbInfo { family: DbEngineFamily::Mysql, ..detect_xampp(Some(&fake_xampp(&tmp))).db };
        assert!(!xampp_dump_options(&db, "/tmp/dump").server_args.contains(&"--skip-grant-tables".to_string()));
    }

    #[test]
    fn mysqld_port_comes_from_mysqld_section_not_client() {
        let body = crlf(&["[client]", "port=3306", "", "[mysqld]", "port=3307", "datadir=\"C:/x\"", "[mysqldump]", "port=1"]);
        assert_eq!(mysqld_port_from_my_ini(&body), Some(3307));
        assert_eq!(mysqld_port_from_my_ini("[MYSQLD] \nPort = 3310\n"), Some(3310));
    }

    #[test]
    fn mysqld_port_none_without_a_mysqld_port() {
        assert_eq!(mysqld_port_from_my_ini(&crlf(&["[client]", "port=3306", "[mysqld]", "datadir=\"C:/x\""])), None);
        assert_eq!(mysqld_port_from_my_ini("port=3306\n"), None);
        assert_eq!(mysqld_port_from_my_ini("[mysqld]\nport=70000\n"), None);
        assert_eq!(mysqld_port_from_my_ini("[mysqld]\nport=0\n"), None);
    }

    #[test]
    fn mysql_port_reads_xampps_my_ini_else_3306() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fake_xampp(&tmp);
        fs::write(njoin(&[&root, "mysql", "bin", "my.ini"]), crlf(&["[mysqld]", "port=3307"])).unwrap();
        let db = detect_xampp(Some(&root)).db;
        assert_eq!(xampp_mysql_port(&db), 3307);
        let nowhere = LaragonDbInfo { bin_dir: Some("/nowhere".into()), ..db };
        assert_eq!(xampp_mysql_port(&nowhere), 3306);
        assert_eq!(xampp_dump_options(&nowhere, "/t").defaults_file, None);
    }

    fn plan(live: bool, xo: MysqlPortOwner, eo: MysqlPortOwner) -> XamppDbPlan {
        plan_xampp_db_move(XamppDbMoveInput { xampp_live: live, xampp_port: 3306, xampp_port_owner: xo, envkit_port_owner: eo })
    }

    #[test]
    fn plan_dumps_live_and_stops_nothing() {
        use MysqlPortOwner as O;
        let live = XamppDbPlan { route: XamppDbRoute::DumpLive, stop_envkit_mysql: false, note: None };
        assert_eq!(plan(true, O::Source, O::Source), live);
        assert_eq!(plan(true, O::Source, O::Envkit), live);
    }

    #[test]
    fn plan_refuses_when_xampp_runs_but_root_cannot_sign_in() {
        let p = plan(false, MysqlPortOwner::Source, MysqlPortOwner::Source);
        assert_eq!(p.route, XamppDbRoute::Refuse);
        assert!(!p.stop_envkit_mysql);
        assert_eq!(
            p.note.as_deref(),
            Some("XAMPP's MySQL is running on port 3306 but did not let EnvKit sign in as root (a password set in phpMyAdmin?). Stop MySQL in the XAMPP Control Panel and retry — EnvKit then reads its data folder directly.")
        );
    }

    #[test]
    fn plan_temp_server_stops_only_envkits_own_mysql() {
        use MysqlPortOwner as O;
        let temp = |stop| XamppDbPlan { route: XamppDbRoute::TempServer, stop_envkit_mysql: stop, note: None };
        assert_eq!(plan(false, O::Envkit, O::Envkit), temp(true));
        assert_eq!(plan(false, O::Foreign, O::Foreign), temp(false));
        assert_eq!(plan(false, O::None, O::None), temp(false));
    }

    #[test]
    fn plan_json_matches_ts() {
        let p = plan(false, MysqlPortOwner::Envkit, MysqlPortOwner::Envkit);
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({ "route": "temp-server", "stopEnvkitMysql": true })
        );
        assert_eq!(serde_json::to_value(XamppDbRoute::DumpLive).unwrap(), "dump-live");
        assert_eq!(serde_json::to_value(MysqlPortOwner::Envkit).unwrap(), "envkit");
    }

    #[test]
    fn dump_options_name_xampp() {
        let tmp = tempfile::tempdir().unwrap();
        let db = detect_xampp(Some(&fake_xampp(&tmp))).db;
        let opts = xampp_dump_options(&db, "/tmp/x");
        assert_eq!(opts.label.as_deref(), Some("XAMPP"));
        assert!(opts.server_args.iter().any(|a| a == "--innodb-read-only=1"));
    }

    #[test]
    fn norm_path_and_probe_answer() {
        use crate::importing::laragon_db::{norm_path, running_server_probe_args, server_serves_data_dir};
        assert_eq!(norm_path("C:\\\\wamp64\\\\bin\\\\data\\\\"), "c:/wamp64/bin/data");
        assert_eq!(norm_path("\\\\srv\\share\\"), "//srv/share");
        assert_eq!(norm_path("/"), "/");
        assert!(server_serves_data_dir("C:\\xampp\\mysql\\data\\\n", "c:/xampp/mysql/data"));
        assert!(!server_serves_data_dir("C:\\other\\data\\\n", "c:/xampp/mysql/data"));
        let args = running_server_probe_args(3307);
        assert_eq!(args[0], "--port=3307");
        assert!(args.contains(&"--raw".to_string()));
    }

    #[test]
    fn server_is_not_live_without_client_or_when_client_cannot_run() {
        let tmp = tempfile::tempdir().unwrap();
        let mut db = detect_xampp(Some(&fake_xampp(&tmp))).db;
        // The fake mysql.exe is an empty file: it can't run, so nothing is live.
        assert!(!xampp_server_is_live(&db, 3306));
        db.client = None;
        assert!(!xampp_server_is_live(&db, 3306));
    }

    #[cfg(unix)]
    #[test]
    fn find_running_server_compares_the_answer() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let client = tmp.path().join("fake-client");
        fs::write(&client, "#!/bin/sh\nprintf '%s\\n' 'C:\\xampp\\mysql\\data\\'\n").unwrap();
        fs::set_permissions(&client, fs::Permissions::from_mode(0o755)).unwrap();
        let c = client.to_string_lossy();
        assert!(find_running_server(&c, "C:/xampp/mysql/data", 3306));
        assert!(!find_running_server(&c, "C:/elsewhere", 3306));
        let failing = tmp.path().join("failing-client");
        fs::write(&failing, "#!/bin/sh\necho C:/xampp/mysql/data\nexit 1\n").unwrap();
        fs::set_permissions(&failing, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!find_running_server(&failing.to_string_lossy(), "C:/xampp/mysql/data", 3306));
    }

    #[test]
    fn port_held_note_names_where_to_stop() {
        assert_eq!(
            import_port_held_note("XAMPP", None, 3306),
            "XAMPP's MySQL is running on port 3306, the port EnvKit's MySQL uses. Stop MySQL in the XAMPP Control Panel and retry the import."
        );
        assert!(import_port_held_note("Laragon", None, 3306).contains("Stop MySQL in Laragon and"));
        assert!(import_port_held_note("WampServer", Some("the tray"), 3306).contains("in the tray and"));
    }
}
