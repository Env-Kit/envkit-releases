//! Where PHP's `mail()` goes: to Mailpit once it is installed, unless the user set up their own.
//!
//! On Linux and macOS php.ini names Mailpit's `sendmail` program. On Windows PHP talks SMTP
//! itself (`SMTP`, `smtp_port`). It does not start the program there: what php-cgi starts for a web
//! request has no usable output, Mailpit's `sendmail` then ends without sending, and PHP before 8.5
//! still says `true`. The SMTP lines also outlive a Mailpit update and an older EnvKit, which knows
//! nothing about them.

use std::path::{Path, PathBuf};

use crate::services::php_ini;
use crate::DataDir;

/// Ends a line EnvKit wrote on Windows: these are PHP's own settings, which the user may set too.
const NOTE: &str = "; EnvKit: mail() goes to Mailpit. Put ; in front of this line to stop that.";
const HOST: &str = "127.0.0.1";
/// A page may call `mail()` without a From header, which PHP's own SMTP refuses without this.
const FROM: &str = "php@localhost";

/// The installed Mailpit's program.
pub fn mailpit(data: &DataDir) -> Option<PathBuf> {
    crate::services::installer::active_dir(data, "mailpit").map(|d| d.join(format!("mailpit{}", std::env::consts::EXE_SUFFIX))).filter(|p| p.is_file())
}

/// A `key = value` line, or only its value, that EnvKit wrote. One the user changed and left the note
/// on is theirs; only a changed port can't be told from Mailpit's last one.
pub fn is_ours(line: &str) -> bool {
    if line.trim_start().starts_with(';') {
        return false;
    }
    let value = line.split_once('=').map_or(line, |(_, v)| v);
    let Some(value) = value.trim_end().strip_suffix(NOTE) else { return false };
    let value = value.trim_matches([' ', '\t', '"']);
    matches!(value, HOST | FROM) || value.parse::<u16>().is_ok()
}

/// One of EnvKit's lines with a `;` in front: the user wants their mail elsewhere.
fn turned_off(ini: &str) -> bool {
    ini.lines().any(|l| l.trim_start().strip_prefix(';').is_some_and(|l| is_ours(l.trim_start_matches([';', ' ', '\t']))))
}

/// The values that send mail to Mailpit.
fn values(mailpit: &Path, port: u16, windows: bool) -> Vec<(&'static str, String)> {
    if windows {
        return vec![("SMTP", format!("\"{HOST}\"")), ("smtp_port", port.to_string()), ("sendmail_from", format!("\"{FROM}\""))];
    }
    // Quoted: PHP hands the line to a shell, and the data folder may have a space.
    vec![("sendmail_path", format!("\"\\\"{}\\\" sendmail -S {HOST}:{port}\"", crate::services::render::config_path(mailpit)))]
}

/// The lines for a php.ini that is EnvKit's alone (FrankenPHP's).
pub fn lines(mailpit: &Path, port: u16) -> Vec<String> {
    values(mailpit, port, cfg!(windows)).into_iter().map(|(k, v)| format!("{k} = {v}")).collect()
}

/// `ini` with mail going to Mailpit, or without EnvKit's lines when there is no Mailpit or the
/// user has their own mail setup.
pub fn apply(ini: &str, mailpit: Option<&Path>, port: u16) -> String {
    apply_on(ini, mailpit, port, cfg!(windows))
}

fn apply_on(ini: &str, mailpit: Option<&Path>, port: u16, windows: bool) -> String {
    let mailpit = mailpit.filter(|_| !own_mailer(ini, windows, port));
    let mut next = ini.to_string();
    if let (Some(mailpit), false) = (mailpit, windows) {
        next = php_ini::upsert(&next, &values(mailpit, port, false));
    } else if php_ini::get(&next, "sendmail_path").is_some_and(|v| is_our_sendmail(&v)) {
        // PHP prefers `sendmail_path` to `SMTP`: it may not name a Mailpit that is gone.
        next = php_ini::clear(&next, "sendmail_path");
    }
    if !windows {
        return next;
    }
    let mut wanted = mailpit.map(|m| values(m, port, true)).unwrap_or_default();
    wanted.retain(|(key, value)| match own(&next, key).as_deref() {
        None => true,
        // PHP's stock port; every other one of the user's is Mailpit's here (own_mailer).
        Some("25") if *key == "smtp_port" => value != "25",
        Some(_) => false,
    });
    let wanted: Vec<String> = wanted.into_iter().map(|(k, v)| format!("{k} = {v} {NOTE}")).collect();
    let written: Vec<&str> = next.lines().filter(|l| is_ours(l)).collect();
    if written == wanted {
        return next;
    }
    php_ini::replace_lines(&next, is_ours, &wanted)
}

/// The value the user gave `key`, without quotes and comment: its last active line that is not
/// EnvKit's.
fn own(ini: &str, key: &str) -> Option<String> {
    let lines: String = ini.lines().filter(|l| !is_ours(l)).flat_map(|l| [l, "\n"]).collect();
    Some(php_ini::get(&lines, key)?.split(';').next().unwrap_or_default().trim_matches([' ', '\t', '"']).to_ascii_lowercase()).filter(|v| !v.is_empty())
}

/// A `sendmail_path` EnvKit wrote: it runs the Mailpit in a version folder of a data folder's
/// `services`.
fn is_our_sendmail(value: &str) -> bool {
    value.replace('\\', "/").to_ascii_lowercase().split("/services/mailpit/").skip(1).any(|v| v.starts_with(|c: char| c.is_ascii_digit()))
}

/// The user's own mail setup stays: a `sendmail_path` that is set and not EnvKit's, or, on Windows,
/// an `SMTP` server that isn't this computer, an `smtp_port` that is neither PHP's default nor
/// Mailpit's, or a line of EnvKit's that is turned off. A mail server of the user's own on port 25 of
/// this computer (hMailServer, Papercut) can't be told from PHP's stock values without that.
fn own_mailer(ini: &str, windows: bool, mailpit_smtp: u16) -> bool {
    if own(ini, "sendmail_path").is_some() && !php_ini::get(ini, "sendmail_path").is_some_and(|v| is_our_sendmail(&v)) {
        return true;
    }
    let other = |key: &str, ours: [&str; 2]| own(ini, key).is_some_and(|v| !ours.contains(&v.as_str()));
    windows && (turned_off(ini) || other("SMTP", ["localhost", HOST]) || other("smtp_port", ["25", &mailpit_smtp.to_string()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIT: &str = "C:/my data/services/mailpit/1.35.1/mailpit.exe";

    fn with(ini: &str) -> String {
        apply_on(ini, Some(Path::new(PIT)), 1025, true)
    }

    fn noted(lines: &[&str]) -> String {
        lines.iter().map(|l| format!("{l} {NOTE}\n")).collect()
    }

    fn all(port: u16) -> String {
        noted(&["SMTP = \"127.0.0.1\"", &format!("smtp_port = {port}"), "sendmail_from = \"php@localhost\""])
    }

    #[test]
    fn windows_php_talks_to_mailpit_itself() {
        let ini = with("memory_limit = 1G\n");
        assert!(ini.starts_with("memory_limit = 1G\n") && ini.ends_with(&all(1025)) && !ini.contains("sendmail_path"), "{ini}");
        assert_eq!(with(&ini), ini, "a second apply changes nothing");
        // Another port for Mailpit, then no Mailpit: what the user had is all that is left.
        let moved = apply_on(&ini, Some(Path::new(PIT)), 2025, true);
        assert!(moved.ends_with(&all(2025)) && moved.matches("smtp_port").count() == 1, "{moved}");
        let gone = apply_on(&moved, None, 2025, true);
        assert!(!gone.contains("smtp") && !gone.contains("SMTP") && gone.starts_with("memory_limit = 1G\n"), "{gone}");
        assert_eq!(apply_on(&gone, None, 2025, true), gone);
    }

    #[test]
    fn windows_only_adds_what_is_missing() {
        for (ini, added) in [
            // All there already.
            ("SMTP = localhost\nsmtp_port = 1025\nsendmail_from = me@shop.test\n", String::new()),
            ("SMTP = 127.0.0.1\nsmtp_port = 1025\n", noted(&["sendmail_from = \"php@localhost\""])),
            // PHP's own php.ini-development.
            ("[mail function]\nSMTP = localhost\nsmtp_port = 25\n;sendmail_from = me@example.com\n", noted(&["smtp_port = 1025", "sendmail_from = \"php@localhost\""])),
        ] {
            let out = with(ini);
            assert!(out.starts_with(ini), "{out}");
            assert_eq!(out.lines().filter(|l| is_ours(l)).flat_map(|l| [l, "\n"]).collect::<String>(), added, "{out}");
            assert_eq!(with(&out), out);
            assert!(!apply_on(&out, None, 1025, true).contains(NOTE));
        }
    }

    #[test]
    fn windows_lines_make_way_for_the_users_own_server() {
        let ini = with("");
        for own in ["SMTP = mail.example.com\n", "smtp_port = 2525\n", "sendmail_path = C:/tools/msmtp.exe -t\n"] {
            for text in [format!("{ini}{own}"), format!("{own}{ini}")] {
                let out = with(&text);
                assert!(out.contains(own) && !out.contains(NOTE), "{out}");
            }
        }
        // Changed on EnvKit's line, with the note still there.
        let out = with(&ini.replace("127.0.0.1", "mail.example.com"));
        assert!(out.contains("SMTP = \"mail.example.com\"") && !out.contains("smtp_port"), "{out}");
    }

    /// A mail catcher of the user's own on port 25, PHP's stock port.
    #[test]
    fn windows_a_line_turned_off_stays_off() {
        let stock = "SMTP = localhost\nsmtp_port = 25\n";
        for line in ["smtp_port = 1025", "sendmail_from = \"php@localhost\""] {
            let edited = with(stock).replace(line, &format!("; {line}"));
            let out = with(&edited);
            assert!(out.starts_with(stock) && out.ends_with(&format!("; {line} {NOTE}\n")), "{out}");
            assert!(!out.lines().any(is_ours), "only the user's lines are active: {out}");
            assert_eq!(with(&out), out);
        }
    }

    /// A `sendmail_path` that names EnvKit's Mailpit would win over `SMTP`.
    #[test]
    fn windows_drops_its_own_sendmail_line() {
        let out = with(&format!("sendmail_path = \"\\\"{PIT}\\\" sendmail -S 127.0.0.1:1025\"\n"));
        assert_eq!(php_ini::get(&out, "sendmail_path"), None, "{out}");
        assert!(out.ends_with(&all(1025)), "{out}");
    }

    #[test]
    fn your_own_mail_setup_stays() {
        for (ini, windows, own) in [
            ("sendmail_path = /usr/bin/msmtp -t\n", false, true),
            ("sendmail_path =\n", false, false),
            ("sendmail_path = \"/x/services/mailpit/1.35.1/mailpit sendmail\"\n", false, false),
            ("sendmail_path = \"\\\"C:/my; data/services/mailpit/1.35.1/mailpit.exe\\\" sendmail\"\n", true, false),
            // A Mailpit of the user's own is the user's own mail setup.
            ("sendmail_path = \"/opt/homebrew/bin/mailpit sendmail -S 127.0.0.1:1026\"\n", false, true),
            ("sendmail_path = \"C:\\services\\mailpit\\mailpit.exe sendmail\"\n", true, true),
            ("SMTP = mail.example.com\n", true, true),
            ("SMTP = localhost\nsmtp_port = 25\n", true, false),
            ("SMTP = localhost ; the default\nsmtp_port = 25 ; too\n", true, false),
            ("SMTP = localhost\nsmtp_port = 2525\n", true, true),
            ("smtp_port = 1025\n", true, false),
            ("SMTP = mail.example.com\n", false, false),
            ("; SMTP = mail.example.com\n", true, false),
        ] {
            assert_eq!(own_mailer(ini, windows, 1025), own, "{ini}");
        }
    }
}
