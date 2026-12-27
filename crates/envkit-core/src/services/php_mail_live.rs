//! PHP's `mail()`, called by a page a real web server serves, read back from a real Mailpit. The
//! command line proves nothing here: a program php-cgi starts for a request has no usable output.

use serde_json::{json, Value};

use crate::settings::config::Site;
use crate::engine::Engine;
use crate::test_live as live;

/// Sends what the address says and answers with what `mail()` returned and complained about.
const PAGE: &str = r#"<?php
ini_set('display_errors', '0');
ini_set('html_errors', '0');
$ok = mail($_GET['to'], $_GET['subject'], "First line\r\n.\r\nlast line", $_GET['headers'] ?? '', $_GET['params'] ?? '');
header('Content-Type: application/json');
echo json_encode(['php' => PHP_VERSION, 'ok' => $ok, 'error' => error_get_last()['message'] ?? null]);
"#;

async fn site(folder: &std::path::Path, server: &'static str, php: &std::path::Path, version: &str) -> Option<(std::sync::Arc<Engine>, u16)> {
    let [program, mailpit] = crate::test_tools::servers([server, "mailpit"])?;
    std::fs::create_dir_all(folder).unwrap();
    let e = crate::test_engine::engine(folder);
    live::install(&e, server, "1.0.0", &program);
    live::install(&e, "php", version, php);
    live::install(&e, "mailpit", "1.34.1", &mailpit);
    let root = folder.join("projects").join("shop");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), PAGE).unwrap();
    let http = live::use_server(&e, server, |c| c.sites.push(Site { name: "shop".into(), root, ..Default::default() }));
    Some((e, http))
}

fn api(e: &Engine, path: &str) -> Value {
    serde_json::from_str(live::body(&live::get(e.config.get().ports.mailpit_http, "127.0.0.1", path))).unwrap()
}

/// `more`: request lines after Host.
fn mail(http: u16, query: &str, more: &str) -> Value {
    let answer = live::send(http, &format!("GET /index.php?{query} HTTP/1.0\r\nHost: shop.test{more}"), "");
    serde_json::from_str(live::body(&answer)).unwrap_or_else(|_| panic!("{answer}"))
}

/// Sends one, and it is in Mailpit as it was sent. `from`: the From address it must have.
async fn arrives(e: &Engine, http: u16, what: &str, query: &str, more: &str, from: Option<&str>) {
    let subject = format!("Order {}", what.len() + query.len());
    let said = mail(http, &format!("to=jane%40example.com&subject={}&{query}", subject.replace(' ', "%20")), more);
    assert_eq!((&said["ok"], &said["error"]), (&json!(true), &Value::Null), "{what}: {said}");
    let mut got = Value::Null;
    for _ in 0..50 {
        got = api(e, "/api/v1/messages")["messages"][0].clone();
        if got["Subject"] == subject {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!((&got["Subject"], &got["To"][0]["Address"]), (&json!(subject), &json!("jane@example.com")), "{what}");
    if let Some(from) = from {
        assert_eq!(got["From"]["Address"], from, "{what}");
    }
    let text = api(e, &format!("/api/v1/message/{}", got["ID"].as_str().unwrap()))["Text"].as_str().unwrap().replace("\r\n", "\n");
    assert_eq!(text.trim_end(), "First line\n.\nlast line", "{what}");
    live::send(e.config.get().ports.mailpit_http, "DELETE /api/v1/messages HTTP/1.0\r\nHost: 127.0.0.1", "");
}

const FROM: &str = "headers=From%3A%20Shop%20%3Cshop%40shop.test%3E";

/// Every way a page calls it, then what it says while Mailpit is stopped.
async fn round(e: &Engine, server: &'static str, http: u16, what: &str) {
    let mut units = live::units(server);
    units.push("mailpit");
    live::start(e, &units).await;
    arrives(e, http, what, "a=1", "", None).await;
    arrives(e, http, what, FROM, "", Some("shop@shop.test")).await;
    arrives(e, http, what, &format!("{FROM}&params=-fbounce%40shop.test"), "", Some("shop@shop.test")).await;
    e.supervisor.stop("mailpit").await.unwrap();
    units.pop();
    let said = mail(http, "to=jane%40example.com&subject=lost", "");
    assert_eq!(said["ok"], false, "{what}: {said}");
    let port = e.config.get().ports.mailpit_smtp;
    let why = said["error"].as_str().unwrap_or_default();
    assert!(why.contains(&format!("127.0.0.1\" port {port}")) || why.contains(&format!("localhost\" port {port}")), "{what}: {said}");
    let log = if server == "frankenphp" { crate::services::frankenphp::log_dir(&e.data).join("php_error.log") } else { e.data.log_for("php-error") };
    let log = std::fs::read_to_string(&log).unwrap_or_else(|err| panic!("{}: {err}", log.display()));
    assert!(log.contains("mail(): Failed to connect to mailserver"), "{what}: {log}");
    live::stop(e, &units).await;
}

/// cmd reads `&`, `%` and `^` in a command line.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_reaches_mailpit_on_every_web_server() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let Some([php]) = crate::test_tools::servers(["php"]) else { return };
    for folder in ["my data", "R&D 100% %TEMP% ^x"] {
        for server in live::WEB_SERVERS {
            let tmp = tempfile::tempdir().unwrap();
            let Some((e, http)) = site(&tmp.path().join(folder), server, &php, "8.4.28").await else { continue };
            round(&e, server, http, &format!("{server} in {folder}")).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_reaches_mailpit_on_every_php() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let Some([php]) = crate::test_tools::servers(["php"]) else { return };
    for f in std::fs::read_dir(php.parent().unwrap()).unwrap().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(version) = name.strip_prefix("php-") else { continue };
        let tmp = tempfile::tempdir().unwrap();
        let Some((e, http)) = site(&tmp.path().join("my data"), "nginx", &f.path(), version).await else { return };
        round(&e, "nginx", http, &format!("PHP {version}")).await;
        eprintln!("ok PHP {version}");
    }
}

/// A php.ini that already sends to Mailpit over SMTP stays as it is, and works.
#[tokio::test(flavor = "multi_thread")]
async fn a_php_ini_that_names_mailpit_stays_as_it_is() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let Some([php]) = crate::test_tools::servers(["php"]) else { return };
    for host in ["127.0.0.1", "localhost"] {
        let tmp = tempfile::tempdir().unwrap();
        let Some((e, http)) = site(&tmp.path().join("my data"), "nginx", &php, "8.4.28").await else { return };
        let ini = e.data.conf("php").join("php.ini");
        let own = format!("[mail function]\nSMTP = {host}\nsmtp_port = {}\nsendmail_from = me@shop.test\n", e.config.get().ports.mailpit_smtp);
        std::fs::write(&ini, &own).unwrap();
        crate::engine::apply_current(&e.config, &e.data).unwrap();
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(text.starts_with(&own), "{text}");
        for key in ["SMTP", "smtp_port", "sendmail_from", "sendmail_path"] {
            assert_eq!(text.matches(&format!("{key} =")).count(), usize::from(key != "sendmail_path"), "{key}: {text}");
        }
        round(&e, "nginx", http, &format!("own SMTP = {host}")).await;
    }
}

/// The PHP with Xdebug that on-demand debugging sends a request to.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_under_xdebug_reaches_mailpit() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let Some([php]) = crate::test_tools::servers(["php"]) else { return };
    if !php.join("ext").join("php_xdebug.dll").is_file() {
        return crate::test_tools::skip("no php_xdebug.dll in the ext folder of ENVKIT_TEST_SERVERS/php");
    }
    let tmp = tempfile::tempdir().unwrap();
    let Some((e, http)) = site(&tmp.path().join("my data"), "nginx", &php, "8.4.28").await else { return };
    let on = |c: &mut crate::settings::config::Config| {
        c.general.insert("xdebug".into(), true.into());
        Ok(())
    };
    e.config.update(on).unwrap();
    crate::engine::apply_current(&e.config, &e.data).unwrap();
    // The normal PHP is not even up.
    live::start(&e, &["mailpit", "nginx", crate::engine::XDEBUG_UNIT]).await;
    arrives(&e, http, "Xdebug", FROM, "\r\nCookie: XDEBUG_SESSION=1", Some("shop@shop.test")).await;
    live::stop(&e, &["mailpit", "nginx", crate::engine::XDEBUG_UNIT]).await;
}
