//! The commands. Each one is src/cli/index.ts's action for the same name; the ops it calls are
//! the Electron-named ones the daemon also serves (`start_service`, `add_site`, …), so the
//! sequence of calls matches what the Electron CLI sends to the app.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::conn::{self, LONG_OP_TIMEOUT, OP_TIMEOUT};
use super::boost;
use super::fmt;
use super::proxy;
use super::sites::{find_site_for_path, resolve_doctor_site, site_refs, SiteRef};
use super::spec::Parsed;
use super::Ctx;
use crate::client::Client;

/// Every installable service id (src/cli/index.ts SERVICE_ID_SET, same order). `adminer` can't be
/// installed any more, but the classic app may have left one here.
pub const SERVICE_IDS: &[&str] = &[
    "nginx", "apache", "caddy", "frankenphp", "php", "mysql", "postgres", "nodejs", "go", "bun", "deno", "rust", "redis", "memcached", "adminer", "phpmyadmin", "mailpit", "mongodb", "python", "minio",
    "mercure", "valkey", "typesense", "rustfs", "silo", "opensearch", "rabbitmq", "java", "tomcat",
];

pub fn parse_service_id(service: &str) -> Result<&str, String> {
    SERVICE_IDS.iter().find(|s| **s == service).copied().ok_or_else(|| format!("service must be one of: {}", SERVICE_IDS.join(", ")))
}

/// Every database of a server, one after the other. (A scheduled job is ended after an hour anyway.)
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(24 * 3600);

/// path.resolve: absolute, with `.` and `..` folded, symlinks untouched.
pub fn resolve_path(cwd: &Path, p: &str) -> PathBuf {
    let joined = if Path::new(p).is_absolute() { PathBuf::from(p) } else { cwd.join(p) };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Prints "still working in EnvKit" while a long operation runs in the daemon.
struct Heartbeat(Option<tokio::task::JoinHandle<()>>);

impl Heartbeat {
    fn start(ctx: &Ctx, every: Duration) -> Self {
        let log = ctx.io.shared_log();
        let started = Instant::now();
        Self(Some(tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.tick().await;
            loop {
                tick.tick().await;
                log(&format!("  still working in EnvKit ({}s)…", started.elapsed().as_secs_f64().round() as u64));
            }
        })))
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            h.abort();
        }
    }
}

/// One op, bounded by `timeout`; errors are the daemon's message.
pub async fn call(client: &Client, op: &str, params: Value, timeout: Duration) -> Result<Value, String> {
    match tokio::time::timeout(timeout, client.call(op, params)).await {
        Ok(r) => r.map_err(|e| e.message),
        Err(_) => Err(format!("EnvKit did not answer within {}s", timeout.as_secs())),
    }
}

/// A daemon for a command that reads or changes the stack, started when none runs.
pub(crate) async fn quiet(ctx: &Ctx) -> Result<Client, String> {
    Ok(conn::reach(&ctx.data, ctx.daemon_bin.as_ref()).await?.client)
}

/// `delegateToApp`: reach the daemon; if it was already running, say so ("… in EnvKit").
async fn delegated(ctx: &mut Ctx, what: &str, heartbeat: bool) -> Result<(Client, Option<Heartbeat>), String> {
    let r = conn::reach(&ctx.data, ctx.daemon_bin.as_ref()).await?;
    let mut hb = None;
    if r.was_running {
        ctx.io.log(&format!("{what} in EnvKit (the app owns the services)…"));
        if heartbeat {
            hb = Some(Heartbeat::start(ctx, Duration::from_secs(30)));
        }
    }
    Ok((r.client, hb))
}

/// Did a service that `envkit start` was asked for end in an error? `names` empty: all that are on.
/// Start answers with the status, not with an error; the exit code comes from here.
fn start_failed(names: &[String], status: &Value) -> bool {
    let off = |id: &str| status["servicesOff"].as_array().is_some_and(|a| a.iter().any(|o| o == id));
    status["services"].as_array().into_iter().flatten().filter(|s| s["installed"] == true && s["state"] == "failed").any(|s| {
        let id = s["id"].as_str().unwrap_or("");
        if names.is_empty() {
            s["enabled"] != false && !off(id)
        } else {
            names.iter().any(|n| envkit_core::api::mcp_tools::service_id(n) == id)
        }
    })
}

/// The services `envkit start` was asked for that aren't there. The list it prints only has
/// installed ones, so they vanished from the answer without a word.
fn not_installed(names: &[String], status: &Value) -> Vec<String> {
    let mut out = vec![];
    for n in names {
        let id = envkit_core::api::mcp_tools::service_id(n);
        if let Some(s) = status["services"].as_array().into_iter().flatten().find(|s| s["id"] == id && s["installed"] == false) {
            out.push(format!("{} is not installed. To get it: {}", s["label"].as_str().unwrap_or(id), envkit_core::sites::doctor::install_fix(n, None)));
        }
    }
    out
}

/// What `ca.untrust` could not remove: the system's store, the user's, a browser's (Linux).
fn untrust_failures(r: &Value) -> Vec<String> {
    let nss = r["nss"].as_array().into_iter().flatten();
    [&r["system"], &r["user"]].into_iter().chain(nss).filter(|s| s["ok"] == false).map(|s| s["error"].as_str().unwrap_or("no reason given").to_string()).collect()
}

fn print_services(ctx: &mut Ctx, status: &Value) {
    let lines = fmt::service_state_lines(status);
    if lines.is_empty() {
        return;
    }
    ctx.io.log("Services:");
    for l in lines {
        ctx.io.log(&l);
    }
}

fn print_bundled(ctx: &mut Ctx, list: &Value) {
    for l in fmt::bundled_lines(list) {
        ctx.io.log(&l);
    }
}

pub async fn run(p: &Parsed, ctx: &mut Ctx) -> Result<i32, String> {
    let arg = |i: usize| p.args.get(i).cloned().unwrap_or_default();
    match p.command().as_str() {
        "php" | "composer" | "artisan" => return Ok(proxy::run(ctx, &p.command(), &p.args).await),
        "doctor" => {
            let r = conn::reach(&ctx.data, ctx.daemon_bin.as_ref()).await?;
            let sites = site_refs(&call(&r.client, "list_sites", json!({}), OP_TIMEOUT).await?);
            let app = if r.was_running { "running" } else { "not-running" };
            let report = match resolve_doctor_site(p.args.first().map(String::as_str), &sites, &ctx.cwd) {
                Err(message) => build_report(
                    "site",
                    app,
                    vec![json!({
                        "id": "site.found", "status": "fail", "message": message,
                        "fix": "run it inside a site folder, name the site (envkit sites), or register the folder: envkit sites-link <path>"
                    })],
                    None,
                ),
                Ok(name) => {
                    let params = name.map(|n| json!({ "name": n })).unwrap_or_else(|| json!({}));
                    let mut report = call(&r.client, "doctor_site", params, Duration::from_secs(60)).await?;
                    report["app"] = json!(app);
                    ordered_report(&report)
                }
            };
            if p.flag("json") {
                ctx.io.log(&serde_json::to_string_pretty(&report).unwrap_or_default());
            } else {
                ctx.io.log(&fmt::doctor_text(&report, "envkit"));
            }
            let failed = report["checks"].as_array().is_some_and(|c| c.iter().any(|c| c["status"] == "fail"));
            return Ok(i32::from(failed));
        }
        "boost" => return Ok(run_boost(ctx, p).await),
        "task" => return Ok(run_task(ctx, p).await),
        "init" => {
            ctx.data.ensure().map_err(|e| format!("{}: {e}", ctx.data.root().display()))?;
            let (root, cfg) = (ctx.data.root().display().to_string(), ctx.data.config_file().display().to_string());
            ctx.io.log(&format!("Initialized at {root}"));
            ctx.io.log(&format!("Config: {cfg}"));
            print_status(ctx).await?;
        }
        "status" => print_status(ctx).await?,
        "sites" => {
            let client = quiet(ctx).await?;
            let sites = call(&client, "list_sites", json!({}), OP_TIMEOUT).await?;
            if sites.as_array().is_none_or(|s| s.is_empty()) {
                ctx.io.log("No sites. Run: envkit sites-link <path> or envkit sites-new <name>");
            }
            for l in fmt::sites_lines(&sites) {
                ctx.io.log(&l);
            }
        }
        "sites-link" => {
            // The daemon resolves paths against ITS cwd: send an absolute one.
            let abs = resolve_path(&ctx.cwd, &arg(0));
            let abs_s = abs.display().to_string();
            let (client, _hb) = delegated(ctx, &format!("Linking {abs_s}"), false).await?;
            let mut params = json!({ "path": abs_s });
            if let Some(n) = p.value("name") {
                params["name"] = json!(n);
            }
            let sites = call(&client, "add_site", params, OP_TIMEOUT).await?;
            let list = sites.as_array().cloned().unwrap_or_default();
            let added = list.iter().find(|s| s["root"].as_str().is_some_and(|r| resolve_path(&ctx.cwd, r).display().to_string().to_lowercase() == abs_s.to_lowercase())).or(list.last());
            let host = added.and_then(|s| s["hostname"].as_str()).map(str::to_string).unwrap_or_else(|| arg(0));
            ctx.io.log(&format!("Linked: {host}"));
        }
        "sites-remove" => {
            let name = arg(0);
            let (client, _hb) = delegated(ctx, &format!("Removing site {name}"), false).await?;
            // The daemon takes a site that is already gone as done (the app's retry); typed
            // here, an unknown name is still a mistake worth saying.
            let sites = call(&client, "list_sites", json!({}), OP_TIMEOUT).await?;
            let known = sites.as_array().is_some_and(|l| l.iter().any(|s| s["name"].as_str() == Some(name.as_str()) || s["hostname"].as_str().is_some_and(|h| h.eq_ignore_ascii_case(&name))));
            if !known {
                return Err(format!("no site named {name:?}"));
            }
            call(&client, "remove_site", json!({ "name": name }), OP_TIMEOUT).await?;
            ctx.io.log(&format!("Removed site: {name}"));
        }
        "sites-new" => {
            let name = arg(0);
            let (client, _hb) = delegated(ctx, &format!("Creating Laravel project {name}"), true).await?;
            call(&client, "create_laravel_site", json!({ "name": name }), LONG_OP_TIMEOUT).await?;
            ctx.io.log(&format!("Created Laravel project: {name}"));
        }
        "apply" => {
            let (client, _hb) = delegated(ctx, "Applying configuration", false).await?;
            call(&client, "apply", json!({}), OP_TIMEOUT).await?;
            ctx.io.log("Applied configuration.");
        }
        "start" | "stop" => {
            let start = p.command() == "start";
            let names = &p.args;
            let what = match (names.is_empty(), start) {
                (true, true) => "Starting all services".to_string(),
                (true, false) => "Stopping all services".to_string(),
                (false, true) => format!("Starting {}", names.join(", ")),
                (false, false) => format!("Stopping {}", names.join(", ")),
            };
            let (client, _hb) = delegated(ctx, &what, false).await?;
            let result = if names.is_empty() {
                call(&client, if start { "start_all" } else { "stop_all" }, json!({}), OP_TIMEOUT).await?
            } else {
                // Each named service in turn; failures are collected and reported together.
                let (mut last, mut errors) = (Value::Null, vec![]);
                for n in names {
                    match call(&client, if start { "start_service" } else { "stop_service" }, json!({ "name": n }), OP_TIMEOUT).await {
                        Ok(v) => last = v,
                        Err(e) => errors.push(e),
                    }
                }
                if !errors.is_empty() {
                    return Err(errors.join("\n\n"));
                }
                last
            };
            print_services(ctx, &result);
            if start {
                let missing = not_installed(names, &result);
                if !missing.is_empty() {
                    return Err(missing.join("\n"));
                }
                if start_failed(names, &result) {
                    return Ok(1);
                }
            }
        }
        "install" | "update" => {
            let (service, version) = (arg(0), arg(1));
            let id = parse_service_id(&service)?.to_string();
            let installing = p.command() == "install";
            let what = if installing { format!("Installing {id} {version}") } else { format!("Updating {id} to {version}") };
            let (client, _hb) = delegated(ctx, &what, true).await?;
            let mut list = call(&client, "install_service", json!({ "id": id, "version": version }), LONG_OP_TIMEOUT).await?;
            if installing {
                ctx.io.log("Installed.");
                // Installed next to the active version, which stays the default.
                if let Some(note) = list.get("note").and_then(Value::as_str) {
                    ctx.io.log(note);
                    list = list["services"].take();
                }
            } else {
                // An update replaces the active version with the new one.
                list = call(&client, "set_active_version", json!({ "id": id, "version": version }), OP_TIMEOUT).await?;
                ctx.io.log("Updated.");
            }
            print_bundled(ctx, &list);
        }
        "activate" => {
            let (service, version) = (arg(0), arg(1));
            let id = parse_service_id(&service)?.to_string();
            let (client, _hb) = delegated(ctx, &format!("Switching {id} to {version}"), false).await?;
            let list = call(&client, "set_active_version", json!({ "id": id, "version": version }), OP_TIMEOUT).await?;
            ctx.io.log(&format!("{id} {version} is now active."));
            print_bundled(ctx, &list);
        }
        "uninstall" => {
            let id = parse_service_id(&arg(0))?.to_string();
            let version = p.args.get(1).cloned();
            let what = match &version {
                Some(v) => format!("Uninstalling {id} {v}"),
                None => format!("Uninstalling {id}"),
            };
            let (client, _hb) = delegated(ctx, &what, false).await?;
            let params = match &version {
                Some(v) => json!({ "id": id, "version": v }),
                None => json!({ "id": id }),
            };
            let mut list = call(&client, "uninstall_service", params, LONG_OP_TIMEOUT).await?;
            ctx.io.log("Uninstalled.");
            // A database's data folder is kept aside, never deleted: say where it went. Another
            // version that took over (and that its data is its own), or none active now: say so.
            if list.get("services").is_some() {
                if let Some(kept) = list.get("dataKept").and_then(Value::as_str) {
                    ctx.io.log(&format!("Its data was kept: moved to {kept}"));
                }
                if let Some(v) = list.get("activated").and_then(Value::as_str) {
                    ctx.io.log(&format!("Active now: {id} {v}"));
                }
                let takeover = list.get("takeover").and_then(Value::as_str).filter(|t| !t.trim().is_empty());
                let note = takeover.or_else(|| list.get("note").and_then(Value::as_str).filter(|n| !n.trim().is_empty() && list.get("dataKept").is_none_or(Value::is_null)));
                if let Some(n) = note {
                    ctx.io.log(n);
                }
                list = list["services"].take();
            }
            print_bundled(ctx, &list);
        }
        "services" | "catalog-refresh" => {
            // The catalog is part of this build: there is no upstream to fetch, so a refresh lists it.
            let client = quiet(ctx).await?;
            let list = call(&client, "list_services", json!({}), OP_TIMEOUT).await?;
            for l in fmt::bundled_catalog_lines(&list) {
                ctx.io.log(&l);
            }
        }
        "snapshot" => {
            let engine = arg(0);
            if !matches!(engine.as_str(), "mysql" | "mariadb" | "postgres") {
                return Err("engine must be one of: mysql, postgres".into());
            }
            let keep = match p.value("keep").map(|k| k.trim().parse::<u32>()) {
                None => None,
                Some(Ok(n)) if n > 0 => Some(n),
                Some(_) => return Err("--keep must be a whole number, 1 or more".into()),
            };
            // (An unset variable in a script must not mean the main server.)
            if p.value("instance").is_some_and(|v| v.trim().is_empty()) {
                return Err("--instance must name a version, for example 8.4.3".into());
            }
            let job = std::env::var("ENVKIT_CRON_JOB").ok();
            let label = if engine == "postgres" { "PostgreSQL" } else { "MySQL/MariaDB" };
            let (client, _hb) = delegated(ctx, &format!("Taking a snapshot of every {label} database"), true).await?;
            let r = call(&client, "db.snapshotAll", json!({ "engine": engine, "instance": p.value("instance"), "keep": keep, "job": job }), SNAPSHOT_TIMEOUT).await?;
            let server = r["server"].as_str().unwrap_or(&engine);
            let (done, failed) = (r["done"].as_array().map(Vec::as_slice).unwrap_or_default(), r["failed"].as_array().map(Vec::as_slice).unwrap_or_default());
            for name in done.iter().filter_map(Value::as_str) {
                ctx.io.log(&format!("{name}: snapshot taken ({server})"));
            }
            if done.is_empty() && failed.is_empty() {
                ctx.io.log(&format!("There are no databases on {server}."));
            }
            if let Some(n) = r["deleted"].as_u64().filter(|n| *n > 0) {
                ctx.io.log(&format!("Old snapshots deleted: {n}"));
            }
            for f in failed {
                ctx.io.error(&format!("{}: {}", f["name"].as_str().unwrap_or_default(), f["error"].as_str().unwrap_or_default()));
            }
            return Ok(i32::from(!failed.is_empty()));
        }
        "sleep" => {
            let site = arg(0);
            let client = quiet(ctx).await?;
            return Ok(match call(&client, "sleep_site", json!({ "name": site }), Duration::from_secs(120)).await {
                Ok(_) => {
                    ctx.io.log(&format!("{site} is asleep."));
                    0
                }
                Err(e) => {
                    ctx.io.error(&e);
                    1
                }
            });
        }
        "wake" => {
            let site = arg(0);
            // Number(--for): junk is NaN, which JSON turns into null (no duration).
            let minutes: Option<f64> = p.value("for").map(|v| if v.trim().is_empty() { 0.0 } else { v.trim().parse::<f64>().unwrap_or(f64::NAN) });
            let client = quiet(ctx).await?;
            let mut params = json!({ "name": site });
            if let Some(m) = minutes.filter(|m| !m.is_nan()) {
                params["minutes"] = if m.fract() == 0.0 { json!(m as i64) } else { json!(m) };
            }
            return Ok(match call(&client, "wake_site", params, Duration::from_secs(120)).await {
                Ok(_) => {
                    let label = |m: f64| if m.is_nan() { "NaN".to_string() } else { format!("{m}") };
                    ctx.io.log(&match minutes {
                        None => format!("{site} is awake."),
                        Some(m) => format!("{site} is awake for {} minutes.", label(m)),
                    });
                    0
                }
                Err(e) => {
                    ctx.io.error(&e);
                    1
                }
            });
        }
        "ports enable-low" => {
            if !cfg!(target_os = "linux") {
                ctx.io.log("Nothing to do: on this system ports 80 and 443 need no permission.");
                return Ok(0);
            }
            let (client, _hb) = delegated(ctx, "Allowing ports below 1024", false).await?;
            call(&client, "ports.enableLow", json!({}), LONG_OP_TIMEOUT).await?;
            ctx.io.log("nginx can use ports 80 and 443 now. Start it with: envkit start nginx");
        }
        "ca untrust" => {
            let (client, _hb) = delegated(ctx, "Removing the local certificate", false).await?;
            let failed = untrust_failures(&call(&client, "ca.untrust", json!({}), LONG_OP_TIMEOUT).await?);
            if !failed.is_empty() {
                for why in failed {
                    ctx.io.error(&format!("The local certificate was not removed: {why}"));
                }
                return Ok(1);
            }
            ctx.io.log("EnvKit's local certificate is not trusted on this computer any more. Restart your browser. To trust it again: EnvKit → Settings → HTTPS.");
        }
        "logs list" => {
            let client = quiet(ctx).await?;
            let rows = call(&client, "list_logs", json!({}), OP_TIMEOUT).await?;
            let rows = rows.as_array().cloned().unwrap_or_default();
            if rows.is_empty() {
                ctx.io.log("No log sources yet. Apply config and start services.");
            }
            for r in &rows {
                let id = r["name"].as_str().unwrap_or("");
                ctx.io.log(&format!("{id}\t{}", r["label"].as_str().unwrap_or(id)));
            }
        }
        "logs tail" => {
            let client = quiet(ctx).await?;
            let lines = p.value("lines").and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite()).unwrap_or(50.0) as i64;
            let tail = call(&client, "tail_log", json!({ "id": arg(0), "lines": lines.max(0) }), OP_TIMEOUT).await?;
            for l in tail["lines"].as_array().into_iter().flatten() {
                ctx.io.log(l.as_str().unwrap_or(""));
            }
        }
        "logs search" => {
            let client = quiet(ctx).await?;
            let max = p.value("max").and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite()).unwrap_or(200.0) as i64;
            let r = call(
                &client,
                "logs.searchFiles",
                json!({ "names": p.args[1..], "query": arg(0), "regex": p.flag("regex"), "caseSensitive": p.flag("case-sensitive"), "maxResults": max }),
                OP_TIMEOUT,
            )
            .await?;
            let hits = r["hits"].as_array().cloned().unwrap_or_default();
            for h in &hits {
                let text = h["text"].as_str().unwrap_or("");
                ctx.io.log(&format!("{}:{} @{}\n{}\n", h["id"].as_str().unwrap_or(""), h["line"], h["offset"], text));
            }
            let note = if r["truncated"] == true {
                " (stopped at the limit; narrow the search)"
            } else if r["cancelled"] == true {
                " (stopped early)"
            } else {
                ""
            };
            ctx.io.error(&format!("{} match(es) in {} bytes{note}", hits.len(), r["scannedBytes"].as_u64().unwrap_or(0)));
        }
        other => return Err(format!("{other}: not available in this build yet")),
    }
    Ok(0)
}

async fn print_status(ctx: &mut Ctx) -> Result<(), String> {
    let client = quiet(ctx).await?;
    let st = call(&client, "status", json!({}), OP_TIMEOUT).await?;
    for l in fmt::status_lines(&st) {
        ctx.io.log(&l);
    }
    Ok(())
}

#[allow(dead_code)]
fn _assert_send(_: Arc<dyn Fn(&str) + Send + Sync>) {}

/// buildDoctorReport, with the keys in the order Electron emits them.
fn build_report(scope: &str, app: &str, checks: Vec<Value>, site: Option<Value>) -> Value {
    let mut summary = serde_json::Map::new();
    for k in ["ok", "warn", "fail", "skipped"] {
        summary.insert(k.into(), json!(checks.iter().filter(|c| c["status"] == k).count()));
    }
    let ok = summary["fail"] == 0;
    let mut r = serde_json::Map::new();
    r.insert("scope".into(), json!(scope));
    if let Some(s) = site {
        r.insert("site".into(), s);
    }
    r.insert("app".into(), json!(app));
    r.insert("checks".into(), json!(checks));
    r.insert("summary".into(), Value::Object(summary));
    r.insert("ok".into(), json!(ok));
    Value::Object(r)
}

/// The engine's report with Electron's key order (scope, site, app, checks, summary, ok).
fn ordered_report(report: &Value) -> Value {
    let checks = report["checks"].as_array().cloned().unwrap_or_default();
    build_report(report["scope"].as_str().unwrap_or("stack"), report["app"].as_str().unwrap_or("running"), checks, report.get("site").filter(|s| s.is_object()).cloned())
}

async fn run_boost(ctx: &mut Ctx, p: &Parsed) -> i32 {
    let go = async {
        let client = quiet(ctx).await?;
        let list = call(&client, "list_sites", json!({}), OP_TIMEOUT).await?;
        let refs: Vec<SiteRef> = site_refs(&list);
        let name = match p.args.first() {
            Some(n) => refs.iter().find(|s| &s.name == n).map(|s| s.name.clone()),
            None => find_site_for_path(&refs, &ctx.cwd).map(|s| s.name.clone()),
        };
        let Some(name) = name else {
            return Ok(Err(match p.args.first() {
                Some(n) => format!("Site not found: {n}"),
                None => "No registered site contains the current directory — pass a site name.".to_string(),
            }));
        };
        let site = list.as_array().and_then(|l| l.iter().find(|s| s["name"] == name.as_str())).cloned().unwrap_or(Value::Null);
        let root = std::path::PathBuf::from(site["root"].as_str().unwrap_or(""));
        let written = match boost::write_guideline(&root, site["framework"].as_str().unwrap_or(""), p.flag("overwrite")) {
            Ok(w) => w,
            Err(e) => return Ok(Err(e)),
        };
        let verb = match written.file {
            boost::FileChange::Created => "Wrote",
            boost::FileChange::Updated => "Updated",
            boost::FileChange::Unchanged => "Up to date:",
        };
        ctx.io.log(&format!("{verb} {} (v{})", written.path.display(), written.version));
        let command = format!("php artisan {}", boost::UPDATE_ARGS.join(" "));
        ctx.io.log(&format!("$ {command}"));
        match call(&client, "sites.artisan", json!({ "name": name, "args": boost::UPDATE_ARGS }), LONG_OP_TIMEOUT).await {
            Ok(out) => {
                ctx.io.log(out.as_str().unwrap_or(""));
                Ok::<_, String>(Ok(()))
            }
            Err(output) => {
                ctx.io.error(&output);
                ctx.io.error("boost:update failed; the guideline file was kept.");
                Ok(Err(String::new()))
            }
        }
    };
    match go.await {
        Ok(Ok(())) => 0,
        Ok(Err(message)) => {
            if !message.is_empty() {
                ctx.io.error(&message);
            }
            1
        }
        Err(message) => {
            ctx.io.error(&message);
            1
        }
    }
}

/// y/N question: None when there is no terminal to ask on.
fn ask(ctx: &mut Ctx, question: &str) -> Option<bool> {
    let answer = match &mut ctx.confirm {
        super::Confirm::NoTty => return None,
        super::Confirm::Scripted(answers) => {
            if answers.is_empty() {
                return None;
            }
            answers.remove(0)
        }
        super::Confirm::Terminal => {
            ctx.io.out(question);
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).ok()?;
            line
        }
    };
    let a = answer.trim().to_lowercase();
    Some(a == "y" || a == "yes")
}

async fn run_task(ctx: &mut Ctx, p: &Parsed) -> i32 {
    use super::task;
    let client = match quiet(ctx).await {
        Ok(c) => c,
        Err(e) => {
            ctx.io.error(&e);
            return 1;
        }
    };
    let list = match call(&client, "list_sites", json!({}), OP_TIMEOUT).await {
        Ok(l) => l,
        Err(e) => {
            ctx.io.error(&e);
            return 1;
        }
    };
    let refs = site_refs(&list);
    let site = match resolve_doctor_site(Some(p.value("site").unwrap_or(".")), &refs, &ctx.cwd) {
        Ok(Some(name)) => name,
        Ok(None) => {
            ctx.io.error("No site. Run it inside a site folder or pass --site <name> (envkit sites).");
            return 1;
        }
        Err(e) => {
            ctx.io.error(&format!("{e} Run it inside a site folder or pass --site <name> (envkit sites)."));
            return 1;
        }
    };
    let Some(found) = list.as_array().and_then(|l| l.iter().find(|s| s["name"] == site.as_str())).cloned() else {
        ctx.io.error(&format!("Site not found: {site}"));
        return 1;
    };
    let root = std::path::PathBuf::from(found["root"].as_str().unwrap_or(""));
    let tasks = match task::load_tasks(&root) {
        Ok(t) => t,
        Err(e) => {
            ctx.io.error(&e);
            return 1;
        }
    };

    let Some(name) = p.args.first() else {
        if tasks.is_empty() {
            ctx.io.log(&format!("{site}: envkit.json defines no tasks."));
            return 0;
        }
        ctx.io.log(&format!("Tasks in {site}'s envkit.json (run one with: envkit task <name>):"));
        for t in &tasks {
            let hint = if t.hooks.iter().any(|h| h == "post-setup") { " [suggested after setup]" } else { "" };
            let desc = t.description.as_ref().map(|d| format!(" — {d}")).unwrap_or_default();
            ctx.io.log(&format!("  {}{desc}{hint}", t.name));
            for c in &t.commands {
                ctx.io.log(&format!("      $ {c}"));
            }
        }
        return 0;
    };
    let Some(task) = tasks.iter().find(|t| &t.name == name) else {
        ctx.io.error(&if tasks.is_empty() {
            format!("{site}: envkit.json defines no tasks.")
        } else {
            format!("envkit.json has no task named \"{name}\" (tasks: {})", tasks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", "))
        });
        return 1;
    };
    let desc = task.description.as_ref().map(|d| format!(" — {d}")).unwrap_or_default();
    ctx.io.log(&format!("Task \"{}\"{desc}", task.name));
    let folder = match &task.cwd {
        Some(c) => format!("{}/{c}", root.display()),
        None => root.display().to_string(),
    };
    ctx.io.log(&format!("  folder:  {folder}"));
    ctx.io.log(&format!("  timeout: {}s per command; stops at the first failing command", task.timeout));
    ctx.io.log("  commands:");
    for (i, c) in task.commands.iter().enumerate() {
        ctx.io.log(&format!("    {}. {c}", i + 1));
    }
    if !p.flag("yes") {
        match ask(ctx, "Run these commands? [y/N] ") {
            None => {
                ctx.io.error("No terminal to confirm on. Review the commands above and pass --yes to run them.");
                return 1;
            }
            Some(false) => {
                ctx.io.log("Not run.");
                return 1;
            }
            Some(true) => {}
        }
    }

    if found["framework"] == "proxy" {
        ctx.io.error("Tasks are not available for proxy sites.");
        return 1;
    }
    let cwd = match task::resolve_task_cwd(&root, task.cwd.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            ctx.io.error(&e);
            return 1;
        }
    };
    // The site's PHP first on PATH (the cron/terminal environment).
    let mut env: Vec<(String, String)> = vec![];
    if let Ok(v) = call(&client, "cli.phpEnv", json!({ "path": root.display().to_string() }), OP_TIMEOUT).await {
        if let Some(dir) = v["php"].as_str().and_then(|p| Path::new(p).parent()) {
            let mut paths = vec![dir.to_path_buf()];
            paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
            if let Ok(joined) = std::env::join_paths(paths) {
                env.push(("PATH".into(), joined.to_string_lossy().into_owned()));
            }
        }
        if let Some(dir) = v["ini"].as_str().and_then(|p| Path::new(p).parent()) {
            env.push(("PHPRC".into(), dir.display().to_string()));
        }
    }
    let result = {
        // Live: each chunk goes to the terminal as it arrives.
        let mut sink = |c: &str| ctx.io.out(c);
        task::run_commands(&task.commands, &cwd, &env, Duration::from_secs(task.timeout), &mut sink).await
    };
    if result.ok {
        ctx.io.log(&format!("\nTask \"{}\" finished.", task.name));
    } else if result.cancelled {
        ctx.io.error(&format!("\nTask \"{}\" was cancelled.", task.name));
    } else {
        ctx.io.error(&format!("\nTask \"{}\" failed.", task.name));
    }
    i32::from(!result.ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    // As with nginx on 80/443 on Linux without permission.
    #[test]
    fn start_fails_when_the_service_did_not_start() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let st = json!({ "servicesOff": ["redis"], "services": [
            { "id": "nginx", "installed": true, "state": "failed" },
            { "id": "mariadb", "installed": true, "state": "running" },
            { "id": "redis", "installed": true, "state": "failed" },
        ] });
        assert!(start_failed(&names(&["php", "nginx"]), &st));
        assert!(!start_failed(&names(&["mysql"]), &st), "an older error of another service doesn't count");
        assert!(start_failed(&[], &st));
        let off = json!({ "servicesOff": ["redis"], "services": [{ "id": "redis", "installed": true, "state": "failed" }] });
        assert!(!start_failed(&[], &off), "a service that is off isn't started by start all");
    }

    #[test]
    fn start_says_when_a_service_is_not_installed() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let st = json!({ "services": [
            { "id": "mailpit", "label": "Mailpit", "installed": false, "state": "failed" },
            { "id": "mariadb", "label": "MariaDB", "installed": true, "state": "running" },
        ] });
        assert_eq!(not_installed(&names(&["mailpit", "mysql"]), &st), vec!["Mailpit is not installed. To get it: envkit install mailpit <version> (versions: envkit services)"]);
        assert!(not_installed(&names(&["mysql"]), &st).is_empty());
        assert!(not_installed(&[], &st).is_empty(), "start all starts what is there");
    }

    #[test]
    fn ca_untrust_says_which_store_kept_the_certificate() {
        let ok = json!({ "ok": true, "error": null });
        assert!(untrust_failures(&json!({ "system": ok, "nss": [ok] })).is_empty());
        assert!(untrust_failures(&json!({ "system": ok, "user": null })).is_empty(), "Windows: it was not in the user's store");
        let declined = json!({ "system": { "ok": false, "error": "declined" }, "nss": [ok, { "ok": false, "error": "locked" }] });
        assert_eq!(untrust_failures(&declined), ["declined", "locked"]);
    }

    #[test]
    fn every_service_id_can_be_installed() {
        let catalog = envkit_core::services::installer::catalog();
        let gone: Vec<&str> = SERVICE_IDS.iter().copied().filter(|id| *id != "adminer" && !catalog.iter().any(|a| a.id == *id)).collect();
        assert!(gone.is_empty(), "not in the catalog: {gone:?}");
        assert!(parse_service_id("meilisearch").is_err());
    }
}
