//! Secrets (the secrets manager, asked for by a user): API keys, tokens, database passwords and
//! notes, kept per project (a site's name or any text) and environment (local, staging,
//! production or a name of the user's).
//!
//! Storage: `<data>/secrets/vault.json` holds the items' metadata in plain text and each value
//! sealed with XChaCha20-Poly1305 under one random 32-byte vault key (the item's id is the
//! associated data, so a sealed value moved to another item doesn't open). The vault key lives
//! only in the OS credential store (secret_store, scope Vault, account `vault-key`). A `check`
//! value sealed under the key tells a replaced key from the right one.
//!
//! Never plain text: when no credential store answers, every op that needs the key fails with
//! `VAULT_UNAVAILABLE` and nothing is written. A vault whose key is gone (`VAULT_KEY_MISSING`)
//! is never given a new key over its items: only a restore from a backup brings them back.
//!
//! Window-only: every `secrets.*` op is refused on an envkitd connection without the window's
//! token (ssh::window_only covers them), none is published to MCP, and they are private ops
//! (ssh::private_op): kept out of the daemon's log, telemetry and error reports. Errors are built
//! from names and counts, never from a value. MCP/CLI read access is a later step.
//!
//! `.env` files: [`parse_env`] reads the dotenv dialect Laravel, Node and Vite use (comments,
//! `export` prefix, single/double/backtick quotes, multi-line quoted values); [`merge_env`]
//! writes the vault's values into an existing file in place, keeping its comments and other
//! lines. Backups are the `.ekx` envelope (ekx.rs) of kind `vault`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};
use crate::base::secret_store::{self, Backend, Scope};
use crate::base::sync::Lock;

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub const OPS: &[OpDef] = &[
    op("secrets.status", "Secrets: whether the vault can be used here ({backend: os | memory | none, store, count, keyMissing})", false, &[]),
    op("secrets.list", "Secrets: the saved secrets' names, projects, environments and types (never a value); one project's with project", false, &["project?"]),
    op("secrets.get", "Secrets: one secret's value (window only)", false, &["id"]),
    op("secrets.set", "Secrets: add or edit a secret (item {id?, name, project, environment, type kv|token|db|note}); value is required for a new one, left out it keeps the saved value", true, &["item:json", "value:string?"]),
    op("secrets.delete", "Secrets: forget a secret", true, &["id"]),
    op("secrets.importEnv", "Secrets: read a .env file (path, or its text) into a project + environment; without apply only the preview ({entries: [{name, status new|changed|same|skipped}], skippedLines}); onlySecrets leaves out names that don't look like secrets", true, &["project", "environment", "path?", "text?", "apply:boolean?", "overwrite:boolean?", "onlySecrets:boolean?"]),
    op("secrets.exportEnv", "Secrets: write a project + environment's key/value secrets into a .env file (merge keeps the file's other lines, replace writes only the vault's); without apply only the preview of what changes (names only)", true, &["project", "environment", "path", "mode?", "apply:boolean?"]),
    op("secrets.backup", "Secrets: write every secret to an encrypted backup (.ekx, passphrase of 10+ characters) at the path from the window's Save dialog", true, &["path", "passphrase"]),
    op("secrets.restore", "Secrets: bring back the secrets of a backup (.ekx); onConflict skip (default) or replace: {added, replaced, skipped}", true, &["path", "passphrase", "onConflict?"]),
];

pub fn is_op(name: &str) -> bool {
    name.starts_with("secrets.")
}

pub fn handles(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

/// The credential store account that holds the vault key.
const KEY_ACCOUNT: &str = "vault-key";
/// What the check value seals.
const CHECK_PLAIN: &[u8] = b"envkit-vault-check";
const CHECK_ID: &str = "check";
const NONCE_LEN: usize = 24;
/// The longest value kept (64 KiB).
const MAX_VALUE: usize = 64 * 1024;
const MAX_NAME: usize = 200;
const MAX_ENV: usize = 40;
pub const BACKUP_KIND: &str = "vault";

pub const TYPES: &[&str] = &["kv", "token", "db", "note"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub name: String,
    pub project: String,
    pub environment: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// base64(nonce ‖ ciphertext) of the value.
    pub sealed: String,
    pub created_at: u64,
    pub updated_at: u64,
}

impl Item {
    /// What the list shows: everything but the sealed value.
    fn meta(&self) -> Value {
        json!({ "id": self.id, "name": self.name, "project": self.project, "environment": self.environment, "type": self.kind, "createdAt": self.created_at, "updatedAt": self.updated_at })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultFile {
    #[serde(default = "one")]
    pub version: u32,
    /// The check value sealed under the vault key (empty before the first secret).
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub items: Vec<Item>,
}

fn one() -> u32 {
    1
}

/// `<data>/secrets/vault.json`.
pub fn file(root: &Path) -> PathBuf {
    root.join("secrets").join("vault.json")
}

/// One writer at a time per process (the window's ops can overlap).
fn lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(Mutex::default)
}

/// An error for the window; `code` lets it pick the right prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultError {
    pub code: &'static str,
    pub message: String,
}

impl VaultError {
    fn new(code: &'static str, m: impl Into<String>) -> Self {
        Self { code, message: m.into() }
    }
}

impl From<VaultError> for OpError {
    fn from(e: VaultError) -> Self {
        OpError::new(e.code, e.message)
    }
}

type R<T> = Result<T, VaultError>;

fn failed(m: impl Into<String>) -> VaultError {
    VaultError::new("FAILED", m)
}

fn bad(m: impl Into<String>) -> VaultError {
    VaultError::new("BAD_PARAMS", m)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

pub fn load(root: &Path) -> R<VaultFile> {
    match std::fs::read_to_string(file(root)) {
        Ok(t) => serde_json::from_str(&t).map_err(|_| failed("The secrets file (secrets/vault.json) is damaged; EnvKit left it as it is.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(VaultFile { version: 1, ..Default::default() }),
        Err(e) => Err(failed(format!("Could not read the secrets file ({e})."))),
    }
}

fn save(root: &Path, f: &VaultFile) -> R<()> {
    let text = serde_json::to_string_pretty(f).map_err(|e| failed(e.to_string()))?;
    crate::base::atomic::write_atomic_mode(&file(root), text.as_bytes(), Some(0o600)).map_err(|e| failed(format!("Could not write the secrets file ({e}).")))
}

// ---- the vault key -------------------------------------------------------------------------

type Key = Zeroizing<[u8; 32]>;

fn unavailable(detail: Option<&str>) -> VaultError {
    let base = "EnvKit keeps secrets encrypted under a key in the system's credential store, and none answers here. Nothing was saved in plain text.";
    VaultError::new("VAULT_UNAVAILABLE", match detail {
        Some(d) => format!("{base} ({d})"),
        None => base.to_string(),
    })
}

fn key_missing() -> VaultError {
    VaultError::new("VAULT_KEY_MISSING", "The key that opens your saved secrets is gone from the system's credential store, so they can't be read. Restore a backup, or delete them to start over.")
}

/// The vault key. `create`: a vault without secrets gets one (kept in the credential store and
/// read back before use). A vault with secrets and no key is an error, never a new key.
fn vault_key(root: &Path, f: &mut VaultFile, create: bool) -> R<Key> {
    if secret_store::available(Scope::Vault) == Backend::None {
        return Err(unavailable(None));
    }
    let stored = secret_store::get(root, Scope::Vault, KEY_ACCOUNT).map_err(|e| unavailable(Some(&e)))?;
    if let Some(s) = stored {
        let bytes = Zeroizing::new(b64().decode(s.trim()).map_err(|_| key_missing())?);
        let key: Key = Zeroizing::new(bytes.as_slice().try_into().map_err(|_| key_missing())?);
        if f.check.is_empty() || (f.items.is_empty() && open_with(&key, CHECK_ID, &f.check).is_err()) {
            // A new vault, or an empty one whose old key is gone: nothing to lose.
            f.check = seal_with(&key, CHECK_ID, CHECK_PLAIN)?;
        } else if open_with(&key, CHECK_ID, &f.check).is_err() {
            return Err(key_missing());
        }
        return Ok(key);
    }
    if !f.items.is_empty() {
        return Err(key_missing());
    }
    if !create {
        return Err(VaultError::new("NOT_FOUND", "There are no saved secrets yet."));
    }
    let mut key: Key = Zeroizing::new([0u8; 32]);
    SystemRandom::new().fill(&mut key[..]).map_err(|_| failed("This system gave EnvKit no random numbers to make the vault key with."))?;
    let encoded = Zeroizing::new(b64().encode(&key[..]));
    secret_store::set(root, Scope::Vault, KEY_ACCOUNT, &encoded).map_err(|e| unavailable(Some(&e)))?;
    // Read it back: a store that accepts a write and loses it would strand every secret.
    match secret_store::get(root, Scope::Vault, KEY_ACCOUNT) {
        Ok(Some(back)) if back == *encoded => {}
        _ => {
            let _ = secret_store::delete(root, Scope::Vault, KEY_ACCOUNT);
            return Err(unavailable(Some("the key could not be read back")));
        }
    }
    f.check = seal_with(&key, CHECK_ID, CHECK_PLAIN)?;
    Ok(key)
}

fn aad(id: &str) -> Vec<u8> {
    format!("envkit-vault:1:{id}").into_bytes()
}

fn seal_with(key: &Key, id: &str, plain: &[u8]) -> R<String> {
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).map_err(|_| failed("This system gave EnvKit no random numbers to encrypt with."))?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| failed("Could not encrypt the secret."))?;
    let ct = cipher.encrypt(&XNonce::from(nonce), Payload { msg: plain, aad: &aad(id) }).map_err(|_| failed("Could not encrypt the secret."))?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&ct);
    Ok(b64().encode(out))
}

fn open_with(key: &Key, id: &str, sealed: &str) -> R<Zeroizing<String>> {
    let damaged = || failed("This secret's saved value is damaged and can't be read.");
    let raw = b64().decode(sealed).map_err(|_| damaged())?;
    if raw.len() < NONCE_LEN + 16 {
        return Err(damaged());
    }
    let (nonce, ct) = raw.split_at(NONCE_LEN);
    let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| damaged())?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| damaged())?;
    let plain = Zeroizing::new(cipher.decrypt(&XNonce::from(nonce), Payload { msg: ct, aad: &aad(id) }).map_err(|_| damaged())?);
    Ok(Zeroizing::new(String::from_utf8(plain.to_vec()).map_err(|_| damaged())?))
}

// ---- items ---------------------------------------------------------------------------------

/// What the window sends to add or edit a secret (the value comes separately).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default, rename = "type")]
    pub kind: String,
}

fn clean(s: &str, what: &str, max: usize) -> R<String> {
    let t = s.trim();
    if t.is_empty() {
        return Err(bad(format!("Give the secret a {what}.")));
    }
    if t.chars().count() > max {
        return Err(bad(format!("The {what} is longer than {max} characters.")));
    }
    if t.chars().any(char::is_control) {
        return Err(bad(format!("The {what} has a control character.")));
    }
    Ok(t.to_string())
}

/// A project: a site's name or any text; empty = Shared (a secret that belongs to no project).
fn clean_project(s: &str) -> R<String> {
    if s.trim().is_empty() {
        return Ok(String::new());
    }
    clean(s, "project", MAX_NAME)
}

/// A .env name that looks like a secret (KEY, SECRET, TOKEN, PASSWORD …): what an import keeps
/// with `onlySecrets`. The window's preview uses the same rule (lib/secrets.ts looksLikeSecret).
pub fn looks_like_secret(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["KEY", "SECRET", "TOKEN", "PASS", "PWD", "CREDENTIAL", "PRIVATE"].iter().any(|w| n.contains(w))
}

fn check_input(i: &ItemInput) -> R<ItemInput> {
    let kind = if i.kind.is_empty() { "kv".to_string() } else { i.kind.clone() };
    if !TYPES.contains(&kind.as_str()) {
        return Err(bad("The type is kv, token, db or note."));
    }
    Ok(ItemInput { id: i.id.clone().filter(|x| !x.is_empty()), name: clean(&i.name, "name", MAX_NAME)?, project: clean_project(&i.project)?, environment: clean(&i.environment, "environment", MAX_ENV)?, kind })
}

fn check_value(v: &str) -> R<()> {
    if v.len() > MAX_VALUE {
        return Err(bad("The value is longer than 64 KB."));
    }
    Ok(())
}

/// The secrets' metadata (never a value), sorted by project, environment, name.
pub fn list(root: &Path, project: Option<&str>) -> R<Value> {
    let f = load(root)?;
    let mut items: Vec<&Item> = f.items.iter().filter(|i| project.is_none_or(|p| i.project == p)).collect();
    items.sort_by(|a, b| (a.project.to_lowercase(), &a.environment, a.name.to_lowercase()).cmp(&(b.project.to_lowercase(), &b.environment, b.name.to_lowercase())));
    Ok(json!({ "items": items.into_iter().map(Item::meta).collect::<Vec<_>>() }))
}

pub fn status(root: &Path) -> Value {
    let f = load(root).unwrap_or_default();
    let backend = match secret_store::available(Scope::Vault) {
        Backend::Os => "os",
        Backend::Memory => "memory",
        Backend::None => "none",
    };
    let key_missing = backend != "none" && !f.items.is_empty() && matches!(secret_store::get(root, Scope::Vault, KEY_ACCOUNT), Ok(None));
    json!({ "backend": backend, "count": f.items.len(), "keyMissing": key_missing })
}

pub fn get(root: &Path, id: &str) -> R<Zeroizing<String>> {
    let _g = lock().guard();
    let mut f = load(root)?;
    let item = f.items.iter().find(|i| i.id == id).cloned().ok_or_else(|| VaultError::new("NOT_FOUND", "That secret is no longer saved."))?;
    let key = vault_key(root, &mut f, false)?;
    open_with(&key, &item.id, &item.sealed)
}

fn same_slot(i: &Item, project: &str, env: &str, name: &str) -> bool {
    i.project == project && i.environment == env && i.name == name
}

/// Add or edit a secret: its metadata (never a value).
pub fn set(root: &Path, input: &ItemInput, value: Option<&str>) -> R<Value> {
    let input = check_input(input)?;
    if let Some(v) = value {
        check_value(v)?;
    }
    let _g = lock().guard();
    let mut f = load(root)?;
    if f.items.iter().any(|i| same_slot(i, &input.project, &input.environment, &input.name) && Some(&i.id) != input.id.as_ref()) {
        return Err(VaultError::new("CONFLICT", format!("{} already has a secret named {} in {}.", input.project, input.name, input.environment)));
    }
    let key = vault_key(root, &mut f, true)?;
    let now = now_ms();
    let item = match input.id.as_deref() {
        Some(id) => {
            let i = f.items.iter_mut().find(|i| i.id == id).ok_or_else(|| VaultError::new("NOT_FOUND", "That secret is no longer saved."))?;
            i.name = input.name;
            i.project = input.project;
            i.environment = input.environment;
            i.kind = input.kind;
            if let Some(v) = value {
                i.sealed = seal_with(&key, id, v.as_bytes())?;
            }
            i.updated_at = now;
            i.clone()
        }
        None => {
            let v = value.ok_or_else(|| bad("A new secret needs a value."))?;
            let id = crate::base::broker_protocol::random_hex(12);
            let i = Item { sealed: seal_with(&key, &id, v.as_bytes())?, id, name: input.name, project: input.project, environment: input.environment, kind: input.kind, created_at: now, updated_at: now };
            f.items.push(i.clone());
            i
        }
    };
    save(root, &f)?;
    Ok(item.meta())
}

pub fn delete(root: &Path, id: &str) -> R<bool> {
    let _g = lock().guard();
    let mut f = load(root)?;
    let before = f.items.len();
    f.items.retain(|i| i.id != id);
    let removed = f.items.len() != before;
    if removed {
        save(root, &f)?;
    }
    Ok(removed)
}

// ---- .env ----------------------------------------------------------------------------------

/// One assignment in a .env file: its key, value, and the lines it spans (0-based, inclusive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvEntry {
    pub key: String,
    pub value: String,
    pub first: usize,
    pub last: usize,
    pub export: bool,
}

/// A parsed .env file: the assignments in order (a key set twice keeps the last value) and the
/// lines that weren't comments, blanks or assignments (1-based).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvFile {
    pub entries: Vec<EnvEntry>,
    pub skipped: Vec<usize>,
}

impl EnvFile {
    /// Key → value, the last assignment of a key winning, in first-seen order.
    pub fn values(&self) -> Vec<(String, String)> {
        let mut order: Vec<String> = Vec::new();
        let mut map: HashMap<&str, &str> = HashMap::new();
        for e in &self.entries {
            if map.insert(&e.key, &e.value).is_none() {
                order.push(e.key.clone());
            }
        }
        order.into_iter().map(|k| (k.clone(), map[k.as_str()].to_string())).collect()
    }
}

pub fn valid_key(k: &str) -> bool {
    let mut c = k.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_') && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
}

/// Reads a .env file's text.
pub fn parse_env(text: &str) -> EnvFile {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let mut out = EnvFile::default();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start();
        let first = i;
        i += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (export, rest) = match line.strip_prefix("export") {
            Some(r) if r.starts_with([' ', '\t']) => (true, r.trim_start()),
            _ => (false, line),
        };
        let Some(eq) = rest.find('=') else {
            out.skipped.push(first + 1);
            continue;
        };
        let key = rest[..eq].trim();
        if !valid_key(key) {
            out.skipped.push(first + 1);
            continue;
        }
        let raw = rest[eq + 1..].trim_start_matches([' ', '\t']);
        let quote = raw.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'));
        let value = match quote {
            Some(q) => {
                // The value runs to the closing quote, across lines if it must.
                let mut body = raw[1..].to_string();
                let mut last = first;
                let close = loop {
                    if let Some(at) = closing_quote(&body, q) {
                        break Some(at);
                    }
                    if i >= lines.len() {
                        break None;
                    }
                    body.push('\n');
                    body.push_str(lines[i]);
                    last = i;
                    i += 1;
                };
                let Some(at) = close else {
                    out.skipped.push(first + 1);
                    // An unclosed quote: the lines after it are read again as their own.
                    i = first + 1;
                    continue;
                };
                let inner = &body[..at];
                let v = if q == '"' { unescape(inner) } else { inner.to_string() };
                out.entries.push(EnvEntry { key: key.to_string(), value: v, first, last, export });
                continue;
            }
            None => strip_comment(raw).trim_end().to_string(),
        };
        out.entries.push(EnvEntry { key: key.to_string(), value, first, last: first, export });
    }
    out
}

/// Where the closing quote is (a `\"` inside double quotes doesn't close).
fn closing_quote(s: &str, q: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in s.char_indices() {
        if q == '"' && escaped {
            escaped = false;
            continue;
        }
        if q == '"' && c == '\\' {
            escaped = true;
            continue;
        }
        if c == q {
            return Some(at);
        }
    }
    None
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(c @ ('"' | '\\' | '$')) => out.push(c),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// An unquoted value ends at a `#` that follows whitespace (`KEY=a#b` keeps its `#`).
fn strip_comment(raw: &str) -> &str {
    let b = raw.as_bytes();
    for (at, &c) in b.iter().enumerate() {
        if c == b'#' && at > 0 && (b[at - 1] == b' ' || b[at - 1] == b'\t') {
            return &raw[..at];
        }
    }
    raw
}

/// A value as a .env file writes it: bare when it is plain, single-quoted when it can be,
/// double-quoted with escapes otherwise.
pub fn format_value(v: &str) -> String {
    if v.chars().all(|c| c.is_ascii_alphanumeric() || "_-./:@+,=%~^".contains(c)) {
        return v.to_string();
    }
    if !v.contains(['\'', '\n', '\r']) {
        return format!("'{v}'");
    }
    let mut out = String::from("\"");
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '$' => out.push_str("\\$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What an export does to a key (names only, never values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    /// Not in the file: added at the end.
    Add,
    /// In the file with another value: changed in place.
    Change,
    /// Already the same.
    Same,
    /// Only in the file: kept (merge).
    Keep,
    /// Only in the file: left out (replace).
    Remove,
}

/// The file's new text and what happens per key. `merge`: the file's other lines stay and the
/// vault's keys are written in place (new ones at the end). Otherwise only the vault's keys.
pub fn merge_env(existing: &str, vault: &[(String, String)], merge: bool) -> (String, Vec<(String, Change)>) {
    let nl = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    let parsed = parse_env(existing);
    let in_file: BTreeMap<String, String> = parsed.values().into_iter().collect();
    let wanted: HashMap<&str, &str> = vault.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut changes: Vec<(String, Change)> = vault
        .iter()
        .map(|(k, v)| {
            let c = match in_file.get(k) {
                None => Change::Add,
                Some(old) if old == v => Change::Same,
                Some(_) => Change::Change,
            };
            (k.clone(), c)
        })
        .collect();
    for k in in_file.keys().filter(|k| !wanted.contains_key(k.as_str())) {
        changes.push((k.clone(), if merge { Change::Keep } else { Change::Remove }));
    }
    let line = |k: &str, v: &str, export: bool| format!("{}{k}={}", if export { "export " } else { "" }, format_value(v));
    let text = if merge {
        let src: Vec<&str> = existing.strip_prefix('\u{feff}').unwrap_or(existing).split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
        let mut by_first: HashMap<usize, &EnvEntry> = HashMap::new();
        for e in &parsed.entries {
            by_first.insert(e.first, e);
        }
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < src.len() {
            match by_first.get(&i) {
                // A key whose value differs is rewritten; the same value keeps its line as written.
                Some(e) if wanted.get(e.key.as_str()).is_some_and(|w| *w != e.value) => {
                    out.push(line(&e.key, wanted[e.key.as_str()], e.export));
                    i = e.last + 1;
                }
                _ => {
                    out.push(src[i].to_string());
                    i += 1;
                }
            }
        }
        // The file's final newline is an empty last element: new keys go before it.
        let trailing = out.last().is_some_and(String::is_empty);
        if trailing {
            out.pop();
        }
        for (k, v) in vault.iter().filter(|(k, _)| !in_file.contains_key(k)) {
            out.push(line(k, v, false));
        }
        let mut t = out.join(nl);
        if !t.is_empty() {
            t.push_str(nl);
        }
        t
    } else {
        let mut t: String = vault.iter().map(|(k, v)| line(k, v, false)).collect::<Vec<_>>().join(nl);
        if !t.is_empty() {
            t.push_str(nl);
        }
        t
    };
    (text, changes)
}

fn read_env_input(path: Option<&str>, text: Option<&str>) -> R<Zeroizing<String>> {
    if let Some(t) = text {
        return Ok(Zeroizing::new(t.to_string()));
    }
    let p = path.filter(|p| !p.is_empty()).ok_or_else(|| bad("Pick a .env file."))?;
    let meta = std::fs::metadata(p).map_err(|e| failed(format!("Could not read the file ({e}).")))?;
    if meta.len() > 2 * 1024 * 1024 {
        return Err(failed("That file is bigger than 2 MB; a .env file is much smaller."));
    }
    let bytes = std::fs::read(p).map_err(|e| failed(format!("Could not read the file ({e}).")))?;
    Ok(Zeroizing::new(String::from_utf8(bytes).map_err(|_| failed("That file isn't text (UTF-8)."))?))
}

/// Reads a .env file into a project + environment. Without `apply` nothing is written. With
/// `only_secrets` the names that don't look like secrets ([`looks_like_secret`]) come back as
/// `skipped` and are never saved.
#[allow(clippy::too_many_arguments)]
pub fn import_env(root: &Path, project: &str, environment: &str, path: Option<&str>, text: Option<&str>, apply: bool, overwrite: bool, only_secrets: bool) -> R<Value> {
    let project = clean_project(project)?;
    let environment = clean(environment, "environment", MAX_ENV)?;
    let text = read_env_input(path, text)?;
    let parsed = parse_env(&text);
    let all = parsed.values();
    let (values, not_secret): (Vec<_>, Vec<_>) = all.into_iter().partition(|(k, _)| !only_secrets || looks_like_secret(k));
    let _g = lock().guard();
    let mut f = load(root)?;
    let any_existing = values.iter().any(|(k, _)| f.items.iter().any(|i| same_slot(i, &project, &environment, k)));
    // The preview compares values only when it can open them (no key yet: everything is new).
    let key = if any_existing || apply { Some(vault_key(root, &mut f, apply)?) } else { None };
    let mut entries = Vec::new();
    let (mut added, mut updated, mut unchanged, mut kept) = (0, 0, 0, 0);
    let now = now_ms();
    for (k, v) in &values {
        check_value(v)?;
        let pos = f.items.iter().position(|i| same_slot(i, &project, &environment, k));
        let status = match (pos, &key) {
            (None, _) => "new",
            (Some(p), Some(key)) => {
                if open_with(key, &f.items[p].id, &f.items[p].sealed).is_ok_and(|old| *old == *v) {
                    "same"
                } else {
                    "changed"
                }
            }
            (Some(_), None) => "changed",
        };
        entries.push(json!({ "name": k, "status": status }));
        if !apply {
            continue;
        }
        let key = key.as_ref().ok_or_else(|| failed("The vault key isn't open."))?;
        match (status, pos) {
            ("new", _) => {
                let id = crate::base::broker_protocol::random_hex(12);
                f.items.push(Item { sealed: seal_with(key, &id, v.as_bytes())?, id, name: k.clone(), project: project.clone(), environment: environment.clone(), kind: "kv".into(), created_at: now, updated_at: now });
                added += 1;
            }
            ("changed", Some(p)) if overwrite => {
                let id = f.items[p].id.clone();
                f.items[p].sealed = seal_with(key, &id, v.as_bytes())?;
                f.items[p].updated_at = now;
                updated += 1;
            }
            ("changed", _) => kept += 1,
            _ => unchanged += 1,
        }
    }
    for (k, _) in &not_secret {
        entries.push(json!({ "name": k, "status": "skipped" }));
    }
    if apply {
        save(root, &f)?;
    }
    Ok(json!({ "entries": entries, "skippedLines": parsed.skipped, "added": added, "updated": updated, "unchanged": unchanged, "kept": kept, "notSecret": not_secret.len() }))
}

/// Writes a project + environment's secrets into a .env file. Only names that are valid .env
/// keys are written (the others come back as `invalidNames`); notes are never written.
pub fn export_env(root: &Path, project: &str, environment: &str, path: &str, merge: bool, apply: bool) -> R<Value> {
    if path.is_empty() {
        return Err(bad("Pick where to write the .env file."));
    }
    let _g = lock().guard();
    let mut f = load(root)?;
    let mine: Vec<Item> = f.items.iter().filter(|i| i.project == project && i.environment == environment && i.kind != "note").cloned().collect();
    let invalid: Vec<String> = mine.iter().filter(|i| !valid_key(&i.name)).map(|i| i.name.clone()).collect();
    let writable: Vec<&Item> = mine.iter().filter(|i| valid_key(&i.name)).collect();
    if writable.is_empty() {
        return Err(failed(format!("{project} has no secrets in {environment} that can go in a .env file.")));
    }
    let key = vault_key(root, &mut f, false)?;
    let mut vault: Vec<(String, String)> = Vec::new();
    for i in writable {
        vault.push((i.name.clone(), open_with(&key, &i.id, &i.sealed)?.to_string()));
    }
    vault.sort_by(|a, b| a.0.cmp(&b.0));
    let existing = match std::fs::read(path) {
        Ok(b) => Zeroizing::new(String::from_utf8(b).map_err(|_| failed("That file isn't text (UTF-8)."))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Zeroizing::new(String::new()),
        Err(e) => return Err(failed(format!("Could not read the file ({e})."))),
    };
    let (text, changes) = merge_env(&existing, &vault, merge);
    let text = Zeroizing::new(text);
    for (_, v) in vault.iter_mut() {
        zeroize::Zeroize::zeroize(v);
    }
    if apply {
        crate::base::atomic::write_atomic_mode(Path::new(path), text.as_bytes(), Some(0o600)).map_err(|e| failed(format!("Could not write the file ({e}).")))?;
    }
    let changes: Vec<Value> = changes.into_iter().map(|(name, c)| json!({ "name": name, "change": c })).collect();
    Ok(json!({ "changes": changes, "invalidNames": invalid, "fileExists": !existing.is_empty(), "written": apply, "path": path }))
}

// ---- backup / restore ----------------------------------------------------------------------

/// Every secret, opened, in an encrypted `.ekx` backup.
pub fn backup(root: &Path, path: &str, passphrase: &str, kdf: crate::base::ekx::Kdf) -> R<Value> {
    if path.is_empty() {
        return Err(bad("Pick where to write the backup."));
    }
    let _g = lock().guard();
    let mut f = load(root)?;
    if f.items.is_empty() {
        return Err(failed("There are no saved secrets to back up."));
    }
    let key = vault_key(root, &mut f, false)?;
    let mut items = Vec::new();
    for i in &f.items {
        let v = open_with(&key, &i.id, &i.sealed)?;
        items.push(json!({ "id": i.id, "name": i.name, "project": i.project, "environment": i.environment, "type": i.kind, "value": v.as_str(), "createdAt": i.created_at, "updatedAt": i.updated_at }));
    }
    let mut plain = json!({ "envkitVault": 1, "items": items });
    let bytes = Zeroizing::new(serde_json::to_vec(&plain).map_err(|e| failed(e.to_string()))?);
    crate::base::ekx::wipe(&mut plain);
    let text = crate::base::ekx::seal(BACKUP_KIND, &bytes, passphrase, kdf).map_err(bad)?;
    crate::base::atomic::write_atomic_mode(Path::new(path), text.as_bytes(), Some(0o600)).map_err(|e| failed(format!("Could not write the backup ({e}).")))?;
    Ok(json!({ "ok": true, "path": path, "count": f.items.len() }))
}

/// Brings back a backup's secrets. A secret already here (same id, or the same project,
/// environment and name) is skipped, or replaced with `replace`.
pub fn restore(root: &Path, path: &str, passphrase: &str, replace: bool) -> R<Value> {
    let meta = std::fs::metadata(path).map_err(|e| failed(format!("Could not read the backup ({e}).")))?;
    if meta.len() > crate::base::ekx::MAX_FILE {
        return Err(failed("That file is too big to be an EnvKit secrets backup."));
    }
    let text = std::fs::read_to_string(path).map_err(|e| failed(format!("Could not read the backup ({e}).")))?;
    match crate::base::ekx::kind_of(&text).as_deref() {
        Some(BACKUP_KIND) => {}
        Some(_) => return Err(failed("That file is another kind of EnvKit export, not a secrets backup.")),
        None if crate::base::ekx::looks_encrypted(&text) => return Err(failed(crate::base::ekx::DAMAGED)),
        None => return Err(failed("That file isn't an EnvKit secrets backup (.ekx).")),
    }
    let plain = crate::base::ekx::open(BACKUP_KIND, &text, passphrase).map_err(failed)?;
    let mut v: Value = serde_json::from_slice(&plain).map_err(|_| failed(crate::base::ekx::DAMAGED))?;
    let res = restore_items(root, &v, replace);
    crate::base::ekx::wipe(&mut v);
    res
}

fn restore_items(root: &Path, v: &Value, replace: bool) -> R<Value> {
    let list = v.get("items").and_then(Value::as_array).ok_or_else(|| failed(crate::base::ekx::DAMAGED))?;
    let _g = lock().guard();
    let mut f = load(root)?;
    let key = vault_key(root, &mut f, true)?;
    let (mut added, mut replaced, mut skipped) = (0u32, 0u32, 0u32);
    let now = now_ms();
    for x in list {
        let s = |k: &str| x.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let input = ItemInput { id: None, name: s("name"), project: s("project"), environment: s("environment"), kind: s("type") };
        let (Ok(input), Some(value)) = (check_input(&input), x.get("value").and_then(Value::as_str)) else {
            skipped += 1;
            continue;
        };
        if check_value(value).is_err() {
            skipped += 1;
            continue;
        }
        let id = Some(s("id")).filter(|i| !i.is_empty() && i.chars().all(|c| c.is_ascii_alphanumeric()));
        let t = |k: &str| x.get(k).and_then(Value::as_u64).unwrap_or(now);
        let pos = f.items.iter().position(|i| Some(&i.id) == id.as_ref() || same_slot(i, &input.project, &input.environment, &input.name));
        match pos {
            Some(_) if !replace => skipped += 1,
            Some(p) => {
                // The slot it lands in must not clash with a third secret.
                if f.items.iter().enumerate().any(|(n, i)| n != p && same_slot(i, &input.project, &input.environment, &input.name)) {
                    skipped += 1;
                    continue;
                }
                let it = &mut f.items[p];
                it.name = input.name;
                it.project = input.project;
                it.environment = input.environment;
                it.kind = input.kind;
                it.sealed = seal_with(&key, &it.id.clone(), value.as_bytes())?;
                it.updated_at = t("updatedAt");
                replaced += 1;
            }
            None => {
                let id = id.filter(|i| !f.items.iter().any(|x| &x.id == i)).unwrap_or_else(|| crate::base::broker_protocol::random_hex(12));
                f.items.push(Item { sealed: seal_with(&key, &id, value.as_bytes())?, id, name: input.name, project: input.project, environment: input.environment, kind: input.kind, created_at: t("createdAt"), updated_at: t("updatedAt") });
                added += 1;
            }
        }
    }
    save(root, &f)?;
    Ok(json!({ "added": added, "replaced": replaced, "skipped": skipped }))
}

// ---- ops -----------------------------------------------------------------------------------

fn s<'a>(p: &'a Value, k: &str) -> Result<&'a str, VaultError> {
    p.get(k).and_then(Value::as_str).ok_or_else(|| bad(format!("missing string parameter {k:?}")))
}

fn call_sync(root: &Path, name: &str, p: &Value) -> R<Value> {
    let flag = |k: &str, d: bool| p.get(k).and_then(Value::as_bool).unwrap_or(d);
    let opt = |k: &str| p.get(k).and_then(Value::as_str);
    match name {
        "secrets.status" => Ok(status(root)),
        "secrets.list" => list(root, opt("project").filter(|x| !x.is_empty())),
        "secrets.get" => {
            let v = get(root, s(p, "id")?)?;
            Ok(json!({ "value": v.as_str() }))
        }
        "secrets.set" => {
            let input: ItemInput = serde_json::from_value(p.get("item").cloned().unwrap_or(Value::Null)).map_err(|_| bad("item must be {id?, name, project, environment, type}"))?;
            set(root, &input, opt("value"))
        }
        "secrets.delete" => Ok(json!({ "removed": delete(root, s(p, "id")?)? })),
        "secrets.importEnv" => import_env(root, s(p, "project")?, s(p, "environment")?, opt("path"), opt("text"), flag("apply", false), flag("overwrite", true), flag("onlySecrets", false)),
        "secrets.exportEnv" => {
            let merge = match opt("mode").unwrap_or("merge") {
                "merge" => true,
                "replace" => false,
                _ => return Err(bad("mode is merge or replace")),
            };
            export_env(root, s(p, "project")?, s(p, "environment")?, s(p, "path")?, merge, flag("apply", false))
        }
        "secrets.backup" => backup(root, s(p, "path")?, s(p, "passphrase")?, crate::base::ekx::DEFAULT_KDF),
        "secrets.restore" => {
            let replace = match opt("onConflict").unwrap_or("skip") {
                "skip" => false,
                "replace" => true,
                _ => return Err(bad("onConflict is skip or replace")),
            };
            restore(root, s(p, "path")?, s(p, "passphrase")?, replace)
        }
        _ => Err(VaultError::new("UNKNOWN_OP", format!("{name} has no handler"))),
    }
}

/// Runs a `secrets.*` op off the async workers (the credential store and the backup KDF block).
pub async fn call(engine: &Arc<Engine>, name: &str, p: Value) -> Result<Value, OpError> {
    let root = engine.data.root().to_path_buf();
    let name = name.to_string();
    tokio::task::spawn_blocking(move || call_sync(&root, &name, &p)).await.map_err(|e| OpError::new("FAILED", e.to_string()))?.map_err(OpError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::secret_store::{set_fault, Fault};

    const FAST: crate::base::ekx::Kdf = crate::base::ekx::Kdf { m: 64, t: 1, p: 1 };

    fn input(name: &str, project: &str, env: &str) -> ItemInput {
        ItemInput { id: None, name: name.into(), project: project.into(), environment: env.into(), kind: "kv".into() }
    }

    fn id_of(v: &Value) -> String {
        v["id"].as_str().unwrap().to_string()
    }

    #[test]
    fn seal_and_open_round_trip_bound_to_the_item() {
        let key: Key = Zeroizing::new([7u8; 32]);
        let sealed = seal_with(&key, "a1", b"hunter2").unwrap();
        assert!(!sealed.contains("hunter2"));
        assert_eq!(open_with(&key, "a1", &sealed).unwrap().as_str(), "hunter2");
        // Another item's id (the AAD), another key, a flipped byte: none opens.
        assert!(open_with(&key, "b2", &sealed).is_err());
        assert!(open_with(&Zeroizing::new([8u8; 32]), "a1", &sealed).is_err());
        let mut raw = b64().decode(&sealed).unwrap();
        raw[30] ^= 1;
        assert!(open_with(&key, "a1", &b64().encode(raw)).is_err());
        // Two seals of the same value differ (nonce).
        assert_ne!(seal_with(&key, "a1", b"x").unwrap(), seal_with(&key, "a1", b"x").unwrap());
    }

    #[test]
    fn set_get_list_delete_and_list_never_has_a_value() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let a = set(r, &input("STRIPE_KEY", "shop", "production"), Some("sk_live_SECRET1")).unwrap();
        set(r, &input("DB_PASSWORD", "shop", "local"), Some("pw-SECRET2")).unwrap();
        set(r, &input("TOKEN", "blog", "local"), Some("tok-SECRET3")).unwrap();
        let all = list(r, None).unwrap().to_string();
        let file_text = std::fs::read_to_string(file(r)).unwrap();
        for v in ["SECRET1", "SECRET2", "SECRET3"] {
            assert!(!all.contains(v), "list leaked {v}");
            assert!(!file_text.contains(v), "file holds {v} in plain text");
        }
        assert!(!all.contains("sealed"));
        assert_eq!(list(r, Some("shop")).unwrap()["items"].as_array().unwrap().len(), 2);
        assert_eq!(get(r, &id_of(&a)).unwrap().as_str(), "sk_live_SECRET1");
        // Edit without a value keeps it; with one replaces it.
        let mut edit = input("STRIPE_SECRET", "shop", "production");
        edit.id = Some(id_of(&a));
        set(r, &edit, None).unwrap();
        assert_eq!(get(r, &id_of(&a)).unwrap().as_str(), "sk_live_SECRET1");
        set(r, &edit, Some("new")).unwrap();
        assert_eq!(get(r, &id_of(&a)).unwrap().as_str(), "new");
        // The same name twice in one project + environment is refused.
        let e = set(r, &input("DB_PASSWORD", "shop", "local"), Some("x")).unwrap_err();
        assert_eq!(e.code, "CONFLICT");
        assert!(!e.message.contains("pw-SECRET2"));
        assert!(set(r, &input("DB_PASSWORD", "shop", "staging"), Some("x")).is_ok());
        assert!(delete(r, &id_of(&a)).unwrap());
        assert!(!delete(r, &id_of(&a)).unwrap());
        assert_eq!(get(r, &id_of(&a)).unwrap_err().code, "NOT_FOUND");
        // Bad input.
        assert_eq!(set(r, &input("", "shop", "local"), Some("x")).unwrap_err().code, "BAD_PARAMS");
        let mut t = input("A", "shop", "local");
        t.kind = "ssh".into();
        assert_eq!(set(r, &t, Some("x")).unwrap_err().code, "BAD_PARAMS");
        assert_eq!(set(r, &input("NEW", "shop", "local"), None).unwrap_err().code, "BAD_PARAMS");
    }

    #[test]
    fn no_credential_store_means_no_secret_saved_and_never_plain_text() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        set_fault(r, Scope::Vault, Some(Fault::All));
        let e = set(r, &input("K", "p", "local"), Some("plain-SECRET")).unwrap_err();
        assert_eq!(e.code, "VAULT_UNAVAILABLE");
        assert!(!e.message.contains("plain-SECRET"));
        assert!(!file(r).exists(), "nothing written");
        // A store that takes the key and can't give it back: the key is not used.
        set_fault(r, Scope::Vault, Some(Fault::Read));
        assert_eq!(set(r, &input("K", "p", "local"), Some("plain-SECRET")).unwrap_err().code, "VAULT_UNAVAILABLE");
        assert!(!file(r).exists());
        set_fault(r, Scope::Vault, None);
        let a = set(r, &input("K", "p", "local"), Some("plain-SECRET")).unwrap();
        // The store stops answering: reading fails clearly, nothing falls back.
        set_fault(r, Scope::Vault, Some(Fault::All));
        assert_eq!(get(r, &id_of(&a)).unwrap_err().code, "VAULT_UNAVAILABLE");
        // The list still works: it holds no values.
        assert_eq!(list(r, None).unwrap()["items"].as_array().unwrap().len(), 1);
        set_fault(r, Scope::Vault, None);
    }

    #[test]
    fn a_lost_key_is_never_replaced_over_saved_secrets() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let a = set(r, &input("K", "p", "local"), Some("v")).unwrap();
        secret_store::delete(r, Scope::Vault, KEY_ACCOUNT).unwrap();
        assert_eq!(status(r)["keyMissing"], true);
        assert_eq!(get(r, &id_of(&a)).unwrap_err().code, "VAULT_KEY_MISSING");
        assert_eq!(set(r, &input("K2", "p", "local"), Some("v")).unwrap_err().code, "VAULT_KEY_MISSING");
        assert_eq!(secret_store::get(r, Scope::Vault, KEY_ACCOUNT).unwrap(), None);
        // Another key in its place doesn't open it either (the check value).
        secret_store::set(r, Scope::Vault, KEY_ACCOUNT, &b64().encode([9u8; 32])).unwrap();
        assert_eq!(get(r, &id_of(&a)).unwrap_err().code, "VAULT_KEY_MISSING");
    }

    #[test]
    fn env_parse_quotes_comments_export_and_multiline() {
        let text = "\u{feff}# a comment\r\n\
            APP_NAME=EnvKit\r\n\
            export DB_HOST=127.0.0.1\r\n\
            \r\n\
            SPACED = value with spaces   # trailing comment\r\n\
            HASH=a#b\r\n\
            SINGLE='it is $literal \\n'\r\n\
            DOUBLE=\"line1\\nline2 \\\"q\\\" \\$HOME\"  # c\r\n\
            MULTI=\"first\r\nsecond\"\r\n\
            BACK=`tick`\r\n\
            EMPTY=\r\n\
            not a line\r\n\
            1BAD=x\r\n\
            DUP=one\r\n\
            DUP=two\r\n\
            OPEN=\"never closed\r\n\
            AFTER=ok";
        let p = parse_env(text);
        let v: BTreeMap<String, String> = p.values().into_iter().collect();
        assert_eq!(v["APP_NAME"], "EnvKit");
        assert_eq!(v["DB_HOST"], "127.0.0.1");
        assert_eq!(v["SPACED"], "value with spaces");
        assert_eq!(v["HASH"], "a#b");
        assert_eq!(v["SINGLE"], "it is $literal \\n");
        assert_eq!(v["DOUBLE"], "line1\nline2 \"q\" $HOME");
        assert_eq!(v["MULTI"], "first\nsecond");
        assert_eq!(v["BACK"], "tick");
        assert_eq!(v["EMPTY"], "");
        assert_eq!(v["DUP"], "two");
        assert_eq!(v["AFTER"], "ok");
        assert!(!v.contains_key("OPEN") && !v.contains_key("1BAD"));
        assert!(p.entries.iter().find(|e| e.key == "DB_HOST").unwrap().export);
        assert_eq!(p.skipped, vec![13, 14, 17]);
    }

    #[test]
    fn format_value_round_trips_through_the_parser() {
        for v in ["plain", "", "with space", "a#b c", "it's", "multi\nline \"q\" \\ $X", "p@ss:w0rd/+=", "'quoted'"] {
            let text = format!("K={}\n", format_value(v));
            assert_eq!(parse_env(&text).values(), vec![("K".to_string(), v.to_string())], "{v:?} as {text:?}");
        }
    }

    #[test]
    fn merge_keeps_the_file_and_reports_names_only() {
        let existing = "# app\r\nAPP_NAME=Shop\r\nexport DB_PASSWORD=old\r\nMULTI=\"a\r\nb\"\r\nLOCAL_ONLY=1\r\n";
        let vault = vec![("DB_PASSWORD".to_string(), "n3w pass".to_string()), ("MULTI".to_string(), "x".to_string()), ("APP_NAME".to_string(), "Shop".to_string()), ("NEW_KEY".to_string(), "v".to_string())];
        let (text, changes) = merge_env(existing, &vault, true);
        assert_eq!(text, "# app\r\nAPP_NAME=Shop\r\nexport DB_PASSWORD='n3w pass'\r\nMULTI=x\r\nLOCAL_ONLY=1\r\nNEW_KEY=v\r\n");
        let c: HashMap<String, Change> = changes.into_iter().collect();
        assert_eq!(c["DB_PASSWORD"], Change::Change);
        assert_eq!(c["APP_NAME"], Change::Same);
        assert_eq!(c["NEW_KEY"], Change::Add);
        assert_eq!(c["LOCAL_ONLY"], Change::Keep);
        let (text, changes) = merge_env(existing, &vault, false);
        assert_eq!(text, "DB_PASSWORD='n3w pass'\r\nMULTI=x\r\nAPP_NAME=Shop\r\nNEW_KEY=v\r\n");
        assert!(changes.contains(&("LOCAL_ONLY".to_string(), Change::Remove)));
        // A new file.
        assert_eq!(merge_env("", &vault[..1], true).0, "DB_PASSWORD='n3w pass'\n");
    }

    #[test]
    fn import_only_secrets_skips_the_rest_and_shared_has_no_project() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        assert!(looks_like_secret("APP_KEY") && looks_like_secret("db_password") && looks_like_secret("GITHUB_TOKEN") && looks_like_secret("STRIPE_SECRET"));
        assert!(!looks_like_secret("APP_NAME") && !looks_like_secret("DB_HOST") && !looks_like_secret("APP_DEBUG"));
        let env = "APP_NAME=Shop
APP_KEY=base64:abc
DB_HOST=127.0.0.1
DB_PASSWORD=pw
";
        let pre = import_env(r, "shop", "local", None, Some(env), false, true, true).unwrap();
        assert_eq!(pre["entries"], json!([{ "name": "APP_KEY", "status": "new" }, { "name": "DB_PASSWORD", "status": "new" }, { "name": "APP_NAME", "status": "skipped" }, { "name": "DB_HOST", "status": "skipped" }]));
        assert_eq!(pre["notSecret"], 2);
        let done = import_env(r, "shop", "local", None, Some(env), true, true, true).unwrap();
        assert_eq!(done["added"], 2);
        let names: Vec<String> = load(r).unwrap().items.iter().map(|i| i.name.clone()).collect();
        assert_eq!(names, vec!["APP_KEY", "DB_PASSWORD"]);
        // Shared: an empty project is kept as "" (a secret that belongs to no project).
        set(r, &input("SENTRY_TOKEN", "  ", "local"), Some("t")).unwrap();
        assert!(load(r).unwrap().items.iter().any(|i| i.name == "SENTRY_TOKEN" && i.project.is_empty()));
        let shared = import_env(r, "", "local", None, Some("OPENAI_KEY=k
"), true, true, true).unwrap();
        assert_eq!(shared["added"], 1);
    }

    #[test]
    fn import_preview_then_apply_and_export() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let env = "APP_KEY=base64:abc\nDB_PASSWORD=\"s3cret value\"\n# note\nbroken line\n";
        let pre = import_env(r, "shop", "local", None, Some(env), false, true, false).unwrap();
        assert_eq!(pre["entries"], json!([{ "name": "APP_KEY", "status": "new" }, { "name": "DB_PASSWORD", "status": "new" }]));
        assert_eq!(pre["skippedLines"], json!([4]));
        assert!(!pre.to_string().contains("s3cret"));
        assert!(!file(r).exists(), "a preview writes nothing");
        let done = import_env(r, "shop", "local", None, Some(env), true, true, false).unwrap();
        assert_eq!(done["added"], 2);
        let again = import_env(r, "shop", "local", None, Some("APP_KEY=base64:abc\nDB_PASSWORD=changed\n"), false, true, false).unwrap();
        assert_eq!(again["entries"], json!([{ "name": "APP_KEY", "status": "same" }, { "name": "DB_PASSWORD", "status": "changed" }]));
        let kept = import_env(r, "shop", "local", None, Some("DB_PASSWORD=changed\n"), true, false, false).unwrap();
        assert_eq!(kept["kept"], 1);
        // Export: preview, then write, merged into the file.
        set(r, &ItemInput { kind: "note".into(), ..input("Runbook", "shop", "local") }, Some("not for .env")).unwrap();
        set(r, &input("bad name", "shop", "local"), Some("x")).unwrap();
        let out = d.path().join(".env");
        std::fs::write(&out, "APP_NAME=Shop\nDB_PASSWORD=old\n").unwrap();
        let o = out.to_str().unwrap();
        let pre = export_env(r, "shop", "local", o, true, false).unwrap();
        assert!(!pre.to_string().contains("s3cret"));
        assert_eq!(pre["invalidNames"], json!(["bad name"]));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "APP_NAME=Shop\nDB_PASSWORD=old\n");
        export_env(r, "shop", "local", o, true, true).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "APP_NAME=Shop\nDB_PASSWORD='s3cret value'\nAPP_KEY=base64:abc\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(std::fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(export_env(r, "blog", "local", o, true, true).unwrap_err().code, "FAILED");
    }

    #[test]
    fn backup_and_restore_with_conflicts() {
        let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (r1, r2) = (d1.path(), d2.path());
        set(r1, &input("A", "shop", "local"), Some("alpha-SECRET")).unwrap();
        set(r1, &input("B", "shop", "production"), Some("beta-SECRET")).unwrap();
        let bk = d1.path().join("secrets.ekx");
        let b = bk.to_str().unwrap();
        assert_eq!(backup(r1, b, "short", FAST).unwrap_err().code, "BAD_PARAMS");
        backup(r1, b, "a long passphrase", FAST).unwrap();
        let text = std::fs::read_to_string(&bk).unwrap();
        assert!(!text.contains("alpha-SECRET") && text.contains("\"kind\": \"vault\""));
        assert_eq!(restore(r2, b, "wrong passphrase", false).unwrap_err().message, crate::base::ekx::DAMAGED);
        // Another machine (another data folder, its own key).
        let res = restore(r2, b, "a long passphrase", false).unwrap();
        assert_eq!(res, json!({ "added": 2, "replaced": 0, "skipped": 0 }));
        let items = list(r2, None).unwrap()["items"].clone();
        let a = items.as_array().unwrap().iter().find(|i| i["name"] == "A").unwrap();
        assert_eq!(get(r2, a["id"].as_str().unwrap()).unwrap().as_str(), "alpha-SECRET");
        // Again: skipped, or replaced.
        set(r2, &ItemInput { id: Some(a["id"].as_str().unwrap().into()), ..input("A", "shop", "local") }, Some("edited")).unwrap();
        assert_eq!(restore(r2, b, "a long passphrase", false).unwrap()["skipped"], 2);
        assert_eq!(restore(r2, b, "a long passphrase", true).unwrap()["replaced"], 2);
        assert_eq!(get(r2, a["id"].as_str().unwrap()).unwrap().as_str(), "alpha-SECRET");
        // A lost key on the first machine: the backup brings the secrets back only after the
        // user deletes the unreadable ones (a restore never replaces the key over them).
        secret_store::delete(r1, Scope::Vault, KEY_ACCOUNT).unwrap();
        assert_eq!(restore(r1, b, "a long passphrase", true).unwrap_err().code, "VAULT_KEY_MISSING");
        for i in list(r1, None).unwrap()["items"].as_array().unwrap() {
            delete(r1, i["id"].as_str().unwrap()).unwrap();
        }
        assert_eq!(restore(r1, b, "a long passphrase", false).unwrap()["added"], 2);
        assert_eq!(status(r1)["keyMissing"], false);
        // Not a backup.
        let other = d1.path().join("x.json");
        std::fs::write(&other, "{}").unwrap();
        assert!(restore(r2, other.to_str().unwrap(), "a long passphrase", false).is_err());
    }

    #[test]
    fn every_op_is_window_only_private_and_unpublished() {
        for o in OPS {
            assert!(is_op(o.name) && handles(o.name), "{}", o.name);
            assert!(crate::remote::ssh::window_only(o.name) && crate::remote::ssh::private_op(o.name), "{}", o.name);
        }
        assert!(crate::api::mcp_setup::published().all(|o| !is_op(o.name)));
        assert!(crate::api::mcp_tools::TOOLS.iter().all(|o| !is_op(o.name)));
    }
}
