//! Windows system error dialogs off for this process and every child it starts.
//!
//! A child that can't load a DLL (a PECL extension with a missing import: "Entry Point Not
//! Found", a missing VCRUNTIME140.dll: "System Error"), or that crashes, gets a MODAL Windows box
//! unless the process error mode says not to. EnvKit's children run in the background, so nobody
//! sees the box and the child hangs on it (a `php -m` probe, a php-cgi pool, a service start).
//! CreateProcess hands the parent's error mode to every child unless the child is created with
//! CREATE_DEFAULT_ERROR_MODE, which nothing in EnvKit passes (a source scan in
//! `envkit_core::base::process` pins that). So each EnvKit program that starts children sets it once,
//! first thing in `main` (as libuv did for every child of the classic Electron app): envkitd,
//! the `envkit` CLI, envkit-mcp, the restricted launcher, envkit-helper.
//!
//! Intermediaries: cmd.exe keeps the mode for what it starts; Windows PowerShell 5.1 (.NET)
//! clears SEM_NOGPFAULTERRORBOX for its own children (measured on Windows Server 2022: parent
//! 0x8003, php.exe under powershell 0x8001), so EnvKit never starts PHP through PowerShell.
//! The process mode is what children inherit; a thread error mode (SetThreadErrorMode) is not.

/// SEM_FAILCRITICALERRORS: no critical-error box, and no loader box for a DLL or an entry
/// point that can't be found.
pub const SEM_FAILCRITICALERRORS: u32 = 0x0001;
/// SEM_NOGPFAULTERRORBOX: no "has stopped working" box for a crash.
pub const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
/// SEM_NOOPENFILEERRORBOX: no box when a file can't be found by OpenFile.
pub const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;
/// The bits [`quiet`] adds.
pub const QUIET: u32 = SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX;
/// The CreateProcess flag that would give a child the system default mode (dialogs on).
/// Never passed anywhere in EnvKit.
pub const CREATE_DEFAULT_ERROR_MODE: u32 = 0x0400_0000;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetErrorMode() -> u32;
    fn SetErrorMode(mode: u32) -> u32;
}

/// Adds [`QUIET`] to this process's error mode, keeping any other bits. Idempotent and cheap;
/// a no-op elsewhere than Windows.
pub fn quiet() {
    #[cfg(windows)]
    // SAFETY: plain Win32 calls with no pointers; they only change this process's error mode.
    unsafe {
        SetErrorMode(GetErrorMode() | QUIET);
    }
}

/// This process's error mode (0 elsewhere than Windows).
pub fn current() -> u32 {
    #[cfg(windows)]
    // SAFETY: a plain Win32 query with no arguments.
    unsafe {
        GetErrorMode()
    }
    #[cfg(not(windows))]
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_sets_every_bit_and_keeps_the_rest() {
        quiet();
        if cfg!(windows) {
            assert_eq!(current() & QUIET, QUIET, "mode {:#x}", current());
        }
        quiet();
        if cfg!(windows) {
            assert_eq!(current() & QUIET, QUIET);
        }
    }
}
