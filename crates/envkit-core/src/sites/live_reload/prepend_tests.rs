//! What live_reload_prepend.php does to an answer, with a real php-cgi (skipped without one):
//! the page a browser shows gets the script, every other byte arrives as the app sent it, and
//! when the app sent it.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{sites_php, skip_admin_php, Setting, PREPEND_PHP};
use crate::settings::config::Site;

/// What a browser sends for a page.
const BROWSER: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
const SCRIPT: &str = "new EventSource(";
/// php.ini's `output_buffering`. Not given at all comes first: that is what a new install has.
const BUFFERS: [&str; 4] = ["", "output_buffering=0", "output_buffering=4096", "output_buffering=On"];

struct Php {
    exe: PathBuf,
    dir: tempfile::TempDir,
}

impl Php {
    fn new() -> Option<Php> {
        let exe = crate::test_engine::php_cgi()?;
        let dir = tempfile::tempdir().unwrap();
        let php = Php { exe, dir };
        let site = Site { name: "shop".into(), root: php.root(), live_reload: Some(Setting { enabled: true, database: false, ..Default::default() }), ..Default::default() };
        std::fs::write(php.root().join("prepend.php"), PREPEND_PHP).unwrap();
        std::fs::write(php.root().join("sites.php"), sites_php(&[site])).unwrap();
        Some(php)
    }

    fn root(&self) -> PathBuf {
        PathBuf::from(self.dir.path().canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\"))
    }

    /// php-cgi for one request of a page with this code. `env` on top of a browser's GET.
    fn command(&self, live: bool, code: &str, ini: &[&str], env: &[(&str, &str)]) -> Command {
        let page = self.root().join("index.php");
        std::fs::write(&page, code).unwrap();
        let mut c = crate::base::process::std_command(&self.exe);
        // PHP 8.5 has OPcache built in, and on Windows it gives one run's page to the next.
        c.args(["-n", "-d", "opcache.enable=0", "-d", "memory_limit=128M", "-d", "display_errors=1"]);
        for v in ini.iter().filter(|v| !v.is_empty()) {
            c.args(["-d", v]);
        }
        if live {
            c.args(["-d", &format!("auto_prepend_file={}", self.root().join("prepend.php").display())]);
        }
        c.env_remove("ENVKIT_VISITOR").env("REDIRECT_STATUS", "1").env("REQUEST_METHOD", "GET").env("SCRIPT_FILENAME", &page).env("HTTP_ACCEPT", BROWSER);
        c.envs(env.iter().copied());
        c
    }

    /// The whole answer, headers included.
    fn answer(&self, live: bool, code: &str, ini: &[&str], env: &[(&str, &str)]) -> Vec<u8> {
        self.command(live, code, ini, env).output().unwrap().stdout
    }

    fn page(&self, code: &str, ini: &[&str]) -> String {
        String::from_utf8_lossy(&self.answer(true, code, ini, &[])).into_owned()
    }

    /// How long before the end of the answer `want` was there.
    fn lead(&self, code: &str, ini: &[&str], env: &[(&str, &str)], want: &str) -> Duration {
        let mut child = self.command(true, code, ini, env).stdout(Stdio::piped()).spawn().unwrap();
        let mut out = child.stdout.take().unwrap();
        let (mut got, mut buf, mut seen) = (Vec::new(), [0u8; 65536], None);
        while let Ok(n @ 1..) = out.read(&mut buf) {
            got.extend_from_slice(&buf[..n]);
            if seen.is_none() && String::from_utf8_lossy(&got).contains(want) {
                seen = Some(Instant::now());
            }
        }
        child.wait().unwrap();
        seen.unwrap_or_else(|| panic!("no {want:?} in {}", String::from_utf8_lossy(&got))).elapsed()
    }
}

/// An answer without the script.
fn without_script(answer: &[u8]) -> String {
    let text = String::from_utf8_lossy(answer).into_owned();
    match (text.find("<script>(function"), text.find("})();</script>")) {
        (Some(at), Some(end)) => format!("{}{}", &text[..at], &text[end + 14..]),
        _ => text,
    }
}

#[test]
fn an_answer_arrives_as_the_app_sends_it() {
    let Some(php) = Php::new() else { return };
    let page = "<?php echo '<html><head></head><body>one'; if (ob_get_level()) { ob_flush(); } flush(); sleep(2); echo 'two</body></html>';";
    let events = |flush: &str| format!("<?php header('Content-Type: text/event-stream'); header('X-Accel-Buffering: no'); echo \"data: one\\n\\n\"; {flush} sleep(2); echo \"data: two\\n\\n\";");
    let download = "<?php header('Content-Type: application/zip'); header('Content-Length: 6'); echo 'one'; ob_flush(); flush(); sleep(2); echo 'two';";
    let mut cases = vec![
        ("a page without a head", "<?php echo 'one<br>'; ob_flush(); flush(); sleep(2); echo 'two';".to_string(), "", BROWSER, "one"),
        ("a download", download.into(), "", BROWSER, "one"),
        ("an output_handler", page.into(), "output_handler=nl2br", BROWSER, "one"),
        // What EventSource asks for is not touched, so a bare flush() is enough, as without us.
        ("EventSource, a bare flush()", events("flush();"), "", "text/event-stream", "data: one"),
        ("EventSource, a bare flush()", events("flush();"), "output_buffering=0", "text/event-stream", "data: one"),
    ];
    for ini in BUFFERS {
        cases.push(("a long page", page.into(), ini, BROWSER, "one"));
        cases.push(("the script of a long page", page.into(), ini, BROWSER, SCRIPT));
        cases.push(("an event stream opened as a page", events("ob_flush(); flush();"), ini, BROWSER, "data: one"));
    }
    for (what, code, ini, accept, want) in cases {
        let lead = php.lead(&code, &[ini], &[("HTTP_ACCEPT", accept)], want);
        assert!(lead > Duration::from_secs(1), "{ini}, {what}: {want:?} came {lead:?} before the end of a page that waits 2 s");
    }
}

/// An app that asks whether there is a buffer sees ours, so it has to hold the output like one of
/// PHP's: with a size of 1 the app cleaned an empty buffer and the headers had left.
#[test]
fn an_app_can_rely_on_the_buffer_it_sees() {
    let Some(php) = Php::new() else { return };
    let page = "<html><head></head><body>home</body></html>";
    for zlib in ["", "zlib.output_compression=On"] {
        for ini in BUFFERS {
            for (what, code) in [
                ("noise thrown away before JSON", "<?php if (!ob_get_level()) { ob_start(); } echo 'noise'; ob_end_clean(); header('Content-Type: application/json'); echo '{}';".to_string()),
                ("a page changed at the end", format!("<?php if (ob_get_level() == 0) {{ ob_start(); }} echo '{page}'; $h = ob_get_clean(); echo str_replace('home', 'changed', $h);")),
                ("always its own buffer", format!("<?php ob_start(); echo '{page}'; $h = ob_get_clean(); echo str_replace('home', 'changed', $h);")),
            ] {
                let (plain, live) = (php.answer(false, &code, &[ini, zlib], &[]), php.answer(true, &code, &[ini, zlib], &[]));
                let plain = String::from_utf8_lossy(&plain).into_owned();
                assert!(plain.ends_with("{}") && plain.contains("application/json") || plain.contains("changed"), "{ini} {zlib}, {what}: {plain}");
                assert_eq!(without_script(&live), plain, "{ini} {zlib}, {what}");
            }
        }
        // Without a buffer PHP itself refuses these headers. EnvKit up to 1.0.15 took them.
        let page = php.page(" <?php header('Location: /next');", &["", zlib]);
        assert!(page.contains("Location: /next") && !page.contains("Warning"), "{zlib}: {page}");
        let json = php.page("<?php echo ' '; header('Content-Type: application/json'); echo '{\"a\":\"</head>\"}';", &["", zlib]);
        assert!(json.contains("application/json") && json.ends_with(" {\"a\":\"</head>\"}"), "{zlib}: {json}");
    }
}

#[test]
fn a_page_with_its_own_length_gets_the_script_and_the_new_length() {
    let Some(php) = Php::new() else { return };
    let long = "z".repeat(9000);
    let sized = |ini: &str, code: &str| {
        let page = php.page(code, &[ini]);
        let (head, body) = page.split_once("\r\n\r\n").unwrap();
        let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()));
        (length, body.len(), body.matches(SCRIPT).count(), page.clone())
    };
    for ini in BUFFERS {
        for body in [format!("<html><head></head><body>{long}</body></html>"), "<html><head></head><body>home</body></html>".into(), format!("<body>{long}</body></html>")] {
            let (length, sent, scripts, page) = sized(ini, &format!("<?php $p = '{body}'; header('content-length:' . strlen($p)); echo $p;"));
            assert_eq!((length, scripts), (Some(sent), 1), "{ini}: {}", &page[..200]);
        }
        // Not all of it in one piece, or a length that is not the page's: left alone.
        let pieces = format!("<?php $p = '<html><head></head><body>{long}</body></html>'; header('Content-Length: ' . strlen($p)); foreach (str_split($p, 100) as $c) {{ echo $c; if (ob_get_level()) {{ ob_flush(); }} flush(); }}");
        let (length, sent, scripts, _) = sized(ini, &pieces);
        assert_eq!((length, scripts), (Some(sent), 0), "{ini}");
        let (length, sent, scripts, _) = sized(ini, "<?php header('Content-Length: 99'); echo '<html><head></head><body>home</body></html>';");
        assert_eq!((length, sent, scripts), (Some(99), 43, 0), "{ini}");
    }
}

#[test]
fn a_page_gets_the_script_once() {
    let Some(php) = Php::new() else { return };
    let whole = "<!doctype html><html><head><title>t</title></head><body>home</body></html>";
    let css = "x".repeat(150 * 1024);
    let ways = |ini: &str| {
        for (what, code) in [
            ("in one piece", whole.to_string()),
            ("after ob_clean()", format!("<?php ob_start(); echo 'junk</head>'; ob_clean(); echo '{whole}';")),
            ("after cleaning the buffer that is there", format!("<?php echo 'junk'; ob_clean(); echo '{whole}';")),
            ("150 KB of CSS first", format!("<html><head><style>{css}</style></head><body></body></html>")),
            ("the tag in two pieces", "<html><head></<?= 'head' ?>><body></body></html>".to_string()),
            ("no head", "<body>home</body></html>".to_string()),
            ("no head, </body> in two pieces", "<body>home</<?= 'body' ?>></html>".to_string()),
            ("an own ob_start callback", format!("<?php ob_start(function ($b) {{ return strtoupper($b); }}); echo '{whole}';")),
            ("a Content-Type of its own", format!("<?php header('Content-Type: text/html; charset=UTF-8'); echo '{whole}';")),
        ] {
            let page = php.page(&code, &[ini]);
            assert_eq!(page.matches(SCRIPT).count(), 1, "{ini}, {what}: {}", &page[page.len().saturating_sub(3000)..]);
            assert!(!page.contains("junk") && !page.contains("<b>"), "{ini}, {what}: {page}");
        }
    };
    for ini in BUFFERS {
        ways(ini);
    }
    ways("output_handler=nl2br");
    // Before </head>, and nothing else is changed.
    let page = php.page(whole, &[]);
    let (at, end) = (page.find("<script>").unwrap(), page.find("</script>").unwrap() + 9);
    assert!(page[end..].starts_with("</head>"), "{page}");
    assert_eq!([&page[page.find("<!doctype").unwrap()..at], &page[end..]].concat(), whole);
}

#[test]
fn every_other_answer_is_byte_for_byte_the_same() {
    let Some(php) = Php::new() else { return };
    let whole = "<html><head></head><body>home</body></html>";
    let print = format!("<?php echo '{whole}';");
    let with = |header: &str| format!("<?php header('{header}'); echo '{whole}';");
    let state = "<?php header('Content-Type: application/json'); echo 'ab'; $a = [ob_get_contents(), ob_get_length(), ob_get_level(), ob_get_status()['chunk_size'] ?? null]; echo json_encode($a);";
    let cases: Vec<(&str, String, &str, (&str, &str))> = vec![
        ("a Content-Length and no place for a script", "<?php header('Content-Length: 11'); echo '<b>home</b>';".into(), "", ("", "")),
        ("compressed", format!("<?php header('Content-Encoding: gzip'); echo gzencode('{whole}') . '</head>';"), "", ("", "")),
        ("a saved page as a download", with("Content-Disposition: attachment; filename=\"a.html\""), "", ("", "")),
        ("JSON", with("Content-Type: application/json"), "", ("", "")),
        ("a part of a page (206)", format!("<?php http_response_code(206); echo '{whole}';"), "", ("", "")),
        ("304", "<?php http_response_code(304);".into(), "", ("", "")),
        ("204", "<?php http_response_code(204);".into(), "", ("", "")),
        ("HEAD", print.clone(), "", ("REQUEST_METHOD", "HEAD")),
        ("fetch and curl", print.clone(), "", ("HTTP_ACCEPT", "*/*")),
        ("htmx", print.clone(), "", ("HTTP_HX_REQUEST", "true")),
        ("Livewire", print.clone(), "", ("HTTP_X_LIVEWIRE", "")),
        ("Inertia", print.clone(), "", ("HTTP_X_INERTIA", "true")),
        ("jQuery", print, "", ("HTTP_X_REQUESTED_WITH", "XMLHttpRequest")),
        ("a piece of HTML", "<ul><li>one</li></ul>".into(), "", ("", "")),
        ("the state of PHP's buffer", state.into(), "output_buffering=4096", ("", "")),
        ("the state of an unlimited buffer", state.into(), "output_buffering=On", ("", "")),
        ("one ob_end_clean() ends the output_handler", "<?php ob_end_clean(); echo \"a\\nb\";".into(), "output_handler=nl2br", ("", "")),
        ("cleaned up to the end", "<?php echo 'a<'; while (ob_get_level()) { ob_end_clean(); } echo 'b';".into(), "output_buffering=4096", ("", "")),
        ("output_handler=ob_gzhandler", "<?php header('Content-Type: text/plain'); echo str_repeat('a', 9000);".into(), "output_handler=ob_gzhandler", ("HTTP_ACCEPT_ENCODING", "gzip")),
    ];
    for (what, code, ini, env) in cases {
        let env: &[(&str, &str)] = if env.0.is_empty() { &[] } else { &[env] };
        let (plain, live) = (php.answer(false, &code, &[ini], env), php.answer(true, &code, &[ini], env));
        assert_eq!(String::from_utf8_lossy(&live), String::from_utf8_lossy(&plain), "{what}");
        assert!(live == plain && !plain.is_empty(), "{what}");
    }
}

#[test]
fn a_download_bigger_than_the_memory_limit_is_whole() {
    let Some(php) = Php::new() else { return };
    for kind in ["application/octet-stream", "text/html"] {
        let code = format!("<?php header('Content-Type: {kind}'); for ($i = 0; $i < 200; $i++) {{ echo str_repeat('x', 1 << 20); }}");
        let got = php.answer(true, &code, &[""], &[]);
        assert_eq!(got.iter().filter(|b| **b == b'x').count() / (1 << 20), 200, "{kind}: {}", String::from_utf8_lossy(&got[got.len().saturating_sub(300)..]));
    }
}

/// WordPress: a save in the project reloaded a dashboard tab with unsaved changes in it.
#[test]
fn a_wordpress_dashboard_can_be_left_alone() {
    let Some(php) = Php::new() else { return };
    let home = "<html><head></head><body>home</body></html>";
    // The last site's folder has the dashboard's name itself.
    for (folder, skip_admin) in [("shop", false), ("shop", true), ("wp-admin", true)] {
        let root = php.root().join(folder);
        let site = Site { name: "shop".into(), root: root.clone(), live_reload: Some(Setting { enabled: true, database: false, skip_admin }), ..Default::default() };
        std::fs::create_dir_all(root.join("wp-admin")).unwrap();
        std::fs::write(php.root().join("sites.php"), sites_php(std::slice::from_ref(&site))).unwrap();
        std::fs::write(php.root().join("skip-admin.php"), skip_admin_php(&[site])).unwrap();
        let page = |file: &str| {
            let file = root.join(file);
            std::fs::write(&file, home).unwrap();
            String::from_utf8_lossy(&php.answer(true, home, &[], &[("SCRIPT_FILENAME", &file.to_string_lossy())])).into_owned()
        };
        assert_eq!(page("wp-admin/post.php").contains(SCRIPT), !skip_admin, "{folder}, the dashboard, {skip_admin}");
        // The site's own page has it, and stops by itself in a frame of the dashboard.
        let own = page("index.php");
        assert!(own.contains(SCRIPT) && own.contains("return;}catch(x){return;}") == skip_admin, "{folder}, {skip_admin}: {own}");
    }
}

/// The first site whose folder holds the file won, so a WordPress inside another site's folder got
/// that site's settings.
#[test]
fn a_site_inside_another_sites_folder_keeps_its_own_settings() {
    let Some(php) = Php::new() else { return };
    let site = |name: &str, root: PathBuf, skip_admin| Site { name: name.into(), root, live_reload: Some(Setting { enabled: true, database: false, skip_admin }), ..Default::default() };
    let (outer, inner) = (php.root().join("outer"), php.root().join("outer").join("blog"));
    std::fs::create_dir_all(inner.join("wp-admin")).unwrap();
    let html = "<html><head></head><body>home</body></html>";
    for skip_inner in [true, false] {
        let mut sites = vec![site("outer", outer.clone(), !skip_inner), site("blog", inner.clone(), skip_inner)];
        for order in ["outer first", "inner first"] {
            std::fs::write(php.root().join("sites.php"), sites_php(&sites)).unwrap();
            std::fs::write(php.root().join("skip-admin.php"), skip_admin_php(&sites)).unwrap();
            let page = |file: PathBuf| {
                std::fs::write(&file, html).unwrap();
                String::from_utf8_lossy(&php.answer(true, html, &[], &[("SCRIPT_FILENAME", &file.to_string_lossy())])).into_owned()
            };
            assert_eq!(page(inner.join("wp-admin").join("post.php")).contains(SCRIPT), !skip_inner, "{order}, {skip_inner}");
            assert!(page(inner.join("index.php")).contains("encodeURIComponent(\"blog\")"), "{order}, {skip_inner}");
            assert!(page(outer.join("index.php")).contains("encodeURIComponent(\"outer\")"), "{order}, {skip_inner}");
            sites.reverse();
        }
    }
}
