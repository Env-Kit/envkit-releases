//! Desktop database clients for Databases → "Open in" (a port of engine/db-clients.ts):
//! HeidiSQL (Windows; EnvKit can install its portable bundle from the mirror) and TablePlus
//! (Windows and macOS; commercial, so detect and launch only) and TablePro (macOS, open source;
//! detect and launch only), started pre-connected to
//! EnvKit's local servers. `ENVKIT_DB_CLIENT_OPENER` names a program that gets
//! `<client id> <program> <args…>` instead of any real launch (tests).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::Fetch;
use crate::base::paths::DataDir;

pub const HEIDISQL_VERSION: &str = "12.20.0.7320";
/// sha256 of the mirrored `heidisql-12.20.0.7320-win-x64.zip`.
pub const HEIDISQL_SHA256: &str = "18f8b15c107e8fc11ab48035c8d0169cfaf1a4832546452ecd370bba2fe9ca6f";

fn heidisql_zip_url() -> String {
    format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/heidisql-{HEIDISQL_VERSION}-win-x64.zip")
}

/// (id, name, engines, opens straight into one database).
const CLIENTS: &[(&str, &str, &[&str], bool)] = &[
    // HeidiSQL's ad-hoc argv has no database, so it only opens the server.
    ("heidisql", "HeidiSQL", &["mysql", "postgres"], false),
    // TablePlus takes a connection URI, which carries the database.
    ("tableplus", "TablePlus", &["mysql", "postgres", "mongodb"], true),
    // TablePro (open-source, macOS only) registers mysql:// postgresql:// mongodb:// URLs, so it
    // takes the same connection URI as TablePlus.
    ("tablepro", "TablePro", &["mysql", "postgres", "mongodb"], true),
];

pub fn heidisql_dir(data: &DataDir) -> PathBuf {
    data.root().join("tools").join("heidisql")
}

/// A connection for one engine's local server.
#[derive(Debug, Clone, PartialEq)]
pub struct Conn {
    pub engine: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Launcher {
    Bin(PathBuf),
    MacApp(PathBuf),
}

fn first_existing(paths: impl IntoIterator<Item = Option<PathBuf>>) -> Option<PathBuf> {
    paths.into_iter().flatten().find(|p| p.is_file())
}

fn env_dir(k: &str) -> Option<PathBuf> {
    std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// `reg.exe query …` output, "" when it can't run (a blocked probe never fails the list).
fn reg_query(args: &[&str]) -> String {
    let mut cmd = crate::base::process::std_command("reg.exe");
    cmd.arg("query").args(args);
    cmd.output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// A custom install path from the registry: App Paths (HKCU/HKLM) for the exe, then the
/// Uninstall entries' DisplayIcon / InstallLocation for the app name. Windows only.
fn find_via_registry(exe: &str, app: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let clean = |s: &str| s.trim().trim_matches('"').to_string();
    for root in ["HKCU", "HKLM"] {
        let out = reg_query(&[&format!(r"{root}\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}"), "/ve"]);
        if let Some(v) = out.lines().find_map(|l| l.split_once("REG_SZ").map(|(_, v)| clean(v))) {
            let p = PathBuf::from(&v);
            if !v.is_empty() && p.is_file() {
                return Some(p);
            }
        }
    }
    let roots = [
        r"HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ];
    let icon_index = regex::Regex::new(r",\s*\d+\s*$").ok()?;
    for root in roots {
        let out = reg_query(&[root, "/s", "/f", app]);
        for l in out.lines() {
            let Some((key, v)) = l.split_once("REG_SZ") else { continue };
            let v = clean(v);
            let p = match key.trim() {
                "DisplayIcon" => PathBuf::from(clean(&icon_index.replace(&v, ""))),
                "InstallLocation" if !v.is_empty() => Path::new(&v).join(exe),
                _ => continue,
            };
            let named = p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(exe));
            if named && p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// `where.exe` / `which`: the first hit (Windows: an .exe one first).
fn on_path(cmd: &str) -> Option<PathBuf> {
    let bin = if cfg!(windows) { "where.exe" } else { "/usr/bin/which" };
    let out = crate::base::process::std_command(bin).arg(cmd).output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.iter().find(|l| l.to_ascii_lowercase().ends_with(".exe")).or(lines.first()).map(PathBuf::from)
}

/// `<app_name>.app` in /Applications, ~/Applications or Setapp's folder, else wherever
/// Spotlight knows its bundle id (#162: a Setapp install was reported "not found").
fn mac_app(app_name: &str, bundle_id: &str) -> Option<PathBuf> {
    let home = env_dir("HOME");
    let dirs = [Some(PathBuf::from("/Applications")), home.map(|h| h.join("Applications")), Some(PathBuf::from("/Applications/Setapp"))];
    if let Some(p) = dirs.into_iter().flatten().map(|d| d.join(format!("{app_name}.app"))).find(|p| p.is_dir()) {
        return Some(p);
    }
    let out = crate::base::process::std_command("/usr/bin/mdfind").arg(format!("kMDItemCFBundleIdentifier == '{bundle_id}'")).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().map(str::trim).find(|l| l.ends_with(".app") && Path::new(l).is_dir()).map(PathBuf::from)
}

/// The macOS-only clients: (id, app bundle name, bundle id).
fn mac_client(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        "tableplus" => Some(("TablePlus", "com.tinyapp.TablePlus")),
        "tablepro" => Some(("TablePro", "com.TablePro")),
        _ => None,
    }
}

fn known_paths(data: &DataDir, id: &str) -> Vec<Option<PathBuf>> {
    let (local, pf, pf86) = (env_dir("LOCALAPPDATA"), env_dir("ProgramFiles"), env_dir("ProgramFiles(x86)"));
    if id == "heidisql" {
        return vec![
            Some(heidisql_dir(data).join("heidisql.exe")),
            pf.map(|p| p.join("HeidiSQL").join("heidisql.exe")),
            pf86.map(|p| p.join("HeidiSQL").join("heidisql.exe")),
            local.map(|p| p.join("Programs").join("HeidiSQL").join("heidisql.exe")),
        ];
    }
    vec![
        local.as_ref().map(|p| p.join("Programs").join("TablePlus").join("TablePlus.exe")),
        local.map(|p| p.join("TablePlus").join("TablePlus.exe")),
        pf.map(|p| p.join("TablePlus").join("TablePlus.exe")),
    ]
}

fn resolve(data: &DataDir, id: &str) -> Option<Launcher> {
    if id == "tablepro" {
        // macOS only: there is no Windows build to look for.
        if !cfg!(target_os = "macos") {
            return None;
        }
    }
    if cfg!(target_os = "macos") {
        if let Some((app, bundle)) = mac_client(id) {
            return mac_app(app, bundle).map(Launcher::MacApp);
        }
    }
    if !cfg!(windows) {
        return None;
    }
    let (exe, app, cmd) = if id == "heidisql" { ("heidisql.exe", "HeidiSQL", "heidisql") } else { ("TablePlus.exe", "TablePlus", "tableplus") };
    let bin = first_existing(known_paths(data, id)).or_else(|| find_via_registry(exe, app)).or_else(|| on_path(cmd))?;
    // A bare EnvKit-installed heidisql.exe (an earlier build shipped no client DLLs, so the
    // Library list was empty) counts as not installed, so Install fetches the full bundle.
    if id == "heidisql" && bin.starts_with(heidisql_dir(data)) && !bin.with_file_name("libmariadb.dll").is_file() {
        return None;
    }
    Some(Launcher::Bin(bin))
}

/// detectDbClients: every client, whether it is installed and whether EnvKit can install it
/// (HeidiSQL on Windows; TablePlus's "install" opens its download page, on every platform).
pub fn list(data: &DataDir) -> Value {
    Value::Array(
        CLIENTS
            .iter()
            .map(|(id, name, engines, opens)| {
                json!({ "id": id, "name": name, "engines": engines, "opensDatabase": opens, "available": resolve(data, id).is_some(), "installable": client_installable(id) })
            })
            .collect(),
    )
}

/// HeidiSQL installs on Windows only; TablePlus's "install" opens its download page on every
/// platform; TablePro is shown only once installed (no install action: it comes from its own site).
fn client_installable(id: &str) -> bool {
    match id {
        "tableplus" => true,
        "tablepro" => false,
        _ => cfg!(windows),
    }
}

fn client_name(id: &str) -> &'static str {
    CLIENTS.iter().find(|c| c.0 == id).map(|c| c.1).unwrap_or("The client")
}

/// JavaScript's encodeURIComponent: everything but A–Z a–z 0–9 - _ . ! ~ * ' ( ) is %XX.
fn encode_uri_component(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// connUri: what TablePlus opens. Mongo has no login here; a password only when there is one.
pub fn conn_uri(c: &Conn) -> String {
    let scheme = match c.engine.as_str() {
        "mysql" => "mysql",
        "postgres" => "postgresql",
        _ => "mongodb",
    };
    let enc = encode_uri_component;
    let user = if c.engine != "mongodb" && !c.user.is_empty() {
        if c.password.is_empty() { format!("{}@", enc(&c.user)) } else { format!("{}:{}@", enc(&c.user), enc(&c.password)) }
    } else {
        String::new()
    };
    let db = c.database.as_deref().map(|d| format!("/{}", enc(d))).unwrap_or_default();
    format!("{scheme}://{user}{}:{}{db}", c.host, c.port)
}

/// HeidiSQL's ad-hoc argv: -n 0 = MySQL TCP, 8 = PostgreSQL. `--library` is required (without
/// it the connect fails with "No library selected"). `-p` only with a password: an empty
/// `-p=` makes it send one and MySQL refuses root.
pub fn heidisql_args(c: &Conn) -> Vec<String> {
    let pg = c.engine == "postgres";
    let mut a = vec![format!("-h={}", c.host), format!("-u={}", c.user), format!("-P={}", c.port), format!("-n={}", if pg { 8 } else { 0 }), format!("--library={}", if pg { "libpq-17.dll" } else { "libmariadb.dll" })];
    if !c.password.is_empty() {
        a.push(format!("-p={}", c.password));
    }
    a
}

/// launchDbClient: false when the client isn't installed.
pub fn launch(data: &DataDir, id: &str, conn: &Conn) -> Result<bool, String> {
    let Some(launcher) = resolve(data, id) else { return Ok(false) };
    let (program, args): (PathBuf, Vec<String>) = match (&launcher, id) {
        (Launcher::Bin(bin), "heidisql") => (bin.clone(), heidisql_args(conn)),
        (Launcher::Bin(bin), _) => (bin.clone(), vec![conn_uri(conn)]),
        (Launcher::MacApp(app), _) => (PathBuf::from("open"), vec!["-a".into(), app.to_string_lossy().into_owned(), conn_uri(conn)]),
    };
    let started = if let Some(custom) = env_dir("ENVKIT_DB_CLIENT_OPENER") {
        let mut a: Vec<std::ffi::OsString> = vec![id.into(), program.clone().into()];
        a.extend(args.iter().map(Into::into));
        crate::os::editor::spawn_detached(&custom, &a)
    } else {
        // HeidiSQL runs in its own folder so it finds its client DLLs (and libpq's deps).
        let mut cmd = crate::base::process::std_command(&program);
        cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if id == "heidisql" {
            if let Some(dir) = program.parent() {
                cmd.current_dir(dir);
            }
        }
        cmd.spawn().map(|mut ch| std::thread::spawn(move || ch.wait())).is_ok()
    };
    if started {
        Ok(true)
    } else {
        Err(format!("Couldn't open {} — it may be busy or blocked; try again in a moment.", client_name(id)))
    }
}

/// installHeidiSql: the portable bundle (exe + client DLLs) from the mirror into
/// `<data>/tools/heidisql`. Mirror-only (no upstream zip); only the zip with the pinned sha256
/// is unpacked. Test seam: ENVKIT_HEIDISQL_URL, checked against ENVKIT_HEIDISQL_SHA256.
pub fn install_heidisql(data: &DataDir, fetch: &dyn Fetch) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("HeidiSQL is Windows-only.".into());
    }
    let art = crate::services::installer::pinned_or_seam("HeidiSQL", HEIDISQL_VERSION, HEIDISQL_SHA256, &[heidisql_zip_url()], "ENVKIT_HEIDISQL_URL", "ENVKIT_HEIDISQL_SHA256")?;
    let cache = data.root().join("cache");
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let archive = cache.join(format!("heidisql-{HEIDISQL_VERSION}.zip"));
    crate::services::installer::download_verified(&art, fetch, &archive)?;
    let dir = heidisql_dir(data);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let unpacked = std::fs::File::open(&archive)
        .map_err(|e| format!("{}: {e}", archive.display()))
        .and_then(|f| zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("zip: {e}")))
        .and_then(|mut zip| zip.extract(&dir).map_err(|e| format!("zip: {e}")));
    let _ = std::fs::remove_file(&archive);
    unpacked?;
    if !dir.join("heidisql.exe").is_file() {
        return Err("HeidiSQL install failed — heidisql.exe missing after extract.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(engine: &str, password: &str, db: Option<&str>) -> Conn {
        Conn { engine: engine.into(), host: "127.0.0.1".into(), port: 3306, user: if engine == "mongodb" { String::new() } else { "root".into() }, password: password.into(), database: db.map(Into::into) }
    }

    #[test]
    fn tablepro_is_a_mac_only_uri_client() {
        let c = CLIENTS.iter().find(|c| c.0 == "tablepro").expect("listed");
        assert_eq!((c.1, c.3), ("TablePro", true));
        assert_eq!(mac_client("tablepro"), Some(("TablePro", "com.TablePro")));
        assert_eq!(mac_client("tableplus"), Some(("TablePlus", "com.tinyapp.TablePlus")));
        assert_eq!(mac_client("heidisql"), None);
        assert!(!client_installable("tablepro"));
        // Same connection URI as TablePlus; macOS hands it over with `open -a <app> <uri>`.
        assert_eq!(conn_uri(&conn("mysql", "pw", Some("shop"))), "mysql://root:pw@127.0.0.1:3306/shop");
        assert_eq!(client_name("tablepro"), "TablePro");
        #[cfg(not(target_os = "macos"))]
        assert!(resolve_nonmac_none());
    }

    #[cfg(not(target_os = "macos"))]
    fn resolve_nonmac_none() -> bool {
        let dir = std::env::temp_dir().join("envkit-tablepro-none");
        resolve(&DataDir::new(dir), "tablepro").is_none()
    }

    #[test]
    fn uris_and_heidisql_argv_as_electron_builds_them() {
        assert_eq!(conn_uri(&conn("mysql", "", None)), "mysql://root@127.0.0.1:3306");
        assert_eq!(conn_uri(&conn("mysql", "p@ss w", Some("my db"))), "mysql://root:p%40ss%20w@127.0.0.1:3306/my%20db");
        assert_eq!(conn_uri(&Conn { port: 5432, user: "postgres".into(), ..conn("postgres", "", Some("shop")) }), "postgresql://postgres@127.0.0.1:5432/shop");
        assert_eq!(conn_uri(&Conn { port: 27017, ..conn("mongodb", "", None) }), "mongodb://127.0.0.1:27017");
        assert_eq!(heidisql_args(&conn("mysql", "", None)), ["-h=127.0.0.1", "-u=root", "-P=3306", "-n=0", "--library=libmariadb.dll"]);
        let pg = heidisql_args(&Conn { port: 5432, user: "postgres".into(), ..conn("postgres", "x", None) });
        assert_eq!(pg, ["-h=127.0.0.1", "-u=postgres", "-P=5432", "-n=8", "--library=libpq-17.dll", "-p=x"]);
    }
}
