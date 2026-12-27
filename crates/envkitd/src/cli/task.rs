//! `envkit task [name] [--site <site>] [--yes]`: run a task from the site's envkit.json (#144) in
//! this terminal (src/cli/task-command.ts). Parsing, validation and the runner live in
//! `envkit_core::sites::project_tasks` (shared with the `run_project_task` tool); here Ctrl+C cancels.

use std::path::Path;
use std::time::Duration;

pub use envkit_core::sites::project_tasks::{load_tasks, resolve_task_cwd, RunResult, StepStatus, TaskInfo, CONFIG_FILE, DEFAULT_TIMEOUT, LOCAL_FILE};
use envkit_core::sites::project_tasks::CancelFuture;

fn ctrl_c() -> CancelFuture {
    Box::pin(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

/// Runs the commands in order; Ctrl+C cancels the running one and skips the rest.
pub async fn run_commands(commands: &[String], cwd: &Path, env: &[(String, String)], timeout: Duration, emit: &mut dyn FnMut(&str)) -> RunResult {
    envkit_core::sites::project_tasks::run_commands(commands, cwd, env, timeout, emit, &ctrl_c).await
}
