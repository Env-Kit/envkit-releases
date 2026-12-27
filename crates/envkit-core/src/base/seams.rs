//! Test hooks read from the environment that swap a program EnvKit runs or load code into the
//! window: `ENVKIT_HELPER` on Windows (the binary run with administrator rights),
//! `ENVKIT_URL_OPENER`, `ENVKIT_UI_SCRIPT` / `ENVKIT_UI_REPORT` (the window shell's click-through
//! runner). They are read only in debug builds and builds with the `test-seams` feature (the test
//! boxes' wintest builds); a shipped release build ignores them, so a variable planted in a
//! user's environment can't redirect what an elevated EnvKit starts.

use std::ffi::OsString;

/// Whether this build reads the hooks.
pub const ENABLED: bool = cfg!(any(debug_assertions, feature = "test-seams"));

/// The hook variable `name`: None when unset, empty, or in a build that ignores hooks.
pub fn var_os(name: &str) -> Option<OsString> {
    pick(ENABLED, std::env::var_os(name))
}

/// `ENVKIT_DEV_SANDBOX=1`: the dev-mode instance (docs/building.md), a second
/// EnvKit next to the user's installed one on its own data folder. **Complete on Windows only**: on
/// macOS and Linux it does not stop the administrator helper (hosts file, system trust store, nginx's low ports)
/// nor the browsers' certificate stores. On Windows it never changes anything outside that folder:
/// no elevated helper (hosts file, machine CA store, data-folder ACL repair), no CurrentUser CA
/// store, no cmd.exe AutoRun change. On every system: PATH goes to `<data>/dev-sandbox-path`, no
/// login item, no AI-client config, no update check or install, and no OS credential store
/// (`secret_store::in_memory`): accounts start signed out.
/// Read like the other hooks: a shipped release build ignores it.
pub fn dev_sandbox() -> bool {
    var_os("ENVKIT_DEV_SANDBOX").is_some_and(|v| v == "1")
}

/// `ENVKIT_DEV_AS_INSTALLED=1`: this debug or test build stands in for the installed EnvKit
/// (identity.rs `acts_as_installed`): the tests of the takeover and of the DNS rule, and
/// a dev window that runs on the installed EnvKit's own data while that one is quit.
pub fn as_installed() -> bool {
    as_installed_in(var_os)
}

pub fn as_installed_in(var: impl Fn(&str) -> Option<OsString>) -> bool {
    var("ENVKIT_DEV_AS_INSTALLED").is_some_and(|v| v == "1")
}

/// What a refused action says in the sandbox.
pub const SANDBOX_REFUSAL: &str = "dev sandbox (ENVKIT_DEV_SANDBOX=1): EnvKit does not change the system from a dev instance";

fn pick(enabled: bool, value: Option<OsString>) -> Option<OsString> {
    if enabled {
        value.filter(|v| !v.is_empty())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_are_read_only_where_enabled() {
        let set = || Some(OsString::from("/tmp/evil"));
        assert_eq!(pick(true, set()), set());
        assert_eq!(pick(true, Some(OsString::new())), None, "an empty value is no hook");
        assert_eq!(pick(true, None), None);
        assert_eq!(pick(false, set()), None, "a shipped build ignores the variable");
        // Test builds (this one) read them; the release profile without the feature does not.
        assert_eq!(ENABLED, cfg!(any(debug_assertions, feature = "test-seams")));
    }
}
