//! How long EnvKit waits for the helper it runs with administrator rights, on every OS.
//!
//! What is waited on: on Windows the elevated helper alone (ShellExecuteEx returns once the UAC
//! prompt is answered, and Windows closes an unanswered one itself); on macOS and Linux osascript
//! or pkexec, so the password prompt and the helper together. Past the limit the outcome is
//! unknown: EnvKit can't end a helper that runs with more rights than itself, and never tries to
//! (it may be in the middle of a write), so it can still finish.

use std::process::{Child, Output};
use std::time::{Duration, Instant};

/// A helper verb that writes a file or a store and is done in seconds. With the prompt inside
/// the wait, someone also has to find it and type a password.
const QUICK: Duration = Duration::from_secs(if cfg!(windows) { 5 * 60 } else { 10 * 60 });
/// Verbs whose work grows with the machine: the permissions of every file in the data folder, and
/// a distro package with its downloads.
const SLOW: Duration = Duration::from_secs(30 * 60);
const SLOW_VERBS: [&str; 2] = ["repair-data-dir", "pgvector-install"];

const STOPPED_WAITING: &str = "EnvKit stopped waiting for administrator rights after ";

/// The limit for the helper's `verb` (its first argument).
pub(crate) fn limit(verb: Option<&str>) -> Duration {
    if verb.is_some_and(|v| SLOW_VERBS.contains(&v)) {
        SLOW
    } else {
        QUICK
    }
}

/// The error for a wait that ran out. It never says that nothing changed.
pub(crate) fn timed_out(limit: Duration) -> String {
    format!("{STOPPED_WAITING}{} minutes. The change may still go through, so check again in a moment.", limit.as_secs().div_ceil(60))
}

/// Whether `e` is [`timed_out`]'s: the outcome is unknown, so nothing is tried in its place.
pub fn is_timeout(e: &str) -> bool {
    e.starts_with(STOPPED_WAITING)
}

/// `child.wait_with_output()` with a limit, for a child started with both pipes. At the limit an
/// unanswered prompt is closed with `close_prompt` (pkexec and osascript run as the user until
/// then); a helper that already has its rights is out of reach and goes on. The child is
/// reaped on a thread of its own, so nothing here waits for it.
pub(crate) fn output(mut child: Child, limit: Duration, close_prompt: bool) -> Result<Output, String> {
    let (out, err) = (crate::base::process::read_pipe(child.stdout.take()), crate::base::process::read_pipe(child.stderr.take()));
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                if close_prompt {
                    let _ = child.kill();
                }
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Err(timed_out(limit));
            }
            None => std::thread::sleep(Duration::from_millis(25)),
        }
    };
    // It has exited; something it left behind may still hold a pipe, so don't wait for ever.
    let grace = Duration::from_secs(2);
    Ok(Output { status, stdout: out.recv_timeout(grace).unwrap_or_default(), stderr: err.recv_timeout(grace).unwrap_or_default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// A program that prints a line, then runs for `secs` seconds.
    pub(crate) fn helper(secs: u32) -> Child {
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.args(["/d", "/c", &format!("echo asked& ping -n {} 127.0.0.1 >nul", secs + 1)]);
            c
        };
        #[cfg(unix)]
        let mut cmd = {
            let mut c = Command::new("sh");
            c.args(["-c", &format!("echo asked; exec sleep {secs}")]);
            c
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    }

    #[test]
    fn a_helper_that_never_ends_is_not_waited_for_and_its_outcome_is_unknown() {
        for close_prompt in [true, false] {
            let begun = Instant::now();
            let err = output(helper(8), Duration::from_secs(1), close_prompt).unwrap_err();
            assert!(begun.elapsed() < Duration::from_secs(5), "waited {:?}", begun.elapsed());
            assert!(is_timeout(&err), "{err}");
            assert!(err.contains("may still go through"), "{err}");
        }
    }

    #[test]
    fn a_helper_that_ends_in_time_gives_its_output() {
        let out = output(helper(1), Duration::from_secs(30), true).unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "asked");
    }

    #[test]
    fn slow_verbs_get_longer_and_only_a_timeout_reads_as_one() {
        assert!(limit(Some("repair-data-dir")) > limit(Some("hosts-set")));
        assert!(limit(Some("pgvector-install")) > limit(None));
        assert_eq!(timed_out(Duration::from_secs(300)), "EnvKit stopped waiting for administrator rights after 5 minutes. The change may still go through, so check again in a moment.");
        assert!(!is_timeout("the administrator prompt was cancelled"));
    }
}
