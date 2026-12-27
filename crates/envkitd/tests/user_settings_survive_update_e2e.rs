//! An update never loses a user's settings. The data folder of a machine after months of use
//! (classic EnvKit first, then the new app), and every path an update or a move runs over it,
//! each checked for what the USER sees afterwards, not for which file was set aside:
//!
//! - the first launch of a new version (`launch.autostart` + `apply`, what the window runs) and
//!   a second launch + apply (idempotence: nothing more changes);
//! - taking over a classic install (`migration.adopt`, then the daemon on that folder) and
//!   switching back (`migration.unadopt`);
//! - a MariaDB start (my.ini is seeded/re-asserted there);
//! - `services.updatePhpPatch` with a real PHP (ignored, env-gated: ENVKIT_REAL_PHP_ROOT).
//!
//! The machine (see [`machine`]): four PHP versions, each in another state an update meets —
//! - 8.5.7, the default: classic's php.ini in its install folder (pgsql + pdo_pgsql + xsl on,
//!   memory_limit 1024M, upload 512M, max_execution_time 600, date.timezone), no conf/ php.ini
//!   yet (classic → new);
//! - 8.4.26, pinned by `shop`: conf/php-8.4.26/php.ini edited in the new app (intl turned OFF,
//!   pgsql turned on, memory_limit 768M, max_input_vars 5000), EnvKit's copy in the install folder;
//! - 8.5.6, pinned by `blog`: the 0.34.0-beta.13 victim (classic's php.ini set aside, a
//!   seed-based conf/ php.ini and copy; fixed by the heal since);
//! - 8.5.11, pinned by `api`: classic's php.ini still in the install folder (a build before #221
//!   never synced it) and a conf/ php.ini where the user turned intl OFF and set memory_limit
//!   512M in the new app since: the newer choice wins;
//!
//! plus a MariaDB with user keys and a moved datadir in my.ini, four sites (doc root, PHP pins,
//! aliases, group, notes, favorite, a disabled one), config.toml user settings (ports, tld, web
//! server, lan_access off), cron jobs.
//!
//! Windows only: the install-folder php.ini (classic's file, EnvKit's copy) exists there alone.
//! The PHP binaries are empty stubs next to stub extension files: what php.ini says is what is
//! checked, the way `php_ini::extension_plan` reads the ext folder. The `real_php_*` variants run
//! `php -c <ini> -m` / `ini_get` on copies of an installed PHP.
//!
//! Rule: a change that writes a user-editable file extends this suite, because an update must
//! never lose what the user wrote.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use envkit_core::services::php_ini;
use serde_json::{json, Value};

/// Extension files every PHP of the fixture has (stubs, or the real PHP's own).
const EXTS: &[&str] = &["pdo_pgsql", "pgsql", "intl", "mbstring", "sodium", "xsl", "curl", "gd", "fileinfo", "openssl"];

const DEFAULT: &str = "8.5.7";
const EDITED: &str = "8.4.26";
const VICTIM: &str = "8.5.6";
const CONFLICT: &str = "8.5.11";

/// classic EnvKit's php.ini (php.ini-development based, extensions loaded by hand).
fn classic_ini(lines: &[&str]) -> String {
    let mut s = String::from("[PHP]\r\n; classic EnvKit's php.ini\r\nengine = On\r\nshort_open_tag = Off\r\nextension_dir = \"ext\"\r\ndisplay_errors = On\r\n");
    for l in lines {
        s.push_str(l);
        s.push_str("\r\n");
    }
    s.push_str("[Date]\r\n");
    s
}

fn default_classic() -> String {
    classic_ini(&[
        "memory_limit = 1024M",
        "upload_max_filesize = 512M",
        "post_max_size = 512M",
        "max_execution_time = 600",
        "extension=curl",
        "extension=mbstring",
        "extension=pdo_pgsql",
        "extension=pgsql",
        "extension=xsl",
        "date.timezone = Africa/Cairo",
    ])
}

fn victim_classic() -> String {
    classic_ini(&["memory_limit = 2048M", "max_execution_time = 300", "extension=pdo_pgsql", "extension=pgsql", "date.timezone = Europe/Berlin"])
}

fn conflict_classic() -> String {
    classic_ini(&["memory_limit = 1024M", "upload_max_filesize = 100M", "post_max_size = 100M", "extension=intl", "extension=pgsql", "extension=pdo_pgsql"])
}

/// A php.ini as the new app leaves it: the seed, its extension block for `ext`, then the
/// user's choices in the app (`on`/`off` in the block, `values` set).
fn app_ini(ext: &Path, on: &[&str], off: &[&str], values: &[(&str, &str)]) -> String {
    let seed = php_ini::seed();
    let mut plan = php_ini::extension_plan(&seed, ext);
    for e in plan.iter_mut() {
        if on.contains(&e.name.as_str()) {
            e.on = true;
        }
        if off.contains(&e.name.as_str()) {
            e.on = false;
        }
    }
    let text = php_ini::set_extension_states(&seed, &plan);
    let owned: Vec<(&str, String)> = values.iter().map(|(k, v)| (*k, v.to_string())).collect();
    php_ini::upsert(&text, &owned)
}

/// What PHP loads with this php.ini: the managed block's `on` lines and the user's own
/// `extension=` lines outside it.
fn loads(ini: &str, name: &str) -> bool {
    php_ini::block_states(ini).iter().any(|(n, on)| n == name && *on) || php_ini::user_loaded(ini).iter().any(|n| n == name)
}

/// How a PHP of the fixture is made: empty stubs, or a copy of a real one.
#[derive(Clone)]
enum Php {
    Stub,
    /// `<services>/php` of a real EnvKit (every version of [`versions`] in it); read only.
    Real(PathBuf),
}

fn versions() -> [&'static str; 4] {
    [DEFAULT, EDITED, VICTIM, CONFLICT]
}

struct Machine {
    _tmp: tempfile::TempDir,
    tmp: PathBuf,
    data: PathBuf,
    home: PathBuf,
    projects: PathBuf,
    mydata: PathBuf,
    http: u16,
    https: u16,
    mysql: u16,
}

impl Machine {
    fn php_root(&self, v: &str) -> PathBuf {
        self.data.join("services").join("php").join(v)
    }
    /// The php.ini this version runs with.
    fn conf_ini(&self, v: &str) -> PathBuf {
        let unit = if v == DEFAULT { "php".to_string() } else { format!("php-{v}") };
        self.data.join("conf").join(unit).join("php.ini")
    }
    fn my_ini(&self) -> PathBuf {
        self.data.join("services").join("mysql").join("11.8.9").join("my.ini")
    }
}

/// The fixture data folder, at `<tmp>/<at>` (`data`, or `base/envkit` for an Electron install).
fn machine(at: &str, php: &Php) -> Machine {
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path().to_path_buf();
    let data = at.split('/').fold(t.clone(), |p, part| p.join(part));
    let home = t.join("home");
    let projects = t.join("projects");
    let mydata = t.join("my-databases");
    for d in [&data, &home, &projects] {
        std::fs::create_dir_all(d).unwrap();
    }
    let (http, https, mysql) = (common::free_port(), common::free_port(), common::free_port());
    let services = data.join("services");

    // ── PHP versions ──
    for v in versions() {
        let root = services.join("php").join(v);
        match php {
            Php::Stub => {
                std::fs::create_dir_all(root.join("ext")).unwrap();
                for f in ["php-cgi.exe", "php.exe"] {
                    std::fs::write(root.join(f), "").unwrap();
                }
                for e in EXTS {
                    std::fs::write(root.join("ext").join(format!("php_{e}.dll")), "").unwrap();
                }
            }
            Php::Real(src) => {
                let from = src.join(v);
                assert!(from.join("php.exe").is_file(), "{} has no PHP {v}", src.display());
                let copy = std::process::Command::new("robocopy").arg(&from).arg(&root).args(["/E", "/NFL", "/NDL", "/NJH", "/NJS", "/NP", "/XF", "php.ini", "php.ini.*"]).status().unwrap();
                assert!(copy.code().unwrap_or(16) < 8, "robocopy {copy}");
            }
        }
    }
    let ext = |v: &str| services.join("php").join(v).join("ext");
    // 8.5.7: classic's own file, nothing of the new app yet.
    std::fs::write(services.join("php").join(DEFAULT).join("php.ini"), default_classic()).unwrap();
    // 8.4.26: edited in the new app; EnvKit's copy of it in the install folder.
    let edited = data.join("conf").join(format!("php-{EDITED}"));
    std::fs::create_dir_all(&edited).unwrap();
    std::fs::write(edited.join("php.ini"), app_ini(&ext(EDITED), &["pgsql"], &["intl"], &[("memory_limit", "768M"), ("max_input_vars", "5000")])).unwrap();
    php_ini::sync_install_copy(&edited.join("php.ini"), &services.join("php").join(EDITED), None).unwrap();
    // 8.5.6: what 0.34.0-beta.13 left: classic's file set aside, a seed in conf/ and its copy.
    let victim = data.join("conf").join(format!("php-{VICTIM}"));
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("php.ini"), app_ini(&ext(VICTIM), &[], &[], &[])).unwrap();
    php_ini::sync_install_copy(&victim.join("php.ini"), &services.join("php").join(VICTIM), None).unwrap();
    // Written after the copy: a sync here would already heal it.
    std::fs::write(services.join("php").join(VICTIM).join("php.ini.before-envkit-copy"), victim_classic()).unwrap();
    // 8.5.11: classic's file still there, and the user's newer choices in the app's php.ini.
    std::fs::write(services.join("php").join(CONFLICT).join("php.ini"), conflict_classic()).unwrap();
    let conflict = data.join("conf").join(format!("php-{CONFLICT}"));
    std::fs::create_dir_all(&conflict).unwrap();
    std::fs::write(conflict.join("php.ini"), app_ini(&ext(CONFLICT), &[], &["intl"], &[("memory_limit", "512M")])).unwrap();

    // ── MariaDB: user keys, a datadir moved out of the install folder ──
    let mroot = services.join("mysql").join("11.8.9");
    std::fs::create_dir_all(mroot.join("bin")).unwrap();
    for f in ["mariadbd.exe", "mariadb.exe", "mariadb-install-db.exe"] {
        std::fs::write(mroot.join("bin").join(f), "").unwrap();
    }
    std::fs::create_dir_all(mydata.join("mysql")).unwrap();
    std::fs::create_dir_all(mydata.join("shop")).unwrap();
    for f in ["db.frm", "user.frm", "plugin.frm", "servers.frm", "global_priv.frm"] {
        std::fs::write(mydata.join("mysql").join(f), "frm").unwrap();
    }
    std::fs::write(mydata.join("shop").join("orders.ibd"), "rows").unwrap();
    let slash = |p: &Path| p.to_string_lossy().replace('\\', "/");
    std::fs::write(
        mroot.join("my.ini"),
        format!(
            "[mysqld]\r\nbasedir={}\r\ndatadir={}\r\nlog-error={}\r\nport={mysql}\r\ninnodb_buffer_pool_size=2G\r\nmax_allowed_packet=256M\r\nsql_mode=NO_ENGINE_SUBSTITUTION\r\n# my own note\r\nskip-name-resolve\r\n[client]\r\nport={mysql}\r\n",
            slash(&mroot),
            slash(&mydata),
            slash(&mydata.join("mysql-error.log"))
        ),
    )
    .unwrap();

    let path = |p: &Path| p.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(
        services.join("manifest.json"),
        serde_json::to_string_pretty(&json!({
            "php": { "version": DEFAULT, "path": services.join("php").join(DEFAULT).to_string_lossy(), "installedAt": "2026-07-01T00:00:00.000Z" },
            "mysql": { "version": "11.8.9", "path": mroot.to_string_lossy(), "installedAt": "2026-07-01T00:00:00.000Z" },
        }))
        .unwrap(),
    )
    .unwrap();

    // ── config.toml: the user's choices ──
    std::fs::write(
        data.join("config.toml"),
        format!(
            "version = 1\n\n[general]\nweb_server = \"apache\"\ntld = \"lan\"\nmanage_hosts = false\nauto_park = false\nautostart = false\nlan_access = false\nclose_to_tray = false\nsleep_suggest_days = 30\n\n\
             [services.nginx]\nport = {http}\nssl_port = {https}\n\n[services.apache]\nport = {http}\nssl_port = {https}\n\n\
             [services.php]\nversion = \"{DEFAULT}\"\n\n[services.php.isolated_ports]\n\"{EDITED}\" = 9184\n\"{VICTIM}\" = 9185\n\"{CONFLICT}\" = 9186\n\n\
             [services.mysql]\nport = {mysql}\n\n[services.redis]\nport = 6390\n"
        ),
    )
    .unwrap();

    // ── sites (Electron's sites.json shape) ──
    for s in ["shop/public", "blog", "legacy", "api/web"] {
        std::fs::create_dir_all(projects.join(s)).unwrap();
        std::fs::write(projects.join(s).join("index.php"), format!("<?php echo '{s}';")).unwrap();
    }
    std::fs::write(
        data.join("sites.json"),
        format!(
            r#"[
  {{ "name": "shop", "root": "{shop}", "doc_root": "public", "php_version": "{EDITED}", "aliases": ["shop-admin", "store"], "group": "Clients", "notes": "Remember the nightly backup", "favorite": true }},
  {{ "name": "blog", "root": "{blog}", "php_version": "{VICTIM}" }},
  {{ "name": "legacy", "root": "{legacy}", "enabled": false }},
  {{ "name": "api", "root": "{api}", "doc_root": "web", "php_version": "{CONFLICT}", "group": "Clients" }}
]
"#,
            shop = path(&projects.join("shop")),
            blog = path(&projects.join("blog")),
            legacy = path(&projects.join("legacy")),
            api = path(&projects.join("api")),
        ),
    )
    .unwrap();
    std::fs::write(
        data.join("cron.json"),
        r#"{
  "jobs": [
    { "id": "9b94bd35-4932-492e-8732-7f2cd4a8fa55", "name": "Backup", "schedule": "0 3 * * *", "command": "php artisan backup:run", "enabled": true, "site": "shop" },
    { "id": "1f0c7a2e-6d1b-4c55-9f0e-3f6c2b8d9a10", "name": "Report", "schedule": "*/15 * * * 1-5", "command": "php report.php --mail", "enabled": false }
  ]
}
"#,
    )
    .unwrap();
    // The CA the user trusts (no new one is made, nothing asks to trust one).
    common::copy_tree(&fixture_certs(), &data.join("certs"));
    Machine { _tmp: tmp, tmp: t, data, home, projects, mydata, http, https, mysql }
}

fn fixture_certs() -> PathBuf {
    let packed = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("fixtures").join("electron-install");
    let root = if packed.is_dir() { packed } else { Path::new(env!("CARGO_MANIFEST_DIR")).join("../envkit-core/tests/fixtures/electron-install") };
    root.join("base").join("envkit").join("certs")
}

/// Every file under `dir` (relative path → bytes).
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.insert(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"), std::fs::read(&p).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// What the user owns before anything runs, to check nothing of it went.
struct Before {
    /// The project folders and the moved MariaDB data, byte for byte.
    untouchable: BTreeMap<String, Vec<u8>>,
    /// Every file under services/ (only EnvKit's own copies may change; nothing may go).
    services: Vec<String>,
    config: String,
    sites: Value,
    cron: Value,
    my_ini: String,
    classic: BTreeMap<&'static str, Vec<u8>>,
}

fn before(m: &Machine) -> Before {
    let mut untouchable = BTreeMap::new();
    for (k, v) in files(&m.projects) {
        untouchable.insert(format!("projects/{k}"), v);
    }
    for (k, v) in files(&m.mydata) {
        untouchable.insert(format!("mydata/{k}"), v);
    }
    let read = |p: &Path| std::fs::read(p).unwrap();
    Before {
        untouchable,
        services: files(&m.data.join("services")).into_keys().collect(),
        config: std::fs::read_to_string(m.data.join("config.toml")).unwrap(),
        sites: serde_json::from_str(&std::fs::read_to_string(m.data.join("sites.json")).unwrap()).unwrap(),
        cron: serde_json::from_str(&std::fs::read_to_string(m.data.join("cron.json")).unwrap()).unwrap(),
        my_ini: std::fs::read_to_string(m.my_ini()).unwrap(),
        classic: [
            (DEFAULT, read(&m.php_root(DEFAULT).join("php.ini"))),
            (VICTIM, read(&m.php_root(VICTIM).join("php.ini.before-envkit-copy"))),
            (CONFLICT, read(&m.php_root(CONFLICT).join("php.ini"))),
        ]
        .into_iter()
        .collect(),
    }
}

/// `key = value` of `section` in an ini (my.ini), the last one.
fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut cur = String::new();
    let mut found = None;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            cur = l.trim_matches(['[', ']']).to_ascii_lowercase();
        } else if cur == section {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    found = Some(v.trim().to_string());
                }
            }
        }
    }
    found
}

/// The php.ini settings each version must run with, whatever path ran.
fn expected(v: &str) -> (Vec<(&'static str, &'static str)>, Vec<&'static str>, Vec<&'static str>) {
    match v {
        // classic's values and extensions.
        DEFAULT => (
            vec![("memory_limit", "1024M"), ("upload_max_filesize", "512M"), ("post_max_size", "512M"), ("max_execution_time", "600"), ("date.timezone", "Africa/Cairo")],
            vec!["pdo_pgsql", "pgsql", "xsl", "curl", "mbstring"],
            vec![],
        ),
        // the user's edits in the new app.
        EDITED => (vec![("memory_limit", "768M"), ("max_input_vars", "5000")], vec!["pgsql", "mbstring"], vec!["intl"]),
        // classic's, healed from the set-aside file.
        VICTIM => (vec![("memory_limit", "2048M"), ("max_execution_time", "300"), ("date.timezone", "Europe/Berlin")], vec!["pdo_pgsql", "pgsql"], vec![]),
        // the newer choice in the app over classic's older one; classic's where the app has the seed's.
        CONFLICT => (vec![("memory_limit", "512M"), ("upload_max_filesize", "100M"), ("post_max_size", "100M")], vec!["pgsql", "pdo_pgsql"], vec!["intl"]),
        _ => unreachable!(),
    }
}

/// The PHP settings: in the php.ini PHP runs with, and in the install-folder copy (`php.exe`,
/// "Open folder") the same file.
fn assert_php(m: &Machine, what: &str) {
    for v in versions() {
        let conf = std::fs::read_to_string(m.conf_ini(v)).unwrap_or_else(|e| panic!("{what}: {}: {e}", m.conf_ini(v).display()));
        let (values, on, off) = expected(v);
        for (k, want) in &values {
            assert_eq!(php_ini::get(&conf, k).as_deref().map(|s| s.trim_matches('"')), Some(*want), "{what}: PHP {v}: {k} in {}\n{conf}", m.conf_ini(v).display());
        }
        for e in &on {
            assert!(loads(&conf, e), "{what}: PHP {v}: {e} must be on\n{conf}");
        }
        for e in &off {
            assert!(!loads(&conf, e), "{what}: PHP {v}: {e} the user turned off must stay off\n{conf}");
        }
        let copy = std::fs::read(m.php_root(v).join("php.ini")).unwrap();
        assert!(copy.starts_with(php_ini::INSTALL_COPY_HEADER.as_bytes()) && copy.ends_with(conf.as_bytes()), "{what}: PHP {v}: the install folder's php.ini is EnvKit's copy of {}", m.conf_ini(v).display());
    }
}

/// Everything but PHP: my.ini, sites, config.toml, cron, and nothing the user owns gone.
async fn assert_rest(m: &Machine, b: &Before, c: Option<&envkitd::client::Client>, what: &str) {
    let my = std::fs::read_to_string(m.my_ini()).unwrap();
    for k in ["innodb_buffer_pool_size", "max_allowed_packet", "sql_mode", "datadir", "port"] {
        assert_eq!(ini_value(&my, "mysqld", k), ini_value(&b.my_ini, "mysqld", k), "{what}: my.ini {k}\n{my}");
    }
    assert!(my.contains("# my own note") && my.contains("skip-name-resolve"), "{what}: my.ini lines of the user's own\n{my}");

    let sites: Value = serde_json::from_str(&std::fs::read_to_string(m.data.join("sites.json")).unwrap()).unwrap();
    for want in b.sites.as_array().unwrap() {
        let got = sites.as_array().unwrap().iter().find(|s| s["name"] == want["name"]).unwrap_or_else(|| panic!("{what}: site {} is gone: {sites}", want["name"]));
        for (k, v) in want.as_object().unwrap() {
            assert_eq!(&got[k], v, "{what}: site {} {k}: {got}", want["name"]);
        }
    }
    let cron: Value = serde_json::from_str(&std::fs::read_to_string(m.data.join("cron.json")).unwrap()).unwrap();
    for want in b.cron["jobs"].as_array().unwrap() {
        let got = cron["jobs"].as_array().unwrap().iter().find(|j| j["id"] == want["id"]).unwrap_or_else(|| panic!("{what}: cron job {} is gone: {cron}", want["id"]));
        for (k, v) in want.as_object().unwrap() {
            assert_eq!(&got[k], v, "{what}: cron {} {k}", want["name"]);
        }
    }
    // config.toml: every line of the user's file is still there (EnvKit may only add).
    let config = std::fs::read_to_string(m.data.join("config.toml")).unwrap();
    let gone: Vec<&str> = b.config.lines().filter(|l| !l.trim().is_empty() && !config.lines().any(|n| n == *l)).collect();
    assert!(gone.is_empty(), "{what}: config.toml lost {gone:?}\n{config}");

    let now: BTreeMap<String, Vec<u8>> = files(&m.projects).into_iter().map(|(k, v)| (format!("projects/{k}"), v)).chain(files(&m.mydata).into_iter().map(|(k, v)| (format!("mydata/{k}"), v))).collect();
    for (k, v) in &b.untouchable {
        assert!(now.get(k) == Some(v), "{what}: {k} changed or is gone");
    }
    let services = files(&m.data.join("services"));
    // (A set-aside classic php.ini goes back in place on a switch back: the check below covers it.)
    let missing: Vec<&String> = b.services.iter().filter(|f| !services.contains_key(*f) && !f.contains("php.ini.before-envkit-copy")).collect();
    assert!(missing.is_empty(), "{what}: files under services/ are gone: {missing:?}");
    // classic's own php.ini files are kept byte for byte (set aside, never rewritten).
    for (v, bytes) in &b.classic {
        let kept = std::fs::read_dir(m.php_root(v)).unwrap().flatten().map(|e| e.path()).filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("php.ini")).any(|p| std::fs::read(&p).ok().as_ref() == Some(bytes));
        assert!(kept, "{what}: classic's php.ini of PHP {v} is gone");
    }

    if let Some(c) = c {
        let list = c.call("sites.list", json!({})).await.unwrap();
        let site = |n: &str| list.as_array().unwrap().iter().find(|s| s["name"] == n).cloned().unwrap_or_else(|| panic!("{what}: {n} not listed: {list}"));
        assert_eq!((site("shop")["php"].clone(), site("blog")["php"].clone(), site("api")["php"].clone()), (json!(EDITED), json!(VICTIM), json!(CONFLICT)), "{what}: PHP pins");
        assert_eq!(site("shop")["aliases"], json!(["shop-admin", "store"]), "{what}");
        assert_eq!((site("shop")["docRoot"].clone(), site("shop")["group"].clone(), site("shop")["notes"].clone(), site("shop")["favorite"].clone()), (json!("public"), json!("Clients"), json!("Remember the nightly backup"), json!(true)), "{what}");
        assert_eq!((site("legacy")["enabled"].clone(), site("shop")["enabled"].clone()), (json!(false), json!(true)), "{what}: the disabled site stays disabled");
        assert!(site("shop")["hostname"].as_str().is_some_and(|h| h.ends_with(".lan")), "{what}: tld: {}", site("shop"));
        let g = c.call("settings.general", json!({})).await.unwrap();
        assert_eq!((g["tld"].clone(), g["web_server"].clone(), g["lan_access"].clone()), (json!("lan"), json!("apache"), json!(false)), "{what}: Settings: {g}");
        let mysql = c.call("mysql.settings", json!({})).await.unwrap()["settings"].clone();
        assert_eq!((mysql["innodb_buffer_pool_size"].clone(), mysql["max_allowed_packet"].clone(), mysql["sql_mode"].clone()), (json!("2G"), json!("256M"), json!("NO_ENGINE_SUBSTITUTION")), "{what}: Settings → MySQL shows the user's my.ini: {mysql}");
        let cron = c.call("cron.list", json!({})).await.unwrap().to_string();
        assert!(cron.contains("php artisan backup:run") && cron.contains("php report.php --mail"), "{what}: {cron}");
    }
}

/// The window's launch: the start it runs once, then a render of every config.
async fn launch(c: &envkitd::client::Client) {
    c.call("launch.autostart", json!({})).await.unwrap();
    c.call("apply", json!({})).await.unwrap_or_else(|e| panic!("apply: {}", e.message));
}

/// The files a second launch could change (EnvKit's php.ini files and copies, my.ini, sites, config, cron).
fn user_files(m: &Machine) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for v in versions() {
        for p in [m.conf_ini(v), m.php_root(v).join("php.ini")] {
            out.insert(p.display().to_string(), std::fs::read(&p).unwrap());
        }
        for (k, b) in files(&m.php_root(v)).into_iter().filter(|(k, _)| k.starts_with("php.ini")) {
            out.insert(format!("{v}/{k}"), b);
        }
    }
    for f in ["config.toml", "sites.json", "cron.json"] {
        out.insert(f.into(), std::fs::read(m.data.join(f)).unwrap());
    }
    out.insert("my.ini".into(), std::fs::read(m.my_ini()).unwrap());
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_launch_of_a_new_version_keeps_every_setting() {
    let m = machine("data", &Php::Stub);
    let b = before(&m);
    let (d, c) = common::spawn(&m.data, &m.home).await;
    launch(&c).await;
    assert_php(&m, "first launch");
    assert_rest(&m, &b, Some(&c), "first launch").await;
    // classic's php.ini is imported once (the marker), the heal never imports it again.
    for v in [DEFAULT, VICTIM, CONFLICT] {
        assert!(m.php_root(v).join(php_ini::IMPORTED_MARKER).is_file(), "PHP {v}: the import is recorded");
    }

    // A MariaDB start re-asserts EnvKit's keys in my.ini: the user's stay (the stub can't run).
    // EnvKit's own log-error line is dropped first, so the check proves the start really
    // rewrote my.ini (it comes back) instead of failing before it and passing vacuously.
    let my = std::fs::read_to_string(m.my_ini()).unwrap();
    let stripped: String = my.split_inclusive('\n').filter(|l| !l.trim_start().starts_with("log-error")).collect();
    assert_ne!(stripped, my, "the fixture's my.ini has a log-error line");
    std::fs::write(m.my_ini(), &stripped).unwrap();
    let _ = c.call("services.start", json!({ "id": "mariadb" })).await;
    let my = std::fs::read_to_string(m.my_ini()).unwrap();
    assert_eq!(ini_value(&my, "mysqld", "log-error"), ini_value(&b.my_ini, "mysqld", "log-error"), "a MariaDB start re-asserts EnvKit's log-error in my.ini\n{my}");
    assert_rest(&m, &b, None, "after a MariaDB start").await;

    // ── idempotence: apply again, then the next version's first launch ──
    let once = user_files(&m);
    c.call("apply", json!({})).await.unwrap();
    assert_eq!(diff(&once, &user_files(&m)), Vec::<String>::new(), "a second apply changes nothing");
    drop(c);
    drop(d);
    let (_d2, c) = common::spawn(&m.data, &m.home).await;
    launch(&c).await;
    assert_eq!(diff(&once, &user_files(&m)), Vec::<String>::new(), "the next launch changes nothing");
    assert_php(&m, "second launch");
    assert_rest(&m, &b, Some(&c), "second launch").await;
}

fn diff(a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    a.keys().chain(b.keys()).filter(|k| a.get(*k) != b.get(*k)).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

/// classic → new: the new app takes the classic data folder over (migration.adopt), its daemon
/// then runs on it; switching back hands classic its own php.ini files again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn taking_over_a_classic_install_and_switching_back_keeps_every_setting() {
    let m = machine("base/envkit", &Php::Stub);
    let b = before(&m);
    let pointer = m.tmp.join("envkit.datadir");
    let path_target = m.tmp.join("path-target");
    std::fs::create_dir_all(&path_target).unwrap();
    let next = m.tmp.join("next-data");
    let cli = common::bin("envkit", env!("CARGO_BIN_EXE_envkit"));
    let reg = format!(r"HKCU\Software\EnvKitSurviveTest\{}", std::process::id());
    let env: Vec<(&str, PathBuf)> = vec![
        ("ENVKIT_DEV_AS_INSTALLED", PathBuf::from("1")),
        ("ENVKIT_ELECTRON_BASE", m.tmp.join("base")),
        ("ENVKIT_ELECTRON_INSTALL_DIR", m.tmp.join("no-install")),
        ("ENVKIT_DATADIR_POINTER", pointer.clone()),
        ("ENVKIT_CLI", cli),
        ("ENVKIT_REG_ROOT", PathBuf::from(&reg)),
        ("ENVKIT_PATH_TARGET", path_target),
    ];
    let pairs = |extra: Option<(&'static str, PathBuf)>| -> Vec<(&'static str, PathBuf)> { env.iter().cloned().chain(extra).collect() };
    let refs = |v: &[(&'static str, PathBuf)]| -> Vec<(&'static str, PathBuf)> { v.to_vec() };

    let a_env = refs(&pairs(None));
    let a_pairs: Vec<(&str, &Path)> = a_env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (da, a) = common::spawn_env(&next, &m.home, &a_pairs).await;
    let d = a.call("migration.detect", json!({})).await.unwrap();
    assert_eq!(d["found"], true, "{d}");
    let r = a.call("migration.adopt", json!({})).await.unwrap();
    assert_eq!(r["ok"], true, "{r}");
    drop(a);
    drop(da);

    let b_env = refs(&pairs(Some(("ENVKIT_DATA_DIR", PathBuf::new()))));
    let b_pairs: Vec<(&str, &Path)> = b_env.iter().map(|(k, v)| (*k, v.as_path())).collect();
    let (db, c) = common::spawn_env(&m.data, &m.home, &b_pairs).await;
    launch(&c).await;
    assert_php(&m, "after the takeover");
    assert_rest(&m, &b, Some(&c), "after the takeover").await;

    // Switch back: classic reads the install folder's php.ini itself, so its own files are back.
    let u = c.call("migration.unadopt", json!({})).await.unwrap();
    assert_eq!(u["ok"], true, "{u}");
    drop(c);
    drop(db);
    let _ = std::process::Command::new("reg.exe").args(["delete", &reg, "/f"]).output();
    let _ = std::process::Command::new("reg.exe").args(["delete", r"HKCU\Software\EnvKitSurviveTest", "/f"]).output();
    for (v, bytes) in &b.classic {
        assert!(std::fs::read(m.php_root(v).join("php.ini")).unwrap() == *bytes, "switched back: PHP {v} has classic's own php.ini again");
    }
    // A version classic never had a file for keeps the user's edits, without EnvKit's header.
    let edited = std::fs::read_to_string(m.php_root(EDITED).join("php.ini")).unwrap();
    assert!(!edited.starts_with(php_ini::INSTALL_COPY_HEADER), "{edited}");
    assert_eq!(php_ini::get(&edited, "memory_limit").as_deref(), Some("768M"), "{edited}");
    assert!(loads(&edited, "pgsql") && !loads(&edited, "intl"), "{edited}");
    assert_rest(&m, &b, None, "switched back").await;
}

// ── real PHP (Windows): ENVKIT_REAL_PHP_ROOT=<an EnvKit's services\php> with 8.5.7, 8.4.26,
//    8.5.6 and 8.5.11 in it, e.g. %LOCALAPPDATA%\envkit\services\php. Copied; never written to. ──

fn real_root() -> Option<PathBuf> {
    std::env::var_os("ENVKIT_REAL_PHP_ROOT").map(PathBuf::from)
}

/// `php.exe` of `root` with `ini` (None: the php.ini next to php.exe, what `php` on PATH reads).
fn php_run(root: &Path, ini: Option<&Path>, args: &[&str]) -> String {
    let mut cmd = std::process::Command::new(root.join("php.exe"));
    if let Some(ini) = ini {
        cmd.arg("-c").arg(ini);
    }
    let out = cmd.args(args).env("PHP_INI_SCAN_DIR", "").env_remove("PHPRC").current_dir(root).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

/// A setting as PHP runs it: php-cgi (what serves the sites; the CLI forces max_execution_time
/// to 0 whatever php.ini says) on a script printing ini_get, with `ini` or the install folder's.
fn php_value(root: &Path, ini: Option<&Path>, key: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("v.php");
    std::fs::write(&script, format!("<?php echo ini_get('{key}');")).unwrap();
    let mut cmd = std::process::Command::new(root.join("php-cgi.exe"));
    if let Some(ini) = ini {
        cmd.arg("-c").arg(ini);
    }
    // OPcache off for the probe only: a copy of a PHP build that also runs elsewhere (the machine's
    // own EnvKit) dies with "Opcode handlers are unusable due to ASLR" before printing anything.
    let out = cmd.args(["-d", "opcache.enable=0", "-q"]).arg(&script).env("PHP_INI_SCAN_DIR", "").env_remove("PHPRC").current_dir(root).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    format!("{}{}", String::from_utf8_lossy(&out.stdout).trim(), if err.trim().is_empty() && out.status.success() { String::new() } else { format!(" [{}; stderr: {err}]", out.status) })
}

/// The settings as PHP itself reports them, with the php.ini it runs with and with the copy.
fn assert_real_php(m: &Machine, what: &str) {
    for v in versions() {
        let (values, on, off) = expected(v);
        let root = m.php_root(v);
        for ini in [Some(m.conf_ini(v)), None] {
            let label = ini.as_ref().map_or("the install folder's php.ini".to_string(), |p| p.display().to_string());
            let mods = php_run(&root, ini.as_deref(), &["-m"]);
            let lines: Vec<String> = mods.lines().map(|l| l.trim().to_lowercase()).collect();
            for e in &on {
                assert!(lines.iter().any(|l| l == e), "{what}: PHP {v} with {label}: {e} is not loaded:\n{mods}");
            }
            for e in &off {
                assert!(!lines.iter().any(|l| l == e), "{what}: PHP {v} with {label}: {e} is loaded:\n{mods}");
            }
            assert!(!mods.contains("Warning") && !mods.contains("Unable to load"), "{what}: PHP {v} with {label}:\n{mods}");
            for (k, want) in &values {
                let got = php_value(&root, ini.as_deref(), k);
                assert_eq!(got.trim(), *want, "{what}: PHP {v} with {label}: {k}");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs ENVKIT_REAL_PHP_ROOT (an installed EnvKit's services\\php)"]
async fn real_php_the_first_launch_keeps_every_setting() {
    let Some(src) = real_root() else { return };
    let m = machine("data", &Php::Real(src));
    let b = before(&m);
    let (_d, c) = common::spawn(&m.data, &m.home).await;
    launch(&c).await;
    assert_php(&m, "first launch");
    assert_real_php(&m, "first launch");
    assert_rest(&m, &b, Some(&c), "first launch").await;
}

/// Services → PHP → Update to the next patch (#153) of the version a site is pinned to: the
/// update gets the pinned version's settings, the site moves with them. 8.5.6 → 8.5.7 here (the
/// default is moved aside first: the target must not be installed), the 8.5.7 archive made from
/// the real copy and served from the download cache (offline).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs ENVKIT_REAL_PHP_ROOT (an installed EnvKit's services\\php)"]
async fn real_php_a_patch_update_keeps_the_pinned_versions_settings() {
    let Some(src) = real_root() else { return };
    let m = machine("data", &Php::Real(src.clone()));
    // The default becomes 8.4.26 and 8.5.7 goes: the update installs it fresh.
    let services = m.data.join("services");
    let manifest = services.join("manifest.json");
    let mut man: Value = serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    man["php"]["version"] = json!(EDITED);
    man["php"]["path"] = json!(m.php_root(EDITED).to_string_lossy());
    std::fs::write(&manifest, serde_json::to_string_pretty(&man).unwrap()).unwrap();
    std::fs::remove_dir_all(m.php_root(DEFAULT)).unwrap();
    let conf = m.data.join("conf");
    std::fs::rename(conf.join(format!("php-{EDITED}")), conf.join("php")).unwrap();
    // The archive of 8.5.7, by its sha256 in the download cache.
    let (cache, stage) = (m.tmp.join("dl-cache"), m.tmp.join("stage"));
    std::fs::create_dir_all(&cache).unwrap();
    let copy = std::process::Command::new("robocopy").arg(src.join(DEFAULT)).arg(&stage).args(["/E", "/NFL", "/NDL", "/NJH", "/NJS", "/NP", "/XF", "php.ini", "php.ini.*"]).status().unwrap();
    assert!(copy.code().unwrap_or(16) < 8);
    let zip = m.tmp.join("php-8.5.7.zip");
    let made = std::process::Command::new("tar.exe").arg("-a").arg("-c").arg("-f").arg(&zip).arg("-C").arg(&stage).arg(".").status().unwrap();
    assert!(made.success());
    let sha = {
        use sha2::{Digest, Sha256};
        Sha256::digest(std::fs::read(&zip).unwrap()).iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    std::fs::copy(&zip, cache.join(&sha)).unwrap();
    let extra = m.tmp.join("extra.toml");
    std::fs::write(&extra, format!("[[artifact]]\nid = \"php\"\nversion = \"{DEFAULT}\"\nos = \"windows\"\narch = \"x86_64\"\nformat = \"zip\"\nsha256 = \"{sha}\"\nmirror = \"https://mirror.invalid/php-{DEFAULT}.zip\"\nurls = []\n")).unwrap();

    let (_d, c) = common::spawn_env(&m.data, &m.home, &[("ENVKIT_TEST_EXTRA_ARTIFACTS", &extra), ("ENVKIT_DOWNLOAD_CACHE", &cache)]).await;
    c.call("apply", json!({})).await.unwrap();
    let mut r = c.call("services.updatePhpPatch", json!({ "from": VICTIM, "to": DEFAULT })).await.unwrap_or_else(|e| panic!("updatePhpPatch: {}", e.message));
    r.as_object_mut().unwrap().remove("progress");
    assert_eq!((r["sitesMoved"].clone(), r["carried"]["ini"].clone()), (json!(1), json!(true)), "{r}");
    c.call("apply", json!({})).await.unwrap();
    let list = c.call("sites.list", json!({})).await.unwrap();
    assert!(list.as_array().unwrap().iter().any(|s| s["name"] == "blog" && s["php"] == DEFAULT), "the pinned site moved: {list}");
    // 8.5.7 now runs with 8.5.6's settings (classic's, healed), in conf/ and in its folder.
    let ini = conf.join(format!("php-{DEFAULT}")).join("php.ini");
    let (values, on, _) = expected(VICTIM);
    for probe in [Some(ini.clone()), None] {
        let mods = php_run(&m.php_root(DEFAULT), probe.as_deref(), &["-m"]).to_lowercase();
        for e in &on {
            assert!(mods.lines().any(|l| l.trim() == *e), "PHP {DEFAULT} after the update ({probe:?}): {e}\n{mods}");
        }
        for (k, want) in &values {
            let got = php_value(&m.php_root(DEFAULT), probe.as_deref(), k);
            assert_eq!(got.trim(), *want, "PHP {DEFAULT} after the update ({probe:?}): {k}");
        }
    }
    let _ = (m.http, m.https, m.mysql);
}
