//! Windows Smart App Control / application control and EnvKit's downloads
//! (Env-Kit/envkit-releases#136).
//!
//! Smart App Control (Windows 11) only runs programs and DLLs signed by a publisher Windows trusts
//! or known to Microsoft. A blocked program fails to start with os error 4551 ("An Application
//! Control policy has blocked this file."); a blocked DLL fails inside the program that loads it
//! (PHP: "Unable to load dynamic library ... (An Application Control policy has blocked this
//! file.)") and Code Integrity logs it. This module reads the state, finds the blocked file in a
//! message, lists unsigned files in the services folder, and builds the doctor's check.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// Windows' text for ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION (4551).
pub const BLOCKED_TEXT: &str = "an application control policy has blocked this file";

/// Windows' text for 4551 in the display languages seen so far, lowercased and cut before the
/// first non-ASCII letter (a message read with the wrong code page loses it: one report
/// has "bloque\u{fffd} este archivo"). English first.
const BLOCKED_TEXTS: &[&str] = &[
    BLOCKED_TEXT,
    // Spanish: "Una directiva de Control de aplicaciones bloqueó este archivo."
    "una directiva de control de aplicaciones bloque",
    // Russian: "Политика управления приложениями заблокировала этот файл." Without its first
    // letter: the lines are lowercased as ASCII only, so a capital П stays one.
    "олитика управления приложениями заблокировала этот файл",
];

/// This Windows' own text for 4551 in its display language, ASCII-lowercased: it covers the
/// languages `BLOCKED_TEXTS` has not seen yet. None off Windows.
fn windows_text() -> Option<&'static str> {
    static TEXT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        if !cfg!(windows) {
            return None;
        }
        let full = std::io::Error::from_raw_os_error(4551).to_string();
        let text = full.split(" (os error").next().unwrap_or_default().trim().trim_end_matches('.').to_ascii_lowercase();
        // Too short to be a sentence: it could match anything.
        (text.chars().count() > 10).then_some(text)
    })
    .as_deref()
}

/// Apache prints every byte outside ASCII as `\xHH`, so Windows' reason in another language is
/// unreadable ("\xcf\xee\xeb..."). The text those bytes stand for: UTF-8, or this PC's ANSI code
/// page, which is what Windows' messages come in. Unchanged without such bytes or when they do
/// not decode. For Apache's own output only: it doubles real backslashes, while in other
/// programs' text `C:\xdebug` is a path.
pub fn unescape_bytes(text: &str) -> std::borrow::Cow<'_, str> {
    // CP_ACP: the system's ANSI code page.
    unescape_bytes_in(text, 0)
}

fn unescape_bytes_in(text: &str, code_page: u32) -> std::borrow::Cow<'_, str> {
    // Text that already holds other letters is no longer in one code page.
    if !text.is_ascii() || !text.contains("\\x") {
        return text.into();
    }
    let b = text.as_bytes();
    let (mut out, mut i, mut found) = (Vec::with_capacity(b.len()), 0, false);
    while i < b.len() {
        if b[i] == b'\\' {
            // Apache writes a real backslash as two: `\\xce` is a path, not a byte.
            if b.get(i + 1) == Some(&b'\\') {
                out.extend_from_slice(b"\\\\");
                i += 2;
                continue;
            }
            let byte = (b.get(i + 1) == Some(&b'x')).then(|| text.get(i + 2..i + 4)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok()).filter(|v| *v >= 0x80);
            if let Some(v) = byte {
                out.push(v);
                found = true;
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    if !found {
        return text.into();
    }
    match String::from_utf8(out) {
        Ok(s) => s.into(),
        Err(e) => decode_code_page(e.as_bytes(), code_page).map(Into::into).unwrap_or_else(|| text.into()),
    }
}

#[cfg(windows)]
fn decode_code_page(bytes: &[u8], code_page: u32) -> Option<String> {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, MB_ERR_INVALID_CHARS};
    let len = i32::try_from(bytes.len()).ok()?;
    // Never more UTF-16 units than bytes in an ANSI code page.
    let mut wide = vec![0u16; bytes.len()];
    // SAFETY: both pointers are valid for the lengths passed with them.
    let n = unsafe { MultiByteToWideChar(code_page, MB_ERR_INVALID_CHARS, bytes.as_ptr(), len, wide.as_mut_ptr(), len) };
    let n = usize::try_from(n).ok().filter(|n| *n > 0)?;
    String::from_utf16(wide.get(..n)?).ok()
}

#[cfg(not(windows))]
fn decode_code_page(_: &[u8], _: u32) -> Option<String> {
    None
}

/// Where Windows' text for a block starts in an ASCII-lowercased line.
fn block_at(low: &str) -> Option<usize> {
    BLOCKED_TEXTS.iter().copied().chain(windows_text()).filter_map(|t| low.find(t)).min().or_else(|| low.find("os error 4551"))
}

/// Smart App Control's state (`VerifiedAndReputablePolicyState` under
/// HKLM\SYSTEM\CurrentControlSet\Control\CI\Policy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sac {
    Off,
    /// 1: enforcing.
    On,
    /// 2: evaluation mode. Windows watches the PC and may turn it on by itself.
    Evaluation,
}

/// `reg query` output → the state; None when the value is missing (not Windows 11).
pub fn parse_state(reg_output: &str) -> Option<Sac> {
    reg_output.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        if !it.next().is_some_and(|k| k.eq_ignore_ascii_case("VerifiedAndReputablePolicyState")) {
            return None;
        }
        let v = it.nth(1)?;
        let n = v.strip_prefix("0x").map(|h| u32::from_str_radix(h, 16).ok()).unwrap_or_else(|| v.parse().ok())?;
        Some(match n {
            1 => Sac::On,
            2 => Sac::Evaluation,
            _ => Sac::Off,
        })
    })
}

/// This PC's state (reads the registry; None off Windows or when the value is missing).
pub fn state() -> Option<Sac> {
    parse_state(&crate::services::status_warnings::read_policy())
}

/// The file Windows' application control blocked, from a message or log that carries Windows'
/// text for it: the module Apache could not load, or the last Windows path before that text on
/// its line.
pub fn blocked_file(text: &str) -> Option<String> {
    static PATH: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    let re = PATH.get_or_init(|| regex::Regex::new(r#"(?i)[a-z]:\\[^"'<>|\r\n]*?\.(?:dll|exe|pyd|node)\b"#).ok()).as_ref()?;
    for line in text.lines().rev() {
        // ASCII-only lowercasing keeps byte offsets valid on the original (to_lowercase can change lengths).
        let low = line.to_ascii_lowercase();
        let Some(at) = block_at(&low) else { continue };
        let before = &line[..at];
        // Apache: "Cannot load modules/mod_fcgid.so into server: <Windows' text>".
        if let Some((_, module)) = before.rsplit_once("Cannot load ") {
            if let Some((module, _)) = module.split_once(" into server") {
                return Some(module.to_string());
            }
        }
        if let Some(m) = re.find_iter(before).last() {
            let s = m.as_str();
            // The lazy match may start at an earlier path on the line ("(tried: C:\x\pdo (...),
            // C:\x\php_pdo.dll"): keep the last drive-rooted path.
            let start = s.rfind(":\\").map(|i| i.saturating_sub(1)).unwrap_or(0);
            return Some(s[start..].to_string());
        }
    }
    None
}

/// Does `text` say Windows' application control blocked something?
pub fn mentions_block(text: &str) -> bool {
    block_at(&text.to_ascii_lowercase()).is_some()
}

/// What to do when a file was blocked, naming it.
pub fn hint(file: Option<&str>) -> String {
    let what = file.map(|f| format!("Windows blocked {f}")).unwrap_or_else(|| "Windows blocked a program or DLL".into());
    format!(
        "{what} (Smart App Control or an application control policy): it carries no signature Windows trusts. Turn off Smart App Control in Windows Security > App & browser control > Smart App Control settings, or ask your administrator to allow EnvKit's services folder."
    )
}

/// Does this PE file carry an embedded (Authenticode) signature? None when it is not a PE file.
/// Only the certificate table's presence is read, not its validity: a quick count for the doctor.
pub fn pe_has_signature(path: &Path) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut dos = [0u8; 64];
    f.read_exact(&mut dos).ok()?;
    if &dos[..2] != b"MZ" {
        return None;
    }
    let pe = u32::from_le_bytes(dos[60..64].try_into().ok()?) as u64;
    f.seek(SeekFrom::Start(pe)).ok()?;
    let mut head = [0u8; 24 + 2];
    f.read_exact(&mut head).ok()?;
    if &head[..4] != b"PE\0\0" {
        return None;
    }
    let magic = u16::from_le_bytes([head[24], head[25]]);
    // The data directories start 96 (PE32) / 112 (PE32+) bytes into the optional header; the
    // certificate table is entry 4.
    let dirs = match magic {
        0x10b => 96,
        0x20b => 112,
        _ => return None,
    };
    f.seek(SeekFrom::Start(pe + 24 + dirs + 4 * 8)).ok()?;
    let mut sec = [0u8; 8];
    f.read_exact(&mut sec).ok()?;
    let (off, size) = (u32::from_le_bytes(sec[..4].try_into().ok()?), u32::from_le_bytes(sec[4..].try_into().ok()?));
    Some(off != 0 && size != 0)
}

const PE_EXT: &[&str] = &["exe", "dll", "so", "pyd", "node"];

/// The PE files under `dir` with no embedded signature (sorted).
pub fn unsigned_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            let p = e.path();
            if t.is_dir() {
                stack.push(p);
            } else if t.is_file()
                && p.extension().and_then(|x| x.to_str()).is_some_and(|x| PE_EXT.iter().any(|e| x.eq_ignore_ascii_case(e)))
                && pe_has_signature(&p) == Some(false)
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// `<id> <version>` of the services that hold the unsigned files (`<services>/<id>/<version>/...`).
pub fn owners(services: &Path, files: &[PathBuf]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for f in files {
        let mut c = f.strip_prefix(services).ok().into_iter().flat_map(|r| r.components()).map(|c| c.as_os_str().to_string_lossy().into_owned());
        if let (Some(id), Some(v)) = (c.next(), c.next()) {
            if !out.iter().any(|(i, x)| *i == id && *x == v) {
                out.push((id, v));
            }
        }
    }
    out
}

/// Files under `data_root` that Code Integrity refused to load, newest first, from the text of
/// `wevtutil qe Microsoft-Windows-CodeIntegrity/Operational /f:text`: "... attempted to load
/// \Device\HarddiskVolume3\envkit\services\php\8.5.11\ext\php_pdo_mysql.dll that did not meet ...".
pub fn blocked_in_events(events: &str, data_root: &Path) -> Vec<String> {
    let root = data_root.display().to_string();
    // The device path has no drive letter: match on the rest (`\envkit\services\...`).
    let tail = root.get(2..).filter(|_| root.as_bytes().get(1) == Some(&b':')).unwrap_or(&root).to_ascii_lowercase();
    let mut out: Vec<String> = vec![];
    for line in events.lines() {
        let low = line.to_ascii_lowercase();
        let Some(i) = low.find("attempted to load ") else { continue };
        let rest = &line[i + "attempted to load ".len()..];
        let file = rest.split(" that did not meet").next().unwrap_or(rest).trim();
        // `\Device\HarddiskVolume<n>` then the path without its drive letter.
        let fl = file.to_ascii_lowercase();
        let Some(vol) = fl.strip_prefix(r"\device\harddiskvolume") else { continue };
        let at = file.len() - vol.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if tail.is_empty() || !fl[at..].starts_with(&tail) || !fl[at + tail.len()..].starts_with('\\') {
            continue;
        }
        let shown = format!("{}{}", root.get(..2).filter(|_| root.as_bytes().get(1) == Some(&b':')).unwrap_or(""), &file[at..]);
        if !out.contains(&shown) {
            out.push(shown);
        }
    }
    out
}

/// The recent Code Integrity events (Windows): the text `blocked_in_events` reads.
pub fn code_integrity_events() -> String {
    if !cfg!(windows) {
        return String::new();
    }
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let child = crate::base::process::std_command(root.join("System32").join("wevtutil.exe"))
        .args(["qe", "Microsoft-Windows-CodeIntegrity/Operational", "/q:*[System[(EventID=3033 or EventID=3034 or EventID=3076 or EventID=3077)]]", "/c:200", "/rd:true", "/f:text"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return String::new() };
    run_with_timeout(&mut child, std::time::Duration::from_secs(10))
}

/// Reads the child's stdout, killing it when it is still running after `limit`; what was read
/// until then is returned.
fn run_with_timeout(child: &mut std::process::Child, limit: std::time::Duration) -> String {
    use std::io::Read;
    let Some(mut out) = child.stdout.take() else { return String::new() };
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    let shared = buf.clone();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = out.read(&mut chunk) {
            if n == 0 {
                break;
            }
            if let Ok(mut b) = shared.lock() {
                b.extend_from_slice(&chunk[..n]);
            }
        }
        let _ = tx.send(vec![]);
    });
    if rx.recv_timeout(limit).is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    let got = buf.lock().map(|b| b.clone()).unwrap_or_default();
    String::from_utf8_lossy(&got).into_owned()
}

/// The doctor's check (Windows): None where Smart App Control does not exist. `signed_copy`
/// says whether a signed download exists for an installed `<id> <version>`.
pub fn doctor_check(state: Option<Sac>, blocked: &[String], unsigned: &[PathBuf], owners: &[(String, String)], signed_copy: &dyn Fn(&str, &str) -> bool) -> Option<Value> {
    use crate::sites::doctor::{check, with_fix};
    let state = state?;
    if state == Sac::Off {
        return Some(check("windows.smart_app_control", "ok", "Smart App Control is off."));
    }
    let mut msg = match state {
        Sac::On => "Smart App Control is on: Windows only runs programs and DLLs signed by a publisher it trusts.".to_string(),
        _ => "Smart App Control is in evaluation mode: Windows may turn it on by itself, and then it only runs programs and DLLs signed by a publisher it trusts.".to_string(),
    };
    if !blocked.is_empty() {
        let shown: Vec<&str> = blocked.iter().take(5).map(String::as_str).collect();
        msg.push_str(&format!(" Windows blocked: {}{}.", shown.join(", "), if blocked.len() > 5 { format!(" and {} more", blocked.len() - 5) } else { String::new() }));
    }
    if !unsigned.is_empty() {
        let names: Vec<String> = owners.iter().map(|(i, v)| format!("{i} {v}")).collect();
        msg.push_str(&format!(" {} file{} in EnvKit's services folder carry no signature ({}).", unsigned.len(), if unsigned.len() == 1 { "" } else { "s" }, names.join(", ")));
    }
    let again: Vec<String> = owners.iter().filter(|(i, v)| signed_copy(i, v)).map(|(i, v)| format!("{i} {v}")).collect();
    let mut fix = String::new();
    if !again.is_empty() {
        fix.push_str(&format!("reinstall {} (Services → the service → Versions) to get EnvKit's signed copy; ", again.join(", ")));
    }
    fix.push_str("turn off Smart App Control in Windows Security > App & browser control > Smart App Control settings, or ask your administrator to allow EnvKit's services folder");
    let status = if state == Sac::On && (!blocked.is_empty() || !unsigned.is_empty()) { "fail" } else if blocked.is_empty() && unsigned.is_empty() { "ok" } else { "warn" };
    if status == "ok" {
        return Some(check("windows.smart_app_control", "ok", msg));
    }
    Some(with_fix("windows.smart_app_control", status, msg, fix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_three_states() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Control\\CI\\Policy\r\n    VerifiedAndReputablePolicyState    REG_DWORD    0x1\r\n";
        assert_eq!(parse_state(out), Some(Sac::On));
        assert_eq!(parse_state(&out.replace("0x1", "0x2")), Some(Sac::Evaluation));
        assert_eq!(parse_state(&out.replace("0x1", "0x0")), Some(Sac::Off));
        assert_eq!(parse_state(""), None);
    }

    /// The issue's case: PHP's startup warning names two paths; the blocked one is the second.
    #[test]
    fn finds_the_blocked_file_in_php_and_spawn_messages() {
        let php = r"PHP Warning:  PHP Startup: Unable to load dynamic library 'pdo_mysql' (tried: C:\envkit\services\php\8.5.11\ext\pdo_mysql (The specified module could not be found), C:\envkit\services\php\8.5.11\ext\php_pdo_mysql.dll (An Application Control policy has blocked this file.)) in Unknown on line 0";
        assert_eq!(blocked_file(&format!("starting\n{php}\nother")).as_deref(), Some(r"C:\envkit\services\php\8.5.11\ext\php_pdo_mysql.dll"));
        assert!(mentions_block(php));
        let spawn = r"spawn C:\Program Files\EnvKit\services\nginx\1.30.7\nginx.exe: An Application Control policy has blocked this file. (os error 4551)";
        assert_eq!(blocked_file(spawn).as_deref(), Some(r"C:\Program Files\EnvKit\services\nginx\1.30.7\nginx.exe"));
        assert_eq!(blocked_file("bind() to 0.0.0.0:80 failed"), None);
        assert!(hint(Some("x.dll")).starts_with("Windows blocked x.dll (Smart App Control"));
    }

    /// pgAdmin's Python could not load _sqlite3,
    /// with Windows' text in Spanish and its "ó" lost to the code page.
    #[test]
    fn a_spanish_block_message_is_recognised() {
        let msg = "pgadmin exited with exit code: 1:   File \"~\\AppData\\Local\\envkit\\services\\pgadmin\\python\\Lib\\sqlite3\\__init__.py\", line 57, in <module> |     from sqlite3.dbapi2 import * |   File \"~\\AppData\\Local\\envkit\\services\\pgadmin\\python\\Lib\\sqlite3\\dbapi2.py\", line 27, in <module> |     from _sqlite3 import * | ImportError: DLL load failed while importing _sqlite3: Una directiva de Control de aplicaciones bloque\u{fffd} este archivo. (gave up after 5 crashes)";
        assert!(mentions_block(msg));
        assert!(mentions_block("Una directiva de Control de aplicaciones bloqueó este archivo."));
        let spawn = r"spawn C:\envkit\services\nginx\1.30.7\nginx.exe: Una directiva de Control de aplicaciones bloqueó este archivo. (os error 4551)";
        assert_eq!(blocked_file(spawn).as_deref(), Some(r"C:\envkit\services\nginx\1.30.7\nginx.exe"));
        assert!(!mentions_block("ImportError: DLL load failed while importing _sqlite3: The specified module could not be found."));
    }

    /// A real message of a Russian Windows: Apache escapes Windows' text.
    #[cfg(windows)]
    const RUSSIAN_APACHE: &str = r"Apache refused the new config: httpd.exe: Syntax error on line 150 of ~/AppData/Local/envkit/services/apache/2.4.68/Apache24/conf/httpd.conf: Cannot load modules/mod_fcgid.so into server: \xcf\xee\xeb\xe8\xf2\xe8\xea\xe0 \xf3\xef\xf0\xe0\xe2\xeb\xe5\xed\xe8\xff \xef\xf0\xe8\xeb\xee\xe6\xe5\xed\xe8\xff\xec\xe8 \xe7\xe0\xe1\xeb\xee\xea\xe8\xf0\xee\xe2\xe0\xeb\xe0 \xfd\xf2\xee\xf2 \xf4\xe0\xe9\xeb.";

    #[cfg(windows)]
    #[test]
    fn apache_s_escaped_bytes_become_the_text_windows_gave() {
        let shown = unescape_bytes_in(RUSSIAN_APACHE, 1251);
        assert!(shown.ends_with("Cannot load modules/mod_fcgid.so into server: Политика управления приложениями заблокировала этот файл."), "{shown}");
        assert!(mentions_block(&shown));
        assert_eq!(blocked_file(&shown).as_deref(), Some("modules/mod_fcgid.so"));
    }

    #[test]
    fn only_apache_s_byte_escapes_are_decoded() {
        // UTF-8 bytes read the same everywhere.
        assert_eq!(unescape_bytes(r"open \xc3\xa9.conf"), "open é.conf");
        // A real backslash (Apache doubles it), a short escape, an ASCII one, and other letters.
        for same in [r"C:\\xcf\\xee", r"C:\xampp\apache", r"a \x", r"a \x0a b", "é \\xc3\\xa9"] {
            assert_eq!(unescape_bytes(same), same);
        }
    }

    #[test]
    fn a_module_apache_could_not_load_for_another_reason_is_no_block() {
        assert!(!mentions_block("Cannot load modules/mod_fcgid.so into server: The specified module could not be found."));
        assert_eq!(
            blocked_file("httpd.exe: Syntax error on line 150 of C:/e/conf/httpd.conf: Cannot load modules/mod_fcgid.so into server: An Application Control policy has blocked this file.").as_deref(),
            Some("modules/mod_fcgid.so")
        );
    }

    #[test]
    fn code_integrity_events_name_files_in_the_data_folder() {
        let ev = "Description:\nCode Integrity determined that a process (\\Device\\HarddiskVolume3\\envkit\\services\\php\\8.5.11\\php.exe) attempted to load \\Device\\HarddiskVolume3\\envkit\\services\\php\\8.5.11\\ext\\php_pdo_mysql.dll that did not meet the Enterprise signing level requirements.\nCode Integrity determined that a process (\\Device\\HarddiskVolume3\\Windows\\x.exe) attempted to load \\Device\\HarddiskVolume3\\Other\\y.dll that did not meet the Enterprise signing level requirements.\n";
        assert_eq!(blocked_in_events(ev, Path::new(r"C:\envkit")), [r"C:\envkit\services\php\8.5.11\ext\php_pdo_mysql.dll"]);
        assert!(blocked_in_events(ev, Path::new(r"D:\elsewhere")).is_empty());
    }

    #[test]
    fn non_ascii_paths_do_not_panic() {
        // 'İ' lowercases to two chars, which shifted offsets taken from the lowercased copy.
        let line = r"İİİ C:\envkit\services\php\8.5.11\ext\php_İx.dll (An Application Control policy has blocked this file.)";
        assert_eq!(blocked_file(line).as_deref(), Some(r"C:\envkit\services\php\8.5.11\ext\php_İx.dll"));
        let ev = format!("{}\n", r"İİ attempted to load \Device\HarddiskVolume3\envkit\services\ü\İ.dll that did not meet the level.");
        let got = blocked_in_events(&ev, Path::new(r"C:\envkit"));
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].ends_with("İ.dll"));
        assert!(blocked_in_events(&ev, Path::new(r"C:\ünï")).is_empty());
    }

    #[test]
    fn a_hung_child_is_killed_after_the_limit() {
        let mut cmd = if cfg!(windows) { std::process::Command::new("powershell") } else { std::process::Command::new("sh") };
        if cfg!(windows) {
            cmd.args(["-NoProfile", "-Command", "Write-Output partial; Start-Sleep 30"]);
        } else {
            cmd.args(["-c", "echo partial; sleep 30"]);
        }
        let mut c = cmd.stdout(std::process::Stdio::piped()).spawn().unwrap();
        let t = std::time::Instant::now();
        let out = run_with_timeout(&mut c, std::time::Duration::from_secs(3));
        assert!(t.elapsed() < std::time::Duration::from_secs(15));
        assert!(out.contains("partial"), "{out:?}");
    }

    #[test]
    fn unsigned_scan_reads_the_certificate_table() {
        let d = tempfile::tempdir().unwrap();
        // A minimal PE32+ header: MZ, e_lfanew = 64, "PE\0\0", file header, optional magic 0x20b,
        // then the certificate table entry at 64 + 24 + 112 + 32.
        let mk = |signed: bool| {
            let mut b = vec![0u8; 512];
            b[..2].copy_from_slice(b"MZ");
            b[60..64].copy_from_slice(&64u32.to_le_bytes());
            b[64..68].copy_from_slice(b"PE\0\0");
            b[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
            if signed {
                let at = 64 + 24 + 112 + 32;
                b[at..at + 4].copy_from_slice(&400u32.to_le_bytes());
                b[at + 4..at + 8].copy_from_slice(&16u32.to_le_bytes());
            }
            b
        };
        let svc = d.path().join("services");
        std::fs::create_dir_all(svc.join("php").join("8.5.13").join("ext")).unwrap();
        std::fs::create_dir_all(svc.join("nodejs").join("24.10.0")).unwrap();
        std::fs::write(svc.join("php").join("8.5.13").join("php.exe"), mk(false)).unwrap();
        std::fs::write(svc.join("php").join("8.5.13").join("ext").join("php_x.dll"), mk(false)).unwrap();
        std::fs::write(svc.join("nodejs").join("24.10.0").join("node.exe"), mk(true)).unwrap();
        std::fs::write(svc.join("php").join("8.5.13").join("php.ini"), "x").unwrap();
        std::fs::write(svc.join("php").join("8.5.13").join("fake.dll"), "not a PE").unwrap();
        let files = unsigned_files(&svc);
        assert_eq!(files.len(), 2, "{files:?}");
        assert_eq!(owners(&svc, &files), [("php".to_string(), "8.5.13".to_string())]);
        assert_eq!(pe_has_signature(&svc.join("nodejs").join("24.10.0").join("node.exe")), Some(true));

        let c = doctor_check(Some(Sac::On), &[], &files, &owners(&svc, &files), &|i, v| i == "php" && v == "8.5.13").unwrap();
        assert_eq!(c["status"], "fail");
        assert!(c["message"].as_str().unwrap().contains("2 files in EnvKit's services folder carry no signature (php 8.5.13)"), "{c}");
        assert!(c["fix"].as_str().unwrap().starts_with("reinstall php 8.5.13"), "{c}");
        let c = doctor_check(Some(Sac::Evaluation), &[], &files, &owners(&svc, &files), &|_, _| false).unwrap();
        assert_eq!(c["status"], "warn");
        assert!(c["message"].as_str().unwrap().starts_with("Smart App Control is in evaluation mode"), "{c}");
        assert_eq!(doctor_check(Some(Sac::Off), &[], &files, &[], &|_, _| false).unwrap()["status"], "ok");
        assert!(doctor_check(None, &[], &files, &[], &|_, _| false).is_none());
    }
}
