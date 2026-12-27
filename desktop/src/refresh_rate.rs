//! macOS: run the webviews at the display's refresh rate, as Electron (Chromium) does.
//!
//! WKWebView holds a page's rendering updates (requestAnimationFrame, CSS animations and
//! transitions, scrolling repaints) near 60 fps on every display through WebKit's internal
//! feature `PreferPageRenderingUpdatesNear60FPSEnabled` (on by default; listed by
//! `+[WKPreferences _features]` on macOS 27 as "Prefer Page Rendering Updates near 60fps").
//! With it off, WebKit follows the screen's own rate: 120 on a 120 Hz external display or a
//! ProMotion panel, 60 on a 60 Hz one. Only the cap changes: a page that animates nothing still
//! asks for no frames, so an idle window stays idle.
//!
//! The switch only works on the configuration a WKWebView is CREATED with. Turning it off on a
//! live view's preferences (with or without a reload, or a screen-change notification) kept the
//! page at 60 fps when measured on a 120 Hz ASUS VG249, while a view made from a configuration
//! with it off ran at ~120. So the windows are built with such a configuration
//! (`WebviewWindowBuilder::with_webview_configuration`).
//!
//! The feature API is private (`_features`, `_setEnabled:forFeature:`): every selector is checked
//! with `respondsToSelector:` and an older macOS (EnvKit supports 12) that lacks either the API or
//! the feature gets no configuration at all, so wry builds its default view (60 fps).

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{msg_send, sel, MainThreadMarker};
use objc2_web_kit::{WKWebViewConfiguration, WKWebsiteDataStore};

const FEATURE: &std::ffi::CStr = c"PreferPageRenderingUpdatesNear60FPSEnabled";

/// A WKWebViewConfiguration with the 60 fps preference off, or None when this macOS has no such
/// switch. `incognito` gives it a non-persistent data store: wry does not set the data store on a
/// configuration it is handed (it takes the configuration's own), so the store `isolated()` asks
/// for has to be set here.
/// ENVKIT_WEBVIEW_60FPS=1 keeps WebKit's default (the cap on): an A/B switch for measuring.
pub(crate) fn configuration(mtm: MainThreadMarker, incognito: bool) -> Option<Retained<WKWebViewConfiguration>> {
    if std::env::var_os("ENVKIT_WEBVIEW_60FPS").is_some_and(|v| v == "1") {
        return None;
    }
    // SAFETY: on the main thread (the marker). Private selectors are only sent after
    // respondsToSelector: confirms them; `_features` returns an NSArray of _WKFeature, whose
    // `key` is an NSString; every pointer is checked for null before use.
    unsafe {
        let class = AnyClass::get(c"WKPreferences")?;
        let has_features: Bool = msg_send![class, respondsToSelector: sel!(_features)];
        if !has_features.as_bool() {
            return None;
        }
        let config = WKWebViewConfiguration::new(mtm);
        let prefs = config.preferences();
        let prefs: &AnyObject = &prefs;
        let can_set: Bool = msg_send![prefs, respondsToSelector: sel!(_setEnabled:forFeature:)];
        if !can_set.as_bool() {
            return None;
        }
        let features: *mut AnyObject = msg_send![class, _features];
        let features = features.as_ref()?;
        let wanted: *mut AnyObject = msg_send![objc2::class!(NSString), stringWithUTF8String: FEATURE.as_ptr()];
        let wanted = wanted.as_ref()?;
        let count: usize = msg_send![features, count];
        let mut found = false;
        for i in 0..count {
            let feature: *mut AnyObject = msg_send![features, objectAtIndex: i];
            let Some(feature) = feature.as_ref() else { continue };
            let has_key: Bool = msg_send![feature, respondsToSelector: sel!(key)];
            if !has_key.as_bool() {
                continue;
            }
            let key: *mut AnyObject = msg_send![feature, key];
            let Some(key) = key.as_ref() else { continue };
            let same: Bool = msg_send![key, isEqualToString: wanted];
            if same.as_bool() {
                let _: () = msg_send![prefs, _setEnabled: Bool::NO, forFeature: feature];
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
        if incognito {
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(mtm));
        }
        Some(config)
    }
}

/// `configuration()` from any thread: on the main thread directly, else through the event loop
/// (a log window is built from an async command). None when the main thread doesn't answer in
/// 2 s or the switch is missing: the window is then built as before (60 fps).
pub(crate) fn configuration_for<R: tauri::Runtime>(app: &tauri::AppHandle<R>, incognito: bool) -> Option<Retained<WKWebViewConfiguration>> {
    if let Some(mtm) = MainThreadMarker::new() {
        return configuration(mtm, incognito);
    }
    /// Carries the configuration back from the main thread. WKWebViewConfiguration is
    /// main-thread-only in Swift, but the value is only moved here and handed to the builder,
    /// which creates the webview on the main thread; retain/release are thread-safe.
    struct Handoff(Option<Retained<WKWebViewConfiguration>>);
    // SAFETY: see above; the object is never messaged off the main thread.
    unsafe impl Send for Handoff {}
    let (tx, rx) = std::sync::mpsc::channel::<Handoff>();
    app.run_on_main_thread(move || {
        let _ = tx.send(Handoff(MainThreadMarker::new().and_then(|mtm| configuration(mtm, incognito))));
    })
    .ok()?;
    rx.recv_timeout(std::time::Duration::from_secs(2)).ok()?.0
}
