//! The Caddyfile (Electron's engine/render/caddy.ts), for when Caddy is the active web server.
//! Caddy maps onto the nginx model: PHP goes over FastCGI to EnvKit's own php-fpm/php-cgi
//! (`php_fastcgi 127.0.0.1:<port>`), TLS is the local chain, and automatic HTTPS is off so Caddy
//! never reaches an ACME CA for `.test` names. Every vhost is a snippet plus one https block
//! (tls + import) and one http block, because `tls` may only live in an all-https block.
//!
//! The same renderer serves FrankenPHP ([`Engine::FrankenPhp`]), Caddy with PHP embedded: PHP
//! runs in-process (`php_server`, so a site's pinned PHP version and its port don't apply), with
//! its own ports, admin endpoint and state folder (frankenphp.rs).
//!
//! Ported: PHP sites (rewrite templates), dev-server and production Node sites, reverse-proxy
//! sites, the sleep page, proxy routes, browser auto-refresh, force-HTTPS, aliases, the upload cap
//! and phpMyAdmin, share blocks (share-split.ts: an open block for a quick tunnel's host, a
//! basic_auth one for the envkit.net and own-domain hosts, the share's APP_URL and Vite
//! pass-through), the 127.0.0.1/localhost default block that refuses tunnels, and the hostless
//! catch-all for share hosts no site claims, and Custom config sites: a user-owned
//! `custom/<site>.caddy` per engine, seeded once and imported (`import custom/*.caddy`).

use std::path::{Path, PathBuf};

use crate::settings::config::{Config, Site};
use crate::base::paths::DataDir;

/// Caddy's admin endpoint, loopback only; `caddy reload` talks to it. Tests move it with
/// ENVKIT_CADDY_ADMIN_PORT so a real Caddy on 2019 is never reloaded by mistake.
pub fn admin_address() -> String {
    let port = std::env::var("ENVKIT_CADDY_ADMIN_PORT").ok().and_then(|p| p.parse::<u16>().ok()).filter(|p| *p > 0).unwrap_or(2019);
    format!("127.0.0.1:{port}")
}

pub fn dir(data: &DataDir) -> PathBuf {
    data.conf("caddy")
}

/// Which server the Caddyfile is for (Electron's CaddyEngine).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Caddy,
    FrankenPhp,
}

impl Engine {
    /// The engine a supervisor unit runs, for the two Caddy-based web servers.
    pub fn of_unit(id: &str) -> Option<Engine> {
        match id {
            "caddy" => Some(Engine::Caddy),
            "frankenphp" => Some(Engine::FrankenPhp),
            _ => None,
        }
    }

    /// The port of [`Engine::admin_address`].
    pub fn admin_port(self) -> u16 {
        self.admin_address().rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or_default()
    }

    fn ports(self, cfg: &Config) -> (u16, u16) {
        match self {
            Engine::Caddy => (cfg.ports.caddy_http, cfg.ports.caddy_https),
            Engine::FrankenPhp => (cfg.ports.frankenphp_http, cfg.ports.frankenphp_https),
        }
    }

    pub fn admin_address(self) -> String {
        match self {
            Engine::Caddy => admin_address(),
            Engine::FrankenPhp => crate::services::frankenphp::admin_address(),
        }
    }

    pub fn dir(self, data: &DataDir) -> PathBuf {
        match self {
            Engine::Caddy => dir(data),
            Engine::FrankenPhp => crate::services::frankenphp::dir(data),
        }
    }
}

pub fn caddyfile_path(data: &DataDir) -> PathBuf {
    dir(data).join("Caddyfile")
}

/// The user-owned vhosts of Custom config sites (Electron's caddyCustomVhostDir), imported by
/// `engine`'s Caddyfile: `<conf>/caddy/custom`, `<conf>/frankenphp/custom`.
pub fn custom_dir(data: &DataDir, engine: Engine) -> PathBuf {
    engine.dir(data).join("custom")
}

/// A Custom config site's own file for `engine` (Electron's customVhostFile).
pub fn custom_vhost_path(data: &DataDir, engine: Engine, site: &str) -> PathBuf {
    custom_dir(data, engine).join(format!("{site}.caddy"))
}

/// What a Custom config site's file is seeded with, ONCE (Electron's renderCustomVhostSeed):
/// the blocks the Caddyfile would hold for it, awake (a seeded sleep page would outlive the
/// sleep), under a header saying the file is the user's.
pub fn custom_vhost_seed(cfg: &Config, data: &DataDir, engine: Engine, site: &Site) -> String {
    let site = crate::services::not_ready_page::for_seed(site);
    let label = match engine {
        Engine::Caddy => "Caddy",
        Engine::FrankenPhp => "FrankenPHP",
    };
    let mut taken: Vec<String> = vec![];
    // Snippet names the other custom files declare stay theirs (a seed that redeclared one
    // would refuse the whole config).
    let omit = custom_omit(cfg, data, engine).snippets_only();
    let blocks = site_blocks(cfg, engine, data, &site, &mut taken, &omit);
    format!(
        "# EnvKit — user-owned {label} vhost. Generated ONCE; EnvKit will NOT touch it\n# again (reloads won't overwrite your changes). Delete it or turn off \"Custom\n# config\" for this site to hand the vhost back to EnvKit.\n\n{}\n",
        blocks.join("\n\n")
    )
}

/// The site addresses a Caddyfile's top-level blocks declare, as written (Electron's
/// caddySiteAddressKeys): `a.test:8443, http://b.test {` gives both. Snippets `(name) {` and
/// the global options block carry none; comments and quoted text are not structure; an address
/// list continues on the next line only after a trailing comma.
pub fn site_address_keys(text: &str) -> Vec<String> {
    let mut hosts = vec![];
    let mut depth = 0usize;
    let mut header: Vec<String> = vec![];
    for raw in text.lines() {
        let tokens = caddyfile_tokens(raw);
        for token in &tokens {
            match token.as_str() {
                "{" => {
                    if depth == 0 && header.first().is_some_and(|h| !h.starts_with('(')) {
                        hosts.append(&mut header);
                    }
                    header.clear();
                    depth += 1;
                }
                "}" => depth = depth.saturating_sub(1),
                t if depth == 0 => header.extend(t.split(',').filter(|s| !s.is_empty()).map(str::to_string)),
                _ => {}
            }
        }
        if depth == 0 && tokens.last().is_some_and(|l| !l.ends_with(',')) {
            header.clear();
        }
    }
    hosts
}

/// One line's tokens up to a comment: quoted and backquoted values stay whole.
fn caddyfile_tokens(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut tok = String::new();
        if c == '"' || c == '`' {
            tok.push(c);
            chars.next();
            let mut escaped = false;
            for d in chars.by_ref() {
                tok.push(d);
                if c == '"' && d == '\\' && !escaped {
                    escaped = true;
                    continue;
                }
                if d == c && !escaped {
                    break;
                }
                escaped = false;
            }
        } else {
            if c == '#' {
                break;
            }
            while let Some(&d) = chars.peek() {
                if d.is_whitespace() {
                    break;
                }
                tok.push(d);
                chars.next();
            }
        }
        out.push(tok);
    }
    out
}

/// The host of a Caddy site address (`https://host:443/path` → `host`), None when it names
/// none (`:443`, a placeholder, a quoted value): Electron's caddyAddressHost.
pub fn address_host(address: &str) -> Option<String> {
    // A quoted address is the same address to Caddy.
    let unq = unquote(address.trim());
    let mut a = unq.as_str();
    if let Some(i) = a.find("://") {
        if a[..i].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && a[..i].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) {
            a = &a[i + 3..];
        }
    }
    let a = a.split('/').next().unwrap_or("");
    // An IPv6 literal keeps its brackets: `[::1]:8443` → `[::1]`.
    if let Some(rest) = a.strip_prefix('[') {
        let end = rest.find(']')?;
        let ip = &rest[..end];
        let tail = &rest[end + 1..];
        let ok = !ip.is_empty() && ip.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') && (tail.is_empty() || tail.strip_prefix(':').is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())));
        return ok.then(|| format!("[{ip}]"));
    }
    let a = match a.rfind(':') {
        Some(i) if a[i + 1..].chars().all(|c| c.is_ascii_digit()) => &a[..i],
        _ => a,
    };
    let ok = a.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '*') && a.chars().all(|c| c.is_ascii_alphanumeric() || ".*-".contains(c));
    ok.then(|| a.to_string())
}

/// A file's text as a server reads it: lossy UTF-8, without a leading BOM.
pub fn read_lossy(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_string()
}

/// The custom vhost files `engine`'s Caddyfile takes in (`custom/*.caddy`, no dotfiles, as
/// Caddy's import glob), sorted, with their text.
fn custom_files(data: &DataDir, engine: Engine) -> Vec<(PathBuf, String)> {
    let Ok(rd) = std::fs::read_dir(custom_dir(data, engine)) else { return vec![] };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "caddy") && p.file_name().is_some_and(|n| !n.to_string_lossy().starts_with('.')) && p.is_file())
        .collect();
    files.sort();
    // Read as Caddy reads them: bytes that aren't UTF-8 don't hide the rest, a BOM isn't text.
    files.into_iter().filter_map(|p| std::fs::read(&p).ok().map(|b| (p, read_lossy(&b)))).collect()
}

/// How the Caddyfile takes in the custom vhosts: `import <custom>/*.caddy` (a glob that matches
/// nothing is fine). Caddy treats the whole import path as a glob (a relative one too: it is
/// joined to the Caddyfile's folder), so a data folder whose path holds any glob character
/// (`[`, `]`, `*`, `?`, and off Windows `\`, which Go's glob reads as an escape there) can't be
/// imported from: then the files are inlined, each between
/// begin/end markers carrying a token new on every render ([`inlined_file_at`] maps an error's
/// line back to its file). A restart renders the Caddyfile again, so an edit is picked up either way.
fn custom_include(data: &DataDir, engine: Engine) -> String {
    let dir = custom_dir(data, engine);
    let glob_path = path_has_glob_character(&dir.display().to_string());
    if !glob_path && !glob_meets_a_non_file(&dir) {
        return format!("import {}", import_glob_literal(&dir));
    }
    // A token no user comment can know: new on every render (time, process, folder).
    let token = {
        use sha2::{Digest, Sha256};
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or_default();
        let h = Sha256::digest(format!("{now}:{}:{}", std::process::id(), dir.display()).as_bytes());
        format!("{h:x}")[..16].to_string()
    };
    let why = if glob_path {
        "Caddy can't import from this data folder's path (it holds a glob character: [, ], *, ? or, off Windows, a backslash)"
    } else {
        "a folder (or another non-file) named *.caddy sits in the custom folder, and Caddy refuses to import one"
    };
    let mut out = vec![format!("# Custom config vhosts, inlined ({INLINE_TAG} {token}): {why}.")];
    for (p, text) in custom_files(data, engine) {
        out.push(format!("# {INLINE_TAG} {token} begin {}\n{}\n# {INLINE_TAG} {token} end", p.display(), text.trim_end()));
    }
    out.join("\n\n")
}

/// Whether `import <dir>/*.caddy` would meet something Caddy refuses to import: an entry the
/// glob matches (Caddy skips names starting with a dot) that isn't a regular file, such as a
/// folder named `site.caddy`. One such entry refuses the whole config, so the files are inlined
/// instead (only regular files, as [`custom_files`] reads them).
fn glob_meets_a_non_file(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| {
        let p = e.path();
        p.extension().is_some_and(|x| x == "caddy") && !e.file_name().to_string_lossy().starts_with('.') && !p.is_file()
    })
}

/// The quoted `<dir>/*.caddy` import glob, with the OS's own separators: Caddy skips dot-names
/// in a glob's matches only when it can split the pattern's last segment on the OS separator, so
/// on Windows a forward-slash pattern would import `.old.caddy` too, and our view (which skips
/// dot-names: [`custom_files`], [`glob_meets_a_non_file`]) would no longer match Caddy's. Inside
/// quotes Caddy drops a backslash only before a `"` (that is the escape) and keeps every other.
fn import_glob_literal(dir: &Path) -> String {
    let pattern = dir.join("*.caddy").display().to_string();
    let pattern = if cfg!(windows) { pattern.replace('/', "\\") } else { pattern };
    format!("\"{}\"", pattern.replace('"', "\\\""))
}

/// Whether Caddy's import (Go's `filepath.Glob`) would read part of `path` as glob syntax:
/// `[`, `]`, `*`, `?`, and off Windows `\` (an escape there; on Windows it is the separator).
fn path_has_glob_character(path: &str) -> bool {
    path.contains(['[', ']', '*', '?']) || (!cfg!(windows) && path.contains('\\'))
}

const INLINE_TAG: &str = "envkit-inline";

/// The custom vhost file an inlined Caddyfile's line `line` (1-based) belongs to, for an error
/// that names only `Caddyfile:<line>` (see [`custom_include`]). Only the markers carrying this
/// render's token count (a comment in a custom file can't forge them); a line after a file's end
/// marker belongs to the generated config (None).
pub fn inlined_file_at(data: &DataDir, engine: Engine, line: usize) -> Option<PathBuf> {
    let text = std::fs::read_to_string(engine.dir(data).join("Caddyfile")).ok()?;
    let lead = format!("# Custom config vhosts, inlined ({INLINE_TAG} ");
    let token = text.lines().find_map(|l| l.strip_prefix(&lead)).and_then(|r| r.split(')').next())?.to_string();
    let (begin, end) = (format!("# {INLINE_TAG} {token} begin "), format!("# {INLINE_TAG} {token} end"));
    let mut current: Option<PathBuf> = None;
    for l in text.lines().take(line) {
        if let Some(p) = l.strip_prefix(&begin) {
            current = Some(PathBuf::from(p));
        } else if l == end {
            current = None;
        }
    }
    current
}

/// Every site address the user's custom vhosts for `engine` declare, lowercased.
fn custom_address_keys(data: &DataDir, engine: Engine) -> Vec<String> {
    custom_files(data, engine).iter().flat_map(|(_, t)| site_address_keys(t)).map(|k| unquote(k.trim()).to_lowercase()).collect()
}

/// The site address `address` normalised (`scheme://host:port`, the host lowercased), None for
/// one that names no exact host (a wildcard, `:443`, a placeholder). An address without a
/// scheme is https unless its port is the http port; without a port it takes its scheme's (the
/// engine's http_port / https_port global options).
pub fn address_key(address: &str, http: u16, https: u16) -> Option<String> {
    // A wildcard host is a host too: Caddy compares site addresses as written.
    let host = address_host(address)?;
    let lower = address.to_ascii_lowercase();
    let scheme = ["http://", "https://"].into_iter().find(|s| lower.starts_with(s)).map(|s| s.trim_end_matches("://"));
    let rest = scheme.map_or(lower.as_str(), |s| &lower[s.len() + 3..]);
    let authority = rest.split('/').next().unwrap_or("");
    let port = authority.rsplit_once(':').and_then(|(_, p)| p.parse::<u16>().ok());
    let (scheme, port) = match (scheme, port) {
        (Some("http"), p) => ("http", p.unwrap_or(http)),
        (Some(_), p) => ("https", p.unwrap_or(https)),
        (None, Some(p)) if p == http => ("http", p),
        (None, p) => ("https", p.unwrap_or(https)),
    };
    Some(format!("{scheme}://{}:{port}", host.to_lowercase()))
}

/// What the custom vhosts take from a render: the generated addresses (`scheme://host:port`)
/// left out, and the snippet names they declare (a generated snippet of the same name would be
/// a redeclaration Caddy refuses, so EnvKit's gets a free name instead). `emitted` = the
/// snippet names this render has declared so far: two names that sanitize alike (`blog-2`,
/// `blog_2`, `blog.2`) or a suffix another name already has never declare one twice.
#[derive(Debug, Clone, Default)]
pub struct Omit {
    keys: Vec<String>,
    snippets: Vec<String>,
    emitted: std::cell::RefCell<Vec<String>>,
}

impl Omit {
    fn takes(&self, key: &str) -> bool {
        self.keys.iter().any(|k| k == key)
    }

    /// `name`, or `name_2`, `name_3`, ... when a custom vhost declares it or this render
    /// already declared it; the name returned counts as declared from now on.
    fn snippet(&self, name: &str) -> String {
        let mut emitted = self.emitted.borrow_mut();
        let free = |c: &str| !self.snippets.iter().any(|s| s == c) && !emitted.iter().any(|s| s == c);
        let pick = std::iter::once(name.to_string()).chain((2..).map(|n| format!("{name}_{n}"))).find(|c| free(c)).unwrap_or_else(|| name.to_string());
        emitted.push(pick.clone());
        pick
    }

    /// Only the snippet names the custom vhosts declare (no omitted addresses): what a seed
    /// keeps clear of, since it holds all of its site's addresses.
    fn snippets_only(&self) -> Omit {
        Omit { snippets: self.snippets.clone(), ..Omit::default() }
    }
}

/// The snippet names (`(name) {`) a Caddyfile's top level declares.
pub fn snippet_names(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut depth = 0usize;
    let mut header: Vec<String> = vec![];
    for raw in text.lines() {
        for token in caddyfile_tokens(raw) {
            match token.as_str() {
                "{" => {
                    if depth == 0 && header.len() == 1 && header[0].starts_with('(') && header[0].ends_with(')') {
                        out.push(header[0].trim_start_matches('(').trim_end_matches(')').to_string());
                    }
                    header.clear();
                    depth += 1;
                }
                "}" => depth = depth.saturating_sub(1),
                t if depth == 0 => header.push(t.to_string()),
                _ => {}
            }
        }
        if depth == 0 {
            header.clear();
        }
    }
    out
}

/// What a custom vhost does to a generated address (checked against Caddy 2.11.4's `adapt`).
/// Caddy refuses only a site address written exactly as another block writes it: a `Clash`.
/// Another spelling of the same scheme, host and port (case, no scheme, an explicit default
/// port) is an `Overlap`. In both the generated block leaves that one address out, so the custom
/// file (imported first) serves it. An address with a path (`a.test/hooks/*`) takes nothing:
/// Caddy routes by path, the custom block first; `Path` is only a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meet {
    Clash,
    Overlap,
    Path,
}

/// One custom address that meets a generated one: its host, how, the address as the file writes
/// it, and the generated address it meets (`scheme://host:port`).
#[derive(Debug, Clone)]
struct Take {
    host: String,
    meet: Meet,
    written: String,
    key: String,
}

/// Whether a site address carries a path (`a.test/hooks/*`, `https://a.test:8443/x`, even a bare
/// trailing `a.test/`): Caddy routes it by path, so it takes no generated address.
fn has_path(address: &str) -> bool {
    let rest = address.split_once("://").map_or(address, |(_, r)| r);
    rest.contains('/')
}

/// Every address of the custom vhost `text` that meets a generated address under `engine`.
fn takes(cfg: &Config, engine: Engine, text: &str) -> Vec<Take> {
    let (http, https) = engine.ports(cfg);
    let raw: Vec<String> = site_address_keys(text).into_iter().map(|a| unquote(a.trim())).collect();
    let mut out: Vec<Take> = vec![];
    for written in &raw {
        let Some(key) = address_key(written, http, https) else { continue };
        let host = key.split_once("://").map_or(key.as_str(), |(_, r)| r).rsplit_once(':').map_or(key.as_str(), |(h, _)| h).to_string();
        let (h_text, s_text) = addresses(std::slice::from_ref(&host), http, https);
        let generated = [(h_text, format!("http://{host}:{http}")), (s_text, format!("https://{host}:{https}"))];
        let Some((text_form, _)) = generated.iter().find(|(_, k)| *k == key) else { continue };
        let meet = if has_path(written) {
            Meet::Path
        } else if raw.contains(text_form) {
            Meet::Clash
        } else {
            Meet::Overlap
        };
        if !out.iter().any(|t| t.key == key && t.meet == meet) {
            out.push(Take { host, meet, written: written.clone(), key });
        }
    }
    out
}

/// A quoted site address as Caddy reads it (`"a.test:8443"` → `a.test:8443`).
fn unquote(a: &str) -> String {
    a.strip_prefix('"').and_then(|r| r.strip_suffix('"')).or_else(|| a.strip_prefix('`').and_then(|r| r.strip_suffix('`'))).unwrap_or(a).to_string()
}

/// Who the generated config gives `host` to under this config: the default block, a tool, or a
/// site (its name, domain, alias or share host) other than `except` and other than a Custom
/// config site (whose file is its own). A loopback name is the default block's unless `except`
/// is the site the default block serves.
fn generated_owner(cfg: &Config, host: &str, except: Option<&str>) -> Option<String> {
    let h = host.trim().to_lowercase();
    if ["127.0.0.1", "localhost", "[::1]"].contains(&h.as_str()) {
        let chosen = cfg.general.get("default_site").and_then(|v| v.as_str()).map(str::trim).unwrap_or_default();
        return (except.is_none() || except != Some(chosen)).then(|| "the default site".into());
    }
    if cfg.phpmyadmin.served_host().is_some_and(|t| t.eq_ignore_ascii_case(&h)) {
        return Some("phpMyAdmin".into());
    }
    if let Some((_, name)) = crate::services::admin_ui::served(cfg).into_iter().find(|(ui, _)| ui.hostname.eq_ignore_ascii_case(&h)) {
        return Some(name.to_string());
    }
    cfg.sites.iter().filter(|s| !s.disabled && !s.custom_config && Some(s.name.as_str()) != except).find_map(|s| {
        if s.hostnames(&cfg.tld).iter().any(|n| n.eq_ignore_ascii_case(&h)) {
            Some(format!("site \"{}\"", s.name))
        } else if crate::sharing::share_render::public_share_hosts(s).iter().any(|n| n.eq_ignore_ascii_case(&h)) {
            Some(format!("site \"{}\"'s share", s.name))
        } else {
            None
        }
    })
}

/// A custom vhost taking an address a generated block has: shown in the window
/// (status.warnings), never an apply error (every service start renders; one file must not
/// stop them all).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomNote {
    pub clash: bool,
    pub message: String,
}

/// `scheme://host:port` → "https on port 8443".
fn scheme_port(key: &str) -> String {
    let (scheme, rest) = key.split_once("://").unwrap_or(("", key));
    let port = rest.rsplit_once(':').map_or("", |(_, p)| p);
    format!("{scheme} on port {port}")
}

/// What `file` (text `text`) takes from the generated config of `engine`, address by address.
/// `own` is the site the file is named after when that site has Custom config on, else None.
fn file_notes(cfg: &Config, engine: Engine, file: &Path, text: &str, own: Option<&str>) -> Vec<CustomNote> {
    let hand_back = match own {
        Some(site) => format!("remove it from that file, or turn off Custom config for site \"{site}\""),
        None => "this file belongs to no site: remove that address from it, or delete the file".to_string(),
    };
    takes(cfg, engine, text)
        .into_iter()
        .filter_map(|t| {
            let owner = generated_owner(cfg, &t.host, own)?;
            let at = scheme_port(&t.key);
            let f = file.display();
            Some(match t.meet {
                Meet::Clash => CustomNote { clash: true, message: format!("The Custom config vhost {f} declares {} exactly as {owner}'s generated block does, which Caddy refuses. EnvKit left that address ({}, {at}) out of {owner}'s block, so the file serves it; the block's other addresses stay. To give it back, {hand_back}.", t.written, t.key) },
                Meet::Overlap => CustomNote { clash: false, message: format!("Note: the Custom config vhost {f} also answers {} ({}, {at}), so EnvKit left that address out of {owner}'s generated block and the file serves it; the block's other addresses stay. To give it back, {hand_back}.", t.written, t.key) },
                Meet::Path => CustomNote { clash: false, message: format!("Note: the Custom config vhost {f} routes {} on {owner}'s address {} ({at}). Caddy reads that file first, so those paths go to it and everything else to {owner}'s generated block.", t.written, t.key) },
            })
        })
        .collect()
}

/// The site a custom file belongs to: the one it is named after, when it has Custom config on.
fn file_site<'a>(cfg: &'a Config, file: &Path) -> Option<&'a str> {
    let stem = file.file_stem()?.to_string_lossy().into_owned();
    cfg.sites.iter().find(|s| s.name == stem && s.custom_config && !s.disabled).map(|s| s.name.as_str())
}

/// Everything `engine`'s custom vhosts take from its generated config.
pub fn custom_notes(cfg: &Config, data: &DataDir, engine: Engine) -> Vec<CustomNote> {
    custom_files(data, engine).into_iter().flat_map(|(p, t)| file_notes(cfg, engine, &p, &t, file_site(cfg, &p))).collect()
}

/// The notes of `engine`'s last render (render_for stores them), for the window's status poll.
static LAST_NOTES: std::sync::Mutex<[Vec<CustomNote>; 2]> = std::sync::Mutex::new([Vec::new(), Vec::new()]);

fn notes_slot(engine: Engine) -> usize {
    match engine {
        Engine::Caddy => 0,
        Engine::FrankenPhp => 1,
    }
}

/// The notes [`render_for`] found last time it rendered `engine`'s Caddyfile.
pub fn last_notes(engine: Engine) -> Vec<CustomNote> {
    LAST_NOTES.lock().map(|n| n[notes_slot(engine)].clone()).unwrap_or_default()
}

/// Why turning on Custom config for `site` must not bring back the parked file `file`: it takes
/// an address a generated block has under the active `engine` (a user action: refused).
pub fn restore_refusal(cfg: &Config, engine: Engine, file: &Path, text: &str, site: &str) -> Option<String> {
    takes(cfg, engine, text).into_iter().filter(|t| t.meet != Meet::Path).find_map(|t| {
        let owner = generated_owner(cfg, &t.host, Some(site))?;
        Some(format!("The parked Custom config vhost {} declares {} ({}), which {owner} uses now. Edit or delete that file, then turn Custom config on again.", file.display(), t.written, scheme_port(&t.key)))
    })
}

/// What `engine`'s custom vhosts take: the generated addresses they declare (left out of the
/// generated blocks, address by address, in [`vhost`]; a path address takes nothing) and their
/// snippet names.
fn custom_omit(cfg: &Config, data: &DataDir, engine: Engine) -> Omit {
    let (http, https) = engine.ports(cfg);
    let files = custom_files(data, engine);
    let mut keys: Vec<String> = files
        .iter()
        .flat_map(|(_, t)| site_address_keys(t))
        .map(|a| unquote(a.trim()))
        .filter(|a| !has_path(a))
        .filter_map(|a| address_key(&a, http, https))
        .collect();
    keys.sort();
    keys.dedup();
    let snippets = files.iter().flat_map(|(_, t)| snippet_names(t)).collect();
    Omit { keys, snippets, ..Omit::default() }
}

/// Why `host` can't go to another site, a share or a tool: a Custom config vhost (Caddy's or
/// FrankenPHP's: the inactive Caddyfile matters too) already answers one of its addresses, so
/// that address would be left out of the new block. `except` = the site whose own file it may be.
pub fn custom_claim(cfg: &Config, data: &DataDir, host: &str, except: Option<&str>) -> Option<String> {
    let want = host.trim().to_lowercase();
    [Engine::Caddy, Engine::FrankenPhp].into_iter().find_map(|engine| {
        custom_files(data, engine).into_iter().find_map(|(file, text)| {
            let site = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let hit = Some(site.as_str()) != except && takes(cfg, engine, &text).iter().any(|t| t.host == want && t.meet != Meet::Path);
            hit.then(|| format!("{want} is declared in the Custom config vhost of site \"{site}\" ({}). Pick another hostname, or remove it from that file.", file.display()))
        })
    })
}

/// Quotes a path for the Caddyfile and Apache's config (forward slashes work on Windows too),
/// without the `\\?\` verbatim prefix a canonicalized Windows path carries: Apache reads
/// `//?/D:/Herd/app/public` as a UNC path and refuses it ("check_unc: UNC path … not allowed by
/// UNCList", then "DocumentRoot must be a directory"). nginx's
/// [`crate::services::render::config_path`] already left it out.
pub fn path_literal(p: &Path) -> String {
    let s = crate::services::render::config_path(p).replace('\\', "/");
    format!("\"{}\"", s.replace('"', "\\\""))
}

/// Site addresses can't be quoted: a name with whitespace or braces is dropped.
fn valid_host(h: &str) -> bool {
    !h.is_empty() && !h.chars().any(|c| c.is_whitespace() || matches!(c, '"' | '{' | '}'))
}

/// Explicit-scheme addresses so Caddy never redirects or makes certificates on its own.
pub fn addresses(hosts: &[String], http: u16, https: u16) -> (String, String) {
    let (mut h, mut s) = (vec![], vec![]);
    for host in hosts.iter().filter(|h| valid_host(h)) {
        h.push(if http == 80 { format!("http://{host}") } else { format!("http://{host}:{http}") });
        s.push(if https == 443 { format!("https://{host}") } else { format!("https://{host}:{https}") });
    }
    (h.join(", "), s.join(", "))
}

fn snippet(kind: &str, name: &str) -> String {
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    format!("envkit_{kind}_{safe}")
}

/// nginx `client_max_body_size` (1024m / 512k / 2g / 0) → Caddy `max_size`; 0 = unlimited.
pub fn max_body_size(nginx: &str) -> Option<String> {
    let t = nginx.trim();
    let (num, unit) = match t.chars().last() {
        Some(c) if c.is_ascii_alphabetic() => (&t[..t.len() - 1], c.to_ascii_lowercase()),
        _ => (t, ' '),
    };
    let n: u64 = num.parse().ok()?;
    if n == 0 {
        return None;
    }
    let u = match unit {
        'k' => "KB",
        'm' => "MB",
        'g' => "GB",
        ' ' => "B",
        _ => return None,
    };
    Some(format!("{n}{u}"))
}

fn body_limit(cfg: &Config) -> String {
    let opts = crate::services::nginx_opts::merge(&cfg.nginx_options);
    match max_body_size(opts["client_max_body_size"].as_str().unwrap_or("1024m")) {
        Some(s) => format!("request_body {{\n\t\tmax_size {s}\n\t}}"),
        None => String::new(),
    }
}

/// A site's access log. Caddy rotates it itself (`log_rotation` leaves it alone), by default only
/// past 100 MB and with ten old ones kept.
fn access_log(data: &DataDir, name: &str) -> String {
    format!("log {{\n\t\t{}\n\t}}", log_output(data, name))
}

/// The older one stays as text: the last visit is read from it (last_visit.rs).
fn log_output(data: &DataDir, name: &str) -> String {
    let file = data.root().join("logs").join("sites").join(name).join("access.log");
    format!("output file {} {{\n\t\t\troll_size 10MiB\n\t\t\troll_keep 1\n\t\t\troll_uncompressed\n\t\t}}", path_literal(&file))
}

/// `php_fastcgi`'s own list is `{path} {path}/index.php index.php`: a folder with only an
/// index.html (a static site, a Vite project whose dev server is off) went to a missing index.php,
/// a 404 at `/`. nginx's `index index.php index.html index.htm`, in its order. `=404`: with
/// index.php last Caddy sends a missing file there without looking whether it exists, so a site
/// without one got a 502 while PHP was stopped; a front controller that exists gets it as before.
const PHP_TRY_FILES: &str = "try_files {path} {path}/index.php {path}/index.html {path}/index.htm index.php =404";

/// `/docs` with a docs/index.html goes to `/docs/`, as on nginx (php_fastcgi does it for
/// index.php only): served in place, the page's relative links would point one folder up. In a
/// `route`, which Caddy runs after a share's basic_auth (a bare `redir` runs before it).
fn html_folder_redirect() -> String {
    "@envkit_html_folder {\n\t\tnot path */\n\t\tfile {\n\t\t\ttry_files {path}/index.html {path}/index.htm\n\t\t}\n\t}\n\troute @envkit_html_folder {\n\t\tredir {http.request.orig_uri.path}/{http.request.orig_uri.prefixed_query} 308\n\t}".into()
}

/// FrankenPHP's `php_server` knows index.php only: `/docs/` with a docs/index.html and no
/// docs/index.php showed the site's own start page.
fn html_folder_index() -> [String; 2] {
    [
        "@envkit_html_index {\n\t\tpath */\n\t\tnot file {path}/index.php\n\t\tfile {\n\t\t\ttry_files {path}/index.html {path}/index.htm\n\t\t}\n\t}".into(),
        "rewrite @envkit_html_index {http.matchers.file.relative}".into(),
    ]
}

/// Caddy: `php_fastcgi` to EnvKit's php-fpm/php-cgi and the file server behind it. FrankenPHP:
/// `php_server`, PHP inside the binary with its own file server and index.php fallback.
/// `env` = extra FastCGI env (the Dumps gate, `debug::env_vars`).
/// `worker` = FrankenPHP worker mode (`frankenphp_worker`), inside `php_server`.
/// `xdebug` (Caddy only, default-port sites): Xdebug-triggered requests of the browser on this
/// computer go to the twin.
/// `breakpoints` (with `xdebug`): the flags folder (quoted) and the site's flag file
/// (`xdebug_breakpoints`): while the file exists every request goes to the twin.
fn php_handler(cfg: &Config, engine: Engine, port: u16, env: &[(&str, String)], worker: Option<&crate::services::frankenphp_worker::Rendered>, xdebug: Option<u16>, breakpoints: Option<&(String, String)>) -> String {
    let mut env = env_lines(env);
    if engine == Engine::FrankenPhp {
        if let Some(w) = worker {
            env.push_str(&format!("\n\t\t{}", crate::services::frankenphp_worker::block(w)));
        }
        return if env.is_empty() { "php_server".into() } else { format!("php_server {{{env}\n\t}}") };
    }
    let read = read_timeout(cfg);
    // Every php_fastcgi carries the env lines (Electron's `inner`), the Xdebug one too.
    let fastcgi = |matcher: &str, port: u16| format!("php_fastcgi {matcher}127.0.0.1:{port} {{\n\t\tindex index.php\n\t\t{PHP_TRY_FILES}\n\t\tread_timeout {read}{env}\n\t}}");
    match (xdebug, breakpoints) {
        // PhpStorm breakpoints (Electron's caddy.ts): the file matcher checks the flag per
        // request, so a flip needs no reload. First: named matchers of one directive keep their
        // order, the matcherless one goes last.
        (Some(x), Some((dir, file))) => {
            let cookie = format!("\n\t\theader_up Cookie \"{{http.request.header.Cookie}}; XDEBUG_SESSION={}\"", crate::sites::xdebug_breakpoints::IDEKEY);
            let routed = format!("php_fastcgi @envkit_breakpoints 127.0.0.1:{x} {{\n\t\tindex index.php\n\t\t{PHP_TRY_FILES}\n\t\tread_timeout {read}{env}{cookie}\n\t}}");
            let matcher = format!("@envkit_breakpoints {{\n{}\t\tfile {{\n\t\t\troot {dir}\n\t\t\ttry_files {file}\n\t\t}}\n\t}}", crate::services::visitor::caddy_local_lines("\t\t"));
            [matcher, routed, crate::services::xdebug::caddy_matcher(), fastcgi("@xdebug ", x), fastcgi("", port), "file_server".into()].join("\n\t")
        }
        (Some(x), None) => [crate::services::xdebug::caddy_matcher(), fastcgi("@xdebug ", x), fastcgi("", port), "file_server".into()].join("\n\t"),
        (None, _) => format!("{}\n\tfile_server", fastcgi("", port)),
    }
}

/// The `.php` files of a site without a front controller (the `static` and `spa` rewrites): they
/// run, as on nginx and Apache. `file_server` alone sent their source.
fn php_files(cfg: &Config, engine: Engine, port: u16, env: &[(&str, String)]) -> [String; 2] {
    let env = env_lines(env);
    let run = if engine == Engine::FrankenPhp {
        format!("php @envkit_php_file {{{env}\n\t}}")
    } else {
        format!("php_fastcgi @envkit_php_file 127.0.0.1:{port} {{\n\t\tread_timeout {}{env}\n\t}}", read_timeout(cfg))
    };
    ["@envkit_php_file {\n\t\tpath *.php\n\t\tfile\n\t}".into(), run]
}

fn env_lines(env: &[(&str, String)]) -> String {
    env.iter().map(|(k, v)| format!("\n\t\tenv {k} \"{}\"", v.replace('"', "\\\""))).collect()
}

fn read_timeout(cfg: &Config) -> String {
    crate::services::nginx_opts::merge(&cfg.nginx_options)["fastcgi_read_timeout"].as_str().unwrap_or("300s").to_string()
}

/// The paths a share block hands to the site's own Vite dev server.
pub(crate) const VITE_PATHS: &str = "^/(@|__vite_ping|resources/|node_modules/)";

/// Electron's viteDirectives: a shared page's asset URLs point at the public origin (the share's
/// hot file), so Vite's prefixes and its HMR socket go on to the dev server.
fn vite_directives(up: &str, secure: bool) -> Vec<String> {
    let upstream = format!("{}://{up}", if secure { "https" } else { "http" });
    let proxy = |m: &str| {
        let tls = if secure { "\n\t\ttransport http {\n\t\t\ttls_insecure_skip_verify\n\t\t}" } else { "" };
        // Vite answers 403 for a host it doesn't know, and it can't know the share's.
        format!("reverse_proxy {m} {upstream} {{\n\t\theader_up Host {up}{tls}\n\t}}")
    };
    vec![format!("@vite path_regexp {VITE_PATHS}"), proxy("@vite"), "@vite_ws header Upgrade websocket".into(), proxy("@vite_ws")]
}

/// A dev server, a Node production server or a reverse-proxy site. Angular/Vite/Nuxt dev
/// servers reject the .test Host, so they get their own.
fn reverse_proxy(port: u16, rewrite_host: bool) -> String {
    let target = format!("127.0.0.1:{port}");
    if rewrite_host {
        format!("reverse_proxy {target} {{\n\t\theader_up Host {target}\n\t}}")
    } else {
        format!("reverse_proxy {target}")
    }
}

/// Browser auto-refresh: the page's EventSource reaches EnvKit's loopback SSE server
/// same-origin; `flush_interval -1` streams the events.
fn live_reload_handle() -> String {
    format!(
        "handle_path {}* {{\n\t\treverse_proxy 127.0.0.1:{} {{\n\t\t\tflush_interval -1\n\t\t}}\n\t}}",
        crate::sites::live_reload::PATH_PREFIX,
        crate::sites::live_reload::port()
    )
}

/// `root` and the handler lines of an awake site (Electron's siteBody).
/// `vite` (share blocks only): the Vite dev server the share's hot file points the page at.
/// `php_error.log` and `php_error.log.1` anywhere under the site (project_error_log).
const PHP_ERROR_LOG_MATCHER: &str = r"@envkit_php_error_log path_regexp (?i)(^|/)php_error\.log(\.1)?$";

#[allow(clippy::too_many_arguments)]
fn site_body(cfg: &Config, engine: Engine, site: &Site, env: &[(&str, String)], xdebug: Option<u16>, vite: Option<&(String, bool)>, breakpoints: Option<&(String, String)>, share: bool, no_worker: bool) -> (PathBuf, Vec<String>) {
    use crate::sites::prod_serve::Kind;
    let framework = site.framework();
    let node = site.upstream_port().is_some() && framework != "proxy";
    let rewrite_host = matches!(framework.as_str(), "angular" | "vite" | "nuxtjs");
    if framework == "hyde" && crate::sites::prod_serve::mode(site, cfg.default_serve_mode.as_deref()) == "prod" {
        // HydePHP's built site (render.rs hyde_static_locations): `/about` is about.html, a
        // missing page is its own 404.html.
        let Kind::Static(dir) = crate::sites::prod_serve::kind(site) else { unreachable!("a Hyde build is static") };
        let mut lines = crate::services::dot_paths::caddy_directives(false);
        lines.extend(crate::services::php_source::caddy(&crate::services::php_source::without_php()));
        lines.extend(["header Cache-Control no-cache".to_string(), "try_files {path} {path}.html {path}/index.html /404.html".into(), "@envkit_missing path /404.html".into(), "file_server @envkit_missing {\n        status 404\n    }".into(), "file_server".into()]);
        return (dir.unwrap_or_else(|| site.root.join(crate::sites::hyde::OUTPUT_DIR)), lines);
    }
    // A built static site needs no server of its own: it is served from its build folder with the
    // dev server off too (as on nginx and Apache), never from the project folder.
    if crate::sites::prod_serve::mode(site, cfg.default_serve_mode.as_deref()) == "prod" && (node || matches!(crate::sites::prod_serve::kind(site), Kind::Static(_))) {
        return match crate::sites::prod_serve::kind(site) {
            Kind::Server => {
                let port = crate::sites::prod_serve::server_port(site).or(site.proxy_port).unwrap_or(3000);
                (site.served_dir(), vec![reverse_proxy(port, rewrite_host)])
            }
            Kind::Static(dir) => {
                let mut lines = crate::services::dot_paths::caddy_directives(false);
                lines.extend(crate::services::php_source::caddy(&crate::services::php_source::without_php()));
                lines.extend(["try_files {path} /index.html".to_string(), "file_server".to_string()]);
                (dir.unwrap_or_else(|| site.served_dir()), lines)
            }
        };
    }
    if let Some(port) = site.upstream_port() {
        return (site.served_dir(), vec![reverse_proxy(port, node && rewrite_host)]);
    }
    let mut lines = vec![];
    if !share && crate::sites::live_reload::wanted(site) {
        lines.push(live_reload_handle());
    }
    if let Some(port) = crate::sites::reverb::port(site) {
        lines.extend(crate::sites::reverb::caddy_directives(port));
    }
    if let Some((up, secure)) = vite {
        lines.extend(vite_directives(up, *secure));
    }
    if let Some(port) = crate::sites::octane::port(site) {
        lines.extend(crate::sites::octane::caddy_directives(port, &crate::services::php_source::with_php(Some(site))));
        return (site.served_dir(), lines);
    }
    let template = site.rewrite.as_deref().unwrap_or(if framework == "wordpress" { "wordpress" } else { "laravel" });
    lines.extend(crate::services::dot_paths::caddy_directives(vite.is_some()));
    // The per-project PHP error log (and its rotated copy) is never served, whatever the template.
    lines.push(PHP_ERROR_LOG_MATCHER.into());
    lines.push("respond @envkit_php_error_log 404".into());
    lines.extend(crate::services::php_source::caddy(&crate::services::php_source::with_php(Some(site))));
    if share && engine == Engine::FrankenPhp {
        lines.extend(crate::services::php_source::frankenphp_odd_names());
    }
    match template {
        "static" | "spa" => {
            if template == "spa" {
                lines.push("try_files {path} /index.html".into());
            }
            lines.extend(php_files(cfg, engine, crate::services::render::php_port_for(cfg, site), env));
            lines.push("file_server".into());
        }
        t => {
            let worker = if engine == Engine::FrankenPhp && !no_worker { crate::services::frankenphp_worker::renderable(site) } else { None };
            if t == "phpbb" {
                // phpBB's private folders refused (its nginx sample), its routes through app.php.
                lines.push(r"@envkit_phpbb_private path_regexp (?i)^/(config\.php|common\.php|cache|files|images/avatars/upload|includes|phpbb|store|vendor)(/|$)".into());
                lines.push("respond @envkit_phpbb_private 403".into());
                // A path that already names a script (`/app.php/help/faq`) is left to php_fastcgi's own
                // split; rewriting it would give `/app.php/app.php/help/faq` (wrong PATH_INFO).
                lines.push(r"@envkit_phpbb_route not path_regexp \.php(/|$)".into());
                lines.push("try_files @envkit_phpbb_route {path} {path}/index.php /app.php{path}?{query}".into());
            }
            if t == "thinkphp" {
                // With a worker neither a folder nor a missing index.php may stop the `s=`
                // rewrite; `match *` hands the rewritten request to the worker.
                if worker.is_some() {
                    lines.extend(["@envkit_thinkphp not file {path}".to_string(), "rewrite @envkit_thinkphp /index.php?s={path}&{query}".to_string()]);
                } else {
                    lines.push("try_files {path} {path}/ /index.php?s={path}&{query}".into());
                }
            }
            // (`match *` gives a worker every request, folders included.)
            if !worker.as_ref().is_some_and(|w| w.match_all) {
                lines.push(html_folder_redirect());
                if engine == Engine::FrankenPhp {
                    lines.extend(html_folder_index());
                }
            }
            lines.push(php_handler(cfg, engine, crate::services::render::php_port_for(cfg, site), env, worker.as_ref(), xdebug, breakpoints));
        }
    }
    (site.served_dir(), lines)
}

/// Proxy routes before the catch-all: Caddy sorts directives itself, so each route is a
/// `handle` on its own matcher (longest path first) and the site's body the last bare `handle`.
fn proxy_route_handles(site: &Site, body: Vec<String>) -> Vec<String> {
    let routes = crate::settings::proxy_routes::for_render(&site.proxy_routes);
    if routes.is_empty() {
        return body;
    }
    let mut out = vec![];
    for (i, r) in routes.iter().enumerate() {
        let m = format!("@envkit_route_{i}");
        let strip = if r.strip_prefix { format!("\t\turi strip_prefix {}\n", r.path) } else { String::new() };
        out.push(format!("{m} path {p} {p}/*", p = r.path));
        out.push(format!("handle {m} {{\n{strip}\t\treverse_proxy 127.0.0.1:{} {{\n\t\t\tflush_interval -1\n\t\t}}\n\t}}", r.port));
    }
    let rest: Vec<String> = body.iter().filter(|d| !d.is_empty()).map(|d| format!("\t\t{}", d.replace('\n', "\n\t"))).collect();
    out.push(format!("handle {{\n{}\n\t}}", rest.join("\n")));
    out
}

fn indent(lines: &[String]) -> String {
    lines.iter().filter(|l| !l.is_empty()).map(|l| format!("\t{l}")).collect::<Vec<_>>().join("\n")
}

/// A snippet with the body, an https block (tls + import) and an http block. With Force HTTPS
/// the http block only answers with a 301 to the same URL on HTTPS.
#[allow(clippy::too_many_arguments)]
fn vhost(cfg: &Config, engine: Engine, omit: &Omit, name: &str, hosts: &[String], crt: &Path, key: &str, directives: &[String], force_https: bool) -> String {
    let (http, https) = engine.ports(cfg);
    if addresses(hosts, http, https).1.is_empty() {
        return format!("# {name}: no valid hostname — skipped");
    }
    // An address a custom vhost takes is left out, one scheme at a time: a custom https address
    // leaves the generated http one (and its force-HTTPS redirect) in place.
    let keep = |scheme: &str, port: u16| -> Vec<String> { hosts.iter().filter(|h| !omit.takes(&format!("{scheme}://{}:{port}", h.to_lowercase()))).cloned().collect() };
    let ha = addresses(&keep("http", http), http, https).0;
    let sa = addresses(&keep("https", https), http, https).1;
    if ha.is_empty() && sa.is_empty() {
        return format!("# {name}: every address is served by a custom vhost");
    }
    let name = omit.snippet(name);
    let http_body = if force_https && http != https {
        format!("redir https://{{host}}{}{{uri}} permanent", if https == 443 { String::new() } else { format!(":{https}") })
    } else {
        format!("import {name}")
    };
    let tls = format!("tls {} {key}", path_literal(crt));
    let mut out = vec![format!("({name}) {{\n{}\n}}", indent(directives))];
    if !sa.is_empty() {
        out.push(format!("{sa} {{\n{}\n}}", indent(&[tls, format!("import {name}")])));
    }
    if !ha.is_empty() {
        out.push(format!("{ha} {{\n{}\n}}", indent(&[http_body])));
    }
    out.join("\n\n")
}

fn sleep_directives(dir: &Path) -> Vec<String> {
    let serve = |page: &str| format!("\t\trewrite * /{page}\n\t\tfile_server {{\n\t\t\tstatus 503\n\t\t}}");
    vec![
        format!("root * {}", path_literal(dir)),
        format!("header Retry-After {}", crate::services::sleep_page::SLEEP_RETRY_AFTER),
        "header Cache-Control \"no-store\"".into(),
        "header X-Robots-Tag \"noindex\"".into(),
        format!("@envkit_local remote_ip {LOOPBACK_RANGES}"),
        format!("handle @envkit_local {{\n{}\n\t}}", serve("local.html")),
        format!("handle {{\n{}\n\t}}", serve("lan.html")),
    ]
}

/// An awake site's directives (Electron's siteBlock body). `share` = the share block's public
/// origin env (APP_URL / ENVKIT_SHARE_URL) and Vite pass-through.
fn served_directives(cfg: &Config, engine: Engine, data: &DataDir, site: &Site, share: bool) -> Vec<String> {
    // Never on a share block (and so no breakpoint routing either).
    let xdebug = if engine == Engine::Caddy && !share { crate::services::xdebug::route_port(cfg, data, crate::services::render::php_port_for(cfg, site)) } else { None };
    // The per-project error log: Caddy only (FrankenPHP is left out, as in Electron).
    let mut env: Vec<(&str, String)> = if engine == Engine::Caddy { crate::sites::project_error_log::env_for(cfg, site).into_iter().collect() } else { vec![] };
    env.extend(crate::sites::debug::env_vars(data, site, cfg, share));
    let vite = if share {
        // A share block's APP_URL is the public origin (share-rewrite.ts); Caddy has no body
        // filter without a plugin, so this is all it gets.
        env.extend(crate::sharing::share_render::app_url_env(site, "https://{host}"));
        env.extend(crate::sharing::share_render::debug_off_env(site));
        crate::sharing::share_vite::for_share_block(site)
    } else {
        None
    };
    let breakpoints = (xdebug.is_some() && crate::sites::xdebug_breakpoints::setting_on(cfg) && !site.custom_config)
        .then(|| (path_literal(&crate::sites::xdebug_breakpoints::flags_dir(data)), crate::sites::xdebug_breakpoints::flag_rel_path(&site.name)));
    // One booted app answers every request of a worker, so it can't have debug off for a visitor.
    let no_worker = share && engine == Engine::FrankenPhp && crate::services::frankenphp_worker::share_without_worker(site, crate::services::frankenphp_worker::installed_version(data).as_deref());
    let (root, lines) = site_body(cfg, engine, site, &env, xdebug, vite.as_ref(), breakpoints.as_ref(), share, no_worker);
    let mut d = vec![access_log(data, &site.name), body_limit(cfg), format!("root * {}", path_literal(&root))];
    if !share && crate::sites::live_reload::wanted(site) {
        // Keeps the event stream out of `encode` (it would buffer it).
        d.push(format!("@envkit_encode not path {}*", crate::sites::live_reload::PATH_PREFIX));
        d.push("encode @envkit_encode gzip".into());
    } else {
        d.push("encode gzip".into());
    }
    d.extend(proxy_route_handles(site, lines));
    d
}

/// Electron's shareAuthDirective: basic auth for a password-protected share (bcrypt, the only
/// hash Caddy takes). Caddy orders directives itself, so it gates every handler. None for a
/// stored login without its bcrypt hash: its hosts are closed ([`closed_share_directives`]).
fn share_auth_directive(site: &Site) -> Option<String> {
    let auth = site.share_auth.as_ref();
    let user = auth.and_then(crate::sharing::share_auth::render_parts).map(|(u, _)| u)?;
    let bcrypt = auth.and_then(crate::sharing::share_auth::caddy_hash)?;
    Some(format!("basic_auth {{\n\t\t{user} {bcrypt}\n\t}}"))
}

/// Developer tools and EnvKit's own addresses are a 404 on a share. `handle` runs after basic_auth
/// and before everything that serves; the first handle of a block wins, so these go in front.
/// The headers a visitor has no say in (share_render::FORGED) are removed before that.
///
/// The path is checked as it is and as it was sent: a `rewrite` or `try_files` of the site runs
/// before a `handle`, and Laravel routes the address as sent.
fn share_guard(site: &Site) -> Vec<String> {
    let tools = crate::sharing::share_tools::blocked_regex(site);
    let mut out = crate::sharing::share_render::caddy_request_headers();
    out.extend([
        format!("@envkit_tools path_regexp (?i){tools}"),
        "handle @envkit_tools {\n\t\trespond 404\n\t}".into(),
        format!("@envkit_tools_sent vars_regexp {{http.request.orig_uri.path}} (?i){tools}"),
        "handle @envkit_tools_sent {\n\t\trespond 404\n\t}".into(),
        format!("@envkit_dot_dot vars_regexp {{http.request.orig_uri}} (?i){}", crate::sharing::share_tools::DOT_DOT),
        "handle @envkit_dot_dot {\n\t\trespond 404\n\t}".into(),
    ]);
    out
}

/// caddySleepShareDirectives: an asleep site's share hosts get a plain 503, never the
/// loopback-gated wake page (a tunnel reaches Caddy from 127.0.0.1). A 404 for a share whose
/// login is damaged.
fn closed_share_directives(status: u16) -> Vec<String> {
    vec![
        "header Cache-Control \"no-store\"".into(),
        cdn_header(),
        format!("header X-Robots-Tag \"{}\"", crate::sharing::share_render::SHARE_ROBOTS),
        "header Content-Type \"text/html; charset=utf-8\"".into(),
        share_fallback_respond(status),
    ]
}

fn cdn_header() -> String {
    let (name, value) = crate::sharing::share_render::CDN_CACHE;
    format!("header {name} \"{value}\"")
}

/// shareFallbackCaddyRespond.
fn share_fallback_respond(status: u16) -> String {
    format!("respond \"{}\" {status}", crate::services::render::SHARE_FALLBACK_HTML)
}

/// The body of the default block's own 404: Caddy sends none by itself, and the browser then shows
/// its own "can't be reached" page or a blank one, where nginx and Apache say 404.
const NOT_FOUND: &str = "respond \"404 Not Found\" 404";

/// The same for a site's errors (a missing file, an app that doesn't answer): the status in words,
/// with the error's own code. An answer the app itself gives (its own 404 page) is not an error here.
/// Outside `handle` blocks: Caddy takes it only at the top of a site.
const ERROR_BODY: &str = "handle_errors {\n\t\trespond \"{err.status_code} {err.status_text}\"\n\t}";

/// `d` with [`ERROR_BODY`], for a site's local block (a share host's errors stay bare).
fn with_error_body(mut d: Vec<String>) -> Vec<String> {
    d.push(ERROR_BODY.into());
    d
}

/// One site's block(s) (Electron's siteBlocks). A shared site gets the local block, open, and
/// a block per share-split group on the site's own cert (suffix `_share`, `_share2`). The Host
/// is passed through, never rewritten to .test (#54).
fn site_blocks(cfg: &Config, engine: Engine, data: &DataDir, site: &Site, taken: &mut Vec<String>, omit: &Omit) -> Vec<String> {
    let host = site.hostname(&cfg.tld);
    // A local primary's real-domain aliases on Let's Encrypt get a block of their own.
    let split = crate::os::ca::le_split(data, site, &cfg.tld);
    let mut names = vec![host.clone()];
    for a in &site.aliases {
        // An alias a block above already answers is left out: Caddy refuses an address twice.
        if !names.contains(a) && !taken.iter().any(|t| t.eq_ignore_ascii_case(a)) && !split.as_ref().is_some_and(|s| s.has(a)) {
            names.push(a.clone());
        }
    }
    let (crt, key) = crate::os::ca::serve_cert_paths(data, site, &host);
    let key = path_literal(&key);
    let force = site.forces_https(cfg.system.force_https);
    taken.extend(names.iter().cloned());
    let le_names: Vec<String> = split.as_ref().map(|s| s.names.iter().filter(|h| valid_host(h) && !taken.iter().any(|t| t.eq_ignore_ascii_case(h))).cloned().collect()).unwrap_or_default();
    taken.extend(le_names.iter().cloned());
    let le_block = |d: Vec<String>| split.as_ref().filter(|_| !le_names.is_empty()).map(|s| vhost(cfg, engine, omit, &snippet("site", &format!("{}_le", site.name)), &le_names, &s.crt, &path_literal(&s.key), &d, force));
    let name = snippet("site", &site.name);
    let (share_crt, share_key) = crate::os::ca::site_cert_paths(data, &site.name);
    let share_key = path_literal(&share_key);
    let public: Vec<String> = crate::sharing::share_render::public_share_hosts(site).into_iter().filter(|h| valid_host(h) && !taken.iter().any(|t| t.eq_ignore_ascii_case(h))).collect();
    // Asleep, or a project that waits for Prepare: only that page.
    if let Some(dir) = crate::services::not_ready_page::held_dir(data, site) {
        let mut d = vec![access_log(data, &site.name)];
        d.extend(sleep_directives(&dir));
        let mut out = vec![vhost(cfg, engine, omit, &name, &names, &crt, &key, &d, force)];
        out.extend(le_block(d.clone()));
        if !public.is_empty() {
            let mut d = vec![access_log(data, &site.name)];
            d.push(format!("header Retry-After {}", crate::services::sleep_page::SLEEP_RETRY_AFTER));
            d.extend(closed_share_directives(503));
            out.push(vhost(cfg, engine, omit, &snippet("site", &format!("{}_share", site.name)), &public, &share_crt, &share_key, &d, false));
        }
        return out;
    }
    let mut out = vec![vhost(cfg, engine, omit, &name, &names, &crt, &key, &with_error_body(served_directives(cfg, engine, data, site, false)), force)];
    out.extend(le_block(with_error_body(served_directives(cfg, engine, data, site, false))));
    let closed = crate::sharing::share_render::closed_share_hosts(site, share_auth_directive(site).is_none());
    let closed: Vec<String> = closed.into_iter().filter(|h| public.contains(h)).collect();
    if !closed.is_empty() {
        let mut d = vec![access_log(data, &site.name)];
        d.extend(closed_share_directives(404));
        out.push(vhost(cfg, engine, omit, &snippet("site", &format!("{}_closed", site.name)), &closed, &share_crt, &share_key, &d, false));
    }
    for (i, block) in crate::sharing::share_render::share_blocks(site, &cfg.tld).into_iter().enumerate() {
        let hosts: Vec<String> = block.names.into_iter().filter(|h| valid_host(h) && !taken.iter().any(|t| t.eq_ignore_ascii_case(h))).collect();
        if hosts.is_empty() {
            continue;
        }
        let mut d = vec![];
        if block.protected {
            let Some(auth) = share_auth_directive(site) else { continue };
            d.push(auth);
        }
        // Every answer for a share host says noindex.
        d.push(format!("header X-Robots-Tag \"{}\"", crate::sharing::share_render::SHARE_ROBOTS));
        d.push(cdn_header());
        // A redirect to the .test address goes to the public one.
        d.extend(crate::sharing::share_render::caddy_location(&block.local_hosts));
        d.extend(share_guard(site));
        d.extend(served_directives(cfg, engine, data, site, true));
        let suffix = if i == 0 { "_share".to_string() } else { format!("_share{}", i + 1) };
        out.push(vhost(cfg, engine, omit, &snippet("site", &format!("{}{suffix}", site.name)), &hosts, &share_crt, &share_key, &d, false));
    }
    out
}

/// Electron's defaultBlock: 127.0.0.1, localhost and [::1]. Never public: a request through a
/// Cloudflare tunnel gets a 404. Serves Settings → Default site (#211), else a 404 (this build
/// has no dashboard; as on nginx and Apache). Its cert carries `localhost` (the SNI Caddy
/// assumes for a tunnel and for an address) and the loopback IPs.
fn default_block(cfg: &Config, engine: Engine, data: &DataDir, omit: &Omit) -> String {
    let block = default_block_body(cfg, engine, data, omit);
    // The localhost certificate must stay loaded whatever a custom vhost takes: default_sni picks
    // it for a client without SNI (a share tunnel's connection). With every https loopback address
    // taken, a block on a name nobody resolves loads it.
    let (_, https) = engine.ports(cfg);
    if ["127.0.0.1", "localhost", "[::1]"].iter().all(|h| omit.takes(&format!("https://{h}:{https}"))) {
        let (crt, key) = crate::os::ca::site_cert_paths(data, crate::services::apache::DEFAULT_CERT);
        return format!("{block}\n\nhttps://{DEFAULT_SNI_HOST}:{https} {{\n\ttls {} {}\n\trespond 404\n}}", path_literal(&crt), path_literal(&key));
    }
    block
}

/// A name for the block that only loads the localhost certificate (see [`default_block`]).
const DEFAULT_SNI_HOST: &str = "envkit-default-sni.invalid";

fn default_block_body(cfg: &Config, engine: Engine, data: &DataDir, omit: &Omit) -> String {
    let (crt, key) = crate::os::ca::site_cert_paths(data, crate::services::apache::DEFAULT_CERT);
    let hosts: Vec<String> = ["127.0.0.1", "localhost", "[::1]"].iter().map(|h| h.to_string()).collect();
    let tunnel = "@envkit_tunnel header Cf-Ray *".to_string();
    let Some(site) = crate::services::render::default_site(cfg) else {
        let d = vec![access_log(data, "default"), tunnel, "respond @envkit_tunnel 404".into(), NOT_FOUND.into()];
        return vhost(cfg, engine, omit, &snippet("default", "site"), &hosts, &crt, &path_literal(&key), &d, false);
    };
    // The site's own directives inside a `handle`, behind the tunnel's: Caddy sorts `respond`
    // after the site's handle blocks, while sibling handles are tried in order.
    let served = served_directives(cfg, engine, data, site, false);
    let (log, rest) = served.split_first().map(|(l, r)| (l.clone(), r.to_vec())).unwrap_or_default();
    let inner: Vec<String> = rest.iter().filter(|d| !d.is_empty()).map(|d| format!("\t\t{}", d.replace('\n', "\n\t"))).collect();
    let d = with_error_body(vec![log, tunnel, "handle @envkit_tunnel {\n\t\trespond 404\n\t}".into(), format!("handle {{\n{}\n\t}}", inner.join("\n"))]);
    vhost(cfg, engine, omit, &snippet("default", "site"), &hosts, &crt, &path_literal(&key), &d, site.forces_https(cfg.system.force_https))
}

/// An admin tool's directives (phpMyAdmin, pgAdmin, mongo-express) for the local machine only,
/// whatever `general.lan_access` says: they sign in to the database without a password, so with
/// the server on every interface anyone on the network who sends the tool's Host was the
/// database's root. `directives[0]` is the access log (not allowed inside a `handle`); the rest
/// goes into a `handle` only a loopback client reaches. A tunnel's request arrives from
/// 127.0.0.1, so it is refused by its Cf-Ray header first, as on the default block. Sibling
/// handles are tried in order.
fn local_only(directives: Vec<String>) -> Vec<String> {
    let (log, rest) = directives.split_first().map(|(l, r)| (l.clone(), r.to_vec())).unwrap_or_default();
    let inner: Vec<String> = rest.iter().filter(|d| !d.is_empty()).map(|d| format!("\t\t{}", d.replace('\n', "\n\t"))).collect();
    vec![
        log,
        "@envkit_tunnel header Cf-Ray *".into(),
        format!("@envkit_local remote_ip {LOOPBACK_RANGES}"),
        "handle @envkit_tunnel {\n\t\trespond 404\n\t}".into(),
        format!("handle @envkit_local {{\n{}\n\t}}", inner.join("\n")),
        "handle {\n\t\trespond 403\n\t}".into(),
    ]
}

/// The loopback clients of a `remote_ip` matcher (the sleep page's too).
pub(crate) const LOOPBACK_RANGES: &str = "127.0.0.0/8 ::1 ::ffff:127.0.0.1";

/// Electron's shareFallbackBlock: the fail-closed catch-all for share hosts no site claims.
/// HOSTLESS blocks with a host matcher inside, because the Caddyfile adapter sorts a hostless
/// block after every block with a host (a wildcard address would outrank a shared site's own
/// wildcard alias). Any other name no block claims gets a 404, as on nginx and Apache (Caddy's own
/// answer is an empty 200); no `tls`, so the TLS policy stays default_sni's.
fn share_fallback_block(cfg: &Config, engine: Engine, data: &DataDir, omit: &Omit) -> String {
    let (http, https) = engine.ports(cfg);
    let snippet = omit.snippet(&snippet("share", "fallback"));
    let hosts = crate::sharing::share_render::share_fallback_wildcards().join(" ");
    let body = [
        format!("@envkit_share_host host {hosts}"),
        format!("log {{\n\t\thostnames {hosts}\n\t\t{}\n\t}}", log_output(data, "default")),
        format!(
            "handle @envkit_share_host {{\n\t\theader Cache-Control \"no-store\"\n\t\t{cdn}\n\t\theader X-Robots-Tag \"{robots}\"\n\t\theader Content-Type \"text/html; charset=utf-8\"\n\t\t{}\n\t}}",
            share_fallback_respond(404),
            cdn = cdn_header(),
            robots = crate::sharing::share_render::SHARE_ROBOTS
        ),
        format!("handle {{\n\t\theader Content-Type \"text/html; charset=utf-8\"\n\t\trespond \"{}\" 404\n\t}}", crate::services::render::UNKNOWN_HOST_HTML),
    ];
    // An address a custom vhost already declares verbatim is left out (Caddy refuses an
    // address twice): that catch-all is the user's.
    let taken = custom_address_keys(data, engine);
    let addresses: Vec<String> = [format!("https://:{https}"), format!("http://:{http}")].into_iter().filter(|a| !taken.contains(a)).collect();
    if addresses.is_empty() {
        return "# envkit_share_fallback: both catch-all addresses are declared by a custom vhost".into();
    }
    let mut out = vec![format!("({snippet}) {{\n{}\n}}", indent(&body))];
    for a in addresses {
        out.push(format!("{a} {{\n\timport {snippet}\n}}"));
    }
    out.join("\n\n")
}

/// The whole Caddyfile (Electron's renderCaddyfile, engine "caddy").
pub fn render(cfg: &Config, data: &DataDir) -> String {
    render_for(cfg, data, Engine::Caddy)
}

/// The Caddyfile of `engine` (Electron's renderCaddyfile with its `engine` option).
pub fn render_for(cfg: &Config, data: &DataDir, engine: Engine) -> String {
    let (http, https) = engine.ports(cfg);
    let lan = crate::settings::lan::listen_hosts(cfg.lan_access, !cfg.lan_access && envkit_platform::netif::has_ipv6_loopback());
    // Loopback with LAN access off, else IPv4 only like nginx. Go turns a plain 0.0.0.0 into a
    // dual-stack listener, hence tcp4/.
    let bind = if cfg.lan_access {
        "tcp4/0.0.0.0".to_string()
    } else {
        lan.iter().map(|h| h.trim_end_matches(':').trim_start_matches('[').trim_end_matches(']').to_string()).collect::<Vec<_>>().join(" ")
    };
    let global = [
        format!("admin {}", engine.admin_address()),
        "auto_https off".into(),
        "default_sni localhost".into(),
        "persist_config off".into(),
        format!("storage file_system {{\n\t\troot {}\n\t}}", path_literal(&engine.dir(data).join("data"))),
        format!("http_port {http}"),
        format!("https_port {https}"),
        format!("default_bind {bind}"),
    ];
    let mut blocks = vec![format!(
        "# Generated by envkitd. Rebuilt on every apply; edits are overwritten.\n{{\n{}\n}}",
        global.iter().map(|l| format!("\t{l}")).collect::<Vec<_>>().join("\n")
    )];
    blocks.push(custom_include(data, engine));
    // An address a custom vhost takes (a clash Caddy would refuse, or an overlap) is left out of
    // the generated blocks one address at a time ([`vhost`]): the custom file serves it, the
    // Caddyfile stays valid, and the notes (kept for the window's status) say what went.
    let omit = custom_omit(cfg, data, engine);
    let omit = &omit;
    if let Ok(mut notes) = LAST_NOTES.lock() {
        notes[notes_slot(engine)] = custom_notes(cfg, data, engine);
    }
    blocks.push(default_block(cfg, engine, data, omit));
    // The default block's names, then each tool's and each site's as its block is written.
    let mut taken: Vec<String> = vec!["127.0.0.1".into(), "localhost".into(), "[::1]".into()];
    if let Some(host) = cfg.phpmyadmin.served_host() {
        taken.push(host.to_string());
        let (crt, key) = crate::os::ca::site_cert_paths(data, crate::services::render::PHPMYADMIN_CERT);
        let d = local_only(vec![access_log(data, "phpmyadmin"), body_limit(cfg), format!("root * {}", path_literal(Path::new(&cfg.phpmyadmin.path))), php_handler(cfg, engine, cfg.ports.php_fpm, &[], None, None, None)]);
        blocks.push(vhost(cfg, engine, omit, &snippet("tool", "phpmyadmin"), &[host.to_string()], &crt, &path_literal(&key), &d, false));
    }
    // pgAdmin and mongo-express (Electron's adminUiBlock): an access log and the proxy.
    for (ui, name) in crate::services::admin_ui::served(cfg) {
        taken.push(ui.hostname.clone());
        let (crt, key) = crate::os::ca::site_cert_paths(data, &crate::services::admin_ui::cert_name(name));
        // The Mercure hub is not an admin tool: a site's pages subscribe to it (with a JWT), from
        // wherever the site is opened.
        let d = vec![access_log(data, name), reverse_proxy(ui.port, false)];
        let d = if name == crate::services::admin_ui::MERCURE_PROXY { d } else { local_only(d) };
        blocks.push(vhost(cfg, engine, omit, &snippet("ui", name), std::slice::from_ref(&ui.hostname), &crt, &path_literal(&key), &d, false));
    }
    // A site whose name a tool, the default block or an earlier site already holds loses it
    // (an alias alone is dropped from its block): Caddy refuses an address defined twice, and
    // a refused Caddyfile fails every later apply.
    for site in cfg.sites.iter().filter(|s| !s.disabled && !s.custom_config) {
        if taken.iter().any(|t| t.eq_ignore_ascii_case(&site.hostname(&cfg.tld))) {
            continue;
        }
        blocks.extend(site_blocks(cfg, engine, data, site, &mut taken, omit));
    }
    blocks.push(share_fallback_block(cfg, engine, data, omit));
    blocks.join("\n\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Caddy keeps 100 MB by default, ten times over, for each site.
    #[test]
    fn site_logs_have_a_roll_size() {
        let tmp = tempfile::tempdir().unwrap();
        let log = access_log(&DataDir::new(tmp.path()), "shop");
        assert!(log.contains("roll_size 10MiB") && log.contains("roll_keep 1"), "{log}");
        assert!(log.contains("/logs/sites/shop/access.log") && log.starts_with("log {\n") && log.ends_with("\n\t}"), "{log}");
        // The share hosts' catch-all has a log block of its own.
        for engine in [Engine::Caddy, Engine::FrankenPhp] {
            let all = render_for(&Config::default(), &DataDir::new(tmp.path()), engine);
            assert!(all.contains("hostnames "), "{all}");
            assert_eq!(all.matches("output file ").count(), all.matches("roll_size 10MiB").count(), "{all}");
        }
    }

    #[test]
    fn body_sizes_and_addresses() {
        assert_eq!(max_body_size("1024m").as_deref(), Some("1024MB"));
        assert_eq!(max_body_size("512k").as_deref(), Some("512KB"));
        assert_eq!(max_body_size("2g").as_deref(), Some("2GB"));
        assert_eq!(max_body_size("0"), None);
        assert_eq!(max_body_size("lots"), None);
        let (h, s) = addresses(&["a.test".into(), "bad name".into(), "b.test".into()], 80, 8443);
        assert_eq!(h, "http://a.test, http://b.test");
        assert_eq!(s, "https://a.test:8443, https://b.test:8443");
    }

    /// A site alias (or domain) that a tool, the default block or another site
    /// already answers made Caddy refuse the whole Caddyfile ("ambiguous site definition").
    #[test]
    fn no_address_is_defined_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.phpmyadmin.enabled = true;
        cfg.phpmyadmin.path = tmp.path().join("pma").to_string_lossy().into_owned();
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), aliases: vec!["phpmyadmin.test".into(), "localhost".into(), "www.shop.test".into()], ..Default::default() };
        let blog = Site { name: "blog".into(), root: tmp.path().join("blog"), aliases: vec!["www.shop.test".into(), "www.blog.test".into()], ..Default::default() };
        let local = Site { name: "local".into(), root: tmp.path().join("local"), domain: Some("localhost".into()), ..Default::default() };
        cfg.sites = vec![shop, blog, local];
        let out = render(&cfg, &data);
        for host in ["phpmyadmin.test", "localhost", "www.shop.test", "shop.test", "blog.test", "www.blog.test"] {
            assert_eq!(out.matches(&format!("https://{host}:8443")).count(), 1, "{host}
{out}");
        }
        assert!(out.contains("https://shop.test:8443, https://www.shop.test:8443 {"), "{out}");
        assert!(out.contains("https://blog.test:8443, https://www.blog.test:8443 {"), "{out}");
        assert!(!out.contains("envkit_site_local"), "a site whose only name is the default block's has no block: {out}");
    }

    #[test]
    fn phpbb_routes_leave_script_paths_alone_and_refuse_private_paths_in_any_case() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.sites = vec![Site { name: "board".into(), root: PathBuf::from("/srv/board"), rewrite: Some("phpbb".into()), ..Default::default() }];
        let out = render(&cfg, &data);
        assert!(out.contains(r"@envkit_phpbb_private path_regexp (?i)^/(config\.php|"), "{out}");
        // /app.php/help/faq already names the script: only paths without a .php segment are rewritten.
        assert!(out.contains(r"@envkit_phpbb_route not path_regexp \.php(/|$)"), "{out}");
        assert!(out.contains("try_files @envkit_phpbb_route {path} {path}/index.php /app.php{path}?{query}"), "{out}");
    }

    #[test]
    fn project_error_log_and_breakpoint_routing() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.sites = vec![Site { name: "shop".into(), root: PathBuf::from("/srv/shop"), ..Default::default() }];
        let out = render(&cfg, &data);
        assert!(!out.contains("ENVKIT_PROJECT_ERROR_LOG"));
        // The PHP error log is never served, with or without the setting.
        assert!(out.contains("@envkit_php_error_log path_regexp (?i)(^|/)php_error\\.log(\\.1)?$\n\trespond @envkit_php_error_log 404"), "{out}");
        // A static or SPA template site's folder can hold the log too.
        let mut stat = cfg.clone();
        stat.sites[0].rewrite = Some("static".into());
        let s = render(&stat, &data);
        assert!(s.contains("respond @envkit_php_error_log 404\n") && s.contains("\n\tfile_server"), "{s}");
        cfg.general.insert("php_project_error_log".into(), serde_json::Value::Bool(true));
        let out = render(&cfg, &data);
        assert!(out.contains("env ENVKIT_PROJECT_ERROR_LOG \"/srv/shop/php_error.log\""), "{out}");

        let env = [("ENVKIT_SITE", "shop".to_string())];
        let bp = ("\"/d/generated/xdebug-breakpoints\"".to_string(), "/shop.flag".to_string());
        let h = php_handler(&cfg, Engine::Caddy, 9001, &env, None, Some(9100), Some(&bp));
        let local = crate::services::visitor::caddy_local_lines("\t\t");
        assert!(h.starts_with(&format!("@envkit_breakpoints {{\n{local}\t\tfile {{\n\t\t\troot \"/d/generated/xdebug-breakpoints\"\n\t\t\ttry_files /shop.flag\n\t\t}}\n\t}}")), "{h}");
        assert!(h.contains("php_fastcgi @envkit_breakpoints 127.0.0.1:9100 {") && h.contains("header_up Cookie \"{http.request.header.Cookie}; XDEBUG_SESSION=PHPSTORM\""), "{h}");
        // Named matchers first, the plain one last; every php_fastcgi carries the env.
        let (b, x, p) = (h.find("@envkit_breakpoints 127.0.0.1").unwrap(), h.find("php_fastcgi @xdebug").unwrap(), h.find("php_fastcgi 127.0.0.1:9001").unwrap());
        assert!(b < x && x < p, "{h}");
        assert_eq!(h.matches("env ENVKIT_SITE \"shop\"").count(), 3, "{h}");
        assert_eq!(h.matches('{').count(), h.matches('}').count(), "{h}");
        let plain = php_handler(&cfg, Engine::Caddy, 9001, &env, None, Some(9100), None);
        assert!(!plain.contains("envkit_breakpoints"), "{plain}");
    }

    #[test]
    fn share_and_lan_visitors_never_reach_the_twin() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        // A default PHP that carries Xdebug, so the twin's routing is rendered.
        let php = crate::test_engine::install_php(&data, "8.4.15");
        crate::test_engine::program_file(&php.join(if cfg!(windows) { "ext/php_xdebug.dll" } else { "ext/xdebug.so" }));
        crate::services::installer::set_active(&data, "php", "8.4.15").unwrap();
        let mut cfg = Config::default();
        cfg.general.insert("xdebug".into(), true.into());
        cfg.general.insert("xdebug_breakpoints".into(), true.into());
        cfg.sites = vec![Site { name: "shop".into(), root: tmp.path().join("shop"), share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()), ..Default::default() }];
        let out = render(&cfg, &data);
        // Linux runs the distribution's PHP, which has no twin: nobody is ever sent to one.
        if cfg!(target_os = "linux") {
            assert!(!out.contains("9100"), "{out}");
            return;
        }
        let snip = |n: &str| {
            let start = out.find(&format!("({n}) {{\n")).unwrap_or_else(|| panic!("{n} in {out}"));
            &out[start..start + out[start..].find("\n}\n").unwrap()]
        };
        let local = snip("envkit_site_shop");
        assert_eq!(local.matches("127.0.0.1:9100").count(), 2, "the fixture has a twin, by trigger and by breakpoint: {local}");
        assert_eq!(local.matches(&crate::services::visitor::caddy_local_lines("\t\t")).count(), 2, "both only for the browser on this computer: {local}");
        let share = snip("envkit_site_shop_share");
        assert!(!share.contains("9100") && !share.contains("@xdebug") && !share.contains("@envkit_breakpoints"), "{share}");
        assert!(share.contains(&format!("php_fastcgi 127.0.0.1:{}", cfg.ports.php_fpm)), "{share}");
        caddy_accepts(&out, tmp.path());
    }

    /// 1.0.14: `/` was a 404 on Caddy for a site with only an index.html (a static site, a Vite
    /// project whose dev server is off), which nginx and FrankenPHP serve.
    #[test]
    fn a_folder_with_only_an_index_html_is_served() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        let page = Site { name: "page".into(), root: tmp.path().join("page"), ..Default::default() };
        let vite = Site { name: "vite".into(), root: tmp.path().join("vite"), framework: Some("vite".into()), ..Default::default() };
        cfg.sites = vec![page, vite];
        let nginx = crate::services::render::nginx_main(&cfg, &data).unwrap();
        assert_eq!(nginx.matches("index index.php index.html index.htm;").count(), 2, "what nginx serves: {nginx}");
        let out = render(&cfg, &data);
        for site in ["page", "vite"] {
            let start = out.find(&format!("(envkit_site_{site}) {{\n")).unwrap();
            let s = &out[start..start + out[start..].find("\n}\n").unwrap()];
            assert!(s.contains("\t\ttry_files {path} {path}/index.php {path}/index.html {path}/index.htm index.php =404\n"), "{s}");
            assert!(s.contains("\troute @envkit_html_folder {\n\t\tredir {http.request.orig_uri.path}/{http.request.orig_uri.prefixed_query} 308\n\t}"), "{s}");
        }
        let franken = render_for(&cfg, &data, Engine::FrankenPhp);
        assert_eq!(franken.matches("rewrite @envkit_html_index").count(), 2, "{franken}");
        assert_eq!(franken.matches("route @envkit_html_folder").count(), 2, "{franken}");
        // A worker on the site's own index.php leaves the folders to php_server; one with
        // `match *` gets every request itself.
        for (script, folders) in [("index.php", 2), ("worker.php", 1)] {
            let root = tmp.path().join("page");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(script), "").unwrap();
            cfg.sites[0].frankenphp_worker = Some(serde_json::json!({ "enabled": true, "file": script }));
            let out = render_for(&cfg, &data, Engine::FrankenPhp);
            assert!(out.contains("worker {"), "{script}: {out}");
            assert_eq!(out.matches("rewrite @envkit_html_index").count(), folders, "{script}: {out}");
        }
    }

    /// The same folders on the real servers: a visitor and the owner get the same page on all four.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_shows_its_own_page_on_every_web_server() {
        use crate::test_live as live;
        let _one = live::ONE_AT_A_TIME.lock().await;
        let mut failed = vec![];
        for server in live::WEB_SERVERS {
            let Some([program, php]) = crate::test_tools::servers([server, "php"]) else {
                continue;
            };
            let tmp = tempfile::tempdir().unwrap();
            let e = crate::test_engine::engine(tmp.path());
            live::install(&e, server, "8.4.28", &program);
            live::install(&e, "php", "8.4.28", &php);
            let (shop, page) = (tmp.path().join("projects/shop"), tmp.path().join("projects/page"));
            for dir in ["docs", "short", "both", "code", "my docs"] {
                std::fs::create_dir_all(shop.join(dir)).unwrap();
            }
            std::fs::create_dir_all(&page).unwrap();
            let put = |file: std::path::PathBuf, text: &str| std::fs::write(file, text).unwrap();
            put(shop.join("index.php"), "<?php echo 'START ' . $_SERVER['REQUEST_URI'];");
            put(shop.join("docs/index.html"), "DOCS");
            put(shop.join("short/index.htm"), "SHORT");
            put(shop.join("my docs/index.html"), "MY DOCS");
            put(shop.join("both/index.html"), "HTML");
            put(shop.join("both/index.php"), "<?php echo 'BOTH';");
            put(shop.join("code/index.php"), "<?php echo 'CODE';");
            put(page.join("index.html"), "PAGE");
            let http = live::use_server(&e, server, |c| {
                c.sites.push(Site { name: "shop".into(), root: shop, share_subdomain: Some("shop-demo".into()), ..Default::default() });
                c.sites.push(Site { name: "page".into(), root: page, ..Default::default() });
            });
            live::start(&e, &live::units(server)).await;
            for host in ["shop.test", "shop-demo.envkit.net"] {
                for (target, want) in [
                    ("/", "START /"),
                    ("/docs/", "DOCS"),
                    ("/docs/?a=1", "DOCS"),
                    ("/docs/index.html", "DOCS"),
                    ("/short/", "SHORT"),
                    ("/my%20docs/", "MY DOCS"),
                    ("/both/", "BOTH"),
                    ("/code/", "CODE"),
                    ("/products/1?a=b", "START /products/1?a=b"),
                ] {
                    let got = live::get(http, host, target);
                    if live::body(&got).trim() != want {
                        failed.push(format!("{server} {host}{target}: {got}"));
                    }
                }
                let got = live::get(http, host, "/docs?a=1");
                let to = got.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("location:").map(|l| l.trim().to_string()));
                if !got.contains(" 30") || !to.is_some_and(|t| t.ends_with("/docs/?a=1")) {
                    failed.push(format!("{server} {host}/docs: {got}"));
                }
            }
            let got = live::get(http, "page.test", "/");
            if live::body(&got).trim() != "PAGE" {
                failed.push(format!("{server} page.test/: {got}"));
            }
            live::stop(&e, &live::units(server)).await;
        }
        assert!(failed.is_empty(), "{}", failed.join("\n---\n"));
    }

    #[test]
    fn a_php_site_and_a_proxy_site() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), ..Default::default() };
        let api = Site { name: "api".into(), root: tmp.path().join("api"), proxy_port: Some(5173), framework: Some("proxy".into()), ..Default::default() };
        cfg.sites = vec![shop, api];
        let out = render(&cfg, &data);
        assert!(out.contains("\tauto_https off\n") && out.contains("\thttp_port 8080\n") && out.contains("\thttps_port 8443\n"), "{out}");
        assert!(out.contains("https://shop.test:8443 {\n\ttls "), "{out}");
        assert!(out.contains("http://shop.test:8080 {\n\timport envkit_site_shop\n}"), "{out}");
        assert!(out.contains("\tphp_fastcgi 127.0.0.1:9000 {\n\t\tindex index.php\n\t\ttry_files {path} {path}/index.php {path}/index.html {path}/index.htm index.php =404\n\t\tread_timeout 300s\n\t}\n\tfile_server"), "{out}");
        assert!(out.contains("\treverse_proxy 127.0.0.1:5173\n"), "{out}");
        assert!(out.contains("max_size 1024MB"), "{out}");
    }

    #[test]
    fn localhost_serves_the_default_site() {
        // #211: the default block (127.0.0.1, localhost, [::1]) serves Settings → Default site,
        // a tunnel's request (Cf-Ray) still gets the 404 first.
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.sites = vec![Site { name: "shop".into(), root: tmp.path().join("shop"), ..Default::default() }];
        let snip = |out: &str| {
            let start = out.find("(envkit_default_site) {\n").unwrap_or_else(|| panic!("{out}"));
            out[start..start + out[start..].find("\n}\n").unwrap()].to_string()
        };
        let out = render(&cfg, &data);
        assert!(snip(&out).contains("\trespond \"404 Not Found\" 404") && !snip(&out).contains("php_fastcgi"), "{out}");

        cfg.general.insert("default_site".into(), "shop".into());
        let out = render(&cfg, &data);
        let d = snip(&out);
        let tunnel = d.find("handle @envkit_tunnel {\n\t\trespond 404\n\t}").unwrap_or_else(|| panic!("{d}"));
        let site = d.find("\thandle {\n").unwrap_or_else(|| panic!("{d}"));
        assert!(tunnel < site, "{d}");
        assert!(d[site..].contains("\t\troot * ") && d[site..].contains("\t\tphp_fastcgi 127.0.0.1:9000 {\n\t\t\tindex index.php"), "{d}");
        assert_eq!(d.matches('{').count(), d.matches('}').count() + 1, "{d}");
        assert!(out.contains("https://127.0.0.1:8443, https://localhost:8443, https://[::1]:8443 {\n\ttls ") && out.contains("_localhost.crt"), "{out}");

        cfg.sites[0].disabled = true;
        assert!(!snip(&render(&cfg, &data)).contains("php_fastcgi"));
    }

    #[test]
    fn share_blocks_hide_developer_tools() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let root = tmp.path().join("shop");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::write(root.join("public/hot"), "http://127.0.0.1:5173").unwrap();
        let site = Site {
            name: "shop".into(),
            root: root.clone(),
            framework: Some("laravel".into()),
            live_reload: Some(crate::sites::live_reload::Setting { enabled: true, database: false, ..Default::default() }),
            share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()),
            ..Default::default()
        };
        let cfg = Config { sites: vec![site], ..Config::default() };
        for engine in [Engine::Caddy, Engine::FrankenPhp] {
            let blocks = |cfg: &Config| {
                let out = render_for(cfg, &data, engine);
                let snip = |n: &str| {
                    let start = out.find(&format!("({n}) {{\n")).unwrap_or_else(|| panic!("{n} in {out}"));
                    out[start..start + out[start..].find("\n}\n").unwrap()].to_string()
                };
                if engine == Engine::Caddy {
                    caddy_accepts(&out, tmp.path());
                }
                (snip("envkit_site_shop"), snip("envkit_site_shop_share"))
            };
            let (local, share) = blocks(&cfg);
            assert!(share.contains(&format!("\n\t@envkit_tools path_regexp (?i){}\n\thandle @envkit_tools {{\n\t\trespond 404\n\t}}\n", crate::sharing::share_tools::blocked_regex(&cfg.sites[0]))), "{share}");
            // The address as sent too: a `rewrite` or `try_files` of the site runs before a `handle`.
            assert!(share.contains(&format!("\n\t@envkit_tools_sent vars_regexp {{http.request.orig_uri.path}} (?i){}\n\thandle @envkit_tools_sent {{\n\t\trespond 404\n\t}}\n", crate::sharing::share_tools::blocked_regex(&cfg.sites[0]))), "{share}");
            assert!(share.contains(&format!("\n\t@envkit_dot_dot vars_regexp {{http.request.orig_uri}} (?i){}\n\thandle @envkit_dot_dot {{\n\t\trespond 404\n\t}}\n", crate::sharing::share_tools::DOT_DOT)), "{share}");
            assert!(share.contains("_dusk") && share.contains("tinker"), "{share}");
            // A header name with `_` reaches PHP as the same variable, so both spellings go.
            for h in ["original-url", "original_url", "rewrite-url", "rewrite_url"] {
                assert!(share.contains(&format!("\n\trequest_header -*{h}\n")), "{h}: {share}");
            }
            assert!(!share.contains("5173") && !share.contains("/(@") && !share.contains("live-reload") && !share.contains("@envkit_encode"), "{share}");
            assert!(share.contains("env ENVKIT_VISITOR \"share\""), "{share}");
            assert!(!local.contains("_dusk") && !local.contains("ENVKIT_VISITOR") && !local.contains("request_header") && local.contains("live-reload"), "{local}");
            let mut octane = cfg.clone();
            octane.sites[0].octane = Some(serde_json::json!({ "enabled": true, "port": 8001 }));
            assert!(blocks(&octane).1.contains("handle @envkit_tools {"));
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
        let cfg = Config { sites: vec![Site { name: "shop".into(), root: root.clone(), framework: Some("laravel".into()), dumps: true, share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()), ..Default::default() }], ..Config::default() };
        for engine in [Engine::Caddy, Engine::FrankenPhp] {
            let out = render_for(&cfg, &data, engine);
            let snip = |n: &str| {
                let start = out.find(&format!("({n}) {{\n")).unwrap_or_else(|| panic!("{n} in {out}"));
                &out[start..start + out[start..].find("\n}\n").unwrap()]
            };
            let (local, share) = (snip("envkit_site_shop"), snip("envkit_site_shop_share"));
            assert!(share.contains("env APP_DEBUG \"false\"") && share.contains("env ENVKIT_DUMPS \"drop\""), "{share}");
            assert!(!share.contains("ENVKIT_DEBUG_TOKEN") && !share.contains("ENVKIT_DEBUG_INGEST") && !share.contains("ENVKIT_DEBUG_DIR"), "{share}");
            assert!(local.contains("ENVKIT_DEBUG_TOKEN") && !local.contains("APP_DEBUG"), "{local}");
        }
    }

    /// One booted app serves every request of a worker, so its APP_DEBUG can't differ for a visitor:
    /// the share block runs without the worker where FrankenPHP can do both on one folder.
    #[test]
    fn a_share_leaves_the_frankenphp_worker_out() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let root = tmp.path().join("shop");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::create_dir_all(crate::sites::debug::config_path(&data).parent().unwrap()).unwrap();
        std::fs::write(crate::sites::debug::config_path(&data), r#"{"port": 47999, "token": "t0k"}"#).unwrap();
        let worker = root.join(crate::services::frankenphp_worker::OCTANE_FILE);
        std::fs::create_dir_all(worker.parent().unwrap()).unwrap();
        std::fs::write(&worker, "").unwrap();
        std::fs::write(root.join("public/index.php"), "").unwrap();
        let mut cfg = Config { sites: vec![Site { name: "shop".into(), root: root.clone(), framework: Some("laravel".into()), dumps: true, share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()), ..Default::default() }], ..Config::default() };
        cfg.sites[0].frankenphp_worker = Some(serde_json::json!({ "enabled": true }));
        for (version, left_out) in [("1.12.6", false), ("1.12.7", true)] {
            std::fs::create_dir_all(crate::services::installer::install_dir(&data, "frankenphp", version)).unwrap();
            crate::services::installer::set_active(&data, "frankenphp", version).unwrap();
            let out = render_for(&cfg, &data, Engine::FrankenPhp);
            let workers = |n: &str| {
                let start = out.find(&format!("({n}) {{\n")).unwrap();
                out[start..start + out[start..].find("\n}\n").unwrap()].matches("worker {").count()
            };
            assert_eq!(workers("envkit_site_shop"), 1, "{version}: {out}");
            assert_eq!(workers("envkit_site_shop_share"), usize::from(!left_out), "{version}: {out}");
        }
    }

    #[test]
    fn a_protected_share_is_never_public_or_edge_cached() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        std::fs::create_dir_all(tmp.path().join("dist")).unwrap();
        std::fs::write(tmp.path().join("dist/index.html"), "x").unwrap();
        let spa = Site { name: "spa".into(), root: tmp.path().into(), framework: Some("vite".into()), command: Some("npm run dev".into()), serve_mode: Some("prod".into()), share_own_host: Some("spa.example.com".into()), share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()), share_auth: Some(serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y", "bcrypt": "$2b$10$abc" })), ..Default::default() };
        let mut cfg = Config { sites: vec![spa], ..Config::default() };
        for engine in [Engine::Caddy, Engine::FrankenPhp] {
            for asleep in [false, true] {
                cfg.sites[0].asleep = asleep;
                let out = render_for(&cfg, &data, engine);
                let (cdn, robots) = (out.matches("header Cloudflare-CDN-Cache-Control \"no-store\"").count(), out.matches("header X-Robots-Tag \"noindex, nofollow\"").count());
                // The open block, the one with the password and the fallback; asleep one block for both.
                assert!(cdn == robots && cdn == if asleep { 2 } else { 3 }, "{out}");
                let local = &out[out.find("(envkit_site_spa) {").unwrap()..];
                let local = &local[..local.find("\n}\n").unwrap()];
                assert!(!local.contains("Cloudflare-CDN"), "{local}");
                assert!(!out.contains("\"public, max-age"), "{out}");
            }
        }
    }

    #[test]
    fn share_blocks_default_block_and_the_share_catch_all() {
        // caddy.test.ts share cases: a password-protected share with a live quick tunnel gets an
        // open block for the quick host and a basic_auth one; both carry APP_URL and the Vite
        // pass-through; the local block carries none of it.
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let root = tmp.path().join("shop");
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/hot"), "https://shop-demo.envkit.net").unwrap();
        std::fs::write(root.join("public").join(crate::sharing::share_vite::PARKED), "http://127.0.0.1:5173").unwrap();
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.ports.frankenphp_http = 8080;
        cfg.ports.frankenphp_https = 8443;
        cfg.sites = vec![Site {
            name: "shop".into(),
            root: root.clone(),
            framework: Some("laravel".into()),
            share_subdomain: Some("shop-demo".into()),
            share_quick_host: Some("fuzzy-cats.trycloudflare.com".into()),
            share_auth: Some(serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y", "bcrypt": "$2b$10$abc" })),
            share_allow: vec!["vite".into()],
            ..Default::default()
        }];
        for engine in [Engine::Caddy, Engine::FrankenPhp] {
            let out = render_for(&cfg, &data, engine);
            let snip = |n: &str| {
                let start = out.find(&format!("({n}) {{\n")).unwrap_or_else(|| panic!("{n} in {out}"));
                &out[start..start + out[start..].find("\n}\n").unwrap()]
            };
            let local = snip("envkit_site_shop");
            // A 404 of the site's own says so in words; a share keeps Caddy's empty one.
            assert!(local.ends_with("\n\thandle_errors {\n\t\trespond \"{err.status_code} {err.status_text}\"\n\t}"), "{local}");
            assert!(!snip("envkit_site_shop_share").contains("handle_errors"), "{out}");
            assert!(!local.contains("basic_auth") && !local.contains("APP_URL") && !local.contains("@vite") && !local.contains("X-Robots-Tag"), "{local}");
            for share in ["envkit_site_shop_share", "envkit_site_shop_share2"] {
                assert!(snip(share).contains("\n\theader X-Robots-Tag \"noindex, nofollow\"\n"), "{}", snip(share));
            }
            let open = snip("envkit_site_shop_share");
            assert!(!open.contains("basic_auth") && open.contains("env APP_URL \"https://{host}\""), "{open}");
            assert!(open.contains("@vite path_regexp ^/(@|__vite_ping|resources/|node_modules/)\n\treverse_proxy @vite http://127.0.0.1:5173 {\n\t\theader_up Host 127.0.0.1:5173\n\t}\n"), "{open}");
            let guarded = snip("envkit_site_shop_share2");
            // A redirect to the .test address goes to the public one; on the site's own it stays.
            let location = "\n\theader {\n\t\tLocation `(?i)^https?://(?:shop\\.test)(?::\\d+)?([/?#].*)?$` `https://{host}$1`\n\t\tdefer\n\t}\n";
            assert!(open.contains(location) && guarded.contains(location) && !local.contains("Location"), "{open}");
            // FrankenPHP's PHP answers `/index.php.` with an error that names the folder.
            let odd = "\n\t@envkit_php_odd vars_regexp envkit_php_odd {http.request.uri.path} `(?is)^(.*\\.php)[.\\x20]+$`\n\troute @envkit_php_odd {\n\t\t@envkit_php_odd_exists file {\n\t\t\ttry_files {re.envkit_php_odd.1}\n\t\t}\n\t\trespond @envkit_php_odd_exists 404\n\t}\n";
            assert_eq!((open.contains(odd), guarded.contains(odd)), (engine == Engine::FrankenPhp, engine == Engine::FrankenPhp), "{open}");
            assert!(!local.contains("envkit_php_odd"), "{local}");
            assert!(guarded.starts_with("(envkit_site_shop_share2) {\n\tbasic_auth {\n\t\tguest $2b$10$abc\n\t}\n"), "{guarded}");
            assert!(out.contains("https://fuzzy-cats.trycloudflare.com:8443 {\n\ttls ") && out.contains("https://shop-demo.envkit.net:8443 {\n\ttls "), "{out}");
            assert!(out.contains("\n\timport envkit_site_shop_share2\n") && out.contains("/certs/sites/shop.crt"), "{out}");
            // The local block keeps only the .test names.
            assert!(!out.contains("https://shop.test:8443, https://shop-demo"), "{out}");
            // Default block: never public through a tunnel.
            let default = snip("envkit_default_site");
            assert!(default.contains("\t@envkit_tunnel header Cf-Ray *\n\trespond @envkit_tunnel 404\n\trespond \"404 Not Found\" 404"), "{default}");
            assert!(out.contains("https://127.0.0.1:8443, https://localhost:8443, https://[::1]:8443 {\n\ttls ") && out.contains("_localhost.crt"), "{out}");
            // The hostless catch-all, last.
            let fallback = snip("envkit_share_fallback");
            assert!(fallback.contains("header X-Robots-Tag \"noindex, nofollow\""), "{fallback}");
            assert!(fallback.contains("@envkit_share_host host *.trycloudflare.com *.envkit.net") && fallback.contains("This site isn't shared right now.</p></body></html>\" 404"), "{fallback}");
            // Any other name: a 404, not Caddy's empty 200.
            assert!(fallback.contains(&format!("\n\thandle {{\n\t\theader Content-Type \"text/html; charset=utf-8\"\n\t\trespond \"{}\" 404\n\t}}", crate::services::render::UNKNOWN_HOST_HTML)), "{fallback}");
            assert!(out.trim_end().ends_with("https://:8443 {\n\timport envkit_share_fallback\n}\n\nhttp://:8080 {\n\timport envkit_share_fallback\n}"), "{out}");
        }
        // A login without its bcrypt hash: no guarded block, a 404 for its hosts.
        cfg.sites[0].share_auth = Some(serde_json::json!({ "user": "guest", "password": "pw-pw-pw-pw", "apr1": "$apr1$x$y" }));
        let out = render(&cfg, &data);
        assert!(out.contains("(envkit_site_shop_share) {") && !out.contains("envkit_site_shop_share2"), "{out}");
        let closed = &out[out.find("(envkit_site_shop_closed) {").unwrap()..];
        assert!(closed[..closed.find("\n}\n").unwrap()].ends_with("</html>\" 404") && closed.contains("https://shop-demo.envkit.net:8443 {\n"), "{closed}");
        // An open share (no password) is one block with every public host; asleep, a plain 503.
        cfg.sites[0].share_auth = None;
        cfg.sites[0].share_quick_host = None;
        let out = render(&cfg, &data);
        assert!(!out.contains("envkit_site_shop_share2") && !out.contains("basic_auth"), "{out}");
        cfg.sites[0].asleep = true;
        let out = render(&cfg, &data);
        let start = out.find("(envkit_site_shop_share) {\n").unwrap();
        let asleep = &out[start..start + out[start..].find("\n}\n").unwrap()];
        assert!(asleep.contains("header Retry-After 60") && asleep.contains("</html>\" 503") && !asleep.contains("php_fastcgi"), "{asleep}");
    }

    #[test]
    fn admin_tools_answer_the_local_machine_only() {
        // Caddy and FrankenPHP bind every interface with LAN access on (the
        // default), and phpMyAdmin, pgAdmin and mongo-express sign in without a password. Their
        // handlers sit in a handle only a loopback client reaches, behind the tunnel's 404;
        // everyone else gets a 403. Sites and Mercure stay open.
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.ports.frankenphp_http = 8080;
        cfg.ports.frankenphp_https = 8443;
        cfg.sites = vec![Site { name: "shop".into(), root: tmp.path().join("shop"), ..Default::default() }];
        cfg.phpmyadmin.path = tmp.path().join("pma").display().to_string();
        cfg.pgadmin.enabled = true;
        cfg.mongo_express.enabled = true;
        cfg.mercure.enabled = true;
        for (engine, lan) in [(Engine::Caddy, true), (Engine::Caddy, false), (Engine::FrankenPhp, true), (Engine::FrankenPhp, false)] {
            cfg.lan_access = lan;
            let out = render_for(&cfg, &data, engine);
            assert_eq!(out.contains("\tdefault_bind tcp4/0.0.0.0\n"), lan, "{out}");
            let snip = |n: &str| {
                let start = out.find(&format!("({n}) {{\n")).unwrap_or_else(|| panic!("{n} in {out}"));
                out[start..start + out[start..].find("\n}\n").unwrap()].to_string()
            };
            let php = if engine == Engine::FrankenPhp { "\t\tphp_server" } else { "\t\tphp_fastcgi 127.0.0.1:9000 {\n\t\t\tindex index.php" };
            for (name, handler) in [("envkit_tool_phpmyadmin", php), ("envkit_ui_pgadmin", "\t\treverse_proxy 127.0.0.1:8200"), ("envkit_ui_mongo_express", "\t\treverse_proxy 127.0.0.1:8201")] {
                let s = snip(name);
                assert!(s.starts_with(&format!("({name}) {{\n\tlog {{\n")), "{s}");
                assert!(s.contains("\t@envkit_tunnel header Cf-Ray *\n\t@envkit_local remote_ip 127.0.0.0/8 ::1 ::ffff:127.0.0.1\n\thandle @envkit_tunnel {\n\t\trespond 404\n\t}\n\thandle @envkit_local {\n"), "{s}");
                assert!(s.ends_with("\n\t}\n\thandle {\n\t\trespond 403\n\t}"), "{s}");
                // Every handler is inside the loopback handle: nothing at the top level but
                // the log, the matchers and the three handles.
                let local = s.find("\thandle @envkit_local {\n").unwrap();
                let rest = s.find("\n\t}\n\thandle {\n\t\trespond 403").unwrap();
                assert!(s[local..rest].contains(handler), "{s}");
                for line in s.lines().skip(1) {
                    let top = line.starts_with('\t') && !line.starts_with("\t\t") && line != "\t}";
                    assert!(!top || ["\tlog {", "\t@envkit_tunnel ", "\t@envkit_local ", "\thandle "].iter().any(|p| line.starts_with(p)), "{line:?} in {s}");
                }
                assert_eq!(s.matches('{').count(), s.matches('}').count() + 1, "{s}");
            }
            assert!(snip("envkit_tool_phpmyadmin").contains("\t\troot * "), "{out}");
            for open in ["envkit_site_shop", "envkit_ui_mercure"] {
                let s = snip(open);
                assert!(!s.contains("remote_ip") && !s.contains("respond 403") && !s.contains("Cf-Ray"), "{s}");
            }
            assert_eq!(out.matches("respond 403").count(), 3, "{out}");
        }
    }

    #[test]
    fn a_custom_config_site_is_imported_from_its_own_file_and_seeded_from_its_blocks() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.ports.frankenphp_http = 8090;
        cfg.ports.frankenphp_https = 8453;
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), custom_config: true, asleep: true, ..Default::default() };
        let blog = Site { name: "blog".into(), root: tmp.path().join("blog"), ..Default::default() };
        cfg.sites = vec![shop.clone(), blog];
        for (engine, dir, https) in [(Engine::Caddy, "caddy", 8443), (Engine::FrankenPhp, "frankenphp", 8453)] {
            let out = render_for(&cfg, &data, engine);
            assert!(!out.contains("envkit_site_shop") && out.contains("envkit_site_blog"), "{out}");
            let import = format!("import {}", import_glob_literal(&tmp.path().join("conf").join(dir).join("custom")));
            // Right after the global options block, before every site block.
            let parts: Vec<&str> = out.split("\n\n").collect();
            assert!(parts[0].ends_with("\n}"), "{out}");
            assert_eq!(parts[1], import, "the import follows the global options: {out}");
            assert_eq!(out.matches(&import).count(), 1, "{out}");
            assert_eq!(custom_vhost_path(&data, engine, "shop"), tmp.path().join("conf").join(dir).join("custom").join("shop.caddy"));
            let seed = custom_vhost_seed(&cfg, &data, engine, &shop);
            assert!(seed.starts_with(&format!("# EnvKit — user-owned {} vhost. Generated ONCE;", if engine == Engine::Caddy { "Caddy" } else { "FrankenPHP" })), "{seed}");
            assert!(seed.contains("(envkit_site_shop) {") && seed.contains(&format!("https://shop.test:{https} {{")), "{seed}");
            assert!(!seed.contains("sleep"), "seeded awake: {seed}");
            assert_eq!(seed.matches('{').count(), seed.matches('}').count(), "{seed}");
            assert_eq!(site_address_keys(&seed).iter().filter(|a| a.contains("shop.test")).count(), 2, "{seed}");
        }
    }

    #[test]
    fn site_addresses_are_read_from_block_headers_only() {
        let text = "# a comment { not a block\n{\n\tadmin off\n}\n(snip) {\n\trespond 1\n}\nimport other.caddy\nhttps://a.test:8443, http://b.test:8080,\n  c.test {\n\troot * \"/x { y\"\n\tfile_server\n}\n:9000 {\n\trespond 2\n}\nhttps://:8443 {\n\timport snip\n}\n";
        assert_eq!(site_address_keys(text), ["https://a.test:8443", "http://b.test:8080", "c.test", ":9000", "https://:8443"]);
        assert_eq!(address_host("https://a.test:8443/path").as_deref(), Some("a.test"));
        assert_eq!(address_host("*.shop.test").as_deref(), Some("*.shop.test"));
        assert_eq!(address_host(":9000"), None);
        assert_eq!(address_host("https://:8443"), None);
        assert_eq!(address_host("{$HOST}"), None);
    }

    #[test]
    fn the_share_catch_all_leaves_an_address_a_custom_vhost_declares() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mine.caddy"), "https://:8443 {\n\trespond \"mine\"\n}\n").unwrap();
        let out = render(&cfg, &data);
        assert!(!out.contains("https://:8443 {\n\timport envkit_share_fallback") && out.contains("http://:8080 {\n\timport envkit_share_fallback\n}"), "{out}");
        std::fs::write(dir.join("both.caddy"), "http://:8080 {\n\trespond \"mine\"\n}\n").unwrap();
        assert!(render(&cfg, &data).contains("# envkit_share_fallback: both catch-all addresses are declared by a custom vhost"));
        // A parked file is not imported, so it doesn't count.
        std::fs::rename(dir.join("both.caddy"), dir.join("both.caddy.disabled")).unwrap();
        assert!(render(&cfg, &data).contains("http://:8080 {\n\timport envkit_share_fallback\n}"));
    }

    /// Caddy refuses an import path holding `[` and `]` (a relative one too, joined to the
    /// Caddyfile's folder): with such a data folder the custom files are inlined.
    #[test]
    fn a_data_folder_caddy_cannot_import_from_gets_the_files_inlined() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("dev [work]").join("envkit"));
        let cfg = Config::default();
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shop.caddy"), "https://shop.test {\n\trespond \"mine\"\n}\n").unwrap();
        std::fs::write(dir.join("shop.caddy.disabled"), "https://old.test {\n}\n").unwrap();
        std::fs::write(dir.join(".envkit-seeds.json"), "{}").unwrap();
        let out = render(&cfg, &data);
        assert!(!out.contains("*.caddy\"") && !out.contains("\nimport \""), "{out}");
        assert!(out.contains("# Custom config vhosts, inlined") && out.contains("https://shop.test {\n\trespond \"mine\"\n}"), "{out}");
        assert!(!out.contains("old.test") && !out.contains("{}\n"), "only *.caddy, no dotfiles: {out}");
        // A plain folder keeps the import (an edit is picked up by a restart).
        let plain = DataDir::new(tmp.path().join("plain"));
        assert!(render(&cfg, &plain).contains("*.caddy\""));
    }

    /// Checked against Caddy 2.11.4's `adapt`: a custom address takes exactly the
    /// one generated address with its scheme, host and port, never the rest of the block. Written
    /// as the generated block writes it it is a clash (a warning), otherwise an overlap (a note);
    /// one with a path takes nothing (a note). A render never fails over any of it.
    #[test]
    fn a_custom_vhost_takes_single_addresses_and_the_notes_say_which() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        cfg.ports.frankenphp_http = 8090;
        cfg.ports.frankenphp_https = 8453;
        cfg.phpmyadmin.enabled = true;
        cfg.phpmyadmin.path = tmp.path().join("pma").to_string_lossy().into_owned();
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), custom_config: true, ..Default::default() };
        let blog = Site { name: "blog".into(), root: tmp.path().join("blog"), aliases: vec!["api.test".into(), "www.blog.test".into()], force_https: Some(true), ..Default::default() };
        let docs = Site { name: "docs".into(), root: tmp.path().join("docs"), ..Default::default() };
        cfg.sites = vec![shop, blog, docs];
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("shop.caddy");

        // Another port and a wildcard take nothing.
        std::fs::write(&file, "https://shop.test:8443, http://api.test:3000, *.wild.test {\n\trespond \"mine\"\n}\n").unwrap();
        let out = render(&cfg, &data);
        assert!(out.contains("https://blog.test:8443, https://api.test:8443, https://www.blog.test:8443 {"), "{out}");
        assert!(custom_notes(&cfg, &data, Engine::Caddy).is_empty());

        // blog's primary https address, exactly as written: only that address goes; its aliases,
        // its http block and the force-HTTPS redirect stay.
        std::fs::write(&file, "https://shop.test:8443, https://blog.test:8443 {\n\trespond \"mine\"\n}\n").unwrap();
        let out = render(&cfg, &data);
        assert!(out.contains("https://api.test:8443, https://www.blog.test:8443 {") && !out.contains("https://blog.test:8443"), "{out}");
        assert!(out.contains("http://blog.test:8080, http://api.test:8080, http://www.blog.test:8080 {\n\tredir https://{host}:8443{uri} permanent\n}"), "{out}");
        let notes = custom_notes(&cfg, &data, Engine::Caddy);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].clash && notes[0].message.contains("declares https://blog.test:8443 exactly as site \"blog\"'s generated block does") && notes[0].message.contains("(https://blog.test:8443, https on port 8443)") && notes[0].message.contains("the block's other addresses stay"), "{}", notes[0].message);

        // Other spellings are overlaps; an http one takes only the http address; a path takes
        // nothing; phpMyAdmin's http address alone.
        std::fs::write(&file, "https://shop.test:8443, Docs.test:8443, http://api.test:8080, www.blog.test:8443/hooks/*, phpmyadmin.test:8080 {\n\trespond \"mine\"\n}\n").unwrap();
        let out = render(&cfg, &data);
        assert!(!out.contains("https://docs.test:8443 {") && out.contains("http://docs.test:8080 {"), "docs keeps its http block: {out}");
        assert!(out.contains("http://blog.test:8080, http://www.blog.test:8080 {") && out.contains("https://blog.test:8443, https://api.test:8443, https://www.blog.test:8443 {"), "{out}");
        assert!(out.contains("https://phpmyadmin.test:8443 {") && !out.contains("http://phpmyadmin.test:8080"), "{out}");
        let notes = custom_notes(&cfg, &data, Engine::Caddy);
        assert_eq!(notes.len(), 4, "{notes:?}");
        let clashes: Vec<&CustomNote> = notes.iter().filter(|n| n.clash).collect();
        assert!(clashes.len() == 1 && clashes[0].message.contains("declares http://api.test:8080 exactly as site \"blog\"'s generated block does"), "{notes:?}");
        let docs = notes.iter().find(|n| n.message.contains("Docs.test:8443")).unwrap();
        assert!(docs.message.starts_with("Note: ") && docs.message.contains("(https://docs.test:8443, https on port 8443)"), "{}", docs.message);
        let hook = notes.iter().find(|n| n.message.contains("/hooks/*")).unwrap();
        assert!(hook.message.contains("routes www.blog.test:8443/hooks/* on site \"blog\"'s address https://www.blog.test:8443 (https on port 8443)"), "{}", hook.message);
        assert!(notes.iter().any(|n| n.message.contains("phpMyAdmin") && n.message.contains("http on port 8080")), "{notes:?}");
        assert!(custom_claim(&cfg, &data, "docs.test", None).is_some() && custom_claim(&cfg, &data, "www.blog.test", None).is_none(), "a path address claims nothing");

        // A quoted address and a BOM are what Caddy sees too.
        std::fs::write(&file, "\u{feff}\"https://docs.test:8443\" {\n\trespond 1\n}\n").unwrap();
        assert!(!render(&cfg, &data).contains("https://docs.test:8443 {"));
        // A file of no site is named as such; the site's own file is none of its business.
        std::fs::write(&file, "https://shop.test:8443 {\n}\n").unwrap();
        std::fs::write(dir.join("stray.caddy"), "https://www.blog.test:8443 {\n\trespond 1\n}\n").unwrap();
        let stray = custom_notes(&cfg, &data, Engine::Caddy).into_iter().find(|n| n.message.contains("stray.caddy")).unwrap();
        assert!(stray.clash && stray.message.ends_with("this file belongs to no site: remove that address from it, or delete the file."), "{}", stray.message);
        assert!(custom_claim(&cfg, &data, "shop.test", Some("shop")).is_none());
        assert!(restore_refusal(&cfg, Engine::FrankenPhp, &dir.join("stray.caddy"), "https://www.blog.test:8443 {\n}\n", "shop").is_none(), "FrankenPHP's ports differ");
    }

    /// Review L3/L4: IPv6 literals are hosts; loopback addresses a custom file takes leave the
    /// default block one by one, and with every https one taken the localhost certificate is
    /// still loaded (default_sni) by a block nobody resolves.
    #[test]
    fn ipv6_addresses_and_the_default_block() {
        // Review L6: the loopback names are the default block's, unless the site asking is the
        // one the default block serves (it can turn Custom config on again).
        let mut c = Config::default();
        c.general.insert("default_site".into(), serde_json::json!("localhost"));
        assert_eq!(generated_owner(&c, "localhost", None).as_deref(), Some("the default site"));
        assert_eq!(generated_owner(&c, "localhost", Some("blog")).as_deref(), Some("the default site"));
        assert_eq!(generated_owner(&c, "localhost", Some("localhost")), None);

        assert_eq!(address_host("[::1]:8443").as_deref(), Some("[::1]"));
        assert_eq!(address_host("https://[::1]").as_deref(), Some("[::1]"));
        assert_eq!(address_host("\"localhost:8443\"").as_deref(), Some("localhost"));
        assert_eq!(address_host("[::1]:x"), None);
        assert_eq!(address_key("https://[::1]:8443", 8080, 8443).as_deref(), Some("https://[::1]:8443"));
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("loop.caddy"), "https://localhost:8443, http://[::1]:8080 {\n\trespond 1\n}\n").unwrap();
        let out = render(&cfg, &data);
        assert!(out.contains("https://127.0.0.1:8443, https://[::1]:8443 {") && out.contains("http://127.0.0.1:8080, http://localhost:8080 {"), "{out}");
        assert!(!out.contains(DEFAULT_SNI_HOST), "{out}");
        std::fs::write(dir.join("loop.caddy"), "https://localhost:8443, https://[::1]:8443, https://127.0.0.1:8443 {\n\trespond 1\n}\n").unwrap();
        let out = render(&cfg, &data);
        let (crt, key) = crate::os::ca::site_cert_paths(&data, crate::services::apache::DEFAULT_CERT);
        assert!(out.contains(&format!("https://{DEFAULT_SNI_HOST}:8443 {{\n\ttls {} {}\n\trespond 404\n}}", path_literal(&crt), path_literal(&key))), "the localhost cert stays loaded: {out}");
        assert!(out.contains("http://127.0.0.1:8080, http://localhost:8080, http://[::1]:8080 {"), "the http addresses stay: {out}");
    }

    #[test]
    fn site_address_keys_follow_caddy_s_defaults() {
        assert_eq!(address_key("api.test", 8080, 8443).as_deref(), Some("https://api.test:8443"));
        assert_eq!(address_key("api.test:8080", 8080, 8443).as_deref(), Some("http://api.test:8080"));
        assert_eq!(address_key("api.test:3000", 8080, 8443).as_deref(), Some("https://api.test:3000"));
        assert_eq!(address_key("HTTP://Api.Test", 8080, 8443).as_deref(), Some("http://api.test:8080"));
        assert_eq!(address_key("https://api.test:9443/path", 8080, 8443).as_deref(), Some("https://api.test:9443"));
        assert_eq!(address_key("*.api.test", 8080, 8443).as_deref(), Some("https://*.api.test:8443"), "a wildcard is compared as written");
        assert_eq!(address_key(":8443", 8080, 8443), None);
    }

    /// `caddy adapt` on a rendered Caddyfile, with the Caddy ENVKIT_TEST_CADDY names or the one in
    /// ENVKIT_TEST_SERVERS. The custom folder is imported, so the
    /// whole config Caddy would load is checked.
    fn caddy_accepts(caddyfile: &str, dir: &Path) {
        let named = std::env::var_os("ENVKIT_TEST_CADDY").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
        let Some(bin) = named.or_else(|| crate::test_tools::program("caddy", "caddy")) else {
            return crate::test_tools::skip("no Caddy to check the file with (set ENVKIT_TEST_CADDY or ENVKIT_TEST_SERVERS)");
        };
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join("Caddyfile.check");
        std::fs::write(&file, caddyfile).unwrap();
        let out = std::process::Command::new(bin).args(["adapt", "--adapter", "caddyfile", "--config"]).arg(&file).output().unwrap();
        assert!(out.status.success(), "caddy adapt refused it: {}\n{caddyfile}", String::from_utf8_lossy(&out.stderr));
    }

    /// A custom file made from another site's seed declares that site's snippet name
    /// (`(envkit_site_blog)`) while covering only some of its addresses: the generated block for
    /// the rest gets a free snippet name (a redeclaration refuses the whole config).
    #[test]
    fn a_snippet_name_a_custom_file_declares_is_never_generated_again() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), custom_config: true, ..Default::default() };
        let blog = Site { name: "blog".into(), root: tmp.path().join("blog"), aliases: vec!["www.blog.test".into()], ..Default::default() };
        cfg.sites = vec![shop, blog.clone()];
        // blog's seed, cut down to its https name only, as the user's own file for shop.
        let seed = custom_vhost_seed(&cfg, &data, Engine::Caddy, &blog);
        let only_https = seed.replace("https://blog.test:8443, https://www.blog.test:8443 {", "https://blog.test:8443 {");
        let cut = only_https[..only_https.find("\n\nhttp://").unwrap()].to_string() + "\n";
        assert!(cut.contains("(envkit_site_blog) {") && !cut.contains("http://blog.test"), "{cut}");
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shop.caddy"), &cut).unwrap();
        // Another file declares the share fallback's snippet too.
        std::fs::write(dir.join("other.caddy"), "(envkit_share_fallback) {\n\trespond 1\n}\n").unwrap();
        assert_eq!(snippet_names(&cut), ["envkit_site_blog"]);
        let out = render(&cfg, &data);
        assert!(!out.contains("(envkit_site_blog) {") && out.contains("(envkit_site_blog_2) {"), "{out}");
        assert!(out.contains("https://www.blog.test:8443 {\n\ttls ") && out.contains("\timport envkit_site_blog_2\n"), "{out}");
        assert!(!out.contains("https://blog.test:8443"), "the address the file declares is left out: {out}");
        assert!(out.contains("(envkit_share_fallback_2) {") && out.contains("\timport envkit_share_fallback_2\n"), "{out}");
        caddy_accepts(&out, &custom_dir(&data, Engine::Caddy).join(".."));
    }

    /// A wildcard alias is a host, compared as written; another site's file declaring
    /// it exactly is a clash and the address leaves the generated block. A trailing `/`
    /// is a path (takes nothing). Quoted addresses count for the share catch-all.
    #[test]
    fn wildcards_trailing_slashes_and_quoted_catch_alls() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut cfg = Config::default();
        cfg.ports.caddy_http = 8080;
        cfg.ports.caddy_https = 8443;
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), custom_config: true, ..Default::default() };
        let blog = Site { name: "blog".into(), root: tmp.path().join("blog"), aliases: vec!["*.blog.test".into()], ..Default::default() };
        cfg.sites = vec![shop, blog];
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shop.caddy"), "https://*.blog.test:8443, https://blog.test:8443/ {\n\trespond 1\n}\n\"https://:8443\" {\n\trespond 2\n}\n").unwrap();
        let out = render(&cfg, &data);
        assert!(out.contains("https://blog.test:8443 {") && !out.contains("https://*.blog.test:8443"), "the wildcard leaves, the trailing-slash address takes nothing: {out}");
        assert!(out.contains("http://blog.test:8080, http://*.blog.test:8080 {"), "{out}");
        let notes = custom_notes(&cfg, &data, Engine::Caddy);
        assert!(notes.iter().any(|n| n.clash && n.message.contains("declares https://*.blog.test:8443 exactly as site \"blog\"")), "{notes:?}");
        assert!(notes.iter().any(|n| !n.clash && n.message.contains("routes https://blog.test:8443/")), "{notes:?}");
        assert!(custom_claim(&cfg, &data, "*.blog.test", None).is_some() && custom_claim(&cfg, &data, "blog.test", None).is_none());
        assert!(!out.contains("https://:8443 {\n\timport envkit_share_fallback"), "a quoted catch-all is the user's: {out}");
        caddy_accepts(&out, &custom_dir(&data, Engine::Caddy).join(".."));
    }

    /// Review L4: any glob character in the data folder's path inlines; an error's Caddyfile line
    /// maps back to the inlined file it falls in, only through this render's markers (a comment
    /// in a custom file can't forge one), and a line after a file's end marker is the generated
    /// config's.
    #[test]
    fn any_glob_character_inlines_and_a_line_maps_back_to_its_file() {
        let tmp = tempfile::tempdir().unwrap();
        // `?` and `*` can't be in a Windows path.
        let names: &[&str] = if cfg!(windows) { &["one [", "two ]"] } else { &["one [", "two ]", "three?"] };
        for &name in names {
            let data = DataDir::new(tmp.path().join(name));
            let dir = custom_dir(&data, Engine::Caddy);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("a.caddy"), "http://a.test {\n\trespond 1\n}\n# envkit-inline 0000000000000000 begin C:/forged.caddy\n").unwrap();
            std::fs::write(dir.join("b.caddy"), "http://b.test {\n\tbroken here\n}\n").unwrap();
            let out = render(&Config::default(), &data);
            assert!(!out.contains("*.caddy\""), "{name}: {out}");
            std::fs::create_dir_all(caddyfile_path(&data).parent().unwrap()).unwrap();
            std::fs::write(caddyfile_path(&data), &out).unwrap();
            let at = |needle: &str| out.lines().position(|l| l == needle).unwrap() + 1;
            assert_eq!(inlined_file_at(&data, Engine::Caddy, at("\tbroken here")), Some(dir.join("b.caddy")), "{name}");
            assert_eq!(inlined_file_at(&data, Engine::Caddy, at("\trespond 1")), Some(dir.join("a.caddy")), "{name}");
            assert_eq!(inlined_file_at(&data, Engine::Caddy, at("# envkit-inline 0000000000000000 begin C:/forged.caddy")), Some(dir.join("a.caddy")), "a forged marker is a.caddy's text");
            let generated = out.lines().position(|l| l.starts_with("(envkit_default_site)")).unwrap() + 1;
            assert_eq!(inlined_file_at(&data, Engine::Caddy, generated), None, "after the end marker: the generated config");
            assert_ne!(render(&Config::default(), &data).lines().nth(out.lines().position(|l| l.starts_with("# Custom config vhosts, inlined")).unwrap()), out.lines().nth(out.lines().position(|l| l.starts_with("# Custom config vhosts, inlined")).unwrap()), "a new token per render");
        }
    }

    /// A folder named `*.caddy` in the custom folder (Caddy refuses to import one, which refuses
    /// the whole config) inlines the regular files instead; a dot-named one is skipped by Caddy's
    /// glob and changes nothing.
    #[test]
    fn a_folder_named_like_a_custom_file_inlines_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(dir.join(".hidden.caddy")).unwrap();
        std::fs::write(dir.join("a.caddy"), "http://a.test {
	respond 1
}
").unwrap();
        assert!(render(&Config::default(), &data).contains("*.caddy\""), "a dot-named folder is skipped");
        std::fs::create_dir_all(dir.join("blog.caddy")).unwrap();
        let out = render(&Config::default(), &data);
        assert!(!out.contains("*.caddy\"") && out.contains("a folder (or another non-file) named *.caddy"), "{out}");
        assert!(out.contains("	respond 1"), "{out}");
        caddy_accepts(&out, &custom_dir(&data, Engine::Caddy).join(".."));
    }

    /// Review (6th) #1: the import glob uses the OS's separators, so Caddy skips dot-names as our
    /// view does (on Windows a forward-slash pattern made Caddy import `.old.caddy` too). A
    /// dot-named folder and a broken dot-named file are left alone: real `caddy adapt` accepts it.
    #[test]
    fn dot_names_in_the_custom_folder_are_skipped_as_caddy_skips_them() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(dir.join(".old.caddy")).unwrap();
        std::fs::write(dir.join(".shop.caddy"), "this is { not valid\n").unwrap();
        std::fs::write(dir.join("a.caddy"), "http://a.test {\n\trespond 1\n}\n").unwrap();
        let out = render(&Config::default(), &data);
        let import = out.lines().find(|l| l.starts_with("import ") && l.ends_with("*.caddy\"")).unwrap_or_else(|| panic!("{out}"));
        if cfg!(windows) {
            assert!(!import.contains('/') && import.contains(r#"\custom\*.caddy""#), "{import}");
        }
        assert!(!out.contains("not valid"), "{out}");
        caddy_accepts(&out, &custom_dir(&data, Engine::Caddy).join(".."));
    }

    /// Review (6th) #2/#3: snippet names that sanitize alike, or that a free-name suffix already
    /// took, are declared once per render; a seed keeps clear of the names other custom files
    /// declare.
    #[test]
    fn a_snippet_name_is_declared_once_per_render_and_seeds_keep_clear() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let mut cfg = Config::default();
        let site = |n: &str| Site { name: n.into(), root: tmp.path().join(n), ..Default::default() };
        cfg.sites = vec![site("blog"), site("blog-2"), site("blog_2"), site("blog.2"), site("shop")];
        let dir = custom_dir(&data, Engine::Caddy);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("other.caddy"), "(envkit_site_blog) {\n\trespond 1\n}\n(envkit_site_shop) {\n\trespond 2\n}\n").unwrap();
        let out = render(&cfg, &data);
        let names = snippet_names(&out);
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(names.len(), unique.len(), "a snippet declared twice: {names:?}");
        assert!(!names.contains(&"envkit_site_blog".to_string()) && !names.contains(&"envkit_site_shop".to_string()), "{names:?}");
        caddy_accepts(&out, &dir.join(".."));
        let seed = custom_vhost_seed(&cfg, &data, Engine::Caddy, &cfg.sites[4]);
        assert!(!seed.contains("(envkit_site_shop) {") && seed.contains("(envkit_site_shop_2) {"), "{seed}");
        // Seeded as shop's own file, next to other.caddy: the whole config still adapts.
        std::fs::write(dir.join("shop.caddy"), &seed).unwrap();
        caddy_accepts(&render(&cfg, &data), &dir.join(".."));
    }

    /// Final review: off Windows a literal backslash in the data folder's path is a glob escape
    /// for Caddy, so that path inlines; on Windows it is the separator and imports.
    #[test]
    fn a_backslash_is_a_glob_character_only_off_windows() {
        assert!(path_has_glob_character("/srv/a[1]/custom/") && path_has_glob_character(r"C:\x?\custom"));
        assert!(!path_has_glob_character("/srv/my data/custom") && !path_has_glob_character("/srv/données/custom"));
        assert_eq!(path_has_glob_character(r"/srv/back\slash/custom"), !cfg!(windows));
        assert_eq!(path_has_glob_character(r"C:\Users\me\envkit\custom"), !cfg!(windows));
        #[cfg(unix)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let data = DataDir::new(tmp.path().join(r"back\slash"));
            let out = render(&Config::default(), &data);
            assert!(!out.contains("*.caddy\"") && out.contains("Custom config vhosts, inlined"), "{out}");
        }
    }
}
