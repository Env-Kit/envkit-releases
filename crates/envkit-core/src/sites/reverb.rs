//! Laravel Reverb per site (Electron's reverb-ports.ts, reverb-env.ts and
//! site-processes/reverb.ts): `php artisan reverb:start` supervised on its own port in
//! 8080–8099, the web server proxying Reverb's two paths to it, and the .env values that point
//! the app at it. Stored on the site as Electron stores it: `reverb = { enabled, port }`.

use std::path::Path;

use serde_json::{json, Value};

use crate::settings::config::Site;

pub const PORT_MIN: u16 = 8080;
pub const PORT_MAX: u16 = 8099;

/// The keys applyReverbEnv writes; `REVERB_APP_*` (the app's secrets) are never touched.
const MANAGED_KEYS: &[&str] = &[
    "REVERB_HOST",
    "REVERB_PORT",
    "REVERB_SCHEME",
    "REVERB_SERVER_HOST",
    "REVERB_SERVER_PORT",
    "VITE_REVERB_HOST",
    "VITE_REVERB_PORT",
    "VITE_REVERB_SCHEME",
];

/// Reverb is in the project: vendor/laravel/reverb, or composer.json requires it.
pub fn installed(app_dir: &Path) -> bool {
    if app_dir.join("vendor").join("laravel").join("reverb").exists() {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(app_dir.join("composer.json")) else { return false };
    let Ok(c) = serde_json::from_str::<Value>(&text) else { return false };
    !c["require"]["laravel/reverb"].is_null() || !c["require-dev"]["laravel/reverb"].is_null()
}

/// The enabled site's port (merge_patch always stores one).
pub fn port(site: &Site) -> Option<u16> {
    let r = site.reverb.as_ref()?;
    (r["enabled"] == true).then(|| r["port"].as_u64().and_then(|p| u16::try_from(p).ok())).flatten()
}

/// shouldRunReverb: a Laravel site, enabled, with Reverb on and installed.
pub fn should_run(site: &Site) -> bool {
    site.is_laravel() && !site.disabled && !site.asleep && port(site).is_some() && installed(&site.app_dir())
}

/// Electron's mergeReverbPatch: `enabled`, and `port` (null = pick one). An enabled site gets
/// the lowest port in range no other enabled site has; an explicit port is checked against the
/// range, the other sites and (when it changes) the OS.
pub fn merge_patch(current: Option<&Value>, patch: &Value, others: &[&Site], port_in_use: &dyn Fn(u16) -> bool) -> Result<Option<Value>, String> {
    let mut cur = current.and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(e) = patch.get("enabled").filter(|v| !v.is_null()) {
        cur.insert("enabled".into(), json!(e.as_bool().ok_or("enabled must be true or false")?));
    }
    match patch.get("port") {
        None => {}
        Some(Value::Null) => {
            cur.remove("port");
        }
        Some(p) => {
            cur.insert("port".into(), json!(p.as_u64().ok_or("Reverb port must be an integer between 8080 and 8099")?));
        }
    }
    if cur.get("enabled") != Some(&json!(true)) {
        return Ok((!cur.is_empty()).then_some(Value::Object(cur)));
    }
    let taken: Vec<u16> = others.iter().filter_map(|s| port(s)).collect();
    let port = match cur.get("port").and_then(Value::as_u64) {
        Some(p) => p,
        None => u64::from((PORT_MIN..=PORT_MAX).find(|p| !taken.contains(p)).ok_or(format!("No free Reverb port in range {PORT_MIN}-{PORT_MAX}"))?),
    };
    if !(u64::from(PORT_MIN)..=u64::from(PORT_MAX)).contains(&port) {
        return Err(format!("Reverb port must be an integer between {PORT_MIN} and {PORT_MAX}"));
    }
    let port = port as u16;
    if let Some(s) = others.iter().find(|s| self::port(s) == Some(port)) {
        return Err(format!("Reverb port {port} is already used by site \"{}\"", s.name));
    }
    let unchanged = current.and_then(|c| c["port"].as_u64()) == Some(u64::from(port));
    if !unchanged && port_in_use(port) {
        return Err(format!("Port {port} is already in use by another program."));
    }
    cur.insert("port".into(), json!(port));
    cur.insert("enabled".into(), json!(true));
    Ok(Some(Value::Object(cur)))
}

/// suggestReverbEnv: the browser reaches Reverb through the site's HTTPS port.
pub fn suggest_env(hostname: &str, ssl_port: u16, reverb_port: u16) -> Vec<(&'static str, String)> {
    vec![
        ("REVERB_HOST", hostname.to_string()),
        ("REVERB_PORT", ssl_port.to_string()),
        ("REVERB_SCHEME", "https".into()),
        ("REVERB_SERVER_HOST", "127.0.0.1".into()),
        ("REVERB_SERVER_PORT", reverb_port.to_string()),
        ("VITE_REVERB_HOST", "${REVERB_HOST}".into()),
        ("VITE_REVERB_PORT", "${REVERB_PORT}".into()),
        ("VITE_REVERB_SCHEME", "${REVERB_SCHEME}".into()),
    ]
}

/// formatReverbEnvSuggestion: the lines as they go into .env.
pub fn suggestion_text(values: &[(&str, String)]) -> String {
    values.iter().map(|(k, v)| crate::base::env_file::format_line(k, v)).collect::<Vec<_>>().join("\n")
}

/// applyReverbEnv: the managed keys into the app's .env (core/.env on a core/ site).
pub fn apply_env(app_dir: &Path, hostname: &str, ssl_port: u16, reverb_port: u16) -> Result<Vec<String>, String> {
    let env = app_dir.join(".env");
    if !env.is_file() {
        return Err(format!(".env not found in {}", app_dir.display()));
    }
    let values: Vec<(&str, String)> = suggest_env(hostname, ssl_port, reverb_port).into_iter().filter(|(k, _)| MANAGED_KEYS.contains(k)).collect();
    crate::base::env_file::upsert(&env, &values)
}

/// nginx: Reverb's own two paths only (regex, not prefix: `/app` would swallow /appointments,
/// envkit-releases #91).
pub fn nginx_locations(port: u16) -> String {
    let headers = "            proxy_http_version 1.1;\n            proxy_set_header Host $http_host;\n            proxy_set_header Scheme $scheme;\n            proxy_set_header SERVER_PORT $server_port;\n            proxy_set_header REMOTE_ADDR $remote_addr;\n            proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n            proxy_set_header Upgrade $http_upgrade;\n            proxy_set_header Connection \"Upgrade\";\n";
    format!(
        "        location ~ ^/app/[A-Za-z0-9_-]+$ {{\n{headers}            proxy_pass http://127.0.0.1:{port};\n        }}\n        location ~ ^/apps/ {{\n{headers}            proxy_pass http://127.0.0.1:{port};\n        }}\n"
    )
}

/// Apache (reverbDirectives): the same two paths, a websocket rule ahead of the HTTP ones
/// (mod_proxy_wstunnel).
pub fn apache_directives(port: u16) -> String {
    let up = format!("127.0.0.1:{port}");
    format!(
        "  ProxyPreserveHost On\n  RewriteEngine On\n  RewriteCond %{{HTTP:Upgrade}} =websocket [NC]\n  RewriteRule ^/(app/[A-Za-z0-9_-]+|apps/.*)$ \"ws://{up}/$1\" [P,L]\n  ProxyPassMatch \"^/(app/[A-Za-z0-9_-]+)$\" \"http://{up}/$1\"\n  ProxyPassMatch \"^/(apps/.*)$\" \"http://{up}/$1\"\n  ProxyPassReverse /app  \"http://{up}/app\"\n  ProxyPassReverse /apps \"http://{up}/apps\""
    )
}

/// Caddy: the same two paths (reverbDirectives).
pub fn caddy_directives(port: u16) -> Vec<String> {
    vec![
        "@reverb path_regexp ^/app/[A-Za-z0-9_-]+$".into(),
        format!("reverse_proxy @reverb 127.0.0.1:{port}"),
        "@reverbApi path /apps/*".into(),
        format!("reverse_proxy @reverbApi 127.0.0.1:{port}"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(name: &str, reverb: Option<Value>) -> Site {
        Site { name: name.into(), reverb, ..Default::default() }
    }

    #[test]
    fn ports_are_picked_checked_and_kept() {
        let free = |_: u16| false;
        let a = site("a", Some(json!({ "enabled": true, "port": 8080 })));
        let others = [&a];
        assert_eq!(merge_patch(None, &json!({ "enabled": true }), &others, &free).unwrap(), Some(json!({ "enabled": true, "port": 8081 })));
        assert_eq!(merge_patch(None, &json!({ "enabled": true, "port": 8080 }), &others, &free).unwrap_err(), "Reverb port 8080 is already used by site \"a\"");
        assert_eq!(merge_patch(None, &json!({ "enabled": true, "port": 9000 }), &others, &free).unwrap_err(), "Reverb port must be an integer between 8080 and 8099");
        assert_eq!(merge_patch(None, &json!({ "enabled": true, "port": 8085 }), &others, &|p| p == 8085).unwrap_err(), "Port 8085 is already in use by another program.");
        // Its own port, unchanged, is not checked against the OS (Reverb itself holds it).
        let mine = json!({ "enabled": true, "port": 8085 });
        assert_eq!(merge_patch(Some(&mine), &json!({ "enabled": true }), &others, &|_| true).unwrap(), Some(mine.clone()));
        // Off keeps the port; port null clears it.
        assert_eq!(merge_patch(Some(&mine), &json!({ "enabled": false }), &others, &free).unwrap(), Some(json!({ "enabled": false, "port": 8085 })));
        assert_eq!(merge_patch(Some(&json!({ "enabled": false, "port": 8085 })), &json!({ "port": null }), &others, &free).unwrap(), Some(json!({ "enabled": false })));
    }

    #[test]
    fn env_values_and_locations() {
        let v = suggest_env("shop.test", 443, 8081);
        assert_eq!(suggestion_text(&v).lines().next(), Some("REVERB_HOST=\"shop.test\""));
        assert!(suggestion_text(&v).contains("VITE_REVERB_PORT=\"${REVERB_PORT}\""));
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(".env"), "APP_NAME=Shop\nREVERB_APP_KEY=secret\nREVERB_PORT=8080\n").unwrap();
        let changed = apply_env(tmp.path(), "shop.test", 8443, 8081).unwrap();
        assert!(changed.contains(&"REVERB_PORT".to_string()) && changed.contains(&"REVERB_HOST".to_string()));
        let text = std::fs::read_to_string(tmp.path().join(".env")).unwrap();
        assert!(text.contains("REVERB_APP_KEY=secret") && text.contains("REVERB_PORT=\"8443\"") && text.contains("REVERB_SERVER_PORT=\"8081\""), "{text}");
        assert!(nginx_locations(8081).contains("location ~ ^/app/[A-Za-z0-9_-]+$ {") && nginx_locations(8081).contains("location ~ ^/apps/ {"));
        assert!(!installed(tmp.path()));
        std::fs::write(tmp.path().join("composer.json"), r#"{"require":{"laravel/reverb":"^1.0"}}"#).unwrap();
        assert!(installed(tmp.path()));
    }
}
