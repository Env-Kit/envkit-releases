//! Electron's python.ts: a Python interpreter already on the system's PATH, so the Services
//! page and onboarding can show Python as available. Cached for a minute like Electron's.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CACHE: Duration = Duration::from_secs(60);
static CACHED: Mutex<Option<(Instant, Value)>> = Mutex::new(None);

fn names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["python.exe", "py.exe"]
    } else {
        &["python3", "python"]
    }
}

/// pickWindowsPython: the first where.exe line ending in `name` that exists and is not the
/// Microsoft Store alias (…\WindowsApps\python.exe only opens the Store).
pub fn pick_windows(out: &str, name: &str, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let line = out.lines().map(str::trim).find(|l| l.to_lowercase().ends_with(name))?;
    let p = PathBuf::from(line);
    (exists(&p) && !line.to_lowercase().contains("windowsapps")).then_some(p)
}

/// pickUnixPath: the first non-empty `which` line, when it exists.
pub fn pick_unix(out: &str, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let p = PathBuf::from(out.lines().map(str::trim).find(|l| !l.is_empty())?);
    exists(&p).then_some(p)
}

fn quiet(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = crate::base::process::std_command(program);
    cmd.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let out = cmd.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn find() -> Option<PathBuf> {
    let exists = |p: &Path| p.is_file();
    names().iter().find_map(|name| {
        if cfg!(windows) {
            pick_windows(&quiet("where.exe", &[name])?, name, &exists)
        } else {
            pick_unix(&quiet("/usr/bin/which", &[name])?, &exists)
        }
    })
}

/// statusFor: an interpreter that can't report its version still counts as installed.
pub fn status_for(exe: Option<&Path>, version_output: Option<&str>) -> Value {
    let Some(exe) = exe else {
        return json!({ "installed": false, "exe": null, "version": null, "source": null });
    };
    let version = version_output.map(str::trim).map(|v| v.strip_prefix("Python ").or_else(|| v.strip_prefix("python ")).unwrap_or(v).trim()).filter(|v| !v.is_empty());
    json!({ "installed": true, "exe": exe, "version": version, "source": "system" })
}

fn read() -> Value {
    let exe = find();
    // Python 2 printed its version on stderr; 3.x prints it on stdout.
    let version = exe.as_ref().and_then(|e| {
        let out = crate::base::process::std_command(e).arg("--version").stdin(std::process::Stdio::null()).output().ok()?;
        let text = if out.stdout.is_empty() { out.stderr } else { out.stdout };
        out.status.success().then(|| String::from_utf8_lossy(&text).into_owned())
    });
    status_for(exe.as_deref(), version.as_deref())
}

/// getPythonStatus: {installed, exe, version, source: "system" | null}, cached for a minute.
pub fn status() -> Value {
    if let Some((at, v)) = CACHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
        if at.elapsed() < CACHE {
            return v.clone();
        }
    }
    let v = read();
    *CACHED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((Instant::now(), v.clone()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_real_interpreter_and_reads_its_version() {
        let yes = |_: &Path| true;
        let store = "C:\\Users\\a\\AppData\\Local\\Microsoft\\WindowsApps\\python.exe\r\n";
        assert_eq!(pick_windows(store, "python.exe", &yes), None, "the Store alias is not an interpreter");
        let real = "C:\\Python313\\python.exe\r\nC:\\Users\\a\\AppData\\Local\\Microsoft\\WindowsApps\\python.exe\r\n";
        assert_eq!(pick_windows(real, "python.exe", &yes), Some(PathBuf::from("C:\\Python313\\python.exe")));
        assert_eq!(pick_windows(real, "python.exe", &|_: &Path| false), None);
        assert_eq!(pick_unix("\n/usr/bin/python3\n", &yes), Some(PathBuf::from("/usr/bin/python3")));
        assert_eq!(pick_unix("", &yes), None);
        assert_eq!(status_for(None, None), json!({ "installed": false, "exe": null, "version": null, "source": null }));
        let s = status_for(Some(Path::new("/usr/bin/python3")), Some("Python 3.12.4\n"));
        assert_eq!((s["installed"].clone(), s["version"].clone(), s["source"].clone()), (json!(true), json!("3.12.4"), json!("system")));
        assert_eq!(status_for(Some(Path::new("/p")), None)["version"], Value::Null);
    }
}
