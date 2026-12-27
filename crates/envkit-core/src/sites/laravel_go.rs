//! Laravel for Go (beta, laravel.com/go): the pure parts. Whether a folder is a Laravel Go app
//! (go.mod requires `go.laravel.com`), the database driver in `bootstrap/app.go`, the .env values
//! for EnvKit's servers (DATABASE_URL, APP_URL) and the Go version floor. The engine runs the
//! steps (`engine_laravel_go.rs`); the Laravel CLI, the URL helpers and the step ids are shared
//! with Laravel for Rust (`laravel_rust.rs`).
//!
//! What the beta does that shapes this (checked on Windows Server 2022 with Laravel CLI 0.4.0,
//! go.laravel.com v0.1.0 and Go 1.27.1, 2026-12-03):
//! - `laravel new <name> --go` asks nothing once `--go` is given; it downloads the starter, writes
//!   .env (with APP_KEY), runs npm install and compiles the app (`app.exe` in the root), in ~30 s.
//!   Without a terminal it prints one JSON line (`{"success":true,…}`).
//! - The Go module is always named `app`; migrations, routes and commands compile into the program,
//!   so app commands run as `go run . <command>` (what `laravel <command>` runs too).
//! - The database is chosen by DATABASE_URL's scheme (`postgres://`, `mysql://`, `mariadb://`,
//!   `sqlite:`) and the driver packages listed in `bootstrap/app.go` (`Drivers: []db.Driver{…}`);
//!   the starter lists Postgres. There is no DB_CONNECTION in the starter (it only picks one of
//!   several named connections), so EnvKit doesn't add one. SQLite is pure Go (modernc.org/sqlite):
//!   no C compiler on any OS.
//! - The server listens on SERVER_HOST:SERVER_PORT (default 127.0.0.1:8000); the process
//!   environment beats .env, so EnvKit sets them on the dev process instead of editing .env.
//! - `laravel dev` = `npm run dev`: nodemon runs `go run .` (server) and `go run . queue:work`
//!   (worker) and restarts them on a .go/.env change, next to Vite.
//! - Mail has no SMTP transport (log, Resend, SES), so Mailpit can't catch it.

use std::path::Path;

use crate::sites::laravel_rust::{self as lr, DbServer};
use crate::sites::laravel_setup::Db;

/// The Go the framework asks for (go.mod `go 1.27`, docs: "Go 1.27 or later").
pub const MIN_GO: (u64, u64) = (1, 27);

/// The framework's module path.
pub const MODULE: &str = "go.laravel.com";

/// The step id of the Go toolchain in the Laravel (Go) flows (the others are Laravel for Rust's).
pub const STEP_GO: &str = "go";
/// `go mod tidy` after a driver switch.
pub const STEP_MODULES: &str = "modules";

/// go.mod requires `go.laravel.com` (a `require` line or one inside a `require ( … )` block).
pub fn requires_laravel_go(go_mod: &str) -> bool {
    let mut in_block = false;
    for raw in go_mod.lines() {
        let line = raw.split("//").next().unwrap_or_default().trim();
        if in_block {
            if line.starts_with(')') {
                in_block = false;
                continue;
            }
            if line.split_whitespace().next() == Some(MODULE) {
                return true;
            }
            continue;
        }
        let mut words = line.split_whitespace();
        if words.next() == Some("require") {
            match words.next() {
                Some("(") => in_block = true,
                Some(m) if m == MODULE => return true,
                _ => {}
            }
        }
    }
    false
}

/// A Laravel for Go app: go.mod in the root requires `go.laravel.com`.
pub fn is_project(root: &Path) -> bool {
    std::fs::read_to_string(root.join("go.mod")).is_ok_and(|t| requires_laravel_go(&t))
}

/// Prepare or a command on a site that isn't one: "Laravel (Go)" was picked by hand as its
/// framework (detection only answers it for a real app), or the project changed since. Shown on
/// the site's page and kept out of error telemetry (error_report::refusal_benign).
pub fn not_an_app(name: &str) -> String {
    format!("\"{name}\" is not a Laravel for Go app (go.mod does not require go.laravel.com). If it is something else, change it on the site's page: Configuration → Framework.")
}

/// The Laravel for Go app `start` is in: it or the nearest parent that is one.
pub fn find_app_root(start: &Path) -> Option<std::path::PathBuf> {
    start.ancestors().find(|d| is_project(d)).map(Path::to_path_buf)
}

/// The driver package of a database (`go.laravel.com/db/<pkg>`, `<pkg>.Driver`).
pub fn driver_package(db: Db) -> &'static str {
    match db {
        Db::Pgsql => "postgres",
        Db::Mysql => "mysql",
        Db::Sqlite => "sqlite",
    }
}

const DRIVERS: [(&str, Db); 3] = [("postgres", Db::Pgsql), ("mysql", Db::Mysql), ("sqlite", Db::Sqlite)];

/// The `Drivers: []db.Driver{ … }` list of bootstrap/app.go: (start, end) of the text between the
/// braces.
fn drivers_list(app_go: &str) -> Option<(usize, usize)> {
    let at = app_go.find("Drivers:")?;
    let rest = &app_go[at..];
    let open = rest.find("[]db.Driver{")? + "[]db.Driver{".len();
    // The list must start on the Drivers line (not a later literal).
    if rest[..open].contains('\n') {
        return None;
    }
    let close = rest[open..].find('}')?;
    Some((at + open, at + open + close))
}

/// The databases the app is built with: the drivers bootstrap/app.go lists.
pub fn db_drivers(app_go: &str) -> Vec<Db> {
    let Some((a, b)) = drivers_list(app_go) else { return vec![] };
    app_go[a..b]
        .split(',')
        .filter_map(|item| {
            let pkg = item.trim().strip_suffix(".Driver")?;
            DRIVERS.iter().find(|(p, _)| *p == pkg).map(|(_, d)| *d)
        })
        .collect()
}

fn import_line(pkg: &str) -> String {
    format!("\"go.laravel.com/db/{pkg}\"")
}

/// bootstrap/app.go built for `db` only (docs: "list `sqlite.Driver` in place of `postgres.Driver`"):
/// the Drivers list becomes `<db>.Driver` (drivers of the user's own packages are kept), the
/// import of the wanted driver package is added, and the imports of EnvKit-known driver packages
/// no longer used anywhere are removed (Go refuses an unused import). Everything else is kept.
/// None when there is nothing to change. `go mod tidy` must run afterwards.
pub fn switch_db_driver(app_go: &str, db: Db) -> Result<Option<String>, String> {
    let (a, b) = drivers_list(app_go).ok_or("bootstrap/app.go has no `Drivers: []db.Driver{…}` list")?;
    let want = driver_package(db);
    let items: Vec<String> = app_go[a..b].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    let known = |s: &str| s.strip_suffix(".Driver").is_some_and(|p| DRIVERS.iter().any(|(k, _)| *k == p));
    let mut list: Vec<String> = vec![format!("{want}.Driver")];
    list.extend(items.iter().filter(|s| !known(s)).cloned());
    if items == list {
        return Ok(None);
    }
    let mut out = format!("{}{}{}", &app_go[..a], list.join(", "), &app_go[b..]);

    // The wanted import, after `"go.laravel.com/db"` (else after the framework's own import).
    let wanted = import_line(want);
    if !out.contains(&wanted) {
        let anchor = ["\"go.laravel.com/db\"", "laravel \"go.laravel.com\"", "\"go.laravel.com\""].iter().find_map(|a| out.find(a).map(|i| (i, a.len())));
        let (i, len) = anchor.ok_or("bootstrap/app.go doesn't import go.laravel.com")?;
        let line_start = out[..i].rfind('\n').map_or(0, |n| n + 1);
        let indent: String = out[line_start..i].chars().take_while(|c| c.is_whitespace()).collect();
        out.insert_str(i + len, &format!("\n{indent}{wanted}"));
    }
    // Imports of the other drivers, when nothing else uses them.
    for (pkg, _) in DRIVERS.iter().filter(|(p, _)| *p != want) {
        let imp = import_line(pkg);
        let Some(i) = out.find(&imp) else { continue };
        let used_elsewhere = out.replace(&imp, "").contains(&format!("{pkg}."));
        if used_elsewhere {
            continue;
        }
        let line_start = out[..i].rfind('\n').map_or(0, |n| n + 1);
        let line_end = out[i..].find('\n').map_or(out.len(), |n| i + n + 1);
        // Only a line that is the import alone (a named import `x "…"` is the user's).
        if out[line_start..i].trim().is_empty() {
            out.replace_range(line_start..line_end, "");
        }
    }
    Ok(Some(out))
}

/// The SQLite file new apps use (docs: relative to the app root; its folder must exist).
pub const SQLITE_URL: &str = "sqlite:storage/database.sqlite";

/// DATABASE_URL for `db` on EnvKit's server (`server` unused for SQLite).
pub fn database_url(db: Db, server: &DbServer, name: &str) -> String {
    match db {
        Db::Sqlite => SQLITE_URL.to_string(),
        _ => lr::database_url(db, server, name),
    }
}

/// The .env values EnvKit sets on a Laravel Go app: APP_URL and DATABASE_URL.
pub fn env_entries(app_url: &str, db: Db, server: &DbServer, db_name: &str) -> Vec<(String, String)> {
    vec![("APP_URL".to_string(), app_url.trim_end_matches('/').to_string()), ("DATABASE_URL".to_string(), database_url(db, server, db_name))]
}

/// `go version go1.27.1 windows/amd64` (or a bare `go1.27`, `go1.28rc1`) → (1, 27, 1).
pub fn parse_go_version(line: &str) -> Option<(u64, u64, u64)> {
    let v = line.split_whitespace().find_map(|w| w.strip_prefix("go").filter(|r| r.starts_with(|c: char| c.is_ascii_digit())))?;
    let end = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
    let mut parts = v[..end].split('.').map(|p| p.parse::<u64>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}

/// The version meets [`MIN_GO`].
pub fn go_new_enough(v: (u64, u64, u64)) -> bool {
    (v.0, v.1) >= MIN_GO
}

/// Go's own defaults (what `$GOROOT/go.env` sets since Go 1.21).
pub const DEFAULT_GOPROXY: &str = "https://proxy.golang.org,direct";
pub const DEFAULT_GOSUMDB: &str = "sum.golang.org";

/// The text Go fails with when GOPROXY resolves to no proxy at all.
const NO_GOPROXY: &str = "GOPROXY list is not the empty string, but contains no entries";

/// The Go environment to set on a command, from `go env GOPROXY GOSUMDB` (one value per line).
/// When GOPROXY lists no proxy (empty, or only `,`/`|` and spaces: a Go whose `$GOROOT/go.env`
/// is missing, or an empty value in the user's settings), every module download fails with
/// [`NO_GOPROXY`]; Go's defaults are set instead. A GOPROXY with any entry (`off` and `direct`
/// included) is the user's choice and kept.
pub fn go_env_fixes(go_env: &str) -> Vec<(&'static str, &'static str)> {
    let mut lines = go_env.lines();
    let proxy = lines.next().unwrap_or("");
    let sumdb = lines.next().unwrap_or("");
    if proxy.split([',', '|']).any(|e| !e.trim().is_empty()) {
        return vec![];
    }
    let mut v = vec![("GOPROXY", DEFAULT_GOPROXY)];
    if sumdb.trim().is_empty() {
        v.push(("GOSUMDB", DEFAULT_GOSUMDB));
    }
    v
}

/// A Go failure caused by a GOPROXY with no entries gets what to check: EnvKit sets Go's default
/// on its own commands, so this is left for a value it could not read.
pub fn explain_go_error(err: &str) -> String {
    if err.contains(NO_GOPROXY) {
        format!("{err}
Go has no module proxy set: run `go env GOPROXY` and set it to {DEFAULT_GOPROXY} (`go env -w GOPROXY={DEFAULT_GOPROXY}`), or reinstall Go if its go.env file is missing.")
    } else {
        err.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO_MOD: &str = "module app\n\ngo 1.27\n\nignore ./node_modules\n\nrequire go.laravel.com v0.1.0\n\nrequire (\n\tgithub.com/google/uuid v1.6.0 // indirect\n)\n";

    /// bootstrap/app.go as `laravel new --go` writes it (trimmed).
    const APP_GO: &str = "package bootstrap\n\nimport (\n\tlaravel \"go.laravel.com\"\n\t\"go.laravel.com/auth\"\n\t\"go.laravel.com/config\"\n\t\"go.laravel.com/db\"\n\t\"go.laravel.com/db/postgres\"\n\t\"go.laravel.com/inertia\"\n\n\t\"app/models\"\n)\n\nfunc Options() laravel.Options {\n\treturn laravel.Options{\n\t\tViews: resources.Views,\n\n\t\tDrivers:    []db.Driver{postgres.Driver},\n\t\tMigrations: migrations.All,\n\t}\n}\n";

    #[test]
    fn detects_the_module() {
        assert!(requires_laravel_go(GO_MOD));
        assert!(requires_laravel_go("module app\n\nrequire (\n\tgo.laravel.com v0.2.0\n\tgithub.com/x/y v1\n)\n"));
        assert!(!requires_laravel_go("module app\n\nrequire github.com/gin-gonic/gin v1.10.0\n"));
        assert!(!requires_laravel_go("module go.laravel.com\n"), "the framework's own module is not an app");
        assert!(!requires_laravel_go("module app\n// require go.laravel.com v0.1.0\n"));
        assert!(!requires_laravel_go("module app\n\nrequire go.laravel.com/extra v0.1.0\n"));

        let t = tempfile::tempdir().unwrap();
        assert!(!is_project(t.path()));
        // Its package.json + vite.config.ts made it read as a Vite app before.
        std::fs::write(t.path().join("package.json"), "{}").unwrap();
        std::fs::write(t.path().join("vite.config.ts"), "").unwrap();
        assert_eq!(crate::sites::framework::detect(t.path()), "vite");
        std::fs::write(t.path().join("go.mod"), GO_MOD).unwrap();
        assert!(is_project(t.path()));
        assert_eq!(crate::sites::framework::detect(t.path()), "laravel-go");
        assert_eq!(crate::services::node_runtime::dev_command("laravel-go", 3001), "laravel dev");
        let site = crate::settings::config::Site { root: t.path().to_path_buf(), serve_mode: Some("prod".into()), ..Default::default() };
        assert_eq!(crate::sites::prod_serve::mode(&site, None), "dev");
        let deep = t.path().join("handlers").join("x");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(find_app_root(&deep).as_deref(), Some(t.path()));
    }

    #[test]
    fn switches_the_driver_and_its_import() {
        assert_eq!(db_drivers(APP_GO), [Db::Pgsql]);
        let out = switch_db_driver(APP_GO, Db::Sqlite).unwrap().unwrap();
        assert!(out.contains("Drivers:    []db.Driver{sqlite.Driver},"), "{out}");
        assert!(out.contains("\t\"go.laravel.com/db\"\n\t\"go.laravel.com/db/sqlite\"\n\t\"go.laravel.com/inertia\""), "{out}");
        assert!(!out.contains("db/postgres"), "the unused import goes: {out}");
        assert_eq!(db_drivers(&out), [Db::Sqlite]);
        assert_eq!(switch_db_driver(&out, Db::Sqlite).unwrap(), None, "nothing to change twice");
        assert_eq!(switch_db_driver(APP_GO, Db::Pgsql).unwrap(), None, "the starter is already Postgres");

        let my = switch_db_driver(&out, Db::Mysql).unwrap().unwrap();
        assert!(my.contains("[]db.Driver{mysql.Driver}") && my.contains("\"go.laravel.com/db/mysql\"") && !my.contains("db/sqlite"), "{my}");

        // Two drivers become the one asked for; a driver of the user's own package stays.
        let both = APP_GO.replace("{postgres.Driver}", "{postgres.Driver, sqlite.Driver, clickhouse.Driver}").replace("\t\"go.laravel.com/db/postgres\"\n", "\t\"go.laravel.com/db/postgres\"\n\t\"go.laravel.com/db/sqlite\"\n");
        assert_eq!(db_drivers(&both), [Db::Pgsql, Db::Sqlite]);
        let out = switch_db_driver(&both, Db::Mysql).unwrap().unwrap();
        assert!(out.contains("{mysql.Driver, clickhouse.Driver}") && !out.contains("db/postgres") && !out.contains("db/sqlite\""), "{out}");

        // An import still used elsewhere stays.
        let used = APP_GO.replace("Migrations: migrations.All,", "Migrations: migrations.All,\n\t\tExtra: postgres.Options{},");
        assert!(switch_db_driver(&used, Db::Sqlite).unwrap().unwrap().contains("\"go.laravel.com/db/postgres\""));
        assert!(switch_db_driver("package bootstrap\n", Db::Mysql).is_err());
    }

    #[test]
    fn env_for_each_database() {
        let pg = DbServer { host: "127.0.0.1", port: 5433, user: "postgres", password: "", mariadb: false };
        assert_eq!(
            env_entries("https://shop.test/", Db::Pgsql, &pg, "shop"),
            vec![("APP_URL".to_string(), "https://shop.test".to_string()), ("DATABASE_URL".to_string(), "postgres://postgres@127.0.0.1:5433/shop".to_string())]
        );
        let maria = DbServer { host: "127.0.0.1", port: 3306, user: "root", password: "p@ss", mariadb: true };
        assert_eq!(database_url(Db::Mysql, &maria, "shop"), "mariadb://root:p%40ss@127.0.0.1:3306/shop");
        assert_eq!(database_url(Db::Sqlite, &pg, "x"), SQLITE_URL);
        assert_eq!(lr::parse_database_url(SQLITE_URL), Some(("sqlite".into(), String::new(), None, "storage/database.sqlite".into())));

        let starter_env = "APP_URL=http://localhost:8000\n\nDATABASE_URL=postgres://postgres@127.0.0.1/laravel\nDB_READ_HOSTS=\n";
        let (out, changed) = crate::sites::laravel_setup::patch_env(starter_env, &env_entries("https://shop.test", Db::Sqlite, &pg, "shop"));
        assert_eq!(out, "APP_URL=https://shop.test\n\nDATABASE_URL=sqlite:storage/database.sqlite\nDB_READ_HOSTS=\n");
        assert_eq!(changed, ["APP_URL", "DATABASE_URL"]);
    }

    /// A real message: `laravel new --go` with a Go whose GOPROXY had no entries.
    const NO_PROXY_ERROR: &str = "Error occurred in handler for 'envkit:sites:createLaravelGo': Error: laravel new failed: laravel new exited with code 1: The Laravel CLI couldn't be updated to version 0.5.3. You may need to update manually. Continuing with the current version...
Go couldn't get `go.laravel.com@v0.3`
go: github.com/cenkalti/backoff/v5@v5.0.3: GOPROXY list is not the empty string, but contains no entries";

    #[test]
    fn a_goproxy_with_no_entries_gets_go_defaults() {
        let both = vec![("GOPROXY", DEFAULT_GOPROXY), ("GOSUMDB", DEFAULT_GOSUMDB)];
        // go.env missing: both empty.
        assert_eq!(go_env_fixes("

"), both);
        assert_eq!(go_env_fixes(""), both);
        assert_eq!(go_env_fixes(",

"), both);
        assert_eq!(go_env_fixes(" , | 
sum.golang.org
"), vec![("GOPROXY", DEFAULT_GOPROXY)]);
        // The user's own choice is kept.
        assert!(go_env_fixes("https://proxy.golang.org,direct
sum.golang.org
").is_empty());
        assert!(go_env_fixes("off

").is_empty());
        assert!(go_env_fixes("direct
off
").is_empty());
        assert!(go_env_fixes("https://goproxy.cn|direct

").is_empty());
    }

    #[test]
    fn explains_the_empty_goproxy_failure() {
        let e = explain_go_error(NO_PROXY_ERROR);
        assert!(e.starts_with(NO_PROXY_ERROR));
        assert!(e.contains("go env -w GOPROXY=https://proxy.golang.org,direct"));
        assert_eq!(explain_go_error("go: build failed"), "go: build failed");
    }

    #[test]
    fn go_versions() {
        assert_eq!(parse_go_version("go version go1.27.1 windows/amd64"), Some((1, 27, 1)));
        assert_eq!(parse_go_version("go version go1.27 linux/amd64"), Some((1, 27, 0)));
        assert_eq!(parse_go_version("go version go1.28rc1 darwin/arm64"), Some((1, 28, 0)));
        assert_eq!(parse_go_version("go1.26.11"), Some((1, 26, 11)));
        assert_eq!(parse_go_version("garbage"), None);
        assert!(go_new_enough((1, 27, 0)) && go_new_enough((1, 30, 2)) && go_new_enough((2, 0, 0)));
        assert!(!go_new_enough((1, 26, 11)));
    }
}
