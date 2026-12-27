//! Real servers and PHP for the live tests, on an engine of the test's own. The programs come from
//! `ENVKIT_TEST_SERVERS` (test_tools).

use std::io::{Read, Write};
use std::path::Path;

use crate::engine::Engine;

/// Caddy and FrankenPHP listen on fixed admin ports, the Xdebug twin on 9100: one live test at a time.
pub(crate) static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) const WEB_SERVERS: [&str; 4] = ["nginx", "caddy", "frankenphp", "apache"];

pub(crate) fn install(e: &Engine, id: &str, version: &str, from: &Path) {
    crate::test_tools::copy_dir(from, &crate::services::installer::install_dir(&e.data, id, version));
    crate::services::installer::set_active(&e.data, id, version).unwrap();
}

pub(crate) fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// `server` is the web server, every service on ports of its own, only on this computer. Returns
/// the http port.
pub(crate) fn use_server(e: &Engine, server: &str, more: impl FnOnce(&mut crate::settings::config::Config)) -> u16 {
    let (http, https, php, smtp, mail) = (free_port(), free_port(), free_port(), free_port(), free_port());
    e.config
        .update(|c| {
            let p = &mut c.ports;
            (p.http, p.https, p.php_fpm, p.mailpit_smtp, p.mailpit_http) = (http, https, php, smtp, mail);
            (p.caddy_http, p.caddy_https) = (http, https);
            (p.frankenphp_http, p.frankenphp_https) = (http, https);
            (p.apache_http, p.apache_https) = (http, https);
            c.web_server = server.into();
            c.lan_access = false;
            more(c);
            Ok(())
        })
        .unwrap();
    crate::engine::apply_current(&e.config, &e.data).unwrap();
    http
}

/// The services a site needs on this web server: Apache and FrankenPHP run PHP themselves.
pub(crate) fn units(server: &'static str) -> Vec<&'static str> {
    if matches!(server, "nginx" | "caddy") { vec!["php", server] } else { vec![server] }
}

pub(crate) async fn start(e: &Engine, units: &[&str]) {
    for u in units {
        // A busy machine can take longer than one start waits.
        let mut started = e.supervisor.start_up(u).await.map(drop);
        for _ in 0..4 {
            if started.is_ok() {
                break;
            }
            started = e.supervisor.start_up(u).await.map(drop);
        }
        started.unwrap_or_else(|err| panic!("{u} did not start: {err}"));
    }
}

pub(crate) async fn stop(e: &Engine, units: &[&str]) {
    for u in units.iter().rev() {
        e.supervisor.stop(u).await.unwrap();
    }
}

/// The answer to a request sent byte by byte as given: no client library tidies it. `head` has no
/// line break at its end. HTTP/1.0, so that the answer comes in one piece.
pub(crate) fn send(port: u16, head: &str, body: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(60))).unwrap();
    write!(s, "{head}\r\nConnection: close\r\n\r\n{body}").unwrap();
    let mut out = vec![];
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn get(port: u16, host: &str, target: &str) -> String {
    send(port, &format!("GET {target} HTTP/1.0\r\nHost: {host}"), "")
}

/// [`send`] over HTTPS, as the tunnel does it.
pub(crate) fn send_tls(e: &Engine, host: &str, head: &str) -> String {
    let mut roots = rustls::RootCertStore::empty();
    let ca = std::fs::read(e.data.root().join("certs/ca.crt")).unwrap();
    roots.add(rustls::pki_types::CertificateDer::from(pem::parse(ca).unwrap().into_contents())).unwrap();
    let provider = crate::base::http_client::tls_provider();
    let tls = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth();
    let mut client = rustls::ClientConnection::new(std::sync::Arc::new(tls), host.to_string().try_into().unwrap()).unwrap();
    let mut tcp = std::net::TcpStream::connect(("127.0.0.1", e.config.get().ports.https)).unwrap();
    tcp.set_read_timeout(Some(std::time::Duration::from_secs(60))).unwrap();
    let mut s = rustls::Stream::new(&mut client, &mut tcp);
    write!(s, "{head}\r\nConnection: close\r\n\r\n").unwrap();
    let mut out = vec![];
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn body(answer: &str) -> &str {
    answer.split_once("\r\n\r\n").map_or("", |(_, b)| b)
}
