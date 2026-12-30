//! Laravel for Rust (beta, laravel.com/rust): the pure parts. Whether a folder is a Laravel Rust
//! app (Cargo.toml depends on `laravel-rust`), the database feature switch in Cargo.toml, the .env
//! values for EnvKit's servers (DB_CONNECTION + DATABASE_URL, APP_URL), the Laravel CLI release
//! archives EnvKit installs, the Rust version floor, and the output of `cargo build`. The engine
//! runs the steps (`engine_laravel_rust.rs`).
//!
//! CLI 0.3.1 fixed the Windows bug below and 0.4.0 added Laravel for Go; EnvKit pins
//! 0.4.0 and replaces an older copy of its own. The wrapper stays for a user's own older CLI.
//!
//! What the beta does that shapes this (checked on Windows Server 2022 with CLI 0.3.0 and
//! laravel-rust 0.1.3, 2026-12-01):
//! - `laravel new <name> --rust` takes no other option (no database, no port) and asks nothing
//!   once `--rust` is given; it downloads the starter, writes .env (with APP_KEY), runs npm
//!   install and the first `cargo build`.
//! - On Windows the CLI then fails with "the application has no binary" although the build
//!   succeeded, and every app command run through it (`laravel migrate`, `laravel route:list`)
//!   fails the same way. `laravel dev` works (it runs `npm run dev`). EnvKit runs app commands
//!   through `cargo run --quiet -- <command>`, which the docs give as the equivalent.
//! - The server listens on SERVER_HOST:SERVER_PORT (default 127.0.0.1:8000); the process
//!   environment beats .env, so EnvKit sets them on the dev process instead of editing .env.
//! - There is no SMTP mail transport (Resend, SES, log only), so Mailpit can't catch its mail.
//! - EnvKit's own Windows Rust (the windows-gnu toolchain, rust-mingw) can't build the app on its
//!   own: getrandom/windows-sys need `dlltool` and mimalloc a C compiler. With EnvKit's
//!   MinGW-w64 build tools on PATH (build_tools.rs) it builds, migrates and serves; no Visual
//!   Studio. A user's rustup MSVC toolchain with Visual Studio's C++ build tools works too.

use std::path::{Path, PathBuf};

use crate::sites::laravel_setup::Db;

/// The Rust the framework asks for (Cargo.toml `rust-version`, docs: "Rust 1.99 or later").
pub const MIN_RUST: (u64, u64) = (1, 99);

/// The step ids of the Laravel (Rust) flows (`[step:<id>] text`).
pub mod step {
    pub const TOOLS: &str = "tools";
    pub const RUST: &str = "rust";
    pub const NODE: &str = "node";
    pub const GIT: &str = "git";
    pub const CLI: &str = "cli";
    pub const DATABASE: &str = "database";
    pub const CREATE: &str = "create";
    pub const FEATURES: &str = "features";
    pub const ENV: &str = "env";
    pub const NPM: &str = "npm";
    pub const BUILD: &str = "build";
    pub const MIGRATE: &str = "migrate";
    pub const SITE: &str = "site";
}

/// A dependency table entry names the `laravel-rust` crate (directly or through `package =`).
fn names_laravel_rust(key: &str, item: &toml_edit::Item) -> bool {
    key == "laravel-rust" || item.get("package").and_then(|p| p.as_str()) == Some("laravel-rust")
}

/// Cargo.toml depends on `laravel-rust` (in `[dependencies]` or a target's).
pub fn depends_on_laravel_rust(cargo_toml: &str) -> bool {
    let Ok(doc) = cargo_toml.parse::<toml_edit::DocumentMut>() else { return false };
    let in_table = |t: Option<&toml_edit::Item>| t.and_then(|t| t.as_table_like()).is_some_and(|t| t.iter().any(|(k, v)| names_laravel_rust(k, v)));
    if in_table(doc.get("dependencies")) {
        return true;
    }
    doc.get("target").and_then(|t| t.as_table_like()).is_some_and(|targets| targets.iter().any(|(_, t)| in_table(t.get("dependencies"))))
}

/// A Laravel for Rust app: Cargo.toml in the root depends on `laravel-rust`.
pub fn is_project(root: &Path) -> bool {
    std::fs::read_to_string(root.join("Cargo.toml")).is_ok_and(|t| depends_on_laravel_rust(&t))
}

/// Prepare or a command on a site that isn't one: "Laravel (Rust)" was picked by hand as its
/// framework (detection only answers it for a real app), or the project changed since. Shown on
/// the site's page and kept out of error telemetry (error_report::refusal_benign).
pub fn not_an_app(name: &str) -> String {
    format!("\"{name}\" is not a Laravel for Rust app (Cargo.toml does not depend on laravel-rust). If it is something else, change it on the site's page: Configuration → Framework.")
}

/// The `laravel-rust` feature that compiles a database's driver.
pub fn db_feature(db: Db) -> &'static str {
    match db {
        Db::Pgsql => "database-postgres",
        Db::Mysql => "database-mysql",
        Db::Sqlite => "database-sqlite",
    }
}

const DB_FEATURES: [&str; 3] = ["database-postgres", "database-mysql", "database-sqlite"];

/// The database features `laravel-rust` is built with.
pub fn db_features(cargo_toml: &str) -> Vec<String> {
    let Ok(doc) = cargo_toml.parse::<toml_edit::DocumentMut>() else { return vec![] };
    let Some(deps) = doc.get("dependencies").and_then(|d| d.as_table_like()) else { return vec![] };
    deps.iter()
        .filter(|(k, v)| names_laravel_rust(k, v))
        .filter_map(|(_, v)| v.get("features").and_then(|f| f.as_array()).cloned())
        .flat_map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>())
        .filter(|f| DB_FEATURES.contains(&f.as_str()))
        .collect()
}

/// Cargo.toml with the `laravel-rust` dependency built for `db` only: the other database
/// features replaced by its (docs: "replace the `database-postgres` feature … with
/// `database-sqlite` or `database-mysql`"); every other feature and the file's layout kept.
/// None when there is nothing to change.
pub fn switch_db_feature(cargo_toml: &str, db: Db) -> Result<Option<String>, String> {
    let mut doc = cargo_toml.parse::<toml_edit::DocumentMut>().map_err(|e| format!("Cargo.toml: {e}"))?;
    let want = db_feature(db);
    let deps = doc.get_mut("dependencies").and_then(|d| d.as_table_like_mut()).ok_or("Cargo.toml has no [dependencies]")?;
    let key = deps.iter().find(|(k, v)| names_laravel_rust(k, v)).map(|(k, _)| k.to_string()).ok_or("Cargo.toml does not depend on laravel-rust")?;
    let item = deps.get_mut(&key).ok_or("Cargo.toml does not depend on laravel-rust")?;
    // `laravel-rust = "0.1"` becomes an inline table so it can carry features.
    if let Some(v) = item.as_value().and_then(|v| v.as_str()).map(str::to_string) {
        let mut t = toml_edit::InlineTable::new();
        t.insert("version", v.into());
        *item = toml_edit::value(t);
    }
    let table = item.as_table_like_mut().ok_or("the laravel-rust dependency is not a table")?;
    if table.get("features").is_none() {
        table.insert("features", toml_edit::value(toml_edit::Array::new()));
    }
    let features = table.get_mut("features").and_then(|f| f.as_array_mut()).ok_or("laravel-rust's features is not a list")?;
    let before: Vec<String> = features.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    let mut after: Vec<String> = vec![];
    let mut placed = false;
    for f in &before {
        if DB_FEATURES.contains(&f.as_str()) {
            if !placed {
                after.push(want.to_string());
                placed = true;
            }
        } else {
            after.push(f.clone());
        }
    }
    if !placed {
        after.insert(0, want.to_string());
    }
    if after == before {
        return Ok(None);
    }
    features.clear();
    for f in &after {
        features.push(f.as_str());
    }
    Ok(Some(doc.to_string()))
}

/// Percent-encodes a URL user/password/database part (RFC 3986 unreserved kept).
fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// EnvKit's database server for the URL.
pub struct DbServer<'a> {
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    pub password: &'a str,
    /// The MySQL-protocol server is MariaDB (`mariadb://`, the docs ask for it so the query
    /// builder writes MariaDB SQL) rather than Oracle MySQL (`mysql://`).
    pub mariadb: bool,
}

/// DB_CONNECTION (the connection's name; the driver comes from the URL's scheme).
pub fn connection_name(db: Db, mariadb: bool) -> &'static str {
    match db {
        Db::Pgsql => "postgres",
        Db::Mysql if mariadb => "mariadb",
        Db::Mysql => "mysql",
        Db::Sqlite => "sqlite",
    }
}

/// The SQLite file new apps use (docs: relative to the app root, created on first connect).
pub const SQLITE_URL: &str = "sqlite://storage/app/database.sqlite?mode=rwc";

/// DATABASE_URL for `db` on EnvKit's server (`server` unused for SQLite).
pub fn database_url(db: Db, server: &DbServer, name: &str) -> String {
    let auth = |user: &str, pw: &str| if pw.is_empty() { enc(user) } else { format!("{}:{}", enc(user), enc(pw)) };
    match db {
        Db::Sqlite => SQLITE_URL.to_string(),
        Db::Pgsql => format!("postgres://{}@{}:{}/{}", auth(server.user, server.password), server.host, server.port, enc(name)),
        Db::Mysql => format!("{}://{}@{}:{}/{}", if server.mariadb { "mariadb" } else { "mysql" }, auth(server.user, server.password), server.host, server.port, enc(name)),
    }
}

/// The .env values EnvKit sets on a Laravel Rust app. Mail is left alone: the framework has no
/// SMTP transport for Mailpit to catch.
pub fn env_entries(app_url: &str, db: Db, server: &DbServer, db_name: &str) -> Vec<(String, String)> {
    vec![
        ("APP_URL".to_string(), app_url.trim_end_matches('/').to_string()),
        ("DB_CONNECTION".to_string(), connection_name(db, server.mariadb).to_string()),
        ("DATABASE_URL".to_string(), database_url(db, server, db_name)),
    ]
}

/// The database an .env's DATABASE_URL points at: (scheme, host, port, database). SQLite gives
/// the file path as the database.
pub fn parse_database_url(url: &str) -> Option<(String, String, Option<u16>, String)> {
    let (scheme, rest) = url.split_once("://").or_else(|| url.split_once(':'))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme == "sqlite" {
        let path = rest.split('?').next().unwrap_or_default().to_string();
        return Some((scheme, String::new(), None, path));
    }
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, db) = rest.split_once('/').unwrap_or((rest, ""));
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || hostport.starts_with('[') => (h.to_string(), p.parse().ok()),
        _ => (hostport.to_string(), None),
    };
    Some((scheme, host, port, db.to_string()))
}

/// Which `Db` a URL scheme is.
pub fn scheme_db(scheme: &str) -> Option<Db> {
    match scheme {
        "postgres" | "postgresql" => Some(Db::Pgsql),
        "mysql" | "mariadb" => Some(Db::Mysql),
        "sqlite" => Some(Db::Sqlite),
        _ => None,
    }
}

/// `rustc 1.100.0` → (1, 100, 0).
pub fn parse_rustc_version(line: &str) -> Option<(u64, u64, u64)> {
    let v = line.split_whitespace().nth(1)?;
    let v = v.split(['-', '+']).next()?;
    let mut parts = v.split('.').map(|p| p.parse::<u64>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}

/// The version meets [`MIN_RUST`].
pub fn rust_new_enough(v: (u64, u64, u64)) -> bool {
    (v.0, v.1) >= MIN_RUST
}

/// `rustc -vV`'s `host:` line.
pub fn rustc_host(verbose: &str) -> Option<String> {
    verbose.lines().find_map(|l| l.strip_prefix("host:")).map(|h| h.trim().to_string())
}

/// The C tools present on this Windows machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolsAvailable {
    /// EnvKit's MinGW-w64 (build_tools.rs): gcc, dlltool, ar.
    pub mingw: bool,
    /// Visual Studio's C++ build tools.
    pub msvc: bool,
}

pub fn is_gnu_host(host: &str) -> bool {
    host.ends_with("-windows-gnu") || host.ends_with("-windows-gnullvm")
}

/// A Windows MSVC host (asks for Visual Studio's tools only then).
pub fn needs_msvc(host: &str, windows: bool) -> bool {
    windows && host.ends_with("-msvc")
}

/// A toolchain host that can build the app here: anything on macOS/Linux (their C compiler is
/// checked separately); on Windows a windows-gnu one with EnvKit's MinGW-w64 (rust-mingw alone
/// lacks dlltool and a C compiler), an MSVC one with Visual Studio's C++ build tools.
pub fn host_usable(host: &str, windows: bool, tools: ToolsAvailable) -> bool {
    if !windows {
        return true;
    }
    if is_gnu_host(host) {
        tools.mingw
    } else {
        host.ends_with("-msvc") && tools.msvc
    }
}

/// Whether the build tools step still has something to do. Rust alone links nothing: on
/// macOS/Linux it runs the system's `cc`, which a found toolchain says nothing about
/// ([`host_usable`] has already checked them on Windows).
pub fn build_tools_needed(toolchain_found: bool, system_ready: bool) -> bool {
    !toolchain_found || !system_ready
}

/// The Laravel CLI release EnvKit installs (cargo-dist archives of laravel/cli-releases).
pub const CLI_VERSION: &str = "0.4.0";

/// The oldest CLI EnvKit keeps using: 0.4.0 is the first with `laravel new --go`, and 0.3.1 fixed
/// the Windows "the application has no binary" bug. An older copy of EnvKit's own is replaced.
pub const CLI_MIN: (u64, u64, u64) = (0, 4, 0);

/// The CLI whose `--version` printed `line` is older than [`CLI_MIN`] (unreadable = too old).
pub fn cli_outdated(line: &str) -> bool {
    parse_cli_version(line).is_none_or(|v| v < CLI_MIN)
}

/// (archive name, sha256 = the GitHub release digest) for an OS/arch, None when there is no build.
pub fn cli_archive(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    Some(match (os, arch) {
        ("windows", "x86_64") => ("laravel-cli-x86_64-pc-windows-msvc.zip", "0603fe34b2fdf99a9e676bc2e81567b8416436a5391c33a211309886863943e0"),
        ("windows", "aarch64") => ("laravel-cli-aarch64-pc-windows-msvc.zip", "20b33e8e0fb121b2b57737479ae9c2f39091c6a9f8ce60549f50182a3a2a0799"),
        ("macos", "aarch64") => ("laravel-cli-aarch64-apple-darwin.tar.xz", "f1c37b5f82c26407c19cd7048848c9b67591577b471b416c4338442d4f3e3eb2"),
        ("macos", "x86_64") => ("laravel-cli-x86_64-apple-darwin.tar.xz", "a4abdbd63575fd3581431afae4c5bb2d35205f314606b6775f69f407f24a54d1"),
        ("linux", "x86_64") => ("laravel-cli-x86_64-unknown-linux-gnu.tar.xz", "1f5b658c8b9b73755fe495a35da54fb8e2e5b69d3ad50d3eed693f5aae3e92af"),
        ("linux", "aarch64") => ("laravel-cli-aarch64-unknown-linux-gnu.tar.xz", "7b4dc928c389a87baa158fe0adc1e780bc5981ac9894d8b6380183761a31c20c"),
        _ => return None,
    })
}

const MIRROR: &str = "https://github.com/Env-Kit/envkit-releases/releases/download/services";

/// The CLI archive as an installer artifact: EnvKit's mirror first (`laravel-cli-<version>-…`),
/// laravel/cli-releases as the fallback.
pub fn cli_artifact(os: &str, arch: &str) -> Option<crate::services::installer::Artifact> {
    let (name, sha) = cli_archive(os, arch)?;
    let format = if name.ends_with(".zip") { crate::services::installer::Format::Zip } else { crate::services::installer::Format::TarXz };
    Some(crate::services::installer::Artifact {
        id: "laravel-cli".into(),
        version: CLI_VERSION.into(),
        os: os.into(),
        arch: arch.into(),
        format,
        sha256: sha.into(),
        mirror: format!("{MIRROR}/{}", name.replacen("laravel-cli-", &format!("laravel-cli-{CLI_VERSION}-"), 1)),
        urls: vec![format!("https://github.com/laravel/cli-releases/releases/download/v{CLI_VERSION}/{name}")],
    })
}


/// The `laravel` binary in an extracted CLI archive (at the top, or one folder down).
pub fn find_cli_binary(dir: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { "laravel.exe" } else { "laravel" };
    let top = dir.join(name);
    if top.is_file() {
        return Some(top);
    }
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path().join(name)).find(|p| p.is_file())
}

/// `laravel new` failed only at the end on Windows: CLI 0.3.0 builds the app and then can't find
/// the binary it built. The project is complete; EnvKit carries on and builds it itself.
pub fn is_windows_no_binary(output: &str) -> bool {
    output.contains("the application has no binary")
}

/// The target dir app console commands fall back to while the running app locks
/// `target/debug/<app>.exe` (Windows). Inside `target/`, so the app's .gitignore covers it.
pub const CONSOLE_TARGET_DIR: &str = "target/envkit-console";

/// cargo failed because Windows wouldn't let it replace the app's binary: the running app (the
/// site's dev process) holds it.
pub fn is_locked_binary(output: &str) -> bool {
    output.contains("failed to remove file") && output.contains("os error 5")
}

/// What to do about [`mailer_missing`].
pub const MAILER_HINT: &str = "The app's .env picks a mailer the app doesn't have, so none of its commands start. Set MAIL_MAILER in .env (in .env.example when there is no .env yet) to one it has (`log` writes mail to the app's log), then try again.";

/// The app refused to start because MAIL_MAILER names a mailer it doesn't define: `smtp`, from a
/// PHP Laravel .env or Mailpit's settings, which the framework has no transport for.
pub fn mailer_missing(output: &str) -> bool {
    output.contains("the application's mailers are invalid: default mailer `") && output.contains("` isn't defined")
}

/// An app command's error, with the next step when it is the user's MAIL_MAILER.
pub fn console_error(e: String) -> String {
    if mailer_missing(&e) { format!("{e}\n\n{MAILER_HINT}") } else { e }
}

// --- The terminal `laravel` wrapper (Windows) ------------------------------------------------
//
// Laravel CLI 0.3.0 on Windows runs every app command (`laravel migrate`, `laravel route:list`,
// …) by building the app and picking the binary out of cargo's JSON by `manifest_path`, which it
// compares with its own canonicalized `Cargo.toml` path. On Windows `fs::canonicalize` returns the
// verbatim form (`\\?\D:\…\Cargo.toml`) and cargo reports `D:\…\Cargo.toml`, so nothing matches
// and the CLI stops with "the application has no binary". (Checked 2026-12-02 by rewriting cargo's
// output through a shim: a `\\?\` manifest_path makes `laravel route:list` work; the file name,
// a binary without `.exe`, `app.exe`, path case and slashes change nothing.) macOS and Linux
// canonicalize to the plain path, so the bug doesn't happen there and no wrapper is written.
//
// Until upstream fixes it, EnvKit's `laravel.cmd` (and its Git Bash twin) on the managed PATH runs
// `envkit laravel-shim <args>`: the CLI's own commands (`new`, `dev`, `--version`, …) go to the
// real CLI; an app command inside a Laravel for Rust app runs as `cargo run --quiet -- <args>` in
// the app root, with the terminal attached (prompts such as migrate's "create the database?"
// still work, output streams live). Removable: once the installed CLI is newer than
// CLI_WINDOWS_BINARY_BUG_THROUGH every call goes to the real CLI; then drop this block.
// Upstream issue: https://github.com/laravel/cli-releases/issues/1

/// The last Laravel CLI version with the Windows "the application has no binary" bug.
pub const CLI_WINDOWS_BINARY_BUG_THROUGH: (u64, u64, u64) = (0, 3, 0);

/// `Laravel CLI 0.3.0` → (0, 3, 0).
pub fn parse_cli_version(line: &str) -> Option<(u64, u64, u64)> {
    let v = line.trim().strip_prefix("Laravel CLI")?.split_whitespace().next()?;
    let mut parts = v.split(['.', '-', '+']).map(|p| p.parse::<u64>().ok());
    Some((parts.next()??, parts.next()??, parts.next().flatten().unwrap_or(0)))
}

/// The CLI whose `--version` printed `line` still has the bug. An unreadable version is not
/// worked around (the real CLI answers, as without EnvKit).
pub fn cli_has_windows_binary_bug(line: &str) -> bool {
    parse_cli_version(line).is_some_and(|v| v <= CLI_WINDOWS_BINARY_BUG_THROUGH)
}

/// Commands the CLI answers itself (never through the app's binary).
pub fn cli_own_command(first: &str) -> bool {
    first.is_empty() || first.starts_with('-') || matches!(first, "new" | "dev" | "self-update" | "update" | "upgrade" | "completions" | "completion")
}

/// The Laravel for Rust app `start` is in: it or the nearest parent whose Cargo.toml depends on
/// laravel-rust.
pub fn find_app_root(start: &Path) -> Option<PathBuf> {
    start.ancestors().find(|d| is_project(d)).map(Path::to_path_buf)
}

/// Where the wrapper sends a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShimRoute {
    /// The real Laravel CLI, with the same arguments.
    Cli,
    /// `cargo run --quiet -- <args>` in `root`.
    Cargo { root: PathBuf, args: Vec<String> },
}

/// The wrapper's decision. `version` (the real CLI's `--version` line) is asked only when the call
/// would otherwise go to cargo. `laravel -- <cmd>` (the CLI's escape for a reserved name) and
/// `laravel help <cmd>` are app commands; bare `laravel help` / `laravel list` outside an app are
/// the CLI's.
pub fn shim_route(args: &[String], cwd: &Path, windows: bool, version: impl FnOnce() -> Option<String>) -> ShimRoute {
    if !windows {
        return ShimRoute::Cli;
    }
    let first = args.first().map(String::as_str).unwrap_or("");
    let app_args: Vec<String> = match first {
        "--" => args[1..].to_vec(),
        "help" if args.len() == 1 => return ShimRoute::Cli,
        f if cli_own_command(f) => return ShimRoute::Cli,
        _ => args.to_vec(),
    };
    if app_args.is_empty() {
        return ShimRoute::Cli;
    }
    let Some(root) = find_app_root(cwd) else { return ShimRoute::Cli };
    if !version().is_some_and(|v| cli_has_windows_binary_bug(&v)) {
        return ShimRoute::Cli;
    }
    ShimRoute::Cargo { root, args: app_args }
}

/// Variables the wrapper files hand to `envkit laravel-shim`.
pub const SHIM_REAL_VAR: &str = "ENVKIT_LARAVEL_CLI";
/// The toolchain's folders for cargo (its bin, then its build tools), PATH-joined.
pub const SHIM_TOOLCHAIN_VAR: &str = "ENVKIT_LARAVEL_CARGO_PATH";

/// `laravel.cmd`: cmd and PowerShell. CRLF; `%*` passes the arguments through unchanged.
/// `toolchain` is the PATH list of [`SHIM_TOOLCHAIN_VAR`] ("" = cargo from PATH).
pub fn render_shim_cmd(envkit_cli: &Path, real: &Path, toolchain: &str) -> String {
    use crate::base::process::batch_text;
    let tc = batch_text(toolchain);
    format!(
        "@echo off\r\nrem Generated by EnvKit: Laravel CLI 0.3.0 can't run app commands on Windows (\"the application has no binary\").\r\nrem App commands run through cargo; new, dev and --version reach the real CLI.\r\nsetlocal\r\nset \"{SHIM_REAL_VAR}={}\"\r\nset \"{SHIM_TOOLCHAIN_VAR}={tc}\"\r\n\"{}\" laravel-shim %*\r\nexit /b %ERRORLEVEL%\r\n",
        batch_text(&real.to_string_lossy()),
        batch_text(&envkit_cli.to_string_lossy())
    )
}

/// The extensionless twin for Git Bash / MSYS2 (bash ignores PATHEXT): LF, mixed paths.
pub fn render_shim_sh(envkit_cli: &Path, real: &Path, toolchain: &str) -> String {
    let q = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''"));
    let tc = q(Path::new(toolchain));
    format!("#!/bin/sh\n# Generated by EnvKit (see laravel.cmd beside it).\nexport {SHIM_REAL_VAR}={} {SHIM_TOOLCHAIN_VAR}={tc}\nexec {} laravel-shim \"$@\"\n", q(real), q(envkit_cli))
}

/// The binary `cargo build --message-format json` made for the package's bin target.
pub fn built_executable(json_lines: &str) -> Option<String> {
    json_lines.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter(|v| v["reason"] == "compiler-artifact").filter_map(|v| v["executable"].as_str().map(str::to_string)).next_back()
}

/// A `cargo build` line worth showing as progress (`Compiling x v1`, `Finished`, errors), its
/// text trimmed.
pub fn cargo_progress_line(line: &str) -> Option<&str> {
    let t = line.trim();
    (!t.is_empty()).then_some(t)
}

/// `Compiling <crate> v…` lines seen: the crates built so far (a rough progress count).
pub fn is_compiling(line: &str) -> bool {
    line.trim_start().starts_with("Compiling ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARTER: &str = r#"[package]
name = "probe"
version = "0.1.0"
edition = "2024"
rust-version = "1.99"

[lib]
name = "app"

[dependencies]
laravel-rust = { version = "0.1", features = ["database-postgres", "redis", "sqs"] }
mimalloc = "0.1"

[profile.dev]
debug = "line-tables-only"
"#;

    #[test]
    fn detects_the_crate() {
        assert!(depends_on_laravel_rust(STARTER));
        assert!(depends_on_laravel_rust("[dependencies]\nlaravel = { package = \"laravel-rust\", version = \"0.1\" }\n"));
        assert!(depends_on_laravel_rust("[target.'cfg(unix)'.dependencies]\nlaravel-rust = \"0.1\"\n"));
        assert!(!depends_on_laravel_rust("[dependencies]\naxum = \"0.8\"\n"));
        assert!(!depends_on_laravel_rust("[dev-dependencies]\nlaravel-rust = \"0.1\"\n"), "a dev-dependency is not the app");
        assert!(!depends_on_laravel_rust("not toml ["));

        let t = tempfile::tempdir().unwrap();
        assert!(!is_project(t.path()));
        // Its package.json + vite.config.ts made it read as a Vite app before.
        std::fs::write(t.path().join("package.json"), "{}").unwrap();
        std::fs::write(t.path().join("vite.config.ts"), "").unwrap();
        assert_eq!(crate::sites::framework::detect(t.path()), "vite");
        std::fs::write(t.path().join("Cargo.toml"), STARTER).unwrap();
        assert!(is_project(t.path()));
        assert_eq!(crate::sites::framework::detect(t.path()), "laravel-rust");
        assert_eq!(crate::services::node_runtime::dev_command("laravel-rust", 3001), "laravel dev");
        // Served through its dev process, never in a Node production mode.
        let site = crate::settings::config::Site { root: t.path().to_path_buf(), serve_mode: Some("prod".into()), ..Default::default() };
        assert_eq!(crate::sites::prod_serve::mode(&site, None), "dev");
    }

    #[test]
    fn switches_the_database_feature_and_keeps_the_rest() {
        let out = switch_db_feature(STARTER, Db::Sqlite).unwrap().unwrap();
        assert!(out.contains(r#"laravel-rust = { version = "0.1", features = ["database-sqlite", "redis", "sqs"] }"#), "{out}");
        assert!(out.contains("[profile.dev]\ndebug = \"line-tables-only\""), "the rest of the file is kept");
        assert_eq!(db_features(&out), ["database-sqlite"]);
        assert_eq!(switch_db_feature(&out, Db::Sqlite).unwrap(), None, "nothing to change twice");
        assert_eq!(switch_db_feature(STARTER, Db::Pgsql).unwrap(), None, "the starter is already Postgres");

        // Two database features become the one asked for.
        let both = STARTER.replace(r#"["database-postgres", "redis", "sqs"]"#, r#"["redis", "database-postgres", "database-sqlite"]"#);
        let out = switch_db_feature(&both, Db::Mysql).unwrap().unwrap();
        assert_eq!(db_features(&out), ["database-mysql"]);
        assert!(out.contains(r#"features = ["redis", "database-mysql"]"#), "{out}");

        // A bare version string and no features at all.
        let bare = switch_db_feature("[dependencies]\nlaravel-rust = \"0.1\"\n", Db::Mysql).unwrap().unwrap();
        assert_eq!(db_features(&bare), ["database-mysql"]);
        assert!(bare.contains("version = \"0.1\""), "{bare}");
        assert!(switch_db_feature("[dependencies]\naxum = \"0.8\"\n", Db::Mysql).is_err());
    }

    #[test]
    fn env_for_each_database() {
        let pg = DbServer { host: "127.0.0.1", port: 5433, user: "postgres", password: "", mariadb: false };
        assert_eq!(
            env_entries("https://shop.test/", Db::Pgsql, &pg, "shop"),
            vec![
                ("APP_URL".to_string(), "https://shop.test".to_string()),
                ("DB_CONNECTION".to_string(), "postgres".to_string()),
                ("DATABASE_URL".to_string(), "postgres://postgres@127.0.0.1:5433/shop".to_string()),
            ]
        );
        let maria = DbServer { host: "127.0.0.1", port: 3306, user: "root", password: "p@ss word", mariadb: true };
        assert_eq!(database_url(Db::Mysql, &maria, "shop"), "mariadb://root:p%40ss%20word@127.0.0.1:3306/shop");
        assert_eq!(connection_name(Db::Mysql, true), "mariadb");
        let oracle = DbServer { mariadb: false, password: "", ..maria };
        assert_eq!(database_url(Db::Mysql, &oracle, "shop"), "mysql://root@127.0.0.1:3306/shop");
        assert_eq!(connection_name(Db::Mysql, false), "mysql");
        assert_eq!(database_url(Db::Sqlite, &pg, "ignored"), SQLITE_URL);

        // The .env patch is the one-click Laravel one: the starter's lines are replaced in place.
        let starter_env = "APP_URL=http://localhost:8000\n\nDB_CONNECTION=postgres\nDATABASE_URL=postgres://postgres@127.0.0.1/laravel\n\nMAIL_MAILER=log\n";
        let (out, changed) = crate::sites::laravel_setup::patch_env(starter_env, &env_entries("https://shop.test", Db::Sqlite, &pg, "shop"));
        assert_eq!(out, "APP_URL=https://shop.test\n\nDB_CONNECTION=sqlite\nDATABASE_URL=\"sqlite://storage/app/database.sqlite?mode=rwc\"\n\nMAIL_MAILER=log\n");
        assert_eq!(changed, ["APP_URL", "DB_CONNECTION", "DATABASE_URL"]);
    }

    #[test]
    fn reads_database_urls() {
        assert_eq!(parse_database_url("postgres://postgres@127.0.0.1/laravel"), Some(("postgres".into(), "127.0.0.1".into(), None, "laravel".into())));
        assert_eq!(parse_database_url("mariadb://root:x@localhost:3307/shop?ssl=0"), Some(("mariadb".into(), "localhost".into(), Some(3307), "shop".into())));
        assert_eq!(parse_database_url(SQLITE_URL), Some(("sqlite".into(), String::new(), None, "storage/app/database.sqlite".into())));
        assert_eq!(parse_database_url("nonsense"), None);
        assert_eq!(scheme_db("postgresql"), Some(Db::Pgsql));
        assert_eq!(scheme_db("mariadb"), Some(Db::Mysql));
        assert_eq!(scheme_db("redis"), None);
    }

    #[test]
    fn rust_versions_and_hosts() {
        assert_eq!(parse_rustc_version("rustc 1.100.0 (0ef1bc386 2026-11-09)"), Some((1, 100, 0)));
        assert_eq!(parse_rustc_version("rustc 1.99.1"), Some((1, 99, 1)));
        assert_eq!(parse_rustc_version("rustc 1.101.0-nightly (abc 2026-11-30)"), Some((1, 101, 0)));
        assert_eq!(parse_rustc_version("garbage"), None);
        assert!(rust_new_enough((1, 99, 0)) && rust_new_enough((1, 100, 0)) && rust_new_enough((2, 0, 0)));
        assert!(!rust_new_enough((1, 98, 9)));
        assert_eq!(rustc_host("rustc 1.99.1\nbinary: rustc\nhost: x86_64-pc-windows-gnu\nrelease: 1.99.1\n").as_deref(), Some("x86_64-pc-windows-gnu"));
        let none = ToolsAvailable::default();
        let mingw = ToolsAvailable { mingw: true, msvc: false };
        let vs = ToolsAvailable { mingw: false, msvc: true };
        assert!(!host_usable("x86_64-pc-windows-gnu", true, none), "EnvKit's gnu Rust alone lacks dlltool and gcc");
        assert!(host_usable("x86_64-pc-windows-gnu", true, mingw), "the default: EnvKit's Rust + its MinGW-w64");
        assert!(!host_usable("x86_64-pc-windows-gnu", true, vs));
        assert!(host_usable("x86_64-pc-windows-msvc", true, vs), "a user's rustup with Visual Studio");
        assert!(!host_usable("x86_64-pc-windows-msvc", true, mingw));
        assert!(host_usable("aarch64-apple-darwin", false, none));
        // A Linux with Rust and no C compiler stopped inside `laravel new`: "linker `cc` not found".
        assert!(host_usable("x86_64-unknown-linux-gnu", false, none));
        assert!(build_tools_needed(true, false), "Rust is there, its linker isn't");
        assert!(build_tools_needed(false, true));
        assert!(!build_tools_needed(true, true));
        assert!(is_gnu_host("x86_64-pc-windows-gnu") && !is_gnu_host("x86_64-pc-windows-msvc"));
        assert!(needs_msvc("x86_64-pc-windows-msvc", true) && !needs_msvc("x86_64-pc-windows-gnu", true) && !needs_msvc("x86_64-pc-windows-msvc", false));
    }

    #[test]
    fn cli_archives_mirror_first() {
        let a = cli_artifact("windows", "x86_64").unwrap();
        assert_eq!(a.mirror, "https://github.com/Env-Kit/envkit-releases/releases/download/services/laravel-cli-0.4.0-x86_64-pc-windows-msvc.zip");
        assert_eq!(a.urls, ["https://github.com/laravel/cli-releases/releases/download/v0.4.0/laravel-cli-x86_64-pc-windows-msvc.zip"]);
        assert_eq!(a.format, crate::services::installer::Format::Zip);
        assert_eq!(cli_artifact("macos", "aarch64").unwrap().format, crate::services::installer::Format::TarXz);
        assert!(cli_artifact("freebsd", "x86_64").is_none());
        for (os, arch) in [("windows", "x86_64"), ("windows", "aarch64"), ("macos", "aarch64"), ("macos", "x86_64"), ("linux", "x86_64"), ("linux", "aarch64")] {
            assert_eq!(cli_archive(os, arch).unwrap().1.len(), 64);
        }
    }

    #[test]
    fn finds_the_cli_in_both_archive_layouts() {
        let t = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) { "laravel.exe" } else { "laravel" };
        assert_eq!(find_cli_binary(t.path()), None);
        let nested = t.path().join("laravel-cli-x86_64-unknown-linux-gnu");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join(name), b"x").unwrap();
        assert_eq!(find_cli_binary(t.path()), Some(nested.join(name)));
        std::fs::write(t.path().join(name), b"x").unwrap();
        assert_eq!(find_cli_binary(t.path()), Some(t.path().join(name)));
    }

    #[test]
    fn wrapper_version_gate() {
        assert_eq!(parse_cli_version("Laravel CLI 0.3.0"), Some((0, 3, 0)));
        assert_eq!(parse_cli_version("Laravel CLI 0.10.2\n"), Some((0, 10, 2)));
        assert_eq!(parse_cli_version("Laravel Installer 5.12.0"), None, "Composer's installer is not this CLI");
        assert!(cli_has_windows_binary_bug("Laravel CLI 0.3.0"));
        assert!(cli_has_windows_binary_bug("Laravel CLI 0.2.9"));
        assert!(!cli_has_windows_binary_bug("Laravel CLI 0.3.1"), "a newer CLI gets every call");
        assert!(!cli_has_windows_binary_bug("Laravel CLI 1.0.0"));
        assert!(!cli_has_windows_binary_bug("garbage"));
        // EnvKit replaces its own CLI older than 0.4.0 (no --go, and 0.3.0's Windows bug).
        assert!(cli_outdated("Laravel CLI 0.3.0") && cli_outdated("Laravel CLI 0.3.1") && cli_outdated("garbage"));
        assert!(!cli_outdated("Laravel CLI 0.4.0") && !cli_outdated("Laravel CLI 0.10.0"));
    }

    #[test]
    fn wrapper_routes_app_commands_to_cargo_only_inside_an_app() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("shop");
        let deep = app.join("src").join("http");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(app.join("Cargo.toml"), STARTER).unwrap();
        let outside = t.path().join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let old = || Some("Laravel CLI 0.3.0".to_string());
        let cargo = |args: &[&str]| ShimRoute::Cargo { root: app.clone(), args: s(args) };

        assert_eq!(find_app_root(&deep), Some(app.clone()), "from a subfolder");
        assert_eq!(find_app_root(&outside), None);

        // App commands, from the root or a subfolder.
        assert_eq!(shim_route(&s(&["migrate"]), &app, true, old), cargo(&["migrate"]));
        assert_eq!(shim_route(&s(&["route:list", "--json"]), &deep, true, old), cargo(&["route:list", "--json"]));
        assert_eq!(shim_route(&s(&["list"]), &app, true, old), cargo(&["list"]));
        assert_eq!(shim_route(&s(&["help", "route:list"]), &app, true, old), cargo(&["help", "route:list"]));
        assert_eq!(shim_route(&s(&["--", "dev"]), &app, true, old), cargo(&["dev"]), "`--` escapes a reserved name");

        // The CLI's own commands, anywhere.
        for own in [&["new", "x", "--rust"][..], &["dev"], &["--version"], &["-V"], &["--help"], &["help"], &[], &["self-update"], &["--"]] {
            assert_eq!(shim_route(&s(own), &app, true, old), ShimRoute::Cli, "{own:?}");
        }
        // Outside an app, on macOS/Linux, or with a fixed CLI: the real CLI.
        assert_eq!(shim_route(&s(&["migrate"]), &outside, true, old), ShimRoute::Cli);
        assert_eq!(shim_route(&s(&["migrate"]), &app, false, old), ShimRoute::Cli);
        assert_eq!(shim_route(&s(&["migrate"]), &app, true, || Some("Laravel CLI 0.3.1".into())), ShimRoute::Cli);
        assert_eq!(shim_route(&s(&["migrate"]), &app, true, || None), ShimRoute::Cli);
        // The version is asked only for a call that would go to cargo.
        let asked = std::cell::Cell::new(false);
        assert_eq!(shim_route(&s(&["dev"]), &app, true, || { asked.set(true); old() }), ShimRoute::Cli);
        assert!(!asked.get());
    }

    #[test]
    fn wrapper_files() {
        let cli = Path::new(r"C:\Program Files\EnvKit\envkit-cli.exe");
        let real = Path::new(r"C:\data\tools\laravel-cli\laravel.exe");
        let tc = r"C:\data\services\rust\1.99.1\bin;C:\data\tools\mingw\mingw64\bin";
        let cmd = render_shim_cmd(cli, real, tc);
        assert!(cmd.starts_with("@echo off\r\n") && cmd.ends_with("exit /b %ERRORLEVEL%\r\n"));
        assert!(cmd.contains("set \"ENVKIT_LARAVEL_CLI=C:\\data\\tools\\laravel-cli\\laravel.exe\"\r\n"));
        assert!(cmd.contains("set \"ENVKIT_LARAVEL_CARGO_PATH=C:\\data\\services\\rust\\1.99.1\\bin;C:\\data\\tools\\mingw\\mingw64\\bin\"\r\n"));
        assert!(cmd.contains("\"C:\\Program Files\\EnvKit\\envkit-cli.exe\" laravel-shim %*\r\n"));
        assert!(!cmd.replace("\r\n", "").contains('\n'), "CRLF only");
        let sh = render_shim_sh(cli, real, "");
        assert!(sh.starts_with("#!/bin/sh\n") && !sh.contains('\r'));
        assert!(sh.contains("export ENVKIT_LARAVEL_CLI='C:/data/tools/laravel-cli/laravel.exe' ENVKIT_LARAVEL_CARGO_PATH=''\n"));
        assert!(render_shim_sh(cli, real, tc).contains("ENVKIT_LARAVEL_CARGO_PATH='C:/data/services/rust/1.99.1/bin;C:/data/tools/mingw/mingw64/bin'"));
        assert!(sh.ends_with("exec 'C:/Program Files/EnvKit/envkit-cli.exe' laravel-shim \"$@\"\n"));
    }

    #[test]
    fn reads_cargo_output() {
        let json = concat!(
            r#"{"reason":"compiler-artifact","target":{"kind":["lib"]},"executable":null}"#, "\n",
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"]},"executable":"D:\\a\\target\\release\\shop.exe"}"#, "\n",
            r#"{"reason":"build-finished","success":true}"#, "\n",
        );
        assert_eq!(built_executable(json).as_deref(), Some("D:\\a\\target\\release\\shop.exe"));
        assert_eq!(built_executable("{\"reason\":\"build-finished\"}"), None);
        assert!(is_windows_no_binary("{\"success\":false,\"error\":\"the application has no binary\"}"));
        assert!(is_compiling("   Compiling laravel-rust v0.1.3"));
        assert!(!is_compiling("    Finished `dev` profile"));
    }

    #[test]
    fn a_mailer_the_app_does_not_have_says_what_to_change() {
        let reported = "cargo exited with code 1: the application's mailers are invalid: default mailer `smtp` isn't defined";
        assert_eq!(console_error(reported.into()), format!("{reported}\n\n{MAILER_HINT}"));
        let other = "cargo exited with code 1: the application's mailers are invalid: mailer `ses` has no region";
        assert_eq!(console_error(other.into()), other);
    }

    #[test]
    fn a_binary_the_running_app_holds_is_recognised() {
        // Verbatim from envkit-releases#239 (Site → Route list while the site runs).
        let reported = "cargo exited with code 101: error: failed to remove file `D:\\Project Rust\\laravel-rust\\target\\debug\\laravel-rust.exe`\nCaused by:\nAccess is denied. (os error 5)";
        assert!(is_locked_binary(reported));
        assert!(!is_locked_binary("cargo exited with code 101: error[E0425]: cannot find value `x` in this scope"));
        assert!(!is_locked_binary("Access is denied. (os error 5)"));
        assert!(CONSOLE_TARGET_DIR.starts_with("target/"));
    }
}
