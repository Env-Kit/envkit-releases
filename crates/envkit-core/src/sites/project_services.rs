//! envkit.json's `services` (envkit-releases#273): the servers a project uses with their version
//! and port, so a teammate who clones it gets the same setup:
//! `"services": { "mariadb": { "version": "12.3", "port": 3307 } }`, needs `"schema": 4`.
//!
//! Pure: the machine's facts come in through [`Fact`]. The file is untrusted: an id outside
//! [`KNOWN`] and any other unknown key inside the section is left out with a note, a version is
//! digits and dots and a port 1-65535. Services are shared by every site, so a plan only ever
//! offers to install a service this machine does not have; another version or port is a note
//! saying where to change it.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::services::installer::{is_prerelease, version_key};
use crate::sites::project_plan::{Item, Reason};
use crate::sites::project_tasks::{as_integer, describe, Collector};

pub const SERVICES_SCHEMA: i64 = 4;
const KEYS: [&str; 2] = ["version", "port"];
const MAX_VERSION: usize = 32;
/// The most ignored keys a plan names, and how much of each (the file is untrusted).
const MAX_IGNORED: usize = 20;
const MAX_IGNORED_KEY: usize = 80;

/// A service the section may name.
pub struct Known {
    pub id: &'static str,
    pub label: &'static str,
    /// What the engine installs and supervises it as (MySQL and MariaDB are one).
    pub unit: &'static str,
    /// The one to use where this has no build.
    pub closest: Option<&'static str>,
    /// Its version is a number worth sharing (MinIO's is "latest", SILO's a build date).
    pub versioned: bool,
}

const fn known(id: &'static str, label: &'static str, unit: &'static str, closest: Option<&'static str>, versioned: bool) -> Known {
    Known { id, label, unit, closest, versioned }
}

pub const KNOWN: [Known; 16] = [
    known("mysql", "MySQL", "mariadb", None, true),
    known("mariadb", "MariaDB", "mariadb", None, true),
    known("postgres", "PostgreSQL", "postgres", None, true),
    known("mongodb", "MongoDB", "mongodb", None, true),
    known("redis", "Redis", "redis", None, true),
    known("valkey", "Valkey", "valkey", Some("redis"), true),
    known("memcached", "Memcached", "memcached", None, true),
    known("typesense", "Typesense", "typesense", Some("meilisearch"), true),
    known("meilisearch", "Meilisearch", "meilisearch", None, true),
    known("opensearch", "OpenSearch", "opensearch", None, true),
    known("mailpit", "Mailpit", "mailpit", None, true),
    known("minio", "MinIO", "minio", None, false),
    known("silo", "SILO", "silo", None, false),
    known("rustfs", "RustFS", "rustfs", None, true),
    known("rabbitmq", "RabbitMQ", "rabbitmq", None, true),
    known("mercure", "Mercure", "mercure", None, true),
];

pub fn find(id: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.id == id)
}

/// One entry of the section. `id` is always a [`KNOWN`] one, `version` "major" or "major.minor".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub id: &'static str,
    pub version: Option<String>,
    pub port: Option<u16>,
}

impl Service {
    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        if let Some(v) = &self.version {
            o.insert("version".into(), Value::from(v.clone()));
        }
        if let Some(p) = self.port {
            o.insert("port".into(), Value::from(p));
        }
        Value::Object(o)
    }
}

/// `12.3.4` → `12.3`, `18.4` → `18.4`; None for a version that is not a number ("latest").
pub fn major_minor(v: &str) -> Option<String> {
    let head: &str = v.split(|c: char| !c.is_ascii_digit() && c != '.').next().unwrap_or("");
    let parts: Vec<&str> = head.split('.').filter(|p| !p.is_empty()).take(2).collect();
    (!parts.is_empty()).then(|| parts.join("."))
}

fn version_ok(s: &str) -> bool {
    s.len() <= MAX_VERSION && s.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn ignore(ignored: &mut Vec<String>, key: String) {
    if ignored.len() < MAX_IGNORED {
        let short: String = key.chars().filter(|c| !c.is_control()).take(MAX_IGNORED_KEY).collect();
        ignored.push(short);
    }
}

/// The section, and the keys in it this build does not know (`services.foo`,
/// `services.redis.password`): those are left out, not errors.
pub(crate) fn parse(c: &mut Collector, raw: &Value) -> (Option<Vec<Service>>, Vec<String>) {
    let mut ignored = vec![];
    let Some(obj) = c.object(raw, "services") else { return (None, ignored) };
    let mut out = vec![];
    for (id, entry) in obj {
        let Some(k) = find(id) else {
            ignore(&mut ignored, format!("services.{id}"));
            continue;
        };
        let path = format!("services.{id}");
        let Some(o) = c.object(entry, &path) else { continue };
        for key in o.keys().filter(|x| !KEYS.contains(&x.as_str())) {
            ignore(&mut ignored, format!("{path}.{key}"));
        }
        let mut s = Service { id: k.id, version: None, port: None };
        if let Some(v) = o.get("version") {
            let p = format!("{path}.version");
            match c.string(v, &p, 1, None) {
                Some(t) if version_ok(&t) => s.version = major_minor(&t),
                Some(t) => c.add(&p, format!("expected a version like \"8.4\", got {}", describe(&Value::from(t)))),
                None => {}
            }
        }
        if let Some(v) = o.get("port") {
            let p = format!("{path}.port");
            match as_integer(v) {
                None => c.add(&p, format!("expected an integer, got {}", describe(v))),
                Some(n) => match u16::try_from(n).ok().filter(|n| *n > 0) {
                    Some(n) => s.port = Some(n),
                    None => c.add(&p, "must be between 1 and 65535"),
                },
            }
        }
        out.push(s);
    }
    (Some(out), ignored)
}

/// envkit.local.json's entries over the shared ones, field by field; the ids it decided.
pub fn merge(base: Option<Vec<Service>>, local: &[Service]) -> (Vec<Service>, Vec<&'static str>) {
    let mut out = base.unwrap_or_default();
    for l in local {
        match out.iter_mut().find(|s| s.id == l.id) {
            Some(s) => {
                s.version = l.version.clone().or(s.version.take());
                s.port = l.port.or(s.port);
            }
            None => out.push(l.clone()),
        }
    }
    (out, local.iter().map(|l| l.id).collect())
}

/// One server of a service here: the active version on the service's port, or another
/// MySQL/MariaDB version on its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub version: String,
    pub port: u16,
    pub running: bool,
}

/// What this machine has of one [`KNOWN`] service.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fact {
    pub id: &'static str,
    /// The versions EnvKit can install here.
    pub offered: Vec<String>,
    /// The one an install without a version gets.
    pub default: Option<String>,
    pub installed: Vec<String>,
    pub servers: Vec<Server>,
    /// The port the service is set to, installed or not.
    pub port: Option<u16>,
    /// It comes from the system's packages (Linux): EnvKit does not install it.
    pub system: bool,
    /// Another MySQL/MariaDB runs as the main server: this one would be installed next to it.
    pub beside: Option<String>,
    /// MinIO after "Switch to SILO": SILO answers on its port.
    pub replaced: bool,
}

impl Fact {
    fn available(&self) -> bool {
        self.system || !self.offered.is_empty() || !self.installed.is_empty()
    }
}

fn numbers(v: &str) -> Vec<u64> {
    major_minor(v).map(|m| m.split('.').map(|p| p.parse().unwrap_or(u64::MAX)).collect()).unwrap_or_default()
}

/// Whether version `have` is the `want` (major or major.minor) of the file. PostgreSQL's second
/// number is a patch release since 10 (18.4 and 18.7 read the same data), so only 18 counts.
pub fn same_version(id: &str, want: &str, have: &str) -> bool {
    let (w, h) = (numbers(want), numbers(have));
    let n = if id == "postgres" && w.first().is_some_and(|m| *m >= 10) { 1 } else { w.len() };
    !w.is_empty() && h.len() >= n && w[..n] == h[..n]
}

fn newest<'a>(list: impl Iterator<Item = &'a String> + Clone) -> Option<&'a String> {
    let by = |a: &&String, b: &&String| version_key(a).cmp(&version_key(b));
    list.clone().filter(|v| !is_prerelease(v)).max_by(by).or_else(|| list.max_by(by))
}

/// The version to install for `want`: the newest one offered of it (of PostgreSQL's major), else
/// None. Without a version, the service's default.
pub fn pick(known: &Known, want: Option<&str>, fact: &Fact) -> Option<String> {
    match want.filter(|_| known.versioned) {
        Some(w) => newest(fact.offered.iter().filter(|v| same_version(known.id, w, v))).cloned(),
        None => fact.default.clone().filter(|d| fact.offered.contains(d)).or_else(|| newest(fact.offered.iter()).cloned()),
    }
}

/// "12.3 · :3307", as the plan's columns show a version and a port.
fn shown(version: Option<&str>, port: Option<u16>) -> String {
    let parts: Vec<String> = version.map(str::to_string).into_iter().chain(port.map(|p| format!(":{p}"))).collect();
    parts.join(" · ")
}

fn os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        _ => "Linux",
    }
}

/// The plan rows, one per listed service.
pub fn plan(services: &[Service], facts: &[Fact]) -> Vec<Item> {
    services.iter().filter_map(|s| Some(plan_one(s, find(s.id)?, facts))).collect()
}

fn plan_one(s: &Service, k: &Known, facts: &[Fact]) -> Item {
    let none = Fact { id: k.id, ..Default::default() };
    let fact = facts.iter().find(|f| f.id == k.id).unwrap_or(&none);
    let want_version = s.version.as_deref().filter(|_| k.versioned);
    let wanted = shown(want_version, s.port);
    let item = |current: Option<String>, wanted: String, state: &'static str| Item { kind: "service", key: format!("service:{}", k.id), current, wanted, state, ..Default::default() };

    if fact.installed.is_empty() {
        let named = if wanted.is_empty() { k.label.to_string() } else { wanted.clone() };
        let blocked = |reason: Reason| Item { reason: Some(reason), ..item(None, named.clone(), "blocked") };
        if !fact.available() {
            let closest = k.closest.and_then(find).filter(|c| facts.iter().any(|f| f.id == c.id && f.available()));
            return blocked(match closest {
                Some(c) => Reason::new("serviceNotOnOsClosest", &[("service", k.label), ("os", os_name()), ("closest", c.label)]),
                None => Reason::new("serviceNotOnOs", &[("service", k.label), ("os", os_name())]),
            });
        }
        if fact.system {
            return blocked(Reason::new("serviceSystemPackage", &[("service", k.label)]));
        }
        let Some(version) = pick(k, want_version, fact) else {
            return blocked(Reason::new("serviceVersionNotOffered", &[("service", k.label), ("version", want_version.unwrap_or("")), ("versions", &fact.offered.join(", "))]));
        };
        let mut row = item(None, shown(k.versioned.then_some(version.as_str()), s.port), "change");
        row.reason = match (&fact.beside, s.port, fact.port) {
            (Some(main), ..) => Some(Reason::new("serviceInstallBeside", &[("service", k.label), ("main", main)])),
            (None, Some(want), Some(port)) if want != port => Some(Reason::new("serviceInstallPort", &[("service", k.label), ("port", &port.to_string()), ("wanted", &want.to_string())])),
            _ => None,
        };
        row.install = Some(version);
        return row;
    }

    let version_ok = |v: &str| want_version.is_none_or(|w| same_version(k.id, w, v));
    let port_ok = |p: u16| s.port.is_none_or(|w| w == p);
    let show = |v: &Server| shown(k.versioned.then_some(v.version.as_str()), Some(v.port));
    if let Some(hit) = fact.servers.iter().find(|v| version_ok(&v.version) && port_ok(v.port)) {
        return item(Some(show(hit)), if wanted.is_empty() { show(hit) } else { wanted }, "same");
    }
    let differs = |current: String, reason: Reason| Item { reason: Some(reason), ..item(Some(current), wanted.clone(), "differs") };
    // The right version on another port.
    if let Some(v) = fact.servers.iter().find(|v| version_ok(&v.version)) {
        let (port, want) = (v.port.to_string(), s.port.unwrap_or(v.port).to_string());
        return differs(show(v), Reason::new("serviceOtherPort", &[("service", k.label), ("port", &port), ("wanted", &want)]));
    }
    let Some(active) = fact.servers.first() else {
        let have = fact.installed.join(", ");
        return differs(have.clone(), Reason::new("serviceNoneActive", &[("service", k.label), ("have", &have)]));
    };
    let version = want_version.unwrap_or("");
    let params = [("service", k.label), ("have", active.version.as_str()), ("version", version)];
    // Installed next to the active one, or not at all: both changed in Services, by hand.
    let code = if fact.installed.iter().any(|v| version_ok(v)) { "serviceOtherActive" } else { "serviceOtherVersion" };
    differs(show(active), Reason::new(code, &params))
}

// ── export: which services a project uses ────────────────────────────────────

/// What a project's config points at on this computer: any of `ids`, on `port` (None = the
/// service's main server).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub ids: &'static [&'static str],
    pub port: Option<u16>,
}

const SQL: &[&str] = &["mysql", "mariadb"];
const POSTGRES: &[&str] = &["postgres"];
const REDIS: &[&str] = &["redis", "valkey"];
const S3: &[&str] = &["silo", "minio", "rustfs"];

/// The port a `host[:port]` or URL names when it is on this computer.
fn endpoint(value: &str, default: u16) -> Option<u16> {
    let v = value.trim();
    if v.contains("://") {
        let u = url::Url::parse(v).ok()?;
        let (local, _) = crate::sites::site_clone::db_host(u.host_str().filter(|h| !h.is_empty())?);
        return local.then(|| u.port().unwrap_or(default));
    }
    let (local, port) = crate::sites::site_clone::db_host(v);
    local.then(|| port.unwrap_or(default))
}

const DRIVERS: [&str; 6] = ["CACHE_STORE", "CACHE_DRIVER", "SESSION_DRIVER", "QUEUE_CONNECTION", "BROADCAST_CONNECTION", "BROADCAST_DRIVER"];

/// The services a project's env names on this computer, besides its SQL database. A Laravel
/// `.env` carries REDIS_HOST and MEMCACHED_HOST whether it uses them or not, so with its driver
/// keys present only a driver that says so counts.
pub fn uses(env: &BTreeMap<String, String>) -> Vec<Use> {
    let get = |k: &str| env.get(k).map(|v| v.trim()).filter(|v| !v.is_empty() && *v != "null");
    let mut out: Vec<Use> = vec![];
    // EnvKit serves its Mercure hub at https://mercure.test, whatever port the hub is on.
    let hub = get("MERCURE_URL").and_then(|u| url::Url::parse(u).ok());
    if hub.is_some_and(|u| u.host_str() == Some("mercure.test")) {
        out.push(Use { ids: &["mercure"], port: None });
    }
    let mut add = |ids: &'static [&'static str], port: Option<u16>| {
        if let Some(port) = port {
            let u = Use { ids, port: Some(port) };
            if !out.contains(&u) {
                out.push(u);
            }
        }
    };
    let drivers: Vec<&str> = DRIVERS.iter().filter_map(|k| get(k)).collect();
    let driver = |name: &str| drivers.iter().any(|d| d.eq_ignore_ascii_case(name));
    // HOST + PORT, when `named` (a driver asks for it) or no driver keys decide and HOST is set.
    let host_port = |host: &str, port: &str, named: bool, default: u16| -> Option<u16> {
        let h = get(host);
        if !(named || drivers.is_empty() && h.is_some()) {
            return None;
        }
        let port = get(port).and_then(|p| p.parse().ok()).unwrap_or(default);
        endpoint(h.unwrap_or("127.0.0.1"), port)
    };
    let url = |keys: &[&str], default: u16| keys.iter().filter_map(|k| get(k)).find_map(|v| endpoint(v, default));
    let messenger = |scheme: &str, default: u16| get("MESSENGER_TRANSPORT_DSN").filter(|v| v.starts_with(scheme)).and_then(|v| endpoint(v, default));

    match get("REDIS_URL") {
        Some(u) => add(REDIS, endpoint(u, 6379)),
        None => add(REDIS, host_port("REDIS_HOST", "REDIS_PORT", driver("redis"), 6379)),
    }
    add(REDIS, messenger("redis://", 6379));
    add(&["memcached"], host_port("MEMCACHED_HOST", "MEMCACHED_PORT", driver("memcached"), 11211));
    let mongo = url(&["MONGODB_URI", "MONGO_URL", "MONGODB_URL", "MONGO_URI"], 27017);
    let mongo_db = || {
        get("DB_CONNECTION").filter(|c| *c == "mongodb")?;
        endpoint(get("DB_HOST").unwrap_or("127.0.0.1"), get("DB_PORT").and_then(|p| p.parse().ok()).unwrap_or(27017))
    };
    add(&["mongodb"], mongo.or_else(mongo_db));
    let scout = get("SCOUT_DRIVER");
    let search = |name: &str, host: &str| scout.map_or(get(host).is_some(), |d| d == name);
    if search("typesense", "TYPESENSE_HOST") {
        let port = get("TYPESENSE_PORT").and_then(|p| p.parse().ok()).unwrap_or(8108);
        add(&["typesense"], endpoint(get("TYPESENSE_HOST").unwrap_or("127.0.0.1"), port));
    }
    if search("meilisearch", "MEILISEARCH_HOST") {
        add(&["meilisearch"], endpoint(get("MEILISEARCH_HOST").unwrap_or("127.0.0.1"), 7700));
    }
    add(&["opensearch"], url(&["OPENSEARCH_URL", "OPENSEARCH_HOST", "OPENSEARCH_HOSTS", "ELASTICSEARCH_URL", "ELASTICSEARCH_HOST"], 9200));
    // Mail to Mailpit: only its SMTP port tells it from another local mail server.
    let smtp = get("MAIL_MAILER").or(get("MAIL_DRIVER")).is_none_or(|m| m == "smtp");
    for (host, port) in [("MAIL_HOST", "MAIL_PORT"), ("SMTP_HOST", "SMTP_PORT")] {
        if let (true, Some(h), Some(p)) = (smtp, get(host), get(port).and_then(|p| p.parse().ok())) {
            add(&["mailpit"], endpoint(h, p));
        }
    }
    add(&["mailpit"], get("MAILER_DSN").filter(|v| v.starts_with("smtp://")).and_then(|v| endpoint(v, 25)));
    add(S3, url(&["AWS_ENDPOINT", "AWS_ENDPOINT_URL", "AWS_ENDPOINT_URL_S3", "S3_ENDPOINT", "MINIO_ENDPOINT"], 0));
    add(&["mercure"], url(&["MERCURE_URL"], 80));
    add(&["rabbitmq"], url(&["RABBITMQ_URL", "AMQP_URL"], 5672).or_else(|| messenger("amqp://", 5672)).or_else(|| host_port("RABBITMQ_HOST", "RABBITMQ_PORT", driver("rabbitmq"), 5672)));
    out
}

/// The SQL server a project's own config connects to, when it is on this computer.
fn database_use(root: &std::path::Path, env: &BTreeMap<String, String>) -> Option<Use> {
    let db = crate::sites::doctor::site_database_detail(root)?;
    let ids = if db.engine == "mysql" { SQL } else { POSTGRES };
    let host = match db.source {
        // phpBB's and Flarum's reader already refuses a remote host.
        "config.php" => None,
        "wp-config.php" => crate::sites::site_clone::wp_define(&std::fs::read_to_string(root.join("wp-config.php")).unwrap_or_default(), "DB_HOST"),
        _ if db.from_url => env.get("DATABASE_URL").and_then(|u| url::Url::parse(u).ok()).and_then(|u| u.host_str().map(str::to_string)),
        _ => env.get("DB_HOST").cloned(),
    };
    let (local, port) = crate::sites::site_clone::db_host(host.as_deref().unwrap_or(""));
    local.then(|| Use { ids, port: db.port.or(port) })
}

/// A project's env files, a later one winning (Laravel reads `.env` alone).
fn project_env(dir: &std::path::Path, laravel: bool) -> BTreeMap<String, String> {
    let files: &[&str] = if laravel { &[".env"] } else { &[".env", ".env.local"] };
    let mut env = BTreeMap::new();
    for f in files {
        if let Ok(text) = std::fs::read_to_string(dir.join(f)) {
            env.extend(crate::sites::doctor::env_values(&text));
        }
    }
    env
}

/// Everything the project in `dir` uses on this computer, its database first.
pub fn project_uses(dir: &std::path::Path, laravel: bool) -> Vec<Use> {
    let env = project_env(dir, laravel);
    database_use(dir, &env).into_iter().chain(uses(&env)).collect()
}

/// The section to export: each use matched with the EnvKit server on that port. One EnvKit does
/// not run (another program's port, a service that is not installed) is left out.
pub fn exported(uses: &[Use], facts: &[Fact]) -> Vec<Service> {
    let mut out: Vec<Service> = vec![];
    for u in uses {
        let mut hits: Vec<(&Known, &Server)> = vec![];
        for id in u.ids {
            let (Some(k), Some(f)) = (find(id), facts.iter().find(|f| f.id == *id && !f.replaced)) else { continue };
            // The main server is the one on the service's own port.
            hits.extend(f.servers.iter().filter(|s| u.port.map_or(f.port == Some(s.port), |p| p == s.port)).map(|s| (k, s)));
        }
        // Redis and Valkey may be set to the same port: the one that runs is the one used.
        let Some((k, s)) = hits.iter().find(|(_, s)| s.running).or(hits.first()) else { continue };
        if !out.iter().any(|x| x.id == k.id) {
            out.push(Service { id: k.id, version: major_minor(&s.version).filter(|_| k.versioned), port: Some(s.port) });
        }
    }
    out.sort_by_key(|s| KNOWN.iter().position(|k| k.id == s.id));
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parsed(v: Value) -> Result<(Vec<Service>, Vec<String>), Vec<String>> {
        let mut c = Collector::default();
        let (list, ignored) = parse(&mut c, &v);
        if c.errors.is_empty() {
            Ok((list.unwrap(), ignored))
        } else {
            Err(c.errors)
        }
    }

    fn s(id: &str, version: Option<&str>, port: Option<u16>) -> Service {
        Service { id: find(id).unwrap().id, version: version.map(str::to_string), port }
    }

    fn list(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn missing(id: &str, offered: &[&str], port: u16) -> Fact {
        Fact { id: find(id).unwrap().id, offered: list(offered), port: Some(port), ..Default::default() }
    }

    /// Installed, `servers` = (version, port, running), the first one the active version.
    fn have(id: &str, installed: &[&str], servers: &[(&str, u16, bool)]) -> Fact {
        Fact {
            id: find(id).unwrap().id,
            installed: list(installed),
            servers: servers.iter().map(|(v, p, r)| Server { version: v.to_string(), port: *p, running: *r }).collect(),
            port: servers.first().map(|s| s.1),
            ..Default::default()
        }
    }

    fn row(service: Service, facts: &[Fact]) -> Item {
        let mut rows = plan(&[service], facts);
        assert_eq!(rows.len(), 1);
        rows.remove(0)
    }

    fn code(i: &Item) -> &str {
        i.reason.as_ref().map(|r| r.code).unwrap_or("")
    }

    #[test]
    fn reads_the_section_and_notes_what_it_does_not_know() {
        let (got, ignored) = parsed(json!({
            "mariadb": { "version": "12.3", "port": 3307 },
            "valkey": { "version": "9.1.2", "port": 6379, "password": "x" },
            "redis": {},
            "../../evil": { "version": "1.0" },
            "nginx": { "version": "1.28" }
        }))
        .unwrap();
        assert_eq!(got, [s("mariadb", Some("12.3"), Some(3307)), s("valkey", Some("9.1"), Some(6379)), s("redis", None, None)]);
        assert_eq!(ignored, ["services.valkey.password", "services.../../evil", "services.nginx"]);
    }

    #[test]
    fn bad_values_are_errors_with_their_path() {
        let errors = parsed(json!({
            "redis": { "version": "7.4; rm -rf /", "port": 0 },
            "mysql": { "version": 8.4, "port": 70000 },
            "postgres": { "version": "../18", "port": "5432" },
            "mongodb": "7.0",
            "valkey": { "version": "9." }
        }))
        .unwrap_err();
        assert_eq!(
            errors,
            [
                "services.redis.version: expected a version like \"8.4\", got \"7.4; rm -rf /\"",
                "services.redis.port: must be between 1 and 65535",
                "services.mysql.version: expected a string, got 8.4",
                "services.mysql.port: must be between 1 and 65535",
                "services.postgres.version: expected a version like \"8.4\", got \"../18\"",
                "services.postgres.port: expected an integer, got \"5432\"",
                "services.mongodb: expected an object, got \"7.0\"",
                "services.valkey.version: expected a version like \"8.4\", got \"9.\"",
            ]
        );
        assert_eq!(parsed(json!(["redis"])).unwrap_err().len(), 1);
        assert!(parsed(json!({ "redis": { "version": "1".repeat(33) } })).is_err());
    }

    #[test]
    fn a_huge_file_names_only_a_few_ignored_keys() {
        let many: Map<String, Value> = (0..500).map(|i| (format!("{i}{}", "x".repeat(500)), json!({}))).collect();
        let (got, ignored) = parsed(Value::Object(many)).unwrap();
        assert_eq!((got.len(), ignored.len()), (0, MAX_IGNORED));
        assert!(ignored.iter().all(|k| k.chars().count() <= MAX_IGNORED_KEY));
    }

    #[test]
    fn the_local_file_wins_field_by_field() {
        let (got, ids) = merge(Some(vec![s("mariadb", Some("12.3"), Some(3307))]), &[s("mariadb", None, Some(3306)), s("redis", Some("7.4"), None)]);
        assert_eq!(got, [s("mariadb", Some("12.3"), Some(3306)), s("redis", Some("7.4"), None)]);
        assert_eq!(ids, ["mariadb", "redis"]);
    }

    #[test]
    fn versions_match_on_major_and_minor() {
        assert!(same_version("mariadb", "12.3", "12.3.4") && same_version("mysql", "8", "8.4.3"));
        assert!(!same_version("mariadb", "12.3", "12.30.1") && !same_version("mysql", "8.0", "8.4.3"));
        // A PostgreSQL minor is a patch release since 10.
        assert!(same_version("postgres", "18.4", "18.7") && !same_version("postgres", "17.4", "18.4") && !same_version("postgres", "9.6", "9.5.1"));
        assert_eq!(major_minor("latest"), None);
    }

    #[test]
    fn a_missing_service_is_offered_in_the_newest_version_of_its_branch() {
        let facts = [Fact { default: Some("8.4.3".into()), ..missing("mysql", &["8.0.40", "8.4.3", "8.4.10", "9.7.2"], 3306) }];
        let i = row(s("mysql", Some("8.4"), Some(3306)), &facts);
        assert_eq!((i.key.as_str(), i.state, i.current.as_deref(), i.wanted.as_str(), i.install.as_deref(), code(&i)), ("service:mysql", "change", None, "8.4.10 · :3306", Some("8.4.10"), ""));
        // Never part of the plain Apply: it downloads something every site shares.
        assert!(crate::sites::project_plan::default_keys(std::slice::from_ref(&i)).is_empty());
        assert_eq!(i.to_json()["install"], "8.4.10");
        assert_eq!(row(s("mysql", None, None), &facts).install.as_deref(), Some("8.4.3"), "no version: the default");
        // Another port here: installed all the same, the port is the user's to change.
        let i = row(s("mysql", Some("8.4"), Some(3310)), &facts);
        assert_eq!((i.state, code(&i)), ("change", "serviceInstallPort"));
        assert!(i.reason.unwrap().text().contains("port 3306 here and the file says 3310"));

        let i = row(s("mysql", Some("5.6"), None), &facts);
        assert_eq!((i.state, code(&i), i.install.clone()), ("blocked", "serviceVersionNotOffered", None));
        assert_eq!(i.reason.unwrap().text(), "MySQL 5.6 can't be installed here. Versions for this computer: 8.0.40, 8.4.3, 8.4.10, 9.7.2");

        let beside = [Fact { beside: Some("MariaDB 12.3.4".into()), ..facts[0].clone() }];
        assert_eq!(code(&row(s("mysql", Some("8.4"), Some(3306)), &beside)), "serviceInstallBeside");
        // SILO's version is a build date: nothing to match.
        let i = row(s("silo", Some("1.0"), Some(9510)), &[missing("silo", &["20261018000000.0.0"], 9510)]);
        assert_eq!((i.wanted.as_str(), i.install.as_deref()), (":9510", Some("20261018000000.0.0")));
    }

    #[test]
    fn a_service_without_a_build_here_says_so_and_names_the_closest_available_one() {
        let i = row(s("valkey", Some("9.1"), Some(6379)), &[missing("valkey", &[], 6380), missing("redis", &["7.4.2"], 6379)]);
        assert_eq!((i.state, code(&i)), ("blocked", "serviceNotOnOsClosest"));
        assert!(i.reason.unwrap().text().ends_with("The closest one is Redis"));
        let i = row(s("typesense", Some("30.2"), None), &[missing("typesense", &[], 8108), missing("meilisearch", &[], 7700)]);
        assert_eq!(code(&i), "serviceNotOnOs", "Meilisearch is not here either");
        let i = row(s("redis", Some("7.4"), None), &[Fact { system: true, ..missing("redis", &[], 6379) }]);
        assert_eq!((i.state, code(&i)), ("blocked", "serviceSystemPackage"));
        // The others still get their rows.
        let rows = plan(&[s("typesense", None, None), s("redis", None, None)], &[missing("redis", &["7.4.2"], 6379)]);
        assert_eq!(rows.iter().map(|r| r.state).collect::<Vec<_>>(), ["blocked", "change"]);
    }

    #[test]
    fn an_installed_service_is_only_ever_compared() {
        let facts = [have("mysql", &["8.0.40", "8.4.3", "9.7.2"], &[("8.4.3", 3306, true), ("8.0.40", 3307, false)])];
        let got = |v: Option<&str>, p: Option<u16>| {
            let i = row(s("mysql", v, p), &facts);
            assert_eq!(i.install, None);
            (i.state, code(&i).to_string(), i.current.clone().unwrap())
        };
        assert_eq!(got(Some("8.4"), Some(3306)), ("same", String::new(), "8.4.3 · :3306".into()));
        assert_eq!(got(Some("8.0"), Some(3307)).0, "same", "another version on its own port");
        assert_eq!(got(None, None).0, "same");
        assert_eq!(got(Some("8.4"), Some(3310)), ("differs", "serviceOtherPort".into(), "8.4.3 · :3306".into()));
        assert_eq!(got(Some("9.7"), None), ("differs", "serviceOtherActive".into(), "8.4.3 · :3306".into()));
        assert_eq!(got(Some("5.7"), Some(3306)), ("differs", "serviceOtherVersion".into(), "8.4.3 · :3306".into()));
        // Installed, no version chosen.
        let i = row(s("redis", Some("7.4"), None), &[have("redis", &["7.4.2"], &[])]);
        assert_eq!((i.state, code(&i), i.current.as_deref()), ("differs", "serviceNoneActive", Some("7.4.2")));
        assert_eq!(row(s("minio", None, Some(9500)), &[have("minio", &["latest"], &[("latest", 9500, true)])]).current.as_deref(), Some(":9500"));
    }

    fn env(text: &str) -> BTreeMap<String, String> {
        crate::sites::doctor::env_values(text)
    }

    fn found(text: &str) -> Vec<(&'static str, u16)> {
        uses(&env(text)).iter().map(|u| (u.ids[0], u.port.unwrap_or(0))).collect()
    }

    #[test]
    fn finds_what_an_env_uses_on_this_computer() {
        // A fresh Laravel .env names Redis, Memcached and Mailpit's host without using them.
        let fresh = "SESSION_DRIVER=database\nCACHE_STORE=database\nQUEUE_CONNECTION=database\nMEMCACHED_HOST=127.0.0.1\nREDIS_HOST=127.0.0.1\nREDIS_PASSWORD=null\nREDIS_PORT=6379\nMAIL_MAILER=log\nMAIL_HOST=127.0.0.1\nMAIL_PORT=2525\nAWS_BUCKET=\n";
        assert_eq!(found(fresh), []);
        let used = fresh.replace("QUEUE_CONNECTION=database", "QUEUE_CONNECTION=redis").replace("6379", "6380").replace("MAIL_MAILER=log", "MAIL_MAILER=smtp").replace("2525", "1025");
        assert_eq!(found(&used), [("redis", 6380), ("mailpit", 1025)]);
        assert_eq!(found("CACHE_DRIVER=memcached\n"), [("memcached", 11211)]);
        assert_eq!(found("REDIS_URL=redis://:secret@localhost:6390/0\nMONGODB_URI=mongodb://127.0.0.1/app\n"), [("redis", 6390), ("mongodb", 27017)]);
        assert_eq!(found("REDIS_HOST=localhost\n"), [("redis", 6379)], "no driver keys: the host decides");
        assert_eq!(found("SCOUT_DRIVER=typesense\nTYPESENSE_API_KEY=xyz\n"), [("typesense", 8108)]);
        assert_eq!(found("SCOUT_DRIVER=algolia\nTYPESENSE_HOST=localhost\n"), []);
        assert_eq!(found("MAILER_DSN=smtp://localhost:1025\nMESSENGER_TRANSPORT_DSN=amqp://guest:guest@localhost/%2f/messages\n"), [("mailpit", 1025), ("rabbitmq", 5672)]);
        assert_eq!(found("AWS_ENDPOINT=http://127.0.0.1:9510\nOPENSEARCH_URL=http://localhost:9200\nMERCURE_URL=https://mercure.test/.well-known/mercure\n"), [("mercure", 0), ("opensearch", 9200), ("silo", 9510)]);
        // Someone else's servers.
        assert_eq!(found("CACHE_STORE=redis\nREDIS_HOST=cache.example.com\nMONGODB_URI=mongodb+srv://u:p@cluster0.mongodb.net/x\nAWS_ENDPOINT=https://s3.example.com\nMAIL_MAILER=smtp\nMAIL_HOST=smtp.example.com\nMAIL_PORT=1025\n"), []);
    }

    #[test]
    fn exports_only_the_envkit_servers_a_project_points_at() {
        let facts = [
            have("mariadb", &["12.3.4"], &[("12.3.4", 3306, true)]),
            have("mysql", &["8.4.3"], &[("8.4.3", 3307, false)]),
            have("redis", &["7.4.2"], &[("7.4.2", 6379, false)]),
            have("valkey", &["9.1.2"], &[("9.1.2", 6379, true)]),
            have("minio", &["latest"], &[("latest", 9500, false)]),
            have("postgres", &["18.4"], &[("18.4", 5432, true)]),
        ];
        let sql = |port| Use { ids: SQL, port };
        assert_eq!(exported(&[sql(None)], &facts), [s("mariadb", Some("12.3"), Some(3306))]);
        assert_eq!(exported(&[sql(Some(3307))], &facts), [s("mysql", Some("8.4"), Some(3307))]);
        assert_eq!(exported(&[sql(Some(3399))], &facts), [], "another program's port");
        assert_eq!(exported(&[Use { ids: REDIS, port: Some(6379) }], &facts), [s("valkey", Some("9.1"), Some(6379))], "the one that runs");
        assert_eq!(exported(&[Use { ids: S3, port: Some(9500) }, sql(None)], &facts), [s("mariadb", Some("12.3"), Some(3306)), s("minio", None, Some(9500))], "a fixed order, no version for MinIO");
        assert_eq!(exported(&[Use { ids: &["mongodb"], port: Some(27017) }], &facts), [], "not installed");
        assert_eq!(exported(&[], &facts), [], "installed is not used");
    }

    #[test]
    fn reads_the_database_host_from_the_projects_own_config() {
        let d = tempfile::tempdir().unwrap();
        let write = |f: &str, t: &str| std::fs::write(d.path().join(f), t).unwrap();
        let sql = |port| vec![Use { ids: SQL, port }];
        write(".env", "DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3307\nDB_DATABASE=shop\nDB_PASSWORD=secret\n");
        assert_eq!(project_uses(d.path(), true), sql(Some(3307)));
        write(".env", "DB_CONNECTION=mysql\nDB_HOST=db.example.com\nDB_DATABASE=shop\n");
        assert_eq!(project_uses(d.path(), true), []);
        write(".env", "DATABASE_URL=\"postgresql://u:p@db.example.com:5432/app\"\n");
        assert_eq!(project_uses(d.path(), false), []);
        write(".env.local", "DATABASE_URL=\"postgresql://u:p@127.0.0.1:5432/app\"\n");
        assert_eq!(project_uses(d.path(), false), [Use { ids: POSTGRES, port: Some(5432) }]);
        std::fs::remove_file(d.path().join(".env")).unwrap();
        std::fs::remove_file(d.path().join(".env.local")).unwrap();
        write("wp-config.php", "<?php\ndefine('DB_NAME', 'wp');\ndefine('DB_HOST', 'localhost:3307');\n");
        assert_eq!(project_uses(d.path(), false), sql(Some(3307)));
        write("wp-config.php", "<?php\ndefine('DB_NAME', 'wp');\ndefine('DB_HOST', 'db.example.com');\n");
        assert_eq!(project_uses(d.path(), false), []);
    }
}
