//! The pure half of the macOS privileged path (Electron's src/helper/elevate.ts shQuote,
//! buildAdminAppleScript, macHelperBundleProblem; ssl-trust.ts keychain listing). No I/O, so
//! it builds and is tested on every OS; system_macos.rs runs it.

use std::path::{Path, PathBuf};

/// Single-quote a string for a POSIX shell (elevate.ts shQuote).
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The shell command the admin prompt runs: the helper and its arguments, each quoted (the
/// macOS data dir is `~/Library/Application Support/...`, which always has a space). Inline,
/// never a script file: nothing user-writable is executed as root.
pub fn helper_shell_command(helper: &Path, args: &[&str]) -> String {
    std::iter::once(sh_quote(&helper.to_string_lossy())).chain(args.iter().map(|a| sh_quote(a))).collect::<Vec<_>>().join(" ")
}

/// Several helper runs behind ONE administrator prompt: each quoted as in
/// [`helper_shell_command`], joined with `&&` (a failing step stops the rest, and its stderr is
/// what osascript reports).
pub fn helper_shell_commands(helper: &Path, runs: &[Vec<String>]) -> String {
    runs.iter().map(|args| helper_shell_command(helper, &args.iter().map(String::as_str).collect::<Vec<_>>())).collect::<Vec<_>>().join(" && ")
}

/// AppleScript's `do shell script … with administrator privileges` (buildAdminAppleScript). A
/// string literal un-escapes `\\` and `\"`, so both are escaped and the shell gets exactly
/// `shell`.
pub fn admin_applescript(shell: &str) -> String {
    format!("do shell script \"{}\" with administrator privileges", shell.replace('\\', r"\\").replace('"', "\\\""))
}

/// The `.app` bundle the binary at `exe` runs from (`<X>.app/Contents/MacOS/<bin>`), if any.
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let is_app = app.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app).then(|| app.to_path_buf())
}

/// A packaged app may start, as root, only the helper inside its own bundle
/// (macHelperBundleProblem). Pass real (resolved) paths. None = fine.
pub fn bundle_problem(exe: &Path, helper: &Path) -> Option<String> {
    let Some(app) = bundle_of(exe) else {
        return Some(format!("the app binary is not inside an .app bundle ({})", exe.display()));
    };
    if !helper.starts_with(app.join("Contents").join("MacOS")) {
        return Some(format!("the helper is outside the app bundle ({})", helper.display()));
    }
    None
}

/// What osascript's stderr means when `do shell script` failed: -128 is the user pressing
/// Cancel; otherwise the helper's own message (`0:123: execution error: <stderr> (<code>)`).
pub fn osascript_error(stderr: &str) -> String {
    let s = stderr.trim();
    if s.contains("(-128)") || s.to_lowercase().contains("user canceled") {
        return "the administrator prompt was cancelled".into();
    }
    let body = s.split_once("execution error: ").map(|(_, b)| b).unwrap_or(s);
    let body = match body.rfind(" (") {
        Some(i) if body.ends_with(')') && body[i + 2..body.len() - 1].trim_start_matches('-').chars().all(|c| c.is_ascii_digit()) => &body[..i],
        _ => body,
    };
    let body = body.trim();
    if body.is_empty() {
        "the administrator prompt failed".into()
    } else {
        body.to_string()
    }
}

/// `security find-certificate -a -Z -p` output → (SHA-1 upper-case, subject CN) per certificate.
pub fn keychain_certs(listing: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut sha: Option<String> = None;
    let mut pem: Option<String> = None;
    for line in listing.lines() {
        if let Some(h) = line.strip_prefix("SHA-1 hash:") {
            sha = Some(h.trim().to_ascii_uppercase());
        } else if line.starts_with("-----BEGIN CERTIFICATE-----") {
            pem = Some(format!("{line}\n"));
        } else if let Some(p) = pem.as_mut() {
            p.push_str(line);
            p.push('\n');
            if line.starts_with("-----END CERTIFICATE-----") {
                let cn = pem.take().and_then(|p| common_name(&p)).unwrap_or_default();
                if let Some(h) = sha.take() {
                    out.push((h, cn));
                }
            }
        }
    }
    out
}

/// The subject common name of a PEM certificate.
pub fn common_name(pem: &str) -> Option<String> {
    let (_, p) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).ok()?;
    let x = p.parse_x509().ok()?;
    let cn = x.subject().iter_common_name().next()?.as_str().ok()?.to_string();
    Some(cn)
}

/// SHA-1s (upper-case) in a keychain listing whose CN is exactly `cn`.
pub fn shas_named(listing: &str, cn: &str) -> Vec<String> {
    keychain_certs(listing).into_iter().filter(|(_, n)| n == cn).map(|(h, _)| h).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_spaces_quotes_and_backslashes() {
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        let cmd = helper_shell_command(Path::new("/Applications/EnvKit.app/Contents/MacOS/envkit-helper"), &["ca-install", "/Users/z/Library/Application Support/envkit/certs/ca.crt"]);
        assert_eq!(cmd, "'/Applications/EnvKit.app/Contents/MacOS/envkit-helper' 'ca-install' '/Users/z/Library/Application Support/envkit/certs/ca.crt'");
        assert_eq!(admin_applescript(r#"echo "x\y""#), r#"do shell script "echo \"x\\y\"" with administrator privileges"#);
    }

    #[test]
    fn several_runs_share_one_prompt() {
        let helper = Path::new("/Applications/EnvKit.app/Contents/MacOS/envkit-helper");
        let runs = vec![vec!["resolver-set".to_string(), "test".into(), "15353".into()], vec!["hosts-set".to_string(), "--keep".into(), "a.test".into(), "my site.local".into()]];
        assert_eq!(
            helper_shell_commands(helper, &runs),
            "'/Applications/EnvKit.app/Contents/MacOS/envkit-helper' 'resolver-set' 'test' '15353' && '/Applications/EnvKit.app/Contents/MacOS/envkit-helper' 'hosts-set' '--keep' 'a.test' 'my site.local'"
        );
        assert_eq!(helper_shell_commands(helper, &runs[..1]), helper_shell_command(helper, &["resolver-set", "test", "15353"]));
    }

    #[test]
    fn helper_must_be_in_the_same_bundle() {
        let exe = Path::new("/Applications/EnvKit.app/Contents/MacOS/envkitd");
        assert_eq!(bundle_of(exe), Some(PathBuf::from("/Applications/EnvKit.app")));
        assert_eq!(bundle_problem(exe, Path::new("/Applications/EnvKit.app/Contents/MacOS/envkit-helper")), None);
        assert!(bundle_problem(exe, Path::new("/tmp/envkit-helper")).unwrap().contains("outside the app bundle"));
        assert!(bundle_problem(exe, Path::new("/Applications/Other.app/Contents/MacOS/envkit-helper")).is_some());
        assert!(bundle_problem(Path::new("/usr/local/bin/envkitd"), Path::new("/usr/local/bin/envkit-helper")).unwrap().contains("not inside an .app"));
        assert_eq!(bundle_of(Path::new("/x/Contents/MacOS/envkitd")), None, "no .app");
    }

    #[test]
    fn osascript_errors() {
        assert_eq!(osascript_error("0:120: execution error: User canceled. (-128)\n"), "the administrator prompt was cancelled");
        assert_eq!(osascript_error("0:200: execution error: envkit-helper: invalid request: \"bank.com\" is not a local development hostname (1)"), "envkit-helper: invalid request: \"bank.com\" is not a local development hostname");
        assert_eq!(osascript_error(""), "the administrator prompt failed");
    }

    #[test]
    fn listing_is_parsed_by_exact_cn() {
        let ca = rcgen_ca("EnvKit Local CA");
        let other = rcgen_ca("EnvKit Local CA 2");
        let listing = format!("SHA-256 hash: 00\nSHA-1 hash: aa11\n{ca}SHA-256 hash: 11\nSHA-1 hash: BB22\n{other}");
        assert_eq!(keychain_certs(&listing), vec![("AA11".into(), "EnvKit Local CA".into()), ("BB22".into(), "EnvKit Local CA 2".into())]);
        assert_eq!(shas_named(&listing, "EnvKit Local CA"), vec!["AA11".to_string()]);
    }

    fn rcgen_ca(cn: &str) -> String {
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.distinguished_name.push(rcgen::DnType::CommonName, cn);
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = rcgen::KeyPair::generate().unwrap();
        p.self_signed(&key).unwrap().pem()
    }
}
