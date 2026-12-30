//! Laravel for Rust (beta) on the engine: a new app made, configured, built, migrated and served
//! in one go (`create_laravel_rust_app`), an existing one prepared (`laravel_rust_prepare_plan` /
//! `laravel_rust_prepare`), and the site page's commands (migrate, route:list, release build).
//! The pure parts are in `laravel_rust.rs`. Progress lines start with `[step:<id>]` as in the
//! one-click Laravel flow, and a failure rolls back what the flow made (folder, site, database;
//! for a prepare its .env and database).
//!
//! The app is served like a Node dev server: `laravel dev` (server + queue worker + Vite) as the
//! site's supervised dev process on a free port (SERVER_PORT, set on the process), proxied at
//! https://<name>.test.

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

use super::Engine;
use crate::sites::laravel_rust::{self as lr, step};
use crate::sites::laravel_setup::{self as ls, Db};

/// A Rust toolchain that can build a Laravel Rust app: the folder with cargo and rustc.
#[derive(Debug, Clone)]
pub struct Toolchain {
    pub bin_dir: PathBuf,
    pub version: String,
    /// "envkit" (EnvKit's Rust runtime) or "system" (the user's rustup).
    pub source: &'static str,
    /// Folders the build needs on PATH besides the toolchain's: EnvKit's MinGW-w64 for a
    /// windows-gnu toolchain.
    pub extra: Vec<PathBuf>,
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// `rustc -vV` in `bin`: (version, host).
fn probe_rustc(bin: &Path) -> Option<((u64, u64, u64), String)> {
    let rustc = bin.join(exe("rustc"));
    if !rustc.is_file() || !bin.join(exe("cargo")).is_file() {
        return None;
    }
    let mut cmd = crate::base::process::std_command(&rustc);
    cmd.arg("-vV");
    let out = crate::base::process::output_within(cmd, std::time::Duration::from_secs(30)).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    Some((lr::parse_rustc_version(text.lines().next()?)?, lr::rustc_host(&text)?))
}

/// The user's own rustup/cargo folders: ~/.cargo/bin, then PATH's.
fn system_rust_bins() -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".cargo")));
    let mut v: Vec<PathBuf> = cargo_home.map(|c| c.join("bin")).into_iter().collect();
    v.extend(crate::base::user_path::dirs().into_iter().filter(|d| d.join(exe("cargo")).is_file()));
    v
}

/// The first toolchain that builds the app here (Rust ≥ 1.99 with its C tools): EnvKit's Rust
/// runtime, then the user's own. On Windows a windows-gnu toolchain needs EnvKit's MinGW-w64
/// (build_tools.rs) and an MSVC one Visual Studio's C++ build tools.
pub(crate) fn find_toolchain(data: &crate::base::paths::DataDir, envkit_rustc: Option<PathBuf>) -> Option<Toolchain> {
    let mingw = crate::services::build_tools::mingw_bin(data);
    let msvc = std::cell::OnceCell::new();
    let fmt = |v: (u64, u64, u64)| format!("{}.{}.{}", v.0, v.1, v.2);
    let envkit = envkit_rustc.and_then(|r| r.parent().map(Path::to_path_buf));
    let candidates = envkit.into_iter().map(|b| (b, "envkit")).chain(system_rust_bins().into_iter().map(|b| (b, "system")));
    for (bin, source) in candidates {
        let Some((v, host)) = probe_rustc(&bin) else { continue };
        if !lr::rust_new_enough(v) {
            continue;
        }
        let tools = lr::ToolsAvailable { mingw: mingw.is_some(), msvc: lr::needs_msvc(&host, cfg!(windows)) && *msvc.get_or_init(msvc_build_tools) };
        if lr::host_usable(&host, cfg!(windows), tools) {
            let extra = if lr::is_gnu_host(&host) { mingw.clone().into_iter().collect() } else { vec![] };
            return Some(Toolchain { bin_dir: bin, version: fmt(v), source, extra });
        }
    }
    None
}

/// EnvKit's copy of the Laravel CLI, else the one the official installer put in ~/.laravel/bin.
pub(crate) fn find_cli(data: &crate::base::paths::DataDir) -> Option<PathBuf> {
    let own = data.root().join("tools").join("laravel-cli").join(exe("laravel"));
    if own.is_file() {
        return Some(own);
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)?;
    Some(home.join(".laravel").join("bin").join(exe("laravel"))).filter(|p| p.is_file())
}

/// The first line of `<cli> --version` ("Laravel CLI 0.4.0").
/// A Laravel CLI on this machine that is new enough (the plans show an older one as "will be
/// installed": the run replaces it).
pub(crate) fn current_cli(data: &crate::base::paths::DataDir) -> bool {
    find_cli(data).is_some_and(|c| !cli_version_line(&c).as_deref().is_none_or(lr::cli_outdated))
}

pub(crate) fn cli_version_line(cli: &Path) -> Option<String> {
    let mut cmd = crate::base::process::std_command(cli);
    cmd.arg("--version").env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1");
    let out = crate::base::process::output_within(cmd, std::time::Duration::from_secs(30)).ok()?;
    String::from_utf8_lossy(&out.stdout).lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string)
}

/// The folder of EnvKit's `laravel` wrapper (Windows; laravel_rust.rs, "terminal wrapper").
pub fn shim_dir(data: &crate::base::paths::DataDir) -> PathBuf {
    data.root().join("tools").join("laravel-cli").join("shim")
}

/// Writes `laravel.cmd` + its Git Bash twin around the Laravel CLI EnvKit uses, so a terminal's
/// `laravel migrate` works while the CLI has the Windows bug. Windows only; None when there is no
/// CLI or no EnvKit CLI to run the wrapper (a dev build without envkit.exe beside it).
pub fn write_shim(data: &crate::base::paths::DataDir, envkit_rustc: Option<PathBuf>) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let real = find_cli(data)?;
    let envkit_cli = crate::app::migration::this_cli()?;
    let dirs = find_toolchain(data, envkit_rustc).map(|t| std::env::join_paths(std::iter::once(t.bin_dir).chain(t.extra)).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()).unwrap_or_default();
    let dir = shim_dir(data);
    std::fs::create_dir_all(&dir).ok()?;
    let write = |name: &str, body: String| {
        let p = dir.join(name);
        if std::fs::read_to_string(&p).ok().as_deref() != Some(body.as_str()) {
            if let Err(e) = std::fs::write(&p, body) {
                tracing::warn!("{}: {e}", p.display());
            }
        }
    };
    write("laravel.cmd", lr::render_shim_cmd(&envkit_cli, &real, &dirs));
    write("laravel", lr::render_shim_sh(&envkit_cli, &real, &dirs));
    Some(dir)
}

/// Visual Studio's C++ build tools (the MSVC linker and compiler Rust's MSVC toolchain needs).
fn msvc_build_tools() -> bool {
    if !cfg!(windows) {
        return true;
    }
    let pf = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let vswhere = pf.join("Microsoft Visual Studio").join("Installer").join("vswhere.exe");
    if !vswhere.is_file() {
        return false;
    }
    let mut cmd = crate::base::process::std_command(&vswhere);
    cmd.args(["-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"]);
    crate::base::process::output_within(cmd, std::time::Duration::from_secs(30)).is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
}

/// Environment variables some CLIs (the Laravel CLI among them) read to switch to an AI agent's
/// JSON output; the app's own runs keep the human output either way.
const AGENT_VARS: &[&str] = &["AI_AGENT", "CLAUDECODE", "CLAUDE_CODE", "CODEX_SANDBOX", "CODEX_CI", "CODEX_THREAD_ID", "CURSOR_AGENT", "GEMINI_CLI", "OPENCODE", "AMP_CURRENT_THREAD_ID", "COPILOT_CLI", "AUGMENT_AGENT", "CLINE_ACTIVE"];

/// PATH for the app's commands: the toolchain, the CLI, Node and git first.
pub(crate) fn command_path(tc: Option<&Toolchain>, cli: Option<&Path>, node: Option<&Path>, git: Option<&Path>) -> std::ffi::OsString {
    let front: Vec<PathBuf> = tc.map(|t| std::iter::once(t.bin_dir.clone()).chain(t.extra.iter().cloned()).collect::<Vec<_>>()).unwrap_or_default().into_iter().chain(cli.and_then(|c| c.parent().map(Path::to_path_buf))).chain(git.and_then(|g| g.parent().map(Path::to_path_buf))).collect();
    let rest = crate::services::node_runtime::path_with(node);
    std::env::join_paths(front.into_iter().chain(std::env::split_paths(&rest))).unwrap_or(rest)
}

/// The folders a Laravel Rust site's terminal puts first: the toolchain and its build tools
/// (MinGW-w64), the `laravel` wrapper (Windows; ahead of the real CLI's folder, so `laravel
/// migrate` goes through it), the CLI's folder and git's. Node comes from the site's own pin.
pub(crate) fn terminal_dirs(tc: Option<&Toolchain>, shim: Option<&Path>, cli: Option<&Path>, git: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    let all = tc.map(|t| std::iter::once(t.bin_dir.clone()).chain(t.extra.iter().cloned()).collect::<Vec<_>>()).unwrap_or_default().into_iter().chain(shim.map(Path::to_path_buf)).chain(cli.and_then(|c| c.parent().map(Path::to_path_buf))).chain(git.and_then(|g| g.parent().map(Path::to_path_buf)));
    for d in all {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// The extra environment of a Laravel Rust site's dev process (engine.rs dev_server_prepare):
/// the server on 127.0.0.1:<port> and the toolchain and CLI on PATH. Returns (env, the command
/// to run in place of `laravel dev` when the CLI is missing).
pub(crate) fn dev_env(data: &crate::base::paths::DataDir, envkit_rustc: Option<PathBuf>, node: Option<&Path>, port: u16, command: &str) -> (Vec<(String, String)>, String) {
    let tc = find_toolchain(data, envkit_rustc);
    let cli = find_cli(data);
    let git = crate::sites::git::exe(data).ok();
    let path = command_path(tc.as_ref(), cli.as_deref(), node, git.as_deref());
    let env = vec![
        ("SERVER_HOST".to_string(), "127.0.0.1".to_string()),
        ("SERVER_PORT".to_string(), port.to_string()),
        ("PATH".to_string(), path.to_string_lossy().into_owned()),
    ];
    let command = match (command.trim(), &cli) {
        ("laravel dev", Some(c)) => format!("{} dev", crate::base::process::shell_word(c)),
        // `laravel dev` runs the app's `dev` script; without the CLI that script directly.
        ("laravel dev", None) => "npm run dev".to_string(),
        (other, _) => other.to_string(),
    };
    (env, command)
}

/// A failed step: which one, and why.
pub(super) fn at(step: &str, e: String) -> String {
    if e == crate::sites::create_op::CANCELLED {
        return e;
    }
    let label = match step {
        step::TOOLS => "Build tools",
        step::RUST => "Rust toolchain",
        step::NODE => "Installing Node.js",
        step::GIT => "Git",
        step::CLI => "Laravel CLI",
        step::DATABASE => "Database",
        step::CREATE => "laravel new",
        step::FEATURES => "Cargo.toml database feature",
        crate::sites::laravel_go::STEP_GO => "Go toolchain",
        crate::sites::laravel_go::STEP_MODULES => "go mod tidy",
        step::ENV => "Writing .env",
        step::NPM => "npm install",
        step::BUILD => "Build",
        step::MIGRATE => "migrate",
        _ => "Serving the site",
    };
    format!("{label} failed: {e}")
}

/// Options of a new Laravel (Rust) app from the dialog.
pub struct NewLaravelRust<'a> {
    pub name: &'a str,
    pub database: Db,
    pub target_dir: Option<&'a str>,
}

/// The tail of a command's output kept for its error.
const TAIL: usize = 12;

impl Engine {
    pub(super) fn rstep(&self, id: &str, text: &str) {
        self.say(&ls::step_line(id, text));
    }

    fn envkit_rustc(&self) -> Option<PathBuf> {
        Some(PathBuf::from(self.raw_binary("rust"))).filter(|p| p.is_file())
    }

    /// Spawns `cmd`, sends each output line as a progress line of `step_id`, and waits; in a
    /// cancelled create the child and its tree are ended. Ok = the whole output (capped); Err =
    /// `<label> exited with code N: <last lines>`.
    pub(super) async fn stream_step(&self, step_id: &str, mut cmd: tokio::process::Command, label: &str) -> Result<String, String> {
        use tokio::io::{AsyncBufReadExt, BufReader};
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        for v in AGENT_VARS {
            cmd.env_remove(v);
        }
        crate::base::process::own_group(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| format!("{label}: {e}"))?;
        let pid = child.id();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        for stream in [child.stdout.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>)].into_iter().flatten() {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let _ = tx.send(line);
                }
            });
        }
        drop(tx);
        let op = crate::sites::create_op::current();
        let mut all = String::new();
        let mut tail: Vec<String> = vec![];
        let mut cancel_tick = tokio::time::interval(std::time::Duration::from_millis(400));
        loop {
            tokio::select! {
                line = rx.recv() => match line {
                    Some(line) => {
                        // Spinners redraw with \r and colour codes: keep the text.
                        for part in line.split('\r') {
                            let t = strip_ansi(part);
                            let t = t.trim();
                            if t.is_empty() {
                                continue;
                            }
                            // cargo's --message-format json records are read, not shown.
                            if !t.starts_with('{') {
                                self.rstep(step_id, t);
                            }
                            if all.len() < 1 << 20 {
                                all.push_str(t);
                                all.push('\n');
                            }
                            tail.push(t.to_string());
                            if tail.len() > TAIL * 4 {
                                tail.drain(..tail.len() - TAIL);
                            }
                        }
                    }
                    None => break,
                },
                _ = cancel_tick.tick() => {
                    if op.as_ref().is_some_and(|o| o.cancelled()) {
                        if let Some(pid) = pid {
                            let _ = envkit_platform::current().signal_group(pid, envkit_platform::Signal::Kill);
                        }
                        let _ = child.kill().await;
                        return Err(crate::sites::create_op::CANCELLED.into());
                    }
                }
            }
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        if status.success() {
            return Ok(all);
        }
        let tail = tail[tail.len().saturating_sub(TAIL)..].join("\n");
        Err(format!("{label} exited with code {}: {tail}\n{all_marker}", status.code().unwrap_or(-1), all_marker = if lr::is_windows_no_binary(&all) { "the application has no binary" } else { "" }).trim_end().to_string())
    }

    /// A command in `cwd` with the app's PATH (toolchain, CLI, Node, git).
    pub(super) fn app_command(&self, program: &Path, args: &[&str], cwd: &Path, tc: Option<&Toolchain>) -> tokio::process::Command {
        let mut cmd = crate::base::process::command(program);
        cmd.args(args).current_dir(cwd);
        let node = crate::services::node_runtime::bin_dir(&self.data);
        let path = command_path(tc, find_cli(&self.data).as_deref(), node.as_deref(), crate::sites::git::exe(&self.data).ok().as_deref());
        cmd.env("PATH", path);
        // The CLI offers to update itself in `laravel new`; EnvKit installs a pinned version.
        cmd.env("LARAVEL_CLI_UPDATE_ATTEMPTED", "1");
        cmd
    }

    /// `npm <args>` with EnvKit's Node, streamed as `step_id`.
    pub(super) async fn npm_step(&self, step_id: &str, cwd: &Path, args: &[&str], tc: Option<&Toolchain>) -> Result<String, String> {
        let node = crate::services::node_runtime::bin_dir(&self.data).ok_or("Node.js is not installed — install it from Services → Node.js.")?;
        let mut cmd = if cfg!(windows) {
            let line = std::iter::once(crate::base::process::cmd_word(&node.join("npm.cmd").to_string_lossy())).chain(args.iter().map(|a| crate::base::process::cmd_word(a))).collect::<Vec<_>>().join(" ");
            let mut c = self.app_command(Path::new("cmd.exe"), &[], cwd, tc);
            crate::base::process::set_args(&mut c, &["/d".into(), "/s".into(), "/c".into(), line]);
            c
        } else {
            self.app_command(&node.join("npm"), args, cwd, tc)
        };
        cmd.env("PATH", command_path(tc, find_cli(&self.data).as_deref(), Some(&node), crate::sites::git::exe(&self.data).ok().as_deref()));
        self.stream_step(step_id, cmd, "npm").await
    }

    /// `cargo <args>` of the toolchain in `app`, streamed as `step_id`.
    async fn cargo_step(&self, step_id: &str, app: &Path, tc: &Toolchain, args: &[&str]) -> Result<String, String> {
        let cmd = self.app_command(&tc.bin_dir.join(exe("cargo")), args, app, Some(tc));
        self.stream_step(step_id, cmd, "cargo").await
    }

    /// An app console command (`cargo run --quiet -- <args>`): the Laravel CLI 0.3.0 can't run
    /// them on Windows ("the application has no binary"), and the docs give cargo as the
    /// equivalent everywhere.
    ///
    /// On Windows a running app (the site's `laravel dev`) locks `target\debug\<app>.exe`, so
    /// cargo can't relink it ("failed to remove file … Access is denied. (os error 5)"). The
    /// command then runs again with its own target dir (`target/envkit-console`), which the
    /// running app doesn't hold.
    async fn app_console(&self, step_id: &str, app: &Path, tc: &Toolchain, args: &[&str]) -> Result<String, String> {
        let mut all = vec!["run", "--quiet", "--"];
        all.extend_from_slice(args);
        match self.cargo_step(step_id, app, tc, &all).await {
            Err(e) if lr::is_locked_binary(&e) => {
                self.rstep(step_id, "The running app holds its binary; building a separate copy for this command…");
                let mut all = vec!["run", "--quiet", "--target-dir", lr::CONSOLE_TARGET_DIR, "--"];
                all.extend_from_slice(args);
                self.cargo_step(step_id, app, tc, &all).await
            }
            r => r,
        }
        .map_err(lr::console_error)
    }

    async fn find_toolchain_now(&self) -> Option<Toolchain> {
        let data = self.data.clone();
        let envkit = self.envkit_rustc();
        tokio::task::spawn_blocking(move || find_toolchain(&data, envkit)).await.ok().flatten()
    }

    /// Build tools → Rust, installed when nothing here builds the app: on Windows EnvKit's
    /// MinGW-w64 and its windows-gnu Rust runtime (no admin, no Visual Studio), on macOS Apple's
    /// Command Line Tools (offered) and EnvKit's Rust, on Linux the system C compiler (named
    /// when missing) and EnvKit's Rust. A toolchain that already works (a user's rustup with its
    /// tools) is used as it is. Errors name their step.
    pub(crate) async fn ensure_rust_toolchain(&self) -> Result<Toolchain, String> {
        self.rstep(step::TOOLS, "Checking the build tools…");
        let checked = tokio::task::spawn_blocking(crate::services::build_tools::system_tools).await.unwrap_or(None);
        let ready = crate::services::build_tools::may_build(checked);
        if let Some(tc) = self.find_toolchain_now().await.filter(|_| !lr::build_tools_needed(true, ready)) {
            let tools = if !tc.extra.is_empty() { "MinGW-w64 (EnvKit)" } else if cfg!(windows) { "Visual Studio C++ build tools" } else { "system C compiler" };
            self.rstep(step::TOOLS, &crate::services::build_tools::checked_line(tools, checked));
            self.rstep(step::RUST, &format!("Rust {} ({})", tc.version, if tc.source == "envkit" { "EnvKit" } else { "your rustup" }));
            return Ok(tc);
        }
        self.ensure_build_tools().await.map_err(|e| at(step::TOOLS, e))?;
        if self.find_toolchain_now().await.is_none() {
            self.rstep(step::RUST, "Installing Rust…");
            self.ensure_installed(step::RUST, "rust", "Rust").await.map_err(|e| at(step::RUST, e))?;
        }
        let tc = self.find_toolchain_now().await.ok_or_else(|| at(step::RUST, format!("Rust was installed but no toolchain {}.{} or newer builds here.", lr::MIN_RUST.0, lr::MIN_RUST.1)))?;
        self.rstep(step::RUST, &format!("Rust {} ready", tc.version));
        Ok(tc)
    }

    /// The C build tools Rust needs here (build_tools.rs), installed when EnvKit can.
    pub async fn ensure_build_tools(&self) -> Result<(), String> {
        if cfg!(windows) {
            if crate::services::build_tools::mingw_bin(&self.data).is_some() {
                self.rstep(step::TOOLS, "MinGW-w64 (EnvKit) ready");
                return Ok(());
            }
            let data = self.data.clone();
            let sink = crate::base::progress::current();
            tokio::task::spawn_blocking(move || {
                crate::services::build_tools::install_mingw(&data, &crate::services::installer::HttpFetch, &|m, p| {
                    if let Some(s) = &sink {
                        s.send(&ls::step_line(step::TOOLS, m), p);
                    }
                })
            })
            .await
            .map_err(|e| e.to_string())??;
            return Ok(());
        }
        if cfg!(target_os = "macos") {
            let checked = tokio::task::spawn_blocking(crate::services::build_tools::system_tools).await.unwrap_or(None);
            if crate::services::build_tools::may_build(checked) {
                self.rstep(step::TOOLS, &crate::services::build_tools::checked_line("Command Line Tools", checked));
                return Ok(());
            }
            // Apple's own installer: a dialog the user confirms; it takes a few minutes.
            let _ = crate::base::process::std_command("xcode-select").arg("--install").spawn();
            return Err(crate::services::build_tools::XCODE_HINT.into());
        }
        let checked = tokio::task::spawn_blocking(crate::services::build_tools::system_tools).await.unwrap_or(None);
        if crate::services::build_tools::may_build(checked) {
            self.rstep(step::TOOLS, &crate::services::build_tools::checked_line("C compiler", checked));
            return Ok(());
        }
        Err(crate::services::build_tools::LINUX_HINT.into())
    }

    /// The Laravel CLI: EnvKit's pinned copy (mirror first, laravel/cli-releases as fallback, the
    /// checksum checked) in `<data>/tools/laravel-cli`, unless one is there.
    pub(crate) async fn ensure_laravel_cli(&self) -> Result<PathBuf, String> {
        if let Some(c) = find_cli(&self.data) {
            // An older CLI (EnvKit's own from an earlier release, or the user's) can't make a Go
            // app and has 0.3.0's Windows bug: EnvKit's pinned copy replaces / goes beside it.
            let probe = c.clone();
            let line = tokio::task::spawn_blocking(move || cli_version_line(&probe)).await.ok().flatten();
            if !line.as_deref().is_none_or(lr::cli_outdated) {
                return Ok(c);
            }
            self.rstep(step::CLI, &format!("{} is older than {}: installing EnvKit's copy…", line.as_deref().unwrap_or("The Laravel CLI"), lr::CLI_VERSION));
        }
        let art = lr::cli_artifact(std::env::consts::OS, std::env::consts::ARCH).ok_or("The Laravel CLI has no build for this system.")?;
        self.rstep(step::CLI, &format!("Downloading the Laravel CLI {}…", lr::CLI_VERSION));
        let dir = self.data.root().join("tools").join("laravel-cli");
        let work = self.data.root().join("tools").join(format!(".laravel-cli-{}", std::process::id()));
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let _ = std::fs::remove_dir_all(&work);
            std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
            let archive = work.join(if art.format == crate::services::installer::Format::Zip { "cli.zip" } else { "cli.tar.xz" });
            crate::services::installer::download_verified(&art, &crate::services::installer::HttpFetch, &archive)?;
            let out = work.join("x");
            crate::services::installer::extract(&art, &archive, &out)?;
            let bin = lr::find_cli_binary(&out).ok_or("the archive has no laravel binary")?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let dest = dir.join(exe("laravel"));
            // A running old copy (a terminal's `laravel dev`) can't be overwritten on Windows, but
            // it can be renamed out of the way.
            if dest.exists() && std::fs::remove_file(&dest).is_err() {
                let aside = dir.join(format!("{}.old-{}", exe("laravel"), std::process::id()));
                std::fs::rename(&dest, &aside).map_err(|e| format!("{}: {e}", dest.display()))?;
            }
            std::fs::copy(&bin, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
            }
            let _ = std::fs::remove_dir_all(&work);
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())??;
        let cli = find_cli(&self.data).ok_or("the Laravel CLI did not install")?;
        self.rstep(step::CLI, &format!("Laravel CLI {} installed", lr::CLI_VERSION));
        Ok(cli)
    }

    /// A Laravel Rust site's terminal: its PATH folders ([`terminal_dirs`]) and the Rust version
    /// for the banner (None: no toolchain that builds the app). The Windows wrapper is written
    /// when it is missing.
    pub(super) fn laravel_rust_terminal(&self) -> (Vec<PathBuf>, Option<String>) {
        let tc = find_toolchain(&self.data, self.envkit_rustc());
        let cli = find_cli(&self.data);
        let shim = if cfg!(windows) && cli.is_some() {
            let dir = shim_dir(&self.data);
            if dir.join("laravel.cmd").is_file() { Some(dir) } else { write_shim(&self.data, self.envkit_rustc()) }
        } else {
            None
        };
        let git = crate::sites::git::exe(&self.data).ok();
        (terminal_dirs(tc.as_ref(), shim.as_deref(), cli.as_deref(), git.as_deref()), tc.map(|t| t.version))
    }

    /// The terminal `laravel` wrapper written (Windows), off the async threads.
    pub async fn laravel_rust_write_shim(&self) -> Option<PathBuf> {
        let data = self.data.clone();
        let envkit = self.envkit_rustc();
        tokio::task::spawn_blocking(move || write_shim(&data, envkit)).await.ok().flatten()
    }

    /// Git for `laravel new`: EnvKit's or the system's, else EnvKit's installed (Windows/macOS).
    /// On Linux both come from the distribution, so a missing git or curl (which the CLI
    /// downloads the starter with) is named before anything is made.
    pub(super) async fn ensure_git(&self, projects: &Path, tc: &Toolchain) -> Result<(), String> {
        if cfg!(not(any(windows, target_os = "macos"))) {
            let (data, projects, tc) = (self.data.clone(), projects.to_path_buf(), tc.clone());
            let missing = tokio::task::spawn_blocking(move || {
                let git = crate::sites::git::exe(&data).ok();
                // The PATH `laravel new` gets (app_command).
                let node = crate::services::node_runtime::bin_dir(&data);
                let path = command_path(Some(&tc), find_cli(&data).as_deref(), node.as_deref(), git.as_deref());
                crate::services::build_tools::linux_cli_tools_missing(git.is_some(), crate::services::build_tools::may_run("curl", &path, &projects))
            })
            .await
            .map_err(|e| e.to_string())?;
            return missing.map_or(Ok(()), Err);
        }
        if crate::sites::git::exe(&self.data).is_ok() {
            return Ok(());
        }
        self.rstep(step::GIT, "Installing Git…");
        self.git_tool_install().await.map(|_| ())
    }

    /// The web server that proxies https://<name>.test to `laravel dev`, installed and running.
    pub(super) async fn ensure_proxy(&self) -> Result<(), String> {
        let web = crate::services::web_server::unit(&self.config.get().web_server);
        self.ensure_installed(step::SITE, web, web).await?;
        self.ensure_running(step::SITE, web, web).await
    }

    /// The database server's (host, port, user, password, MariaDB?) for the URL.
    pub(super) fn rust_db_server(&self, db: Db) -> (String, u16, String, String, bool) {
        let (h, p, u, pw) = self.db_credentials(db);
        let mariadb = crate::services::installer::active_version(&self.data, "mysql").is_none_or(|v| crate::databases::mysql_instances::is_mariadb(&v));
        (h, p, u, pw, mariadb)
    }

    fn rust_env_entries(&self, app_url: &str, db: Db, db_name: &str) -> Vec<(String, String)> {
        let (h, p, u, pw, mariadb) = self.rust_db_server(db);
        lr::env_entries(app_url, db, &lr::DbServer { host: &h, port: p, user: &u, password: &pw, mariadb }, db_name)
    }

    /// What the New Laravel (Rust) dialog shows before it starts.
    pub async fn laravel_rust_create_plan(&self) -> Value {
        let data = self.data.clone();
        let envkit = self.envkit_rustc();
        let tc = tokio::task::spawn_blocking(move || find_toolchain(&data, envkit)).await.ok().flatten();
        let data = self.data.clone();
        let tools = tokio::task::spawn_blocking(move || crate::services::build_tools::status(&data)).await.unwrap_or(Value::Null);
        let ready = crate::services::build_tools::may_build(tokio::task::spawn_blocking(crate::services::build_tools::system_tools).await.unwrap_or(None));
        let db = |id: &str| json!({ "installed": self.service_installed(id), "running": self.service_running(id) });
        json!({
            "rust": { "found": tc.is_some(), "version": tc.as_ref().map(|t| t.version.clone()), "source": tc.as_ref().map(|t| t.source), "min": format!("{}.{}", lr::MIN_RUST.0, lr::MIN_RUST.1), "windows": cfg!(windows) },
            // A toolchain that already builds needs nothing installed.
            "buildTools": { "needed": lr::build_tools_needed(tc.is_some(), ready), "status": tools },
            "cli": { "found": current_cli(&self.data), "version": lr::CLI_VERSION },
            "node": crate::services::node_runtime::bin_dir(&self.data).is_some(),
            "git": crate::sites::git::exe(&self.data).is_ok(),
            "databases": { "pgsql": db("postgres"), "mysql": db("mariadb"), "sqlite": { "installed": true, "running": true } },
        })
    }

    /// Sites → New project → Laravel (Rust): the toolchain, Node, Git, the CLI and the database
    /// server made ready, `laravel new <name> --rust`, the database feature, .env for EnvKit's
    /// servers, the database, the first build, migrate, then served through `laravel dev`.
    /// Runs inside `with_create`; a failure rolls back the folder, site and database it made.
    pub async fn create_laravel_rust_app(&self, o: NewLaravelRust<'_>) -> Result<Value, String> {
        let r = Box::pin(self.create_laravel_rust_steps(&o)).await;
        if let Err(e) = &r {
            if let Some(op) = crate::sites::create_op::current().filter(|op| !op.cancelled() && e != crate::sites::create_op::CANCELLED) {
                self.say("Rolling back…");
                for c in self.roll_back_create(&op).await {
                    tracing::warn!("laravel rust create roll-back: {c}");
                }
            }
        }
        r
    }

    async fn create_laravel_rust_steps(&self, o: &NewLaravelRust<'_>) -> Result<Value, String> {
        let safe = crate::sites::laravel_create::safe_project_name(o.name);
        let site_name = safe.to_lowercase();
        if site_name.is_empty() {
            return Err("Project name is required".into());
        }
        crate::settings::config::validate_site_name(&site_name).map_err(|e| e.to_string())?;
        if self.config.get().sites.iter().any(|s| s.name == site_name) {
            return Err(format!("A site named \"{site_name}\" already exists."));
        }
        let projects = self.create_projects_dir(o.target_dir)?;
        let target = projects.join(&safe);
        if target.exists() {
            return Err(format!("Folder already exists: {}", target.display()));
        }

        let tc = self.ensure_rust_toolchain().await?;
        self.rstep(step::NODE, "Checking Node.js…");
        self.ensure_installed(step::NODE, "nodejs", "Node.js").await.map_err(|e| at(step::NODE, e))?;
        self.rstep(step::NODE, "Node.js ready");
        self.rstep(step::GIT, "Checking Git…");
        self.ensure_git(&projects, &tc).await.map_err(|e| at(step::GIT, e))?;
        self.rstep(step::GIT, "Git ready");
        self.rstep(step::CLI, "Checking the Laravel CLI…");
        let cli = self.ensure_laravel_cli().await.map_err(|e| at(step::CLI, e))?;
        self.rstep(step::CLI, &format!("{}", cli.display()));
        if let Some(svc) = o.database.service() {
            self.ensure_installed(step::DATABASE, svc, o.database.label()).await.map_err(|e| at(step::DATABASE, e))?;
            self.ensure_running(step::DATABASE, svc, o.database.label()).await.map_err(|e| at(step::DATABASE, e))?;
            let db_name = crate::databases::db::name_for_site(&site_name);
            self.rstep(step::DATABASE, &format!("Creating database {db_name}…"));
            if self.ensure_new_project_database(svc, &db_name).await.map_err(|e| at(step::DATABASE, e))? {
                if let Some(op) = crate::sites::create_op::current() {
                    op.record_database_on(svc, &db_name);
                }
            }
        } else {
            self.rstep(step::DATABASE, "SQLite (a file in the app)");
        }

        // laravel new: the starter, .env + APP_KEY, npm install and the first cargo build.
        std::fs::create_dir_all(&projects).map_err(|e| format!("{}: {e}", projects.display()))?;
        if let Some(op) = crate::sites::create_op::current() {
            op.claim_folder(target.clone());
        }
        let _making = super::Making::new(&self.creating, target.clone());
        self.rstep(step::CREATE, &format!("laravel new {safe} --rust (downloads the starter, installs npm packages and compiles the app: the first build can take several minutes)…"));
        let started = Instant::now();
        let cmd = self.app_command(&cli, &["new", &safe, "--rust"], &projects, Some(&tc));
        let mut notes: Vec<String> = vec![];
        match self.stream_step(step::CREATE, cmd, "laravel new").await {
            Ok(_) => {}
            Err(e) if e == crate::sites::create_op::CANCELLED => return Err(e),
            Err(e) if cfg!(windows) && lr::is_windows_no_binary(&e) && lr::is_project(&target) => {
                self.rstep(step::CREATE, "The Laravel CLI 0.3.0 can't find the app it just built on Windows (a known beta issue); EnvKit builds and runs it through cargo instead.");
                notes.push("windows-cli-no-binary".into());
            }
            Err(e) => return Err(at(step::CREATE, e)),
        }
        if !lr::is_project(&target) {
            return Err(at(step::CREATE, format!("{} is not a Laravel Rust app (no Cargo.toml depending on laravel-rust).", target.display())));
        }
        let create_secs = started.elapsed().as_secs();

        // The database driver: the starter is built for Postgres.
        let cargo_toml = target.join("Cargo.toml");
        let text = std::fs::read_to_string(&cargo_toml).map_err(|e| at(step::FEATURES, e.to_string()))?;
        match lr::switch_db_feature(&text, o.database).map_err(|e| at(step::FEATURES, e))? {
            Some(new) => {
                self.rstep(step::FEATURES, &format!("laravel-rust built with {}", lr::db_feature(o.database)));
                std::fs::write(&cargo_toml, new).map_err(|e| at(step::FEATURES, e.to_string()))?;
            }
            None => self.rstep(step::FEATURES, &format!("{} (the starter's)", lr::db_feature(o.database))),
        }

        // .env: laravel new wrote it from .env.example with APP_KEY.
        self.rstep(step::ENV, "Writing .env…");
        let host = format!("{site_name}.{}", self.config.get().tld);
        let db_name = crate::databases::db::name_for_site(&site_name);
        let env_path = target.join(".env");
        if !env_path.is_file() {
            std::fs::copy(target.join(".env.example"), &env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        }
        let content = std::fs::read_to_string(&env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        let (text, changed) = ls::patch_env(&content, &self.rust_env_entries(&self.https_url(&host), o.database, &db_name));
        std::fs::write(&env_path, text).map_err(|e| at(step::ENV, e.to_string()))?;
        self.rstep(step::ENV, &format!("Set {}", changed.join(", ")));

        if o.database == Db::Sqlite {
            std::fs::create_dir_all(target.join("storage").join("app")).map_err(|e| at(step::ENV, e.to_string()))?;
            self.rstep(step::ENV, "SQLite: storage/app/database.sqlite (made on first connect)");
        }

        // The build with the chosen driver (the first one for MySQL/SQLite recompiles the
        // framework's crates).
        self.rstep(step::BUILD, "cargo build (the first build can take several minutes)…");
        let b = Instant::now();
        self.cargo_step(step::BUILD, &target, &tc, &["build"]).await.map_err(|e| at(step::BUILD, e))?;
        let build_secs = b.elapsed().as_secs();
        self.rstep(step::BUILD, &format!("Built in {build_secs} s"));

        self.rstep(step::MIGRATE, "migrate --force…");
        self.app_console(step::MIGRATE, &target, &tc, &["migrate", "--force"]).await.map_err(|e| at(step::MIGRATE, e))?;

        self.rstep(step::SITE, &format!("Serving {}…", self.https_url(&host)));
        self.add_site_idempotent(&site_name, &target.to_string_lossy(), "").await.map_err(|e| at(step::SITE, e))?;
        let url = self.site_field(&site_name, "url");
        if let Ok(content) = std::fs::read_to_string(&env_path) {
            let (text, changed) = ls::patch_env(&content, &[("APP_URL".to_string(), url.trim_end_matches('/').to_string())]);
            if !changed.is_empty() {
                let _ = std::fs::write(&env_path, text);
            }
        }
        let port = self.free_dev_port();
        self.rstep(step::SITE, &format!("laravel dev on 127.0.0.1:{port}…"));
        self.set_dev_server(&site_name, Some(port), Some(&crate::services::node_runtime::dev_command("laravel-rust", port))).await.map_err(|e| at(step::SITE, e))?;
        self.ensure_proxy().await.map_err(|e| at(step::SITE, e))?;
        self.say("Done");
        Ok(json!({
            "sites": self.sites_json(&self.config.get()),
            "laravelRust": {
                "name": site_name, "hostname": self.site_hostname(&site_name), "url": url, "root": target, "port": port,
                "database": o.database.connection(), "dbName": if o.database == Db::Sqlite { Value::Null } else { json!(db_name) },
                "rust": tc.version, "createSeconds": create_secs, "buildSeconds": build_secs, "notes": notes,
            },
        }))
    }

    /// The .env values EnvKit would set on an existing app, from the driver Cargo.toml builds.
    fn rust_prepare_target(&self, site_name: &str, root: &Path, content: &str) -> (Option<Db>, Vec<(String, String)>, String) {
        let features = std::fs::read_to_string(root.join("Cargo.toml")).map(|t| lr::db_features(&t)).unwrap_or_default();
        let current = ls::env_value(content, "DATABASE_URL").and_then(|u| lr::parse_database_url(&u));
        let from_url = current.as_ref().and_then(|(s, ..)| lr::scheme_db(s));
        // The driver the app is built for decides; the URL's when several are built.
        let db = match features.as_slice() {
            [one] => match one.as_str() {
                "database-postgres" => Some(Db::Pgsql),
                "database-mysql" => Some(Db::Mysql),
                "database-sqlite" => Some(Db::Sqlite),
                _ => None,
            },
            _ => from_url,
        };
        let db_name = current.as_ref().map(|(.., d)| d.clone()).filter(|d| !d.is_empty() && from_url == db && db != Some(Db::Sqlite)).unwrap_or_else(|| crate::databases::db::name_for_site(site_name));
        let url = self.site_field(site_name, "url");
        let entries = match db {
            // SQLite keeps the app's own file; only APP_URL changes.
            Some(Db::Sqlite) if from_url == Some(Db::Sqlite) => vec![("APP_URL".to_string(), url.trim_end_matches('/').to_string())],
            Some(d) => self.rust_env_entries(&url, d, &db_name),
            None => vec![("APP_URL".to_string(), url.trim_end_matches('/').to_string())],
        };
        (db, entries, db_name)
    }

    /// Site → Prepare Laravel (Rust), before anything runs.
    pub async fn laravel_rust_prepare_plan(&self, name: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        if !lr::is_project(&site.root) {
            return Err(lr::not_an_app(name));
        }
        let root = site.root.clone();
        let env_path = root.join(".env");
        let env_exists = env_path.is_file();
        let content = std::fs::read_to_string(if env_exists { env_path.clone() } else { root.join(".env.example") }).unwrap_or_default();
        let (db, entries, db_name) = self.rust_prepare_target(name, &root, &content);
        let changes: Vec<Value> = ls::env_diff(&content, &entries).into_iter().map(|(k, cur, new)| json!({ "key": k, "current": cur, "value": new })).collect();
        let service = db.and_then(Db::service);
        let running = service.is_some_and(|s| self.service_running(s));
        let db_exists = match service {
            Some(s) if running => self.db("list", s, None).await.ok().map(|l| l.as_array().is_some_and(|a| a.iter().any(|d| d == db_name.as_str()))),
            _ => None,
        };
        let data = self.data.clone();
        let envkit = self.envkit_rustc();
        let tc = tokio::task::spawn_blocking(move || find_toolchain(&data, envkit)).await.ok().flatten();
        let cfg = self.config.get();
        let s = cfg.sites.iter().find(|s| s.name == name);
        Ok(json!({
            "root": root,
            "rust": { "found": tc.is_some(), "version": tc.as_ref().map(|t| t.version.clone()) },
            "cli": find_cli(&self.data).is_some(),
            "npmInstall": !root.join("node_modules").is_dir(),
            "envExists": env_exists, "envExampleExists": root.join(".env.example").is_file(),
            "envChanges": changes,
            "keyGenerate": ls::app_key_missing(&content),
            "database": { "kind": db.map(Db::connection), "name": if service.is_some() { json!(db_name) } else { Value::Null }, "service": service, "installed": service.map(|s| self.service_installed(s)), "running": running, "exists": db_exists },
            "built": root.join("target").join("debug").is_dir(),
            "devServer": s.is_some_and(|s| s.command.is_some()),
            "port": s.and_then(|s| s.proxy_port),
        }))
    }

    /// Site → Prepare Laravel (Rust): the toolchain, npm install when node_modules is missing,
    /// .env from .env.example when there is none (an existing .env changes only with `set_env`),
    /// APP_KEY when empty, the database on EnvKit's server, the build, migrate only with
    /// `migrate`, then `laravel dev` as the site's dev process. A failure puts back the .env and
    /// drops the database this run made.
    pub async fn laravel_rust_prepare(&self, name: &str, set_env: bool, migrate: bool) -> Result<Value, String> {
        let site = self.site_record(name)?;
        if !lr::is_project(&site.root) {
            return Err(lr::not_an_app(name));
        }
        let env_path = site.root.join(".env");
        // Put back when this fails. One that can't be read stops it here: the roll-back would take
        // it for a file this run made and delete it.
        let before = crate::base::atomic::read_if_there(&env_path).map_err(|e| format!("{}: {e}", env_path.display()))?;
        let mut made_db: Option<(String, String)> = None;
        let r = Box::pin(self.laravel_rust_prepare_steps(name, &site.root, set_env, migrate, &mut made_db)).await;
        if r.is_err() {
            self.say("Rolling back…");
            let restored = match &before {
                Some(b) => std::fs::write(&env_path, b),
                None if env_path.exists() => std::fs::remove_file(&env_path),
                None => Ok(()),
            };
            if let Err(e) = restored {
                tracing::warn!("laravel rust prepare roll-back .env: {e}");
            }
            if let Some((svc, db)) = made_db {
                if let Err(e) = self.db("drop", &svc, Some(&db)).await {
                    tracing::warn!("laravel rust prepare roll-back database {db}: {e}");
                }
            }
        }
        r
    }

    async fn laravel_rust_prepare_steps(&self, name: &str, root: &Path, set_env: bool, migrate: bool, made_db: &mut Option<(String, String)>) -> Result<Value, String> {
        let mut done: Vec<&str> = vec![];
        let tc = self.ensure_rust_toolchain().await?;
        self.ensure_installed(step::NODE, "nodejs", "Node.js").await.map_err(|e| at(step::NODE, e))?;
        if find_cli(&self.data).is_none() {
            // Optional here: `laravel dev` falls back to `npm run dev` without it.
            if let Err(e) = self.ensure_laravel_cli().await {
                self.rstep(step::CLI, &format!("The Laravel CLI didn't install ({e}); the dev process runs `npm run dev` instead."));
            }
        }
        if !root.join("node_modules").is_dir() {
            self.rstep(step::NPM, "npm install…");
            self.npm_step(step::NPM, root, &["install", "--no-audit", "--no-fund"], Some(&tc)).await.map_err(|e| at(step::NPM, e))?;
            done.push(step::NPM);
        }
        let env_path = root.join(".env");
        let created = !env_path.is_file();
        if created {
            let example = root.join(".env.example");
            if !example.is_file() {
                return Err(at(step::ENV, "the app has neither .env nor .env.example.".into()));
            }
            self.rstep(step::ENV, "Creating .env from .env.example…");
            std::fs::copy(&example, &env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        }
        let content = std::fs::read_to_string(&env_path).map_err(|e| at(step::ENV, e.to_string()))?;
        let (db, entries, db_name) = self.rust_prepare_target(name, root, &content);
        if created || set_env {
            let (text, changed) = ls::patch_env(&content, &entries);
            if !changed.is_empty() {
                self.rstep(step::ENV, &format!("Setting {}", changed.join(", ")));
                std::fs::write(&env_path, text).map_err(|e| at(step::ENV, e.to_string()))?;
                done.push(step::ENV);
            }
        }
        // The database the .env names now, when it is on EnvKit's server.
        let content = std::fs::read_to_string(&env_path).unwrap_or_default();
        let url = ls::env_value(&content, "DATABASE_URL").and_then(|u| lr::parse_database_url(&u));
        match (db, url) {
            (Some(Db::Sqlite), Some((_, _, _, file))) => {
                let file = if Path::new(&file).is_absolute() { PathBuf::from(&file) } else { root.join(&file) };
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| at(step::DATABASE, e.to_string()))?;
                }
            }
            (Some(d), Some((_, host, port, name_in_url))) if d.service().is_some() => {
                let svc = d.service().unwrap_or_default();
                let (_, our_port, ..) = self.rust_db_server(d);
                let ours = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1" | "[::1]") && port.unwrap_or(if d == Db::Pgsql { 5432 } else { 3306 }) == our_port;
                if ours && !name_in_url.is_empty() {
                    self.ensure_installed(step::DATABASE, svc, d.label()).await.map_err(|e| at(step::DATABASE, e))?;
                    self.ensure_running(step::DATABASE, svc, d.label()).await.map_err(|e| at(step::DATABASE, e))?;
                    self.rstep(step::DATABASE, &format!("Database {name_in_url}…"));
                    if self.ensure_database(svc, &name_in_url).await.map_err(|e| at(step::DATABASE, e))? {
                        *made_db = Some((svc.to_string(), name_in_url.clone()));
                        done.push(step::DATABASE);
                    }
                } else {
                    self.rstep(step::DATABASE, &format!("DATABASE_URL points at {host}, not EnvKit's {} — left as it is.", d.label()));
                }
            }
            _ => {}
        }
        let _ = db_name;
        self.rstep(step::BUILD, "cargo build (the first build can take several minutes)…");
        let b = Instant::now();
        self.cargo_step(step::BUILD, root, &tc, &["build"]).await.map_err(|e| at(step::BUILD, e))?;
        self.rstep(step::BUILD, &format!("Built in {} s", b.elapsed().as_secs()));
        done.push(step::BUILD);
        if ls::app_key_missing(&content) {
            // The app's own command, so it runs once the app is built (shown under Build).
            self.rstep(step::BUILD, "key:generate…");
            self.app_console(step::BUILD, root, &tc, &["key:generate"]).await.map_err(|e| at(step::ENV, e))?;
        }
        if migrate {
            self.rstep(step::MIGRATE, "migrate --force…");
            self.app_console(step::MIGRATE, root, &tc, &["migrate", "--force"]).await.map_err(|e| at(step::MIGRATE, e))?;
            done.push(step::MIGRATE);
        }
        let site = self.site_record(name)?;
        let port = match site.proxy_port.filter(|_| site.command.is_some()) {
            Some(p) => p,
            None => self.free_dev_port(),
        };
        self.rstep(step::SITE, &format!("laravel dev on 127.0.0.1:{port}…"));
        self.set_dev_server(name, Some(port), Some(&crate::services::node_runtime::dev_command("laravel-rust", port))).await.map_err(|e| at(step::SITE, e))?;
        if let Err(e) = self.ensure_proxy().await {
            self.rstep(step::SITE, &format!("The site isn't served yet: {e}"));
        }
        done.push(step::SITE);
        self.say("Done");
        Ok(json!({ "done": done, "url": self.site_field(name, "url"), "sites": self.sites_json(&self.config.get()) }))
    }

    /// Site page commands of a Laravel (Rust) site: `migrate` (migrate --force), `routes`
    /// (route:list), `build` (npm run build + cargo build --release; the binary's path back).
    pub async fn laravel_rust_run(&self, name: &str, action: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        if !lr::is_project(&site.root) {
            return Err(lr::not_an_app(name));
        }
        let root = site.root.clone();
        let data = self.data.clone();
        let envkit = self.envkit_rustc();
        let tc = tokio::task::spawn_blocking(move || find_toolchain(&data, envkit)).await.map_err(|e| e.to_string())?;
        let tc = tc.ok_or_else(|| format!("No Rust {}.{} or newer — run Prepare first.", lr::MIN_RUST.0, lr::MIN_RUST.1))?;
        match action {
            "migrate" => {
                // The database server the .env names must be up.
                let content = std::fs::read_to_string(root.join(".env")).unwrap_or_default();
                if let Some(svc) = ls::env_value(&content, "DATABASE_URL").and_then(|u| lr::parse_database_url(&u)).and_then(|(s, ..)| lr::scheme_db(&s)).and_then(Db::service) {
                    if self.service_installed(svc) {
                        self.ensure_running(step::DATABASE, svc, svc).await?;
                    }
                }
                let out = self.app_console(step::MIGRATE, &root, &tc, &["migrate", "--force"]).await?;
                Ok(json!({ "output": out }))
            }
            "routes" => {
                // The JSON list for the site page's table; an app whose framework predates
                // `--json` prints the text table instead.
                let out = self.app_console(step::BUILD, &root, &tc, &["route:list", "--json"]).await?;
                if let Some(routes) = route_list_json(&out) {
                    let rest: Vec<&str> = out.lines().filter(|l| !l.trim_start().starts_with('[')).collect();
                    return Ok(json!({ "output": rest.join("\n"), "routes": routes }));
                }
                let out = self.app_console(step::BUILD, &root, &tc, &["route:list"]).await?;
                Ok(json!({ "output": out, "routes": null }))
            }
            "build" => {
                self.rstep(step::NPM, "npm run build…");
                if !root.join("node_modules").is_dir() {
                    self.npm_step(step::NPM, &root, &["install", "--no-audit", "--no-fund"], Some(&tc)).await?;
                }
                let mut out = self.npm_step(step::NPM, &root, &["run", "build"], Some(&tc)).await?;
                self.rstep(step::BUILD, "cargo build --release…");
                let cmd = self.app_command(&tc.bin_dir.join(exe("cargo")), &["build", "--release", "--message-format", "json-render-diagnostics"], &root, Some(&tc));
                let json_out = self.stream_step(step::BUILD, cmd, "cargo").await?;
                let binary = lr::built_executable(&json_out);
                out.push_str(&json_out.lines().filter(|l| !l.starts_with('{')).collect::<Vec<_>>().join("\n"));
                Ok(json!({ "output": out, "binary": binary }))
            }
            other => Err(format!("Unknown Laravel (Rust) action {other:?} — use migrate, routes or build.")),
        }
    }
}

/// The JSON array `route:list --json` printed (the last line that parses as one), if any.
pub(super) fn route_list_json(out: &str) -> Option<Value> {
    out.lines().rev().map(str::trim).filter(|l| l.starts_with('[')).find_map(|l| serde_json::from_str::<Value>(l).ok().filter(Value::is_array))
}

/// Removes ANSI escape sequences (colours, cursor moves) from a line.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() || n == '~' {
                        break;
                    }
                }
            } else {
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_route_list_json_line() {
        let out = "   Compiling app v0.1.0\n[{\"methods\":[\"GET\",\"HEAD\"],\"uri\":\"/\",\"domain\":null,\"handler\":\"home\",\"middleware\":[]}]\n";
        let v = route_list_json(out).unwrap();
        assert_eq!(v[0]["uri"], "/");
        assert!(route_list_json("  GET|HEAD  / .... home").is_none());
        assert!(route_list_json("[not json").is_none());
    }

    #[test]
    fn strips_colours_and_spinner_codes() {
        assert_eq!(strip_ansi("\u{1b}[32m   Compiling\u{1b}[0m serde v1"), "   Compiling serde v1");
        assert_eq!(strip_ansi("\u{1b}[2K\u{1b}[1Gdone"), "done");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn dev_env_sets_the_server_address_and_falls_back_to_npm() {
        let t = tempfile::tempdir().unwrap();
        let data = crate::base::paths::DataDir::new(t.path().to_path_buf());
        let (env, cmd) = dev_env(&data, None, None, 3007, "laravel dev");
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("SERVER_HOST").as_deref(), Some("127.0.0.1"));
        assert_eq!(get("SERVER_PORT").as_deref(), Some("3007"));
        assert!(get("PATH").is_some());
        // No CLI in the data folder (and none in this test's home): the app's own dev script.
        if find_cli(&data).is_none() {
            assert_eq!(cmd, "npm run dev");
        }
        let cli_dir = t.path().join("tools").join("laravel-cli");
        std::fs::create_dir_all(&cli_dir).unwrap();
        std::fs::write(cli_dir.join(exe("laravel")), b"x").unwrap();
        let (env, cmd) = dev_env(&data, None, None, 3007, "laravel dev");
        let quote = if cfg!(windows) { '"' } else { '\'' };
        assert_eq!(cmd, format!("{quote}{}{quote} dev", cli_dir.join(exe("laravel")).display()));
        let path = env.iter().find(|(n, _)| n == "PATH").map(|(_, v)| v.clone()).unwrap();
        assert!(std::env::split_paths(&path).any(|p| p == cli_dir), "the CLI's folder is on PATH");
        // A command of the user's own is kept.
        assert_eq!(dev_env(&data, None, None, 3007, "npm run dev:server").1, "npm run dev:server");
    }

    #[test]
    fn a_site_terminal_gets_rust_its_build_tools_and_the_wrapper_before_the_cli() {
        let tc = Toolchain { bin_dir: PathBuf::from("R"), version: "1.99.1".into(), source: "envkit", extra: vec![PathBuf::from("M")] };
        let cli = PathBuf::from("C").join(exe("laravel"));
        let git = PathBuf::from("G").join(exe("git"));
        let dirs = terminal_dirs(Some(&tc), Some(Path::new("S")), Some(&cli), Some(&git));
        assert_eq!(dirs, ["R", "M", "S", "C", "G"].map(PathBuf::from), "Rust, MinGW, the wrapper before the CLI, git");
        // No toolchain, no wrapper (macOS/Linux): the CLI and git still go on.
        assert_eq!(terminal_dirs(None, None, Some(&cli), Some(&git)), ["C", "G"].map(PathBuf::from));
        assert!(terminal_dirs(None, None, None, None).is_empty());
    }

    #[test]
    fn the_build_tools_go_on_the_apps_path() {
        let tc = Toolchain { bin_dir: PathBuf::from("R"), version: "1.99.1".into(), source: "envkit", extra: vec![PathBuf::from("M")] };
        let path = command_path(Some(&tc), None, None, None);
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(&dirs[..2], [PathBuf::from("R"), PathBuf::from("M")], "Rust first, then its MinGW-w64");
    }
}
