//! Reaching the daemon. `envkit` is a client: the daemon owns the services, so a command that
//! changes them never runs the engine in this short-lived process (the rule behind
//! src/cli/app-delegate.ts). When no daemon answers, one is started detached (it outlives the
//! terminal) and the command goes through it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use envkit_core::DataDir;

use crate::client::Client;

/// Install/update downloads can take a while; everything else is bounded tighter.
pub const LONG_OP_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const OP_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The daemon binary: `$ENVKIT_DAEMON_BIN`, else `envkitd` next to this executable.
pub fn daemon_binary(override_: Option<&PathBuf>) -> PathBuf {
    if let Some(p) = override_ {
        return p.clone();
    }
    if let Some(p) = std::env::var_os("ENVKIT_DAEMON_BIN") {
        return PathBuf::from(p);
    }
    let name = format!("envkitd{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(&name))).unwrap_or_else(|| PathBuf::from(name))
}

/// Starts envkitd detached: own session (unix) or no console (Windows), output in `<data>/envkitd.out`.
fn spawn_daemon(data: &DataDir, bin: &PathBuf) -> Result<(), String> {
    use std::process::Stdio;
    data.ensure().map_err(|e| format!("{}: {e}", data.root().display()))?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(data.root().join("envkitd.out")).map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = envkit_core::base::process::std_command(bin);
    cmd.arg("--on-demand").env("ENVKIT_DATA_DIR", data.root()).stdin(Stdio::null()).stdout(log).stderr(err);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no memory of the forked child.
        unsafe {
            cmd.pre_exec(|| {
                nix::unistd::setsid().map(|_| ()).map_err(std::io::Error::from)
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW
        cmd.creation_flags(0x0000_0008 | 0x0000_0200 | 0x0800_0000);
        // `envkit status | findstr x`: our stdout is an inheritable pipe, and a daemon that got a
        // copy keeps it open for its whole life, so findstr never saw the end of the input.
        envkit_core::base::process::keep_std_handles_private();
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("could not start envkitd ({}): {e}", bin.display()))
}

pub struct Reached {
    pub client: Client,
    /// True when EnvKit was already running (false: this call started the daemon, or an earlier
    /// command did and EnvKit is still closed).
    pub was_running: bool,
}

/// Connects to the daemon, starting one when none answers. Only a connection that fails
/// BEFORE any op is sent falls back to starting; an op that fails afterwards is an error.
pub async fn reach(data: &DataDir, daemon_bin: Option<&PathBuf>) -> Result<Reached, String> {
    let socket = data.socket();
    if let Ok(client) = Client::connect(&socket, None).await {
        let answer = tokio::time::timeout(Duration::from_secs(5), client.call("version", serde_json::Value::Null)).await;
        let on_demand = matches!(answer, Ok(Ok(v)) if v["onDemand"] == true);
        return Ok(Reached { client, was_running: !on_demand });
    }
    spawn_daemon(data, &daemon_binary(daemon_bin))?;
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match Client::connect(&socket, None).await {
            Ok(client) => return Ok(Reached { client, was_running: false }),
            Err(e) if Instant::now() >= until => {
                return Err(format!("envkitd did not start for {} ({e}); see {}", data.root().display(), data.root().join("envkitd.out").display()));
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}
