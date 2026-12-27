//! RustFS (github.com/rustfs/rustfs), a single-binary S3-compatible object store (Electron's
//! engine/rustfs.ts). Checked against `rustfs server --help` of 1.0.3:
//!   - `server [OPTIONS] <VOLUMES>...`: the data dir is positional and must exist;
//!   - `--address` defaults to `:9000` (every interface, and PHP-FPM's port), so EnvKit always
//!     passes `127.0.0.1:<port>`;
//!   - the console is off unless `--console-enable`; it serves `/rustfs/console/`;
//!   - root credentials come from RUSTFS_ACCESS_KEY / RUSTFS_SECRET_KEY (kept off the argv);
//!   - logs are JSON lines on stdout.
//!
//! The bucket named in the Settings tab is created after every start (best-effort), so the
//! copied `.env` works on the first upload.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

use crate::settings::extra_settings::{RUSTFS_DEFAULT_BUCKET, RUSTFS_DEFAULT_CONSOLE_PORT, RUSTFS_DEFAULT_PORT, RUSTFS_REGION};

fn port_of(r: &Map<String, Value>, k: &str, default: u16) -> u16 {
    r.get(k).and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(default)
}

/// (S3 API port, console port) from the section (unset or 0 reads as 9600/9601).
pub fn ports(r: &Map<String, Value>) -> (u16, u16) {
    (port_of(r, "port", RUSTFS_DEFAULT_PORT), port_of(r, "console_port", RUSTFS_DEFAULT_CONSOLE_PORT))
}

fn str_of<'a>(r: &'a Map<String, Value>, k: &str) -> &'a str {
    r.get(k).and_then(Value::as_str).unwrap_or("")
}

/// The bucket EnvKit creates and puts in the .env block.
pub fn bucket(r: &Map<String, Value>) -> String {
    Some(str_of(r, "bucket")).filter(|b| !b.is_empty()).unwrap_or(RUSTFS_DEFAULT_BUCKET).to_string()
}

/// Node's path.relative for two absolute paths (`..` up to their common folder, then down).
fn relative(from: &Path, to: &Path) -> PathBuf {
    let (a, b): (Vec<Component>, Vec<Component>) = (from.components().collect(), to.components().collect());
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in common..a.len() {
        out.push("..");
    }
    for c in &b[common..] {
        out.push(c.as_os_str());
    }
    out
}

/// argv + working folder (Electron's rustfsLaunch). rustfs splits each `<VOLUMES>` argument on
/// whitespace, so a data dir with a space is passed relative to the binary's folder (the cwd),
/// or as "." with the data dir itself as the cwd when that relative path has a space too. A dir
/// without whitespace keeps the absolute argv.
pub fn launch(binary: &Path, data_dir: &Path, port: u16, console: u16) -> (Vec<String>, PathBuf) {
    let root = binary.parent().map(Path::to_path_buf).unwrap_or_default();
    let has_space = |p: &Path| p.to_string_lossy().chars().any(char::is_whitespace);
    let (volume, cwd) = if has_space(data_dir) {
        let rel = relative(&root, data_dir);
        if !rel.as_os_str().is_empty() && !rel.is_absolute() && !has_space(&rel) {
            (rel.to_string_lossy().into_owned(), root)
        } else {
            (".".to_string(), data_dir.to_path_buf())
        }
    } else {
        (data_dir.to_string_lossy().into_owned(), root)
    };
    let args = ["server", "--address", &format!("127.0.0.1:{port}"), "--console-enable", "--console-address", &format!("127.0.0.1:{console}"), &volume].iter().map(|s| s.to_string()).collect();
    (args, cwd)
}

/// The child's environment: root credentials and region (never on the argv).
pub fn spawn_env(r: &Map<String, Value>) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("RUSTFS_ACCESS_KEY".to_string(), str_of(r, "access_key").to_string()),
        ("RUSTFS_SECRET_KEY".to_string(), str_of(r, "secret_key").to_string()),
        ("RUSTFS_REGION".to_string(), RUSTFS_REGION.to_string()),
    ])
}

/// classifyCreateBucket: 2xx = created (1.0.3 also answers 200 to a re-PUT), 409 = exists.
pub fn classify_create_bucket(status: u16) -> &'static str {
    match status {
        200..=299 => "created",
        409 => "exists",
        _ => "failed",
    }
}

/// ensureRustfsBucket: `PUT /<bucket>` signed with the section's keys, a few short retries while
/// the server finishes booting; a 4xx other than 409 stops (it won't fix itself).
pub fn ensure_bucket(r: &Map<String, Value>, attempts: usize, delay: Duration) -> Result<&'static str, String> {
    let name = bucket(r);
    if !crate::settings::extra_settings::valid_bucket_name(&name) {
        return Err(format!("invalid bucket name \"{name}\""));
    }
    let (ak, sk) = (str_of(r, "access_key"), str_of(r, "secret_key"));
    if ak.is_empty() || sk.is_empty() {
        return Err("no credentials".into());
    }
    let port = ports(r).0;
    let mut last = String::new();
    for i in 0..attempts {
        match crate::services::silo::s3_request_as((ak, sk), port, "PUT", &name, "", "") {
            Ok((s, body)) => {
                let outcome = classify_create_bucket(s);
                if outcome != "failed" {
                    return Ok(outcome);
                }
                last = if body.is_empty() { format!("HTTP {s}") } else { format!("HTTP {s}: {}", body.chars().take(300).collect::<String>()) };
                if (400..500).contains(&s) {
                    break;
                }
            }
            Err(e) => last = e,
        }
        if i + 1 < attempts {
            std::thread::sleep(delay);
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn launch_like_electron() {
        let (a, cwd) = launch(Path::new("/s/rustfs/1.0.3/rustfs"), Path::new("/s/rustfs/1.0.3/data"), 9600, 9601);
        assert_eq!(a, ["server", "--address", "127.0.0.1:9600", "--console-enable", "--console-address", "127.0.0.1:9601", "/s/rustfs/1.0.3/data"]);
        assert_eq!(cwd, Path::new("/s/rustfs/1.0.3"));
        // A data dir with a space goes relative to the binary's folder...
        let (a, cwd) = launch(Path::new("/L/Application Support/envkit/services/rustfs/1.0.3/rustfs"), Path::new("/L/Application Support/envkit/services/rustfs/1.0.3/data"), 9600, 9601);
        assert_eq!((a.last().unwrap().as_str(), cwd.as_path()), ("data", Path::new("/L/Application Support/envkit/services/rustfs/1.0.3")));
        let (a, _) = launch(Path::new("/a b/bin/rustfs"), Path::new("/a b/data"), 1, 2);
        assert_eq!(a.last().unwrap(), "../data");
        // ...or as "." from inside it when that path has a space too.
        let (a, cwd) = launch(Path::new("/opt/rustfs"), Path::new("/my data/s3"), 1, 2);
        assert_eq!((a.last().unwrap().as_str(), cwd.as_path()), (".", Path::new("/my data/s3")));
    }

    #[test]
    fn ports_bucket_env_and_outcomes() {
        let r = json!({ "port": 9700, "console_port": 0, "access_key": "AK", "secret_key": "SK", "bucket": "" });
        let r = r.as_object().unwrap();
        assert_eq!(ports(r), (9700, 9601));
        assert_eq!(bucket(r), "local");
        assert_eq!(spawn_env(r).into_iter().collect::<Vec<_>>(), [("RUSTFS_ACCESS_KEY".into(), "AK".into()), ("RUSTFS_REGION".into(), "us-east-1".into()), ("RUSTFS_SECRET_KEY".into(), "SK".into())]);
        assert_eq!((classify_create_bucket(200), classify_create_bucket(409), classify_create_bucket(403)), ("created", "exists", "failed"));
        assert_eq!(ensure_bucket(json!({ "bucket": "Bad_Name" }).as_object().unwrap(), 1, Duration::ZERO).unwrap_err(), "invalid bucket name \"Bad_Name\"");
        assert_eq!(ensure_bucket(json!({}).as_object().unwrap(), 1, Duration::ZERO).unwrap_err(), "no credentials");
    }
}
