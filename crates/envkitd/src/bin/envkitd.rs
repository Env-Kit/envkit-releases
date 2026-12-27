//! envkitd: the EnvKit engine daemon. Owns every service it starts; clients
//! (the window, the CLI, MCP) only talk to it, so closing the window never stops nginx.

use std::sync::Arc;

use envkit_core::services::supervisor::Tuning;
use envkit_core::{DataDir, Engine};

/// The most the services get to stop at exit. Each stop has its own limit (a database: 20 s for
/// its clean shutdown, then the kill, then its ports); this is for a unit that never gets there.
const SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

fn usage() -> ! {
    eprintln!("usage: envkitd [--start-all] [--on-demand[=SECONDS]]\n  data dir: $ENVKIT_DATA_DIR (default: the envkit.datadir pointer, else <base>/envkit)");
    std::process::exit(2);
}

/// Stack for each runtime thread. Tokio's default is 2 MiB; the op dispatcher's poll frames are
/// large in a debug build (the MCP tool path nests two big matches), and the daemon died with
/// "thread 'tokio-rt-worker' has overflowed its stack" on cron_save (cron_logs_e2e, Windows on
/// 1.0.1, macOS once the 1.0.2 PRs were merged). 8 MiB, the main thread's size on macOS/Linux.
const RUNTIME_STACK: usize = 8 * 1024 * 1024;

/// How long the exit waits for requests still running on their own threads
/// (`server::spawn_request`). Dropping the runtime would wait for each of them without limit, and
/// one stuck on a file call (a macOS privacy prompt) would keep the process alive for ever.
const REQUEST_DRAIN: std::time::Duration = std::time::Duration::from_secs(2);

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(RUNTIME_STACK).build()?;
    let res = rt.block_on(daemon_main());
    // The requests end first, while the runtime's timers still run: one polled after that panics.
    let until = std::time::Instant::now() + REQUEST_DRAIN;
    let requests = envkit_core::base::runtime_exit::shared();
    requests.begin();
    requests.wait(REQUEST_DRAIN);
    rt.shutdown_timeout(until.saturating_duration_since(std::time::Instant::now()));
    res
}

async fn daemon_main() -> anyhow::Result<()> {
    envkit_platform::restricted::run_if_asked();
    envkit_core::base::process::keep_std_handles_private();
    // Before any service starts: they inherit it (a Mac app gets 256 open files; nginx needs one
    // per site's access log).
    envkit_core::base::process::raise_open_file_limit();
    // Windows: no system error dialogs for this process or any child it starts (a PHP missing a
    // DLL is an exit code, not a dialog nobody sees), set once here as libuv did for classic.
    envkit_core::services::php_runs::quiet_error_dialogs();
    {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        use tracing_subscriber::Layer;
        tracing_subscriber::registry()
            .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr).with_filter(tracing_subscriber::EnvFilter::try_from_env("ENVKIT_LOG").unwrap_or_else(|_| "info".into())))
            // ERROR lines go to the error reporter whatever ENVKIT_LOG says (Electron reports
            // every console.error); it does nothing until the data dir is known, or while off.
            .with(envkitd::error_layer::ErrorReportLayer)
            .init();
    }
    envkit_core::app::error_report::install_panic_hook();
    if let Some(id) = envkitd::BUILD_ID {
        envkit_core::set_build_id(id);
    }
    let mut start_all = false;
    let mut on_demand = None;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--start-all" => start_all = true,
            // Started by a command (`envkit status`) while EnvKit is closed: ends when nothing uses it.
            "--on-demand" => on_demand = Some(20),
            a if a.starts_with("--on-demand=") => on_demand = Some(a["--on-demand=".len()..].parse().unwrap_or_else(|_| usage())),
            _ => usage(),
        }
    }

    let data = DataDir::from_env();
    // A data folder this user may not write (one the classic EnvKit created as administrator):
    // said as that, with its own exit code the window turns into the repair prompt, instead of a
    // failure further on that read as "another envkitd already runs".
    let not_writable = |path: &std::path::Path, e: &std::io::Error| -> ! {
        eprintln!("{}", envkit_core::base::paths::not_writable_message(data.root(), path, e));
        std::process::exit(envkit_core::base::paths::EXIT_DATA_DIR_NOT_WRITABLE);
    };
    if let Err(e) = data.ensure() {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            not_writable(data.root(), &e);
        }
        return Err(e.into());
    }
    if let Some((path, e)) = data.write_access_problem() {
        not_writable(&path, &e);
    }
    // Settings → General → About → "Send usage data and error reports" (general.telemetry),
    // before anything can report: off means no heartbeat, no events, no error reports.
    envkit_core::app::telemetry::apply_setting(envkit_core::app::telemetry::setting_on_in_file(data.root()));
    envkit_core::app::error_report::install(data.root());

    // One daemon per data dir. The lock dies with the process, so a crash never
    // leaves a stale lock behind.
    let lock = match envkitd::instance::acquire(&data) {
        Ok(lock) => lock,
        Err(envkitd::instance::LockError::Held) => anyhow::bail!("another envkitd already runs for {}", data.root().display()),
        Err(envkitd::instance::LockError::Io(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => not_writable(&data.lock_file(), &e),
        Err(envkitd::instance::LockError::Io(e)) => anyhow::bail!("{}: {e}", data.lock_file().display()),
    };

    // Windows, a data folder outside the user's profile (C:\ProgramData\envkit): other accounts
    // must not be able to read the CA key, the tokens and the passwords in it, or add programs
    // under services\. Closed here when the folder is this user's own; otherwise said, and the
    // window offers the repair through the elevated helper (data_dir_acl.rs). In the background:
    // a large folder takes a few seconds, once.
    #[cfg(windows)]
    {
        let root = data.root().to_path_buf();
        std::thread::spawn(move || {
            if let Some(why) = envkit_core::os::data_dir_acl::secure(&root) {
                tracing::warn!("{why} To fix it: {}.", envkit_core::os::data_dir_acl::repair_hint(&root));
            }
        });
    }

    // The login shell's PATH for dev servers and scripts, read in the background (#208).
    envkit_core::base::user_path::warm();
    // Windows: every service is in a kill-on-close job, so nothing a pid file in run/ names can
    // have outlived the daemon that wrote it. Whatever has that pid now is someone else.
    #[cfg(windows)]
    {
        let cleared = envkit_core::base::pid_file::clear_run_dir(&data.run());
        if cleared > 0 {
            tracing::info!(cleared, "removed pid files left by an earlier run");
        }
    }
    let halves = envkit_core::databases::db_snapshots::clear_unfinished(&data);
    if halves > 0 {
        tracing::info!(halves, "removed half-written database copies an earlier run left");
    }
    // The process-wide instance: scripts and tunnels adopt their children on the same one.
    let platform: Arc<dyn envkit_platform::Platform> = envkit_platform::shared();
    let engine = Engine::open(data.clone(), platform, Tuning::default())?;
    if on_demand.is_some() {
        engine.set_on_demand();
    }
    let noting = engine.note_running();
    // Service versions published after this build (the signed remote catalog): the kept one now,
    // then a fetch in the background and every 6 hours (envkit-core remote_catalog.rs). After
    // Engine::open: the fetch must use Settings → Network's proxy and extra CA.
    envkit_core::services::remote_catalog::spawn_background(data.root());
    // Versions straight from a service's official release index (Node.js: nodejs.org's
    // index.json, each file checked against its SHASUMS256.txt): kept one now, a fetch in the
    // background when it is 6 hours old (envkit-core official_index.rs).
    envkit_core::services::official_index::spawn_background(data.root());
    // Tunnels a killed daemon left open, before a client can share again.
    let tunnels = envkit_core::sharing::share_tunnel::end_leftovers(&data);
    // Vite's address that a share left parked goes back (orchestrator.ts bootstrap). It may wait
    // seconds for a Vite that is gone, so the launch goes on meanwhile.
    let healed = tokio::spawn({
        let engine = engine.clone();
        async move {
            tunnels.await;
            envkit_core::sharing::share_local::heal_stale_vite_hot(&engine).await
        }
    });
    // An adopted `envkit` launcher that still runs a CLI path this build no longer has.
    if let Some(p) = envkit_core::app::migration::refresh_launcher(data.root()) {
        tracing::info!(launcher = %p.display(), "envkit launcher pointed at this build's CLI again");
    }
    // The MCP endpoint for AI clients, when it is on in EnvKit → AI (Electron starts its
    // control server at launch the same way). Before the socket answers, so the first client's
    // mcp.status already sees it running.
    envkit_core::api::mcp_setup::boot(&engine).await;
    // The window's token for the SSH section (written before any client can connect).
    let _ = envkit_core::remote::ssh::window_token(data.root());
    let listener = envkitd::server::bind(&data.socket())?;
    tracing::info!(socket = %data.socket().display(), build = envkitd::BUILD_ID.unwrap_or("-"), identity = envkit_core::base::identity::MARK, "envkitd {} listening", env!("CARGO_PKG_VERSION"));
    // Site folders a delete had only moved aside when EnvKit quit (before a new delete can come in).
    engine.spawn_delete_sweep();
    let server = tokio::spawn(envkitd::server::serve(listener, engine.clone()));

    if start_all {
        match engine.start_all().await {
            Ok(started) => started.iter().for_each(|r| tracing::info!("{r}")),
            Err(e) => tracing::info!("{e}"),
        }
    }
    // Shares still running when EnvKit stopped (an update, a quit) come back (share_local resume).
    tokio::spawn({
        let (engine, window) = (engine.clone(), engine.until_window());
        async move {
            window.await;
            envkit_core::sharing::share_local::spawn_resume(&engine, healed);
        }
    });
    // Let's Encrypt certificates near expiry, after the launch starts (as Electron's bootstrap).
    engine.spawn_letsencrypt_renewer();
    // New mail and unread counts for the window (Electron's Mailpit watcher).
    engine.spawn_mailpit_watcher();
    // config.toml / sites.json edited outside EnvKit: the window refreshes (envkit:external:changed).
    engine.spawn_config_watcher();
    // The official download's private part (extensions.rs): nothing in a build without it.
    envkit_core::extensions::start(&engine);
    // Auto-park: the projects folders are watched while general.auto_park is on.
    engine.sync_projects_watcher();
    // PhpStorm breakpoints: the sites' .idea folders are watched while general.xdebug_breakpoints
    // is on (and Xdebug on-demand).
    engine.sync_xdebug_breakpoints();
    // `<data>/bin`'s PHP launchers match the installed PHPs and the default (classic EnvKit's
    // were left pointing at the version it last wrote); a launcher folder created just now
    // joins the PATH.
    engine.refresh_php_shims_async().await;
    if engine.take_runtime_path_stale() {
        let _ = engine.env_sync().await;
    }
    // A default PHP that gave up after crashes is started again while general.php_auto_restart is on.
    engine.spawn_php_auto_restart();
    // PHP error logs (the global one, and each project's while that setting is on) stay capped.
    engine.spawn_php_log_rotation();
    // A php.ini or phpMyAdmin file that could not be read is used again once it can be.
    engine.spawn_side_files_watch();
    // Registration, `launch`, install/update, the heartbeat (buffered events, announcements) and
    // the support card's refresh, only while sending is on (telemetry.rs).
    envkit_core::app::analytics::spawn_background(&engine);

    tokio::select! {
        _ = terminated() => {}
        _ = tokio::signal::ctrl_c() => {}
        // `daemon.stop`: how a client ends the daemon where there is no SIGTERM.
        _ = engine.shutdown.notified() => {}
        _ = engine.unused(std::time::Duration::from_secs(on_demand.unwrap_or_default())) => tracing::info!("started for a command and not used any more"),
    }
    // flushOnQuit: `exit` and the buffered events, at most 1.5 s, before the services stop.
    envkit_core::app::analytics::flush_on_quit(&engine).await;
    tracing::info!("stopping services");
    noting.abort();
    let _ = noting.await;
    engine.forget_running();
    server.abort();
    envkit_core::api::mcp_setup::stop(&engine);
    envkit_core::ai::aiops::shutdown(&engine);
    envkit_core::sharing::share_local::shutdown(&engine).await;
    // Servers → Port forwarding: every tunnel stops (its listeners and connections) on quit.
    envkit_core::remote::ssh::tunnels::stop_all(engine.data.root()).await;
    // With a deadline: a unit that cannot take its Stop must not keep this process, and with
    // it the lock ("another envkitd already runs" at the next launch), alive for ever.
    let stuck = engine.supervisor.shutdown(SHUTDOWN_TIMEOUT).await;
    if !stuck.is_empty() {
        tracing::warn!("ended without a clean stop: {}", stuck.join(", "));
    }
    #[cfg(unix)]
    let _ = std::fs::remove_file(data.socket());
    drop(lock);
    Ok(())
}

#[cfg(unix)]
async fn terminated() {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut term) => {
            term.recv().await;
        }
        Err(_) => std::future::pending().await,
    }
}

/// Windows: Ctrl+Break, the console closing, or the session logging off / shutting down.
#[cfg(windows)]
async fn terminated() {
    use tokio::signal::windows;
    let (Ok(mut brk), Ok(mut close), Ok(mut shutdown)) = (windows::ctrl_break(), windows::ctrl_close(), windows::ctrl_shutdown()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = brk.recv() => {}
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
    }
}
