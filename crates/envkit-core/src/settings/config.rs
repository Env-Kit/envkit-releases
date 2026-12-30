//! Settings and sites, kept in the Electron app's own files so both apps share one data dir:
//! `config.toml` (general + per-service sections) and `sites.json` (one object per site).
//!
//! `Config` is the engine's view. Saving writes back only the keys that view changed:
//! `config.toml` goes through `toml_edit`, so every other byte (comments, order, quoted dotted
//! keys like `"8.4.26" = 9002`, sections this build doesn't know) stays as it was; `sites.json`
//! keeps each site's object with every field this build doesn't model (aliases, workers,
//! share, ...). Electron rewrites the whole file on each save; reading it back here is the same
//! as reading a file Electron wrote.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use toml_edit::{DocumentMut, Item, Table, TableLike};

use crate::base::atomic::write_atomic_mode;
use crate::base::sync::Lock;

/// config.toml holds secrets (the MySQL root password, tokens under `[general]`): the user's
/// file only, on unix by its mode and on Windows by its own access list (atomic.rs).
const PRIVATE: Option<u32> = Some(0o600);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub tld: String,
    pub ports: Ports,
    pub sites: Vec<Site>,
    pub system: SystemConfig,
    /// Where new projects are created; default `<data>/projects` (Electron's getProjectsDir).
    pub projects_dir: Option<PathBuf>,
    /// More project roots (Electron's `general.extra_project_dirs`).
    pub extra_project_dirs: Vec<PathBuf>,
    /// FastCGI port per extra PHP version ("8.2" → 9001). Sticky: allocated once and
    /// persisted, never derived from the version (full versions collide).
    /// The default (highest) version uses `ports.php_fpm` and never appears here.
    pub php_ports: BTreeMap<String, u16>,
    /// `[services.mysql.instances]`: the sticky port of each MySQL/MariaDB version that runs
    /// next to the active one, and whether Start all brings it back (Electron's MysqlInstanceMap).
    pub mysql_instances: crate::databases::mysql_instances::Map,
    /// `[services.mysql] root_password`: the password EnvKit's own MySQL/MariaDB tools send as
    /// root (MYSQL_PWD), when the user saved one. Not the server's: saving it never changes
    /// the server. Shown as "(saved)" in anything that leaves the daemon.
    #[serde(serialize_with = "saved_marker", skip_deserializing)]
    pub mysql_root_password: Option<String>,
    /// `[services.nginx.options]` as stored (Electron's NginxOptions); read through
    /// `nginx_opts::merge`, which normalizes each value.
    pub nginx_options: BTreeMap<String, Value>,
    /// `[services.redis]` password / maxmemory / maxmemory_policy / appendonly (Settings tab).
    pub redis: RedisOptions,
    /// `[services.phpmyadmin]`: the phpMyAdmin vhost and its config.inc.php form values.
    pub phpmyadmin: PhpMyAdmin,
    /// `[services.pgadmin]`: pgAdmin, PostgreSQL's web UI (Electron's pgAdminConfig).
    pub pgadmin: AdminUi,
    /// `[services.mongoExpress]`: mongo-express, MongoDB's web UI (Electron's mongoExpressConfig).
    pub mongo_express: AdminUi,
    /// `[services.mercure]`'s `.test` proxy to the hub (Electron's mercureProxyHostname before
    /// the site check): enabled while Mercure is installed (`binary` set) and not turned off.
    /// Read-only: never written back (its keys are saved through the raw section).
    #[serde(skip, default = "AdminUi::mercure_default")]
    pub mercure: AdminUi,
    /// `[services.php.cgi_workers]`: php-cgi children per PHP version (Windows), as stored;
    /// read through `php_cgi::workers_for`, which ignores a value out of range.
    pub php_cgi_workers: BTreeMap<String, Value>,
    /// `[services.frankenphp] extensions`: the loadable modules FrankenPHP's embedded PHP
    /// enables (the Extensions tab's choice); None = the recommended set the install has.
    pub frankenphp_extensions: Option<Vec<String>>,
    /// `[general] default_serve_mode`: "prod" serves Node sites from their production build
    /// unless a site says otherwise; anything else is development.
    pub default_serve_mode: Option<String>,
    /// `[general] lan_access`: unset or true = the web server listens on every IPv4
    /// interface, false = loopback only. Only `false` is ever written.
    pub lan_access: bool,
    /// `[general] web_server`: the active web server ("nginx", "caddy", "apache" on Windows,
    /// "frankenphp" on Windows and macOS). Unset = nginx.
    pub web_server: String,
    /// `[general] extra_web_servers`: installed web servers that also run, next to the active
    /// one, on their own ports (#234). Empty = only the active one runs (the key is never
    /// written then).
    pub extra_web_servers: Vec<String>,
    /// Services switched off in Settings → Services (`[services.<key>] enabled = false`, keys
    /// as Electron stores them: "php", "mysql", …). Start all skips them; Stop all still stops
    /// one that runs.
    pub services_off: BTreeSet<String>,
    /// The rest of `[general]` as stored: Settings-page values this build keeps but doesn't
    /// act on (start_minimized, reduce_effects, …), so a save round-trips them.
    pub general: BTreeMap<String, Value>,
}

/// The Settings → Services keys (Electron's isServiceEnabled), with their labels.
pub const SERVICE_KEYS: &[(&str, &str)] = &[
    ("nginx", "Nginx"),
    ("apache", "Apache"),
    ("caddy", "Caddy"),
    ("frankenphp", "FrankenPHP"),
    ("php", "PHP"),
    // The switch of the `mariadb` unit too (service_key), so it names both (#275).
    ("mysql", "MySQL / MariaDB"),
    ("postgres", "PostgreSQL"),
    ("redis", "Redis"),
    ("memcached", "Memcached"),
    ("mailpit", "Mailpit"),
    ("mongodb", "MongoDB"),
    ("meilisearch", "Meilisearch"),
    ("minio", "MinIO"),
    ("mercure", "Mercure"),
    ("valkey", "Valkey"),
    ("typesense", "Typesense"),
    ("rustfs", "RustFS"),
    ("opensearch", "OpenSearch"),
    ("rabbitmq", "RabbitMQ"),
    ("tomcat", "Tomcat"),
    // Runtimes and Adminer: nothing to start, but Electron keeps their switch under the same
    // `services.<id>.enabled` key (PATH and the tool pages read it). Without them here a switch
    // turned off in Settings → Services was dropped on save and came back on.
    ("nodejs", "Node.js"),
    ("python", "Python"),
    ("rust", "Rust"),
    ("go", "Go"),
    ("bun", "Bun"),
    ("deno", "Deno"),
    ("java", "Java"),
    ("adminer", "Adminer"),
];

/// The Settings → Services key of a service unit id (MariaDB is Electron's "mysql").
pub fn service_key(id: &str) -> &str {
    if id == "mariadb" {
        "mysql"
    } else {
        id
    }
}

/// `[general]` keys with their own field above; never part of `Config::general`.
pub const MODELLED_GENERAL: &[&str] = &["tld", "manage_hosts", "force_https", "projects_dir", "extra_project_dirs", "default_serve_mode", "lan_access", "web_server", "extra_web_servers"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RedisOptions {
    pub password: String,
    pub maxmemory: String,
    pub maxmemory_policy: String,
    pub appendonly: bool,
}

/// Electron's PhpMyAdminServiceConfig: served at `hostname` from `path` while `enabled` (on by
/// default, as in Electron; nothing is served until it is installed and `path` is set).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PhpMyAdmin {
    pub enabled: bool,
    pub path: String,
    pub hostname: String,
    pub installed_version: Option<String>,
    pub options: BTreeMap<String, Value>,
}

impl Default for PhpMyAdmin {
    fn default() -> Self {
        Self { enabled: true, path: String::new(), hostname: "phpmyadmin.test".into(), installed_version: None, options: BTreeMap::new() }
    }
}

impl PhpMyAdmin {
    /// The hostname nginx serves it on, when it is on and installed.
    pub fn served_host(&self) -> Option<&str> {
        (self.enabled && !self.path.is_empty()).then_some(self.hostname.as_str())
    }
}

/// A database admin UI run by EnvKit and reverse-proxied at its `.test` host (Electron's
/// AdminUi): `enabled` only when stored as true; an unset or zero port and an empty hostname
/// read as the defaults (pgAdmin 8200 / pgadmin.test, mongo-express 8201 / mongo.test).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AdminUi {
    pub enabled: bool,
    pub port: u16,
    pub hostname: String,
}

impl AdminUi {
    pub fn pgadmin_default() -> Self {
        Self { enabled: false, port: 8200, hostname: "pgadmin.test".into() }
    }
    pub fn mongo_express_default() -> Self {
        Self { enabled: false, port: 8201, hostname: "mongo.test".into() }
    }
    pub fn mercure_default() -> Self {
        Self { enabled: false, port: crate::settings::extra_settings::MERCURE_DEFAULT_PORT, hostname: crate::settings::extra_settings::MERCURE_DEFAULT_HOST.into() }
    }
    /// The hostname the web server proxies, while it is on.
    pub fn served_host(&self) -> Option<&str> {
        self.enabled.then_some(self.hostname.as_str())
    }
}

/// Names that always mean this computer: every web server's default block answers them, so a
/// site that also claimed one would define the address twice (Caddy refuses that outright).
const LOOPBACK_NAMES: &[&str] = &["localhost", "localhost.localdomain", "ip6-localhost", "ip6-loopback"];

/// Why an IP address (not loopback) can't be a site's domain or alias. Users type this
/// computer's LAN address to open a site from a phone
/// ("192.168.1.10 always means this computer", which wasn't even true of every address). A site
/// answers to a hostname; reaching it by address is what the site's LAN port does.
pub fn ip_address_refusal(host: &str) -> String {
    format!("{host} is an IP address, and a site needs a hostname (like shop.test). To open this site by this computer's address from another device, give it a LAN port (Site → Configuration → LAN port).")
}

impl Config {
    /// What a site made from `source` starts with: who may open its share, as saved now (making a
    /// copy takes minutes). Not the address, nor the developer tools that were opened on it.
    pub fn share_protection_of(&self, source: &Site) -> Site {
        let now = self.sites.iter().find(|s| s.name == source.name).unwrap_or(source);
        Site { share_auth: now.share_auth.clone(), share_allowed_mail: now.share_allowed_mail.clone(), ..Default::default() }
    }

    /// The site `input` names: its name, else its address (`blog.test`, what an AI client or a
    /// script often sends), else the name with the TLD taken off (once or twice:
    /// `blog.test.test`, a name saved with the TLD and sent with it again).
    /// None when no site matches.
    pub fn resolve_site_name(&self, input: &str) -> Option<String> {
        let input = input.trim();
        if let Some(s) = self.sites.iter().find(|s| s.name == input) {
            return Some(s.name.clone());
        }
        if let Some(s) = self.sites.iter().find(|s| s.hostname(&self.tld).eq_ignore_ascii_case(input)) {
            return Some(s.name.clone());
        }
        let suffix = format!(".{}", self.tld.to_ascii_lowercase());
        let mut rest = input.to_ascii_lowercase();
        while !self.tld.is_empty() && rest.len() > suffix.len() && rest.ends_with(&suffix) {
            rest.truncate(rest.len() - suffix.len());
            if let Some(s) = self.sites.iter().find(|s| s.name.eq_ignore_ascii_case(&rest)) {
                return Some(s.name.clone());
            }
        }
        None
    }

    /// Why no site may answer to `host` (its domain, an alias, or the name's own `<name>.<tld>`):
    /// it is this computer's own name or address, or the address of a tool EnvKit serves right
    /// now (phpMyAdmin, pgAdmin, mongo-express; as in Electron, only while the tool is on).
    /// Caddy and FrankenPHP refuse a config that defines an address twice, which then fails
    /// every later apply. None = free to use.
    pub fn reserved_host(&self, host: &str) -> Option<String> {
        let h = host.trim().to_lowercase();
        let bare = h.trim_start_matches("*.");
        match bare.parse::<std::net::IpAddr>() {
            Ok(ip) if !ip.is_loopback() => return Some(ip_address_refusal(&h)),
            Ok(_) => return Some(format!("{h} always means this computer. Pick another hostname.")),
            Err(_) if LOOPBACK_NAMES.contains(&bare) => return Some(format!("{h} always means this computer. Pick another hostname.")),
            Err(_) => {}
        }
        if let Some(d) = envkit_helper::reserved_domain(bare) {
            return Some(format!("{h} can't be a site's domain: EnvKit itself needs {d} (updates, downloads, sharing, git), and mapping it to this computer would break them. Pick another hostname."));
        }
        let tools = [(self.phpmyadmin.served_host(), "phpMyAdmin"), (self.pgadmin.served_host(), "pgAdmin"), (self.mongo_express.served_host(), "mongo-express")];
        let tool = tools.iter().find(|(served, _)| served.is_some_and(|t| t.trim().eq_ignore_ascii_case(&h)))?;
        Some(format!("{h} is {}'s address. Pick another hostname.", tool.1))
    }

    /// The site (other than `except`) that answers to `host`, compared without case.
    pub fn host_owner(&self, host: &str, except: Option<&str>) -> Option<&Site> {
        let h = host.trim().to_lowercase();
        self.sites.iter().filter(|s| Some(s.name.as_str()) != except).find(|s| s.hostnames(&self.tld).iter().any(|n| n.trim().to_lowercase() == h))
    }

    /// Every name the hosts file should map to loopback (Electron's collectHostsHostnames): the
    /// sites' (`with_disabled`: a disabled site's too, as a sync keeps them), phpMyAdmin's and the
    /// admin UIs', split by what the privileged helper accepts ([`crate::os::hosts_file::plan`]).
    pub fn hosts_plan(&self, with_disabled: bool) -> crate::os::hosts_file::HostsPlan {
        // A disabled site's real internet names are never mapped, even by a sync that keeps its
        // local names (`with_disabled`): nothing serves them, so the real website would just stop
        // opening on this computer. Its `.test` names stay as before.
        let own = self.site_domains(false);
        // A site's real internet names while "Use on this computer" is off (or the site is
        // disabled): left out entirely, not kept as a skipped name (a kept name keeps its line, so
        // turning the switch off never removed it from the hosts file, 1.0.12-test.1).
        let off: Vec<String> = self
            .sites
            .iter()
            .filter(|s| !s.public_hosts || s.disabled)
            .flat_map(|s| s.public_names(&self.tld))
            .filter(|n| !own.iter().any(|o| o.eq_ignore_ascii_case(n)))
            .collect();
        crate::os::hosts_file::plan_with_domains(
            self.sites
                .iter()
                .filter(|s| with_disabled || !s.disabled)
                .flat_map(|s| s.hosts_names(&self.tld))
                .chain(self.phpmyadmin.served_host().map(str::to_string))
                .chain(self.admin_ui_hosts())
                .filter(|n| !off.iter().any(|o| o.eq_ignore_ascii_case(n.trim().trim_end_matches('.')))),
            &self.tld,
            &own,
        )
    }

    /// The names typed into the sites' own Primary domain and Aliases (Site → Configuration),
    /// wildcards left out: the only public names the hosts file may map (envkit-releases#256),
    /// and only for a site whose `public_hosts` the user turned on.
    pub fn site_domains(&self, with_disabled: bool) -> Vec<String> {
        self.sites
            .iter()
            .filter(|s| (with_disabled || !s.disabled) && s.public_hosts)
            .flat_map(|s| s.domain.iter().chain(&s.aliases))
            .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|h| !h.is_empty() && !h.starts_with("*."))
            .collect()
    }

    /// The admin UIs' hosts that are served (pgAdmin, mongo-express, then the Mercure hub's), for
    /// hosts entries.
    pub fn admin_ui_hosts(&self) -> impl Iterator<Item = String> + '_ {
        [&self.pgadmin, &self.mongo_express].into_iter().filter_map(|u| u.served_host().map(str::to_string)).chain(self.mercure_host())
    }

    /// The `.test` host proxied to the Mercure hub, or None when that vhost is off, Mercure isn't
    /// installed, or an enabled site already serves that name (a project called "mercure" keeps
    /// its own vhost — never shadow a user's site). Electron's mercureProxyHostname.
    pub fn mercure_host(&self) -> Option<String> {
        let host = self.mercure.served_host()?.trim().to_lowercase();
        if host.is_empty() || !host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-') {
            return None;
        }
        let claimed = self.sites.iter().filter(|s| !s.disabled).any(|s| s.hostnames(&self.tld).iter().any(|n| n.trim().to_lowercase() == host));
        (!claimed).then_some(host)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SystemConfig {
    /// Keep a managed block in /etc/hosts in step with the sites (asks for admin rights).
    pub manage_hosts: bool,
    /// `[general] force_https`: redirect plain HTTP to HTTPS for sites without their own choice.
    #[serde(default)]
    pub force_https: bool,
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self { manage_hosts: true, force_https: false }
    }
}

fn saved_marker<S: serde::Serializer>(pw: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    match pw {
        Some(_) => s.serialize_some("(saved)"),
        None => s.serialize_none(),
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            tld: "test".into(),
            ports: Ports::default(),
            sites: vec![],
            system: SystemConfig::default(),
            projects_dir: None,
            extra_project_dirs: vec![],
            php_ports: BTreeMap::new(),
            mysql_instances: Default::default(),
            mysql_root_password: None,
            nginx_options: BTreeMap::new(),
            redis: RedisOptions::default(),
            phpmyadmin: PhpMyAdmin::default(),
            pgadmin: AdminUi::pgadmin_default(),
            mongo_express: AdminUi::mongo_express_default(),
            mercure: AdminUi::mercure_default(),
            php_cgi_workers: BTreeMap::new(),
            frankenphp_extensions: None,
            default_serve_mode: None,
            lan_access: true,
            web_server: "nginx".into(),
            extra_web_servers: vec![],
            services_off: BTreeSet::new(),
            general: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ports {
    pub http: u16,
    pub https: u16,
    pub php_fpm: u16,
    pub redis: u16,
    pub mysql: u16,
    pub postgres: u16,
    pub mailpit_smtp: u16,
    pub mailpit_http: u16,
    pub caddy_http: u16,
    pub caddy_https: u16,
    pub apache_http: u16,
    pub apache_https: u16,
    pub frankenphp_http: u16,
    pub frankenphp_https: u16,
    /// `[services.mongodb] port`: EnvKit's mongod (macOS and Windows) and the Databases page's
    /// MongoDB browser.
    pub mongodb: u16,
    /// `[services.memcached] port` (macOS and Windows run it).
    pub memcached: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self { http: 80, https: 443, php_fpm: 9000, redis: 6379, mysql: 3306, postgres: 5432, mailpit_smtp: 1025, mailpit_http: 8025, caddy_http: 80, caddy_https: 443, apache_http: 80, apache_https: 443, frankenphp_http: 80, frankenphp_https: 443, mongodb: 27017, memcached: 11211 }
    }
}

impl Ports {
    pub const NAMES: &'static [&'static str] = &["http", "https", "php_fpm", "redis", "mysql", "postgres", "mailpit_smtp", "mailpit_http", "caddy_http", "caddy_https", "apache_http", "apache_https", "frankenphp_http", "frankenphp_https", "mongodb", "memcached"];

    pub fn by_name(&self, name: &str) -> Option<u16> {
        match name {
            "http" => Some(self.http),
            "https" => Some(self.https),
            "php_fpm" => Some(self.php_fpm),
            "redis" => Some(self.redis),
            "mysql" => Some(self.mysql),
            "postgres" => Some(self.postgres),
            "mailpit_smtp" => Some(self.mailpit_smtp),
            "mailpit_http" => Some(self.mailpit_http),
            "caddy_http" => Some(self.caddy_http),
            "caddy_https" => Some(self.caddy_https),
            "apache_http" => Some(self.apache_http),
            "apache_https" => Some(self.apache_https),
            "frankenphp_http" => Some(self.frankenphp_http),
            "frankenphp_https" => Some(self.frankenphp_https),
            "mongodb" => Some(self.mongodb),
            "memcached" => Some(self.memcached),
            _ => None,
        }
    }
}

/// Electron's `dev_server` as classic wrote it: `script` is a package.json script NAME (None =
/// defaultDevScript's pick at start: `dev`, else `start`), `runtime` node | bun | deno. Read
/// from a record with no `command` key (this build writes one beside `script`); a turned-off
/// one keeps its port and script for when it is turned on again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ClassicDev {
    pub enabled: bool,
    pub port: Option<u16>,
    pub script: Option<String>,
    pub runtime: Option<String>,
}

/// A dev server with a command line of this build's own, turned off: kept (`{ enabled: false,
/// port, script, command }`) so turning it on again runs the same command.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SavedDev {
    pub port: Option<u16>,
    pub command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Site {
    pub name: String,
    pub root: PathBuf,
    /// Served folder relative to `root` (Laravel's `public`); empty = root itself.
    #[serde(default)]
    pub doc_root: String,
    /// PHP version ("8.2"); None = the default version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub php: Option<String>,
    /// A dev server (Vite, Next.js, Node) on this port is proxied instead of PHP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_port: Option<u16>,
    /// Command EnvKit runs in the project folder for the dev server (`npm run dev`). For a dev
    /// server as classic stores it (`classic_dev`), the script name, `dev` when none is chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// A dev server as classic stores it, kept as classic's (see `ClassicDev`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classic_dev: Option<ClassicDev>,
    /// This build's own dev server, turned off (see `SavedDev`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_dev: Option<SavedDev>,
    /// Electron's `enabled: false`: no vhost, no background processes.
    #[serde(default)]
    pub disabled: bool,
    /// Asleep (Site Sleep): the vhost serves the sleep page, background processes stay off.
    #[serde(default)]
    pub asleep: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asleep_since: Option<String>,
    /// When the site was added to EnvKit (ISO 8601, Electron's `added_at`; Sites → Sort →
    /// Recently added). Older sites have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
    /// "Wake for 1 hour": back to sleep after this time (ISO 8601).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_until: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    /// The Sites page's group title (normalized, see `site_meta`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Site Sleep's "suggest sleeping this site" switch; None = never set (on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep_suggest: Option<bool>,
    /// A custom primary hostname (`shop.example.com`); None = `<name>.<tld>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// Extra hostnames; one may be a single-level wildcard (`*.shop.test`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The user confirmed in the app (Site → Configuration → "Use on this computer") that the
    /// real internet names among `domain` / `aliases` (`shop.com`) open this site here: only then
    /// does the hosts file map them. Off = the names are saved and served, the real website still
    /// opens. Never set by MCP, envkit.json or an import.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public_hosts: bool,
    /// Redirect plain HTTP to HTTPS: Some = this site's choice, None = `[general] force_https`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force_https: Option<bool>,
    /// Raw nginx directives placed in the site's server block (Site → Rewrite rules).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nginx_extra: Option<String>,
    /// URL-rewrite template (laravel, wordpress, static, spa, thinkphp); None = the framework's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite: Option<String>,
    /// Laravel queue workers as Electron stores them (camelCase keys, see `queue_workers`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue_workers: Vec<Value>,
    /// Laravel Reverb as Electron stores it: `{ enabled, port }` (see `reverb`).
    pub reverb: Option<Value>,
    /// The database EnvKit made for a worktree site, `{ engine, port, name }`: the only one ever
    /// dropped with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_database: Option<Value>,
    /// The database Site → Backups includes when the project's own config names none,
    /// `{ engine: "mysql"|"postgres", name }` (see `backup_database`). One the config names wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_database: Option<Value>,
    /// The site's automatic backup (see `backup_schedule`); None = never set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_schedule: Option<Value>,
    /// Laravel Octane as Electron stores it: `{ enabled, port?, server?, workers? }` (see `octane`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub octane: Option<Value>,
    /// The Laravel scheduler switch (`{ "enabled": true }`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduler: Option<Value>,
    /// Custom processes as Electron stores them (see `site_processes`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<Value>,
    /// Environment variables for the commands EnvKit starts for the site (see `command_env`, the
    /// way to read them). Values can be secrets, so `config` (the op, also an MCP tool) leaves
    /// them out; sites.json is written by `site_to_json`.
    #[serde(default, skip_serializing)]
    pub env: BTreeMap<String, String>,
    /// The version EnvKit last wrote into the site's .nvmrc (Electron's node_pin_written), so
    /// "Default" only deletes a .nvmrc EnvKit made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_pin_written: Option<String>,
    /// Electron's stored framework (laravel, wordpress, nextjs, …); None = detected from the files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framework: Option<String>,
    /// Electron's SiteSslConfig as stored (`mode` local | letsencrypt plus ACME bookkeeping).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl: Option<Value>,
    /// Electron's `dev_server.mode`: "dev" | "prod"; None = the global default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serve_mode: Option<String>,
    /// `dev_server.build_script` (default "build"), `start_script` (default "start"),
    /// `output_dir` (a static build folder), `prod_port` (the production server's port).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prod_port: Option<u16>,
    /// Path prefixes the vhost forwards to other local ports (see `proxy_routes`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proxy_routes: Vec<crate::settings::proxy_routes::Route>,
    /// Also serve the site over plain HTTP on these ports, on every IPv4 interface (see `lan`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lan_ports: Vec<u16>,
    /// The site that `http://<this computer's IP>` opens, on the web server's own HTTP port (see
    /// `lan`). One site at most.
    #[serde(default)]
    pub lan_ip: bool,
    /// "Custom config": EnvKit seeds `conf/nginx/custom/<name>.conf` once and the user owns it;
    /// the generated config leaves the site out.
    #[serde(default)]
    pub custom_config: bool,
    /// Custom log files / globs, relative to the site root (see `log_paths`).
    #[serde(default)]
    pub log_paths: Vec<String>,
    /// Browser auto-refresh (see `live_reload`).
    #[serde(default)]
    pub live_reload: Option<crate::sites::live_reload::Setting>,
    /// The Dumps page captures this site's dump()/dd() (see `debug`).
    #[serde(default)]
    pub dumps: bool,
    /// FrankenPHP worker mode (`{enabled, file?, num?}`, see `frankenphp_worker`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frankenphp_worker: Option<Value>,
    /// What an envkit.json Apply created or adopted (`{queue_workers?, processes?, aliases?}`,
    /// Electron's project_config_managed, see `project_plan`): only these are ever offered for
    /// removal when the file drops them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_config_managed: Option<Value>,
    /// The envkit.net subdomain this site is shared under (`<share_subdomain>.envkit.net`):
    /// its vhost answers for that name with a block of its own (see `share_render`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_subdomain: Option<String>,
    /// The share's login (`{user, password, apr1, bcrypt}`, see `share_auth`): only the share
    /// host's block asks for it; the `.test` host stays open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_auth: Option<Value>,
    /// A live Cloudflare quick tunnel's hostname (Electron's `share_quick_host`): a runtime
    /// overlay from the running tunnels (`ConfigStore::set_ephemeral_hosts`), never saved.
    #[serde(skip)]
    pub share_quick_host: Option<String>,
    /// A live Your own domain share's hostname (`share_own_host`), the same overlay.
    #[serde(skip)]
    pub share_own_host: Option<String>,
    /// What visitors of a share may open all the same: ids of `share_tools`, "vite" (the dev
    /// server), "debug". An id this build doesn't know is kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub share_allow: Vec<String>,
    /// The only email addresses a share lets in (`a@b.co`, `*@b.co`); empty = everybody.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub share_allowed_mail: Vec<String>,
    /// Added by auto-park and not started yet (set only there).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_started: bool,
    /// Why this folder is not served (`site_root`): worked out for each render, never stored.
    #[serde(skip)]
    pub refused: Option<String>,
    /// Goes back to sleep when `wake_until` has passed (written with it, see `resleep`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resleep: bool,
}

impl Site {
    /// Electron's effectiveHostname: the custom domain, else `<slug of the name>.<tld>`
    /// ([`site_host_slug`]: a classic site called `my_app` answers on `myapp.test`, #215).
    pub fn hostname(&self, tld: &str) -> String {
        match &self.domain {
            Some(d) if !d.trim().is_empty() => d.trim().to_lowercase(),
            _ => format!("{}.{}", site_host_slug(&self.name), tld).to_lowercase(),
        }
    }
    /// recordHostnames: the primary hostname and every alias.
    pub fn hostnames(&self, tld: &str) -> Vec<String> {
        let mut out = vec![self.hostname(tld)];
        for a in &self.aliases {
            if !out.contains(a) {
                out.push(a.clone());
            }
        }
        out
    }
    /// The real internet names among the primary domain and aliases (`shop.com`): the ones that
    /// would hide the real website on this computer once mapped. Local names (the site TLD,
    /// .test, .localhost, …), wildcards and share hosts are not among them.
    pub fn public_names(&self, tld: &str) -> Vec<String> {
        let own: Vec<String> = self.domain.iter().chain(&self.aliases).filter(|h| !h.trim().starts_with("*.")).cloned().collect();
        crate::os::hosts_file::plan_with_domains(own.clone(), tld, &own).domains
    }
    /// The names the site's local certificate may carry from its Primary domain and aliases:
    /// never a domain EnvKit itself needs, and a real internet name only once the user confirmed
    /// it for this site (`public_hosts`). An unconfirmed `github.com` from a cloned envkit.json
    /// would otherwise get a leaf a browser trusts under a CA without name constraints (one the
    /// Electron app made). The primary name falls back to the site's own `<name>.<tld>`.
    pub fn cert_names(&self, tld: &str) -> (String, Vec<String>) {
        let ok = |n: &str| match crate::os::hosts_file::classify_host(n, tld) {
            crate::os::hosts_file::HostKind::Reserved => false,
            crate::os::hosts_file::HostKind::Public => self.public_hosts,
            _ => true,
        };
        let primary = self.hostname(tld);
        let primary = if ok(&primary) { primary } else { format!("{}.{}", site_host_slug(&self.name), tld).to_lowercase() };
        (primary, self.aliases.iter().filter(|a| ok(a)).cloned().collect())
    }
    /// siteForcesHttps: the site's own choice, else the global default.
    pub fn forces_https(&self, global: bool) -> bool {
        self.force_https.unwrap_or(global)
    }
    /// The names the hosts file needs: a wildcard can't be written there.
    pub fn hosts_names(&self, tld: &str) -> Vec<String> {
        let mut out: Vec<String> = self.hostnames(tld).into_iter().filter(|h| !h.starts_with("*.")).collect();
        // collectHostsHostnames: the share host points at loopback too, so the share URL opened
        // on this machine never goes out to Cloudflare and back.
        if let Some(sub) = self.share_subdomain.as_deref().filter(|s| !s.is_empty()) {
            out.push(crate::sharing::share::share_hostname(sub));
        }
        out
    }
    /// Electron's `record.framework ?? detectFramework(root)`: a proxy site without a command is
    /// 'proxy', a dev-server site a Node framework.
    pub fn framework(&self) -> String {
        if let Some(f) = &self.framework {
            return f.clone();
        }
        if self.command.is_none() && self.proxy_port.is_some() {
            return "proxy".into();
        }
        let detected = crate::sites::framework::detect(&self.root);
        // Classic's framework is the stored one or the detected one, never forced by its dev
        // server: it keeps `dev_server` on a site switched away from Node.
        if self.classic_dev.is_some() {
            return detected.into();
        }
        if self.command.is_some() && !crate::sites::framework::NODE_FRAMEWORKS.contains(&detected) {
            return "node".into();
        }
        detected.into()
    }
    /// The port the site's dev server answers on, when it runs one. Classic's shouldRunDevServer:
    /// a dev server classic stored runs (and is proxied) only on a Node framework site with a
    /// package.json; a site switched to PHP or static keeps its `dev_server` but is served as such.
    pub fn dev_server_port(&self) -> Option<u16> {
        let port = self.proxy_port.filter(|_| self.command.is_some())?;
        if self.classic_dev.is_some() && !(crate::sites::framework::NODE_FRAMEWORKS.contains(&self.framework().as_str()) && self.root.join("package.json").is_file()) {
            return None;
        }
        Some(port)
    }
    /// The port the vhost forwards to: a running dev server's, or a proxy site's.
    pub fn upstream_port(&self) -> Option<u16> {
        if self.command.is_some() {
            self.dev_server_port()
        } else {
            self.proxy_port
        }
    }
    /// siteLaravelAppDir: where artisan lives (a `core/` folder next to the doc root, or the root).
    pub fn app_dir(&self) -> PathBuf {
        let doc = (!self.doc_root.is_empty()).then(|| self.served_dir());
        crate::sites::framework::site_app_dir(&self.framework(), &self.root, doc.as_deref())
    }
    /// isLaravelSite: the framework says laravel and artisan is in the app folder.
    pub fn is_laravel(&self) -> bool {
        self.framework() == "laravel" && self.app_dir().join("artisan").is_file()
    }
    pub fn scheduler_enabled(&self) -> bool {
        self.scheduler.as_ref().is_some_and(|s| s["enabled"] == true)
    }
    /// A stored doc_root is served as given (a missing folder 404s rather than exposing the
    /// project root). Without one the folder is picked the way classic does on every render:
    /// classic never stores it, so every site carried over from classic has an empty doc_root,
    /// and serving the root gave a 403 on every Laravel site.
    pub fn served_dir(&self) -> PathBuf {
        let custom = self.doc_root.trim();
        if custom.is_empty() {
            return resolve_doc_root(&self.root, &self.framework());
        }
        let p = Path::new(custom);
        if p.is_absolute() { p.to_path_buf() } else { self.root.join(p) }
    }
}

/// A package.json script name as classic stores one (`dev`, `start:local`): what an older build's
/// one-word command line (`./serve.sh`, `bin/dev`) is not.
pub fn is_script_name(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(['.', '-']) && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '.' | '_' | '-'))
}

/// Electron's defaultDevScript for a site with no script chosen: `dev`, else `start`, else `dev`.
pub fn classic_dev_script(root: &Path) -> &'static str {
    let scripts = crate::sites::site_scripts::read_package_scripts(root).scripts;
    let has = |n: &str| scripts.iter().any(|(k, _)| k == n);
    if !has("dev") && has("start") { "start" } else { "dev" }
}

/// create-react-app's public/index.html: a template its build fills (`%PUBLIC_URL%`).
fn is_bundler_template(index: &Path) -> bool {
    std::fs::read_to_string(index).is_ok_and(|t| t.contains("%PUBLIC_URL%"))
}

/// resolveDocRoot (sites.ts): the served folder of a site with no usable doc_root.
pub fn resolve_doc_root(root: &Path, framework: &str) -> PathBuf {
    let public = root.join("public");
    // Roots Bedrock: WordPress served from web/.
    if framework == "wordpress" && !root.join("wp-config.php").exists() && root.join("web").join("wp-config.php").exists() {
        return root.join("web");
    }
    if framework == "laravel" || framework == "wordpress" {
        if public.is_dir() {
            return public;
        }
        if framework == "laravel" && !root.join("artisan").exists() {
            if let Some(sub) = crate::sites::framework::subfolder_laravel_docroot(root) {
                return sub;
            }
        }
    } else if public.join("index.php").is_file() {
        return public;
    } else if public.join("index.html").is_file() && !["index.html", "index.htm", "index.php"].iter().any(|i| root.join(i).is_file()) && !is_bundler_template(&public.join("index.html")) {
        // A static or Node site laid out the Herd/Valet way (BasicWithPublicValetDriver): the
        // pages live in public/ and the root has no index, so serving the root could only
        // answer 403 "directory index … is forbidden" (#202). A root with its own index wins
        // (a build that writes one is then served from the root, as before this fallback).
        // create-react-app's public/index.html is a template, not a page: left alone.
        return public;
    }
    root.to_path_buf()
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("read {0}: {1}")]
    Read(PathBuf, std::io::Error),
    #[error("write {0}: {1}")]
    Write(PathBuf, std::io::Error),
    #[error("invalid site name {0:?}: use letters, digits, dots, hyphens and underscores")]
    BadSiteName(String),
    #[error("a site named {0:?} already exists")]
    SiteExists(String),
    #[error("no site named {0:?}")]
    NoSuchSite(String),
    #[error("folder {0} does not exist")]
    NoFolder(PathBuf),
    #[error("{0}")]
    Invalid(String),
}

/// The characters Electron's safeSiteName keeps (`[\w.-]`, case kept: `shopToGo`, `app.demo`
/// and `App` are sites there; the hostname is derived lowercase). It also becomes a folder name,
/// so it never starts with a dot or a hyphen and is never `.`/`..`. Called for NEW sites only
/// (a stored site is never re-checked), so it also refuses a leading `_`: those names are the
/// certificates and log folders of EnvKit's own vhosts (`_localhost`, `_share-fallback`,
/// `_phpmyadmin`, `_pgadmin`), which such a site would overwrite.
pub fn validate_site_name(name: &str) -> Result<(), ConfigError> {
    let ok = !name.is_empty()
        && name.len() <= 63
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !name.starts_with(['-', '.', '_'])
        && !name.ends_with(['-', '.']);
    if ok {
        Ok(())
    } else {
        Err(ConfigError::BadSiteName(name.to_string()))
    }
}

/// Electron's siteHostSlug (shared/site-hostname.ts), the label a site's name becomes in its
/// hostname: lower case, whitespace runs to `-`, every other character outside `[a-z0-9.-]`
/// dropped (so `_` goes: `my_app` → `myapp`), then per dot-separated label repeated hyphens
/// collapsed, leading/trailing ones trimmed and empty labels removed; nothing left → `site`.
/// The hostname is derived from the name on every load and never stored, so this must match the
/// Electron app byte for byte: a different name drops the classic site's hosts line on the next
/// sync and moves the site to another URL (#215).
pub fn site_host_slug(name: &str) -> String {
    let mut flat = String::new();
    let mut in_space = false;
    for c in name.trim().to_lowercase().chars() {
        if c.is_whitespace() {
            if !in_space {
                flat.push('-');
            }
            in_space = true;
            continue;
        }
        in_space = false;
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' {
            flat.push(c);
        }
    }
    let labels: Vec<String> = flat
        .split('.')
        .map(|l| {
            let mut out = String::new();
            for c in l.chars() {
                if !(c == '-' && out.ends_with('-')) {
                    out.push(c);
                }
            }
            out.trim_matches('-').to_string()
        })
        .filter(|l| !l.is_empty())
        .collect();
    if labels.is_empty() { "site".into() } else { labels.join(".") }
}

/// Electron's safeSiteName: the name with every character outside `[\w.-]` dropped, else the
/// folder's name the same way, else `site`. What is left at the ends goes too when a site name
/// can't start or end with it: a folder named `متجر-be` came out as `-be` and was refused.
pub fn safe_site_name(raw: &str, root: &Path) -> String {
    let keep = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')).collect::<String>().trim_start_matches(['-', '.', '_']).trim_end_matches(['-', '.']).to_string();
    let name = keep(raw.trim());
    if !name.is_empty() {
        return name;
    }
    let base = keep(&root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    if base.is_empty() { "site".into() } else { base }
}

/// sites.json as Electron's `JSON.stringify(sites, null, 2)` writes it: same layout, no trailing
/// newline. Its Extra directives and share passwords are the user's only.
fn save_sites(path: &Path, sites: &[Value]) -> Result<(), ConfigError> {
    let failed = |e| ConfigError::Write(path.to_path_buf(), e);
    let text = serde_json::to_string_pretty(sites).map_err(|e| failed(std::io::Error::other(e)))?;
    write_atomic_mode(path, text.as_bytes(), crate::base::atomic::USER_ONLY).map_err(failed)
}

/// The two files as read, so a save can change only what the engine changed.
struct Files {
    doc: DocumentMut,
    /// Each entry of sites.json in file order; entries without a string name and root
    /// (which Electron skips) are kept as they are.
    sites: Vec<Value>,
}

pub struct ConfigStore {
    path: PathBuf,
    sites_path: PathBuf,
    older: bool,
    current: Mutex<(Config, Files)>,
    /// The hostnames of the live ephemeral shares (quick tunnels, Your own domain) by site:
    /// put on each `get()`, never written to sites.json (share-split.ts withEphemeralShareHosts).
    ephemeral: Mutex<std::collections::HashMap<String, String>>,
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// The text of config.toml or sites.json, whatever an editor saved it as: UTF-8, or UTF-16 with or
/// without its mark (Notepad's "Unicode", PowerShell's `>`). None: neither.
fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let (units, odd) = rest.as_chunks::<2>();
        odd.is_empty().then(|| String::from_utf16(&units.iter().map(|u| unit(*u)).collect::<Vec<_>>()).ok()).flatten()
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [a, 0, b, 0, ..] if *a != 0 && *b != 0 => utf16(bytes, u16::from_le_bytes),
        [0, a, 0, b, ..] if *a != 0 && *b != 0 => utf16(bytes, u16::from_be_bytes),
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

/// [`decode`]d; one in UTF-16 is saved as UTF-8, which everything else that reads it expects. One
/// that can't be read as text is damaged like any other.
fn read_text(path: &Path) -> std::io::Result<String> {
    let bytes = std::fs::read(path)?;
    let Some(text) = decode(&bytes) else {
        crate::base::atomic::set_aside(path, "not a text file in UTF-8 or UTF-16");
        return Err(std::io::ErrorKind::NotFound.into());
    };
    if text.as_bytes() != bytes {
        tracing::warn!("{} was saved in UTF-16; saving it in UTF-8", path.display());
        if let Err(e) = write_atomic_mode(path, text.as_bytes(), crate::base::atomic::USER_ONLY) {
            tracing::warn!("{}: {e}", path.display());
        }
    }
    Ok(text)
}

/// Whether the config at `path` is a whole one from a version without the AI access switch: it
/// parses, `[general]` has something in it, and `mcp_enabled` is nowhere in the text. No when there
/// is no such file, and when a damaged one was moved aside here before (what it said is unknown).
fn by_older_version(path: &Path) -> bool {
    let Some(text) = std::fs::read(path).ok().and_then(|b| decode(&b)) else { return false };
    let whole = !text.contains("mcp_enabled") && strip_bom(&text).parse::<DocumentMut>().is_ok_and(|doc| doc.get("general").and_then(Item::as_table_like).is_some_and(|t| !t.is_empty()));
    let aside = format!("{}.corrupt-", path.file_name().unwrap_or_default().to_string_lossy());
    whole && path.parent().and_then(|dir| std::fs::read_dir(dir).ok()).is_some_and(|mut list| list.all(|e| e.is_ok_and(|e| !e.file_name().to_string_lossy().starts_with(&aside))))
}

fn read_doc(path: &Path) -> Result<DocumentMut, ConfigError> {
    match read_text(path) {
        Ok(text) => match strip_bom(&text).parse::<DocumentMut>() {
            Ok(doc) => Ok(doc),
            Err(e) => {
                crate::base::atomic::set_aside(path, &e.to_string());
                Ok(DocumentMut::new())
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(e) => Err(ConfigError::Read(path.into(), e)),
    }
}

fn read_sites(path: &Path) -> Result<Vec<Value>, ConfigError> {
    match read_text(path) {
        Ok(text) => match serde_json::from_str::<Value>(strip_bom(&text)) {
            Ok(Value::Array(list)) => Ok(list),
            Ok(_) | Err(_) => {
                // Electron reads this as no sites and overwrites it on the next save;
                // keeping a copy first loses nothing.
                crate::base::atomic::set_aside(path, "not a JSON array");
                Ok(vec![])
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(ConfigError::Read(path.into(), e)),
    }
}

/// Sites imported by 1.0.15 have a folder that starts with `\\?\`, which many programs don't take
/// (`winpath::plain`). True when one was changed.
fn plain_site_paths(sites: &mut [Value]) -> bool {
    let mut changed = false;
    for site in sites {
        for key in ["root", "doc_root"] {
            let Some(old) = site.get(key).and_then(Value::as_str).filter(|p| p.starts_with(r"\\?\")) else { continue };
            let new = crate::base::winpath::plain(Path::new(old)).to_string_lossy().into_owned();
            if new != old {
                site[key] = Value::String(new);
                changed = true;
            }
        }
    }
    changed
}

/// `doc[a][b]...` without creating anything.
fn get<'a>(doc: &'a DocumentMut, keys: &[&str]) -> Option<&'a Item> {
    let mut it = doc.as_item();
    for k in keys {
        it = it.get(k)?;
    }
    Some(it)
}

fn get_str(doc: &DocumentMut, keys: &[&str]) -> Option<String> {
    get(doc, keys).and_then(Item::as_str).map(str::to_string)
}

fn get_bool(doc: &DocumentMut, keys: &[&str]) -> Option<bool> {
    get(doc, keys).and_then(Item::as_bool)
}

/// A stored port outside 1-65535 is replaced by the default in memory only (Electron's
/// coerceStoredPorts: a build once saved 80443); the file changes on the next save of that key.
fn get_port(doc: &DocumentMut, keys: &[&str], default: u16) -> u16 {
    match get(doc, keys).and_then(Item::as_integer) {
        Some(v) if (1..=65535).contains(&v) => v as u16,
        Some(v) => {
            tracing::warn!("{} = {v} is not a valid port (1-65535); using {default}", keys.join("."));
            default
        }
        None => default,
    }
}

/// The sections each `Ports` field lives in, as Electron's Settings → Ports writes them.
/// http/https follow the nginx section: this build serves through nginx.
const PORT_KEYS: &[(&str, &[&str])] = &[
    ("http", &["services", "nginx", "port"]),
    ("https", &["services", "nginx", "ssl_port"]),
    ("php_fpm", &["services", "php", "port"]),
    ("redis", &["services", "redis", "port"]),
    ("mysql", &["services", "mysql", "port"]),
    ("postgres", &["services", "postgres", "port"]),
    ("mailpit_smtp", &["services", "mailpit", "port"]),
    ("mailpit_http", &["services", "mailpit", "ui_port"]),
    ("caddy_http", &["services", "caddy", "port"]),
    ("caddy_https", &["services", "caddy", "ssl_port"]),
    ("apache_http", &["services", "apache", "port"]),
    ("apache_https", &["services", "apache", "ssl_port"]),
    ("frankenphp_http", &["services", "frankenphp", "port"]),
    ("frankenphp_https", &["services", "frankenphp", "ssl_port"]),
    ("mongodb", &["services", "mongodb", "port"]),
    ("memcached", &["services", "memcached", "port"]),
];

pub fn set_port(ports: &mut Ports, name: &str, v: u16) {
    match name {
        "http" => ports.http = v,
        "https" => ports.https = v,
        "php_fpm" => ports.php_fpm = v,
        "redis" => ports.redis = v,
        "mysql" => ports.mysql = v,
        "postgres" => ports.postgres = v,
        "mailpit_smtp" => ports.mailpit_smtp = v,
        "mailpit_http" => ports.mailpit_http = v,
        "caddy_http" => ports.caddy_http = v,
        "caddy_https" => ports.caddy_https = v,
        "apache_http" => ports.apache_http = v,
        "apache_https" => ports.apache_https = v,
        "frankenphp_http" => ports.frankenphp_http = v,
        "frankenphp_https" => ports.frankenphp_https = v,
        "mongodb" => ports.mongodb = v,
        "memcached" => ports.memcached = v,
        _ => {}
    }
}

pub(crate) fn site_from_json(v: &Value) -> Option<Site> {
    let o = v.as_object()?;
    let name = o.get("name")?.as_str()?.to_string();
    let root = PathBuf::from(o.get("root")?.as_str()?);
    let text = |k: &str| o.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let texts = |k: &str| o.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let dev = o.get("dev_server").and_then(Value::as_object);
    // Electron runs the dev server only while `enabled` is true (shouldRunDevServer); a turned-off
    // one keeps its port and script for later and is neither run nor proxied.
    let dev_on = dev.and_then(|d| d.get("enabled")).and_then(Value::as_bool) == Some(true);
    let dev_port = dev.filter(|_| dev_on).and_then(|d| d.get("port")).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok());
    let proxy = o.get("proxy_port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok());
    // This build writes its command line twice, as `command` and `script` (which classic reads);
    // the record is this build's only while the two still agree: classic keeps an unknown key
    // when it merges a patch, so a script changed in classic leaves a stale `command` behind.
    // Otherwise the record is classic's when `script` is a script name or absent (picked at
    // launch, never here, so a parse doesn't depend on package.json), and an older build's
    // command line when it isn't one (`npm run dev`, `./serve.sh`, `bin/dev`).
    let script = dev.and_then(|d| d.get("script")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let own = dev.and_then(|d| d.get("command")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).filter(|c| script.as_deref() == Some(c.as_str()));
    let classic_dev = (dev.is_some() && own.is_none() && script.as_deref().is_none_or(is_script_name)).then(|| ClassicDev {
        enabled: dev_on,
        port: dev.and_then(|d| d.get("port")).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()),
        script: script.clone(),
        runtime: dev.and_then(|d| d.get("runtime")).and_then(Value::as_str).filter(|r| matches!(*r, "bun" | "deno")).map(str::to_string),
    });
    let command = dev_port.and_then(|_| match &classic_dev {
        Some(c) => Some(c.script.clone().unwrap_or_else(|| "dev".into())),
        None => own.clone().or_else(|| script.clone()),
    });
    Some(Site {
        name,
        root,
        doc_root: text("doc_root").unwrap_or_default(),
        php: text("php_version"),
        proxy_port: if command.is_some() { dev_port } else { proxy },
        command,
        saved_dev: own.clone().filter(|_| dev.is_some() && !dev_on).map(|command| SavedDev { port: dev.and_then(|d| d.get("port")).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()), command }),
        classic_dev,
        disabled: o.get("enabled").and_then(Value::as_bool) == Some(false),
        asleep: o.get("asleep").and_then(Value::as_bool) == Some(true),
        asleep_since: text("asleep_since"),
        added_at: text("added_at"),
        wake_until: text("wake_until"),
        favorite: o.get("favorite").and_then(Value::as_bool) == Some(true),
        group: text("group"),
        notes: text("notes"),
        sleep_suggest: o.get("sleep_suggest").and_then(Value::as_bool),
        domain: text("domain").map(|d| d.trim().to_lowercase()).filter(|d| !d.is_empty()),
        force_https: o.get("force_https").and_then(Value::as_bool),
        public_hosts: o.get("public_hosts").and_then(Value::as_bool) == Some(true),
        rewrite: text("rewrite"),
        ssl: o.get("ssl").filter(|v| v.is_object()).cloned(),
        framework: text("framework"),
        queue_workers: o.get("queue_workers").and_then(Value::as_array).cloned().unwrap_or_default(),
        reverb: o.get("reverb").filter(|v| v.is_object()).cloned(),
        octane: o.get("octane").filter(|v| v.is_object()).cloned(),
        own_database: o.get("own_database").filter(|v| v.is_object()).cloned(),
        backup_database: o.get("backup_database").filter(|v| v.is_object()).cloned(),
        backup_schedule: o.get("backup_schedule").filter(|v| v.is_object()).cloned(),
        scheduler: o.get("scheduler").filter(|v| v.is_object()).cloned(),
        processes: o.get("processes").and_then(Value::as_array).cloned().unwrap_or_default(),
        env: o.get("env").and_then(Value::as_object).map(|e| e.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default(),
        node_pin_written: text("node_pin_written"),
        serve_mode: dev.and_then(|d| d.get("mode")).and_then(Value::as_str).filter(|m| *m == "dev" || *m == "prod").map(str::to_string),
        build_script: dev.and_then(|d| d.get("build_script")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string),
        start_script: dev.and_then(|d| d.get("start_script")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string),
        output_dir: dev.and_then(|d| d.get("output_dir")).and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string),
        prod_port: dev.and_then(|d| d.get("prod_port")).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()),
        proxy_routes: crate::settings::proxy_routes::from_config(o.get("proxy_routes")),
        custom_config: o.get("custom_config").and_then(Value::as_bool) == Some(true),
        log_paths: crate::settings::log_paths::valid_list(o.get("log_paths")),
        live_reload: o.get("live_reload").filter(|v| v.is_object()).and_then(|v| serde_json::from_value(v.clone()).ok()),
        dumps: o.get("dumps").and_then(Value::as_bool) == Some(true),
        frankenphp_worker: o.get("frankenphp_worker").filter(|v| v.is_object()).cloned(),
        project_config_managed: o.get("project_config_managed").filter(|v| v.is_object()).cloned(),
        share_subdomain: text("share_subdomain"),
        // Kept as stored (a malformed one too, so a save never drops it); only a login with its
        // user, password and apr1 hash renders (sites-registry.ts shareAuthForRender).
        // Kept whatever it is: a login that is no login closes the share, none opens it.
        share_auth: o.get("share_auth").filter(|a| !matches!(a, Value::Null | Value::Bool(false))).cloned(),
        share_quick_host: None,
        share_own_host: None,
        share_allow: texts("share_allow"),
        // A list that can't be read (edited by hand) is kept as one bad address, which refuses the
        // share: read as empty, it would let everybody in.
        share_allowed_mail: match (texts("share_allowed_mail"), o.get("share_allowed_mail")) {
            (list, Some(v)) if list.is_empty() && !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty()) => vec![v.to_string()],
            (list, _) => list,
        },
        not_started: o.get("not_started").and_then(Value::as_bool) == Some(true),
        resleep: o.get("resleep").and_then(Value::as_bool) == Some(true),
        lan_ports: crate::settings::lan::stored_ports(o.get("lan_port"), o.get("lan_ports")),
        lan_ip: o.get("lan_ip").and_then(Value::as_bool) == Some(true),
        nginx_extra: o.get("nginx_extra").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string),
        aliases: crate::settings::site_meta::normalize_aliases(o.get("aliases").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>()).unwrap_or_default()),
        refused: None,
    })
}

/// A site as Electron's sites.json stores it (RegisteredSite).
pub(crate) fn site_to_json(site: &Site) -> Value {
    let mut entry = Map::new();
    site_into_json(site, &mut entry);
    Value::Object(entry)
}

/// Writes the modelled fields of `site` into `entry`, leaving every other field alone.
fn site_into_json(site: &Site, entry: &mut Map<String, Value>) {
    let set = |entry: &mut Map<String, Value>, k: &str, v: Option<Value>| match v {
        Some(v) => {
            entry.insert(k.into(), v);
        }
        None => {
            entry.remove(k);
        }
    };
    if site_from_json(&Value::Object(entry.clone())).as_ref() == Some(site) {
        return; // nothing modelled changed: keep the entry byte for byte
    }
    entry.insert("name".into(), Value::from(site.name.clone()));
    entry.insert("root".into(), Value::from(site.root.to_string_lossy().into_owned()));
    set(entry, "doc_root", (!site.doc_root.is_empty()).then(|| Value::from(site.doc_root.clone())));
    set(entry, "php_version", site.php.clone().map(Value::from));
    // Written the way Electron's updateRegisteredSite leaves them: a flag that was there stays
    // (true/false, null for a cleared time); one never set isn't added for its default.
    let keep = |entry: &mut Map<String, Value>, k: &str, v: Value, default: bool| {
        if !default || entry.contains_key(k) {
            entry.insert(k.into(), v);
        }
    };
    keep(entry, "enabled", Value::Bool(!site.disabled), !site.disabled);
    keep(entry, "asleep", Value::Bool(site.asleep), !site.asleep);
    keep(entry, "asleep_since", site.asleep_since.clone().map(Value::from).unwrap_or(Value::Null), site.asleep_since.is_none());
    keep(entry, "favorite", Value::Bool(site.favorite), !site.favorite);
    set(entry, "group", site.group.clone().map(Value::from));
    set(entry, "added_at", site.added_at.clone().map(Value::from));
    set(entry, "notes", site.notes.clone().map(Value::from));
    set(entry, "node_pin_written", site.node_pin_written.clone().map(Value::from));
    if let Some(on) = site.sleep_suggest {
        entry.insert("sleep_suggest".into(), Value::Bool(on));
    }
    set(entry, "domain", site.domain.clone().map(Value::from));
    keep(entry, "public_hosts", Value::Bool(site.public_hosts), !site.public_hosts);
    set(entry, "force_https", site.force_https.map(Value::Bool));
    set(entry, "rewrite", site.rewrite.clone().map(Value::from));
    set(entry, "ssl", site.ssl.clone());
    set(entry, "framework", site.framework.clone().map(Value::from));
    set(entry, "scheduler", site.scheduler.clone());
    set(entry, "nginx_extra", site.nginx_extra.clone().map(Value::from));
    // The first port under the key older versions read, so going back keeps that one; the whole
    // list next to it only when there is more than one (`lan::stored_ports`).
    set(entry, "lan_port", site.lan_ports.first().copied().map(Value::from));
    set(entry, "lan_ports", (site.lan_ports.len() > 1).then(|| Value::from(site.lan_ports.clone())));
    set(entry, "lan_ip", site.lan_ip.then_some(Value::Bool(true)));
    keep(entry, "custom_config", Value::Bool(site.custom_config), !site.custom_config);
    keep(entry, "dumps", Value::Bool(site.dumps), !site.dumps);
    set(entry, "frankenphp_worker", site.frankenphp_worker.clone());
    set(entry, "project_config_managed", site.project_config_managed.clone());
    set(entry, "share_subdomain", site.share_subdomain.clone().map(Value::from));
    set(entry, "share_auth", site.share_auth.clone());
    // `set`, not `keep`: these keys go away again at their defaults.
    set(entry, "share_allow", (!site.share_allow.is_empty()).then(|| Value::from(site.share_allow.clone())));
    set(entry, "share_allowed_mail", (!site.share_allowed_mail.is_empty()).then(|| Value::from(site.share_allowed_mail.clone())));
    set(entry, "not_started", site.not_started.then_some(Value::Bool(true)));
    set(entry, "resleep", site.resleep.then_some(Value::Bool(true)));
    // Electron's mergeSitePatch deletes the key for an empty list.
    set(entry, "proxy_routes", (!site.proxy_routes.is_empty()).then(|| Value::from(site.proxy_routes.iter().map(|r| r.to_json()).collect::<Vec<_>>())));
    set(entry, "live_reload", site.live_reload.as_ref().and_then(|l| serde_json::to_value(l).ok()));
    set(entry, "log_paths", (!site.log_paths.is_empty()).then(|| Value::from(site.log_paths.clone())));
    keep(entry, "aliases", Value::from(site.aliases.clone()), site.aliases.is_empty());
    keep(entry, "queue_workers", Value::from(site.queue_workers.clone()), site.queue_workers.is_empty());
    set(entry, "reverb", site.reverb.clone());
    set(entry, "octane", site.octane.clone());
    set(entry, "own_database", site.own_database.clone());
    set(entry, "backup_database", site.backup_database.clone());
    set(entry, "backup_schedule", site.backup_schedule.clone());
    keep(entry, "processes", Value::from(site.processes.clone()), site.processes.is_empty());
    set(entry, "env", (!site.env.is_empty()).then(|| Value::from_iter(site.env.clone())));
    keep(entry, "wake_until", site.wake_until.clone().map(Value::from).unwrap_or(Value::Null), site.wake_until.is_none());
    // A dev server in classic's shape (`{ enabled, port, script?, runtime? }`, no `command`), from a
    // value in place so an unchanged record keeps its bytes and key order.
    let write_classic = |entry: &mut Map<String, Value>, cd: &ClassicDev, port: Option<u16>| {
        let dev = entry.entry("dev_server").or_insert_with(|| Value::Object(Map::new()));
        if !dev.is_object() {
            *dev = Value::Object(Map::new());
        }
        if let Some(d) = dev.as_object_mut() {
            d.insert("enabled".into(), Value::Bool(cd.enabled));
            d.remove("command");
            for (k, v) in [("port", port.map(Value::from)), ("script", cd.script.clone().map(Value::from)), ("runtime", cd.runtime.clone().map(Value::from))] {
                match v {
                    Some(v) => d.insert(k.into(), v),
                    None => d.remove(k),
                };
            }
        }
    };
    match (&site.command, site.proxy_port) {
        // Classic's dev server (as read, or set through Site → Run, Electron's patch): its record
        // stays classic's.
        (Some(_), port) if site.classic_dev.as_ref().is_some_and(|c| c.enabled) => {
            if let Some(cd) = &site.classic_dev {
                write_classic(entry, cd, port);
            }
            entry.remove("proxy_port");
        }
        // A dev server EnvKit runs: Electron keeps it under dev_server.
        (Some(cmd), port) => {
            let dev = entry.entry("dev_server").or_insert_with(|| Value::Object(Map::new()));
            if !dev.is_object() {
                *dev = Value::Object(Map::new());
            }
            if let Some(d) = dev.as_object_mut() {
                d.insert("enabled".into(), Value::Bool(true));
                d.insert("script".into(), Value::from(cmd.clone()));
                // Marks a command line (classic would read `script` as a script name; it runs
                // these by their name all the same).
                d.insert("command".into(), Value::from(cmd.clone()));
                match port {
                    Some(p) => d.insert("port".into(), Value::from(p)),
                    None => d.remove("port"),
                };
            }
            entry.remove("proxy_port");
        }
        // Forwarded to a port something else serves: Electron's proxy site.
        (None, Some(p)) => {
            entry.insert("proxy_port".into(), Value::from(p));
            // Electron serves proxy_port only for its 'proxy' framework.
            entry.entry("framework").or_insert_with(|| Value::from("proxy"));
            entry.remove("dev_server");
        }
        (None, None) => {
            entry.remove("proxy_port");
            match (site.classic_dev.as_ref().filter(|c| !c.enabled), site.saved_dev.as_ref()) {
                // Turned off the way classic keeps it: port, script and runtime saved for later.
                (Some(cd), _) => write_classic(entry, cd, cd.port),
                // This build's own command line, turned off: kept the same way, `command` beside
                // `script` so it reads back as this build's.
                (None, Some(sd)) => {
                    let dev = entry.entry("dev_server").or_insert_with(|| Value::Object(Map::new()));
                    if !dev.is_object() {
                        *dev = Value::Object(Map::new());
                    }
                    if let Some(d) = dev.as_object_mut() {
                        d.insert("enabled".into(), Value::Bool(false));
                        d.insert("script".into(), Value::from(sd.command.clone()));
                        d.insert("command".into(), Value::from(sd.command.clone()));
                        d.remove("runtime");
                        match sd.port {
                            Some(p) => d.insert("port".into(), Value::from(p)),
                            None => d.remove("port"),
                        };
                    }
                }
                // Any other turned-off record (an older build's command line) stays as it is.
                (None, None) if entry.get("dev_server").and_then(|d| d.get("enabled")) == Some(&Value::Bool(false)) => {}
                (None, None) => {
                    entry.remove("dev_server");
                }
            }
        }
    }
    // Production serving lives in dev_server too (a site without a dev command may still have
    // a mode, e.g. after "switch all to production").
    let prod: [(&str, Option<Value>); 5] = [
        ("mode", site.serve_mode.clone().map(Value::from)),
        ("build_script", site.build_script.clone().map(Value::from)),
        ("start_script", site.start_script.clone().map(Value::from)),
        ("output_dir", site.output_dir.clone().map(Value::from)),
        ("prod_port", site.prod_port.map(Value::from)),
    ];
    let proxied = site.command.is_none() && site.proxy_port.is_some();
    if !proxied && prod.iter().any(|(_, v)| v.is_some()) || entry.get("dev_server").is_some_and(Value::is_object) {
        let dev = entry.entry("dev_server").or_insert_with(|| Value::Object(Map::new()));
        if let Some(d) = dev.as_object_mut() {
            for (k, v) in prod {
                match v {
                    Some(v) => d.insert(k.into(), v),
                    None => d.remove(k),
                };
            }
        }
    }
}

fn config_from(files: &Files) -> Config {
    let doc = &files.doc;
    let d = Ports::default();
    let mut ports = Ports::default();
    for (name, keys) in PORT_KEYS {
        set_port(&mut ports, name, get_port(doc, keys, d.by_name(name).unwrap_or(0)));
    }
    let mysql_instances = get(doc, &["services", "mysql", "instances"])
        .and_then(Item::as_table_like)
        .map(|t| {
            t.iter()
                .filter_map(|(k, v)| {
                    let e = v.as_table_like()?;
                    let port = e.get("port")?.as_integer().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0)?;
                    let autostart = e.get("autostart").and_then(Item::as_bool) == Some(true);
                    Some((k.to_string(), crate::databases::mysql_instances::Instance { port, autostart }))
                })
                .collect()
        })
        .unwrap_or_default();
    let php_ports = get(doc, &["services", "php", "isolated_ports"])
        .and_then(Item::as_table_like)
        .map(|t| {
            t.iter()
                .filter_map(|(k, v)| v.as_integer().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).map(|p| (k.to_string(), p)))
                .collect()
        })
        .unwrap_or_default();
    Config {
        tld: get_str(doc, &["general", "tld"]).filter(|t| !t.is_empty()).unwrap_or_else(|| "test".into()),
        ports,
        sites: files.sites.iter().filter_map(site_from_json).collect(),
        system: SystemConfig {
            manage_hosts: get_bool(doc, &["general", "manage_hosts"]).unwrap_or(true),
            force_https: get_bool(doc, &["general", "force_https"]) == Some(true),
        },
        projects_dir: get_str(doc, &["general", "projects_dir"]).filter(|p| !p.is_empty()).map(PathBuf::from),
        extra_project_dirs: get(doc, &["general", "extra_project_dirs"])
            .and_then(Item::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str()).map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect())
            .unwrap_or_default(),
        php_ports,
        mysql_instances,
        mysql_root_password: get_str(doc, &["services", "mysql", "root_password"]).filter(|p| !p.is_empty()),
        default_serve_mode: get_str(doc, &["general", "default_serve_mode"]).filter(|m| m == "dev" || m == "prod"),
        lan_access: get_bool(doc, &["general", "lan_access"]) != Some(false),
        web_server: get_str(doc, &["general", "web_server"]).filter(|w| crate::services::web_server::is_id(w)).unwrap_or_else(|| "nginx".into()),
        extra_web_servers: get(doc, &["general", "extra_web_servers"])
            .and_then(Item::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str()).filter(|w| crate::services::web_server::is_id(w)).fold(Vec::<String>::new(), |mut out, w| {
                if !out.iter().any(|o| o == w) {
                    out.push(w.to_string());
                }
                out
            }))
            .unwrap_or_default(),
        general: get(doc, &["general"])
            .and_then(Item::as_table_like)
            .map(|t| t.iter().filter(|(k, _)| !MODELLED_GENERAL.contains(k)).filter_map(|(k, v)| toml_to_json(v.as_value()?).map(|j| (k.to_string(), j))).collect())
            .unwrap_or_default(),
        nginx_options: get(doc, &["services", "nginx", "options"])
            .and_then(Item::as_table_like)
            .map(|t| t.iter().filter_map(|(k, v)| toml_to_json(v.as_value()?).map(|j| (k.to_string(), j))).collect())
            .unwrap_or_default(),
        php_cgi_workers: get(doc, &["services", "php", "cgi_workers"])
            .and_then(Item::as_table_like)
            .map(|t| t.iter().filter_map(|(k, v)| toml_to_json(v.as_value()?).map(|j| (k.to_string(), j))).collect())
            .unwrap_or_default(),
        frankenphp_extensions: get(doc, &["services", "frankenphp", "extensions"]).and_then(Item::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()),
        redis: RedisOptions {
            // As redis.conf gets it (one line, trimmed): a login with the raw value would be refused.
            password: get_str(doc, &["services", "redis", "password"]).and_then(|v| v.lines().next().map(|l| l.trim().to_string())).unwrap_or_default(),
            maxmemory: get_str(doc, &["services", "redis", "maxmemory"]).unwrap_or_default(),
            maxmemory_policy: get_str(doc, &["services", "redis", "maxmemory_policy"]).unwrap_or_default(),
            appendonly: get_bool(doc, &["services", "redis", "appendonly"]).unwrap_or(false),
        },
        services_off: SERVICE_KEYS.iter().filter(|(k, _)| get_bool(doc, &["services", k, "enabled"]) == Some(false)).map(|(k, _)| k.to_string()).collect(),
        pgadmin: admin_ui_from(doc, "pgadmin", AdminUi::pgadmin_default()),
        mongo_express: admin_ui_from(doc, "mongoExpress", AdminUi::mongo_express_default()),
        mercure: mercure_from(doc),
        phpmyadmin: PhpMyAdmin {
            enabled: get_bool(doc, &["services", "phpmyadmin", "enabled"]) != Some(false),
            path: get_str(doc, &["services", "phpmyadmin", "path"]).unwrap_or_default(),
            hostname: get_str(doc, &["services", "phpmyadmin", "hostname"]).filter(|h| !h.trim().is_empty()).unwrap_or_else(|| "phpmyadmin.test".into()),
            installed_version: get_str(doc, &["services", "phpmyadmin", "installed_version"]).filter(|v| !v.is_empty()),
            options: get(doc, &["services", "phpmyadmin", "options"])
                .and_then(Item::as_table_like)
                .map(|t| t.iter().filter_map(|(k, v)| toml_to_json(v.as_value()?).map(|j| (k.to_string(), j))).collect())
                .unwrap_or_default(),
        },
    }
}

/// Electron's pgAdminConfig / mongoExpressConfig: `enabled === true`, `port || default`,
/// `hostname?.trim() || default`.
/// `Config::mercure` from `[services.mercure]`; the raw-section writers refresh it, since
/// Mercure's install and settings go through them.
fn mercure_from(doc: &DocumentMut) -> AdminUi {
    AdminUi {
        enabled: get_bool(doc, &["services", "mercure", "enabled"]) != Some(false) && get_str(doc, &["services", "mercure", "binary"]).is_some_and(|b| !b.is_empty()),
        port: get(doc, &["services", "mercure", "port"]).and_then(Item::as_integer).filter(|p| (1..=65535).contains(p)).map_or(crate::settings::extra_settings::MERCURE_DEFAULT_PORT, |p| p as u16),
        hostname: get_str(doc, &["services", "mercure", "hostname"]).unwrap_or_else(|| crate::settings::extra_settings::MERCURE_DEFAULT_HOST.into()),
    }
}

fn admin_ui_from(doc: &DocumentMut, section: &str, default: AdminUi) -> AdminUi {
    let port = get(doc, &["services", section, "port"]).and_then(Item::as_integer).filter(|p| (1..=65535).contains(p)).map_or(default.port, |p| p as u16);
    let hostname = get_str(doc, &["services", section, "hostname"]).map(|h| h.trim().to_string()).filter(|h| !h.is_empty()).unwrap_or(default.hostname);
    AdminUi { enabled: get_bool(doc, &["services", section, "enabled"]) == Some(true), port, hostname }
}

fn toml_to_json(v: &toml_edit::Value) -> Option<Value> {
    match v {
        toml_edit::Value::String(s) => Some(Value::from(s.value().as_str())),
        toml_edit::Value::Integer(i) => Some(Value::from(*i.value())),
        toml_edit::Value::Float(f) => Some(Value::from(*f.value())),
        toml_edit::Value::Boolean(b) => Some(Value::from(*b.value())),
        toml_edit::Value::Array(a) => a.iter().map(toml_to_json).collect::<Option<Vec<_>>>().map(Value::from),
        _ => None,
    }
}

fn table_to_json(t: &dyn TableLike) -> Map<String, Value> {
    t.iter()
        .filter_map(|(k, v)| {
            let j = match v {
                Item::Value(toml_edit::Value::InlineTable(it)) => Some(Value::Object(table_to_json(it))),
                Item::Value(v) => toml_to_json(v),
                Item::Table(sub) => Some(Value::Object(table_to_json(sub))),
                _ => None,
            };
            j.map(|j| (k.to_string(), j))
        })
        .collect()
}

/// `new` into the table at `keys`, changing only keys whose value differs from `old`.
fn write_section(doc: &mut DocumentMut, keys: &[&str], old: Option<&Map<String, Value>>, new: &Map<String, Value>) -> Result<(), ConfigError> {
    if old.is_none() {
        // A new section is a real `[a.b]` table, as Electron's TOML writer makes it.
        let (last, parents) = keys.split_last().ok_or_else(|| ConfigError::Invalid("empty key".into()))?;
        let t = table_mut(doc, parents).ok_or_else(|| ConfigError::Invalid(format!("{} is not a table", parents.join("."))))?;
        t.insert(last, Item::Table(Table::new()));
    }
    for gone in old.into_iter().flat_map(|o| o.keys()).filter(|k| !new.contains_key(*k)) {
        let mut path: Vec<&str> = keys.to_vec();
        path.push(gone);
        set_key(doc, &path, None)?;
    }
    for (k, v) in new {
        let before = old.and_then(|o| o.get(k));
        if before == Some(v) {
            continue;
        }
        let mut path: Vec<&str> = keys.to_vec();
        path.push(k);
        match v {
            Value::Object(o) => {
                let prev = before.and_then(Value::as_object);
                if prev.is_none() {
                    set_key(doc, &path, None)?;
                }
                write_section(doc, &path, prev, o)?;
            }
            v => set_key(doc, &path, json_to_toml(v))?,
        }
    }
    Ok(())
}

fn json_to_toml(v: &Value) -> Option<toml_edit::Value> {
    match v {
        Value::String(s) => Some(s.as_str().into()),
        Value::Bool(b) => Some((*b).into()),
        Value::Number(n) => n.as_i64().map(Into::into).or_else(|| n.as_f64().map(Into::into)),
        Value::Array(a) => a.iter().map(json_to_toml).collect::<Option<toml_edit::Array>>().map(toml_edit::Value::Array),
        _ => None,
    }
}

/// `doc[keys[..n-1]]` as a table, created (as a `[section]`) when missing.
fn table_mut<'a>(doc: &'a mut DocumentMut, keys: &[&str]) -> Option<&'a mut dyn TableLike> {
    let mut t: &mut dyn TableLike = doc.as_table_mut();
    for k in keys {
        let item = t.entry(k).or_insert_with(|| {
            let mut tbl = Table::new();
            tbl.set_implicit(true);
            Item::Table(tbl)
        });
        t = item.as_table_like_mut()?;
    }
    Some(t)
}

fn set_key(doc: &mut DocumentMut, keys: &[&str], v: Option<toml_edit::Value>) -> Result<(), ConfigError> {
    let (last, parents) = keys.split_last().ok_or_else(|| ConfigError::Invalid("empty key".into()))?;
    let t = table_mut(doc, parents).ok_or_else(|| ConfigError::Invalid(format!("{} is not a table", parents.join("."))))?;
    match v {
        Some(v) => match t.get_mut(last) {
            // Keep the existing key's decor (spacing, trailing comment).
            Some(Item::Value(old)) => {
                let decor = old.decor().clone();
                *old = v;
                *old.decor_mut() = decor;
            }
            _ => {
                t.insert(last, Item::Value(v));
            }
        },
        None => {
            t.remove(last);
        }
    }
    Ok(())
}

/// Applies the difference between `old` and `new` to the files.
fn apply(files: &mut Files, old: &Config, new: &Config) -> Result<(bool, bool), ConfigError> {
    let doc = &mut files.doc;
    let mut toml_changed = false;
    if old.tld != new.tld {
        set_key(doc, &["general", "tld"], Some(new.tld.as_str().into()))?;
        toml_changed = true;
    }
    for (name, keys) in PORT_KEYS {
        let (a, b) = (old.ports.by_name(name), new.ports.by_name(name));
        if a != b {
            set_key(doc, keys, b.map(|p| i64::from(p).into()))?;
            toml_changed = true;
        }
    }
    if old.system.manage_hosts != new.system.manage_hosts {
        set_key(doc, &["general", "manage_hosts"], Some(new.system.manage_hosts.into()))?;
        toml_changed = true;
    }
    if old.system.force_https != new.system.force_https {
        // Electron's saveAppSettings writes the boolean. Without this the in-memory value was
        // re-read from the unchanged file right away, so the switch never stuck (#225).
        set_key(doc, &["general", "force_https"], Some(new.system.force_https.into()))?;
        toml_changed = true;
    }
    if old.extra_project_dirs != new.extra_project_dirs {
        let arr: toml_edit::Array = new.extra_project_dirs.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        set_key(doc, &["general", "extra_project_dirs"], (!arr.is_empty()).then_some(toml_edit::Value::Array(arr)))?;
        toml_changed = true;
    }
    if old.default_serve_mode != new.default_serve_mode {
        set_key(doc, &["general", "default_serve_mode"], new.default_serve_mode.as_deref().map(Into::into))?;
        toml_changed = true;
    }
    if old.lan_access != new.lan_access {
        // Electron writes only `false`; turning it back on deletes the key.
        set_key(doc, &["general", "lan_access"], (!new.lan_access).then(|| false.into()))?;
        toml_changed = true;
    }
    if old.web_server != new.web_server {
        set_key(doc, &["general", "web_server"], Some(new.web_server.as_str().into()))?;
        toml_changed = true;
    }
    if old.extra_web_servers != new.extra_web_servers {
        let arr: toml_edit::Array = new.extra_web_servers.iter().map(String::as_str).collect();
        set_key(doc, &["general", "extra_web_servers"], (!arr.is_empty()).then_some(toml_edit::Value::Array(arr)))?;
        toml_changed = true;
    }
    if old.general != new.general {
        for gone in old.general.keys().filter(|k| !new.general.contains_key(*k)) {
            set_key(doc, &["general", gone], None)?;
        }
        for (k, v) in new.general.iter().filter(|(k, _)| !MODELLED_GENERAL.contains(&k.as_str())) {
            if old.general.get(k) != Some(v) {
                set_key(doc, &["general", k], json_to_toml(v))?;
            }
        }
        toml_changed = true;
    }
    if old.projects_dir != new.projects_dir {
        set_key(doc, &["general", "projects_dir"], new.projects_dir.as_ref().map(|p| p.to_string_lossy().as_ref().into()))?;
        toml_changed = true;
    }
    if old.php_ports != new.php_ports {
        for gone in old.php_ports.keys().filter(|k| !new.php_ports.contains_key(*k)) {
            set_key(doc, &["services", "php", "isolated_ports", gone], None)?;
        }
        for (ver, port) in &new.php_ports {
            if old.php_ports.get(ver) != Some(port) {
                set_key(doc, &["services", "php", "isolated_ports", ver], Some(i64::from(*port).into()))?;
            }
        }
        toml_changed = true;
    }
    if old.mysql_instances != new.mysql_instances {
        for gone in old.mysql_instances.keys().filter(|k| !new.mysql_instances.contains_key(*k)) {
            set_key(doc, &["services", "mysql", "instances", gone], None)?;
        }
        for (ver, i) in &new.mysql_instances {
            if old.mysql_instances.get(ver) != Some(i) {
                let mut t = toml_edit::InlineTable::new();
                t.insert("port", i64::from(i.port).into());
                if i.autostart {
                    t.insert("autostart", true.into());
                }
                set_key(doc, &["services", "mysql", "instances", ver], Some(toml_edit::Value::InlineTable(t)))?;
            }
        }
        toml_changed = true;
    }
    if old.mysql_root_password != new.mysql_root_password {
        set_key(doc, &["services", "mysql", "root_password"], new.mysql_root_password.as_deref().map(Into::into))?;
        toml_changed = true;
    }
    if old.nginx_options != new.nginx_options {
        for gone in old.nginx_options.keys().filter(|k| !new.nginx_options.contains_key(*k)) {
            set_key(doc, &["services", "nginx", "options", gone], None)?;
        }
        for (k, v) in &new.nginx_options {
            if old.nginx_options.get(k) != Some(v) {
                set_key(doc, &["services", "nginx", "options", k], json_to_toml(v))?;
            }
        }
        toml_changed = true;
    }
    if old.php_cgi_workers != new.php_cgi_workers {
        if new.php_cgi_workers.is_empty() {
            // Electron deletes the whole table when the last version goes back to the default.
            set_key(doc, &["services", "php", "cgi_workers"], None)?;
        } else {
            for gone in old.php_cgi_workers.keys().filter(|k| !new.php_cgi_workers.contains_key(*k)) {
                set_key(doc, &["services", "php", "cgi_workers", gone], None)?;
            }
            for (k, v) in &new.php_cgi_workers {
                if old.php_cgi_workers.get(k) != Some(v) {
                    set_key(doc, &["services", "php", "cgi_workers", k], json_to_toml(v))?;
                }
            }
        }
        toml_changed = true;
    }
    if old.frankenphp_extensions != new.frankenphp_extensions {
        set_key(doc, &["services", "frankenphp", "extensions"], new.frankenphp_extensions.as_ref().and_then(|l| json_to_toml(&Value::from(l.clone()))))?;
        toml_changed = true;
    }
    if old.redis != new.redis {
        let (a, b) = (&old.redis, &new.redis);
        for (k, x, y) in [("password", &a.password, &b.password), ("maxmemory", &a.maxmemory, &b.maxmemory), ("maxmemory_policy", &a.maxmemory_policy, &b.maxmemory_policy)] {
            if x != y {
                set_key(doc, &["services", "redis", k], Some(y.as_str().into()))?;
            }
        }
        if a.appendonly != b.appendonly {
            set_key(doc, &["services", "redis", "appendonly"], Some(b.appendonly.into()))?;
        }
        toml_changed = true;
    }
    if old.services_off != new.services_off {
        for (k, _) in SERVICE_KEYS {
            let (was, is) = (old.services_off.contains(*k), new.services_off.contains(*k));
            if was != is {
                set_key(doc, &["services", k, "enabled"], Some((!is).into()))?;
            }
        }
        toml_changed = true;
    }
    // Electron saves `{ ...pgAdminConfig(config), enabled }`: all three keys, effective values.
    for (section, a, b) in [("pgadmin", &old.pgadmin, &new.pgadmin), ("mongoExpress", &old.mongo_express, &new.mongo_express)] {
        if a != b {
            set_key(doc, &["services", section, "enabled"], Some(b.enabled.into()))?;
            set_key(doc, &["services", section, "port"], Some(i64::from(b.port).into()))?;
            set_key(doc, &["services", section, "hostname"], Some(b.hostname.as_str().into()))?;
            toml_changed = true;
        }
    }
    if old.phpmyadmin != new.phpmyadmin {
        let (a, b) = (&old.phpmyadmin, &new.phpmyadmin);
        let key = |k: &'static str| -> [&'static str; 3] { ["services", "phpmyadmin", k] };
        if a.enabled != b.enabled {
            set_key(doc, &key("enabled"), Some(b.enabled.into()))?;
        }
        for (k, x, y) in [("path", &a.path, &b.path), ("hostname", &a.hostname, &b.hostname)] {
            if x != y {
                set_key(doc, &key(k), Some(y.as_str().into()))?;
            }
        }
        if a.installed_version != b.installed_version {
            set_key(doc, &key("installed_version"), b.installed_version.as_deref().map(Into::into))?;
        }
        for gone in a.options.keys().filter(|k| !b.options.contains_key(*k)) {
            set_key(doc, &["services", "phpmyadmin", "options", gone], None)?;
        }
        for (k, v) in &b.options {
            if a.options.get(k) != Some(v) {
                set_key(doc, &["services", "phpmyadmin", "options", k], json_to_toml(v))?;
            }
        }
        toml_changed = true;
    }
    let sites_changed = old.sites != new.sites;
    if sites_changed {
        let mut next: Vec<Value> = Vec::with_capacity(files.sites.len() + 1);
        let mut placed: Vec<&str> = vec![];
        for entry in &files.sites {
            let name = entry.get("name").and_then(Value::as_str);
            match name.and_then(|n| new.sites.iter().find(|s| s.name == n)) {
                Some(site) if site_from_json(entry).is_some() => {
                    let mut obj = entry.as_object().cloned().unwrap_or_default();
                    site_into_json(site, &mut obj);
                    placed.push(site.name.as_str());
                    next.push(Value::Object(obj));
                }
                // A removed site goes; an entry Electron itself skips stays as it was.
                _ if site_from_json(entry).is_some() => {}
                _ => next.push(entry.clone()),
            }
        }
        for site in new.sites.iter().filter(|s| !placed.contains(&s.name.as_str())) {
            let mut obj = Map::new();
            site_into_json(site, &mut obj);
            next.push(Value::Object(obj));
        }
        files.sites = next;
    }
    Ok((toml_changed, sites_changed))
}

/// share-split.ts withEphemeralShareHosts: each live ephemeral tunnel's hostname on its site.
/// Which field follows from the name: only a quick tunnel's host is under trycloudflare.com
/// (Your own domain refuses that name).
pub fn with_ephemeral_hosts(sites: &mut [Site], hosts: &std::collections::HashMap<String, String>) {
    for site in sites.iter_mut() {
        site.share_quick_host = None;
        site.share_own_host = None;
        if let Some(h) = hosts.get(&site.name) {
            if h.ends_with(".trycloudflare.com") {
                site.share_quick_host = Some(h.clone());
            } else {
                site.share_own_host = Some(h.clone());
            }
        }
    }
}

impl ConfigStore {
    /// Loads `config.toml` and the `sites.json` next to it, or starts from defaults. A file
    /// that doesn't parse is moved aside (`.corrupt-<ms>`), as the Electron app does.
    pub fn open(path: &Path) -> Result<Self, ConfigError> {
        let sites_path = path.with_file_name("sites.json");
        for file in [path, &sites_path] {
            crate::base::atomic::close_to_others(file);
        }
        // Before read_doc: it moves a damaged file away, and then the folder looks new.
        let older = by_older_version(path);
        let mut files = Files { doc: read_doc(path)?, sites: read_sites(&sites_path)? };
        if plain_site_paths(&mut files.sites) {
            if let Err(e) = save_sites(&sites_path, &files.sites) {
                tracing::warn!("{e}");
            }
        }
        let cfg = config_from(&files);
        Ok(Self { path: path.to_path_buf(), sites_path, older, current: Mutex::new((cfg, files)), ephemeral: Mutex::default() })
    }

    /// config.toml was there when this start opened it, whole, and written by a version that had
    /// no AI access switch ([`by_older_version`]).
    pub fn from_older_version(&self) -> bool {
        self.older
    }

    pub fn get(&self) -> Config {
        let mut cfg = self.current.guard().0.clone();
        let hosts = self.ephemeral.guard();
        if !hosts.is_empty() {
            with_ephemeral_hosts(&mut cfg.sites, &hosts);
        }
        cfg
    }

    /// Replace the live ephemeral share hosts (site -> hostname). True when they changed.
    pub fn set_ephemeral_hosts(&self, hosts: std::collections::HashMap<String, String>) -> bool {
        let mut cur = self.ephemeral.guard();
        let changed = *cur != hosts;
        *cur = hosts;
        changed
    }

    /// The two files this store keeps (config.toml, sites.json).
    pub fn files(&self) -> [&Path; 2] {
        [&self.path, &self.sites_path]
    }

    /// `sites-ignored.json` next to sites.json (removed sites' folders; sites_ignored.rs).
    pub fn ignored_roots_file(&self) -> PathBuf {
        crate::settings::sites_ignored::file_for(&self.sites_path)
    }

    /// Takes config.toml and sites.json as they are on disk when either differs from what this
    /// store holds: an edit made outside EnvKit (a text editor, another tool). True when it did.
    /// Read under the store's lock, so a save of our own is never mistaken for one. Each file is
    /// taken on its own: one that doesn't parse (an editor mid-save) is left alone until it does,
    /// and a missing one is not an edit; neither is moved aside here.
    pub fn reload_if_changed(&self) -> bool {
        let mut guard = self.current.guard();
        let doc = std::fs::read(&self.path).ok().and_then(|b| decode(&b)).and_then(|t| strip_bom(&t).parse::<DocumentMut>().ok()).filter(|d| d.to_string() != guard.1.doc.to_string());
        let sites = match std::fs::read(&self.sites_path).ok().and_then(|b| decode(&b)).map(|t| serde_json::from_str::<Value>(strip_bom(&t))) {
            Some(Ok(Value::Array(mut list))) => {
                plain_site_paths(&mut list);
                Some(list).filter(|l| *l != guard.1.sites)
            }
            _ => None,
        };
        if doc.is_none() && sites.is_none() {
            return false;
        }
        let files = Files { doc: doc.unwrap_or_else(|| guard.1.doc.clone()), sites: sites.unwrap_or_else(|| guard.1.sites.clone()) };
        *guard = (config_from(&files), files);
        true
    }

    /// A port in a section this build doesn't model (Apache, Memcached, …), as the Electron
    /// app keeps it in config.toml; `default` when unset or not a port.
    pub fn raw_port(&self, keys: &[&str], default: u16) -> u16 {
        get_port(&self.current.guard().1.doc, keys, default)
    }

    /// A value in a section this build doesn't model (`services.memcached.memory_mb`), as JSON.
    pub fn raw_value(&self, keys: &[&str]) -> Option<Value> {
        get(&self.current.guard().1.doc, keys).and_then(Item::as_value).and_then(toml_to_json)
    }

    /// A whole section this build doesn't model (`services.minio`) as JSON, nested tables as
    /// objects; None when config.toml has no such table.
    pub fn raw_section(&self, keys: &[&str]) -> Option<Map<String, Value>> {
        get(&self.current.guard().1.doc, keys).and_then(Item::as_table_like).map(table_to_json)
    }

    /// Writes such a section (None removes it), touching only the keys whose value changed:
    /// every other byte of config.toml stays as it was. Nested objects become sub-tables.
    pub fn set_raw_section(&self, keys: &[&str], section: Option<&Map<String, Value>>) -> Result<(), ConfigError> {
        let mut guard = self.current.guard();
        let mut doc = guard.1.doc.clone();
        let now = get(&doc, keys).and_then(Item::as_table_like).map(table_to_json);
        if now.as_ref() == section {
            return Ok(());
        }
        match section {
            None => set_key(&mut doc, keys, None)?,
            Some(s) => write_section(&mut doc, keys, now.as_ref(), s)?,
        }
        write_atomic_mode(&self.path, doc.to_string().as_bytes(), PRIVATE).map_err(|e| ConfigError::Write(self.path.clone(), e))?;
        guard.0.mercure = mercure_from(&doc);
        guard.1.doc = doc;
        Ok(())
    }

    /// Writes such values (None removes the key) when they differ from what the file has,
    /// leaving every other byte of config.toml as it was.
    pub fn set_raw_values(&self, values: &[(&[&str], Option<Value>)]) -> Result<(), ConfigError> {
        let mut guard = self.current.guard();
        let mut doc = guard.1.doc.clone();
        let mut changed = false;
        for (keys, v) in values {
            let now = get(&doc, keys).and_then(Item::as_value).and_then(toml_to_json);
            if now.as_ref() != v.as_ref() {
                set_key(&mut doc, keys, v.as_ref().and_then(json_to_toml))?;
                changed = true;
            }
        }
        if changed {
            write_atomic_mode(&self.path, doc.to_string().as_bytes(), PRIVATE).map_err(|e| ConfigError::Write(self.path.clone(), e))?;
            guard.0.mercure = mercure_from(&doc);
            guard.1.doc = doc;
        }
        Ok(())
    }

    /// Writes such ports, leaving every other byte of config.toml as it was.
    pub fn set_raw_ports(&self, ports: &[(&[&str], u16)]) -> Result<(), ConfigError> {
        let mut guard = self.current.guard();
        let mut doc = guard.1.doc.clone();
        let mut changed = false;
        for (keys, port) in ports {
            if get_port(&doc, keys, 0) != *port {
                set_key(&mut doc, keys, Some(i64::from(*port).into()))?;
                changed = true;
            }
        }
        if changed {
            write_atomic_mode(&self.path, doc.to_string().as_bytes(), PRIVATE).map_err(|e| ConfigError::Write(self.path.clone(), e))?;
            guard.0.mercure = mercure_from(&doc);
            guard.1.doc = doc;
        }
        Ok(())
    }

    /// Applies `f` to a copy and persists what changed; memory changes only after the
    /// writes succeeded. A file nothing changed in is not written at all.
    pub fn update<T>(
        &self,
        f: impl FnOnce(&mut Config) -> Result<T, ConfigError>,
    ) -> Result<T, ConfigError> {
        let mut guard = self.current.guard();
        let mut next = guard.0.clone();
        let out = f(&mut next)?;
        self.refuse_folders(&guard.0, &next)?;
        let mut files = Files { doc: guard.1.doc.clone(), sites: guard.1.sites.clone() };
        let (toml_changed, sites_changed) = apply(&mut files, &guard.0, &next)?;
        if toml_changed {
            write_atomic_mode(&self.path, files.doc.to_string().as_bytes(), PRIVATE).map_err(|e| ConfigError::Write(self.path.clone(), e))?;
        }
        if sites_changed {
            save_sites(&self.sites_path, &files.sites)?;
        }
        *guard = (config_from(&files), files);
        Ok(out)
    }

    /// A new or changed site folder that can't be one (`site_root`) is not saved.
    fn refuse_folders(&self, old: &Config, new: &Config) -> Result<(), ConfigError> {
        let same = |a: &Site, b: &Site| a.root == b.root && a.doc_root == b.doc_root && a.framework == b.framework;
        let mut changed = new.sites.iter().filter(|s| !old.sites.iter().any(|o| o.name == s.name && same(o, s))).peekable();
        if changed.peek().is_none() {
            return Ok(());
        }
        let rule = crate::settings::site_root::Rule::new(self.path.parent().unwrap_or(&self.path));
        changed.find_map(|s| rule.site(s)).map_or(Ok(()), |why| Err(ConfigError::Invalid(why)))
    }

    pub fn add_site(&self, mut site: Site) -> Result<Site, ConfigError> {
        site.root = crate::base::winpath::plain(&site.root);
        site.name = safe_site_name(&site.name, &site.root);
        validate_site_name(&site.name)?;
        if !site.root.is_dir() {
            return Err(ConfigError::NoFolder(site.root.clone()));
        }
        // Electron's addRegisteredSite stamps the registration time (Sites → Sort → Recently added).
        if site.added_at.is_none() {
            site.added_at = Some(crate::services::installer::iso_now());
        }
        // addRegisteredSite: a deliberate registration takes the folder off the removed list
        // (best-effort, as Electron's own write; the site is added either way).
        let _ = crate::settings::sites_ignored::remove(&self.ignored_roots_file(), &site.root);
        self.update(|c| {
            if c.sites.iter().any(|s| s.name == site.name) {
                return Err(ConfigError::SiteExists(site.name.clone()));
            }
            // addRegisteredSite: a hostname is one site's. Names that differ only in case, or only in
            // what the slug drops (`my_app` and `myapp` are both myapp.<tld>, #215), share one; so
            // does a name whose hostname another site took as its domain or alias.
            let host = site.hostname(&c.tld);
            if let Some(owner) = c.host_owner(&host, None) {
                return Err(ConfigError::Invalid(format!("Hostname {host} is already used by site \"{}\"", owner.name)));
            }
            c.sites.push(site.clone());
            Ok(site)
        })
    }

    /// Changes one site in place.
    pub fn update_site(&self, name: &str, f: impl FnOnce(&mut Site) -> Result<(), ConfigError>) -> Result<Site, ConfigError> {
        self.update(|c| {
            let s = c.sites.iter_mut().find(|s| s.name == name).ok_or_else(|| ConfigError::NoSuchSite(name.to_string()))?;
            f(s)?;
            Ok(s.clone())
        })
    }

    /// The sticky FastCGI port for an extra PHP version, allocated on first use:
    /// the lowest port above `ports.php_fpm` that no other configured port uses.
    pub fn php_port(&self, version: &str) -> Result<u16, ConfigError> {
        if let Some(p) = self.get().php_ports.get(version) {
            return Ok(*p);
        }
        self.update(|c| {
            let mut used: Vec<u16> = Ports::NAMES.iter().filter_map(|n| c.ports.by_name(n)).collect();
            used.extend(c.php_ports.values());
            used.extend(c.sites.iter().filter_map(|s| s.proxy_port));
            let port = (c.ports.php_fpm.saturating_add(1)..u16::MAX)
                .find(|p| !used.contains(p))
                .ok_or_else(|| ConfigError::Invalid("no free port for PHP".into()))?;
            c.php_ports.insert(version.to_string(), port);
            Ok(port)
        })
    }

    pub fn remove_site(&self, name: &str) -> Result<(), ConfigError> {
        self.update(|c| {
            let before = c.sites.len();
            c.sites.retain(|s| s.name != name);
            if c.sites.len() == before {
                return Err(ConfigError::NoSuchSite(name.to_string()));
            }
            // A removed site's name drops out of `[general] hidden_sites` (Electron's
            // forgetHiddenSite), and the key goes once the list is empty.
            crate::settings::view_prefs::forget_hidden_site(&mut c.general, name);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_cant_be_a_site_is_refused_however_it_gets_there() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("envkit");
        let shop = t.path().join("shop");
        for d in [data.join("certs"), shop.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        let store = ConfigStore::open(&data.join("config.toml")).unwrap();
        let site = |name: &str, root: &Path| Site { name: name.into(), root: root.into(), ..Default::default() };
        store.add_site(site("shop", &shop)).unwrap();
        for bad in [data.clone(), data.join("certs"), t.path().to_path_buf()] {
            let e = store.add_site(site("bad", &bad)).unwrap_err().to_string();
            assert!(e.contains("EnvKit's data folder"), "{e}");
            for (root, doc_root) in [(bad.clone(), String::new()), (shop.clone(), bad.to_string_lossy().into_owned())] {
                let changed = store.update_site("shop", |s| {
                    (s.root, s.doc_root) = (root, doc_root);
                    Ok(())
                });
                assert!(changed.is_err(), "{}", bad.display());
            }
        }
        assert_eq!(store.get().sites.iter().map(|s| (s.name.as_str(), s.root.as_path(), s.doc_root.as_str())).collect::<Vec<_>>(), [("shop", shop.as_path(), "")]);

        // One saved by an older version stays, and its other settings can still change.
        std::fs::write(data.join("sites.json"), serde_json::json!([{ "name": "old", "root": data }]).to_string()).unwrap();
        let store = ConfigStore::open(&data.join("config.toml")).unwrap();
        store.update_site("old", |s| {
            s.notes = Some("mine".into());
            Ok(())
        }).unwrap();
        assert_eq!(store.get().sites[0].root, data);
    }

    #[test]
    fn files_saved_in_another_encoding_are_read_or_set_aside() {
        let (toml, sites) = ("[general]\ntld = \"dev\"\n", r#"[{"name":"été","root":"C:/x"}]"#);
        let le = |t: &str| t.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let be = |t: &str| t.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let marked = |mark: &[u8], bytes: Vec<u8>| [mark, &bytes].concat();
        type Encode<'a> = &'a dyn Fn(&str) -> Vec<u8>;
        let encodings: [Encode; 5] = [&|t| marked(&[0xFF, 0xFE], le(t)), &|t| marked(&[0xFE, 0xFF], be(t)), &le, &be, &|t| marked(&[0xEF, 0xBB, 0xBF], t.into())];
        for (n, encode) in encodings.iter().enumerate() {
            let t = tempfile::tempdir().unwrap();
            let file = t.path().join("config.toml");
            std::fs::write(&file, encode(toml)).unwrap();
            std::fs::write(t.path().join("sites.json"), encode(sites)).unwrap();
            let cfg = ConfigStore::open(&file).unwrap().get();
            assert_eq!((cfg.tld.as_str(), cfg.sites.len(), cfg.sites[0].name.as_str()), ("dev", 1, "été"), "encoding {n}");
            assert!(std::fs::read_to_string(&file).unwrap().ends_with(toml), "encoding {n}: UTF-8 from now on");
        }
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("config.toml");
        std::fs::write(&file, b"[general]\ntld = \"d\xe9v\"\n").unwrap();
        assert_eq!(ConfigStore::open(&file).unwrap().get().tld, Config::default().tld);
        assert!(!file.exists() && std::fs::read_dir(t.path()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("config.toml.corrupt-")));
    }

    #[test]
    fn verbatim_folders_of_imported_sites_are_repaired() {
        let t = tempfile::tempdir().unwrap();
        let saved = serde_json::json!([
            { "name": "shop", "root": r"\\?\C:\laragon\www\shop", "doc_root": "public", "own": 1 },
            { "name": "nas", "root": r"\\?\UNC\nas\sites\nas", "doc_root": r"\\?\UNC\nas\sites\nas\web" },
            { "name": "volume", "root": r"\\?\Volume{0a1b}\x" }
        ]);
        let file = t.path().join("sites.json");
        std::fs::write(&file, saved.to_string()).unwrap();
        let store = ConfigStore::open(&t.path().join("config.toml")).unwrap();
        let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let roots = |v: &Value| v.as_array().unwrap().iter().map(|s| s["root"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let want = [r"C:\laragon\www\shop", r"\\nas\sites\nas", r"\\?\Volume{0a1b}\x"];
        assert_eq!(roots(&on_disk), want);
        assert_eq!((&on_disk[0]["own"], &on_disk[0]["doc_root"], &on_disk[1]["doc_root"]), (&1.into(), &"public".into(), &r"\\nas\sites\nas\web".into()));
        assert_eq!(store.get().sites.iter().map(|s| s.root.to_string_lossy().into_owned()).collect::<Vec<_>>(), want);
        // The old file put back while EnvKit runs: the same sites.
        std::fs::write(&file, saved.to_string()).unwrap();
        assert!(!store.reload_if_changed());
    }

    #[test]
    fn a_site_is_found_by_its_name_or_its_address() {
        // remove_site got the address, not the name.
        let site = |name: &str, domain: Option<&str>| Site { name: name.into(), domain: domain.map(str::to_string), ..Default::default() };
        let c = Config { sites: vec![site("crm.test", None), site("my-shop-audit", None), site("Shop", None), site("api", Some("api.local"))], ..Config::default() };
        assert_eq!(c.resolve_site_name("crm.test").as_deref(), Some("crm.test"));
        assert_eq!(c.resolve_site_name("crm.test.test").as_deref(), Some("crm.test"));
        assert_eq!(c.resolve_site_name("my-shop-audit.test").as_deref(), Some("my-shop-audit"));
        assert_eq!(c.resolve_site_name("my-shop-audit.test.test").as_deref(), Some("my-shop-audit"));
        assert_eq!(c.resolve_site_name("shop.test").as_deref(), Some("Shop"));
        assert_eq!(c.resolve_site_name("api.local").as_deref(), Some("api"));
        assert_eq!(c.resolve_site_name("ghost"), None);
        assert_eq!(c.resolve_site_name("ghost.test"), None);
        assert_eq!(c.resolve_site_name(".test"), None);
    }

    #[test]
    fn mercure_proxy_host_like_electron() {
        let mut c = Config { mercure: AdminUi { enabled: true, ..AdminUi::mercure_default() }, ..Config::default() };
        assert_eq!(c.mercure_host().as_deref(), Some("mercure.test"));
        assert_eq!(c.admin_ui_hosts().collect::<Vec<_>>(), ["mercure.test"]);
        // A site serving that name keeps its own vhost; a disabled one doesn't count.
        c.sites = vec![Site { name: "mercure".into(), disabled: true, ..Default::default() }];
        assert_eq!(c.mercure_host().as_deref(), Some("mercure.test"));
        c.sites[0].disabled = false;
        assert_eq!(c.mercure_host(), None);
        c.sites.clear();
        c.mercure.hostname = "Not A Host".into();
        assert_eq!(c.mercure_host(), None);
        c.mercure = AdminUi::mercure_default();
        assert_eq!(c.mercure_host(), None, "not installed or turned off");
    }

    #[test]
    fn missing_file_is_defaults_and_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        let store = ConfigStore::open(&p).unwrap();
        assert_eq!(store.get(), Config::default());
        store.update(|c| {
            c.ports.http = 8080;
            Ok(())
        })
        .unwrap();
        let again = ConfigStore::open(&p).unwrap();
        assert_eq!(again.get().ports.http, 8080);
    }

    /// #234: the web servers that also run on their own ports live in `[general]
    /// extra_web_servers`, written only while one is on; a config without the key is untouched.
    #[test]
    fn extra_web_servers_round_trip_and_leave_no_key_when_off() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        let text = "[general]
tld = \"test\"
web_server = \"nginx\"
";
        std::fs::write(&p, text).unwrap();
        let store = ConfigStore::open(&p).unwrap();
        assert!(store.get().extra_web_servers.is_empty());
        store.update(|_| Ok(())).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text, "nothing turned on: byte-identical");
        store.update(|c| {
            c.extra_web_servers = vec!["apache".into()];
            Ok(())
        })
        .unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("extra_web_servers = [\"apache\"]"));
        let again = ConfigStore::open(&p).unwrap();
        assert_eq!(again.get().extra_web_servers, vec!["apache".to_string()]);
        assert!(!again.get().general.contains_key("extra_web_servers"), "modelled, not a loose general key");
        again.update(|c| {
            c.extra_web_servers.clear();
            Ok(())
        })
        .unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("extra_web_servers"));
        // A hand-edited list: unknown ids and repeats are dropped.
        std::fs::write(&p, "[general]
extra_web_servers = [\"caddy\", \"iis\", \"caddy\"]
").unwrap();
        assert_eq!(ConfigStore::open(&p).unwrap().get().extra_web_servers, vec!["caddy".to_string()]);
    }

    /// #225: "turn on Force HTTPS. Go to another page, then come back. … It shows Off again. No
    /// such setting is written to D:\envkit\config.toml."
    #[test]
    fn force_https_is_written_and_survives_the_reload() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        std::fs::write(&p, "[general]
tld = \"test\"
").unwrap();
        let store = ConfigStore::open(&p).unwrap();
        store.update(|c| {
            c.system.force_https = true;
            Ok(())
        })
        .unwrap();
        assert!(store.get().system.force_https, "the in-memory config keeps it");
        assert!(std::fs::read_to_string(&p).unwrap().contains("force_https = true"));
        assert!(ConfigStore::open(&p).unwrap().get().system.force_https);
        store.update(|c| {
            c.system.force_https = false;
            Ok(())
        })
        .unwrap();
        assert!(!ConfigStore::open(&p).unwrap().get().system.force_https);
    }

    #[test]
    fn corrupt_file_is_set_aside_and_defaults_load() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        std::fs::write(&p, "ports = [[[").unwrap();
        let store = ConfigStore::open(&p).unwrap();
        assert_eq!(store.get(), Config::default());
        assert!(!p.exists());
        let aside: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        assert!(aside.iter().any(|n| n.starts_with("config.toml.corrupt-")), "{aside:?}");
    }

    #[test]
    fn failed_update_leaves_memory_and_disk_unchanged() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        let store = ConfigStore::open(&p).unwrap();
        let r: Result<(), _> = store.update(|c| {
            c.tld = "local".into();
            Err(ConfigError::NoSuchSite("x".into()))
        });
        assert!(r.is_err());
        assert_eq!(store.get().tld, "test");
        assert!(!p.exists());
    }

    #[test]
    fn served_dir_follows_classic_when_no_doc_root_is_stored() {
        let d = tempfile::tempdir().unwrap();
        let mk = |rel: &str| {
            let p = d.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        };
        let site = |name: &str, doc: &str| Site { name: name.into(), root: d.path().join(name), doc_root: doc.into(), ..Default::default() };
        // Laravel carried over from classic: sites.json has no doc_root (the 403 report).
        mk("shop/artisan");
        mk("shop/public/index.php");
        assert_eq!(site("shop", "").served_dir(), d.path().join("shop/public"));
        // Bedrock.
        mk("bed/web/wp-config.php");
        mk("bed/composer.json");
        assert_eq!(resolve_doc_root(&d.path().join("bed"), "wordpress"), d.path().join("bed/web"));
        // Generic PHP: public/ only with a front controller.
        mk("gen/index.php");
        mk("gen/public/uploads/a.png");
        assert_eq!(resolve_doc_root(&d.path().join("gen"), "php"), d.path().join("gen"));
        mk("sym/public/index.php");
        assert_eq!(resolve_doc_root(&d.path().join("sym"), "php"), d.path().join("sym/public"));
        // Static at the root.
        mk("plain/index.html");
        assert_eq!(site("plain", "").served_dir(), d.path().join("plain"));
        // A stored doc_root is served as given, even before the folder exists; absolute is kept.
        mk("shop/dist/index.html");
        assert_eq!(site("shop", "dist").served_dir(), d.path().join("shop/dist"));
        assert_eq!(site("shop", "gone").served_dir(), d.path().join("shop/gone"));
        let abs = d.path().join("plain");
        assert_eq!(site("shop", abs.to_str().unwrap()).served_dir(), abs);
    }

    // #202: a Node or static project laid out the Herd way serves public/ (its root has no index,
    // so serving the root could only answer 403); a root with its own index keeps the root.
    #[test]
    fn herd_style_public_folder_is_served_when_the_root_has_no_index() {
        let d = tempfile::tempdir().unwrap();
        let mk = |rel: &str| {
            let p = d.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        };
        let site = |name: &str| Site { name: name.into(), root: d.path().join(name), ..Default::default() };
        mk("blog/package.json");
        mk("blog/public/index.html");
        assert_eq!(site("blog").framework(), "node");
        assert_eq!(site("blog").served_dir(), d.path().join("blog/public"));
        mk("plain/public/index.html");
        assert_eq!(site("plain").served_dir(), d.path().join("plain/public"));
        // The root's own index wins (a built site with public/ assets next to it).
        mk("spa/package.json");
        mk("spa/index.html");
        mk("spa/public/index.html");
        assert_eq!(site("spa").served_dir(), d.path().join("spa"));
        // A bare public/ (uploads, assets) never takes over.
        mk("assets/package.json");
        mk("assets/public/logo.png");
        assert_eq!(site("assets").served_dir(), d.path().join("assets"));
        // create-react-app's public/index.html is a template its build fills: left alone.
        mk("cra/package.json");
        std::fs::create_dir_all(d.path().join("cra/public")).unwrap();
        std::fs::write(d.path().join("cra/public/index.html"), "<link href=\"%PUBLIC_URL%/favicon.ico\">").unwrap();
        assert_eq!(site("cra").served_dir(), d.path().join("cra"));
        // A stored doc_root still wins.
        let mut s = site("blog");
        s.doc_root = ".".into();
        assert_eq!(s.served_dir(), d.path().join("blog").join("."));
    }

    // #202: classic stores a Node site's dev server as `{ enabled, port, script?, runtime? }` with
    // `script` a package.json script NAME (or none). It used to read as a proxy to a port nothing
    // served (no command) or a shell command named `dev`, and a turned-off one was proxied anyway.
    #[test]
    fn classic_dev_servers_carry_over() {
        use serde_json::json;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("package.json"), r#"{"scripts":{"start":"node server.js"}}"#).unwrap();
        let rec = |dev: Value| json!({ "name": "app", "root": root.to_string_lossy(), "dev_server": dev });
        // On, no script chosen: picked at launch, never while parsing (no package.json read).
        let on_rec = rec(json!({ "enabled": true, "port": 5170 }));
        let on = site_from_json(&on_rec).unwrap();
        assert_eq!((on.proxy_port, on.command.as_deref()), (Some(5170), Some("dev")));
        assert_eq!(on.classic_dev, Some(ClassicDev { enabled: true, port: Some(5170), script: None, runtime: None }));
        assert_eq!(on.framework(), "node", "not a bare proxy");
        assert_eq!(on.dev_server_port(), Some(5170));
        std::fs::write(root.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
        assert_eq!(site_from_json(&on_rec).unwrap(), on, "the parse doesn't depend on package.json");
        // Saved with another change: the dev server stays classic's (no script, no command).
        let mut entry = on_rec.as_object().unwrap().clone();
        site_into_json(&Site { favorite: true, ..on.clone() }, &mut entry);
        assert_eq!(entry["dev_server"], json!({ "enabled": true, "port": 5170 }));
        let named = site_from_json(&rec(json!({ "enabled": true, "port": 5171, "script": "dev", "runtime": "bun" }))).unwrap();
        assert_eq!((named.proxy_port, named.command.as_deref()), (Some(5171), Some("dev")));
        assert_eq!(named.classic_dev.as_ref().and_then(|c| c.runtime.as_deref()), Some("bun"));
        // Off: neither proxied nor run, and a save keeps it as classic left it.
        let off_rec = rec(json!({ "enabled": false, "port": 5172, "script": "dev" }));
        let off = site_from_json(&off_rec).unwrap();
        assert_eq!((off.proxy_port, off.command.as_deref(), off.dev_server_port()), (None, None, None));
        let mut entry = off_rec.as_object().unwrap().clone();
        site_into_json(&Site { favorite: true, ..off }, &mut entry);
        assert_eq!(entry["dev_server"], json!({ "enabled": false, "port": 5172, "script": "dev" }));
        // An unchanged classic record is written back byte for byte.
        let mut entry = on_rec.as_object().unwrap().clone();
        site_into_json(&on, &mut entry);
        assert_eq!(Value::Object(entry), on_rec);
        // This build's own command, one word too (set from the CLI or MCP), is marked as a
        // command line and read back as one, never as a script name.
        let own = Site { name: "app".into(), root: root.clone(), proxy_port: Some(5173), command: Some("nodemon".into()), ..Default::default() };
        let mut entry = rec(json!({ "enabled": true, "port": 5170 })).as_object().unwrap().clone();
        site_into_json(&own, &mut entry);
        assert_eq!(entry["dev_server"], json!({ "enabled": true, "port": 5173, "script": "nodemon", "command": "nodemon" }));
        let back = site_from_json(&Value::Object(entry)).unwrap();
        assert_eq!((back.command.as_deref(), back.classic_dev.is_none()), (Some("nodemon"), true));
        // An older build's command line (spaces, a path, no `command` key) is still a command line.
        for cmd in ["npm run dev", "./serve.sh", "bin/dev", "-x"] {
            let old = site_from_json(&rec(json!({ "enabled": true, "port": 5174, "script": cmd }))).unwrap();
            assert_eq!((old.command.as_deref(), old.classic_dev.is_none()), (Some(cmd), true), "{cmd}");
        }
        // The script changed in classic afterwards: classic's merge kept our stale `command`, which
        // no longer matches `script`, so the record is classic's again.
        let stale = site_from_json(&rec(json!({ "enabled": true, "port": 5175, "script": "start", "command": "npm run dev" }))).unwrap();
        assert_eq!((stale.command.as_deref(), stale.classic_dev.as_ref().and_then(|c| c.script.as_deref())), (Some("start"), Some("start")));
        // Classic's shape written for a changed classic dev server (Site → Run): no `command`,
        // runtime kept, port moved.
        let mut entry = rec(json!({ "enabled": true, "port": 5170, "command": "x" })).as_object().unwrap().clone();
        let edited = Site { proxy_port: Some(5180), command: Some("serve".into()), classic_dev: Some(ClassicDev { enabled: true, port: Some(5180), script: Some("serve".into()), runtime: Some("bun".into()) }), ..on.clone() };
        site_into_json(&edited, &mut entry);
        assert_eq!(entry["dev_server"], json!({ "enabled": true, "port": 5180, "script": "serve", "runtime": "bun" }));
        assert_eq!(site_from_json(&Value::Object(entry)).unwrap().classic_dev, edited.classic_dev);
        // A turned-off record of this build's own (a command line) keeps its dev_server on a save.
        let off_own = rec(json!({ "enabled": false, "port": 5176, "script": "npm run dev", "command": "npm run dev" }));
        let s = site_from_json(&off_own).unwrap();
        let mut entry = off_own.as_object().unwrap().clone();
        site_into_json(&Site { favorite: true, ..s }, &mut entry);
        assert_eq!(entry["dev_server"], off_own["dev_server"]);
    }

    // Classic's shouldRunDevServer: a dev server it stored runs (and is proxied) only on a Node
    // framework site with a package.json; it keeps `dev_server` on a site switched to PHP/static.
    #[test]
    fn a_classic_dev_server_runs_only_on_a_node_site() {
        use serde_json::json;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        let rec = |framework: Option<&str>| {
            let mut v = json!({ "name": "app", "root": root.to_string_lossy(), "dev_server": { "enabled": true, "port": 5170, "script": "dev" } });
            if let Some(f) = framework {
                v["framework"] = json!(f);
            }
            site_from_json(&v).unwrap()
        };
        // No package.json: nothing to run.
        assert_eq!(rec(None).dev_server_port(), None);
        std::fs::write(root.join("package.json"), "{}").unwrap();
        assert_eq!(rec(None).dev_server_port(), Some(5170));
        assert_eq!(rec(None).upstream_port(), Some(5170));
        // Switched to static (or PHP) in classic: served from disk, not proxied.
        for f in ["static", "generic", "laravel"] {
            let s = rec(Some(f));
            assert_eq!((s.framework(), s.dev_server_port(), s.upstream_port()), (f.to_string(), None, None), "{f}");
        }
        // This build's own dev server keeps its proxy on any site, as before.
        let own = Site { name: "x".into(), root: d.path().join("php"), proxy_port: Some(5175), command: Some("npm run dev".into()), ..Default::default() };
        assert_eq!(own.upstream_port(), Some(5175));
    }

    #[test]
    fn a_classic_site_keeps_its_hostname_and_its_hosts_line() {
        // #215: "右侧按钮重新加载host中的地址被删除,  对于新创建的站点没事。从旧版本过来的host被删除。"
        // Electron derives the hostname with siteHostSlug, so its `my_app` site answers on
        // `myapp.test` and that is the line in its hosts block. This build used the raw name.
        for (name, host) in [
            ("my_app", "myapp"),
            ("App", "app"),
            ("tp_shop.v2", "tpshop.v2"),
            ("My  Project", "my-project"),
            ("repo.hsi._.id", "repo.hsi.id"),
            ("--a--b--", "a-b"),
            ("___", "site"),
            ("shopToGo", "shoptogo"),
            ("app.demo", "app.demo"),
            // shared/__tests__/site-hostname.test.ts
            ("Hello_World", "helloworld"),
            ("My App", "my-app"),
            ("._.", "site"),
            ("مشروع", "site"),
            // shared/__tests__/site-hostname.test.ts
            ("Hello_World", "helloworld"),
            ("My App", "my-app"),
            ("._.", "site"),
            ("مشروع", "site"),
        ] {
            assert_eq!(super::site_host_slug(name), host, "{name}");
        }
        let site = Site { name: "my_app".into(), ..Default::default() };
        assert_eq!(site.hostname("test"), "myapp.test");
        assert_eq!(Site { domain: Some("my_app.test".into()), ..site.clone() }.hostname("test"), "my_app.test", "a custom domain is kept as typed");
        let cfg = Config { sites: vec![site], ..Default::default() };
        let plan = cfg.hosts_plan(true);
        assert_eq!(plan.names, vec!["myapp.test".to_string()]);
        let hosts = "127.0.0.1 localhost

# BEGIN envkit
127.0.0.1 myapp.test
# END envkit
";
        assert!(crate::os::hosts_file::stale_names(hosts, &plan.wanted(), true).is_empty(), "a sync must not drop the classic site's line");
    }

    #[test]
    fn a_sites_public_names_are_mapped_only_once_confirmed() {
        use serde_json::json;
        // A real internet name hides the real website on this computer: the hosts plan maps it
        // only for a site whose user turned on "Use on this computer" (public_hosts).
        let site = Site { name: "shop".into(), domain: Some("shop.com".into()), aliases: vec!["www.shop.com".into(), "*.shop.com".into(), "admin.shop.test".into()], ..Default::default() };
        assert_eq!(site.public_names("test"), ["shop.com", "www.shop.com"]);
        let off = Config { sites: vec![site.clone()], ..Default::default() };
        let plan = off.hosts_plan(true);
        assert!(plan.domains.is_empty() && !plan.names.contains(&"shop.com".to_string()), "{plan:?}");
        // Not kept either (1.0.12-test.1): a kept name keeps its line, so turning the switch off
        // left `shop.com` in the hosts file until something else rewrote it.
        assert!(plan.skipped.is_empty(), "{plan:?}");
        assert!(plan.names.contains(&"admin.shop.test".to_string()), "a local alias is written either way: {plan:?}");
        let on = Config { sites: vec![Site { public_hosts: true, ..site.clone() }], ..Default::default() };
        assert_eq!(on.hosts_plan(true).domains, ["shop.com", "www.shop.com"]);
        // The block the "on" sync wrote: turning it off makes both names stale, so the sync the
        // switch runs removes them (through the same elevated helper that added them).
        let hosts = "# BEGIN envkit-next (managed by EnvKit; edits inside are replaced)\n127.0.0.1\tadmin.shop.test\n127.0.0.1\tshop.com\n127.0.0.1\twww.shop.com\n# END envkit-next\n";
        assert!(crate::os::hosts_file::stale_names(hosts, &on.hosts_plan(true).wanted(), false).is_empty());
        assert_eq!(crate::os::hosts_file::stale_names(hosts, &plan.wanted(), false), ["shop.com", "www.shop.com"]);
        // Another site that has the switch on still gets a shared name.
        let both = Config { sites: vec![site.clone(), Site { name: "shop2".into(), domain: Some("shop.com".into()), public_hosts: true, ..Default::default() }], ..Default::default() };
        assert_eq!(both.hosts_plan(true).domains, ["shop.com"]);
        // Local names only: nothing public.
        assert!(Site { domain: Some("shop.test".into()), ..site.clone() }.public_names("test").iter().all(|n| n.ends_with(".com")));
        assert!(Site { name: "x".into(), domain: Some("x.dev".into()), ..Default::default() }.public_names("dev").is_empty(), "the configured TLD is local");
        // sites.json: written only when on, read back.
        let mut entry = Map::new();
        site_into_json(&Site { public_hosts: true, ..site.clone() }, &mut entry);
        assert_eq!(entry["public_hosts"], json!(true));
        assert!(site_from_json(&Value::Object(entry)).unwrap().public_hosts);
        let mut entry = Map::new();
        site_into_json(&site, &mut entry);
        assert!(!entry.contains_key("public_hosts"));
    }

    #[test]
    fn lan_ports_are_stored_so_that_an_older_version_reads_the_first() {
        let read = |v: &Value| site_from_json(v).unwrap();
        let old = serde_json::json!({ "name": "shop", "root": "/srv/shop", "lan_port": 8081 });
        let mut site = read(&old);
        assert_eq!((site.lan_ports.clone(), site.lan_ip), (vec![8081], false));
        assert_eq!(site_to_json(&site), old, "one port is written as it always was");
        site.lan_ports.push(8082);
        site.lan_ip = true;
        let new = site_to_json(&site);
        assert_eq!((&new["lan_port"], &new["lan_ports"], &new["lan_ip"]), (&serde_json::json!(8081), &serde_json::json!([8081, 8082]), &Value::Bool(true)));
        assert_eq!(read(&new), site);
        // An older version kept the keys it doesn't know and turned the port off; then a port is
        // set here: the ports of before don't come back.
        let mut entry = new.as_object().unwrap().clone();
        entry.remove("lan_port");
        let mut site = read(&Value::Object(entry.clone()));
        assert!(site.lan_ports.is_empty());
        site.lan_ports = vec![9000];
        site_into_json(&site, &mut entry);
        assert!(entry["lan_port"] == 9000 && !entry.contains_key("lan_ports"), "{entry:?}");
    }

    #[test]
    fn a_disabled_sites_public_names_leave_the_hosts_file() {
        // Review of envkit-releases#256: the sync keeps a disabled site's names (hosts_plan(true)),
        // so its confirmed shop.com kept pointing at 127.0.0.1 with nothing serving it.
        let site = Site { name: "shop".into(), domain: Some("shop.com".into()), aliases: vec!["www.shop.com".into(), "admin.shop.test".into()], public_hosts: true, disabled: true, ..Default::default() };
        let cfg = Config { sites: vec![site.clone()], ..Default::default() };
        let plan = cfg.hosts_plan(true);
        assert!(plan.domains.is_empty() && plan.skipped.is_empty(), "{plan:?}");
        assert!(!plan.names.iter().any(|n| n.ends_with(".com")), "{plan:?}");
        assert!(plan.names.contains(&"admin.shop.test".to_string()), "a disabled site's local names stay as before: {plan:?}");
        let hosts = "# BEGIN envkit-next (managed by EnvKit; edits inside are replaced)
127.0.0.1	admin.shop.test
127.0.0.1	shop.com
127.0.0.1	www.shop.com
# END envkit-next
";
        assert_eq!(crate::os::hosts_file::stale_names(hosts, &plan.wanted(), false), ["shop.com", "www.shop.com"]);
        // Enabled again: mapped again.
        let on = Config { sites: vec![Site { disabled: false, ..site }], ..Default::default() };
        assert_eq!(on.hosts_plan(true).domains, ["shop.com", "www.shop.com"]);
    }

    #[test]
    fn a_leaf_carries_a_public_name_only_once_confirmed_and_never_a_reserved_one() {
        // Review of envkit-releases#256: an unconfirmed github.com (a cloned envkit.json) got a
        // leaf a browser trusts under a CA without name constraints.
        let site = Site { name: "shop".into(), domain: Some("github.com".into()), aliases: vec!["objects.githubusercontent.com".into(), "shop.com".into(), "*.shop.com".into(), "admin.shop.test".into(), "*.tenants.test".into()], ..Default::default() };
        let (primary, aliases) = site.cert_names("test");
        assert_eq!(primary, "shop.test", "the primary falls back to the site's own name");
        assert_eq!(aliases, ["admin.shop.test", "*.tenants.test"]);
        let (primary, aliases) = Site { public_hosts: true, ..site.clone() }.cert_names("test");
        assert_eq!(primary, "shop.test", "confirmed or not, never a domain EnvKit needs");
        assert_eq!(aliases, ["shop.com", "*.shop.com", "admin.shop.test", "*.tenants.test"]);
        let mine = Site { name: "shop".into(), domain: Some("shop.com".into()), public_hosts: true, ..Default::default() };
        assert_eq!(mine.cert_names("test"), ("shop.com".to_string(), vec![]));
        assert_eq!(Site { public_hosts: false, ..mine }.cert_names("test").0, "shop.test");
        // A local site is untouched.
        let local = Site { name: "blog".into(), domain: Some("blog.dev".into()), aliases: vec!["api.blog.dev".into()], ..Default::default() };
        assert_eq!(local.cert_names("dev"), ("blog.dev".to_string(), vec!["api.blog.dev".to_string()]));
    }

    #[test]
    fn a_domain_envkit_needs_is_refused_with_the_reason() {
        let cfg = Config::default();
        for h in ["github.com", "API.GitHub.com", "*.githubusercontent.com", "nodejs.org", "x.envkit.net"] {
            let why = cfg.reserved_host(h).unwrap_or_else(|| panic!("{h} accepted"));
            assert!(why.contains("EnvKit itself needs"), "{h}: {why}");
        }
        assert_eq!(cfg.reserved_host("shop.com"), None);
        assert_eq!(cfg.reserved_host("mygithub.com"), None);
    }

    #[test]
    fn hostnames_are_lower_case_and_reserved_names_are_refused() {
        // The name keeps its case (Electron's `App`), the hostname never does.
        let app = Site { name: "App".into(), ..Default::default() };
        assert_eq!(app.hostname("test"), "app.test");
        assert_eq!(Site { domain: Some(" Shop.Example.COM ".into()), ..app.clone() }.hostname("test"), "shop.example.com");
        let mut cfg = Config { sites: vec![app, Site { name: "blog".into(), aliases: vec!["www.blog.test".into()], ..Default::default() }], ..Default::default() };
        assert_eq!(cfg.host_owner("APP.test", None).map(|s| s.name.as_str()), Some("App"));
        assert_eq!(cfg.host_owner("app.test", Some("App")).map(|s| s.name.as_str()), None);
        assert_eq!(cfg.host_owner("WWW.blog.test", Some("App")).map(|s| s.name.as_str()), Some("blog"));
        for own in ["localhost", "LOCALHOST", "127.0.0.1", "*.localhost", "ip6-localhost", "localhost.localdomain"] {
            assert!(cfg.reserved_host(own).is_some_and(|m| m.contains("always means this computer")), "{own}");
        }
        assert_eq!(cfg.reserved_host("shop.localhost"), None, "a name under .localhost is a site's to take");
        // A LAN address typed as the domain.
        for ip in ["192.168.1.10", "10.0.0.5", "fe80::1"] {
            assert_eq!(cfg.reserved_host(ip), Some(ip_address_refusal(ip)), "{ip}");
            assert!(!cfg.reserved_host(ip).unwrap().contains("always means this computer"), "{ip}");
        }
        assert!(cfg.reserved_host("::1").is_some_and(|m| m.contains("always means this computer")));
        // A tool's address is reserved only while EnvKit serves the tool.
        cfg.phpmyadmin = PhpMyAdmin { enabled: false, path: "/pma".into(), hostname: "phpmyadmin.test".into(), ..cfg.phpmyadmin.clone() };
        assert_eq!(cfg.reserved_host("phpmyadmin.test"), None);
        cfg.phpmyadmin.enabled = true;
        assert_eq!(cfg.reserved_host("PhpMyAdmin.test").unwrap(), "phpmyadmin.test is phpMyAdmin's address. Pick another hostname.");
        cfg.pgadmin = AdminUi { enabled: true, hostname: "pgadmin.test".into(), ..cfg.pgadmin.clone() };
        cfg.mongo_express = AdminUi { enabled: true, hostname: "mongo.test".into(), ..cfg.mongo_express.clone() };
        assert!(cfg.reserved_host("pgadmin.test").unwrap().contains("pgAdmin"));
        assert!(cfg.reserved_host("mongo.test").unwrap().contains("mongo-express"));
        assert_eq!(cfg.reserved_host("shop.test"), None);
    }

    #[test]
    fn site_names_follow_electron() {
        // "App", "Web" and "app.demo" were refused; Electron takes them.
        for ok in ["hello", "my-app", "a1", "App", "Web", "app.demo", "shopToGo", "my_site"] {
            assert!(validate_site_name(ok).is_ok(), "{ok}");
        }
        // A leading `_` is EnvKit's own (`_localhost`, `_share-fallback`, `_phpmyadmin` certs and logs).
        for bad in ["", "-a", "a-", ".", "..", ".env", "a.", "a b", "a;rm", "a/b", "_localhost", "_share-fallback", "_x", &"x".repeat(64)] {
            assert!(validate_site_name(bad).is_err(), "{bad}");
        }
        assert_eq!(safe_site_name(" My App! ", Path::new("/x/y")), "MyApp");
        assert_eq!(safe_site_name("", Path::new("/x/app.demo")), "app.demo");
        assert_eq!(safe_site_name("!!", Path::new("/")), "site");
    }

    #[test]
    fn a_folder_name_in_another_script_leaves_a_valid_site_name() {
        // Real messages: `invalid site name "-be": use letters,
        // digits, dots, hyphens and underscores`, and "-fe": what was left of the folders' names.
        for (folder, name) in [("متجر-be", "be"), ("متجر-fe", "fe"), ("shop-متجر", "shop"), ("-be", "be"), ("_shop", "shop"), ("متجر-", "site"), ("my_app.v2", "my_app.v2")] {
            let d = tempfile::tempdir().unwrap();
            let root = d.path().join(folder);
            std::fs::create_dir(&root).unwrap();
            let store = ConfigStore::open(&d.path().join("config.toml")).unwrap();
            let site = store.add_site(Site { name: folder.into(), root, ..Default::default() }).unwrap();
            assert_eq!(site.name, name, "{folder}");
        }
    }

    #[test]
    fn add_and_remove_site() {
        let d = tempfile::tempdir().unwrap();
        let store = ConfigStore::open(&d.path().join("config.toml")).unwrap();
        std::fs::create_dir(d.path().join("hello")).unwrap();
        let site = Site { name: "hello".into(), root: d.path().join("hello"), doc_root: String::new(), ..Default::default() };
        store.add_site(site.clone()).unwrap();
        assert!(matches!(store.add_site(site), Err(ConfigError::SiteExists(_))));
        // Another name with the same hostname is refused, as classic does (#215 review).
        for twin in ["Hello", "hel_lo", "He_l_lo"] {
            let s = Site { name: twin.into(), root: d.path().to_path_buf(), doc_root: String::new(), ..Default::default() };
            match store.add_site(s) {
                Err(ConfigError::Invalid(m)) => assert_eq!(m, "Hostname hello.test is already used by site \"hello\"", "{twin}"),
                other => panic!("{twin}: {other:?}"),
            }
        }
        let missing = Site { name: "nope".into(), root: d.path().join("missing"), doc_root: String::new(), ..Default::default() };
        assert!(matches!(store.add_site(missing), Err(ConfigError::NoFolder(_))));
        store.remove_site("hello").unwrap();
        assert!(matches!(store.remove_site("hello"), Err(ConfigError::NoSuchSite(_))));
    }

    #[test]
    fn site_paths() {
        let s = Site { name: "app".into(), root: "/srv/app".into(), doc_root: "public".into(), ..Default::default() };
        assert_eq!(s.hostname("test"), "app.test");
        assert_eq!(s.served_dir(), PathBuf::from("/srv/app/public"));
    }

    #[test]
    fn php_ports_are_sticky_and_skip_used_ports() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        let store = ConfigStore::open(&p).unwrap();
        store.update(|c| {
            c.ports.php_fpm = 9000;
            c.ports.redis = 9001;
            Ok(())
        })
        .unwrap();
        assert_eq!(store.php_port("8.2").unwrap(), 9002);
        assert_eq!(store.php_port("8.3").unwrap(), 9003);
        assert_eq!(store.php_port("8.2").unwrap(), 9002);
        // Persisted: a restart keeps the same ports.
        assert_eq!(ConfigStore::open(&p).unwrap().php_port("8.3").unwrap(), 9003);
    }

    #[test]
    fn mysql_root_password_saved_cleared_and_hidden() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("config.toml");
        std::fs::write(&p, "[services.mysql]\nport = 3306\n").unwrap();
        let store = ConfigStore::open(&p).unwrap();
        assert_eq!(store.get().mysql_root_password, None);
        store.update(|c| {
            c.mysql_root_password = Some("s3cret".into());
            Ok(())
        })
        .unwrap();
        assert!(std::fs::read_to_string(&p).unwrap().contains("root_password = \"s3cret\""));
        assert_eq!(ConfigStore::open(&p).unwrap().get().mysql_root_password.as_deref(), Some("s3cret"));
        let json = serde_json::to_string(&store.get()).unwrap();
        assert!(json.contains("\"mysql_root_password\":\"(saved)\"") && !json.contains("s3cret"), "{json}");
        store.update(|c| {
            c.mysql_root_password = None;
            Ok(())
        })
        .unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("root_password") && text.contains("port = 3306"), "{text}");
    }

    #[test]
    fn mysql_instances_round_trip_with_quoted_versions() {
        use crate::databases::mysql_instances::Instance;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        // Electron writes them as sub-tables; both forms read.
        std::fs::write(&p, "[services.mysql.instances.\"5.7.44\"]\nport = 3308\n").unwrap();
        let store = ConfigStore::open(&p).unwrap();
        assert_eq!(store.get().mysql_instances["5.7.44"], Instance { port: 3308, autostart: false });
        store
            .update(|c| {
                c.mysql_instances.insert("10.11.19".into(), Instance { port: 3307, autostart: true });
                Ok(())
            })
            .unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("\"10.11.19\" = { port = 3307, autostart = true }"), "{text}");
        let again = ConfigStore::open(&p).unwrap().get().mysql_instances;
        assert_eq!(again.len(), 2);
        assert_eq!(again["10.11.19"], Instance { port: 3307, autostart: true });
        store
            .update(|c| {
                c.mysql_instances.remove("5.7.44");
                Ok(())
            })
            .unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("5.7.44"));
    }

    // envkit-releases#275: "Mariadb does not automatically start; other services such as valkey,
    // Redis, Typesense, nginx e.t.c start automatically". Its switch is `mysql`, so the name in
    // the launch log and in "Nothing to start: …" has to say MariaDB too.
    #[test]
    fn the_mariadb_unit_s_switch_names_mariadb() {
        let label = |id: &str| SERVICE_KEYS.iter().find(|(k, _)| *k == service_key(id)).map(|(_, l)| *l);
        assert_eq!(label("mariadb"), Some("MySQL / MariaDB"));
        assert_eq!(label("redis"), Some("Redis"));
    }

    // Settings → Services shows a switch for the runtimes too (Python, Rust, …); turning one off
    // must stick, under the key Electron writes (they came back on).
    #[test]
    fn runtime_switches_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        std::fs::write(&p, "[services.go]\nenabled = false\n").unwrap();
        let store = ConfigStore::open(&p).unwrap();
        assert!(store.get().services_off.contains("go"));
        store
            .update(|c| {
                for k in ["python", "rust", "nodejs", "adminer"] {
                    c.services_off.insert(k.into());
                }
                c.services_off.remove("go");
                Ok(())
            })
            .unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        for k in ["python", "rust", "nodejs", "adminer"] {
            assert!(text.contains(&format!("[services.{k}]\nenabled = false")), "{text}");
        }
        let off = ConfigStore::open(&p).unwrap().get().services_off;
        assert!(off.contains("python") && off.contains("rust") && !off.contains("go"), "{off:?}");
    }

    #[test]
    fn an_outside_edit_is_read_again_and_our_own_save_is_not() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.toml");
        std::fs::write(&p, "[general]\ntld = \"test\"\n").unwrap();
        let store = ConfigStore::open(&p).unwrap();
        assert!(!store.reload_if_changed());
        store.update(|c| { c.tld = "local".into(); Ok(()) }).unwrap();
        assert!(!store.reload_if_changed(), "our own save");
        std::fs::write(&p, "[general]\ntld = \"dev\"\n").unwrap();
        assert!(store.reload_if_changed());
        assert_eq!(store.get().tld, "dev");
        std::fs::write(&p, "[general\n").unwrap();
        assert!(!store.reload_if_changed(), "mid-save: left alone");
        assert_eq!(store.get().tld, "dev");
        assert!(p.exists(), "not moved aside");
        let root = d.path().join("shop");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(d.path().join("sites.json"), serde_json::to_string(&serde_json::json!([{ "name": "shop", "root": root }])).unwrap()).unwrap();
        assert!(store.reload_if_changed());
        assert_eq!(store.get().sites.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["shop"]);
    }

    #[test]
    fn backup_database_round_trips_and_is_absent_by_default() {
        let plain = site_from_json(&serde_json::json!({ "name": "api", "root": "/p/api" })).unwrap();
        assert_eq!(plain.backup_database, None);
        assert!(site_to_json(&plain).get("backup_database").is_none());
        let chosen = Site { backup_database: Some(serde_json::json!({ "engine": "postgres", "name": "crm" })), ..plain };
        let v = site_to_json(&chosen);
        assert_eq!(v["backup_database"], serde_json::json!({ "engine": "postgres", "name": "crm" }));
        assert_eq!(site_from_json(&v).unwrap(), chosen);
        let mut entry = v.as_object().unwrap().clone();
        site_into_json(&Site { backup_database: None, ..chosen }, &mut entry);
        assert!(!entry.contains_key("backup_database"));
    }

    #[test]
    fn the_share_and_start_keys_round_trip_and_stay_absent_at_their_defaults() {
        let v = serde_json::json!({ "name": "shop", "root": "/p/shop", "share_allow": ["telescope", "a-later-id"],
            "share_allowed_mail": ["a@b.co"], "not_started": true, "resleep": true });
        let site = site_from_json(&v).unwrap();
        assert_eq!(site.share_allow, ["telescope", "a-later-id"], "an id this build doesn't know is kept");
        assert!(site.not_started && site.resleep && site.share_allowed_mail == ["a@b.co"]);
        let mut entry = serde_json::Map::new();
        site_into_json(&site, &mut entry);
        for k in ["share_allow", "share_allowed_mail", "not_started", "resleep"] {
            assert_eq!(entry[k], v[k], "{k}");
        }
        // A list nobody can read is a list all the same: it must not turn into "everybody".
        for (raw, kept) in [(serde_json::json!("a@b.co"), 1), (serde_json::json!([7]), 1), (serde_json::json!({}), 1), (serde_json::json!([]), 0), (serde_json::json!(null), 0)] {
            let mut v = v.clone();
            v["share_allowed_mail"] = raw.clone();
            let list = site_from_json(&v).unwrap().share_allowed_mail;
            assert_eq!(list.len(), kept, "{raw}");
            assert_eq!(crate::sharing::share_tunnel::mail_list(&list).is_err(), kept == 1, "{raw}: such a share doesn't start");
        }
        let mut same = entry.clone();
        site_into_json(&Site { name: "shop".into(), root: "/p/shop".into(), ..Default::default() }, &mut same);
        for k in ["share_allow", "share_allowed_mail", "not_started", "resleep"] {
            assert!(!same.contains_key(k), "{k}");
        }
    }
}
