//! "Star EnvKit on GitHub" in one click: when the GitHub CLI is installed and signed in, the star
//! card's button stars the releases repo through `gh api` instead of opening the browser. Only
//! ever on the user's click (the `github.star` op); never on its own. Any other outcome makes the
//! renderer open the repo page instead.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use crate::base::paths::DataDir;

/// The repo the star goes to (the public one users download from).
pub const REPO: &str = "Env-Kit/envkit-releases";
/// Each gh call; gh answers in well under a second when it works.
const STEP_TIMEOUT: Duration = Duration::from_secs(8);

/// Runs `gh <args>`: `Some((exit code, stdout))`, or None when it could not start or timed out.
pub trait Runner {
    fn run(&self, gh: &Path, args: &[&str]) -> Option<(i32, String)>;
}

/// The real one: no console window on Windows, no prompts, a deadline.
pub struct GhRunner;

impl Runner for GhRunner {
    fn run(&self, gh: &Path, args: &[&str]) -> Option<(i32, String)> {
        let mut cmd = crate::base::process::std_command(gh);
        cmd.args(args).env("GH_PROMPT_DISABLED", "1").env("GH_NO_UPDATE_NOTIFIER", "1").env("NO_COLOR", "1").env("GH_SPINNER_DISABLED", "1");
        let out = crate::base::process::output_within(cmd, STEP_TIMEOUT).ok()?;
        Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned()))
    }
}

/// Where a GitHub CLI usually lives, besides the user's PATH: the official installers, winget,
/// Scoop, Homebrew (both prefixes), Linuxbrew, distro packages, snap and ~/.local/bin.
fn known_locations() -> Vec<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut out = vec![];
    if cfg!(windows) {
        if let Some(p) = env("ProgramFiles") {
            out.push(p.join("GitHub CLI").join("gh.exe"));
        }
        if let Some(p) = env("ProgramFiles(x86)") {
            out.push(p.join("GitHub CLI").join("gh.exe"));
        }
        if let Some(p) = env("LOCALAPPDATA") {
            out.push(p.join("Programs").join("GitHub CLI").join("gh.exe"));
            out.push(p.join("Microsoft").join("WinGet").join("Links").join("gh.exe"));
        }
        if let Some(p) = env("USERPROFILE") {
            out.push(p.join("scoop").join("shims").join("gh.exe"));
        }
    } else {
        for p in ["/opt/homebrew/bin/gh", "/usr/local/bin/gh", "/usr/bin/gh", "/home/linuxbrew/.linuxbrew/bin/gh", "/snap/bin/gh"] {
            out.push(PathBuf::from(p));
        }
        if let Some(h) = env("HOME") {
            out.push(h.join(".local").join("bin").join("gh"));
        }
    }
    out
}

/// The first gh that exists: EnvKit's own copy (Tools → GitHub CLI, Windows), the user's PATH,
/// then the usual install folders.
pub fn find_gh(data: &DataDir) -> Option<PathBuf> {
    let own = crate::services::gh_tool::exe(data);
    if crate::services::gh_tool::is_runnable_exe(&own) {
        return Some(own);
    }
    crate::base::user_path::which("gh").or_else(|| known_locations().into_iter().find(|p| p.is_file()))
}

/// The status code of `gh api --include`'s first line (`HTTP/2.0 204 No Content`).
fn http_status(out: &str) -> Option<u16> {
    let line = out.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut parts = line.split_whitespace();
    parts.next().filter(|p| p.starts_with("HTTP/"))?;
    parts.next()?.parse().ok()
}

/// `{starred: true}`, or `{starred: false, reason: no-gh | not-logged-in | failed}`.
pub fn star_with(gh: Option<&Path>, runner: &dyn Runner) -> Value {
    let no = |reason: &str| json!({ "starred": false, "reason": reason });
    let Some(gh) = gh else { return no("no-gh") };
    match runner.run(gh, &["auth", "status", "--hostname", "github.com"]) {
        None => return no("failed"),
        Some((code, _)) if code != 0 => return no("not-logged-in"),
        Some(_) => {}
    }
    let path = format!("user/starred/{REPO}");
    match runner.run(gh, &["api", "--method", "PUT", "--include", &path]) {
        Some((0, out)) if http_status(&out) == Some(204) => json!({ "starred": true }),
        _ => no("failed"),
    }
}

/// The `github.star` op.
pub fn star(data: &DataDir) -> Value {
    let gh = find_gh(data);
    star_with(gh.as_deref(), &GhRunner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Answers per first argument (`auth` / `api`) and records every call.
    struct Fake {
        auth: Option<(i32, String)>,
        api: Option<(i32, String)>,
        calls: RefCell<Vec<Vec<String>>>,
    }

    impl Fake {
        fn new(auth: Option<(i32, &str)>, api: Option<(i32, &str)>) -> Self {
            let own = |v: Option<(i32, &str)>| v.map(|(c, s)| (c, s.to_string()));
            Fake { auth: own(auth), api: own(api), calls: RefCell::new(vec![]) }
        }
    }

    impl Runner for Fake {
        fn run(&self, _gh: &Path, args: &[&str]) -> Option<(i32, String)> {
            self.calls.borrow_mut().push(args.iter().map(|s| s.to_string()).collect());
            if args[0] == "auth" { self.auth.clone() } else { self.api.clone() }
        }
    }

    const GH: &str = "gh";

    #[test]
    fn no_gh_runs_nothing() {
        let f = Fake::new(Some((0, "")), Some((0, "HTTP/2.0 204 No Content\n")));
        assert_eq!(star_with(None, &f), json!({ "starred": false, "reason": "no-gh" }));
        assert!(f.calls.borrow().is_empty());
    }

    #[test]
    fn signed_out_never_calls_the_api() {
        let f = Fake::new(Some((1, "You are not logged into any GitHub hosts.")), None);
        assert_eq!(star_with(Some(Path::new(GH)), &f), json!({ "starred": false, "reason": "not-logged-in" }));
        assert_eq!(f.calls.borrow().len(), 1);
    }

    #[test]
    fn a_204_is_a_star() {
        let f = Fake::new(Some((0, "")), Some((0, "HTTP/2.0 204 No Content\r\nDate: x\r\n\r\n")));
        assert_eq!(star_with(Some(Path::new(GH)), &f), json!({ "starred": true }));
        let calls = f.calls.borrow();
        assert_eq!(calls[1], ["api", "--method", "PUT", "--include", "user/starred/Env-Kit/envkit-releases"]);
    }

    #[test]
    fn anything_else_fails() {
        for (auth, api) in [
            (None, None),
            (Some((0, "")), None),
            (Some((0, "")), Some((1, "HTTP/2.0 404 Not Found\n"))),
            (Some((0, "")), Some((0, "HTTP/2.0 200 OK\n"))),
            (Some((0, "")), Some((0, "garbage"))),
        ] {
            let f = Fake::new(auth, api);
            assert_eq!(star_with(Some(Path::new(GH)), &f), json!({ "starred": false, "reason": "failed" }), "{auth:?} {api:?}");
        }
    }

    #[test]
    fn reads_the_status_line() {
        assert_eq!(http_status("\nHTTP/1.1 204 No Content\n"), Some(204));
        assert_eq!(http_status("{\"message\":\"x\"}"), None);
        assert_eq!(http_status(""), None);
    }
}
