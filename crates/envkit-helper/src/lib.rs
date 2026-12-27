//! The only code that runs as root. Each verb is small, validates every input,
//! and touches one fixed system location. Paths come from [`Roots`] so tests run
//! against a temp dir; the binary always uses `/` (pkexec clears the environment).

use std::io;
use std::path::PathBuf;

/// A scratch instance's own block (a test's or a debug build's data folder, and the 0.1 preview's):
/// the real app writes EnvKit's `# BEGIN envkit` block ([`ELECTRON_BEGIN`], `--electron-block`)
/// and drops this one. Kept apart so a scratch run can never rewrite the real EnvKit's names.
pub const BLOCK_BEGIN: &str = "# BEGIN envkit-next (managed by EnvKit; edits inside are replaced)";
pub const BLOCK_END: &str = "# END envkit-next";
/// TLDs EnvKit may map to loopback as plain names. A real internet name goes in only one by one
/// with `--domain` ([`validate_site_domain`]): a site's own Primary domain or alias the user
/// confirmed in the window. Never one of [`RESERVED_DOMAINS`] (or a name under one), whatever a
/// caller asks, so the helper can't be used to cut EnvKit (or git/gh) off from the hosts it needs.
pub const ALLOWED_TLDS: &[&str] = &["test", "localhost", "local", "internal", "home.arpa"];
pub const CA_FILE_NAME: &str = "envkit-local-ca.crt";
const MAX_HOSTS: usize = 2000;

#[derive(Debug)]
pub enum HelperError {
    Invalid(String),
    Io(PathBuf, io::Error),
    Command(String),
}

impl std::fmt::Display for HelperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HelperError::Invalid(m) => write!(f, "invalid request: {m}"),
            HelperError::Io(p, e) => write!(f, "{}: {e}", p.display()),
            HelperError::Command(m) => write!(f, "{m}"),
        }
    }
}

type Result<T> = std::result::Result<T, HelperError>;


// ── /etc/hosts ────────────────────────────────────────────────────────────

/// Public TLDs a caller can never name as its own (`--tld`): the legacy generic ones and, by
/// length, every two-letter label (country codes, so `io`, `co`, `me`, `ai` too).
const PUBLIC_TLDS: &[&str] = &["com", "net", "org", "edu", "gov", "mil", "int", "info", "biz", "arpa"];

fn valid_label(l: &str) -> bool {
    // `_` is not a DNS hostname character, but hosts files and every resolver that reads them take
    // it, and the Electron app wrote such names (a site called `my_app`).
    !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') && !l.starts_with('-') && !l.ends_with('-')
}

/// The TLD the user configured (Settings → Sites, Electron's `general.tld`), when it is not one
/// of [`ALLOWED_TLDS`]: one lower-case DNS label (`dev`, `app`, `lan`), never one of the public
/// TLDs a real site is most likely to live under. The helper can't know the configuration, so
/// this is the whole rule: a caller gets one extra label per request, and not `com`.
pub fn validate_custom_tld(tld: &str) -> Result<()> {
    let ok = valid_label(tld) && !tld.contains('_') && tld.len() > 2 && !tld.bytes().all(|b| b.is_ascii_digit()) && !PUBLIC_TLDS.contains(&tld);
    if ok {
        Ok(())
    } else {
        Err(HelperError::Invalid(format!("{tld:?} can't be used as a local development TLD")))
    }
}

/// Whether names under `tld` can go in the hosts file at all: a reserved local TLD (or a suffix
/// under one, `dev.local`), or a custom one [`validate_custom_tld`] takes.
pub fn tld_writable(tld: &str) -> bool {
    validate_hostname_for(&format!("a.{tld}"), Some(tld)).is_ok()
}

pub fn validate_hostname(name: &str) -> Result<()> {
    validate_hostname_for(name, None)
}

/// [`validate_hostname`], also taking names under the configured `tld` ([`validate_custom_tld`]).
pub fn validate_hostname_for(name: &str, tld: Option<&str>) -> Result<()> {
    let bad = || HelperError::Invalid(format!("{name:?} is not a local development hostname"));
    if name.len() > 253 || name.is_empty() {
        return Err(bad());
    }
    let labels: Vec<&str> = name.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|l| valid_label(l)) {
        return Err(bad());
    }
    let under = |t: &str| name.ends_with(&format!(".{t}"));
    if ALLOWED_TLDS.iter().any(|t| under(t)) || tld.is_some_and(|t| validate_custom_tld(t).is_ok() && under(t)) {
        return Ok(());
    }
    Err(bad())
}

/// Domains EnvKit itself depends on, each with every name under it: the app's own services and
/// EnvKit Share (envkit.net), its updates, service mirror and git/gh (GitHub), the official
/// download, catalog and package hosts the installers and the Node index read, and Let's
/// Encrypt and Cloudflare (certificates, shares). Mapped to 127.0.0.1 they would break updates,
/// installs and sharing on this computer, and a leaf for one under EnvKit's CA would be trusted
/// by the browser; so they are never a site's domain, whatever a caller asks. envkit-core reads
/// this list to refuse them in the window (config.rs reserved_host) and the renderer keeps the
/// same list (shared/host-names.ts, checked by a test).
pub const RESERVED_DOMAINS: &[&str] = &[
    "envkit.net",
    "github.com",
    "githubusercontent.com",
    "githubassets.com",
    "github.io",
    "nodejs.org",
    "php.net",
    "mariadb.org",
    "mysql.com",
    "go.dev",
    "golang.org",
    "rust-lang.org",
    "getcomposer.org",
    "packagist.org",
    "pythonhosted.org",
    "pypi.org",
    "apache.org",
    "apachelounge.com",
    "nginx.org",
    "phpmyadmin.net",
    "wordpress.org",
    "letsencrypt.org",
    "cloudflare.com",
    "trycloudflare.com",
    "lemonsqueezy.com",
];

/// The entry of [`RESERVED_DOMAINS`] `name` is or lies under, compared without case and without
/// a trailing dot or a leading `*.` (`API.GitHub.com.` is `github.com`'s).
pub fn reserved_domain(name: &str) -> Option<&'static str> {
    let n = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let n = n.strip_prefix("*.").unwrap_or(&n);
    RESERVED_DOMAINS.iter().copied().find(|d| n == *d || n.ends_with(&format!(".{d}")))
}

/// A name the user typed as a site's own Primary domain or alias (Site → Configuration), like
/// `shop.com` or `www.shop.com` (envkit-releases#256): any DNS name, not only a local one.
/// Passed with `--domain`, one per name, never as a whole TLD. envkit-core passes only the names of
/// a site whose user confirmed them in the window (sites.json `public_hosts`), but the helper
/// can't check that, so this rule holds on its own: the characters are the local names' rule, the
/// last label a real TLD shape (letters, 2 or more: no IP address, no bare word), and never one of
/// [`RESERVED_DOMAINS`] or a name under one.
pub fn validate_site_domain(name: &str) -> Result<()> {
    let bad = || HelperError::Invalid(format!("{name:?} can't be a site domain in the hosts file"));
    if name.len() > 253 || name.is_empty() {
        return Err(bad());
    }
    let labels: Vec<&str> = name.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|l| valid_label(l)) {
        return Err(bad());
    }
    let tld = labels[labels.len() - 1];
    if tld.len() < 2 || !tld.bytes().all(|b| b.is_ascii_lowercase()) {
        return Err(bad());
    }
    if let Some(d) = reserved_domain(name) {
        return Err(HelperError::Invalid(format!("{name:?} can't be a site domain in the hosts file: EnvKit needs {d} itself")));
    }
    Ok(())
}

/// One hosts write: the names to map, and what else the block may hold.
#[derive(Debug, Clone, Copy, Default)]
pub struct HostsRequest<'a> {
    pub names: &'a [String],
    /// Names the caller still wants but this helper won't write (a real domain, another TLD):
    /// a line already in the block for one of them stays as it is. Never adds a line.
    pub keep: &'a [String],
    /// The configured TLD, when it is not a reserved one ([`validate_custom_tld`]).
    pub tld: Option<&'a str>,
    /// Names a site's own Primary domain or aliases hold that aren't local ones (`shop.com`),
    /// written like `names` under [`validate_site_domain`]'s rule.
    pub domains: &'a [String],
    pub electron: bool,
}

/// Electron's own hosts block (shared/brand.ts hostsMarkerBegin/End). Written instead of
/// this build's once it has taken over the Electron install (`hosts-set --electron-block`).
pub const ELECTRON_BEGIN: &str = "# BEGIN envkit";
pub const ELECTRON_END: &str = "# END envkit";

/// `text` with the managed block replaced (or removed when `names` is empty).
/// Lines outside the block are kept byte for byte. IPv4 only: the web server
/// listens on 127.0.0.1, so a `::1` entry would only add a failed attempt.
///
/// `electron`: this build runs on the Electron app's data (migration.rs), so the names go into
/// Electron's `# BEGIN envkit` block, in Electron's line format (`127.0.0.1 name`, src/helper/
/// hosts.ts hostsAdd), where that block already is; this build's own block is dropped. One block,
/// and the Electron app still finds its entries. Without it Electron's block is never touched.
///
/// macOS adds a `::1 name` line after each `127.0.0.1 name` (hosts.ts ipv6Companion, issue #19:
/// without it macOS spends seconds on the AAAA lookup before falling back to IPv4).
pub fn render_hosts(text: &str, names: &[String], electron: bool) -> Result<String> {
    render_hosts_for(text, names, electron, cfg!(target_os = "macos"))
}

/// [`render_hosts`] with the `::1` companion lines on or off (`v6`), whatever the OS.
pub fn render_hosts_for(text: &str, names: &[String], electron: bool, v6: bool) -> Result<String> {
    render_hosts_req(text, &HostsRequest { names, electron, ..Default::default() }, v6, "\n")
}

/// A hosts line as lower-case tokens (`ip name...`, a `#` comment dropped).
fn line_tokens(line: &str) -> Vec<String> {
    line.split('#').next().unwrap_or("").split_whitespace().map(str::to_ascii_lowercase).collect()
}

/// The full form: `req.keep` lines survive the rewrite, names under `req.tld` are taken, and the
/// lines this writes end in `eol` (Windows: `\r\n`; lines outside the block keep their own).
pub fn render_hosts_req(text: &str, req: &HostsRequest, v6: bool, eol: &str) -> Result<String> {
    let electron = req.electron;
    if req.names.len() + req.domains.len() + req.keep.len() > MAX_HOSTS {
        return Err(HelperError::Invalid(format!("{} names is too many", req.names.len() + req.domains.len() + req.keep.len())));
    }
    let tld = req.tld.filter(|t| !ALLOWED_TLDS.iter().any(|a| a == t));
    if let Some(t) = tld {
        validate_custom_tld(t)?;
    }
    for n in req.names {
        validate_hostname_for(n, tld)?;
    }
    for d in req.domains {
        validate_site_domain(d)?;
    }
    let names: Vec<String> = req.names.iter().chain(req.domains).cloned().collect();
    let names = &names[..];
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort();
    sorted.dedup();
    let mut out = String::new();
    // None = outside; Some(true) = inside Electron's block; Some(false) = inside ours.
    let mut inside: Option<bool> = None;
    let mut electron_at: Option<usize> = None;
    // Lines of the replaced block(s) that map a `keep` name, as they were (each mapping once).
    let mut kept: Vec<(Vec<String>, &str)> = vec![];
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        match inside {
            None if bare == BLOCK_BEGIN => inside = Some(false),
            None if electron && bare.trim_end() == ELECTRON_BEGIN => {
                inside = Some(true);
                electron_at.get_or_insert(out.len());
            }
            None => out.push_str(line),
            Some(false) if bare == BLOCK_END => inside = None,
            Some(true) if bare.trim_end() == ELECTRON_END => inside = None,
            Some(_) => {
                let tokens = line_tokens(bare);
                let hosts = tokens.get(1..).unwrap_or_default();
                let wanted = hosts.iter().any(|h| req.keep.iter().any(|k| k.eq_ignore_ascii_case(h)));
                let written = hosts.iter().all(|h| names.iter().any(|n| n.eq_ignore_ascii_case(h)));
                if wanted && !written && !kept.iter().any(|(t, _)| *t == tokens) {
                    kept.push((tokens, bare.trim_end()));
                }
            }
        }
    }
    if inside.is_some() {
        return Err(HelperError::Invalid("hosts file has an unterminated EnvKit block; not touching it".into()));
    }
    if names.is_empty() && kept.is_empty() {
        if let Some(at) = electron_at {
            // hostsRemove: an empty block goes, with the blank lines before it.
            let (before, after) = out.split_at(at);
            out = format!("{}{}", before.trim_end_matches(['\n', '\r']), if before.is_empty() { "" } else { eol }) + after;
        }
        return Ok(out);
    }
    // Electron's line format is `ip name` (src/helper/hosts.ts hostsAdd); this build's has a tab.
    let sep = if electron { ' ' } else { '\t' };
    let mut block = format!("{}{eol}", if electron { ELECTRON_BEGIN } else { BLOCK_BEGIN });
    for n in &sorted {
        block.push_str(&format!("127.0.0.1{sep}{n}{eol}"));
        if v6 {
            block.push_str(&format!("::1{sep}{n}{eol}"));
        }
    }
    for (_, line) in &kept {
        block.push_str(line);
        block.push_str(eol);
    }
    block.push_str(if electron { ELECTRON_END } else { BLOCK_END });
    block.push_str(eol);
    match electron_at {
        Some(at) => out.insert_str(at, &block),
        None => {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(eol);
            }
            if electron {
                // ensureMarkerBlock: a blank line, then the block at the end.
                out.push_str(eol);
            }
            out.push_str(&block);
        }
    }
    Ok(out)
}

/// `hosts-set` / `hosts-clear` arguments:
/// `[--electron-block] [--tld <label>] [--keep <name>]... <name>...`.
#[derive(Debug, Default, PartialEq)]
pub struct HostsArgs {
    pub electron: bool,
    pub tld: Option<String>,
    pub keep: Vec<String>,
    /// `--domain <name>`: a site's own public domain or alias ([`validate_site_domain`]).
    pub domains: Vec<String>,
    pub names: Vec<String>,
}

impl HostsArgs {
    pub fn parse(args: &[String]) -> Result<Self> {
        let mut a = Self::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--electron-block" => a.electron = true,
                "--tld" => a.tld = Some(it.next().ok_or_else(|| HelperError::Invalid("--tld needs a label".into()))?.clone()),
                "--keep" => a.keep.push(it.next().ok_or_else(|| HelperError::Invalid("--keep needs a name".into()))?.clone()),
                "--domain" => a.domains.push(it.next().ok_or_else(|| HelperError::Invalid("--domain needs a name".into()))?.clone()),
                f if f.starts_with("--") => return Err(HelperError::Invalid(format!("unknown option {f}"))),
                _ => a.names.push(arg.clone()),
            }
        }
        Ok(a)
    }

    /// `hosts-set` (needs a name) or `hosts-clear` (writes none, whatever was passed).
    pub fn request(&self, clear: bool) -> Result<HostsRequest<'_>> {
        if !clear && self.names.is_empty() && self.domains.is_empty() {
            return Err(HelperError::Invalid("hosts-set needs a name".into()));
        }
        Ok(HostsRequest {
            names: if clear { &[] } else { &self.names },
            keep: &self.keep,
            tld: self.tld.as_deref(),
            domains: if clear { &[] } else { &self.domains },
            electron: self.electron,
        })
    }
}

// ── CA trust ──────────────────────────────────────────────────────────────

/// The names of the certificate authorities EnvKit makes and made: the official app's, EnvKit Dev's
/// (identity.rs in envkit-core), the first Rust builds', and the app's before it was called EnvKit.
pub const CA_NAMES: &[&str] = &["EnvKit Local CA", "EnvKit Scratch Local CA", "EnvKit Next Local CA", "Stacklet Local CA"];

/// Exactly one PEM certificate, small, nothing else in the file: a certificate authority with one of
/// EnvKit's names. That refuses a certificate handed over by mistake. It can't tell who made it: any
/// program of the user can give its own the same name, so the question before this helper starts decides.
pub fn validate_ca_pem(pem: &str) -> Result<()> {
    let begins = pem.matches("-----BEGIN CERTIFICATE-----").count();
    let ends = pem.matches("-----END CERTIFICATE-----").count();
    let trimmed = pem.trim();
    if pem.len() > 16 * 1024 || begins != 1 || ends != 1 || !trimmed.starts_with("-----BEGIN CERTIFICATE-----") || !trimmed.ends_with("-----END CERTIFICATE-----") {
        return Err(HelperError::Invalid("expected exactly one PEM certificate".into()));
    }
    let unreadable = || HelperError::Invalid("the certificate can't be read".into());
    let (_, block) = x509_parser::pem::parse_x509_pem(trimmed.as_bytes()).map_err(|_| unreadable())?;
    let (rest, cert) = x509_parser::parse_x509_certificate(&block.contents).map_err(|_| unreadable())?;
    if !rest.is_empty() {
        return Err(unreadable());
    }
    if !cert.is_ca() {
        return Err(HelperError::Invalid("this is not the certificate of a certificate authority".into()));
    }
    let names: Vec<&str> = cert.subject().iter_common_name().filter_map(|n| n.as_str().ok()).collect();
    if !matches!(names[..], [name] if CA_NAMES.contains(&name)) {
        return Err(HelperError::Invalid(format!("{:?} is not the name of EnvKit's certificate authority", names.join(", "))));
    }
    Ok(())
}

pub mod leftovers;
pub mod machine_path;
pub mod pgvector;
mod resolver;
pub use resolver::*;
mod nrpt;
pub use nrpt::*;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;
#[cfg(unix)]
mod keychain;
#[cfg(unix)]
pub use keychain::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// A certificate with this common name, as envkit-core makes its CA.
#[cfg(test)]
fn test_cert(cn: &str, ca: bool) -> String {
    let mut p = rcgen::CertificateParams::default();
    p.distinguished_name = rcgen::DistinguishedName::new();
    p.distinguished_name.push(rcgen::DnType::CommonName, cn);
    if ca {
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    }
    p.self_signed(&rcgen::KeyPair::generate().unwrap()).unwrap().pem()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Linux/Windows shape (no `::1` lines) on every OS.
    fn rh(text: &str, names: &[String], electron: bool) -> Result<String> {
        render_hosts_for(text, names, electron, false)
    }

    #[test]
    fn hostnames_only_local_tlds() {
        for ok in ["hello.test", "a.b.test", "x.localhost", "api.home.arpa"] {
            assert!(validate_hostname(ok).is_ok(), "{ok}");
        }
        for bad in ["google.com", "test", "evil.test.com", "a..test", "-a.test", "A.test", "a b.test", "a\n127.0.0.1 bank.com", ""] {
            assert!(validate_hostname(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn underscores_are_hostname_characters() {
        // The Electron app wrote `my_app.test`; the helper refused it.
        for ok in ["my_app.test", "_dmarc.shop.test", "a_b.c_d.localhost"] {
            assert!(validate_hostname(ok).is_ok(), "{ok}");
        }
        for bad in ["my_app.com", "a.te_st", "my app.test", "-a_b.test"] {
            assert!(validate_hostname(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_configured_tld_is_one_label_and_not_a_public_one() {
        for ok in ["dev", "app", "lan", "wip", "my-tld", "dev1"] {
            assert!(validate_custom_tld(ok).is_ok(), "{ok}");
            assert!(tld_writable(ok), "{ok}");
        }
        for bad in ["com", "net", "org", "io", "co", "uk", "example.com", "a.b", "", "123", "-x-", "De", "d_v", "d v"] {
            assert!(validate_custom_tld(bad).is_err(), "{bad:?}");
            assert!(!tld_writable(bad), "{bad:?}");
        }
        for reserved in ["test", "localhost", "home.arpa", "dev.local"] {
            assert!(tld_writable(reserved), "{reserved}");
        }
        assert!(validate_hostname_for("shop.dev", Some("dev")).is_ok());
        assert!(validate_hostname_for("api.shop.dev", Some("dev")).is_ok());
        assert!(validate_hostname_for("shop.dev", None).is_err(), "only with the TLD named");
        assert!(validate_hostname_for("shop.app", Some("dev")).is_err(), "one TLD per request");
        assert!(validate_hostname_for("bank.com", Some("com")).is_err());
        assert!(validate_hostname_for("shop.test", Some("dev")).is_ok(), "the reserved ones stay");
        // The renderer: names under --tld are written, a refused TLD fails the request.
        let names = ["shop.dev".to_string(), "pgadmin.test".to_string()];
        let req = HostsRequest { names: &names, tld: Some("dev"), ..Default::default() };
        let out = render_hosts_req("127.0.0.1 localhost\n", &req, false, "\n").unwrap();
        assert!(out.contains("127.0.0.1\tpgadmin.test\n127.0.0.1\tshop.dev\n"), "{out}");
        assert!(render_hosts_req("", &HostsRequest { names: &["bank.com".to_string()], tld: Some("com"), ..Default::default() }, false, "\n").is_err());
        assert!(render_hosts_req("", &HostsRequest { names: &["a.test".to_string()], tld: Some("test"), ..Default::default() }, false, "\n").is_ok(), "a reserved TLD passed as --tld is fine");
    }

    #[test]
    fn kept_names_survive_the_rewrite_and_are_never_added() {
        // The adopted Electron block with a real domain and a name under a TLD the
        // helper refuses. Still wanted (`keep`), so their lines stay; `old.test` is not, and goes.
        let text = "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 api.example.com\n::1 api.example.com\n127.0.0.1 old.test\n127.0.0.1 shop.test\n127.0.0.1 Blog.CO\n# END envkit\n# mine\n";
        let names = ["shop.test".to_string(), "new.test".to_string()];
        let keep = ["api.example.com".to_string(), "blog.co".to_string(), "never-there.com".to_string()];
        let req = HostsRequest { names: &names, keep: &keep, tld: None, electron: true, ..Default::default() };
        let out = render_hosts_req(text, &req, false, "\n").unwrap();
        assert_eq!(out, "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 new.test\n127.0.0.1 shop.test\n127.0.0.1 api.example.com\n::1 api.example.com\n127.0.0.1 Blog.CO\n# END envkit\n# mine\n");
        assert!(!out.contains("never-there.com"), "keep never adds a line");
        assert_eq!(render_hosts_req(&out, &req, false, "\n").unwrap(), out, "stable");
        // No name left to write: the block stays for the kept lines.
        let only = render_hosts_req(&out, &HostsRequest { names: &[], keep: &keep, tld: None, electron: true, ..Default::default() }, false, "\n").unwrap();
        assert_eq!(only, "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 api.example.com\n::1 api.example.com\n127.0.0.1 Blog.CO\n# END envkit\n# mine\n");
        // Not wanted any more: gone with the block.
        assert_eq!(render_hosts_req(&only, &HostsRequest { electron: true, ..Default::default() }, false, "\n").unwrap(), "127.0.0.1 localhost\n# mine\n");
        // A kept name is never taken from outside the block, and a scratch block keeps its own.
        let own = format!("127.0.0.1 api.example.com\n{BLOCK_BEGIN}\n127.0.0.1\tapi.example.com\n127.0.0.1\tgone.test\n{BLOCK_END}\n");
        let out = render_hosts_req(&own, &HostsRequest { names: &names[..1], keep: &keep, ..Default::default() }, false, "\n").unwrap();
        assert_eq!(out, format!("127.0.0.1 api.example.com\n{BLOCK_BEGIN}\n127.0.0.1\tshop.test\n127.0.0.1\tapi.example.com\n{BLOCK_END}\n"));
        // A name that became writable is written once, not kept as well.
        let both = render_hosts_req("# BEGIN envkit\n127.0.0.1 my_app.test\n# END envkit\n", &HostsRequest { names: &["my_app.test".to_string()], keep: &["my_app.test".to_string()], tld: None, electron: true, ..Default::default() }, false, "\n").unwrap();
        assert_eq!(both, "# BEGIN envkit\n127.0.0.1 my_app.test\n# END envkit\n");
    }

    #[test]
    fn written_lines_end_in_the_given_eol_and_the_rest_is_untouched() {
        let text = "# lf line\n127.0.0.1 localhost\r\n# BEGIN envkit\r\n127.0.0.1 keep.example.com\r\n# END envkit\r\nlast";
        let names = ["a.test".to_string()];
        let keep = ["keep.example.com".to_string()];
        let out = render_hosts_req(text, &HostsRequest { names: &names, keep: &keep, tld: None, electron: true, ..Default::default() }, false, "\r\n").unwrap();
        assert_eq!(out, "# lf line\n127.0.0.1 localhost\r\n# BEGIN envkit\r\n127.0.0.1 a.test\r\n127.0.0.1 keep.example.com\r\n# END envkit\r\nlast");
        let fresh = render_hosts_req("x", &HostsRequest { names: &names, ..Default::default() }, false, "\r\n").unwrap();
        assert_eq!(fresh, format!("x\r\n{BLOCK_BEGIN}\r\n127.0.0.1\ta.test\r\n{BLOCK_END}\r\n"));
    }

    #[test]
    fn a_site_domain_is_written_only_when_named_with_domain() {
        // envkit-releases#256: Primary domain `example.com`, alias `www.example.com`.
        for ok in ["example.com", "www.example.com", "shop.co.uk", "my-shop.es", "a_b.example.org"] {
            assert!(validate_site_domain(ok).is_ok(), "{ok}");
        }
        for bad in ["com", "", "Shop.com", "127.0.0.1", "shop.c", "shop.123", "-a.com", "a..com", "a com.com", "envkit.net", "api.envkit.net", "x.envkit.net"] {
            assert!(validate_site_domain(bad).is_err(), "{bad:?}");
        }
        // The hosts EnvKit needs, and every name under them: never, whatever the caller asks.
        for bad in ["github.com", "api.github.com", "objects.githubusercontent.com", "raw.githubusercontent.com", "nodejs.org", "windows.php.net", "archive.mariadb.org", "acme-v02.api.letsencrypt.org", "a.b.github.com"] {
            let e = validate_site_domain(bad).unwrap_err().to_string();
            assert!(e.contains("EnvKit needs"), "{bad}: {e}");
        }
        // A look-alike that only ends with the same letters is someone else's domain.
        for ok in ["mygithub.com", "github.com.example.org", "notnodejs.org"] {
            assert!(validate_site_domain(ok).is_ok(), "{ok}");
        }
        // Case, a trailing dot and a wildcard prefix don't get around it.
        for n in ["GitHub.COM", "github.com.", "API.GitHub.com.", "*.github.com", " github.com "] {
            assert_eq!(reserved_domain(n), Some("github.com"), "{n:?}");
            assert!(validate_site_domain(n).is_err(), "{n:?}");
        }
        assert_eq!(reserved_domain("shop.com"), None);
        // Nor does a request: one reserved --domain refuses the whole write.
        let a = HostsArgs::parse(&["--domain", "shop.com", "--domain", "objects.githubusercontent.com", "shop.test"].map(String::from)).unwrap();
        assert!(render_hosts_req("", &a.request(false).unwrap(), false, "
").is_err());
        // As a plain name it is still refused: only `--domain` takes it.
        assert!(render_hosts_req("", &HostsRequest { names: &["example.com".to_string()], ..Default::default() }, false, "
").is_err());
        let a = HostsArgs::parse(&["--domain", "example.com", "--domain", "www.example.com", "shop.test"].map(String::from)).unwrap();
        assert_eq!(a.domains, ["example.com", "www.example.com"]);
        let out = render_hosts_req("127.0.0.1 localhost
", &a.request(false).unwrap(), false, "
").unwrap();
        assert_eq!(out, format!("127.0.0.1 localhost
{BLOCK_BEGIN}
127.0.0.1	example.com
127.0.0.1	shop.test
127.0.0.1	www.example.com
{BLOCK_END}
"));
        // A domain alone is enough for hosts-set; hosts-clear drops it.
        assert!(HostsArgs::parse(&["--domain", "example.com"].map(String::from)).unwrap().request(false).is_ok());
        let cleared = render_hosts_req(&out, &a.request(true).unwrap(), false, "
").unwrap();
        assert_eq!(cleared, "127.0.0.1 localhost
");
        // Cleared from the site: the next write leaves it out.
        let only = render_hosts_req(&out, &HostsRequest { names: &["shop.test".to_string()], ..Default::default() }, false, "
").unwrap();
        assert!(!only.contains("example"), "{only}");
        // One bad domain refuses the request, like a bad name.
        assert!(render_hosts_req("", &HostsRequest { domains: &["api.envkit.net".to_string()], ..Default::default() }, false, "
").is_err());
    }

    #[test]
    fn hosts_arguments() {
        let a = |v: &[&str]| HostsArgs::parse(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let got = a(&["--electron-block", "--tld", "dev", "--keep", "api.example.com", "a.dev", "--keep", "x.co", "b.test"]).unwrap();
        assert_eq!(got, HostsArgs { electron: true, tld: Some("dev".into()), keep: vec!["api.example.com".into(), "x.co".into()], names: vec!["a.dev".into(), "b.test".into()], ..Default::default() });
        assert_eq!(got.request(false).unwrap().names.len(), 2);
        assert!(got.request(true).unwrap().names.is_empty() && got.request(true).unwrap().keep.len() == 2);
        assert!(a(&["--keep", "x.co"]).unwrap().request(false).is_err(), "hosts-set needs a name");
        assert!(a(&["--tld"]).is_err() && a(&["--keep"]).is_err() && a(&["--nope", "a.test"]).is_err());
    }

    #[test]
    fn hosts_block_is_replaced_and_rest_kept() {
        let base = "127.0.0.1\tlocalhost\n::1\tlocalhost ip6-localhost\n# my own line\n";
        let one = rh(base, &["hello.test".into()], false).unwrap();
        assert!(one.starts_with(base));
        assert!(one.contains(&format!("{BLOCK_BEGIN}\n127.0.0.1\thello.test\n{BLOCK_END}\n")));
        let two = rh(&one, &["blog.test".into(), "hello.test".into(), "blog.test".into()], false).unwrap();
        assert_eq!(two.matches(BLOCK_BEGIN).count(), 1);
        assert!(two.contains("127.0.0.1\tblog.test\n127.0.0.1\thello.test\n"));
        assert_eq!(rh(&two, &[], false).unwrap(), base, "removing all names restores the original");
    }

    #[test]
    fn hosts_without_trailing_newline_and_crlf() {
        let out = rh("127.0.0.1 localhost", &["a.test".into()], false).unwrap();
        assert!(out.starts_with("127.0.0.1 localhost\n# BEGIN"));
        let crlf = "127.0.0.1 localhost\r\n";
        let out = rh(crlf, &["a.test".into()], false).unwrap();
        assert!(out.starts_with(crlf));
        assert_eq!(rh(&out, &[], false).unwrap(), crlf);
    }

    #[test]
    fn electron_block_is_taken_over_in_place() {
        // What src/helper/hosts.ts hostsAdd leaves (ensureMarkerBlock + `ip name` lines), then a
        // user line after it; this build's own block from before the adoption at the end.
        let electron = "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 old.test\n127.0.0.1 shop.test\n# END envkit\n# mine\n";
        let ours = format!("{electron}{BLOCK_BEGIN}\n127.0.0.1\tshop.test\n{BLOCK_END}\n");
        let out = rh(&ours, &["shop.test".into(), "blog.test".into()], true).unwrap();
        assert_eq!(out, "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 blog.test\n127.0.0.1 shop.test\n# END envkit\n# mine\n");
        assert_eq!(rh(&out, &["shop.test".into(), "blog.test".into()], true).unwrap(), out, "stable");
        // Not adopted: Electron's block is the Electron app's and stays as it is.
        let preview = rh(electron, &["a.test".into()], false).unwrap();
        assert!(preview.starts_with(electron) && preview.matches("# BEGIN envkit").count() == 2, "{preview}");
        // No Electron block yet: appended as ensureMarkerBlock does; empty removes it again.
        let fresh = rh("127.0.0.1 localhost\n", &["a.test".into()], true).unwrap();
        assert_eq!(fresh, "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 a.test\n# END envkit\n");
        assert_eq!(rh(&fresh, &[], true).unwrap(), "127.0.0.1 localhost\n");
        assert!(rh("# BEGIN envkit\n127.0.0.1 a.test\n", &["a.test".into()], true).is_err(), "unterminated");
    }

    #[test]
    fn macos_adds_the_v6_companion() {
        let base = "127.0.0.1\tlocalhost\n";
        let ours = render_hosts_for(base, &["b.test".into(), "a.test".into()], false, true).unwrap();
        assert_eq!(ours, format!("{base}{BLOCK_BEGIN}\n127.0.0.1\ta.test\n::1\ta.test\n127.0.0.1\tb.test\n::1\tb.test\n{BLOCK_END}\n"));
        assert_eq!(render_hosts_for(&ours, &[], false, true).unwrap(), base);
        // Electron's block on a Mac: hostsAdd pushes `127.0.0.1 name` then `::1 name`.
        let el = render_hosts_for(base, &["a.test".into()], true, true).unwrap();
        assert_eq!(el, format!("{base}\n# BEGIN envkit\n127.0.0.1 a.test\n::1 a.test\n# END envkit\n"));
        assert_eq!(render_hosts_for(&el, &["a.test".into()], true, true).unwrap(), el, "stable");
    }

    #[test]
    fn unterminated_block_is_refused() {
        let broken = format!("x\n{BLOCK_BEGIN}\n127.0.0.1 a.test\n");
        assert!(rh(&broken, &["a.test".into()], false).is_err());
    }

    #[test]
    fn ca_pem_validation() {
        let one = &test_cert("EnvKit Local CA", true);
        assert!(validate_ca_pem(one).is_ok());
        assert!(validate_ca_pem(&format!("{one}{one}")).is_err(), "two certs");
        assert!(validate_ca_pem("-----BEGIN PRIVATE KEY-----\nx\n-----END PRIVATE KEY-----").is_err());
        assert!(validate_ca_pem(&format!("junk\n{one}")).is_err());
        assert!(validate_ca_pem("-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n").is_err(), "not a certificate");
    }

    /// Every CA an EnvKit ever made still installs: by name, and the Electron app's real files.
    #[test]
    fn only_a_certificate_authority_with_envkits_name_is_trusted() {
        for name in CA_NAMES {
            validate_ca_pem(&test_cert(name, true)).unwrap();
            assert!(validate_ca_pem(&test_cert(name, false)).is_err(), "{name}: a site's certificate is no CA");
        }
        for name in ["Example Root CA", "EnvKit Local CA 2", "envkit.local", ""] {
            assert!(validate_ca_pem(&test_cert(name, true)).is_err(), "{name}");
        }
        for made_by_electron in [
            include_str!("../../envkit-core/tests/fixtures/electron-ca/ca.crt"),
            include_str!("../../envkit-core/tests/fixtures/electron-install/base/envkit/certs/ca.crt"),
        ] {
            let lf = made_by_electron.replace('\r', "");
            validate_ca_pem(&lf).unwrap();
            validate_ca_pem(&lf.replace('\n', "\r\n")).unwrap();
        }
        assert!(validate_ca_pem(include_str!("../../envkit-core/tests/fixtures/electron-install/base/envkit/certs/leaf.crt")).is_err());
    }
}
