//! The Site detail page's own ops (Electron's envkit:projectConfig:*, envkit:sites:laravelDev /
//! setLaravelDev / setFrankenphpWorker / pickLogFile handlers in src/main/engine-bridge.ts, and
//! the fields of getSiteDetailByName in src/engine/orchestrator.ts the site status lacks).
//! Kept out of ops.rs so the registry's merges stay small: chained into `ops::all()` and
//! dispatched from one arm, like the MCP tools.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub const OPS: &[OpDef] = &[
    op("sites.detailExtra", "The Site detail fields the site list lacks (getSiteDetailByName): hasArtisan, envPath, laravelLogId/Path, queueWorkers, workersStatus, liveReloadAvailable, FrankenPHP worker state, frankenphpInstalled, redisEnabled", false, &["name"]),
    op("projectConfig.plan", "The envkit.json plan of a site against this machine (getProjectConfigPlan); read-only", false, &["name"]),
    op("projectConfig.apply", "Apply the selected envkit.json plan items (the default selection when items is absent); a process item that starts a command applies only when that exact command is in commands (the user confirmed it); {applied, errors, …} without the site list", true, &["name", "items:array?", "commands:array?"]),
    op("projectConfig.export", "Write the site's current setup to <root>/envkit.json (overwrite replaces an existing file, keeping its tasks and hooks): {path}", true, &["name", "overwrite:boolean?"]),
    op("projectConfig.openFile", "Open the site's envkit.json in the editor; refused when the project has none", true, &["name"]),
    op("projectConfig.runTask", "Run one envkit.json task after the user saw its commands (commands = that list; a changed file is refused); output chunks stream as progress", true, &["name", "task", "commands:array?", "opId?"]),
    op("projectConfig.cancelTask", "Cancel a running envkit.json task; false when it isn't running", true, &["name", "task"]),
    op("sites.laravelDev", "Laravel dev state of a Laravel site: {enabled, queue, vite, viteCommand}", false, &["name"]),
    op("sites.setLaravelDev", "Turn Laravel dev on or off: a queue:listen worker and a process running the package.json dev script, written as ordinary rows; {state, sites}", true, &["name", "enabled:boolean"]),
    op("sites.setFrankenphpWorker", "FrankenPHP worker mode for a PHP site (enabled, worker file, num threads; null clears file/num); saved whatever the web server is", true, &["name", "enabled:boolean?", "file:string|null?", "num:integer|null?"]),
    op("sites.logPathFromFile", "A file picked in a dialog as a custom log path relative to the site root; outside the project (also through a symlink) or not log-like is refused", false, &["name", "path"]),
];

pub fn is_op(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

fn failed(m: String) -> OpError {
    OpError::new("FAILED", m)
}

fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, OpError> {
    params.get(key).and_then(Value::as_str).ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {key:?}")))
}

pub async fn call(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    let site = || str_param(&params, "name");
    match name {
        "sites.detailExtra" => detail_extra(engine, site()?).map_err(failed),
        "projectConfig.plan" => Box::pin(engine.project_config_plan(site()?)).await.map_err(failed),
        "projectConfig.apply" => {
            let items = params.get("items").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect());
            // `commands`: the process commands the user saw in the plan and confirmed (#265).
            let commands: Vec<String> = params.get("commands").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let mut r = Box::pin(engine.apply_project_config(site()?, items, &commands)).await.map_err(failed)?;
            // Electron: the renderer reloads its own site list; don't ship every site back.
            if let Some(o) = r.as_object_mut() {
                o.remove("sites");
            }
            Ok(r)
        }
        "projectConfig.export" => engine.export_project_config(site()?, params.get("overwrite").and_then(Value::as_bool) == Some(true)).map_err(failed),
        "projectConfig.openFile" => {
            let file = site_root(engine, site()?).map_err(failed)?.join(crate::sites::project_tasks::CONFIG_FILE);
            if !file.exists() {
                return Err(failed("envkit.json is missing from this project.".into()));
            }
            crate::os::editor::open_file(&file).map(|_| Value::Null).map_err(failed)
        }
        "projectConfig.runTask" => {
            let commands: Vec<String> = params.get("commands").and_then(Value::as_array).map(|l| l.iter().map(|c| c.as_str().map(str::to_string).unwrap_or_else(|| c.to_string())).collect()).unwrap_or_default();
            Box::pin(engine.run_project_task(site()?, str_param(&params, "task")?, Some(&commands))).await.map_err(failed)
        }
        "projectConfig.cancelTask" => Ok(json!(engine.cancel_project_task(site()?, str_param(&params, "task")?))),
        "sites.laravelDev" => laravel_dev_state(engine, site()?).map_err(failed),
        "sites.setLaravelDev" => {
            let on = params.get("enabled").and_then(Value::as_bool) == Some(true);
            Box::pin(set_laravel_dev(engine, site()?, on)).await.map_err(failed)
        }
        "sites.setFrankenphpWorker" => {
            // Electron's handler: a boolean enabled, a string or null file, a number or null num;
            // anything else keeps the saved value.
            let patch = crate::services::frankenphp_worker::Patch {
                enabled: params.get("enabled").and_then(Value::as_bool),
                file: match params.get("file") {
                    Some(Value::Null) => Some(None),
                    Some(Value::String(f)) => Some(Some(f.clone())),
                    _ => None,
                },
                num: match params.get("num") {
                    Some(Value::Null) => Some(None),
                    Some(Value::Number(n)) => Some(n.as_f64()),
                    _ => None,
                },
            };
            Box::pin(engine.set_site_frankenphp_worker(site()?, patch)).await.map_err(failed)
        }
        "sites.logPathFromFile" => log_path_from_file(engine, site()?, str_param(&params, "path")?).map(Value::from).map_err(failed),
        _ => Err(OpError::new("UNKNOWN_OP", format!("{name} is registered but has no handler"))),
    }
}

fn find_site(engine: &Engine, name: &str) -> Result<crate::settings::config::Site, String> {
    engine.config.get().sites.iter().find(|s| s.name == name).cloned().ok_or_else(|| format!("Site not found: {name}"))
}

fn site_root(engine: &Engine, name: &str) -> Result<PathBuf, String> {
    Ok(find_site(engine, name)?.root)
}

/// getSiteDetailByName's fields beyond the site list's (getSiteDetail in site-commands.ts and
/// the orchestrator's additions). Not ported: `shareLinksNote` (sharing), answered null.
pub(crate) fn detail_extra(engine: &Engine, name: &str) -> Result<Value, String> {
    let cfg = engine.config.get();
    let site = cfg.sites.iter().find(|s| s.name == name).ok_or_else(|| format!("Site not found: {name}"))?;
    let laravel = site.framework() == "laravel";
    let app = if laravel { site.app_dir() } else { site.root.clone() };
    let env = app.join(".env");
    let franken = cfg.web_server == "frankenphp";
    let frankenphp_installed = engine.manifests.iter().find(|m| m.id == "frankenphp").and_then(|m| m.resolve_binary(&engine.data)).is_some_and(|b| b.is_file());
    let laravel_log = if laravel { crate::settings::log_paths::active_channel_file(&app.join("storage").join("logs"), "laravel") } else { None };
    Ok(json!({
        "hasArtisan": app.join("artisan").is_file(),
        "envPath": env.is_file().then(|| env.clone()),
        "laravelLogId": if laravel { engine.resolve_site_log(name)? } else { Value::Null },
        "laravelLogPath": laravel_log,
        "queueWorkers": site.queue_workers.iter().filter(|w| w.get("id").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) && w.get("label").and_then(Value::as_str).is_some_and(|s| !s.is_empty())).collect::<Vec<_>>(),
        "workersStatus": engine.workers_status(name),
        "liveReloadAvailable": crate::sites::live_reload::supported(site),
        "frankenphpWorker": site.frankenphp_worker,
        "frankenphpWorkerActive": franken && crate::services::frankenphp_worker::renderable(site).is_some(),
        "frankenphpWorkerError": crate::services::frankenphp_worker::suspension(site).filter(|_| franken),
        "frankenphpActive": franken,
        "frankenphpInstalled": frankenphp_installed,
        "redisEnabled": !cfg.services_off.contains(crate::settings::config::service_key("redis")),
        "xdebugBreakpoints": engine.xdebug_breakpoints_state(site),
        "shareLinksNote": Value::Null,
    }))
}

/// laravelDevInputs: the package.json `dev` script and the command that runs it with the
/// site's package manager (the Scripts section's own command).
fn laravel_dev_inputs(engine: &Engine, root: &Path) -> crate::sites::laravel_dev::Inputs {
    let read = crate::sites::site_scripts::read_package_scripts(root);
    let tool = crate::sites::site_scripts::resolve_script_tool(root, crate::sites::node_pin::site_dir(&engine.data, root).as_deref());
    crate::sites::laravel_dev::Inputs {
        has_dev_script: read.valid && read.scripts.iter().any(|(n, _)| n == "dev") && crate::sites::site_scripts::is_safe_script_name("dev"),
        vite_command: crate::sites::site_scripts::render_script_command(&tool, Some("dev"), false),
    }
}

fn laravel_site(engine: &Engine, name: &str) -> Result<crate::settings::config::Site, String> {
    let site = find_site(engine, name)?;
    if !site.is_laravel() {
        return Err("Laravel dev is only available for Laravel sites".into());
    }
    Ok(site)
}

fn laravel_dev_state(engine: &Engine, name: &str) -> Result<Value, String> {
    let site = laravel_site(engine, name)?;
    Ok(crate::sites::laravel_dev::state(&site.queue_workers, &site.processes, &laravel_dev_inputs(engine, &site.root)))
}

/// setSiteLaravelDev: the preset's rows through set_queue_workers / set_site_processes, so
/// waking and syncing run exactly as for a manual edit. The Sites list's one-off `dev` run is
/// stopped first: two Vite servers would fight over public/hot.
async fn set_laravel_dev(engine: &Engine, name: &str, enabled: bool) -> Result<Value, String> {
    let site = laravel_site(engine, name)?;
    let inputs = laravel_dev_inputs(engine, &site.root);
    let (workers, processes) = crate::sites::laravel_dev::patch(&site.queue_workers, &site.processes, &inputs, enabled);
    if enabled && inputs.has_dev_script && engine.stop_script_run(name, "dev") {
        engine.wait_script_run_exit(name, "dev", std::time::Duration::from_secs(5)).await;
    }
    Box::pin(engine.set_queue_workers(name, &workers)).await?;
    let sites = Box::pin(engine.set_site_processes(name, &processes)).await?;
    let after = find_site(engine, name).unwrap_or(site);
    Ok(json!({ "state": crate::sites::laravel_dev::state(&after.queue_workers, &after.processes, &inputs), "sites": sites }))
}

/// siteLogPathFromFile: the picked file relative to the site root (real paths, so a symlink
/// out of the project is caught), checked like a typed pattern.
fn log_path_from_file(engine: &Engine, name: &str, abs: &str) -> Result<String, String> {
    let root = site_root(engine, name)?;
    if root.as_os_str().is_empty() {
        return Err(format!("Site not found: {name}"));
    }
    let abs = PathBuf::from(abs);
    let (real_root, real_file) = match (std::fs::canonicalize(&root), std::fs::canonicalize(&abs)) {
        (Ok(r), Ok(f)) => (r, f),
        _ => (root.clone(), abs.clone()),
    };
    let outside = || "Pick a file inside the project folder — log paths are relative to the site root.".to_string();
    let rel = real_file.strip_prefix(&real_root).map_err(|_| outside())?;
    if rel.as_os_str().is_empty() {
        return Err(outside());
    }
    let pattern = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    if let Some(problem) = crate::settings::log_paths::problem(&pattern) {
        return Err(crate::settings::log_paths::message(problem));
    }
    Ok(pattern)
}
