//! Build tools: the C toolchain Rust needs to compile a Laravel for Rust app (its dependencies
//! build C code, and on Windows `windows-sys`/`getrandom` need `dlltool`). Users never install
//! compilers themselves:
//! - Windows: MinGW-w64 (WinLibs GCC, MSVCRT build) as an EnvKit tool under `<data>/tools/mingw`,
//!   next to EnvKit's own windows-gnu Rust. No admin, no Visual Studio, mirrored. Chosen over
//!   Visual Studio Build Tools (several GB, a Microsoft license that restricts some commercial
//!   use, an elevated install): checked on Windows Server 2022, 2026-12-02, a fresh
//!   `laravel new --rust` app built, migrated and answered /up with only these two.
//! - macOS: Apple's Command Line Tools (`xcode-select --install` opens Apple's installer).
//! - Linux: the distribution's gcc/cc; EnvKit names the package.
//!
//! Licenses (the archive is redistributed unmodified, with a pointer to the sources): GCC and
//! binutils are GPLv3 (the GCC Runtime Library Exception covers what gets linked into programs);
//! the mingw-w64 runtime is ZPL 2.1 / public domain; WinLibs' build recipes and the sources it
//! builds from: https://winlibs.com and https://github.com/brechtsanders/winlibs_mingw.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::{Artifact, Fetch, Format};
use crate::base::paths::DataDir;

/// The pinned WinLibs release (GCC 16.2.0, mingw-w64 14.0.0, MSVCRT like Rust's windows-gnu).
pub const MINGW_VERSION: &str = "16.2.0-14.0.0-r2";
const MINGW_ASSET: &str = "winlibs-x86_64-posix-seh-gcc-16.2.0-mingw-w64msvcrt-14.0.0-r2.zip";
const MINGW_SHA256: &str = "1b90ec73c96e6905a913746b56fb6b20122422787029810d3afc6a3b440f2322";
/// What the UI tells before the install: the download and what it takes on disk.
pub const MINGW_DOWNLOAD_MB: u64 = 262;
pub const MINGW_DISK_MB: u64 = 917;
pub const MINGW_SOURCE: &str = "https://github.com/brechtsanders/winlibs_mingw";
/// The tools the build needs from it (gcc for the C crates, dlltool for raw-dylib imports).
const REQUIRED: [&str; 3] = ["gcc", "dlltool", "ar"];

/// The archive: EnvKit's mirror first, the WinLibs GitHub release as the fallback.
pub fn mingw_artifact(arch: &str) -> Option<Artifact> {
    (arch == "x86_64").then(|| Artifact {
        id: "mingw".into(),
        version: MINGW_VERSION.into(),
        os: "windows".into(),
        arch: arch.into(),
        format: Format::Zip,
        sha256: MINGW_SHA256.into(),
        mirror: format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/{MINGW_ASSET}"),
        urls: vec![format!("https://github.com/brechtsanders/winlibs_mingw/releases/download/16.2.0posix-14.0.0-msvcrt-r2/{MINGW_ASSET}")],
    })
}

pub fn mingw_dir(data: &DataDir) -> PathBuf {
    data.root().join("tools").join("mingw")
}

/// `mingw64/bin` of an extracted toolchain, when every required tool is there.
pub fn mingw_bin_in(dir: &Path) -> Option<PathBuf> {
    let bin = dir.join("mingw64").join("bin");
    REQUIRED.iter().all(|t| bin.join(format!("{t}.exe")).is_file()).then_some(bin)
}

/// GCC's built-in `endfile` spec with `%:if-exists(default-manifest.o%s)` written as
/// `default-manifest.o%s` (from `gcc -dumpspecs` of [`MINGW_VERSION`]; the archive has the file).
/// GCC splits what `if-exists` returns at spaces, so under `C:\Users\Jane Doe` every link failed
/// ("ld.exe: cannot find Doe/AppData/…/default-manifest.o"). A plain `%s` file is passed whole.
/// The 8.3 short path is no way out: GCC resolves it back to the long one.
const SPECS: &str = "*endfile:\n%{mdaz-ftz:crtfastmath.o%s;Ofast|ffast-math|funsafe-math-optimizations:%{!shared:%{!mno-daz-ftz:crtfastmath.o%s}}}    %{!shared:default-manifest.o%s}   %{fvtable-verify=none:%s;     fvtable-verify=preinit:vtv_end.o%s;     fvtable-verify=std:vtv_end.o%s}   crtend.o%s\n\n";

/// The toolchain in `dir`, able to link from a path with spaces: GCC reads a `specs` file beside
/// its libraries over the built-in ones. Written on every lookup that lacks it, so toolchains
/// installed before this get it too.
fn usable_mingw_bin(dir: &Path) -> Option<PathBuf> {
    let bin = mingw_bin_in(dir)?;
    if dir.to_string_lossy().contains(char::is_whitespace) {
        let gcc_version = MINGW_VERSION.split('-').next().unwrap_or_default();
        let lib = dir.join("mingw64").join("lib").join("gcc").join("x86_64-w64-mingw32").join(gcc_version);
        let specs = lib.join("specs");
        if lib.is_dir() && std::fs::read_to_string(&specs).ok().as_deref() != Some(SPECS) {
            if let Err(e) = std::fs::write(&specs, SPECS) {
                tracing::warn!("{}: {e}", specs.display());
            }
        }
    }
    Some(bin)
}

/// EnvKit's MinGW-w64, if installed (Windows).
pub fn mingw_bin(data: &DataDir) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    usable_mingw_bin(&mingw_dir(data))
}

/// One install at a time: every install in this process works in the same `.mingw-<pid>` folder,
/// so a second one (Tools → Build tools while a Laravel for Rust create or a site terminal was
/// already installing them) emptied it under the first ("…\.mingw-10412\winlibs-….zip: The
/// system cannot find the path specified. (os error 3)").
static INSTALLING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Downloads (checksum checked) and extracts the toolchain into `<data>/tools/mingw`, replacing
/// an earlier, incomplete one only once the new one is complete. An install that waited for
/// another one returns what that one installed. `say` gets the progress lines.
pub fn install_mingw(data: &DataDir, fetch: &dyn Fetch, say: &dyn Fn(&str, Option<f64>)) -> Result<PathBuf, String> {
    let art = mingw_artifact(std::env::consts::ARCH).ok_or("The build tools are available for 64-bit Intel/AMD Windows only.")?;
    install_artifact(&art, data, fetch, say)
}

fn install_artifact(art: &Artifact, data: &DataDir, fetch: &dyn Fetch, say: &dyn Fn(&str, Option<f64>)) -> Result<PathBuf, String> {
    let _one = match INSTALLING.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            say("Waiting for the build tools install already running…", None);
            INSTALLING.lock().unwrap_or_else(|p| p.into_inner())
        }
    };
    if let Some(bin) = usable_mingw_bin(&mingw_dir(data)) {
        say("Build tools installed", Some(100.0));
        return Ok(bin);
    }
    let tools = data.root().join("tools");
    let work = tools.join(format!(".mingw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let result = (|| {
        let archive = work.join(MINGW_ASSET);
        let report = |m: &str, p: Option<f64>| say(m, p);
        say(&format!("Downloading the build tools (MinGW-w64, GCC 16.2, about {MINGW_DOWNLOAD_MB} MB)…"), Some(0.0));
        crate::services::installer::download_verified_with(art, fetch, &archive, &report)?;
        say(&format!("Extracting the build tools (about {} GB)…", MINGW_DISK_MB as f64 / 1000.0), Some(75.0));
        let out = work.join("x");
        crate::services::installer::extract(art, &archive, &out)?;
        let _ = std::fs::remove_file(&archive);
        mingw_bin_in(&out).ok_or("the archive has no mingw64\\bin with gcc and dlltool")?;
        let dest = mingw_dir(data);
        if dest.exists() {
            std::fs::remove_dir_all(&dest).map_err(|e| format!("Couldn't replace {} ({e}); close programs using it and try again.", dest.display()))?;
        }
        std::fs::rename(&out, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        usable_mingw_bin(&dest).ok_or_else(|| "the build tools didn't install completely".to_string())
    })();
    let _ = std::fs::remove_dir_all(&work);
    let bin = result?;
    say("Build tools installed", Some(100.0));
    Ok(bin)
}

/// A C compiler on PATH (macOS/Linux).
/// None when a folder that may hold one can't be looked into and no other has it.
pub fn system_cc() -> Option<bool> {
    cc_in(crate::base::user_path::dirs().into_iter().chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())))
}

fn cc_in(dirs: impl Iterator<Item = PathBuf>) -> Option<bool> {
    let mut answer = Some(false);
    for file in dirs.flat_map(|d| ["cc", "gcc", "clang"].map(|c| d.join(c))) {
        match std::fs::metadata(file) {
            Ok(m) if m.is_file() => return Some(true),
            Err(e) if !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => answer = None,
            _ => {}
        }
    }
    answer
}

/// Whether a command started in `cwd` with `path` as its PATH may find the program `name`: a
/// relative folder is relative to `cwd`, and a file without the execute permission is passed over.
/// A folder that can't be read counts as having it: only a program known to be missing is refused.
pub fn may_run(name: &str, path: &std::ffi::OsStr, cwd: &Path) -> bool {
    std::env::split_paths(path).any(|d| match std::fs::metadata(cwd.join(d).join(name)) {
        Ok(m) => m.is_file() && executable(&m),
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory),
    })
}

#[cfg(unix)]
fn executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    true
}

/// What a Linux user runs to get the programs `laravel new` calls, None when both are there.
/// EnvKit installs its own Git on Windows and macOS only, and both of those come with curl.
pub fn linux_cli_tools_missing(git: bool, curl: bool) -> Option<String> {
    let tools = match (git, curl) {
        (true, true) => return None,
        (false, true) => "git",
        (true, false) => "curl",
        (false, false) => "git curl",
    };
    Some(format!("{} {} Install with `sudo apt install {tools}` (Debian/Ubuntu), `sudo dnf install {tools}` (Fedora) or `sudo pacman -S {tools}` (Arch), then try again.", tools.replace(' ', " and "), LINUX_CLI_TOOLS))
}

/// The fixed part of [`linux_cli_tools_missing`], which the error report recognises.
pub const LINUX_CLI_TOOLS: &str = "not found: the Laravel CLI needs git and curl to create an app.";

/// macOS: Apple's Command Line Tools (`xcode-select -p` names a folder). None when it could not
/// be asked or didn't answer in time: that is no proof that they are missing.
pub fn xcode_clt() -> Option<bool> {
    let mut cmd = crate::base::process::std_command("xcode-select");
    cmd.arg("-p");
    let out = crate::base::process::output_within(cmd, std::time::Duration::from_secs(10)).ok()?;
    Some(out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// Only tools known to be missing are asked for: Apple's installer never opens on a guess.
pub fn may_build(tools: Option<bool>) -> bool {
    tools != Some(false)
}

/// The C compiler and linker the system provides are there (macOS/Linux), None when the check had
/// no answer. On Windows they are part of what makes a toolchain usable (laravel_rust.rs,
/// `host_usable`), so there is nothing to add.
pub fn system_tools() -> Option<bool> {
    if cfg!(windows) {
        Some(true)
    } else if cfg!(target_os = "macos") {
        xcode_clt()
    } else {
        system_cc()
    }
}

/// The step's line once the setup goes on: "ready" only when the check said so.
pub fn checked_line(name: &str, tools: Option<bool>) -> String {
    match tools {
        Some(true) => format!("{name} ready"),
        _ => format!("Couldn't check the {name}, going on without an answer"),
    }
}

/// What a macOS user does once Apple's installer has opened.
pub const XCODE_HINT: &str = "Rust on macOS needs Apple's Command Line Tools. Apple's installer has opened: click Install, wait for it to finish, then click Retry.";

/// What a Linux user runs to get a C compiler.
pub const LINUX_HINT: &str = "Laravel for Rust needs a C compiler. Install it with `sudo apt install build-essential` (Debian/Ubuntu), `sudo dnf install gcc` (Fedora) or `sudo pacman -S base-devel` (Arch), then try again.";

/// Tools → Build tools and the Laravel (Rust) dialog: what this system uses and whether it is there.
pub fn status(data: &DataDir) -> Value {
    if cfg!(windows) {
        let installed = mingw_bin(data).is_some();
        json!({
            "kind": "mingw", "installed": installed, "installable": mingw_artifact(std::env::consts::ARCH).is_some(),
            "version": MINGW_VERSION, "label": "MinGW-w64 (GCC 16.2)", "downloadMb": MINGW_DOWNLOAD_MB, "diskMb": MINGW_DISK_MB,
            "license": "GPLv3 with the GCC Runtime Library Exception; mingw-w64 runtime ZPL 2.1", "source": MINGW_SOURCE,
            "dir": mingw_dir(data),
        })
    } else if cfg!(target_os = "macos") {
        xcode_status(xcode_clt())
    } else {
        json!({ "kind": "cc", "installed": system_cc(), "installable": false, "label": "gcc / cc", "hint": LINUX_HINT })
    }
}

/// [`status`] on macOS. `installed` is null while unknown, so no window promises Apple's installer.
fn xcode_status(tools: Option<bool>) -> Value {
    json!({ "kind": "xcode", "installed": tools, "installable": true, "label": "Command Line Tools for Xcode" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mingw_archive_is_pinned_and_mirrored_first() {
        let a = mingw_artifact("x86_64").unwrap();
        assert_eq!(a.mirror, "https://github.com/Env-Kit/envkit-releases/releases/download/services/winlibs-x86_64-posix-seh-gcc-16.2.0-mingw-w64msvcrt-14.0.0-r2.zip");
        assert_eq!(a.urls.len(), 1);
        assert!(a.urls[0].starts_with("https://github.com/brechtsanders/winlibs_mingw/releases/download/16.2.0posix-14.0.0-msvcrt-r2/"));
        assert_eq!(a.sha256.len(), 64);
        assert!(a.sha256.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(a.format, Format::Zip);
        // MSVCRT, the C runtime Rust's windows-gnu target links against (not UCRT).
        assert!(a.mirror.contains("msvcrt") && !a.mirror.contains("ucrt"));
        assert!(mingw_artifact("aarch64").is_none());
    }

    #[test]
    fn a_check_without_an_answer_does_not_make_the_tools_missing() {
        assert!(may_build(Some(true)));
        assert!(may_build(None), "xcode-select hung: Apple's installer stays closed");
        assert!(!may_build(Some(false)));
        assert_eq!(checked_line("Command Line Tools", Some(true)), "Command Line Tools ready");
        assert_eq!(checked_line("Command Line Tools", None), "Couldn't check the Command Line Tools, going on without an answer");
        assert_eq!(xcode_status(None)["installed"], Value::Null, "neither installed nor missing");
        assert_eq!(xcode_status(Some(false))["installed"], json!(false));
        assert_eq!(xcode_status(Some(true))["installed"], json!(true));
    }

    #[test]
    fn linux_names_the_missing_programs_of_the_laravel_cli() {
        assert_eq!(linux_cli_tools_missing(true, true), None);
        for (git, curl, start, install) in [(false, true, "git not found: ", "apt install git`"), (true, false, "curl not found: ", "apt install curl`"), (false, false, "git and curl not found: ", "apt install git curl`")] {
            let said = linux_cli_tools_missing(git, curl).unwrap();
            assert!(said.starts_with(start) && said.contains(install), "{said}");
        }
    }

    #[test]
    fn curl_is_looked_up_from_the_projects_folder_and_must_be_executable() {
        let t = tempfile::tempdir().unwrap();
        let (projects, other) = (t.path().join("projects"), t.path().join("other"));
        std::fs::create_dir_all(projects.join("bin")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let curl = projects.join("bin").join("curl");
        std::fs::write(&curl, b"x").unwrap();
        let bin = projects.join("bin");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!may_run("curl", bin.as_os_str(), &other));
            std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(may_run("curl", bin.as_os_str(), &other));
        assert!(may_run("curl", "bin".as_ref(), &projects));
        assert!(!may_run("curl", "bin".as_ref(), &other));
    }

    /// A probe that fails for another reason than "not there" is no proof that curl is missing.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_looked_into_does_not_make_curl_missing() {
        let t = tempfile::tempdir().unwrap();
        // A link to itself: ELOOP, for root too.
        let looped = t.path().join("bin");
        std::os::unix::fs::symlink(&looped, &looped).unwrap();
        assert!(may_run("curl", looped.as_os_str(), t.path()));
        assert!(!may_run("curl", t.path().join("none").as_os_str(), t.path()));
    }

    #[test]
    fn a_c_compiler_is_missing_only_when_every_folder_answered() {
        let t = tempfile::tempdir().unwrap();
        let (empty, bin) = (t.path().join("empty"), t.path().join("bin"));
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("gcc"), b"x").unwrap();
        let gone = t.path().join("gone");
        assert_eq!(cc_in([empty.clone(), gone].into_iter()), Some(false));
        assert_eq!(cc_in([empty.clone(), bin.clone()].into_iter()), Some(true));
        #[cfg(unix)]
        {
            // A link to itself: ELOOP, for root too.
            let looped = t.path().join("looped");
            std::os::unix::fs::symlink(&looped, &looped).unwrap();
            assert_eq!(cc_in([looped.clone(), empty].into_iter()), None);
            assert_eq!(cc_in([looped, bin].into_iter()), Some(true));
        }
    }

    #[test]
    fn a_toolchain_needs_gcc_dlltool_and_ar() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(mingw_bin_in(t.path()), None);
        let bin = t.path().join("mingw64").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for f in ["gcc.exe", "ar.exe"] {
            std::fs::write(bin.join(f), b"x").unwrap();
        }
        assert_eq!(mingw_bin_in(t.path()), None, "no dlltool: getrandom/windows-sys can't build");
        std::fs::write(bin.join("dlltool.exe"), b"x").unwrap();
        assert_eq!(mingw_bin_in(t.path()), Some(bin));
    }

    #[test]
    fn a_toolchain_under_a_path_with_spaces_gets_the_manifest_spec_that_links_there() {
        // A real message (createLaravelRust), a user folder with spaces:
        // ld.exe: cannot find Pro: No such file or directory
        // ld.exe: cannot find M7T/AppData/Local/envkit/tools/mingw/mingw64/bin/../lib/gcc/x86_64-w64-mingw32/16.2.0/../../../../x86_64-w64-mingw32/lib/../lib/default-manifest.o: No such file or directory
        let t = tempfile::tempdir().unwrap();
        let toolchain = |name: &str| {
            let dir = t.path().join(name).join("tools").join("mingw");
            let bin = dir.join("mingw64").join("bin");
            let lib = dir.join("mingw64/lib/gcc/x86_64-w64-mingw32/16.2.0");
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::create_dir_all(&lib).unwrap();
            for f in REQUIRED {
                std::fs::write(bin.join(format!("{f}.exe")), b"x").unwrap();
            }
            (dir, bin, lib.join("specs"))
        };
        let (dir, bin, specs) = toolchain("User Pro M7T");
        assert_eq!(usable_mingw_bin(&dir), Some(bin));
        let written = std::fs::read_to_string(&specs).unwrap();
        assert!(written.starts_with("*endfile:\n") && written.ends_with("crtend.o%s\n\n"), "{written}");
        assert!(written.contains("%{!shared:default-manifest.o%s}") && !written.contains("if-exists"), "{written}");

        // A half-written one is repaired; without spaces GCC's own specs stay in charge.
        std::fs::write(&specs, "*endfile:").unwrap();
        usable_mingw_bin(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&specs).unwrap(), SPECS);
        if !t.path().to_string_lossy().contains(char::is_whitespace) {
            let (dir, bin, specs) = toolchain("User");
            assert_eq!(usable_mingw_bin(&dir), Some(bin));
            assert!(!specs.exists());
        }
    }

    /// Serves a zip with a complete `mingw64/bin`, slowly, so a second install starts meanwhile.
    struct SlowZip {
        body: Vec<u8>,
        started: std::sync::mpsc::SyncSender<()>,
        fetches: std::sync::atomic::AtomicUsize,
    }

    impl Fetch for SlowZip {
        fn fetch(&self, _url: &str, out: &mut dyn std::io::Write) -> Result<u64, String> {
            self.fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = self.started.try_send(());
            std::thread::sleep(std::time::Duration::from_millis(400));
            out.write_all(&self.body).map_err(|e| e.to_string())?;
            Ok(self.body.len() as u64)
        }
    }

    fn toolchain_zip() -> Vec<u8> {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for t in REQUIRED {
            z.start_file(format!("mingw64/bin/{t}.exe"), zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b"x").unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn a_second_install_waits_for_the_first_instead_of_emptying_its_folder() {
        // "Error occurred in handler for 'envkit:buildTools:install':
        // Error: C:\ProgramData\envkit\tools\.mingw-10412\winlibs-x86_64-posix-seh-gcc-16.2.0-mingw-w64msvcrt-14.0.0-r2.zip:
        // The system cannot find the path specified. (os error 3)"
        use sha2::Digest;
        let body = toolchain_zip();
        let mut art = mingw_artifact("x86_64").unwrap();
        art.sha256 = sha2::Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().to_path_buf());
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        let fetch = SlowZip { body, started: tx, fetches: 0.into() };
        let said = std::sync::Mutex::new(Vec::<String>::new());
        let say = |m: &str, _: Option<f64>| said.lock().unwrap().push(m.to_string());
        let (a, b) = std::thread::scope(|s| {
            let first = s.spawn(|| install_artifact(&art, &data, &fetch, &say));
            rx.recv().unwrap();
            let second = s.spawn(|| install_artifact(&art, &data, &fetch, &say));
            (first.join().unwrap(), second.join().unwrap())
        });
        let want = mingw_dir(&data).join("mingw64").join("bin");
        assert_eq!(a, Ok(want.clone()));
        assert_eq!(b, Ok(want), "the second install returns what the first installed");
        assert_eq!(fetch.fetches.load(std::sync::atomic::Ordering::SeqCst), 1, "downloaded once");
        assert!(said.lock().unwrap().iter().any(|m| m.starts_with("Waiting for the build tools install")));
    }

    #[test]
    fn status_names_this_systems_tools() {
        let t = tempfile::tempdir().unwrap();
        let s = status(&DataDir::new(t.path().to_path_buf()));
        let want = if cfg!(windows) { "mingw" } else if cfg!(target_os = "macos") { "xcode" } else { "cc" };
        assert_eq!(s["kind"], want);
        if cfg!(windows) {
            assert_eq!(s["installed"], false);
            assert_eq!(s["downloadMb"], MINGW_DOWNLOAD_MB);
        }
    }
}
