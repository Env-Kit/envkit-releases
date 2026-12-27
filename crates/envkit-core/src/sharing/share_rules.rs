//! Rules of the project that mean something else on a share.
//!
//! A tunnel runs on this computer, so the web server sees every visitor come from 127.0.0.1. "Only
//! this computer" in a `.htaccess` (`Require local`, `Allow from 127.0.0.1`) or in a site's extra
//! nginx lines (`allow 127.0.0.1; deny all;`) then lets the whole internet in. EnvKit's own gates
//! know a visitor by the tunnel's header (`visitor.rs`); the project's can't, so the check names the
//! file. On Apache a share's login also opens a folder with a login of its own: the share's
//! `<Location "/">` merges after every `.htaccess`, so its `AuthUserFile` is the one that counts.
//!
//! It is a look at the text, not Apache's reading of it: a rule in a file it doesn't get to, or one
//! that asks PHP for the address, is not found. For nginx, the files an `include` names and the
//! `geo` and `map` blocks of a vhost file of the user's own are read too.

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::settings::config::Site;

/// A warning id of `share_tools::check`, and the file it is about (from the served folder).
pub type Found = (&'static str, Option<String>);

/// How far the look goes, nearest folders first: the check of a big project stays quick.
const MAX_DIRS: usize = 4000;
const MAX_DEPTH: usize = 8;
const MAX_TIME: Duration = Duration::from_millis(600);
const MAX_FILE: u64 = 256 * 1024;

/// `unit`: the web server (`web_server::unit`). Only Apache reads `.htaccess`, only nginx has extra
/// lines, and a site that only forwards to a port has neither rule in the way. `nginx_conf`: the
/// folder of nginx.conf, where an `include` starts.
pub fn find(site: &Site, unit: &str, nginx_conf: &Path) -> Vec<Found> {
    match unit {
        "apache" if site.upstream_port().is_none() => htaccess(&site.served_dir(), MAX_DIRS, MAX_TIME),
        "nginx" if site.nginx_extra.as_deref().is_some_and(|extra| nginx_rule(extra, nginx_conf)) => vec![("address_rule_extra", None)],
        _ => vec![],
    }
}

/// The first `.htaccess` with a rule by address, and the first with a login of its own.
fn htaccess(served: &Path, max_dirs: usize, max_time: Duration) -> Vec<Found> {
    let until = Instant::now() + max_time;
    let (mut address, mut login) = (None, None);
    let mut folders = VecDeque::from([(served.to_path_buf(), 0)]);
    let mut looked = 0;
    while let Some((dir, depth)) = folders.pop_front() {
        looked += 1;
        if looked > max_dirs || Instant::now() > until || (address.is_some() && login.is_some()) {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut below = vec![];
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // A link's own type: a folder that links back up is not followed.
            let Ok(kind) = e.file_type() else { continue };
            if name.eq_ignore_ascii_case(".htaccess") && !kind.is_dir() {
                let text = read(&e.path());
                let file = || e.path().strip_prefix(served).ok().map(|p| p.to_string_lossy().replace('\\', "/"));
                for line in lines(&text) {
                    if address.is_none() && apache_rule(&line) {
                        address = file();
                    }
                    if login.is_none() && word(&line, 0) == "authuserfile" {
                        login = file();
                    }
                }
            } else if kind.is_dir() && depth < MAX_DEPTH && !name.starts_with('.') && name != "node_modules" {
                below.push(e.path());
            }
        }
        below.sort();
        folders.extend(below.into_iter().map(|d| (d, depth + 1)));
    }
    let mut out = vec![];
    out.extend(address.map(|f| ("address_rule", Some(f))));
    out.extend(login.map(|f| ("folder_password", Some(f))));
    out
}

fn read(file: &Path) -> String {
    let mut bytes = vec![];
    let _ = std::fs::File::open(file).and_then(|f| f.take(MAX_FILE).read_to_end(&mut bytes));
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The directives in lower case: no comments, a `\` at a line's end joins the next one.
fn lines(text: &str) -> Vec<String> {
    let joined = text.replace("\r\n", "\n").replace("\\\n", " ");
    joined.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_lowercase).collect()
}

fn word(line: &str, n: usize) -> &str {
    line.split_whitespace().nth(n).unwrap_or_default()
}

/// This computer's address, as a rule or a regex writes it (`127.0.0.1`, `^127\.`, `::1`).
fn names_this_computer(text: &str) -> bool {
    static RE: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)(?:^|[^0-9a-f:.])(?:(?:::ffff:)?127(?:[^0-9]|$)|::1(?:[^0-9a-f:]|$)|localhost(?:[^a-z0-9.-]|$))").ok());
    re.as_ref().is_some_and(|re| re.is_match(&text.replace('\\', "")))
}

/// `line`: one of [`lines`].
fn apache_rule(line: &str) -> bool {
    match (word(line, 0), word(line, 1)) {
        ("require", "local") => true,
        ("require", "ip" | "host" | "forward-dns") | ("allow", "from") => names_this_computer(line),
        // A rule that keeps this computer out keeps visitors out.
        ("require", "not") | ("deny", _) => false,
        // RewriteCond, SetEnvIf, <If>, Require expr.
        _ => (line.contains("remote_addr") || line.contains("remote_host") || (line.starts_with("<if") && line.contains("-r"))) && names_this_computer(line),
    }
}

fn nginx_rule(extra: &str, conf: &Path) -> bool {
    let lines = with_includes(extra, conf);
    let by_address = address_variables(&format!("{}\n{lines}", with_includes("include custom/*.conf;", conf)));
    let parts = || lines.split([';', '{', '}']).map(str::trim);
    // (`satisfy any`: whoever is allowed needs no login.)
    let others_out = parts().any(|p| word(p, 0) == "deny" || (word(p, 0) == "satisfy" && word(p, 1) == "any"));
    parts().any(|p| match word(p, 0) {
        "allow" => others_out && names_this_computer(p),
        "auth_basic" => uses(p, &by_address),
        _ => p.starts_with("if") && (uses(p, &by_address) || (p.contains("$remote_addr") && names_this_computer(p))),
    })
}

/// nginx lines in lower case without comments, each `include` followed by what is in its files.
fn with_includes(text: &str, conf: &Path) -> String {
    const MAX_FILES: usize = 50;
    let mut out = String::new();
    let mut seen = std::collections::HashSet::new();
    let mut todo = VecDeque::from([text.to_string()]);
    while let Some(text) = todo.pop_front() {
        let text: Vec<&str> = text.lines().map(|l| l.split('#').next().unwrap_or_default()).collect();
        let text = text.join("\n");
        for named in text.split([';', '{', '}']).filter_map(|p| p.trim().strip_prefix("include")).filter(|p| p.starts_with(char::is_whitespace)) {
            for file in included(&conf.join(named.trim().trim_matches(['"', '\'']))) {
                if seen.len() < MAX_FILES && seen.insert(file.clone()) {
                    todo.push_back(read(&file));
                }
            }
        }
        out.push_str(&text.to_lowercase());
        out.push('\n');
    }
    out
}

/// The files an `include` names; `*` only in the file's name.
fn included(path: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().map(|n| n.to_string_lossy().into_owned())) else { return vec![] };
    let Some((start, end)) = name.split_once('*') else { return vec![path.to_path_buf()] };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.retain(|f| f.file_name().map(|n| n.to_string_lossy()).is_some_and(|n| n.len() >= start.len() + end.len() && n.starts_with(start) && n.ends_with(end)));
    files.sort();
    files
}

/// The variables a `geo` or `map` sets for this computer's address.
fn address_variables(text: &str) -> Vec<String> {
    static RE: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\b(geo|map)\s+(?:(\S+)\s+)?\$(\w+)\s*\{([^}]*)\}").ok());
    let Some(re) = re else { return vec![] };
    let mut out: Vec<String> = vec![];
    for block in re.captures_iter(text) {
        let source = block.get(2).map_or(if &block[1] == "geo" { "$remote_addr" } else { "" }, |m| m.as_str());
        if (source.contains("$remote_addr") && names_this_computer(&block[4])) || uses(source, &out) {
            out.push(block[3].to_string());
        }
    }
    out
}

fn uses(text: &str, variables: &[String]) -> bool {
    let ends = |rest: &str| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    variables.iter().any(|v| [format!("${v}"), format!("${{{v}}}")].iter().any(|v| text.match_indices(v.as_str()).any(|(i, _)| ends(&text[i + v.len()..]))))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn site(files: &[(&str, &str)]) -> (tempfile::TempDir, Site) {
        let t = tempfile::tempdir().unwrap();
        for (f, text) in files {
            let p = t.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let s = Site { name: "shop".into(), root: t.path().into(), framework: Some("generic".into()), ..Default::default() };
        (t, s)
    }

    #[test]
    fn a_rule_by_address_is_named() {
        for rule in [
            "Require local",
            "  require   LOCAL",
            "Require ip 127.0.0.1",
            "Require ip 10.0.0.0/8 127.0.0.0/8",
            "Require ip ::1",
            "Require host localhost",
            "Order deny,allow\nDeny from all\nAllow from 127.0.0.1 ::1",
            "RewriteCond %{REMOTE_ADDR} !^127\\.0\\.0\\.1$\nRewriteRule ^ - [F]",
            "RewriteCond %{REMOTE_ADDR} !^(127|10)\\.",
            "SetEnvIf Remote_Addr ^127\\. ok",
            "Require expr %{REMOTE_ADDR} == '127.0.0.1'",
            "<If \"! -R '127.0.0.0/8'\">\nRequire all denied\n</If>",
            "<Files \"a.txt\">\r\nRequire \\\r\n  local\r\n</Files>",
        ] {
            let (_t, s) = site(&[("index.php", ""), ("office/.htaccess", rule)]);
            assert_eq!(find(&s, "apache", Path::new("")), [("address_rule", Some("office/.htaccess".to_string()))], "{rule}");
            assert!(find(&s, "nginx", Path::new("")).is_empty() && find(&s, "caddy", Path::new("")).is_empty() && find(&s, "frankenphp", Path::new("")).is_empty(), "nobody else reads the file");
        }
        for rule in ["# Require local", "Require all granted", "Require all denied", "Require not ip 127.0.0.1", "Deny from 127.0.0.1", "Allow from 10.127.0.1", "Require ip 192.168.0.0/16", "RewriteCond %{HTTP_HOST} ^localhost$", "RewriteCond %{REMOTE_ADDR} ^10\\.", "Require host localhost.example.com", ""] {
            let (_t, s) = site(&[("index.php", ""), (".htaccess", rule)]);
            assert_eq!(find(&s, "apache", Path::new("")), [], "{rule}");
        }
    }

    #[test]
    fn a_folder_with_its_own_login_is_named() {
        let (_t, mut s) = site(&[("index.php", ""), ("b/.htaccess", "AuthType Basic\nAuthUserFile C:/x\nRequire valid-user"), ("a/deep/.htaccess", "AuthUserFile C:/x\nRequire local"), ("web/index.php", "")]);
        assert_eq!(find(&s, "apache", Path::new("")), [("address_rule", Some("a/deep/.htaccess".to_string())), ("folder_password", Some("b/.htaccess".to_string()))], "the nearest file");
        // Only what is served, and only what Apache itself serves.
        s.doc_root = "web".into();
        assert_eq!(find(&s, "apache", Path::new("")), []);
        s.doc_root = String::new();
        s.framework = Some("proxy".into());
        s.proxy_port = Some(3000);
        assert_eq!(find(&s, "apache", Path::new("")), []);
    }

    #[test]
    fn the_extra_nginx_lines_are_read_too() {
        let (_t, mut s) = site(&[]);
        // nginx.conf's folder: a user's own files, and the http-level ones of `custom`.
        let conf = tempfile::tempdir().unwrap();
        std::fs::create_dir(conf.path().join("custom")).unwrap();
        for (file, text) in [
            ("office.inc", "allow 127.0.0.1;\ndeny all;"),
            ("more.inc", "include office.*;"),
            ("loop.inc", "include loop.inc;"),
            ("custom/own.conf", "geo $local { default 0; 127.0.0.0/8 1; }\ngeo $lan { default 0; 10.0.0.0/8 1; }\ngeo $http_x $named { 127.0.0.1 1; }\nmap $remote_addr $realm { default \"Staff\"; ~^127\\. off; }\nmap $local $level { 1 staff; }\nmap $http_host $site { localhost 1; }"),
        ] {
            std::fs::write(conf.path().join(file), text).unwrap();
        }
        let mut hit = |extra: &str| {
            s.nginx_extra = Some(extra.into());
            assert!(find(&s, "apache", Path::new("")).is_empty(), "nginx's lines");
            find(&s, "nginx", conf.path()) == [("address_rule_extra", None)]
        };
        for yes in ["location /admin { allow 127.0.0.1; deny all; }", "allow ::1;\nallow 127.0.0.0/8;\ndeny all;", "if ($remote_addr != 127.0.0.1) { return 403; }", "if ($remote_addr !~ \"^127\\.\") { return 403; }", "satisfy any;\nallow 127.0.0.1;\nauth_basic x;", "location /a { include office.inc; }", "include \"more.inc\";", "if ($local = 0) { return 403; }", "auth_basic $realm;", "if ($level != staff) { return 403; }"] {
            assert!(hit(yes), "{yes}");
        }
        for no in ["", "add_header X 1;", "# allow 127.0.0.1; deny all;", "allow 192.168.1.0/24; deny all;", "allow 127.0.0.1;", "proxy_pass http://127.0.0.1:3000;\ndeny 10.0.0.1;", "satisfy all;\nallow 127.0.0.1;", "include loop.inc;", "include nowhere.inc;", "if ($lan) { return 403; }", "if ($named) { return 403; }", "if ($site) { return 403; }", "add_header X $local;", "if ($locale) { return 403; }"] {
            assert!(!hit(no), "{no}");
        }
    }

    /// The look has an end, and starts with the nearest folders.
    #[test]
    fn a_big_project_is_looked_at_in_part() {
        let (t, s) = site(&[("a/.htaccess", "Require local"), ("node_modules/x/.htaccess", "AuthUserFile x"), (".git/.htaccess", "AuthUserFile x"), ("a/b/c/.htaccess", "AuthUserFile x")]);
        for i in 0..60 {
            std::fs::create_dir_all(t.path().join(format!("m{i}/x/y"))).unwrap();
        }
        let long = Duration::from_secs(60);
        assert_eq!(htaccess(&s.root, 30, long), [("address_rule", Some("a/.htaccess".to_string()))], "the third level is not reached");
        assert_eq!(htaccess(&s.root, 4000, long).len(), 2);
        assert_eq!(htaccess(&s.root, 4000, Duration::ZERO), [], "out of time");
        std::fs::write(t.path().join("a/.htaccess"), format!("{}\nRequire local\n", "#".repeat(300_000))).unwrap();
        assert_eq!(htaccess(&s.root, 30, long), [], "a file is read up to a limit");
    }
}
