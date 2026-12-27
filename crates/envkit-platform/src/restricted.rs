//! Starting a program without administrator rights, the way PostgreSQL's pg_ctl does
//! (`CreateRestrictedProcess`): `postgres.exe` refuses to run in an elevated session ("Execution of
//! PostgreSQL by a user with administrative permissions is not permitted"), and the Electron app
//! starts it through pg_ctl for exactly that reason. The supervisor runs services marked
//! `restricted` as `<this exe> --envkit-restricted <program> <args…>`; that process makes a copy of
//! its token with Administrators and Power Users deny-only and every privilege but traverse
//! removed, starts the program with it on the same std handles and in the same (hidden) console,
//! waits, and exits with its code. Being the supervisor's child, it sits in the service's job, and
//! so does the program.

use std::ffi::OsString;

/// The marker argument; anything after it is the program and its arguments.
pub const MARKER: &str = "--envkit-restricted";

/// Runs the restricted launch when this process was started for it, and never returns then.
/// A no-op otherwise, and always on other systems. Call it first thing in `main`.
pub fn run_if_asked() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(MARKER)) {
        return;
    }
    let rest: Vec<OsString> = args.collect();
    // The service it starts inherits this mode (envkitd's, already quiet; set again so the
    // launcher never depends on how it was started).
    crate::error_mode::quiet();
    #[cfg(windows)]
    let code = imp::run(&rest);
    #[cfg(not(windows))]
    let code = {
        let _ = rest;
        eprintln!("{MARKER} is only used on Windows");
        2
    };
    std::process::exit(code);
}

/// One argument quoted for a Windows command line (the rules `CommandLineToArgvW` and the C
/// runtime parse back): quotes only when needed, backslashes doubled before a quote.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStrExt;

    use std::ffi::c_void;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, SetHandleInformation, GENERIC_ALL, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::{
        SetEntriesInAclW, EXPLICIT_ACCESS_W, GRANT_ACCESS, TRUSTEE_IS_SID, TRUSTEE_IS_USER,
    };
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, CreateRestrictedToken, FreeSid, GetTokenInformation, SetTokenInformation, TokenDefaultDacl,
        TokenUser, ACL, DISABLE_MAX_PRIVILEGE, NO_INHERITANCE, PSID, SID_AND_ATTRIBUTES, SID_IDENTIFIER_AUTHORITY,
        TOKEN_ALL_ACCESS, TOKEN_DEFAULT_DACL, TOKEN_USER,
    };
    use windows_sys::Win32::System::Console::{GetConsoleCP, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    use windows_sys::Win32::System::Threading::{
        CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
        INFINITE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
    };

    const NT_AUTHORITY: SID_IDENTIFIER_AUTHORITY = SID_IDENTIFIER_AUTHORITY { Value: [0, 0, 0, 0, 0, 5] };
    const BUILTIN_DOMAIN: u32 = 32;
    const ALIAS_ADMINS: u32 = 544;
    const ALIAS_POWER_USERS: u32 = 547;

    /// pg_ctl's AddUserToTokenDacl: with Administrators deny-only, what the program creates
    /// (popen's pipes) would get a default DACL that names only Administrators, which it can no
    /// longer use ("could not execute command … Permission denied"). Grant the user too.
    unsafe fn add_user_to_default_dacl(token: HANDLE) -> bool {
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut user = vec![0u8; len as usize];
        if GetTokenInformation(token, TokenUser, user.as_mut_ptr().cast(), len, &mut len) == 0 {
            return false;
        }
        let sid = (*(user.as_ptr() as *const TOKEN_USER)).User.Sid;
        len = 0;
        GetTokenInformation(token, TokenDefaultDacl, std::ptr::null_mut(), 0, &mut len);
        let mut old = vec![0u8; len.max(1) as usize];
        if GetTokenInformation(token, TokenDefaultDacl, old.as_mut_ptr().cast(), len, &mut len) == 0 {
            return false;
        }
        let old_acl = (*(old.as_ptr() as *const TOKEN_DEFAULT_DACL)).DefaultDacl;
        let mut ea: EXPLICIT_ACCESS_W = std::mem::zeroed();
        ea.grfAccessPermissions = GENERIC_ALL;
        ea.grfAccessMode = GRANT_ACCESS;
        ea.grfInheritance = NO_INHERITANCE;
        ea.Trustee.TrusteeForm = TRUSTEE_IS_SID;
        ea.Trustee.TrusteeType = TRUSTEE_IS_USER;
        ea.Trustee.ptstrName = sid as *mut u16;
        let mut new_acl: *mut ACL = std::ptr::null_mut();
        if SetEntriesInAclW(1, &ea, old_acl, &mut new_acl) != 0 {
            return false;
        }
        let dacl = TOKEN_DEFAULT_DACL { DefaultDacl: new_acl };
        let ok = SetTokenInformation(token, TokenDefaultDacl, &dacl as *const _ as *const c_void, std::mem::size_of::<TOKEN_DEFAULT_DACL>() as u32);
        LocalFree(new_acl as _);
        ok != 0
    }

    fn builtin_sid(alias: u32) -> Option<PSID> {
        let mut sid: PSID = std::ptr::null_mut();
        let ok = unsafe { AllocateAndInitializeSid(&NT_AUTHORITY, 2, BUILTIN_DOMAIN, alias, 0, 0, 0, 0, 0, 0, &mut sid) };
        (ok != 0).then_some(sid)
    }

    /// Set on the copy of the launcher [`run`] starts to get a hidden console.
    const RELAUNCHED: &str = "ENVKIT_RESTRICTED_RELAUNCHED";
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// This launcher again, with the same arguments and std handles but a hidden console of its
    /// own (CREATE_NO_WINDOW, under this process's own token, where a new console works), and its
    /// exit code. For a launcher started without a console (DETACHED_PROCESS).
    fn relaunch_with_hidden_console(argv: &[OsString]) -> i32 {
        use std::os::windows::process::CommandExt;
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(e) => {
                eprintln!("{}: no path to this program ({e})", super::MARKER);
                return 2;
            }
        };
        match std::process::Command::new(exe).arg(super::MARKER).args(argv).env(RELAUNCHED, "1").creation_flags(CREATE_NO_WINDOW).status() {
            Ok(status) => status.code().unwrap_or(1),
            Err(e) => {
                eprintln!("{}: could not start a launcher with a hidden console ({e})", super::MARKER);
                2
            }
        }
    }

    pub fn run(argv: &[OsString]) -> i32 {
        let Some(program) = argv.first() else {
            eprintln!("{}: no program", super::MARKER);
            return 2;
        };
        // The program must get a hidden console (see the flags below). A launcher without one
        // starts a copy of itself that has one and waits for it.
        let has_console = unsafe { GetConsoleCP() } != 0;
        let relaunched = std::env::var_os(RELAUNCHED).is_some();
        if !has_console && !relaunched {
            return relaunch_with_hidden_console(argv);
        }
        if relaunched {
            // Not the program's business (it inherits this process's environment).
            std::env::remove_var(RELAUNCHED);
        }
        let line: Vec<String> = argv.iter().map(|a| super::quote_arg(&a.to_string_lossy())).collect();
        let mut cmdline: Vec<u16> = std::ffi::OsStr::new(&line.join(" ")).encode_wide().chain(std::iter::once(0)).collect();
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token) == 0 {
                eprintln!("{}: OpenProcessToken failed ({})", super::MARKER, std::io::Error::last_os_error());
                return 2;
            }
            let (Some(admins), Some(power)) = (builtin_sid(ALIAS_ADMINS), builtin_sid(ALIAS_POWER_USERS)) else {
                CloseHandle(token);
                eprintln!("{}: AllocateAndInitializeSid failed", super::MARKER);
                return 2;
            };
            let disable = [SID_AND_ATTRIBUTES { Sid: admins, Attributes: 0 }, SID_AND_ATTRIBUTES { Sid: power, Attributes: 0 }];
            let mut restricted: HANDLE = std::ptr::null_mut();
            let ok = CreateRestrictedToken(token, DISABLE_MAX_PRIVILEGE, 2, disable.as_ptr(), 0, std::ptr::null(), 0, std::ptr::null(), &mut restricted);
            FreeSid(admins);
            FreeSid(power);
            CloseHandle(token);
            if ok == 0 {
                eprintln!("{}: CreateRestrictedToken failed ({})", super::MARKER, std::io::Error::last_os_error());
                return 2;
            }
            if !add_user_to_default_dacl(restricted) {
                eprintln!("{}: could not add the user to the token's default DACL ({})", super::MARKER, std::io::Error::last_os_error());
            }
            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            si.dwFlags = STARTF_USESTDHANDLES;
            for (which, slot) in [(STD_INPUT_HANDLE, &mut si.hStdInput), (STD_OUTPUT_HANDLE, &mut si.hStdOutput), (STD_ERROR_HANDLE, &mut si.hStdError)] {
                let h = GetStdHandle(which);
                if !h.is_null() && h != INVALID_HANDLE_VALUE {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
                    *slot = h;
                }
            }
            // The program shares this launcher's console, as pg_ctl's CreateRestrictedProcess does.
            // That console is hidden: the supervisor starts the launcher with CREATE_NO_WINDOW, and
            // a launcher started without one has relaunched itself with one (above). Every console
            // program the service starts in turn (postgres's backends, checkpointer, io workers…)
            // attaches to it too. With no console at all (DETACHED_PROCESS)
            // each of those gets a new console window of its own: 10+ windows, and closing one
            // ends that process with 0xC000013A and crashes the server (#203, #206). A new hidden
            // console of its own (CREATE_NO_WINDOW) under the restricted token failed to initialise
            // (0xc0000142), so that is only the last resort, when even the relaunched copy has no
            // console: never DETACHED_PROCESS.
            let flags = if has_console { 0 } else { CREATE_NO_WINDOW };
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
            let made = CreateProcessAsUserW(
                restricted,
                std::ptr::null(),
                cmdline.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                flags,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            );
            CloseHandle(restricted);
            if made == 0 {
                eprintln!("{}: could not start {}: {}", super::MARKER, program.to_string_lossy(), std::io::Error::last_os_error());
                return 2;
            }
            CloseHandle(pi.hThread);
            WaitForSingleObject(pi.hProcess, INFINITE);
            let mut code = 1u32;
            GetExitCodeProcess(pi.hProcess, &mut code);
            CloseHandle(pi.hProcess);
            code as i32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::quote_arg;

    #[test]
    fn quotes_like_the_c_runtime_parses() {
        assert_eq!(quote_arg("-D"), "-D");
        assert_eq!(quote_arg(r"C:\data dir\data"), r#""C:\data dir\data""#);
        assert_eq!(quote_arg("unix_socket_directories="), "unix_socket_directories=");
        assert_eq!(quote_arg(""), r#""""#);
        assert_eq!(quote_arg(r#"a"b"#), r#""a\"b""#);
        assert_eq!(quote_arg(r"C:\x y\"), r#""C:\x y\\""#);
    }
}
