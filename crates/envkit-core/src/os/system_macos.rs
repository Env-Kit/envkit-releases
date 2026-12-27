//! System integration on macOS: the hosts file and CA trust (Electron's src/helper/elevate.ts
//! launchHelperViaOsascript, cert.ts and ssl-trust.ts on darwin).
//!
//! Anything that needs root goes through `envkit-helper`: run directly when envkitd is root,
//! else through the macOS admin prompt (`osascript -e 'do shell script "…" with administrator
//! privileges'`). The command is passed inline and names only the helper next to this binary;
//! inside an `.app` bundle the helper must be in the same bundle (nothing user-writable
//! runs as root). Electron keeps one root helper running behind a socket for the session; this
//! build runs one helper verb per prompt, and skips the prompt when the names already resolve
//! (sync_hosts_if_needed), as Linux and Windows do.
//!
//! CA trust follows caTrustPlan on darwin: the login keychain first (no admin; macOS asks for
//! the password to change trust settings), then the System keychain through the helper, then
//! the login keychain again. Trusted = the CA's SHA-1 is in the System or the login keychain
//! (isLocalCaTrusted). Removal is by SHA-1, never by name.
//!
//! Seams (tests and UI runs; outside an `.app` bundle only for the first two):
//! `ENVKIT_HELPER` (helper binary), `ENVKIT_ELEVATE` (a command run instead of osascript, with
//! the helper and its arguments after it), `ENVKIT_SECURITY` (the `security` binary),
//! `ENVKIT_MAC_SYSTEM_KEYCHAIN` / `ENVKIT_MAC_LOGIN_KEYCHAIN` (the keychains read and written).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::os::mac_admin;

fn var(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

fn current_exe() -> Option<PathBuf> {
    std::env::current_exe().ok().map(|e| std::fs::canonicalize(&e).unwrap_or(e))
}

fn in_bundle() -> bool {
    current_exe().is_some_and(|e| mac_admin::bundle_of(&e).is_some())
}

/// The helper to run as root: in a bundle always `<bundle>/Contents/MacOS/envkit-helper`
/// (checked); otherwise `ENVKIT_HELPER` or the sibling of this binary.
pub fn helper_path() -> Result<PathBuf, String> {
    let exe = current_exe().ok_or("could not find this program's own path")?;
    if mac_admin::bundle_of(&exe).is_some() {
        let helper = exe.with_file_name("envkit-helper");
        let real = std::fs::canonicalize(&helper).map_err(|e| format!("{}: {e}", helper.display()))?;
        if let Some(problem) = mac_admin::bundle_problem(&exe, &real) {
            return Err(format!("Refusing to start the privileged helper: {problem}."));
        }
        return Ok(real);
    }
    Ok(var("ENVKIT_HELPER").map(PathBuf::from).unwrap_or_else(|| exe.with_file_name("envkit-helper")))
}

fn running_as_root() -> bool {
    nix::unistd::geteuid().is_root()
}

fn output_result(out: std::process::Output) -> Result<String, String> {
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() { format!("helper failed ({})", out.status) } else { err })
}

/// Runs one helper verb as root.
pub fn elevate(args: &[&str]) -> Result<String, String> {
    elevate_all(&[args.iter().map(|a| a.to_string()).collect()])
}

/// Runs several helper verbs as root behind ONE administrator prompt, in order, stopping at the
/// first that fails (dns_resolver.rs: the resolver file and the hosts block together).
pub fn elevate_all(runs: &[Vec<String>]) -> Result<String, String> {
    let helper = helper_path()?;
    if running_as_root() || var("ENVKIT_ELEVATE").is_some_and(|_| !in_bundle()) {
        let mut out = vec![];
        for args in runs {
            out.push(elevate_direct(&helper, &args.iter().map(String::as_str).collect::<Vec<_>>())?);
        }
        return Ok(out.join("\n"));
    }
    let script = mac_admin::admin_applescript(&mac_admin::helper_shell_commands(&helper, runs));
    let verb = runs.first().and_then(|r| r.first()).map(String::as_str);
    let out = output_in_time(crate::base::process::std_command("/usr/bin/osascript").arg("-e").arg(script), verb, "osascript", true)?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }
    Err(mac_admin::osascript_error(&String::from_utf8_lossy(&out.stderr)))
}

/// `cmd`'s output within the limit of the helper's `verb` (elevated_wait.rs).
fn output_in_time(cmd: &mut std::process::Command, verb: Option<&str>, name: &str, close_prompt: bool) -> Result<std::process::Output, String> {
    use std::process::Stdio;
    let child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{name}: {e}"))?;
    crate::os::elevated_wait::output(child, crate::os::elevated_wait::limit(verb), close_prompt)
}

/// One verb without the prompt: envkitd is root, or a test's `ENVKIT_ELEVATE` stands in for it.
fn elevate_direct(helper: &Path, args: &[&str]) -> Result<String, String> {
    if running_as_root() {
        return output_result(output_in_time(crate::base::process::std_command(helper).args(args), args.first().copied(), &helper.to_string_lossy(), false)?);
    }
    let e = var("ENVKIT_ELEVATE").ok_or("no way to run the helper as root")?;
    let mut parts = e.split_whitespace();
    let prog = parts.next().ok_or("ENVKIT_ELEVATE is empty")?;
    let out = output_in_time(crate::base::process::std_command(prog).args(parts).arg(helper).args(args), args.first().copied(), prog, true)?;
    output_result(out)
}

/// The hosts block: `electron` when this build runs on the Electron app's data (migration.rs).
/// The helper flushes the resolver cache after a change.
/// `plan.keep`: wanted names the helper won't write; their lines in the block stay (`--keep`).
/// `plan.tld`: the configured TLD when it isn't a reserved local one (`--tld`).
pub fn hosts_sync(plan: &crate::os::hosts_file::HostsPlan, electron: bool) -> Result<String, String> {
    hosts_and_resolver_sync(&[], Some(plan), electron)
}

/// The resolver verbs (`resolver-remove`, `resolver-set`) and the hosts block in one prompt.
pub fn hosts_and_resolver_sync(resolver: &[Vec<String>], hosts: Option<&crate::os::hosts_file::HostsPlan>, electron: bool) -> Result<String, String> {
    let mut runs = resolver.to_vec();
    runs.extend(hosts.map(|p| crate::os::hosts_file::helper_args(p, electron)));
    elevate_all(&runs)
}

// ── keychains ────────────────────────────────────────────────────────────

fn security_bin() -> PathBuf {
    var("ENVKIT_SECURITY").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/usr/bin/security"))
}

/// (System, login) keychains (ssl-trust.ts macKeychains).
pub fn keychains(home: &Path) -> (PathBuf, PathBuf) {
    (
        var("ENVKIT_MAC_SYSTEM_KEYCHAIN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/Library/Keychains/System.keychain")),
        var("ENVKIT_MAC_LOGIN_KEYCHAIN").map(PathBuf::from).unwrap_or_else(|| home.join("Library/Keychains/login.keychain-db")),
    )
}

fn security(args: &[&str]) -> Result<String, String> {
    let bin = security_bin();
    // Changing a trust setting shows a password prompt of its own.
    let out = output_in_time(crate::base::process::std_command(&bin).args(args), None, &bin.to_string_lossy(), true)?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(format!("{stdout}\n{}", String::from_utf8_lossy(&out.stderr)).trim().to_string())
    }
}

/// Every certificate in a keychain as (SHA-1, CN); empty when the keychain is missing or
/// unreadable (never a guess that would remove something).
fn listing(keychain: &Path) -> Vec<(String, String)> {
    if !keychain.exists() {
        return vec![];
    }
    security(&["find-certificate", "-a", "-Z", "-p", &keychain.to_string_lossy()]).map(|o| mac_admin::keychain_certs(&o)).unwrap_or_default()
}

fn has(keychain: &Path, sha: &str) -> bool {
    listing(keychain).iter().any(|(h, _)| h == sha)
}

/// The CA's SHA-1 (upper-case, as `security` prints it).
pub fn thumbprint(pem: &str) -> Result<String, String> {
    let der = pem::parse(pem).map_err(|e| e.to_string())?;
    Ok(crate::app::migration::thumbprint(der.contents()).to_ascii_uppercase())
}

/// ca.status: {system, machine, user, thumbprint, elevated}.
pub fn trust_status(home: &Path, pem: &str) -> Value {
    match thumbprint(pem) {
        Ok(t) => {
            let (sys, login) = keychains(home);
            let (machine, user) = (has(&sys, &t), has(&login, &t));
            json!({ "system": machine || user, "machine": machine, "user": user, "thumbprint": t, "elevated": running_as_root() })
        }
        Err(e) => json!({ "system": false, "error": e }),
    }
}

pub fn system_trusted(home: &Path, pem: &str) -> bool {
    let Ok(t) = thumbprint(pem) else { return false };
    let (sys, login) = keychains(home);
    has(&sys, &t) || has(&login, &t)
}

/// `security add-trusted-cert -r trustRoot -k <login> <ca>` (installRootCertCurrentUserAsync);
/// re-adding is success.
fn trust_in_login(login: &Path, ca_path: &Path) -> Result<(), String> {
    match security(&["add-trusted-cert", "-r", "trustRoot", "-k", &login.to_string_lossy(), &ca_path.to_string_lossy()]) {
        Ok(_) => Ok(()),
        Err(e) if ["already", "exists", "duplicate"].iter().any(|w| e.to_lowercase().contains(w)) => Ok(()),
        Err(e) => Err(if e.is_empty() { "security failed to add certificate".into() } else { e }),
    }
}

/// Certificates with this CA's name that aren't this CA (hasStaleLocalCa: a leftover from an
/// earlier install makes browsers reject the new certs while "the root is already there").
fn stale(home: &Path, pem: &str, current: &str) -> (Vec<String>, Vec<String>) {
    let Some(cn) = mac_admin::common_name(pem) else { return (vec![], vec![]) };
    let (sys, login) = keychains(home);
    let pick = |kc: &Path| listing(kc).into_iter().filter(|(h, n)| *n == cn && h != current).map(|(h, _)| h).collect::<Vec<_>>();
    (pick(&sys), pick(&login))
}

fn remove_from_login(login: &Path, sha: &str) -> Result<(), String> {
    for _ in 0..32 {
        if let Err(e) = security(&["delete-certificate", "-Z", sha, &login.to_string_lossy()]) {
            let l = e.to_lowercase();
            return if l.contains("unable to delete certificate matching") || l.contains("could not be found") { Ok(()) } else { Err(e) };
        }
    }
    Ok(())
}

/// ca.trust (provisionSiteHostsAndSsl's trust step): stale copies out first, then caTrustPlan's
/// order, stopping at the first store that takes it.
pub fn trust(home: &Path, pem: &str, ca_path: &Path) -> Value {
    let Ok(t) = thumbprint(pem) else { return json!({ "system": { "ok": false, "error": "the local CA is unreadable" } }) };
    let (sys, login) = keychains(home);
    // A step that ran out of time may still go through: no second prompt on top of it.
    let gave_no_answer = |e: &str, t: &str| json!({ "system": { "ok": false, "error": e }, "thumbprint": t });
    let (stale_sys, stale_login) = stale(home, pem, &t);
    for h in &stale_login {
        if let Err(e) = remove_from_login(&login, h) {
            tracing::warn!("CA trust: a stale CA {h} is still in the login keychain: {e}");
            if crate::os::elevated_wait::is_timeout(&e) {
                return gave_no_answer(&e, &t);
            }
        }
    }
    for h in &stale_sys {
        if let Err(e) = elevate(&["ca-remove", h]) {
            tracing::warn!("CA trust: a stale CA {h} is still in the System keychain: {e}");
            if crate::os::elevated_wait::is_timeout(&e) {
                return gave_no_answer(&e, &t);
            }
        }
    }
    if has(&sys, &t) || has(&login, &t) {
        return json!({ "system": { "ok": true, "already": true }, "thumbprint": t });
    }
    let user_error = match trust_in_login(&login, ca_path) {
        Ok(()) if has(&sys, &t) || has(&login, &t) => return json!({ "system": { "ok": true, "store": "user" }, "thumbprint": t }),
        Ok(()) => json!("the login keychain did not keep it"),
        Err(e) if crate::os::elevated_wait::is_timeout(&e) => return gave_no_answer(&e, &t),
        Err(e) => {
            tracing::warn!("CA trust (current user) failed: {e}");
            json!(e)
        }
    };
    let machine = elevate(&["ca-install", &ca_path.to_string_lossy()]);
    if machine.is_ok() {
        // alsoUserAfterMachine: some browsers only read the user domain.
        let _ = trust_in_login(&login, ca_path);
    }
    json!({
        "system": { "ok": machine.is_ok(), "store": "machine", "error": machine.err() },
        "userError": user_error,
        "thumbprint": t,
    })
}

/// ca.untrust (untrustLocalCa): every certificate with this CA's name, the login keychain in
/// this process and the System keychain through the helper (only when it is there).
pub fn untrust(home: &Path, pem: &str) -> Value {
    let Ok(t) = thumbprint(pem) else { return json!({ "system": { "ok": false, "error": "the local CA is unreadable" } }) };
    let (sys, login) = keychains(home);
    let cn = mac_admin::common_name(pem).unwrap_or_default();
    let named = |kc: &Path| {
        let mut v: Vec<String> = listing(kc).into_iter().filter(|(h, n)| *h == t || (!cn.is_empty() && *n == cn)).map(|(h, _)| h).collect();
        v.dedup();
        v
    };
    let user_shas = named(&login);
    let user = (!user_shas.is_empty()).then(|| user_shas.iter().try_for_each(|h| remove_from_login(&login, h)).map(|_| true));
    let mut machine: Result<bool, String> = Ok(false);
    for h in named(&sys) {
        match elevate(&["ca-remove", &h]) {
            Ok(_) => machine = machine.map(|_| true),
            Err(e) => {
                machine = Err(e);
                break;
            }
        }
    }
    json!({
        "system": { "ok": machine.is_ok(), "removed": machine.as_ref().ok().copied().unwrap_or(false), "error": machine.err() },
        "user": user.map(|r| json!({ "ok": r.is_ok(), "error": r.err() })),
        "thumbprint": t,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;

    // The seams are process environment: one test at a time.
    static ENV: Mutex<()> = Mutex::new(());

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn ca() -> String {
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        // The name a test / scratch build gives its CA (ca.rs ca_cn): never the user's real
        // "EnvKit Local CA", which the next test checks is left alone.
        p.distinguished_name.push(rcgen::DnType::CommonName, "EnvKit Scratch Local CA");
        p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        p.self_signed(&rcgen::KeyPair::generate().unwrap()).unwrap().pem()
    }

    /// A fake `security` keeping a keychain as a folder of `<sha1>.pem` files: find-certificate
    /// lists them, add-trusted-cert adds (records the trust write), delete-certificate removes.
    fn fake_security(d: &Path) -> PathBuf {
        script(
            d,
            "security",
            &format!(
                r#"echo "$*" >> "{log}"
verb="$1"; shift
case "$verb" in
  find-certificate) kc="$4"; [ -d "$kc" ] || exit 0; for f in "$kc"/*.pem; do [ -f "$f" ] || continue; printf 'SHA-1 hash: %s\n' "$(basename "$f" .pem)"; cat "$f"; done ;;
  add-trusted-cert) while [ "$1" != "-k" ]; do shift; done; kc="$2"; cert="$3"; mkdir -p "$kc"; cp "$cert" "$kc/$(cat "{d}/next-sha")".pem ;;
  delete-certificate) f="$3/$2.pem"; [ -f "$f" ] || {{ echo 'Unable to delete certificate matching "x"' >&2; exit 1; }}; rm "$f" ;;
esac"#,
                log = d.join("security.log").display(),
                d = d.display()
            ),
        )
    }

    struct Seams(Vec<&'static str>);
    impl Drop for Seams {
        fn drop(&mut self) {
            for k in &self.0 {
                std::env::remove_var(k);
            }
        }
    }

    fn seams(d: &Path) -> Seams {
        // The fake helper records its verb and runs the keychain part as the real helper would.
        let helper = script(
            d,
            "envkit-helper",
            &format!(
                r#"echo "$*" >> "{log}"
case "$1" in
  ca-install) mkdir -p "{sys}"; cp "$2" "{sys}/$(cat "{d}/next-sha")".pem ;;
  ca-remove) rm -f "{sys}/$2.pem" ;;
esac"#,
                log = d.join("helper.log").display(),
                sys = d.join("System.keychain").display(),
                d = d.display()
            ),
        );
        let vars = [
            ("ENVKIT_HELPER", helper),
            ("ENVKIT_ELEVATE", script(d, "elevate", "\"$@\"")),
            ("ENVKIT_SECURITY", fake_security(d)),
            ("ENVKIT_MAC_SYSTEM_KEYCHAIN", d.join("System.keychain")),
            ("ENVKIT_MAC_LOGIN_KEYCHAIN", d.join("login.keychain-db")),
        ];
        for (k, v) in &vars {
            std::env::set_var(k, v);
        }
        Seams(vars.iter().map(|(k, _)| *k).collect())
    }

    #[test]
    fn trust_login_first_then_status_then_untrust() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let _s = seams(d.path());
        let pem = ca();
        let t = thumbprint(&pem).unwrap();
        fs::write(d.path().join("next-sha"), &t).unwrap();
        let ca_path = d.path().join("ca.crt");
        fs::write(&ca_path, &pem).unwrap();
        assert_eq!(trust_status(d.path(), &pem)["system"], false);
        let r = trust(d.path(), &pem, &ca_path);
        assert_eq!(r["system"]["store"], "user", "{r}");
        assert!(!d.path().join("helper.log").exists(), "the login keychain took it: no admin prompt");
        let st = trust_status(d.path(), &pem);
        assert_eq!((st["system"].as_bool(), st["user"].as_bool(), st["machine"].as_bool()), (Some(true), Some(true), Some(false)), "{st}");
        assert_eq!(trust(d.path(), &pem, &ca_path)["system"]["already"], true);
        let u = untrust(d.path(), &pem);
        assert_eq!(u["user"]["ok"], true, "{u}");
        assert_eq!(u["system"]["removed"], false);
        assert!(!system_trusted(d.path(), &pem));
    }

    #[test]
    fn machine_store_when_the_login_keychain_refuses() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let _s = seams(d.path());
        // The login keychain write fails (the trust-settings dialog was cancelled).
        let sec = fake_security(d.path());
        let body = fs::read_to_string(&sec).unwrap().replace("add-trusted-cert) ", "add-trusted-cert) echo 'SecTrustSettingsSetTrustSettings: The authorization was canceled by the user.' >&2; exit 1; ");
        fs::write(&sec, body).unwrap();
        let pem = ca();
        let t = thumbprint(&pem).unwrap();
        fs::write(d.path().join("next-sha"), &t).unwrap();
        let ca_path = d.path().join("ca.crt");
        fs::write(&ca_path, &pem).unwrap();
        let r = trust(d.path(), &pem, &ca_path);
        assert_eq!((r["system"]["ok"].as_bool(), r["system"]["store"].as_str()), (Some(true), Some("machine")), "{r}");
        assert!(r["userError"].as_str().unwrap().contains("canceled"));
        let helper = fs::read_to_string(d.path().join("helper.log")).unwrap();
        assert_eq!(helper, format!("ca-install {}\n", ca_path.display()));
        assert_eq!(trust_status(d.path(), &pem)["machine"], true);
        // Untrust takes it out by SHA-1 through the helper.
        let u = untrust(d.path(), &pem);
        assert_eq!(u["system"]["removed"], true, "{u}");
        assert!(fs::read_to_string(d.path().join("helper.log")).unwrap().ends_with(&format!("ca-remove {t}\n")));
        assert!(!system_trusted(d.path(), &pem));
    }

    #[test]
    fn a_stale_ca_with_the_same_name_is_removed_first() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let _s = seams(d.path());
        let (old, new) = (ca(), ca());
        let old_t = thumbprint(&old).unwrap();
        let login = d.path().join("login.keychain-db");
        fs::create_dir_all(&login).unwrap();
        fs::write(login.join(format!("{old_t}.pem")), &old).unwrap();
        // Another CA with another name is never touched.
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.distinguished_name.push(rcgen::DnType::CommonName, "EnvKit Local CA");
        let electron = p.self_signed(&rcgen::KeyPair::generate().unwrap()).unwrap().pem();
        fs::write(login.join("ELECTRON.pem"), &electron).unwrap();
        fs::write(d.path().join("next-sha"), thumbprint(&new).unwrap()).unwrap();
        let ca_path = d.path().join("ca.crt");
        fs::write(&ca_path, &new).unwrap();
        trust(d.path(), &new, &ca_path);
        assert!(!login.join(format!("{old_t}.pem")).exists());
        assert!(login.join("ELECTRON.pem").exists());
        assert!(system_trusted(d.path(), &new));
    }

    #[test]
    fn hosts_sync_passes_the_names_to_the_helper() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let _s = seams(d.path());
        let plan = |names: &[&str], skipped: &[&str], tld: Option<&str>| crate::os::hosts_file::HostsPlan {
            names: names.iter().map(|s| s.to_string()).collect(),
            skipped: skipped.iter().map(|s| s.to_string()).collect(),
            tld: tld.map(str::to_string),
            ..Default::default()
        };
        hosts_sync(&plan(&["a.test", "b.test"], &[], None), true).unwrap();
        hosts_sync(&plan(&[], &[], None), false).unwrap();
        hosts_sync(&plan(&["my_app.dev"], &["api.example.com"], Some("dev")), true).unwrap();
        assert_eq!(fs::read_to_string(d.path().join("helper.log")).unwrap(), "hosts-set --electron-block a.test b.test\nhosts-clear\nhosts-set --electron-block --tld dev --keep api.example.com my_app.dev\n");
        // A failing helper's stderr comes back.
        script(d.path(), "envkit-helper", "echo 'envkit-helper: invalid request: x' >&2; exit 1");
        assert_eq!(hosts_sync(&plan(&["a.test"], &[], None), false).unwrap_err(), "envkit-helper: invalid request: x");
    }

    #[test]
    fn the_resolver_file_and_the_hosts_block_go_in_one_run() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let d = tempfile::tempdir().unwrap();
        let _s = seams(d.path());
        let hosts = crate::os::hosts_file::HostsPlan { names: vec!["shop.local".into()], resolved: vec!["a.test".into()], ..Default::default() };
        let set = vec!["resolver-set".to_string(), "test".into(), "15353".into()];
        hosts_and_resolver_sync(std::slice::from_ref(&set), Some(&hosts), false).unwrap();
        hosts_and_resolver_sync(std::slice::from_ref(&set), None, false).unwrap();
        assert_eq!(fs::read_to_string(d.path().join("helper.log")).unwrap(), "resolver-set test 15353\nhosts-set --keep a.test shop.local\nresolver-set test 15353\n");
        // A failing first step stops the rest.
        script(d.path(), "envkit-helper", &format!("echo \"$*\" >> \"{}\"; [ \"$1\" = resolver-set ] && {{ echo 'envkit-helper: no' >&2; exit 1; }}; exit 0", d.path().join("helper2.log").display()));
        assert_eq!(hosts_and_resolver_sync(&[set], Some(&hosts), false).unwrap_err(), "envkit-helper: no");
        assert_eq!(fs::read_to_string(d.path().join("helper2.log")).unwrap(), "resolver-set test 15353\n");
    }
}
