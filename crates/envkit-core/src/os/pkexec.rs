//! What a failed pkexec run (Linux elevation, system.rs) means in the user's words. No I/O, so
//! it builds and is tested on every OS.

/// polkit asked and said no: a password it didn't accept, or an account the system's policy
/// doesn't let act as administrator.
pub const ADMIN_REFUSED: &str = "Linux refused administrator rights: the password wasn't accepted, or this account isn't allowed to act as administrator. Try again with an administrator's password.";

/// pkexec runs, but not as root: its setuid bit is missing, or the process may not gain rights
/// (a sandbox or a container). No prompt was shown, and EnvKit can't change it.
pub const PKEXEC_NOT_SETUID: &str = "Linux couldn't ask for administrator rights: pkexec doesn't run as root here (it must be setuid root). If EnvKit runs in a sandbox or a container, start it outside of it. Otherwise reinstall the package of your distribution that contains pkexec, then try again.";

/// The error for a failed run. pkexec: 126 = the user dismissed the prompt, 127 = not authorised,
/// or it could not run at all (no authentication agent, a helper it can't read): those keep
/// pkexec's own words. Any other code is the helper's.
pub fn error_message(code: Option<i32>, stderr: &str, status: &str) -> String {
    let err = stderr.trim();
    match code {
        Some(126) => "the administrator prompt was cancelled".into(),
        Some(127) if err.contains("Error executing command as another user: Not authorized") => ADMIN_REFUSED.into(),
        Some(127) if err == "pkexec must be setuid root" => PKEXEC_NOT_SETUID.into(),
        Some(127) => format!("not authorised: {err}"),
        _ if err.is_empty() => format!("helper failed ({status})"),
        _ => err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_polkit_refusal_says_what_to_do_and_is_benign() {
        // A real message.
        let reported = "Error occurred in handler for 'envkit:ports:enableLow': Error: not authorised: Error executing command as another user: Not authorized\n\nThis incident has been reported.";
        let (head, stderr) = reported.split_once("not authorised: ").unwrap();
        let now = error_message(Some(127), stderr, "exit status: 127");
        assert_eq!(now, ADMIN_REFUSED);
        assert!(crate::app::error_report::is_benign(&format!("{head}{now}")));
    }

    #[test]
    fn a_pkexec_without_its_setuid_bit_says_what_to_do_and_is_benign() {
        // A real message.
        let reported = "Error occurred in handler for 'envkit:ports:enableLow': Error: not authorised: pkexec must be setuid root";
        let (head, stderr) = reported.split_once("not authorised: ").unwrap();
        let now = error_message(Some(127), &format!("{stderr}\n"), "exit status: 127");
        assert_eq!(now, PKEXEC_NOT_SETUID);
        assert!(crate::app::error_report::is_benign(&format!("{head}{now}")));
        assert!(!crate::app::error_report::is_benign(reported));
    }

    #[test]
    fn other_pkexec_failures_keep_their_words_and_are_reported() {
        // pkexec couldn't read the helper. EnvKit's fault, not a refusal.
        let unreadable = "Error accessing /tmp/.mount_EnvKitHEpbFD/usr/bin/envkit-helper: Permission denied";
        for err in [unreadable, "Error executing command as another user: No authentication agent found."] {
            let msg = error_message(Some(127), err, "exit status: 127");
            assert_eq!(msg, format!("not authorised: {err}"));
            assert!(!crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:ports:enableLow': Error: {msg}")));
        }
        assert_eq!(error_message(Some(126), "", "exit status: 126"), "the administrator prompt was cancelled");
        assert_eq!(error_message(Some(1), " setcap failed\n", "exit status: 1"), "setcap failed");
        assert_eq!(error_message(Some(1), "", "exit status: 1"), "helper failed (exit status: 1)");
    }
}
