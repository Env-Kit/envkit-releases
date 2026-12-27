//! "Repair MySQL" for a FRESH install only (Electron's src/engine/services/mysql-fresh-repair.ts).
//! Re-initializing is safe exactly when the data folder holds nothing of the user's: no schema
//! besides the server's own, no general tablespace, no symlinked database. Any doubt (unreadable
//! folder, unknown entry that could be a schema) means "has user data", and the caller refuses
//! and shows the real error plus a manual guide. Never clear a data dir that has
//! real schemas.

use std::path::{Path, PathBuf};

/// Electron's BRAND.name.
pub const BRAND: &str = "EnvKit";

/// Schemas the server itself creates (MariaDB still ships an empty `test`).
const SYSTEM_SCHEMAS: &[&str] = &["mysql", "sys", "performance_schema", "information_schema", "test"];

/// Root-level tablespace files that belong to the server: mysql.ibd, ibdataN, ibtmpN, undo_N(.ibu), undoN.
fn system_tablespace(lower: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    lower == "mysql.ibd"
        || lower.strip_prefix("ibdata").is_some_and(digits)
        || lower.strip_prefix("ibtmp").is_some_and(digits)
        || lower.strip_prefix("undo").is_some_and(|r| {
            let r = r.strip_prefix('_').unwrap_or(r);
            digits(r.strip_suffix(".ibu").unwrap_or(r))
        })
}

/// User schemas (and other user data) in `data_dir`, None when it can't be read; a missing
/// folder has none. Electron's mysqlUserData.
pub fn user_data(data_dir: &Path) -> Option<Vec<String>> {
    let entries = match std::fs::read_dir(data_dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(vec![]),
        Err(_) => return None,
    };
    let mut found = vec![];
    for e in entries {
        let e = e.ok()?;
        let name = e.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        let ft = e.file_type().ok()?;
        // A symlink counts as a folder whatever it points at (Dirent.isSymbolicLink).
        let is_dir = ft.is_dir() || ft.is_symlink();
        if is_dir {
            // MariaDB's `test` only counts as the server's own while it holds nothing but db.opt.
            if lower == "test" {
                match std::fs::read_dir(e.path()) {
                    Ok(inner) => {
                        if inner.flatten().any(|f| {
                            let n = f.file_name().to_string_lossy().into_owned();
                            n.to_lowercase() != "db.opt" && !n.starts_with('.')
                        }) {
                            found.push(name);
                        }
                    }
                    Err(_) => found.push(name),
                }
                continue;
            }
            if SYSTEM_SCHEMAS.contains(&lower.as_str()) || (lower.starts_with('#') && !lower.starts_with("#mysql50#")) || lower == "lost+found" || lower == ".ds_store" {
                continue;
            }
            found.push(name);
        } else if lower.ends_with(".sym") || (lower.ends_with(".ibd") && !system_tablespace(&lower)) {
            found.push(name);
        }
    }
    found.sort();
    Some(found)
}

/// `<dataDir>.broken-YYYYMMDD-HHMMSS` (local time; `-2`, `-3`… when taken).
pub fn broken_name(data_dir: &Path, unix: i64) -> PathBuf {
    let t = crate::sites::cron::local_tm(unix);
    let stamp = format!("{}{:02}{:02}-{:02}{:02}{:02}", t.year, t.month, t.dom, t.hour, t.minute, t.second);
    let base = data_dir.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
    let mut candidate = PathBuf::from(format!("{base}.broken-{stamp}"));
    let mut i = 2;
    while candidate.exists() {
        candidate = PathBuf::from(format!("{base}.broken-{stamp}-{i}"));
        i += 1;
    }
    candidate
}

/// What a user with real databases is told instead (nothing is touched).
pub fn manual_guide(data_dir: &Path, schemas: &[String], last_error: Option<&str>) -> String {
    let mut shown = schemas.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
    if schemas.len() > 8 {
        shown.push_str(&format!(", … ({} total)", schemas.len()));
    }
    let name = BRAND;
    [
        format!("MySQL's data folder has your databases ({shown}), so {name} will not reset it."),
        last_error.map(|e| format!("MySQL's error:\n{}", e.trim())).unwrap_or_default(),
        "To recover by hand:".into(),
        format!("1. Stop MySQL in {name} and copy the whole folder somewhere safe: {}", data_dir.display()),
        "2. Read mysql-error.log in that folder: it names the file InnoDB refused (a redo log, ibdata1, an .ibd).".into(),
        "3. \"must be writable\" / \"Access is denied\": give your user Full control of the folder (Properties → Security),".into(),
        "   and exclude it from antivirus / OneDrive sync; then start MySQL again.".into(),
        "4. Corrupt redo logs: add innodb_force_recovery=1 under [mysqld] in my.ini, start MySQL, export each".into(),
        "   database (phpMyAdmin → Export, or mysqldump), remove the line, then rebuild from those dumps.".into(),
    ]
    .into_iter()
    .filter(|l| !l.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

/// The last `max` non-empty lines of `<data_dir>/mysql-error.log`.
pub fn error_log_tail(data_dir: &Path, max: usize) -> Option<String> {
    let text = std::fs::read(data_dir.join("mysql-error.log")).ok()?;
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_end()).filter(|l| !l.is_empty()).collect();
    (!lines.is_empty()).then(|| lines[lines.len().saturating_sub(max)..].join("\n"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn only_the_servers_own_schemas_count_as_fresh() {
        let d = tempfile::tempdir().unwrap();
        let dd = d.path().join("data");
        assert_eq!(user_data(&dd), Some(vec![]));
        for s in ["mysql", "sys", "performance_schema", "#innodb_redo", "test"] {
            std::fs::create_dir_all(dd.join(s)).unwrap();
        }
        std::fs::write(dd.join("test/db.opt"), "").unwrap();
        for f in ["ibdata1", "ibtmp1", "mysql.ibd", "undo_001", "undo001", "ib_logfile0", "mysql-error.log"] {
            std::fs::write(dd.join(f), "").unwrap();
        }
        assert_eq!(user_data(&dd), Some(vec![]));
        std::fs::write(dd.join("test/t.frm"), "").unwrap();
        std::fs::create_dir_all(dd.join("shop")).unwrap();
        std::fs::create_dir_all(dd.join("#mysql50#old")).unwrap();
        std::fs::write(dd.join("ts1.ibd"), "").unwrap();
        std::fs::write(dd.join("blog.sym"), "").unwrap();
        assert_eq!(user_data(&dd).unwrap(), ["#mysql50#old", "blog.sym", "shop", "test", "ts1.ibd"]);
    }

    #[test]
    fn the_guide_and_the_moved_name_read_like_electrons() {
        let d = tempfile::tempdir().unwrap();
        let dd = d.path().join("data");
        let schemas: Vec<String> = (1..=9).map(|i| format!("db{i}")).collect();
        let g = manual_guide(&dd, &schemas, Some("  [ERROR] boom \n"));
        assert!(g.starts_with(&format!("MySQL's data folder has your databases (db1, db2, db3, db4, db5, db6, db7, db8, … (9 total)), so {} will not reset it.\nMySQL's error:\n[ERROR] boom\nTo recover by hand:", BRAND)), "{g}");
        assert!(!manual_guide(&dd, &schemas[..1], None).contains("MySQL's error"));
        let a = broken_name(&dd, 1_700_000_000);
        assert!(a.to_string_lossy().starts_with(&format!("{}.broken-", dd.display())), "{a:?}");
        std::fs::create_dir_all(&a).unwrap();
        assert_eq!(broken_name(&dd, 1_700_000_000), PathBuf::from(format!("{}-2", a.display())));
        std::fs::create_dir_all(&dd).unwrap();
        std::fs::write(dd.join("mysql-error.log"), "a\n\nb\r\nc\n").unwrap();
        assert_eq!(error_log_tail(&dd, 2).as_deref(), Some("b\nc"));
    }
}
