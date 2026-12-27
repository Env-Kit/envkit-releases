//! The one place EnvKit talks to the OS credential store (Windows Credential Manager, the macOS
//! Keychain, the Secret Service on Linux) through the `keyring` crate.
//!
//! A secret is addressed by `(scope, key)`. The scope picks the credential store's service
//! name and the key is its account name. These names are what earlier builds wrote, byte for
//! byte, so nothing has to be moved:
//!
//! | scope  | service       | key (account)                                 |
//! |--------|---------------|-----------------------------------------------|
//! | Ssh    | `EnvKit SSH`  | `session:<id>:password` / `session:<id>:passphrase` |
//! | Share  | `EnvKit Share`| `own-domain-token`                            |
//! | Vault  | `EnvKit Vault`| (reserved)                                    |
//! | Files  | `EnvKit Files`| `conn:<id>:password` / `conn:<id>:secret_key` |
//! | Extension | `EnvKit`   | the private part's own (extensions.rs)        |
//!
//! Unit tests, and envkitd under test with `ENVKIT_KEYSTORE=memory` (debug/test-seams builds;
//! `ENVKIT_SSH_KEYSTORE` and an extension's own variable are older names for the same switch), keep
//! secrets in memory, one set per data folder. Any of them set to `memory` switches every
//! scope, so a daemon under test never touches the real credential store. The dev sandbox
//! (`ENVKIT_DEV_SANDBOX=1`) does the same: what is saved in it is gone when it ends. With
//! `ENVKIT_KEYSTORE=os` it keeps the real store, under this build's own names; a dev window that
//! runs on the installed EnvKit's data asks for that one's with `ENVKIT_DEV_AS_INSTALLED=1`.
//!
//! Errors never hold the secret: they are built only from the scope and the keyring's error.
//! On Linux a D-Bus call to a Secret Service that hangs is cut off after `LINUX_TIMEOUT`; every
//! caller is synchronous (the SSH and share code paths call this from plain functions),
//! so the bound is a worker thread with a timeout rather than `spawn_blocking`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::base::identity::{Identity, IDENTITY, OFFICIAL_IDENTITY};
use crate::base::sync::Lock;

/// Which part of EnvKit a secret belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Saved SSH passwords and key passphrases.
    Ssh,
    /// The own-domain Cloudflare token (Share on your own domain).
    Share,
    /// The secrets manager (reserved).
    Vault,
    /// Files: the passwords of FTP connections and the secret keys of S3 storage.
    Files,
    /// The private part's (extensions.rs).
    Extension,
}

impl Scope {
    /// The credential store's service name (identity.rs). Pinned by a test: changing one strands
    /// every secret saved under the old name.
    pub fn service(self) -> &'static str {
        self.service_in(names(crate::base::seams::var_os))
    }

    fn service_in(self, names: &'static Identity) -> &'static str {
        match self {
            Scope::Ssh => names.keys_ssh,
            Scope::Share => names.keys_share,
            Scope::Vault => names.keys_vault,
            Scope::Files => names.keys_files,
            Scope::Extension => names.name,
        }
    }

    /// What the secret is, as the user knows it ("refused to keep the …").
    fn what(self) -> &'static str {
        match self {
            Scope::Ssh => "the password",
            Scope::Share => "the Cloudflare token",
            Scope::Vault => "the secret",
            Scope::Files => "the storage password",
            Scope::Extension => crate::extensions::active().map_or("the secret", |x| x.secret),
        }
    }

    /// Linux: no Secret Service answers, or it is locked (or the call timed out).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn linux_unavailable(self) -> String {
        if let (Scope::Extension, Some(x)) = (self, crate::extensions::active()) {
            return x.secret_unavailable.into();
        }
        match self {
            Scope::Ssh => "EnvKit saves SSH passwords only in the system keyring, and no Secret Service (GNOME Keyring, KWallet) answers or it is locked. Unlock it, or let EnvKit ask for the password each time.".into(),
            Scope::Share | Scope::Vault | Scope::Files | Scope::Extension => format!("No Secret Service (GNOME Keyring, KWallet) answers or it is locked, so EnvKit couldn't keep {} in the system keyring.", self.what()),
        }
    }
}

/// Where secrets go on this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// The OS credential store answers.
    Os,
    /// Tests: in memory.
    Memory,
    /// No credential store answers (Linux without a Secret Service, or another OS).
    None,
}

/// The memory store: secrets by data folder, scope and name.
type MemoryStore = Mutex<HashMap<(PathBuf, Scope, String), String>>;

fn memory() -> &'static MemoryStore {
    static M: OnceLock<MemoryStore> = OnceLock::new();
    M.get_or_init(Mutex::default)
}

/// The memory seam: unit tests, `ENVKIT_KEYSTORE=memory` (and its older names), or the dev
/// sandbox.
pub fn in_memory() -> bool {
    cfg!(test) || memory_asked(crate::base::seams::var_os)
}

/// Whose entries this run uses: this build's own (identity.rs). A debug window on the installed
/// EnvKit's data folder needs that one's, and has to say both: `ENVKIT_KEYSTORE=os` and
/// `ENVKIT_DEV_AS_INSTALLED=1`.
fn names(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> &'static Identity {
    if var("ENVKIT_KEYSTORE").is_some_and(|v| v == "os") && crate::base::seams::as_installed_in(var) { &OFFICIAL_IDENTITY } else { &IDENTITY }
}

fn memory_asked(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    ["ENVKIT_KEYSTORE", "ENVKIT_SSH_KEYSTORE"].into_iter().chain(crate::extensions::active().map(|x| x.keystore_env)).any(|n| var(n).is_some_and(|v| v == "memory"))
        // The names above are per user, not per data folder: a sandbox on its own data folder
        // would read, change and sign out the installed EnvKit's accounts.
        // `ENVKIT_KEYSTORE=os` keeps the real store, for a sandbox on the real data folder:
        // a vault secret saved there with a memory key could never be opened again.
        || (var("ENVKIT_DEV_SANDBOX").is_some_and(|v| v == "1") && var("ENVKIT_KEYSTORE").is_none_or(|v| v != "os"))
}

/// Test faults for the memory store, per data folder and scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Writes succeed, reads fail (a read-back that doesn't answer).
    Read,
    /// Nothing answers.
    All,
}

fn faults() -> &'static Mutex<HashMap<(PathBuf, Scope), Fault>> {
    static F: OnceLock<Mutex<HashMap<(PathBuf, Scope), Fault>>> = OnceLock::new();
    F.get_or_init(Mutex::default)
}

/// Tests only: make the memory store fail for `root`/`scope` (`None` clears it).
#[cfg(test)]
pub(crate) fn set_fault(root: &Path, scope: Scope, fault: Option<Fault>) {
    let k = (root.to_path_buf(), scope);
    match fault {
        Some(f) => faults().guard().insert(k, f),
        None => faults().guard().remove(&k),
    };
}

fn fault(root: &Path, scope: Scope) -> Option<Fault> {
    if faults().guard().is_empty() {
        return None;
    }
    faults().guard().get(&(root.to_path_buf(), scope)).copied()
}

fn memory_refused(scope: Scope) -> String {
    format!("The test key store refused to keep {}.", scope.what())
}

/// Which backend this run uses. On a real store this asks it once per scope (a read of an
/// entry that doesn't exist, which never prompts), and remembers a positive answer.
pub fn available(scope: Scope) -> Backend {
    if in_memory() {
        return Backend::Memory;
    }
    static OK: OnceLock<Mutex<HashSet<Scope>>> = OnceLock::new();
    let ok = OK.get_or_init(Mutex::default);
    if ok.guard().contains(&scope) {
        return Backend::Os;
    }
    match os::get(scope, "envkit-availability-probe") {
        Ok(_) => {
            ok.guard().insert(scope);
            Backend::Os
        }
        Err(_) => Backend::None,
    }
}

/// The secret, `None` when none is kept.
pub fn get(root: &Path, scope: Scope, key: &str) -> Result<Option<String>, String> {
    if in_memory() {
        if fault(root, scope).is_some() {
            return Err(memory_refused(scope));
        }
        return Ok(memory().guard().get(&(root.to_path_buf(), scope, key.to_string())).cloned());
    }
    os::get(scope, key)
}

/// Keep the secret (replaces one kept under the same key).
pub fn set(root: &Path, scope: Scope, key: &str, value: &str) -> Result<(), String> {
    if in_memory() {
        if fault(root, scope) == Some(Fault::All) {
            return Err(memory_refused(scope));
        }
        memory().guard().insert((root.to_path_buf(), scope, key.to_string()), value.to_string());
        return Ok(());
    }
    os::set(scope, key, value)
}

/// Forget the secret. Forgetting one that isn't kept is fine.
pub fn delete(root: &Path, scope: Scope, key: &str) -> Result<(), String> {
    if in_memory() {
        if fault(root, scope) == Some(Fault::All) {
            return Err(memory_refused(scope));
        }
        memory().guard().remove(&(root.to_path_buf(), scope, key.to_string()));
        return Ok(());
    }
    os::delete(scope, key)
}

/// Where the OS keeps secrets, as the user knows it.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn store_name() -> &'static str {
    if cfg!(windows) {
        "Windows Credential Manager"
    } else if cfg!(target_os = "macos") {
        "The macOS Keychain"
    } else {
        "The system keyring (Secret Service)"
    }
}

/// A keyring error, said plainly. Built from the scope and the error only: the error's text
/// never holds the secret, and the value is never passed in here.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) fn os_error(scope: Scope, e: &keyring::Error) -> String {
    match e {
        keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_) if cfg!(target_os = "linux") => scope.linux_unavailable(),
        other => format!("{} refused to keep {} ({other}).", store_name(), scope.what()),
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod os {
    use super::{os_error, Scope};

    /// How long a Secret Service call may take before EnvKit gives up on it.
    #[cfg(target_os = "linux")]
    const LINUX_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

    /// Linux: run the call on its own thread and stop waiting after `LINUX_TIMEOUT` (a D-Bus
    /// call to a hung keyring daemon can otherwise block forever). The thread is left to
    /// finish on its own. Elsewhere the call runs inline.
    fn bounded<T: Send + 'static>(scope: Scope, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
        #[cfg(target_os = "linux")]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::Builder::new()
                .name("envkit-keyring".into())
                .spawn(move || {
                    let _ = tx.send(f());
                })
                .map_err(|_| scope.linux_unavailable())?;
            rx.recv_timeout(LINUX_TIMEOUT).unwrap_or_else(|_| Err(scope.linux_unavailable()))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = scope;
            f()
        }
    }

    fn entry(scope: Scope, key: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(scope.service(), key).map_err(|e| os_error(scope, &e))
    }

    pub fn get(scope: Scope, key: &str) -> Result<Option<String>, String> {
        let key = key.to_string();
        bounded(scope, move || match entry(scope, &key)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(os_error(scope, &e)),
        })
    }

    pub fn set(scope: Scope, key: &str, value: &str) -> Result<(), String> {
        let (key, value) = (key.to_string(), value.to_string());
        bounded(scope, move || entry(scope, &key)?.set_password(&value).map_err(|e| os_error(scope, &e)))
    }

    pub fn delete(scope: Scope, key: &str) -> Result<(), String> {
        let key = key.to_string();
        bounded(scope, move || match entry(scope, &key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(os_error(scope, &e)),
        })
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod os {
    use super::Scope;

    const NONE: &str = "This system has no credential store EnvKit can use.";

    pub fn get(_scope: Scope, _key: &str) -> Result<Option<String>, String> {
        Err(NONE.into())
    }
    pub fn set(_scope: Scope, _key: &str, _value: &str) -> Result<(), String> {
        Err(NONE.into())
    }
    pub fn delete(_scope: Scope, _key: &str) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_names_are_pinned() {
        // These are what earlier builds wrote: a change strands every saved secret.
        let o = |s: Scope| s.service_in(&OFFICIAL_IDENTITY);
        assert_eq!(o(Scope::Ssh), "EnvKit SSH");
        assert_eq!(o(Scope::Extension), "EnvKit");
        assert_eq!(o(Scope::Share), "EnvKit Share");
        assert_eq!(o(Scope::Vault), "EnvKit Vault");
        assert_eq!(o(Scope::Files), "EnvKit Files");
    }

    /// EnvKit Dev keeps its own entries; only a debug window told to use the real store
    /// (on the installed EnvKit's data) reads the official ones.
    #[test]
    fn a_development_build_has_its_own_entries() {
        for s in [Scope::Ssh, Scope::Share, Scope::Extension, Scope::Vault, Scope::Files] {
            assert!(s.service_in(&crate::base::identity::DEV_IDENTITY).starts_with("EnvKit Dev"), "{s:?}");
        }
        let with = |set: &'static [(&'static str, &'static str)]| names(move |n| set.iter().find(|(k, _)| *k == n).map(|(_, v)| v.into())).keys_ssh;
        assert_eq!(with(&[]), IDENTITY.keys_ssh);
        assert_eq!(with(&[("ENVKIT_KEYSTORE", "os")]), IDENTITY.keys_ssh, "the real store, under this build's own names");
        assert_eq!(with(&[("ENVKIT_DEV_AS_INSTALLED", "1")]), IDENTITY.keys_ssh);
        assert_eq!(with(&[("ENVKIT_KEYSTORE", "os"), ("ENVKIT_DEV_AS_INSTALLED", "1")]), "EnvKit SSH");
    }

    /// A dev-mode window read the owner's account from the real credential store and listed their
    /// servers.
    #[test]
    fn the_dev_sandbox_never_uses_the_real_credential_store() {
        let with = |name: &'static str, value: &'static str| memory_asked(move |n| (n == name).then(|| value.into()));
        assert!(with("ENVKIT_DEV_SANDBOX", "1"));
        let on_real_data = |n: &str| match n {
            "ENVKIT_DEV_SANDBOX" => Some("1".into()),
            "ENVKIT_KEYSTORE" => Some("os".into()),
            _ => None,
        };
        assert!(!memory_asked(on_real_data));
        assert!(!with("ENVKIT_DEV_SANDBOX", "0") && !with("ENVKIT_DEV_SANDBOX", "memory"));
        assert!(with("ENVKIT_KEYSTORE", "memory") && with("ENVKIT_SSH_KEYSTORE", "memory"));
        assert!(crate::extensions::active().is_none_or(|x| with(x.keystore_env, "memory")));
        assert!(!memory_asked(|_| None));
    }

    #[test]
    fn memory_round_trip_per_data_folder_and_scope() {
        let (a, b) = (Path::new("/ss-data-a"), Path::new("/ss-data-b"));
        assert_eq!(available(Scope::Ssh), Backend::Memory);
        set(a, Scope::Vault, "k", "v1").unwrap();
        assert_eq!(get(a, Scope::Vault, "k").unwrap().as_deref(), Some("v1"));
        assert_eq!(get(b, Scope::Vault, "k").unwrap(), None);
        assert_eq!(get(a, Scope::Share, "k").unwrap(), None);
        set(a, Scope::Vault, "k", "v2").unwrap();
        assert_eq!(get(a, Scope::Vault, "k").unwrap().as_deref(), Some("v2"));
        delete(a, Scope::Vault, "k").unwrap();
        delete(a, Scope::Vault, "k").unwrap();
        assert_eq!(get(a, Scope::Vault, "k").unwrap(), None);
    }

    #[test]
    fn faults_never_carry_the_value() {
        let r = Path::new("/ss-data-fault");
        set_fault(r, Scope::Vault, Some(Fault::All));
        let e = set(r, Scope::Vault, "k", "hunter2-secret").unwrap_err();
        assert!(!e.contains("hunter2"));
        set_fault(r, Scope::Vault, Some(Fault::Read));
        set(r, Scope::Vault, "k", "hunter2-secret").unwrap();
        assert!(get(r, Scope::Vault, "k").is_err());
        set_fault(r, Scope::Vault, None);
        assert_eq!(get(r, Scope::Vault, "k").unwrap().as_deref(), Some("hunter2-secret"));
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn os_errors_name_the_store_not_the_value() {
        let e = os_error(Scope::Ssh, &keyring::Error::NoEntry);
        assert!(e.contains("the password"), "{e}");
        let e = os_error(Scope::Extension, &keyring::Error::NoEntry);
        assert!(e.contains(crate::extensions::active().map_or("the secret", |x| x.secret)), "{e}");
    }

    /// The real credential store (run by hand on each OS: `cargo test -p envkit-core
    /// secret_store -- --ignored`). Writes, reads back and deletes one Vault entry.
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    #[ignore = "touches the real OS credential store"]
    fn real_keyring_round_trip() {
        let key = format!("envkit-selftest-{}", std::process::id());
        os::set(Scope::Vault, &key, "selftest-value").unwrap();
        assert_eq!(os::get(Scope::Vault, &key).unwrap().as_deref(), Some("selftest-value"));
        os::delete(Scope::Vault, &key).unwrap();
        assert_eq!(os::get(Scope::Vault, &key).unwrap(), None);
        os::delete(Scope::Vault, &key).unwrap();
    }
}
