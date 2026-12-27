//! `sites.check`: does a site's own address answer with a page? The wizard says "Your site is
//! live" only after this. The request goes to EnvKit's web server on this machine with the site's
//! name, so it needs neither the hosts file nor a trusted certificate.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::ai::aiops::doctor::{extract_error, latest_error, probe_live_site, site_log_tails, Http, LogTail};
use crate::engine::Engine;

/// A dev server answers its first request only once it has compiled.
const WAIT: Duration = Duration::from_secs(25);
/// WordPress goes to its installer, an app to its login page: that page is the one a person sees.
const MAX_HOPS: usize = 10;

/// The path of a redirect that stays on `host`; None = it leaves the site (never followed).
fn same_site_path(host: &str, location: &str) -> Option<String> {
    let loc = location.split('#').next().unwrap_or("");
    if loc.starts_with('/') && !loc.starts_with("//") {
        return Some(loc.to_string());
    }
    let rest = loc.strip_prefix("https://").or_else(|| loc.strip_prefix("http://"))?;
    let at = rest.find(['/', '?']).unwrap_or(rest.len());
    let name = rest[..at].split(':').next().unwrap_or("");
    let path = &rest[at..];
    name.eq_ignore_ascii_case(host).then(|| if path.starts_with('/') { path.to_string() } else { format!("/{path}") })
}

/// PHP's own error output, which it sends with a 200 when the page had already started.
fn php_fatal(body: &str) -> Option<String> {
    let r = regex::Regex::new(r"(?s)<b>(?:Fatal error|Parse error)</b>:\s+(.{1,600}?)\s+in <b>").ok()?;
    let m = r.captures(body)?[1].to_string();
    Some(m.lines().next().unwrap_or("").trim().chars().take(400).collect())
}

fn title(body: &str) -> Option<String> {
    let r = regex::Regex::new(r"(?is)<title[^>]*>\s*(.*?)\s*</title>").ok()?;
    let t = r.captures(body)?[1].split_whitespace().collect::<Vec<_>>().join(" ");
    (!t.is_empty()).then(|| t.chars().take(200).collect())
}

/// `state`: "ok", "empty" (it answers, but has no page at `/`) or "error"; `reason` names the two
/// causes with a known fix; `error` is the project's own words.
/// `loops`: its redirects never reach a page.
pub fn verdict(http: &Http, logs: &[LogTail], loops: bool) -> Value {
    if loops {
        return json!({ "state": "error", "status": http.status, "reason": null, "error": "This page keeps redirecting to itself." });
    }
    let fatal = php_fatal(&http.body);
    let state = match http.status {
        200..=299 if fatal.is_some() => "error",
        0 | 500..=599 => "error",
        403 | 404 => "empty",
        // 401, 405…: something is there and it answered.
        _ => "ok",
    };
    if state != "error" {
        return json!({ "state": state, "status": http.status, "reason": null, "error": null });
    }
    let logged = latest_error(logs).and_then(|(_, line)| extract_error(&line)).map(|e| e.0);
    let error = fatal
        .or(logged)
        .or_else(|| http.error.clone())
        .or_else(|| title(&http.body))
        .filter(|m| !m.is_empty());
    let all = format!("{}\n{}", error.as_deref().unwrap_or(""), http.body);
    let has = |p: &str| regex::Regex::new(p).is_ok_and(|r| r.is_match(&all));
    let reason = if has(r"(?i)SQLSTATE|Error establishing a database connection|could not connect to server|ECONNREFUSED [\d.:]*:(3306|5432|27017)|Unknown database") {
        Some("database")
    } else if has(r"(?i)vendor[/\\]autoload\.php|Cannot find module|Module not found") {
        Some("packages")
    } else {
        None
    };
    json!({ "state": state, "status": http.status, "reason": reason, "error": error })
}

/// Where a site with nothing at `/` keeps its page: a build or web folder inside the project.
const PAGE_FOLDERS: [&str; 8] = ["dist", "build", "out", "www", "htdocs", "web", "html", "site"];

fn has_index(dir: &Path) -> bool {
    ["index.html", "index.htm", "index.php"].iter().any(|f| dir.join(f).is_file())
}

/// A Go, Rust or Python project: a start page beside its code would only get in the way.
fn is_program(root: &Path) -> bool {
    ["go.mod", "Cargo.toml", "requirements.txt", "pyproject.toml", "manage.py", "Pipfile"].iter().any(|f| root.join(f).is_file())
}

fn page_folder(root: &Path) -> Option<&'static str> {
    PAGE_FOLDERS.into_iter().find(|d| has_index(&root.join(d)))
}

/// The dev server or PHP behind the web server isn't answering yet.
fn starting(http: &Http) -> bool {
    matches!(http.status, 0 | 502 | 503 | 504)
}

impl Engine {
    pub async fn site_check(&self, name: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        let host = self.site_hostname(name);
        let ports = self.config.get().ports.clone();
        let ca = std::fs::read_to_string(crate::os::ca::ca_paths(&self.data).0).ok();
        let (http, loops) = tokio::task::spawn_blocking(move || {
            let until = Instant::now() + WAIT;
            loop {
                let mut path = "/".to_string();
                let mut hops = 0;
                // A page that sets a cookie and comes back works in a browser; this has no cookies.
                let mut cookies = false;
                let (http, loops) = loop {
                    let http = probe_live_site(&host, ports.https, ports.http, ca.clone(), &path, until);
                    cookies |= http.sets_cookie;
                    let next = http.location.as_deref().filter(|_| (300..400).contains(&http.status)).and_then(|l| same_site_path(&host, l));
                    match next {
                        Some(p) if hops < MAX_HOPS && p != path => {
                            path = p;
                            hops += 1;
                        }
                        next => break (http, next.is_some() && !cookies),
                    }
                };
                if !starting(&http) || Instant::now() >= until {
                    return (http, loops);
                }
                std::thread::sleep(Duration::from_millis(400));
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        let logs = if http.status == 0 || http.status >= 500 { site_log_tails(self, &site) } else { vec![] };
        let mut v = verdict(&http, &logs, loops);
        // Only a plain folder: an app that answers 404 at `/` has its own pages elsewhere.
        if v["state"] == "empty" && matches!(site.framework().as_ref(), "generic" | "static") {
            v["pageIn"] = json!(page_folder(&site.root));
            v["canAddPage"] = json!(!has_index(&site.served_dir()) && !is_program(&site.root));
        }
        Ok(v)
    }

    /// `sites.addStartPage`: the starter page as `index.html` in a site's folder that has none.
    pub fn add_start_page(&self, name: &str) -> Result<Value, String> {
        let dir = self.site_record(name)?.served_dir();
        if has_index(&dir) {
            return Err("This folder already has a start page.".into());
        }
        let file = dir.join("index.html");
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let written = std::io::Write::write_all(&mut f, crate::sites::starter::landing_page(name, Some("html")).as_bytes());
        drop(f);
        if let Err(e) = written {
            // Half a page would count as the site's own from now on.
            let _ = std::fs::remove_file(&file);
            return Err(format!("{}: {e}", file.display()));
        }
        Ok(json!({ "path": file }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(status: u16, body: &str) -> Http {
        Http { status, body: body.into(), error: None, location: None, sets_cookie: false }
    }
    fn state(status: u16, body: &str) -> String {
        verdict(&http(status, body), &[], false)["state"].as_str().unwrap().to_string()
    }

    #[test]
    fn only_a_page_is_ok() {
        assert_eq!(state(200, "<h1>Hi</h1>"), "ok");
        assert_eq!(state(302, ""), "ok");
        assert_eq!(verdict(&http(302, ""), &[], true)["state"], "error");
        assert_eq!(state(401, ""), "ok");
        assert_eq!(state(404, "404 Not Found"), "empty");
        assert_eq!(state(403, ""), "empty");
        assert_eq!(state(500, ""), "error");
        assert_eq!(state(0, ""), "error");
    }

    #[test]
    fn finds_the_page_in_a_build_folder() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!((has_index(d.path()), page_folder(d.path())), (false, None));
        std::fs::create_dir(d.path().join("dist")).unwrap();
        assert_eq!(page_folder(d.path()), None, "an empty folder is not a page");
        std::fs::write(d.path().join("dist/index.html"), "hi").unwrap();
        assert_eq!((has_index(d.path()), page_folder(d.path())), (false, Some("dist")));
        assert!(!is_program(d.path()));
        std::fs::write(d.path().join("go.mod"), "").unwrap();
        assert!(is_program(d.path()));
    }

    #[test]
    fn php_can_fail_with_a_200() {
        let v = verdict(&http(200, "<p>Top</p><br />\n<b>Fatal error</b>:  Uncaught Error: Call to undefined function foo() in C:\\p\\index.php:3\nStack trace:\n#0 {main}\n  thrown in <b>C:\\p\\index.php</b> on line <b>3</b><br />"), &[], false);
        assert_eq!((v["state"].as_str(), v["error"].as_str().unwrap().contains("undefined function foo()")), (Some("error"), true));
        // An article about errors is a page like any other.
        assert_eq!(state(200, "<h1>How to fix a Fatal error in PHP</h1>"), "ok");
    }

    #[test]
    fn the_projects_own_error_and_its_known_causes() {
        let log = |l: &str| vec![LogTail { label: "laravel.log".into(), lines: vec![l.into()] }];
        let db = verdict(&http(500, "<title>Server Error</title>"), &log("[2026-12-23 10:00:00] local.ERROR: SQLSTATE[HY000] [1049] Unknown database 'shop' {\"exception\":"), false);
        assert_eq!(db["reason"], "database");
        assert!(db["error"].as_str().unwrap().contains("Unknown database 'shop'"), "{db}");
        let vendor = verdict(&http(200, "<b>Warning</b>: x<br /><b>Fatal error</b>:  Uncaught Error: Failed opening required 'vendor/autoload.php' in <b>i.php</b>"), &[], false);
        assert_eq!(vendor["reason"], "packages");
        let plain = verdict(&http(500, "<title>Server   Error</title>"), &[], false);
        assert_eq!((&plain["reason"], plain["error"].as_str()), (&Value::Null, Some("Server Error")));
    }

    #[test]
    fn a_redirect_is_followed_only_inside_the_site() {
        assert_eq!(same_site_path("a.test", "/login").as_deref(), Some("/login"));
        assert_eq!(same_site_path("a.test", "https://A.test:8443/wp-admin/install.php").as_deref(), Some("/wp-admin/install.php"));
        assert_eq!(same_site_path("a.test", "https://a.test?x=1").as_deref(), Some("/?x=1"));
        assert_eq!(same_site_path("a.test", "https://example.com/"), None);
        assert_eq!(same_site_path("a.test", "//example.com/"), None);
        assert_eq!(same_site_path("a.test", "https://a.test.example.com/"), None);
    }
}
