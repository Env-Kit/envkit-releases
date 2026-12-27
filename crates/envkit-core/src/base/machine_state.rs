//! Electron's main/machine.ts: the machine id and the small persisted state (`{ "<name>":
//! "<value>" }`) that holds install, update and feedback markers. On macOS/Linux Electron keeps
//! them in `<data>/machine-id` and `<data>/machine-state.json`. On Windows it keeps them in
//! HKLM\SOFTWARE\EnvKit (values `HWID`, `Version`, …) and falls back to the same two files when
//! the registry can't be written (a non-elevated app).
//!
//! This build writes the files on every OS (writing HKLM needs an elevated process), and reads
//! the file first: a value it wrote must win over an older one Electron left in the registry.
//! On Windows a value the file doesn't have is read from the registry, so a machine that ran the
//! Electron app keeps its machine id and its installed-version marker.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

fn state_file(data: &Path) -> PathBuf {
    data.join("machine-state.json")
}

fn read_all(data: &Path) -> Map<String, Value> {
    crate::base::json_store::read(&state_file(data))
}

/// stateRead: a non-empty string value, else (Windows) Electron's registry value, else None.
pub fn read(data: &Path, name: &str) -> Option<String> {
    read_in(data, name, reg_key().as_deref())
}

fn read_in(data: &Path, name: &str, key: Option<&str>) -> Option<String> {
    read_all(data).get(name).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string).or_else(|| key.and_then(|k| reg_read(k, name)))
}

/// The registry key Electron uses (Windows only); `ENVKIT_MACHINE_REG_KEY` replaces it (empty =
/// none), so a test run never reads the machine's real install.
fn reg_key() -> Option<String> {
    if !cfg!(windows) {
        return None;
    }
    match std::env::var("ENVKIT_MACHINE_REG_KEY") {
        Ok(k) => Some(k).filter(|k| !k.trim().is_empty()),
        // Unit tests: never the machine's own install (a box that ran EnvKit has its markers).
        Err(_) if cfg!(test) => None,
        // The installed EnvKit's id and update marker are not EnvKit Dev's.
        Err(_) if !crate::base::identity::acts_as_installed() => None,
        Err(_) => Some(r"HKLM\SOFTWARE\EnvKit".to_string()),
    }
}

/// Electron's regRead: `reg query <key> /v <name>`, the value after its REG_ type.
#[cfg(windows)]
fn reg_read(key: &str, name: &str) -> Option<String> {
    let out = crate::base::process::std_command("reg").args(["query", key, "/v", name]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_reg_value(&String::from_utf8_lossy(&out.stdout), name)
}

#[cfg(not(windows))]
fn reg_read(_key: &str, _name: &str) -> Option<String> {
    None
}

/// The value of `name` in `reg query` output (`    <name>    REG_SZ    <value>`).
pub fn parse_reg_value(out: &str, name: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        (parts.next()? == name).then_some(())?;
        parts.next().filter(|t| t.starts_with("REG_"))?;
        let rest = l.trim_start()[name.len()..].trim_start();
        let value = rest.split_once(char::is_whitespace).map(|(_, v)| v.trim()).unwrap_or_default();
        Some(value.to_string()).filter(|v| !v.is_empty())
    })
}

/// stateWrite: the other values stay, pretty-printed as Electron writes it.
pub fn write(data: &Path, name: &str, value: &str) -> bool {
    crate::base::json_store::update(&state_file(data), None, |all| drop(all.insert(name.to_string(), Value::String(value.to_string())))).is_ok()
}

/// getOrCreateHwid (file half): the stable id the backends rate-limit registration by. The name is old:
/// it is a random id, made once and kept, and says nothing about the hardware.
pub fn hwid(data: &Path) -> String {
    hwid_in(data, reg_key().as_deref())
}

fn hwid_in(data: &Path, key: Option<&str>) -> String {
    let file = data.join("machine-id");
    let kept = || std::fs::read_to_string(&file).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(v) = kept() {
        return v;
    }
    // The id the Electron app keeps in the registry on Windows (the same machine, so the same id).
    if let Some(v) = key.and_then(|k| reg_read(k, "HWID")) {
        return v;
    }
    // Two first calls at once (the heartbeat and a share) agree on one id.
    crate::base::json_store::locked(|| {
        kept().unwrap_or_else(|| {
            let id = crate::base::broker_protocol::random_uuid();
            let _ = crate::base::atomic::write_atomic(&file, id.as_bytes());
            id
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two threads writing at once lose nothing, and a reader never sees half a file.
    #[test]
    fn two_writers_keep_each_others_values() {
        let d = tempfile::tempdir().unwrap();
        assert!(write(d.path(), "Kept", "1"));
        let lost = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for t in 0..2 {
                let (dir, lost) = (d.path(), &lost);
                s.spawn(move || {
                    for i in 0..100 {
                        if !write(dir, &format!("k{t}-{i}"), "1") || read_in(dir, "Kept", None).is_none() {
                            lost.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        assert_eq!((lost.into_inner(), read_all(d.path()).len()), (0, 201), "(failed or empty reads, values)");
    }

    /// Two first calls at once get the same id, the one that is kept.
    #[test]
    fn two_first_calls_make_one_machine_id() {
        for _ in 0..20 {
            let d = tempfile::tempdir().unwrap();
            let start = std::sync::Barrier::new(4);
            let ids: Vec<String> = std::thread::scope(|s| {
                let all: Vec<_> = (0..4).map(|_| s.spawn(|| {
                    start.wait();
                    hwid_in(d.path(), None)
                })).collect();
                all.into_iter().map(|t| t.join().unwrap()).collect()
            });
            assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");
        }
    }

    /// A state file that can't be read is not written over: its other values would be gone.
    #[test]
    fn an_unreadable_state_file_is_not_replaced() {
        let d = tempfile::tempdir().unwrap();
        let file = state_file(d.path());
        assert!(write(d.path(), "Kept", "1"));
        #[cfg(windows)]
        {
            // Another program has it open and lets nobody read it, but lets it be replaced.
            use std::os::windows::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new().read(true).share_mode(4).open(&file).unwrap();
            assert!(!write(d.path(), "New", "1"));
            drop(held);
            assert_eq!(read(d.path(), "Kept").as_deref(), Some("1"));
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(!write(d.path(), "New", "1"));
    }

    #[test]
    fn state_file_round_trip_and_hwid_is_stable() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read_in(d.path(), "FeedbackGiven", None), None);
        assert!(write(d.path(), "FeedbackGiven", "1"));
        assert!(write(d.path(), "Other", "x"));
        assert_eq!(read_in(d.path(), "FeedbackGiven", None).as_deref(), Some("1"));
        let text = std::fs::read_to_string(d.path().join("machine-state.json")).unwrap();
        assert_eq!(text, "{\n  \"FeedbackGiven\": \"1\",\n  \"Other\": \"x\"\n}");
        let a = hwid_in(d.path(), None);
        assert_eq!(hwid_in(d.path(), None), a);
    }

    #[test]
    fn reg_query_output_is_parsed_like_electron() {
        let out = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\EnvKit\r\n    Version    REG_SZ    0.33.0-beta.70\r\n    HWID    REG_SZ    5d1c-  x\r\n\r\n";
        assert_eq!(parse_reg_value(out, "Version").as_deref(), Some("0.33.0-beta.70"));
        assert_eq!(parse_reg_value(out, "HWID").as_deref(), Some("5d1c-  x"));
        assert_eq!(parse_reg_value(out, "Ver"), None);
        assert_eq!(parse_reg_value("    Version    REG_SZ    \r\n", "Version"), None);
    }

    /// The registry half on a key of the test's own (HKCU, removed afterwards).
    #[cfg(windows)]
    #[test]
    fn windows_reads_electron_registry_values_the_file_lacks() {
        let key = format!(r"HKCU\Software\EnvKitTest-{}", std::process::id());
        let reg = |args: &[&str]| std::process::Command::new("reg").args(args).output().unwrap().status.success();
        assert!(reg(&["add", &key, "/v", "Version", "/t", "REG_SZ", "/d", "0.33.0-beta.70", "/f"]));
        assert!(reg(&["add", &key, "/v", "HWID", "/t", "REG_SZ", "/d", "hw-from-registry", "/f"]));
        let d = tempfile::tempdir().unwrap();
        let got = (read_in(d.path(), "Version", Some(&key)), hwid_in(d.path(), Some(&key)), read_in(d.path(), "Missing", Some(&key)));
        // The file wins once this build wrote it.
        assert!(write(d.path(), "Version", "1.0.0"));
        let after = read_in(d.path(), "Version", Some(&key));
        let _ = reg(&["delete", &key, "/f"]);
        assert_eq!(got, (Some("0.33.0-beta.70".to_string()), "hw-from-registry".to_string(), None));
        assert_eq!(after.as_deref(), Some("1.0.0"));
        assert!(!d.path().join("machine-id").exists(), "the registry id is not copied into a file");
    }
}
