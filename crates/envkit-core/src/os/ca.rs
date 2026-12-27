//! Local certificate authority and per-site leaf certificates.
//!
//! A data dir that has `ca.key` but no `ca.crt` is damaged, not new. We never generate a
//! fresh CA over an existing key: that would destroy the key of the CA the computer already
//! trusts. The caller gets an error and the files stay as they are.
//!
//! An existing CA is used as it is, whoever made it: name and dates come from `ca.crt`
//! itself, and the Electron app's key (node-forge, PKCS#1 `RSA PRIVATE KEY`) loads too.
//! So both apps share one CA, and one trust-store entry, in the same data dir.

use std::path::{Path, PathBuf};

use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType, ExtendedKeyUsagePurpose, GeneralSubtree, IsCa,
    KeyIdMethod, KeyPair, KeyUsagePurpose, NameConstraints,
};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use crate::base::atomic::{write_atomic, write_atomic_mode};
use crate::base::paths::DataDir;

/// The real app's CA is "EnvKit Local CA" (shared/brand.ts caCommonName). A scratch instance
/// (a test's or a debug build's data folder, an `ENVKIT_DATA_DIR` run) names a CA it creates
/// differently: on macOS trust and untrust remove every same-named certificate from the keychains
/// (hasStaleLocalCa, untrustLocalCa), so a scratch CA carrying the real name could take the real
/// app's CA out. Same rule as the scratch pointer (data_dir.rs)
/// and hosts block (hosts_file.rs). An existing ca.crt is never renamed: it is used as it is.
fn ca_cn() -> &'static str {
    if std::env::var_os("ENVKIT_DATA_DIR").is_some_and(|v| !v.is_empty()) {
        crate::base::identity::DEV_IDENTITY.ca_name
    } else {
        crate::base::identity::IDENTITY.ca_name
    }
}
/// EnvKit Dev (identity.rs), Linux: one of `dirs`, the system store's folders, has a `name` that EnvKit
/// Dev did not put there. The root helper writes that one file name only, so installing or removing
/// ours would take the installed EnvKit's out. The name in the certificate decides; a file that can't
/// be read is not known to be ours.
pub fn another_envkits(official: bool, dirs: &[&Path], name: &str) -> bool {
    !official
        && dirs.iter().any(|d| match std::fs::read_to_string(d.join(name)) {
            Ok(text) => crate::os::mac_admin::common_name(&text).as_deref() != Some(crate::base::identity::DEV_IDENTITY.ca_name),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        })
}
/// Browsers cap leaf validity at 398 days.
const LEAF_DAYS: i64 = 397;
const RENEW_BEFORE_DAYS: i64 = 30;

#[derive(Debug, thiserror::Error)]
pub enum CaError {
    #[error("{0} exists but {1} is missing; refusing to create a new CA over an existing key")]
    KeyWithoutCert(PathBuf, PathBuf),
    #[error("certificate error: {0}")]
    Rcgen(#[from] rcgen::Error),
    #[error("io {0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("bad CA metadata: {0}")]
    Meta(String),
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct LeafMeta {
    sans: Vec<String>,
    not_after: i64,
    ca_fingerprint: String,
    /// sha256 of the key and certificate as written. A pair that no longer matches (one file
    /// replaced, the other not: a refused rename on Windows) is issued again, never served.
    #[serde(default)]
    files: String,
    /// It names the CA's key (Authority Key Identifier), which Python 3.13 and later insist on.
    /// A certificate from before that is issued again once.
    #[serde(default)]
    names_ca_key: bool,
}

fn pair_hash(key: &Path, crt: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(std::fs::read(key).ok()?);
    h.update(std::fs::read(crt).ok()?);
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub struct LocalCa {
    params: CertificateParams,
    key: KeyPair,
    pem: String,
    /// ca.crt carries a Subject Key Identifier for a leaf to point at. The classic app's CA has
    /// none: strict verifiers refuse that CA itself, and a key name it doesn't have could only
    /// confuse the others, so its leaves stay without one.
    has_key_id: bool,
}

pub fn ca_paths(data: &DataDir) -> (PathBuf, PathBuf) {
    (data.certs().join("ca.crt"), data.certs().join("ca.key"))
}

pub fn site_cert_paths(data: &DataDir, site: &str) -> (PathBuf, PathBuf) {
    let dir = data.certs().join("sites");
    (dir.join(format!("{site}.crt")), dir.join(format!("{site}.key")))
}

/// A domain's Let's Encrypt fullchain + key (Electron's getLeDomainCertPath/KeyPath).
pub fn le_cert_paths(data: &DataDir, domain: &str) -> (PathBuf, PathBuf) {
    let dir = data.certs().join("letsencrypt").join(domain);
    (dir.join("fullchain.pem"), dir.join("privkey.pem"))
}

/// The pair a site's vhost serves (Electron's siteCertPaths): its Let's Encrypt certificate when
/// `ssl.mode` is letsencrypt and both files are on disk, the local one otherwise.
pub fn serve_cert_paths(data: &DataDir, site: &crate::settings::config::Site, hostname: &str) -> (PathBuf, PathBuf) {
    if site.ssl.as_ref().and_then(|s| s.get("mode")).and_then(|m| m.as_str()) == Some("letsencrypt") {
        let (crt, key) = le_cert_paths(data, hostname);
        if !hostname.is_empty() && crt.exists() && key.exists() {
            return (crt, key);
        }
    }
    site_cert_paths(data, &site.name)
}

/// A site whose primary domain is local (`shop.test`) but whose real-domain aliases have a Let's
/// Encrypt certificate: those names and that certificate. The renderers give them a block of their
/// own, so the local names keep EnvKit's chain (an LE certificate doesn't cover `shop.test`). None
/// when the primary is itself public (one block on the LE certificate, as before), outside
/// letsencrypt mode, or while the certificate isn't on disk yet.
pub struct LeSplit {
    pub names: Vec<String>,
    pub crt: PathBuf,
    pub key: PathBuf,
}

impl LeSplit {
    /// Whether `name` is one of the split-off names (case-insensitive).
    pub fn has(&self, name: &str) -> bool {
        self.names.iter().any(|n| n.eq_ignore_ascii_case(name.trim()))
    }
}

pub fn le_split(data: &DataDir, site: &crate::settings::config::Site, tld: &str) -> Option<LeSplit> {
    if site.ssl.as_ref().and_then(|s| s.get("mode")).and_then(|m| m.as_str()) != Some("letsencrypt") {
        return None;
    }
    let host = site.hostname(tld);
    let names = crate::sites::acme::le_names(site, tld);
    if names.first().is_none_or(|first| first.eq_ignore_ascii_case(&host)) {
        return None;
    }
    let (crt, key) = le_cert_paths(data, &names[0]);
    (crt.exists() && key.exists()).then_some(LeSplit { names, crt, key })
}

/// Suffixes a CA made by this build may always sign for: the reserved and private-use names local
/// sites live under, and `invalid` (the share fallback's `share-fallback.invalid`).
const LOCAL_SUFFIXES: &[&str] = &["test", "localhost", "local", "internal", "lan", "home.arpa", "invalid"];

/// What a constrained CA created here may sign for (X.509 name constraints,
/// see [`CONSTRAIN_NEW_CA`]): the machine
/// trusts this root, so a copy of `ca.key` could otherwise vouch for any site on the internet.
/// Permitted: [`LOCAL_SUFFIXES`], the TLD configured when the CA is made, EnvKit Share's domain
/// (a shared site's certificate also names its `<sub>.envkit.net` host) and the loopback
/// addresses (the `localhost` certificate names 127.0.0.1 and ::1). An existing CA is never
/// changed: it keeps signing whatever it could.
fn local_name_constraints(tld: Option<&str>) -> NameConstraints {
    let mut names: Vec<String> = LOCAL_SUFFIXES.iter().map(|s| s.to_string()).collect();
    let tld = tld.map(|t| t.trim().trim_matches('.').to_lowercase()).filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'));
    names.extend(tld);
    names.push(crate::sharing::share::SHARE_DOMAIN.to_string());
    let mut permitted: Vec<GeneralSubtree> = vec![];
    for n in names {
        if !permitted.contains(&GeneralSubtree::DnsName(n.clone())) {
            permitted.push(GeneralSubtree::DnsName(n));
        }
    }
    permitted.push(GeneralSubtree::IpAddress(CidrSubnet::V4([127, 0, 0, 0], [255, 0, 0, 0])));
    permitted.push(GeneralSubtree::IpAddress(CidrSubnet::V6(std::net::Ipv6Addr::LOCALHOST.octets(), [0xff; 16])));
    NameConstraints { permitted_subtrees: permitted, excluded_subtrees: vec![] }
}

/// Whether a CA created now gets [`local_name_constraints`] when config.toml does not say
/// (`[general] ca_name_constraints = true|false`).
///
/// Off for now, on purpose: a constrained CA can't sign for a site's custom public domain
/// (`sites.setDomain` with `shop.example.com`, an alias like `www.shop.example.com`), which
/// EnvKit serves with a local certificate today and its end-to-end tests check on every OS. Such
/// a name is then left out of the site's certificate (the local names keep working, the public
/// one shows a certificate warning until it has a Let's Encrypt certificate). Turning this on is
/// that product decision, not a code change; everything else is in place and tested.
const CONSTRAIN_NEW_CA: bool = false;

/// What config.toml says a new CA should be: (name constraints or not, `[general] tld`). Read
/// only when a CA is created.
fn new_ca_settings(data: &DataDir) -> (bool, Option<String>) {
    let doc: Option<toml::Value> = std::fs::read_to_string(data.config_file()).ok().and_then(|t| toml::from_str(&t).ok());
    let general = doc.as_ref().and_then(|d| d.get("general"));
    let constrain = general.and_then(|g| g.get("ca_name_constraints")).and_then(toml::Value::as_bool).unwrap_or(CONSTRAIN_NEW_CA);
    (constrain, general.and_then(|g| g.get("tld")).and_then(|t| t.as_str()).map(str::to_string))
}

/// Whether a CA with these constraints may sign for `name` (a DNS name, a `*.` wildcard or an
/// address), by the rules a browser checks: a name type the CA lists nothing for is free.
fn permits(nc: &NameConstraints, name: &str) -> bool {
    let in_subnet = |ip: &[u8], net: &[u8], mask: &[u8]| ip.len() == net.len() && ip.iter().zip(net).zip(mask).all(|((i, n), m)| i & m == n & m);
    if let Ok(ip) = name.parse::<std::net::IpAddr>() {
        let nets: Vec<&CidrSubnet> = nc.permitted_subtrees.iter().filter_map(|s| if let GeneralSubtree::IpAddress(c) = s { Some(c) } else { None }).collect();
        return nets.is_empty()
            || nets.iter().any(|c| match (c, ip) {
                (CidrSubnet::V4(n, m), std::net::IpAddr::V4(a)) => in_subnet(&a.octets(), n, m),
                (CidrSubnet::V6(n, m), std::net::IpAddr::V6(a)) => in_subnet(&a.octets(), n, m),
                _ => false,
            });
    }
    let host = name.trim_start_matches("*.").trim_end_matches('.').to_lowercase();
    let zones: Vec<String> = nc.permitted_subtrees.iter().filter_map(|s| if let GeneralSubtree::DnsName(d) = s { Some(d.trim_start_matches('.').to_lowercase()) } else { None }).collect();
    zones.is_empty() || zones.iter().any(|z| host == *z || host.ends_with(&format!(".{z}")))
}

fn ca_params(not_before: OffsetDateTime, not_after: OffsetDateTime) -> CertificateParams {
    let mut p = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, ca_cn());
    dn.push(DnType::OrganizationName, "EnvKit (development build)");
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    p.not_before = not_before;
    p.not_after = not_after;
    p
}

/// DER TLV with a definite length.
fn der(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    let n = body.len();
    if n < 0x80 {
        v.push(n as u8);
    } else {
        let len: Vec<u8> = n.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        v.push(0x80 | len.len() as u8);
        v.extend(len);
    }
    v.extend_from_slice(body);
    v
}

/// The CA key. PKCS#8 (`PRIVATE KEY`, what this build writes) loads directly; a PKCS#1
/// RSA key (`RSA PRIVATE KEY`, what the Electron app writes) is wrapped into PKCS#8 first.
fn load_key(text: &str) -> Result<KeyPair, CaError> {
    let parsed = pem::parse(text).map_err(|e| CaError::Meta(format!("ca.key: {e}")))?;
    if parsed.tag() != "RSA PRIVATE KEY" {
        return Ok(KeyPair::from_pem(text)?);
    }
    const RSA_ENCRYPTION: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
    let alg = der(0x30, &[der(0x06, RSA_ENCRYPTION), vec![0x05, 0x00]].concat());
    let info = der(0x30, &[der(0x02, &[0]), alg, der(0x04, parsed.contents())].concat());
    Ok(KeyPair::from_pem(&pem::encode(&pem::Pem::new("PRIVATE KEY", info)))?)
}

fn read(p: &Path) -> Result<String, CaError> {
    std::fs::read_to_string(p).map_err(|e| CaError::Io(p.to_path_buf(), e))
}

fn fingerprint(pem: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    pem.hash(&mut h);
    format!("{:016x}", h.finish())
}

impl LocalCa {
    /// Loads the CA, creating it only when neither file exists.
    pub fn load_or_create(data: &DataDir) -> Result<Self, CaError> {
        let (crt, key) = ca_paths(data);
        match (crt.exists(), key.exists()) {
            (true, true) => {
                let pem = read(&crt)?;
                let key_pair = load_key(&read(&key)?)?;
                // The issuer as it is in ca.crt (name, dates), not rebuilt from constants:
                // a leaf's issuer must match the CA's subject byte for byte.
                let params = CertificateParams::from_ca_cert_pem(&pem)?;
                // rcgen takes the identifier over from the file, or falls back to a hash of its own.
                let has_key_id = matches!(params.key_identifier_method, KeyIdMethod::PreSpecified(_));
                Ok(Self { params, key: key_pair, pem, has_key_id })
            }
            (false, true) => Err(CaError::KeyWithoutCert(key, crt)),
            (true, false) => Err(CaError::KeyWithoutCert(crt, key)),
            (false, false) => {
                let now = OffsetDateTime::now_utc();
    let now = now.replace_nanosecond(0).unwrap_or(now);
                let mut params = ca_params(now - Duration::days(1), now + Duration::days(3650));
                let (constrain, tld) = new_ca_settings(data);
                if constrain {
                    params.name_constraints = Some(local_name_constraints(tld.as_deref()));
                }
                let key_pair = KeyPair::generate()?;
                let cert = params.clone().self_signed(&key_pair)?;
                let pem = cert.pem();
                write_atomic_mode(&key, key_pair.serialize_pem().as_bytes(), Some(0o600)).map_err(|e| CaError::Io(key.clone(), e))?;
                write_atomic(&crt, pem.as_bytes()).map_err(|e| CaError::Io(crt.clone(), e))?;
                Ok(Self { params, key: key_pair, pem, has_key_id: true })
            }
        }
    }

    pub fn pem(&self) -> &str {
        &self.pem
    }

    /// The names of `names` this CA may not sign for (its own name constraints; none for a CA
    /// without them: every CA made before this rule, and the classic app's).
    pub fn refused_names(&self, names: &[String]) -> Vec<String> {
        match &self.params.name_constraints {
            Some(nc) => names.iter().filter(|n| !permits(nc, n)).cloned().collect(),
            None => vec![],
        }
    }

    /// Issues (or keeps) the leaf for `site`. Re-issued when missing, close to
    /// expiry, for other names, or signed by a different CA. Returns true when written.
    pub fn ensure_site_cert(&self, data: &DataDir, site: &str, hostname: &str, aliases: &[String]) -> Result<bool, CaError> {
        let (crt, key) = site_cert_paths(data, site);
        let meta_path = crt.with_extension("json");
        let mut sans = vec![hostname.to_string(), format!("*.{hostname}")];
        for a in aliases {
            if !sans.contains(a) {
                sans.push(a.clone());
            }
        }
        // A name outside what this CA may sign for (a custom domain on a CA made with name
        // constraints) is left out: with it in, a browser rejects the whole certificate, the
        // site's local name included.
        let refused = self.refused_names(&sans);
        sans.retain(|n| !refused.contains(n));
        // Under name constraints every name in the certificate is checked, and the strict
        // verifiers (Firefox's mozilla::pkix, rustls' webpki) call a wildcard right under a
        // single label (`*.localhost`) malformed and reject the whole certificate. No browser
        // honours such a wildcard anyway. A CA without constraints keeps its names as they were.
        if self.params.name_constraints.is_some() {
            sans.retain(|n| n.strip_prefix("*.").is_none_or(|base| base.contains('.')));
        }
        let fp = fingerprint(&self.pem);
        let now = OffsetDateTime::now_utc();
        if crt.exists() && key.exists() {
            if let Ok(text) = std::fs::read_to_string(&meta_path) {
                if let Ok(m) = serde_json::from_str::<LeafMeta>(&text) {
                    let fresh = m.not_after - now.unix_timestamp() > RENEW_BEFORE_DAYS * 86_400;
                    if fresh && m.sans == sans && m.ca_fingerprint == fp && m.names_ca_key == self.has_key_id && pair_hash(&key, &crt).as_deref() == Some(m.files.as_str()) {
                        return Ok(false);
                    }
                }
            }
        }
        if !refused.is_empty() {
            tracing::warn!(site, names = %refused.join(", "), "not in the site's certificate: EnvKit's local CA only signs for local names (.test, .localhost, the local TLD, ...), so HTTPS on these names shows a certificate warning");
        }
        let issuer = self.params.clone().self_signed(&self.key)?;
        let mut p = CertificateParams::new(sans.clone())?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, hostname);
        p.distinguished_name = dn;
        p.not_before = now - Duration::days(1);
        p.not_after = now + Duration::days(LEAF_DAYS);
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        p.use_authority_key_identifier_extension = self.has_key_id;
        let leaf_key = KeyPair::generate()?;
        let leaf = p.signed_by(&leaf_key, &issuer, &self.key)?;
        let before = [mtime_secs(&key), mtime_secs(&crt)];
        write_atomic_mode(&key, leaf_key.serialize_pem().as_bytes(), Some(0o600)).map_err(|e| CaError::Io(key.clone(), e))?;
        write_atomic(&crt, leaf.pem().as_bytes()).map_err(|e| CaError::Io(crt.clone(), e))?;
        for (path, old) in [(&key, before[0]), (&crt, before[1])] {
            newer_second_than(path, old).map_err(|e| CaError::Io(path.clone(), e))?;
        }
        let files = pair_hash(&key, &crt).unwrap_or_default();
        let meta = LeafMeta { sans, not_after: (now + Duration::days(LEAF_DAYS)).unix_timestamp(), ca_fingerprint: fp, files, names_ca_key: self.has_key_id };
        write_atomic(&meta_path, &serde_json::to_vec(&meta).map_err(|e| CaError::Meta(e.to_string()))?).map_err(|e| CaError::Io(meta_path, e))?;
        Ok(true)
    }
}

fn mtime_secs(path: &Path) -> Option<u64> {
    let t = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

/// nginx (1.27.4+) keeps certificates and keys in a cache across reloads and treats a file as
/// unchanged while its mtime (whole seconds) and size are the same; on Windows it has no file
/// id to tell a replaced file apart. A leaf key is always the same size, so a key rewritten in
/// the same second as the one the master loaded stayed cached next to the new certificate:
/// "key values mismatch" on every reload until the next rewrite. A rewritten file therefore
/// gets a whole second newer than the file it replaced.
fn newer_second_than(path: &Path, old: Option<u64>) -> std::io::Result<()> {
    let (Some(old), Some(now)) = (old, mtime_secs(path)) else { return Ok(()) };
    if now > old {
        return Ok(());
    }
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(old + 1);
    std::fs::OpenOptions::new().write(true).open(path)?.set_modified(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> (tempfile::TempDir, DataDir) {
        let t = tempfile::tempdir().unwrap();
        let d = DataDir::new(t.path());
        d.ensure().unwrap();
        (t, d)
    }

    fn cert_named(cn: &str) -> String {
        let mut p = CertificateParams::default();
        p.distinguished_name = DistinguishedName::new();
        p.distinguished_name.push(DnType::CommonName, cn);
        p.self_signed(&KeyPair::generate().unwrap()).unwrap().pem()
    }

    /// Linux has one file for EnvKit's CA in the system store. EnvKit Dev (a debug run too) may
    /// replace or remove its own there, never the installed EnvKit's.
    #[test]
    fn a_development_build_leaves_the_installed_envkits_certificate_alone() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (dirs, missing) = ([a.path(), b.path()], a.path().join("not-there"));
        let put = |text: &str| std::fs::write(b.path().join("ca.crt"), text).unwrap();
        let foreign = |official: bool| another_envkits(official, &dirs, "ca.crt");
        assert!(!foreign(false) && !another_envkits(false, &[&missing], "ca.crt"), "nothing there yet");
        put(&cert_named(crate::base::identity::OFFICIAL_IDENTITY.ca_name));
        assert!(foreign(false), "the installed EnvKit's stays");
        put(&cert_named(crate::base::identity::DEV_IDENTITY.ca_name));
        assert!(!foreign(false), "EnvKit Dev's own, also from an earlier data folder, is replaced");
        put("not a certificate");
        assert!(foreign(false), "unreadable: not known to be ours");
        assert!(!foreign(true), "the official build writes its file as before");
    }

    #[test]
    fn creates_once_then_reloads_same_ca() {
        let (_t, d) = data();
        let a = LocalCa::load_or_create(&d).unwrap();
        let b = LocalCa::load_or_create(&d).unwrap();
        assert_eq!(a.pem(), b.pem());
        assert!(a.pem().starts_with("-----BEGIN CERTIFICATE-----"));
    }

    #[cfg(unix)]
    #[test]
    fn keys_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_t, d) = data();
        let ca = LocalCa::load_or_create(&d).unwrap();
        ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap();
        for p in [ca_paths(&d).1, site_cert_paths(&d, "hello").1] {
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600, "{p:?}");
        }
    }

    #[test]
    fn key_without_cert_is_refused_and_key_kept() {
        let (_t, d) = data();
        LocalCa::load_or_create(&d).unwrap();
        let (crt, key) = ca_paths(&d);
        let key_before = std::fs::read(&key).unwrap();
        std::fs::remove_file(&crt).unwrap();
        assert!(matches!(LocalCa::load_or_create(&d), Err(CaError::KeyWithoutCert(..))));
        assert_eq!(std::fs::read(&key).unwrap(), key_before);
        assert!(!crt.exists());
    }

    /// Python 3.13 and later (OpenSSL's strict mode) refuse a certificate that doesn't name its
    /// CA's key. One from before is issued again once; the trusted CA stays as it is.
    #[test]
    fn leaves_name_the_ca_key_and_older_ones_are_reissued_once() {
        use x509_parser::extensions::ParsedExtension;
        use x509_parser::pem::parse_x509_pem;
        let (_t, d) = data();
        LocalCa::load_or_create(&d).unwrap();
        let (ca_crt, ca_key) = ca_paths(&d);
        let ca_before = (std::fs::read(&ca_crt).unwrap(), std::fs::read(&ca_key).unwrap());
        let ids = |file: &Path| {
            let pem = std::fs::read(file).unwrap();
            let (_, p) = parse_x509_pem(&pem).unwrap();
            let x = p.parse_x509().unwrap();
            let (mut own, mut issuer) = (None, None);
            for e in x.extensions() {
                match e.parsed_extension() {
                    ParsedExtension::SubjectKeyIdentifier(k) => own = Some(k.0.to_vec()),
                    ParsedExtension::AuthorityKeyIdentifier(k) => issuer = k.key_identifier.as_ref().map(|k| k.0.to_vec()),
                    _ => {}
                }
            }
            (own, issuer)
        };
        // A site and the FTP server.
        for name in ["hello", crate::services::ftp::CERT_NAME] {
            let ca = LocalCa::load_or_create(&d).unwrap();
            let crt = site_cert_paths(&d, name).0;
            assert!(ca.ensure_site_cert(&d, name, "hello.test", &[]).unwrap());
            let ca_id = ids(&ca_crt).0;
            assert!(ca_id.is_some());
            assert_eq!(ids(&crt).1, ca_id, "{name}");
            // As an older EnvKit left it: its note says nothing about the key's name.
            let meta = crt.with_extension("json");
            let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
            old.as_object_mut().unwrap().remove("names_ca_key");
            std::fs::write(&meta, old.to_string()).unwrap();
            assert!(ca.ensure_site_cert(&d, name, "hello.test", &[]).unwrap(), "{name}: issued again");
            assert!(!ca.ensure_site_cert(&d, name, "hello.test", &[]).unwrap(), "{name}: once");
        }
        assert_eq!((std::fs::read(&ca_crt).unwrap(), std::fs::read(&ca_key).unwrap()), ca_before);
    }

    #[test]
    fn leaf_is_kept_when_fresh_and_reissued_on_change() {
        let (_t, d) = data();
        let ca = LocalCa::load_or_create(&d).unwrap();
        assert!(ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap());
        assert!(!ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap());
        // other name → reissued
        assert!(ca.ensure_site_cert(&d, "hello", "hello.local", &[]).unwrap());
        // missing leaf (but CA present) → reissued, CA untouched
        let ca_pem = ca.pem().to_string();
        std::fs::remove_file(site_cert_paths(&d, "hello").0).unwrap();
        assert!(ca.ensure_site_cert(&d, "hello", "hello.local", &[]).unwrap());
        assert_eq!(LocalCa::load_or_create(&d).unwrap().pem(), ca_pem);
    }

    /// A key replaced without its certificate (a refused rename on Windows, P29: nginx then
    /// refused every reload with "key values mismatch") is issued again as a pair.
    #[test]
    fn a_half_replaced_pair_is_reissued() {
        let (_t, d) = data();
        let ca = LocalCa::load_or_create(&d).unwrap();
        let (crt, key) = site_cert_paths(&d, "hello");
        assert!(ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap());
        let other = KeyPair::generate().unwrap().serialize_pem();
        std::fs::write(&key, &other).unwrap();
        assert!(ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap(), "mismatched pair reissued");
        assert_ne!(std::fs::read_to_string(&key).unwrap(), other);
        assert!(!ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap());
        let _ = crt;
    }

    /// Two issues in quick succession never leave a file with the same whole-second mtime as
    /// the one it replaced (nginx's certificate cache would keep the old key).
    #[test]
    fn a_reissued_pair_is_a_second_newer() {
        let (_t, d) = data();
        let ca = LocalCa::load_or_create(&d).unwrap();
        let (crt, key) = site_cert_paths(&d, "hello");
        let mut last = [0, 0];
        for i in 0..3 {
            assert!(ca.ensure_site_cert(&d, "hello", "hello.test", &[format!("a{i}.test")]).unwrap());
            let now = [mtime_secs(&key).unwrap(), mtime_secs(&crt).unwrap()];
            assert!(now[0] > last[0] && now[1] > last[1], "{last:?} -> {now:?}");
            last = now;
        }
    }

    fn verifier(ca_pem: &str) -> std::sync::Arc<rustls::client::WebPkiServerVerifier> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(rustls::pki_types::CertificateDer::from(pem::parse(ca_pem).unwrap().contents().to_vec())).unwrap();
        rustls::client::WebPkiServerVerifier::builder_with_provider(std::sync::Arc::new(roots), crate::base::http_client::tls_provider()).build().unwrap()
    }

    fn verify(v: &rustls::client::WebPkiServerVerifier, leaf_pem: &str, name: &str) -> Result<(), rustls::Error> {
        use rustls::client::danger::ServerCertVerifier;
        let leaf = rustls::pki_types::CertificateDer::from(pem::parse(leaf_pem).unwrap().contents().to_vec());
        let name = rustls::pki_types::ServerName::try_from(name.to_string()).unwrap();
        v.verify_server_cert(&leaf, &[], &name, &[], rustls::pki_types::UnixTime::now()).map(|_| ())
    }

    /// Without the setting a new CA is as before (CONSTRAIN_NEW_CA is off until the custom-domain
    /// question is decided): no constraints, a custom public domain stays in the certificate.
    #[test]
    fn a_new_ca_is_unconstrained_until_the_setting_says_so() {
        let (_t, d) = data();
        let ca = LocalCa::load_or_create(&d).unwrap();
        assert!(ca.params.name_constraints.is_none());
        assert!(ca.refused_names(&["shop.example.com".to_string()]).is_empty());
        let (_t2, d2) = data();
        std::fs::write(d2.config_file(), "[general]\nca_name_constraints = false\n").unwrap();
        assert!(LocalCa::load_or_create(&d2).unwrap().params.name_constraints.is_none());
    }

    /// A CA made with `ca_name_constraints` carries them (critical), every name EnvKit
    /// itself puts in a certificate still validates against it, and a certificate for a public
    /// name signed with its key does not.
    #[test]
    fn a_new_ca_is_limited_to_local_names_and_its_own_leaves_validate() {
        use x509_parser::pem::parse_x509_pem;
        let (_t, d) = data();
        std::fs::write(d.config_file(), "[general]\ntld = \"Dev.Box\"\nca_name_constraints = true\n").unwrap();
        let ca = LocalCa::load_or_create(&d).unwrap();
        let (_, p) = parse_x509_pem(ca.pem().as_bytes()).unwrap();
        let x = p.parse_x509().unwrap();
        let ext = x.extensions().iter().find(|e| e.oid == x509_parser::oid_registry::OID_X509_EXT_NAME_CONSTRAINTS).expect("name constraints");
        assert!(ext.critical);
        let nc = ca.params.name_constraints.clone().unwrap();
        for zone in ["test", "localhost", "dev.box", "invalid", "envkit.net"] {
            assert!(nc.permitted_subtrees.contains(&GeneralSubtree::DnsName(zone.into())), "{zone}");
        }
        assert!(nc.excluded_subtrees.is_empty());

        // Reloaded from ca.crt, the same constraints apply (and nothing is rewritten).
        let pem_before = std::fs::read(ca_paths(&d).0).unwrap();
        let ca = LocalCa::load_or_create(&d).unwrap();
        assert_eq!(std::fs::read(ca_paths(&d).0).unwrap(), pem_before);
        let all = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            ca.refused_names(&all(&["hello.test", "*.hello.test", "app.dev.box", "localhost", "127.0.0.1", "::1", "share-fallback.invalid", "demo.envkit.net", "shop.example.com", "*.example.com", "10.0.0.5", "attest", "envkit.net.evil.com"])),
            all(&["shop.example.com", "*.example.com", "10.0.0.5", "attest", "envkit.net.evil.com"])
        );

        // What render_files issues: a site (with its share host), the share fallback, localhost.
        let v = verifier(ca.pem());
        let leaf = |site: &str| std::fs::read_to_string(site_cert_paths(&d, site).0).unwrap();
        ca.ensure_site_cert(&d, "hello", "hello.test", &all(&["*.shop.test", "demo.envkit.net"])).unwrap();
        ca.ensure_site_cert(&d, "box", "app.dev.box", &[]).unwrap();
        ca.ensure_site_cert(&d, "_fallback", "share-fallback.invalid", &[]).unwrap();
        ca.ensure_site_cert(&d, "_default", "localhost", &all(&["127.0.0.1", "::1"])).unwrap();
        for (site, name) in [("hello", "hello.test"), ("hello", "api.hello.test"), ("hello", "x.shop.test"), ("hello", "demo.envkit.net"), ("box", "app.dev.box"), ("_fallback", "share-fallback.invalid"), ("_default", "localhost"), ("_default", "127.0.0.1"), ("_default", "::1")] {
            verify(&v, &leaf(site), name).unwrap_or_else(|e| panic!("{site} for {name}: {e}"));
        }

        // A custom public domain: left out, so the local name keeps validating.
        assert!(ca.ensure_site_cert(&d, "shop", "shop.test", &all(&["shop.example.com"])).unwrap());
        assert!(!ca.ensure_site_cert(&d, "shop", "shop.test", &all(&["shop.example.com"])).unwrap(), "kept, not reissued every time");
        verify(&v, &leaf("shop"), "shop.test").unwrap();
        assert!(verify(&v, &leaf("shop"), "shop.example.com").is_err());

        // The point of it: this CA's key can't vouch for a public name.
        let issuer = ca.params.clone().self_signed(&ca.key).unwrap();
        let mut p = CertificateParams::new(all(&["bank.example.com"])).unwrap();
        p.not_before = OffsetDateTime::now_utc() - Duration::days(1);
        p.not_after = OffsetDateTime::now_utc() + Duration::days(30);
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let forged = p.signed_by(&KeyPair::generate().unwrap(), &issuer, &ca.key).unwrap();
        let e = verify(&v, &forged.pem(), "bank.example.com").unwrap_err();
        assert!(format!("{e:?}").contains("NameConstraint"), "{e:?}");
    }

    /// An Electron install's CA (forge RSA 2048, PKCS#1 key, no ca.json) is used as it is:
    /// the files stay byte for byte, and leaves chain to it (issuer = its subject, signed by its key).
    #[test]
    fn electron_ca_is_reused_and_signs_leaves() {
        use x509_parser::pem::parse_x509_pem;
        let (t, d) = data();
        let fx = std::env::var_os("ENVKIT_CORE_FIXTURES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
            .join("electron-ca");
        let (crt, key) = ca_paths(&d);
        std::fs::copy(fx.join("ca.crt"), &crt).unwrap();
        std::fs::copy(fx.join("ca.key"), &key).unwrap();
        let ca = LocalCa::load_or_create(&d).unwrap();
        assert!(ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap());
        assert_eq!(std::fs::read(&crt).unwrap(), std::fs::read(fx.join("ca.crt")).unwrap());
        assert_eq!(std::fs::read(&key).unwrap(), std::fs::read(fx.join("ca.key")).unwrap());
        assert!(!d.certs().join("ca.json").exists());

        let ca_pem = std::fs::read(&crt).unwrap();
        let (_, ca_p) = parse_x509_pem(&ca_pem).unwrap();
        let ca_x = ca_p.parse_x509().unwrap();
        let leaf_pem = std::fs::read(site_cert_paths(&d, "hello").0).unwrap();
        let (_, leaf_p) = parse_x509_pem(&leaf_pem).unwrap();
        let leaf = leaf_p.parse_x509().unwrap();
        assert_eq!(leaf.issuer().as_raw(), ca_x.subject().as_raw());
        assert_eq!(ca_x.subject().to_string(), "CN=EnvKit Local CA");
        leaf.verify_signature(Some(ca_x.public_key())).unwrap();
        // It has no Subject Key Identifier, so there is none to name; and the leaf is kept.
        assert!(!leaf.extensions().iter().any(|e| e.oid == x509_parser::oid_registry::OID_X509_EXT_AUTHORITY_KEY_IDENTIFIER));
        assert!(!ca.ensure_site_cert(&d, "hello", "hello.test", &[]).unwrap());
        // It has no name constraints and gets none: a custom domain stays in its certificates.
        assert!(ca.refused_names(&["shop.example.com".to_string(), "8.8.8.8".to_string()]).is_empty());
        assert!(ca.ensure_site_cert(&d, "shop", "shop.test", &["shop.example.com".to_string()]).unwrap());
        let shop_pem = std::fs::read(site_cert_paths(&d, "shop").0).unwrap();
        let (_, shop_p) = parse_x509_pem(&shop_pem).unwrap();
        let sans = format!("{:?}", shop_p.parse_x509().unwrap().subject_alternative_name().unwrap().unwrap().value.general_names);
        assert!(sans.contains("shop.example.com"), "{sans}");
        drop(t);
    }
}
