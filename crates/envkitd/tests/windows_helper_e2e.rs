//! Windows: the hosts block and the CA trust through the elevated helper (Electron's
//! src/helper/hosts.ts + cert.ts, ssl-trust.ts caTrustPlan).
//!
//! Runs where the test itself is elevated (an administrator's ssh session is): envkitd is then elevated
//! too and starts envkit-helper.exe directly, Electron's usual path (its app force-elevates).
//! The UAC prompt path (a non-elevated envkitd, ShellExecuteEx "runas") needs someone to click
//! Yes and is not covered here.
//!
//! Nothing machine-wide is left behind: the hosts file is a file of the test's own (the helper is
//! the `test-seams` build, which honours ENVKIT_HOSTS_FILE; the real hosts file is compared
//! before and after), and the CA is a throwaway one made for this data folder, removed from the
//! machine Root store by its thumbprint (also on a failed run, by the guard).
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

fn helper() -> Option<PathBuf> {
    let p = common::bin("envkit-helper", "");
    p.is_file().then_some(p)
}

fn real_hosts() -> PathBuf {
    PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\drivers\etc\hosts")
}

fn in_root_store(thumb: &str) -> bool {
    Command::new("certutil").args(["-store", "Root", thumb]).output().unwrap().status.success()
}

/// Removes the test CA from the machine Root store however the test ends.
struct CaGuard(Option<String>);
impl Drop for CaGuard {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            if in_root_store(t) {
                let _ = Command::new("certutil").args(["-delstore", "Root", t]).output();
            }
        }
    }
}

/// None when this test can't run here (not elevated, or no helper packed next to envkitd).
fn ready() -> Option<PathBuf> {
    let Some(h) = helper() else {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: no envkit-helper.exe");
        eprintln!("SKIP: envkit-helper.exe (test-seams build) is not next to envkitd");
        return None;
    };
    // `hosts-clear` on a file holding a preview block: the test-seams build empties that file. A
    // shipped helper would read the machine's hosts file instead, which has no such block, so it
    // writes nothing there either way, and the test stops.
    let probe = tempfile::tempdir().unwrap();
    let hosts = probe.path().join("hosts");
    std::fs::write(&hosts, "# BEGIN envkit-next (managed by EnvKit; edits inside are replaced)\r\n127.0.0.1\tprobe.test\r\n# END envkit-next\r\n").unwrap();
    let real_before = std::fs::read(real_hosts()).unwrap();
    let out = Command::new(&h).arg("hosts-clear").env("ENVKIT_HOSTS_FILE", &hosts).output().unwrap();
    assert_eq!(std::fs::read(real_hosts()).unwrap(), real_before, "the machine's hosts file is untouched");
    if out.status.code() == Some(77) {
        assert!(std::env::var_os("ENVKIT_REQUIRE_E2E").is_none(), "required end-to-end test would skip: not elevated");
        eprintln!("SKIP: not elevated");
        return None;
    }
    assert!(out.status.success() && std::fs::read_to_string(&hosts).unwrap().is_empty(), "the helper must be the test-seams build: {out:?}");
    Some(h)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosts_and_ca_through_the_elevated_helper() {
    let Some(helper) = ready() else { return };
    let real_before = std::fs::read(real_hosts()).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let hosts = tmp.path().join("hosts");
    let original = "# Copyright (c) 1993-2009 Microsoft Corp.\r\n127.0.0.1 localhost\r\n";
    std::fs::write(&hosts, original).unwrap();
    let (daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_HOSTS_FILE", &hosts), ("ENVKIT_HELPER", &helper)]).await;

    // Hosts: adding a site writes the block (CRLF, the rest kept); removing it restores the file.
    let site = home.join("Sites").join("hello");
    std::fs::create_dir_all(&site).unwrap();
    let added = c.call("sites.add", json!({ "name": "hello", "root": site })).await.unwrap();
    let text = std::fs::read_to_string(&hosts).unwrap();
    assert!(text.starts_with(original) && text.contains("\r\n127.0.0.1\thello.test\r\n# END envkit-next\r\n"), "{added}\n{text:?}");
    assert!(!text.replace("\r\n", "").contains('\n'), "CRLF only: {text:?}");
    let st = c.call("hosts.status", json!({})).await.unwrap();
    assert_eq!(st["complete"], true, "{st}");
    c.call("sites.remove", json!({ "name": "hello" })).await.unwrap();
    assert_eq!(std::fs::read_to_string(&hosts).unwrap(), original, "hosts restored exactly");

    // CA: not trusted yet; trust puts it in the machine Root store (elevated: no user-store
    // dialog), untrust takes exactly that certificate out again.
    let st = c.call("ca.status", json!({})).await.unwrap();
    let thumb = st["thumbprint"].as_str().unwrap_or_else(|| panic!("{st}")).to_string();
    let _guard = CaGuard(Some(thumb.clone()));
    assert_eq!((st["system"].clone(), st["elevated"].clone()), (json!(false), json!(true)), "{st}");
    let t = c.call("ca.trust", json!({})).await.unwrap();
    assert_eq!((t["system"]["ok"].clone(), t["system"]["store"].clone()), (json!(true), json!("machine")), "{t}");
    assert!(in_root_store(&thumb), "certutil -store Root {thumb}");
    let st = c.call("ca.status", json!({})).await.unwrap();
    assert_eq!((st["system"].clone(), st["machine"].clone(), st["user"].clone()), (json!(true), json!(true), json!(false)), "{st}");
    let info = c.call("ca.info", json!({})).await.unwrap();
    assert_eq!(info["trusted"], true, "{info}");
    let u = c.call("ca.untrust", json!({})).await.unwrap();
    assert_eq!((u["system"]["ok"].clone(), u["system"]["removed"].clone()), (json!(true), json!(true)), "{u}");
    assert!(!in_root_store(&thumb), "removed from the machine Root store");
    drop(c);
    drop(daemon);
    assert_eq!(std::fs::read(real_hosts()).unwrap(), real_before, "the machine's hosts file is untouched");
}

/// The helper on its own: an adopted install (`--electron-block`) keeps the Electron app's own
/// block where it is, in Electron's format and CRLF (tests/fixtures/electron-install/hosts is
/// what Electron's hostsAdd wrote), and drops a preview block.
#[test]
fn electron_block_in_place_with_crlf() {
    let Some(helper) = ready() else { return };
    let fx = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("fixtures").join("electron-install").join("hosts");
    let fx = if fx.is_file() { fx } else { Path::new(env!("CARGO_MANIFEST_DIR")).join("../envkit-core/tests/fixtures/electron-install/hosts") };
    let electron = std::fs::read_to_string(fx).unwrap().replace('\n', "\r\n");
    let tmp = tempfile::tempdir().unwrap();
    let hosts = tmp.path().join("hosts");
    std::fs::write(&hosts, format!("{electron}# BEGIN envkit-next (managed by EnvKit; edits inside are replaced)\r\n127.0.0.1\tshop.test\r\n# END envkit-next\r\n")).unwrap();
    let run = |args: &[&str]| {
        let o = Command::new(&helper).args(args).env("ENVKIT_HOSTS_FILE", &hosts).output().unwrap();
        assert!(o.status.success(), "{args:?}: {o:?}");
    };
    run(&["hosts-set", "--electron-block", "shop.test"]);
    assert_eq!(std::fs::read_to_string(&hosts).unwrap(), electron, "one block, Electron's, unchanged");
    run(&["hosts-set", "--electron-block", "shop.test", "blog.test"]);
    let t = std::fs::read_to_string(&hosts).unwrap();
    assert_eq!(t, electron.replace("127.0.0.1 shop.test\r\n", "127.0.0.1 blog.test\r\n127.0.0.1 shop.test\r\n"), "{t:?}");
    run(&["hosts-clear", "--electron-block"]);
    assert_eq!(std::fs::read_to_string(&hosts).unwrap(), "127.0.0.1 localhost\r\n# a line of the user\r\n");

    // What the Electron app could have written (an underscore, the configured TLD, a
    // real domain) next to an ANSI comment. Wanted names stay, the removed site's goes, the bytes
    // outside the block are untouched, and the first write left the original beside it.
    let bak = tmp.path().join("hosts.envkit.bak");
    let first = std::fs::read(&bak).unwrap();
    let ansi = b"# caf\xE9\r\n127.0.0.1 localhost\n# BEGIN envkit\r\n127.0.0.1 api.example.com\r\n127.0.0.1 my_app.dev\r\n127.0.0.1 removed.dev\r\n# END envkit\r\n";
    std::fs::write(&hosts, ansi).unwrap();
    run(&["hosts-set", "--electron-block", "--tld", "dev", "--keep", "api.example.com", "my_app.dev", "shop.dev"]);
    assert_eq!(std::fs::read(&hosts).unwrap(), b"# caf\xE9\r\n127.0.0.1 localhost\n# BEGIN envkit\r\n127.0.0.1 my_app.dev\r\n127.0.0.1 shop.dev\r\n127.0.0.1 api.example.com\r\n# END envkit\r\n");
    assert_eq!(std::fs::read(&bak).unwrap(), first, "the backup is the file before EnvKit's first change");
    let refused = Command::new(&helper).args(["hosts-set", "--tld", "com", "bank.com"]).env("ENVKIT_HOSTS_FILE", &hosts).output().unwrap();
    assert!(!refused.status.success(), "a public TLD is never written: {refused:?}");
}
