//! Per-site backups (Electron's site-backup.ts, the create and list half): one zip with the
//! site's files and a logical dump of the database its own config names, in
//! `<data>/backups/<site>/<site>-<YYYYMMDD-HHMMSS>.zip`.
//!
//! Archive layout, the same as Electron's so either app lists and restores the other's:
//!   files/…          the site root, minus `IGNORES`
//!   db/<name>.sql    one dump per detected database
//!   manifest.json    `{ version: 1, site: { name, domain, framework, php_version? }, createdAt,
//!                     databases: [{ engine, name }], skipped, files? }`
//! (`files` = how many site files went in; Electron's and older backups don't have it.)
//! The zip is written as `<name>.zip.partial` and renamed once complete, so the list never
//! shows a half-written one; partials older than ten minutes (a killed backup) are removed.
//!
//! A backup a schedule made (`backup_schedule`) is the same archive: its name ends in `-auto` and its
//! manifest has `automatic: { schedule, incomplete? }` as well.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Paths left out of the archive (relative to the site root): a name without `/` is skipped
/// at any depth, one with `/` only at that path.
pub const IGNORES: &[&str] = &["node_modules", "vendor", ".git", "storage/logs", ".envkit-backup", ".worktrees"];

const PARTIAL_STALE_SECS: u64 = 10 * 60;
/// The same in a folder the user chose: another computer may be writing there, and its long dump
/// adds nothing to the archive meanwhile.
const SHARED_PARTIAL_STALE_SECS: u64 = 24 * 60 * 60;

/// `<data>/backups/<site>` (getBackupsDir).
pub fn dir(data_root: &Path, site: &str) -> PathBuf {
    data_root.join("backups").join(site)
}

/// isBackupIgnored.
pub fn is_ignored(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    let norm = norm.trim_start_matches("./").trim_end_matches('/');
    if norm.is_empty() {
        return false;
    }
    let parts: Vec<&str> = norm.split('/').collect();
    IGNORES.iter().any(|ig| if ig.contains('/') { norm == *ig || norm.starts_with(&format!("{ig}/")) } else { parts.contains(ig) })
}

/// collectSkippedTopLevel: the ignored names at the top, plus storage/logs when there.
fn skipped_top_level(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| is_ignored(n)).collect();
    if root.join("storage").join("logs").exists() {
        out.push("storage/logs".into());
    }
    out.sort();
    out.dedup();
    out
}

/// walkFiles: every file (and symlink to a file) not ignored, as posix paths; and what could
/// NOT go into the archive: a folder that can't be read, a link to a folder (never followed:
/// it may lead out of the site or loop), a link to nothing, an entry that can't be looked at.
/// Those are reported (the result's `leftOut`, and the manifest's `skipped`) instead of being
/// dropped without a word, so a backup never looks more complete than it is.
fn walk(root: &Path) -> (Vec<String>, Vec<String>) {
    walk_until(root, None)
}

/// [`walk`], which stops with what it has at `end`.
fn walk_until(root: &Path, end: Option<std::time::Instant>) -> (Vec<String>, Vec<String>) {
    let (mut out, mut left_out) = (vec![], vec![]);
    let mut stack = vec![(root.to_path_buf(), String::new())];
    let late = || end.is_some_and(|end| std::time::Instant::now() >= end);
    while let Some((abs, rel)) = stack.pop().filter(|_| !late()) {
        let Ok(entries) = std::fs::read_dir(&abs) else {
            left_out.push(if rel.is_empty() { ".".to_string() } else { rel });
            continue;
        };
        for e in entries {
            let Ok(e) = e else {
                left_out.push(if rel.is_empty() { ".".to_string() } else { rel.clone() });
                continue;
            };
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            if is_ignored(&r) {
                continue;
            }
            let Ok(ft) = e.file_type() else {
                left_out.push(r);
                continue;
            };
            if ft.is_dir() {
                stack.push((e.path(), r));
            } else if ft.is_file() || (ft.is_symlink() && e.path().is_file()) {
                out.push(r);
            } else {
                left_out.push(r);
            }
        }
    }
    out.sort();
    left_out.sort();
    left_out.dedup();
    (out, left_out)
}

/// safeDbFileName.
pub fn safe_db_file_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') { c } else { '_' }).collect()
}

/// `<site>-<YYYYMMDD-HHMMSS>.zip`, or `…-auto.zip`: the end of the name this file gives an archive.
fn stamp_end(name: &str, site: &str, end: &str) -> bool {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix(site)
        .and_then(|n| n.strip_prefix('-'))
        .and_then(|n| n.strip_suffix(end))
        .and_then(|n| n.split_once('-'))
        .is_some_and(|(day, time)| digits(day, 8) && digits(time, 6))
}

/// Removes what a killed backup of `site` left in `folder`: only files with the name a backup of it
/// gets, no other program's `.zip.partial`. Not while a backup of the site is being made.
pub fn remove_stale_partials(folder: &Path, site: &str) {
    remove_partials_older(folder, site, PARTIAL_STALE_SECS);
}

fn remove_partials_older(folder: &Path, site: &str, secs: u64) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !stamp_end(&name, site, ".zip.partial") && !stamp_end(&name, site, "-auto.zip.partial") {
            continue;
        }
        let old = e.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() >= secs);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// explainDumpFailure + dumpFailureError: a table whose files are gone (1146) and a server
/// that doesn't answer (2003) are explained ahead of the tool's own message.
pub fn dump_failure(db: &str, message: &str) -> String {
    let explained = match regex::Regex::new(r"Table '([^']+)' doesn't exist \(1146\)").ok().and_then(|re| re.captures(message).map(|c| c[1].to_string())) {
        Some(table) => format!("Table {table} is listed but its data is missing, so it can't be backed up. Repair or drop that table (or restore it from a backup), then back up again.\n\n{message}"),
        None if regex::Regex::new(r"(?i)\b2003\b[^\n]*Can't connect to MySQL server").is_ok_and(|re| re.is_match(message)) => {
            format!("The MySQL/MariaDB server isn't running or isn't answering, so the database couldn't be dumped.\n\n{message}")
        }
        None => message.to_string(),
    };
    format!("Failed to dump database \"{db}\": {explained}")
}

/// What goes into the manifest's `site`.
pub struct SiteInfo<'a> {
    pub name: &'a str,
    pub root: &'a Path,
    pub domain: String,
    pub framework: String,
    pub php_version: Option<String>,
}

/// One database to dump: (engine `mysql` | `postgres`, name).
pub type Db = (String, String);

/// A backup made by a schedule, not by hand.
pub struct Automatic<'a> {
    /// The schedule's id: only backups with it are ever deleted by that schedule.
    pub schedule: &'a str,
    /// The time (unix seconds) in its name and manifest.
    pub at: i64,
    /// Asked between files and before the archive gets its name: true ends the backup.
    pub stop: &'a dyn Fn() -> bool,
}

const STOPPED: &str = "The backup was stopped.";

/// createSiteBackup. `dump(db, out_file)` writes one database's dump; a failure aborts the
/// backup (nothing is left behind). `dbs_left_out`: databases the caller left out, with the
/// reason (listed in `leftOut` and the manifest's `skipped`). Returns `{ path, manifest,
/// skipped, leftOut }`.
/// A progress line: (message, percent), Electron's BackupProgress without the phase (the
/// bridge reads it from the percent).
pub type Progress<'a> = &'a mut dyn FnMut(&str, f64);

pub fn create(site: &SiteInfo, dest: &Path, databases: &[Db], dbs_left_out: &[String], dump: &mut dyn FnMut(&Db, &Path) -> Result<(), String>, progress: Progress) -> Result<Value, String> {
    create_as(site, dest, databases, dbs_left_out, None, dump, progress)
}

/// [`create`], for a schedule when `automatic`. Then the folder has to be there already (a folder
/// made in place of an unplugged drive would fill the wrong disk), and the archive is read back in
/// full before it gets its name.
pub fn create_as(site: &SiteInfo, dest: &Path, databases: &[Db], dbs_left_out: &[String], automatic: Option<&Automatic>, dump: &mut dyn FnMut(&Db, &Path) -> Result<(), String>, progress: Progress) -> Result<Value, String> {
    let root = site.root;
    if root.as_os_str().is_empty() || !root.exists() {
        return Err(format!("Site root not found: {}", if root.as_os_str().is_empty() { "(empty)".into() } else { root.display().to_string() }));
    }
    if automatic.is_some() {
        remove_partials_older(dest, site.name, SHARED_PARTIAL_STALE_SECS);
    } else {
        std::fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        remove_stale_partials(dest, site.name);
    }
    let stamp = automatic.map_or_else(stamp_now, |a| crate::sites::cron::local_stamp(a.at));
    let zip_path = dest.join(format!("{}-{stamp}{}.zip", site.name, if automatic.is_some() { "-auto" } else { "" }));
    let partial = PathBuf::from(format!("{}.partial", zip_path.display()));
    let mut skipped = skipped_top_level(root);
    let (files, mut left_out) = walk(root);
    if left_out.iter().any(|p| p == ".") {
        // An archive without the site's files would look like the backup of an empty site.
        let why = std::fs::read_dir(root).err().map_or(String::new(), |e| format!(" ({e})"));
        return Err(format!("Couldn't read the site's folder {}{why}. No backup was made.", root.display()));
    }
    left_out.extend(dbs_left_out.iter().cloned());
    // Left out because they could not be read or are links to folders: listed with the
    // by-design ones in the manifest, and on their own for the window's warning.
    skipped.extend(left_out.iter().filter(|p| !skipped.contains(p)).cloned().collect::<Vec<_>>());
    let mark = automatic.map(|a| {
        let mark = if dbs_left_out.is_empty() { json!({ "schedule": a.schedule }) } else { json!({ "schedule": a.schedule, "incomplete": true }) };
        (crate::services::installer::iso_ms(a.at.max(0) as u64 * 1000), mark)
    });
    let stop = || automatic.is_some_and(|a| (a.stop)());
    let r = write_zip(site, &partial, &files, &skipped, dest, &stamp, databases, mark, &stop, dump, progress).and_then(|manifest| {
        if automatic.is_some() {
            check(&partial, &manifest, &stop)?;
            if zip_path.symlink_metadata().is_ok() {
                return Err(format!("{} is already there.", zip_path.display()));
            }
        }
        Ok(manifest)
    });
    match r {
        Ok(manifest) => {
            std::fs::rename(&partial, &zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
            progress("Backup complete.", 100.0);
            Ok(json!({ "path": zip_path, "manifest": manifest, "skipped": skipped, "leftOut": left_out }))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn write_zip(site: &SiteInfo, partial: &Path, files: &[String], skipped: &[String], dest: &Path, stamp: &str, databases: &[Db], automatic: Option<(String, Value)>, stop: &dyn Fn() -> bool, dump: &mut dyn FnMut(&Db, &Path) -> Result<(), String>, progress: Progress) -> Result<Value, String> {
    let out = std::fs::File::create(partial).map_err(|e| format!("{}: {e}", partial.display()))?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(out));
    let add = |zip: &mut zip::ZipWriter<std::io::BufWriter<std::fs::File>>, abs: &Path, name: &str| -> Result<(), String> {
        let mut f = std::fs::File::open(abs).map_err(|e| e.to_string())?;
        let size = f.metadata().map(|m| m.len()).unwrap_or(0);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(size >= u32::MAX as u64);
        zip.start_file(name, opts).map_err(|e| e.to_string())?;
        std::io::copy(&mut f, zip).map_err(|e| e.to_string())?;
        Ok(())
    };
    progress("Archiving files…", 0.0);
    let total = files.len().max(1) as f64;
    for (i, rel) in files.iter().enumerate() {
        if stop() {
            return Err(STOPPED.into());
        }
        add(&mut zip, &site.root.join(rel), &format!("files/{rel}")).map_err(|e| format!("Failed to archive {rel}: {e}"))?;
        if i % 25 == 0 || i + 1 == files.len() {
            progress(&format!("Archiving files ({}/{})…", i + 1, files.len()), (((i + 1) as f64 / total) * 60.0).round());
        }
    }
    let mut dumped = vec![];
    if !databases.is_empty() {
        progress("Dumping databases…", 65.0);
        let tmp = dest.join(format!(".envkit-backup-db-{stamp}"));
        std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let r = (|| -> Result<(), String> {
            for (i, db) in databases.iter().enumerate() {
                let file = format!("{}.sql", safe_db_file_name(&db.1));
                // (`aux.sql` can't be written on Windows; the archive takes any name.)
                let out = tmp.join(format!("{i}.sql"));
                progress(&format!("Dumping {}…", db.1), 65.0 + (((i + 1) as f64 / databases.len() as f64) * 25.0).round());
                dump(db, &out).map_err(|e| dump_failure(&db.1, &e))?;
                add(&mut zip, &out, &format!("db/{file}")).map_err(|e| dump_failure(&db.1, &e))?;
                dumped.push(json!({ "engine": db.0, "name": db.1 }));
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        r?;
    }
    progress("Writing manifest…", 95.0);
    let mut info = json!({ "name": site.name, "domain": site.domain, "framework": site.framework });
    if let Some(p) = &site.php_version {
        info["php_version"] = json!(p);
    }
    let mut manifest = json!({ "version": 1, "site": info, "createdAt": crate::services::installer::iso_now(), "databases": dumped, "skipped": skipped, "files": files.len() });
    if let Some((created, mark)) = automatic {
        manifest["createdAt"] = json!(created);
        manifest["automatic"] = mark;
    }
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    zip.start_file("manifest.json", zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).map_err(|e| e.to_string())?;
    zip.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    let mut w = zip.finish().map_err(|e| e.to_string())?;
    w.flush().map_err(|e| e.to_string())?;
    Ok(manifest)
}

/// Reads the finished archive back: every entry with its checksum, and all of them there.
fn check(zip_path: &Path, manifest: &Value, stop: &dyn Fn() -> bool) -> Result<(), String> {
    let bad = |e: &dyn std::fmt::Display| format!("The new backup could not be read back, so it was not kept: {e}");
    // Out of the system's cache first: a drive that is full or gone says so here.
    std::fs::OpenOptions::new().write(true).open(zip_path).and_then(|f| f.sync_all()).map_err(|e| bad(&e))?;
    let f = std::fs::File::open(zip_path).map_err(|e| bad(&e))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| bad(&e))?;
    let (mut files, mut dumps) = (0, 0);
    for i in 0..zip.len() {
        if stop() {
            return Err(STOPPED.into());
        }
        let mut entry = zip.by_index(i).map_err(|e| bad(&e))?;
        files += u64::from(entry.name().starts_with("files/"));
        dumps += usize::from(entry.name().starts_with("db/"));
        std::io::copy(&mut entry, &mut std::io::sink()).map_err(|e| bad(&e))?;
    }
    drop(zip);
    if manifest["files"].as_u64() != Some(files) || manifest["databases"].as_array().map(Vec::len) != Some(dumps) || read_manifest(zip_path).as_ref() != Some(manifest) {
        return Err(bad(&"files are missing from it"));
    }
    if stop() {
        return Err(STOPPED.into());
    }
    Ok(())
}

/// The bytes of the files a backup of `root` would hold.
pub fn content_size(root: &Path, end: std::time::Instant) -> u64 {
    walk_until(root, Some(end)).0.iter().take_while(|_| std::time::Instant::now() < end).filter_map(|rel| root.join(rel).metadata().ok()).map(|m| m.len()).sum()
}

/// The backups of `site` in a folder that the schedule `schedule` made: the name and the manifest
/// both say so. Anything else (made by hand, renamed by the user, unreadable, another schedule's)
/// is not listed.
pub fn made_by(folder: &Path, site: &str, schedule: &str) -> Result<Vec<Made>, String> {
    let mut out = vec![];
    for e in std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
        let e = e.map_err(|e| format!("{}: {e}", folder.display()))?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !stamp_end(&name, site, "-auto.zip") || !e.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Some(m) = read_manifest(&e.path()) else { continue };
        if m["automatic"]["schedule"].as_str() != Some(schedule) {
            continue;
        }
        let Some(created) = m["createdAt"].as_str().map(str::to_string) else { continue };
        out.push(Made { path: e.path(), created, incomplete: m["automatic"]["incomplete"] == true });
    }
    Ok(out)
}

/// See [`made_by`].
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    pub path: PathBuf,
    /// The manifest's `createdAt` (ISO, UTC: sorts by time).
    pub created: String,
    /// Without the database the site's config names.
    pub incomplete: bool,
}

fn read_manifest(zip_path: &Path) -> Option<Value> {
    let f = std::fs::File::open(zip_path).ok()?;
    let mut z = zip::ZipArchive::new(f).ok()?;
    let mut entry = z.by_name("manifest.json").ok()?;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut entry, &mut text).ok()?;
    serde_json::from_str(&text).ok()
}

/// listSiteBackups: every `.zip` in the folder, newest first (manifest createdAt, else the
/// file time), with its size and the databases it holds; `automatic` when a schedule made it, and
/// then `incomplete` when it had to go without the site's database.
pub fn list(folder: &Path, site: &str) -> Vec<Value> {
    if !folder.exists() {
        return vec![];
    }
    let mut out: Vec<Value> = vec![];
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.to_lowercase().ends_with(".zip") {
            continue;
        }
        let Some(meta) = e.metadata().ok().filter(|m| m.is_file()) else { continue };
        let manifest = read_manifest(&e.path());
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
        let created = manifest.as_ref().and_then(|m| m["createdAt"].as_str().map(str::to_string)).unwrap_or_else(|| crate::services::installer::iso_ms(mtime));
        let automatic = manifest.as_ref().map(|m| &m["automatic"]).filter(|a| a.is_object());
        out.push(json!({
            "path": e.path(),
            "automatic": automatic.is_some(),
            "incomplete": automatic.is_some_and(|a| a["incomplete"] == true),
            "fileName": name,
            "createdAt": created,
            "size": meta.len(),
            "databases": manifest.as_ref().map(|m| m["databases"].clone()).filter(Value::is_array).unwrap_or_else(|| json!([])),
            "siteName": manifest.as_ref().and_then(|m| m["site"]["name"].as_str().map(str::to_string)).unwrap_or_else(|| site.to_string()),
        }));
    }
    out.sort_by(|a, b| b["createdAt"].as_str().cmp(&a["createdAt"].as_str()));
    out
}

/// The engines of the dumps an archive's manifest lists ("mysql" when one doesn't say).
pub fn archive_engines(zip_path: &Path) -> Vec<String> {
    let Ok(f) = std::fs::File::open(zip_path) else { return vec![] };
    let Ok(mut zip) = zip::ZipArchive::new(f) else { return vec![] };
    let Ok(mut entry) = zip.by_name("manifest.json") else { return vec![] };
    let mut text = String::new();
    if std::io::Read::read_to_string(&mut entry, &mut text).is_err() {
        return vec![];
    }
    let manifest: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    drop(entry);
    let mut out: Vec<String> = vec![];
    let listed = manifest["databases"].as_array().map(Vec::as_slice).unwrap_or_default();
    for d in listed {
        let e = d["engine"].as_str().unwrap_or("mysql").to_string();
        if !out.contains(&e) {
            out.push(e);
        }
    }
    // (A dump the manifest doesn't list is restored too, as MySQL's.)
    let dumps = zip.file_names().filter(|n| n.starts_with("db/") && n.to_lowercase().ends_with(".sql")).count();
    if dumps > listed.len() && !out.iter().any(|e| e == "mysql") {
        out.push("mysql".into());
    }
    out
}

/// The files that name a site's database, unpacked from the archive for reading: after a restore
/// of the files the site uses these, not the ones it has now. `app`: the folder of its Laravel app
/// inside the site. None when the archive has none of them.
pub(crate) struct ArchivedConfig {
    dir: OwnDir,
    app: Option<PathBuf>,
}

impl ArchivedConfig {
    pub(crate) fn read(zip_path: &Path, app: &str, scratch: &Path) -> Result<Option<Self>, String> {
        let unreadable = |e: &dyn std::fmt::Display| format!("{}: {e}", zip_path.display());
        let mut zip = std::fs::File::open(zip_path).map_err(|e| unreadable(&e)).and_then(|f| zip::ZipArchive::new(f).map_err(|e| unreadable(&e)))?;
        let dir = OwnDir::create(scratch, "restore-config-")?;
        let mut found = false;
        for folder in ["", app] {
            let to = dir.path.join(folder);
            for file in [".env", ".env.local", "wp-config.php", "config.php", "flarum"] {
                let name = if folder.is_empty() { format!("files/{file}") } else { format!("files/{folder}/{file}") };
                let Ok(entry) = zip.by_name(&name) else { continue };
                let mut text = vec![];
                std::io::Read::read_to_end(&mut std::io::Read::take(entry, 1 << 20), &mut text).map_err(|e| unreadable(&e))?;
                std::fs::create_dir_all(&to).and_then(|()| std::fs::write(to.join(file), text)).map_err(|e| format!("{}: {e}", to.display()))?;
                found = true;
            }
        }
        let app = (!dir.path.join(".env").exists() && dir.path.join(app).join(".env").exists()).then(|| dir.path.join(app));
        Ok(found.then_some(Self { dir, app }))
    }

    pub(crate) fn root(&self) -> &Path {
        self.app.as_deref().unwrap_or(&self.dir.path)
    }
}

/// deleteSiteBackup: any `.zip` path (as Electron, not only under the backups folder).
pub fn remove(zip_path: &Path) -> Result<(), String> {
    let resolved = std::path::absolute(zip_path).unwrap_or_else(|_| zip_path.to_path_buf());
    if !resolved.to_string_lossy().to_lowercase().ends_with(".zip") {
        return Err("Refusing to delete a non-zip backup path.".into());
    }
    if !resolved.exists() {
        return Err(format!("Backup not found: {}", resolved.display()));
    }
    std::fs::remove_file(&resolved).map_err(|e| format!("{}: {e}", resolved.display()))
}

fn stamp_now() -> String {
    crate::sites::cron::local_stamp(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0))
}

/// Node's code for an error a folder rename hits while something holds the folder, if it is one.
fn busy_code(e: &std::io::Error) -> Option<&'static str> {
    #[cfg(windows)]
    {
        match e.raw_os_error() {
            Some(32) | Some(33) => return Some("EBUSY"),
            Some(5) => return Some("EPERM"),
            _ => {}
        }
    }
    #[cfg(unix)]
    {
        match e.raw_os_error() {
            Some(16) => return Some("EBUSY"),
            Some(1) => return Some("EPERM"),
            Some(13) => return Some("EACCES"),
            _ => {}
        }
    }
    let _ = e;
    None
}

/// renameWithRetry: a transient lock (a process that just stopped, an antivirus scan) is
/// retried briefly.
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut i = 1u64;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if busy_code(&e).is_some() && i < 5 => {
                std::thread::sleep(std::time::Duration::from_millis(250 * i));
                i += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// unsafeRestorePath: a files/ entry that would land outside the restored root. By path part:
/// `app/[...slug]/page.tsx` is a normal file.
fn unsafe_restore_path(rel: &str) -> bool {
    rel.starts_with('/') || Path::new(rel).is_absolute() || rel.split('/').any(|part| part == "..")
}

/// A name Windows can't give a file or folder, or would silently turn into another one (`a:b` a
/// hidden stream of `a`, `a.` the file `a`, `aux.php` a device), from a backup made on a Mac.
fn impossible_on_windows(part: &str) -> bool {
    if part == "." {
        return false;
    }
    let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    device || part.ends_with(['.', ' ']) || part.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (c as u32) < 32)
}

/// A folder this restore made next to the site, under a random name nothing else uses. Removed
/// with everything in it when dropped, unless `keep`.
pub(crate) struct OwnDir {
    pub(crate) path: PathBuf,
    keep: bool,
}

impl OwnDir {
    fn create(parent: &Path, prefix: &str) -> Result<Self, String> {
        let path = parent.join(format!("{prefix}{}", crate::base::broker_protocol::random_hex(6)));
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        // Not create_dir_all: a folder that is already there is someone else's.
        std::fs::create_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { path, keep: false })
    }

    /// One that only its user may look into.
    pub(crate) fn private(parent: &Path, prefix: &str) -> Result<Self, String> {
        let dir = Self::create(parent, prefix)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir.path, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("{}: {e}", dir.path.display()))?;
        }
        Ok(dir)
    }
}

impl Drop for OwnDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Whether the archive holds the site files its backup wrote (`found` = its files/ entries). No
/// files at all is only right for the backup of an empty site: `files: 0` in the manifest, or
/// (Electron's and older backups, which don't count) a site backup without a database, since
/// the project file that names one is always in the archive too. Not when its `skipped` has the
/// site's folder itself: that one couldn't be read.
fn check_file_count(manifest: &Value, found: usize) -> Result<(), String> {
    let unread = manifest["skipped"].as_array().is_some_and(|s| s.iter().any(|p| p == "."));
    if unread && (found == 0 || manifest["files"] == 0) {
        return Err("This backup holds no site files, because the site's folder could not be read when it was made. Restoring it would leave the site empty. Nothing was changed.".into());
    }
    if let Some(n) = manifest["files"].as_u64() {
        if (found as u64) < n {
            return Err(format!("Invalid backup: {n} site files were backed up and the archive holds {found}. Nothing was changed."));
        }
        return Ok(());
    }
    if found > 0 {
        return Ok(());
    }
    let databases = manifest["databases"].as_array();
    if databases.is_some_and(|d| !d.is_empty()) {
        return Err("This backup holds only a database and no site files, so restoring it would leave the site empty. Nothing was changed. To get the database back, unpack the .sql file from the zip's db folder and import it in Databases.".into());
    }
    if manifest["version"] == 1 && manifest["site"]["name"].is_string() && databases.is_some() {
        return Ok(());
    }
    Err("Invalid backup: this zip holds no site files. Nothing was changed.".into())
}

/// Puts `staging` in `root`'s place; the folder that was there moves to `pre` (true when there
/// was one). When the files can't go in, the old folder goes back.
fn swap_in(site_name: &str, root: &Path, staging: &mut OwnDir, pre: &Path, rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> Result<bool, String> {
    let failed = |e: &std::io::Error| match busy_code(e) {
        Some(code) => format!("Couldn't restore {site_name}: its folder is in use ({code}). Close editors, terminals and database or Git clients open in {}, then try again. Nothing was changed.", root.display()),
        None => format!("Couldn't restore {site_name}: {}: {e}. Nothing was changed.", root.display()),
    };
    let had_root = match std::fs::symlink_metadata(root) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(failed(&e)),
    };
    if had_root {
        rename(root, pre).map_err(|e| failed(&e))?;
    }
    let Err(e) = rename(&staging.path, root) else {
        staging.keep = true; // it is the site now
        return Ok(had_root);
    };
    if had_root {
        if let Err(back) = rename(pre, root) {
            staging.keep = true;
            return Err(format!(
                "Couldn't restore {site_name}: the restored files could not be moved to {root} ({e}), and the site's own folder could not be moved back ({back}). Nothing was deleted: the site as it was is in {pre}, the restored files are in {new}. Close programs that use these folders, then rename the one you want to {root}.",
                root = root.display(),
                pre = pre.display(),
                new = staging.path.display(),
            ));
        }
    }
    Err(failed(&e))
}

/// False, with nothing written, when another entry has that name already (on a disk where `A` and
/// `a` are the same).
fn extract(zip: &mut zip::ZipArchive<std::fs::File>, index: usize, dest: &Path) -> Result<bool, String> {
    use std::io::ErrorKind::{AlreadyExists, NotADirectory};
    let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
    let made = dest.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::File::create_new(dest));
    let mut out = match made {
        Ok(f) => f,
        // A file, or a folder (Windows: access denied), has this name, or a file its folder's.
        Err(e) if matches!(e.kind(), AlreadyExists | NotADirectory) || dest.symlink_metadata().is_ok() => return Ok(false),
        Err(e) => return Err(format!("{}: {e}", dest.display())),
    };
    std::io::copy(&mut entry, &mut out).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(true)
}

/// The names for a message, the first ten when there are more.
fn name_some(names: &[String]) -> String {
    let more = names.len().saturating_sub(10);
    let first = names[..names.len() - more].join(", ");
    if more > 0 { format!("{first} and {more} more") } else { first }
}

/// What of the manifest's `skipped` the replaced site `pre` really had. (It also lists databases,
/// which are no paths.)
fn never_in_backup(manifest: &Value, pre: &Path) -> Vec<String> {
    let skipped = manifest["skipped"].as_array().into_iter().flatten().filter_map(Value::as_str);
    skipped
        .filter(|p| !matches!(*p, "" | ".") && !unsafe_restore_path(p) && !(cfg!(windows) && p.split('/').any(impossible_on_windows)))
        .filter(|p| std::fs::symlink_metadata(pre.join(p)).is_ok())
        .map(str::to_string)
        .collect()
}

/// What a restore does with a database server (`engine`: `mysql` or `postgres`).
pub trait Databases {
    /// Whether the server has `db`. One that can't be asked is an error, never "no".
    fn exists(&self, engine: &str, db: &str) -> Result<bool, String>;
    /// Keeps a copy of `db` as it is: its file.
    fn keep(&self, engine: &str, db: &str) -> Result<PathBuf, String>;
    /// Whether such a copy is listed in Databases → Snapshots.
    fn listed(&self, engine: &str, db: &str) -> bool;
    fn create(&self, engine: &str, db: &str) -> Result<(), String>;
    /// `existed`: the database is one of the user's, not one `create` made.
    fn import(&self, engine: &str, db: &str, sql: &Path, existed: bool) -> Result<(), String>;
    /// Makes `db` what `copy` holds again, and nothing else.
    fn put_back(&self, engine: &str, db: &str, copy: &Path) -> Result<(), String>;
    /// Drops a database `create` made.
    fn drop_made(&self, engine: &str, db: &str) -> Result<(), String>;
    /// Deletes a copy that isn't needed any more.
    fn discard(&self, copy: &Path);
}

/// A program's answer for the middle of a sentence.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").trim_end_matches('.').to_string()
}

/// Undoes `swap_in`: the site's own folder (`pre`, None when there was none) goes back to `root`
/// and the restored files are deleted.
fn files_back(parent: &Path, base: &str, root: &Path, pre: Option<&Path>, rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> Result<(), String> {
    let was = pre.map_or(String::new(), |p| format!(" The files from before are in {}.", p.display()));
    // (Deleted when this returns, unless kept.)
    let mut aside = OwnDir { path: parent.join(format!("{base}.restore-tmp-{}", crate::base::broker_protocol::random_hex(6))), keep: false };
    rename(root, &aside.path).map_err(|e| format!("The site has the files from the backup now, because its folder {} could not be moved back ({e}).{was}", root.display()))?;
    let Some(pre) = pre else { return Ok(()) };
    let Err(e) = rename(pre, root) else { return Ok(()) };
    if rename(&aside.path, root).is_ok() {
        return Err(format!("The site has the files from the backup now, because its own could not be moved back ({e}).{was}"));
    }
    aside.keep = true;
    Err(format!("The site's folder {} is missing now: its own files could not be moved back ({e}).{was} The ones from the backup are in {}. Rename the folder you want to {}.", root.display(), aside.path.display(), root.display()))
}

/// restoreSiteBackup. Everything asked for is extracted first, next to the root, so an archive
/// that can't be read leaves the site as it is. Files: the root (what it points at, when it is a
/// link) is renamed to `<base>.pre-restore-<stamp>` (never deleted) and the extracted copy takes
/// its place.
/// Databases: a copy of each one that is there is kept first (without one nothing is changed),
/// then each `db/<name>.sql` is imported (`engine` from the manifest, mysql when it doesn't say).
/// When an import fails, everything goes back to what it was, the files too: half of a restore is
/// no site. A copy that could not be put back stays, and the error says where. After a restore
/// that works the copy of each database that was there stays too: what was made since the backup
/// is only in there (`databaseCopies`: `[{ database, path, listed }]`, listed: in Databases). Returns `{ files, databases, preRestorePath }`,
/// with a `warning` for the window when the restored site lacks something: files whose names this
/// computer can't have (`leftOut` too), and what never was in the backup. `warnings` is the same,
/// one by one, with the window's key and values for those it can say in its language.
pub fn restore(site_name: &str, site_root: &Path, zip_path: &Path, files: bool, databases: bool, dbs: &dyn Databases, progress: Progress) -> Result<Value, String> {
    if !zip_path.exists() {
        return Err(format!("Backup not found: {}", zip_path.display()));
    }
    let f = std::fs::File::open(zip_path).map_err(|e| format!("{}: {e}", zip_path.display()))?;
    let damaged = |e: &dyn std::fmt::Display| format!("The backup file {} is damaged or incomplete, so it can't be restored. Nothing was changed: the site is as it was. ({e})", zip_path.display());
    let mut zip = zip::ZipArchive::new(f).map_err(|e| match &e {
        zip::result::ZipError::Io(io) if !matches!(io.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData) => format!("{}: {e}", zip_path.display()),
        _ => damaged(&e),
    })?;
    let manifest: Value = {
        let mut entry = zip.by_name("manifest.json").map_err(|_| "Invalid backup: missing manifest.json".to_string())?;
        let mut text = String::new();
        std::io::Read::read_to_string(&mut entry, &mut text).map_err(|e| damaged(&e))?;
        serde_json::from_str(&text).map_err(|e| format!("Invalid backup: manifest.json: {e}"))?
    };
    // From the archive's directory, so an entry whose data is damaged is in the list too (and
    // fails when it is extracted).
    let names: Vec<(usize, String)> = (0..zip.len()).filter_map(|i| zip.name_for_index(i).map(|n| (i, n.replace('\\', "/")))).filter(|(_, n)| !n.ends_with('/')).collect();
    let mut root = std::path::absolute(site_root).unwrap_or_else(|_| site_root.to_path_buf());
    let mut dead_link = false;
    if std::fs::symlink_metadata(&root).is_ok_and(|m| m.is_symlink()) {
        match crate::services::ftp::dunce_canon(&root) {
            Some(real) => root = real,
            None => dead_link = true,
        }
    }
    let parent = root.parent().map(Path::to_path_buf).unwrap_or_else(|| root.clone());
    let base = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let unpack = |zip: &mut zip::ZipArchive<std::fs::File>, i: usize, name: &str, rel: &str, dest: &Path| -> Result<bool, String> {
        if unsafe_restore_path(rel) {
            return Err(format!("Invalid backup: {name} can't be restored under that name. Nothing was changed."));
        }
        extract(zip, i, dest).map_err(|e| format!("Couldn't unpack {name} from the backup ({e}). Nothing was changed."))
    };

    let (mut bad_names, mut same_names): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut staging: Option<OwnDir> = None;
    if files {
        progress("Extracting files…", 5.0);
        let wanted: Vec<(usize, &str, &str)> = names.iter().filter_map(|(i, n)| n.strip_prefix("files/").map(|rel| (*i, n.as_str(), rel))).collect();
        check_file_count(&manifest, wanted.len())?;
        let dir = OwnDir::create(&parent, &format!("{base}.restore-tmp-"))?;
        let total = wanted.len();
        for (i, name, rel) in wanted {
            if cfg!(windows) && !unsafe_restore_path(rel) && rel.split('/').any(impossible_on_windows) {
                bad_names.push(rel.to_string());
            } else if !unpack(&mut zip, i, name, rel, &dir.path.join(rel))? {
                same_names.push(rel.to_string());
            }
        }
        if total > 0 && bad_names.len() == total {
            return Err("Windows can't have files with the names in this backup, so restoring it would leave the site empty. Nothing was changed.".into());
        }
        staging = Some(dir);
    }

    // (engine, database, its dump), extracted before the site's folder is touched.
    let mut dumps: Vec<(String, String, PathBuf)> = vec![];
    let mut _dump_dir: Option<OwnDir> = None;
    if databases {
        if !files {
            progress("Importing databases…", 55.0);
        }
        let dir = OwnDir::create(&parent, ".envkit-restore-db-")?;
        let listed = manifest["databases"].as_array().cloned().unwrap_or_default();
        let mut found: Vec<&str> = vec![];
        for (k, (i, name)) in names.iter().filter(|(_, n)| n.starts_with("db/") && n.to_lowercase().ends_with(".sql")).enumerate() {
            let file = name.rsplit('/').next().unwrap_or(name);
            let base = &file[..file.len() - 4];
            let meta = listed.iter().find(|d| d["name"].as_str().is_some_and(|n| safe_db_file_name(n) == base)).or_else(|| listed.iter().find(|d| d["name"] == base));
            let engine = meta.and_then(|m| m["engine"].as_str()).unwrap_or("mysql").to_string();
            let db = meta.and_then(|m| m["name"].as_str()).unwrap_or(base).to_string();
            let sql = dir.path.join(k.to_string()).join(if cfg!(windows) && impossible_on_windows(file) { "dump.sql" } else { file });
            unpack(&mut zip, *i, name, file, &sql)?;
            found.push(base);
            dumps.push((engine, db, sql));
        }
        if let Some(gone) = listed.iter().filter_map(|d| d["name"].as_str()).find(|n| !found.contains(n) && !found.contains(&safe_db_file_name(n).as_str())) {
            return Err(format!("Invalid backup: the dump of database \"{gone}\" is missing from the archive. Nothing was changed."));
        }
        _dump_dir = Some(dir);
    }

    // The copy of each database, None for one that isn't there yet.
    let mut copies: Vec<Option<PathBuf>> = vec![];
    let discard_all = |copies: &[Option<PathBuf>]| copies.iter().flatten().for_each(|c| dbs.discard(c));
    for (engine, db, _) in &dumps {
        let copy = match dbs.exists(engine, db) {
            Err(e) => Err(format!("Couldn't check whether database \"{db}\" is there: {e}\n\nNothing was changed.")),
            Ok(false) => Ok(None),
            Ok(true) => {
                progress(&format!("Keeping a copy of {db}…"), if files { 35.0 } else { 55.0 });
                dbs.keep(engine, db).map(Some).map_err(|e| format!("Couldn't keep a copy of database \"{db}\" first: {e}\n\nNothing was changed. The restore needs that copy to put the database back if its import fails. If you don't need what is in the database now, drop it in Databases and restore again, or restore the files only."))
            }
        };
        match copy {
            Ok(c) => copies.push(c),
            Err(e) => {
                discard_all(&copies);
                return Err(e);
            }
        }
    }

    let mut pre_restore: Option<PathBuf> = None;
    if let Some(mut dir) = staging {
        progress("Swapping site root…", 40.0);
        let pre = parent.join(format!("{base}.pre-restore-{}", stamp_now()));
        if swap_in(site_name, &root, &mut dir, &pre, &rename_with_retry).inspect_err(|_| discard_all(&copies))? {
            pre_restore = Some(pre);
        }
    }
    let mut warnings: Vec<String> = vec![];
    // The note about what never was in the backup, by key (`warnings` in the answer).
    let mut never_note = Value::Null;
    if !bad_names.is_empty() {
        warnings.push(format!("The site was restored without these files, because Windows can't have files with such names: {}. They are still in the backup.", name_some(&bad_names)));
    }
    if !same_names.is_empty() {
        warnings.push(format!("The site was restored without these files, because this disk can't tell their names from those of other files in the backup (upper and lower case are the same to it): {}. They are still in the backup.", name_some(&same_names)));
    }
    if let Some(pre) = &pre_restore {
        let missing = never_in_backup(&manifest, pre);
        if !missing.is_empty() {
            warnings.push(format!("The backup never had these, so the restored site doesn't either: {}. They are in the site's previous folder, {}.", name_some(&missing), pre.display()));
            let (listed, more) = (&missing[..missing.len().min(10)], missing.len().saturating_sub(10));
            never_note = json!({ "message": warnings.last(), "key": "siteDetail.backups.neverInBackup", "params": { "list": listed, "path": pre } });
            if more > 0 {
                never_note["key"] = json!("siteDetail.backups.neverInBackupMore");
                never_note["params"]["more"] = json!(more);
            }
        }
        if dead_link {
            warnings.push(format!("{} was a link that could not be followed. It is a real folder now, and the link itself is {}.", root.display(), pre.display()));
        }
    }
    let left_out = [bad_names, same_names].concat();

    let mut imported: Vec<String> = vec![];
    let mut kept: Vec<Value> = vec![];
    if databases {
        if files {
            progress("Importing databases…", 55.0);
        }
        // Those that weren't there before.
        let mut made: Vec<(&str, &str)> = vec![];
        let total = dumps.len().max(1) as f64;
        for (k, (engine, db, sql)) in dumps.iter().enumerate() {
            progress(&format!("Importing {db}…"), 55.0 + (((k + 1) as f64 / total) * 40.0).round());
            let there = if copies[k].is_some() || made.contains(&(engine, db)) {
                Ok(())
            } else {
                dbs.create(engine, db).map(|()| made.push((engine, db)))
            };
            let Err(e) = there.and_then(|()| dbs.import(engine, db, sql, copies[k].is_some())) else {
                imported.push(db.clone());
                continue;
            };
            progress("Putting everything back as it was…", 97.0);
            let mut left: Vec<String> = vec![];
            for ((engine, db, _), copy) in dumps.iter().zip(&mut copies).take(k + 1).rev() {
                let Some(copy) = copy.take_if(|c| match dbs.put_back(engine, db, c) {
                    Ok(()) => true,
                    Err(why) => {
                        let how = if dbs.listed(engine, db) { format!("restore it in Databases, under Snapshots of {db}") } else { "import that file in Databases".to_string() };
                        left.push(format!(
                            "Database \"{db}\" could not be put back as it was ({}) and may be partly replaced: check it before you use it. A copy of it from before the restore is kept in {}: {how}.",
                            one_line(&why),
                            c.display()
                        ));
                        false
                    }
                }) else { continue };
                dbs.discard(&copy);
            }
            for (engine, db) in made.iter().rev() {
                if let Err(why) = dbs.drop_made(engine, db) {
                    left.push(format!("Database \"{db}\", which was not there before the restore, could not be removed again ({}): drop it in Databases.", one_line(&why)));
                }
            }
            for copy in copies.iter().skip(k + 1).flatten() {
                dbs.discard(copy);
            }
            let whole = left.is_empty();
            if files {
                if let Err(why) = files_back(&parent, &base, &root, pre_restore.as_deref(), &rename_with_retry) {
                    left.push(why);
                } else if !whole {
                    left.push("The site's files are as they were before the restore.".into());
                }
            }
            if whole && left.is_empty() {
                left.push(format!("The restore was undone: the {} as they were before.", if files { "site's files and databases are" } else { "databases are" }));
            }
            return Err(format!("Failed to import database \"{db}\": {e}\n\n{}", left.join("\n\n")));
        }
        // The backup's tables took the place of the user's, rows and tables made since the backup
        // included, so what each database was stays.
        for ((engine, db, _), copy) in dumps.iter().zip(&copies) {
            if let Some(copy) = copy {
                kept.push(json!({ "database": db, "path": copy, "listed": dbs.listed(engine, db) }));
            }
        }
    }
    progress("Restore complete.", 100.0);
    let mut out = json!({ "files": files, "databases": imported, "preRestorePath": pre_restore });
    if !kept.is_empty() {
        out["databaseCopies"] = json!(kept);
    }
    if !left_out.is_empty() {
        out["leftOut"] = json!(left_out);
    }
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("\n\n"));
        out["warnings"] = warnings.iter().map(|w| if never_note["message"] == json!(w) { never_note.clone() } else { json!({ "message": w }) }).collect();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// For a restore that asks for no database.
    struct NoDbs;
    impl Databases for NoDbs {
        fn exists(&self, _: &str, _: &str) -> Result<bool, String> {
            Ok(false)
        }
        fn keep(&self, _: &str, _: &str) -> Result<PathBuf, String> {
            unreachable!()
        }
        fn listed(&self, _: &str, _: &str) -> bool {
            true
        }
        fn create(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn import(&self, _: &str, _: &str, _: &Path, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn put_back(&self, _: &str, _: &str, _: &Path) -> Result<(), String> {
            unreachable!()
        }
        fn drop_made(&self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn discard(&self, _: &Path) {}
    }

    /// A server: each database's content, the calls it got, and the calls it fails.
    struct Dbs {
        has: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
        log: std::cell::RefCell<Vec<String>>,
        fails: Vec<String>,
        /// Where the copies are.
        dir: tempfile::TempDir,
    }
    impl Default for Dbs {
        fn default() -> Self {
            Self::with(&[], &[])
        }
    }
    impl Dbs {
        fn with(has: &[(&str, &str)], fails: &[&str]) -> Self {
            Self {
                has: std::cell::RefCell::new(has.iter().map(|(n, c)| (n.to_string(), c.to_string())).collect()),
                log: std::cell::RefCell::default(),
                fails: fails.iter().map(|f| f.to_string()).collect(),
                dir: tempfile::tempdir().unwrap(),
            }
        }
        fn now(&self) -> Vec<(&'static str, &'static str)> {
            self.has.borrow().iter().map(|(n, c)| (&*n.clone().leak(), &*c.clone().leak())).collect()
        }
        fn copies(&self) -> usize {
            std::fs::read_dir(self.dir.path()).unwrap().count()
        }
        fn did(&self, what: String) -> Result<(), String> {
            let fails = self.fails.contains(&what);
            self.log.borrow_mut().push(what);
            if fails { Err("down".into()) } else { Ok(()) }
        }
    }
    impl Databases for Dbs {
        fn exists(&self, engine: &str, db: &str) -> Result<bool, String> {
            self.did(format!("exists {engine} {db}"))?;
            Ok(self.has.borrow().contains_key(db))
        }
        fn keep(&self, _: &str, db: &str) -> Result<PathBuf, String> {
            self.did(format!("keep {db}"))?;
            let to = self.dir.path().join(format!("{db}.sql"));
            std::fs::write(&to, &self.has.borrow()[db]).unwrap();
            Ok(to)
        }
        fn listed(&self, _: &str, _: &str) -> bool {
            true
        }
        fn create(&self, _: &str, db: &str) -> Result<(), String> {
            self.did(format!("create {db}"))?;
            assert!(self.has.borrow_mut().insert(db.into(), String::new()).is_none());
            Ok(())
        }
        fn import(&self, _: &str, db: &str, sql: &Path, _: bool) -> Result<(), String> {
            self.has.borrow_mut().insert(db.into(), "half".into());
            self.did(format!("import {db}"))?;
            self.has.borrow_mut().insert(db.into(), std::fs::read_to_string(sql).unwrap());
            Ok(())
        }
        fn put_back(&self, _: &str, db: &str, copy: &Path) -> Result<(), String> {
            self.did(format!("put_back {db}"))?;
            self.has.borrow_mut().insert(db.into(), std::fs::read_to_string(copy).unwrap());
            Ok(())
        }
        fn drop_made(&self, _: &str, db: &str) -> Result<(), String> {
            self.did(format!("drop {db}"))?;
            self.has.borrow_mut().remove(db);
            Ok(())
        }
        fn discard(&self, copy: &Path) {
            std::fs::remove_file(copy).unwrap();
        }
    }

    #[test]
    fn ignores_follow_electron() {
        for (p, want) in [("node_modules", true), ("a/node_modules/x.js", true), ("vendor/autoload.php", true), ("storage/logs/laravel.log", true), ("storage/app/x", false), ("src/storage/logs/x", false), (".git/HEAD", true), ("app.php", false), ("", false)] {
            assert_eq!(is_ignored(p), want, "{p}");
        }
        assert_eq!(safe_db_file_name("my db;1"), "my_db_1");
        assert!(dump_failure("shop", "ERROR 2003 (HY000): Can't connect to MySQL server on '127.0.0.1'").contains("isn't running or isn't answering"));
        assert!(dump_failure("shop", "mysqldump: Got error: 1146: Table 'shop.t' doesn't exist (1146)").starts_with("Failed to dump database \"shop\": Table shop.t is listed"));
    }

    /// A link to a folder: a symlink on unix, a junction on Windows (no privilege needed).
    fn link_dir(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let ok = crate::base::process::std_command("cmd").args(["/d", "/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap().status.success();
            assert!(ok, "mklink /J failed");
        }
    }

    #[test]
    fn what_cannot_be_archived_is_reported_not_dropped_silently() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/index.php"), "<?php").unwrap();
        // uploads live outside the project and are linked in (Laravel's public/storage)
        let outside = d.path().join("shared-uploads");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("photo.jpg"), "jpg").unwrap();
        link_dir(&outside, &root.join("public").join("storage"));
        // a link inside an ignored folder is ignored with it, not reported
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        link_dir(&outside, &root.join("node_modules").join("pkg"));

        let (files, left_out) = walk(&root);
        assert_eq!(files, ["public/index.php"]);
        assert_eq!(left_out, ["public/storage"]);

        let dest = d.path().join("backups");
        let info = SiteInfo { name: "site", root: &root, domain: "site.test".into(), framework: "laravel".into(), php_version: None };
        let r = create(&info, &dest, &[], &[], &mut |_, _| Ok(()), &mut |_, _| {}).unwrap();
        assert_eq!(r["leftOut"], json!(["public/storage"]));
        // A database the caller left out is said in leftOut and the manifest, and never dumped.
        let why = "database app (PostgreSQL, from DATABASE_URL in .env): PostgreSQL is not installed in EnvKit.".to_string();
        let r2 = create(&info, &d.path().join("b-db"), &[], std::slice::from_ref(&why), &mut |_, _| panic!("no dump"), &mut |_, _| {}).unwrap();
        assert_eq!(r2["leftOut"], json!(["public/storage", why]));
        assert_eq!(r2["manifest"]["skipped"], json!(["node_modules", "public/storage", why]));
        assert_eq!(r2["manifest"]["databases"], json!([]));
        assert_eq!(r["skipped"], json!(["node_modules", "public/storage"]));
        assert_eq!(r["manifest"]["skipped"], json!(["node_modules", "public/storage"]), "the archive says so too");
        let z = zip::ZipArchive::new(std::fs::File::open(r["path"].as_str().unwrap()).unwrap()).unwrap();
        assert!(!z.file_names().any(|n| n.contains("photo.jpg")), "a link to a folder is never followed");
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_is_reported() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        std::fs::create_dir_all(root.join("private")).unwrap();
        std::fs::write(root.join("private/key"), "k").unwrap();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::set_permissions(root.join("private"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(root.join("private")).is_ok(); // root reads anything
        let (files, left_out) = walk(&root);
        std::fs::set_permissions(root.join("private"), std::fs::Permissions::from_mode(0o755)).unwrap();
        if !readable {
            assert_eq!((files, left_out), (vec!["a.txt".to_string()], vec!["private".to_string()]));
        }
    }

    #[test]
    fn create_and_list_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(root.join("storage/logs")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("index.php"), "<?php echo 1;").unwrap();
        std::fs::write(root.join("src/a.txt"), "a").unwrap();
        std::fs::write(root.join("node_modules/x/i.js"), "x").unwrap();
        std::fs::write(root.join("storage/logs/l.log"), "l").unwrap();
        let dest = d.path().join("backups/site");
        let info = SiteInfo { name: "site", root: &root, domain: "site.test".into(), framework: "generic".into(), php_version: Some("8.3".into()) };
        let r = create(&info, &dest, &[("mysql".into(), "shop".into())], &[], &mut |_, out| std::fs::write(out, "-- dump").map_err(|e| e.to_string()), &mut |_, _| {}).unwrap();
        assert_eq!(r["skipped"], json!(["node_modules", "storage/logs"]));
        assert_eq!(r["leftOut"], json!([]));
        let zip_path = PathBuf::from(r["path"].as_str().unwrap());
        let mut z = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let mut names: Vec<String> = z.file_names().map(str::to_string).collect();
        names.sort();
        assert_eq!(names, ["db/shop.sql", "files/index.php", "files/src/a.txt", "manifest.json"]);
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name("files/src/a.txt").unwrap(), &mut s).unwrap();
        assert_eq!(s, "a");
        let l = list(&dest, "site");
        assert_eq!(l.len(), 1);
        assert_eq!(l[0]["databases"], json!([{ "engine": "mysql", "name": "shop" }]));
        assert_eq!(l[0]["siteName"], "site");
        // A failing dump leaves nothing behind.
        let e = create(&info, &d.path().join("b2"), &[("mysql".into(), "shop".into())], &[], &mut |_, _| Err("boom".into()), &mut |_, _| {}).unwrap_err();
        assert_eq!(e, "Failed to dump database \"shop\": boom");
        assert_eq!(std::fs::read_dir(d.path().join("b2")).unwrap().count(), 0);
        assert!(create(&SiteInfo { root: &d.path().join("gone"), ..info }, &dest, &[], &[], &mut |_, _| Ok(()), &mut |_, _| {}).unwrap_err().starts_with("Site root not found"));
    }

    #[test]
    fn restore_swaps_the_root_aside_and_imports_each_dump() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.txt"), "before").unwrap();
        let dest = d.path().join("backups");
        let info = SiteInfo { name: "site", root: &root, domain: "site.test".into(), framework: "generic".into(), php_version: None };
        let mut lines: Vec<(String, f64)> = vec![];
        let r = create(&info, &dest, &[("postgres".into(), "my-db".into())], &[], &mut |_, out| std::fs::write(out, "-- dump").map_err(|e| e.to_string()), &mut |m, p| lines.push((m.into(), p))).unwrap();
        assert_eq!(lines.first().unwrap(), &("Archiving files…".to_string(), 0.0));
        assert!(lines.iter().any(|(m, p)| m == "Dumping my-db…" && *p == 90.0), "{lines:?}");
        assert_eq!(lines.last().unwrap(), &("Backup complete.".to_string(), 100.0));
        assert_eq!(archive_engines(Path::new(r["path"].as_str().unwrap())), ["postgres"]);
        std::fs::write(root.join("src/a.txt"), "after").unwrap();
        std::fs::write(root.join("new.txt"), "n").unwrap();

        let zip = PathBuf::from(r["path"].as_str().unwrap());
        let dbs = Dbs::default();
        let mut lines: Vec<(String, f64)> = vec![];
        let out = restore("site", &root, &zip, true, true, &dbs, &mut |m, p| lines.push((m.into(), p)))
        .unwrap();
        assert_eq!(std::fs::read_to_string(root.join("src/a.txt")).unwrap(), "before");
        assert!(!root.join("new.txt").exists());
        let pre = PathBuf::from(out["preRestorePath"].as_str().unwrap());
        assert_eq!(std::fs::read_to_string(pre.join("src/a.txt")).unwrap(), "after", "the old root is kept");
        assert_eq!(dbs.now(), [("my-db", "-- dump")]);
        assert_eq!(*dbs.log.borrow(), ["exists postgres my-db", "create my-db", "import my-db"]);
        assert_eq!(out["databases"], json!(["my-db"]));
        assert_eq!(lines.iter().map(|(m, p)| format!("{p} {m}")).collect::<Vec<_>>(), ["5 Extracting files…", "40 Swapping site root…", "55 Importing databases…", "95 Importing my-db…", "100 Restore complete."]);
        assert!(!std::fs::read_dir(d.path()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".envkit-restore-db-")), "the dump folder is gone");

        // Files only: nothing imported, no preRestorePath when only databases.
        let dbs = Dbs::with(&[("my-db", "mine")], &["import my-db"]);
        let e = restore("site", &root, &zip, false, true, &dbs, &mut |_, _| {}).unwrap_err();
        assert_eq!(e, "Failed to import database \"my-db\": down\n\nThe restore was undone: the databases are as they were before.");
        assert_eq!((dbs.now(), dbs.copies()), (vec![("my-db", "mine")], 0));
        let out = restore("site", &root, &zip, false, false, &NoDbs, &mut |_, _| {}).unwrap();
        assert_eq!(out, json!({ "files": false, "databases": [], "preRestorePath": null }));
        assert_eq!(restore("site", &root, &d.path().join("nope.zip"), true, false, &NoDbs, &mut |_, _| {}).unwrap_err(), format!("Backup not found: {}", d.path().join("nope.zip").display()));

        // remove: zips only, and it must exist.
        assert_eq!(remove(&root.join("src/a.txt")).unwrap_err(), "Refusing to delete a non-zip backup path.");
        remove(&zip).unwrap();
        assert!(remove(&zip).unwrap_err().starts_with("Backup not found: "));
    }

    /// A site folder with one file, and a zip of `entries` next to it.
    fn site_and_zip(entries: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("live.txt"), "live").unwrap();
        let zip_path = d.path().join("backup.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        for (name, text) in entries {
            z.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)).unwrap();
            z.write_all(text.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        (d, root, zip_path)
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    fn restore_all(root: &Path, zip: &Path) -> Result<Value, String> {
        restore("site", root, zip, true, true, &NoDbs, &mut |_, _| {})
    }

    const MANIFEST: &str = r#"{"version":1,"site":{"name":"site"},"createdAt":"2026-01-01T00:00:00.000Z","databases":[],"skipped":[]}"#;
    const MANIFEST_DB: &str = r#"{"version":1,"site":{"name":"site"},"databases":[{"engine":"mysql","name":"shop"}],"skipped":[]}"#;

    #[test]
    fn restore_never_touches_a_folder_it_did_not_make() {
        let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", MANIFEST)]);
        let theirs = d.path().join("site.restore-tmp");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("work.txt"), "mine").unwrap();
        restore_all(&root, &zip).unwrap();
        assert_eq!(std::fs::read_to_string(theirs.join("work.txt")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "a");
        assert_eq!(names_in(d.path()).len(), 4, "only the zip, the site, the old root and their folder: {:?}", names_in(d.path()));
    }

    /// The staging folder of the restore under way.
    fn staging_of(parent: &Path) -> PathBuf {
        parent.join(names_in(parent).into_iter().find(|n| n.starts_with("site.restore-tmp")).unwrap())
    }

    #[test]
    fn a_restore_that_cannot_put_the_files_in_place_puts_the_site_back() {
        let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", MANIFEST)]);
        let e = restore("site", &root, &zip, true, false, &NoDbs, &mut |m, _| {
            if m == "Swapping site root…" {
                std::fs::remove_dir_all(staging_of(d.path())).unwrap();
            }
        })
        .unwrap_err();
        assert_eq!(std::fs::read_to_string(root.join("live.txt")).unwrap(), "live");
        assert!(e.starts_with("Couldn't restore site: ") && e.ends_with("Nothing was changed."), "{e}");
        assert_eq!(names_in(d.path()), ["backup.zip", "site"]);
    }

    /// An antivirus scan holds a file of the unpacked copy for a moment.
    #[cfg(windows)]
    #[test]
    fn a_short_lock_on_the_unpacked_files_is_waited_out() {
        use std::os::windows::fs::OpenOptionsExt;
        let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", MANIFEST)]);
        restore("site", &root, &zip, true, false, &NoDbs, &mut |m, _| {
            if m == "Swapping site root…" {
                let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(staging_of(d.path()).join("a.txt")).unwrap();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    drop(held);
                });
            }
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "a");
    }

    #[test]
    fn when_the_site_cannot_be_put_back_the_error_says_where_everything_is() {
        let d = tempfile::tempdir().unwrap();
        let (root, pre) = (d.path().join("site"), d.path().join("site.pre-restore-1"));
        std::fs::create_dir_all(&root).unwrap();
        let mut staging = OwnDir::create(d.path(), "site.restore-tmp-").unwrap();
        let new = staging.path.clone();
        let e = swap_in("site", &root, &mut staging, &pre, &|from, to| if from == root { std::fs::rename(from, to) } else { Err(std::io::Error::other("held")) }).unwrap_err();
        drop(staging);
        assert!(pre.is_dir() && new.is_dir(), "both copies are kept");
        assert!(e.contains(&pre.display().to_string()) && e.contains(&new.display().to_string()) && !e.contains("Nothing was changed"), "{e}");
    }

    /// Asserts the archive is refused with the site (and the folder around it) as it was.
    fn refused(d: &tempfile::TempDir, root: &Path, zip: &Path) -> String {
        let dbs = Dbs::default();
        let e = restore("site", root, zip, true, true, &dbs, &mut |_, _| {});
        assert_eq!(names_in(root), ["live.txt"], "the site was touched: {e:?}");
        assert_eq!(names_in(d.path()), ["backup.zip", "site"]);
        assert!(dbs.log.borrow().is_empty(), "nothing is asked or imported");
        e.unwrap_err()
    }

    #[test]
    fn an_archive_without_the_sites_files_is_refused() {
        // A database only: Electron's and this app's backups always hold the site's files too.
        let (d, root, zip) = site_and_zip(&[("db/shop.sql", "-- dump"), ("manifest.json", MANIFEST_DB)]);
        assert!(refused(&d, &root, &zip).starts_with("This backup holds only a database"));
        // Some other zip with a manifest.json (a browser extension).
        let (d, root, zip) = site_and_zip(&[("manifest.json", r#"{"manifest_version":3,"name":"ext","version":"1.0"}"#), ("popup.html", "x")]);
        assert_eq!(refused(&d, &root, &zip), "Invalid backup: this zip holds no site files. Nothing was changed.");
        // Fewer files than went in.
        let counted = MANIFEST.replace("\"skipped\"", "\"files\":2,\"skipped\"");
        let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", &counted)]);
        assert_eq!(refused(&d, &root, &zip), "Invalid backup: 2 site files were backed up and the archive holds 1. Nothing was changed.");
        // A name that leads out of the site.
        for bad in ["files/../out.txt", "files//out.txt", "files/a:b/../../out.txt"] {
            let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), (bad, "x"), ("manifest.json", MANIFEST)]);
            assert_eq!(refused(&d, &root, &zip), format!("Invalid backup: {bad} can't be restored under that name. Nothing was changed."));
        }
        // Made while the site's folder could not be read (this app's, and one without the count).
        for unread in [MANIFEST.replace("\"skipped\":[]", "\"files\":0,\"skipped\":[\".\"]"), MANIFEST.replace("\"skipped\":[]", "\"skipped\":[\".\"]")] {
            let (d, root, zip) = site_and_zip(&[("manifest.json", &unread)]);
            assert!(refused(&d, &root, &zip).starts_with("This backup holds no site files, because the site's folder could not be read"));
        }
    }

    #[test]
    fn a_damaged_archive_is_refused_before_the_site_is_touched() {
        let entries = [("files/a.txt", "a-text"), ("files/b.txt", "b-text"), ("db/shop.sql", "-- dump"), ("manifest.json", MANIFEST_DB)];
        let at = |bytes: &[u8], what: &str| bytes.windows(what.len()).position(|w| w == what.as_bytes()).unwrap();
        // An entry's own header is gone (30 bytes before its name).
        let (d, root, zip) = site_and_zip(&entries);
        let whole = std::fs::read(&zip).unwrap();
        let mut b = whole.clone();
        let i = at(&b, "files/b.txt") - 30;
        b[i..i + 4].fill(0);
        std::fs::write(&zip, &b).unwrap();
        assert!(refused(&d, &root, &zip).starts_with("Couldn't unpack files/b.txt from the backup"));
        // A dump whose bytes changed (its checksum tells).
        let mut b = whole.clone();
        let i = at(&b, "-- dump");
        b[i] = b'X';
        std::fs::write(&zip, &b).unwrap();
        assert!(refused(&d, &root, &zip).starts_with("Couldn't unpack db/shop.sql from the backup"));
        // Cut short.
        for keep in [whole.len() - 40, 10, 0] {
            std::fs::write(&zip, &whole[..keep]).unwrap();
            let e = refused(&d, &root, &zip);
            assert!(e.starts_with(&format!("The backup file {} is damaged or incomplete, so it can't be restored. Nothing was changed: the site is as it was.", zip.display())), "{e}");
            assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:backup:restore': Error: {e}")), "{e}");
        }
        // The database the manifest lists isn't in it.
        let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", MANIFEST_DB)]);
        assert_eq!(refused(&d, &root, &zip), "Invalid backup: the dump of database \"shop\" is missing from the archive. Nothing was changed.");
    }

    #[test]
    fn valid_backups_old_and_new_still_restore() {
        // An empty site: this app's backup, and one from before the file count (or Electron's).
        let (d, root, old) = site_and_zip(&[("manifest.json", MANIFEST)]);
        let empty = d.path().join("empty");
        std::fs::create_dir_all(empty.join("node_modules")).unwrap();
        let info = SiteInfo { name: "site", root: &empty, domain: "site.test".into(), framework: "generic".into(), php_version: None };
        let r = create(&info, &d.path().join("b"), &[("mysql".into(), "shop".into())], &[], &mut |_, out| std::fs::write(out, "-- dump").map_err(|e| e.to_string()), &mut |_, _| {}).unwrap();
        for zip in [old.as_path(), Path::new(r["path"].as_str().unwrap())] {
            std::fs::write(root.join("live.txt"), "live").unwrap();
            let out = restore_all(&root, zip).unwrap();
            assert!(names_in(&root).is_empty());
            let pre = PathBuf::from(out["preRestorePath"].as_str().unwrap());
            assert_eq!(names_in(&pre), ["live.txt"]);
            std::fs::remove_dir_all(&pre).unwrap(); // (stamped to the second)
        }
        // Electron's first zips on Windows: folder entries, backslashes. A name with dots in it
        // is an ordinary file.
        let (_d, root, zip) = site_and_zip(&[("files/app/", ""), ("files\\app\\a.txt", "a"), ("files/app/[...slug]/page.tsx", "p"), ("manifest.json", MANIFEST)]);
        restore_all(&root, &zip).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("app/a.txt")).unwrap(), "a");
        assert_eq!(std::fs::read_to_string(root.join("app/[...slug]/page.tsx")).unwrap(), "p");
    }

    #[test]
    fn a_site_folder_that_cannot_be_read_gets_no_backup() {
        // A file in its place: listing it fails on every system.
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("site");
        std::fs::write(&root, "x").unwrap();
        let info = SiteInfo { name: "site", root: &root, domain: "site.test".into(), framework: "generic".into(), php_version: None };
        let dest = d.path().join("b");
        let r = create(&info, &dest, &[], &[], &mut |_, _| Ok(()), &mut |_, _| {});
        assert!(names_in(&dest).is_empty(), "{r:?}");
        assert!(r.unwrap_err().starts_with(&format!("Couldn't read the site's folder {}", root.display())));
    }

    /// A Mac's names; `C:x` and `a:b` would leave the folder or hide in another file.
    #[cfg(windows)]
    #[test]
    fn names_windows_cannot_have_are_left_out_and_said() {
        let bad = ["up/12:30.jpg", "a:b/c.txt", "C:x", "what?.md", "aux.php", "end.", "end /x"];
        let entries: Vec<(String, &str)> = bad.iter().map(|n| (format!("files/{n}"), "x")).collect();
        let mut all: Vec<(&str, &str)> = entries.iter().map(|(n, t)| (n.as_str(), *t)).collect();
        all.extend([("files/a.txt", "a"), ("files/up/ok.jpg", "o"), ("files/auxiliary.php", "p"), ("manifest.json", MANIFEST)]);
        let (_d, root, zip) = site_and_zip(&all);
        let out = restore_all(&root, &zip).unwrap();
        assert_eq!(names_in(&root), ["a.txt", "auxiliary.php", "up"]);
        assert_eq!(names_in(&root.join("up")), ["ok.jpg"]);
        assert_eq!(out["leftOut"], json!(bad));
        assert!(out["warning"].as_str().unwrap().contains("up/12:30.jpg, a:b/c.txt"), "{out}");
        // Nothing but such names: no empty site.
        let (d, root, zip) = site_and_zip(&[("files/a:b", "x"), ("manifest.json", MANIFEST)]);
        assert!(refused(&d, &root, &zip).starts_with("Windows can't have files with the names in this backup"));
    }

    #[test]
    fn what_the_backup_never_had_is_said_when_the_site_had_it() {
        let skipped = r#""skipped":["vendor",".git","node_modules","public/storage","../backup.zip","C:/",".","database app (PostgreSQL): not installed"]"#;
        let manifest = MANIFEST.replace("\"skipped\":[]", skipped);
        let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", &manifest)]);
        for dir in ["vendor", ".git", "public"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        link_dir(d.path(), &root.join("public").join("storage"));
        let out = restore_all(&root, &zip).unwrap();
        let pre = out["preRestorePath"].as_str().unwrap();
        assert_eq!(out["warning"], json!(format!("The backup never had these, so the restored site doesn't either: vendor, .git, public/storage. They are in the site's previous folder, {pre}.")));
        // For the window: the same note by key, to show it in its language.
        assert_eq!(
            out["warnings"],
            json!([{ "message": out["warning"], "key": "siteDetail.backups.neverInBackup", "params": { "list": ["vendor", ".git", "public/storage"], "path": pre } }])
        );
        assert_eq!(out.get("leftOut"), None);
        // Nothing of it in the site: nothing to say.
        let (_d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", &manifest)]);
        assert_eq!(restore_all(&root, &zip).unwrap().get("warning"), None);
        // Many are not all named.
        let names: Vec<String> = (1..=12).map(|n| format!("link{n}")).collect();
        let (_d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", &MANIFEST.replace("\"skipped\":[]", &format!("\"skipped\":{}", json!(names))))]);
        for n in &names {
            std::fs::create_dir(root.join(n)).unwrap();
        }
        let out = restore_all(&root, &zip).unwrap();
        let w = out["warning"].as_str().unwrap();
        assert!(w.contains("link9, link10 and 2 more. They are in"), "{w}");
        let note = &out["warnings"][0];
        assert_eq!((&note["key"], &note["params"]["more"], note["params"]["list"].as_array().map(Vec::len)), (&json!("siteDetail.backups.neverInBackupMore"), &json!(2), Some(10)), "{note}");
    }

    /// Windows and a Mac's usual disk.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn names_that_differ_only_in_case_do_not_replace_each_other() {
        let (_d, root, zip) = site_and_zip(&[
            ("files/Logo.png", "first"),
            ("files/logo.png", "second"),
            ("files/App/a.txt", "a"),
            ("files/app/b.txt", "b"),
            // A file and a folder.
            ("files/docs", "file"),
            ("files/Docs/in/x.txt", "x"),
            ("files/APP", "file"),
            ("manifest.json", MANIFEST),
        ]);
        let out = restore_all(&root, &zip);
        assert_eq!(std::fs::read_to_string(root.join("logo.png")).ok().as_deref(), Some("first"), "{out:?}");
        let out = out.unwrap();
        assert_eq!(names_in(&root), ["App", "Logo.png", "docs"]);
        assert_eq!(names_in(&root.join("App")), ["a.txt", "b.txt"]);
        assert_eq!(out["leftOut"], json!(["logo.png", "Docs/in/x.txt", "APP"]));
        assert!(out["warning"].as_str().unwrap().ends_with("(upper and lower case are the same to it): logo.png, Docs/in/x.txt, APP. They are still in the backup."), "{out}");
    }

    #[test]
    fn a_site_folder_that_is_a_link_stays_one() {
        let (d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("manifest.json", MANIFEST)]);
        let real = d.path().join("elsewhere").join("shop");
        std::fs::create_dir(d.path().join("elsewhere")).unwrap();
        std::fs::rename(&root, &real).unwrap();
        link_dir(&real, &root);
        let out = restore_all(&root, &zip).unwrap();
        assert!(std::fs::symlink_metadata(&root).unwrap().is_symlink());
        assert_eq!((names_in(&root), names_in(&real)), (vec!["a.txt".to_string()], vec!["a.txt".to_string()]));
        let pre = PathBuf::from(out["preRestorePath"].as_str().unwrap());
        assert_eq!((names_in(&pre), pre.parent().unwrap().file_name().unwrap()), (vec!["live.txt".to_string()], "elsewhere".as_ref()));
        assert_eq!(out.get("warning"), None);
        // One that leads nowhere can't be followed.
        std::fs::remove_dir_all(d.path().join("elsewhere")).unwrap();
        let out = restore_all(&root, &zip).unwrap();
        assert!(!std::fs::symlink_metadata(&root).unwrap().is_symlink());
        assert_eq!(names_in(&root), ["a.txt"]);
        assert!(out["warning"].as_str().unwrap().contains("was a link that could not be followed. It is a real folder now"), "{out}");
    }

    /// Two databases of the user's and one that isn't there, all in the backup.
    fn site_and_three() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let manifest = MANIFEST_DB.replace("[{\"engine\":\"mysql\",\"name\":\"shop\"}]", "[]");
        site_and_zip(&[("files/a.txt", "a"), ("db/one.sql", "new one"), ("db/three.sql", "new three"), ("db/two.sql", "new two"), ("manifest.json", &manifest)])
    }
    const MINE: [(&str, &str); 2] = [("one", "my one"), ("two", "my two")];

    #[test]
    fn a_failed_import_leaves_the_site_as_it_was() {
        for fails in ["import one", "import three", "import two", "create three"] {
            let (d, root, zip) = site_and_three();
            let dbs = Dbs::with(&MINE, &[fails]);
            let e = restore("site", &root, &zip, true, true, &dbs, &mut |_, _| {}).unwrap_err();
            assert_eq!((dbs.now(), dbs.copies()), (MINE.to_vec(), 0), "{e}");
            assert_eq!((names_in(&root), names_in(d.path())), (vec!["live.txt".to_string()], vec!["backup.zip".to_string(), "site".to_string()]), "{e}");
            assert_eq!(e, format!("Failed to import database \"{}\": down\n\nThe restore was undone: the site's files and databases are as they were before.", &fails[7..]));
        }
        // A site whose folder was gone has none again.
        let (d, root, zip) = site_and_three();
        std::fs::remove_dir_all(&root).unwrap();
        restore("site", &root, &zip, true, true, &Dbs::with(&MINE, &["import two"]), &mut |_, _| {}).unwrap_err();
        assert_eq!(names_in(d.path()), ["backup.zip"]);
    }

    #[test]
    fn a_restore_that_works_keeps_its_copies() {
        let (_d, root, zip) = site_and_three();
        let dbs = Dbs::with(&MINE, &[]);
        let out = restore("site", &root, &zip, true, true, &dbs, &mut |_, _| {}).unwrap();
        assert_eq!(out["databases"], json!(["one", "three", "two"]));
        assert_eq!(dbs.now(), [("one", "new one"), ("three", "new three"), ("two", "new two")]);
        let kept: Vec<&str> = out["databaseCopies"].as_array().unwrap().iter().map(|c| c["database"].as_str().unwrap()).collect();
        assert_eq!((kept, dbs.copies()), (vec!["one", "two"], 2), "each one that was there, not the new one: {out}");
        assert_eq!(std::fs::read_to_string(dbs.dir.path().join("two.sql")).unwrap(), "my two");
    }

    #[test]
    fn a_replaced_postgres_database_keeps_its_copy() {
        let manifest = MANIFEST_DB.replace("[{\"engine\":\"mysql\",\"name\":\"shop\"}]", "[{\"engine\":\"postgres\",\"name\":\"one\"},{\"engine\":\"postgres\",\"name\":\"new\"}]");
        let (_d, root, zip) = site_and_zip(&[("files/a.txt", "a"), ("db/new.sql", "new new"), ("db/one.sql", "new one"), ("db/two.sql", "new two"), ("manifest.json", &manifest)]);
        let dbs = Dbs::with(&MINE, &[]);
        let out = restore("site", &root, &zip, true, true, &dbs, &mut |_, _| {}).unwrap();
        let (one, two) = (dbs.dir.path().join("one.sql"), dbs.dir.path().join("two.sql"));
        assert_eq!(out["databaseCopies"], json!([{ "database": "one", "path": one, "listed": true }, { "database": "two", "path": two, "listed": true }]), "MySQL's too, not the new one");
        assert_eq!((std::fs::read_to_string(&one).unwrap().as_str(), dbs.copies()), ("my one", 2));
    }

    #[test]
    fn without_a_copy_of_every_database_nothing_is_changed() {
        for (fails, says) in [("keep two", "Couldn't keep a copy of database \"two\" first: down\n\nNothing was changed."), ("exists mysql three", "Couldn't check whether database \"three\" is there: down\n\nNothing was changed.")] {
            let (d, root, zip) = site_and_three();
            let dbs = Dbs::with(&MINE, &[fails]);
            let e = restore("site", &root, &zip, true, true, &dbs, &mut |_, _| {}).unwrap_err();
            assert!(e.starts_with(says), "{e}");
            assert_eq!((dbs.now(), dbs.copies(), names_in(&root), names_in(d.path()).len()), (MINE.to_vec(), 0, vec!["live.txt".to_string()], 2));
            assert!(!dbs.log.borrow().iter().any(|l| l.starts_with("import") || l.starts_with("create")));
        }
    }

    #[test]
    fn a_database_that_cannot_be_put_back_keeps_its_copy_and_says_where() {
        let (d, root, zip) = site_and_three();
        let dbs = Dbs::with(&MINE, &["import two", "put_back one", "drop three"]);
        let e = restore("site", &root, &zip, true, true, &dbs, &mut |_, _| {}).unwrap_err();
        let kept = dbs.dir.path().join("one.sql");
        assert_eq!((std::fs::read_to_string(&kept).unwrap().as_str(), dbs.copies()), ("my one", 1));
        assert_eq!(names_in(&root), ["live.txt"], "the files go back all the same");
        assert_eq!(names_in(d.path()).len(), 2);
        assert_eq!(e, format!("Failed to import database \"two\": down\n\nDatabase \"one\" could not be put back as it was (down) and may be partly replaced: check it before you use it. A copy of it from before the restore is kept in {}: restore it in Databases, under Snapshots of one.\n\nDatabase \"three\", which was not there before the restore, could not be removed again (down): drop it in Databases.\n\nThe site's files are as they were before the restore.", kept.display()));
    }

    #[test]
    fn files_that_cannot_go_back_are_named() {
        let d = tempfile::tempdir().unwrap();
        let (root, pre) = (d.path().join("site"), d.path().join("site.pre-restore-1"));
        for (dir, file) in [(&root, "restored"), (&pre, "mine")] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(file), "").unwrap();
        }
        let e = files_back(d.path(), "site", &root, Some(&pre), &|from, to| if from == pre { Err(std::io::Error::other("held")) } else { std::fs::rename(from, to) }).unwrap_err();
        assert_eq!((names_in(&root), names_in(&pre)), (vec!["restored".to_string()], vec!["mine".to_string()]));
        assert!(e.contains(&format!("The files from before are in {}.", pre.display())), "{e}");
        files_back(d.path(), "site", &root, Some(&pre), &|from, to| std::fs::rename(from, to)).unwrap();
        assert_eq!((names_in(&root), names_in(d.path())), (vec!["mine".to_string()], vec!["site".to_string()]));
    }
}
