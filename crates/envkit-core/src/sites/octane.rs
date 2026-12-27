//! Laravel Octane per site (Electron's octane-ports.ts, site-processes/octane.ts and the
//! trust-proxies half of laravel-share.ts): `php artisan octane:start` supervised on its own
//! port in 8000–8049, the site's host proxied to it (static files still come off disk).
//! Stored on the site as Electron stores it: `octane = { enabled, port?, server?, workers? }`.

use std::path::Path;

use serde_json::{json, Value};

use crate::settings::config::Site;

/// Octane's default is 8000; the range stays clear of Reverb (8080–8099) and dev servers.
pub const PORT_MIN: u16 = 8000;
pub const PORT_MAX: u16 = 8049;
pub const SERVERS: &[&str] = &["frankenphp", "swoole", "roadrunner"];

/// Laravel Octane is in the project: vendor/laravel/octane, or composer.json requires it.
pub fn installed(app_dir: &Path) -> bool {
    if app_dir.join("vendor").join("laravel").join("octane").exists() {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(app_dir.join("composer.json")) else { return false };
    let Ok(c) = serde_json::from_str::<Value>(&text) else { return false };
    !c["require"]["laravel/octane"].is_null() || !c["require-dev"]["laravel/octane"].is_null()
}

pub fn enabled(site: &Site) -> bool {
    site.octane.as_ref().is_some_and(|o| o["enabled"] == true)
}

/// The enabled site's port (merge_patch always stores one).
pub fn port(site: &Site) -> Option<u16> {
    let o = site.octane.as_ref()?;
    (o["enabled"] == true).then(|| o["port"].as_u64().and_then(|p| u16::try_from(p).ok())).flatten()
}

/// shouldRunOctane: a Laravel site, enabled, with Octane on, a port, and Octane installed.
pub fn should_run(site: &Site) -> bool {
    site.is_laravel() && !site.disabled && !site.asleep && port(site).is_some() && installed(&site.app_dir())
}

/// octaneUnsupportedReason: `octane:start` needs PHP's pcntl extension, which PHP doesn't have
/// on Windows.
pub fn unsupported_reason() -> Option<&'static str> {
    cfg!(windows).then_some(
        "Laravel Octane can’t run on Windows: php artisan octane:start needs PHP’s pcntl extension, which PHP doesn’t provide on Windows. Turn Octane off for this site (it is then served through PHP as usual), or run the project under WSL.",
    )
}

/// `OCTANE_SERVER` from the project's .env, when it names a server we know.
pub fn server_from_env(app_dir: &Path) -> Option<&'static str> {
    let text = std::fs::read_to_string(app_dir.join(".env")).ok()?;
    let v = crate::sites::doctor::env_values(&text).remove("OCTANE_SERVER")?.trim().to_ascii_lowercase();
    SERVERS.iter().copied().find(|s| *s == v)
}

/// resolveOctaneServer: the site's choice, else OCTANE_SERVER in .env, else what is present —
/// EnvKit's own FrankenPHP (`envkit_frankenphp`, Electron's octaneTools) or a FrankenPHP binary
/// in the project, RoadRunner's vendor/bin/rr, Swoole otherwise.
pub fn resolve_server(site: &Site, envkit_frankenphp: bool) -> &'static str {
    if let Some(s) = site.octane.as_ref().and_then(|o| o["server"].as_str()).and_then(|s| SERVERS.iter().copied().find(|k| *k == s)) {
        return s;
    }
    let app = site.app_dir();
    if let Some(s) = server_from_env(&app) {
        return s;
    }
    if envkit_frankenphp || app.join("frankenphp").exists() {
        return "frankenphp";
    }
    if app.join("vendor").join("bin").join("rr").exists() || app.join("vendor").join("bin").join("rr.exe").exists() {
        return "roadrunner";
    }
    "swoole"
}

/// The artisan arguments (after the php binary and its `-c`).
pub fn start_args(site: &Site, port: u16, envkit_frankenphp: bool) -> Vec<String> {
    let mut args = vec!["artisan".into(), "octane:start".into(), format!("--server={}", resolve_server(site, envkit_frankenphp)), "--host=127.0.0.1".into(), format!("--port={port}")];
    if let Some(w) = site.octane.as_ref().and_then(|o| o["workers"].as_u64()) {
        args.push(format!("--workers={w}"));
    }
    args
}

/// Electron's mergeOctanePatch: `enabled`, `server` and `workers` (null clears), `port` (null =
/// pick one). An enabled site gets the lowest port in range no other enabled site has; an
/// explicit port is checked against the range, the other sites and (when it changes) the OS.
pub fn merge_patch(current: Option<&Value>, patch: &Value, others: &[&Site], port_in_use: &dyn Fn(u16) -> bool) -> Result<Option<Value>, String> {
    let mut cur = current.and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(e) = patch.get("enabled").filter(|v| !v.is_null()) {
        cur.insert("enabled".into(), json!(e.as_bool().ok_or("enabled must be true or false")?));
    }
    match patch.get("server") {
        None => {}
        Some(Value::Null) => {
            cur.remove("server");
        }
        Some(s) => match s.as_str().filter(|s| SERVERS.contains(s)) {
            Some(s) => {
                cur.insert("server".into(), json!(s));
            }
            None => return Err(format!("Unknown Octane server \"{}\" — use {}", s.as_str().map(str::to_string).unwrap_or_else(|| s.to_string()), SERVERS.join(", "))),
        },
    }
    match patch.get("workers") {
        None => {}
        Some(Value::Null) => {
            cur.remove("workers");
        }
        Some(w) => match w.as_u64().filter(|w| (1..=256).contains(w)) {
            Some(w) => {
                cur.insert("workers".into(), json!(w));
            }
            None => return Err("Octane workers must be a whole number between 1 and 256".into()),
        },
    }
    match patch.get("port") {
        None => {}
        Some(Value::Null) => {
            cur.remove("port");
        }
        Some(p) => {
            cur.insert("port".into(), json!(p.as_u64().ok_or(format!("Octane port must be an integer between {PORT_MIN} and {PORT_MAX}"))?));
        }
    }
    if cur.get("enabled") != Some(&json!(true)) {
        return Ok((!cur.is_empty()).then_some(Value::Object(cur)));
    }
    let taken: Vec<u16> = others.iter().filter_map(|s| port(s)).collect();
    let port = match cur.get("port").and_then(Value::as_u64) {
        Some(p) => p,
        // Auto: the lowest port no other site has AND no other program holds (Electron only
        // skipped other sites, so a machine with anything on 8000 couldn't turn Octane on).
        None => u64::from((PORT_MIN..=PORT_MAX).find(|p| !taken.contains(p) && !port_in_use(*p)).ok_or(format!("No free Octane port in range {PORT_MIN}-{PORT_MAX}"))?),
    };
    if !(u64::from(PORT_MIN)..=u64::from(PORT_MAX)).contains(&port) {
        return Err(format!("Octane port must be an integer between {PORT_MIN} and {PORT_MAX}"));
    }
    let port = port as u16;
    if let Some(s) = others.iter().find(|s| self::port(s) == Some(port)) {
        return Err(format!("Octane port {port} is already used by site \"{}\"", s.name));
    }
    let unchanged = current.and_then(|c| c["port"].as_u64()) == Some(u64::from(port));
    if !unchanged && port_in_use(port) {
        return Err(format!("Port {port} is already in use by another program."));
    }
    cur.insert("port".into(), json!(port));
    cur.insert("enabled".into(), json!(true));
    Ok(Some(Value::Object(cur)))
}

/// nginx (octaneLocations): static files from disk, everything else — every .php request
/// included — to Octane. `index index.php` + `$uri/` is how `/` reaches it.
pub fn nginx_locations(port: u16, client_max_body_size: &str) -> String {
    let dots = crate::services::dot_paths::nginx_location(&format!("            client_max_body_size {client_max_body_size};\n            try_files /envkit-octane-nonexistent @octane;\n"));
    format!(
        r#"{dots}        location / {{
            client_max_body_size {client_max_body_size};
            index index.php;
            try_files $uri $uri/ @octane;
        }}
        location ~ \.php$ {{
            try_files /envkit-octane-nonexistent @octane;
        }}
        location @octane {{
            client_max_body_size {client_max_body_size};
            proxy_pass http://127.0.0.1:{port};
            proxy_http_version 1.1;
            proxy_set_header Host $http_host;
            proxy_set_header X-Real-IP $remote_addr;
            proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
            proxy_set_header X-Forwarded-Proto $scheme;
            proxy_set_header X-Forwarded-Port $server_port;
            proxy_set_header Upgrade $http_upgrade;
            proxy_set_header Connection "upgrade";
            proxy_read_timeout 86400;
            proxy_buffering off;
        }}
"#
    )
}

/// Apache (octaneBody): an existing file that isn't PHP comes off disk, the rest goes to Octane
/// (websocket-aware); Reverb's own paths are left to `reverb` when both are on. `source`: the PHP
/// files that are not sent (`php_source::with_php`).
pub fn apache_body(doc_root_literal: &str, port: u16, reverb: &str, source: &str) -> String {
    let up = format!("127.0.0.1:{port}");
    let skip_reverb = if reverb.is_empty() { String::new() } else { "\n  RewriteCond %{REQUEST_URI} !^/(app/[A-Za-z0-9_-]+$|apps/)".to_string() };
    let dots = crate::services::dot_paths::apache_rules() + "\n" + &crate::services::php_source::apache(source);
    let lead = if reverb.is_empty() { String::new() } else { format!("{reverb}\n") };
    format!(
        "{dots}\n{lead}  ProxyPreserveHost On\n  ProxyRequests Off\n  RewriteEngine On\n  RewriteCond %{{DOCUMENT_ROOT}}%{{REQUEST_URI}} -f\n  RewriteCond %{{REQUEST_URI}} !\\.php$ [NC]\n  RewriteRule ^ - [L]{skip_reverb}\n  RewriteCond %{{HTTP:Upgrade}} =websocket [NC]\n  RewriteRule ^/?(.*)$ \"ws://{up}/$1\" [P,L]\n  RewriteRule ^/?(.*)$ \"http://{up}/$1\" [P,L]\n  ProxyPassReverse / \"http://{up}/\"\n  RequestHeader set X-Forwarded-Proto \"%{{REQUEST_SCHEME}}s\"\n  <Directory {doc_root_literal}>\n    Options FollowSymLinks\n    AllowOverride None\n    Require all granted\n  </Directory>"
    )
}

/// Caddy (octaneDirectives): a dotted path that is a real file (never a .php source) comes off
/// disk; the rest goes to Octane.
pub fn caddy_directives(port: u16, source: &str) -> Vec<String> {
    // The dot rule is a `route`, which Caddy runs after a `handle`: left out of this one by name.
    let mut out = vec![
        format!("@octane_static {{\n\t\tpath *.*\n\t\tnot path *.php\n\t\tnot path_regexp `{}`\n\t\tnot path_regexp `(?i){source}`\n\t\tfile\n\t}}", crate::services::dot_paths::caddy_regexp()),
        "handle @octane_static {\n\t\tfile_server\n\t}".into(),
    ];
    out.extend(crate::services::dot_paths::caddy_directives(false));
    out.extend(crate::services::php_source::caddy(source));
    out.push(format!("reverse_proxy 127.0.0.1:{port}"));
    out
}

const LOOPBACK_PROXIES: &str = "['127.0.0.1', '::1', '::ffff:127.0.0.1']";

/// applyTrustProxiesToBootstrapApp (Laravel 11/12): `$middleware->trustProxies(at: [loopback])`
/// inside `->withMiddleware(function (...) {`, unless the app already calls trustProxies().
/// The `at: '*'` block older builds wrote is upgraded in place.
fn trust_proxies_in_bootstrap(app_php: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(app_php) else { return false };
    let Ok(legacy) = regex::Regex::new(r"(// Added by EnvKit so shared \(public\) URLs keep the https scheme and\r?\n[ \t]*)// public host\. Safe locally; remove to opt out\.(\r?\n[ \t]*)\$middleware->trustProxies\(at: '\*'\);") else { return false };
    if legacy.is_match(&content) {
        let next = legacy.replace(&content, format!("${{1}}// public host. Trusts loopback only (the tunnel/Octane proxy); remove to opt out.${{2}}$$middleware->trustProxies(at: {LOOPBACK_PROXIES});").as_str());
        return std::fs::write(app_php, next.as_bytes()).is_ok();
    }
    if regex::Regex::new(r"->\s*trustProxies\s*\(").map_or(true, |re| re.is_match(&content)) {
        return false;
    }
    let Ok(with) = regex::Regex::new(r"->\s*withMiddleware\s*\(\s*function\s*\([^)]*\)\s*:?\s*\w*\s*\{") else { return false };
    let Some(m) = with.find(&content) else { return false };
    let line = format!(
        "\n        // Added by EnvKit so shared (public) URLs keep the https scheme and\n        // public host. Trusts loopback only (the tunnel/Octane proxy); remove to opt out.\n        $middleware->trustProxies(at: {LOOPBACK_PROXIES});"
    );
    let next = format!("{}{line}{}", &content[..m.end()], &content[m.end()..]);
    std::fs::write(app_php, next).is_ok()
}

/// ensureLaravelTrustedProxies: behind the vhost proxy Laravel only builds https:// links when it
/// trusts X-Forwarded-Proto. Best effort; a note when something changed.
pub fn ensure_trusted_proxies(app_dir: &Path) -> Option<&'static str> {
    if app_dir.join("bootstrap").join("providers.php").exists() {
        return trust_proxies_in_bootstrap(&app_dir.join("bootstrap").join("app.php")).then_some("Configured share/HTTPS proxy trust (trustProxies in bootstrap/app.php).");
    }
    let tp = app_dir.join("app").join("Http").join("Middleware").join("TrustProxies.php");
    let content = std::fs::read_to_string(&tp).ok()?;
    let decl = regex::Regex::new(r"(protected\s+\$proxies\s*)(=\s*null\s*)?;").ok()?;
    decl.find(&content)?;
    let next = decl.replace(&content, format!("protected $$proxies = {LOOPBACK_PROXIES};").as_str());
    std::fs::write(&tp, next.as_bytes()).ok()?;
    Some("Configured share/HTTPS proxy trust (TrustProxies $proxies = loopback).")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(name: &str, octane: Option<Value>) -> Site {
        Site { name: name.into(), octane, ..Default::default() }
    }

    #[test]
    fn patches_are_merged_and_checked() {
        let free = |_: u16| false;
        let a = site("a", Some(json!({ "enabled": true, "port": 8000 })));
        let others = [&a];
        assert_eq!(merge_patch(None, &json!({ "enabled": true }), &others, &free).unwrap(), Some(json!({ "enabled": true, "port": 8001 })));
        assert_eq!(merge_patch(None, &json!({ "enabled": true, "port": 8000 }), &others, &free).unwrap_err(), "Octane port 8000 is already used by site \"a\"");
        assert_eq!(merge_patch(None, &json!({ "enabled": true, "port": 8080 }), &others, &free).unwrap_err(), "Octane port must be an integer between 8000 and 8049");
        assert_eq!(merge_patch(None, &json!({ "enabled": true, "port": 8005 }), &others, &|p| p == 8005).unwrap_err(), "Port 8005 is already in use by another program.");
        // An auto-picked port steps over ports other programs hold (another Octane on 8000/8001).
        assert_eq!(merge_patch(None, &json!({ "enabled": true }), &[], &|p| p <= 8001).unwrap(), Some(json!({ "enabled": true, "port": 8002 })));
        assert_eq!(merge_patch(None, &json!({ "enabled": true }), &[], &|_| true).unwrap_err(), "No free Octane port in range 8000-8049");
        assert_eq!(merge_patch(None, &json!({ "server": "nginx" }), &others, &free).unwrap_err(), "Unknown Octane server \"nginx\" — use frankenphp, swoole, roadrunner");
        assert_eq!(merge_patch(None, &json!({ "workers": 0 }), &others, &free).unwrap_err(), "Octane workers must be a whole number between 1 and 256");
        let mine = json!({ "enabled": true, "port": 8005, "server": "frankenphp", "workers": 2 });
        assert_eq!(merge_patch(Some(&mine), &json!({ "enabled": true }), &others, &|_| true).unwrap(), Some(mine.clone()));
        assert_eq!(merge_patch(Some(&mine), &json!({ "enabled": false, "server": null, "workers": null }), &others, &free).unwrap(), Some(json!({ "enabled": false, "port": 8005 })));
        assert_eq!(merge_patch(Some(&json!({ "enabled": false })), &json!({ "enabled": null }), &others, &free).unwrap(), Some(json!({ "enabled": false })));
    }

    #[test]
    fn server_choice_and_args() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = site("shop", Some(json!({ "enabled": true, "port": 8001, "workers": 3 })));
        s.root = tmp.path().to_path_buf();
        assert_eq!(resolve_server(&s, false), "swoole");
        std::fs::create_dir_all(tmp.path().join("vendor/bin")).unwrap();
        std::fs::write(tmp.path().join("vendor/bin/rr"), "").unwrap();
        assert_eq!(resolve_server(&s, false), "roadrunner");
        std::fs::write(tmp.path().join("frankenphp"), "").unwrap();
        assert_eq!(resolve_server(&s, false), "frankenphp");
        std::fs::write(tmp.path().join(".env"), "OCTANE_SERVER=Swoole\n").unwrap();
        assert_eq!(resolve_server(&s, false), "swoole");
        s.octane = Some(json!({ "enabled": true, "port": 8001, "workers": 3, "server": "roadrunner" }));
        assert_eq!(start_args(&s, 8001, false), ["artisan", "octane:start", "--server=roadrunner", "--host=127.0.0.1", "--port=8001", "--workers=3"]);
        assert!(!installed(tmp.path()));
        std::fs::write(tmp.path().join("composer.json"), r#"{"require":{"laravel/octane":"^2.0"}}"#).unwrap();
        assert!(installed(tmp.path()));
        assert!(nginx_locations(8001, "1024m").contains("location @octane {") && nginx_locations(8001, "1024m").contains("proxy_pass http://127.0.0.1:8001;"));
    }

    #[test]
    fn trusted_proxies_are_added_once() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("bootstrap")).unwrap();
        std::fs::write(tmp.path().join("bootstrap/providers.php"), "<?php return [];").unwrap();
        let app = "<?php\nreturn Application::configure(basePath: dirname(__DIR__))\n    ->withMiddleware(function (Middleware $middleware): void {\n        //\n    })\n    ->create();\n";
        std::fs::write(tmp.path().join("bootstrap/app.php"), app).unwrap();
        assert!(ensure_trusted_proxies(tmp.path()).is_some());
        let text = std::fs::read_to_string(tmp.path().join("bootstrap/app.php")).unwrap();
        assert!(text.contains("$middleware->trustProxies(at: ['127.0.0.1', '::1', '::ffff:127.0.0.1']);"), "{text}");
        assert_eq!(ensure_trusted_proxies(tmp.path()), None);
        // The `'*'` block older builds wrote is upgraded.
        let legacy = "->withMiddleware(function (Middleware $middleware): void {\n        // Added by EnvKit so shared (public) URLs keep the https scheme and\n        // public host. Safe locally; remove to opt out.\n        $middleware->trustProxies(at: '*');\n    })";
        std::fs::write(tmp.path().join("bootstrap/app.php"), legacy).unwrap();
        assert!(ensure_trusted_proxies(tmp.path()).is_some());
        let text = std::fs::read_to_string(tmp.path().join("bootstrap/app.php")).unwrap();
        assert!(text.contains("Trusts loopback only") && !text.contains("at: '*'"), "{text}");
        // Laravel 9/10: the stock `protected $proxies;`.
        let old = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(old.path().join("app/Http/Middleware")).unwrap();
        std::fs::write(old.path().join("app/Http/Middleware/TrustProxies.php"), "class TrustProxies {\n    protected $proxies;\n}").unwrap();
        assert!(ensure_trusted_proxies(old.path()).is_some());
        assert!(std::fs::read_to_string(old.path().join("app/Http/Middleware/TrustProxies.php")).unwrap().contains("protected $proxies = ['127.0.0.1'"));
    }
}
