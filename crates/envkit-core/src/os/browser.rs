//! Settings → Startup → Browser (`general.browser`, envkit-releases#272): the browser EnvKit opens
//! links and sites in, when it is not the system's default. Only an id from [`BROWSERS`] is
//! stored, never a path or a command: the program is looked up again at each open. Unset, unknown
//! or no longer installed = the system's default browser.

use std::path::{Path, PathBuf};

/// One browser: how each OS knows it.
struct Browser {
    id: &'static str,
    name: &'static str,
    /// Its key under `SOFTWARE\Clients\StartMenuInternet` (Windows), without the install suffix
    /// some add (`Firefox-308046B0AF4A39CB`, `Google Chrome.<user hash>`). "" = none.
    win_key: &'static str,
    /// Its application name (macOS). "" = none.
    mac_app: &'static str,
    /// Its commands on PATH (Linux).
    linux: &'static [&'static str],
}

const fn b(id: &'static str, name: &'static str, win_key: &'static str, mac_app: &'static str, linux: &'static [&'static str]) -> Browser {
    Browser { id, name, win_key, mac_app, linux }
}

const BROWSERS: &[Browser] = &[
    b("chrome", "Google Chrome", "Google Chrome", "Google Chrome", &["google-chrome-stable", "google-chrome"]),
    b("firefox", "Firefox", "Firefox", "Firefox", &["firefox"]),
    b("edge", "Microsoft Edge", "Microsoft Edge", "Microsoft Edge", &["microsoft-edge-stable", "microsoft-edge"]),
    b("safari", "Safari", "", "Safari", &[]),
    b("brave", "Brave", "Brave", "Brave Browser", &["brave-browser", "brave"]),
    b("opera", "Opera", "OperaStable", "Opera", &["opera"]),
    b("vivaldi", "Vivaldi", "Vivaldi", "Vivaldi", &["vivaldi-stable", "vivaldi"]),
    b("chromium", "Chromium", "Chromium", "Chromium", &["chromium", "chromium-browser"]),
    b("librewolf", "LibreWolf", "LibreWolf", "LibreWolf", &["librewolf"]),
];

/// An installed browser: its program (Windows, Linux) or `.app` folder (macOS).
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub id: &'static str,
    pub name: &'static str,
    pub path: PathBuf,
}

/// `general.browser` from config.toml text; None = the system default.
pub fn setting(config_toml: &str) -> Option<String> {
    toml::from_str::<toml::Value>(config_toml).ok()?.get("general")?.get("browser")?.as_str().map(str::to_string).filter(|v| !v.is_empty())
}

/// "System default" (`browser: ""`) removes the key rather than saving an empty one.
pub fn normalize_setting(general: &mut serde_json::Map<String, serde_json::Value>) {
    if general.get("browser").and_then(serde_json::Value::as_str) == Some("") {
        general.insert("browser".into(), serde_json::Value::Null);
    }
}

/// The program of a registered open command: `"C:\…\chrome.exe" --flag`, or unquoted up to `.exe`.
fn program(command: &str) -> Option<PathBuf> {
    let c = command.trim();
    let exe = match c.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => c.get(..c.to_ascii_lowercase().find(".exe")? + 4)?,
    };
    exe.to_ascii_lowercase().ends_with(".exe").then(|| PathBuf::from(exe))
}

/// Whether a StartMenuInternet key is this browser's own, not another channel's ("Google Chrome
/// Beta" is not "Google Chrome").
fn is_key(key: &str, win_key: &str) -> bool {
    !win_key.is_empty() && key.strip_prefix(win_key).is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.']))
}

/// The browsers in `(StartMenuInternet key, its open command)` pairs.
fn from_registry(registered: &[(String, String)], exists: impl Fn(&Path) -> bool) -> Vec<Installed> {
    let commands: Vec<(&str, PathBuf)> = registered.iter().filter_map(|(key, command)| Some((key.as_str(), program(command).filter(|p| exists(p))?))).collect();
    BROWSERS
        .iter()
        .filter_map(|b| commands.iter().find(|(k, _)| is_key(k, b.win_key)).map(|(_, p)| Installed { id: b.id, name: b.name, path: p.clone() }))
        .collect()
}

/// Registry strings read through the wide API. reg.exe prints them in the console's code page, so
/// a browser installed for one user (`C:\Users\Zoë\AppData\Local\…`) came back with a broken
/// path that doesn't exist, and was not offered.
#[cfg(windows)]
mod registry {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, KEY_READ, RRF_RT_REG_SZ};

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain([0]).collect()
    }

    /// The names of the keys right under `path`.
    pub fn subkeys(root: HKEY, path: &str) -> Vec<String> {
        let mut out = vec![];
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `path` is NUL-terminated and `key` is written only on success, then closed below.
        if unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
            return out;
        }
        for i in 0.. {
            // A key name has at most 255 characters.
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: `len` is the buffer's size; the unused outputs may be null.
            if unsafe { RegEnumKeyExW(key, i, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) } != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        // SAFETY: opened above.
        unsafe { RegCloseKey(key) };
        out
    }

    /// The default value of `path`, a string (a REG_EXPAND_SZ comes back expanded).
    pub fn default_value(root: HKEY, path: &str) -> Option<String> {
        let mut buf = vec![0u16; 4096];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: `bytes` is the buffer's size in bytes; a longer value is an error, not an overrun.
        let r = unsafe { RegGetValueW(root, wide(path).as_ptr(), std::ptr::null(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes) };
        (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(buf[..bytes as usize / 2].split(|c| *c == 0).next().unwrap_or_default()))
    }
}

/// Every registered browser's open command under `base`, this user's own first.
#[cfg(windows)]
fn registered(base: &str) -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .flat_map(|root| registry::subkeys(root, base).into_iter().filter_map(move |k| registry::default_value(root, &format!(r"{base}\{k}\shell\open\command")).map(|c| (k, c))))
        .collect()
}

#[cfg(not(windows))]
fn registered(_: &str) -> Vec<(String, String)> {
    vec![]
}

/// The browsers whose application is in one of `dirs` (macOS).
fn from_mac_apps(dirs: &[PathBuf], exists: impl Fn(&Path) -> bool) -> Vec<Installed> {
    BROWSERS
        .iter()
        .filter(|b| !b.mac_app.is_empty())
        .filter_map(|b| dirs.iter().map(|d| d.join(format!("{}.app", b.mac_app))).find(|p| exists(p)).map(|path| Installed { id: b.id, name: b.name, path }))
        .collect()
}

/// The browsers with a command `which` finds (Linux).
fn from_path(which: impl Fn(&str) -> Option<PathBuf>) -> Vec<Installed> {
    BROWSERS.iter().filter_map(|b| b.linux.iter().find_map(|c| which(c)).map(|path| Installed { id: b.id, name: b.name, path })).collect()
}

/// The installed browsers, in [`BROWSERS`] order. Reads the registry or the disk: not on an async thread.
pub fn installed() -> Vec<Installed> {
    if cfg!(windows) {
        from_registry(&registered(r"SOFTWARE\Clients\StartMenuInternet"), |p| p.is_file())
    } else if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Applications"));
        let dirs: Vec<PathBuf> = [Some(PathBuf::from("/Applications")), home].into_iter().flatten().collect();
        from_mac_apps(&dirs, |p| p.exists())
    } else {
        from_path(crate::base::user_path::which)
    }
}

/// The program and arguments that open `url` in `chosen`; None when it is not installed.
fn command(chosen: &str, url: &str, installed: &[Installed], mac: bool) -> Option<(PathBuf, Vec<std::ffi::OsString>)> {
    let found = installed.iter().find(|b| b.id == chosen)?;
    Some(if mac { ("open".into(), vec!["-a".into(), found.path.clone().into(), url.into()]) } else { (found.path.clone(), vec![url.into()]) })
}

/// Opens a web link in the browser chosen in Settings. False = nothing was started (none chosen,
/// not installed any more, not a web link): the caller uses the system default.
pub fn open_in_chosen(config_file: &Path, url: &str) -> bool {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return false;
    }
    let Some(chosen) = std::fs::read_to_string(config_file).ok().and_then(|t| setting(&t)) else { return false };
    command(&chosen, url, &installed(), cfg!(target_os = "macos")).is_some_and(|(program, args)| crate::os::editor::spawn_detached(&program, &args))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chrome, Firefox (suffixed), IE and Edge as a Windows Server 2022 machine registers them,
    /// with a second Chrome channel.
    fn reg() -> Vec<(String, String)> {
        [
            ("Google Chrome Beta", r#""C:\Program Files\Google\Chrome Beta\Application\chrome.exe""#),
            ("Google Chrome", r#""C:\Program Files\Google\Chrome\Application\chrome.exe""#),
            ("Firefox-308046B0AF4A39CB", r#""C:\Program Files\Mozilla Firefox\firefox.exe""#),
            ("IEXPLORE.EXE", r"C:\Program Files\Internet Explorer\iexplore.exe"),
            ("Microsoft Edge", r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe""#),
        ]
        .map(|(k, c)| (k.to_string(), c.to_string()))
        .to_vec()
    }

    fn ids(list: &[Installed]) -> Vec<&str> {
        list.iter().map(|b| b.id).collect()
    }

    #[test]
    fn windows_browsers_come_from_their_registration() {
        let all = from_registry(&reg(), |_| true);
        assert_eq!(ids(&all), ["chrome", "firefox", "edge"], "no Internet Explorer, no other channel");
        assert_eq!(all[0].path, PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        // Uninstalled, but its keys stayed.
        assert_eq!(ids(&from_registry(&reg(), |p| !p.to_string_lossy().contains("Mozilla"))), ["chrome", "edge"]);
        assert!(from_registry(&[], |_| true).is_empty());
    }

    /// A browser installed for one user whose name isn't ASCII: its path has to come back letter by
    /// letter, also for letters the console's code page doesn't have.
    #[cfg(windows)]
    #[test]
    fn a_users_own_browser_is_read_whatever_letters_the_path_has() {
        let base = format!(r"SOFTWARE\EnvKitTest\browser-{}", std::process::id());
        let command = "\"C:\\Users\\Zoë مثال Łukasz\\AppData\\Local\\Google\\Chrome\\Application\\chrome.exe\"";
        let reg = |args: &[&str]| std::process::Command::new("reg.exe").args(args).output().unwrap().status.success();
        let key = format!(r"HKCU\{base}");
        assert!(reg(&["add", &format!(r"{key}\Google Chrome\shell\open\command"), "/ve", "/d", command, "/f"]));
        let list = registered(&base);
        let removed = reg(&["delete", &key, "/f"]);
        assert_eq!(list, [("Google Chrome".to_string(), command.to_string())]);
        let found = from_registry(&list, |_| true);
        assert_eq!((found[0].id, found[0].path.clone()), ("chrome", PathBuf::from(command.trim_matches('"'))));
        assert!(removed && registered(&base).is_empty());
    }

    #[test]
    fn a_registered_command_gives_its_program() {
        assert_eq!(program(r#" "C:\a b\x.exe" --single-argument %1"#), Some(PathBuf::from(r"C:\a b\x.exe")));
        assert_eq!(program(r"C:\a b\X.EXE -extoff"), Some(PathBuf::from(r"C:\a b\X.EXE")));
        assert_eq!(program(r#""C:\a\run.cmd""#), None);
        assert_eq!(program(""), None);
    }

    #[test]
    fn mac_and_linux_list_what_is_installed() {
        let dirs = [PathBuf::from("/Applications"), PathBuf::from("/Users/z/Applications")];
        let mac = from_mac_apps(&dirs, |p| p == dirs[0].join("Safari.app") || p == dirs[1].join("Brave Browser.app"));
        assert_eq!(ids(&mac), ["safari", "brave"]);
        let linux = from_path(|c| ["google-chrome", "firefox"].contains(&c).then(|| PathBuf::from("/usr/bin").join(c)));
        assert_eq!(ids(&linux), ["chrome", "firefox"]);
    }

    /// envkit-releases#272: "I'm using Firefox as my default browser on Windows, it would be great
    /// to be able to set Chrome as a default browser in EnvKit."
    #[test]
    fn the_chosen_browser_gets_the_link_and_a_missing_one_falls_back() {
        let list = from_registry(&reg(), |_| true);
        let chosen = setting("[general]\nbrowser = \"chrome\"\n").unwrap();
        let (exe, args) = command(&chosen, "https://shop.test", &list, false).unwrap();
        assert_eq!((exe, args), (list[0].path.clone(), vec!["https://shop.test".into()]));
        let (exe, args) = command("chrome", "https://shop.test", &list, true).unwrap();
        assert_eq!((exe, args), ("open".into(), vec!["-a".into(), list[0].path.clone().into(), "https://shop.test".into()]));
        assert_eq!(command("vivaldi", "https://shop.test", &list, false), None, "not installed");
        assert_eq!(command(r"C:\evil.exe", "https://shop.test", &list, false), None, "an id, never a program");
    }

    #[test]
    fn unset_or_unreadable_is_the_system_default() {
        assert_eq!(setting("[general]\nbrowser = \"\"\n"), None);
        assert_eq!(setting("[general]\n"), None);
        assert_eq!(setting("nope ["), None);
        assert!(!open_in_chosen(Path::new("/no/such/config.toml"), "https://shop.test"));
        assert!(!open_in_chosen(Path::new("/no/such/config.toml"), "windowsdefender://appbrowser"));
    }
}
