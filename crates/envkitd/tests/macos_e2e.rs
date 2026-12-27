//! End to end on macOS: the real envkitd with a throwaway data dir and HOME installs nginx,
//! PHP-FPM and Redis from EnvKit's mirror (checksums checked), serves `hello.test` over
//! HTTPS from its own CA on free high ports (curl --resolve: /etc/hosts is not touched,
//! nor the keychain), reloads nginx for a second site, and leaves nothing running.
//! Needs network for the downloads (~100 MB, PHP being most of it).
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Our service binaries still running from inside `data`.
fn ours_running(data: &Path) -> Vec<String> {
    let root = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    let out = Command::new("/bin/ps").args(["-axo", "pid=,comm="]).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| {
            let exe = l.trim().split_once(' ').map(|(_, e)| e.trim()).unwrap_or_default();
            std::fs::canonicalize(exe).map(|e| e.starts_with(&root)).unwrap_or(false)
        })
        .map(str::to_string)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installs_and_serves_a_test_site_over_https_on_macos() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home) = (tmp.path().join("data"), tmp.path().join("home"));
    let site_dir = home.join("Sites").join("hello");
    std::fs::create_dir_all(&site_dir).unwrap();
    std::fs::write(site_dir.join("index.php"), "<?php echo 'hello from php ' . PHP_VERSION . ' on ' . PHP_OS_FAMILY . ' ext=' . (extension_loaded('mbstring') ? 'mbstring' : 'none');").unwrap();
    std::fs::write(site_dir.join("static.txt"), "plain file").unwrap();
    let (http, https, fpm, redis) = (free_port(), free_port(), free_port(), free_port());
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("config.toml"),
        format!("[general]\ntld = \"test\"\nmanage_hosts = false\n[services.nginx]\nport = {http}\nssl_port = {https}\n[services.php]\nport = {fpm}\n[services.redis]\nport = {redis}\n"),
    )
    .unwrap();
    let (daemon, c) = common::spawn(&data, &home).await;

    let st = c.call("status", json!({})).await.unwrap();
    let mut php_version = String::new();
    for id in ["nginx", "php", "redis"] {
        let s = st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
        assert_eq!(s["installed"], false, "{s}");
        let t = Instant::now();
        let r = c.call("services.install", json!({ "id": id })).await.unwrap_or_else(|e| panic!("install {id}: {e}"));
        assert_eq!(r["service"]["installed"], true, "{r}");
        eprintln!("installed {id} {} in {:.1}s", r["service"]["version"], t.elapsed().as_secs_f32());
        if id == "php" {
            php_version = r["service"]["version"].as_str().unwrap_or_default().to_string();
        }
    }
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    for id in ["php", "redis", "nginx"] {
        assert!(Path::new(manifest[id]["path"].as_str().unwrap_or_default()).is_dir(), "{id}: {manifest}");
    }

    let site = c.call("sites.add", json!({ "name": "hello", "root": site_dir })).await.unwrap();
    assert_eq!(site["url"], format!("https://hello.test:{https}"));
    for id in ["php", "redis", "nginx"] {
        let s = c.call("services.start", json!({ "id": id })).await.unwrap();
        assert_eq!(s["state"], "running", "{id}: {s}");
    }

    let ca = data.join("certs").join("ca.crt");
    let curl = |host: &str, url: String| {
        let out = Command::new("/usr/bin/curl")
            .args(["-sS", "--max-time", "10", "--cacert"])
            .arg(&ca)
            .args(["--resolve", &format!("{host}:{https}:127.0.0.1"), "--resolve", &format!("{host}:{http}:127.0.0.1")])
            .arg(url)
            .output()
            .unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string(), String::from_utf8_lossy(&out.stderr).to_string())
    };
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/"));
    assert!(ok, "curl failed: {err}");
    // The version installed (the catalog's default, 8.5 since #214), as windows_e2e checks (#149).
    assert!(!php_version.is_empty() && body.starts_with(&format!("hello from php {php_version} ")), "{body}");
    assert!(body.contains("on Darwin"), "{body}");
    assert!(body.contains("ext=mbstring"), "{body}");
    let (ok, body, _) = curl("hello.test", format!("https://hello.test:{https}/static.txt"));
    assert!(ok && body == "plain file", "{body}");
    common::doctor_http_round(&c, "hello").await;
    common::nginx_settings_round(&c, &data, &|n| common::post_status(&["/usr/bin/curl"], &ca, "hello.test", https, n)).await;
    common::site_state_round(&c, &data, "hello", &|n| common::post_status(&["/usr/bin/curl"], &ca, "hello.test", https, n)).await;
    common::wake_listener_round(&c, &data, "hello", &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p), &|n| common::post_status(&["/usr/bin/curl"], &ca, "hello.test", https, n)).await;
    common::redis_settings_round(&c, redis).await;
    common::redis_browser_round(&c, redis).await;
    common::group_a_round(&c).await;
    common::group_b_round().await;
    common::group_c_round().await;
    common::proxy_and_docroot_round(&c, &data, "hello", &site_dir, &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p)).await;
    common::domain_round(&c, &data, "hello", &site_dir, &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p)).await;
    common::lan_round(&c, &data, "hello", http, &["/usr/bin/curl"]).await;
    common::log_paths_round(&c, &home).await;
    common::custom_config_round(&c, &data, "hello", &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p)).await;
    common::rewrite_round(&c, &data, "hello", http, https, &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p), &|h, p| common::http_head(&["/usr/bin/curl"], h, http, p)).await;
    common::tld_round(&c, &data, "hello", &site_dir, &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p)).await;

    // The default PHP (Settings → PHP "Make default", MCP set_default_php): the installed
    // version can be made the default again; a version that isn't installed is refused.
    let v = c.call("default_php", json!({})).await.unwrap();
    let st = c.call("php.setDefault", json!({ "version": v })).await.unwrap();
    assert!(st["services"].as_array().unwrap().iter().any(|s| s["id"] == "php" && s["state"] == "running"), "{st}");
    assert_eq!(c.call("set_default_php", json!({ "version": v })).await.unwrap(), v);
    assert!(c.call("php.setDefault", json!({ "version": "5.6.40" })).await.is_err());
    common::live_reload_round(&c, &data, "hello", &["/usr/bin/curl"], &ca, https).await;
    common::xdebug_round(&c, &data, &site_dir, &["/usr/bin/curl"], &ca, https).await;
    common::php_pin_round(&c, "hello", &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p)).await;
    common::php_patch_round(&c, &data, "hello", &|h, p| common::get_body(&["/usr/bin/curl"], &ca, h, https, p)).await;
    common::python_badges_round(&c).await;
    common::frankenphp_round(&c, &data, &["/usr/bin/curl"], &ca).await;
    common::apache_mac_round(&c, &data, &["/usr/bin/curl"], &ca).await;

    // PHP settings: saved to php.ini, PHP restarted because it runs, the page sees the value.
    std::fs::write(site_dir.join("mem.php"), "<?php echo ini_get('memory_limit');").unwrap();
    let saved = c.call("php.saveSettings", json!({ "patch": { "memory_limit": "321M" } })).await.unwrap();
    assert_eq!(c.call("php.settings", json!({})).await.unwrap()["settings"]["memory_limit"], "321M", "the Settings page reads it back");
    assert_eq!(saved["settings"]["memory_limit"], "321M", "{saved}");
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/mem.php"));
    assert!(ok && body == "321M", "{body} {err}");

    // PHP extensions: an add-on turned off and back on, seen by the running site; an unknown
    // one is refused; the recommended set; PHP stopped and started by version, and restarted.
    std::fs::write(site_dir.join("ext.php"), "<?php echo strtolower(implode(',', get_loaded_extensions()));").unwrap();
    let list = c.call("php.extensions", json!({})).await.unwrap();
    let exts = list["extensions"].as_array().unwrap();
    assert!(exts.iter().all(|e| !e["name"].as_str().unwrap().starts_with('.')), "{list}");
    // Windows loads mbstring from ext\; the macOS build has it compiled in and ships PECL
    // add-ons (off until turned on) in ext/.
    let ext = ["mbstring", "sockets", "calendar", "exif", "bcmath", "apcu", "igbinary", "ds", "pcov"]
        .into_iter()
        .find_map(|n| exts.iter().find(|e| e["name"] == n && e["builtin"] == false))
        .unwrap_or_else(|| panic!("no add-on extension to toggle: {list}"));
    let (pick, was_on) = (ext["name"].as_str().unwrap().to_string(), ext["enabled"] == true);
    let loaded = || {
        let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/ext.php"));
        assert!(ok, "{body} {err}");
        body.split(',').any(|e| e == pick)
    };
    assert_eq!(loaded(), was_on);
    for on in [!was_on, was_on] {
        let r = c.call("php.setExtension", json!({ "name": pick, "enabled": on })).await.unwrap();
        assert_eq!(r["extensions"].as_array().unwrap().iter().find(|e| e["name"] == pick.as_str()).unwrap()["enabled"], on, "{r}");
        assert_eq!(loaded(), on, "{pick} enabled={on}");
    }
    assert!(c.call("php.setExtension", json!({ "name": "no_such_ext", "enabled": true })).await.is_err());
    common::mcp_php_round(&c, &pick, None).await;
    let rec = c.call("php.enableRecommended", json!({})).await.unwrap();
    assert!(rec["extensions"].as_array().unwrap().iter().any(|e| e["recommended"] == true && e["enabled"] == true), "{rec}");
    let php_state = |v: &Value| v.as_array().unwrap().iter().find(|p| p["default"] == true).unwrap()["state"].clone();
    let versions = c.call("php.versions", json!({})).await.unwrap();
    let default_ver = versions.as_array().unwrap().iter().find(|p| p["default"] == true).unwrap()["version"].as_str().unwrap().to_string();
    let stopped = c.call("php.stopVersion", json!({ "version": default_ver })).await.unwrap();
    assert_eq!(php_state(&stopped), "stopped", "{stopped}");
    let started = c.call("php.startVersion", json!({ "version": default_ver })).await.unwrap();
    assert_eq!(php_state(&started), "running", "{started}");
    let restarted = c.call("php.restart", json!({})).await.unwrap();
    assert_eq!(php_state(&restarted), "running", "{restarted}");
    let (ok, body, err) = curl("hello.test", format!("https://hello.test:{https}/mem.php"));
    assert!(ok && body == "321M", "after restart: {body} {err}");
    assert!(c.call("php.startVersion", json!({ "version": "5.6" })).await.is_err());

    let mut r = TcpStream::connect(("127.0.0.1", redis)).unwrap();
    r.write_all(b"PING\r\n").unwrap();
    let mut buf = [0u8; 7];
    r.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"+PONG\r\n");

    // A second site while nginx runs: reloaded (HUP), same master.
    let pid_of = |st: &Value, id: &str| st["services"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap()["pid"].clone();
    let nginx_pid = pid_of(&c.call("status", json!({})).await.unwrap(), "nginx");
    let other = home.join("Sites").join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("index.html"), "other site").unwrap();
    c.call("sites.add", json!({ "name": "other", "root": other })).await.unwrap();
    let (ok, body, err) = curl("other.test", format!("https://other.test:{https}/"));
    assert!(ok && body == "other site", "{body} {err}");
    assert_eq!(pid_of(&c.call("status", json!({})).await.unwrap(), "nginx"), nginx_pid);

    // Switching to the installed version restarts it; a version that isn't there is refused.
    let nginx_version = c.call("status", json!({})).await.unwrap()["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").unwrap()["version"].as_str().unwrap().to_string();
    assert!(c.call("services.setActive", json!({ "id": "nginx", "version": "0.0.1" })).await.is_err());
    let st = c.call("services.setActive", json!({ "id": "nginx", "version": nginx_version })).await.unwrap();
    assert_eq!(st["services"].as_array().unwrap().iter().find(|s| s["id"] == "nginx").unwrap()["state"], "running", "{st}");
    // Removing Redis while it runs stops it first and drops its record.
    let st = c.call("services.uninstall", json!({ "id": "redis" })).await.unwrap();
    let rd = st["services"].as_array().unwrap().iter().find(|s| s["id"] == "redis").unwrap().clone();
    assert_eq!((rd["installed"].clone(), rd["state"].clone()), (json!(false), json!("stopped")), "{rd}");
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(data.join("services/manifest.json")).unwrap()).unwrap();
    assert!(manifest.get("redis").is_none() && manifest.get("nginx").is_some(), "{manifest}");
    assert!(!data.join("services").join("redis").exists());

    let s = c.call("services.stop", json!({ "id": "nginx" })).await.unwrap();
    assert_eq!(s["state"], "stopped", "{s}");
    assert!(envkit_platform::current().listeners().unwrap().iter().all(|l| l.port != https), "https port still held");

    // Stop all (the Dashboard's Stop button) then Start all.
    let stopped: Vec<Value> = serde_json::from_value(c.call("services.stopAll", json!({})).await.unwrap()).unwrap();
    assert!(!stopped.is_empty() && stopped.iter().all(|s| s["state"] != "running"), "{stopped:?}");
    let started: Vec<Value> = serde_json::from_value(c.call("services.startAll", json!({})).await.unwrap()).unwrap();
    assert!(started.iter().any(|s| s["id"] == "nginx" && s["state"] == "running"), "{started:?}");
    common::services_off_round(&c, &data).await;

    c.call("daemon.stop", json!({})).await.unwrap();
    drop(c);
    let mut daemon = daemon;
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        if daemon.child.try_wait().unwrap().is_some() {
            break;
        }
        assert!(Instant::now() < until, "daemon did not exit after daemon.stop");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let left = ours_running(&data);
    assert!(left.is_empty(), "left running: {left:#?}");
}

/// A `#!/bin/sh` script in `dir` (the seams below).
fn seam_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// Settings → HTTPS → Trust (ssl.trust) on macOS through the daemon's ops, with stand-ins for
/// the keychains, `security` and the admin helper (ENVKIT_MAC_SYSTEM_KEYCHAIN /
/// ENVKIT_MAC_LOGIN_KEYCHAIN, ENVKIT_SECURITY, ENVKIT_HELPER, ENVKIT_ELEVATE, as the unit tests in
/// system_macos.rs): the real keychains are never read or written and no admin prompt appears.
/// The login keychain first (no admin), then the System keychain through the helper when the
/// login keychain refuses (caTrustPlan on darwin), and Untrust by SHA-1.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ca_trust_through_the_ops_against_keychain_seams() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, d) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("seams"));
    for p in [&data, &home, &d] {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    // `security`: a keychain is a folder of <sha1>.pem files.
    let security = |fail_login_add: bool| {
        let refuse = if fail_login_add { "echo 'SecTrustSettingsSetTrustSettings: The authorization was canceled by the user.' >&2; exit 1; " } else { "" };
        seam_script(
            &d,
            "security",
            &format!(
                r#"echo "$*" >> "{log}"
verb="$1"; shift
case "$verb" in
  find-certificate) kc="$4"; [ -d "$kc" ] || exit 0; for f in "$kc"/*.pem; do [ -f "$f" ] || continue; printf 'SHA-1 hash: %s\n' "$(basename "$f" .pem)"; cat "$f"; done ;;
  add-trusted-cert) {refuse}while [ "$1" != "-k" ]; do shift; done; kc="$2"; cert="$3"; mkdir -p "$kc"; cp "$cert" "$kc/$(cat "{d}/next-sha")".pem ;;
  delete-certificate) f="$3/$2.pem"; [ -f "$f" ] || {{ echo 'Unable to delete certificate matching "x"' >&2; exit 1; }}; rm "$f" ;;
esac"#,
                log = d.join("security.log").display(),
                d = d.display()
            ),
        )
    };
    let sec = security(false);
    let sys = d.join("System.keychain");
    let login = d.join("login.keychain-db");
    let helper = seam_script(
        &d,
        "envkit-helper",
        &format!(
            r#"echo "$*" >> "{log}"
case "$1" in
  ca-install) mkdir -p "{sys}"; cp "$2" "{sys}/$(cat "{d}/next-sha")".pem ;;
  ca-remove) rm -f "{sys}/$2.pem" ;;
esac"#,
            log = d.join("helper.log").display(),
            sys = sys.display(),
            d = d.display()
        ),
    );
    let elevate = seam_script(&d, "elevate", "\"$@\"");
    let (_daemon, c) = common::spawn_env(
        &data,
        &home,
        &[("ENVKIT_HELPER", &helper), ("ENVKIT_ELEVATE", &elevate), ("ENVKIT_SECURITY", &sec), ("ENVKIT_MAC_SYSTEM_KEYCHAIN", &sys), ("ENVKIT_MAC_LOGIN_KEYCHAIN", &login)],
    )
    .await;

    let st = c.call("ca.status", json!({})).await.unwrap();
    assert_eq!(st["system"], false, "{st}");
    let t = st["thumbprint"].as_str().unwrap_or_else(|| panic!("no thumbprint: {st}")).to_string();
    std::fs::write(d.join("next-sha"), &t).unwrap();

    // The login keychain takes it: no admin prompt.
    let r = c.call("ca.trust", json!({})).await.unwrap();
    assert_eq!((r["system"]["ok"].clone(), r["system"]["store"].clone(), r["thumbprint"].clone()), (json!(true), json!("user"), json!(t)), "{r}");
    assert!(!d.join("helper.log").exists(), "no admin prompt for the login keychain");
    assert!(login.join(format!("{t}.pem")).is_file());
    let st = c.call("ca.status", json!({})).await.unwrap();
    assert_eq!((st["system"].as_bool(), st["user"].as_bool(), st["machine"].as_bool()), (Some(true), Some(true), Some(false)), "{st}");
    assert_eq!(c.call("ca.trust", json!({})).await.unwrap()["system"]["already"], true);
    let u = c.call("ca.untrust", json!({})).await.unwrap();
    assert_eq!((u["user"]["ok"].clone(), u["system"]["removed"].clone()), (json!(true), json!(false)), "{u}");
    assert_eq!(c.call("ca.status", json!({})).await.unwrap()["system"], false);

    // The login keychain refuses (the trust dialog was cancelled): the System keychain through
    // the helper, then Untrust takes it out by SHA-1 there too.
    security(true);
    let r = c.call("ca.trust", json!({})).await.unwrap();
    assert_eq!((r["system"]["ok"].clone(), r["system"]["store"].clone()), (json!(true), json!("machine")), "{r}");
    assert!(r["userError"].as_str().unwrap_or_default().contains("canceled"), "{r}");
    let ca_path = data.join("certs").join("ca.crt");
    assert_eq!(std::fs::read_to_string(d.join("helper.log")).unwrap(), format!("ca-install {}\n", ca_path.display()));
    assert_eq!(c.call("ca.status", json!({})).await.unwrap()["machine"], true);
    let u = c.call("ca.untrust", json!({})).await.unwrap();
    assert_eq!(u["system"]["removed"], true, "{u}");
    assert!(std::fs::read_to_string(d.join("helper.log")).unwrap().ends_with(&format!("ca-remove {t}\n")));
    assert_eq!(c.call("ca.status", json!({})).await.unwrap()["system"], false);
}

/// #209 through the daemon: a capitalised site name and a share host no longer sink the whole
/// hosts write; a site called `my_app` is written as Electron names it, `myapp.test`. Stand-ins for the helper, the admin prompt and the
/// hosts file (ENVKIT_HELPER, ENVKIT_ELEVATE, ENVKIT_HOSTS_FILE): /etc/hosts is never read or
/// written and no prompt appears. The fake helper writes the block the real one would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosts_sync_writes_every_local_name_and_drops_stale_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, d) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("seams"));
    for p in [&data, &home, &d] {
        std::fs::create_dir_all(p).unwrap();
    }
    let roots: Vec<_> = ["a", "b", "c"].iter().map(|n| tmp.path().join("sites").join(n)).collect();
    for r in &roots {
        std::fs::create_dir_all(r).unwrap();
        std::fs::write(r.join("index.html"), "hi").unwrap();
    }
    // The resolver file (dns_resolver.rs) is its own test: this one is about the hosts block.
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\ndns_resolver = \"off\"\n").unwrap();
    std::fs::write(
        data.join("sites.json"),
        serde_json::to_string_pretty(&json!([
            { "name": "shopToGo", "root": roots[0] },
            { "name": "shop", "root": roots[1], "share_subdomain": "shop" },
            { "name": "my_app", "root": roots[2] },
        ]))
        .unwrap(),
    )
    .unwrap();
    let hosts = d.join("hosts");
    let begin = "# BEGIN envkit-next (managed by EnvKit; edits inside are replaced)";
    std::fs::write(&hosts, format!("127.0.0.1\tlocalhost\n{begin}\n127.0.0.1\told-project.test\n::1\told-project.test\n# END envkit-next\n")).unwrap();
    let helper = seam_script(
        &d,
        "envkit-helper",
        &format!(
            r#"echo "$*" >> "{log}"
[ "$1" = hosts-set ] || exit 3
shift
{{ printf '127.0.0.1\tlocalhost\n%s\n' '{begin}'; for n in "$@"; do printf '127.0.0.1\t%s\n::1\t%s\n' "$n" "$n"; done; echo '# END envkit-next'; }} > "{hosts}""#,
            log = d.join("helper.log").display(),
            hosts = hosts.display(),
        ),
    );
    let elevate = seam_script(&d, "elevate", "\"$@\"");
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_HELPER", &helper), ("ENVKIT_ELEVATE", &elevate), ("ENVKIT_HOSTS_FILE", &hosts)]).await;

    let st = c.call("hosts.status", json!({})).await.unwrap();
    assert_eq!(st["hostnames"], json!(["shoptogo.test", "shop.test", "myapp.test"]), "{st}");
    assert_eq!(st["skipped"], json!([]), "{st}");
    assert_eq!(st["extra"], json!(["old-project.test"]), "{st}");

    let r = c.call("hosts.sync", json!({})).await.unwrap();
    assert_eq!((r["ok"].clone(), r["changed"].clone(), r["removed"].clone()), (json!(true), json!(true), json!(["old-project.test"])), "{r}");
    assert_eq!(std::fs::read_to_string(d.join("helper.log")).unwrap(), "hosts-set shoptogo.test shop.test myapp.test\n");
    let text = std::fs::read_to_string(&hosts).unwrap();
    assert!(text.contains("127.0.0.1\tshoptogo.test") && !text.contains("old-project") && !text.contains("envkit.net"), "{text}");
    assert_eq!(c.call("hosts.status", json!({})).await.unwrap()["complete"], true);

    // Everything in place: no second prompt.
    let r = c.call("hosts.sync", json!({})).await.unwrap();
    assert_eq!(r["changed"], false, "{r}");
    assert_eq!(std::fs::read_to_string(d.join("helper.log")).unwrap().lines().count(), 1);

    // A refused prompt is an error the caller sees, with the names it was for.
    seam_script(&d, "elevate", "echo 'the administrator prompt was cancelled' >&2; exit 1");
    std::fs::write(&hosts, "127.0.0.1\tlocalhost\n").unwrap();
    let r = c.call("hosts.sync", json!({})).await.unwrap();
    assert_eq!(r["ok"], false, "{r}");
    assert!(r["error"].as_str().unwrap_or_default().contains("cancelled"), "{r}");
}

/// The macOS resolver (dns_resolver.rs) through the daemon: the first sync that has to ask for
/// the password writes /etc/resolver/test instead of the hosts names; after that new .test names
/// need no prompt; turning it off removes the file and writes the names in the same prompt.
/// Stand-ins for the helper, the prompt, /etc/hosts and /etc/resolver (ENVKIT_HELPER,
/// ENVKIT_ELEVATE, ENVKIT_HOSTS_FILE, ENVKIT_RESOLVER_DIR); the responder listens on a free port.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_resolver_file_is_one_prompt_and_new_names_need_none() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, d) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("seams"));
    let resolver = d.join("resolver");
    for p in [&data, &home, &d, &resolver] {
        std::fs::create_dir_all(p).unwrap();
    }
    let roots: Vec<_> = ["a", "b", "c"].iter().map(|n| tmp.path().join("sites").join(n)).collect();
    for r in &roots {
        std::fs::create_dir_all(r).unwrap();
        std::fs::write(r.join("index.html"), "hi").unwrap();
    }
    let port = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    std::fs::write(data.join("config.toml"), format!("[general]\ntld = \"test\"\ndns_resolver_port = {port}\n")).unwrap();
    std::fs::write(data.join("sites.json"), serde_json::to_string_pretty(&json!([{ "name": "a", "root": roots[0] }, { "name": "b", "root": roots[1] }])).unwrap()).unwrap();
    let hosts = d.join("hosts");
    std::fs::write(&hosts, "127.0.0.1\tlocalhost\n").unwrap();
    // envkit_helper::RESOLVER_MARKER: the first line that makes the file EnvKit's own.
    let marker = "# managed by EnvKit — do not edit; removed when the EnvKit DNS resolver is disabled";
    let helper = seam_script(
        &d,
        "envkit-helper",
        &format!(
            r#"echo "$*" >> "{log}"
case "$1" in
  resolver-set) printf '%s\nnameserver 127.0.0.1\nport %s\n' '{marker}' "$3" > "{resolver}/$2" ;;
  resolver-remove) rm -f "{resolver}/$2" ;;
  hosts-set) shift; {{ printf '127.0.0.1\tlocalhost\n'; for n in "$@"; do case "$n" in --*) ;; *) printf '127.0.0.1\t%s\n::1\t%s\n' "$n" "$n" ;; esac; done; }} > "{hosts}" ;;
  *) exit 3 ;;
esac"#,
            log = d.join("helper.log").display(),
            resolver = resolver.display(),
            hosts = hosts.display(),
        ),
    );
    let elevate = seam_script(&d, "elevate", "\"$@\"");
    let (_daemon, c) = common::spawn_env(&data, &home, &[("ENVKIT_HELPER", &helper), ("ENVKIT_ELEVATE", &elevate), ("ENVKIT_HOSTS_FILE", &hosts), ("ENVKIT_RESOLVER_DIR", &resolver), ("ENVKIT_DEV_AS_INSTALLED", Path::new("1"))]).await;
    let log = || std::fs::read_to_string(d.join("helper.log")).unwrap_or_default();

    // Names missing from /etc/hosts: the prompt that comes anyway writes the resolver file only.
    let r = c.call("hosts.sync", json!({})).await.unwrap();
    assert_eq!((r["ok"].clone(), r["resolved"].clone()), (json!(true), json!(["a.test", "b.test"])), "{r}");
    assert_eq!(log(), format!("resolver-set test {port}\n"));
    assert_eq!(std::fs::read_to_string(&hosts).unwrap(), "127.0.0.1\tlocalhost\n", "no hosts write");
    // The responder answers for them.
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut q = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0, 3];
    q.extend_from_slice(b"new\x04test\x00\x00\x01\x00\x01");
    sock.send_to(&q, ("127.0.0.1", port)).unwrap();
    let mut buf = [0u8; 512];
    let n = sock.recv(&mut buf).unwrap();
    assert_eq!(&buf[n - 4..n], &[127, 0, 0, 1], "{:?}", &buf[..n]);
    let st = c.call("dns.status", json!({})).await.unwrap();
    assert_eq!((st["resolver"]["listening"].clone(), st["resolver"]["osConfigured"].clone(), st["resolver"]["error"].clone()), (json!(true), json!(true), json!(null)), "{st}");

    // A third site: no prompt.
    c.call("sites.add", json!({ "name": "c", "root": roots[2] })).await.unwrap();
    let r = c.call("hosts.sync", json!({})).await.unwrap();
    assert_eq!(r["changed"], false, "{r}");
    assert_eq!(log().lines().count(), 1, "{}", log());

    // Off: the file goes and the names go to /etc/hosts, in one run.
    c.call("settings.save", json!({ "patch": { "general": { "dns_resolver": "off" } } })).await.unwrap();
    assert_eq!(log().lines().skip(1).collect::<Vec<_>>(), ["resolver-remove test", "hosts-set a.test b.test c.test"]);
    assert!(!resolver.join("test").exists());
    assert!(std::fs::read_to_string(&hosts).unwrap().contains("127.0.0.1\tc.test"));
}

/// #208 through the daemon: started with launchd's PATH (as from the Finder), a site whose dev
/// command is `yarn start` runs although `yarn` lives only on the login shell's PATH. The login
/// shell is a stand-in (ENVKIT_LOGIN_SHELL) reading a throwaway rc; the developer's own shell
/// and HOME are never used.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dev_server_finds_a_tool_only_the_login_shell_has() {
    let tmp = tempfile::tempdir().unwrap();
    let (data, home, d, root) = (tmp.path().join("data"), tmp.path().join("home"), tmp.path().join("seams"), tmp.path().join("app"));
    for p in [&data, &home, &d, &root] {
        std::fs::create_dir_all(p).unwrap();
    }
    std::fs::write(data.join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n").unwrap();
    std::fs::write(root.join("package.json"), r#"{"scripts":{"start":"x"}}"#).unwrap();
    let tools = d.join("yarn-bin");
    std::fs::create_dir_all(&tools).unwrap();
    // `yarn start`: serves the project folder on $PORT (what a real dev server would do).
    seam_script(&tools, "yarn", "echo \"$PATH\" > \"$PWD/seen-path\"; exec /usr/bin/python3 -m http.server \"$PORT\" --bind 127.0.0.1");
    let rc = d.join("rc");
    std::fs::write(&rc, format!("echo rc noise\nexport PATH=\"{}:$PATH\"\n", tools.display())).unwrap();
    let shell = seam_script(&d, "login-shell", &format!(". '{}'\nshift 3\nexec /bin/sh -c \"$1\"", rc.display()));
    let launchd = Path::new("/usr/bin:/bin:/usr/sbin:/sbin");
    let (_daemon, c) = common::spawn_env(&data, &home, &[("PATH", launchd), ("ENVKIT_LOGIN_SHELL", &shell)]).await;

    c.call("sites.add", json!({ "name": "app", "root": root })).await.unwrap();
    let port = free_port();
    let r = c.call("sites.setDevServer", json!({ "name": "app", "port": port, "command": "yarn start" })).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        if Instant::now() > deadline {
            let log = std::fs::read_dir(data.join("logs")).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().contains("site-app")).map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect::<String>();
            panic!("the dev server never listened: {r:?}\n{log}");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let seen = std::fs::read_to_string(root.join("seen-path")).unwrap();
    assert!(seen.contains(&tools.display().to_string()) && seen.contains("/usr/bin"), "{seen}");
    c.call("sites.setDevServer", json!({ "name": "app", "port": null })).await.unwrap();
    c.call("sites.remove", json!({ "name": "app" })).await.unwrap();
}
