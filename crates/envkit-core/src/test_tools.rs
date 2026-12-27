//! What a test does when a program it needs is not on this machine: it says so where the test
//! runner can't hide it, and fails when [`REQUIRE`] is set. The end-to-end tests of envkitd
//! include this file too (tests/common/mod.rs).

use std::io::Write;
use std::path::{Path, PathBuf};

/// `1`: a missing program fails the test. A check before a release sets it, so that no test passes
/// without testing anything.
pub const REQUIRE: &str = "ENVKIT_REQUIRE_TOOLS";

/// A folder with the programs the live tests run, one folder per service as its zip unpacks.
pub const SERVERS: &str = "ENVKIT_TEST_SERVERS";

pub fn is_set(value: Option<std::ffi::OsString>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

/// The caller returns without testing, because `what` is missing.
#[track_caller]
pub fn skip(what: &str) {
    assert!(!is_set(std::env::var_os(REQUIRE)), "{REQUIRE} is set, and this test can't run: {what}");
    note(what);
}

/// The same for what no program would change: another system, a rare build only some tests ask for.
/// Written past the capture that hides what a passing test prints.
#[track_caller]
pub fn note(what: &str) {
    let at = std::panic::Location::caller();
    let line = format!("\nSKIPPED {} ({}:{}): {what}\n", std::thread::current().name().unwrap_or("a test"), at.file(), at.line());
    let _ = std::io::stderr().write_all(line.as_bytes());
}

/// A program of the service `id` in `ENVKIT_TEST_SERVERS`.
pub fn program(id: &str, name: &str) -> Option<PathBuf> {
    let folder = std::env::var_os(SERVERS).filter(|v| !v.is_empty())?;
    Some(PathBuf::from(folder).join(id).join(format!("{name}{}", std::env::consts::EXE_SUFFIX))).filter(|p| p.is_file())
}

/// `ENVKIT_TEST_SERVERS/<id>` for every service in `ids`; None (and a skip) when one is missing.
#[track_caller]
pub fn servers<const N: usize>(ids: [&str; N]) -> Option<[PathBuf; N]> {
    let folder = std::env::var_os(SERVERS).filter(|v| !v.is_empty()).map(PathBuf::from);
    let missing: Vec<&str> = ids.iter().copied().filter(|id| !folder.as_ref().is_some_and(|f| f.join(id).is_dir())).collect();
    let Some(folder) = folder.filter(|_| missing.is_empty()) else {
        skip(&format!("no {} in {SERVERS}", missing.join(", ")));
        return None;
    };
    Some(ids.map(|id| folder.join(id)))
}

/// Whether git runs here (a skip when it doesn't).
#[track_caller]
pub fn git() -> bool {
    let runs = std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success());
    if !runs {
        skip("no git on PATH");
    }
    runs
}

/// A copy of one of those folders: a program must not write its settings into the shared one.
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for f in std::fs::read_dir(from).unwrap().flatten() {
        match f.path() {
            d if d.is_dir() => copy_dir(&d, &to.join(f.file_name())),
            p => drop(std::fs::copy(&p, to.join(f.file_name())).unwrap()),
        }
    }
}
