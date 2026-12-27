//! PostgreSQL's data moved to a newer version on the engine (envkit-releases#253): the update in
//! place of the same major (`pg_update_minor`) and the guided major upgrade (`pg_upgrade_major`).
//! The pure parts (versions, argv, parsing) and the why are in `pg_upgrade.rs`.
//!
//! Both hold the `postgres` unit for the whole move, so no Start/Stop from the window or a site
//! gets in between, and both leave the old version's cluster folder as it was: on any failure
//! before the new version answers, the old version is made active again and started if it was
//! running.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use super::Engine;
use crate::databases::pg_upgrade::{self as pu, Kind};
use crate::services::supervisor::State;

fn label(v: &str) -> String {
    format!("PostgreSQL {v}")
}

fn free_port() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|e| format!("no free local port: {e}"))
}

fn stamp() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A PostgreSQL program with the environment that could point it at another server or user
/// cleared (pg_upgrade refuses a non-local PGHOST; PGPORT/PGUSER/PGDATA would override argv
/// defaults).
fn pg_command(program: &Path, cwd: &Path) -> std::process::Command {
    let mut cmd = crate::base::process::std_command(program);
    for v in ["PGHOST", "PGHOSTADDR", "PGPORT", "PGUSER", "PGDATA", "PGDATABASE", "PGOPTIONS", "PGSERVICE", "PGPASSWORD", "PGPASSFILE", "PGCLIENTENCODING"] {
        cmd.env_remove(v);
    }
    cmd.current_dir(cwd);
    cmd
}

/// [`pg_command`] for a tool whose output EnvKit reads. PostgreSQL's tools speak the system's
/// language ("Datenbank-Cluster-Status: heruntergefahren"), so its messages are asked for in
/// English. LC_ALL would win over LC_MESSAGES.
fn pg_command_english(program: &Path, cwd: &Path) -> std::process::Command {
    let mut cmd = pg_command(program, cwd);
    cmd.env_remove("LC_ALL").env("LC_MESSAGES", "C");
    cmd
}

/// Runs `cmd` to the end off the async threads: Ok(output) on exit 0, Err(output) otherwise
/// (stdout then stderr).
async fn run(mut cmd: std::process::Command) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let out = cmd.stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if out.status.success() {
            Ok(text)
        } else {
            Err(if text.trim().is_empty() { format!("exited with {}", out.status) } else { text })
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What both moves know before they change anything.
struct Prep {
    from_root: PathBuf,
    from_data: PathBuf,
    to_root: PathBuf,
    to_data: PathBuf,
    was_running: bool,
    stamp: u64,
    /// The target's own cluster from before (it was started once on its own), set aside.
    aside: Option<PathBuf>,
}

impl Engine {
    fn pg_active(&self) -> Option<String> {
        if !cfg!(any(windows, target_os = "macos")) {
            return None;
        }
        crate::services::installer::active_version(&self.data, "postgres").filter(|v| pu::server_root(&crate::services::installer::version_dir(&self.data, "postgres", v)).is_some())
    }

    /// Before the confirm: the cluster's size and the free space (`free` null when unknown), or
    /// why the move is refused (`refused`). Changes nothing.
    pub async fn pg_upgrade_check(&self, from: &str, to: &str) -> Result<Value, String> {
        pu::plan(from, to)?;
        if let Some(why) = self.supervisor.held("postgres") {
            return Ok(json!({ "refused": why }));
        }
        if let Err(why) = self.pg_refusal(from, to) {
            return Ok(json!({ "refused": why }));
        }
        let data = pu::server_root(&crate::services::installer::version_dir(&self.data, "postgres", from)).map(|r| r.join("data")).unwrap_or_default();
        let d = data.clone();
        let scan = tokio::task::spawn_blocking(move || crate::databases::mysql_upgrade::scan_data(&d)).await.map_err(|e| e.to_string())?;
        match scan {
            Ok(s) => Ok(json!({ "bytes": s.bytes, "files": s.files, "need": need(s.bytes), "free": crate::databases::mysql_upgrade::free_bytes(&data), "dataDir": data })),
            Err(e) => Ok(json!({ "refused": tablespace_refusal(from, &e) })),
        }
    }

    fn pg_refusal(&self, from: &str, to: &str) -> Result<(), String> {
        if !cfg!(any(windows, target_os = "macos")) {
            return Err("Here PostgreSQL comes from the system's packages; update it with the package manager".into());
        }
        if self.pg_active().as_deref() != Some(from) {
            return Err(format!("{} is not the active version. Switch to it first, then update it.", label(from)));
        }
        let installed = crate::services::installer::install_dir(&self.data, "postgres", to).is_dir();
        if !installed && !crate::services::installer::offered_versions("postgres").iter().any(|v| v == to) {
            return Err(format!("{} is not offered in this build", label(to)));
        }
        let root = pu::server_root(&crate::services::installer::version_dir(&self.data, "postgres", from)).ok_or_else(|| format!("{} is not installed", label(from)))?;
        if !pu::is_cluster(&root.join("data")) {
            return Err(format!("{} has no databases yet (start it once): there is nothing to move.", label(from)));
        }
        Ok(())
    }

    /// The update in place of the same major (18.4 → 18.7): see `pg_upgrade.rs`.
    /// → {from, to, kind: "minor", oldDataDir, dataDir, version, warnings, progress}.
    pub async fn pg_update_minor(&self, from: &str, to: &str) -> Result<Value, String> {
        if pu::plan(from, to)? != Kind::Minor {
            return Err(format!("{} is another major version than {}: use Upgrade instead.", label(to), label(from)));
        }
        self.pg_move(from, to, Kind::Minor).await
    }

    /// The guided major upgrade (18.x → 19.x), user-clicked only: see `pg_upgrade.rs`.
    /// → {from, to, kind: "major", method: "pg_upgrade" | "dump", oldDataDir, dataDir, version, logDir, warnings, progress}.
    pub async fn pg_upgrade_major(&self, from: &str, to: &str) -> Result<Value, String> {
        if pu::plan(from, to)? != Kind::Major {
            return Err(format!("{} is the same major version as {}: use Update instead.", label(to), label(from)));
        }
        self.pg_move(from, to, Kind::Major).await
    }

    async fn pg_move(&self, from: &str, to: &str, kind: Kind) -> Result<Value, String> {
        self.pg_refusal(from, to)?;
        let hold = self.supervisor.hold(&["postgres"], &format!("EnvKit is moving your PostgreSQL databases to {} — try again when it has finished.", label(to)))?;
        Box::pin(self.supervisor.as_holder(&hold, self.pg_move_held(from, to, kind))).await
    }

    async fn pg_move_held(&self, from: &str, to: &str, kind: Kind) -> Result<Value, String> {
        let progress = crate::base::progress::Recorder::default();
        let say = |m: &str, p: Option<f64>| progress.say(m, p);
        let mut warnings: Vec<String> = vec![];
        // The target: installed next to the active one (KEEP_ACTIVE_ON_INSTALL), or already there.
        if !crate::services::installer::install_dir(&self.data, "postgres", to).is_dir() {
            let rec = progress.clone();
            self.install_service_with("postgres", Some(to), std::sync::Arc::new(move |m: &str, p: Option<f64>| rec.say(m, p.map(|p| p * 0.3)))).await?;
        }
        let from_root = pu::server_root(&crate::services::installer::version_dir(&self.data, "postgres", from)).ok_or_else(|| format!("{} is not installed", label(from)))?;
        let to_root = pu::server_root(&crate::services::installer::install_dir(&self.data, "postgres", to)).ok_or_else(|| format!("{} did not install completely (no bin/postgres)", label(to)))?;
        let (from_data, to_data) = (from_root.join("data"), to_root.join("data"));
        // pgvector: the new version needs its library too (pg_upgrade --check refuses a cluster
        // that uses a library the new one lacks; a copied cluster would fail at the first query).
        if self.pgvector_status(from).ok().is_some_and(|s| !s["installedVersion"].is_null()) && self.pgvector_status(to).ok().is_some_and(|s| s["installedVersion"].is_null()) {
            say(&format!("Installing pgvector for {}…", label(to)), Some(31.0));
            if let Err(e) = self.install_pgvector(to, false).await {
                warnings.push(format!("pgvector could not be installed for {} ({e}); install it on the PostgreSQL page.", label(to)));
            }
        }
        let scan = {
            let d = from_data.clone();
            tokio::task::spawn_blocking(move || crate::databases::mysql_upgrade::scan_data(&d)).await.map_err(|e| e.to_string())?.map_err(|e| tablespace_refusal(from, &e))?
        };
        if let Some(free) = crate::databases::mysql_upgrade::free_bytes(&to_root) {
            if free < need(scan.bytes) {
                return Err(format!("Not enough free disk space: the copy of your databases needs about {} MB and {} MB are free. Nothing was changed.", need(scan.bytes) / 1_048_576, free / 1_048_576));
            }
        }
        // Windows: the database tools run pg_ctl through cmd.exe, so a command in cmd's AutoRun
        // that prints something breaks them. Refused up front.
        #[cfg(windows)]
        if self.cmd_autorun_status().await["noisy"] == true {
            return Err("A command in cmd.exe's AutoRun prints output, which breaks PostgreSQL's tools. Fix it first (Services → PostgreSQL → Fix cmd.exe AutoRun), then try again. Nothing was changed.".into());
        }
        let was_running = self.supervisor.status("postgres").is_some_and(|s| s.state == State::Running);
        // A major upgrade reads the old cluster's encoding and locale from the running server.
        let old = if kind == Kind::Major {
            if !was_running {
                say(&format!("Starting {} to read its settings…", label(from)), Some(32.0));
                self.supervisor.start_up("postgres").await.map_err(|e| format!("{} does not start ({e}). Nothing was changed.", label(from)))?;
            }
            match self.pg_probe().await {
                Ok(o) => Some(o),
                Err(e) => {
                    if !was_running {
                        let _ = self.supervisor.stop("postgres").await;
                    }
                    return Err(format!("{e}. Nothing was changed."));
                }
            }
        } else {
            None
        };
        // A clean shutdown: pg_upgrade and a copy both need it.
        if let Err(e) = self.pg_shut_down_cleanly(from, &from_root, &from_data, &progress).await {
            let _ = self.pg_back(was_running).await;
            return Err(e);
        }
        let stamp = stamp();
        // The target's own cluster (it ran once on empty data): kept, set aside, put back on failure.
        let aside = if to_data.exists() {
            let a = to_root.join(format!("data.envkit-before-{stamp}"));
            if let Err(e) = std::fs::rename(&to_data, &a) {
                let _ = self.pg_back(was_running).await;
                return Err(format!("{}'s own data folder could not be set aside ({e}). Nothing was changed.", label(to)));
            }
            Some(a)
        } else {
            None
        };
        let prep = Prep { from_root, from_data, to_root, to_data, was_running, stamp, aside };
        let moved = match kind {
            Kind::Minor => self.pg_copy(&prep, &scan, &progress).await.map(|()| (json!(null), json!(null))),
            Kind::Major => {
                let old = old.unwrap_or_default();
                self.pg_upgrade_run(&prep, &old, to, &progress, &mut warnings).await.map(|(m, l)| (json!(m), json!(l)))
            }
        };
        let (method, log_dir) = match moved {
            Ok(v) => v,
            Err(e) => return Err(self.pg_undo(&prep, from, e).await),
        };
        // The commit: the new version made active and started on the copy.
        say(&format!("Starting {} with your databases…", label(to)), Some(92.0));
        let version = match self.pg_commit(to).await {
            Ok(v) => v,
            Err(e) => {
                let _ = self.supervisor.stop("postgres").await;
                let _ = Box::pin(self.set_active_version("postgres", from)).await;
                return Err(self.pg_undo(&prep, from, format!("{} did not start on the moved data: {e}", label(to))).await);
            }
        };
        if !prep.was_running {
            if let Err(e) = self.supervisor.stop("postgres").await {
                warnings.push(format!("{} was off before but couldn't be stopped again: {e}", label(to)));
            }
        }
        if let Some(a) = &prep.aside {
            say(&format!("{}'s own data folder from before is kept in {}; delete it when you no longer need it.", label(to), a.display()), None);
        }
        if kind == Kind::Major {
            warnings.push(format!("Settings you changed in {}'s postgresql.conf are not carried to {} (its pg_hba.conf is). The old file stays at {}.", label(from), label(to), prep.from_data.join("postgresql.conf").display()));
        }
        for w in &warnings {
            say(w, None);
        }
        say(&format!("{} is active with your databases. The old data is kept at {}: delete it when you're happy.", label(to), prep.from_data.display()), Some(100.0));
        Ok(json!({
            "from": from, "to": to, "kind": if kind == Kind::Minor { "minor" } else { "major" }, "method": method,
            "oldDataDir": prep.from_data, "dataDir": prep.to_data, "targetDataKept": prep.aside, "version": version, "logDir": log_dir,
            "bytes": scan.bytes, "warnings": warnings, "progress": progress.lines(),
        }))
    }

    /// The active server's encoding, locale, checksum setting and bootstrap superuser.
    async fn pg_probe(&self) -> Result<pu::OldCluster, String> {
        let (data, ports) = (self.data.clone(), self.config.get().ports.clone());
        tokio::task::spawn_blocking(move || {
            let row = crate::databases::db::sql(&data, &ports, "postgres", Some("postgres"), pu::PROBE_SQL).map_err(|e| format!("PostgreSQL did not answer which encoding and locale it uses ({e})"))?;
            let provider = crate::databases::db::sql(&data, &ports, "postgres", Some("postgres"), pu::PROVIDER_SQL).or_else(|_| crate::databases::db::sql(&data, &ports, "postgres", Some("postgres"), pu::PROVIDER_SQL_15)).ok();
            pu::parse_probe(&row, provider.as_deref())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// `from` stopped with its data shut down cleanly. A server that was off may have been ended
    /// with the PC (Windows does not wait for it), which leaves its data "in production": it is
    /// started once, so PostgreSQL recovers it, and stopped again, as the MySQL update does.
    async fn pg_shut_down_cleanly(&self, from: &str, root: &Path, data: &Path, progress: &crate::base::progress::Recorder) -> Result<(), String> {
        self.pg_stop_for_move(from, progress).await?;
        let mut clean = self.controldata_clean(root, data).await;
        if clean == Some(false) {
            progress.say(&format!("{} was not shut down cleanly last time. Starting it once so it can recover…", label(from)), Some(35.0));
            match self.supervisor.start_up("postgres").await {
                Ok(s) if s.state == State::Running => {}
                // A recovering server is never stopped (the supervisor's rule): it is left to finish.
                Ok(_) => return Err(format!("{} is still recovering its data, which was not shut down cleanly. Wait until it shows as running, then try again. Its databases were not moved.", label(from))),
                Err(e) => {
                    let _ = self.supervisor.stop("postgres").await;
                    return Err(format!("{}'s data was not shut down cleanly, and it does not start to recover it ({e}). Its databases were not moved.", label(from)));
                }
            }
            self.pg_stop_for_move(from, progress).await?;
            clean = self.controldata_clean(root, data).await;
        }
        match clean {
            Some(true) => Ok(()),
            other => Err(format!(
                "{}'s data was not shut down cleanly{}, so it is not moved. Start and stop {} once, then try again. Nothing was changed.",
                label(from),
                if other.is_none() { " (pg_controldata could not tell)" } else { "" },
                label(from)
            )),
        }
    }

    /// Stops the active server if it is running, waiting long enough for its last checkpoint.
    async fn pg_stop_for_move(&self, from: &str, progress: &crate::base::progress::Recorder) -> Result<(), String> {
        if !self.supervisor.status("postgres").is_some_and(|s| s.state == State::Running) {
            return Ok(());
        }
        progress.say(&format!("Stopping {}…", label(from)), Some(36.0));
        let why = match self.supervisor.stop_within("postgres", Duration::from_secs(10 * 60)).await {
            Ok(s) if s.state == State::Stopped => return Ok(()),
            Ok(s) => s.reason.unwrap_or_else(|| "it did not stop".into()),
            Err(e) => e,
        };
        Err(format!("{} did not stop cleanly ({why}). Nothing was changed.", label(from)))
    }

    async fn controldata_clean(&self, root: &Path, data: &Path) -> Option<bool> {
        let mut cmd = pg_command_english(&pu::tool(root, "pg_controldata"), root);
        cmd.arg("-D").arg(data);
        pu::cleanly_shut_down(&run(cmd).await.ok()?)
    }

    /// Back to how it was before anything moved: the old version running if it was.
    async fn pg_back(&self, was_running: bool) -> Result<(), String> {
        if was_running && !self.supervisor.status("postgres").is_some_and(|s| s.state == State::Running) {
            self.supervisor.start_up("postgres").await.map(|_| ())
        } else {
            Ok(())
        }
    }

    /// The undo after something moved: the new version's half-made cluster removed (EnvKit made
    /// it; the old one was only read), the target's own data put back, the old version active
    /// and running if it was. → the error to show, with what could not be undone.
    async fn pg_undo(&self, p: &Prep, from: &str, why: String) -> String {
        let mut notes = vec![];
        if crate::services::installer::active_version(&self.data, "postgres").as_deref() != Some(from) {
            if let Err(e) = Box::pin(self.set_active_version("postgres", from)).await {
                notes.push(format!("{} could not be made active again: {e}", label(from)));
            }
        }
        if p.to_data.exists() {
            if let Err(e) = std::fs::remove_dir_all(&p.to_data) {
                notes.push(format!("the unfinished copy in {} could not be removed: {e}", p.to_data.display()));
            }
        }
        if let Some(a) = &p.aside {
            if !p.to_data.exists() {
                if let Err(e) = std::fs::rename(a, &p.to_data) {
                    notes.push(format!("the new version's own data stays in {}: {e}", a.display()));
                }
            }
        }
        if let Err(e) = self.pg_back(p.was_running).await {
            notes.push(format!("{} could not be started again: {e}", label(from)));
        }
        let state = if p.was_running && notes.is_empty() { format!("{} is running again on its own data, which was not changed", label(from)) } else { format!("{}'s data was not changed", label(from)) };
        let extra = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join("; ")) };
        format!("{why}\n\n{state}{extra}.")
    }

    /// The minor update's move: the stopped cluster copied into the new version.
    async fn pg_copy(&self, p: &Prep, scan: &crate::databases::mysql_upgrade::Scan, progress: &crate::base::progress::Recorder) -> Result<(), String> {
        progress.say(&format!("Copying your databases ({} MB, {} files)…", scan.bytes / 1_048_576, scan.files), Some(40.0));
        let (src, dst, rec, total) = (p.from_data.clone(), p.to_data.clone(), progress.clone(), scan.bytes.max(1));
        let step = std::sync::atomic::AtomicU64::new(0);
        tokio::task::spawn_blocking(move || {
            crate::databases::mysql_upgrade::copy_data(&src, &dst, &move |done: u64, files: u64| {
                let pct = done.saturating_mul(20) / total;
                if pct > step.load(std::sync::atomic::Ordering::Relaxed) {
                    step.store(pct, std::sync::atomic::Ordering::Relaxed);
                    rec.say(&format!("Copying… {} / {} MB ({files} files)", done / 1_048_576, total / 1_048_576), Some(40.0 + 50.0 * done as f64 / total as f64));
                }
            })
        })
        .await
        .map_err(|e| e.to_string())??;
        if crate::base::seams::var_os("ENVKIT_TEST_PG_UPGRADE_FAIL").is_some() {
            return Err("test hook: failed after the copy".into());
        }
        Ok(())
    }

    /// The major upgrade's move: initdb, `pg_upgrade --check`, `pg_upgrade` (or the dump when
    /// pg_upgrade can't be used). → (method, the folder with its logs).
    async fn pg_upgrade_run(&self, p: &Prep, old: &pu::OldCluster, to: &str, progress: &crate::base::progress::Recorder, warnings: &mut Vec<String>) -> Result<(String, PathBuf), String> {
        let say = |m: &str, pc: Option<f64>| progress.say(m, pc);
        let new_major = pu::major_of(to).unwrap_or(0);
        // pg_upgrade writes its logs in its working folder (and, 15+, in the new cluster):
        // a folder of EnvKit's own the same user can write, kept after the run.
        let work = self.data.logs().join(format!("pg-upgrade-{}", p.stamp));
        std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
        say(&format!("Creating {}'s database cluster ({} {}, {})…", label(to), old.encoding, old.collate, if old.checksums { "data checksums on" } else { "no data checksums" }), Some(40.0));
        let mut initdb = pg_command(&pu::tool(&p.to_root, "initdb"), &work);
        initdb.args(pu::initdb_args(&p.to_data, old, new_major));
        run(initdb).await.map_err(|e| format!("initdb for {} failed:\n{}", label(to), pu::tail(&e, 30)))?;
        let pg_upgrade = pu::tool(&p.to_root, "pg_upgrade");
        let force_dump = crate::base::seams::var_os("ENVKIT_TEST_PG_FORCE_DUMP").is_some();
        let use_dump = if !pg_upgrade.is_file() || force_dump {
            if !force_dump {
                say(&format!("{} has no pg_upgrade: the databases are dumped and restored instead.", label(to)), Some(45.0));
            }
            true
        } else {
            let (old_port, new_port) = (free_port()?, free_port()?);
            let sock = (!cfg!(windows)).then(|| work.clone());
            let args = pu::UpgradeArgs { old_root: &p.from_root, new_root: &p.to_root, old_data: &p.from_data, new_data: &p.to_data, superuser: &old.superuser, old_port, new_port, new_major, socket_dir: sock.as_deref() };
            say("Checking that pg_upgrade can carry your databases (pg_upgrade --check)…", Some(45.0));
            let mut check = pg_command_english(&pg_upgrade, &work);
            check.args(pu::pg_upgrade_args(&args, true));
            match run(check).await {
                Ok(_) => {
                    say(&format!("Upgrading your databases to {} with pg_upgrade (copy mode: the old data is only read)…", label(to)), Some(55.0));
                    let mut up = pg_command_english(&pg_upgrade, &work);
                    up.args(pu::pg_upgrade_args(&args, false));
                    if let Err(e) = run(up).await {
                        return Err(self.upgrade_failure(p, &work, "pg_upgrade", &e));
                    }
                    false
                }
                Err(e) if pu::check_wants_dump(&e) => {
                    let _ = std::fs::write(work.join("pg_upgrade-check.txt"), &e);
                    warnings.push(format!("pg_upgrade can't carry part of your data ({}), so the databases were dumped and restored instead.", pu::tail(&e, 3).replace('\n', " ")));
                    say("pg_upgrade can't carry part of your data: dumping and restoring instead…", Some(55.0));
                    // pg_upgrade --check leaves the new cluster untouched apart from its logs.
                    true
                }
                Err(e) => return Err(self.upgrade_failure(p, &work, "pg_upgrade --check", &e)),
            }
        };
        if use_dump {
            self.pg_dump_restore(p, old, &work, progress, warnings).await?;
        }
        // The old cluster's client authentication (and user name maps) carry over: a password
        // the user set up keeps being asked for.
        for f in ["pg_hba.conf", "pg_ident.conf"] {
            let src = p.from_data.join(f);
            if src.is_file() {
                if let Err(e) = std::fs::copy(&src, p.to_data.join(f)) {
                    warnings.push(format!("{f} could not be carried to {}: {e}", label(to)));
                }
            }
        }
        if crate::base::seams::var_os("ENVKIT_TEST_PG_UPGRADE_FAIL").is_some() {
            return Err("test hook: failed after the upgrade".into());
        }
        Ok((if use_dump { "dump".into() } else { "pg_upgrade".into() }, work))
    }

    /// The error of a failed pg_upgrade: its own output's tail and the end of the newest log it
    /// left, those logs copied to `work` first (the new cluster holding them is removed).
    fn upgrade_failure(&self, p: &Prep, work: &Path, what: &str, output: &str) -> String {
        let out_dir = p.to_data.join("pg_upgrade_output.d");
        if out_dir.is_dir() {
            let _ = crate::databases::mysql_upgrade::copy_data(&out_dir, &work.join("pg_upgrade_output.d"), &|_, _| {});
        }
        let logs = pu::upgrade_logs(&[&work.join("pg_upgrade_output.d"), work]);
        let log_tail = logs.first().and_then(|l| std::fs::read_to_string(l).ok().map(|t| format!("\n\n{}:\n{}", l.display(), pu::tail(&t, 15)))).unwrap_or_default();
        format!("{what} failed:\n{}{log_tail}\n\nLogs: {}", pu::tail(output, 25), work.display())
    }

    /// The fallback: the old server started on its own port (the unit, still active), the new
    /// cluster on a free one through its pg_ctl, then `pg_dumpall` (the NEW version's, which
    /// reads older servers) | `psql`, both stopped again.
    async fn pg_dump_restore(&self, p: &Prep, old: &pu::OldCluster, work: &Path, progress: &crate::base::progress::Recorder, warnings: &mut Vec<String>) -> Result<(), String> {
        progress.say("Starting both servers for the dump…", Some(56.0));
        self.supervisor.start_up("postgres").await.map_err(|e| format!("the old server did not start for the dump: {e}"))?;
        let old_port = self.config.get().ports.postgres;
        let new_port = free_port()?;
        let opts = if cfg!(windows) { format!("-p {new_port} -h 127.0.0.1 -c unix_socket_directories=") } else { format!("-p {new_port} -h 127.0.0.1 -k \"{}\"", work.display()) };
        let mut start = pg_command(&pu::tool(&p.to_root, "pg_ctl"), work);
        start.arg("start").arg("-D").arg(&p.to_data).arg("-w").arg("-t").arg("120").arg("-l").arg(work.join("new-server.log")).arg("-o").arg(&opts);
        let result = async {
            // pg_ctl start leaves the server running with the handles it was given: captured
            // output would never reach its end, so it gets none (the server logs to -l).
            start.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            let started = tokio::task::spawn_blocking(move || start.status()).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
            if !started.success() {
                let log = std::fs::read_to_string(work.join("new-server.log")).unwrap_or_default();
                return Err(format!("the new server did not start for the restore:
{}", pu::tail(&log, 15)));
            }
            let dump = work.join("dumpall.sql");
            progress.say("Dumping your databases (pg_dumpall)…", Some(60.0));
            let mut d = pg_command(&pu::tool(&p.to_root, "pg_dumpall"), work);
            d.args(["-h", "127.0.0.1", "-p", &old_port.to_string(), "-U", &old.superuser, "-f"]).arg(&dump);
            run(d).await.map_err(|e| format!("pg_dumpall failed:\n{}", pu::tail(&e, 20)))?;
            progress.say("Restoring them into the new version (psql)…", Some(75.0));
            let mut r = pg_command_english(&pu::tool(&p.to_root, "psql"), work);
            // The server words its errors in its own language: `restore_errors` reads English.
            r.env("PGOPTIONS", "-c lc_messages=C");
            r.args(["-X", "-q", "-h", "127.0.0.1", "-p", &new_port.to_string(), "-U", &old.superuser, "-d", "postgres", "-f"]).arg(&dump);
            let out = match run(r).await {
                Ok(o) | Err(o) => o,
            };
            let _ = std::fs::write(work.join("restore.txt"), &out);
            let errors = pu::restore_errors(&out, &old.superuser);
            if !errors.is_empty() {
                warnings.push(format!("{} statement(s) of the dump failed in the new version; see {}. First: {}", errors.len(), work.join("restore.txt").display(), errors[0]));
            }
            let _ = std::fs::remove_file(&dump);
            Ok::<(), String>(())
        }
        .await;
        let mut stop = pg_command(&pu::tool(&p.to_root, "pg_ctl"), work);
        stop.arg("stop").arg("-D").arg(&p.to_data).arg("-m").arg("fast").arg("-w");
        let _ = run(stop).await;
        let _ = self.supervisor.stop_within("postgres", Duration::from_secs(5 * 60)).await;
        result
    }

    /// `to` made active and started through the supervisor; its `SELECT version()` must name it.
    async fn pg_commit(&self, to: &str) -> Result<String, String> {
        Box::pin(self.set_active_version("postgres", to)).await?;
        self.supervisor.start_up("postgres").await?;
        let (data, ports) = (self.data.clone(), self.config.get().ports.clone());
        let v = tokio::task::spawn_blocking(move || crate::databases::db::sql(&data, &ports, "postgres", Some("postgres"), "SELECT version()")).await.map_err(|e| e.to_string())??;
        let want = format!("PostgreSQL {to}");
        let v = v.trim().to_string();
        if !v.starts_with(&format!("{want} ")) && !v.starts_with(&format!("{want},")) && v != want {
            return Err(format!("the server answers \"{v}\", not {want}"));
        }
        Ok(v)
    }
}

/// Room for the copy: the cluster's size plus 10% and 64 MB (WAL written at the start).
fn need(bytes: u64) -> u64 {
    bytes + bytes / 10 + 64 * 1_048_576
}

fn tablespace_refusal(from: &str, scan_error: &str) -> String {
    format!(
        "{} keeps part of its data outside its data folder or behind a link ({scan_error}), so a copy would be incomplete and EnvKit won't move it. Export the databases (Databases → Export) and import them into the new version.",
        label(from)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "PostgreSQL 18.4's data was not shut down cleanly
    /// (pg_controldata could not tell), so it is not moved. Start and stop PostgreSQL 18.4 once,
    /// then try again. Nothing was changed." The cluster was fine, its state was in another language.
    #[test]
    fn tools_whose_output_is_read_answer_in_english() {
        // What 18.4's pg_controldata prints on a German system.
        assert_eq!(pu::cleanly_shut_down("Datenbank-Cluster-Status:                    heruntergefahren\n"), None);
        let cmd = pg_command_english(Path::new("pg_controldata"), Path::new("."));
        let env = |k: &str| cmd.get_envs().find(|(n, _)| *n == std::ffi::OsStr::new(k)).map(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        assert_eq!(env("LC_MESSAGES"), Some(Some("C".to_string())));
        assert_eq!(env("LC_ALL"), Some(None), "LC_ALL wins over LC_MESSAGES, so it is removed");
    }
}
