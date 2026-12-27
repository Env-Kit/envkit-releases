//! Database snapshots, `.sql` export and import, following the Electron app's db-snapshots.ts
//! and site-backup.ts. A snapshot is `<data>/snapshots/<engine>/<database>/<id>.sql` with a
//! `<id>.json` sidecar (engine `mysql` or `postgres`, as Electron names them), the id being the
//! local time `YYYYMMDD-HHMMSS` (`-2`, `-3`… on a collision). A dump is written to `.part` and
//! renamed, so a failed one leaves nothing; a restore takes a safety snapshot of the current
//! data first unless told not to, and names it when the import fails.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};

use crate::settings::config::Ports;
use crate::databases::db::{conn_args, names, tool_on, MysqlOn};
use crate::base::paths::DataDir;

/// The engine as Electron names it on disk and in the sidecar.
fn disk_engine(engine: &str) -> Result<&'static str, String> {
    match engine {
        "mariadb" | "mysql" => Ok("mysql"),
        "postgres" => Ok("postgres"),
        _ => Err("Snapshots support MySQL/MariaDB and PostgreSQL only.".into()),
    }
}

/// `YYYYMMDD-HHMMSS` with an optional `-N`.
pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.len() < 15 || !b[..8].iter().all(u8::is_ascii_digit) || b[8] != b'-' || !b[9..15].iter().all(u8::is_ascii_digit) {
        return false;
    }
    match &id[15..] {
        "" => true,
        rest => rest.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())),
    }
}

/// System databases are refused (a restore's drop
/// of one could only fail, after leaving a stray safety snapshot behind).
fn check_target(engine: &str, database: &str) -> Result<&'static str, String> {
    let e = disk_engine(engine)?;
    names::check(engine, database)?;
    if crate::databases::db_users::is_system_database(engine, database) {
        return Err(format!("\"{database}\" is a system database — snapshots are not available for it."));
    }
    Ok(e)
}

pub fn folder(data: &DataDir, engine: &str, database: &str) -> Result<PathBuf, String> {
    Ok(data.root().join("snapshots").join(disk_engine(engine)?).join(names::file_name(database)))
}

/// A file that wasn't there. `private`: only its user may read it, where a mode says so.
fn new_file(path: &Path, private: bool) -> std::io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    open.open(path)
}

/// Takes the next free id: its `<id>.sql.part`, made here, is what the dump goes into. Two
/// snapshots of one database in the same second would share one file otherwise, and the copy a
/// drop relies on could have a hole.
fn claim_id(dir: &Path, unix: i64) -> Result<(String, std::fs::File), String> {
    let stamp = crate::sites::cron::local_stamp(unix);
    let mut n = 1;
    loop {
        let id = if n == 1 { stamp.clone() } else { format!("{stamp}-{n}") };
        n += 1;
        let part = dir.join(format!("{id}.sql.part"));
        let file = match new_file(&part, true) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            // Windows says this too about a file that is just being renamed or deleted.
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied && n < 50 => continue,
            Err(e) => return Err(format!("{}: {e}", part.display())),
        };
        // (Looked at after the claim: one that is done has given its `.part` up.)
        if ![".sql", ".json"].iter().any(|ext| dir.join(format!("{id}{ext}")).exists()) {
            return Ok((id, file));
        }
        drop(file);
        let _ = std::fs::remove_file(&part);
    }
}

/// Deletes the half-written dumps a daemon that was killed (or a power cut) left: each is up to the
/// size of its database and no list shows it. Only for the daemon's start, before any dump can
/// run; only `<id>.sql.part` in a database's folder, and only one nothing has written to for a
/// minute (a dump that outlived the daemon is let finish). The copy a branch's database was being
/// made from goes the same way. Returns how many went.
pub fn clear_unfinished(data: &DataDir) -> usize {
    let suffix = |p: &Path| p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(BRANCH_COPY)).map(str::to_string);
    let copy = |p: &Path| suffix(p).is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())) && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let within = |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let old = |p: &Path| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age >= Duration::from_secs(60)));
    let ours = |p: &Path| p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".sql.part")).is_some_and(valid_id);
    let folders = ["mysql", "postgres"].into_iter().flat_map(|e| within(data.root().join("snapshots").join(e)));
    let left = folders.filter(|f| f.is_dir()).flat_map(within).filter(|p| ours(p) && p.is_file() && old(p));
    let gone = |r: std::io::Result<()>, p: &Path| r.inspect_err(|e| tracing::warn!("{}: {e}", p.display())).is_ok();
    left.filter(|p| gone(std::fs::remove_file(p), p)).count() + within(data.run()).filter(|p| copy(p)).filter(|p| gone(std::fs::remove_dir_all(p), p)).count()
}

/// The folder in `run/` that holds the parent's data while a branch gets a copy of it, plus a
/// random end.
pub(crate) const BRANCH_COPY: &str = "worktree-db-";

fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// One snapshot, restore or drop of a database at a time: a second one waits, then sees what
/// the first one left.
pub(crate) struct Hold(String);

static HELD: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
static LET_GO: std::sync::Condvar = std::sync::Condvar::new();

pub(crate) fn hold(engine: &str, ports: &Ports, database: &str) -> Hold {
    let key = if engine == "mariadb" { format!("{engine}:{}:{}", ports.mysql, database.to_lowercase()) } else { format!("{engine}:{}:{database}", ports.postgres) };
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    while held.contains(&key) {
        held = LET_GO.wait(held).unwrap_or_else(|e| e.into_inner());
    }
    held.insert(key.clone());
    Hold(key)
}

impl Drop for Hold {
    fn drop(&mut self) {
        HELD.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        LET_GO.notify_all();
    }
}

fn iso_now() -> String {
    crate::services::installer::iso_now()
}

/// What was written beside a snapshot; Null when nothing readable was.
fn sidecar(sql: &Path) -> Value {
    std::fs::read_to_string(sql.with_extension("json")).ok().and_then(|t| serde_json::from_str(&t).ok()).filter(|v: &Value| v["version"] == 1).unwrap_or(Value::Null)
}

/// The server a dump says it was made on (`11.4.2`), from its first lines.
fn dump_server(sql: &Path) -> Option<String> {
    let mut head = vec![];
    std::fs::File::open(sql).ok()?.take(4096).read_to_end(&mut head).ok()?;
    let text = String::from_utf8_lossy(&head);
    let said = text.lines().find_map(|l| l.strip_prefix("-- Server version").or_else(|| l.strip_prefix("-- Dumped from database version")))?.trim();
    // (MariaDB before 11 puts `5.5.5-` in front for old clients.)
    let version: String = said.strip_prefix("5.5.5-").unwrap_or(said).chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    (!version.is_empty()).then_some(version)
}

/// The version of the server a snapshot was taken on: its sidecar's, or (1.0.15 wrote none for
/// the main server) its dump's.
fn server_of(side: &Value, sql: &Path) -> Option<String> {
    side["instance"].as_str().or(side["server"].as_str()).map(str::to_string).or_else(|| dump_server(sql))
}

/// None for a file that isn't there, or another database's: PostgreSQL's `Shop` and `shop` share
/// one folder on Windows and macOS. (There they are one database to MySQL.)
fn info(engine: &str, database: &str, sql: &Path) -> Option<Value> {
    let meta = std::fs::metadata(sql).ok().filter(|m| m.is_file())?;
    let id = sql.file_stem()?.to_string_lossy().into_owned();
    let side = sidecar(sql);
    if side["database"].as_str().is_some_and(|d| d != database && (engine == "postgres" || d.to_lowercase() != database.to_lowercase())) {
        return None;
    }
    let created = side["createdAt"].as_str().map(str::to_string).unwrap_or_else(|| {
        let ms = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
        crate::services::installer::iso_ms(ms)
    });
    let mut v = json!({ "id": id, "engine": disk_engine(engine).ok()?, "database": database, "path": sql, "createdAt": created, "size": meta.len() });
    for k in ["port", "instance", "origin", "job"] {
        if let Some(i) = side.get(k) {
            v[k] = i.clone();
        }
    }
    if let Some(server) = server_of(&side, sql) {
        let label = if engine == "postgres" { "PostgreSQL" } else { crate::databases::mysql_instances::engine_label(&server) };
        v["from"] = json!(format!("{label} {server}"));
        v["server"] = json!(server);
    }
    Some(v)
}

/// What a dump is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dump {
    /// To take elsewhere: a file the user picked, a site clone, a deploy.
    Export,
    /// A copy to go back to after the database was dropped. MySQL's scheduled events go with a
    /// `DROP DATABASE`, so they are in it (an export has none: many servers refuse them). With
    /// PostgreSQL's owners: the user a site logs in with could not read its tables again.
    Copy,
    /// A copy to put this database back in place on this server: with its objects' owners too,
    /// and a statement that drops each object first.
    Exact,
    /// [`Dump::Copy`] by a scheduled task: one database that is locked must not hold up the
    /// others, or the user's own work on it, for long.
    Nightly,
}

impl Dump {
    /// How long it may write nothing: it is waiting on a lock another session holds. (Not shorter:
    /// a database of thousands of tables also starts with a long silence.)
    fn quiet(self) -> Duration {
        Duration::from_secs(if self == Dump::Nightly { 120 } else { 600 })
    }
}

/// The dump tool for one database, on stdout.
fn dump_command(data: &DataDir, ports: &Ports, engine: &str, database: &str, dump: Dump) -> Result<std::process::Command, String> {
    let mut cmd = crate::base::process::std_command(tool_on(data, ports, engine, "dump")?);
    crate::databases::db::root_env(&mut cmd, engine, ports);
    if engine == "mariadb" {
        cmd.args(conn_args(data, ports, engine, None));
        cmd.args(["--single-transaction", "--routines", "--triggers", "--default-character-set=utf8mb4"]);
        if dump != Dump::Export {
            cmd.arg("--events");
        }
        let name = mysql_dump_name(&cmd, database)?;
        cmd.args(names::mysql_dump_args(&name));
    } else {
        cmd.args(conn_args(data, ports, engine, Some(database))).args(match dump {
            Dump::Export => &["--no-owner"][..],
            Dump::Copy | Dump::Nightly => &[],
            Dump::Exact => &["--clean", "--if-exists"],
        });
    }
    Ok(cmd)
}

/// [`names::mysql_dump_name`] for `cmd`, which has every argument but the name.
fn mysql_dump_name(cmd: &std::process::Command, database: &str) -> Result<String, String> {
    let same = || {
        let mut c = crate::base::process::std_command(cmd.get_program());
        c.args(cmd.get_args());
        for (k, v) in cmd.get_envs() {
            match v {
                Some(v) => c.env(k, v),
                None => c.env_remove(k),
            };
        }
        c
    };
    names::mysql_dump_name(same, database)
}

/// The engine's dump of one database into `out`, a file of EnvKit's own (via `<out>.part`).
pub(crate) fn dump_to(data: &DataDir, ports: &Ports, engine: &str, database: &str, out: &Path) -> Result<(), String> {
    dump_with(data, ports, engine, database, out, true)
}

fn dump_with(data: &DataDir, ports: &Ports, engine: &str, database: &str, out: &Path, private: bool) -> Result<(), String> {
    names::check(engine, database)?;
    let (part, file) = new_part(out, private)?;
    dump_into(data, ports, engine, database, (&part, file), out, Dump::Export)
}

/// A new file beside `out` for its dump. One that has the name already is somebody's.
fn new_part(out: &Path, private: bool) -> Result<(PathBuf, std::fs::File), String> {
    let mut n = 1;
    loop {
        let part = if n == 1 { part_of(out) } else { PathBuf::from(format!("{}.{n}.part", out.display())) };
        match new_file(&part, private) {
            Ok(file) => return Ok((part, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(format!("{}: {e}", part.display())),
        }
    }
}

fn part_of(out: &Path) -> PathBuf {
    PathBuf::from(format!("{}.part", out.display()))
}

/// A dump that wrote nothing for this long is checked on: is its server still there?
const DUMP_CHECK: Duration = Duration::from_secs(10);

/// Runs a dump into `file`, ending it once it has written nothing for `quiet`, or for `check` with
/// a server that is `gone` two times in a row (one that was killed or froze and then died leaves a
/// client waiting for an answer that never comes).
fn run_dump(cmd: &mut std::process::Command, file: std::fs::File, quiet: Duration, check: Duration, gone: &dyn Fn() -> bool) -> std::io::Result<std::process::Output> {
    let seen = file.try_clone()?;
    let mut child = cmd.stdin(Stdio::null()).stdout(file).stderr(Stdio::piped()).spawn()?;
    let mut err = child.stderr.take();
    let errors = std::thread::spawn(move || {
        let mut buf = vec![];
        let _ = err.as_mut().map(|e| e.read_to_end(&mut buf));
        buf
    });
    let (mut len, mut since) = (0, std::time::Instant::now());
    let mut pause = 5;
    let (mut checked, mut was_gone) = (Duration::ZERO, false);
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        let mut why = None;
        let now = seen.metadata().map(|m| m.len()).unwrap_or(len);
        if now != len {
            (len, since, checked, was_gone) = (now, std::time::Instant::now(), Duration::ZERO, false);
        } else if since.elapsed() >= quiet {
            why = Some(format!("the dump wrote nothing for {} minutes, so it was ended (another session may hold a lock on a table)", quiet.as_secs() / 60));
        } else if since.elapsed() >= checked + check {
            let is_gone = gone();
            checked = since.elapsed();
            if is_gone && was_gone {
                why = Some("the server stopped answering, so the dump was ended".to_string());
            }
            was_gone = is_gone;
        }
        if let Some(why) = why {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, why));
        }
        std::thread::sleep(Duration::from_millis(pause));
        pause = (pause * 2).min(100);
    };
    Ok(std::process::Output { status, stdout: vec![], stderr: errors.join().unwrap_or_default() })
}

/// [`dump_with`], into a `.part` that is open already. It never stays.
fn dump_into(data: &DataDir, ports: &Ports, engine: &str, database: &str, (part, file): (&Path, std::fs::File), out: &Path, dump: Dump) -> Result<(), String> {
    let started = dump_command(data, ports, engine, database, dump).and_then(|cmd| file.try_clone().map(|w| (cmd, w)).map_err(|e| format!("{}: {e}", part.display())));
    let (mut cmd, written) = match started {
        Ok(s) => s,
        Err(e) => {
            drop(file);
            let _ = std::fs::remove_file(part);
            return Err(e);
        }
    };
    match run_dump(&mut cmd, file, dump.quiet(), DUMP_CHECK, &|| crate::databases::db::server_gone(data, ports, engine)) {
        Ok(o) if o.status.success() => {
            // A copy the database is dropped after: whole, and on the disk.
            let whole = if dump == Dump::Export { Ok(()) } else { written.sync_all().map_err(|e| format!("{}: {e}", part.display())).and_then(|()| dump_is_whole(part)) };
            drop(written);
            whole.and_then(|()| std::fs::rename(part, out).map_err(|e| format!("{}: {e}", out.display()))).inspect_err(|_| drop(std::fs::remove_file(part)))
        }
        failed => {
            drop(written);
            let _ = std::fs::remove_file(part);
            Err(match failed {
                Ok(o) => dump_error(data, ports, engine, database, &o),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => e.to_string(),
                Err(e) => crate::databases::db::client_not_started(Path::new(cmd.get_program()), &e),
            })
        }
    }
}

/// Why a dump failed. One that was killed says nothing about it itself.
fn dump_error(data: &DataDir, ports: &Ports, engine: &str, database: &str, o: &std::process::Output) -> String {
    let said = crate::databases::db::client_error(data, ports, engine, &String::from_utf8_lossy(&o.stderr));
    // (It asks for the routines with an escaped name: "Unknown database 'a\'b' (1049)".)
    if engine == "mariadb" && said.contains("(1049)") && database.contains(['\'', '"', '\\']) {
        return format!("MySQL's mysqldump can't copy a database whose name has a quote or a backslash ({said})");
    }
    if said.trim().is_empty() { format!("the dump program ended before it was done ({})", o.status) } else { said }
}

/// mysqldump and pg_dump both end with a line of their own; a file without it was cut short.
fn dump_is_whole(file: &Path) -> Result<(), String> {
    use std::io::{Seek, SeekFrom};
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(file)?;
        let from = f.metadata()?.len().saturating_sub(4096);
        f.seek(SeekFrom::Start(from))?;
        let mut tail = vec![];
        f.read_to_end(&mut tail)?;
        Ok(tail)
    };
    let tail = read().map_err(|e| format!("{}: {e}", file.display()))?;
    let ends = |l: &[u8]| l.starts_with(b"-- Dump completed") || l.starts_with(b"-- PostgreSQL database dump complete");
    if tail.split(|b| *b == b'\n').any(ends) {
        return Ok(());
    }
    Err("the dump ends before the database does (its last line is missing)".into())
}

pub fn create(data: &DataDir, ports: &Ports, engine: &str, database: &str) -> Result<Value, String> {
    check_target(engine, database)?;
    let _held = hold(engine, ports, database);
    create_held(data, ports, engine, database)
}

/// [`create`], for a caller that has the [`hold`].
fn create_held(data: &DataDir, ports: &Ports, engine: &str, database: &str) -> Result<Value, String> {
    create_with(data, ports, engine, database, Dump::Copy, &[]).map_err(|err| format!("Failed to snapshot \"{database}\": {err}"))
}

/// The snapshot a drop keeps first (`"origin": "before-drop"` in its sidecar); the drop has the
/// [`hold`].
pub(crate) fn create_before_drop(data: &DataDir, ports: &Ports, engine: &str, database: &str) -> Result<Value, String> {
    check_target(engine, database)?;
    create_with(data, ports, engine, database, Dump::Copy, &[("origin", "before-drop")])
}

fn create_with(data: &DataDir, ports: &Ports, engine: &str, database: &str, dump: Dump, made_by: &[(&str, &str)]) -> Result<Value, String> {
    let e = disk_engine(engine)?;
    names::check(engine, database)?;
    let dir = folder(data, engine, database)?;
    std::fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let around = around(data, ports, engine, database);
    let (id, part) = claim_id(&dir, now_unix())?;
    let sql = dir.join(format!("{id}.sql"));
    dump_into(data, ports, engine, database, (&part_of(&sql), part), &sql, dump)?;
    let port = if e == "mysql" { ports.mysql } else { ports.postgres };
    let mut side = json!({ "version": 1, "engine": e, "database": database, "port": port, "tool": if e == "mysql" { "mysqldump" } else { "pg_dump" }, "createdAt": iso_now() });
    let on = if e == "mysql" { crate::databases::db::mysql_on(port) } else { MysqlOn::Main };
    match on {
        MysqlOn::Extra(v) => side["instance"] = json!(v),
        MysqlOn::Main => {
            if let Some(v) = crate::services::installer::active_version(data, e) {
                side["server"] = json!(v);
            }
        }
        MysqlOn::Unknown => {}
    }
    if let (Some(s), Value::Object(a)) = (side.as_object_mut(), around) {
        s.extend(a);
    }
    for (k, v) in made_by {
        side[*k] = json!(v);
    }
    if let Err(err) = crate::base::atomic::write_atomic_mode(&dir.join(format!("{id}.json")), format!("{}\n", serde_json::to_string_pretty(&side).unwrap_or_default()).as_bytes(), crate::base::atomic::USER_ONLY) {
        // (Without its sidecar it would count as the main server's.)
        let _ = std::fs::remove_file(&sql);
        return Err(err.to_string());
    }
    info(engine, database, &sql).ok_or_else(|| "snapshot vanished".into())
}

/// One database of `envkit snapshot`. With `keep`, that many copies of this `job` stay, the new one
/// among them: the older ones go once it is whole and on the disk. Returns how many went, and what
/// is wrong when one that should go is still there.
pub(crate) fn create_scheduled(data: &DataDir, ports: &Ports, on: &Scope, engine: &str, database: &str, keep: Option<usize>, job: Option<&str>) -> Result<(usize, Option<String>), String> {
    check_target(engine, database)?;
    let _held = hold(engine, ports, database);
    let made_by: Vec<(&str, &str)> = keep.map(|_| ("origin", "schedule")).into_iter().chain(job.filter(|_| keep.is_some()).map(|j| ("job", j))).collect();
    let new = create_with(data, ports, engine, database, Dump::Nightly, &made_by)?;
    Ok(keep.map_or((0, None), |keep| prune(data, on, engine, database, &new, keep)))
}

/// Deletes the job's copies from before `new` that are over `keep`. Another job's, one made by
/// hand, one a drop kept and one of another version (that has its own data) are not its to delete.
fn prune(data: &DataDir, on: &Scope, engine: &str, database: &str, new: &Value, keep: usize) -> (usize, Option<String>) {
    let all = match list(data, on, engine, database) {
        Ok(l) => l.as_array().cloned().unwrap_or_default(),
        Err(e) => return (0, Some(e)),
    };
    let same = |s: &Value| s["id"] != new["id"] && ["job", "instance"].iter().all(|k| s[k] == new[k]) && same_data(engine, s, new);
    let old: Vec<&Value> = all.iter().filter(|s| same(s)).collect();
    // (In the list's order, newest first; its times are text.)
    let rows: Vec<(String, String, i64)> = old.iter().zip(0i64..).map(|(s, n)| (s["origin"].as_str().unwrap_or_default().to_string(), database.to_string(), -n)).collect();
    let (mut gone, mut wrong) = (0, None);
    for i in over_keep(&rows, keep.saturating_sub(1)) {
        let id = old[i]["id"].as_str().unwrap_or_default();
        match delete(data, on, engine, database, id) {
            Ok(_) => gone += 1,
            Err(e) => wrong = Some(format!("the snapshot was taken, but the old one {id} could not be deleted: {e}")),
        }
    }
    (gone, wrong)
}

/// Whether a server of version `new` has the data one of version `old` had: the same version, or
/// a patch or minor update of it. Another line can be a server with its own data.
fn same_data(engine: &str, old: &Value, new: &Value) -> bool {
    let updated = |a: &str, b: &str| match engine {
        "postgres" => crate::databases::pg_upgrade::plan(a, b) == Ok(crate::databases::pg_upgrade::Kind::Minor),
        _ => crate::databases::mysql_upgrade::plan(a, b) == Ok(crate::databases::mysql_upgrade::Kind::Patch),
    };
    old["server"] == new["server"] || old["server"].as_str().zip(new["server"].as_str()).is_some_and(|(a, b)| updated(a, b))
}

/// Which snapshots (origin, database, time) go when only the newest `keep` that a schedule took of
/// each database stay.
pub(crate) fn over_keep(list: &[(String, String, i64)], keep: usize) -> Vec<usize> {
    let mut mine: Vec<usize> = (0..list.len()).filter(|i| list[*i].0 == "schedule").collect();
    mine.sort_by_key(|i| (&list[*i].1, std::cmp::Reverse(list[*i].2)));
    let mut out: Vec<usize> = mine.chunk_by(|a, b| list[*a].1 == list[*b].1).flat_map(|of_one| of_one.iter().skip(keep).copied()).collect();
    out.sort_unstable();
    out
}

/// The server whose snapshots are asked for, among those EnvKit runs. Two versions can each have
/// a `shop`, so each lists its own.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// The extra version, None for the main server.
    pub instance: Option<String>,
    /// The main server's version, None when none is installed.
    pub main: Option<String>,
    /// The extra versions set up in EnvKit.
    pub extras: Vec<String>,
}

/// A snapshot of an extra version is that version's. Every other one is the main server's, also
/// one from a version that is gone: it is never listed nowhere. Without a main server the extra
/// versions have those.
fn of_server(on: &Scope, snapshot: &Value) -> bool {
    let from = snapshot["server"].as_str().filter(|v| on.main.as_deref() != Some(v) && on.extras.iter().any(|e| e == v));
    match (from, on.instance.as_deref()) {
        (Some(v), here) => here == Some(v),
        (None, None) => true,
        (None, Some(_)) => on.main.is_none(),
    }
}

/// The snapshot `id` of a database, refused when another server has it.
fn own_snapshot(on: &Scope, engine: &str, database: &str, sql: &Path) -> Result<Option<Value>, String> {
    let Some(found) = info(engine, database, sql) else { return Ok(None) };
    if of_server(on, &found) {
        return Ok(Some(found));
    }
    let from = found["from"].as_str().unwrap_or("the main MySQL/MariaDB");
    Err(format!("Snapshot {} of \"{database}\" is from {from}, not from this server.", found["id"].as_str().unwrap_or_default()))
}

/// Every snapshot file in a folder.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "sql") && p.file_stem().is_some_and(|s| valid_id(&s.to_string_lossy()))).collect()
}

/// The databases this server has snapshots of, also those that are gone: `[{database, count,
/// createdAt, size}]`, `createdAt` the newest one's, by name.
pub fn databases(data: &DataDir, on: &Scope, engine: &str) -> Result<Value, String> {
    let root = data.root().join("snapshots").join(disk_engine(engine)?);
    let mut found: std::collections::BTreeMap<String, (u64, String, u64)> = Default::default();
    for dir in std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        let folder = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        for sql in files_in(&dir) {
            // (The name as the server had it: a folder's case is the first snapshot's, and one that
            // isn't plain only the sidecar knows.)
            let plain = names::file_name(&folder) == folder;
            let side = sidecar(&sql);
            let of = side["database"].as_str().filter(|d| (engine == "postgres" || !plain) && names::file_name(d).eq_ignore_ascii_case(&folder));
            let Some(name) = of.or(plain.then_some(folder.as_str())).map(str::to_string) else { continue };
            if check_target(engine, &name).is_err() {
                continue;
            }
            let Some(s) = info(engine, &name, &sql).filter(|s| of_server(on, s)) else { continue };
            let e = found.entry(name).or_default();
            e.0 += 1;
            e.1 = e.1.clone().max(s["createdAt"].as_str().unwrap_or_default().to_string());
            e.2 += s["size"].as_u64().unwrap_or(0);
        }
    }
    Ok(found.into_iter().map(|(database, (count, at, size))| json!({ "database": database, "count": count, "createdAt": at, "size": size })).collect())
}

/// This server's, newest first, by the sidecar's createdAt, then the id (numeric suffixes in order).
pub fn list(data: &DataDir, on: &Scope, engine: &str, database: &str) -> Result<Value, String> {
    names::check(engine, database)?;
    let mut out: Vec<Value> = files_in(&folder(data, engine, database)?).iter().filter_map(|sql| info(engine, database, sql)).filter(|v| of_server(on, v)).collect();
    let key = |v: &Value| {
        let id = v["id"].as_str().unwrap_or("").to_string();
        let n: u64 = id.get(16..).and_then(|s| s.parse().ok()).unwrap_or(1);
        (v["createdAt"].as_str().unwrap_or("").to_string(), id.get(..15).unwrap_or("").to_string(), n)
    };
    out.sort_by_key(|v| std::cmp::Reverse(key(v)));
    Ok(json!(out))
}

fn snapshot_path(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err(format!("Invalid snapshot id \"{id}\"."));
    }
    Ok(dir.join(format!("{id}.sql")))
}

/// Idempotent: a snapshot already removed elsewhere is not an error.
pub fn delete(data: &DataDir, on: &Scope, engine: &str, database: &str, id: &str) -> Result<Value, String> {
    names::check(engine, database)?;
    let dir = folder(data, engine, database)?;
    let sql = snapshot_path(&dir, id)?;
    // (One that is there but another database's stays.)
    if own_snapshot(on, engine, database, &sql)?.is_some() || !sql.exists() {
        // (Its sidecar only after it: without one it would count as the main server's.)
        if let Err(e) = std::fs::remove_file(&sql).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) {
            return Err(format!("{}: {e}", sql.display()));
        }
        let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
    }
    list(data, on, engine, database)
}

/// What goes to the client around a file, and how.
#[derive(Clone, Copy, Default)]
struct Feed<'a> {
    before: &'a str,
    /// PostgreSQL: all of the file or nothing of it, in one transaction.
    whole: bool,
    /// The file comes from this very server: nothing in it is rewritten.
    own: bool,
}

/// Printed by psql once a `whole` file is committed. A dump cut off inside its rows takes the
/// COMMIT for one more row, and psql ends well with nothing imported.
const COMMITTED: &str = "envkit-committed";

/// Feeds `file` (plain `.sql`, or `.sql.gz` decompressed on the way) to the client, inside
/// `database`. psql is told to stop at the first failed statement (it exits 0 otherwise).
fn import_file(data: &DataDir, ports: &Ports, engine: &str, database: &str, file: &Path) -> Result<(), String> {
    import_file_with(data, ports, engine, database, file, Feed::default(), &|_, _| {})
}

/// Counts the bytes read from the file (the compressed bytes of a `.sql.gz`, as Electron).
struct CountingRead<'a, R> {
    inner: R,
    n: u64,
    on: &'a dyn Fn(u64),
}

impl<R: Read> Read for CountingRead<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let k = self.inner.read(buf)?;
        self.n += k as u64;
        (self.on)(self.n);
        Ok(k)
    }
}

/// The most MariaDB/MySQL take for one statement (both cap max_allowed_packet at 1G).
const IMPORT_PACKET: u64 = 1 << 30;

/// What [`raise_packet`] left the server with.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Packet {
    /// Raised to 1G; the value to put back.
    Raised(u64),
    /// It was at 1G already.
    AtMost,
    /// Not known, or it could not be raised (no right to SET GLOBAL).
    Unknown,
}

/// For an import: the server's max_allowed_packet raised to 1G for the connections opened
/// meanwhile (the import's). A dump's extended INSERT
/// can be bigger than the 64M EnvKit's my.ini sets, and the server then drops the connection:
/// "ERROR 2013 (HY000) at line 3783: Lost connection to MySQL server during query".
/// Runtime only (SET GLOBAL): my.ini, the user's setting, stays as it is.
fn raise_packet(data: &DataDir, ports: &Ports) -> Packet {
    let read = || crate::databases::db::sql(data, ports, "mariadb", None, "SELECT @@global.max_allowed_packet;").ok()?.trim().parse::<u64>().ok();
    let Some(now) = read() else { return Packet::Unknown };
    if now >= IMPORT_PACKET {
        return Packet::AtMost;
    }
    match crate::databases::db::sql(data, ports, "mariadb", None, &format!("SET GLOBAL max_allowed_packet = {IMPORT_PACKET};")) {
        Ok(_) => Packet::Raised(now),
        Err(_) => Packet::Unknown,
    }
}

/// The server's error log and its size now, to read later what an import made it say. None for a
/// server that doesn't log to a file on this computer.
fn server_log(data: &DataDir, ports: &Ports) -> Option<(PathBuf, u64)> {
    let said = crate::databases::db::sql(data, ports, "mariadb", None, "SELECT @@global.datadir, @@global.log_error;").ok()?;
    let (dir, log) = said.trim_end_matches(['\r', '\n']).split_once('\t')?;
    if log.is_empty() || log == "stderr" {
        return None;
    }
    let path = Path::new(dir).join(log);
    let len = std::fs::metadata(&path).ok()?.len();
    Some((path, len))
}

/// The hint for an import the server cut off (ERROR 2013 or 2006) although it took statements of up
/// to 1G: a statement too big is then not the reason, so [`import_hint`]'s advice would send the
/// user to the wrong setting. `said`: the errors the server logged since the import began.
fn server_stopped_hint(err: &str, said: Option<&str>) -> Option<String> {
    if !["ERROR 2013 ", "ERROR 2006 "].iter().any(|c| err.contains(c)) {
        return None;
    }
    let log = match said {
        Some(said) => format!("Its error log says: {said}"),
        None => "See its error log on the Logs page.".to_string(),
    };
    Some(format!(" The server dropped the connection during the import. Max allowed packet is not the reason (EnvKit had it at 1 GB, the most there is): the server most likely stopped or restarted. {log}"))
}

/// MariaDB/MySQL's "ERROR 1005 … (errno: 150 "Foreign key constraint is incorrectly formed")":
/// a CREATE TABLE whose foreign key points at a table the file
/// hasn't created yet, or at a column of another type or collation. A dump made by a tool that
/// leaves out mysqldump's `SET FOREIGN_KEY_CHECKS=0` header, or one cut by hand.
/// InnoDB's errno 121 on CREATE TABLE: a foreign key's name is taken, as each one is used once per
/// database.
pub(crate) const MYSQL_FK_NAME_HINT: &str = " One of this table's foreign keys has a name another table in the database already uses (each CONSTRAINT name can be used once per database): rename it in the file, or, if the tables are left from an earlier import, import into a new, empty database.";

pub(crate) const MYSQL_FK_HINT: &str = " A table's foreign key points at a table the file creates later (or never), or at a column of another type: export the database again with mysqldump (it turns the checks off while it loads), or put SET FOREIGN_KEY_CHECKS=0; at the top of the file.";

/// psql's `ERROR:  cannot drop constraint … because other objects depend on it` (2BP01):
/// a pg_dump --clean file drops its tables' keys, and tables
/// of this database that the file doesn't hold still point at them.
fn pg_dependents_left(err: &str) -> bool {
    err.lines().any(|l| l.contains("ERROR:  cannot drop ") && l.contains(" because other objects depend on it"))
}

pub(crate) const PG_DEPENDENTS_HINT: &str = " The file drops and creates its tables again (pg_dump --clean), but other tables of this database, which the file doesn't hold, still refer to them: import it into a new, empty database.";

/// A MariaDB/MySQL import the server cut off: ERROR 2013 (lost during the query), 2006 (gone
/// away) or 1153 (packet bigger than max_allowed_packet), with what to look at. ERROR 1050
/// (table already exists): an import runs against the database as it is, so a dump without
/// DROP TABLE IF EXISTS fails on a database that already has its tables.
/// PostgreSQL's own (`ERROR:  schema "x" already exists`, or a relation, type,
/// function…): a pg_dump made without --clean stops on the first object the database has.
fn import_hint(err: &str) -> &'static str {
    if err.contains("ERROR 1005 ") && err.contains("errno: 150") {
        MYSQL_FK_HINT
    } else if err.contains("ERROR 1005 ") && err.contains("errno: 121 ") {
        MYSQL_FK_NAME_HINT
    } else if pg_dependents_left(err) {
        PG_DEPENDENTS_HINT
    } else if ["ERROR 2013 ", "ERROR 2006 ", "ERROR 1153 "].iter().any(|c| err.contains(c)) {
        " The server dropped the connection during the import: usually one statement is bigger than the server's Max allowed packet (Services → MySQL), or the server stopped (see its error log on the Logs page)."
    } else if err.contains("ERROR 1050 ") {
        " The file creates a table this database already has and doesn't drop it first (no DROP TABLE IF EXISTS): import it into a new, empty database, or export it again with DROP TABLE statements."
    } else if err.contains("ERROR 1146 ") {
        " The file uses a table or view it hasn't created yet: usually a view written before the table or view it reads from (some export tools write views in name order), or one left out of the export. Export the database again with mysqldump (it orders them for you), or move that view's CREATE after the ones it uses."
    } else if pg_already_exists(err) {
        " The file creates a schema or table this database already has and doesn't drop it first (no DROP … IF EXISTS): import it into a new, empty database, or export it again with pg_dump --clean --if-exists."
    } else if pg_mysql_dump(err) {
        PG_MYSQL_DUMP_HINT
    } else if pg_missing_role(err) {
        " The file gives its tables to a user (role) this server doesn't have, as a dump from another server does: create that user first (Databases → Users), or export again with pg_dump --no-owner --no-privileges."
    } else {
        ""
    }
}

/// MySQL's ERROR 1062 (duplicate entry), 1068 (multiple primary key) and 1061 (duplicate key
/// name) from a file the user imports into a database that was already there: a dump that doesn't
/// drop its tables first (phpMyAdmin writes `CREATE TABLE IF NOT EXISTS`, the rows, then
/// `ALTER TABLE … ADD PRIMARY KEY`) adds its rows and keys to the table that is there. Not part
/// of [`import_hint`]: a snapshot or backup restore uses that too, and EnvKit's own dump failing this way is not the user's file.
fn existing_table_hint(engine: &str, err: &str) -> &'static str {
    if engine == "mariadb" && ["ERROR 1062 ", "ERROR 1068 ", "ERROR 1061 "].iter().any(|c| err.contains(c)) {
        MYSQL_EXISTING_TABLE_HINT
    } else {
        ""
    }
}

pub(crate) const MYSQL_EXISTING_TABLE_HINT: &str = " The file adds a row or a key the table already has. Usually the table was in this database before the import and the file doesn't drop it first: drop that table and import again, or import into a new, empty database. If the table is new, the file itself holds the row or key twice.";

/// psql's `ERROR:  <kind> "<name>" already exists` (42P06 schema, 42P07 relation, 42710 type…).
fn pg_already_exists(err: &str) -> bool {
    err.lines().any(|l| l.contains("ERROR:  ") && l.trim_end().ends_with("already exists") && l.contains('"'))
}

/// psql's `invalid command \<word>` for anything but pg_dump's own `\restrict` lines: a
/// backslash outside a string, which psql reads as one of its own commands. A MySQL/MariaDB dump
/// escapes quotes inside its strings with a backslash (`'it\'s'`, `\"`), so psql's string ends
/// early and the next `\"` is a "command".
fn pg_mysql_dump(err: &str) -> bool {
    err.lines().any(|l| {
        l.split_once("invalid command \\").is_some_and(|(_, cmd)| !cmd.starts_with("restrict") && !cmd.starts_with("unrestrict"))
    })
}

pub(crate) const PG_MYSQL_DUMP_HINT: &str = " This looks like a MySQL or MariaDB export, not a PostgreSQL one (it escapes quotes inside its strings with a backslash, which psql reads as a command): import it into a MySQL database instead, or export the data again with pg_dump.";

/// psql's `ERROR:  role "<name>" does not exist` (42704): a pg_dump made without --no-owner
/// carries `ALTER … OWNER TO <role>` and GRANTs for the source server's roles.
/// English only: lc_messages translates it, and then no hint.
fn pg_missing_role(err: &str) -> bool {
    err.lines().any(|l| l.contains("ERROR:  role \"") && l.trim_end().ends_with("\" does not exist"))
}

/// `import_file`, telling `on(bytes read, file size)` as the file is fed to the client.
fn import_file_with(data: &DataDir, ports: &Ports, engine: &str, database: &str, file: &Path, feed: Feed<'_>, on: &dyn Fn(u64, u64)) -> Result<(), String> {
    if engine != "mariadb" {
        return import_file_run(data, ports, engine, database, file, feed, on).map_err(|e| format!("{e}{}", import_hint(&e)));
    }
    let packet = raise_packet(data, ports);
    let log = server_log(data, ports);
    let r = import_file_run(data, ports, engine, database, file, feed, on).map_err(|e| {
        let said = log.as_ref().and_then(|(path, from)| crate::services::supervisor::mysql_errors_since(path, *from, 4));
        let stopped = if packet == Packet::Unknown { None } else { server_stopped_hint(&e, said.as_deref()) };
        format!("{e}{}", stopped.as_deref().unwrap_or_else(|| import_hint(&e)))
    });
    if let Packet::Raised(v) = packet {
        let _ = crate::databases::db::sql(data, ports, "mariadb", None, &format!("SET GLOBAL max_allowed_packet = {v};"));
    }
    r
}

fn import_file_run(data: &DataDir, ports: &Ports, engine: &str, database: &str, file: &Path, feed: Feed<'_>, on: &dyn Fn(u64, u64)) -> Result<(), String> {
    let client = tool_on(data, ports, engine, "client")?;
    // Classic's dropPsqlRestrict: only for a psql that doesn't know those lines, or says nothing usable.
    let drop_restrict = engine != "mariadb"
        && crate::base::process::std_command(client.clone()).arg("--version").output().ok().and_then(|o| psql_knows_restrict(&String::from_utf8_lossy(&o.stdout))) != Some(true);
    let mut cmd = crate::base::process::std_command(client);
    if engine == "mariadb" {
        // The client's own limit too (16M by default): a statement bigger than it never leaves.
        cmd.args(conn_args(data, ports, engine, Some(database))).args([format!("--max-allowed-packet={IMPORT_PACKET}").as_str(), "--default-character-set=utf8mb4"]);
    } else {
        cmd.args(conn_args(data, ports, engine, Some(database))).args(["-X", "-q", "-v", "ON_ERROR_STOP=1"]);
    }
    crate::databases::db::root_env(&mut cmd, engine, ports);
    let whole = feed.whole && engine != "mariadb";
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(if whole { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| crate::databases::db::client_not_started(Path::new(cmd.get_program()), &e))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    // Drained while the file is fed: a client that writes more than a pipe's worth of errors
    // (one per failed statement) would otherwise block on stderr while we block on its stdin.
    let mut err_pipe = child.stderr.take().ok_or("no stderr")?;
    let errors = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.read_to_end(&mut buf);
        buf
    });
    let printed = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            buf
        })
    });
    let raw = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let total = raw.metadata().map(|m| m.len()).unwrap_or(0);
    let tell = |n: u64| on(n, total);
    let src = CountingRead { inner: raw, n: 0, on: &tell };
    let gz = file.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("gz"));
    let mut reader: Box<dyn Read> = if gz { Box::new(flate2::read::GzDecoder::new(src)) } else { Box::new(src) };
    // A MySQL 8/9 dump into MariaDB: its utf8mb4_0900_* collations and /*!80016 */ parts are
    // rewritten on the way, as the Laragon import does (ERROR 1273
    // Unknown collation: 'utf8mb4_0900_ai_ci'). A MySQL server gets the file as it is.
    let to_mariadb = engine == "mariadb" && !feed.own && server_is_mariadb(data, ports);
    let begin = if whole { "BEGIN;\n" } else { "" };
    let fed = stdin
        .write_all(format!("{begin}{}", feed.before).as_bytes())
        .and_then(|()| {
            if drop_restrict {
                copy_without_restrict(reader, &mut stdin)
            } else if to_mariadb {
                copy_for_mariadb(reader, &mut stdin)
            } else {
                std::io::copy(&mut reader, &mut stdin).map(|_| ())
            }
        })
        // (Not reached when the file could not be read to its end: psql then rolls back.)
        .and_then(|()| if whole { stdin.write_all(format!("\nCOMMIT;\n\\echo {COMMITTED}\n").as_bytes()) } else { Ok(()) });
    drop(stdin);
    let status = child.wait().map_err(|e| e.to_string())?;
    let stderr = errors.join().unwrap_or_default();
    if !status.success() {
        return Err(crate::databases::db::client_error(data, ports, engine, &String::from_utf8_lossy(&stderr)));
    }
    // A client that exits 0 before reading everything still counts as a failed import.
    fed.map_err(|e| format!("reading {}: {e}", file.display()))?;
    let printed = printed.and_then(|t| t.join().ok()).unwrap_or_default();
    if whole && !String::from_utf8_lossy(&printed).lines().any(|l| l.trim() == COMMITTED) {
        return Err("the dump ends in the middle of a table's rows, so none of it was imported.".into());
    }
    Ok(())
}

/// The databases a site backup's restore writes to (`site_backup::restore`).
pub(crate) struct SiteDatabases<'a> {
    pub data: &'a DataDir,
    pub ports: &'a Ports,
}

/// Before a dump becomes all of a PostgreSQL database (a backup's, or the kept copy): nothing of
/// what is there now stays, and `public` is as a new database has it (the dump only has what
/// differs from that). What is in no schema goes by name, or a dump that has it too would fail.
const PG_EMPTY: &str = "SET lock_timeout = '30s';
SET client_min_messages = warning;
DO $envkit$
DECLARE s name;
BEGIN
  FOR s IN SELECT evtname FROM pg_catalog.pg_event_trigger LOOP
    EXECUTE pg_catalog.format('DROP EVENT TRIGGER IF EXISTS %I CASCADE', s);
  END LOOP;
  FOR s IN SELECT pubname FROM pg_catalog.pg_publication LOOP
    EXECUTE pg_catalog.format('DROP PUBLICATION IF EXISTS %I CASCADE', s);
  END LOOP;
  PERFORM pg_catalog.lo_unlink(oid) FROM pg_catalog.pg_largeobject_metadata;
  FOR s IN SELECT nspname FROM pg_catalog.pg_namespace WHERE nspname !~ '^pg_' AND nspname <> 'information_schema' LOOP
    EXECUTE pg_catalog.format('DROP SCHEMA IF EXISTS %I CASCADE', s);
  END LOOP;
  CREATE SCHEMA public;
  COMMENT ON SCHEMA public IS 'standard public schema';
  IF pg_catalog.current_setting('server_version_num')::int >= 150000 THEN
    ALTER SCHEMA public OWNER TO pg_database_owner;
    GRANT USAGE ON SCHEMA public TO PUBLIC;
  ELSE
    GRANT ALL ON SCHEMA public TO PUBLIC;
  END IF;
END
$envkit$;
";

/// The statements that empty a MySQL/MariaDB database without dropping it (which would take its
/// events, character set and grants along). `rows`: `<kind>\t<hex of the name>` per object.
fn mysql_empty(rows: &str) -> String {
    let mut out = String::from("SET SESSION lock_wait_timeout = 60;\nSET FOREIGN_KEY_CHECKS = 0;\n");
    for (kind, hex) in rows.lines().filter_map(|l| l.trim().split_once('\t')) {
        let name = names::ident("mariadb", &names::from_hex(hex));
        let kind = match kind {
            "VIEW" | "SEQUENCE" | "PROCEDURE" | "FUNCTION" | "PACKAGE" | "PACKAGE BODY" => kind,
            _ => "TABLE",
        };
        out += &format!("DROP {kind} IF EXISTS {name};\n");
    }
    out + "SET FOREIGN_KEY_CHECKS = 1;\n"
}

/// Lines of a dump that differ each time it is made.
fn changing_line(line: &[u8]) -> bool {
    line.starts_with(b"-- Dump completed") || is_restrict_line(line)
}

/// Whether two dumps say the same, a line at a time (they can be several GB).
fn same_dump(a: impl Read, b: impl Read) -> std::io::Result<bool> {
    use std::io::BufRead;
    let (mut a, mut b) = (std::io::BufReader::with_capacity(1 << 16, a), std::io::BufReader::with_capacity(1 << 16, b));
    let next = |r: &mut dyn BufRead, line: &mut Vec<u8>| -> std::io::Result<()> {
        loop {
            line.clear();
            if r.read_until(b'\n', line)? == 0 || !changing_line(line) {
                return Ok(());
            }
        }
    };
    let (mut x, mut y) = (vec![], vec![]);
    loop {
        next(&mut a, &mut x)?;
        next(&mut b, &mut y)?;
        if x != y {
            return Ok(false);
        }
        if x.is_empty() {
            return Ok(true);
        }
    }
}

impl SiteDatabases<'_> {
    fn unit(engine: &str) -> &'static str {
        if engine == "mysql" { "mariadb" } else { "postgres" }
    }

    /// Whether `db` is, now, what `copy` holds.
    fn unchanged(&self, unit: &str, db: &str, copy: &Path) -> Result<bool, String> {
        let mut cmd = dump_command(self.data, self.ports, unit, db, Dump::Exact)?;
        let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        let out = child.stdout.take().ok_or("no stdout")?;
        let same = std::fs::File::open(copy).and_then(|f| same_dump(out, f));
        // (A dump cut short, by its own failure or because it differs, never matches.)
        let _ = child.wait();
        same.map_err(|e| e.to_string())
    }
}

/// What `site_backup::Databases` asks for (the engine connects the two, engine_site_restore.rs).
impl SiteDatabases<'_> {
    pub(crate) fn exists(&self, engine: &str, db: &str) -> Result<bool, String> {
        let unit = Self::unit(engine);
        if tool_on(self.data, self.ports, unit, "client").is_err() {
            return Err(if unit == "mariadb" { "MySQL/MariaDB client is not available for restore.".into() } else { "PostgreSQL client is not available for restore.".into() });
        }
        names::check(unit, db)?;
        if unit == "mariadb" && crate::databases::db_users::is_system_database(unit, db) {
            return Err(format!("\"{db}\" is the server's own database."));
        }
        database_exists(self.data, self.ports, unit, db)
    }

    pub(crate) fn keep(&self, engine: &str, db: &str) -> Result<PathBuf, String> {
        let made = create_with(self.data, self.ports, Self::unit(engine), db, Dump::Exact, &[])?;
        made["path"].as_str().map(PathBuf::from).ok_or_else(|| "snapshot vanished".into())
    }

    pub(crate) fn listed(&self, engine: &str, db: &str) -> bool {
        check_target(Self::unit(engine), db).is_ok()
    }

    pub(crate) fn create(&self, engine: &str, db: &str) -> Result<(), String> {
        crate::databases::db::run(self.data, self.ports, Self::unit(engine), "create", Some(db)).map(|_| ())
    }

    pub(crate) fn import(&self, engine: &str, db: &str, sql: &Path, existed: bool) -> Result<(), String> {
        // PostgreSQL's dumps have no DROP: over the tables that are there they always failed
        // ("already exists"). The backup's database takes the place of this one.
        let before = if existed && engine != "mysql" { PG_EMPTY } else { "" };
        import_file_with(self.data, self.ports, Self::unit(engine), db, sql, Feed { before, whole: existed, own: false }, &|_, _| {})
    }

    pub(crate) fn put_back(&self, engine: &str, db: &str, copy: &Path) -> Result<(), String> {
        let unit = Self::unit(engine);
        if self.unchanged(unit, db, copy).unwrap_or(false) {
            return Ok(());
        }
        let before = if unit == "mariadb" {
            mysql_empty(&crate::databases::db::sql(self.data, self.ports, unit, Some(db), "SELECT TABLE_TYPE, HEX(TABLE_NAME) FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE(); SELECT ROUTINE_TYPE, HEX(ROUTINE_NAME) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = DATABASE();")?)
        } else {
            PG_EMPTY.to_string()
        };
        import_file_with(self.data, self.ports, unit, db, copy, Feed { before: &before, whole: true, own: true }, &|_, _| {})
    }

    pub(crate) fn drop_made(&self, engine: &str, db: &str) -> Result<(), String> {
        crate::databases::db::run(self.data, self.ports, Self::unit(engine), "drop", Some(db)).map(|_| ())
    }

    pub(crate) fn discard(&self, copy: &Path) {
        let _ = std::fs::remove_file(copy);
        let _ = std::fs::remove_file(copy.with_extension("json"));
        // Only an empty one goes.
        let _ = copy.parent().map(std::fs::remove_dir);
    }
}

/// Whether the server has this database. A server that can't say is an error: "no" would mean
/// nothing to keep before it is dropped or written over.
pub(crate) fn database_exists(data: &DataDir, ports: &Ports, engine: &str, database: &str) -> Result<bool, String> {
    if engine != "mariadb" {
        return Ok(crate::databases::db::every_database(data, ports, engine)?.iter().any(|d| d == database));
    }
    Ok(mysql_schema(data, ports, database)?.is_some())
}

/// A database by its exact name, or, where `Shop` and `shop` are one (Windows and macOS), by that.
fn mysql_schema(data: &DataDir, ports: &Ports, database: &str) -> Result<Option<crate::databases::db::Schema>, String> {
    let (one_case, mut all) = crate::databases::db::mysql_schemas(data, ports)?;
    let at = all.iter().position(|s| s.name == database).or_else(|| all.iter().position(|s| one_case && s.name.to_lowercase() == database.to_lowercase()));
    Ok(at.map(|i| all.swap_remove(i)))
}

/// What a database has that its dump doesn't: MySQL's default character set and collation;
/// PostgreSQL's owner, the grants on the database, and the `roles` its objects name. Null when the
/// server doesn't say.
fn around(data: &DataDir, ports: &Ports, engine: &str, database: &str) -> Value {
    if engine != "mariadb" {
        let ask = "SELECT json_build_object(
  'owner', (SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = current_database()),
  'grants', (SELECT json_agg(json_build_object('to', CASE WHEN a.grantee <> 0 THEN pg_get_userbyid(a.grantee) END, 'privilege', a.privilege_type, 'option', a.is_grantable)) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = current_database()),
  'roles', (SELECT json_agg(DISTINCT r.rolname) FROM pg_shdepend s JOIN pg_roles r ON r.oid = s.refobjid WHERE s.refclassid = 'pg_authid'::regclass AND s.dbid = (SELECT oid FROM pg_database WHERE datname = current_database())))::text";
        return crate::databases::db::sql(data, ports, engine, Some(database), ask).ok().and_then(|o| serde_json::from_str(o.trim()).ok()).unwrap_or(Value::Null);
    }
    match mysql_schema(data, ports, database) {
        Ok(Some(s)) => json!({ "characterSet": s.character_set, "collation": s.collation }),
        _ => Value::Null,
    }
}

/// The statement that gives a new MySQL/MariaDB database its character set back.
fn charset_statement(database: &str, around: &Value) -> Option<String> {
    let word = |k: &str| around[k].as_str().filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    Some(format!("ALTER DATABASE {} CHARACTER SET {} COLLATE {};", names::ident("mariadb", database), word("characterSet")?, word("collation")?))
}

/// The statements that give a new PostgreSQL database its owner and grants back, for the `users`
/// this server has.
fn pg_access(database: &str, around: &Value, users: &[String]) -> Vec<String> {
    let (db, has) = (names::pg_ident(database), |u: &str| users.iter().any(|x| x == u));
    let owner = around["owner"].as_str().filter(|o| has(o));
    let mut out: Vec<String> = owner.iter().map(|o| format!("ALTER DATABASE {db} OWNER TO {};", names::pg_ident(o))).collect();
    // (No list of grants: the server's defaults, which a new database has.)
    let Some(grants) = around["grants"].as_array() else { return out };
    out.push(format!("REVOKE ALL ON DATABASE {db} FROM PUBLIC;"));
    for g in grants {
        let to = match g["to"].as_str() {
            Some(u) if around["owner"] == *u || !has(u) => continue,
            Some(u) => names::pg_ident(u),
            None => "PUBLIC".into(),
        };
        if let Some(p) = g["privilege"].as_str().filter(|p| ["CREATE", "CONNECT", "TEMPORARY"].contains(p)) {
            out.push(format!("GRANT {p} ON DATABASE {db} TO {to}{};", if g["option"] == true { " WITH GRANT OPTION" } else { "" }));
        }
    }
    out
}

/// Imports a snapshot into its new, empty database, with what the dump doesn't have
/// ([`around`]). A PostgreSQL user that is gone since is there only while the dump loads: what it
/// owned becomes the server's own user's.
fn import_snapshot(data: &DataDir, ports: &Ports, engine: &str, database: &str, sql: &Path, around: &Value) -> Result<(), String> {
    if engine == "mariadb" {
        if let Some(Err(e)) = charset_statement(database, around).map(|s| crate::databases::db::sql(data, ports, engine, None, &s)) {
            tracing::warn!("{database}: its character set was not set: {e}");
        }
        return import_file(data, ports, engine, database, sql);
    }
    let users: Vec<String> = crate::databases::db::sql(data, ports, engine, None, "SELECT rolname FROM pg_roles")?.lines().map(|l| l.trim_end_matches('\r').to_string()).collect();
    let named = around["roles"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let lent: Vec<String> = named.filter(|r| !users.iter().any(|u| u == r)).map(names::pg_ident).filter(|r| crate::databases::db::sql(data, ports, engine, None, &format!("CREATE ROLE {r} NOLOGIN;")).is_ok()).collect();
    let done = import_file(data, ports, engine, database, sql);
    for r in &lent {
        if let Err(e) = crate::databases::db::sql(data, ports, engine, Some(database), &format!("REASSIGN OWNED BY {r} TO CURRENT_USER; DROP OWNED BY {r}; DROP ROLE {r};")) {
            tracing::warn!("{database}: the user {r} made for the restore was not removed: {e}");
        }
    }
    done?;
    for s in pg_access(database, around, &users) {
        if let Err(e) = crate::databases::db::sql(data, ports, engine, None, &s) {
            tracing::warn!("{database}: {s} failed after the restore: {e}");
        }
    }
    Ok(())
}

/// Safety snapshot (unless `safety` is false or there is nothing to keep) → drop → create → import.
#[allow(clippy::too_many_arguments)]
pub fn restore(data: &DataDir, ports: &Ports, on: &Scope, engine: &str, database: &str, id: &str, safety: bool) -> Result<Value, String> {
    check_target(engine, database)?;
    let dir = folder(data, engine, database)?;
    let sql = snapshot_path(&dir, id)?;
    let _held = hold(engine, ports, database);
    let restored = own_snapshot(on, engine, database, &sql)?.ok_or_else(|| format!("Snapshot not found: {id}"))?;
    // (Before anything is dropped: an older EnvKit kept a dump that was cut short.)
    dump_is_whole(&sql).map_err(|e| format!("Snapshot {id} of \"{database}\" can't be restored: {e}. Nothing was changed. What it has can still be imported from {}", sql.display()))?;
    tool_on(data, ports, engine, "client")?;
    let exists = database_exists(data, ports, engine, database)?;
    let kept = if safety && exists { Some(create_held(data, ports, engine, database)?) } else { None };
    let mut has = sidecar(&sql);
    if exists && has["characterSet"].is_null() && has["owner"].is_null() {
        has = around(data, ports, engine, database);
    }
    if exists {
        crate::databases::db::run(data, ports, engine, "drop", Some(database))?;
    }
    let made = crate::databases::db::run(data, ports, engine, "create", Some(database));
    made.and_then(|_| import_snapshot(data, ports, engine, database, &sql, &has)).map_err(|e| restore_failed(database, id, &e, kept.as_ref().and_then(|k| k["id"].as_str()), exists))?;
    Ok(json!({ "restored": restored, "safetySnapshot": kept }))
}

/// Why a restore failed, and what there is of the database now. `emptied`: it was there and was
/// dropped for the restore.
fn restore_failed(database: &str, id: &str, why: &str, kept: Option<&str>, emptied: bool) -> String {
    let left = match kept {
        Some(k) => format!(" The previous data is kept as snapshot {k}."),
        None if emptied => " The database was emptied for the restore and no copy of it was kept, so it is now empty or incomplete.".into(),
        None => String::new(),
    };
    format!("Failed to restore \"{database}\" from {id}: {why}{left}")
}

/// The same dump as a snapshot, to a file the user picked; no sidecar. A failed dump leaves
/// no partial file and never touches a file already at `dest`.
pub fn export(data: &DataDir, ports: &Ports, engine: &str, database: &str, dest: &Path) -> Result<Value, String> {
    check_target(engine, database)?;
    dump_with(data, ports, engine, database, dest, false).map_err(|e| format!("Failed to export \"{database}\": {e}"))?;
    let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    Ok(json!({ "path": dest, "size": size }))
}

/// Databases → ER diagram: the structure of one database, no data, as `{sql, dialect}`. The
/// dialect is `mysql` or `postgres`, the diagram tool's own names. Routines, triggers and events
/// are left out (their DELIMITER blocks and bodies are no part of the diagram).
pub fn schema(data: &DataDir, ports: &Ports, engine: &str, database: &str) -> Result<Value, String> {
    let dialect = check_target(engine, database)?;
    let mut cmd = crate::base::process::std_command(tool_on(data, ports, engine, "dump")?);
    cmd.args(conn_args(data, ports, engine, (engine != "mariadb").then_some(database)));
    cmd.args(schema_args(engine));
    crate::databases::db::root_env(&mut cmd, engine, ports);
    let failed = |why: &str| format!("Failed to read the structure of \"{database}\": {why}");
    if engine == "mariadb" {
        // (Asked without --compact, whose dump doesn't say what it is of.)
        let mut ask = crate::base::process::std_command(cmd.get_program());
        ask.args(conn_args(data, ports, engine, None)).args(["--single-transaction", "--default-character-set=utf8mb4"]);
        crate::databases::db::root_env(&mut ask, engine, ports);
        let name = mysql_dump_name(&ask, database).map_err(|e| failed(&e))?;
        cmd.args(names::mysql_dump_args(&name));
    }
    let o = run_capped(cmd, SCHEMA_LIMIT).map_err(|e| failed(&e))?;
    if !o.status.success() {
        return Err(failed(&crate::databases::db::client_error(data, ports, engine, &String::from_utf8_lossy(&o.stderr))));
    }
    let sql = String::from_utf8_lossy(&o.stdout);
    Ok(json!({ "sql": strip_meta_lines(&sql), "dialect": dialect }))
}

/// How long a schema dump may take; past it the dump is ended (it is waiting on a lock).
const SCHEMA_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The dump tool's arguments between the connection ones and the name. Neither dump takes a lock that could
/// hold up the user's own sessions: MariaDB/MySQL reads in one transaction instead of
/// `LOCK TABLES … READ`, and pg_dump gives up on a table lock after 10 s.
fn schema_args(engine: &str) -> &'static [&'static str] {
    if engine == "mariadb" {
        // --compact: no DROP TABLE and no /*!40101 SET ... */ wrappers, only the CREATE TABLEs.
        &["--no-data", "--single-transaction", "--skip-lock-tables", "--compact", "--skip-comments", "--skip-routines", "--skip-triggers", "--skip-events", "--default-character-set=utf8mb4"]
    } else {
        &["--schema-only", "--no-owner", "--no-privileges", "--lock-wait-timeout=10s"]
    }
}

/// pg_dump's psql meta-commands (`\restrict`, `\unrestrict`, PostgreSQL 17.6+) are no SQL.
/// Also normalizes line endings to LF (CRLF and a lone CR): the diagram tool keeps the SQL in a
/// textarea, which does the same, so a "same SQL?" check against its storage would fail otherwise.
fn strip_meta_lines(sql: &str) -> String {
    sql.replace("\r\n", "\n").replace('\r', "\n").lines().filter(|l| !l.starts_with('\\')).map(|l| format!("{l}\n")).collect()
}

/// pg_dump 17.6 / 16.10 / 15.14 / 14.19 / 13.22 (and 18) write `\restrict <key>` at the top of a
/// plain dump and `\unrestrict <key>` at the end (CVE-2025-8714). An older psql stops on the first
/// one with `invalid command \restrict` (ON_ERROR_STOP), so such a dump never imported (classic's
/// psqlKnowsRestrict). Some(true/false) from `psql --version`, None when the output is unknown.
fn psql_knows_restrict(version_output: &str) -> Option<bool> {
    let rest = &version_output[version_output.find("psql")? + 4..];
    let line = rest[rest.find(|c: char| c.is_ascii_digit())?..].lines().next().unwrap_or("");
    let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>();
    let major_s = digits(line);
    let major: u32 = major_s.parse().ok()?;
    let minor: u32 = line[major_s.len()..].strip_prefix('.').map(digits).and_then(|m| m.parse().ok()).unwrap_or(0);
    let first = match major {
        18.. => return Some(true),
        17 => 6,
        16 => 10,
        15 => 14,
        14 => 19,
        13 => 22,
        _ => return Some(false),
    };
    Some(minor >= first)
}

/// A whole `\restrict …` / `\unrestrict …` line (LF or CR LF).
fn is_restrict_line(line: &[u8]) -> bool {
    let l = line.strip_suffix(b"\n").unwrap_or(line);
    let l = l.strip_suffix(b"\r").unwrap_or(l);
    [&b"\\restrict"[..], &b"\\unrestrict"[..]].iter().any(|k| l.strip_prefix(*k).is_some_and(|t| t.is_empty() || t[0] == b' ' || t[0] == b'\t'))
}

/// Copies a dump to psql line by line, leaving out the `\restrict` / `\unrestrict` lines.
fn copy_without_restrict(reader: impl Read, to: &mut impl Write) -> std::io::Result<()> {
    use std::io::BufRead;
    let mut r = std::io::BufReader::with_capacity(1 << 16, reader);
    let mut w = std::io::BufWriter::with_capacity(1 << 16, to);
    let mut line = Vec::new();
    while {
        line.clear();
        r.read_until(b'\n', &mut line)? > 0
    } {
        if !is_restrict_line(&line) {
            w.write_all(&line)?;
        }
    }
    w.flush()
}

/// The running MySQL-family server is MariaDB (`SELECT VERSION()` says so). Unknown → false:
/// the file then goes as it is, as before.
fn server_is_mariadb(data: &DataDir, ports: &Ports) -> bool {
    crate::databases::db::sql(data, ports, "mariadb", None, "SELECT VERSION();").is_ok_and(|v| v.to_ascii_lowercase().contains("mariadb"))
}

#[allow(clippy::unwrap_used)] // constant patterns
fn mariadb_rewrites() -> &'static (regex::bytes::Regex, Vec<(regex::bytes::Regex, &'static str)>) {
    static R: std::sync::OnceLock<(regex::bytes::Regex, Vec<(regex::bytes::Regex, &'static str)>)> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        let rules = crate::importing::laragon_db::DUMP_REWRITES;
        let any = regex::bytes::Regex::new(&rules.iter().map(|(re, _)| format!("(?:{re})")).collect::<Vec<_>>().join("|")).unwrap();
        (any, rules.iter().map(|(re, to)| (regex::bytes::Regex::new(re).unwrap(), *to)).collect())
    })
}

/// One dump line made acceptable to MariaDB (bytes: a dump need not be UTF-8).
fn mariadb_line(line: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let (any, rules) = mariadb_rewrites();
    // Row data is never rewritten: a text value that mentions a collation stays as stored.
    let head = &line[..line.len().min(12)];
    if head.eq_ignore_ascii_case(b"INSERT INTO ") || head.eq_ignore_ascii_case(b"REPLACE INTO") || !any.is_match(line) {
        return std::borrow::Cow::Borrowed(line);
    }
    let mut out = line.to_vec();
    for (re, to) in rules {
        out = re.replace_all(&out, to.as_bytes()).into_owned();
    }
    std::borrow::Cow::Owned(out)
}

/// Copies a MySQL dump line by line, rewritten for MariaDB ([`mariadb_line`]).
fn copy_for_mariadb(reader: impl Read, to: &mut impl Write) -> std::io::Result<()> {
    use std::io::BufRead;
    let mut r = std::io::BufReader::with_capacity(1 << 16, reader);
    let mut w = std::io::BufWriter::with_capacity(1 << 16, to);
    let mut line = Vec::new();
    while {
        line.clear();
        r.read_until(b'\n', &mut line)? > 0
    } {
        w.write_all(&mariadb_line(&line))?;
    }
    w.flush()
}

/// Runs a command with its output captured, ending it after `limit`.
fn run_capped(mut cmd: std::process::Command, limit: std::time::Duration) -> Result<std::process::Output, String> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| crate::databases::db::client_not_started(Path::new(cmd.get_program()), &e))?;
    let drain = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let until = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if std::time::Instant::now() >= until => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {} s waiting for a table lock (another session holds it)", limit.as_secs()));
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    Ok(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

/// Imports a `.sql` / `.sql.gz` file into a database (created when missing). With `safety`,
/// a snapshot of the current data is taken first and named if the import fails.
pub fn import(data: &DataDir, ports: &Ports, engine: &str, database: &str, file: &Path, safety: bool) -> Result<Value, String> {
    import_with_progress(data, ports, engine, database, file, safety, &|_, _, _| {})
}

/// `import`, telling `on(bytes, total, percent)` each time the whole percent of the file read
/// changes (Electron's importDatabaseSqlFile onProgress: floor(bytes / total * 100)).
pub fn import_with_progress(data: &DataDir, ports: &Ports, engine: &str, database: &str, file: &Path, safety: bool, on: &dyn Fn(u64, u64, u64)) -> Result<Value, String> {
    check_target(engine, database)?;
    if !file.is_file() {
        return Err(format!("{} not found", file.display()));
    }
    let exists = database_exists(data, ports, engine, database)?;
    let kept = if safety && exists { Some(create(data, ports, engine, database)?) } else { None };
    if !exists {
        crate::databases::db::validate_name(database)?;
        crate::databases::db::run(data, ports, engine, "create", Some(database))?;
    }
    let bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let last = std::cell::Cell::new(None::<u64>);
    let step = |n: u64, total: u64| {
        let percent = (n.min(total) * 100).checked_div(total).unwrap_or(100);
        if last.get() != Some(percent) {
            last.set(Some(percent));
            on(n, total, percent);
        }
    };
    import_file_with(data, ports, engine, database, file, Feed::default(), &step).map_err(|e| {
        let note = kept.as_ref().and_then(|k| k["id"].as_str()).map(|k| format!(" The previous data is kept as snapshot {k}.")).unwrap_or_default();
        // A database made just now had no table before the import.
        let hint = if exists { existing_table_hint(engine, &e) } else { "" };
        format!("Failed to import {name} into \"{database}\": {e}{hint}{note}")
    })?;
    Ok(json!({ "database": database, "created": !exists, "bytes": bytes, "safetySnapshot": kept }))
}

/// A site clone's import (Electron's importMysqlDump / importPgDump): the database is created
/// when missing, then the dump is fed to the client. No safety snapshot.
pub(crate) fn import_into(data: &DataDir, ports: &Ports, engine: &str, database: &str, file: &Path) -> Result<(), String> {
    names::check(engine, database)?;
    if !database_exists(data, ports, engine, database)? {
        crate::databases::db::run(data, ports, engine, "create", Some(database))?;
    }
    import_file(data, ports, engine, database, file)
}

/// Writes a `.sql.gz` (for tests and callers that keep compressed dumps).
pub fn gzip(text: &[u8], to: &Path) -> std::io::Result<()> {
    let mut e = flate2::write::GzEncoder::new(std::fs::File::create(to)?, flate2::Compression::fast());
    e.write_all(text)?;
    e.finish().map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn snapshot_all_keeps_the_newest_scheduled_ones() {
        let row = |origin: &str, db: &str, at: i64| (origin.to_string(), db.to_string(), at);
        let l = [row("schedule", "shop", 1), row("schedule", "shop", 2), row("schedule", "shop", 3), row("", "shop", 0), row("before-drop", "shop", 0), row("schedule", "blog", 1)];
        assert_eq!(over_keep(&l, 2), [0]);
        assert_eq!(over_keep(&l, 0), [0, 1, 2, 5]);
        assert!(over_keep(&l, 3).is_empty());
    }

    #[test]
    fn a_scheduled_snapshot_only_deletes_its_own_jobs_old_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let dir = folder(&data, "mysql", "shop").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let on = Scope { instance: None, main: Some("11.8.10".into()), extras: vec![] };
        let put = |day: u32, side: Value| {
            let id = format!("202612{day:02}-020000");
            let mut all = json!({ "version": 1, "database": "shop", "server": "11.8.10", "createdAt": format!("2026-12-{day:02}T02:00:00.000Z") });
            all.as_object_mut().unwrap().extend(side.as_object().unwrap().clone());
            std::fs::write(dir.join(format!("{id}.sql")), "x").unwrap();
            std::fs::write(dir.join(format!("{id}.json")), all.to_string()).unwrap();
            id
        };
        let nightly = |day| put(day, json!({ "origin": "schedule", "job": "nightly" }));
        // Not the job's: by hand, before a drop, another job's, one from a terminal, another version's.
        put(1, json!({}));
        put(2, json!({ "origin": "before-drop" }));
        put(3, json!({ "origin": "schedule", "job": "weekly" }));
        put(4, json!({ "origin": "schedule" }));
        put(5, json!({ "origin": "schedule", "job": "nightly", "server": "10.11.20" }));
        std::fs::write(dir.join("mine.sql"), "x").unwrap();
        let ids = [6, 7, 8, 9].map(nightly);
        // The clock went back: the one just made is not the newest, and still the one that stays.
        let new = info("mysql", "shop", &dir.join(format!("{}.sql", ids[1]))).unwrap();
        assert_eq!(prune(&data, &on, "mysql", "shop", &new, 2), (2, None));
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.ends_with(".sql")).collect();
        left.sort();
        assert_eq!(left, ["01", "02", "03", "04", "05", "07", "09"].map(|d| format!("202612{d}-020000.sql")).into_iter().chain(["mine.sql".into()]).collect::<Vec<_>>());
        assert_eq!(prune(&data, &on, "mysql", "shop", &new, 2), (0, None));
        // The server got a patch update, which keeps its data: the job's copies from before it
        // count. One a version next to it made (gone since) stays that one's.
        put(10, json!({ "origin": "schedule", "job": "nightly", "server": null, "instance": "11.8.9" }));
        let on = Scope { main: Some("11.8.11".into()), ..on };
        let id = put(11, json!({ "origin": "schedule", "job": "nightly", "server": "11.8.11" }));
        let new = info("mysql", "shop", &dir.join(format!("{id}.sql"))).unwrap();
        assert_eq!(prune(&data, &on, "mysql", "shop", &new, 2), (1, None));
        assert!(["05", "09", "10", "11"].iter().all(|d| dir.join(format!("202612{d}-020000.sql")).exists()));
    }

    #[test]
    fn a_minor_update_of_postgres_does_not_end_its_retention() {
        let s = |v: &str| json!({ "engine": "postgres", "job": "nightly", "server": v });
        assert!(same_data("postgres", &s("17.4"), &s("17.6")) && same_data("postgres", &s("17.6"), &s("17.6")));
        assert!(!same_data("postgres", &s("16.9"), &s("17.6")) && !same_data("postgres", &json!({ "job": "nightly" }), &s("17.6")));
    }

    #[cfg(unix)]
    #[test]
    fn a_snapshot_is_for_its_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (_, file) = claim_id(tmp.path(), 1_766_000_000).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn an_export_leaves_the_users_part_file_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = tmp.path().join("shop.sql.part");
        std::fs::write(&mine, "a download of mine").unwrap();
        // (No dump tool in an empty data folder; on Linux, no server.)
        let ports = Ports { mysql: 1, postgres: 1, ..Default::default() };
        assert!(export(&DataDir::new(tmp.path().join("data")), &ports, "mysql", "shop", &tmp.path().join("shop.sql")).is_err());
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "a download of mine");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().flatten().filter(|e| e.path().is_file()).count(), 1, "and nothing of ours stays");
    }

    /// The message is all the user has: without a copy it must say what is left of the database.
    #[test]
    fn a_restore_that_failed_says_what_is_left() {
        let e = "ERROR 1064 (42000) at line 3";
        assert_eq!(restore_failed("shop", "20261224-101500", e, Some("20261225-101500"), true), "Failed to restore \"shop\" from 20261224-101500: ERROR 1064 (42000) at line 3 The previous data is kept as snapshot 20261225-101500.");
        assert_eq!(restore_failed("shop", "20261224-101500", e, None, true), "Failed to restore \"shop\" from 20261224-101500: ERROR 1064 (42000) at line 3 The database was emptied for the restore and no copy of it was kept, so it is now empty or incomplete.");
        assert_eq!(restore_failed("shop", "20261224-101500", e, None, false), "Failed to restore \"shop\" from 20261224-101500: ERROR 1064 (42000) at line 3");
    }

    // A real message (names changed): Error occurred in handler for 'envkit:db:import': Error: Failed to import shop_5_27_2026.sql into "shop_laravel12": ERROR 1273 (HY000) at line 15: Unknown collation: 'utf8mb4_0900_ai_ci' The previous data is kept as snapshot 20261202-104428.
    #[test]
    fn mysql8_dump_is_rewritten_for_mariadb() {
        let dump = b"-- MySQL dump 10.13  Distrib 8.0.36\n/*!40101 SET NAMES utf8mb4 */;\nCREATE TABLE `users` (\n  `name` varchar(255) COLLATE utf8mb4_0900_ai_ci NOT NULL\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci /*!80016 DEFAULT ENCRYPTION='N' */;\nINSERT INTO `users` VALUES ('caf\xe9');\n";
        let mut out = Vec::new();
        super::copy_for_mariadb(&dump[..], &mut out).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(!text.contains("0900"), "{text}");
        assert!(text.contains("COLLATE=utf8mb4_general_ci"));
        assert!(text.contains("/* 80016  DEFAULT ENCRYPTION='N' */"));
        assert!(text.contains("/*!40101 SET NAMES utf8mb4 */"), "older version comments stay");
        // A non-UTF-8 byte in the data goes through untouched.
        assert!(out.windows(6).any(|w| w == b"caf\xe9')"));
        assert_eq!(&*super::mariadb_line(b"INSERT INTO t VALUES (1);\n"), b"INSERT INTO t VALUES (1);\n");
        let row = b"INSERT INTO `posts` VALUES (1,'use utf8mb4_0900_ai_ci and utf8mb3');\n";
        assert_eq!(&*super::mariadb_line(row), &row[..], "row data stays as stored");
    }

    use super::*;

    #[test]
    fn a_name_no_server_has_never_reaches_the_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let (d, ports) = (DataDir::new(tmp.path()), crate::settings::config::Ports::default());
        let out = tmp.path().join("x.sql");
        for bad in ["", "a\nb", "a\0b"] {
            for engine in ["mariadb", "postgres"] {
                assert!(dump_to(&d, &ports, engine, bad, &out).unwrap_err().starts_with("invalid database name"), "{engine} {bad:?}");
                assert!(import_into(&d, &ports, engine, bad, &out).unwrap_err().starts_with("invalid database name"), "{engine} {bad:?}");
            }
        }
        assert!(!out.exists() && !tmp.path().join("x.sql.part").exists(), "nothing was started or written");
    }

    #[test]
    fn an_import_the_server_cut_off_says_why() {
        // "ERROR 2013 (HY000) at line 3783: Lost connection to MySQL server during query".
        for e in ["ERROR 2013 (HY000) at line 3783: Lost connection to MySQL server during query", "ERROR 2006 (HY000) at line 9: MySQL server has gone away", "ERROR 1153 (08S01) at line 2: Got a packet bigger than 'max_allowed_packet' bytes"] {
            assert!(import_hint(e).contains("Max allowed packet"), "{e}");
        }
        assert_eq!(import_hint("ERROR 1054 (42S22) at line 1: Unknown column"), "");
    }

    /// With the limit at 1G, "Max allowed packet" sent the user to a setting that could not help.
    #[test]
    fn an_import_cut_off_with_the_limit_at_its_most_points_at_the_server() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("mysql-error.log");
        std::fs::write(&log, "2026-12-26  9:00:00 0 [ERROR] InnoDB: an older problem\n").unwrap();
        let from = std::fs::metadata(&log).unwrap().len();
        let since = || crate::services::supervisor::mysql_errors_since(&log, from, 4);
        let e = "ERROR 2013 (HY000) at line 184833: Lost connection to server during query";
        assert_eq!(since(), None);
        let quiet = server_stopped_hint(e, since().as_deref()).unwrap();
        assert!(quiet.contains("most likely stopped or restarted") && quiet.ends_with("on the Logs page."), "{quiet}");

        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(b"2026-12-27  9:17:00 0 [Note] InnoDB: a note\n2026-12-27  9:17:01 0 [ERROR] InnoDB: The table is full\n").unwrap();
        let told = server_stopped_hint(e, since().as_deref()).unwrap();
        assert!(told.ends_with("Its error log says: [ERROR] InnoDB: The table is full"), "{told}");
        for hint in [&quiet, &told] {
            let shown = format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import backup.sql into \"shopdb\": {e}{hint}");
            assert!(!crate::app::error_report::is_benign(&shown), "still reported: {shown}");
        }
        // 1153 is the limit itself, and any other error has its own hint.
        assert_eq!(server_stopped_hint("ERROR 1153 (08S01) at line 2: Got a packet bigger than 'max_allowed_packet' bytes", None), None);
        assert_eq!(server_stopped_hint("ERROR 1050 (42S01) at line 2: Table 'a' already exists", None), None);
    }

    #[test]
    fn an_import_onto_existing_tables_says_what_to_do() {
        // A real message.
        let e = "ERROR 1050 (42S01) at line 30: Table 'pages' already exists";
        assert!(import_hint(e).contains("new, empty database"), "{e}");
        let shown = format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import store_main.sql into \"store_main\": {e}{} The previous data is kept as snapshot 20261128-132030.", import_hint(e));
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
        assert!(!crate::app::error_report::is_benign(&format!("Failed to import a.sql into \"a\": {e}")), "without the hint it is still reported");
        assert_eq!(IMPORT_PACKET, 1_073_741_824, "the servers' own cap");
    }

    #[test]
    fn an_import_that_uses_a_table_it_never_created_says_what_to_do() {
        // A real message.
        let e = "ERROR 1146 (42S02) at line 59532: Table 'shop_base.vw_orders_open_orders15' doesn't exist";
        assert!(import_hint(e).contains("mysqldump"), "{e}");
        let shown = format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import shop_base.sql into \"shop_base\": {e}{}", import_hint(e));
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
        assert!(!crate::app::error_report::is_benign(&format!("Failed to import shop_base.sql into \"shop_base\": {e}")), "without the hint it is still reported");
    }

    #[test]
    fn a_postgres_import_onto_existing_objects_says_what_to_do() {
        // A real message (names changed).
        let e = "ERROR:  schema \"foundation\" already exists";
        assert!(import_hint(e).contains("pg_dump --clean --if-exists"), "{e}");
        assert!(import_hint("psql:<stdin>:40: ERROR:  relation \"users\" already exists").contains("new, empty database"));
        let shown = format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import backup-2026-11-30.sql.gz into \"shopdb\": {e}{} The previous data is kept as snapshot 20261130-161818.", import_hint(e));
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
        assert!(!crate::app::error_report::is_benign(&format!("Failed to import backup-2026-11-30.sql.gz into \"shopdb\": {e}")), "without the hint it is still reported");
        assert_eq!(import_hint("ERROR:  syntax error at or near \"x\""), "");
        assert_eq!(import_hint("invalid command \restrict"), "");
    }

    #[test]
    fn a_mysql_dump_into_postgres_says_what_to_do() {
        // A real message (names changed): Error occurred in handler for 'envkit:db:import': Error: Failed to import Warehouse.sql into "Warehouse": invalid command \""#@job_name@#,#@level@#Lv"
        let e = "invalid command \\\"\"#@job_name@#,#@level@#Lv\"";
        assert_eq!(import_hint(e), PG_MYSQL_DUMP_HINT, "{e}");
        assert_eq!(import_hint("psql:<stdin>:12: invalid command \\N"), PG_MYSQL_DUMP_HINT);
        assert_eq!(import_hint("invalid command \\restrict"), "", "handled by copy_without_restrict, not the user's file");
        assert_eq!(import_hint("invalid command \\unrestrict"), "");
        let shown = format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import Warehouse.sql into \"Warehouse\": {e}{}", import_hint(e));
        assert!(shown.starts_with("Error occurred in handler for 'envkit:db:import': Error: Failed to import Warehouse.sql into \"Warehouse\": invalid command \\\"\"#@job_name@#,#@level@#Lv\" This looks like a MySQL"), "{shown}");
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
        assert!(!crate::app::error_report::is_benign(&format!("Failed to import Warehouse.sql into \"Warehouse\": {e}")), "without the hint it is still reported");
    }

    #[test]
    fn two_dumps_of_the_same_data_are_the_same() {
        let same = |a: &str, b: &str| super::same_dump(a.as_bytes(), b.as_bytes()).unwrap();
        let dump = "\\restrict abc\nCREATE TABLE t (v int);\n\\unrestrict abc\n-- Dump completed on 2026-12-23 10:00:00\n";
        assert!(same(dump, "\\restrict xyz\nCREATE TABLE t (v int);\n\\unrestrict xyz\n-- Dump completed on 2026-12-23 11:00:00\n"));
        assert!(!same(dump, "CREATE TABLE t (v text);\n"));
        // One cut short, at either end.
        assert!(!same(dump, "") && !same("", dump) && !same(dump, &format!("{dump}INSERT INTO t VALUES (1);\n")));
    }

    #[test]
    fn a_dump_cut_short_is_no_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let whole = |text: &str| {
            let f = tmp.path().join("d.sql");
            std::fs::write(&f, text).unwrap();
            super::dump_is_whole(&f).is_ok()
        };
        let rows = "INSERT INTO `t` VALUES (1);\n".repeat(1000);
        assert!(whole(&format!("{rows}-- Dump completed on 2026-12-24 10:00:00\r\n")));
        assert!(whole(&format!("{rows}--\n-- PostgreSQL database dump complete\n--\n\n\\unrestrict abc\n\n")));
        assert!(!whole(&rows) && !whole("") && !whole(&format!("-- Dump completed\n{rows}")));
    }

    #[test]
    fn a_mysql_database_is_emptied_by_kind_and_exact_name() {
        // Names as HEX() gives them.
        let sql = super::mysql_empty("BASE TABLE\t612A62\r\nVIEW\tC3A9\nSYSTEM VERSIONED\t74\nPROCEDURE\t6160\nSEQUENCE\t73\n");
        let drops: Vec<&str> = sql.lines().filter(|l| l.starts_with("DROP")).collect();
        assert_eq!(drops, ["DROP TABLE IF EXISTS `a*b`;", "DROP VIEW IF EXISTS `é`;", "DROP TABLE IF EXISTS `t`;", "DROP PROCEDURE IF EXISTS `a```;", "DROP SEQUENCE IF EXISTS `s`;"]);
    }

    #[test]
    fn an_import_into_a_table_that_is_already_there_says_what_to_do() {
        // Two real messages.
        for (e, id) in [
            ("ERROR 1062 (23000) at line 29: Duplicate entry '22' for key 'customers.PRIMARY'", "20261220-101500"),
            ("ERROR 1068 (42000) at line 96285: Multiple primary key defined", "20261220-101600"),
        ] {
            let hint = existing_table_hint("mariadb", e);
            assert_eq!(hint, MYSQL_EXISTING_TABLE_HINT, "{e}");
            let shown = |hint: &str| format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import customers(2).sql into \"shop\": {e}{hint} The previous data is kept as snapshot {id}.");
            assert!(crate::app::error_report::is_benign(&shown(hint)), "{}", shown(hint));
            assert!(!crate::app::error_report::is_benign(&shown("")), "without the hint it is still reported");
            // Shared with snapshot and backup restores, which load EnvKit's own dumps.
            assert_eq!(import_hint(e), "", "{e}");
        }
        assert_eq!(existing_table_hint("mariadb", "ERROR 1064 (42000) at line 3: You have an error in your SQL syntax"), "");
        assert_eq!(existing_table_hint("postgres", "ERROR:  duplicate key value violates unique constraint \"users_pkey\""), "");
    }

    #[test]
    fn a_repeated_foreign_key_name_says_what_to_do() {
        // A real message.
        let e = "ERROR 1005 (HY000) at line 259: Can't create table `myschool__1_`.`attendance` (errno: 121 \"Duplicate key on write or update\")";
        assert_eq!(import_hint(e), MYSQL_FK_NAME_HINT);
        let shown = format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import myschool.sql into \"myschool\": {e}{}", import_hint(e));
        assert!(crate::app::error_report::is_benign(&shown), "{shown}");
    }

    #[test]
    fn a_postgres_import_for_a_role_this_server_lacks_says_what_to_do() {
        // A real message (names changed).
        let e = "ERROR:  role \"shop_user\" does not exist";
        assert!(import_hint(e).contains("Databases → Users") && import_hint(e).contains("--no-owner"), "{e}");
        assert!(import_hint("psql:<stdin>:52: ERROR:  role \"app\" does not exist").contains("--no-owner"));
        assert_eq!(import_hint("ERROR:  relation \"users\" does not exist"), "");
    }

    #[test]
    fn schema_dumps_never_wait_on_a_lock() {
        let m = schema_args("mariadb");
        for want in ["--no-data", "--single-transaction", "--skip-lock-tables", "--skip-routines", "--skip-triggers"] {
            assert!(m.contains(&want), "{want} in {m:?}");
        }
        assert!(!m.contains(&"--lock-tables") && !m.contains(&"--lock-all-tables"), "{m:?}");
        let p = schema_args("postgres");
        for want in ["--schema-only", "--no-owner", "--no-privileges", "--lock-wait-timeout=10s"] {
            assert!(p.contains(&want), "{want} in {p:?}");
        }
    }

    #[test]
    fn a_pg_17_6_dump_imports_with_an_older_psql() {
        // A real message (names changed): Error occurred in handler for 'envkit:db:import': Error: Failed to import backup-2026-11-30.sql.gz into "Shop_management": invalid command \restrict
        let dump = "\\restrict Xy12abc\r\nSET client_encoding = 'UTF8';\nCOPY public.t (note) FROM stdin;\n\\\\restrict is data\n\\.\n\n\\unrestrict Xy12abc\n";
        let mut out = Vec::new();
        copy_without_restrict(dump.as_bytes(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "SET client_encoding = 'UTF8';\nCOPY public.t (note) FROM stdin;\n\\\\restrict is data\n\\.\n\n");
        let mut out = Vec::new();
        copy_without_restrict("\\restrictive\nSELECT 1;".as_bytes(), &mut out).unwrap();
        assert_eq!(out, b"\\restrictive\nSELECT 1;");
    }

    #[test]
    fn psql_versions_that_know_restrict() {
        assert_eq!(psql_knows_restrict("psql (PostgreSQL) 17.5\n"), Some(false));
        assert_eq!(psql_knows_restrict("psql (PostgreSQL) 17.6\n"), Some(true));
        assert_eq!(psql_knows_restrict("psql (PostgreSQL) 16.9 (Homebrew)"), Some(false));
        assert_eq!(psql_knows_restrict("psql (PostgreSQL) 16.10"), Some(true));
        assert_eq!(psql_knows_restrict("psql (PostgreSQL) 18beta1"), Some(true));
        assert_eq!(psql_knows_restrict("psql (PostgreSQL) 12.22"), Some(false));
        assert_eq!(psql_knows_restrict("nothing"), None);
    }

    #[test]
    fn schema_drops_psql_meta_lines() {
        let sql = "\\restrict abc\nCREATE TABLE public.t (id int);\n\\unrestrict abc\n";
        assert_eq!(strip_meta_lines(sql), "CREATE TABLE public.t (id int);\n");
        assert_eq!(strip_meta_lines("CREATE TABLE a (\r\n  id int\r);\r\n\\restrict x\r\n"), "CREATE TABLE a (\n  id int\n);\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_dump_past_its_limit_is_ended() {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", "echo started; exec sleep 30"]);
        let t = std::time::Instant::now();
        let e = run_capped(cmd, std::time::Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("timed out") && e.contains("table lock"), "{e}");
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        let mut ok = std::process::Command::new("/bin/sh");
        ok.args(["-c", "printf 'a%.0s' $(seq 1 100000); echo err >&2"]);
        let o = run_capped(ok, std::time::Duration::from_secs(20)).unwrap();
        assert!(o.status.success() && o.stdout.len() >= 100_000 && o.stderr == b"err\n", "{} {:?}", o.stdout.len(), o.stderr);
    }

    #[test]
    fn ids_and_folders_follow_electron() {
        for ok in ["20261107-041500", "20261107-041500-2", "20261107-041500-12"] {
            assert!(valid_id(ok), "{ok}");
        }
        for bad in ["", "20261107-0415", "20261107-041500-", "20261107-041500-x", "../20261107-041500", "20261107_041500"] {
            assert!(!valid_id(bad), "{bad}");
        }
        let d = DataDir::new("/data");
        assert_eq!(folder(&d, "mariadb", "shop").unwrap(), Path::new("/data/snapshots/mysql/shop"));
        assert_eq!(folder(&d, "postgres", "../x").unwrap(), Path::new("/data/snapshots/postgres/%2E%2E%2Fx"));
        assert!(check_target("mariadb", "mysql").is_err() && check_target("mariadb", "MySQL").is_err());
        assert!(check_target("postgres", "../x").is_ok() && check_target("mongodb", "x").is_err());
    }

    #[test]
    fn the_snapshots_of_any_name_are_listed_under_it() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let on = Scope::default();
        let put = |engine: &str, db: &str, id: &str, side: bool| {
            let dir = folder(&data, engine, db).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{id}.sql")), "x").unwrap();
            if side {
                std::fs::write(dir.join(format!("{id}.json")), json!({ "version": 1, "database": db, "createdAt": "2026-12-24T02:00:00.000Z" }).to_string()).unwrap();
            }
        };
        let names = ["my-shop", "--help", "a b", "..", "aux", "a`b", "متجر", "shop"];
        for engine in ["mysql", "postgres"] {
            for (n, db) in names.iter().enumerate() {
                put(engine, db, &format!("20261224-02000{n}"), true);
            }
            // 1.0.15's, and a folder that names no database.
            put(engine, "old", "20261224-020009", false);
            put(engine, "a b", "20261224-020009", false);
            let mut want: Vec<&str> = names.iter().copied().chain(["old"]).collect();
            want.sort_unstable();
            let got = databases(&data, &on, engine).unwrap();
            assert_eq!(got.as_array().unwrap().iter().map(|d| d["database"].as_str().unwrap()).collect::<Vec<_>>(), want, "{engine}");
            for db in names {
                let left = delete(&data, &on, engine, db, list(&data, &on, engine, db).unwrap()[0]["id"].as_str().unwrap()).unwrap();
                assert!(left.as_array().unwrap().len() <= 1, "{db}: {left}");
            }
        }
        // PostgreSQL's `Shop` and `shop` share a folder on Windows, and each lists its own.
        put("postgres", "Shop", "20261224-030000", true);
        assert_eq!(list(&data, &on, "postgres", "shop").unwrap(), json!([]));
        assert_eq!(list(&data, &on, "postgres", "Shop").unwrap().as_array().unwrap().len(), 1);
    }

    #[test]
    fn two_snapshots_in_one_second_never_share_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        std::thread::scope(|s| {
            for n in 0..8u8 {
                let dir = tmp.path();
                s.spawn(move || {
                    let (id, mut part) = claim_id(dir, 1_790_000_000).unwrap();
                    part.write_all(&[b'0' + n; 100]).unwrap();
                    drop(part);
                    std::fs::rename(dir.join(format!("{id}.sql.part")), dir.join(format!("{id}.sql"))).unwrap();
                });
            }
        });
        let files = files_in(tmp.path());
        assert_eq!(files.len(), 8);
        for f in files {
            let text = std::fs::read(&f).unwrap();
            assert!(text.len() == 100 && text.iter().all(|b| *b == text[0]), "{}", f.display());
        }
    }

    #[test]
    fn a_second_drop_waits_for_the_first() {
        let ports = crate::settings::config::Ports { mysql: 59_001, ..Default::default() };
        let first = hold("mariadb", &ports, "Shop");
        let _other = hold("mariadb", &ports, "blog");
        let (tx, rx) = std::sync::mpsc::channel();
        let p = ports.clone();
        let t = std::thread::spawn(move || {
            let _held = hold("mariadb", &p, "shop");
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(200)).is_err());
        drop(first);
        rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        t.join().unwrap();
    }

    #[test]
    fn a_snapshot_cut_short_is_refused_before_anything_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let (d, ports) = (DataDir::new(tmp.path()), crate::settings::config::Ports::default());
        let dir = folder(&d, "mariadb", "shop").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("20261107-041500.sql"), "CREATE TABLE `t` (v int);\nINSERT INTO `t` VALUES (1").unwrap();
        let e = restore(&d, &ports, &Scope::default(), "mariadb", "shop", "20261107-041500", false).unwrap_err();
        assert!(e.contains("Nothing was changed.") && e.contains("20261107-041500.sql"), "{e}");
    }

    #[test]
    fn a_dump_that_writes_nothing_is_ended() {
        let tmp = tempfile::tempdir().unwrap();
        let (prog, args) = if cfg!(windows) { ("powershell", ["-NoProfile", "-Command", "Start-Sleep 60"].as_slice()) } else { ("/bin/sh", ["-c", "exec sleep 60"].as_slice()) };
        let t = std::time::Instant::now();
        let file = std::fs::File::create(tmp.path().join("d.sql.part")).unwrap();
        let asked = std::cell::Cell::new(0);
        let half = Duration::from_millis(500);
        let e = run_dump(std::process::Command::new(prog).args(args), file, half, half / 5, &|| false).unwrap_err();
        assert!(e.kind() == std::io::ErrorKind::TimedOut && e.to_string().contains("wrote nothing"), "{e}");
        assert!(t.elapsed() < std::time::Duration::from_secs(40), "{:?}", t.elapsed());

        // One whose server is gone doesn't wait for that; a single refusal (a restart) isn't it.
        let t = std::time::Instant::now();
        let file = std::fs::File::create(tmp.path().join("e.sql.part")).unwrap();
        let gone = || {
            asked.set(asked.get() + 1);
            asked.get() != 2
        };
        let e = run_dump(std::process::Command::new(prog).args(args), file, Dump::Copy.quiet(), half / 5, &gone).unwrap_err();
        assert!(e.to_string().contains("the server stopped answering") && asked.get() == 4, "{e} {}", asked.get());
        assert!(t.elapsed() < std::time::Duration::from_secs(40), "{:?}", t.elapsed());
        assert!(Dump::Nightly.quiet() < Dump::Copy.quiet(), "a scheduled one gives up earlier");
    }

    #[test]
    fn a_server_is_gone_only_when_its_port_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let (d, l) = (DataDir::new(tmp.path()), std::net::TcpListener::bind("127.0.0.1:0").unwrap());
        let port = l.local_addr().unwrap().port();
        let ports = Ports { mysql: port, postgres: port, ..Default::default() };
        let gone = || ["mariadb", "postgres"].map(|e| crate::databases::db::server_gone(&d, &ports, e));
        assert_eq!(gone(), [false, false]);
        drop(l);
        assert_eq!(gone(), [true, true]);
    }

    #[test]
    fn what_a_dead_daemon_left_half_written_goes_at_the_next_start() {
        let tmp = tempfile::tempdir().unwrap();
        let d = DataDir::new(tmp.path());
        let put = |path: &str, age: u64| {
            let p = d.root().join("snapshots").join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            let f = std::fs::File::create(&p).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(age)).unwrap();
            p
        };
        let old = 3600;
        let goes = [put("mysql/shop/20261224-170402.sql.part", old), put("postgres/my-shop/20261224-170402-2.sql.part", old)];
        let stays = [
            put("mysql/shop/20261224-170402.sql", old),
            put("mysql/shop/20261224-170402.json", old),
            put("mysql/shop/20261224-170409.sql.part", 0),
            put("mysql/shop/my copy.sql.part", old),
            put("mysql/shop/20261224-170402.part", old),
            put("mysql/20261224-170402.sql.part", old),
            put("other/shop/20261224-170402.sql.part", old),
            put("mysql/shop/deeper/20261224-170402.sql.part", old),
        ];
        let scratch = |name: &str| {
            let p = d.run().join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("dump.sql"), "x").unwrap();
            p
        };
        let (branch, others) = (scratch("worktree-db-0123456789ab"), [scratch("nginx"), scratch("worktree-db-mine")]);
        assert_eq!(clear_unfinished(&d), 3);
        assert!(!branch.exists() && others.iter().all(|p| p.exists()));
        assert!(goes.iter().all(|p| !p.exists()));
        for p in stays {
            assert!(p.exists(), "{}", p.display());
        }
        assert_eq!(clear_unfinished(&DataDir::new(tmp.path().join("none"))), 0);
    }

    #[test]
    fn a_dump_that_is_killed_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let (prog, args) = if cfg!(windows) { ("cmd", ["/C", "exit 1"]) } else { ("/bin/sh", ["-c", "exit 1"]) };
        let file = std::fs::File::create(tmp.path().join("d.sql.part")).unwrap();
        let o = run_dump(std::process::Command::new(prog).args(args), file, Dump::Copy.quiet(), DUMP_CHECK, &|| false).unwrap();
        // (What MariaDB's own clients always say without a password does not count.)
        let o = std::process::Output { stderr: b"WARNING: option --ssl-verify-server-cert is disabled, because of an insecure passwordless login.\n".to_vec(), ..o };
        let said = dump_error(&DataDir::new(tmp.path()), &Ports::default(), "mariadb", "shop", &o);
        assert!(!o.status.success() && said.starts_with("the dump program ended before it was done ("), "{said}");
    }

    #[test]
    fn a_restore_gives_a_database_back_what_its_dump_has_not() {
        let s = |v: Value| charset_statement("shop", &v);
        assert_eq!(s(json!({ "characterSet": "latin1", "collation": "latin1_swedish_ci" })).unwrap(), "ALTER DATABASE `shop` CHARACTER SET latin1 COLLATE latin1_swedish_ci;");
        assert_eq!((s(Value::Null), s(json!({ "characterSet": "latin1; DROP", "collation": "x" }))), (None, None));
        let had = json!({ "owner": "ann", "grants": [
            { "to": null, "privilege": "CONNECT", "option": false }, { "to": "ann", "privilege": "CREATE", "option": false },
            { "to": "b\"ob", "privilege": "TEMPORARY", "option": true }, { "to": "gone", "privilege": "CONNECT", "option": false }, { "to": "b\"ob", "privilege": "X; DROP", "option": false },
        ] });
        let users = ["postgres".to_string(), "ann".into(), "b\"ob".into()];
        assert_eq!(pg_access("shop", &had, &users), [
            "ALTER DATABASE \"shop\" OWNER TO \"ann\";", "REVOKE ALL ON DATABASE \"shop\" FROM PUBLIC;",
            "GRANT CONNECT ON DATABASE \"shop\" TO PUBLIC;", "GRANT TEMPORARY ON DATABASE \"shop\" TO \"b\"\"ob\" WITH GRANT OPTION;",
        ]);
        assert!(pg_access("shop", &json!({ "owner": "gone", "grants": null }), &users).is_empty());
    }

    #[test]
    fn listing_is_newest_first_and_skips_strays() {
        let tmp = tempfile::tempdir().unwrap();
        let (d, on) = (DataDir::new(tmp.path()), Scope::default());
        let dir = folder(&d, "mariadb", "shop").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        for (id, at) in [("20261107-041500", "2026-11-07T02:15:00.000Z"), ("20261107-041500-2", "2026-11-07T02:15:00.000Z"), ("20261106-100000", "2026-11-06T08:00:00.000Z")] {
            std::fs::write(dir.join(format!("{id}.sql")), "-- dump").unwrap();
            std::fs::write(dir.join(format!("{id}.json")), json!({ "version": 1, "createdAt": at, "port": 3306 }).to_string()).unwrap();
        }
        std::fs::write(dir.join("notes.sql"), "").unwrap();
        std::fs::write(dir.join("20261107-050000.sql.part"), "").unwrap();
        let ids: Vec<String> = list(&d, &on, "mariadb", "shop").unwrap().as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap().to_string()).collect();
        assert_eq!(ids, ["20261107-041500-2", "20261107-041500", "20261106-100000"]);
        delete(&d, &on, "mariadb", "shop", "20261106-100000").unwrap();
        delete(&d, &on, "mariadb", "shop", "20261106-100000").unwrap();
        assert!(delete(&d, &on, "mariadb", "shop", "../../x").is_err());
        assert_eq!(list(&d, &on, "mariadb", "shop").unwrap().as_array().unwrap().len(), 2);
    }

    #[test]
    fn another_instances_snapshot_is_never_listed_or_used() {
        let tmp = tempfile::tempdir().unwrap();
        let (d, ports) = (DataDir::new(tmp.path()), crate::settings::config::Ports::default());
        let on = Scope { extras: vec!["5.7.44".into()], main: Some("8.0.44".into()), instance: None };
        let dir = folder(&d, "mariadb", "shop").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let (own, other) = ("20261107-041500", "20261107-041501");
        for (id, instance) in [(own, Value::Null), (other, json!("5.7.44"))] {
            std::fs::write(dir.join(format!("{id}.sql")), "-- dump").unwrap();
            let mut side = json!({ "version": 1, "createdAt": "2026-11-07T02:15:00.000Z" });
            if !instance.is_null() {
                side["instance"] = instance;
            }
            std::fs::write(dir.join(format!("{id}.json")), side.to_string()).unwrap();
        }
        let listed = list(&d, &on, "mariadb", "shop").unwrap();
        assert_eq!((listed.as_array().unwrap().len(), &listed[0]["id"]), (1, &json!(own)), "{listed}");
        let why = format!("Snapshot {other} of \"shop\" is from MySQL 5.7.44, not from this server.");
        assert_eq!(restore(&d, &ports, &on, "mariadb", "shop", other, true).unwrap_err(), why);
        assert_eq!(delete(&d, &on, "mariadb", "shop", other).unwrap_err(), why);
        assert!(dir.join(format!("{other}.sql")).is_file());
    }

    /// Two dumps that can't load into the database as it is, from 1.0.0 (verbatim): each error now
    /// says what to do, and as the user's own file it is not reported.
    #[test]
    fn foreign_key_and_dependent_object_imports_say_what_to_do() {
        let mysql = "ERROR 1005 (HY000) at line 5295: Can't create table `a-demoschool3`.`schoolnewsattachment` (errno: 150 \"Foreign key constraint is incorrectly formed\")";
        let pg = "ERROR:  cannot drop constraint sectors_pkey on table public.sectors because other objects depend on it\nDETALLE:  constraint full_schedule_employees_sector_id_foreign on table public.full_schedule_employees depends on index public.sectors_pkey\nSUGERENCIA:  Use DROP ... CASCADE to drop the dependent objects too.";
        for (e, hint, db) in [(mysql, MYSQL_FK_HINT, "db"), (pg, PG_DEPENDENTS_HINT, "shop_tools")] {
            assert_eq!(import_hint(e), hint);
            let shown = format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import x.sql into \"{db}\": {e}{}", import_hint(e));
            assert!(crate::app::error_report::is_benign(&shown), "{shown}");
        }
        assert_eq!(import_hint("ERROR 1005 (HY000) at line 1: Can't create table `a`.`b` (errno: 28 \"No space left on device\")"), "");
        assert!(!crate::app::error_report::is_benign("Error occurred in handler for 'envkit:db:import': Error: Failed to import x.sql into \"db\": ERROR 1005 (HY000) at line 1: Can't create table `a`.`b` (errno: 13)"));
    }
}
