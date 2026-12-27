//! The `envkit` command line: a 1:1 port of the Electron CLI (src/cli/): same commands, flags,
//! help, output lines, exit codes. It is a client of envkitd; see `conn`.

pub mod boost;
pub mod cmds;
pub mod conn;
pub mod fmt;
pub mod io;
pub mod proxy;
pub mod sites;
pub mod task;
pub mod spec;

use std::path::PathBuf;

use envkit_core::DataDir;

pub use io::{BufIo, Io, StdIo};

/// How a y/N question is answered.
pub enum Confirm {
    /// Ask on the terminal (stdin is one).
    Terminal,
    /// There is no terminal to ask on.
    NoTty,
    /// Canned answers, in order (tests).
    Scripted(Vec<String>),
}

/// Everything a command needs from its surroundings.
pub struct Ctx {
    pub data: DataDir,
    pub cwd: PathBuf,
    pub io: Box<dyn Io>,
    /// The envkitd to start when none runs (default: next to this executable).
    pub daemon_bin: Option<PathBuf>,
    pub confirm: Confirm,
}

impl Ctx {
    pub fn from_env() -> Self {
        use std::io::IsTerminal;
        let confirm = if std::io::stdin().is_terminal() { Confirm::Terminal } else { Confirm::NoTty };
        Self { data: DataDir::from_env(), cwd: std::env::current_dir().unwrap_or_default(), io: Box::new(StdIo), daemon_bin: None, confirm }
    }
}

/// Runs one invocation (argv without the program name) and returns the exit code.
pub async fn run(args: &[String], ctx: &mut Ctx) -> i32 {
    match spec::parse(args) {
        spec::Outcome::Exit { code, stdout, stderr } => {
            ctx.io.out(&stdout);
            ctx.io.err(&stderr);
            code
        }
        spec::Outcome::Run(p) => {
            // cli.run analytics: the top-level command only, queued for the daemon to send
            // (shared/cli-usage.ts); this process never talks to the stats backend.
            if let Some(top) = p.path.first() {
                envkit_core::app::telemetry::queue_cli_run(ctx.data.root(), top);
            }
            match cmds::run(&p, ctx).await {
                Ok(code) => code,
                // The top-level catch: the message, no stack, exit 1.
                Err(message) => {
                    ctx.io.error(&message);
                    1
                }
            }
        }
    }
}
