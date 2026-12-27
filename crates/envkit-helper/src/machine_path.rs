//! The system (machine) `Path` entries the classic EnvKit left behind.
//!
//! The classic Electron app ran elevated and could write its folders to the SYSTEM Path
//! (Settings → Environment Path → "System PATH", and the cross-scope cleanup of
//! windows-env.ts syncWindowsUserPath). This build writes only the user Path. Windows puts the
//! system Path before the user Path, so an old `…\services\php\8.5.12` there keeps winning over
//! whatever PHP the user picks now, and only an administrator can take it out.
//!
//! Ownership follows the classic rule (windows-env.ts isEnvkitOwnedPath / keptPathEntries),
//! narrowed to EnvKit's own subfolders:
//! - under an EnvKit data folder: only `services\<…>`, `tools\<…>`, `bin` and `python[\…]`
//!   (what collect-env-paths put on PATH), never the data folder itself or anything else in it
//!   (`sites`, `backups`, a project the user keeps there);
//! - under an EnvKit install folder (named `EnvKit`): anything (nothing else lives there);
//! - anywhere: an `envkit` / `stacklet` folder directly followed by `services` or `tools` and at
//!   least one more folder (an old install or a moved data folder).
//!
//! An entry with `.` or `..` in it, an unexpanded `%VAR%`, or a relative path is never owned.
//!
//! The pure rules work on every OS (tests); the registry and the broadcast are Windows only.
//! The elevated helper (`machine-path-remove`) re-checks every entry it is asked to remove
//! against these rules and removes only those exact entries.

use std::path::Path;

use crate::HelperError;

type Result<T> = std::result::Result<T, HelperError>;

/// Where Windows keeps the system environment (HKLM).
pub const MACHINE_ENV_KEY: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const BRANDS: [&str; 2] = ["envkit", "stacklet"];
/// More than any real PATH has; a request beyond it is not EnvKit's.
pub const MAX_ENTRIES: usize = 256;

/// `%NAME%` expanded with `lookup`; an unknown name stays as written (so the entry is then not
/// owned: it can't be told where it points).
pub fn expand_vars(s: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => {
                let name = &after[..j];
                match lookup(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The comparable form of a PATH entry or folder: expanded, unquoted, `\` separators, no empty
/// or trailing separators, lower case. None when it is not an absolute Windows path, still holds
/// a `%`, or has a `.`/`..` folder or one ending in a dot or space (Windows would strip those, so
/// the text would not say where it really points).
pub fn canon(entry: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let e = expand_vars(entry.trim().trim_matches('"').trim(), lookup);
    if e.is_empty() || e.contains('%') || e.chars().any(|c| (c as u32) < 0x20 || c == ';') {
        return None;
    }
    let s = e.replace('/', "\\");
    let unc = s.starts_with("\\\\");
    let parts: Vec<&str> = s.split('\\').filter(|p| !p.is_empty()).collect();
    let first = parts.first()?;
    let drive = first.len() == 2 && first.as_bytes()[0].is_ascii_alphabetic() && first.as_bytes()[1] == b':';
    if !(unc || drive) || (unc && parts.len() < 2) {
        return None;
    }
    if parts.iter().skip(1).any(|p| *p == "." || *p == ".." || p.ends_with('.') || p.ends_with(' ') || p.contains(':')) {
        return None;
    }
    let body = parts.join("\\").to_lowercase();
    Some(if unc { format!("\\\\{body}") } else { body })
}

/// The EnvKit folders PATH entries are judged against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Owners {
    data_roots: Vec<String>,
    install_dirs: Vec<String>,
}

fn no_vars(_: &str) -> Option<String> {
    None
}

impl Owners {
    /// Folders that don't make an absolute path, and a drive or share root, are left out: a root
    /// of `C:\` would make every `C:\tools\…` EnvKit's.
    pub fn new(data_roots: &[&Path], install_dirs: &[&Path]) -> Self {
        let keep = |dirs: &[&Path]| -> Vec<String> {
            let mut out: Vec<String> = vec![];
            for d in dirs {
                if let Some(c) = canon(&d.to_string_lossy(), &no_vars) {
                    let depth = c.trim_start_matches('\\').split('\\').count();
                    let min = if c.starts_with("\\\\") { 3 } else { 2 };
                    if depth >= min && !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
            out
        };
        Owners { data_roots: keep(data_roots), install_dirs: keep(install_dirs) }
    }

    pub fn data_roots(&self) -> &[String] {
        &self.data_roots
    }

    pub fn install_dirs(&self) -> &[String] {
        &self.install_dirs
    }

    /// Whether `entry` (as written in the Path value) is one of EnvKit's own folders.
    pub fn owns(&self, entry: &str, lookup: &dyn Fn(&str) -> Option<String>) -> bool {
        let Some(c) = canon(entry, lookup) else { return false };
        let below = |root: &str| c.strip_prefix(root).and_then(|r| r.strip_prefix('\\')).map(|r| r.split('\\').collect::<Vec<_>>());
        for root in &self.data_roots {
            if let Some(rel) = below(root) {
                let ok = match rel.first().copied() {
                    Some("services" | "tools") => rel.len() >= 2,
                    Some("bin") => rel.len() == 1,
                    Some("python") => true,
                    _ => false,
                };
                if ok {
                    return true;
                }
            }
        }
        if self.install_dirs.iter().any(|d| c == *d || below(d).is_some()) {
            return true;
        }
        let parts: Vec<&str> = c.trim_start_matches('\\').split('\\').collect();
        parts.windows(3).any(|w| BRANDS.contains(&w[0]) && (w[1] == "services" || w[1] == "tools") && !w[2].is_empty())
    }
}

/// The entries of a raw Path value EnvKit owns, as written (trimmed), each once.
pub fn owned_entries(raw: &str, owners: &Owners, lookup: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for seg in raw.split(';') {
        let s = seg.trim();
        if !s.is_empty() && owners.owns(s, lookup) && !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    }
    out
}

/// `raw` without the segments equal (trimmed) to one of `entries`; every other segment is kept
/// exactly as written, in order. Also which of `entries` were there.
pub fn without_entries(raw: &str, entries: &[String]) -> (String, Vec<String>) {
    let wanted = |s: &str| entries.iter().any(|e| e.trim() == s.trim());
    let kept: Vec<&str> = raw.split(';').filter(|s| s.trim().is_empty() || !wanted(s)).collect();
    let removed: Vec<String> = entries.iter().filter(|e| raw.split(';').any(|s| s.trim() == e.trim())).cloned().collect();
    (kept.join(";"), removed)
}

/// The checks the elevated verb makes before it changes anything: a sane request, every entry
/// EnvKit's. One entry that isn't refuses the whole request.
pub fn validate_request(entries: &[String], owners: &Owners, lookup: &dyn Fn(&str) -> Option<String>) -> Result<()> {
    if entries.is_empty() {
        return Err(HelperError::Invalid("no PATH entry to remove".into()));
    }
    if entries.len() > MAX_ENTRIES {
        return Err(HelperError::Invalid("too many PATH entries".into()));
    }
    for e in entries {
        if e.trim().is_empty() || e.contains(';') || e.chars().any(|c| (c as u32) < 0x20) {
            return Err(HelperError::Invalid(format!("{e:?} is not a single PATH entry")));
        }
        if !owners.owns(e, lookup) {
            return Err(HelperError::Invalid(format!("{e} is not an EnvKit folder; nothing was changed")));
        }
    }
    Ok(())
}

/// What removing `entries` from `raw` gives: the new value and the entries that were there.
/// Refuses (nothing written) when the request fails [`validate_request`] or when the Path would
/// be left empty.
pub fn plan_removal(raw: &str, entries: &[String], owners: &Owners, lookup: &dyn Fn(&str) -> Option<String>) -> Result<Option<(String, Vec<String>)>> {
    validate_request(entries, owners, lookup)?;
    let (next, removed) = without_entries(raw, entries);
    if removed.is_empty() {
        return Ok(None);
    }
    if next.split(';').all(|s| s.trim().is_empty()) {
        return Err(HelperError::Invalid("that would leave the system Path empty; nothing was changed".into()));
    }
    Ok(Some((next, removed)))
}

/// A folder the caller names as an EnvKit data folder, checked as administrator: absolute, not a
/// drive root, not inside Windows, and either named `envkit`/`stacklet` (a default one, maybe
/// gone by now) or holding EnvKit's data (`config.toml`, `services`, `certs` or `sites.json`).
pub fn accept_data_root(p: &Path, system_root: Option<&Path>) -> bool {
    if !p.is_absolute() || p.parent().is_none() || under_system(p, system_root) {
        return false;
    }
    let named = p.file_name().is_some_and(|n| BRANDS.contains(&n.to_string_lossy().to_lowercase().as_str()));
    named || ["config.toml", "services", "certs", "sites.json"].iter().any(|m| p.join(m).exists())
}

/// A folder the caller names as an EnvKit install folder: absolute, named `EnvKit`, not inside
/// Windows, and either gone or holding an EnvKit program.
pub fn accept_install_dir(p: &Path, system_root: Option<&Path>) -> bool {
    if !p.is_absolute() || p.parent().is_none() || under_system(p, system_root) {
        return false;
    }
    let named = p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("envkit"));
    named && (!p.exists() || ["EnvKit.exe", "envkitd.exe", "envkit-helper.exe"].iter().any(|f| p.join(f).is_file()))
}

fn under_system(p: &Path, system_root: Option<&Path>) -> bool {
    let Some(sys) = system_root else { return false };
    if p.starts_with(sys) {
        return true;
    }
    let Some(s) = canon(&sys.to_string_lossy(), &no_vars) else { return false };
    canon(&p.to_string_lossy(), &no_vars).is_some_and(|c| c == s || c.starts_with(&format!("{s}\\")))
}

/// `machine-path-remove` arguments: `[--root <dir>]... [--install-dir <dir>]... --entry <entry>...`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RemoveArgs {
    pub roots: Vec<String>,
    pub install_dirs: Vec<String>,
    pub entries: Vec<String>,
}

impl RemoveArgs {
    pub fn parse(args: &[String]) -> Result<Self> {
        let mut out = RemoveArgs::default();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let list = match a.as_str() {
                "--root" => &mut out.roots,
                "--install-dir" => &mut out.install_dirs,
                "--entry" => &mut out.entries,
                other => return Err(HelperError::Invalid(format!("unexpected argument {other:?}"))),
            };
            list.push(it.next().ok_or_else(|| HelperError::Invalid(format!("{a} needs a value")))?.clone());
        }
        if out.entries.is_empty() {
            return Err(HelperError::Invalid("machine-path-remove needs at least one --entry".into()));
        }
        if out.roots.len() + out.install_dirs.len() > 32 {
            return Err(HelperError::Invalid("too many folders".into()));
        }
        Ok(out)
    }

    /// The folders that pass [`accept_data_root`] / [`accept_install_dir`]; the others are
    /// dropped (an entry under one of them is then refused).
    pub fn owners(&self, system_root: Option<&Path>) -> Owners {
        let roots: Vec<&Path> = self.roots.iter().map(Path::new).filter(|p| accept_data_root(p, system_root)).collect();
        let installs: Vec<&Path> = self.install_dirs.iter().map(Path::new).filter(|p| accept_install_dir(p, system_root)).collect();
        Owners::new(&roots, &installs)
    }
}

#[cfg(windows)]
pub use reg::*;

#[cfg(windows)]
mod reg {
    use super::*;
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ,
    };

    /// Which registry value holds the Path: the real one is [`RegTarget::machine_path`]; tests use
    /// a scratch value under HKCU.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct RegTarget {
        pub machine: bool,
        pub subkey: String,
        pub value: String,
    }

    impl RegTarget {
        pub fn machine_path() -> Self {
            RegTarget { machine: true, subkey: MACHINE_ENV_KEY.into(), value: "Path".into() }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: a key this module opened.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn open(t: &RegTarget, access: u32) -> Result<Option<Key>> {
        let root = if t.machine { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
        let sub = wide(&t.subkey);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: valid wide string, out pointer to a local.
        let rc = unsafe { RegOpenKeyExW(root, sub.as_ptr(), 0, access, &mut key) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != 0 {
            return Err(HelperError::Command(format!("could not open {}: error {rc}", t.subkey)));
        }
        Ok(Some(Key(key)))
    }

    /// The value as stored (a `REG_EXPAND_SZ` is NOT expanded) and whether it is expandable.
    /// None when the key or the value is missing.
    pub fn read_path(t: &RegTarget) -> Result<Option<(String, bool)>> {
        let Some(key) = open(t, KEY_QUERY_VALUE)? else { return Ok(None) };
        let name = wide(&t.value);
        let mut ty = 0u32;
        let mut len = 0u32;
        // SAFETY: size query with a null buffer.
        let rc = unsafe { RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut ty, std::ptr::null_mut(), &mut len) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != 0 {
            return Err(HelperError::Command(format!("could not read {}: error {rc}", t.value)));
        }
        if ty != REG_SZ && ty != REG_EXPAND_SZ {
            return Err(HelperError::Command(format!("{} is not a text value (type {ty})", t.value)));
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2) + 1];
        let mut len2 = (buf.len() * 2) as u32;
        // SAFETY: the buffer is len2 bytes long.
        let rc = unsafe { RegQueryValueExW(key.0, name.as_ptr(), std::ptr::null(), &mut ty, buf.as_mut_ptr().cast(), &mut len2) };
        if rc != 0 {
            return Err(HelperError::Command(format!("could not read {}: error {rc}", t.value)));
        }
        let n = (len2 as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        Ok(Some((s.trim_end_matches('\0').to_string(), ty == REG_EXPAND_SZ)))
    }

    /// Writes the value back with the type it had.
    pub fn write_path(t: &RegTarget, value: &str, expandable: bool) -> Result<()> {
        let key = open(t, KEY_SET_VALUE)?.ok_or_else(|| HelperError::Command(format!("{} is missing", t.subkey)))?;
        let name = wide(&t.value);
        let data = wide(value);
        let ty = if expandable { REG_EXPAND_SZ } else { REG_SZ };
        // SAFETY: data is a NUL-terminated wide string of data.len() * 2 bytes.
        let rc = unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, ty, data.as_ptr().cast(), (data.len() * 2) as u32) };
        if rc != 0 {
            return Err(HelperError::Command(format!("could not write {}: error {rc}", t.value)));
        }
        Ok(())
    }

    /// WM_SETTINGCHANGE "Environment" to every top-level window (Explorer re-reads the Path, so
    /// new terminals get it).
    pub fn broadcast_environment() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};
        let env = wide("Environment");
        let mut result = 0usize;
        // SAFETY: a broadcast with a NUL-terminated string that outlives the (time-limited) call.
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, env.as_ptr() as isize, SMTO_ABORTIFHUNG, 5000, &mut result) };
    }

    /// The verb: removes exactly `entries` from the Path at `t` when every one of them is
    /// EnvKit's, keeping the value's type and every other entry as written. The entries removed.
    pub fn remove_entries(t: &RegTarget, entries: &[String], owners: &Owners, lookup: &dyn Fn(&str) -> Option<String>) -> Result<Vec<String>> {
        validate_request(entries, owners, lookup)?;
        let Some((raw, expandable)) = read_path(t)? else { return Ok(vec![]) };
        match plan_removal(&raw, entries, owners, lookup)? {
            None => Ok(vec![]),
            Some((next, removed)) => {
                write_path(t, &next, expandable)?;
                Ok(removed)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn env(name: &str) -> Option<String> {
        match name.to_ascii_lowercase().as_str() {
            "programdata" => Some(r"C:\ProgramData".into()),
            "localappdata" => Some(r"C:\Users\me\AppData\Local".into()),
            "systemroot" => Some(r"C:\Windows".into()),
            "envkit_root" => Some(r"D:\Apps\Files\EnvKit ProgramData".into()),
            _ => None,
        }
    }

    fn owners() -> Owners {
        let roots = [PathBuf::from(r"D:\Apps\Files\EnvKit ProgramData"), PathBuf::from(r"C:\ProgramData\envkit")];
        let installs = [PathBuf::from(r"C:\Program Files\EnvKit")];
        Owners::new(&roots.iter().map(PathBuf::as_path).collect::<Vec<_>>(), &installs.iter().map(PathBuf::as_path).collect::<Vec<_>>())
    }

    /// A user's system Path (EnvKit 1.0.x on Windows 11, names changed): the classic app's folders
    /// mixed in with Windows' own and other tools.
    const MIXED_PATH: &str = concat!(
        r"%SystemRoot%\system32;%SystemRoot%;%SystemRoot%\System32\Wbem;%SYSTEMROOT%\System32\WindowsPowerShell\v1.0\;",
        r"D:\Apps\Files\EnvKit ProgramData\services\nginx\1.28.0;",
        r"D:\Apps\Files\EnvKit ProgramData\bin;",
        r"D:\Apps\Files\EnvKit ProgramData\services\php\8.5.12;",
        r"d:\apps\files\envkit programdata\services\mysql\13.0.2\bin\;",
        r"D:\Apps\Files\EnvKit ProgramData\services\python\3.13.1;",
        r"D:\Apps\Files\EnvKit ProgramData\services\python\3.13.1\Scripts;",
        r"D:/Apps/Files/EnvKit ProgramData/tools/composer/;",
        r"%ENVKIT_ROOT%\tools\git\cmd;",
        r"D:\Apps\Files\EnvKit ProgramData\tools\gh\bin;",
        r"C:\Program Files\Git\cmd;",
        r"D:\Apps\Files\EnvKit ProgramData\sites\shop\vendor\bin;",
        r"D:\Apps\Files\EnvKit ProgramData;",
        r"D:\Apps\Files\EnvKit ProgramData\services\..\..\..\Windows;",
        r"C:\Program Files\nodejs\;",
        r"%ProgramData%\envkit\services\php\8.3.10;",
        r"C:\Users\me\AppData\Local\envkit\tools\composer;",
        r"C:\laragon\bin\php\php-8.2;",
        r"C:\tools\envkit;",
        r"C:\Users\me\envkit-notes\services;",
        r"%UNKNOWN%\envkit\services\x;",
        r"C:\Program Files\EnvKit\resources;",
        r";;"
    );

    #[test]
    fn classic_entries_are_found_and_nothing_else() {
        let got = owned_entries(MIXED_PATH, &owners(), &env);
        assert_eq!(
            got,
            vec![
                r"D:\Apps\Files\EnvKit ProgramData\services\nginx\1.28.0",
                r"D:\Apps\Files\EnvKit ProgramData\bin",
                r"D:\Apps\Files\EnvKit ProgramData\services\php\8.5.12",
                r"d:\apps\files\envkit programdata\services\mysql\13.0.2\bin\",
                r"D:\Apps\Files\EnvKit ProgramData\services\python\3.13.1",
                r"D:\Apps\Files\EnvKit ProgramData\services\python\3.13.1\Scripts",
                r"D:/Apps/Files/EnvKit ProgramData/tools/composer/",
                r"%ENVKIT_ROOT%\tools\git\cmd",
                r"D:\Apps\Files\EnvKit ProgramData\tools\gh\bin",
                r"%ProgramData%\envkit\services\php\8.3.10",
                r"C:\Users\me\AppData\Local\envkit\tools\composer",
                r"C:\Program Files\EnvKit\resources",
            ]
        );
    }

    #[test]
    fn not_envkits() {
        let o = owners();
        for e in [
            r"%SystemRoot%\system32",
            r"C:\Program Files\Git\cmd",
            // A project the user keeps inside the data folder, and the folder itself.
            r"D:\Apps\Files\EnvKit ProgramData\sites\shop\vendor\bin",
            r"D:\Apps\Files\EnvKit ProgramData",
            r"D:\Apps\Files\EnvKit ProgramData\services",
            r"D:\Apps\Files\EnvKit ProgramData\bin\more",
            // `..` escapes, trailing dots, a drive-relative path, an unknown variable.
            r"D:\Apps\Files\EnvKit ProgramData\services\..\..\..\Windows",
            r"D:\Apps\Files\EnvKit ProgramData\services\php\8.5.12\..\..\..\..\Windows",
            r"D:\Apps\Files\EnvKit ProgramData\services.\php",
            r"services\php\8.5.12",
            r"D:services\php",
            r"%UNKNOWN%\envkit\services\x",
            // A brand word without EnvKit's layout right after it.
            r"C:\tools\envkit",
            r"C:\Users\me\envkit-notes\services",
            r"C:\envkit\services",
            r"C:\laragon\bin\php\php-8.2",
            // A name that only starts like the root.
            r"D:\Apps\Files\EnvKit ProgramData2\services\php\8.5.12",
            r"C:\Program Files\EnvKitOther",
            "",
            "   ",
        ] {
            assert!(!o.owns(e, &env), "{e:?} must not be EnvKit's");
        }
    }

    #[test]
    fn case_slashes_quotes_and_trailing_separators() {
        let o = owners();
        for e in [
            r"D:\APPS\FILES\ENVKIT PROGRAMDATA\SERVICES\PHP\8.5.12",
            r"d:/apps/files/envkit programdata/services/php/8.5.12//",
            r#""D:\Apps\Files\EnvKit ProgramData\services\php\8.5.12""#,
            r"  D:\Apps\Files\EnvKit ProgramData\bin\  ",
            r"D:\Apps\\Files\EnvKit ProgramData\tools\git\cmd",
            r"%envkit_root%\services\php\8.5.12",
            r"%LOCALAPPDATA%\envkit\services\php\8.4.1",
            r"\\nas\share\stacklet\tools\composer",
            r"C:\Program Files\EnvKit",
        ] {
            assert!(o.owns(e, &env), "{e:?} is EnvKit's");
        }
    }

    #[test]
    fn a_drive_root_is_never_an_envkit_folder() {
        let o = Owners::new(&[Path::new("C:\\"), Path::new("D:"), Path::new(r"\\nas\share")], &[Path::new("C:\\")]);
        assert!(o.data_roots().is_empty() && o.install_dirs().is_empty());
        assert!(!o.owns(r"C:\tools\composer", &env));
        assert!(!o.owns(r"C:\bin", &env));
    }

    #[test]
    fn removal_keeps_every_other_entry_as_written() {
        let o = owners();
        let pick = vec![r"D:\Apps\Files\EnvKit ProgramData\services\php\8.5.12".to_string(), r"%ENVKIT_ROOT%\tools\git\cmd".to_string()];
        let (next, removed) = plan_removal(MIXED_PATH, &pick, &o, &env).unwrap().unwrap();
        assert_eq!(removed, pick);
        let expect = MIXED_PATH.replace(r"D:\Apps\Files\EnvKit ProgramData\services\php\8.5.12;", "").replace(r"%ENVKIT_ROOT%\tools\git\cmd;", "");
        assert_eq!(next, expect);
        assert!(next.starts_with(r"%SystemRoot%\system32;%SystemRoot%;"));
        assert!(next.contains(r"D:\Apps\Files\EnvKit ProgramData\sites\shop\vendor\bin"));
    }

    #[test]
    fn the_helper_refuses_anything_not_envkits() {
        let o = owners();
        for bad in [
            vec![r"C:\Program Files\Git\cmd".to_string()],
            vec![r"%SystemRoot%\system32".to_string()],
            // One bad entry refuses the lot.
            vec![r"D:\Apps\Files\EnvKit ProgramData\bin".to_string(), r"D:\Apps\Files\EnvKit ProgramData\sites\shop\vendor\bin".to_string()],
            vec![r"D:\Apps\Files\EnvKit ProgramData\services\..\..\..\Windows".to_string()],
            // Two entries smuggled in one.
            vec![r"D:\Apps\Files\EnvKit ProgramData\bin;C:\Windows".to_string()],
            vec![],
        ] {
            assert!(plan_removal(MIXED_PATH, &bad, &o, &env).is_err(), "{bad:?} must be refused");
        }
        // Nothing to judge by: everything refused unless the brand rule alone holds.
        let none = Owners::default();
        assert!(validate_request(&[r"D:\Apps\Files\EnvKit ProgramData\bin".into()], &none, &env).is_err());
        assert!(validate_request(&[r"C:\ProgramData\envkit\services\php\8.3".into()], &none, &env).is_ok());
    }

    #[test]
    fn removal_never_empties_the_path_and_is_a_no_op_when_gone() {
        let o = owners();
        let only = r"D:\Apps\Files\EnvKit ProgramData\bin";
        assert!(plan_removal(only, &[only.to_string()], &o, &env).is_err());
        assert_eq!(plan_removal(r"C:\Windows", &[only.to_string()], &o, &env).unwrap(), None);
    }

    #[test]
    fn helper_args_and_folder_checks() {
        let a = RemoveArgs::parse(&["--root", r"D:\x\EnvKit ProgramData", "--install-dir", r"C:\Program Files\EnvKit", "--entry", r"D:\x\EnvKit ProgramData\bin", "--entry", "--root"].map(String::from)).unwrap();
        assert_eq!(a.roots, vec![r"D:\x\EnvKit ProgramData"]);
        assert_eq!(a.entries, vec![r"D:\x\EnvKit ProgramData\bin", "--root"]);
        assert!(RemoveArgs::parse(&["--root".to_string(), "x".into()]).is_err());
        assert!(RemoveArgs::parse(&["--entry".to_string()]).is_err());
        assert!(RemoveArgs::parse(&["--bogus".to_string(), "x".into()]).is_err());

        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("My Data");
        std::fs::create_dir_all(&data).unwrap();
        // An arbitrary folder is not a data folder until it holds EnvKit's data.
        assert!(!accept_data_root(&data, None));
        std::fs::write(data.join("config.toml"), "").unwrap();
        assert!(accept_data_root(&data, None));
        assert!(!accept_data_root(&data, Some(tmp.path())), "inside Windows: never");
        // The default names are accepted even when gone (an uninstalled classic data folder).
        assert!(accept_data_root(&tmp.path().join("envkit"), None));
        assert!(!accept_data_root(Path::new("relative\\envkit"), None));
        // Install folders: named EnvKit, and gone or holding an EnvKit program.
        let inst = tmp.path().join("EnvKit");
        assert!(accept_install_dir(&inst, None));
        std::fs::create_dir_all(&inst).unwrap();
        assert!(!accept_install_dir(&inst, None));
        std::fs::write(inst.join("envkitd.exe"), "").unwrap();
        assert!(accept_install_dir(&inst, None));
        assert!(!accept_install_dir(&data, None));
    }

    #[test]
    fn expansion() {
        assert_eq!(expand_vars(r"%ProgramData%\envkit", &env), r"C:\ProgramData\envkit");
        assert_eq!(expand_vars("50%", &env), "50%");
        assert_eq!(expand_vars("%%x", &env), "%%x");
        assert_eq!(expand_vars("%nope%\\a", &env), "%nope%\\a");
    }
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test
mod reg_tests {
    //! Against a scratch value under HKCU, never the real system Path.
    use super::*;

    struct Scratch(String);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::process::Command::new("reg").args(["delete", &format!(r"HKCU\{}", self.0), "/f"]).output();
        }
    }

    fn scratch(raw: &str, expandable: bool) -> (Scratch, RegTarget) {
        let sub = format!(r"Software\EnvKitTest\machine-path-{}-{}", std::process::id(), expandable as u8);
        let ty = if expandable { "REG_EXPAND_SZ" } else { "REG_SZ" };
        let out = std::process::Command::new("reg").args(["add", &format!(r"HKCU\{sub}"), "/v", "Path", "/t", ty, "/d", raw, "/f"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        (Scratch(sub.clone()), RegTarget { machine: false, subkey: sub, value: "Path".into() })
    }

    #[test]
    fn removes_only_the_named_envkit_entries_and_keeps_the_type() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("EnvKit ProgramData");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), "").unwrap();
        let r = root.to_string_lossy().to_string();
        let raw = format!(r"%SystemRoot%\system32;{r}\services\php\8.5.12;C:\Program Files\Git\cmd;{r}\bin;{r}\sites\a\vendor\bin");
        for expandable in [true, false] {
            let (_g, t) = scratch(&raw, expandable);
            let args = RemoveArgs::parse(&["--root".into(), r.clone(), "--entry".into(), format!(r"{r}\services\php\8.5.12"), "--entry".into(), format!(r"{r}\bin")]).unwrap();
            let owners = args.owners(None);
            let lookup = |n: &str| std::env::var(n).ok();
            // A foreign entry in the request: refused, nothing written.
            let mut bad = args.entries.clone();
            bad.push(r"C:\Program Files\Git\cmd".into());
            assert!(remove_entries(&t, &bad, &owners, &lookup).is_err());
            assert_eq!(read_path(&t).unwrap().unwrap(), (raw.clone(), expandable));

            let removed = remove_entries(&t, &args.entries, &owners, &lookup).unwrap();
            assert_eq!(removed.len(), 2);
            let (after, ty) = read_path(&t).unwrap().unwrap();
            assert_eq!(ty, expandable);
            assert_eq!(after, format!(r"%SystemRoot%\system32;C:\Program Files\Git\cmd;{r}\sites\a\vendor\bin"));
            // Again: nothing left to remove.
            assert!(remove_entries(&t, &args.entries, &owners, &lookup).unwrap().is_empty());
        }
    }

    #[test]
    fn reads_the_real_system_path_without_changing_it() {
        let (raw, _) = read_path(&RegTarget::machine_path()).unwrap().expect("a system Path");
        assert!(raw.to_lowercase().contains("system32"));
    }
}
