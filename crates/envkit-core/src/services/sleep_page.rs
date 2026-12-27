//! Site Sleep's page (a port of engine/render/sleep-page.ts): what an asleep site's URL shows
//! (503 + Retry-After), and the rules for when a site may sleep. The local page carries the
//! "Wake it up" buttons and the site's token for the wake listener (wake_server.rs); the LAN
//! page has neither.

use std::path::PathBuf;

use crate::settings::config::Site;
use crate::base::paths::DataDir;

pub const SLEEP_RETRY_AFTER: u32 = 60;
pub const SLEEP_PATH_PREFIX: &str = "/__envkit_sleep/";
const LOOPBACK_ADDR_RE: &str = r"^(127\.0\.0\.1|::1|::ffff:127\.0\.0\.1)$";

/// `<data>/generated/sleep/<site>/` — holds local.html and lan.html.
pub fn dir(data: &DataDir, site: &str) -> PathBuf {
    data.root().join("generated").join("sleep").join(site)
}

/// Electron's assertCanSleep: a disabled site has no vhost to show the page in.
pub fn can_sleep(site: &Site) -> Result<(), String> {
    if site.custom_config {
        return Err(format!("{} uses a custom vhost, so it can't show the sleep page", site.name));
    }
    if site.disabled {
        return Err(format!("{} is disabled, so it can't show the sleep page", site.name));
    }
    Ok(())
}

pub(crate) fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// isHorizonCommand: `artisan horizon`, not `artisan horizon:…`.
fn is_horizon(command: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    words.windows(2).any(|w| (w[0] == "artisan" || w[0].ends_with("/artisan")) && w[1] == "horizon")
}

/// What waking will start (sleepStartLabels), from the site's configured and enabled kinds.
/// 'Horizon' replaces 'Queue workers' when a process runs `artisan horizon`.
pub fn start_labels(site: &Site) -> Vec<&'static str> {
    let on = |v: &serde_json::Value| v["enabled"] == true;
    let procs: Vec<&serde_json::Value> = site.processes.iter().filter(|p| on(p)).collect();
    let horizon = procs.iter().any(|p| is_horizon(p["command"].as_str().unwrap_or("")));
    let mut out = vec![];
    if horizon {
        out.push("Horizon");
    } else if site.queue_workers.iter().any(on) {
        out.push("Queue workers");
    }
    if site.scheduler_enabled() {
        out.push("Scheduler");
    }
    if site.reverb.as_ref().is_some_and(on) {
        out.push("Reverb");
    }
    if crate::sites::octane::enabled(site) {
        out.push("Octane");
    }
    if site.command.is_some() {
        out.push("Dev server");
    }
    if procs.iter().any(|p| !is_horizon(p["command"].as_str().unwrap_or(""))) {
        out.push("Processes");
    }
    out
}

const CSS: &str = r##"
:root{color-scheme:dark}
*{box-sizing:border-box}
body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;padding:24px;
background:#06080b;color:#eaf0f6;font:15px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,"Helvetica Neue",Arial,sans-serif}
main{width:100%;max-width:480px;background:#10171f;border:1px solid #94a3b829;border-radius:14px;padding:28px}
.dot{display:inline-block;width:10px;height:10px;border-radius:50%;background:#7e8c9a;margin-inline-end:10px;vertical-align:middle}
h1{margin:0 0 6px;font-size:20px;font-weight:600;word-break:break-all}
p{margin:6px 0;color:#9aa8b8}
.starts{color:#eaf0f6}
.actions{display:flex;gap:10px;flex-wrap:wrap;margin-top:20px}
button{font:inherit;font-weight:600;border-radius:10px;padding:10px 16px;cursor:pointer;border:1px solid transparent}
button.primary{background:linear-gradient(135deg,#2dd4aa,#0d9488);color:#04110d}
button.secondary{background:#19222c;color:#eaf0f6;border-color:#94a3b829}
button:disabled{opacity:.55;cursor:default}
button:focus-visible{outline:2px solid #2dd4aa;outline-offset:2px}
.msg{min-height:1.5em;margin-top:14px;color:#9aa8b8}
.msg.err{color:#f87171}
.hint{margin-top:18px;color:#7e8c9a}
"##;

const SCRIPT: &str = r##"
  function el(id) { return document.getElementById(id); }
  function rel(iso) {
    var t = Date.parse(iso);
    if (isNaN(t)) return '';
    var s = (t - Date.now()) / 1000, a = Math.abs(s);
    var u = a >= 86400 ? ['day', 86400] : a >= 3600 ? ['hour', 3600] : a >= 60 ? ['minute', 60] : null;
    if (!u) return 'just now';
    var n = Math.round(s / u[1]);
    try { return new Intl.RelativeTimeFormat('en', { numeric: 'auto' }).format(n, u[0]); }
    catch (e) { var k = Math.abs(n); return k + ' ' + u[0] + (k === 1 ? '' : 's') + ' ago'; }
  }
  var since = el('since'), opened = el('opened');
  if (since && rel(D.since)) since.textContent = rel(D.since);
  if (opened && D.lastVisit && rel(D.lastVisit)) opened.textContent = rel(D.lastVisit);
"##;

const WAKE_SCRIPT: &str = r##"
  var btns = [el('wake'), el('wake1h')], msg = el('msg'), timer = null, misses = 0, started = 0;
  function setBusy(b) { btns.forEach(function (x) { x.disabled = b; }); }
  function say(text, err) { msg.className = err ? 'msg err' : 'msg'; msg.textContent = text; }
  function stop() { if (timer) { clearInterval(timer); timer = null; } }
  function fail(text) { stop(); setBusy(false); say(text || 'Could not wake the site.', true); }
  function show(st) {
    if (!st || typeof st.state !== 'string') return;
    if (st.state === 'awake') { stop(); say('Awake. Reloading…'); reloadWhenUp(); return; }
    if (st.state === 'failed') { fail(st.error); return; }
    if (st.state === 'waking') say(st.step ? 'Starting ' + st.step + '…' : 'Waking…');
  }
  // nginx reloads gracefully: right after a wake an old worker can still serve
  // this sleep page for a moment. Probe our own URL until it stops answering
  // 503 (or ~10 s pass), then reload, so the reload lands on the real site.
  function reloadWhenUp() {
    var tries = 0;
    (function probe() {
      fetch(location.href, { cache: 'no-store', redirect: 'manual' })
        .then(function (r) { return r.status !== 503; }, function () { return false; })
        .then(function (up) {
          if (up || ++tries >= 20) { location.reload(); return; }
          setTimeout(probe, 500);
        });
    })();
  }
  function poll() {
    if (Date.now() - started > 180000) { fail('Waking is taking too long. Open EnvKit to check the site.'); return; }
    fetch(D.url + '/status?site=' + encodeURIComponent(D.site) + '&token=' + encodeURIComponent(D.token), { cache: 'no-store' })
      .then(function (r) { return r.json(); })
      .then(function (st) { misses = 0; show(st); })
      .catch(function () { if (++misses >= 5) fail('EnvKit is not responding. Is it running?'); });
  }
  function wake(hour) {
    setBusy(true);
    say('Waking…');
    started = Date.now();
    misses = 0;
    var body = hour ? { site: D.site, token: D.token, minutes: 60 } : { site: D.site, token: D.token };
    fetch(D.url + '/wake?site=' + encodeURIComponent(D.site), {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
      cache: 'no-store'
    })
      .then(function (r) { return r.json().then(function (j) { return { ok: r.ok, j: j }; }); })
      .then(function (res) {
        if (!res.ok || !res.j || res.j.ok === false) { fail(res.j && res.j.error ? 'Could not wake the site: ' + res.j.error : ''); return; }
        show(res.j);
        if (res.j.state !== 'awake' && res.j.state !== 'failed') { stop(); timer = setInterval(poll, 1000); }
      })
      .catch(function () { fail('EnvKit is not responding. Is it running?'); });
  }
  btns[0].addEventListener('click', function () { wake(false); });
  btns[1].addEventListener('click', function () { wake(true); });
"##;

/// The wake listener a local page calls (`url` + the site's token), else none.
pub struct WakeLink {
    pub url: String,
    pub token: String,
    pub site: String,
}

/// SleepPageParams.
pub struct PageParams<'a> {
    pub hostname: &'a str,
    pub asleep_since: &'a str,
    pub last_visit: Option<String>,
    pub usage_bytes: u64,
    pub starts: Vec<&'static str>,
    pub wake: Option<WakeLink>,
    /// The local page rendered before the wake listener ever had a port: say EnvKit is starting.
    pub starting: bool,
}

/// formatSleepBytes: 412 MB / 1.2 GB; None when zero.
pub fn format_bytes(bytes: u64) -> Option<String> {
    if bytes == 0 {
        return None;
    }
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        return Some(format!("{:.1} GB", mb / 1024.0));
    }
    Some(format!("{} MB", mb.round().max(1.0) as u64))
}

/// scriptJson: JSON safe inside an inline <script> (no `<`, `>`, `&` or line separators).
fn script_json(v: &serde_json::Value) -> String {
    v.to_string().replace('<', "\\u003c").replace('>', "\\u003e").replace('&', "\\u0026").replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

/// renderSleepPageHtml: the self-contained sleep page (inline CSS/JS, no external requests).
pub fn html(p: &PageParams) -> String {
    let host = escape_html(p.hostname);
    let size = format_bytes(p.usage_bytes);
    let starts_line = if p.starts.is_empty() {
        String::new()
    } else {
        format!("<p class=\"starts\">Waking will start: {}{}</p>", escape_html(&p.starts.join(", ")), size.map(|s| format!(" (~{})", escape_html(&s))).unwrap_or_default())
    };
    let opened = p.last_visit.as_deref().map(|v| format!(" · last opened <span id=\"opened\">{}</span>", escape_html(v))).unwrap_or_default();
    // 'self' lets the page probe its own URL before reloading after a wake.
    let connect = p.wake.as_ref().map(|w| format!("'self' {}", escape_html(&w.url))).unwrap_or_else(|| "'none'".into());
    let csp = format!("default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src {connect}; base-uri 'none'; form-action 'none'");
    let mut data = serde_json::Map::new();
    data.insert("host".into(), p.hostname.into());
    data.insert("since".into(), p.asleep_since.into());
    data.insert("lastVisit".into(), p.last_visit.clone().map_or(serde_json::Value::Null, Into::into));
    data.insert("wake".into(), p.wake.is_some().into());
    if let Some(w) = &p.wake {
        data.insert("url".into(), w.url.clone().into());
        data.insert("site".into(), w.site.clone().into());
        data.insert("token".into(), w.token.clone().into());
    }
    let actions = if p.wake.is_some() {
        "<div class=\"actions\"><button id=\"wake\" class=\"primary\" type=\"button\">Wake it up</button><button id=\"wake1h\" class=\"secondary\" type=\"button\">Wake for 1 hour</button></div>\n<p id=\"msg\" class=\"msg\" role=\"status\" aria-live=\"polite\"></p>"
    } else if p.starting {
        "<p class=\"hint\">EnvKit is starting. Reload this page in a moment.</p>"
    } else {
        "<p class=\"hint\">Open this site on the computer running EnvKit to wake it.</p>"
    };
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\n<title>{host} is asleep</title>\n\
         <style>{CSS}</style>\n</head>\n<body>\n<main>\n<h1><span class=\"dot\" aria-hidden=\"true\"></span>{host} is asleep</h1>\n\
         <p>Asleep since <span id=\"since\">{since}</span>{opened}</p>\n{starts_line}\n{actions}\n</main>\n<script>(function () {{\n  var D = {data};\n{SCRIPT}{wake}}})();</script>\n</body>\n</html>\n",
        since = escape_html(p.asleep_since),
        data = script_json(&serde_json::Value::Object(data)),
        wake = if p.wake.is_some() { WAKE_SCRIPT } else { "" },
    )
}

/// A page in this one's look with no script and nothing loaded from anywhere (not_ready_page.rs).
pub(crate) fn shell(title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">\n\
         <title>{title}</title>\n<style>{CSS}</style>\n</head>\n<body>\n<main>\n<h1><span class=\"dot\" aria-hidden=\"true\"></span>{title}</h1>\n{body}\n</main>\n</body>\n</html>\n"
    )
}

/// A site name that is one plain path segment (safeSegment).
fn safe_segment(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// pageParams: from the site's sleep state, its access log and (local page only) the wake listener.
fn page_params<'a>(data: &DataDir, site: &Site, hostname: &'a str, since: &'a str, with_wake: bool) -> PageParams<'a> {
    let endpoint = if with_wake { crate::sites::wake_server::endpoint(data) } else { None };
    PageParams {
        hostname,
        asleep_since: since,
        last_visit: crate::sites::last_visit::last_visit(&data.logs(), &site.name).map(crate::sites::last_visit::iso),
        usage_bytes: 0,
        starts: start_labels(site),
        starting: with_wake && endpoint.is_none(),
        wake: endpoint.map(|url| WakeLink { url, token: crate::sites::wake_server::token_for(data, &site.name), site: site.name.clone() }),
    }
}

/// syncSleepPages: `local.html` (wake buttons + token, when the listener has a port) and
/// `lan.html` (neither) for every asleep, enabled site without a custom vhost; folders of sites
/// that no longer exist are removed (an awake site's folder is kept: a graceful reload can still
/// serve the old asleep vhost for a moment).
pub fn sync(data: &DataDir, sites: &[Site], tld: &str) -> Result<(), String> {
    let root = data.root().join("generated").join("sleep");
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    for site in sites.iter().filter(|s| s.asleep && !s.disabled && !s.custom_config && safe_segment(&s.name)) {
        let d = dir(data, &site.name);
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        let host = site.hostname(tld);
        let since = site.asleep_since.clone().unwrap_or_else(|| now_iso_plus(0));
        for (f, wake) in [("local.html", true), ("lan.html", false)] {
            let page = html(&page_params(data, site, &host, &since, wake));
            crate::base::atomic::write_atomic(&d.join(f), page.as_bytes()).map_err(|e| format!("{}: {e}", d.join(f).display()))?;
        }
    }
    for entry in std::fs::read_dir(&root).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !sites.iter().any(|s| s.name == name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

/// nginxSleepBody: the page picked by client address, served by error_page through an
/// internal alias so it keeps the 503.
pub fn nginx_body(dir_literal: &str) -> String {
    // The alias of a quoted dir: the closing quote moves after the trailing slash.
    let alias = format!("{}/\"", &dir_literal[..dir_literal.len() - 1]);
    format!(
        r#"        location ^~ {SLEEP_PATH_PREFIX} {{
            internal;
            alias {alias};
            types {{ }}
            default_type "text/html; charset=utf-8";
            add_header Retry-After {SLEEP_RETRY_AFTER} always;
            add_header Cache-Control "no-store" always;
            add_header X-Robots-Tag "noindex" always;
        }}
        location / {{
            set $envkit_sleep_page lan.html;
            if ($remote_addr ~ "{LOOPBACK_ADDR_RE}") {{ set $envkit_sleep_page local.html; }}
            error_page 503 {SLEEP_PATH_PREFIX}$envkit_sleep_page;
            return 503;
        }}
"#
    )
}

/// Apache (apacheSleepBody): the page picked by client address through an `Alias`, answered by
/// ErrorDocument so it keeps the 503.
pub fn apache_body(dir_literal: &str) -> String {
    let alias = format!("{}/\"", &dir_literal[..dir_literal.len() - 1]);
    format!(
        r#"  Alias "{SLEEP_PATH_PREFIX}" {alias}
  <Directory {dir_literal}>
    Options None
    AllowOverride None
    Require all granted
  </Directory>
  RewriteEngine On
  RewriteCond %{{ENV:REDIRECT_STATUS}} ^$
  RewriteRule ^ - [E=ENVKIT_SLEEP_PAGE:lan.html]
  RewriteCond %{{ENV:REDIRECT_STATUS}} ^$
  RewriteCond %{{REMOTE_ADDR}} {LOOPBACK_ADDR_RE}
  RewriteRule ^ - [E=ENVKIT_SLEEP_PAGE:local.html]
  RewriteCond %{{ENV:REDIRECT_STATUS}} ^$
  RewriteRule ^ - [R=503,L]
  ErrorDocument 503 {SLEEP_PATH_PREFIX}%{{ENV:ENVKIT_SLEEP_PAGE}}
  Header always set Retry-After "{SLEEP_RETRY_AFTER}"
  Header always set Cache-Control "no-store"
  Header always set X-Robots-Tag "noindex""#
    )
}

/// Seconds since the epoch as ISO 8601 UTC (`2026-11-07T03:04:05.000Z`, Date.toISOString).
pub fn iso(secs: u64) -> String {
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn now_iso_plus(secs: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    iso(now + secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_escapes_and_names_what_waking_starts() {
        let mk = |host: &'static str, starts: Vec<&'static str>, wake: Option<WakeLink>, starting: bool| html(&PageParams { hostname: host, asleep_since: "2026-11-07T00:00:00.000Z", last_visit: None, usage_bytes: 0, starts, wake, starting });
        let p = mk("a<b>.test", vec!["Dev server"], None, false);
        assert!(p.contains("<title>a&lt;b&gt;.test is asleep</title>") && p.contains("Waking will start: Dev server"));
        // The host is JSON in the script, with `<` escaped.
        assert!(p.contains(r#"var D = {"host":"a\u003cb\u003e.test","since":"2026-11-07T00:00:00.000Z","lastVisit":null,"wake":false};"#), "{p}");
        assert!(p.contains("connect-src 'none'") && p.contains("Open this site on the computer running EnvKit") && !p.contains("btns"));
        assert!(!mk("x.test", vec![], None, false).contains("Waking will start"));
        assert!(mk("x.test", vec![], None, true).contains("EnvKit is starting. Reload this page in a moment."));
        let w = mk("x.test", vec![], Some(WakeLink { url: "http://127.0.0.1:47700".into(), token: "t0k".into(), site: "x".into() }), false);
        assert!(w.contains("connect-src 'self' http://127.0.0.1:47700;") && w.contains(r#""wake":true,"url":"http://127.0.0.1:47700","site":"x","token":"t0k"}"#), "{w}");
        assert!(w.contains("<button id=\"wake\" class=\"primary\" type=\"button\">Wake it up</button>") && w.contains("D.url + '/wake?site='"));
        assert_eq!(format_bytes(412 * 1024 * 1024).as_deref(), Some("412 MB"));
        assert_eq!(format_bytes(1288490188).as_deref(), Some("1.2 GB"));
        assert_eq!(format_bytes(10).as_deref(), Some("1 MB"));
    }

    /// Byte for byte what Electron's renderSleepPageHtml wrote (the files in
    /// tests/fixtures/sleep-page).
    #[test]
    fn pages_match_electrons_renderer() {
        // Compiled in: the test can run on another computer, where the build tree's
        // CARGO_MANIFEST_DIR doesn't exist.
        let golden = |f: &str| match f {
            "local.html" => include_str!("../../tests/fixtures/sleep-page/local.html"),
            "lan.html" => include_str!("../../tests/fixtures/sleep-page/lan.html"),
            _ => include_str!("../../tests/fixtures/sleep-page/starting.html"),
        };
        let base = |last_visit: Option<String>, usage_bytes: u64, wake: Option<WakeLink>, starting: bool, starts: Vec<&'static str>| PageParams { hostname: "a<b>&shop.test", asleep_since: "2026-11-07T00:00:00.000Z", last_visit, usage_bytes, starts, wake, starting };
        let wake = WakeLink { url: "http://127.0.0.1:47700".into(), token: "ab".repeat(32), site: "shop".into() };
        assert_eq!(html(&base(Some("2026-11-06T10:00:00.000Z".into()), 412 * 1024 * 1024, Some(wake), false, vec!["Queue workers", "Dev server"])), golden("local.html"));
        assert_eq!(html(&base(None, 0, None, false, vec!["Queue workers", "Dev server"])), golden("lan.html"));
        assert_eq!(html(&base(None, 0, None, true, vec![])), golden("starting.html"));
    }

    #[test]
    fn nginx_body_keeps_the_503_and_picks_the_page_by_address() {
        let b = nginx_body("\"/d/generated/sleep/app\"");
        assert!(b.contains("alias \"/d/generated/sleep/app/\";") && b.contains("return 503;") && b.contains("Retry-After 60"), "{b}");
    }

    #[test]
    fn iso_dates_like_to_iso_string() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_794_000_000), "2026-11-06T21:20:00.000Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn start_labels_follow_the_enabled_kinds() {
        use serde_json::json;
        let mut s = Site { name: "x".into(), ..Default::default() };
        assert!(start_labels(&s).is_empty());
        s.queue_workers = vec![json!({ "enabled": true })];
        s.scheduler = Some(json!({ "enabled": true }));
        s.reverb = Some(json!({ "enabled": true, "port": 8080 }));
        s.octane = Some(json!({ "enabled": true, "port": 8000 }));
        s.processes = vec![json!({ "enabled": true, "command": "php artisan horizon" }), json!({ "enabled": true, "command": "php artisan horizon:snapshot" })];
        assert_eq!(start_labels(&s), ["Horizon", "Scheduler", "Reverb", "Octane", "Processes"]);
        s.processes.clear();
        assert_eq!(start_labels(&s)[0], "Queue workers");
    }

    #[test]
    fn a_disabled_site_cannot_sleep() {
        let s = Site { name: "x".into(), disabled: true, ..Default::default() };
        assert_eq!(can_sleep(&s).unwrap_err(), "x is disabled, so it can't show the sleep page");
    }
}
