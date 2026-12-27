//! Per-site proxy routes (Electron's shared/proxy-routes.ts): path prefixes a site's vhost
//! forwards to other local ports before its own catch-all, so one `.test` host can front
//! several backends (api.shop.test/users → :4001, /orders → :4002).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Most routes a site can carry; a guard against a runaway patch, not a product limit.
pub const MAX_ROUTES: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// Normalized: leading '/', no trailing '/', never just '/'.
    pub path: String,
    pub port: u16,
    /// Forward without the prefix: /users/42 reaches the upstream as /42.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strip_prefix: bool,
}

impl Route {
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "path": self.path, "port": self.port });
        if self.strip_prefix {
            v["strip_prefix"] = json!(true);
        }
        v
    }
}

fn message(problem: &str) -> String {
    match problem {
        "pathRequired" => "Enter a path for every route.".into(),
        "pathSlash" => "A route path must start with \"/\".".into(),
        "pathRoot" => "A route cannot be \"/\" alone — that is the whole site.".into(),
        "pathChars" => "A route path can use letters, digits and - . _ ~ / @ : + only (no spaces, quotes or braces).".into(),
        "pathDots" => "A route path cannot contain \"//\", \".\" or \"..\" segments.".into(),
        "pathDuplicate" => "Each route path can only be used once.".into(),
        "port" => "Enter a port between 1 and 65535.".into(),
        _ => format!("A site can have at most {MAX_ROUTES} proxy routes."),
    }
}

/// The error text Electron's ProxyRouteError carries.
fn error(problem: &str, index: Option<usize>, path: Option<&str>) -> String {
    let where_ = match (index, path.filter(|p| !p.is_empty())) {
        (Some(i), Some(p)) => format!("Proxy route {} ({p}): ", i + 1),
        (Some(i), None) => format!("Proxy route {}: ", i + 1),
        (None, _) => "Proxy routes: ".into(),
    };
    where_ + &message(problem)
}

/// Trim and drop trailing slashes: ` /users/ ` → `/users`. `/` stays `/`.
pub fn normalize_path(raw: &str) -> String {
    let p = raw.trim();
    let stripped = p.trim_end_matches('/');
    if stripped.is_empty() && p.starts_with('/') { "/".into() } else { stripped.into() }
}

/// Why one path is invalid (after normalization), or None. Anything with syntax meaning in
/// nginx (whitespace, quotes, braces, `;`, `$`, `#`, `%`-escapes) is out.
pub fn path_problem(raw: &str) -> Option<&'static str> {
    let p = normalize_path(raw);
    if p.is_empty() {
        return Some("pathRequired");
    }
    if !p.starts_with('/') {
        return Some("pathSlash");
    }
    if p == "/" {
        return Some("pathRoot");
    }
    if !p.chars().all(|c| c.is_ascii_alphanumeric() || "-._~/@:+".contains(c)) {
        return Some("pathChars");
    }
    if p[1..].split('/').any(|s| s.is_empty() || s == "." || s == "..") {
        return Some("pathDots");
    }
    None
}

/// A port as Electron's isValidProxyRoutePort reads it: an integer 1-65535, or such a string.
fn port_of(v: &Value) -> Option<u16> {
    let n = match v {
        Value::String(s) if !s.trim().is_empty() => s.trim().parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    (n.fract() == 0.0 && (1.0..=65535.0).contains(&n)).then_some(n as u16)
}

/// Validate and normalize a route list (the user's order is kept); the error names the first bad row.
pub fn normalize(input: &Value) -> Result<Vec<Route>, String> {
    let rows = match input {
        Value::Null => return Ok(vec![]),
        Value::Array(rows) => rows,
        _ => return Err(error("pathRequired", None, None)),
    };
    if rows.len() > MAX_ROUTES {
        return Err(error("tooMany", None, None));
    }
    let mut out: Vec<Route> = vec![];
    for (i, row) in rows.iter().enumerate() {
        let raw = row.get("path").and_then(Value::as_str).unwrap_or("");
        if let Some(problem) = path_problem(raw) {
            return Err(error(problem, Some(i), Some(raw.trim())));
        }
        let path = normalize_path(raw);
        if out.iter().any(|r| r.path == path) {
            return Err(error("pathDuplicate", Some(i), Some(&path)));
        }
        let port = row.get("port").and_then(port_of).ok_or_else(|| error("port", Some(i), Some(&path)))?;
        out.push(Route { path, port, strip_prefix: row.get("strip_prefix") == Some(&Value::Bool(true)) });
    }
    Ok(out)
}

/// The routes a hand-edited config holds, invalid rows dropped (never an error at load).
pub fn from_config(v: Option<&Value>) -> Vec<Route> {
    let Some(Value::Array(rows)) = v else { return vec![] };
    let mut out: Vec<Route> = vec![];
    for row in rows {
        let Some(raw) = row.get("path").and_then(Value::as_str) else { continue };
        let Some(port) = row.get("port").and_then(port_of) else { continue };
        if path_problem(raw).is_some() {
            continue;
        }
        let path = normalize_path(raw);
        if !out.iter().any(|r| r.path == path) {
            out.push(Route { path, port, strip_prefix: row.get("strip_prefix") == Some(&Value::Bool(true)) });
        }
    }
    out
}

/// Render order: longest path first, then by path.
pub fn for_render(routes: &[Route]) -> Vec<Route> {
    let mut v = routes.to_vec();
    v.sort_by(|a, b| b.path.len().cmp(&a.path.len()).then_with(|| a.path.cmp(&b.path)));
    v
}

/// nginx locations (nginxProxyRouteLocations): an exact location, so `/users` itself is
/// proxied rather than 301'd to `/users/`, and a `^~` prefix location that beats the regex
/// locations (`\.php$`). The original Host is passed through. With strip_prefix, proxy_pass
/// with a URI replaces the matched prefix.
pub fn nginx_locations(routes: &[Route], client_max_body_size: &str) -> String {
    for_render(routes)
        .iter()
        .map(|r| {
            let upstream = format!("http://127.0.0.1:{}{}", r.port, if r.strip_prefix { "/" } else { "" });
            let inner = format!(
                "client_max_body_size {client_max_body_size};\n            proxy_pass {upstream};\n            proxy_http_version 1.1;\n            proxy_set_header Host $http_host;\n            proxy_set_header X-Real-IP $remote_addr;\n            proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n            proxy_set_header X-Forwarded-Proto $scheme;\n            proxy_set_header Upgrade $http_upgrade;\n            proxy_set_header Connection \"upgrade\";\n            proxy_read_timeout 86400;\n            proxy_buffering off;"
            );
            format!(
                "        # Proxy route {p} → 127.0.0.1:{port}{strip}\n        location = {p} {{\n            {inner}\n        }}\n        location ^~ {p}/ {{\n            {inner}\n        }}\n",
                p = r.path,
                port = r.port,
                strip = if r.strip_prefix { " (prefix stripped)" } else { "" },
            )
        })
        .collect()
}

/// Apache (apacheProxyRouteDirectives): mod_rewrite [P] rules at the top of the vhost, longest
/// path first, so a route wins over the site's own handler; `^/users(/.*)?$` never matches
/// `/usersettings`. The original Host goes upstream, plus X-Forwarded-Proto.
pub fn apache_directives(routes: &[Route]) -> String {
    let routes = for_render(routes);
    if routes.is_empty() {
        return String::new();
    }
    let mut lines = vec!["  ProxyPreserveHost On".to_string(), "  ProxyRequests Off".into(), "  RewriteEngine On".into()];
    for r in &routes {
        let re = r.path.replace('.', "\\.").replace('+', "\\+");
        let up = format!("127.0.0.1:{}", r.port);
        let (pattern, target) = if r.strip_prefix { (format!("^{re}(?:/(.*))?$"), "/$1") } else { (format!("^({re}(?:/.*)?)$"), "$1") };
        lines.push(format!("  # Proxy route {} → {up}{}", r.path, if r.strip_prefix { " (prefix stripped)" } else { "" }));
        lines.push("  RewriteCond %{HTTP:Upgrade} =websocket [NC]".into());
        lines.push(format!("  RewriteRule \"{pattern}\" \"ws://{up}{target}\" [P,L]"));
        lines.push(format!("  RewriteRule \"{pattern}\" \"http://{up}{target}\" [P,L]"));
        lines.push(format!("  ProxyPassReverse \"{}/\" \"http://{up}{}/\"", r.path, if r.strip_prefix { "" } else { r.path.as_str() }));
        lines.push(format!("  <LocationMatch \"^{re}(/|$)\">"));
        lines.push("    RequestHeader set X-Forwarded-Proto \"expr=%{REQUEST_SCHEME}\"".into());
        lines.push("  </LocationMatch>".into());
    }
    lines.join("\n")
}

/// The MCP / bridge answer (proxyRoutesResult).
pub fn result(site: &str, hostname: &str, routes: &[Route]) -> Value {
    let rows: Vec<Value> = routes
        .iter()
        .map(|r| {
            let mut v = r.to_json();
            v["target"] = json!(format!("http://127.0.0.1:{}", r.port));
            v
        })
        .collect();
    json!({ "site": site, "hostname": hostname, "routes": rows, "max_routes": MAX_ROUTES })
}

/// MCP accepts the array or that array as JSON text (parseRoutesArg).
pub fn parse_arg(raw: Option<&Value>) -> Result<Value, String> {
    match raw {
        None | Some(Value::Null) => Ok(json!([])),
        Some(Value::String(t)) if t.trim().is_empty() => Ok(json!([])),
        Some(Value::String(t)) => serde_json::from_str(t.trim()).map_err(|_| "routes must be an array of { path, port, strip_prefix? } (or that array as JSON).".to_string()),
        Some(v) => Ok(v.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_and_render_order() {
        assert_eq!(normalize_path(" /users/ "), "/users");
        assert_eq!(normalize_path("//"), "/");
        for (raw, p) in [("", "pathRequired"), ("users", "pathSlash"), ("/", "pathRoot"), ("/a b", "pathChars"), ("/a/../b", "pathDots"), ("/a;", "pathChars"), ("/a//b", "pathDots")] {
            assert_eq!(path_problem(raw), Some(p), "{raw}");
        }
        assert_eq!(path_problem("/api/v1.2/@me:x+y~z"), None);

        let ok = normalize(&json!([{ "path": "/api/", "port": 4001 }, { "path": "/api/users", "port": "4002", "strip_prefix": true }])).unwrap();
        assert_eq!(ok, vec![Route { path: "/api".into(), port: 4001, strip_prefix: false }, Route { path: "/api/users".into(), port: 4002, strip_prefix: true }]);
        assert_eq!(normalize(&json!([{ "path": "/a", "port": 1 }, { "path": "/a/", "port": 2 }])).unwrap_err(), "Proxy route 2 (/a): Each route path can only be used once.");
        assert_eq!(normalize(&json!([{ "path": "/a", "port": 0 }])).unwrap_err(), "Proxy route 1 (/a): Enter a port between 1 and 65535.");
        assert_eq!(normalize(&json!([{ "path": "/a", "port": 1.5 }])).unwrap_err(), "Proxy route 1 (/a): Enter a port between 1 and 65535.");
        assert_eq!(normalize(&json!([{ "port": 1 }])).unwrap_err(), "Proxy route 1: Enter a path for every route.");
        assert_eq!(normalize(&json!("x")).unwrap_err(), "Proxy routes: Enter a path for every route.");
        let many: Vec<Value> = (0..51).map(|i| json!({ "path": format!("/p{i}"), "port": 80 })).collect();
        assert!(normalize(&json!(many)).unwrap_err().contains("at most 50"));
        assert_eq!(normalize(&Value::Null).unwrap(), vec![]);

        assert_eq!(for_render(&ok)[0].path, "/api/users", "longest first");
        let loaded = from_config(Some(&json!([{ "path": "/x/", "port": 9 }, { "path": "bad", "port": 9 }, { "path": "/x", "port": 8 }, { "path": "/y", "port": 70000 }])));
        assert_eq!(loaded, vec![Route { path: "/x".into(), port: 9, strip_prefix: false }]);

        let n = nginx_locations(&ok, "64m");
        assert!(n.find("location = /api/users").unwrap() < n.find("location = /api {").unwrap(), "{n}");
        assert!(n.contains("location ^~ /api/users/ {") && n.contains("proxy_pass http://127.0.0.1:4002/;") && n.contains("proxy_pass http://127.0.0.1:4001;"));
        assert!(n.contains("client_max_body_size 64m;") && n.contains("proxy_set_header Host $http_host;"));

        let r = result("shop", "shop.test", &ok);
        assert_eq!(r["routes"][1], json!({ "path": "/api/users", "port": 4002, "strip_prefix": true, "target": "http://127.0.0.1:4002" }));
        assert_eq!(parse_arg(Some(&json!("[{\"path\":\"/a\",\"port\":1}]"))).unwrap()[0]["port"], 1);
        assert!(parse_arg(Some(&json!("{"))).is_err());
    }
}
