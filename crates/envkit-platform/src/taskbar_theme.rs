//! Windows: whether the taskbar (and Start) is light or dark, for the monochrome tray icon
//! (Settings → General → Tray icon). That is `SystemUsesLightTheme` under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`, NOT
//! `AppsUseLightTheme`: Windows lets the two differ ("Custom" mode, dark taskbar with light
//! apps, the Windows 10 default), and the tray sits on the taskbar.
//!
//! [`wait_for_change`] blocks on `RegNotifyChangeKeyValue` until anything under the Themes key
//! changes, so a watcher thread wakes only when the user changes a theme setting: no polling.

/// The registry key the value lives under (HKCU).
pub const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
/// The taskbar / Start value (1 = light, 0 = dark).
pub const VALUE: &str = "SystemUsesLightTheme";

/// `SystemUsesLightTheme` as read: Some(true) light taskbar, Some(false) dark, None when the
/// value is missing or unreadable (older builds, Windows Server without Desktop Experience,
/// any non-Windows OS). Windows' own default for a missing value is a dark taskbar.
pub fn light_taskbar() -> Option<bool> {
    #[cfg(windows)]
    {
        imp::read_dword(PERSONALIZE_KEY, VALUE).map(|v| v != 0)
    }
    #[cfg(not(windows))]
    None
}

/// Blocks until a value under `HKCU\…\Themes` (Personalize included, also when it is created)
/// changes. False when it can't watch (no key, an API failure, not Windows): the caller then
/// falls back to a slow re-read.
pub fn wait_for_change() -> bool {
    #[cfg(windows)]
    {
        imp::wait_for_change(r"Software\Microsoft\Windows\CurrentVersion\Themes")
    }
    #[cfg(not(windows))]
    false
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegGetValueW, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME, RRF_RT_REG_DWORD,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn read_dword(key: &str, value: &str) -> Option<u32> {
        let (key, value) = (wide(key), wide(value));
        let mut data: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: both names are NUL-terminated UTF-16 that outlive the call; `data` is a u32
        // and `size` says so, and RRF_RT_REG_DWORD makes the call refuse any other type.
        let rc = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&mut data as *mut u32).cast(), &mut size)
        };
        (rc == ERROR_SUCCESS).then_some(data)
    }

    pub fn wait_for_change(key: &str) -> bool {
        let key = wide(key);
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY: `key` is NUL-terminated and outlives the call; `h` receives the handle.
        if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_NOTIFY, &mut h) } != ERROR_SUCCESS {
            return false;
        }
        // SAFETY: `h` is the open key from above. Synchronous (no event, fAsynchronous = 0):
        // the call returns when a value or subkey under it changes. The key is closed after.
        let rc = unsafe { RegNotifyChangeKeyValue(h, 1, REG_NOTIFY_CHANGE_LAST_SET | REG_NOTIFY_CHANGE_NAME, std::ptr::null_mut(), 0) };
        // SAFETY: closes the handle opened above, once.
        unsafe { RegCloseKey(h) };
        rc == ERROR_SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_without_panicking() {
        // Whatever the machine says; elsewhere than Windows there is no taskbar to read.
        let v = light_taskbar();
        if !cfg!(windows) {
            assert_eq!(v, None);
            assert!(!wait_for_change());
        }
    }
}
