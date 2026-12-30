//! Dot files under a site's folder are never served from disk. No generated vhost refused them, so
//! any site whose served folder holds a `.env`, a `.git/` or an `.npmrc` handed it out as a
//! download: on this PC, on the whole network with LAN access on, and through a share tunnel.
//!
//! The rule: an address with a segment that starts with a dot, at any depth, is a 404 when that
//! segment exists on disk. `.well-known` is the one exception (ACME, security.txt,
//! apple-app-site-association).
//! - Every dot name, not a list: a list misses the next tool's folder (`.vscode/sftp.json`,
//!   `.idea/`, `.docker/`, `.netrc`, `.terraform/`), and pages load nothing from dot folders. Build
//!   tools do write some (`dist/.vite/manifest.json`), for the back end to read off disk.
//! - Only when it exists: an app's own route with a dot segment (a repository browser's
//!   `/repo/blob/main/.env`) still reaches index.php. Nothing that exists is ever served.
//! - The address counts, not the folder: EnvKit's worktree sites live under `.worktrees/`.
//! - Only where files come off disk. A request proxied to a running server (a dev server, a
//!   production server, a proxy route, a share's Vite assets) is that server's to answer.

/// The path up to and including the first dot segment that isn't `.well-known` (PCRE).
const PCRE: &str = r"(?s)^(ENVKIT.*?/\.(?!well-known(?:/|$))[^/]*)";

/// nginx: a location in front of the site's other regex ones. `fallthrough` = the lines of the
/// site's `location /`, for a dot path that names nothing on disk.
pub fn nginx_location(fallthrough: &str) -> String {
    let re = PCRE.replace("ENVKIT", "?<envkit_dot>");
    format!(
        "        # Dot files and folders (.env, .git) are never served; .well-known is.\n        location ~ \"{re}\" {{\n            if (-e $document_root$envkit_dot) {{ return 404; }}\n{fallthrough}        }}\n"
    )
}

/// Apache: vhost-level rules, ahead of the <Directory> rewrite and of a project's .htaccess.
pub fn apache_rules() -> String {
    let re = PCRE.replace("ENVKIT", "");
    let mut out = format!(
        "  # Dot files and folders (.env, .git) are never served; .well-known is.\n  RewriteEngine On\n  RewriteCond %{{REQUEST_URI}} \"{re}\"\n  RewriteCond %{{DOCUMENT_ROOT}}%1 -f [OR]\n  RewriteCond %{{DOCUMENT_ROOT}}%1 -d\n  RewriteRule ^ - [R=404,L]"
    );
    if cfg!(windows) {
        out.push('\n');
        out.push_str(APACHE_SHORT_NAMES);
    }
    out
}

/// NTFS gives `.env` a second name, `ENV~1`, and Apache opens it (nginx and Caddy don't). A file
/// asked for by a name with `~<digit>` that isn't its real one (LA-U: the name Apache's own
/// lookup finds) is a 404; a file really called `photo~1.jpg` is served.
const APACHE_SHORT_NAMES: &str = r#"  RewriteCond %{REQUEST_URI} "~[0-9]"
  RewriteCond %{DOCUMENT_ROOT}%{REQUEST_URI} -f [OR]
  RewriteCond %{DOCUMENT_ROOT}%{REQUEST_URI} -d
  RewriteCond "%{LA-U:REQUEST_FILENAME}|%{REQUEST_URI}" "!(?i)^[^|]*?(/[^|]*?)/?\|\1/?$"
  RewriteRule ^ - [R=404,L]"#;

/// Caddy's form of [`PCRE`]: Go's regexp has no lookahead, so "not `.well-known`" is spelled out.
/// `\` counts as a separator too: Caddy leaves `%5c` in the path and Windows opens it as one.
pub fn caddy_regexp() -> String {
    const KEEP: &str = "well-known";
    let mut other: Vec<String> = KEEP.char_indices().map(|(i, c)| format!(r"{}(?:[^/\\{}][^/\\]*)?", &KEEP[..i], if c == '-' { r"\-".into() } else { c.to_string() })).collect();
    other.push(format!(r"{KEEP}[^/\\]+"));
    format!(r"(?s)^(.*?[/\\]\.(?:{}))(?:[/\\]|$)", other.join("|"))
}

/// Caddy and FrankenPHP: a `route`, which Caddy runs before `respond`, `reverse_proxy`,
/// `php_fastcgi`, `php_server` and `file_server`, and which lets a dot path that names nothing on
/// disk go on to them. `vite`: the share block's Vite prefixes stay with the dev server.
pub fn caddy_directives(vite: bool) -> Vec<String> {
    let not_vite = if vite { format!("\n\t\tnot path_regexp {}", crate::services::caddy::VITE_PATHS) } else { String::new() };
    vec![
        format!("@envkit_dot {{\n\t\tpath_regexp envkit_dot `{}`{not_vite}\n\t}}", caddy_regexp()),
        "route @envkit_dot {\n\t\t@envkit_dot_exists file {\n\t\t\ttry_files {re.envkit_dot.1} {re.envkit_dot.1}/\n\t\t}\n\t\trespond @envkit_dot_exists 404\n\t}".into(),
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::settings::config::{Config, Site};
    use crate::base::paths::DataDir;
    use std::path::Path;

    fn put(root: &Path, files: &[&str]) {
        for f in files {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
    }

    /// One site of every kind that is served from disk (the first ten), then the proxied ones.
    fn config(tmp: &Path) -> (Config, DataDir, usize) {
        let mk = |name: &str, files: &[&str], s: Site| {
            let root = tmp.join(name);
            std::fs::create_dir_all(&root).unwrap();
            put(&root, files);
            Site { name: name.into(), root, ..s }
        };
        let kind = |f: &str| Site { framework: Some(f.into()), ..Default::default() };
        let rewrite = |r: &str| Site { rewrite: Some(r.into()), ..Default::default() };
        let mut sites = vec![
            mk("php", &["index.php"], kind("generic")),
            mk("wp", &["wp-config.php"], Site::default()),
            mk("static", &["index.html"], rewrite("static")),
            mk("spa", &["index.html"], rewrite("spa")),
            mk("think", &["index.php"], rewrite("thinkphp")),
            mk("bb", &["app.php"], rewrite("phpbb")),
            mk("viteoff", &["package.json", "vite.config.js", "index.html"], Site::default()),
            mk("viteprod", &["dist/index.html"], Site { serve_mode: Some("prod".into()), ..kind("vite") }),
            mk("hydeprod", &["_site/index.html"], Site { serve_mode: Some("prod".into()), ..kind("hyde") }),
            mk("octane", &["artisan", "public/index.php"], Site { octane: Some(serde_json::json!({ "enabled": true, "port": 8010 })), ..kind("laravel") }),
        ];
        let from_disk = sites.len();
        sites.push(mk("proxy", &[], Site { proxy_port: Some(3000), ..kind("proxy") }));
        sites.push(mk("vitelive", &["package.json"], Site { proxy_port: Some(5173), ..kind("vite") }));
        sites.push(mk("nodeprod", &["package.json"], Site { proxy_port: Some(3001), serve_mode: Some("prod".into()), ..kind("nextjs") }));
        (Config { tld: "test".into(), sites, ..Default::default() }, DataDir::new(tmp.join("data")), from_disk)
    }

    /// Every generated block whose text names `<site>.test`, split on `sep`.
    fn blocks<'a>(conf: &'a str, sep: &str, site: &str) -> Vec<&'a str> {
        let name = format!("{site}.test");
        conf.split(sep).filter(|b| b.split([' ', '\n', ';', '/', ',']).any(|w| w == name)).collect()
    }

    #[test]
    fn nginx_refuses_dot_files_on_every_site_served_from_disk() {
        let t = tempfile::tempdir().unwrap();
        let (mut cfg, data, from_disk) = config(t.path());
        cfg.sites[0].lan_ports = vec![8099];
        cfg.sites[0].share_subdomain = Some("demo".into());
        cfg.general.insert("default_site".into(), "php".into());
        let conf = crate::services::render::nginx_main(&cfg, &data).unwrap();
        for (i, s) in cfg.sites.iter().enumerate() {
            let b = blocks(&conf, "\n    server {", &s.name);
            assert!(!b.is_empty() && b.iter().all(|b| b.contains("(?<envkit_dot>") == (i < from_disk)), "{}: {b:#?}", s.name);
        }
        // Its share host, its own LAN port and localhost (the default site) too.
        for only in ["server_name demo.envkit.net", "listen 8099 default_server", "server_name localhost 127.0.0.1"] {
            let b = conf.split("\n    server {").find(|b| b.contains(only)).unwrap_or_else(|| panic!("{only}"));
            assert!(b.contains("(?<envkit_dot>"), "{only}: {b}");
        }
        // First of the regex locations: nginx takes the first that matches.
        let php = blocks(&conf, "\n    server {", "php")[0];
        assert!(php.find("envkit_dot").unwrap() < php.find(r"location ~ \.php$").unwrap());
        assert!(php.contains("{ return 404; }\n            try_files $uri $uri/ /index.php?$query_string;\n"), "a dot path not on disk goes on to the app: {php}");
    }

    #[test]
    fn apache_refuses_dot_files_on_every_site_served_from_disk() {
        let t = tempfile::tempdir().unwrap();
        let (mut cfg, data, from_disk) = config(t.path());
        cfg.sites[0].share_subdomain = Some("demo".into());
        cfg.sites[0].proxy_routes = crate::settings::proxy_routes::from_config(Some(&serde_json::json!([{ "path": "/api", "port": 4000 }])));
        let conf = crate::services::apache::render(&cfg, &data, &Default::default(), &|s: &str| s.to_string());
        for (i, s) in cfg.sites.iter().enumerate() {
            let b = blocks(&conf, "<VirtualHost ", &s.name);
            assert!(b.len() >= 2 && b.iter().all(|b| b.contains("RewriteCond %{DOCUMENT_ROOT}%1 -f [OR]") == (i < from_disk)), "{}: {b:#?}", s.name);
        }
        let share = conf.split("<VirtualHost ").find(|b| b.contains("ServerName demo.envkit.net")).unwrap();
        assert!(share.contains("%{DOCUMENT_ROOT}%1"), "{share}");
        let php = blocks(&conf, "<VirtualHost ", "php")[0];
        assert!(php.find("# Proxy route /api").unwrap() < php.find("%{DOCUMENT_ROOT}%1").unwrap(), "a proxy route is the other server's: {php}");
        assert!(php.find("%{DOCUMENT_ROOT}%1").unwrap() < php.find("<Directory ").unwrap());
        assert_eq!(php.contains("LA-U:REQUEST_FILENAME"), cfg!(windows));
    }

    #[test]
    fn caddy_and_frankenphp_refuse_dot_files_on_every_site_served_from_disk() {
        let t = tempfile::tempdir().unwrap();
        let (mut cfg, data, from_disk) = config(t.path());
        cfg.sites[0].share_subdomain = Some("demo".into());
        cfg.sites[0].share_allow = vec!["vite".into()];
        put(&cfg.sites[0].root, &["public/hot"]);
        std::fs::write(cfg.sites[0].root.join("public").join("hot"), "http://127.0.0.1:5173").unwrap();
        for engine in [crate::services::caddy::Engine::Caddy, crate::services::caddy::Engine::FrankenPhp] {
            let conf = crate::services::caddy::render_for(&cfg, &data, engine);
            let body = |name: &str| conf.split(&format!("(envkit_site_{name}) {{\n")).nth(1).unwrap_or_else(|| panic!("{name}: {conf}")).split("\n}").next().unwrap();
            for (i, s) in cfg.sites.iter().enumerate() {
                assert_eq!(body(&s.name).contains("route @envkit_dot {"), i < from_disk, "{}: {}", s.name, body(&s.name));
            }
            assert!(!body("php").contains("not path_regexp"));
            assert!(body("php_share").contains("route @envkit_dot {") && body("php_share").contains("not path_regexp ^/(@|__vite_ping|resources/|node_modules/)"), "{}", body("php_share"));
            // Production with the dev server off is the built folder, never the project's.
            let built = body("viteprod");
            assert!(built.contains("viteprod/dist\"") && !built.contains("php_fastcgi") && !built.contains("php_server"), "{built}");
            assert!(built.contains("respond @envkit_php_source 404"), "PHP source is no download either: {built}");
        }
    }

    #[test]
    fn caddys_pattern_takes_every_dot_segment_but_well_known() {
        let re = regex::Regex::new(&caddy_regexp()).unwrap();
        let hit = |p: &str| re.captures(p).map(|c| c[1].to_string());
        for (path, first) in [
            ("/.env", "/.env"), ("/.git/config", "/.git"), ("/a/b/.env.local", "/a/b/.env.local"), ("/.well-known/.env", "/.well-known/.env"), ("/.well-knownx/a", "/.well-knownx"),
            ("/.well/a", "/.well"), ("/.wellknown", "/.wellknown"), ("/.w", "/.w"), ("/.x\\y", "/.x"), ("/a\\.env", "/a\\.env"), ("/.WELL-KNOWN/x", "/.WELL-KNOWN"), ("/a\n/.env", "/a\n/.env"), ("/.é/x", "/.é"),
        ] {
            assert_eq!(hit(path).as_deref(), Some(first), "{path:?}");
        }
        for path in ["/", "/index.php", "/a.b/c.d", "/v1.2/x", "/.well-known", "/.well-known/acme-challenge/a.b", "/sub/.well-known/x", "/a..b"] {
            assert_eq!(hit(path), None, "{path:?}");
        }
    }
}
