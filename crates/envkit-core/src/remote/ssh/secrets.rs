//! Saved SSH passwords and key passphrases: only in the OS credential store (service
//! `EnvKit SSH`, account `session:<id>:password` / `session:<id>:passphrase`), never in a file.
//! Unit tests, and envkitd under test with `ENVKIT_SSH_KEYSTORE=memory` (debug/test-seams
//! builds; also `ENVKIT_KEYSTORE`), keep them in memory instead. The store itself is
//! `crate::base::secret_store` (scope `Ssh`). Without a credential store the window offers "ask each
//! time"; there is no file fallback.

use std::path::Path;

use crate::base::secret_store::{self, Scope};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Password,
    Passphrase,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Password => "password",
            Kind::Passphrase => "passphrase",
        }
    }
}

fn account(id: &str, kind: Kind) -> String {
    format!("session:{id}:{}", kind.as_str())
}

pub fn get(root: &Path, id: &str, kind: Kind) -> Result<Option<String>, String> {
    secret_store::get(root, Scope::Ssh, &account(id, kind))
}

pub fn set(root: &Path, id: &str, kind: Kind, value: &str) -> Result<(), String> {
    secret_store::set(root, Scope::Ssh, &account(id, kind), value)
}

pub fn delete(root: &Path, id: &str, kind: Kind) -> Result<(), String> {
    secret_store::delete(root, Scope::Ssh, &account(id, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_round_trip_per_data_folder() {
        let (a, b) = (Path::new("/data-a"), Path::new("/data-b"));
        set(a, "s1", Kind::Password, "hunter2").unwrap();
        assert_eq!(get(a, "s1", Kind::Password).unwrap().as_deref(), Some("hunter2"));
        assert_eq!(get(a, "s1", Kind::Passphrase).unwrap(), None);
        assert_eq!(get(b, "s1", Kind::Password).unwrap(), None);
        delete(a, "s1", Kind::Password).unwrap();
        assert_eq!(get(a, "s1", Kind::Password).unwrap(), None);
        assert_eq!(account("x", Kind::Passphrase), "session:x:passphrase");
    }
}
