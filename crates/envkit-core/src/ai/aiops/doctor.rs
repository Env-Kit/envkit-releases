//! Doctor (Electron's ai-ops/capabilities/doctor.ts + doctor-rules.ts + project-checks.ts): find
//! out why a site is broken. Environment problems (a stopped service, missing dependencies, no
//! APP_KEY) are reported with one-click fixes; code errors go to the agent in a sandbox, and the
//! fix is verified by serving the fixed copy (PHP's built-in server) or building it (Node).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value;

use super::{commit_and_diff, fix_prereqs, open_sandbox, run_fix_agent, runner, Ctx, Finding, RunAction, Stop, AGENT_RULES};

pub struct ServiceState {
    pub id: String,
    pub label: String,
    pub running: bool,
}

pub struct LogTail {
    pub label: String,
    pub lines: Vec<String>,
}

#[derive(Default, Clone, Copy)]
pub struct Checks {
    pub vendor_missing: bool,
    pub env_missing: bool,
    pub app_key_missing: bool,
    pub node_modules_missing: bool,
}

pub struct Http {
    pub status: u16,
    pub body: String,
    pub error: Option<String>,
    /// Where a redirect points.
    pub location: Option<String>,
    /// The answer set a cookie (a page can redirect to itself once for that).
    pub sets_cookie: bool,
}

pub struct Input<'a> {
    pub pack: &'a str,
    pub roots: Vec<String>,
    pub http: &'a Http,
    pub services: Vec<ServiceState>,
    pub logs: Vec<LogTail>,
    pub app_dir: Option<String>,
    pub checks: Checks,
}

#[derive(Debug, PartialEq)]
pub struct Diagnosis {
    pub kind: &'static str,
    pub findings: Vec<Finding>,
    pub actions: Vec<RunAction>,
    pub error: Option<String>,
    pub file: Option<String>,
}

/// PROJECT_RULES in PROJECT_RULE_ORDER: (target, problem, advice).
const RULES: [(&str, &str, &str); 4] = [
    ("vendor/", "Composer dependencies are not installed.", "Run `composer install` in the project."),
    (".env", "The project has no .env file.", "Copy .env.example to .env and fill it in."),
    ("APP_KEY", "APP_KEY is empty.", "Run `php artisan key:generate`."),
    ("node_modules/", "Node dependencies are not installed.", "Run `npm install` in the project."),
];

fn re(p: &str) -> Option<Regex> {
    Regex::new(p).ok()
}

/// Pull "<message> … at|in <file>:<line>" out of a log or error page line.
pub fn extract_error(line: &str) -> Option<(String, Option<String>, Option<u32>)> {
    let text = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    let loc = re(r#"(?:\bat|\bin) ((?:[A-Za-z]:)?[^\s:()"]+\.(?:php|js|mjs|cjs|ts|tsx|jsx|vue)):(\d+)"#)
        .and_then(|r| r.captures(&text).map(|c| (c[1].to_string(), c[2].to_string())))
        .or_else(|| re(r#"\(((?:[A-Za-z]:)?[^\s:()"]+\.(?:js|mjs|cjs|ts|tsx|jsx|vue)):(\d+)(?::\d+)?\)"#).and_then(|r| r.captures(&text).map(|c| (c[1].to_string(), c[2].to_string()))));
    let mut message = text.clone();
    if let Some(c) = re(r#"\.(?:ERROR|CRITICAL|EMERGENCY|ALERT): (.+?)(?: \{"(?:exception|userId)"|$)"#).and_then(|r| r.captures(&text)) {
        message = c[1].to_string();
    }
    if let Some(c) = re(r"PHP (?:Fatal error|Parse error|Warning|Notice|Deprecated):\s+(.+?)(?: in /| in [A-Za-z]:\\|$)").and_then(|r| r.captures(&text)) {
        message = c[1].to_string();
    }
    let message: String = message.chars().take(400).collect();
    Some((message, loc.as_ref().map(|l| l.0.clone()), loc.and_then(|l| l.1.parse().ok())))
}

const ERROR_LINE: &str = r"(?i)\.(ERROR|CRITICAL|EMERGENCY|ALERT):|PHP (Fatal|Parse) error|Uncaught|Error: |Module not found|Cannot find module|TypeError|ReferenceError|SyntaxError|failed to compile";

/// The newest error-looking line across all tails.
pub fn latest_error(logs: &[LogTail]) -> Option<(String, String)> {
    let r = re(ERROR_LINE)?;
    logs.iter().find_map(|log| log.lines.iter().rev().find(|l| r.is_match(l)).map(|l| (log.label.clone(), l.clone())))
}

/// `file` relative to the project (any of its root spellings), or None (also inside vendor/…).
pub fn relative_to_project(roots: &[String], file: Option<&str>) -> Option<String> {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_string();
    let f = norm(file?);
    for root in roots {
        let r = norm(root);
        let Some(rel) = f.strip_prefix(&format!("{r}/")) else { continue };
        if ["vendor/", "node_modules/", "wp-includes/", "wp-admin/"].iter().any(|p| rel.starts_with(p)) {
            return None;
        }
        return Some(rel.to_string());
    }
    None
}

fn strip_tags(s: &str) -> String {
    re(r"<[^>]+>").map(|r| r.replace_all(s, " ").into_owned()).unwrap_or_else(|| s.to_string())
}

pub fn diagnose(input: &Input) -> Diagnosis {
    let mut findings = vec![];
    let mut actions = vec![];
    let http_ok = (200..400).contains(&input.http.status);
    for svc in input.services.iter().filter(|s| !s.running) {
        findings.push(Finding { kind: "env".into(), target: svc.label.clone(), message: format!("{} isn't running.", svc.label), ..Default::default() });
        actions.push(RunAction { id: format!("start:{}", svc.id), label: format!("Start {}", svc.label), kind: "start-service".into(), service: svc.id.clone() });
    }
    let c = input.checks;
    for (i, on) in [c.vendor_missing, c.env_missing, c.app_key_missing, c.node_modules_missing].into_iter().enumerate() {
        if !on {
            continue;
        }
        let (target, problem, advice) = RULES[i];
        let in_app = input.app_dir.is_some() && i != 2;
        findings.push(Finding {
            kind: "env".into(),
            target: if in_app { format!("{}/{target}", input.app_dir.as_deref().unwrap_or("")) } else { target.into() },
            message: format!("{problem} {advice}{}", input.app_dir.as_ref().map(|d| format!(" The Laravel app is in {d}/.")).unwrap_or_default()),
            ..Default::default()
        });
    }
    let body_err = if http_ok { None } else { extract_error(&strip_tags(&input.http.body.chars().take(4000).collect::<String>())) };
    let log_err = latest_error(&input.logs);
    let parsed_log = log_err.as_ref().and_then(|(_, l)| extract_error(l));
    let db_down = re(r"(?i)SQLSTATE\[HY000\] \[2002\]|Connection refused|Error establishing a database connection|could not connect to server|ECONNREFUSED 127\.0\.0\.1:(3306|5432)")
        .map(|r| r.is_match(&input.http.body) || log_err.as_ref().is_some_and(|(_, l)| r.is_match(l)))
        .unwrap_or(false);
    let db_finding = re(r"(?i)mysql|maria|postgres").map(|r| findings.iter().any(|f| r.is_match(&f.target))).unwrap_or(false);
    if db_down && !db_finding {
        findings.push(Finding { kind: "env".into(), target: "Database".into(), message: "The site can't reach its database. Check the DB settings in .env / wp-config.php.".into(), ..Default::default() });
    }
    let env_issues = !findings.is_empty();
    if http_ok && !env_issues {
        return Diagnosis { kind: "healthy", findings: vec![Finding { kind: "info".into(), target: format!("HTTP {}", input.http.status), message: "The site responds normally.".into(), ..Default::default() }], actions, error: None, file: None };
    }
    if env_issues {
        return Diagnosis { kind: "env", findings, actions, error: None, file: None };
    }
    let err = parsed_log.or(body_err);
    let file = relative_to_project(&input.roots, err.as_ref().and_then(|e| e.1.as_deref()));
    let message = err.as_ref().map(|e| e.0.clone()).filter(|m| !m.is_empty()).or_else(|| input.http.error.clone()).unwrap_or_else(|| format!("The site returns HTTP {}.", input.http.status));
    let line = err.as_ref().and_then(|e| e.2);
    findings.push(Finding {
        kind: "error".into(),
        target: if input.http.status > 0 { format!("HTTP {}", input.http.status) } else { "No response".into() },
        message: message.clone(),
        source: match (&file, line) {
            (Some(f), Some(l)) => Some(format!("{f}:{l}")),
            (f, _) => f.clone(),
        },
        detail: log_err.map(|(label, l)| format!("{label}: {}", l.chars().take(600).collect::<String>())),
        ..Default::default()
    });
    Diagnosis { kind: if file.is_some() || err.is_some() { "code" } else { "unknown" }, findings, actions, error: Some(message), file }
}

pub fn doctor_prompt(pack: &str, error: &str, file: Option<&str>, detail: Option<&str>, status: u16) -> String {
    let kind = match pack {
        "node" => "Node.js",
        "laravel" => "Laravel",
        _ => "WordPress",
    };
    let mut l = vec![format!("A {kind} site in the current directory is broken."), format!("Its home page returns {} with this error:", if status > 0 { format!("HTTP {status}") } else { "no response".into() }), String::new(), crate::ai::agent_text::mask(error)];
    if let Some(f) = file {
        l.extend([String::new(), format!("The error points at: {f}")]);
    }
    if let Some(d) = detail {
        l.extend([String::new(), "Log excerpt:".into(), crate::ai::agent_text::mask(d)]);
    }
    l.extend([
        String::new(),
        "Find the root cause in the project code and fix it so the page loads again.".into(),
        "If the cause is outside the code (a missing service, database, .env value or dependency), make no change and say so.".into(),
        String::new(),
        AGENT_RULES.into(),
    ]);
    l.join("\n")
}

/// projectChecks: what's missing in the project folder (the Laravel app folder for Laravel).
pub fn project_checks(root: &Path, pack: &str) -> Checks {
    let has = |rel: &str| root.join(rel).exists();
    match pack {
        "laravel" => {
            let env_missing = !has(".env");
            let app_key_missing = !env_missing && std::fs::read_to_string(root.join(".env")).map(|t| crate::sites::doctor::env_values(&t).get("APP_KEY").is_none_or(|v| v.trim().is_empty())).unwrap_or(false);
            Checks { vendor_missing: !has("vendor/autoload.php"), env_missing, app_key_missing, ..Default::default() }
        }
        "wordpress" => Checks { vendor_missing: has("composer.json") && has("web/wp-config.php") && !has("vendor/autoload.php"), ..Default::default() },
        _ => Checks { node_modules_missing: crate::sites::doctor::node_modules_missing(root), ..Default::default() },
    }
}

/// Display names of runtime services (host.ts SERVICE_LABELS).
pub fn service_label(id: &str) -> String {
    match id {
        "nginx" => "Nginx",
        "apache" => "Apache",
        "caddy" => "Caddy",
        "frankenphp" => "FrankenPHP",
        "php-fpm" => "PHP",
        "mysql" => "MySQL",
        "postgres" => "PostgreSQL",
        "redis" => "Redis",
        "memcached" => "Memcached",
        "mailpit" => "Mailpit",
        "mongodb" => "MongoDB",
        "minio" => "MinIO",
        "silo" => "SILO",
        "mercure" => "Mercure",
        "rustfs" => "RustFS",
        "valkey" => "Valkey",
        "typesense" => "Typesense",
        "opensearch" => "OpenSearch",
        "rabbitmq" => "RabbitMQ",
        "java" => "Java",
        "tomcat" => "Tomcat",
        other => other,
    }
    .to_string()
}

/// siteServiceIds: the web server, php-fpm for a PHP site on the default version, the database
/// engines its config names on EnvKit's main servers, Redis when its .env uses it (Valkey when
/// that .env names Valkey's port).
fn site_services(ctx: &Ctx) -> Vec<ServiceState> {
    let cfg = ctx.engine.config.get();
    let web = crate::services::web_server::unit(&cfg.web_server).to_string();
    let mut wanted = vec![web.clone()];
    let framework = ctx.site.framework();
    if matches!(framework.as_str(), "laravel" | "wordpress" | "generic") && web != "frankenphp" && ctx.site.php.is_none() {
        wanted.push("php-fpm".into());
    }
    let app = if ctx.pack == "laravel" { ctx.site.app_dir() } else { ctx.site.root.clone() };
    if let Some((engine, _, port)) = crate::sites::doctor::site_database(&app) {
        if engine == "postgres" || port.is_none() {
            wanted.push(engine.to_string());
        }
    }
    let env = std::fs::read_to_string(app.join(".env")).map(|t| crate::sites::doctor::env_values(&t)).unwrap_or_default();
    if super::packer::uses_redis(&env) {
        let port = env.get("REDIS_PORT").and_then(|p| p.trim().parse::<u64>().ok());
        let valkey = ctx.engine.supervisor.status("valkey").is_some() && port.is_some() && port == ctx.engine.ports_get()["valkey"].as_u64();
        wanted.push(if valkey { "valkey" } else { "redis" }.into());
    }
    let mut seen = std::collections::HashSet::new();
    wanted.retain(|w| seen.insert(w.clone()));
    wanted
        .into_iter()
        .map(|id| {
            let state = ctx.engine.supervisor.status(&super::runtime_to_unit(&id)).map(|s| s.state);
            let running = matches!(state, Some(crate::services::supervisor::State::Running) | Some(crate::services::supervisor::State::Starting));
            ServiceState { label: service_label(&id), id, running }
        })
        .collect()
}

/// The site's recent log tails (host.ts siteLogTails): Laravel's newest log, WordPress'
/// debug.log, the dev server's, the web server's error log; only logs touched in the last day.
pub(crate) fn site_log_tails(engine: &crate::engine::Engine, site: &crate::settings::config::Site) -> Vec<LogTail> {
    let name = &site.name;
    let sources = engine.site_log_sources_json();
    let mut files: Vec<(String, PathBuf)> = vec![];
    let mut laravel: Vec<PathBuf> = sources.iter().filter(|s| s["id"].as_str().is_some_and(|i| i.starts_with(&format!("laravel:{name}:")))).filter_map(|s| s["path"].as_str().map(PathBuf::from)).collect();
    laravel.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
    if let Some(p) = laravel.into_iter().next() {
        files.push(("laravel.log".into(), p));
    }
    let debug = site.root.join("wp-content").join("debug.log");
    if debug.is_file() {
        files.push(("debug.log".into(), debug));
    }
    if site.command.is_some() {
        files.push(("dev server".into(), engine.data.logs().join(format!("site-{name}.log"))));
    }
    for s in &sources {
        if s["id"].as_str() == Some(&format!("site:{name}:error")) {
            if let Some(p) = s["path"].as_str() {
                files.push(("web server error.log".into(), PathBuf::from(p)));
            }
        }
    }
    let cutoff = std::time::SystemTime::now() - Duration::from_secs(24 * 3600);
    files
        .into_iter()
        .filter(|(_, p)| std::fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|t| t > cutoff))
        .map(|(label, p)| LogTail { label, lines: crate::engine::tail_lines(&p, 80).lines().map(str::to_string).collect() })
        .collect()
}

/// GET `path` through EnvKit's web server: HTTPS first (EnvKit's CA trusted), then plain HTTP.
pub(crate) fn probe_live_site(host: &str, https_port: u16, http_port: u16, ca_pem: Option<String>, path: &str, until: Instant) -> Http {
    let left = || until.saturating_duration_since(Instant::now()).clamp(Duration::from_secs(1), Duration::from_secs(20));
    let get = |agent: &ureq::Agent, url: &str| -> Http {
        match agent.get(url).set("Accept", "text/html,*/*").call() {
            Ok(r) | Err(ureq::Error::Status(_, r)) => {
                let status = r.status();
                let location = r.header("Location").map(str::to_string);
                let sets_cookie = r.header("Set-Cookie").is_some();
                let mut body = String::new();
                let _ = std::io::Read::read_to_string(&mut std::io::Read::take(r.into_reader(), 100_000), &mut body);
                Http { status, body, error: None, location, sets_cookie }
            }
            Err(e) => Http { status: 0, body: String::new(), error: Some(e.to_string()), location: None, sets_cookie: false },
        }
    };
    let plain = || match crate::base::http_client::loopback_agent(None, left()) {
        Ok(a) => get(&a, &format!("http://{host}:{http_port}{path}")),
        Err(e) => Http { status: 0, body: String::new(), error: Some(e), location: None, sets_cookie: false },
    };
    let Some(agent) = ca_pem.and_then(|pem| crate::base::http_client::loopback_agent(Some(&pem), left()).ok()) else { return plain() };
    let res = get(&agent, &format!("https://{host}:{https_port}{path}"));
    if res.status > 0 || res.error.is_none() {
        return res;
    }
    let p = plain();
    if p.status > 0 {
        p
    } else {
        res
    }
}

/// One GET against a local server, never following redirects (localGet).
pub fn local_get(port: u16, path: &str, host: &str, timeout: Duration) -> (u16, String) {
    let agent = ureq::AgentBuilder::new().redirects(0).timeout(timeout).build();
    match agent.get(&format!("http://127.0.0.1:{port}{path}")).set("Host", host).call() {
        Ok(r) | Err(ureq::Error::Status(_, r)) => {
            let status = r.status();
            let mut body = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::Read::take(r.into_reader(), 200_000), &mut body);
            (status, body)
        }
        Err(e) => (0, e.to_string()),
    }
}

const ROUTER_PHP: &str = include_str!("router.php");

/// PHP's built-in server on a free port with Electron's probe router (php-probe.ts).
pub struct ProbeServer {
    pub port: u16,
    pid: u32,
    out_dir: PathBuf,
    child: Option<std::process::Child>,
}

impl Drop for ProbeServer {
    fn drop(&mut self) {
        runner::stop_tree(self.pid);
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.out_dir);
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0)).ok().and_then(|l| l.local_addr().ok()).map(|a| a.port()).unwrap_or(0)
}

/// startProbeServer: `php -S 127.0.0.1:<port> -t <docroot> router.php` with errors kept out of
/// the page; fails with the server's last stderr lines when it doesn't come up in 15 s.
pub fn start_probe_server(php: &Path, ini: Option<&Path>, base: &Path, mode: &str, rel_docroot: Option<&str>, app_base: &Path) -> Result<ProbeServer, String> {
    use std::process::Stdio;
    let port = free_port();
    let out_dir = std::env::temp_dir().join(format!("envkit-probe-{}-{port}", std::process::id()));
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let docroot = match rel_docroot.filter(|d| !d.is_empty()) {
        Some(d) => base.join(d),
        None if mode == "laravel" => base.join("public"),
        None if base.join("web").join("wp-config.php").exists() => base.join("web"),
        None => base.to_path_buf(),
    };
    if !docroot.exists() {
        let _ = std::fs::remove_dir_all(&out_dir);
        return Err(format!("The site's document root doesn't exist: {}. Check the site's document root in its settings.", docroot.display()));
    }
    let router = out_dir.join("router.php");
    std::fs::write(&router, ROUTER_PHP).map_err(|e| e.to_string())?;
    let err_log = out_dir.join("server.err");
    let err_file = std::fs::File::create(&err_log).map_err(|e| e.to_string())?;
    let mut cmd = crate::base::process::std_command(php);
    if let Some(i) = ini {
        cmd.arg("-c").arg(i);
    }
    cmd.args(["-d", "display_errors=0", "-d", "log_errors=1", "-d", "error_log=", "-d", "max_execution_time=120", "-S", &format!("127.0.0.1:{port}"), "-t"])
        .arg(&docroot)
        .arg(&router)
        .current_dir(&docroot)
        .env("PHP_INI_SCAN_DIR", "")
        .env("ENVKIT_PROBE_BASE", base)
        .env("ENVKIT_PROBE_APP", app_base)
        .env("ENVKIT_PROBE_DOCROOT", &docroot)
        .env("ENVKIT_PROBE_MODE", mode)
        .env("ENVKIT_PROBE_OUT", &out_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err_file);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        if std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(300)).is_ok() {
            return Ok(ProbeServer { port, pid, out_dir, child: Some(child) });
        }
        let exited = child.try_wait().ok().flatten().is_some();
        if exited || std::time::Instant::now() > deadline {
            let err = std::fs::read_to_string(&err_log).unwrap_or_default();
            let lines: Vec<&str> = err.trim().split('\n').collect();
            let tail = lines[lines.len().saturating_sub(3)..].join(" ");
            drop(ProbeServer { port, pid, out_dir, child: Some(child) });
            return Err(format!("PHP's built-in server did not start: {}", if tail.is_empty() { "no output".into() } else { tail }));
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

async fn verify_php(ctx: &Ctx, dir: &Path) -> Result<(bool, String), Stop> {
    let (php, ini) = ctx.engine.php_cli(ctx.site.php.as_deref())?;
    let mode = if ctx.pack == "laravel" { "laravel" } else { "wordpress" };
    let (base, rel, host) = (dir.to_path_buf(), ctx.site.served_dir().strip_prefix(&ctx.site.root).ok().filter(|r| !r.as_os_str().is_empty()).map(|r| r.to_string_lossy().into_owned()), ctx.hostname.clone());
    // The app folder inside the copy, as the site's own is inside its root.
    let app_rel = ctx.site.app_dir().strip_prefix(&ctx.site.root).map(Path::to_path_buf).unwrap_or_default();
    let app_base = dir.join(app_rel);
    tokio::task::spawn_blocking(move || -> Result<(bool, String), String> {
        let server = start_probe_server(&php, ini.as_deref(), &base, mode, rel.as_deref(), &app_base)?;
        let (status, body) = local_get(server.port, "/", &host, Duration::from_secs(60));
        let fatal = re(r"(?i)Fatal error|Parse error|Whoops|Internal Server Error|Uncaught").is_some_and(|r| r.is_match(&body));
        let ok = status > 0 && status < 500 && !fatal;
        Ok((ok, format!("Fixed copy's home page: HTTP {}{}", if status > 0 { status.to_string() } else { "no response".into() }, if fatal { " with an error" } else { "" })))
    })
    .await
    .map_err(|e| Stop::Failed(e.to_string()))?
    .map_err(Stop::Failed)
}

async fn npm_build(npm: &Path, dir: &Path, path: &str, cancel: Option<tokio::sync::watch::Receiver<bool>>) -> runner::CmdResult {
    let (program, args, verbatim) = runner::program_launch(npm, vec!["run".into(), "build".into()]);
    let mut env = runner::base_env(path);
    env.retain(|(k, _)| k != "NO_COLOR");
    env.push(("NEXT_TELEMETRY_DISABLED".into(), "1".into()));
    runner::run_command(&program, &args, runner::CmdOpts { cwd: Some(dir), env, timeout: Some(Duration::from_secs(15 * 60)), cancel, verbatim, ..Default::default() }).await
}

async fn verify_node(ctx: &Ctx, dir: &Path) -> Result<Option<(bool, String)>, Stop> {
    let pkg: Value = match std::fs::read_to_string(dir.join("package.json")).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok()) {
        Some(v) => v,
        None => return Ok(None),
    };
    if pkg["scripts"]["build"].as_str().is_none() {
        return Ok(None);
    }
    let extra = ctx.extra_path();
    let Some(npm) = runner::find_on_path("npm", &runner::search_path(&extra)) else { return Ok(None) };
    let r = npm_build(&npm, dir, &runner::agent_path(&extra), Some(ctx.cancel.clone())).await;
    ctx.check()?;
    let src = if r.stderr.is_empty() { &r.stdout } else { &r.stderr };
    let lines: Vec<&str> = src.trim().split('\n').collect();
    let tail = lines[lines.len().saturating_sub(2)..].join(" ");
    let ok = r.code == Some(0);
    Ok(Some((ok, if ok { "`npm run build` succeeds on the fixed copy".into() } else { format!("`npm run build` failed: {tail}") })))
}

pub async fn run(ctx: &Ctx) -> Result<(), Stop> {
    ctx.step("diagnose", "running", Some("Requesting the site and reading its logs…"));
    let ports = ctx.engine.config.get().ports.clone();
    let (host, ca) = (ctx.hostname.clone(), std::fs::read_to_string(crate::os::ca::ca_paths(&ctx.engine.data).0).ok());
    let http = tokio::task::spawn_blocking(move || probe_live_site(&host, ports.https, ports.http, ca, "/", Instant::now() + Duration::from_secs(40))).await.map_err(|e| Stop::Failed(e.to_string()))?;
    ctx.check()?;
    let root = ctx.site.root.clone();
    let mut roots = vec![root.to_string_lossy().to_string()];
    let real = crate::base::winpath::real(&root).to_string_lossy().to_string();
    if !roots.contains(&real) {
        roots.push(real);
    }
    let app = if ctx.pack == "laravel" { ctx.site.app_dir() } else { root.clone() };
    let app_dir = (ctx.pack == "laravel").then(|| app.strip_prefix(&root).ok().map(|r| r.to_string_lossy().replace('\\', "/"))).flatten().filter(|r| !r.is_empty());
    let input = Input { pack: ctx.pack, roots, http: &http, services: site_services(ctx), logs: site_log_tails(&ctx.engine, &ctx.site), app_dir, checks: project_checks(&app, ctx.pack) };
    let dx = diagnose(&input);
    let ok = http.status > 0 && http.status < 400;
    ctx.set(|r| {
        r.findings.extend(dx.findings.iter().cloned());
        r.actions = dx.actions.clone();
    });
    ctx.evidence(ok, &format!("Live site: {}", if http.status > 0 { format!("HTTP {}", http.status) } else { http.error.clone().unwrap_or_else(|| "no response".into()) }));
    let skip_rest = |detail: Option<&str>| {
        for s in ["sandbox", "fix", "verify"] {
            ctx.step(s, "skipped", if s == "sandbox" { detail } else { None });
        }
    };
    if dx.kind == "healthy" {
        ctx.step("diagnose", "done", Some(&format!("HTTP {} · no errors in the logs", http.status)));
        skip_rest(None);
        ctx.set(|r| {
            r.outcome = Some("clean".into());
            r.summary = Some(format!("{} is healthy — it responds with HTTP {} and its logs show no new errors.", ctx.hostname, http.status));
        });
        return Ok(());
    }
    if dx.kind == "env" {
        let n = dx.findings.len();
        ctx.step("diagnose", "done", Some(&format!("{n} environment {}", if n == 1 { "problem" } else { "problems" })));
        skip_rest(None);
        let up = (200..400).contains(&http.status);
        let how = if dx.actions.is_empty() { "See the findings below." } else { "Use the buttons below to fix it." };
        ctx.set(|r| {
            r.outcome = Some("analyzed".into());
            r.summary = Some(if up {
                format!("The site responds, but its environment has {} that can break it. {how}", if n == 1 { "a problem".to_string() } else { format!("{n} problems") })
            } else {
                format!("The site is down because of its environment, not its code. {how}")
            });
        });
        return Ok(());
    }
    let error = dx.error.clone().unwrap_or_else(|| format!("HTTP {}", http.status));
    ctx.step("diagnose", "done", Some(&if dx.error.is_some() { format!("Error: {}", error.chars().take(160).collect::<String>()) } else { format!("HTTP {}", http.status) }));

    let (git, agent, reason) = fix_prereqs(ctx, true);
    let (Some(git), Some(agent)) = (git, agent) else {
        skip_rest(reason.as_deref());
        ctx.set(|r| {
            r.outcome = Some("analyzed".into());
            r.summary = Some(format!("Found the error. {}", reason.clone().unwrap_or_default()).trim().to_string());
        });
        return Ok(());
    };
    let sb = open_sandbox(ctx, &git).await?;
    ctx.step("fix", "running", Some("The agent is looking for the root cause…"));
    let err_finding = dx.findings.iter().find(|f| f.kind == "error");
    let prompt = doctor_prompt(ctx.pack, &error, err_finding.and_then(|f| f.source.as_deref()), err_finding.and_then(|f| f.detail.as_deref()), http.status);
    let res = run_fix_agent(ctx, &agent, &sb.dir, &prompt).await?;
    if !res.ok {
        ctx.step("fix", "failed", res.error.as_deref());
        return Err(Stop::Failed(res.error.unwrap_or_else(|| "The agent failed.".into())));
    }
    if !commit_and_diff(ctx, &git, &sb, "EnvKit Doctor: fix site error").await? {
        ctx.step("fix", "done", Some("No code change — see the agent’s note"));
        ctx.step("verify", "skipped", None);
        ctx.set(|r| {
            r.outcome = Some("analyzed".into());
            r.summary = Some(if res.final_text.is_empty() { "The agent found nothing to change in the code.".into() } else { format!("The agent made no change: {}", res.final_text.chars().take(400).collect::<String>()) });
        });
        return Ok(());
    }
    let files = ctx.run().and_then(|r| r.diff_stat.map(|d| d.files)).unwrap_or(0);
    ctx.step("fix", "done", Some(&format!("Changed {files} {}", if files == 1 { "file" } else { "files" })));
    ctx.step("verify", "running", Some(if ctx.pack == "node" { "Building the fixed copy…" } else { "Serving the fixed copy…" }));
    let v = if ctx.pack == "node" { verify_node(ctx, &sb.dir).await? } else { Some(verify_php(ctx, &sb.dir).await?) };
    let Some((ok, detail)) = v else {
        ctx.step("verify", "skipped", Some("No build script to verify with"));
        ctx.set(|r| {
            r.outcome = Some("unverified".into());
            r.summary = Some("The agent changed the code, but there was no way to prove it works (no build script). Review the diff before merging.".into());
        });
        return Ok(());
    };
    ctx.evidence(ok, &detail);
    if !ok {
        ctx.step("verify", "failed", Some(&detail));
        ctx.set(|r| {
            r.outcome = Some("failed".into());
            r.summary = Some(format!("The fix didn't work: {detail}. The worktree is kept for you to look at."));
        });
        return Ok(());
    }
    ctx.step("verify", "done", Some(&detail));
    ctx.set(|r| {
        r.outcome = Some("verified".into());
        r.summary = Some(format!("Verified — the error is fixed. {detail}."));
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(http: &'a Http, services: Vec<ServiceState>, logs: Vec<LogTail>, checks: Checks) -> Input<'a> {
        Input { pack: "laravel", roots: vec!["/srv/shop".into()], http, services, logs, app_dir: None, checks }
    }

    /// npm lies in `C:\Program Files\nodejs`: with the usual quoting cmd looked for a program called
    /// `\"C:\Program Files\nodejs\npm.cmd\"`, and every good fix was called failed.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_build_check_runs_npm_from_any_folder() {
        let tmp = tempfile::tempdir().unwrap();
        for name in std::iter::once("Program Files").chain(crate::base::process::HARD_NAMES) {
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let npm = dir.join("npm.cmd");
            std::fs::write(&npm, "@if \"%~1 %~2\"==\"run build\" (exit 0) else exit 3\r\n").unwrap();
            let r = npm_build(&npm, tmp.path(), &std::env::var("PATH").unwrap_or_default(), None).await;
            assert_eq!(r.code, Some(0), "{name}: {} {}", r.stdout, r.stderr);
        }
    }

    #[test]
    fn healthy_env_and_code() {
        let ok = Http { status: 200, body: "<h1>hi</h1>".into(), error: None, location: None, sets_cookie: false };
        let d = diagnose(&input(&ok, vec![], vec![], Checks::default()));
        assert_eq!(d.kind, "healthy");
        assert_eq!(d.findings[0].target, "HTTP 200");

        let svc = ServiceState { id: "php-fpm".into(), label: "PHP".into(), running: false };
        let d = diagnose(&input(&ok, vec![svc], vec![], Checks { app_key_missing: true, ..Default::default() }));
        assert_eq!(d.kind, "env");
        assert_eq!(d.actions, vec![RunAction { id: "start:php-fpm".into(), label: "Start PHP".into(), kind: "start-service".into(), service: "php-fpm".into() }]);
        assert_eq!(d.findings[1].message, "APP_KEY is empty. Run `php artisan key:generate`.");

        let down = Http { status: 500, body: "Server Error".into(), error: None, location: None, sets_cookie: false };
        let logs = vec![LogTail {
            label: "laravel.log".into(),
            lines: vec!["[2026-11-10 10:00:00] local.INFO: fine".into(), "[2026-11-10 10:00:01] local.ERROR: Call to undefined method App\\Models\\Post::autor() {\"exception\":\"[object] (BadMethodCallException(code: 0): x at /srv/shop/app/Http/Controllers/PostController.php:21)\"}".into()],
        }];
        let d = diagnose(&input(&down, vec![], logs, Checks::default()));
        assert_eq!(d.kind, "code");
        assert_eq!(d.error.as_deref(), Some("Call to undefined method App\\Models\\Post::autor()"));
        assert_eq!(d.findings[0].source.as_deref(), Some("app/Http/Controllers/PostController.php:21"));
        assert!(d.findings[0].detail.as_deref().unwrap().starts_with("laravel.log: [2026"));
    }

    #[test]
    fn database_down_is_environment() {
        let down = Http { status: 500, body: "SQLSTATE[HY000] [2002] Connection refused".into(), error: None, location: None, sets_cookie: false };
        let d = diagnose(&input(&down, vec![], vec![], Checks::default()));
        assert_eq!((d.kind, d.findings[0].target.as_str()), ("env", "Database"));
    }

    #[test]
    fn errors_and_paths() {
        let e = extract_error("PHP Fatal error:  Uncaught Error: x in /srv/a/index.php:3").unwrap();
        assert_eq!((e.0.as_str(), e.1.as_deref(), e.2), ("Uncaught Error: x", Some("/srv/a/index.php"), Some(3)));
        let e = extract_error("TypeError: a is undefined (/app/src/page.tsx:12:5)").unwrap();
        assert_eq!((e.1.as_deref(), e.2), (Some("/app/src/page.tsx"), Some(12)));
        assert_eq!(relative_to_project(&["C:\\s\\a".into()], Some("C:\\s\\a\\app\\x.php")).as_deref(), Some("app/x.php"));
        assert_eq!(relative_to_project(&["/s".into()], Some("/s/vendor/x.php")), None);
        assert_eq!(latest_error(&[LogTail { label: "x".into(), lines: vec!["Error: one".into(), "ok".into(), "SyntaxError: two".into()] }]).unwrap().1, "SyntaxError: two");
    }

    #[test]
    fn project_files() {
        let d = tempfile::tempdir().unwrap();
        let c = project_checks(d.path(), "laravel");
        assert!(c.vendor_missing && c.env_missing && !c.app_key_missing);
        std::fs::write(d.path().join(".env"), "APP_KEY=\n").unwrap();
        assert!(project_checks(d.path(), "laravel").app_key_missing);
        std::fs::write(d.path().join("package.json"), r#"{"dependencies":{"x":"1"}}"#).unwrap();
        assert!(project_checks(d.path(), "node").node_modules_missing);
    }

    #[test]
    fn prompt_shape() {
        let p = doctor_prompt("laravel", "boom", Some("app/x.php:3"), None, 500);
        assert!(p.starts_with("A Laravel site in the current directory is broken.\nIts home page returns HTTP 500 with this error:\n\nboom\n\nThe error points at: app/x.php:3\n"));
        assert!(p.ends_with("describing what you changed."));
    }
}
