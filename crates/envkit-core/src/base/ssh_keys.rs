//! SSH keys: EnvKit's own one (ed25519, made here, OpenSSH format), the one a Git profile gets,
//! and what a `known_hosts` file says about a server's key. No secret leaves this file but in the
//! key file itself, written owner-only (0600; on Windows its own protected access list, which
//! Windows OpenSSH accepts).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::KeyPair;

use crate::base::sync::Lock;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
const KEY_COMMENT: &str = "envkit-deploy";
const KEY_FILE: &str = "id_ed25519";

// ── the key ──────────────────────────────────────────────────────────────────

fn put_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// The public key's wire blob: string "ssh-ed25519", string pub.
fn public_blob(public: &[u8]) -> Vec<u8> {
    let mut b = vec![];
    put_string(&mut b, b"ssh-ed25519");
    put_string(&mut b, public);
    b
}

/// `ssh-ed25519 AAAA… envkit-deploy`.
pub fn public_line(public: &[u8]) -> String {
    public_line_with(public, KEY_COMMENT)
}

/// `ssh-ed25519 AAAA… <comment>` (no comment when it is blank).
pub fn public_line_with(public: &[u8], comment: &str) -> String {
    let key = format!("ssh-ed25519 {}", B64.encode(public_blob(public)));
    if comment.trim().is_empty() { key } else { format!("{key} {}", comment.trim()) }
}

/// An unencrypted `openssh-key-v1` private key (PROTOCOL.key) for an ed25519 seed.
pub fn private_pem(seed: &[u8; 32], public: &[u8], check: u32) -> String {
    private_pem_with(seed, public, check, KEY_COMMENT)
}

/// [`private_pem`] with its own comment.
pub fn private_pem_with(seed: &[u8; 32], public: &[u8], check: u32, comment: &str) -> String {
    let mut private = vec![];
    private.extend_from_slice(&check.to_be_bytes());
    private.extend_from_slice(&check.to_be_bytes());
    put_string(&mut private, b"ssh-ed25519");
    put_string(&mut private, public);
    let mut both = seed.to_vec();
    both.extend_from_slice(public);
    put_string(&mut private, &both);
    put_string(&mut private, comment.trim().as_bytes());
    let mut pad = 1u8;
    while private.len() % 8 != 0 {
        private.push(pad);
        pad += 1;
    }
    let mut body = b"openssh-key-v1\0".to_vec();
    put_string(&mut body, b"none");
    put_string(&mut body, b"none");
    put_string(&mut body, b"");
    body.extend_from_slice(&1u32.to_be_bytes());
    put_string(&mut body, &public_blob(public));
    put_string(&mut body, &private);
    let b64 = B64.encode(body);
    let mut pem = String::from("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(70) {
        pem.push_str(&String::from_utf8_lossy(chunk));
        pem.push('\n');
    }
    pem.push_str("-----END OPENSSH PRIVATE KEY-----\n");
    pem
}

/// A new key pair: (private key file text, public key line), commented `envkit-deploy`.
pub fn generate_key() -> Result<(String, String), String> {
    generate_key_with(KEY_COMMENT)
}

/// [`generate_key`] with its own comment (a Git profile's key: its email).
pub fn generate_key_with(comment: &str) -> Result<(String, String), String> {
    let rng = SystemRandom::new();
    let mut seed = [0u8; 32];
    rng.fill(&mut seed).map_err(|_| "no random source to make an SSH key".to_string())?;
    let mut check = [0u8; 4];
    rng.fill(&mut check).map_err(|_| "no random source to make an SSH key".to_string())?;
    let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).map_err(|_| "could not make an SSH key".to_string())?;
    let public = pair.public_key().as_ref().to_vec();
    Ok((private_pem_with(&seed, &public, u32::from_be_bytes(check), comment), public_line_with(&public, comment)))
}

/// EnvKit's own key: the one that exists, in this build's folder or in the one of another build
/// that used the same data folder (`<data>/<folder>/id_ed25519`). None yet: where this build makes
/// it, `<data>/ssh`, or the folder of the extension that puts it on servers.
pub fn key_path(data_root: &Path) -> PathBuf {
    let own = data_root.join(crate::extensions::active().map_or("ssh", |x| x.data_folder)).join(KEY_FILE);
    if std::fs::symlink_metadata(&own).is_ok() {
        return own;
    }
    let mut others: Vec<PathBuf> = std::fs::read_dir(data_root).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| holds_own_key(d)).collect();
    others.sort();
    others.into_iter().next().map_or(own, |d| d.join(KEY_FILE))
}

/// `dir` holds a key EnvKit made for itself (not one of the user's: its comment says so).
pub fn holds_own_key(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(KEY_FILE)).is_ok_and(|pem| public_of(&pem).is_some_and(|line| line.ends_with(&format!(" {KEY_COMMENT}"))))
}

/// The public half in `dir` is the one of EnvKit's own key, also when the key next to it is damaged.
pub fn holds_own_public_key(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(KEY_FILE).with_extension("pub")).is_ok_and(|line| line.starts_with("ssh-ed25519 ") && line.trim_end().ends_with(&format!(" {KEY_COMMENT}")))
}

/// `dir`, a folder at the top of the data folder, is where a build of EnvKit keeps its key and its servers,
/// whatever its name: the key says so, or (it is gone, or can't be read) both of the lists do.
pub fn keeps_servers(dir: &Path) -> bool {
    holds_own_key(dir) || SERVER_LISTS.iter().all(|f| dir.join(f).is_file())
}

/// What a build of EnvKit writes next to its key.
const SERVER_LISTS: [&str; 2] = ["deployments.json", "known_hosts"];

/// A key in a folder at the top of the data folder that is there and can't be read, and why: it
/// could be the one another build of EnvKit put on the user's servers. A damaged one counts where
/// only EnvKit puts a key; a readable one that isn't EnvKit's is the user's.
fn unreadable_key(data_root: &Path) -> Option<(PathBuf, String)> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(data_root).ok()?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    dirs.into_iter().find_map(|dir| {
        let key = dir.join(KEY_FILE);
        std::fs::symlink_metadata(&key).ok()?;
        match std::fs::read(&key) {
            Err(e) => Some((key, e.to_string())),
            Ok(raw) => {
                let envkits = dir.file_name().is_some_and(|n| n == "ssh") || dir.join(SERVER_LISTS[0]).is_file();
                (envkits && !is_a_key(&String::from_utf8_lossy(&raw))).then(|| (key, DAMAGED.to_string()))
            }
        }
    })
}

/// Any whole private key: also of another kind, or with a passphrase.
fn is_a_key(pem: &str) -> bool {
    let pem = pem.trim();
    let Some(text) = pem.strip_prefix("-----BEGIN OPENSSH PRIVATE KEY-----") else { return pem.starts_with("-----BEGIN ") && pem.ends_with(" PRIVATE KEY-----") };
    // After the magic word comes the cipher's name, with its length in front.
    let cipher = |raw: Vec<u8>| raw.strip_prefix(b"openssh-key-v1\0").and_then(|b| b.get(4..8)).is_some_and(|c| c != b"none");
    public_of(pem).is_some() || text.strip_suffix("-----END OPENSSH PRIVATE KEY-----").is_some_and(|t| B64.decode(t.split_whitespace().collect::<String>()).is_ok_and(cipher))
}

const DAMAGED: &str = "it is damaged, or not a key EnvKit made";

fn cant_read(key: &Path, why: &str) -> String {
    format!("EnvKit's SSH key {} can't be read ({why}). It was left as it is. Bring it back from a backup, or move it away and EnvKit makes a new one.", key.display())
}

/// The public line inside a private key file as [`private_pem_with`] writes it, its comment
/// included. None for anything else: damaged, encrypted, of another kind.
fn public_of(pem: &str) -> Option<String> {
    fn string<'a>(b: &mut &'a [u8]) -> Option<&'a [u8]> {
        let (len, rest) = b.split_at_checked(4)?;
        let (s, rest) = rest.split_at_checked(u32::from_be_bytes(len.try_into().ok()?) as usize)?;
        *b = rest;
        Some(s)
    }
    let text = pem.trim().strip_prefix("-----BEGIN OPENSSH PRIVATE KEY-----")?.strip_suffix("-----END OPENSSH PRIVATE KEY-----")?;
    let raw = B64.decode(text.split_whitespace().collect::<String>()).ok()?;
    let mut b = raw.strip_prefix(b"openssh-key-v1\0")?;
    if (string(&mut b)?, string(&mut b)?, string(&mut b)?) != (&b"none"[..], &b"none"[..], &b""[..]) {
        return None;
    }
    b = b.strip_prefix(&1u32.to_be_bytes())?;
    string(&mut b)?;
    let mut private = string(&mut b)?.get(8..)?;
    let (kind, public, both, comment) = (string(&mut private)?, string(&mut private)?, string(&mut private)?, string(&mut private)?);
    if kind != b"ssh-ed25519" {
        return None;
    }
    // The seed really belongs to that public key.
    ring::signature::Ed25519KeyPair::from_seed_and_public_key(both.get(..32)?, public).ok()?;
    Some(public_line_with(public, std::str::from_utf8(comment).ok()?))
}

/// EnvKit's public line, made (and written owner-only) the first time. The private key is never
/// replaced, and no second one is made next to one that can't be read: the servers it was put on
/// keep accepting it. A public file that is gone or can't be
/// read is written again from it.
pub fn ensure_key(data_root: &Path) -> Result<String, String> {
    // Two calls at once must not each make a key.
    static MAKING: Mutex<()> = Mutex::new(());
    let _one = MAKING.guard();
    let key = key_path(data_root);
    let public = key.with_extension("pub");
    let save = |file: &Path, text: &str| crate::base::atomic::write_atomic_mode(file, text.as_bytes(), Some(0o600)).map_err(|e| format!("Could not save the SSH key: {e}"));
    let line = match std::fs::symlink_metadata(&key) {
        Ok(_) => {
            if let Some(line) = std::fs::read_to_string(&public).ok().map(|s| s.trim().to_string()).filter(|s| s.starts_with("ssh-ed25519 ")) {
                return Ok(line);
            }
            let pem = std::fs::read_to_string(&key).map_err(|e| cant_read(&key, &e.to_string()))?;
            public_of(&pem).ok_or_else(|| cant_read(&key, DAMAGED))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some((other, why)) = unreadable_key(data_root) {
                return Err(cant_read(&other, &why));
            }
            let (private, line) = generate_key()?;
            save(&key, &private)?;
            line
        }
        Err(e) => return Err(format!("Could not read EnvKit's SSH key {}: {e}", key.display())),
    };
    save(&public, &format!("{line}\n"))?;
    Ok(line)
}

/// The `ssh-ed25519 <base64>` part of a key line (no comment), for comparing keys.
pub fn key_id(line: &str) -> String {
    line.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

// ── servers ──────────────────────────────────────────────────────────────────

/// A host name or IP address that can only be read as one (no spaces, no leading `-` that ssh
/// would take for an option, no `@`).
pub fn valid_host(h: &str) -> bool {
    let h = h.trim();
    !h.is_empty() && h.len() <= 253 && !h.starts_with('-') && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostKey {
    /// `ssh-ed25519`, `ecdsa-sha2-nistp256`, `ssh-rsa`.
    pub kind: String,
    pub blob: String,
    /// `SHA256:…` as `ssh-keygen -lf` prints it.
    pub fingerprint: String,
}

/// OpenSSH's fingerprint of a key blob (base64): `SHA256:` + unpadded base64 of its sha256.
pub fn fingerprint(blob_b64: &str) -> Option<String> {
    use sha2::Digest;
    let raw = B64.decode(blob_b64.trim()).ok()?;
    Some(format!("SHA256:{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(sha2::Sha256::digest(&raw))))
}

/// The name known_hosts files the host under: `host`, or `[host]:port` off port 22.
pub fn host_pattern(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// The keys in a known_hosts text (or ssh-keyscan's output) for `pattern`; comments and
/// hashed entries are skipped.
pub fn keys_for(text: &str, pattern: &str) -> Vec<HostKey> {
    text.lines()
        .filter_map(|l| {
            let mut p = l.split_whitespace();
            let (hosts, kind, blob) = (p.next()?, p.next()?, p.next()?);
            if hosts.starts_with('#') || hosts.starts_with('@') || !hosts.split(',').any(|h| h == pattern) {
                return None;
            }
            Some(HostKey { kind: kind.to_string(), blob: blob.to_string(), fingerprint: fingerprint(blob)? })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn public_line_shape() {
        let (pem, line) = generate_key().unwrap();
        assert!(pem.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----\n") && pem.ends_with("-----END OPENSSH PRIVATE KEY-----\n"));
        let parts: Vec<&str> = line.split(' ').collect();
        assert_eq!(parts[0], "ssh-ed25519");
        assert_eq!(parts[2], "envkit-deploy");
        let blob = B64.decode(parts[1]).unwrap();
        assert_eq!(&blob[..4], &11u32.to_be_bytes());
        assert_eq!(&blob[4..15], b"ssh-ed25519");
        assert_eq!(blob.len(), 4 + 11 + 4 + 32);
        assert_eq!(key_id(&line), format!("ssh-ed25519 {}", parts[1]));
        assert_eq!(key_id("ssh-ed25519 AAAA"), "ssh-ed25519 AAAA");
    }

    #[test]
    fn private_key_layout_is_openssh_v1() {
        let seed = [7u8; 32];
        let public = [9u8; 32];
        let pem = private_pem(&seed, &public, 0x0102_0304);
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        assert!(pem.lines().filter(|l| !l.starts_with("-----")).all(|l| l.len() <= 70));
        let raw = B64.decode(body).unwrap();
        assert!(raw.starts_with(b"openssh-key-v1\0"));
        // cipher "none", kdf "none", empty kdf options, one key.
        let mut i = 15;
        let mut take = || {
            let n = u32::from_be_bytes(raw[i..i + 4].try_into().unwrap()) as usize;
            let s = raw[i + 4..i + 4 + n].to_vec();
            i += 4 + n;
            s
        };
        assert_eq!(take(), b"none");
        assert_eq!(take(), b"none");
        assert_eq!(take(), b"");
        // The key count is a bare u32: read it as a 0-length string's header would be wrong, so
        // check the 4 bytes after the kdf options directly.
        let count_at = 15 + (4 + 4) + (4 + 4) + 4;
        assert_eq!(&raw[count_at..count_at + 4], &1u32.to_be_bytes());
        let mut j = count_at + 4;
        let mut take = || {
            let n = u32::from_be_bytes(raw[j..j + 4].try_into().unwrap()) as usize;
            let s = raw[j + 4..j + 4 + n].to_vec();
            j += 4 + n;
            s
        };
        assert_eq!(take(), public_blob(&public));
        let private = take();
        assert_eq!(private.len() % 8, 0);
        assert_eq!(&private[..8], &[1, 2, 3, 4, 1, 2, 3, 4]);
        assert!(private.windows(64).any(|w| w[..32] == seed && w[32..] == public), "seed || public is inside");
    }

    /// The real ssh-keygen reads our private key and derives the same public key from it.
    #[test]
    fn ssh_keygen_accepts_the_key_when_present() {
        // Windows' own one: Git for Windows' reads paths differently.
        let system = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join(r"System32\OpenSSH\ssh-keygen.exe")).filter(|p| p.is_file());
        let Some(keygen) = system.or_else(|| crate::base::user_path::which("ssh-keygen")) else {
            crate::test_tools::skip("no ssh-keygen");
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let line = ensure_key(tmp.path()).unwrap();
        assert_eq!(ensure_key(tmp.path()).unwrap(), line, "made once, then reused");
        let out = std::process::Command::new(keygen).args(["-y", "-f"]).arg(key_path(tmp.path())).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(key_id(&String::from_utf8_lossy(&out.stdout)), key_id(&line));
    }
    /// A build with an extension and one without use the same key on one data folder.
    #[test]
    fn a_key_made_by_another_build_is_used() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let own = key_path(root);
        // A folder of the user's with a key of theirs is not EnvKit's.
        let theirs = root.join("a-project");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("id_ed25519"), generate_key_with("me@example.com").unwrap().0).unwrap();
        assert_eq!(key_path(root), own);
        assert!(!holds_own_key(&theirs));

        let other = root.join("other-build");
        std::fs::create_dir_all(&other).unwrap();
        let (private, line) = generate_key().unwrap();
        std::fs::write(other.join("id_ed25519"), &private).unwrap();
        assert!(holds_own_key(&other));
        assert_eq!(key_path(root), other.join("id_ed25519"));
        assert_eq!(ensure_key(root).unwrap(), line);
        assert!(!own.exists(), "no second key");

        // This build's own key comes first, also a damaged one.
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "damaged").unwrap();
        assert_eq!(key_path(root), own);
    }

    #[test]
    fn no_second_key_next_to_another_builds_that_cant_be_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let own = key_path(root);
        let other = root.join("other-build");
        // There, but no read gives anything (a folder stands in for a file that is locked away).
        std::fs::create_dir_all(other.join(KEY_FILE)).unwrap();
        let e = ensure_key(root).unwrap_err();
        assert!(e.contains("can't be read") && e.contains("other-build"), "{e}");
        assert!(!own.exists());
        std::fs::remove_dir(other.join(KEY_FILE)).unwrap();

        // Damaged, next to the list only EnvKit writes.
        let (good, line) = generate_key().unwrap();
        std::fs::write(other.join(KEY_FILE), &good[..good.len() / 2]).unwrap();
        std::fs::write(other.join("deployments.json"), "{}").unwrap();
        assert!(ensure_key(root).unwrap_err().contains("can't be read"));
        assert!(!own.exists());
        std::fs::write(other.join(KEY_FILE), &good).unwrap();
        assert_eq!(ensure_key(root).unwrap(), line);

        // Keys of the user's: another comment, a passphrase, another kind; and damaged in a project.
        let mut locked = b"openssh-key-v1\0".to_vec();
        put_string(&mut locked, b"aes256-ctr");
        let locked = format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----\n", B64.encode(locked));
        for theirs in [generate_key_with("me@example.com").unwrap().0, locked, "-----BEGIN EC PRIVATE KEY-----\nabcd\n-----END EC PRIVATE KEY-----\n".into()] {
            std::fs::write(other.join(KEY_FILE), &theirs).unwrap();
            assert_ne!(ensure_key(root).unwrap(), line);
            assert_eq!(std::fs::read_to_string(other.join(KEY_FILE)).unwrap(), theirs);
            std::fs::remove_dir_all(own.parent().unwrap()).unwrap();
        }
        std::fs::remove_file(other.join("deployments.json")).unwrap();
        std::fs::write(other.join(KEY_FILE), "half").unwrap();
        ensure_key(root).unwrap();
    }

    #[test]
    fn a_lost_public_half_is_read_from_the_private_key() {
        let tmp = tempfile::tempdir().unwrap();
        let line = ensure_key(tmp.path()).unwrap();
        let key = key_path(tmp.path());
        let public = key.with_extension("pub");
        let private = std::fs::read(&key).unwrap();
        std::fs::remove_file(&public).unwrap();
        assert_eq!(ensure_key(tmp.path()).unwrap(), line);
        assert_eq!(std::fs::read_to_string(&public).unwrap(), format!("{line}\n"));
        for broken in [&b""[..], b"\xff\xfe", b"not a key"] {
            std::fs::write(&public, broken).unwrap();
            assert_eq!(ensure_key(tmp.path()).unwrap(), line);
        }
        assert_eq!(std::fs::read(&key).unwrap(), private);
    }

    #[test]
    fn an_existing_private_key_is_never_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let (good, _) = generate_key().unwrap();
        let key = key_path(tmp.path());
        std::fs::create_dir_all(key.parent().unwrap()).unwrap();
        let lines: Vec<&str> = good.lines().collect();
        let cut = format!("{}\n{}\n{}\n", lines[0], lines[1], lines[lines.len() - 1]);
        let wrong_pair = private_pem(&[7; 32], &[9; 32], 1);
        for text in ["", "-----BEGIN RSA PRIVATE KEY-----\nabcd\n-----END RSA PRIVATE KEY-----\n", cut.as_str(), wrong_pair.as_str()] {
            std::fs::write(&key, text).unwrap();
            let e = ensure_key(tmp.path()).unwrap_err();
            assert!(e.contains("can't be read") && e.contains("id_ed25519"), "{e}");
            assert_eq!(std::fs::read_to_string(&key).unwrap(), text);
            assert!(!key.with_extension("pub").exists());
        }
        // Something that is not even a file.
        std::fs::remove_file(&key).unwrap();
        std::fs::create_dir(&key).unwrap();
        assert!(ensure_key(tmp.path()).is_err() && key.is_dir());
    }
}
