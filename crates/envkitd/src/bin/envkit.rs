//! envkit: the command line. A 1:1 port of the Electron CLI (src/cli/); see `envkitd::cli`.
//! Developer extras that Electron has no equivalent for (`call`, `watch`) stay available but
//! are not in `--help`.

use envkit_core::DataDir;
use envkitd::client::Client;
use serde_json::{Map, Value};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    envkit_platform::restricted::run_if_asked();
    // Windows: no system error dialogs for this process or any child it starts (a PHP missing a
    // DLL is an exit code, not a dialog nobody sees), set once here as libuv did for classic.
    envkit_core::services::php_runs::quiet_error_dialogs();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("call") if args.len() >= 2 => dev_call(&args[1..]).await,
        Some("watch") => dev_watch().await,
        // Run by EnvKit's `laravel.cmd` wrapper (Windows), never typed: envkit_core::sites::laravel_rust.
        Some("laravel-shim") => laravel_shim(&args[1..]),
        _ => {
            let mut ctx = envkitd::cli::Ctx::from_env();
            envkitd::cli::run(&args, &mut ctx).await
        }
    };
    std::process::exit(code);
}

/// `envkit call <op> [key=value ...]`: any registry op, JSON out.
async fn dev_call(args: &[String]) -> i32 {
    let go = async {
        let socket = DataDir::from_env().socket();
        let client = Client::connect(&socket, None).await.map_err(|e| format!("can't reach envkitd at {} ({e}); is it running?", socket.display()))?;
        let mut m = Map::new();
        for kv in &args[1..] {
            let (k, v) = kv.split_once('=').ok_or_else(|| format!("expected key=value, got {kv}"))?;
            // Whole numbers, null, booleans and objects as JSON; everything else stays text.
            let v = match serde_json::from_str::<Value>(v) {
                Ok(j) if j.is_i64() || j.is_u64() || j.is_null() || j.is_boolean() || j.is_object() => j,
                _ => Value::String(v.into()),
            };
            m.insert(k.into(), v);
        }
        let out = client.call(&args[0], Value::Object(m)).await.map_err(|e| e.message)?;
        Ok::<_, String>(serde_json::to_string_pretty(&out).unwrap_or_default())
    };
    match go.await {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `envkit laravel-shim <args>`: the terminal `laravel` on Windows while the Laravel CLI can't run
/// app commands there (see `envkit_core::sites::laravel_rust::shim_route`). Either the real CLI or
/// `cargo run --quiet -- <args>` in the app root runs with this terminal attached (live output,
/// prompts), and its exit code is ours.
fn laravel_shim(args: &[String]) -> i32 {
    use envkit_core::sites::laravel_rust::{self as lr, ShimRoute};
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let Some(real) = var(lr::SHIM_REAL_VAR) else {
        eprintln!("envkit laravel-shim: {} is not set (run it through EnvKit's laravel.cmd)", lr::SHIM_REAL_VAR);
        return 1;
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let version = || {
        let out = envkit_core::base::process::console_command(&real).arg("--version").stdin(std::process::Stdio::null()).output().ok()?;
        String::from_utf8_lossy(&out.stdout).lines().next().map(str::to_string)
    };
    let mut cmd = match lr::shim_route(args, &cwd, cfg!(windows), version) {
        ShimRoute::Cli => {
            let mut c = envkit_core::base::process::console_command(&real);
            c.args(args);
            c
        }
        ShimRoute::Cargo { root, args } => {
            // The toolchain's folders (its bin, then its build tools) ahead of PATH.
            let dirs: Vec<std::path::PathBuf> = std::env::var_os(lr::SHIM_TOOLCHAIN_VAR).map(|v| std::env::split_paths(&v).filter(|d| !d.as_os_str().is_empty()).collect()).unwrap_or_default();
            let cargo = dirs.iter().map(|d| d.join(if cfg!(windows) { "cargo.exe" } else { "cargo" })).find(|p| p.is_file());
            let mut c = envkit_core::base::process::console_command(cargo.unwrap_or_else(|| std::path::PathBuf::from("cargo")));
            if !dirs.is_empty() {
                let path = std::env::var_os("PATH").unwrap_or_default();
                if let Ok(joined) = std::env::join_paths(dirs.iter().cloned().chain(std::env::split_paths(&path))) {
                    c.env("PATH", joined);
                }
            }
            c.args(["run", "--quiet", "--"]).args(&args).current_dir(root);
            c
        }
    };
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("laravel: {e}");
            1
        }
    }
}

/// `envkit watch`: print pushed events.
async fn dev_watch() -> i32 {
    let socket = DataDir::from_env().socket();
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let Ok(client) = Client::connect(&socket, Some(tx)).await else {
        eprintln!("can't reach envkitd at {}; is it running?", socket.display());
        return 1;
    };
    if client.subscribe().await.is_err() {
        return 1;
    }
    while let Some(ev) = rx.recv().await {
        println!("{ev}");
    }
    0
}
