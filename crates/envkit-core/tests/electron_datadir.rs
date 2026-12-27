//! Contract: the Rust engine reads and keeps an Electron EnvKit data dir.
//! Fixtures are real data dirs from a Windows PC (tests/fixtures/electron, secrets
//! replaced). Each test is one behaviour of src/config/store.ts / sites-registry.ts, or a
//! rule that keeps the user's data safe.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

use std::path::{Path, PathBuf};

use envkit_core::settings::config::{ConfigStore, Site};

const FIXTURES: &[&str] = &["box-main", "ci-scratch-ka", "ci-ui-scratch-rb"];

fn fixture(name: &str) -> (tempfile::TempDir, PathBuf) {
    let src = fixtures().join("electron").join(name);
    let t = tempfile::tempdir().unwrap();
    copy_dir(&src, t.path());
    let p = t.path().join("config.toml");
    (t, p)
}

/// tests/fixtures, or ENVKIT_CORE_FIXTURES where the tests run away from the source tree
/// (a cross-compiled test gets them next to it).
fn fixtures() -> PathBuf {
    std::env::var_os("ENVKIT_CORE_FIXTURES").map(PathBuf::from).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
}

fn copy_dir(src: &Path, dst: &Path) {
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            std::fs::create_dir_all(&to).unwrap();
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), &to).unwrap();
        }
    }
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = vec![];
    for e in walk(dir) {
        out.push((e.strip_prefix(dir).unwrap().to_string_lossy().into_owned(), std::fs::read(&e).unwrap()));
    }
    out.sort();
    out
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// Lines of `b` that are not in `a` and the reverse (order-aware diff is overkill here).
fn changed_lines(a: &str, b: &str) -> (Vec<String>, Vec<String>) {
    let la: Vec<&str> = a.lines().collect();
    let lb: Vec<&str> = b.lines().collect();
    let added = lb.iter().filter(|l| !la.contains(l)).map(|s| s.to_string()).collect();
    let removed = la.iter().filter(|l| !lb.contains(l)).map(|s| s.to_string()).collect();
    (added, removed)
}

#[test]
fn reads_the_electron_settings() {
    let (_t, p) = fixture("box-main");
    let c = ConfigStore::open(&p).unwrap().get();
    assert_eq!(c.tld, "test");
    assert_eq!((c.ports.http, c.ports.https), (80, 443));
    assert_eq!(c.ports.php_fpm, 9000, "services.php.port unset = 9000");
    assert_eq!((c.ports.redis, c.ports.mysql, c.ports.postgres), (6379, 3306, 5432));
    assert_eq!((c.ports.mailpit_smtp, c.ports.mailpit_http), (1025, 8025));
    assert_eq!(c.php_ports.get("8.4.26"), Some(&9002));
    assert_eq!(c.php_ports.get("8.5.11"), Some(&9001));
    assert!(c.system.manage_hosts);
    let names: Vec<_> = c.sites.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["hello", "hello-2"]);
    assert_eq!(c.sites[0].root, PathBuf::from(r"C:\Users\me\AppData\Local\envkit\projects\hello"));
}

#[test]
fn opening_and_a_no_op_save_write_nothing() {
    for f in FIXTURES {
        let (t, p) = fixture(f);
        let before = snapshot(t.path());
        let store = ConfigStore::open(&p).unwrap();
        store.update(|_| Ok(())).unwrap();
        store.update(|c| {
            // Same values written back: still no change on disk.
            let tld = c.tld.clone();
            c.tld = tld;
            Ok(())
        })
        .unwrap();
        assert_eq!(snapshot(t.path()), before, "{f}");
    }
}

#[test]
fn changing_one_port_changes_one_line() {
    for f in FIXTURES {
        let (_t, p) = fixture(f);
        let before = std::fs::read_to_string(&p).unwrap();
        let store = ConfigStore::open(&p).unwrap();
        store.update(|c| {
            c.ports.redis = 6390;
            Ok(())
        })
        .unwrap();
        let after = std::fs::read_to_string(&p).unwrap();
        let (added, removed) = changed_lines(&before, &after);
        assert_eq!(added, ["port = 6390"], "{f}");
        assert_eq!(after.lines().count(), before.lines().count(), "{f}");
        assert_eq!(removed, ["port = 6379"], "{f}");
        // The new value is in [services.redis], read back through an independent parser.
        let v: toml::Value = toml::from_str(&after).unwrap();
        assert_eq!(v["services"]["redis"]["port"].as_integer(), Some(6390), "{f}");
        assert_eq!(ConfigStore::open(&p).unwrap().get().ports.redis, 6390);
    }
}

#[test]
fn new_isolated_php_port_keeps_quoted_version_keys() {
    let (_t, p) = fixture("box-main");
    let store = ConfigStore::open(&p).unwrap();
    let port = store.php_port("8.6.0").unwrap();
    assert_eq!(port, 9004, "lowest free above 9000 after 9001-9003");
    let after = std::fs::read_to_string(&p).unwrap();
    for line in ["\"8.4.26\" = 9002", "\"8.5.11\" = 9001", "\"8.5.7\" = 9003", "\"8.6.0\" = 9004"] {
        assert!(after.contains(line), "missing {line:?} in:\n{after}");
    }
    assert!(after.contains("[services.mysql.instances.\"11.8.9\"]"), "{after}");
    let v: toml::Value = toml::from_str(&after).unwrap();
    assert_eq!(v["services"]["php"]["isolated_ports"]["8.6.0"].as_integer(), Some(9004));
    assert_eq!(v["services"]["mysql"]["instances"]["11.8.9"]["port"].as_integer(), Some(3307));
    // Removing a version removes only its line.
    store
        .update(|c| {
            c.php_ports.remove("8.5.7");
            Ok(())
        })
        .unwrap();
    let after2 = std::fs::read_to_string(&p).unwrap();
    let (added, removed) = changed_lines(&after, &after2);
    assert!(added.is_empty(), "{added:?}");
    assert_eq!(removed, ["\"8.5.7\" = 9003"]);
}

#[test]
fn a_data_dir_without_isolated_ports_gets_the_table_once() {
    let (_t, p) = fixture("ci-scratch-ka");
    let before = std::fs::read_to_string(&p).unwrap();
    assert!(!before.contains("isolated_ports"));
    ConfigStore::open(&p).unwrap().php_port("8.3.1").unwrap();
    let after = std::fs::read_to_string(&p).unwrap();
    assert_eq!(after.matches("[services.php.isolated_ports]").count(), 1, "{after}");
    let v: toml::Value = toml::from_str(&after).unwrap();
    assert!(v["services"]["php"]["isolated_ports"]["8.3.1"].as_integer().is_some());
    // Everything that was there is still there, unchanged.
    for line in before.lines() {
        assert!(after.contains(line), "lost {line:?}");
    }
}

#[test]
fn a_leading_bom_is_read() {
    let (_t, p) = fixture("box-main");
    let text = std::fs::read_to_string(&p).unwrap().replace("tld = \"test\"", "tld = \"local\"");
    std::fs::write(&p, format!("\u{feff}{text}")).unwrap();
    assert_eq!(ConfigStore::open(&p).unwrap().get().tld, "local");
}

#[test]
fn an_invalid_stored_port_is_the_default_in_memory_only() {
    let (_t, p) = fixture("box-main");
    let text = std::fs::read_to_string(&p).unwrap().replacen("ssl_port = 443", "ssl_port = 80443", 1);
    std::fs::write(&p, &text).unwrap();
    let store = ConfigStore::open(&p).unwrap();
    assert_eq!(store.get().ports.https, 443);
    store
        .update(|c| {
            c.ports.redis = 6391;
            Ok(())
        })
        .unwrap();
    assert!(std::fs::read_to_string(&p).unwrap().contains("ssl_port = 80443"), "only the next save of that key changes it");
}

#[test]
fn sections_this_build_does_not_know_survive_and_none_appear() {
    // silo / pgadmin / mongoExpress exist only once installed or enabled
    // (silo-existing-user.test.ts: an existing config.toml never gains one by itself).
    for f in FIXTURES {
        let (_t, p) = fixture(f);
        let before: toml::Value = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let store = ConfigStore::open(&p).unwrap();
        store
            .update(|c| {
                c.tld = "dev".into();
                c.ports.https = 8443;
                Ok(())
            })
            .unwrap();
        store.php_port("8.9.9").unwrap();
        let after: toml::Value = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        for id in ["silo", "pgadmin", "mongoExpress", "minio", "mercure", "rustfs", "typesense"] {
            assert_eq!(before["services"].get(id), after["services"].get(id), "{f}: services.{id}");
        }
        let keys = |v: &toml::Value| v.as_table().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&before["services"]), keys(&after["services"]), "{f}");
        assert_eq!(keys(&before), keys(&after), "{f}");
        assert_eq!(after["general"]["tld"].as_str(), Some("dev"));
        assert_eq!(after["services"]["nginx"]["ssl_port"].as_integer(), Some(8443));
        // ENVKIT_PARITY_OUT: a folder to copy these to, to read them with Electron's own parser.
        if let Ok(out) = std::env::var("ENVKIT_PARITY_OUT") {
            let to = Path::new(&out).join(f);
            std::fs::create_dir_all(&to).unwrap();
            std::fs::copy(&p, to.join("config.toml")).unwrap();
            let sites = p.with_file_name("sites.json");
            if sites.exists() {
                std::fs::copy(sites, to.join("sites.json")).unwrap();
            }
        }
    }
}

/// Every leaf of a TOML value as (dotted path, value); a table or array with nothing in it
/// counts as a leaf too.
fn leaves(v: &toml::Value, at: &str, out: &mut Vec<(String, toml::Value)>) {
    match v {
        toml::Value::Table(t) if !t.is_empty() => {
            for (k, x) in t {
                leaves(x, &format!("{at}/{k}"), out);
            }
        }
        x => out.push((at.to_string(), x.clone())),
    }
}

/// The switch test's question (config.toml's hash changed after the first Rust start): what a
/// Rust launch and a Rust settings save write into a config.toml the Electron app wrote. Every
/// key and value Electron wrote is still there with the same value and type, in the same order,
/// and the only new leaves are the two this test sets. Opening, reading and saving the same
/// values write nothing (opening_and_a_no_op_save_write_nothing). The before/after pairs go to
/// ENVKIT_PARITY_OUT, to be loaded with the Electron app's own loadConfig (src/config/store.ts)
/// and compared.
#[test]
fn sections_and_every_value_electron_wrote_survive_a_rust_start_and_save() {
    for f in FIXTURES {
        let (_t, p) = fixture(f);
        let before_text = std::fs::read_to_string(&p).unwrap();
        let store = ConfigStore::open(&p).unwrap();
        // A read-only start: the settings page, status, a save of what is already there.
        let _ = store.get();
        store.update(|_| Ok(())).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before_text, "{f}: a start that changes nothing writes nothing");
        // What a start can add (a PHP version installed since: its sticky port) and one setting
        // saved from Settings (a [general] key this build does not model).
        store.php_port("8.9.9").unwrap();
        store
            .update(|c| {
                c.general.insert("reduce_effects".into(), serde_json::json!(true));
                Ok(())
            })
            .unwrap();
        let after_text = std::fs::read_to_string(&p).unwrap();
        let (before, after): (toml::Value, toml::Value) = (toml::from_str(&before_text).unwrap(), toml::from_str(&after_text).unwrap());
        let (mut b, mut a) = (vec![], vec![]);
        leaves(&before, "", &mut b);
        leaves(&after, "", &mut a);
        for (path, value) in &b {
            // reduce_effects may be there already (then its value is what Electron wrote or true).
            if path == "/general/reduce_effects" {
                continue;
            }
            // An empty isolated_ports table is a leaf before and a parent after.
            if path == "/services/php/isolated_ports" {
                continue;
            }
            let now = a.iter().find(|(k, _)| k == path).unwrap_or_else(|| panic!("{f}: {path} is gone"));
            assert_eq!(&now.1, value, "{f}: {path}");
            assert_eq!(now.1.type_str(), value.type_str(), "{f}: {path} changed type");
        }
        let new: Vec<&str> = a.iter().filter(|(k, _)| !b.iter().any(|(x, _)| x == k)).map(|(k, _)| k.as_str()).collect();
        assert!(new.iter().all(|k| ["/services/php/isolated_ports/8.9.9", "/general/reduce_effects"].contains(k)), "{f}: new keys {new:?}");
        // Text level: no line Electron wrote is gone or reordered (the new ones are insertions).
        let kept: Vec<&str> = after_text.lines().filter(|l| before_text.lines().any(|m| m == *l)).collect();
        let (_, removed) = changed_lines(&before_text, &after_text);
        assert!(removed.iter().all(|l| l.starts_with("reduce_effects")), "{f}: lines gone {removed:?}");
        let mut it = kept.iter();
        for line in before_text.lines().filter(|l| !l.starts_with("reduce_effects")) {
            assert!(it.any(|k| k == &line), "{f}: {line:?} moved");
        }
        if let Ok(out) = std::env::var("ENVKIT_PARITY_OUT") {
            let to = Path::new(&out).join(format!("roundtrip-{f}"));
            std::fs::create_dir_all(&to).unwrap();
            std::fs::write(to.join("config.before.toml"), &before_text).unwrap();
            std::fs::write(to.join("config.toml"), &after_text).unwrap();
        }
    }
}

#[test]
fn an_unreadable_config_is_set_aside_like_electron_does() {
    let (t, p) = fixture("box-main");
    std::fs::write(&p, "[general\ntld = ").unwrap();
    let store = ConfigStore::open(&p).unwrap();
    assert_eq!(store.get().tld, "test");
    assert!(!p.exists());
    let aside = std::fs::read_dir(t.path()).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().starts_with("config.toml.corrupt-"));
    assert!(aside);
    // Sites still come from sites.json.
    assert_eq!(store.get().sites.len(), 2);
}

#[test]
fn site_changes_keep_every_field_this_build_does_not_model() {
    let project = tempfile::tempdir().unwrap();
    let (t, p) = fixture("box-main");
    let sites = t.path().join("sites.json");
    // An Electron site with fields the Rust engine doesn't model yet, and an entry Electron skips.
    let rich = serde_json::json!([
        { "name": "hello", "root": "/srv/hello", "aliases": ["h.test"], "favorite": true,
          "queue_workers": [{ "id": "q1", "queue": "default" }], "php_version": "8.4.26",
          "share_auth": { "user": "u" }, "doc_root": "public" },
        { "root": "/srv/nameless" },
        { "name": "api", "root": "/srv/api", "dev_server": { "enabled": true, "port": 5173, "script": "dev", "mode": "dev" } }
    ]);
    std::fs::write(&sites, serde_json::to_string_pretty(&rich).unwrap()).unwrap();
    let store = ConfigStore::open(&p).unwrap();
    let c = store.get();
    assert_eq!(c.sites.len(), 2);
    let hello = &c.sites[0];
    assert_eq!((hello.doc_root.as_str(), hello.php.as_deref()), ("public", Some("8.4.26")));
    let api = &c.sites[1];
    assert_eq!((api.proxy_port, api.command.as_deref()), (Some(5173), Some("dev")));

    store.update_site("hello", |s| {
        s.doc_root = "web".into();
        Ok(())
    })
    .unwrap();
    store.add_site(Site { name: "new-one".into(), root: project.path().to_path_buf(), ..Default::default() }).unwrap();
    store.remove_site("api").unwrap();

    let after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&sites).unwrap()).unwrap();
    let list = after.as_array().unwrap();
    assert_eq!(list.len(), 3, "{after:#}");
    assert_eq!(list[0]["doc_root"], "web");
    for k in ["aliases", "favorite", "queue_workers", "share_auth", "php_version"] {
        assert_eq!(list[0][k], rich[0][k], "{k}");
    }
    let keys: Vec<_> = list[0].as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, ["name", "root", "aliases", "favorite", "queue_workers", "php_version", "share_auth", "doc_root"], "field order kept");
    assert_eq!(list[1], rich[1], "an entry Electron skips is kept as it is");
    assert_eq!(list[2]["name"], "new-one");
    assert!(list[2].get("dev_server").is_none() && list[2].get("doc_root").is_none());
}

#[test]
fn sites_json_is_written_like_json_stringify_with_two_spaces() {
    let project = tempfile::tempdir().unwrap();
    let (t, p) = fixture("box-main");
    let sites = t.path().join("sites.json");
    let before = std::fs::read_to_string(&sites).unwrap();
    let store = ConfigStore::open(&p).unwrap();
    store.add_site(Site { name: "zz".into(), root: project.path().to_path_buf(), ..Default::default() }).unwrap();
    store.remove_site("zz").unwrap();
    assert_eq!(std::fs::read_to_string(&sites).unwrap(), before, "add then remove gives Electron's own bytes back");
}

#[test]
fn a_corrupt_sites_json_is_kept_aside_not_overwritten() {
    let (t, p) = fixture("box-main");
    std::fs::write(t.path().join("sites.json"), "[{\"name\": ").unwrap();
    let store = ConfigStore::open(&p).unwrap();
    assert!(store.get().sites.is_empty());
    let kept = std::fs::read_dir(t.path()).unwrap().filter_map(|e| e.ok()).find(|e| e.file_name().to_string_lossy().starts_with("sites.json.corrupt-"));
    assert_eq!(std::fs::read_to_string(kept.unwrap().path()).unwrap(), "[{\"name\": ");
}

#[test]
fn files_the_engine_does_not_own_are_never_touched() {
    let project = tempfile::tempdir().unwrap();
    let (t, p) = fixture("box-main");
    let others = ["analytics.json", "wake.json", "support.json", "cron.json", "env-paths.json", "machine-state.json", "sites-ignored.json", "services/manifest.json"];
    let before: Vec<_> = others.iter().map(|f| std::fs::read(t.path().join(f)).unwrap()).collect();
    let store = ConfigStore::open(&p).unwrap();
    store
        .update(|c| {
            c.tld = "dev".into();
            Ok(())
        })
        .unwrap();
    store.add_site(Site { name: "x".into(), root: project.path().to_path_buf(), ..Default::default() }).unwrap();
    let after: Vec<_> = others.iter().map(|f| std::fs::read(t.path().join(f)).unwrap()).collect();
    assert_eq!(before, after);
}
