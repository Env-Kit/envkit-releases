//! macOS: puts the app back at `EnvKit.app` when the first Mac build of the switch left it as
//! `envkit-shell.app`. Squirrel.Mac named the installed bundle after that build's executable
//! (envkit-shell) and could not reopen it. Later builds are called
//! EnvKit and install as EnvKit.app; this only heals a bundle with exactly that old name, and only
//! when nothing is at `EnvKit.app` beside it. Then it reopens the app from its new place. A start
//! through the `envkit-shell` link (that build relaunches its own path after an update) reopens too.

#[cfg(any(target_os = "macos", test))]
use std::path::{Path, PathBuf};

/// Where a bundle at `app` belongs: Some only for `envkit-shell.app`.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn healed_path(app: &Path) -> Option<PathBuf> {
    (app.file_name()? == "envkit-shell.app").then(|| app.with_file_name("EnvKit.app"))
}

/// The `.app` the binary at `exe` runs from (`<X>.app/Contents/MacOS/<bin>`).
#[cfg(any(target_os = "macos", test))]
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && app.extension().is_some_and(|e| e == "app")).then(|| app.to_path_buf())
}

/// At start, before anything else (the single-instance lock, the daemon): rename, reopen through
/// LaunchServices from the new place, exit. Does nothing in dev builds and under the test runner.
#[cfg(target_os = "macos")]
pub(crate) fn heal_at_start() {
    if tauri::is_dev() || crate::under_runner() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(app) = bundle_of(&exe) else { return };
    // Started through the Contents/MacOS/envkit-shell link (that build's relaunch after an update):
    // the updater refuses a symlinked executable, so reopen as the bundle's own EnvKit.
    let via_link = exe.file_name().is_some_and(|n| n == "envkit-shell") && std::fs::symlink_metadata(&exe).is_ok_and(|m| m.file_type().is_symlink());
    let target = match healed_path(&app) {
        Some(t) if !t.exists() && std::fs::rename(&app, &t).is_ok() => {
            crate::trace(&format!("bundle renamed: {} -> {}", app.display(), t.display()));
            t
        }
        _ if via_link => app,
        _ => return,
    };
    // The new process waits for this one to be gone (ENVKIT_RELAUNCH_WAIT), so it does not hand
    // itself to this instance's single-instance lock.
    let reopened = envkit_core::base::process::std_command("/usr/bin/open")
        .arg("-n")
        .arg("--env")
        .arg(format!("{}={}", crate::RELAUNCH_WAIT, std::process::id()))
        .arg(&target)
        .stdin(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if reopened {
        std::process::exit(0);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn heal_at_start() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_squirrel_name_is_healed() {
        assert_eq!(healed_path(Path::new("/Applications/envkit-shell.app")), Some(PathBuf::from("/Applications/EnvKit.app")));
        assert_eq!(healed_path(Path::new("/Users/a/Apps/envkit-shell.app")), Some(PathBuf::from("/Users/a/Apps/EnvKit.app")));
        assert_eq!(healed_path(Path::new("/Applications/EnvKit.app")), None);
        assert_eq!(healed_path(Path::new("/Applications/My EnvKit.app")), None, "a name the user chose stays");
        assert_eq!(bundle_of(Path::new("/Applications/envkit-shell.app/Contents/MacOS/envkit-shell")), Some(PathBuf::from("/Applications/envkit-shell.app")));
        assert_eq!(bundle_of(Path::new("/usr/local/bin/envkit-shell")), None);
    }
}
