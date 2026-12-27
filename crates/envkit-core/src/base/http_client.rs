//! One HTTP client setup for every outbound request (Electron's proxyFetch + trust-store):
//! Settings → Network's proxy (`general.proxy_url`), else HTTPS_PROXY / HTTP_PROXY / ALL_PROXY,
//! with NO_PROXY and loopback targets always direct; and the extra CA bundle
//! (`general.ca_cert_path`, a PEM file) trusted next to the built-in roots. Both settings were
//! saved and read by nothing but the site-icon fetch, so behind a proxy or TLS inspection
//! installs, updates, sharing and certificates failed.
//!
//! ureq's proxy belongs to the agent, not the request, so a builder is made for the URL it will
//! fetch: `http_client::builder(url)` in place of `ureq::AgentBuilder::new()`.
//!
//! Every request trusts Mozilla's roots plus the operating system's store (Windows' certificate
//! store, the macOS keychain, Linux's CA files; SSL_CERT_FILE / SSL_CERT_DIR when set), as
//! browsers, curl and PowerShell do. With Mozilla's roots alone, a network that re-signs HTTPS
//! with a corporate root (Netskope, Zscaler) failed every download with "invalid peer
//! certificate: UnknownIssuer" even though that root was trusted by Windows (envkit-releases#252).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::SystemTime;

/// The two settings as config.toml has them (untrimmed, possibly empty).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub proxy_url: Option<String>,
    pub ca_cert_path: Option<String>,
}

type Source = Box<dyn Fn() -> Settings + Send + Sync>;

static SOURCE: RwLock<Option<Source>> = RwLock::new(None);

/// Where the settings are read from on every request (the engine's live config), so a change
/// in Settings applies to the next request without a restart.
pub fn set_source(source: Source) {
    if let Ok(mut s) = SOURCE.write() {
        *s = Some(source);
    }
}

pub fn settings() -> Settings {
    SOURCE.read().ok().and_then(|s| s.as_ref().map(|f| f())).unwrap_or_default()
}

/// A builder for a request to `url` with the current settings.
pub fn builder(url: &str) -> ureq::AgentBuilder {
    builder_with(url, &settings())
}

/// The proxy `url` goes through (None = direct). An invalid proxy URL is ignored, as Electron's
/// configureProxy does: a direct connection.
pub fn proxy_for(url: &str, settings: &Settings) -> Option<String> {
    crate::sites::site_icon::proxy_for(url, settings.proxy_url.as_deref()).filter(|p| ureq::Proxy::new(p).is_ok())
}

pub fn builder_with(url: &str, settings: &Settings) -> ureq::AgentBuilder {
    let mut b = ureq::AgentBuilder::new();
    if let Some(p) = proxy_for(url, settings).and_then(|p| ureq::Proxy::new(p).ok()) {
        b = b.proxy(p);
    }
    let extra = settings.ca_cert_path.as_deref().map(str::trim).filter(|p| !p.is_empty()).and_then(|p| tls_with_extra_ca(Path::new(p)));
    if let Some(tls) = extra.or_else(default_tls) {
        b = b.tls_config(tls);
    }
    b
}

/// Mozilla's roots plus `native` (the OS store's certificates); one the TLS stack can't use is
/// skipped, never the whole store.
pub fn roots_from(native: Vec<rustls::pki_types::CertificateDer<'static>>) -> rustls::RootCertStore {
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    roots.add_parsable_certificates(native);
    roots
}

/// The roots every request trusts (see the module doc), read from the OS once. A store that
/// can't be read leaves Mozilla's roots, with a warning.
fn base_roots() -> &'static rustls::RootCertStore {
    static BASE: OnceLock<rustls::RootCertStore> = OnceLock::new();
    BASE.get_or_init(|| {
        let native = rustls_native_certs::load_native_certs();
        for e in &native.errors {
            tracing::warn!("system certificate store: {e}");
        }
        roots_from(native.certs)
    })
}

/// The roots every request trusts (Mozilla's plus the OS store): Files' FTPS connections check
/// a server's certificate against the same ones.
pub fn trusted_roots() -> rustls::RootCertStore {
    base_roots().clone()
}

/// The cryptography of every TLS connection. Deprecated since rustls 0.23.48 because ring has no
/// post-quantum key exchange; the other provider needs a C compiler and CMake to build.
#[allow(deprecated)]
pub fn tls_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// A TLS client that trusts `roots` and nothing else.
pub fn client_config(roots: rustls::RootCertStore) -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    Ok(Arc::new(
        rustls::ClientConfig::builder_with_provider(tls_provider())
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

/// The TLS setup with [`base_roots`], built once; None leaves ureq's default (Mozilla's roots).
fn default_tls() -> Option<Arc<rustls::ClientConfig>> {
    static TLS: OnceLock<Option<Arc<rustls::ClientConfig>>> = OnceLock::new();
    TLS.get_or_init(|| client_config(base_roots().clone()).map_err(|e| tracing::warn!("TLS setup with the system store: {e}")).ok()).clone()
}

/// The built-in roots ([`base_roots`]) plus every certificate in `pem`. Err: no certificate in it, or one that
/// can't be parsed.
pub fn roots_with(pem_text: &str) -> Result<rustls::RootCertStore, String> {
    let blocks: Vec<pem::Pem> = pem::parse_many(pem_text).map_err(|e| e.to_string())?.into_iter().filter(|b| b.tag() == "CERTIFICATE").collect();
    if blocks.is_empty() {
        return Err("no PEM certificate in it (expected \"-----BEGIN CERTIFICATE-----\"; export the root CA as Base-64 encoded X.509)".into());
    }
    let mut roots = base_roots().clone();
    for b in blocks {
        roots.add(rustls::pki_types::CertificateDer::from(b.contents().to_vec())).map_err(|e| e.to_string())?;
    }
    Ok(roots)
}

type Cached = (PathBuf, Option<SystemTime>, Option<Arc<rustls::ClientConfig>>);

/// The TLS setup trusting the file's certificates too; None (the built-in roots only, with a
/// warning once per file version) when the file can't be used: a bad bundle never turns
/// validation off and never blocks every request. Parsed once per file version.
fn tls_with_extra_ca(path: &Path) -> Option<Arc<rustls::ClientConfig>> {
    static CACHE: Mutex<Option<Cached>> = Mutex::new(None);
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((p, m, tls)) = cache.as_ref() {
        if p == path && *m == modified {
            return tls.clone();
        }
    }
    let tls = match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| roots_with(&t)) {
        Ok(roots) => client_config(roots).map_err(|e| tracing::warn!("extra CA bundle {}: {e}", path.display())).ok(),
        Err(e) => {
            tracing::warn!("extra CA bundle {} is not used: {e}", path.display());
            None
        }
    };
    *cache = Some((path.to_path_buf(), modified, tls.clone()));
    tls
}

/// A client that connects every host to 127.0.0.1, never follows redirects. For HTTPS it trusts
/// `ca_pem` (EnvKit's CA) and the public roots (a site with a Let's Encrypt certificate).
pub(crate) fn loopback_agent(ca_pem: Option<&str>, timeout: std::time::Duration) -> Result<ureq::Agent, String> {
    let mut b = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(timeout)
        .resolver(|addr: &str| -> std::io::Result<Vec<std::net::SocketAddr>> {
            let port = addr.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(443);
            Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))])
        });
    if let Some(pem) = ca_pem {
        b = b.tls_config(client_config(roots_with(pem)?).map_err(|e| e.to_string())?);
    }
    Ok(b.build())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn with_proxy(p: &str) -> Settings {
        Settings { proxy_url: Some(p.into()), ca_cert_path: None }
    }

    /// A one-request "proxy": answers 200 and hands back the request head it was sent.
    fn fake_proxy() -> (String, std::thread::JoinHandle<String>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut head = Vec::new();
            let mut buf = [0u8; 1024];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                head.extend_from_slice(&buf[..n]);
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap();
            String::from_utf8_lossy(&head).into_owned()
        });
        (addr, h)
    }

    // The proxy setting reaches a request made with the shared builder.
    #[test]
    fn the_configured_proxy_carries_the_request() {
        let (proxy, seen) = fake_proxy();
        let url = "http://downloads.envkit.invalid/file.zip";
        let body = builder_with(url, &with_proxy(&proxy)).timeout(std::time::Duration::from_secs(10)).build().get(url).call().unwrap().into_string().unwrap();
        assert_eq!(body, "ok");
        let head = seen.join().unwrap();
        // A plain-HTTP request through a proxy names the absolute URL.
        assert!(head.starts_with("GET http://downloads.envkit.invalid/file.zip HTTP/1.1"), "{head}");
    }

    #[test]
    fn loopback_and_bad_proxy_urls_go_direct() {
        let s = with_proxy("http://proxy.corp:3128");
        assert_eq!(proxy_for("https://github.com/x", &s).as_deref(), Some("http://proxy.corp:3128"));
        for local in ["http://127.0.0.1:8025/api", "http://localhost:9000/", "https://[::1]/", "http://app.localhost/"] {
            assert_eq!(proxy_for(local, &s), None, "{local}");
        }
        // Not a URL ureq can use: ignored (Electron's configureProxy), not an error on every request.
        assert_eq!(proxy_for("https://github.com/x", &with_proxy("ftp://proxy.corp:21")), None);
        // Blank is unset.
        assert_eq!(proxy_for("https://github.com/x", &Settings { proxy_url: Some("  ".into()), ca_cert_path: None }), crate::sites::site_icon::proxy_for("https://github.com/x", None));
    }

    #[test]
    fn the_source_is_read_on_every_request() {
        // Only this test installs a source in this test binary.
        let live = Arc::new(Mutex::new(Settings::default()));
        let l = live.clone();
        set_source(Box::new(move || l.lock().unwrap().clone()));
        assert_eq!(settings(), Settings::default());
        *live.lock().unwrap() = with_proxy("http://p:1");
        assert_eq!(settings(), with_proxy("http://p:1"));
        *live.lock().unwrap() = Settings::default();
    }

    fn ca_pem(name: &str) -> String {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.distinguished_name.push(rcgen::DnType::CommonName, name);
        params.self_signed(&rcgen::KeyPair::generate().unwrap()).unwrap().pem()
    }

    // The extra CA bundle is added to the built-in roots, never in place of them.
    #[test]
    fn the_extra_ca_bundle_is_added_to_the_built_in_roots() {
        let builtin = base_roots().len();
        assert!(builtin >= webpki_roots::TLS_SERVER_ROOTS.len() && builtin > 50);
        let bundle = format!("{}\n{}", ca_pem("Corp Inspection Root"), ca_pem("Corp Root 2"));
        assert_eq!(roots_with(&bundle).unwrap().len(), builtin + 2);
        assert!(roots_with("not a certificate").unwrap_err().contains("no PEM certificate"));
        assert!(roots_with("-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n").is_err());

        let d = tempfile::tempdir().unwrap();
        let good = d.path().join("corp.pem");
        std::fs::write(&good, &bundle).unwrap();
        assert!(tls_with_extra_ca(&good).is_some());
        // Unusable files fall back to the built-in roots (None = the default TLS setup).
        let bad = d.path().join("bad.pem");
        std::fs::write(&bad, "garbage").unwrap();
        assert!(tls_with_extra_ca(&bad).is_none());
        assert!(tls_with_extra_ca(&d.path().join("missing.pem")).is_none());
    }

    /// A one-connection-at-a-time HTTPS server on localhost whose certificate is signed by a
    /// corporate inspection root; answers "ok" to each connection that completes the handshake.
    fn inspected_server(conns: usize) -> (String, rustls::pki_types::CertificateDer<'static>) {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca.distinguished_name.push(rcgen::DnType::CommonName, "Netskope Inspection Root");
        let ca_cert = ca.self_signed(&ca_key).unwrap();
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap().signed_by(&leaf_key, &ca_cert, &ca_key).unwrap();
        let server = Arc::new(
            rustls::ServerConfig::builder_with_provider(tls_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![leaf.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(leaf_key.serialize_der().into()))
                .unwrap(),
        );
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://localhost:{}/", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for _ in 0..conns {
                let Ok((tcp, _)) = l.accept() else { return };
                let server = server.clone();
                // One thread per connection: a refused handshake never holds up the next one.
                std::thread::spawn(move || {
                    let _ = tcp.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                    let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(server).unwrap(), tcp);
                    let mut head = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match tls.read(&mut buf) {
                            Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    }
                    let _ = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                    let _ = tls.flush();
                });
            }
        });
        (url, ca_cert.der().clone())
    }

    // envkit-releases#252: behind Netskope, Windows trusts the inspection root but EnvKit used
    // Mozilla's roots only, so every download failed. A root from the OS store is now trusted.
    #[test]
    #[allow(clippy::result_large_err)] // the closure returns ureq::Error as is; test-only
    fn a_root_in_the_os_store_is_trusted() {
        let (url, root) = inspected_server(2);
        let get = |roots: rustls::RootCertStore| ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(10)).tls_config(client_config(roots).unwrap()).build().get(&url).call();

        let mozilla_only = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let err = get(mozilla_only).unwrap_err().to_string();
        assert!(err.contains("invalid peer certificate: UnknownIssuer"), "{err}");

        let with_os_store = roots_from(vec![root]);
        assert!(with_os_store.len() > webpki_roots::TLS_SERVER_ROOTS.len());
        assert_eq!(get(with_os_store).unwrap().into_string().unwrap(), "ok");
    }

    #[test]
    fn every_request_gets_the_os_store_roots() {
        assert!(base_roots().len() >= webpki_roots::TLS_SERVER_ROOTS.len());
        assert!(default_tls().is_some());
        // An unparsable certificate from the store is skipped, not fatal.
        let junk = rustls::pki_types::CertificateDer::from(vec![1u8, 2, 3]);
        assert_eq!(roots_from(vec![junk]).len(), webpki_roots::TLS_SERVER_ROOTS.len());
    }
}
