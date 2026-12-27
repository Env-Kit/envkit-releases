//! On-demand Xdebug (Electron's xdebug-ext.ts, reconcileXdebugPhp and the nginx/Caddy routing):
//! with `general.xdebug` on and the default PHP carrying the extension, a second PHP (the
//! "twin") runs with Xdebug loaded on its own port. Requests with an Xdebug trigger (the
//! XDEBUG_SESSION cookie, ?XDEBUG_SESSION_START or ?XDEBUG_TRIGGER) to sites on the default PHP
//! go to the twin; everything else stays on the fast PHP. Xdebug is never turned on in php.ini.
use crate::settings::config::Config;
use crate::base::paths::DataDir;
use std::path::{Path, PathBuf};

/// Electron's PHP_XDEBUG_PORT.
pub const DEFAULT_PORT: u16 = 9100;

/// The twin's port: 9100, or ENVKIT_XDEBUG_PORT (tests on a shared machine).
pub fn port() -> u16 {
    std::env::var("ENVKIT_XDEBUG_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_PORT)
}

/// findXdebugExtension: `ext/php_xdebug.dll` on Windows; on unix `ext/xdebug.so`,
/// `lib/php/extensions/xdebug.so`, then the versioned extension folders.
pub fn find_extension(php_root: &Path) -> Option<PathBuf> {
    let is = |p: PathBuf| p.is_file().then_some(p);
    if cfg!(windows) {
        return is(php_root.join("ext").join("php_xdebug.dll"));
    }
    if let Some(p) = is(php_root.join("ext").join("xdebug.so")).or_else(|| is(php_root.join("lib/php/extensions/xdebug.so"))) {
        return Some(p);
    }
    for base in [php_root.join("lib/php/extensions"), php_root.join("lib/extensions")] {
        let Ok(rd) = std::fs::read_dir(&base) else { continue };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        if let Some(p) = dirs.into_iter().find_map(|d| is(d.join("xdebug.so"))) {
            return Some(p);
        }
    }
    None
}

/// The default PHP's binary (php-fpm / php-cgi.exe), as apply_php_ini finds it.
pub fn default_php_bin(data: &DataDir) -> Option<PathBuf> {
    crate::settings::manifest::builtin().ok()?.into_iter().find(|m| m.id == "php")?.resolve_binary(data)
}

/// The Xdebug extension of the default PHP when on-demand Xdebug is on (Electron's
/// xdebugActive / xdebugDllForActive), else None.
pub fn active_extension(cfg: &Config, data: &DataDir) -> Option<PathBuf> {
    if cfg.general.get("xdebug").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    find_extension(&crate::services::pecl::php_root_of(&default_php_bin(data)?))
}

/// The twin's port for a site on `php_port`: only sites on the default PHP have a twin.
pub fn route_port(cfg: &Config, data: &DataDir, php_port: u16) -> Option<u16> {
    (php_port == cfg.ports.php_fpm).then(|| active_extension(cfg, data)).flatten().map(|_| port())
}

/// The Xdebug settings of the twin (Electron's buildPhpCgiSpawn), as pairs. `quiet`: see
/// `quiet_log`. `own_host`: see `own_host`; EnvKit's address is then left out.
/// `discover_client_host` stays off: on, Xdebug connects to whatever address a request names in
/// X-Forwarded-For, so any visitor could point it at a machine of theirs.
pub fn settings(ext: &Path, quiet: bool, own_host: bool) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![
        ("zend_extension".into(), ext.to_string_lossy().replace('\\', "/")),
        ("xdebug.mode".into(), "debug,develop".into()),
        ("xdebug.start_with_request".into(), "trigger".into()),
    ];
    if !own_host {
        out.push(("xdebug.client_host".into(), "127.0.0.1".into()));
    }
    out.push(("xdebug.client_port".into(), "9003".into()));
    out.push(("xdebug.discover_client_host".into(), "0".into()));
    if quiet {
        out.push(("xdebug.log_level".into(), "0".into()));
    }
    out
}

/// The user's php.ini names the computer their IDE runs on (`xdebug.client_host`).
pub fn own_host(php_ini: &str) -> bool {
    crate::services::php_ini::get(php_ini, "xdebug.client_host").is_some_and(|v| !v.trim().is_empty())
}

/// Whether the twin runs with `xdebug.log_level=0`. Without an IDE listening, Xdebug logs
/// "Time-out connecting to debugging client" for every request it handles (into PHP's error log:
/// log_errors is on, as in Electron); with PhpStorm breakpoint routing that is every request to
/// a flagged site. So: only while that routing is on, and never over the user's own choice
/// (`xdebug.log_level` or `xdebug.log` in their php.ini). Electron sets no log level.
pub fn quiet_log(breakpoints_on: bool, php_ini: &str) -> bool {
    breakpoints_on && ["xdebug.log_level", "xdebug.log"].iter().all(|k| crate::services::php_ini::get(php_ini, k).is_none())
}

/// `-d` arguments for php-cgi (Windows) and php-fpm (unix).
pub fn cgi_args(ext: &Path, quiet: bool, own_host: bool) -> Vec<String> {
    settings(ext, quiet, own_host).into_iter().flat_map(|(k, v)| ["-d".to_string(), format!("{k}={v}")]).collect()
}

/// nginx: the trigger routing in place of `fastcgi_pass 127.0.0.1:<php>;`, for the browser on this
/// computer only (`visitor`).
pub fn nginx_pass(php_port: u16, xdebug_port: u16) -> String {
    nginx_route(php_port, xdebug_port, None)
}

/// nginx_pass, plus PhpStorm breakpoint routing (Electron's breakpointRoute): while `flag` (the
/// site's flag file, quoted) exists, every request goes to the twin with an XDEBUG_SESSION
/// cookie added. nginx checks the file per request, so a flip needs no reload. The vhost then
/// passes `$envkit_cookie` as HTTP_COOKIE.
pub fn nginx_pass_with_breakpoints(php_port: u16, xdebug_port: u16, flag: Option<&str>) -> String {
    nginx_route(php_port, xdebug_port, flag)
}

/// The visitor guard is the last `if`: it takes back what the ones before it set.
fn nginx_route(php_port: u16, xdebug_port: u16, flag: Option<&str>) -> String {
    let (route, reset) = match flag {
        Some(flag) => (
            format!(
                "set $envkit_cookie $http_cookie;\n            \
                 if (-f {flag}) {{ set $php_upstream 127.0.0.1:{xdebug_port}; set $envkit_cookie \"$http_cookie; XDEBUG_SESSION={}\"; }}\n            ",
                crate::sites::xdebug_breakpoints::IDEKEY
            ),
            " set $envkit_cookie $http_cookie;",
        ),
        None => (String::new(), ""),
    };
    format!(
        "set $php_upstream 127.0.0.1:{php_port};\n            \
         if ($http_cookie ~* \"XDEBUG_SESSION\") {{ set $php_upstream 127.0.0.1:{xdebug_port}; }}\n            \
         if ($arg_XDEBUG_SESSION_START) {{ set $php_upstream 127.0.0.1:{xdebug_port}; }}\n            \
         if ($arg_XDEBUG_TRIGGER) {{ set $php_upstream 127.0.0.1:{xdebug_port}; }}\n            \
         {route}if ($envkit_visitor != \"local\") {{ set $php_upstream 127.0.0.1:{php_port};{reset} }}\n            \
         fastcgi_pass $php_upstream;"
    )
}

/// Caddy: the same triggers, for the browser on this computer only. `{http.request.cookie.X} != ""`
/// is true for a request without that cookie up to Caddy 2.11.4 at least, so the functions of the
/// `header` and `query` matchers look for it.
pub fn caddy_matcher() -> String {
    format!(
        "@xdebug {{\n{}\t\texpression `header({{'Cookie': '*XDEBUG_SESSION*'}}) || query({{'XDEBUG_SESSION_START': '*'}}) || query({{'XDEBUG_TRIGGER': '*'}})`\n\t}}",
        crate::services::visitor::caddy_local_lines("\t\t")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `discover_client_host=1` made the twin connect to any address a visitor put
    /// into X-Forwarded-For.
    #[test]
    fn the_twin_never_calls_an_address_from_a_request() {
        for own in [false, true] {
            let s = settings(Path::new("/x/xdebug.so"), false, own);
            assert!(s.contains(&("xdebug.discover_client_host".into(), "0".into())), "{s:?}");
            assert_eq!(s.iter().any(|(k, _)| k == "xdebug.client_host"), !own, "{s:?}");
        }
        assert_eq!(cgi_args(Path::new("/x/xdebug.so"), true, true).len(), 12);
        assert!(own_host("xdebug.client_host = 192.168.1.20\n") && !own_host(";xdebug.client_host = 1\n"));
    }

    #[test]
    fn only_the_local_class_reaches_the_twin() {
        let plain = nginx_pass(9000, 9100);
        assert!(plain.ends_with("if ($envkit_visitor != \"local\") { set $php_upstream 127.0.0.1:9000; }\n            fastcgi_pass $php_upstream;"), "{plain}");
        let bp = nginx_pass_with_breakpoints(9000, 9100, Some("\"/f/shop.flag\""));
        assert!(bp.ends_with("if ($envkit_visitor != \"local\") { set $php_upstream 127.0.0.1:9000; set $envkit_cookie $http_cookie; }\n            fastcgi_pass $php_upstream;"), "{bp}");
        assert_eq!(bp.matches("$envkit_visitor").count(), 1, "one guard, the last if: {bp}");
        let n = crate::services::visitor::nginx_set(false);
        let c = caddy_matcher();
        for h in ["cf_ray", "x_forwarded_for", "x_forwarded_host", "forwarded"] {
            assert!(n.contains(&format!("$http_{h}")), "{n}");
        }
        assert!(!c.contains("!="), "a missing cookie is no trigger: {c}");
        for h in ["Cf-Ray", "X-Forwarded-For", "X-Forwarded-Host", "Forwarded"] {
            assert!(c.contains(&format!("not header {h} *")), "{c}");
        }
        assert_eq!(crate::services::visitor::nginx_set(true), "        set $envkit_visitor share;\n");
    }

    #[test]
    fn finds_the_extension_and_renders_the_twin_settings() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        assert_eq!(find_extension(root), None);
        if cfg!(windows) {
            std::fs::create_dir_all(root.join("ext")).unwrap();
            std::fs::write(root.join("ext/php_xdebug.dll"), "").unwrap();
            assert_eq!(find_extension(root), Some(root.join("ext").join("php_xdebug.dll")));
        } else {
            let versioned = root.join("lib/php/extensions/no-debug-non-zts-20230831");
            std::fs::create_dir_all(&versioned).unwrap();
            std::fs::write(versioned.join("xdebug.so"), "").unwrap();
            assert_eq!(find_extension(root), Some(versioned.join("xdebug.so")));
            std::fs::create_dir_all(root.join("ext")).unwrap();
            std::fs::write(root.join("ext/xdebug.so"), "").unwrap();
            assert_eq!(find_extension(root), Some(root.join("ext/xdebug.so")), "ext/ first");
        }
        assert!(!cgi_args(Path::new("/x/xdebug.so"), false, false).iter().any(|a| a.starts_with("xdebug.log_level")), "Xdebug's own default unless asked");
        assert!(quiet_log(true, "[PHP]\nmemory_limit = 1G\n"));
        assert!(!quiet_log(false, ""), "only while breakpoint routing is on");
        assert!(!quiet_log(true, "xdebug.log_level = 7\n") && !quiet_log(true, "xdebug.log = \"C:/x.log\"\n"), "the user's own choice wins");
        let args = cgi_args(Path::new(r"C:\php\ext\php_xdebug.dll"), true, false);
        assert_eq!(args[..2], ["-d".to_string(), "zend_extension=C:/php/ext/php_xdebug.dll".to_string()]);
        assert!(args.contains(&"xdebug.start_with_request=trigger".to_string()) && args.contains(&"xdebug.log_level=0".to_string()) && args.len() == 14);
        let pass = nginx_pass(9000, 9100);
        assert!(pass.starts_with("set $php_upstream 127.0.0.1:9000;") && pass.contains("if ($arg_XDEBUG_TRIGGER) { set $php_upstream 127.0.0.1:9100; }") && pass.ends_with("fastcgi_pass $php_upstream;"), "{pass}");
    }
}
