//! System integration on Windows: the hosts file and CA trust (Electron's helper client,
//! src/helper/client.ts + elevate.ts, and ssl-trust.ts).
//!
//! Anything that needs administrator rights goes through `envkit-helper.exe`: started directly
//! when envkitd is elevated itself (Electron's app force-elevates, so this is its usual path),
//! else through the UAC prompt (ShellExecuteEx "runas"). An elevated child started that way gets
//! a fresh environment and no pipes, so only its exit code comes back. `ENVKIT_HELPER` names
//! another helper binary in test builds only (seams.rs): a shipped build always runs the helper
//! next to itself, whatever the environment says.
//!
//! CA trust follows caTrustPlan: elevated → the machine Root store only (never the CurrentUser
//! "Security Warning" dialog); not elevated → the current user's Root store first (no admin, but
//! Windows shows that dialog), then the machine store through the helper. Trusted = the CA's
//! thumbprint is in the machine or the user Root store (isLocalCaTrusted).

use std::path::PathBuf;

use serde_json::{json, Value};

/// ERROR_CANCELLED: the user said No to the UAC prompt.
const ERROR_CANCELLED: i32 = 1223;

fn helper_path() -> PathBuf {
    if let Some(p) = crate::base::seams::var_os("ENVKIT_HELPER") {
        return p.into();
    }
    std::env::current_exe().map(|e| e.with_file_name("envkit-helper.exe")).unwrap_or_else(|_| PathBuf::from("envkit-helper.exe"))
}

/// One helper verb with administrator rights.
pub fn elevate(args: &[&str]) -> Result<String, String> {
    if crate::base::seams::dev_sandbox() {
        tracing::info!("dev sandbox: elevated helper not run ({})", args.first().copied().unwrap_or(""));
        return Err(crate::base::seams::SANDBOX_REFUSAL.into());
    }
    let helper = helper_path();
    let limit = crate::os::elevated_wait::limit(args.first().copied());
    if crate::os::windows_tools::is_elevated() {
        use std::process::Stdio;
        let child = crate::base::process::std_command(&helper).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{}: {e}", helper.display()))?;
        let out = crate::os::elevated_wait::output(child, limit, false)?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("helper failed ({})", out.status) } else { err });
    }
    run_as_admin(&helper, args, limit)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// ShellExecuteEx "runas", hidden, waiting up to `limit` for the elevated helper's exit code.
fn run_as_admin(helper: &std::path::Path, args: &[&str], limit: std::time::Duration) -> Result<String, String> {
    // A missing helper: said here, not by the shell's message box, which would hold the caller
    // until someone closes it.
    if !helper.is_file() {
        return Err(format!("the elevated helper is missing ({})", helper.display()));
    }
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW};
    let verb = wide("runas");
    let file = wide(&helper.to_string_lossy());
    let params = wide(&args.iter().map(|a| envkit_platform::restricted::quote_arg(a)).collect::<Vec<_>>().join(" "));
    // SAFETY: every pointer in the struct outlives the call; helper_result closes the process handle.
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = 0; // SW_HIDE
        if ShellExecuteExW(&mut info) == 0 {
            let code = GetLastError() as i32;
            return Err(if code == ERROR_CANCELLED { "the administrator prompt was cancelled".into() } else { format!("could not start the elevated helper (error {code})") });
        }
        if info.hProcess.is_null() {
            return Err("the elevated helper did not start".into());
        }
        helper_result(info.hProcess, limit)
    }
}

/// Waits up to `limit` for the helper and closes its handle either way. One still running then is
/// left alone: this process has no right to end it.
///
/// # Safety
/// `process` is an open process handle with SYNCHRONIZE and query rights; it must not be used after.
unsafe fn helper_result(process: windows_sys::Win32::Foundation::HANDLE, limit: std::time::Duration) -> Result<String, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    let waited = WaitForSingleObject(process, limit.as_millis() as u32);
    let mut code = 1u32;
    let got = GetExitCodeProcess(process, &mut code);
    CloseHandle(process);
    match waited {
        WAIT_TIMEOUT => Err(crate::os::elevated_wait::timed_out(limit)),
        WAIT_OBJECT_0 if got != 0 && code == 0 => Ok(String::new()),
        WAIT_OBJECT_0 if got != 0 => Err(format!("the elevated helper failed (exit {code})")),
        _ => Err("lost track of the elevated helper".into()),
    }
}

/// This process's user as a string SID (`S-1-5-21-…`), for the helper to grant rights to: the
/// elevated helper may run as another account (an administrator's credentials typed into the
/// prompt), so it is told whom to repair for.
pub fn current_user_sid() -> Result<String, String> {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: a token of this process read into an 8-byte aligned buffer; every handle and the
    // string SID are freed.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut buf = vec![0u64; 64];
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr() as *mut c_void, (buf.len() * 8) as u32, &mut len);
        CloseHandle(token);
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut sid) == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let n = (0..).take_while(|i| *sid.add(*i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
        LocalFree(sid as *mut c_void);
        Ok(s)
    }
}

/// Makes the data folder this user's through the elevated helper (`repair-data-dir`): full
/// control for this user, SYSTEM and Administrators and nobody else, on the folder and on
/// everything in it. For a data folder the classic EnvKit created as administrator (this user
/// could not change its files), and for one other accounts can read (data_dir_acl.rs).
pub fn repair_data_dir(root: &std::path::Path) -> Result<String, String> {
    let sid = current_user_sid()?;
    elevate(&["repair-data-dir", &root.to_string_lossy(), &sid])
}

/// Ends the services an earlier EnvKit left running as administrator under this data folder,
/// databases with a clean shutdown, through the elevated helper (`stop-leftovers --pids`: only the
/// processes this app found it can't end, and their children; never its own services).
pub fn stop_elevated_leftovers(root: &std::path::Path, pids: &[u32]) -> Result<String, String> {
    let list = pids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    elevate(&["stop-leftovers", "--pids", &list, &root.to_string_lossy()])
}

/// The hosts block: `electron` when this build runs on the Electron app's data (migration.rs).
/// `plan.keep`: wanted names the helper won't write; their lines in the block stay (`--keep`).
/// `plan.tld`: the configured TLD when it isn't a reserved local one (`--tld`).
pub fn hosts_sync(plan: &crate::os::hosts_file::HostsPlan, electron: bool) -> Result<String, String> {
    elevate(&crate::os::hosts_file::helper_args(plan, electron).iter().map(String::as_str).collect::<Vec<_>>())
}

fn certutil(args: &[&str]) -> Result<String, String> {
    let out = crate::base::process::std_command("certutil").args(args).output().map_err(|e| format!("certutil: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        Ok(text)
    } else {
        Err(text.trim().to_string())
    }
}

/// The CA's thumbprint (SHA-1 of the DER), lowercase hex.
pub fn thumbprint(pem: &str) -> Result<String, String> {
    let der = pem::parse(pem).map_err(|e| e.to_string())?;
    Ok(crate::app::migration::thumbprint(der.contents()))
}

fn in_store(user: bool, thumb: &str) -> bool {
    let mut args = vec!["-store"];
    if user {
        args.push("-user");
    }
    args.extend(["Root", thumb]);
    certutil(&args).is_ok()
}

/// ca.status: {system, user, machine, thumbprint} (system = either store has it).
pub fn trust_status(pem: &str) -> Value {
    match thumbprint(pem) {
        Ok(t) => {
            let (machine, user) = (in_store(false, &t), in_store(true, &t));
            json!({ "system": machine || user, "machine": machine, "user": user, "thumbprint": t, "elevated": crate::os::windows_tools::is_elevated() })
        }
        Err(e) => json!({ "system": false, "error": e }),
    }
}

pub fn system_trusted(pem: &str) -> bool {
    thumbprint(pem).is_ok_and(|t| in_store(false, &t) || in_store(true, &t))
}

/// ca.trust (provisionSiteHostsAndSsl's trust step): caTrustPlan's order, stopping at the first
/// store that takes it.
pub fn trust(pem: &str, ca_path: &std::path::Path) -> Value {
    if crate::base::seams::dev_sandbox() {
        return json!({ "system": { "ok": false, "error": crate::base::seams::SANDBOX_REFUSAL } });
    }
    let Ok(t) = thumbprint(pem) else { return json!({ "system": { "ok": false, "error": "the local CA is unreadable" } }) };
    if in_store(false, &t) || in_store(true, &t) {
        return json!({ "system": { "ok": true, "already": true }, "thumbprint": t });
    }
    let elevated = crate::os::windows_tools::is_elevated();
    let mut user_error = Value::Null;
    if !elevated {
        // installRootCertCurrentUserAsync: Windows asks with its "Security Warning" dialog.
        let path = ca_path.to_string_lossy().to_string();
        match certutil(&["-f", "-addstore", "-user", "Root", &path]) {
            Ok(_) if in_store(true, &t) => return json!({ "system": { "ok": true, "store": "user" }, "thumbprint": t }),
            Ok(_) => user_error = json!("the current user store did not keep it"),
            Err(e) if e.to_lowercase().contains("already") => return json!({ "system": { "ok": true, "store": "user" }, "thumbprint": t }),
            Err(e) => user_error = json!(e),
        }
    }
    let machine = elevate(&["ca-install", &ca_path.to_string_lossy()]);
    json!({
        "system": { "ok": machine.is_ok(), "store": "machine", "error": machine.err() },
        "userError": user_error,
        "thumbprint": t,
    })
}

/// ca.untrust (untrustLocalCa): this CA by thumbprint, from the user store (only when it is
/// there: removing raises a dialog) and from the machine store through the helper.
pub fn untrust(pem: &str) -> Value {
    if crate::base::seams::dev_sandbox() {
        return json!({ "system": { "ok": false, "error": crate::base::seams::SANDBOX_REFUSAL } });
    }
    let Ok(t) = thumbprint(pem) else { return json!({ "system": { "ok": false, "error": "the local CA is unreadable" } }) };
    let user = in_store(true, &t).then(|| certutil(&["-user", "-delstore", "Root", &t]).map(|_| true));
    let machine = if in_store(false, &t) { elevate(&["ca-remove", &t]).map(|_| true) } else { Ok(false) };
    json!({
        "system": { "ok": machine.is_ok(), "removed": machine.as_ref().ok().copied().unwrap_or(false), "error": machine.err() },
        "user": user.map(|r| json!({ "ok": r.is_ok(), "error": r.err() })),
        "thumbprint": t,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::IntoRawHandle;
    use std::time::{Duration, Instant};

    /// The wait on the elevated helper had no end: one that hung kept its caller for ever. The
    /// stand-in runs as this user (no prompt); the wait only has its handle, as with a real one.
    #[test]
    fn a_hung_elevated_helper_is_given_up_with_an_unknown_outcome() {
        let mut child = crate::base::process::std_command("ping").args(["-n", "9", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let begun = Instant::now();
        // SAFETY: a duplicate of the child's handle, handed over and not used again.
        let err = unsafe { helper_result(own_handle(&child), Duration::from_secs(1)) }.unwrap_err();
        assert!(begun.elapsed() < Duration::from_secs(5), "waited {:?}", begun.elapsed());
        assert!(crate::os::elevated_wait::is_timeout(&err), "{err}");
        assert!(child.try_wait().unwrap().is_none(), "the helper is left running");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn a_finished_helper_answers_with_its_exit_code() {
        let run = |code: &str| {
            let mut child = crate::base::process::std_command("cmd").args(["/d", "/c", "exit", code]).spawn().unwrap();
            // SAFETY: as above.
            let res = unsafe { helper_result(own_handle(&child), Duration::from_secs(30)) };
            child.wait().unwrap();
            res
        };
        assert_eq!(run("0"), Ok(String::new()));
        assert_eq!(run("7"), Err("the elevated helper failed (exit 7)".into()));
    }

    /// A handle of its own for the wait to close.
    fn own_handle(child: &std::process::Child) -> windows_sys::Win32::Foundation::HANDLE {
        use std::os::windows::io::AsHandle;
        child.as_handle().try_clone_to_owned().unwrap().into_raw_handle()
    }
}
