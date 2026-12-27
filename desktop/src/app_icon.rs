//! EnvKit Supporter app icons (Electron: src/main/supporter.ts applyAppIcon): the window icon
//! on Windows/Linux, the Dock icon (NSApplication applicationIconImage) and the app bundle's
//! icon (window previews, Finder, Launchpad) on macOS. The PNGs are
//! assets/app-icons/<id>-{256,512}.png, compiled in.

use std::sync::Mutex;
use tauri::AppHandle;
#[cfg(not(target_os = "macos"))]
use tauri::Manager;

static CURRENT: Mutex<String> = Mutex::new(String::new());

/// The icon id shown now ("default" until one is applied).
pub(crate) fn current() -> String {
    let c = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if c.is_empty() {
        "default".into()
    } else {
        c
    }
}

/// The 256 px (window) and 512 px (Dock) PNGs of a supporter icon; None = the shipped icon.
fn pngs(id: &str) -> Option<(&'static [u8], &'static [u8])> {
    Some(match id {
        "gold" => (include_bytes!("../../assets/app-icons/gold-256.png"), include_bytes!("../../assets/app-icons/gold-512.png")),
        "midnight" => (include_bytes!("../../assets/app-icons/midnight-256.png"), include_bytes!("../../assets/app-icons/midnight-512.png")),
        "mono" => (include_bytes!("../../assets/app-icons/mono-256.png"), include_bytes!("../../assets/app-icons/mono-512.png")),
        "outline" => (include_bytes!("../../assets/app-icons/outline-256.png"), include_bytes!("../../assets/app-icons/outline-512.png")),
        _ => return None,
    })
}

/// Applies `id` (an unknown id is the default) and answers the id now shown.
pub(crate) fn apply(app: &AppHandle, id: &str) -> Result<String, String> {
    let pick = pngs(id);
    let id = if pick.is_some() { id } else { "default" };
    #[cfg(not(target_os = "macos"))]
    {
        let img = match pick {
            Some((png, _)) => Some(tauri::image::Image::from_bytes(png).map_err(|e| e.to_string())?),
            None => app.default_window_icon().cloned(),
        };
        if let Some(img) = img {
            for w in app.webview_windows().values() {
                let _ = w.set_icon(img.clone());
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let png = pick.map(|(_, big)| big);
        let _ = app.run_on_main_thread(move || set_dock_icon(png));
    }
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = id.to_string();
    Ok(id.to_string())
}

/// macOS: `[NSApp setApplicationIconImage:]` with the PNG (nil restores the bundle's icon).
#[cfg(target_os = "macos")]
fn set_dock_icon(png: Option<&'static [u8]>) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    // SAFETY: on the main thread (run_on_main_thread). NSData copies the bytes; the NSImage is
    // retained by NSApp; a nil image is documented to restore the default icon.
    unsafe {
        let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        if ns_app.is_null() {
            return;
        }
        let mut image: *mut AnyObject = std::ptr::null_mut();
        if let Some(bytes) = png {
            let data: *mut AnyObject = msg_send![class!(NSData), dataWithBytes: bytes.as_ptr().cast::<std::ffi::c_void>(), length: bytes.len()];
            if !data.is_null() {
                let alloc: *mut AnyObject = msg_send![class!(NSImage), alloc];
                image = msg_send![alloc, initWithData: data];
            }
        }
        let _: () = msg_send![ns_app, setApplicationIconImage: image];
        set_bundle_icon(image, png.is_some());
    }
}

/// macOS: the Dock tile alone isn't enough. Window previews (Dock, Stage Manager), the app
/// switcher's previews, Finder and Launchpad read the icon of the app bundle, so the chosen icon
/// goes on the bundle too (`NSWorkspace setIcon:forFile:`, a custom icon like Finder's Get Info
/// sets) and the default takes it off again. Only for a real `.app` (a dev binary has none).
/// Plain and deep `codesign --verify` and Gatekeeper still accept the app; only `--strict`
/// objects to the icon file at the bundle root. A Tauri update replaces the bundle, and the
/// icon is applied again at launch.
///
/// SAFETY (caller): main thread; `image` is nil or an NSImage.
#[cfg(target_os = "macos")]
unsafe fn set_bundle_icon(image: *mut objc2::runtime::AnyObject, custom: bool) {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
    if bundle.is_null() {
        return;
    }
    let path: *mut AnyObject = msg_send![bundle, bundlePath];
    if path.is_null() {
        return;
    }
    let utf8: *const std::ffi::c_char = msg_send![path, UTF8String];
    if utf8.is_null() {
        return;
    }
    let p = std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned();
    if !p.ends_with(".app") {
        return;
    }
    // Default and no custom icon on the bundle: nothing to undo (and a launch writes nothing).
    if !custom && !std::path::Path::new(&p).join("Icon\r").exists() {
        return;
    }
    let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
    if ws.is_null() {
        return;
    }
    let ok: Bool = msg_send![ws, setIcon: image, forFile: path, options: 0usize];
    if !ok.as_bool() {
        eprintln!("app icon: couldn't set the icon of {p} (read-only location?)");
    }
}

/// `envkit.app.setIcon` (the bridge checks the unlock and stores the choice first).
#[tauri::command]
pub(crate) fn app_set_icon(app: AppHandle, id: String) -> Result<String, String> {
    apply(&app, &id)
}
