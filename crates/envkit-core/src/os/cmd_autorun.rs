//! cmd.exe's AutoRun (Electron's src/engine/cmd-autorun.ts and the orchestrator's
//! cmdAutoRunStatus / fixCmdAutoRun): a broken AutoRun command prints an error every time
//! cmd.exe starts, which breaks the database setup EnvKit runs through cmd.exe. The app shows
//! every value and the exact change; the fix runs only after the user confirmed it, re-plans
//! from the current registry, refuses when the values changed since they were shown, and writes
//! a `.reg` backup first.
//!
//! The registry and cmd.exe are reached through `Deps`: `reg.exe` and `%ComSpec%` on Windows, or
//! a JSON file standing in for both (`ENVKIT_AUTORUN_FAKE`, tests only) so a test never touches
//! the real AutoRun. Not ported: EnvKit's own Clink entry repair (Cmder isn't in this build).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const SUBKEY: &str = "Software\\Microsoft\\Command Processor";
pub const HIVES: [&str; 2] = ["HKCU", "HKLM"];
pub const PROBE_TOKEN: &str = "envkit-autorun-probe";

fn hive_long(hive: &str) -> &'static str {
    if hive == "HKLM" {
        "HKEY_LOCAL_MACHINE"
    } else {
        "HKEY_CURRENT_USER"
    }
}

/// `HKEY_CURRENT_USER\Software\Microsoft\Command Processor\AutoRun`.
pub fn key_label(hive: &str) -> String {
    format!("{}\\{SUBKEY}\\AutoRun", hive_long(hive))
}

/// The key path reg.exe takes (`HKCU\Software\…`).
pub fn reg_key_path(hive: &str) -> String {
    format!("{hive}\\{SUBKEY}")
}

#[derive(Debug, Clone, PartialEq)]
pub struct RegValue {
    pub kind: String,
    pub value: String,
}

/// The AutoRun row of `reg query "<key>" /v AutoRun` (columns split by four spaces).
pub fn parse_reg_query(stdout: &str) -> Option<RegValue> {
    for line in stdout.lines() {
        if !line.starts_with(char::is_whitespace) {
            continue;
        }
        let t = line.trim_start();
        let Some(rest) = t.get(..7).filter(|p| p.eq_ignore_ascii_case("AutoRun")).map(|_| &t[7..]) else { continue };
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let rest = rest.trim_start();
        let end = rest.find(|c: char| !(c.is_ascii_alphabetic() || c == '_')).unwrap_or(rest.len());
        let kind = &rest[..end];
        if !kind.to_ascii_uppercase().starts_with("REG_") {
            continue;
        }
        let after = &rest[end..];
        let value = if after.is_empty() {
            String::new()
        } else if let Some(v) = after.strip_prefix("    ") {
            v.trim_end().to_string()
        } else if after.trim().is_empty() {
            String::new()
        } else {
            continue;
        };
        return Some(RegValue { kind: kind.to_ascii_uppercase(), value });
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub sep: String,
    pub text: String,
}

/// Split on cmd's separators (`&`, `&&`, `||`) outside quotes; `^&` is escaped; `|` stays.
pub fn split_commands(value: &str) -> Vec<Segment> {
    let chars: Vec<char> = value.chars().collect();
    let (mut out, mut sep, mut cur, mut quoted) = (vec![], String::new(), String::new(), false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            quoted = !quoted;
            cur.push(c);
        } else if !quoted && c == '^' && i + 1 < chars.len() {
            cur.push(c);
            cur.push(chars[i + 1]);
            i += 1;
        } else if !quoted && (c == '&' || (c == '|' && chars.get(i + 1) == Some(&'|'))) {
            out.push(Segment { sep: std::mem::take(&mut sep), text: std::mem::take(&mut cur) });
            let two = chars.get(i + 1) == Some(&c);
            sep = if two { format!("{c}{c}") } else { c.to_string() };
            if two {
                i += 1;
            }
        } else {
            cur.push(c);
        }
        i += 1;
    }
    out.push(Segment { sep, text: cur });
    out
}

fn join_commands(segments: &[Segment]) -> String {
    let raw: String = segments.iter().enumerate().map(|(i, s)| if i == 0 { s.text.clone() } else { format!("{}{}", s.sep, s.text) }).collect();
    let edge = |c: char| c.is_whitespace() || c == '&' || c == '|';
    raw.trim_start_matches(edge).trim_end_matches(edge).to_string()
}

/// The value without the given segments; None when nothing is left (delete the value).
pub fn remove_segments(value: &str, drop: &[usize]) -> Option<String> {
    let mut kept: Vec<Segment> = vec![];
    for (i, s) in split_commands(value).into_iter().enumerate() {
        if drop.contains(&i) {
            continue;
        }
        kept.push(if kept.is_empty() { Segment { sep: String::new(), text: s.text } } else { s });
    }
    let joined = join_commands(&kept);
    (!joined.trim().is_empty()).then_some(joined)
}

/// `%VAR%` expanded (names case-insensitive); unknown ones stay as written.
pub fn expand_env(s: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 && !after[..end].contains(['=', '\r', '\n']) => {
                out.push_str(&rest[..start]);
                let name = &after[..end];
                match env(name) {
                    Some(v) => out.push_str(&v),
                    None => out.push_str(&rest[start..start + end + 2]),
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=start]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The command a segment runs (first word, quoted or not, `@` / `call` stripped, expanded).
pub fn command_target(text: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut s = text.trim();
    if let Some(r) = s.strip_prefix('@') {
        s = r.trim_start();
    }
    if s.len() > 4 && s[..4].eq_ignore_ascii_case("call") && s[4..].starts_with(char::is_whitespace) {
        s = s[4..].trim();
    }
    let command = if let Some(q) = s.strip_prefix('"') {
        q.split('"').next().unwrap_or_default()
    } else {
        s.split(char::is_whitespace).next().unwrap_or_default()
    };
    expand_env(command, env)
}

/// Names a file (`C:\x\y.bat`, `.\y.cmd`, `\\srv\y`), not a builtin.
pub fn is_path_like(command: &str) -> bool {
    command.contains(['\\', '/']) || command.as_bytes().get(1) == Some(&b':') && command.as_bytes()[0].is_ascii_alphabetic()
}

/// What `cmd.exe` printed beyond the probe token (stdout + stderr), trimmed lines.
fn extra_lines(out: &RunOut) -> Vec<String> {
    format!("{}\n{}", out.stdout, out.stderr).lines().map(str::trim).filter(|l| !l.is_empty() && *l != PROBE_TOKEN).map(str::to_string).collect()
}

#[derive(Debug, Clone, Default)]
pub struct RunOut {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
    pub failed_to_run: bool,
}

/// The registry and cmd.exe.
pub trait Deps {
    fn read(&self, hive: &str) -> Option<RegValue>;
    /// `after` None deletes the value. True when it was written.
    fn write(&self, hive: &str, kind: &str, after: Option<&str>) -> bool;
    /// `cmd /d /c echo <token>` (`skip_autorun`) or `cmd /c echo <token>`.
    fn probe(&self, skip_autorun: bool) -> RunOut;
    fn exists(&self, path: &str) -> bool;
    fn env(&self, name: &str) -> Option<String>;
}

pub struct Hive {
    pub hive: String,
    pub kind: String,
    pub value: String,
    /// (segment index, whether its path-like command exists; None for a builtin)
    pub segments: Vec<(usize, Option<bool>)>,
}

pub struct Inspection {
    pub hives: Vec<Hive>,
    /// "clean" | "noisy" | "unknown"
    pub state: &'static str,
    pub output: String,
}

/// Electron's inspectAutoRun: each non-empty AutoRun value with its commands, and (when any)
/// whether cmd.exe prints something more than the probe.
pub fn inspect(deps: &dyn Deps) -> Inspection {
    let env = |n: &str| deps.env(n);
    let mut hives = vec![];
    for hive in HIVES {
        let Some(reg) = deps.read(hive).filter(|r| !r.value.trim().is_empty()) else { continue };
        let segments = split_commands(&reg.value)
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let cmd = command_target(&s.text, &env);
                (i, is_path_like(&cmd).then(|| deps.exists(&cmd)))
            })
            .collect();
        hives.push(Hive { hive: hive.into(), kind: reg.kind, value: reg.value, segments });
    }
    if hives.is_empty() {
        return Inspection { hives, state: "clean", output: String::new() };
    }
    let plain = deps.probe(true);
    let auto = deps.probe(false);
    if auto.failed_to_run {
        return Inspection { hives, state: "unknown", output: String::new() };
    }
    let base = if plain.failed_to_run { vec![] } else { extra_lines(&plain) };
    let extra: Vec<String> = extra_lines(&auto).into_iter().filter(|l| !base.contains(l)).collect();
    let ran = auto.stdout.lines().any(|l| l.trim() == PROBE_TOKEN);
    let noisy = !extra.is_empty() || !ran;
    let output: String = extra.join("\n").chars().take(500).collect();
    Inspection { hives, state: if noisy { "noisy" } else { "clean" }, output }
}

pub struct Change {
    pub hive: String,
    pub kind: String,
    pub before: String,
    pub after: Option<String>,
}

/// Electron's planUserFix: drop the commands whose file is missing; with none missing but cmd
/// still noisy, delete every value.
pub fn plan_user_fix(i: &Inspection) -> Vec<Change> {
    let mut changes: Vec<Change> = vec![];
    for h in &i.hives {
        let missing: Vec<usize> = h.segments.iter().filter(|(_, e)| *e == Some(false)).map(|(i, _)| *i).collect();
        if !missing.is_empty() {
            changes.push(Change { hive: h.hive.clone(), kind: h.kind.clone(), before: h.value.clone(), after: remove_segments(&h.value, &missing) });
        }
    }
    if !changes.is_empty() || i.state != "noisy" {
        return changes;
    }
    i.hives.iter().map(|h| Change { hive: h.hive.clone(), kind: h.kind.clone(), before: h.value.clone(), after: None }).collect()
}

pub fn is_noisy(i: &Inspection) -> bool {
    !i.hives.is_empty() && i.state == "noisy"
}

/// A `.reg` file that puts the values back (Electron's renderRegBackup; written as UTF-16LE with a BOM).
pub fn render_reg_backup(values: &[(&str, &str, &str)]) -> String {
    let mut lines = vec!["Windows Registry Editor Version 5.00".to_string(), String::new()];
    for (hive, kind, value) in values {
        lines.push(format!("[{}\\{SUBKEY}]", hive_long(hive)));
        let data = if *kind == "REG_EXPAND_SZ" {
            let bytes: Vec<String> = format!("{value}\0").encode_utf16().flat_map(|u| u.to_le_bytes()).map(|b| format!("{b:02x}")).collect();
            format!("hex(2):{}", bytes.join(","))
        } else {
            format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
        };
        lines.push(format!("\"AutoRun\"={data}"));
        lines.push(String::new());
    }
    lines.join("\r\n")
}

/// Electron's cmdAutoRunStatus (`supported` false off Windows).
pub fn status(deps: Option<&dyn Deps>) -> Value {
    let Some(deps) = deps else { return json!({ "supported": false, "noisy": false, "probeOutput": "", "values": [], "changes": [] }) };
    let i = inspect(deps);
    let changes: Vec<Value> = plan_user_fix(&i).iter().map(|c| json!({ "hive": c.hive, "key": key_label(&c.hive), "before": c.before, "after": c.after })).collect();
    json!({
        "supported": true, "noisy": is_noisy(&i), "probeOutput": i.output,
        "values": i.hives.iter().map(|h| json!({ "hive": h.hive, "key": key_label(&h.hive), "type": h.kind, "value": h.value })).collect::<Vec<_>>(),
        "changes": changes,
    })
}

/// Electron's fixCmdAutoRun, confirmed in the app: `expect` = the `{hive, before}` pairs the
/// dialog showed. Backup under `<backup_dir>/AutoRun-<iso stamp>.reg` before any write.
pub fn fix(deps: Option<&dyn Deps>, expect: &[(String, String)], backup_dir: &Path, stamp: &str) -> Value {
    let Some(deps) = deps else { return json!({ "ok": false, "changed": [], "stillNoisy": false, "error": "Only Windows has a cmd.exe AutoRun." }) };
    let i = inspect(deps);
    let changes = plan_user_fix(&i);
    if changes.is_empty() {
        return json!({ "ok": true, "changed": [], "stillNoisy": is_noisy(&i) });
    }
    let drift = changes.iter().any(|c| expect.iter().find(|(h, _)| *h == c.hive).map(|(_, b)| b.as_str()) != Some(c.before.as_str()));
    if drift {
        return json!({ "ok": false, "changed": [], "stillNoisy": true, "error": "The AutoRun value changed since it was shown. Open the fix again." });
    }
    let backup = backup_dir.join(format!("AutoRun-{stamp}.reg"));
    let written = std::fs::create_dir_all(backup_dir).and_then(|_| {
        let body = render_reg_backup(&changes.iter().map(|c| (c.hive.as_str(), c.kind.as_str(), c.before.as_str())).collect::<Vec<_>>());
        let mut bytes = vec![0xff, 0xfe];
        bytes.extend(body.encode_utf16().flat_map(|u| u.to_le_bytes()));
        std::fs::write(&backup, bytes)
    });
    if let Err(e) = written {
        return json!({ "ok": false, "changed": [], "stillNoisy": true, "error": format!("Couldn't write a backup of the AutoRun value, so nothing was changed: {e}") });
    }
    let (mut changed, mut failed) = (vec![], vec![]);
    for c in &changes {
        if deps.write(&c.hive, &c.kind, c.after.as_deref()) {
            changed.push(key_label(&c.hive));
        } else {
            failed.push(key_label(&c.hive));
        }
    }
    tracing::warn!(
        "cmd AutoRun: user-confirmed fix — changed {}{}; backup {}",
        if changed.is_empty() { "nothing".to_string() } else { changed.join(", ") },
        if failed.is_empty() { String::new() } else { format!("; FAILED {}", failed.join(", ")) },
        backup.display()
    );
    let after = inspect(deps);
    let mut out = json!({ "ok": failed.is_empty(), "changed": changed, "backupFile": backup, "stillNoisy": is_noisy(&after) });
    if !failed.is_empty() {
        let admin = if failed.iter().any(|k| k.starts_with("HKEY_LOCAL_MACHINE")) { " (the all-users value needs administrator rights)" } else { "" };
        out["error"] = json!(format!("Couldn't change {}{admin}.", failed.join(", ")));
    }
    out
}

/// A JSON file standing in for the registry and cmd.exe (tests): `{ "HKCU": {type, value},
/// "HKLM": …, "noise": "<what cmd prints when AutoRun runs>", "exists": ["C:\\…"] }`. A write
/// updates the file; the noise goes away once no value is left.
pub struct FakeDeps(pub PathBuf);

impl FakeDeps {
    fn load(&self) -> Value {
        std::fs::read_to_string(&self.0).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
    }
}

impl Deps for FakeDeps {
    fn read(&self, hive: &str) -> Option<RegValue> {
        let v = self.load();
        let h = v.get(hive)?;
        Some(RegValue { kind: h["type"].as_str().unwrap_or("REG_SZ").into(), value: h["value"].as_str()?.into() })
    }
    fn write(&self, hive: &str, kind: &str, after: Option<&str>) -> bool {
        let mut v = self.load();
        let Some(m) = v.as_object_mut() else { return false };
        match after {
            Some(a) => {
                m.insert(hive.into(), json!({ "type": kind, "value": a }));
            }
            None => {
                m.remove(hive);
            }
        }
        if !HIVES.iter().any(|h| m.contains_key(*h)) {
            m.remove("noise");
        }
        std::fs::write(&self.0, v.to_string()).is_ok()
    }
    fn probe(&self, skip_autorun: bool) -> RunOut {
        let noise = if skip_autorun { String::new() } else { self.load()["noise"].as_str().unwrap_or_default().to_string() };
        RunOut { ok: true, stdout: format!("{PROBE_TOKEN}\r\n"), stderr: noise, failed_to_run: false }
    }
    fn exists(&self, path: &str) -> bool {
        self.load()["exists"].as_array().is_some_and(|a| a.iter().any(|p| p.as_str() == Some(path)))
    }
    fn env(&self, name: &str) -> Option<String> {
        std::env::vars().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
    }
}

/// The real registry (reg.exe) and cmd.exe (`%ComSpec%`), Windows only.
#[cfg(windows)]
pub struct WindowsDeps;

#[cfg(windows)]
impl WindowsDeps {
    fn env_var(name: &str) -> Option<String> {
        std::env::vars().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v).filter(|v| !v.is_empty())
    }
    fn system_exe(exe: &str) -> PathBuf {
        PathBuf::from(Self::env_var("SystemRoot").or_else(|| Self::env_var("windir")).unwrap_or_else(|| "C:\\Windows".into())).join("System32").join(exe)
    }
    fn run(program: &Path, args: &[&str]) -> RunOut {
        let mut cmd = crate::base::process::std_command(program);
        cmd.args(args).stdin(std::process::Stdio::null());
        let Ok(mut child) = cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn() else {
            return RunOut { failed_to_run: true, ..Default::default() };
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(25)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return RunOut { failed_to_run: true, ..Default::default() };
                }
            }
        }
        match child.wait_with_output() {
            Ok(o) => RunOut { ok: o.status.success(), stdout: String::from_utf8_lossy(&o.stdout).into_owned(), stderr: String::from_utf8_lossy(&o.stderr).into_owned(), failed_to_run: false },
            Err(_) => RunOut { failed_to_run: true, ..Default::default() },
        }
    }
}

#[cfg(windows)]
impl Deps for WindowsDeps {
    fn read(&self, hive: &str) -> Option<RegValue> {
        let r = Self::run(&Self::system_exe("reg.exe"), &["query", &reg_key_path(hive), "/v", "AutoRun"]);
        if !r.ok {
            return None;
        }
        parse_reg_query(&r.stdout)
    }
    fn write(&self, hive: &str, kind: &str, after: Option<&str>) -> bool {
        let key = reg_key_path(hive);
        let t = if kind == "REG_EXPAND_SZ" { "REG_EXPAND_SZ" } else { "REG_SZ" };
        let r = match after {
            None => Self::run(&Self::system_exe("reg.exe"), &["delete", &key, "/v", "AutoRun", "/f"]),
            Some(a) => Self::run(&Self::system_exe("reg.exe"), &["add", &key, "/v", "AutoRun", "/t", t, "/d", a, "/f"]),
        };
        r.ok
    }
    fn probe(&self, skip_autorun: bool) -> RunOut {
        let comspec = Self::env_var("ComSpec").map(PathBuf::from).unwrap_or_else(|| Self::system_exe("cmd.exe"));
        let echo = format!("echo {PROBE_TOKEN}");
        if skip_autorun {
            Self::run(&comspec, &["/d", "/c", &echo])
        } else {
            Self::run(&comspec, &["/c", &echo])
        }
    }
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
    fn env(&self, name: &str) -> Option<String> {
        std::env::vars().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
    }
}

/// The deps this machine uses: None off Windows (Electron's `supported: false`); on Windows the
/// fake file when ENVKIT_AUTORUN_FAKE names one, else the real registry.
pub fn deps() -> Option<Box<dyn Deps + Send + Sync>> {
    if !cfg!(windows) {
        return None;
    }
    if let Some(f) = std::env::var_os("ENVKIT_AUTORUN_FAKE").filter(|f| !f.is_empty()) {
        return Some(Box::new(FakeDeps(PathBuf::from(f))));
    }
    #[cfg(windows)]
    {
        Some(Box::new(WindowsDeps))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_reg_query_and_splits_commands_like_electron() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Command Processor\r\n    AutoRun    REG_SZ    \"C:\\x\\clink.bat\" inject --autorun --quiet  \r\n\r\n";
        assert_eq!(parse_reg_query(out), Some(RegValue { kind: "REG_SZ".into(), value: "\"C:\\x\\clink.bat\" inject --autorun --quiet".into() }));
        assert_eq!(parse_reg_query("    AutoRun    REG_EXPAND_SZ\r\n").unwrap().value, "");
        let segs = split_commands("a \"x&y\" & b ^& c && d || e | f");
        assert_eq!(segs.iter().map(|s| (s.sep.as_str(), s.text.as_str())).collect::<Vec<_>>(), [("", "a \"x&y\" "), ("&", " b ^& c "), ("&&", " d "), ("||", " e | f")]);
        assert_eq!(remove_segments("a & b && c", &[0]).as_deref(), Some("b && c"));
        assert_eq!(remove_segments("a & b", &[0, 1]), None);
        let env = |n: &str| (n.eq_ignore_ascii_case("home")).then(|| "C:\\U".to_string());
        assert_eq!(command_target(" @call \"%HOME%\\x.bat\" y", &env), "C:\\U\\x.bat");
        assert_eq!(command_target("%NOPE%\\x.bat", &env), "%NOPE%\\x.bat");
        assert!(is_path_like("C:x") && is_path_like(".\\y.cmd") && !is_path_like("doskey"));
    }

    #[test]
    fn status_and_fix_with_the_fake_registry() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("reg.json");
        std::fs::write(&f, json!({ "HKCU": { "type": "REG_SZ", "value": "\"C:\\gone\\x.bat\" & doskey ls=dir" }, "HKLM": { "type": "REG_EXPAND_SZ", "value": "C:\\ok\\y.cmd" }, "noise": "The system cannot find the path specified.", "exists": ["C:\\ok\\y.cmd"] }).to_string()).unwrap();
        let fake = FakeDeps(f.clone());
        let s = status(Some(&fake));
        assert_eq!(s["noisy"], true);
        assert_eq!(s["probeOutput"], "The system cannot find the path specified.");
        assert_eq!(s["changes"], json!([{ "hive": "HKCU", "key": "HKEY_CURRENT_USER\\Software\\Microsoft\\Command Processor\\AutoRun", "before": "\"C:\\gone\\x.bat\" & doskey ls=dir", "after": "doskey ls=dir" }]));
        assert_eq!(s["values"][1]["type"], "REG_EXPAND_SZ");

        let r = fix(Some(&fake), &[("HKCU".into(), "changed".into())], &d.path().join("b"), "s");
        assert_eq!(r["error"], "The AutoRun value changed since it was shown. Open the fix again.");
        let r = fix(Some(&fake), &[("HKCU".into(), "\"C:\\gone\\x.bat\" & doskey ls=dir".into())], &d.path().join("b"), "s");
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(fake.read("HKCU").unwrap().value, "doskey ls=dir");
        let bytes = std::fs::read(d.path().join("b/AutoRun-s.reg")).unwrap();
        assert_eq!(&bytes[..2], &[0xff, 0xfe]);
        let units: Vec<u16> = bytes[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = String::from_utf16(&units).unwrap();
        assert!(text.contains("[HKEY_CURRENT_USER\\Software\\Microsoft\\Command Processor]\r\n\"AutoRun\"=\"\\\"C:\\\\gone\\\\x.bat\\\" & doskey ls=dir\""), "{text}");
        // Nothing missing but still noisy: deleting every value is the plan.
        let s = status(Some(&fake));
        assert_eq!(s["changes"].as_array().unwrap().iter().map(|c| c["after"].clone()).collect::<Vec<_>>(), [Value::Null, Value::Null]);
        assert!(render_reg_backup(&[("HKLM", "REG_EXPAND_SZ", "a")]).contains("\"AutoRun\"=hex(2):61,00,00,00"));
        assert_eq!(status(None)["supported"], false);
        assert_eq!(fix(None, &[], d.path(), "s")["error"], "Only Windows has a cmd.exe AutoRun.");
    }
}
