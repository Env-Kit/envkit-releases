//! Moving a PostgreSQL user's data to a newer version (macOS/Windows, envkit-releases#253). Each
//! installed version keeps its cluster in `<services>/postgres/<full version>/data`, so a plain
//! install of 18.7 next to 18.4 (or of 19) started on an EMPTY cluster and the databases looked
//! gone. Two moves, both user-clicked:
//!
//! - **Update** (same major, 18.4 → 18.7): minor releases share the on-disk format, so the stopped
//!   cluster's folder is COPIED into the new version (the folder is per full version, so the new
//!   binaries can't simply point at the old one without breaking the "each version owns its
//!   data" layout the rest of the app relies on), the new version made active and started, and
//!   `SELECT version()` checked. The old folder stays as it was: going back is a switch.
//! - **Upgrade** (newer major, 18 → 19): `pg_upgrade` from the new version's `bin`, in copy mode
//!   (never `--link`, so the old cluster is never modified), into a new cluster initdb'd with the
//!   old one's encoding, collation, ctype, locale provider, data-checksum setting and bootstrap
//!   superuser; `pg_upgrade --check` first. Only when pg_upgrade can't be used (the new version
//!   ships without it, or `--check` reports data types pg_upgrade can't carry, "Your
//!   installation contains …") the data goes through `pg_dumpall` | `psql` instead.
//!
//! On any failure before the new version runs, the old version is active again and running as
//! before. This file holds the pure parts (versions, argv, parsing); the engine side is
//! `engine_pg_upgrade.rs`.
use std::path::{Path, PathBuf};

/// What kind of move `from` → `to` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Same major (18.4 → 18.7): the "update".
    Minor,
    /// A newer major (18.x → 19.x): the guided upgrade.
    Major,
}

/// `18.4` → (18, 4); `19.0` → (19, 0); `19` → (19, 0). Pre-10 versions (three parts, a two-part
/// major) and anything else: None.
pub fn nums(v: &str) -> Option<(u32, u32)> {
    let mut it = v.trim().split('.');
    let n = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u32>().ok()).flatten();
    let major = n(it.next()?)?;
    let minor = match it.next() {
        Some(s) => n(s)?,
        None => 0,
    };
    (it.next().is_none() && major >= 10).then_some((major, minor))
}

/// Whether `from`'s data may move to `to`, and how. Never a downgrade, never the same version.
pub fn plan(from: &str, to: &str) -> Result<Kind, String> {
    let a = nums(from).ok_or_else(|| format!("PostgreSQL {from} can't be updated by EnvKit (versions 10 and newer only)"))?;
    let b = nums(to).ok_or_else(|| format!("Unknown PostgreSQL version: {to}"))?;
    if b <= a {
        return Err(format!("PostgreSQL {to} is not newer than {from}: an older server can't read a newer one's data"));
    }
    Ok(if a.0 == b.0 { Kind::Minor } else { Kind::Major })
}

/// The newest offered version of `active`'s own major above it (18.4 with 18.7 offered: 18.7):
/// what the update dot and "Update to 18.x" mean.
pub fn minor_target(active: &str, offered: &[String]) -> Option<String> {
    best(offered.iter().filter(|v| plan(active, v) == Ok(Kind::Minor)))
}

/// The newest offered version of the highest major above `active`'s (18.4 with 19.0 offered:
/// 19.0): what "Upgrade to 19" means. Never automatic.
pub fn major_target(active: &str, offered: &[String]) -> Option<String> {
    best(offered.iter().filter(|v| plan(active, v) == Ok(Kind::Major)))
}

fn best<'a>(it: impl Iterator<Item = &'a String>) -> Option<String> {
    it.filter_map(|v| nums(v).map(|n| (n, v))).max_by_key(|(n, _)| *n).map(|(_, v)| v.clone())
}

pub fn major_of(v: &str) -> Option<u32> {
    nums(v).map(|n| n.0)
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// A program in a server's `bin`.
pub fn tool(root: &Path, name: &str) -> PathBuf {
    root.join("bin").join(exe(name))
}

/// The folder holding `bin/postgres` in an installed version's folder: the folder itself (the
/// installer flattens EDB's `pgsql/`), else its one subfolder that has it (an older layout).
pub fn server_root(install: &Path) -> Option<PathBuf> {
    if tool(install, "postgres").is_file() {
        return Some(install.to_path_buf());
    }
    std::fs::read_dir(install).ok()?.flatten().map(|e| e.path()).find(|p| tool(p, "postgres").is_file())
}

/// A cluster folder initdb finished.
pub fn is_cluster(dir: &Path) -> bool {
    dir.join("PG_VERSION").is_file()
}

/// What the new cluster must match for pg_upgrade (and what keeps a dump's text and sorting the
/// same): read from the running old server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OldCluster {
    pub encoding: String,
    pub collate: String,
    pub ctype: String,
    /// `c` libc (EnvKit's own clusters), `i` ICU, `b` builtin (17+).
    pub provider: String,
    /// The ICU/builtin locale (`datlocale`, 15–16 `daticulocale`); empty for libc.
    pub locale: String,
    pub checksums: bool,
    /// The bootstrap superuser (oid 10): `postgres` in EnvKit's clusters.
    pub superuser: String,
}

/// One row, tab-separated: encoding, collate, ctype, data_checksums, bootstrap superuser.
pub const PROBE_SQL: &str = "SELECT pg_encoding_to_char(d.encoding), d.datcollate, d.datctype, current_setting('data_checksums'), (SELECT rolname FROM pg_roles WHERE oid = 10) FROM pg_database d WHERE d.datname = 'template1'";
/// 17+: the locale provider and its locale. 15–16 name the column `daticulocale`
/// ([`PROVIDER_SQL_15`]); below 15 neither exists (libc only).
pub const PROVIDER_SQL: &str = "SELECT datlocprovider, coalesce(datlocale, '') FROM pg_database WHERE datname = 'template1'";
pub const PROVIDER_SQL_15: &str = "SELECT datlocprovider, coalesce(daticulocale, '') FROM pg_database WHERE datname = 'template1'";

/// [`PROBE_SQL`]'s answer, then the provider query's (None: libc, the query is not known there).
pub fn parse_probe(row: &str, provider: Option<&str>) -> Result<OldCluster, String> {
    let line = row.lines().map(str::trim_end).find(|l| !l.trim().is_empty()).ok_or("PostgreSQL did not answer which encoding and locale its databases use")?;
    let f: Vec<&str> = line.split('\t').collect();
    if f.len() != 5 || f.iter().any(|s| s.trim().is_empty()) {
        return Err(format!("unexpected answer from PostgreSQL about its encoding and locale: {line}"));
    }
    let (provider, locale) = match provider.and_then(|p| p.lines().find(|l| !l.trim().is_empty())) {
        Some(l) => {
            let mut it = l.split('\t');
            (it.next().unwrap_or("c").trim().to_string(), it.next().unwrap_or("").trim().to_string())
        }
        None => ("c".to_string(), String::new()),
    };
    Ok(OldCluster {
        encoding: f[0].trim().into(),
        collate: f[1].trim().into(),
        ctype: f[2].trim().into(),
        provider,
        locale,
        checksums: f[3].trim() == "on",
        superuser: f[4].trim().into(),
    })
}

/// initdb for the new cluster, matching `old` (pg_upgrade refuses a different encoding, locale,
/// provider or checksum setting). 18+ turns data checksums on by default: an old cluster without
/// them needs `--no-data-checksums`. Trust auth for local logins, as EnvKit's own initdb.
pub fn initdb_args(new_data: &Path, old: &OldCluster, new_major: u32) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-D".into(),
        new_data.to_string_lossy().into_owned(),
        "-U".into(),
        old.superuser.clone(),
        "-E".into(),
        old.encoding.clone(),
        format!("--lc-collate={}", old.collate),
        format!("--lc-ctype={}", old.ctype),
        "-A".into(),
        "trust".into(),
    ];
    match old.provider.as_str() {
        "i" => a.extend(["--locale-provider=icu".to_string(), format!("--icu-locale={}", old.locale)]),
        "b" => a.extend(["--locale-provider=builtin".to_string(), format!("--builtin-locale={}", old.locale)]),
        _ => {}
    }
    match (old.checksums, new_major >= 18) {
        (false, true) => a.push("--no-data-checksums".into()),
        (true, false) => a.push("--data-checksums".into()),
        _ => {}
    }
    a
}

/// What pg_upgrade needs to run.
pub struct UpgradeArgs<'a> {
    pub old_root: &'a Path,
    pub new_root: &'a Path,
    pub old_data: &'a Path,
    pub new_data: &'a Path,
    pub superuser: &'a str,
    pub old_port: u16,
    pub new_port: u16,
    pub new_major: u32,
    /// unix: where both servers put their socket (a short folder EnvKit owns); None on Windows.
    pub socket_dir: Option<&'a Path>,
}

/// pg_upgrade's argv. Copy mode always (`--copy` is spelled out from 16, where it exists; it is
/// the default before): the old cluster is only read, never linked or swapped.
pub fn pg_upgrade_args(u: &UpgradeArgs, check: bool) -> Vec<String> {
    let p = |p: &Path| p.to_string_lossy().into_owned();
    let mut a = vec![
        format!("--old-bindir={}", p(&u.old_root.join("bin"))),
        format!("--new-bindir={}", p(&u.new_root.join("bin"))),
        format!("--old-datadir={}", p(u.old_data)),
        format!("--new-datadir={}", p(u.new_data)),
        format!("--username={}", u.superuser),
        format!("--old-port={}", u.old_port),
        format!("--new-port={}", u.new_port),
    ];
    if let Some(s) = u.socket_dir {
        a.push(format!("--socketdir={}", p(s)));
    }
    if u.new_major >= 16 {
        a.push("--copy".into());
    }
    if check {
        a.push("--check".into());
    }
    a
}

/// Whether a failed `pg_upgrade --check` means pg_upgrade can't carry this data at all (data
/// types or objects it refuses), so a dump and restore is the way: pg_upgrade reports those as
/// "Your installation contains …". Anything else (a server that won't start, a locale mismatch,
/// a missing library) is a real failure to show, not a reason to switch methods.
pub fn check_wants_dump(output: &str) -> bool {
    output.contains("Your installation contains")
}

/// `pg_controldata`'s answer says the cluster was shut down cleanly ("shut down", or "shut
/// down in recovery" for a standby). pg_upgrade and a copy need exactly that.
pub fn cleanly_shut_down(controldata: &str) -> Option<bool> {
    let line = controldata.lines().find(|l| l.trim_start().starts_with("Database cluster state:"))?;
    let state = line.split_once(':')?.1.trim();
    Some(state == "shut down" || state == "shut down in recovery")
}

/// The last `n` non-empty lines of `text`.
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// The `.log` files pg_upgrade left (15+: `<new data>/pg_upgrade_output.d/<stamp>/log/`, older
/// ones in its working folder), newest first.
pub fn upgrade_logs(dirs: &[&Path]) -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<(std::time::SystemTime, PathBuf)>, depth: u32) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 4 {
                walk(&p, out, depth + 1);
            } else if p.extension().is_some_and(|x| x == "log") {
                out.push((e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), p));
            }
        }
    }
    let mut out = vec![];
    for d in dirs {
        walk(d, &mut out, 0);
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.0));
    out.into_iter().map(|(_, p)| p).collect()
}

/// Lines of a dump restore's psql output that are real errors: the bootstrap role pg_dumpall
/// recreates already exists in the new cluster, which is expected.
pub fn restore_errors(output: &str, superuser: &str) -> Vec<String> {
    let exists = format!("role \"{superuser}\" already exists");
    output.lines().filter(|l| l.contains("ERROR:") && !l.contains(&exists)).map(|l| l.trim().to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn versions_and_plans() {
        assert_eq!(nums("18.4"), Some((18, 4)));
        assert_eq!(nums("19"), Some((19, 0)));
        assert_eq!(nums("9.6.24"), None, "pre-10 is not handled");
        assert_eq!(nums("18.4-1"), None);
        assert_eq!(plan("18.4", "18.7"), Ok(Kind::Minor));
        assert_eq!(plan("18.4", "19.0"), Ok(Kind::Major));
        assert_eq!(plan("17.10", "18.4"), Ok(Kind::Major));
        assert!(plan("18.7", "18.4").is_err(), "a downgrade");
        assert!(plan("18.4", "18.4").is_err());
        assert!(plan("19.0", "18.7").is_err());
        // 18.10 is newer than 18.9 (numbers, not text).
        assert_eq!(plan("18.9", "18.10"), Ok(Kind::Minor));
    }

    #[test]
    fn targets() {
        let offered = s(&["19.0", "18.7", "18.4", "17.10", "18.10"]);
        assert_eq!(minor_target("18.4", &offered).as_deref(), Some("18.10"));
        assert_eq!(minor_target("18.10", &offered), None);
        assert_eq!(major_target("18.4", &offered).as_deref(), Some("19.0"));
        assert_eq!(major_target("17.10", &offered).as_deref(), Some("19.0"), "the newest major, never an in-between");
        assert_eq!(minor_target("17.2", &offered).as_deref(), Some("17.10"));
        assert_eq!(major_target("19.0", &offered), None);
        assert_eq!(minor_target("16.4", &offered), None);
    }

    fn envkit_cluster() -> OldCluster {
        parse_probe("UTF8\tC\tC\toff\tpostgres\n", Some("c\t\n")).unwrap()
    }

    #[test]
    fn probe_parsing() {
        let c = envkit_cluster();
        assert_eq!(c, OldCluster { encoding: "UTF8".into(), collate: "C".into(), ctype: "C".into(), provider: "c".into(), locale: "".into(), checksums: false, superuser: "postgres".into() });
        let icu = parse_probe("UTF8\ten-US\ten-US\ton\tadmin", Some("i\tund")).unwrap();
        assert_eq!((icu.provider.as_str(), icu.locale.as_str(), icu.checksums, icu.superuser.as_str()), ("i", "und", true, "admin"));
        assert_eq!(parse_probe("UTF8\tC\tC\toff\tpostgres", None).unwrap().provider, "c", "below 15: libc");
        assert!(parse_probe("", None).is_err());
        assert!(parse_probe("UTF8\tC", None).is_err());
    }

    #[test]
    fn initdb_matches_the_old_cluster() {
        let d = Path::new("D:/x/19.0/data");
        let a = initdb_args(d, &envkit_cluster(), 19);
        assert_eq!(a, s(&["-D", "D:/x/19.0/data", "-U", "postgres", "-E", "UTF8", "--lc-collate=C", "--lc-ctype=C", "-A", "trust", "--no-data-checksums"]));
        let mut on = envkit_cluster();
        on.checksums = true;
        assert!(!initdb_args(d, &on, 19).iter().any(|x| x.contains("checksums")), "18+ has them on by default");
        assert!(initdb_args(d, &on, 17).contains(&"--data-checksums".to_string()));
        assert!(!initdb_args(d, &envkit_cluster(), 17).iter().any(|x| x.contains("checksums")));
        let icu = parse_probe("UTF8\ten-US\ten-US\toff\tpostgres", Some("i\tund")).unwrap();
        let a = initdb_args(d, &icu, 19);
        assert!(a.contains(&"--locale-provider=icu".to_string()) && a.contains(&"--icu-locale=und".to_string()));
    }

    #[test]
    fn pg_upgrade_argv() {
        let u = UpgradeArgs {
            old_root: Path::new("C:/s/18.7"),
            new_root: Path::new("C:/s/19.0"),
            old_data: Path::new("C:/s/18.7/data"),
            new_data: Path::new("C:/s/19.0/data"),
            superuser: "postgres",
            old_port: 50432,
            new_port: 50433,
            new_major: 19,
            socket_dir: None,
        };
        let a = pg_upgrade_args(&u, true);
        assert!(a[0].starts_with("--old-bindir=") && a[0].ends_with("bin"), "{a:?}");
        assert!(a.contains(&"--old-datadir=C:/s/18.7/data".to_string()));
        assert!(a.contains(&"--new-datadir=C:/s/19.0/data".to_string()));
        assert!(a.contains(&"--username=postgres".to_string()) && a.contains(&"--old-port=50432".to_string()) && a.contains(&"--new-port=50433".to_string()));
        assert!(a.contains(&"--copy".to_string()) && a.last().unwrap() == "--check");
        assert!(!a.iter().any(|x| x == "--link" || x == "--swap" || x == "--clone"), "never touches the old cluster");
        assert!(!pg_upgrade_args(&u, false).contains(&"--check".to_string()));
        let sock = Path::new("/tmp/pgu");
        let unix = UpgradeArgs { socket_dir: Some(sock), new_major: 15, ..u };
        let a = pg_upgrade_args(&unix, false);
        assert!(a.contains(&"--socketdir=/tmp/pgu".to_string()) && !a.contains(&"--copy".to_string()));
    }

    #[test]
    fn check_and_controldata_and_restore() {
        assert!(check_wants_dump("Checking for reg* data types in user tables  fatal\n\nYour installation contains one of the reg* data types in user tables."));
        assert!(!check_wants_dump("could not connect to source postmaster started with the command"));
        assert_eq!(cleanly_shut_down("pg_control version number:  1800\nDatabase cluster state:               shut down\n"), Some(true));
        assert_eq!(cleanly_shut_down("Database cluster state:               in production\n"), Some(false));
        assert_eq!(cleanly_shut_down("nothing"), None);
        assert_eq!(tail("a\n\nb\nc\n", 2), "b\nc");
        let out = "psql:dump.sql:14: ERROR:  role \"postgres\" already exists\npsql:dump.sql:90: ERROR:  type \"x\" does not exist\n";
        assert_eq!(restore_errors(out, "postgres"), vec!["psql:dump.sql:90: ERROR:  type \"x\" does not exist".to_string()]);
    }
}
