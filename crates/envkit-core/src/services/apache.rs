//! Apache httpd for Windows (Electron's engine/render/apache.ts and bundled/apache-configure.ts)
//! and macOS, for when Apache is the active web server. On macOS (EnvKit's own build, the stock
//! source-built httpd.conf) PHP is the version's php-fpm through mod_proxy_fcgi ([`Php::fpm_port`]),
//! httpd runs in the foreground (`-DFOREGROUND`), and the rest below is the same. On Windows: PHP runs through mod_fcgid: Apache spawns the
//! site's PHP version's php-cgi.exe itself (FcgidWrapper), with PHPRC pointing it at the php.ini
//! this build renders for that version, so Apache needs no php-cgi on a FastCGI port. The stock
//! Apache Lounge httpd.conf is patched in place (ServerRoot, modules, an EnvKit include block that
//! pulls in the generated vhosts) and its `Listen` lines are moved to Settings → Ports, and to
//! loopback with LAN access off, with the originals kept in markers so a file is restored byte
//! for byte. Windows httpd has no graceful reload, so a changed config is a restart.
//!
//! Ported: PHP sites (rewrite templates incl. ThinkPHP), dev-server and production Node sites,
//! reverse-proxy sites, the sleep page, proxy routes, browser auto-refresh, Reverb, Octane,
//! force-HTTPS, aliases and phpMyAdmin, behind a first vhost that answers unknown names with a
//! 404 (nginx's unknown-host server does the same) and a `localhost`/`127.0.0.1` vhost serving
//! Settings → Default site, else that 404 (this build has no dashboard), share host
//! vhost pairs (password, link rewrite) and the share-host catch-all Included last. Not yet:
//! the Mercure, pgAdmin and mongo-express
//! vhosts, Adminer, Xdebug/Dumps and the per-project error log (FcgidInitialEnv), and seeding
//! the custom vhost folder (it is Included, and a Custom config site is left to it).
//! LAN ports (`settings::lan`) are a `Listen` and a vhost of their own in the sites file; the
//! vhost for this computer's IP address is the very last one, after the share-host catch-all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use regex::{Captures, NoExpand, Regex};

use crate::settings::config::{Config, Site};
use crate::base::paths::DataDir;
use crate::services::render::ShareBlock;

pub const SITES_CONF: &str = "envkit-apache.conf";
/// The share-host catch-all, Included after the sites AND the custom vhosts.
pub const SHARE_FALLBACK_CONF: &str = "envkit-apache-share-fallback.conf";

/// The certificate name of the default vhost (`certs/sites/<name>.crt`); never a site name.
pub const DEFAULT_CERT: &str = "_localhost";
/// The ServerName of the first vhost, the 404 for names no vhost claims; a name nobody sends.
const UNKNOWN_HOST: &str = "envkit-unknown-host.invalid";

/// Our own copy on the `services` mirror first (self-host policy), Apache Lounge's after it.
pub const MOD_FCGID_URLS: &[&str] = &[
    "https://github.com/Env-Kit/envkit-releases/releases/download/services/mod_fcgid-2.3.10-win64-VS18.zip",
    "https://www.apachelounge.com/download/VS18/modules/mod_fcgid-2.3.10-win64-VS18.zip",
];
/// sha256 of that zip (the mirror's copy and Apache Lounge's are the same file).
pub const MOD_FCGID_SHA256: &str = "a92808ef3069366c8fcc939f5449f119ed4f0e37eda5575d1fe265e6937ab88a";

/// What Apache binds with LAN access on: a bare `Listen 80` also takes [::], so it is pinned
/// to IPv4 like nginx's `listen 80`.
pub const IPV4_ANY: &str = "0.0.0.0";

pub fn dir(data: &DataDir) -> PathBuf {
    data.conf("apache")
}

pub fn sites_conf_path(data: &DataDir) -> PathBuf {
    dir(data).join(SITES_CONF)
}

/// The share catch-all file (renderApacheShareFallback).
pub fn share_fallback_conf_path(data: &DataDir) -> PathBuf {
    dir(data).join(SHARE_FALLBACK_CONF)
}

/// Empty docroot for the share catch-all: nothing can ever be served from it.
pub fn share_fallback_root(data: &DataDir) -> PathBuf {
    data.root().join("generated").join("share-fallback")
}

/// User-owned vhosts, IncludeOptional'd; the folder must exist or httpd stops.
pub fn custom_dir(data: &DataDir) -> PathBuf {
    dir(data).join("custom")
}

/// The default vhost's DocumentRoot: an empty folder, nothing is served from it.
pub fn default_root(data: &DataDir) -> PathBuf {
    dir(data).join("default")
}

/// CacheRoot for production Node servers (mod_cache_disk).
pub fn cache_dir(data: &DataDir) -> PathBuf {
    dir(data).join("cache")
}

/// The folder a vhost's ErrorLog/CustomLog live in; httpd won't start without it.
pub fn site_log_dir(data: &DataDir, log: &str) -> PathBuf {
    data.root().join("logs").join("sites").join(log)
}

fn fwd(p: &Path) -> String {
    crate::services::render::config_path(p).replace('\\', "/")
}

fn q(p: &Path) -> String {
    crate::services::caddy::path_literal(p)
}

fn has_space(s: &str) -> bool {
    s.chars().any(char::is_whitespace)
}

/// The FcgidWrapper argument for `php_cgi`. mod_fcgid tokenizes the argument (apr_tokenize_to_argv)
/// after Apache has stripped its quotes, so a space splits the command ("Wrapper C:/New cannot
/// be accessed"). The 8.3 short name is preferred; without one the path is quoted again inside
/// the argument, forward-slashed (the tokenizer reads a backslash as an escape).
pub fn fcgid_wrapper_arg(php_cgi: &str, to_short: &dyn Fn(&str) -> String) -> String {
    let short = to_short(php_cgi).replace('\\', "/");
    if !has_space(&short) {
        return format!("\"{}\"", short.replace('"', "\\\""));
    }
    format!("\"\\\"{short}\\\"\"")
}

/// The Windows 8.3 short name of a path with a space; the path itself when it has no space or no
/// short name (8dot3 off).
pub fn short_path(p: &str) -> String {
    if !has_space(p) {
        return p.to_string();
    }
    crate::settings::manifest::short_path_name(Path::new(p)).map(|s| s.to_string_lossy().into_owned()).filter(|s| !has_space(s)).unwrap_or_else(|| p.to_string())
}

/// One PHP version: on Windows, mod_fcgid's php-cgi.exe and the folder of the php.ini it reads;
/// on macOS, the FastCGI port of that version's php-fpm (the same one nginx uses,
/// render::php_port_for), reached through mod_proxy_fcgi.
#[derive(Debug, Clone, PartialEq)]
pub struct Php {
    pub cgi: PathBuf,
    pub ini_dir: PathBuf,
    /// Set on macOS: PHP is the version's php-fpm unit on this port, not a php-cgi Apache spawns.
    pub fpm_port: Option<u16>,
    /// Its php.ini can't be read. The php-cgi Apache spawns would run on PHP's stock settings, so
    /// its PHP pages are refused until the file is repaired (side_files).
    pub blocked: bool,
}

/// The default PHP and every other installed version, by version.
#[derive(Debug, Clone, Default)]
pub struct PhpSet {
    pub default: Option<Php>,
    pub versions: BTreeMap<String, Php>,
}

impl PhpSet {
    /// The site's pinned version when it is installed, else the default.
    pub fn for_site(&self, site: &Site) -> Option<&Php> {
        site.php.as_ref().and_then(|v| self.versions.get(v)).or(self.default.as_ref())
    }
}

struct Ctx<'a> {
    cfg: &'a Config,
    data: &'a DataDir,
    php: &'a PhpSet,
    short: &'a dyn Fn(&str) -> String,
}

/// A name Apache would refuse (whitespace, quotes, braces) is dropped.
fn valid_host(h: &str) -> bool {
    !h.is_empty() && !h.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '{' | '}' | '<' | '>'))
}

/// mod_rewrite front-controller rules inside the <Directory>, so routing works without a
/// project .htaccess.
fn rewrite_directives(template: &str) -> String {
    let (front, rule) = match template {
        "static" => return String::new(),
        // ThinkPHP routes on its `s` query var (var_pathinfo), not REQUEST_URI.
        "thinkphp" => ("", "^(.*)$ index.php?s=/$1 [QSA,L]".to_string()),
        "spa" => ("index.html", String::new()),
        // phpBB's routes go through app.php (its own .htaccess says the same).
        "phpbb" => ("app.php", String::new()),
        _ => ("index.php", String::new()),
    };
    let rule = if rule.is_empty() { format!("^ {front} [L]") } else { rule };
    format!("    RewriteEngine On\n    RewriteCond %{{REQUEST_FILENAME}} !-f\n    RewriteCond %{{REQUEST_FILENAME}} !-d\n    RewriteRule {rule}")
}

/// PHP through mod_fcgid, guarded: without mod_fcgid.so a bare FcgidWrapper stops httpd with
/// "Invalid command", so PHP is then refused, never served as source. On macOS (fpm_port) it
/// goes to php-fpm through mod_proxy_fcgi, guarded the same way. In any case: a file made as
/// `INDEX.PHP` was sent as text. For the same reason the wrapper names no extension of its own.
fn php_handler(ctx: &Ctx, php: &Php) -> String {
    if let Some(port) = php.fpm_port {
        return format!(
            "  <IfModule proxy_fcgi_module>\n    <FilesMatch \"(?i)\\.php$\">\n      SetHandler \"proxy:fcgi://127.0.0.1:{port}\"\n    </FilesMatch>\n  </IfModule>\n  <IfModule !proxy_fcgi_module>\n    <FilesMatch \"(?i)\\.php$\">\n      Require all denied\n    </FilesMatch>\n  </IfModule>"
        );
    }
    if php.blocked {
        // One line, whatever the folder's name: the rest of a comment that breaks is a directive.
        let ini: String = php.ini_dir.join("php.ini").display().to_string().chars().filter(|c| !c.is_control()).collect();
        return format!("  # EnvKit can't read {ini}: no PHP with other settings instead.\n  <FilesMatch \"(?i)\\.php$\">\n    Require all denied\n  </FilesMatch>");
    }
    let arg = fcgid_wrapper_arg(&php.cgi.display().to_string(), ctx.short);
    // mod_fcgid hands php-cgi only PATH, SystemRoot, COMSPEC, PATHEXT and WINDIR. Without TEMP/TMP
    // PHP's temp dir is C:\Windows, which a normal user can't write: every file upload failed with
    // "unable to create a temporary file" (UPLOAD_ERR_NO_TMP_DIR), and WordPress backup plugins
    // answered 500 / "HTTP Error" (#249). Same folder php-cgi gets under nginx (envkitd's own).
    let temp = q(&std::env::temp_dir());
    format!(
        "  <IfModule fcgid_module>\n    FcgidInitialEnv TEMP {temp}\n    FcgidInitialEnv TMP {temp}\n    FcgidInitialEnv PHPRC {}\n    <FilesMatch \"(?i)\\.php$\">\n      Options +ExecCGI\n      SetHandler fcgid-script\n      FcgidWrapper {arg}\n    </FilesMatch>\n  </IfModule>\n  <IfModule !fcgid_module>\n    <FilesMatch \"(?i)\\.php$\">\n      Require all denied\n    </FilesMatch>\n  </IfModule>",
        q(&php.ini_dir)
    )
}

const PHPBB_PRIVATE: &str = r"config\.php|common\.php|cache|files|images/avatars/upload|includes|phpbb|store|vendor";

/// A filesystem-served body: <Directory> with the front-controller rewrite, plus the PHP handler.
/// Without a PHP, PHP files are refused, never served as source. `source`: the names PHP doesn't
/// run (`php_source`).
fn filesystem_body(ctx: &Ctx, doc_root: &Path, template: &str, php: Option<&Php>, reverb: &str, live: bool, source: &str) -> String {
    let rewrite = rewrite_directives(template);
    let rewrite = if rewrite.is_empty() { String::new() } else { format!("\n{rewrite}") };
    let dir = format!("  <Directory {}>\n    Options Indexes FollowSymLinks ExecCGI\n    AllowOverride All\n    Require all granted{rewrite}\n  </Directory>", q(doc_root));
    let live = if live { crate::sites::live_reload::apache_directives(crate::sites::live_reload::port()) } else { String::new() };
    let php = php.map_or_else(|| "  <FilesMatch \"(?i)\\.php$\">\n    Require all denied\n  </FilesMatch>".to_string(), |p| php_handler(ctx, p));
    // phpBB's private folders refused here too (case-insensitive: /STORE/ is the same folder on
    // Windows/macOS), not only through the project's .htaccess.
    let private = if template == "phpbb" { format!("  <LocationMatch \"(?i)^/({PHPBB_PRIVATE})(/|$)\">\n    Require all denied\n  </LocationMatch>") } else { String::new() };
    [crate::services::dot_paths::apache_rules(), crate::services::php_source::apache(source), live, reverb.to_string(), private, dir, php].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

/// The whole vhost to a dev server or a proxy site's backend (websocket-aware). Angular/Vite/Nuxt
/// dev servers reject the .test Host and get their own (ProxyPreserveHost Off); a proxy site's
/// backend is told the browser came over https.
fn dev_proxy_body(port: u16, rewrite_host: bool, forwarded_proto: bool) -> String {
    let up = format!("127.0.0.1:{port}");
    let proto = if forwarded_proto { "\n  RequestHeader set X-Forwarded-Proto \"expr=%{REQUEST_SCHEME}\"" } else { "" };
    format!(
        "  ProxyPreserveHost {}\n  ProxyRequests Off\n  ProxyErrorOverride Off\n  RewriteEngine On\n  RewriteCond %{{HTTP:Upgrade}} =websocket [NC]\n  RewriteRule ^/?(.*) \"ws://{up}/$1\" [P,L]\n  ProxyPass / \"http://{up}/\"\n  ProxyPassReverse / \"http://{up}/\"{proto}",
        if rewrite_host { "Off" } else { "On" }
    )
}

/// A production Node server, cached on disk (mod_cache_disk).
fn prod_proxy_body(port: u16, rewrite_host: bool) -> String {
    let up = format!("127.0.0.1:{port}");
    format!(
        "  ProxyPreserveHost {}\n  ProxyRequests Off\n  ProxyErrorOverride Off\n  CacheQuickHandler off\n  CacheEnable disk /\n  CacheHeader on\n  CacheDefaultExpire 600\n  CacheIgnoreNoLastMod On\n  RewriteEngine On\n  RewriteCond %{{HTTP:Upgrade}} =websocket [NC]\n  RewriteRule ^/?(.*) \"ws://{up}/$1\" [P,L]\n  ProxyPass / \"http://{up}/\"\n  ProxyPassReverse / \"http://{up}/\"",
        if rewrite_host { "Off" } else { "On" }
    )
}

const STATIC_ASSET_EXT_RE: &str = "js|css|mjs|png|jpe?g|gif|svg|webp|avif|ico|woff2?|ttf|eot|map";

/// A static production build: SPA fallback, long-lived caching for hashed assets.
/// `private`: see render.rs static_prod_locations.
fn static_prod_body(doc_root: &Path, private: bool) -> String {
    let scope = if private { "private" } else { "public" };
    format!(
        "{}\n  <Directory {}>\n    Options Indexes FollowSymLinks\n    AllowOverride All\n    Require all granted\n    RewriteEngine On\n    RewriteCond %{{REQUEST_FILENAME}} !-f\n    RewriteCond %{{REQUEST_FILENAME}} !-d\n    RewriteRule ^ index.html [L]\n  </Directory>\n  <FilesMatch \"\\.({STATIC_ASSET_EXT_RE})$\">\n    Header set Cache-Control \"{scope}, max-age=31536000, immutable\"\n  </FilesMatch>\n{}",
        crate::services::dot_paths::apache_rules(),
        q(doc_root),
        crate::services::php_source::apache(&crate::services::php_source::without_php())
    )
}

/// HydePHP's built site (render.rs hyde_static_locations): `/about` is about.html, a missing page
/// is its own 404.html, no single-page fallback.
fn hyde_static_body(doc_root: &Path) -> String {
    format!(
        "{}\n  <Directory {}>\n    Options FollowSymLinks\n    AllowOverride All\n    Require all granted\n    RewriteEngine On\n    RewriteCond %{{REQUEST_FILENAME}} !-f\n    RewriteCond %{{REQUEST_FILENAME}}.html -f\n    RewriteRule ^(.+)$ $1.html [L]\n  </Directory>\n  ErrorDocument 404 /404.html\n  Header set Cache-Control \"no-cache\"\n{}",
        crate::services::dot_paths::apache_rules(),
        q(doc_root),
        crate::services::php_source::apache(&crate::services::php_source::without_php())
    )
}

fn is_node(framework: &str) -> bool {
    crate::sites::framework::NODE_FRAMEWORKS.contains(&framework)
}

fn prod_proxied(cfg: &Config, site: &Site) -> bool {
    is_node(&site.framework()) && crate::sites::prod_serve::mode(site, cfg.default_serve_mode.as_deref()) == "prod" && crate::sites::prod_serve::kind(site) == crate::sites::prod_serve::Kind::Server
}

/// The document root and body of an awake site (Electron's siteServe). `share`: for its share hosts.
fn site_serve(ctx: &Ctx, site: &Site, share: Option<&ShareBlock>) -> (PathBuf, String) {
    use crate::sites::prod_serve::Kind;
    let framework = site.framework();
    let served = site.served_dir();
    if framework == "proxy" {
        return (served, dev_proxy_body(site.proxy_port.unwrap_or(80), false, true));
    }
    if is_node(&framework) {
        let rewrite_host = matches!(framework.as_str(), "angular" | "vite" | "nuxtjs");
        if crate::sites::prod_serve::mode(site, ctx.cfg.default_serve_mode.as_deref()) == "prod" {
            return match crate::sites::prod_serve::kind(site) {
                Kind::Server => {
                    let port = crate::sites::prod_serve::server_port(site).or(site.proxy_port).unwrap_or(3000);
                    (served, prod_proxy_body(port, rewrite_host))
                }
                Kind::Static(dir) => {
                    let root = dir.unwrap_or(served);
                    let body = if framework == "hyde" { hyde_static_body(&root) } else { static_prod_body(&root, share.is_some_and(|b| b.protected)) };
                    (root, body)
                }
            };
        }
        if let Some(port) = site.upstream_port() {
            // Hyde's preview needs to know the page was asked for over https (hyde::AUTOLOAD).
            return (served, dev_proxy_body(port, rewrite_host, framework == "hyde"));
        }
        // Dev server off: the built output, SPA-style.
        let body = filesystem_body(ctx, &served, "spa", None, "", false, &crate::services::php_source::without_php());
        return (served, body);
    }
    if let Some(port) = site.upstream_port() {
        return (served, dev_proxy_body(port, false, false));
    }
    let reverb = crate::sites::reverb::port(site).map(crate::sites::reverb::apache_directives).unwrap_or_default();
    if let Some(port) = crate::sites::octane::port(site) {
        let body = crate::sites::octane::apache_body(&q(&served), port, &reverb, &crate::services::php_source::with_php(Some(site)));
        return (served, body);
    }
    let template = site.rewrite.as_deref().unwrap_or(if framework == "wordpress" { "wordpress" } else { "laravel" });
    let mut body = filesystem_body(ctx, &served, template, ctx.php.for_site(site), &reverb, share.is_none() && crate::sites::live_reload::wanted(site), &crate::services::php_source::with_php(Some(site)));
    // The Dumps gate (debug::env_vars): FcgidInitialEnv belongs at VirtualHost level, not in
    // <Directory>; php-cgi ignores PHP_VALUE, so these are plain env params.
    // With php-fpm (macOS) mod_proxy_fcgi hands the request environment to PHP as FastCGI params,
    // so the same values go out as SetEnv; a bare FcgidInitialEnv there stops httpd ("Invalid
    // command", no mod_fcgid on macOS).
    if let Some(php) = ctx.php.for_site(site) {
        // The per-project PHP error log (and its rotated copy) is never served.
        body.push_str("\n  <FilesMatch \"(?i)^php_error\\.log(\\.1)?$\">\n    Require all denied\n  </FilesMatch>");
        // Its path goes out per request as SetEnv on both: mod_fcgid copies a FcgidInitialEnv
        // value into a 256-byte buffer (fcgid_conf.h INITENV_VAL_LEN, apr_cpystrn), so a long
        // project path would arrive cut short; SetEnv reaches PHP as a FastCGI param, uncut.
        if let Some((k, v)) = crate::sites::project_error_log::env_for(ctx.cfg, site) {
            body.push_str(&format!("\n  <IfModule env_module>\n    SetEnv {k} \"{}\"\n  </IfModule>", v.replace('"', "\\\"")));
        }
        let mut vars: Vec<(&str, String)> = crate::sites::debug::env_vars(ctx.data, site, ctx.cfg, share.is_some());
        if share.is_some() {
            vars.extend(crate::sharing::share_render::debug_off_env(site));
        }
        // On a share block SetEnv on both: a FcgidInitialEnv value belongs to the php-cgi process.
        if php.fpm_port.is_some() || share.is_some() {
            if !vars.is_empty() {
                body.push_str("\n  <IfModule env_module>");
                for (k, v) in &vars {
                    body.push_str(&format!("\n    SetEnv {k} \"{}\"", v.replace('"', "\\\"")));
                }
                body.push_str("\n  </IfModule>");
            }
        } else {
            for (k, v) in vars {
                body.push_str(&format!("\n  FcgidInitialEnv {k} \"{}\"", v.replace('"', "\\\"")));
            }
        }
    }
    (served, body)
}

/// A site's body with its proxy routes in front: mod_rewrite runs before ProxyPass and before
/// any <Directory> rewrite, so a matching route wins.
fn site_serve_with_routes(ctx: &Ctx, site: &Site, share: Option<&ShareBlock>) -> (PathBuf, String) {
    let (root, body) = site_serve(ctx, site, share);
    let routes = crate::settings::proxy_routes::apache_directives(&site.proxy_routes);
    let framework = site.framework();
    let app = framework != "proxy" && !is_node(&framework) && site.upstream_port().is_none();
    let vite = share.filter(|_| app).and_then(|_| crate::sharing::share_vite::for_share_block(site)).map(|(up, secure)| vite_directives(site, &up, secure)).unwrap_or_default();
    (root, [routes, vite, body].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"))
}

struct Vhost<'a> {
    name: &'a str,
    aliases: &'a [String],
    doc_root: &'a Path,
    log: &'a str,
    body: &'a str,
    cert: &'a (PathBuf, PathBuf),
    force_https: bool,
}

fn virtual_host(ctx: &Ctx, v: &Vhost, port: u16, ssl: bool, body: &str) -> String {
    let names = if v.aliases.is_empty() { format!("  ServerName {}", v.name) } else { format!("  ServerName {}\n  ServerAlias {}", v.name, v.aliases.join(" ")) };
    let ssl = if ssl { format!("\n  SSLEngine on\n  SSLCertificateFile {}\n  SSLCertificateKeyFile {}", q(&v.cert.0), q(&v.cert.1)) } else { String::new() };
    let logs = site_log_dir(ctx.data, v.log);
    format!(
        "<VirtualHost *:{port}>\n{names}\n  DocumentRoot {}\n  DirectoryIndex index.php index.html index.htm{ssl}\n{body}\n  ErrorLog {}\n  CustomLog {} common\n</VirtualHost>",
        q(v.doc_root),
        q(&logs.join("apache-error.log")),
        q(&logs.join("apache-access.log")),
    )
}

/// Force HTTPS: the http vhost only answers with a 301 to the same URL on HTTPS (SERVER_NAME is
/// the requested host without its port).
fn force_https_body(ssl_port: u16) -> String {
    let port = if ssl_port == 443 { String::new() } else { format!(":{ssl_port}") };
    format!("  RewriteEngine On\n  RewriteRule ^ https://%{{SERVER_NAME}}{port}%{{REQUEST_URI}} [R=301,L]")
}

/// Both the http and the https vhost of one name.
fn http_and_ssl(ctx: &Ctx, v: &Vhost) -> String {
    let (http, https) = (ctx.cfg.ports.apache_http, ctx.cfg.ports.apache_https);
    let plain = if v.force_https && http != https { force_https_body(https) } else { v.body.to_string() };
    [virtual_host(ctx, v, http, false, &plain), virtual_host(ctx, v, https, true, v.body)].join("\n\n")
}

/// A share whose visitors may use Vite (caddy.rs `vite_directives`): its path prefixes and its
/// HMR socket go on to the dev server. Ahead of the dot-file rules, since Vite serves
/// `/node_modules/.vite/`; Reverb's sockets stay Reverb's.
fn vite_directives(site: &Site, up: &str, secure: bool) -> String {
    let (http, ws) = if secure { ("https", "wss") } else { ("http", "ws") };
    let tls = if secure { "\n  SSLProxyEngine on\n  SSLProxyVerify none\n  SSLProxyCheckPeerCN off\n  SSLProxyCheckPeerName off\n  SSLProxyCheckPeerExpire off" } else { "" };
    let reverb = if crate::sites::reverb::port(site).is_some() { "\n  RewriteCond %{REQUEST_URI} \"!^/(app/[A-Za-z0-9_-]+$|apps/)\"" } else { "" };
    format!(
        "  # Vite dev server: the site lets its visitors use it.\n  ProxyPreserveHost On\n  ProxyRequests Off{tls}\n  RewriteEngine On\n  RewriteCond %{{HTTP:Upgrade}} =websocket [NC]{reverb}\n  RewriteRule \"^(.*)$\" \"{ws}://{up}$1\" [P,L,E=ENVKIT_VITE:1]\n  RewriteRule \"({}.*)$\" \"{http}://{up}$1\" [P,L,E=ENVKIT_VITE:1]\n  # Vite answers 403 for a host it doesn't know, and it can't know the share's.\n  RequestHeader set Host \"{up}\" env=ENVKIT_VITE",
        crate::services::caddy::VITE_PATHS
    )
}

/// Developer tools and EnvKit's own addresses are a 404 on a share: the first rewrite rules of the
/// vhost, so before proxy routes, ProxyPass and the project's .htaccess. Then the headers a visitor
/// has no say in (share_render::FORGED). The 404 has a text of its own: with an
/// `ErrorDocument 404 /index.php` in httpd.conf the app would open the tool after all.
fn share_guard(site: &Site) -> String {
    format!(
        "  ErrorDocument 404 \"Not found\"\n  RewriteEngine On\n  RewriteRule \"{}\" - [NC,R=404,L]\n  RewriteCond %{{THE_REQUEST}} \"^\\S+ {}\" [NC]\n  RewriteRule ^ - [R=404,L]\n{}",
        crate::sharing::share_tools::blocked_regex(site),
        crate::sharing::share_tools::DOT_DOT.trim_start_matches('^'),
        crate::sharing::share_render::apache_request_headers()
    )
}

/// A site's vhosts: the ones of its share, and its own. Apache takes the first vhost that fits a
/// name, a wildcard alias (`*.example.com`) included, and only the share's have its password and
/// its rules: in a file they stand before the own ones of every site.
struct SiteVhosts {
    share: Vec<String>,
    own: Vec<String>,
}

/// What a site serves on its own names. Asleep, or a project that waits for Prepare: only that page.
fn own_serve(ctx: &Ctx, site: &Site) -> (PathBuf, String) {
    match crate::services::not_ready_page::held_dir(ctx.data, site) {
        Some(dir) => {
            let body = crate::services::sleep_page::apache_body(&q(&dir));
            (dir, body)
        }
        None => site_serve_with_routes(ctx, site, None),
    }
}

/// A site's own plain-HTTP port for other devices. The only vhost on it, so it answers any Host.
/// The protocol is named: Apache takes 443 for HTTPS otherwise.
fn lan_vhost(ctx: &Ctx, site: &Site, port: u16) -> String {
    let host = site.hostname(&ctx.cfg.tld);
    let (root, body) = own_serve(ctx, site);
    let cert = Default::default();
    let v = Vhost { name: &host, aliases: &[], doc_root: &root, log: &site.name, body: &body, cert: &cert, force_https: false };
    format!("# LAN port of {}\nListen {IPV4_ANY}:{port} http\n{}", site.name, virtual_host(ctx, &v, port, false, &body))
}

/// The ServerName of the vhost for this computer's IP address; a name nobody sends.
const IP_HOST: &str = "envkit-ip-address.invalid";

/// The site this computer's IP address opens, on Apache's own HTTP port. Its names are wildcards
/// that fit every IPv4 address (this computer's changes), and some other names with three dots, so
/// it has to come after every other vhost: Apache takes the first that fits. The rule in front
/// refuses what is no address after all, and a tunnel's request.
fn ip_vhost(ctx: &Ctx, site: &Site) -> String {
    let (root, body) = own_serve(ctx, site);
    let body = format!("{REFUSE}\n  RewriteCond %{{HTTP_HOST}} \"!^[0-9]+\\.[0-9]+\\.[0-9]+\\.[0-9]+(:[0-9]+)?$\"\n  RewriteRule ^ - [R=404,L]\n{body}");
    let aliases: Vec<String> = (0..10).map(|d| format!("*.*.*.*{d}")).collect();
    let cert = Default::default();
    let v = Vhost { name: IP_HOST, aliases: &aliases, doc_root: &root, log: &site.name, body: &body, cert: &cert, force_https: false };
    virtual_host(ctx, &v, ctx.cfg.ports.apache_http, false, &body)
}

/// Never public: a request through a Cloudflare tunnel is refused.
const REFUSE: &str = "  RewriteEngine On\n  RewriteCond %{HTTP:Cf-Ray} .\n  RewriteRule ^ - [R=404,L]";

fn site_vhosts(ctx: &Ctx, site: &Site) -> SiteVhosts {
    let host = site.hostname(&ctx.cfg.tld);
    if !valid_host(&host) {
        return SiteVhosts { share: vec![], own: vec![format!("# {}: no valid hostname — skipped", site.name)] };
    }
    // A local primary's real-domain aliases on Let's Encrypt get a vhost pair of their own.
    let split = crate::os::ca::le_split(ctx.data, site, &ctx.cfg.tld);
    let mut aliases: Vec<String> = vec![];
    for a in site.aliases.iter().filter(|a| **a != host && valid_host(a) && !split.as_ref().is_some_and(|s| s.has(a))) {
        if !aliases.contains(a) {
            aliases.push(a.clone());
        }
    }
    let cert = crate::os::ca::serve_cert_paths(ctx.data, site, &host);
    let force_https = site.forces_https(ctx.cfg.system.force_https);
    let held = crate::services::not_ready_page::held_dir(ctx.data, site);
    let (root, body) = own_serve(ctx, site);
    let mut own = vec![http_and_ssl(ctx, &Vhost { name: &host, aliases: &aliases, doc_root: &root, log: &site.name, body: &body, cert: &cert, force_https })];
    if let Some(split) = &split {
        let names: Vec<String> = split.names.iter().filter(|h| valid_host(h)).cloned().collect();
        if let Some((first, rest)) = names.split_first() {
            let le_cert = (split.crt.clone(), split.key.clone());
            own.push(http_and_ssl(ctx, &Vhost { name: first, aliases: rest, doc_root: &root, log: &site.name, body: &body, cert: &le_cert, force_https }));
        }
    }
    // A shared site's public hosts get vhost pairs of their own (share-split.ts) on the local
    // chain, which carries the share SAN: only they carry the password and the link rewrite.
    // The Host is passed through, never rewritten to .test (#54).
    let mut share = vec![];
    let share_cert = crate::os::ca::site_cert_paths(ctx.data, &site.name);
    let public: Vec<String> = crate::services::render::public_share_hosts(site).into_iter().filter(|h| valid_host(h)).collect();
    if held.is_some() && !public.is_empty() {
        // Asleep: a plain 503 for the share hosts, never the loopback-gated wake page.
        let body = format!("{}\n  Header always set Retry-After \"{}\"\n  Header always set Cache-Control \"no-store\"{cdn}\n  Header always set X-Robots-Tag \"{robots}\"", share_fallback_lines(503), crate::services::sleep_page::SLEEP_RETRY_AFTER, cdn = cdn_header(), robots = crate::sharing::share_render::SHARE_ROBOTS);
        share.push(http_and_ssl(ctx, &Vhost { name: &public[0], aliases: &public[1..], doc_root: &share_fallback_root(ctx.data), log: &site.name, body: &body, cert: &share_cert, force_https: false }));
    }
    let closed: Vec<String> = crate::sharing::share_render::closed_share_hosts(site, false).into_iter().filter(|h| valid_host(h)).collect();
    if let Some((first, rest)) = closed.split_first() {
        share.push(http_and_ssl(ctx, &Vhost { name: first, aliases: rest, doc_root: &share_fallback_root(ctx.data), log: &site.name, body: &share_closed_body(ctx.data), cert: &share_cert, force_https: false }));
    }
    for block in crate::services::render::share_blocks(site, &ctx.cfg.tld) {
        let names: Vec<String> = block.names.iter().filter(|h| valid_host(h)).cloned().collect();
        let Some((first, rest)) = names.split_first() else { continue };
        let (root, served) = site_serve_with_routes(ctx, site, Some(&block));
        let mut body = share_guard(site);
        body.push_str(&served);
        // Every answer for a share host says noindex, error pages included (`always`).
        body.push_str(&format!("\n  Header always set X-Robots-Tag \"{}\"{}", crate::sharing::share_render::SHARE_ROBOTS, cdn_header()));
        // The public origin for the app and the rewrite of links to the .test address.
        let rewrite = crate::sharing::share_render::apache_rewrite_block(site, &block.local_hosts, &names, ctx.cfg.ports.apache_http, ctx.cfg.ports.apache_https);
        if !rewrite.is_empty() {
            body.push('\n');
            body.push_str(&rewrite);
        }
        // No list of a folder's files, which nginx and Caddy don't give either. The list is on in
        // the <Directory>, for the site itself; a <Location> merges after that and after every
        // .htaccess, so a project's `Options +Indexes` doesn't bring it back for a visitor.
        body.push_str("\n  <Location \"/\">\n    Options -Indexes\n  </Location>");
        if block.protected {
            // A <Location> merges AFTER the body's <Directory>: its Require replaces the
            // directory's `Require all granted` on every path of this host. `AuthMerging And`:
            // next to it, what another rule refuses (a .htaccess, a PHP that can't run) stays refused.
            body.push_str(&format!("\n  <Location \"/\">\n    AuthMerging And\n    AuthType Basic\n    AuthName \"EnvKit share\"\n    AuthUserFile {}\n    Require valid-user\n  </Location>", q(&crate::sharing::share_auth::htpasswd_path(ctx.data, &site.name))));
        }
        share.push(http_and_ssl(ctx, &Vhost { name: first, aliases: rest, doc_root: &root, log: &site.name, body: &body, cert: &share_cert, force_https: false }));
    }
    SiteVhosts { share, own }
}

fn cdn_header() -> String {
    let (name, value) = crate::sharing::share_render::CDN_CACHE;
    format!("\n  Header always set {name} \"{value}\"")
}

/// shareFallbackApacheLines: every request answered with `status` and the not-shared page.
fn share_fallback_lines(status: u16) -> String {
    format!("  RewriteEngine On\n  RewriteRule ^ - [R={status},L]\n  ErrorDocument {status} \"{}\"", crate::services::render::SHARE_FALLBACK_HTML)
}

fn share_closed_body(data: &DataDir) -> String {
    format!("{}\n  Header always set Cache-Control \"no-store\"{cdn}\n  Header always set X-Robots-Tag \"{robots}\"\n  <Directory {}>\n    AllowOverride None\n    Require all denied\n  </Directory>", share_fallback_lines(404), q(&share_fallback_root(data)), cdn = cdn_header(), robots = crate::sharing::share_render::SHARE_ROBOTS)
}

/// renderApacheShareFallback: the catch-all for share hosts no site claims, in its own file
/// Included after the generated sites and the user's custom vhosts. The site this computer's IP
/// address opens comes after even that (see [`ip_vhost`]).
pub fn render_share_fallback(cfg: &Config, data: &DataDir, php: &PhpSet, short: &dyn Fn(&str) -> String) -> String {
    let ctx = Ctx { cfg, data, php, short };
    let root = share_fallback_root(data);
    let body = share_closed_body(data);
    let wildcards = crate::sharing::share_render::share_fallback_wildcards();
    let cert = crate::os::ca::site_cert_paths(data, crate::services::render::SHARE_FALLBACK_CERT);
    let ip = crate::settings::lan::ip_site(cfg, "apache").map(|site| format!("\n# {}: this computer's IP address\n{}\n", site.name, ip_vhost(&ctx, site))).unwrap_or_default();
    format!(
        "# Generated by envkitd — catch-all for share hosts no site claims (Included last)\n\n{}\n{ip}",
        http_and_ssl(&ctx, &Vhost { name: "envkit-share-fallback.invalid", aliases: &wildcards, doc_root: &root, log: "default", body: &body, cert: &cert, force_https: false })
    )
}

/// One site's vhosts, for its user-owned Custom config file (Electron's renderSingleApacheVhost).
pub fn render_site(cfg: &Config, data: &DataDir, php: &PhpSet, short: &dyn Fn(&str) -> String, site: &Site) -> String {
    let ctx = Ctx { cfg, data, php, short };
    let v = site_vhosts(&ctx, site);
    [v.share, v.own].concat().join("\n\n")
}

/// Whether a file Apache includes from the custom folder has an active `CacheEnable disk` line
/// (any whitespace and case, commented lines ignored).
fn custom_files_cache_on_disk(data: &DataDir) -> bool {
    let Ok(rd) = std::fs::read_dir(custom_dir(data)) else { return false };
    let line = re(r"(?im)^[ \t]*CacheEnable[ \t]+disk\b");
    rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("conf"))).any(|p| std::fs::read(&p).is_ok_and(|b| line.is_match(&crate::services::caddy::read_lossy(&b))))
}

/// The site vhosts file (Electron's renderApacheVhosts), Included from httpd.conf. The first
/// vhost on a port is Apache's default, so `localhost` comes first and refuses unknown hosts.
/// `short` turns a path with a space into its 8.3 name ([`short_path`] in the app).
pub fn render(cfg: &Config, data: &DataDir, php: &PhpSet, short: &dyn Fn(&str) -> String) -> String {
    let ctx = Ctx { cfg, data, php, short };
    let mut blocks = vec![];
    let taken: Vec<String> = cfg.phpmyadmin.served_host().map(str::to_string).into_iter().collect();
    let default_cert = crate::os::ca::site_cert_paths(data, DEFAULT_CERT);
    // The first vhost answers every name no other claims: a 404. Never public: a request through
    // a Cloudflare tunnel (share-fallback.ts) is refused by name, as Electron's default vhost
    // does. Its cert is the loopback one: a browser sends no SNI for https://127.0.0.1 (#211).
    const LOCAL_ONLY: &str = "  <Location \"/\">\n    Require local\n  </Location>";
    let unknown = format!("{REFUSE}\n  RewriteRule ^ - [R=404,L]\n  ErrorDocument 404 \"{}\"", crate::services::render::UNKNOWN_HOST_HTML);
    blocks.push(http_and_ssl(&ctx, &Vhost { name: UNKNOWN_HOST, aliases: &[], doc_root: &default_root(data), log: "default", body: &unknown, cert: &default_cert, force_https: false }));
    // localhost / 127.0.0.1 / [::1]: Settings → Default site (#211), else the same 404 (this
    // build has no dashboard page).
    // Apache drops the brackets of an IPv6 Host before it matches a vhost: `ServerAlias [::1]`
    // never matches https://[::1]/, `::1` does (checked against httpd 2.4.67).
    let local: Vec<String> = crate::services::render::LOOPBACK_NAMES[1..].iter().map(|n| n.trim_start_matches('[').trim_end_matches(']').to_string()).collect();
    match crate::services::render::default_site(cfg).filter(|s| !taken.contains(&s.hostname(&cfg.tld))) {
        Some(site) => {
            let (root, body) = site_serve_with_routes(&ctx, site, None);
            let body = format!("{REFUSE}\n{body}");
            let force_https = site.forces_https(cfg.system.force_https);
            blocks.push(http_and_ssl(&ctx, &Vhost { name: "localhost", aliases: &local, doc_root: &root, log: &site.name, body: &body, cert: &default_cert, force_https }));
        }
        None => blocks.push(http_and_ssl(&ctx, &Vhost { name: "localhost", aliases: &local, doc_root: &default_root(data), log: "default", body: &unknown, cert: &default_cert, force_https: false })),
    }
    // phpMyAdmin before the sites: the first block for a name wins, so a site that is also
    // called `phpmyadmin` has always been the one shadowed (Electron's toolHosts).
    if let Some(host) = cfg.phpmyadmin.served_host() {
        let root = PathBuf::from(&cfg.phpmyadmin.path);
        let cert = crate::os::ca::site_cert_paths(data, crate::services::render::PHPMYADMIN_CERT);
        // The local machine only, whatever LAN access says: phpMyAdmin signs in to MySQL without
        // a password. A <Location> merges AFTER the body's <Directory>, so its Require replaces
        // `Require all granted` on every path (`Require local`: 127.0.0.0/8, ::1, or the client
        // and server address are the same). A tunnel's request arrives from 127.0.0.1: refused
        // by its Cf-Ray header first, as on the default vhost.
        let body = format!("{REFUSE}\n{}\n{LOCAL_ONLY}", filesystem_body(&ctx, &root, "laravel", php.default.as_ref(), "", false, &crate::services::php_source::with_php(None)));
        blocks.push(http_and_ssl(&ctx, &Vhost { name: host, aliases: &[], doc_root: &root, log: "phpmyadmin", body: &body, cert: &cert, force_https: false }));
    }
    // A Custom config site's vhost is its own file in the custom folder.
    let mut own = vec![];
    for site in cfg.sites.iter().filter(|s| !s.disabled && !s.custom_config && !taken.contains(&s.hostname(&cfg.tld))) {
        let v = site_vhosts(&ctx, site);
        blocks.extend(v.share);
        own.extend(v.own);
    }
    blocks.append(&mut own);
    for (site, ports) in crate::settings::lan::port_sites(cfg, "apache") {
        blocks.extend(ports.iter().map(|p| lan_vhost(&ctx, site, *p)));
    }
    // mod_cache_disk wants one server-wide CacheRoot, only when a production server is cached.
    // Apache includes every custom/*.conf (a Custom config site's own file, or one of no site);
    // one that caches on disk needs the server-wide CacheRoot too, or Apache refuses it.
    let cache = if cfg.sites.iter().any(|s| !s.disabled && !s.custom_config && !crate::services::not_ready_page::is_held(s) && prod_proxied(cfg, s)) || custom_files_cache_on_disk(data) {
        format!("CacheRoot {}\nCacheDirLevels 2\nCacheDirLength 1\n\n", q(&cache_dir(data)))
    } else {
        String::new()
    };
    format!("# Generated by envkitd — Apache site vhosts (PHP via mod_fcgid). Rebuilt on every apply; edits are overwritten.\n\n# TRACE sends a request back as it came, before a share's password is asked for.\nTraceEnable Off\n\n{cache}{}\n", blocks.join("\n\n"))
}

// ---- httpd.conf ------------------------------------------------------------------------------

const INCLUDE_BEGIN: &str = "# BEGIN envkit";
const INCLUDE_END: &str = "# END envkit";
const LEGACY_BEGIN: &str = "# BEGIN stacklet";
const LEGACY_END: &str = "# END stacklet";
const LOOPBACK_BEGIN: &str = "# envkit-loopback-begin: ";
const LOOPBACK_END: &str = "# envkit-loopback-end";
const PORT_BEGIN: &str = "# envkit-port-begin: ";
const PORT_END: &str = "# envkit-port-end";
const FCGID_LOAD_LINE: &str = "LoadModule fcgid_module modules/mod_fcgid.so";

/// Modules EnvKit's vhosts use; a commented stock line is switched on. mod_fcgid has no stock
/// line at all (it is a separate download) and gets its own, once the file exists.
const REQUIRED_MODULES: &[&str] = &[
    "rewrite_module modules/mod_rewrite.so",
    "alias_module modules/mod_alias.so",
    "fcgid_module modules/mod_fcgid.so",
    "ssl_module modules/mod_ssl.so",
    "socache_shmcb_module modules/mod_socache_shmcb.so",
    "vhost_alias_module modules/mod_vhost_alias.so",
    "headers_module modules/mod_headers.so",
    "proxy_module modules/mod_proxy.so",
    "proxy_http_module modules/mod_proxy_http.so",
    "proxy_wstunnel_module modules/mod_proxy_wstunnel.so",
    "cache_module modules/mod_cache.so",
    "cache_disk_module modules/mod_cache_disk.so",
    "expires_module modules/mod_expires.so",
    "auth_basic_module modules/mod_auth_basic.so",
    "authn_core_module modules/mod_authn_core.so",
    "authn_file_module modules/mod_authn_file.so",
    "authz_core_module modules/mod_authz_core.so",
    "authz_user_module modules/mod_authz_user.so",
    "filter_module modules/mod_filter.so",
    "substitute_module modules/mod_substitute.so",
];

/// Also switched on outside Windows: PHP is php-fpm there, reached through mod_proxy_fcgi.
const UNIX_MODULES: &[&str] = &["proxy_fcgi_module modules/mod_proxy_fcgi.so"];

/// A pattern of ours; they are all constant, so a failure is a bug caught by the tests.
fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| {
        tracing::error!("apache: bad pattern {pattern}: {e}");
        Regex::new("$^").unwrap_or_else(|_| unreachable!())
    })
}

fn eol_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn block_re() -> Regex {
    re(&format!(r"{}[\s\S]*?{}", regex::escape(INCLUDE_BEGIN), regex::escape(INCLUDE_END)))
}

/// httpd.conf without EnvKit's include block (what is the user's).
pub fn outside_block(conf: &str) -> String {
    block_re().replace(conf, "").into_owned()
}

/// True when `text` has a `Listen 443` (any address).
pub fn listens_on_443(text: &str) -> bool {
    re(r"(?imR)^[ \t]*Listen[ \t]+(?:\S+:)?443(?:[ \t]+\S+)?[ \t]*$").is_match(text)
}

/// The files `conf` Includes by a plain path (no wildcards), relative ones under `root`.
pub fn plain_includes(conf: &str, root: &Path) -> Vec<PathBuf> {
    let root_fwd = fwd(root);
    re(r#"(?imR)^[ \t]*Include(?:Optional)?[ \t]+["']?([^"'\r\n*?]+?)["']?[ \t]*$"#)
        .captures_iter(conf)
        .map(|c| {
            let raw = c[1].replace("${SRVROOT}", &root_fwd);
            let drive = raw.len() > 2 && raw.as_bytes()[1] == b':' && raw.as_bytes()[0].is_ascii_alphabetic();
            if raw.starts_with('/') || raw.starts_with('\\') || drive {
                PathBuf::from(raw)
            } else {
                root.join(raw)
            }
        })
        .collect()
}

/// The server's own error log, as httpd.conf names it outside any vhost (relative ones under
/// `root`). What httpd says once it has read its config goes there, not to its stderr. None
/// without the line, and when it goes to a program or to syslog.
pub fn error_log(root: &Path) -> Option<PathBuf> {
    let conf = std::fs::read_to_string(root.join("conf").join("httpd.conf")).ok()?;
    let conf = re(r"(?ims)^[ \t]*<VirtualHost\b.*?^[ \t]*</VirtualHost>").replace_all(&conf, "");
    let line = re(r#"(?imR)^[ \t]*ErrorLog[ \t]+(?:"([^"\r\n]+)"|'([^'\r\n]+)'|([^\s"']+))[ \t]*$"#);
    let c = line.captures_iter(&conf).last()?;
    let raw = c.get(1).or(c.get(2)).or(c.get(3))?.as_str();
    if raw.starts_with('|') || raw == "syslog" || raw.starts_with("syslog:") {
        return None;
    }
    // (`join` keeps an absolute path as it is.)
    Some(root.join(raw.replace("${SRVROOT}", &fwd(root))))
}

/// The last `lines` lines `log` got since byte `from`, without the time, module and process each
/// one starts with.
pub fn error_log_since(log: &Path, from: u64, lines: usize) -> Vec<String> {
    let text = crate::services::supervisor::log_since(log, from);
    let head = re(r"^(?:\[[^\]]*\][ \t]*)+");
    let said: Vec<String> = text.lines().map(|l| head.replace(l.trim(), "").into_owned()).filter(|l| !l.is_empty()).collect();
    said[said.len().saturating_sub(lines)..].to_vec()
}

/// What [`patch_httpd_conf`] needs beyond the file itself.
pub struct ConfPatch<'a> {
    /// The install folder (ServerRoot), forward slashes.
    pub root: &'a str,
    /// modules/mod_fcgid.so exists: only then is its LoadModule written (a LoadModule for a
    /// missing file stops httpd).
    pub fcgid_present: bool,
    /// A file httpd.conf Includes already has `Listen 443` (the stock httpd-ssl.conf switched on).
    pub include_listens_443: bool,
    /// The generated vhosts file and the custom vhost folder, forward slashes.
    pub sites_conf: &'a str,
    pub custom_dir: &'a str,
    /// The share-host catch-all, Included last (forward slashes).
    pub share_fallback_conf: &'a str,
}

/// Electron's configureApacheInstall on the text: ServerRoot at the install folder, the modules
/// switched on, ServerName set, and EnvKit's include block (replaced, or appended once). Pure and
/// idempotent; the file's line endings are kept.
pub fn patch_httpd_conf(conf: &str, p: &ConfPatch) -> String {
    let eol = eol_of(conf);
    let mut s = conf.to_string();
    let srvroot = format!("Define SRVROOT \"{}\"", p.root);
    let define = re(r"(?mR)^[ \t]*Define[ \t]+SRVROOT\b[^\r\n]*");
    s = if define.is_match(&s) { define.replace(&s, NoExpand(&srvroot)).into_owned() } else { format!("{srvroot}{eol}{s}") };
    s = re(r"(?mR)^[ \t]*ServerRoot\b[^\r\n]*").replace(&s, NoExpand(&format!("ServerRoot \"{}\"", p.root))).into_owned();
    // Only the stock C:/Apache24 root; a DocumentRoot set by hand is kept.
    s = re(r#"(?imR)^[ \t]*DocumentRoot[ \t]+["']?[A-Za-z]:/Apache24/htdocs/?["']?[ \t]*$"#).replace(&s, NoExpand("DocumentRoot \"${SRVROOT}/htdocs\"")).into_owned();
    s = re(r#"(?imR)^[ \t]*<Directory[ \t]+["']?[A-Za-z]:/Apache24/htdocs/?["']?>"#).replace(&s, NoExpand("<Directory \"${SRVROOT}/htdocs\">")).into_owned();

    // macOS runs PHP through php-fpm (mod_proxy_fcgi); Windows users' httpd.conf is left as it was.
    let extra: &[&str] = if cfg!(windows) { &[] } else { UNIX_MODULES };
    for m in REQUIRED_MODULES.iter().chain(extra) {
        s = re(&format!(r"(?m)^#[ \t]*LoadModule[ \t]+{}", regex::escape(m))).replace(&s, NoExpand(&format!("LoadModule {m}"))).into_owned();
    }
    if p.fcgid_present && !re(r"(?m)^[ \t]*LoadModule[ \t]+fcgid_module\b").is_match(&s) {
        let after_rewrite = re(r"(?mR)^LoadModule\s+rewrite_module[^\r\n]*$");
        let at = after_rewrite.find(&s).map(|m| m.end()).or_else(|| re(r"(?mR)^LoadModule[^\r\n]*$").find_iter(&s).last().map(|m| m.end()));
        s = match at {
            Some(i) => format!("{}{eol}{FCGID_LOAD_LINE}{}", &s[..i], &s[i..]),
            None => format!("{FCGID_LOAD_LINE}{eol}{s}"),
        };
    }
    if !re(r"(?m)^ServerName ").is_match(&s) {
        s = re(r"(?mR)^#ServerName .*$").replace(&s, NoExpand("ServerName localhost:80")).into_owned();
    }
    // An old build's block (it pointed at stacklet-apache.conf), before the Listen probe: its
    // own `Listen 443` must not count as the user's.
    s = re(&format!(r"\r?\n?{}[\s\S]*?{}\r?\n?", regex::escape(LEGACY_BEGIN), regex::escape(LEGACY_END))).replace(&s, NoExpand(eol)).into_owned();

    // A second `Listen 443` stops httpd ("Cannot define multiple Listeners on the same IP:port").
    let listen_443 = !(p.include_listens_443 || listens_on_443(&outside_block(&s)));
    let mut block = vec![INCLUDE_BEGIN.to_string()];
    if listen_443 {
        block.push("Listen 443".into());
    }
    block.extend(
        [
            // Inside IfModule: without mod_fcgid.so a bare Fcgid* line is an "Invalid command".
            "<IfModule fcgid_module>",
            "  FcgidMaxRequestLen 1073741824",
            "  FcgidIOTimeout 300",
            "  FcgidConnectTimeout 30",
            "  FcgidBusyTimeout 300",
            "</IfModule>",
            // A dev environment never caches.
            "Header always set Cache-Control \"no-store, no-cache, must-revalidate, max-age=0\"",
            "Header always unset Expires",
            "Header always unset Last-Modified",
            "FileETag None",
        ]
        .map(str::to_string),
    );
    block.push(format!("Include \"{}\"", p.sites_conf));
    block.push(format!("IncludeOptional \"{}/*.conf\"", p.custom_dir));
    // Last: every concrete ServerName / ServerAlias, a custom vhost's own `*.envkit.net` too,
    // matches before its wildcards, and it is never the default.
    block.push(format!("Include \"{}\"", p.share_fallback_conf));
    block.push(INCLUDE_END.into());
    let block = block.join(eol);
    let br = block_re();
    if br.is_match(&s) {
        br.replace(&s, NoExpand(&block)).into_owned()
    } else {
        format!("{}{eol}{eol}{block}{eol}", s.trim_end())
    }
}

fn listen_line_re() -> Regex {
    re(r"(?imR)^([ \t]*)Listen[ \t]+(\S+)(?:[ \t]+(\S+))?[ \t]*$")
}

fn marker_block_re(begin: &str, end: &str) -> Regex {
    re(&format!(r"(?mR)^[ \t]*{}([^\r\n]*)\r?\n(?:[^\r\n]*\r?\n)*?[ \t]*{}[ \t]*$", regex::escape(begin), regex::escape(end)))
}

/// Puts each marker block's original line back.
fn restore(conf: &str, begin: &str, end: &str) -> String {
    if !conf.contains(begin) {
        return conf.to_string();
    }
    marker_block_re(begin, end)
        .replace_all(conf, |c: &Captures| {
            let indent: String = c[0].chars().take_while(|ch| *ch == ' ' || *ch == '\t').collect();
            format!("{indent}{}", &c[1])
        })
        .into_owned()
}

/// `80` → (no host, 80); `0.0.0.0:80` / `[::]:80` → that host and port.
fn split_listen(address: &str) -> (String, String) {
    match re(r"^(\[[^\]]*\]|[^:]+):(.+)$").captures(address) {
        Some(c) => (c[1].to_string(), c[2].to_string()),
        None => (String::new(), address.to_string()),
    }
}

fn is_loopback(host: &str) -> bool {
    host == "[::1]" || host.starts_with("127.") || host.eq_ignore_ascii_case("localhost")
}

/// Electron's reconcileApacheListen: every `Listen` at the loopback `hosts`, or the original
/// lines back with None. With [`IPV4_ANY`] only a bare `Listen <port>` moves (an address written
/// by hand is the user's). Pure and idempotent.
pub fn reconcile_listen(conf: &str, hosts: Option<&[&str]>) -> String {
    let restored = restore(conf, LOOPBACK_BEGIN, LOOPBACK_END);
    let Some(hosts) = hosts else { return restored };
    let any = hosts.contains(&IPV4_ANY);
    let keeps = |host: &str| is_loopback(host) || (any && !host.is_empty());
    let eol = eol_of(&restored);
    let line_re = listen_line_re();
    // Apache refuses the same address:port twice.
    let mut bound = std::collections::BTreeSet::new();
    for c in line_re.captures_iter(&restored) {
        let (host, port) = split_listen(&c[2]);
        if keeps(&host) {
            bound.insert(format!("{host}:{port}"));
        }
    }
    line_re
        .replace_all(&restored, |c: &Captures| {
            let (line, indent) = (&c[0], &c[1]);
            let (host, port) = split_listen(&c[2]);
            if keeps(&host) {
                return line.to_string();
            }
            let suffix = c.get(3).map(|p| format!(" {}", p.as_str())).unwrap_or_default();
            let mut out = vec![format!("{indent}{LOOPBACK_BEGIN}{}", &line[indent.len()..])];
            for h in hosts {
                if bound.insert(format!("{h}:{port}")) {
                    out.push(format!("{indent}Listen {h}:{port}{suffix}"));
                }
            }
            out.push(format!("{indent}{LOOPBACK_END}"));
            out.join(eol)
        })
        .into_owned()
}

/// Electron's reconcileApachePorts: the stock `Listen 80` / `Listen 443` at Settings → Ports,
/// the original kept in a marker so the defaults restore the file byte for byte. Pure and
/// idempotent.
pub fn reconcile_ports(conf: &str, http: u16, ssl: u16) -> String {
    let restored = restore(conf, PORT_BEGIN, PORT_END);
    let target = |port: &str| match port {
        "80" => Some(http),
        "443" => Some(ssl),
        _ => None,
    };
    let eol = eol_of(&restored);
    let line_re = listen_line_re();
    let mut bound = std::collections::BTreeSet::new();
    for c in line_re.captures_iter(&restored) {
        let (host, port) = split_listen(&c[2]);
        if target(&port).is_none() {
            bound.insert(format!("{host}:{port}"));
        }
    }
    line_re
        .replace_all(&restored, |c: &Captures| {
            let (line, indent) = (&c[0], &c[1]);
            let (host, port) = split_listen(&c[2]);
            let Some(next) = target(&port) else { return line.to_string() };
            let duplicate = !bound.insert(format!("{host}:{next}"));
            if next.to_string() == port {
                return line.to_string();
            }
            let rewritten = if host.is_empty() { next.to_string() } else { format!("{host}:{next}") };
            let suffix = c.get(3).map(|p| format!(" {}", p.as_str())).unwrap_or_default();
            let mut out = vec![format!("{indent}{PORT_BEGIN}{}", &line[indent.len()..])];
            if !duplicate {
                out.push(format!("{indent}Listen {rewritten}{suffix}"));
            }
            out.push(format!("{indent}{PORT_END}"));
            out.join(eol)
        })
        .into_owned()
}

/// Ports first, then loopback: the loopback markers wrap the ported lines, so each is undone
/// first and every marker holds its original.
pub fn sync_listen(conf: &str, hosts: Option<&[&str]>, http: u16, ssl: u16) -> String {
    reconcile_listen(&reconcile_ports(&reconcile_listen(conf, None), http, ssl), hosts)
}

/// The listen hosts for LAN access (Electron's webServerListenHosts ?? [APACHE_IPV4_ANY]).
pub fn listen_hosts(lan_access: bool, has_v6_loopback: bool) -> Vec<&'static str> {
    match (lan_access, has_v6_loopback) {
        (true, _) => vec![IPV4_ANY],
        (false, true) => vec!["127.0.0.1", "[::1]"],
        (false, false) => vec!["127.0.0.1"],
    }
}

// ---- the install -----------------------------------------------------------------------------

fn write_if_changed(path: &Path, before: &str, after: &str) -> Result<(), String> {
    if before == after {
        return Ok(());
    }
    crate::base::atomic::write_atomic(path, after.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

fn mkdir(p: &Path) -> Result<(), String> {
    std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// Patches `<root>/conf/httpd.conf` (configureApacheInstall) and makes the folders it names.
/// Nothing to do when the install has no httpd.conf.
pub fn configure_install(root: &Path, data: &DataDir) -> Result<(), String> {
    let conf_path = root.join("conf").join("httpd.conf");
    let Ok(conf) = std::fs::read_to_string(&conf_path) else { return Ok(()) };
    for d in ["htdocs", "logs", "conf", "modules"] {
        mkdir(&root.join(d))?;
    }
    mkdir(&custom_dir(data))?;
    let sites = sites_conf_path(data);
    if !sites.exists() {
        crate::base::atomic::write_atomic(&sites, b"# Generated by envkitd - Apache site vhosts\n").map_err(|e| format!("{}: {e}", sites.display()))?;
    }
    // An Include of a missing file stops httpd: a placeholder until the first render.
    let fallback = share_fallback_conf_path(data);
    if !fallback.exists() {
        crate::base::atomic::write_atomic(&fallback, b"# Generated by envkitd - share-host catch-all\n").map_err(|e| format!("{}: {e}", fallback.display()))?;
    }
    let include_listens_443 = plain_includes(&outside_block(&conf), root).iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| listens_on_443(&t)));
    let next = patch_httpd_conf(
        &conf,
        &ConfPatch {
            root: &fwd(root),
            fcgid_present: root.join("modules").join("mod_fcgid.so").is_file(),
            include_listens_443,
            sites_conf: &fwd(&sites),
            custom_dir: &fwd(&custom_dir(data)),
            share_fallback_conf: &fwd(&share_fallback_conf_path(data)),
        },
    );
    write_if_changed(&conf_path, &conf, &next)
}

/// [`sync_listen`] on httpd.conf and the files it Includes (the stock httpd-ssl.conf has its own
/// `Listen 443`), not on EnvKit's own files: a LAN port of 80 or 443 there is meant as it is. Runs before every start: a reinstall brings a fresh httpd.conf.
pub fn sync_listen_scope(root: &Path, hosts: &[&str], http: u16, ssl: u16) -> Result<(), String> {
    let conf_path = root.join("conf").join("httpd.conf");
    let Ok(conf) = std::fs::read_to_string(&conf_path) else { return Ok(()) };
    for file in std::iter::once(conf_path.clone()).chain(plain_includes(&outside_block(&conf), root)) {
        // A missing include is Apache's to report.
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        write_if_changed(&file, &text, &sync_listen(&text, Some(hosts), http, ssl))?;
    }
    Ok(())
}

/// mod_fcgid.so out of a download: a zip (at its root or one level down) or a bare DLL. An HTML
/// stub served with 200 is refused.
pub fn fcgid_from_download(body: &[u8]) -> Result<Vec<u8>, String> {
    match body {
        [b'P', b'K', ..] => {
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(body)).map_err(|e| format!("zip: {e}"))?;
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).map_err(|e| format!("zip: {e}"))?;
                if entry.is_file() && entry.name().rsplit(['/', '\\']).next() == Some("mod_fcgid.so") {
                    let mut out = vec![];
                    std::io::Read::read_to_end(&mut entry, &mut out).map_err(|e| format!("zip: {e}"))?;
                    return Ok(out);
                }
            }
            Err("mod_fcgid.so not found in archive".into())
        }
        [b'M', b'Z', ..] => Ok(body.to_vec()),
        _ => Err("not a zip (the URL may be stale or blocked)".into()),
    }
}

/// Downloads without the waits between tries: this runs inside a start.
pub struct FcgidFetch;

impl crate::services::installer::Fetch for FcgidFetch {
    fn fetch(&self, url: &str, out: &mut dyn std::io::Write) -> Result<u64, String> {
        if url.starts_with("file://") {
            return crate::services::installer::HttpFetch.fetch(url, out);
        }
        crate::services::installer::http_fetch(url, out, &[])
    }
}

/// Puts mod_fcgid.so into `<root>/modules` when it is missing (ensureApacheFcgidModule): each
/// of `urls` in turn; one error naming every source when none works. Apache loads the module
/// into its own process, so only a download whose sha256 is `sha256` is unpacked.
pub fn ensure_fcgid(root: &Path, urls: &[&str], sha256: &str, fetch: &dyn crate::services::installer::Fetch) -> Result<(), String> {
    let target = root.join("modules").join("mod_fcgid.so");
    if target.is_file() || !root.join("bin").join("httpd.exe").is_file() {
        return Ok(());
    }
    mkdir(&root.join("modules"))?;
    let failed = |e: String| format!("mod_fcgid could not be downloaded (Apache needs it to run PHP):\n{e}");
    let art = crate::services::installer::pinned("mod_fcgid", "2.3.10", sha256, &urls.iter().map(|u| u.to_string()).collect::<Vec<_>>());
    let zip = root.join("modules").join("mod_fcgid.download");
    crate::services::installer::download_verified(&art, fetch, &zip).map_err(failed)?;
    let so = std::fs::read(&zip).map_err(|e| e.to_string()).and_then(|body| fcgid_from_download(&body));
    let _ = std::fs::remove_file(&zip);
    crate::base::atomic::write_atomic(&target, &so.map_err(failed)?).map_err(|e| format!("{}: {e}", target.display()))
}

/// Everything before a start or after an install (configureApacheWithFcgid + syncApacheListen):
/// httpd.conf patched first (a failed download must never leave the stock C:/Apache24 paths), then
/// mod_fcgid fetched, then patched again so its LoadModule lands, then the Listen lines. The
/// download's error comes back second; the rest is the first.
pub fn prepare_install(root: &Path, data: &DataDir, cfg: &Config, fetch: &dyn crate::services::installer::Fetch) -> Result<Option<String>, String> {
    configure_install(root, data)?;
    let fcgid = ensure_fcgid(root, MOD_FCGID_URLS, MOD_FCGID_SHA256, fetch).err();
    configure_install(root, data)?;
    let hosts = listen_hosts(cfg.lan_access, !cfg.lan_access && envkit_platform::netif::has_ipv6_loopback());
    sync_listen_scope(root, &hosts, cfg.ports.apache_http, cfg.ports.apache_https)?;
    Ok(fcgid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STOCK: &str = include_str!("../../tests/fixtures/apache/httpd-2.4.68.conf");

    fn crlf(s: &str) -> String {
        s.replace("\r\n", "\n").replace('\n', "\r\n")
    }

    fn patch(conf: &str, fcgid: bool) -> String {
        patch_httpd_conf(
            conf,
            &ConfPatch { root: "C:/Users/me/EnvKit Data/services/apache/2.4.68/Apache24", fcgid_present: fcgid, include_listens_443: false, sites_conf: "C:/d/conf/apache/envkit-apache.conf", custom_dir: "C:/d/conf/apache/custom", share_fallback_conf: "C:/d/conf/apache/envkit-apache-share-fallback.conf" },
        )
    }

    fn php_set(root: &Path) -> PhpSet {
        let php = |v: &str| Php { cgi: root.join(format!("services/php/{v}/php-cgi.exe")), ini_dir: root.join(format!("conf/php-{v}")), fpm_port: None, blocked: false };
        PhpSet { default: Some(Php { cgi: root.join("services/php/8.4.15/php-cgi.exe"), ini_dir: root.join("conf/php"), fpm_port: None, blocked: false }), versions: [("8.3.36".to_string(), php("8.3.36"))].into() }
    }

    /// macOS: PHP goes to the version's php-fpm port through mod_proxy_fcgi, guarded like
    /// mod_fcgid (no module: PHP is refused, never served as source), and no Fcgid* line.
    /// mod_fcgid takes no space in a wrapper's path. cmd was asked for the short name, and it put a
    /// variable's value in for a `%…%` in the folder's name.
    #[cfg(windows)]
    #[test]
    fn the_short_name_is_of_the_same_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let mut off = None;
        for name in crate::base::process::HARD_NAMES {
            let dir = tmp.path().join(format!("{name} x"));
            std::fs::create_dir(&dir).unwrap();
            let short = short_path(&dir.to_string_lossy());
            // Short names can be off for the drive; the first folder tells.
            assert_eq!(has_space(&short), *off.get_or_insert(has_space(&short)), "{name}: {short}");
            assert_eq!(std::fs::canonicalize(&short).unwrap(), std::fs::canonicalize(&dir).unwrap(), "{name}: {short}");
        }
    }

    #[test]
    fn php_fpm_through_proxy_fcgi() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().to_path_buf());
        let root = d.path().join("shop");
        std::fs::create_dir_all(&root).unwrap();
        let mut cfg = Config::default();
        cfg.sites.push(Site { name: "shop".into(), root: root.clone(), doc_root: String::new(), ..Default::default() });
        cfg.sites.push(Site { name: "old".into(), root: root.clone(), doc_root: String::new(), php: Some("8.3.36".into()), ..Default::default() });
        let fpm = |port: u16| Php { cgi: PathBuf::from("/x/php-fpm"), ini_dir: d.path().join("conf/php"), fpm_port: Some(port), blocked: false };
        let php = PhpSet { default: Some(fpm(9000)), versions: [("8.3.36".to_string(), fpm(9001))].into() };
        // The Debug window's collector ran (debug.json): its env reaches PHP as SetEnv, never as
        // FcgidInitialEnv, which stopped httpd on macOS ("Invalid command", macos_e2e).
        std::fs::create_dir_all(crate::sites::debug::config_path(&data).parent().unwrap()).unwrap();
        std::fs::write(crate::sites::debug::config_path(&data), r#"{"port": 47999, "token": "t0k"}"#).unwrap();
        let out = render(&cfg, &data, &php, &|s: &str| s.to_string());
        assert!(out.contains("  <IfModule env_module>\n    SetEnv ENVKIT_DEBUG_INGEST \"http://127.0.0.1:47999/ingest\"\n    SetEnv ENVKIT_DEBUG_TOKEN \"t0k\"\n"), "{out}");
        assert!(out.contains("  <IfModule proxy_fcgi_module>\n    <FilesMatch \"(?i)\\.php$\">\n      SetHandler \"proxy:fcgi://127.0.0.1:9000\"\n    </FilesMatch>\n  </IfModule>\n  <IfModule !proxy_fcgi_module>\n    <FilesMatch \"(?i)\\.php$\">\n      Require all denied\n"), "{out}");
        assert!(out.contains("proxy:fcgi://127.0.0.1:9001"), "a pinned version gets its own port: {out}");
        assert!(!out.contains("FcgidWrapper") && !out.contains("FcgidInitialEnv"), "{out}");
    }

    /// mod_proxy_fcgi is switched on outside Windows only: a Windows user's httpd.conf is unchanged.
    #[test]
    fn proxy_fcgi_module_only_outside_windows() {
        let conf = "#LoadModule proxy_fcgi_module modules/mod_proxy_fcgi.so\n#LoadModule rewrite_module modules/mod_rewrite.so\n";
        let out = patch(conf, false);
        assert!(out.contains("\nLoadModule rewrite_module modules/mod_rewrite.so"), "{out}");
        assert_eq!(out.contains("\nLoadModule proxy_fcgi_module"), !cfg!(windows), "{out}");
    }

    fn cfg(root: &Path) -> Config {
        let mut cfg = Config::default();
        cfg.ports.apache_http = 8080;
        cfg.ports.apache_https = 8443;
        cfg.sites = vec![Site { name: "shop".into(), root: root.join("shop"), doc_root: "public".into(), ..Default::default() }];
        cfg
    }

    fn section<'a>(out: &'a str, from: &str) -> &'a str {
        let start = out.find(from).unwrap_or_else(|| panic!("{from} in {out}"));
        &out[start..]
    }

    #[test]
    fn share_hosts_get_their_own_vhost_pairs() {
        // own-domain-render.test.ts / share-rewrite.test.ts on Apache: a password-protected
        // share with a live quick tunnel gets an open pair for the quick host and a protected one.
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        let site = &mut cfg.sites[0];
        site.framework = Some("laravel".into());
        site.share_subdomain = Some("shop-demo".into());
        site.share_quick_host = Some("fuzzy-cats.trycloudflare.com".into());
        site.share_auth = Some(serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y", "bcrypt": "$2y$x" }));
        let out = render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string());
        let blocks: Vec<&str> = out.split("<VirtualHost ").collect();
        let named = |n: &str| blocks.iter().filter(|b| b.contains(&format!("ServerName {n}\n"))).copied().collect::<Vec<_>>();
        let (local, quick, envkit) = (named("shop.test"), named("fuzzy-cats.trycloudflare.com"), named("shop-demo.envkit.net"));
        assert_eq!((local.len(), quick.len(), envkit.len()), (2, 2, 2), "{out}");
        for b in &local {
            assert!(!b.contains("AuthType") && !b.contains("Substitute") && !b.contains("APP_URL") && !b.contains("Cf-Ray") && !b.contains("X-Robots-Tag"), "{b}");
        }
        // Every share vhost (http and https) says noindex, error answers included.
        for b in quick.iter().chain(&envkit) {
            assert!(b.contains("\n  Header always set X-Robots-Tag \"noindex, nofollow\"\n"), "{b}");
        }
        for b in &quick {
            assert!(!b.contains("AuthType Basic"), "a quick tunnel's host is never password-covered: {b}");
            assert!(b.contains("Substitute \"s|https://shop.test:8443|https://fuzzy-cats.trycloudflare.com|in\"") && b.contains("SetEnv APP_URL https://fuzzy-cats.trycloudflare.com"), "{b}");
        }
        for b in &envkit {
            assert!(b.contains("AuthType Basic") && b.contains("AuthName \"EnvKit share\"") && b.contains("shop.htpasswd"), "{b}");
            assert!(b.contains("Header edit Location") && b.contains("https://shop-demo.envkit.net"), "{b}");
            // Never rewritten to .test (#54).
            assert!(!b.contains("ProxyPreserveHost Off"), "{b}");
        }
        assert!(envkit.iter().any(|b| b.contains("SSLEngine on") && b.contains("/certs/sites/shop.crt")), "{out}");
        let default = blocks.iter().find(|b| b.contains("ServerName localhost\n")).unwrap();
        assert!(default.contains("RewriteCond %{HTTP:Cf-Ray} .\n  RewriteRule ^ - [R=404,L]"), "{default}");
        // The catch-all for share hosts no site claims, in its own file.
        let fallback = render_share_fallback(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        assert!(fallback.contains("ServerName envkit-share-fallback.invalid\n  ServerAlias *.trycloudflare.com *.envkit.net"), "{fallback}");
        assert!(fallback.contains("RewriteRule ^ - [R=404,L]") && fallback.contains("This site isn't shared right now."), "{fallback}");
        assert!(fallback.contains("Header always set X-Robots-Tag \"noindex, nofollow\""), "{fallback}");
        // Asleep: only a 503 for the share hosts.
        cfg.sites[0].asleep = true;
        let out = render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string());
        let asleep: Vec<&str> = out.split("<VirtualHost ").filter(|b| b.contains("ServerName shop-demo.envkit.net\n")).collect();
        assert_eq!(asleep.len(), 2, "{out}");
        assert!(asleep[1].contains("RewriteRule ^ - [R=503,L]") && asleep[1].contains("Retry-After \"60\"") && !asleep[1].contains("FcgidWrapper"), "{}", asleep[1]);
    }

    /// Apache is the one web server that lists a folder without an index page. The developer keeps
    /// the list; a visitor never gets it. `<Location>` merges after every `.htaccess`, so a
    /// project's `Options +Indexes` doesn't bring it back.
    #[test]
    fn a_share_block_never_lists_a_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.sites[0].share_subdomain = Some("shop-demo".into());
        for (framework, auth) in [("laravel", false), ("generic", true), ("static", false)] {
            cfg.sites[0].framework = Some(framework.into());
            cfg.sites[0].share_auth = auth.then(|| serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y", "bcrypt": "$2y$x" }));
            let out = render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string());
            let named = |n: &str| out.split("<VirtualHost ").filter(|b| b.contains(&format!("ServerName {n}\n"))).map(str::to_string).collect::<Vec<_>>();
            let off = "<Location \"/\">\n    Options -Indexes\n";
            let (local, share) = (named("shop.test"), named("shop-demo.envkit.net"));
            assert!(local.len() == 2 && local.iter().all(|b| !b.contains("-Indexes")), "{framework}: the site itself keeps its lists");
            assert!(share.len() == 2 && share.iter().all(|b| b.contains(off)), "{framework}: {share:?}");
        }
    }

    /// Apache takes the first vhost that fits a name, a wildcard included: the share's come before
    /// every site's own, or a site with `*.example.com` would answer for a share at
    /// `demo.example.com`, without its password.
    #[test]
    fn a_share_answers_before_a_wildcard_alias() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        let other = Site { name: "other".into(), root: tmp.path().join("other"), aliases: vec!["*.example.com".into()], ..Default::default() };
        cfg.sites[0].aliases = vec!["*.example.com".into()];
        cfg.sites[0].share_own_host = Some("demo.example.com".into());
        cfg.sites.insert(0, other);
        let one = cfg.sites[1].clone();
        for out in [render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string()), render_site(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string(), &one)] {
            let share = out.rfind("ServerName demo.example.com\n").unwrap();
            assert!(share < out.find("*.example.com").unwrap(), "{out}");
        }
        assert!(render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string()).find("ServerName localhost\n").unwrap() < render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string()).find("ServerName demo.example.com").unwrap(), "the first vhost stays the default");
    }

    /// Vite for visitors, when the site allows it: after the proxy routes (another server's
    /// paths), before the dot-file rules (Vite serves /node_modules/.vite/), and Reverb keeps its
    /// sockets. Never on the site's own address.
    #[test]
    fn a_share_block_forwards_to_vite_when_the_site_allows_it() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let mut cfg = cfg(tmp.path());
        let site = &mut cfg.sites[0];
        std::fs::create_dir_all(site.root.join("public")).unwrap();
        std::fs::write(site.root.join("public/hot"), "https://127.0.0.1:5173").unwrap();
        site.framework = Some("laravel".into());
        site.share_subdomain = Some("shop-demo".into());
        site.proxy_routes = crate::settings::proxy_routes::from_config(Some(&serde_json::json!([{ "path": "/api", "port": 4000 }])));
        site.reverb = Some(serde_json::json!({ "enabled": true, "port": 8080 }));
        let blocks = |cfg: &Config, name: &str| -> Vec<String> {
            render(cfg, &data, &php_set(tmp.path()), &|s| s.to_string()).split("<VirtualHost ").filter(|b| b.contains(&format!("ServerName {name}\n"))).map(str::to_string).collect()
        };
        assert!(blocks(&cfg, "shop-demo.envkit.net").iter().all(|b| !b.contains("5173")));
        cfg.sites[0].share_allow = vec!["vite".into()];
        assert!(blocks(&cfg, "shop.test").iter().all(|b| !b.contains("5173")));
        let share = blocks(&cfg, "shop-demo.envkit.net");
        assert_eq!(share.len(), 2);
        for b in &share {
            let at = |s: &str| b.find(s).unwrap_or_else(|| panic!("{s} in {b}"));
            assert!(at("ErrorDocument 404 \"Not found\"") < at("# Proxy route /api"));
            assert!(at("# Proxy route /api") < at("wss://127.0.0.1:5173$1"));
            assert!(at("RewriteCond %{REQUEST_URI} \"!^/(app/[A-Za-z0-9_-]+$|apps/)\"\n  RewriteRule \"^(.*)$\" \"wss://") < at("RewriteRule \"(^/(@|__vite_ping|resources/|node_modules/).*)$\" \"https://127.0.0.1:5173$1\" [P,L,E=ENVKIT_VITE:1]"));
            assert!(at("https://127.0.0.1:5173$1") < at("%{DOCUMENT_ROOT}%1") && at("SSLProxyEngine on\n  SSLProxyVerify none") > 0);
        }
        std::fs::write(cfg.sites[0].root.join("public/hot"), "http://127.0.0.1:5173").unwrap();
        assert!(blocks(&cfg, "shop-demo.envkit.net").iter().all(|b| b.contains("\"http://127.0.0.1:5173$1\"") && !b.contains("SSLProxy")));
    }

    #[test]
    fn share_blocks_hide_developer_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let root = tmp.path().join("shop");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::write(root.join("public/hot"), "http://127.0.0.1:5173").unwrap();
        let mut cfg = cfg(tmp.path());
        cfg.sites = vec![Site {
            name: "shop".into(),
            root: root.clone(),
            framework: Some("laravel".into()),
            live_reload: Some(crate::sites::live_reload::Setting { enabled: true, database: false, ..Default::default() }),
            share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()),
            ..Default::default()
        }];
        cfg.sites[0].proxy_routes = serde_json::from_str(r#"[{ "path": "/horizon", "port": 4001 }]"#).unwrap();
        let out = render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string());
        let named = |n: &str| out.split("<VirtualHost ").filter(|b| b.contains(&format!("ServerName {n}\n"))).map(str::to_string).collect::<Vec<_>>();
        let (local, share) = (named("shop.test"), named("fuzzy-cats.trycloudflare.com"));
        assert_eq!((local.len(), share.len()), (2, 2), "{out}");
        for b in &share {
            let rule = format!("  RewriteRule \"{}\" - [NC,R=404,L]\n", crate::sharing::share_tools::blocked_regex(&cfg.sites[0]));
            let at = b.find(&rule).unwrap_or_else(|| panic!("{rule} in {b}"));
            assert!(b.find("RewriteEngine On").unwrap() < at && at < b.find("127.0.0.1:4001").unwrap(), "before the proxy routes: {b}");
            assert!(b.contains("_dusk") && b.contains("tinker") && b.contains("  RewriteCond %{THE_REQUEST} \"^\\S+ "), "{b}");
            assert!(b.contains("RequestHeader unset X-Original-URL\n") && b.contains("RequestHeader unset X-Rewrite-URL\n"), "{b}");
            assert!(!b.contains("5173") && !b.contains("/(@") && !b.contains("live-reload"), "{b}");
            assert!(b.contains("ENVKIT_VISITOR \"share\""), "{b}");
        }
        for b in &local {
            assert!(!b.contains("_dusk") && !b.contains("ENVKIT_VISITOR") && !b.contains("X-Original-URL") && b.contains("live-reload"), "{b}");
        }
    }

    #[test]
    fn a_share_block_turns_debug_off_and_sends_no_token() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let root = tmp.path().join("shop");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::create_dir_all(crate::sites::debug::config_path(&data).parent().unwrap()).unwrap();
        std::fs::write(crate::sites::debug::config_path(&data), r#"{"port": 47999, "token": "t0k"}"#).unwrap();
        let mut cfg = cfg(tmp.path());
        cfg.sites = vec![Site { name: "shop".into(), root: root.clone(), framework: Some("laravel".into()), dumps: true, share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()), ..Default::default() }];
        // php-cgi through mod_fcgid (Windows), then php-fpm (macOS).
        let mut fpm = php_set(tmp.path());
        fpm.default = Some(Php { cgi: PathBuf::from("/x/php-fpm"), ini_dir: tmp.path().join("conf/php"), fpm_port: Some(9000), blocked: false });
        for php in [php_set(tmp.path()), fpm] {
            let out = render(&cfg, &data, &php, &|s| s.to_string());
            let named = |n: &str| out.split("<VirtualHost ").filter(|b| b.contains(&format!("ServerName {n}\n"))).map(str::to_string).collect::<Vec<_>>();
            for b in named("fuzzy-cats.trycloudflare.com") {
                let env = b.split("  <IfModule env_module>\n    SetEnv ENVKIT_VISITOR \"share\"\n").nth(1).unwrap_or_else(|| panic!("{b}")).split("</IfModule>").next().unwrap();
                assert!(env.contains("SetEnv APP_DEBUG \"false\"") && env.contains("SetEnv ENVKIT_DUMPS \"drop\""), "{b}");
                assert!(!b.contains("ENVKIT_DEBUG_TOKEN") && !b.contains("ENVKIT_DEBUG_INGEST") && !b.contains("ENVKIT_DEBUG_DIR"), "{b}");
                // A FcgidInitialEnv value belongs to the php-cgi process, not to the request.
                assert!(!b.contains("FcgidInitialEnv ENVKIT_") && !b.contains("FcgidInitialEnv APP_"), "{b}");
            }
            for b in named("shop.test") {
                assert!(b.contains("ENVKIT_DEBUG_TOKEN") && b.contains("ENVKIT_DUMPS \"1\"") && !b.contains("APP_DEBUG"), "{b}");
            }
        }
    }

    #[test]
    fn a_protected_share_is_never_public_or_edge_cached() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        std::fs::create_dir_all(tmp.path().join("dist")).unwrap();
        std::fs::write(tmp.path().join("dist/index.html"), "x").unwrap();
        let spa = Site { name: "spa".into(), root: tmp.path().into(), framework: Some("vite".into()), command: Some("npm run dev".into()), serve_mode: Some("prod".into()), share_own_host: Some("spa.example.com".into()), share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()), share_auth: Some(serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y", "bcrypt": "$2b$10$abc" })), ..Default::default() };
        let mut cfg = cfg(tmp.path());
        cfg.sites = vec![spa];
        let out = render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string());
        let named = |n: &str| out.split("<VirtualHost ").filter(|b| b.contains(&format!("ServerName {n}\n"))).map(str::to_string).collect::<Vec<_>>();
        let cdn = "  Header always set Cloudflare-CDN-Cache-Control \"no-store\"\n";
        for b in named("spa.example.com") {
            assert!(b.contains("\"private, max-age=31536000, immutable\"") && !b.contains("\"public, max-age") && b.contains(cdn), "{b}");
        }
        for b in named("fuzzy-cats.trycloudflare.com") {
            assert!(b.contains("\"public, max-age=31536000, immutable\"") && b.contains(cdn), "{b}");
        }
        for b in named("spa.test") {
            assert!(b.contains("\"public, max-age=31536000, immutable\"") && !b.contains("Cloudflare-CDN"), "{b}");
        }
        assert_eq!((named("spa.example.com").len(), named("fuzzy-cats.trycloudflare.com").len(), named("spa.test").len()), (2, 2, 2), "{out}");
        assert!(render_share_fallback(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string()).contains(cdn));
        cfg.sites[0].asleep = true;
        let out = render(&cfg, &data, &php_set(tmp.path()), &|s| s.to_string());
        assert_eq!(out.matches(cdn).count(), 2, "asleep: {out}");
    }

    #[test]
    fn the_fixture_is_the_stock_file() {
        let s = STOCK.replace("\r\n", "\n");
        for want in ["Define SRVROOT \"C:/Apache24\"", "ServerRoot \"${SRVROOT}\"", "\nListen 80\n", "# LoadModule rewrite_module modules/mod_rewrite.so", "#ServerName www.example.com:80", "#Include conf/extra/httpd-ssl.conf"] {
            assert!(s.contains(want), "{want}");
        }
        assert!(!s.contains("fcgid"));
    }

    #[test]
    fn wrapper_argument_with_and_without_a_short_name() {
        let same = |p: &str| p.to_string();
        assert_eq!(fcgid_wrapper_arg("C:\\EnvKit\\php\\php-cgi.exe", &same), "\"C:/EnvKit/php/php-cgi.exe\"");
        assert_eq!(fcgid_wrapper_arg("C:\\New folder\\php-cgi.exe", &|_| "C:\\NEWFOL~1\\php-cgi.exe".into()), "\"C:/NEWFOL~1/php-cgi.exe\"");
        assert_eq!(fcgid_wrapper_arg("C:\\New folder\\php-cgi.exe", &same), "\"\\\"C:/New folder/php-cgi.exe\\\"\"");
    }

    #[test]
    fn localhost_serves_the_default_site() {
        // #211: localhost / 127.0.0.1 / [::1] answer with Settings → Default site; names no vhost
        // claims stay on the first vhost's 404; both carry the loopback cert (no SNI for an IP).
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let root = fwd(tmp.path());
        let mut cfg = cfg(tmp.path());
        let local_of = |out: &str| {
            let s = section(out, "<VirtualHost *:8443>\n  ServerName localhost\n");
            s[..s.find("</VirtualHost>").unwrap()].to_string()
        };
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let local = local_of(&out);
        assert!(local.contains("ServerAlias 127.0.0.1 ::1") && local.contains("RewriteRule ^ - [R=404,L]") && local.contains("_localhost.crt"), "{local}");

        cfg.general.insert("default_site".into(), "shop".into());
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let first = out.find("<VirtualHost").unwrap();
        assert!(out[first..].starts_with("<VirtualHost *:8080>\n  ServerName envkit-unknown-host.invalid\n"), "{out}");
        let unknown = &out[first..out.find("</VirtualHost>").unwrap()];
        assert!(unknown.contains("RewriteRule ^ - [R=404,L]") && !unknown.contains("shop"), "{unknown}");
        assert!(unknown.contains(&format!("ErrorDocument 404 \"{}\"", crate::services::render::UNKNOWN_HOST_HTML)), "{unknown}");
        let local = local_of(&out);
        assert!(local.contains(&format!("  DocumentRoot \"{root}/shop/public\"")) && local.contains("FcgidWrapper"), "{local}");
        assert!(local.contains("RewriteCond %{HTTP:Cf-Ray} .\n  RewriteRule ^ - [R=404,L]") && local.contains("_localhost.crt"), "never public: {local}");
        assert_eq!(out.matches("  ServerName localhost\n").count(), 2, "one pair: {out}");
        // The site keeps its own vhost too.
        assert!(out.contains("  ServerName shop.test\n"), "{out}");

        // Asleep: not chosen, the 404.
        cfg.sites[0].asleep = true;
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let local = local_of(&out);
        assert!(!local.contains("shop/public") && !local.contains("FcgidWrapper") && local.contains("RewriteRule ^ - [R=404,L]\n  RewriteRule ^ - [R=404,L]"), "{local}");
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn lan_ports_and_the_ip_address() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.lan_access = true;
        cfg.sites[0].force_https = Some(true);
        cfg.sites[0].lan_ports = vec![8081, 8082];
        cfg.sites[0].lan_ip = true;
        let sites = |cfg: &Config| render(cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let last = |cfg: &Config| render_share_fallback(cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        // Not the active web server: neither.
        assert!(!sites(&cfg).contains("Listen ") && !last(&cfg).contains("*.*.*.*"));
        cfg.web_server = "apache".into();
        let out = sites(&cfg);
        for port in [8081, 8082] {
            let v = section(&out, &format!("Listen 0.0.0.0:{port} http\n<VirtualHost *:{port}>\n"));
            let v = &v[..v.find("</VirtualHost>").unwrap()];
            assert!(v.contains("FcgidWrapper") && !v.contains("SSLEngine") && !v.contains("R=301"), "{v}");
        }
        let out = last(&cfg);
        let v = section(&out, "<VirtualHost *:8080>\n  ServerName envkit-ip-address.invalid\n");
        assert!(v.contains("*.*.*.*0 ") && v.contains("*.*.*.*9\n") && v.contains("FcgidWrapper") && !v.contains("R=301") && !v.contains("SSLEngine"), "{v}");
        assert_eq!(v.matches("<VirtualHost").count(), 1, "the last vhost of all: {out}");
        let guard = v.find("RewriteCond %{HTTP_HOST} \"!^[0-9]+\\.[0-9]+\\.[0-9]+\\.[0-9]+(:[0-9]+)?$\"\n  RewriteRule ^ - [R=404,L]").unwrap_or_else(|| panic!("{v}"));
        assert!(v.find("Cf-Ray").unwrap() < guard && guard < v.find("FcgidWrapper").unwrap(), "{v}");
        // The site keeps its own vhosts, and the ones for unknown names stay first.
        assert!(sites(&cfg).contains("  ServerName shop.test\n"));
        cfg.lan_access = false;
        assert!(!sites(&cfg).contains("Listen ") && !last(&cfg).contains("*.*.*.*"));
    }

    /// A site's LAN port of 80 is no stock `Listen 80` to move to Settings → Ports.
    #[test]
    fn the_listen_lines_of_envkits_own_files_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let root = tmp.path().join("apache");
        std::fs::create_dir_all(root.join("conf")).unwrap();
        std::fs::write(root.join("conf/httpd.conf"), "Listen 80\n").unwrap();
        configure_install(&root, &data).unwrap();
        std::fs::write(sites_conf_path(&data), "Listen 0.0.0.0:80 http\n").unwrap();
        sync_listen_scope(&root, &[IPV4_ANY], 8080, 8443).unwrap();
        assert_eq!(std::fs::read_to_string(sites_conf_path(&data)).unwrap(), "Listen 0.0.0.0:80 http\n");
        assert!(std::fs::read_to_string(root.join("conf/httpd.conf")).unwrap().contains("Listen 0.0.0.0:8080"));
    }

    #[test]
    fn phpbb_site_refuses_private_paths_case_insensitively() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.sites.push(Site { name: "board".into(), root: tmp.path().join("board"), php: Some("8.3.36".into()), rewrite: Some("phpbb".into()), ..Default::default() });
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let board = section(&out, "  ServerName board.test");
        assert!(board.contains("<LocationMatch \"(?i)^/(config\\.php|common\\.php|cache|files|images/avatars/upload|includes|phpbb|store|vendor)(/|$)\">
    Require all denied
  </LocationMatch>"), "{board}");
        assert!(board.contains("RewriteRule ^ app.php [L]"), "{board}");
    }

    #[test]
    fn a_php_site_over_fcgid_with_its_own_php_version() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.sites.push(Site { name: "old".into(), root: tmp.path().join("old"), php: Some("8.3.36".into()), rewrite: Some("thinkphp".into()), ..Default::default() });
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let root = fwd(tmp.path());
        // The unknown-host vhost comes first and refuses every name no vhost claims; localhost next.
        let first = out.find("<VirtualHost").unwrap();
        assert!(out[first..].starts_with("<VirtualHost *:8080>\n  ServerName envkit-unknown-host.invalid\n"), "{out}");
        assert!(out.contains("<VirtualHost *:8080>\n  ServerName localhost\n  ServerAlias 127.0.0.1 ::1\n"), "{out}");
        assert!(out[first..out.find("ServerName shop.test").unwrap()].contains("RewriteRule ^ - [R=404,L]"), "{out}");

        let shop = section(&out, "  ServerName shop.test");
        assert!(shop.contains(&format!("  DocumentRoot \"{root}/shop/public\"\n  DirectoryIndex index.php index.html index.htm\n")), "{shop}");
        assert!(shop.contains(&format!("    FcgidInitialEnv PHPRC \"{root}/conf/php\"\n    <FilesMatch \"(?i)\\.php$\">\n      Options +ExecCGI\n      SetHandler fcgid-script\n      FcgidWrapper \"{root}/services/php/8.4.15/php-cgi.exe\"\n")), "{shop}");
        // #249: php-cgi gets a writable temp dir (mod_fcgid passes no TEMP/TMP), or uploads fail.
        let temp = q(&std::env::temp_dir());
        assert!(shop.contains(&format!("  <IfModule fcgid_module>\n    FcgidInitialEnv TEMP {temp}\n    FcgidInitialEnv TMP {temp}\n    FcgidInitialEnv PHPRC ")), "{shop}");
        assert!(shop.contains("    RewriteCond %{REQUEST_FILENAME} !-f\n    RewriteCond %{REQUEST_FILENAME} !-d\n    RewriteRule ^ index.php [L]\n"), "{shop}");
        assert!(shop.contains("<IfModule !fcgid_module>"), "{shop}");
        let ssl = section(&out, "<VirtualHost *:8443>\n  ServerName shop.test");
        assert!(ssl.contains(&format!("  SSLEngine on\n  SSLCertificateFile \"{root}/certs/sites/shop.crt\"\n  SSLCertificateKeyFile \"{root}/certs/sites/shop.key\"\n")), "{ssl}");
        assert!(ssl.contains(&format!("  ErrorLog \"{root}/logs/sites/shop/apache-error.log\"\n  CustomLog \"{root}/logs/sites/shop/apache-access.log\" common\n</VirtualHost>")), "{ssl}");

        let old = section(&out, "  ServerName old.test");
        assert!(old.contains(&format!("FcgidInitialEnv PHPRC \"{root}/conf/php-8.3.36\"")) && old.contains("/services/php/8.3.36/php-cgi.exe\"\n"), "{old}");
        assert!(old.contains("    RewriteRule ^(.*)$ index.php?s=/$1 [QSA,L]\n"), "{old}");
        assert!(!out.contains("CacheRoot"), "{out}");

        // Review L5: a Custom config site whose own file caches on disk needs the CacheRoot too.
        let mut cfg = cfg.clone();
        let shop = cfg.sites.iter_mut().find(|s| s.name == "shop").unwrap();
        shop.custom_config = true;
        let own = custom_dir(&data).join("shop.conf");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "<VirtualHost *:8080>\n  ServerName shop.test\n  CacheEnable disk /\n</VirtualHost>\n").unwrap();
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        assert!(out.contains("CacheRoot ") && !out.contains("ServerName shop.test"), "{out}");
        std::fs::write(&own, "<VirtualHost *:8080>\n  ServerName shop.test\n</VirtualHost>\n").unwrap();
        assert!(!render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string()).contains("CacheRoot"));
        // Review L7: any whitespace and case count, a commented line doesn't, and a file of no
        // site counts (Apache includes every custom/*.conf); a parked one doesn't.
        let has = |files: &[(&str, &str)]| {
            for f in std::fs::read_dir(custom_dir(&data)).unwrap().flatten() {
                std::fs::remove_file(f.path()).unwrap();
            }
            for (n, t) in files {
                std::fs::write(custom_dir(&data).join(n), t).unwrap();
            }
            render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string()).contains("CacheRoot")
        };
        assert!(has(&[("shop.conf", "<VirtualHost *:8080>\n\tcacheenable\t \tDISK /\n</VirtualHost>\n")]));
        assert!(!has(&[("shop.conf", "<VirtualHost *:8080>\n  # CacheEnable disk /\n</VirtualHost>\n")]));
        assert!(has(&[("stray.conf", "CacheEnable disk /x\n")]));
        assert!(!has(&[("shop.conf.disabled", "CacheEnable disk /\n")]));
        assert!(!has(&[("shop.conf", "CacheEnable diskless /\n")]));
    }

    #[test]
    fn the_project_error_log_reaches_php_as_set_env_and_is_never_served() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        let root = fwd(tmp.path());
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        assert!(!out.contains("ENVKIT_PROJECT_ERROR_LOG"));
        let deny = "\n  <FilesMatch \"(?i)^php_error\\.log(\\.1)?$\">\n    Require all denied\n  </FilesMatch>";
        assert!(section(&out, "  ServerName shop.test").contains(deny), "denied with the setting off too: {out}");
        cfg.general.insert("php_project_error_log".into(), serde_json::Value::Bool(true));
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let shop = section(&out, "  ServerName shop.test");
        // SetEnv, never FcgidInitialEnv (mod_fcgid cuts its values at 256 bytes).
        assert!(shop.contains(&format!("\n  <IfModule env_module>\n    SetEnv ENVKIT_PROJECT_ERROR_LOG \"{root}/shop/php_error.log\"\n  </IfModule>")), "{shop}");
        assert!(!shop.contains("FcgidInitialEnv ENVKIT_PROJECT_ERROR_LOG"), "{shop}");
    }

    #[test]
    fn a_proxy_site_routes_and_a_node_dev_server() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        let route = crate::settings::proxy_routes::Route { path: "/api".into(), port: 4000, strip_prefix: true };
        cfg.sites = vec![
            Site { name: "api".into(), root: tmp.path().join("api"), proxy_port: Some(5050), framework: Some("proxy".into()), ..Default::default() },
            Site { name: "spa".into(), root: tmp.path().join("spa"), proxy_port: Some(5173), command: Some("npm run dev".into()), framework: Some("vite".into()), proxy_routes: vec![route], ..Default::default() },
        ];
        let out = render(&cfg, &data, &PhpSet::default(), &|p| p.to_string());
        let api = section(&out, "  ServerName api.test");
        assert!(api.contains("  ProxyPreserveHost On\n  ProxyRequests Off\n  ProxyErrorOverride Off\n  RewriteEngine On\n  RewriteCond %{HTTP:Upgrade} =websocket [NC]\n  RewriteRule ^/?(.*) \"ws://127.0.0.1:5050/$1\" [P,L]\n  ProxyPass / \"http://127.0.0.1:5050/\"\n  ProxyPassReverse / \"http://127.0.0.1:5050/\"\n  RequestHeader set X-Forwarded-Proto \"expr=%{REQUEST_SCHEME}\"\n"), "{api}");
        let spa = section(&out, "  ServerName spa.test");
        let route_at = spa.find("# Proxy route /api → 127.0.0.1:4000 (prefix stripped)").unwrap();
        assert!(route_at < spa.find("ProxyPass / \"http://127.0.0.1:5173/\"").unwrap(), "routes before the catch-all: {spa}");
        assert!(spa.contains("  RewriteRule \"^/api(?:/(.*))?$\" \"http://127.0.0.1:4000/$1\" [P,L]\n"), "{spa}");
        assert!(spa.contains("  ProxyPreserveHost Off\n"), "a Vite dev server gets its own Host: {spa}");
        assert!(!out.contains("FcgidWrapper"), "no PHP installed, no PHP handler: {out}");
    }

    /// A site root kept as a verbatim path (`\\?\D:\Herd\…`)
    /// came out as `DocumentRoot "//?/D:/Herd/my-api/public"`, which Apache reads as a UNC
    /// path and refuses, so the switch to Apache failed.
    #[cfg(windows)]
    #[test]
    fn a_verbatim_windows_site_root_is_written_as_a_plain_drive_path() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.sites.push(Site { name: "my-api".into(), root: PathBuf::from(r"\\?\D:\Herd\my-api"), doc_root: "public".into(), ..Default::default() });
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let site = section(&out, "  ServerName my-api.test");
        assert!(site.contains("  DocumentRoot \"D:/Herd/my-api/public\"\n"), "{site}");
        assert!(!out.contains("//?/"), "{out}");
        assert_eq!(crate::services::caddy::path_literal(Path::new(r"\\?\D:\Herd\app")), "\"D:/Herd/app\"");
        // A verbatim network share is the share itself (#279's case).
        assert_eq!(crate::services::render::config_path(Path::new(r"\\?\UNC\srv\share\site")), "//srv/share/site");
    }

    #[test]
    fn sleep_page_and_force_https() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.sites[0].asleep = true;
        cfg.sites.push(Site { name: "secure".into(), root: tmp.path().join("secure"), force_https: Some(true), aliases: vec!["www.secure.test".into()], ..Default::default() });
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let shop = section(&out, "  ServerName shop.test");
        let dir = fwd(&crate::services::sleep_page::dir(&data, "shop"));
        assert!(shop.contains(&format!("  DocumentRoot \"{dir}\"\n")) && shop.contains(&format!("  Alias \"/__envkit_sleep/\" \"{dir}/\"\n")), "{shop}");
        assert!(shop.contains("  RewriteRule ^ - [R=503,L]\n  ErrorDocument 503 /__envkit_sleep/%{ENV:ENVKIT_SLEEP_PAGE}\n  Header always set Retry-After \"60\""), "{shop}");
        assert!(!shop[..shop.find("</VirtualHost>").unwrap()].contains("FcgidWrapper"), "{shop}");
        let http = section(&out, "<VirtualHost *:8080>\n  ServerName secure.test\n  ServerAlias www.secure.test\n");
        let http = &http[..http.find("</VirtualHost>").unwrap()];
        assert!(http.contains("  RewriteEngine On\n  RewriteRule ^ https://%{SERVER_NAME}:8443%{REQUEST_URI} [R=301,L]\n") && !http.contains("FcgidWrapper"), "{http}");
        let ssl = section(&out, "<VirtualHost *:8443>\n  ServerName secure.test");
        assert!(ssl[..ssl.find("</VirtualHost>").unwrap()].contains("FcgidWrapper"), "{ssl}");
    }

    /// #268: a linked Laravel for Rust project before Prepare. Its folder was served, with an index.
    #[test]
    fn a_project_that_waits_for_prepare_gets_its_page_not_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        let root = tmp.path().join("rusty");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[dependencies]\nlaravel-rust = \"0.1\"\n").unwrap();
        cfg.sites = vec![Site { name: "rusty".into(), root: root.clone(), share_subdomain: Some("rusty-demo".into()), ..Default::default() }];
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let dir = fwd(&crate::services::not_ready_page::dir(&data, "rusty"));
        assert!(out.contains(&format!("  DocumentRoot \"{dir}\"\n")) && !out.contains(&format!("\"{}\"", fwd(&root))), "{out}");
        let share = section(&out, "  ServerName rusty-demo.envkit.net");
        assert!(share.contains("RewriteRule ^ - [R=503,L]") && !share[..share.find("</VirtualHost>").unwrap()].contains("not-ready"), "{share}");
    }

    #[test]
    fn reverb_octane_live_reload_and_phpmyadmin() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.sites[0].reverb = Some(serde_json::json!({ "enabled": true, "port": 8081 }));
        cfg.sites[0].octane = Some(serde_json::json!({ "enabled": true, "port": 8001 }));
        cfg.phpmyadmin.path = tmp.path().join("pma").display().to_string();
        let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
        let shop = section(&out, "  ServerName shop.test");
        assert!(shop.contains("ProxyPassMatch \"^/(app/[A-Za-z0-9_-]+)$\" \"http://127.0.0.1:8081/$1\""), "{shop}");
        assert!(shop.contains("RewriteCond %{REQUEST_URI} !^/(app/[A-Za-z0-9_-]+$|apps/)\n") && shop.contains("RewriteRule ^/?(.*)$ \"http://127.0.0.1:8001/$1\" [P,L]"), "{shop}");
        assert!(out.find("ServerName phpmyadmin.test").unwrap() < out.find("ServerName shop.test").unwrap(), "{out}");
        assert!(section(&out, "ServerName phpmyadmin.test").contains("/certs/sites/_phpmyadmin.crt"), "{out}");
        cfg.sites[0].octane = None;
        cfg.sites[0].reverb = None;
        cfg.sites[0].live_reload = serde_json::from_value(serde_json::json!({ "enabled": true })).ok();
        if crate::sites::live_reload::wanted(&cfg.sites[0]) {
            let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
            assert!(section(&out, "  ServerName shop.test").contains(&format!("  ProxyPass \"{}\" \"http://127.0.0.1:{}/\" flushpackets=on\n", crate::sites::live_reload::PATH_PREFIX, crate::sites::live_reload::port())), "{out}");
        }
    }

    #[test]
    fn the_error_log_httpd_conf_names() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("conf")).unwrap();
        let log = |conf: &str| {
            std::fs::write(root.join("conf/httpd.conf"), conf).unwrap();
            error_log(root)
        };
        assert_eq!(log("#ErrorLog \"logs/off.log\"\r\nErrorLog \"logs/error.log\"\r\nLogLevel warn\r\n"), Some(root.join("logs/error.log")));
        assert_eq!(log("ErrorLog 'logs/my error.log'\n"), Some(root.join("logs/my error.log")));
        assert_eq!(log("ErrorLog ${SRVROOT}/logs/e.log\n"), Some(PathBuf::from(format!("{}/logs/e.log", fwd(root)))));
        assert_eq!(log("ErrorLog logs/main.log\n<VirtualHost *:80>\n  ErrorLog logs/shop.log\n</VirtualHost>\n"), Some(root.join("logs/main.log")), "a vhost's log is not the server's");
        for none in ["Listen 80\n", "ErrorLog \"|bin/rotatelogs.exe logs/error.log 86400\"\n", "ErrorLog syslog:user\n"] {
            assert_eq!(log(none), None, "{none}");
        }
    }

    #[test]
    fn httpd_conf_patch_on_the_stock_file() {
        for stock in [STOCK.replace("\r\n", "\n"), crlf(STOCK)] {
            let eol = eol_of(&stock);
            let once = patch(&stock, false);
            assert_eq!(patch(&once, false), once, "idempotent");
            assert!(once.contains("Define SRVROOT \"C:/Users/me/EnvKit Data/services/apache/2.4.68/Apache24\"") && once.contains("ServerRoot \"C:/Users/me/EnvKit Data/services/apache/2.4.68/Apache24\""));
            assert!(once.contains(&format!("{eol}LoadModule rewrite_module modules/mod_rewrite.so{eol}")) && once.contains(&format!("{eol}LoadModule proxy_wstunnel_module modules/mod_proxy_wstunnel.so")));
            assert!(once.contains(&format!("{eol}ServerName localhost:80{eol}")));
            assert!(!once.contains("fcgid_module modules"), "no LoadModule for a missing mod_fcgid.so");
            assert_eq!(once.matches("\nListen 443").count(), 1);
            assert!(once.contains(&format!("{eol}# BEGIN envkit{eol}Listen 443{eol}<IfModule fcgid_module>{eol}")) && once.ends_with(&format!("IncludeOptional \"C:/d/conf/apache/custom/*.conf\"{eol}Include \"C:/d/conf/apache/envkit-apache-share-fallback.conf\"{eol}# END envkit{eol}")), "{once}");
            assert!(eol == "\n" || !once.replace("\r\n", "").contains('\n'), "CRLF kept throughout");

            let with = patch(&once, true);
            assert_eq!(with.matches("LoadModule fcgid_module modules/mod_fcgid.so").count(), 1);
            assert!(with.contains(&format!("LoadModule rewrite_module modules/mod_rewrite.so{eol}LoadModule fcgid_module modules/mod_fcgid.so{eol}")), "right after mod_rewrite");
            assert_eq!(patch(&with, true), with);

            // The user's own Listen 443 (or one in an Include) means none of ours.
            let theirs = stock.replace(&format!("Listen 80{eol}"), &format!("Listen 80{eol}Listen 443{eol}"));
            assert_eq!(patch(&theirs, false).matches("Listen 443").count(), 1);
            let ssl_include = patch_httpd_conf(&stock, &ConfPatch { root: "C:/a", fcgid_present: false, include_listens_443: true, sites_conf: "C:/s", custom_dir: "C:/c", share_fallback_conf: "C:/f" });
            assert!(!ssl_include.contains("Listen 443"));
        }
    }

    #[test]
    fn ports_and_loopback_move_and_restore_byte_for_byte() {
        for stock in [STOCK.replace("\r\n", "\n"), crlf(STOCK)] {
            let eol = eol_of(&stock);
            let conf = patch(&stock, true);
            let moved = sync_listen(&conf, Some(&[IPV4_ANY]), 8080, 8443);
            assert_eq!(sync_listen(&moved, Some(&[IPV4_ANY]), 8080, 8443), moved, "idempotent");
            assert!(moved.contains(&format!("# envkit-port-begin: Listen 80{eol}")), "{moved}");
            assert!(moved.contains(&format!("Listen 0.0.0.0:8080{eol}")) && moved.contains(&format!("Listen 0.0.0.0:8443{eol}")), "{moved}");
            assert!(!listen_line_re().captures_iter(&moved).any(|c| matches!(split_listen(&c[2]).1.as_str(), "80" | "443")), "{moved}");
            // A re-patch (start) after the move keeps one Listen for 443.
            let again = sync_listen(&patch(&moved, true), Some(&[IPV4_ANY]), 8080, 8443);
            assert_eq!(again, moved);
            let local = sync_listen(&moved, Some(&["127.0.0.1", "[::1]"]), 8080, 8443);
            assert!(local.contains(&format!("Listen 127.0.0.1:8080{eol}")) && local.contains(&format!("Listen [::1]:8443{eol}")) && !local.contains("0.0.0.0:8080"), "{local}");
            // Defaults and no loopback: the file as it was.
            assert_eq!(reconcile_listen(&reconcile_ports(&reconcile_listen(&local, None), 80, 443), None), conf);
        }
    }

    #[test]
    fn a_hand_written_address_is_kept_and_never_doubled() {
        let conf = "Listen 192.168.1.5:80\nListen 80\nListen 127.0.0.1:8080\n";
        let any = reconcile_listen(conf, Some(&[IPV4_ANY]));
        assert_eq!(any, "Listen 192.168.1.5:80\n# envkit-loopback-begin: Listen 80\nListen 0.0.0.0:80\n# envkit-loopback-end\nListen 127.0.0.1:8080\n");
        let ported = reconcile_ports("Listen 80\nListen 8080\n", 8080, 443);
        assert_eq!(ported, "# envkit-port-begin: Listen 80\n# envkit-port-end\nListen 8080\n", "8080 is already bound");
        assert_eq!(reconcile_ports(&ported, 80, 443), "Listen 80\nListen 8080\n");
    }

    #[test]
    fn includes_and_their_listen_443() {
        let root = Path::new("C:/Apache24");
        let incs = plain_includes("Include conf/extra/proxy-html.conf\r\n#Include conf/extra/httpd-ssl.conf\r\nIncludeOptional \"${SRVROOT}/conf/x.conf\"\r\nInclude conf/*.conf\r\n", root);
        assert_eq!(incs, vec![root.join("conf/extra/proxy-html.conf"), PathBuf::from("C:/Apache24/conf/x.conf")]);
        assert!(listens_on_443("Listen 0.0.0.0:443 https\r\n") && listens_on_443("  Listen 443") && !listens_on_443("#Listen 443\nListen 4430"));
    }

    #[test]
    fn mod_fcgid_from_zip_dll_or_stub() {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        w.add_directory("mod_fcgid-2.3.10/", opts).unwrap();
        w.start_file("mod_fcgid-2.3.10/CHANGES-FCGID", opts).unwrap();
        std::io::Write::write_all(&mut w, b"changes").unwrap();
        w.start_file("mod_fcgid.so", opts).unwrap();
        std::io::Write::write_all(&mut w, b"MZ module").unwrap();
        let zip = w.finish().unwrap().into_inner();
        assert_eq!(fcgid_from_download(&zip).unwrap(), b"MZ module");
        assert_eq!(fcgid_from_download(b"MZ bare dll").unwrap(), b"MZ bare dll");
        assert!(fcgid_from_download(b"<!DOCTYPE html>").unwrap_err().contains("not a zip"));

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Apache24");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/httpd.exe"), b"MZ").unwrap();
        let stub = tmp.path().join("stub.html");
        std::fs::write(&stub, b"<html>gone</html>").unwrap();
        let good = tmp.path().join("good.zip");
        std::fs::write(&good, &zip).unwrap();
        let (stub, good) = (format!("file://{}", stub.display()), format!("file://{}", good.display()));
        // Only the bytes with the pinned checksum are unpacked: the HTML stub (and any other
        // file a source serves instead) is refused before anything reads it.
        let sha = crate::services::installer::sha256_file(Path::new(good.trim_start_matches("file://"))).unwrap();
        let err = ensure_fcgid(&root, &[&stub], &sha, &FcgidFetch).unwrap_err();
        assert!(err.starts_with("mod_fcgid could not be downloaded") && err.contains("checksum mismatch"), "{err}");
        assert!(!root.join("modules/mod_fcgid.so").exists() && std::fs::read_dir(root.join("modules")).unwrap().count() == 0, "nothing is left of a refused download");
        let other = "0".repeat(64);
        let err = ensure_fcgid(&root, &[&good], &other, &FcgidFetch).unwrap_err();
        assert!(err.contains("checksum mismatch") && !root.join("modules/mod_fcgid.so").exists(), "{err}");
        ensure_fcgid(&root, &[&stub, &good], &sha, &FcgidFetch).unwrap();
        assert_eq!(std::fs::read(root.join("modules/mod_fcgid.so")).unwrap(), b"MZ module");
        assert_eq!(MOD_FCGID_SHA256.len(), 64);
    }

    #[test]
    fn configure_install_writes_the_block_and_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let root = tmp.path().join("Apache24");
        std::fs::create_dir_all(root.join("conf/extra")).unwrap();
        std::fs::write(root.join("conf/httpd.conf"), crlf(STOCK)).unwrap();
        std::fs::write(root.join("conf/extra/proxy-html.conf"), "Listen 443\r\n").unwrap();
        configure_install(&root, &data).unwrap();
        let conf = std::fs::read_to_string(root.join("conf/httpd.conf")).unwrap();
        assert!(!conf.contains("# BEGIN envkit\r\nListen 443"), "an Include already listens on 443: {conf}");
        assert!(conf.contains(&format!("Include \"{}\"", fwd(&sites_conf_path(&data)))));
        assert!(custom_dir(&data).is_dir() && sites_conf_path(&data).is_file() && root.join("logs").is_dir());
        sync_listen_scope(&root, &[IPV4_ANY], 8080, 8443).unwrap();
        let inc = std::fs::read_to_string(root.join("conf/extra/proxy-html.conf")).unwrap();
        assert_eq!(inc, "# envkit-port-begin: Listen 443\r\n# envkit-loopback-begin: Listen 8443\r\nListen 0.0.0.0:8443\r\n# envkit-loopback-end\r\n# envkit-port-end\r\n");
        sync_listen_scope(&root, &[IPV4_ANY], 80, 443).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("conf/extra/proxy-html.conf")).unwrap(), "# envkit-loopback-begin: Listen 443\r\nListen 0.0.0.0:443\r\n# envkit-loopback-end\r\n");
    }

    /// "Error occurred in handler for 'envkit:settings:save': Error:
    /// Apache refused the new config: httpd.exe: Syntax error on line 33 of D:/Programas/Archivos
    /// de EnvKit/services/apache/2.4.68/Apache24/conf/httpd.conf: ServerRoot must be a valid
    /// directory". The install's httpd.conf still named the folder it was patched in; the
    /// config check now runs this patch first, which points ServerRoot at the install again.
    #[test]
    fn configure_install_repoints_a_stale_server_root() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("Archivos de EnvKit"));
        let root = tmp.path().join("Archivos de EnvKit/services/apache/2.4.68/Apache24");
        std::fs::create_dir_all(root.join("conf")).unwrap();
        let stale = patch(&crlf(STOCK), false).replace("C:/Users/me/EnvKit Data", "C:/Programas/EnvKit Viejo");
        assert!(stale.contains("ServerRoot \"C:/Programas/EnvKit Viejo/services/apache/2.4.68/Apache24\""));
        std::fs::write(root.join("conf/httpd.conf"), &stale).unwrap();
        configure_install(&root, &data).unwrap();
        let conf = std::fs::read_to_string(root.join("conf/httpd.conf")).unwrap();
        assert!(conf.contains(&format!("ServerRoot \"{}\"", fwd(&root))) && conf.contains(&format!("Define SRVROOT \"{}\"", fwd(&root))), "{conf}");
        assert!(!conf.contains("EnvKit Viejo/services/apache"), "{conf}");
    }

    #[test]
    fn phpmyadmin_answers_the_local_machine_only() {
        // Apache listens on every interface with LAN access on (the
        // default) and phpMyAdmin signs in without a password: both of its vhosts take a local
        // client only (the <Location> after the <Directory>, so it wins), and no tunnel.
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = cfg(tmp.path());
        cfg.phpmyadmin.path = tmp.path().join("pma").display().to_string();
        for lan in [true, false] {
            cfg.lan_access = lan;
            let out = render(&cfg, &data, &php_set(tmp.path()), &|p| p.to_string());
            let blocks: Vec<&str> = out.split("<VirtualHost ").collect();
            let named = |n: &str| blocks.iter().filter(|b| b.contains(&format!("ServerName {n}\n"))).copied().collect::<Vec<_>>();
            let pma = named("phpmyadmin.test");
            assert_eq!(pma.len(), 2, "{out}");
            for b in &pma {
                let granted = b.find("Require all granted").unwrap_or_else(|| panic!("{b}"));
                let local = b.find("  <Location \"/\">\n    Require local\n  </Location>").unwrap_or_else(|| panic!("{b}"));
                assert!(granted < local, "{b}");
                assert!(b.contains("  RewriteEngine On\n  RewriteCond %{HTTP:Cf-Ray} .\n  RewriteRule ^ - [R=404,L]\n"), "{b}");
                assert!(b.contains("FcgidWrapper"), "still served to the local machine: {b}");
            }
            let shop = named("shop.test");
            assert_eq!(shop.len(), 2, "{out}");
            for b in &shop {
                assert!(!b.contains("Require local") && !b.contains("Cf-Ray"), "{b}");
            }
            assert_eq!(out.matches("Require local").count(), 2, "{out}");
        }
    }
}
