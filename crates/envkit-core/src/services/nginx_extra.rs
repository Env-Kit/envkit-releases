//! A site's "Extra nginx directives" (a port of render/nginx-extra-lint.ts). The text goes into
//! the site's `server {}` block verbatim, so a php.ini line pasted here would stop nginx for every
//! site: a SHAPE check rejects the unambiguous mistakes and leaves the rest to `nginx -t`.

pub const BEGIN: &str = "# envkit-extra:begin";
pub const END: &str = "# envkit-extra:end";

/// Block-opening directives that are only legal outside a server block.
const NOT_ALLOWED_IN_SERVER: &[&str] = &[
    "http", "server", "events", "stream", "mail", "upstream", "map", "geo", "split_clients", "limit_req_zone", "limit_conn_zone",
    "proxy_cache_path", "fastcgi_cache_path", "log_format",
];

/// Directives that take exactly one path: an unquoted space splits it in two.
const SINGLE_PATH_DIRECTIVES: &[&str] = &[
    "alias", "root", "include", "ssl_certificate", "ssl_certificate_key", "ssl_trusted_certificate", "ssl_client_certificate",
    "ssl_dhparam", "ssl_crl", "ssl_password_file", "auth_basic_user_file",
];

const PHP_INI_PREFIXES: &[&str] = &["zend.", "opcache.", "xdebug.", "session.", "date.", "mbstring.", "mysqli.", "pdo_"];
const PHP_INI_NAMES: &[&str] = &[
    "max_input_vars", "max_input_time", "max_execution_time", "memory_limit", "upload_max_filesize", "post_max_size", "display_errors",
    "display_startup_errors", "error_reporting", "error_log", "log_errors", "short_open_tag", "extension", "zend_extension",
    "extension_dir", "output_buffering", "realpath_cache_size", "file_uploads", "max_file_uploads", "default_socket_timeout",
];

/// Comments and quoted-string bodies blanked (same length, newlines kept), so a `;` or `{`
/// inside them can't fool the scan (maskNginxInert).
pub fn mask_inert(text: &str) -> Vec<char> {
    let src: Vec<char> = text.chars().collect();
    let mut out = src.clone();
    let (mut comment, mut quote) = (false, None::<char>);
    let mut i = 0;
    while i < src.len() {
        let ch = src[i];
        if ch == '\n' {
            comment = false;
            quote = None;
        } else if comment {
            out[i] = ' ';
        } else if let Some(q) = quote {
            if ch == '\\' && i + 1 < src.len() && src[i + 1] != '\n' {
                out[i] = ' ';
                out[i + 1] = ' ';
                i += 1;
            } else if ch == q {
                quote = None;
            } else {
                out[i] = ' ';
            }
        } else if ch == '#' {
            comment = true;
            out[i] = ' ';
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        }
        i += 1;
    }
    out
}

fn looks_like_php_ini(name: &str) -> bool {
    let n = name.to_lowercase();
    PHP_INI_NAMES.contains(&n.as_str()) || PHP_INI_PREFIXES.iter().any(|p| n.starts_with(p))
}

fn php_ini_fix(name: &str, value: &str) -> String {
    let v = if value.trim().is_empty() { "<value>" } else { value.trim() };
    format!(
        "“{name}” looks like a php.ini setting, not an nginx directive. Set it in php.ini (Services → PHP → Settings) or pass it to PHP \
         from nginx with: fastcgi_param PHP_VALUE \"{name}={v}\";"
    )
}

fn line_of(raw: &[char], offset: usize) -> usize {
    1 + raw.iter().take(offset).filter(|c| **c == '\n').count()
}

fn is_name(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_alphabetic() || f == '_') && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
}

/// `key = value` / `key=value`: (key, value) when the statement is an ini line.
fn ini_line(stmt: &str) -> Option<(String, String)> {
    let (k, v) = stmt.split_once('=')?;
    let k = k.trim_end();
    let mut c = k.chars();
    let ok = c.next().is_some_and(|f| f.is_ascii_alphabetic() || f == '_') && c.all(|x| x.is_ascii_alphanumeric() || x == '_' || x == '.');
    ok.then(|| (k.to_string(), v.trim_start().to_string()))
}

/// Tokens of a masked statement the way the TS regex reads them: quoted runs, or runs of
/// non-space where `\x` keeps the next character in the token.
fn path_args(masked: &str) -> usize {
    let s: Vec<char> = masked.trim().chars().collect();
    let (mut n, mut i) = (0usize, 0usize);
    while i < s.len() {
        if s[i].is_whitespace() {
            i += 1;
            continue;
        }
        n += 1;
        if s[i] == '"' || s[i] == '\'' {
            let q = s[i];
            i += 1;
            while i < s.len() && s[i] != q && s[i] != '\n' {
                i += 1;
            }
            i += 1;
        } else {
            while i < s.len() && !s[i].is_whitespace() && s[i] != '"' && s[i] != '\'' {
                i += if s[i] == '\\' { 2 } else { 1 };
            }
        }
    }
    n.saturating_sub(1)
}

#[derive(Clone, Copy, PartialEq)]
enum End {
    Semi,
    Brace,
    Eof,
}

fn check(raw: &[char], masked: &[char], start: usize, end: usize, term: End) -> Option<String> {
    let m: String = masked[start..end].iter().collect();
    let r: String = raw[start..end].iter().collect();
    if m.trim().is_empty() {
        return None;
    }
    let first = start + (m.chars().count() - m.trim_start().chars().count());
    let line = line_of(raw, first);
    let tokens: Vec<&str> = m.split_whitespace().collect();
    let name = tokens[0];
    let raw_tokens: Vec<&str> = r.split_whitespace().collect();

    if let Some((key, value)) = ini_line(r.trim()) {
        if tokens.get(1) == Some(&"=") || name.contains('=') {
            let value = value.split('\n').next().unwrap_or("").trim_end().trim_end_matches(';').trim_end().to_string();
            let why = if looks_like_php_ini(&key) {
                php_ini_fix(&key, &value)
            } else {
                format!("“{key} = …” is an ini-style setting, not an nginx directive (nginx directives are “name value;” with no equals sign).")
            };
            return Some(format!("Line {line}: {why}"));
        }
    }
    if term == End::Eof {
        let shown = raw_tokens.iter().take(4).copied().collect::<Vec<_>>().join(" ");
        let more = if raw_tokens.len() > 4 { " …" } else { "" };
        return Some(format!("Line {line}: “{shown}{more}” isn't terminated — every nginx directive ends with “;” (or opens a block with “{{”)."));
    }
    if !is_name(name) {
        let why = if looks_like_php_ini(name) { php_ini_fix(name, &raw_tokens[1..].join(" ")) } else { format!("“{name}” isn't a valid nginx directive name.") };
        return Some(format!("Line {line}: {why}"));
    }
    let lower = name.to_lowercase();
    if term == End::Semi && SINGLE_PATH_DIRECTIVES.contains(&lower.as_str()) {
        let args = path_args(&m);
        if args > 1 {
            let value: String = raw[first..end].iter().collect::<String>()[name.len()..].trim().to_string();
            return Some(format!(
                "Line {line}: the path in “{name}” contains a space, so nginx reads it as {args} arguments and refuses to start. Put the path in \
                 double quotes: {name} \"{value}\";"
            ));
        }
    }
    if NOT_ALLOWED_IN_SERVER.contains(&lower.as_str()) {
        if term == End::Brace {
            return Some(format!(
                "Line {line}: a “{name}” block isn't allowed here — the extra directives are placed inside this site's server {{}} block, so only \
                 server-level directives (location, add_header, rewrite, try_files, …) can go here."
            ));
        }
        if lower != "server" {
            return Some(format!("Line {line}: “{name}” is an http-level directive and isn't allowed inside a site's server {{}} block."));
        }
    }
    None
}

/// lintNginxExtra: the first problem in the directives, or None when they are plausibly nginx.
pub fn lint(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    let raw: Vec<char> = text.chars().collect();
    let masked = mask_inert(text);
    let (mut depth, mut start) = (0i32, 0usize);
    for (i, ch) in masked.iter().enumerate() {
        match ch {
            ';' | '{' => {
                if let Some(p) = check(&raw, &masked, start, i, if *ch == ';' { End::Semi } else { End::Brace }) {
                    return Some(p);
                }
                if *ch == '{' {
                    depth += 1;
                }
                start = i + 1;
            }
            '}' => {
                if masked[start..i].iter().any(|c| !c.is_whitespace()) {
                    if let Some(p) = check(&raw, &masked, start, i, End::Eof) {
                        return Some(p);
                    }
                }
                depth -= 1;
                if depth < 0 {
                    let line = line_of(&raw, i);
                    return Some(format!("Line {line}: unexpected “}}” — there is no open block to close."));
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if let Some(p) = check(&raw, &masked, start, masked.len(), End::Eof) {
        return Some(p);
    }
    (depth > 0).then(|| "A “{” block is never closed — add the missing “}”.".to_string())
}

/// The site whose extra directives hold line `line` (1-based) of the rendered config (a port of
/// siteOwningGeneratedLine). None for a line EnvKit wrote itself.
fn site_owning_line(conf: &str, line: usize) -> Option<String> {
    let lines: Vec<&str> = conf.lines().map(str::trim).collect();
    if line == 0 || line > lines.len() {
        return None;
    }
    for l in lines[..line].iter().rev() {
        // The markers wrap the extras below the block's header, so either of these means the
        // line is in the generated part (not `}`: the user's own `location {}` closes with one).
        if l.starts_with(END) || l.starts_with("server {") {
            return None;
        }
        if let Some(name) = l.strip_prefix(BEGIN) {
            return Some(name.trim().to_string()).filter(|n| !n.is_empty());
        }
    }
    None
}

/// The file nginx names as not there. `open() "f" failed (2: ...)`; on Windows it calls
/// `CreateFile()`, which answers 3 when the folder is missing too. (3 means something else in the
/// other systems' `open()`.)
fn missing_file(what: &str) -> Option<&str> {
    let after = |call: &str, code: &str| what.split_once(call)?.1.split_once(code).map(|(f, _)| f);
    after("open() \"", "\" failed (2:").or_else(|| after("CreateFile() \"", "\" failed (2:")).or_else(|| after("CreateFile() \"", "\" failed (3:"))
}

/// What to add to an `nginx -t` refusal whose line is in a site's extra directives: that site and
/// where to edit them. The check covers every site, so without it adding a site failed on another
/// site's line and the error named only nginx.conf. `conf` is the
/// rendered nginx.conf nginx was given, `conf_path` its path.
pub fn refusal_hint(error: &str, conf_path: &str, conf: &str) -> Option<String> {
    let at = format!(" in {}:", conf_path.replace('\\', "/")).to_ascii_lowercase();
    let emerg = error.lines().find(|l| l.contains("[emerg]"))?.replace('\\', "/");
    let (what, line) = emerg.to_ascii_lowercase().rfind(&at).and_then(|i| Some((emerg.get(..i)?.to_string(), emerg.get(i + at.len()..)?.trim().parse().ok()?)))?;
    let site = site_owning_line(conf, line)?;
    let missing = missing_file(&what);
    let fix = match missing {
        Some(f) => format!("They include {f}, which doesn't exist (moved, renamed, or on a drive that isn't connected). Put the file back, or fix or remove that line"),
        None => "Fix or remove that line".to_string(),
    };
    Some(format!(
        "The failing line comes from the custom nginx directives of site \"{site}\" (Sites → {site} → Rewrites → Extra nginx directives). {fix}, then try again: nginx refuses every site's changes until then."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC_CONF: &str = "/Users/a/Library/Application Support/envkit/conf/nginx/nginx.conf";

    /// nginx.conf with blog's include on line 112, the line the error names.
    fn blog_conf() -> String {
        let mut lines = vec!["    # generated".to_string(); 108];
        lines.extend(
            [
                "    server {",
                "        server_name blog.test;",
                "        # envkit-extra:begin blog",
                "        include \"/Volumes/Work Disk/Sites/blog/webserver-configs/security.conf\";",
                "        # envkit-extra:end",
                "        location / { }",
                "    }",
            ]
            .map(String::from),
        );
        lines.join("\n")
    }

    /// What nginx says when the included file is gone.
    const GONE_INCLUDE: &str = "nginx: [emerg] open() \"/Volumes/Work Disk/Sites/blog/webserver-configs/security.conf\" failed (2: No such file or directory) in /Users/a/Library/Application Support/envkit/conf/nginx/nginx.conf:112\nnginx: configuration file /Users/a/Library/Application Support/envkit/conf/nginx/nginx.conf test failed";

    #[test]
    fn a_missing_include_names_the_site_and_the_file() {
        let h = refusal_hint(GONE_INCLUDE, MAC_CONF, &blog_conf()).unwrap();
        assert!(h.contains("custom nginx directives of site \"blog\""), "{h}");
        assert!(h.contains("They include /Volumes/Work Disk/Sites/blog/webserver-configs/security.conf, which doesn't exist"), "{h}");
        // Shown to the user with the fix: not an EnvKit fault to report.
        assert!(!crate::app::error_report::is_benign(GONE_INCLUDE));
        assert!(crate::app::error_report::is_benign(&format!("site shop was not added: {GONE_INCLUDE}\n\n{h}")));
    }

    /// nginx on Windows names its own call, and tells a missing file from a missing folder.
    #[test]
    fn a_missing_include_on_windows_names_the_file_too() {
        let conf = "C:\\ProgramData\\envkit\\conf\\nginx\\nginx.conf";
        let refused = |call: &str| format!("nginx: [emerg] {call} in C:\\ProgramData\\envkit\\conf\\nginx/nginx.conf:112\nnginx: configuration file C:\\ProgramData\\envkit\\conf\\nginx/nginx.conf test failed");
        for gone in [
            "CreateFile() \"C:/sites/blog/security.conf\" failed (2: The system cannot find the file specified)",
            "CreateFile() \"C:/sites/blog/security.conf\" failed (3: The system cannot find the path specified)",
        ] {
            let h = refusal_hint(&refused(gone), conf, &blog_conf()).unwrap();
            assert!(h.contains("site \"blog\"") && h.contains("They include C:/sites/blog/security.conf, which doesn't exist"), "{gone}: {h}");
        }
        // A file that is there but can't be opened is not a missing one.
        let h = refusal_hint(&refused("CreateFile() \"C:/sites/blog/security.conf\" failed (5: Access is denied)"), conf, &blog_conf()).unwrap();
        assert!(h.contains("site \"blog\"") && !h.contains("doesn't exist"), "{h}");
    }

    #[test]
    fn another_mistake_on_an_extra_line_names_the_site_without_a_file() {
        let e = "nginx: [emerg] unknown directive \"foo\" in C:\\ProgramData\\envkit\\conf\\nginx\\nginx.conf:112";
        let h = refusal_hint(e, "C:/ProgramData/envkit/conf/nginx/nginx.conf", &blog_conf()).unwrap();
        assert!(h.contains("site \"blog\"") && h.contains("Fix or remove that line") && !h.contains("doesn't exist"), "{h}");
    }

    #[test]
    fn a_line_envkit_wrote_or_another_file_blames_no_site() {
        for line in [0, 1, 110, 114, 115, 999] {
            let e = GONE_INCLUDE.replace("nginx.conf:112", &format!("nginx.conf:{line}"));
            assert_eq!(refusal_hint(&e, MAC_CONF, &blog_conf()), None, "line {line}");
        }
        let custom = GONE_INCLUDE.replace("nginx.conf:112", "custom/shop.conf:112");
        assert_eq!(refusal_hint(&custom, MAC_CONF, &blog_conf()), None);
        assert_eq!(refusal_hint("", MAC_CONF, &blog_conf()), None);
    }

    #[test]
    fn php_ini_lines_are_refused_with_the_fix() {
        let p = lint("max_input_vars = 1000\nzend.exception_ignore_args = Off\n").unwrap();
        assert!(p.starts_with("Line 1: “max_input_vars” looks like a php.ini setting") && p.contains("fastcgi_param PHP_VALUE \"max_input_vars=1000\";"), "{p}");
        assert!(lint("foo=bar;").unwrap().contains("ini-style setting"));
    }

    #[test]
    fn real_nginx_passes() {
        assert_eq!(lint(""), None);
        assert_eq!(lint("add_header X-Test \"a;b{\" always; # not { a block\nlocation /x/ {\n  try_files $uri =404;\n}\n"), None);
        assert_eq!(lint("alias \"/Users/me/Application Support/x/\";"), None);
        assert_eq!(lint(r"root /a\ b;"), None);
    }

    #[test]
    fn shape_mistakes_are_named() {
        assert!(lint("add_header X 1").unwrap().contains("isn't terminated"));
        assert!(lint("location / { try_files $uri }").unwrap().contains("isn't terminated"));
        assert!(lint("}").unwrap().contains("unexpected “}”"));
        assert!(lint("location / {\n").unwrap().contains("never closed"));
        assert!(lint("upstream x { server a; }").unwrap().contains("“upstream” block isn't allowed"));
        assert!(lint("log_format x y;").unwrap().contains("http-level directive"));
        let p = lint("\n\nroot /Users/me/Application Support/x;").unwrap();
        assert!(p.starts_with("Line 3: the path in “root” contains a space, so nginx reads it as 2 arguments") && p.contains("root \"/Users/me/Application Support/x\";"), "{p}");
        assert!(lint("9lives on;").unwrap().contains("isn't a valid nginx directive name"));
        // Same as Electron's lint (reported as a bug there): an exact-match `location = /x {`
        // reads as an ini line. Kept identical so both builds accept the same text.
        assert!(lint("location = /x { return 200; }").unwrap().contains("“location = …” is an ini-style setting"));
    }
}
