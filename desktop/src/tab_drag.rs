//! Tab drags between windows (Files and Servers tabs), as Chrome does them:
//! - a drag ghost: a small transparent, borderless, always-on-top, click-through window that never
//!   takes the focus (`tab-ghost`, `ghost.html`), moved to the pointer from here at ~60 fps while a
//!   tab is out of its window, so it shows over the desktop and other windows instead of being cut
//!   off at the window's edge. Its text says what letting go does ("Drop to move here" over another
//!   EnvKit window that takes the tab, else "Let go to open in a new window");
//! - the drop marker: the EnvKit window under the pointer is told where the pointer is
//!   (`app.tabDragOver`, page pixels) so its tab strip shows where the tab lands;
//! - what a moving tab carries (`tab_carry`): its listing, selection, scroll, panel state, so it
//!   shows at once in the window it lands in and refreshes there in the background. Kept here for a
//!   minute, sent to every open window and written into a new window's first script.
//!
//! The page drives the drag (start when the tab first leaves its window, out/in, end); a drag the
//! page never ends stops by itself after MAX_DRAG.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use envkit_core::base::sync::Lock;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

const GHOST: &str = "tab-ghost";
/// The ghost window (logical pixels): room for the chip and its shadow.
const GHOST_SIZE: (f64, f64) = (340.0, 52.0);
/// The ghost's corner from the pointer (logical pixels), as a cursor's tooltip sits.
const OFFSET: (f64, f64) = (12.0, 8.0);
const TICK: Duration = Duration::from_millis(16);
/// The windows' places are read again this often (one may have come to the front).
const RECTS_EVERY: Duration = Duration::from_millis(250);
/// The ghost's text is sent again this often (the first sends can land before its page loaded).
const RESEND_EVERY: Duration = Duration::from_millis(300);
const MAX_DRAG: Duration = Duration::from_secs(120);
const CARRY_TTL: Duration = Duration::from_secs(60);
const CARRY_MAX: usize = 32;
const CARRY_BYTES: usize = 8 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Files,
    Ssh,
}

impl Kind {
    fn parse(s: &str) -> Option<Kind> {
        match s {
            "files" => Some(Kind::Files),
            "ssh" => Some(Kind::Ssh),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Kind::Files => "files",
            Kind::Ssh => "ssh",
        }
    }
    /// A window that takes this kind of tab: main, or a torn-off window of the same kind.
    fn takes(self, label: &str) -> bool {
        label == "main"
            || match self {
                Kind::Files => crate::files_win::is_files_window(label),
                Kind::Ssh => crate::ssh::is_ssh_window(label),
            }
    }
}

#[derive(Clone)]
struct Drag {
    id: u64,
    source: String,
    kind: Kind,
    out: bool,
    name: String,
    hint_new: String,
    hint_move: String,
    theme: &'static str,
    rtl: bool,
}

#[derive(Default)]
pub(crate) struct State {
    next: AtomicU64,
    drag: Mutex<Option<Drag>>,
    /// The window last told the pointer is over it (told `leave` when it moves on or the drag ends).
    over: Mutex<Option<String>>,
    carry: Mutex<Vec<(String, Instant, Value)>>,
}

/// What the ghost shows: hidden while the tab is inside its own window (the page draws the drag
/// there), "move here" over a window that takes it, else "a new window".
pub(crate) fn ghost_view(out: bool, target: Option<&str>) -> (bool, bool) {
    (out, out && target.is_some())
}

/// The ghost window's top-left (physical pixels) for the pointer at `p`: below and after it, or
/// before it right to left.
pub(crate) fn ghost_at(p: (f64, f64), scale: f64, rtl: bool) -> (i32, i32) {
    let x = if rtl { p.0 - (GHOST_SIZE.0 + OFFSET.0) * scale } else { p.0 + OFFSET.0 * scale };
    let y = p.1 + OFFSET.1 * scale;
    (x.round() as i32, y.round() as i32)
}

/// The pointer at screen `p` in a window whose page starts at `inner` (physical), in page pixels.
pub(crate) fn page_point(p: (f64, f64), inner: (f64, f64), scale: f64) -> (f64, f64) {
    let s = if scale > 0.0 { scale } else { 1.0 };
    (((p.0 - inner.0) / s).round(), ((p.1 - inner.1) / s).round())
}

/// A carried tab's key: `files:<id>` or `ssh:<id>`, short, no control characters.
pub(crate) fn carry_key_ok(key: &str) -> bool {
    (key.starts_with("files:") || key.starts_with("ssh:")) && key.len() <= 256 && !key.chars().any(|c| c.is_control())
}

/// The kept carries after adding `key` now: one per key (the newest), none older than CARRY_TTL,
/// at most CARRY_MAX (the oldest go).
fn keep_carry(list: &mut Vec<(String, Instant, Value)>, key: String, value: Value, now: Instant) {
    list.retain(|(k, at, _)| *k != key && now.duration_since(*at) < CARRY_TTL);
    list.push((key, now, value));
    if list.len() > CARRY_MAX {
        let extra = list.len() - CARRY_MAX;
        list.drain(..extra);
    }
}

/// A tab moving to another window: what it showed. Every window hears it (`app.tabCarry`); a
/// window opened in the next minute gets it in its first script (`carry_script`).
#[tauri::command]
pub(crate) fn tab_carry(app: AppHandle, key: String, value: Value) -> Result<(), String> {
    if !carry_key_ok(&key) {
        return Err("not a tab".into());
    }
    if serde_json::to_vec(&value).map(|v| v.len()).unwrap_or(usize::MAX) > CARRY_BYTES {
        return Err("too large".into());
    }
    let st = app.state::<State>();
    keep_carry(&mut st.carry.guard(), key.clone(), value.clone(), Instant::now());
    app.emit(crate::EVENT, json!({ "type": "app.tabCarry", "data": { "key": key, "value": value } })).map_err(|e| e.to_string())
}

/// `window.__envkitCarry = {…}` for a new window's first script: the carries of the last minute.
pub(crate) fn carry_script(app: &AppHandle) -> String {
    let st = app.state::<State>();
    let now = Instant::now();
    let map: serde_json::Map<String, Value> = st.carry.guard().iter().filter(|(_, at, _)| now.duration_since(*at) < CARRY_TTL).map(|(k, _, v)| (k.clone(), v.clone())).collect();
    format!("window.__envkitCarry = {};\n", Value::Object(map))
}

/// A tab left its window: the ghost opens under the pointer and follows it until `tab_drag_end`.
/// Its id (for `tab_drag_out` / `tab_drag_end`), or null where the pointer's screen position is
/// unknown (Wayland): there the page keeps its own ghost. Async: on Windows a webview built inside
/// a synchronous command deadlocks the event loop.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn tab_drag_start(app: AppHandle, window: tauri::WebviewWindow, kind: String, name: String, hint_new: String, hint_move: String, theme: Option<String>, rtl: Option<bool>) -> Result<Option<u64>, String> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return Ok(None);
    }
    let kind = Kind::parse(&kind).ok_or("not a tab kind")?;
    let clip = |s: String| s.chars().filter(|c| !c.is_control()).take(120).collect::<String>();
    let st = app.state::<State>();
    let id = st.next.fetch_add(1, Ordering::SeqCst) + 1;
    let drag = Drag {
        id,
        source: window.label().to_string(),
        kind,
        out: true,
        name: clip(name),
        hint_new: clip(hint_new),
        hint_move: clip(hint_move),
        theme: if theme.as_deref() == Some("light") { "light" } else { "dark" },
        rtl: rtl == Some(true),
    };
    let previous = st.drag.guard().replace(drag);
    if previous.is_some() {
        leave(&app);
    }
    if let Some(old) = app.get_webview_window(GHOST) {
        let _ = old.destroy();
    }
    let p = app.cursor_position().map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0));
    let scale = app.monitor_from_point(p.0, p.1).ok().flatten().map(|m| m.scale_factor()).unwrap_or(1.0);
    let at = ghost_at(p, scale, rtl == Some(true));
    let builder = crate::isolated(&app, WebviewWindowBuilder::new(&app, GHOST, WebviewUrl::App("ghost.html".into())))
        .title("")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .focusable(false)
        .inner_size(GHOST_SIZE.0, GHOST_SIZE.1)
        .position(at.0 as f64 / scale, at.1 as f64 / scale)
        .visible(true);
    let ghost = builder.build().map_err(|e| e.to_string())?;
    let _ = ghost.set_ignore_cursor_events(true);
    #[cfg(target_os = "macos")]
    let _ = ghost.set_visible_on_all_workspaces(true);
    // Ended while the window was being built.
    if st.drag.guard().as_ref().map(|d| d.id) != Some(id) {
        let _ = ghost.destroy();
        return Ok(None);
    }
    let follow = app.clone();
    std::thread::Builder::new().name("tab-ghost".into()).spawn(move || run(follow, id)).map_err(|e| e.to_string())?;
    Ok(Some(id))
}

/// The dragged tab came back into its window (`out` false: the ghost hides) or left it again.
#[tauri::command]
pub(crate) fn tab_drag_out(app: AppHandle, id: u64, out: bool) {
    if let Some(d) = app.state::<State>().drag.guard().as_mut().filter(|d| d.id == id) {
        d.out = out;
    }
}

/// The drag ended (let go, Escape, the window lost the pointer): the ghost goes, the window under
/// the pointer drops its marker. Another drag's id changes nothing.
#[tauri::command]
pub(crate) fn tab_drag_end(app: AppHandle, id: u64) {
    end(&app, id);
}

fn end(app: &AppHandle, id: u64) {
    let st = app.state::<State>();
    {
        let mut d = st.drag.guard();
        if d.as_ref().map(|d| d.id) != Some(id) {
            return;
        }
        *d = None;
    }
    leave(app);
    if let Some(g) = app.get_webview_window(GHOST) {
        let _ = g.destroy();
    }
}

fn leave(app: &AppHandle) {
    let gone = app.state::<State>().over.guard().take();
    if let Some(l) = gone {
        let _ = app.emit_to(l.as_str(), crate::EVENT, json!({ "type": "app.tabDragOver", "data": { "to": l, "over": null } }));
    }
}

/// A window that may take the tab: its label, outer box and page origin (physical), scale.
struct Win {
    label: String,
    outer: (f64, f64, f64, f64),
    inner: (f64, f64),
    scale: f64,
}

fn windows(app: &AppHandle, d: &Drag) -> Vec<Win> {
    app.webview_windows()
        .into_iter()
        .filter(|(l, w)| *l != d.source && d.kind.takes(l) && w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(true))
        .filter_map(|(label, w)| {
            let (at, size, inner) = (w.outer_position().ok()?, w.outer_size().ok()?, w.inner_position().ok()?);
            Some(Win { label, outer: (at.x as f64, at.y as f64, size.width as f64, size.height as f64), inner: (inner.x as f64, inner.y as f64), scale: w.scale_factor().unwrap_or(1.0) })
        })
        .collect()
}

fn ghost_js(show: bool, mv: bool, d: &Drag) -> String {
    let s = json!({ "show": show, "move": mv, "name": d.name, "hint": if mv { &d.hint_move } else { &d.hint_new }, "theme": d.theme, "rtl": d.rtl });
    format!(
        "(function(s){{var d=document,g=d.getElementById('g');if(!g)return;var h=d.documentElement;h.className=s.theme;h.dir=s.rtl?'rtl':'ltr';d.getElementById('n').textContent=s.name;d.getElementById('h').textContent=s.hint;g.className=s.move?'chip move':'chip';g.classList.toggle('on',s.show);}})({s});"
    )
}

/// The follow loop: moves the ghost to the pointer, picks the window under it, tells that window.
fn run(app: AppHandle, id: u64) {
    let started = Instant::now();
    let mut wins: Vec<Win> = Vec::new();
    let mut wins_at: Option<Instant> = None;
    let mut last_p: Option<(i32, i32)> = None;
    let mut last_js: Option<(String, Instant)> = None;
    let mut last_over: Option<(String, f64, f64)> = None;
    let mut ghost_scale: Option<f64> = None;
    loop {
        std::thread::sleep(TICK);
        let Some(d) = app.state::<State>().drag.guard().clone().filter(|d| d.id == id) else { return };
        if started.elapsed() > MAX_DRAG {
            return end(&app, id);
        }
        let Some(ghost) = app.get_webview_window(GHOST) else { return end(&app, id) };
        let Ok(p) = app.cursor_position() else { continue };
        let p = (p.x, p.y);
        if wins_at.is_none_or(|at| at.elapsed() > RECTS_EVERY) {
            wins = windows(&app, &d);
            wins_at = Some(Instant::now());
            ghost_scale = ghost.scale_factor().ok();
        }
        let boxes: Vec<(String, f64, f64, f64, f64)> = wins.iter().map(|w| (w.label.clone(), w.outer.0, w.outer.1, w.outer.2, w.outer.3)).collect();
        let target = if d.out { crate::ssh::window_under(p, &boxes) } else { None };
        // The window under the pointer: where the pointer is on its page (its strip's marker).
        let over = target.as_ref().and_then(|l| wins.iter().find(|w| &w.label == l)).map(|w| {
            let (x, y) = page_point(p, w.inner, w.scale);
            (w.label.clone(), x, y)
        });
        if over != last_over {
            let st = app.state::<State>();
            let prev = st.over.guard().clone();
            if let Some(prev) = prev.filter(|l| over.as_ref().map(|o| &o.0) != Some(l)) {
                let _ = app.emit_to(prev.as_str(), crate::EVENT, json!({ "type": "app.tabDragOver", "data": { "to": prev, "over": null } }));
            }
            if let Some((l, x, y)) = &over {
                let _ = app.emit_to(l.as_str(), crate::EVENT, json!({ "type": "app.tabDragOver", "data": { "to": l, "over": { "kind": d.kind.name(), "x": x, "y": y } } }));
            }
            *st.over.guard() = over.as_ref().map(|o| o.0.clone());
            last_over = over;
        }
        let (show, mv) = ghost_view(d.out, target.as_deref());
        let js = ghost_js(show, mv, &d);
        if last_js.as_ref().is_none_or(|(s, at)| *s != js || at.elapsed() > RESEND_EVERY) {
            let _ = ghost.eval(&js);
            last_js = Some((js, Instant::now()));
        }
        let at = ghost_at(p, ghost_scale.unwrap_or(1.0), d.rtl);
        if last_p != Some(at) {
            let _ = ghost.set_position(PhysicalPosition::new(at.0, at.1));
            last_p = Some(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ghost_shows_only_out_of_the_window() {
        assert_eq!(ghost_view(false, None), (false, false));
        assert_eq!(ghost_view(false, Some("main")), (false, false));
        assert_eq!(ghost_view(true, None), (true, false));
        assert_eq!(ghost_view(true, Some("files-2")), (true, true));
    }

    #[test]
    fn the_ghost_sits_after_the_pointer_or_before_it_right_to_left() {
        assert_eq!(ghost_at((100.0, 50.0), 1.0, false), (112, 58));
        assert_eq!(ghost_at((100.0, 50.0), 2.0, false), (124, 66));
        assert_eq!(ghost_at((1000.0, 50.0), 1.0, true), (1000 - 352, 58));
    }

    #[test]
    fn page_points_are_logical() {
        assert_eq!(page_point((300.0, 200.0), (100.0, 100.0), 2.0), (100.0, 50.0));
        assert_eq!(page_point((150.0, 120.0), (100.0, 100.0), 1.0), (50.0, 20.0));
        assert_eq!(page_point((150.0, 120.0), (100.0, 100.0), 0.0), (50.0, 20.0));
    }

    #[test]
    fn kinds_go_to_their_own_windows() {
        assert!(Kind::Files.takes("main") && Kind::Files.takes("files-2") && !Kind::Files.takes("ssh-2"));
        assert!(Kind::Ssh.takes("main") && Kind::Ssh.takes("ssh-3") && !Kind::Ssh.takes("files-2"));
        assert!(!Kind::Files.takes(GHOST) && !Kind::Ssh.takes("tray"));
    }

    #[test]
    fn carry_keys() {
        assert!(carry_key_ok("files:ftp:abc") && carry_key_ok("ssh:t-1"));
        assert!(!carry_key_ok("other:x") && !carry_key_ok("files:a\nb") && !carry_key_ok(&format!("ssh:{}", "x".repeat(300))));
    }

    #[test]
    fn carries_keep_the_newest_per_key_and_expire() {
        let t0 = Instant::now();
        let mut l = Vec::new();
        keep_carry(&mut l, "files:a".into(), json!(1), t0);
        keep_carry(&mut l, "files:a".into(), json!(2), t0);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].2, json!(2));
        keep_carry(&mut l, "files:b".into(), json!(3), t0 + CARRY_TTL + Duration::from_secs(1));
        assert_eq!(l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["files:b"]);
        for i in 0..CARRY_MAX + 5 {
            keep_carry(&mut l, format!("ssh:{i}"), json!(i), t0 + CARRY_TTL + Duration::from_secs(2));
        }
        assert_eq!(l.len(), CARRY_MAX);
        assert_eq!(l.last().unwrap().0, format!("ssh:{}", CARRY_MAX + 4));
    }

    #[test]
    fn the_ghost_script_carries_text_as_data() {
        let d = Drag { id: 1, source: "main".into(), kind: Kind::Files, out: true, name: "a'b</script>".into(), hint_new: "new".into(), hint_move: "move".into(), theme: "dark", rtl: false };
        let js = ghost_js(true, true, &d);
        assert!(js.contains(r#""name":"a'b</script>""#));
        assert!(js.contains(r#""hint":"move""#));
        assert!(ghost_js(true, false, &d).contains(r#""hint":"new""#));
    }
}
