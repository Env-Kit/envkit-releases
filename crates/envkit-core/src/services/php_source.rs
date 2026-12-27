//! PHP source is never sent as a page or a download.
//!
//! A web server hands `.php` to PHP and sends every other file as it is, so a script under another
//! name was readable: `.phtml` on every kind of site and server, `config.php.bak`, Apache's
//! `/LEAK.PHP` in front of Octane, and any `.php` where nothing runs PHP. For each name:
//!
//! - `.php`, in any case: runs, on every site that has PHP, a `static` or `spa` rewrite too (nginx
//!   and Apache always did, so Caddy and FrankenPHP do the same). With Octane it is Octane's to
//!   answer. On a built site nothing runs PHP: 404.
//! - `.phtml`, `.pht`, `.php3` to `.php9`: 404, not run. They never ran here, so no site loses
//!   anything; and running them would run what an upload form lets through that refuses only `.php`.
//!   Debian's Apache and Laravel's upload check count the same names as PHP. A site that wants them
//!   run says so in its extra nginx lines, which come first.
//! - `.phps`: 404, as Debian's Apache does.
//! - `x.php~`, `x.php_`, `x.php.bak`, `.old`, `.orig`, `.save`, `.tmp`, `.dist`, `.swp`, `.swo`,
//!   `.1`: 404. What editors, people and tools leave next to a `wp-config.php`; the start of the
//!   list is Drupal's own `.htaccess`. `x.php.txt` is sent: that name is given to show the code.
//! - `.inc`: 404 where the project has PHP: old projects keep their database password in one, and
//!   Drupal's `.htaccess` refuses them. But two of three `.inc` files on GitHub are not PHP (assembler,
//!   Pascal, SourcePawn), so a site of plain pages goes on offering them.
//! - `.module`, `.install`, `.theme`, `.profile`, `.engine`: 404 in a Drupal folder only. Elsewhere
//!   they are other things (a Windows theme, a Debian package's script).
//! - `.phar`: sent. It is a program made to be downloaded (`composer.phar`).
//!
//! An address that names no file on disk is the app's own route and reaches it as before. A request
//! proxied to a running server is that server's to answer.

use std::path::Path;

use crate::settings::config::Site;

/// Without `.php` itself: what a server that runs PHP must not send. All four web servers read it
/// the same (no quote, brace, `;`, `#` or lookaround). Windows opens `x.php. ` as `x.php`.
fn beside_php(more: &str) -> String {
    format!(r"\.(?:php[0-9s]|pht(?:ml)?{more}|php(?:[~_]|\.(?:bak|old|orig|save|tmp|dist|sw[op]|[0-9]+)))[.\x20]*$|\.php[.\x20]+$")
}

/// With `.php`: where nothing runs it.
fn every_php(more: &str) -> String {
    format!(r"\.(?:php[0-9s]?|pht(?:ml)?{more}|php(?:[~_]|\.(?:bak|old|orig|save|tmp|dist|sw[op]|[0-9]+)))[.\x20]*$")
}

/// The endings that are PHP source in this project only.
fn more(site: &Site) -> String {
    let served = site.served_dir();
    let mut out = String::new();
    if has_php(&site.root) || has_php(&served) {
        out.push_str("|inc");
    }
    if [&site.root, &served].iter().any(|d| d.join("core/lib/Drupal.php").is_file() || d.join("includes/bootstrap.inc").is_file()) {
        out.push_str("|module|install|theme|profile|engine");
    }
    out
}

/// A folder that can't be read counts as one with PHP.
fn has_php(dir: &Path) -> bool {
    let Ok(files) = std::fs::read_dir(dir) else { return true };
    files.flatten().any(|f| {
        let name = f.file_name().to_string_lossy().to_ascii_lowercase();
        name.ends_with(".php") || matches!(name.as_str(), "composer.json" | "artisan")
    })
}

/// The files a site with PHP (its own or Octane's) doesn't send. None: an admin tool.
pub fn with_php(site: Option<&Site>) -> String {
    beside_php(&site.map(more).unwrap_or_default())
}

/// The files a site without PHP doesn't send: a built site, a Node site.
pub fn without_php() -> String {
    every_php("")
}

/// nginx: a location behind the one that runs `.php`, so what is left of `.php` here did not run
/// (`X.PHP` on Linux). Only a file that is there is refused; an address of the app's own goes on to
/// `fallthrough`, the lines of the site's `location /`.
pub fn nginx(site: Option<&Site>, fallthrough: &str) -> String {
    let re = every_php(&site.map(more).unwrap_or_default());
    format!("        # PHP source is never sent as a file.\n        location ~* \"{re}\" {{\n            if (-f $request_filename) {{ return 404; }}\n{fallthrough}        }}\n")
}

/// Apache: vhost-level rules like the ones for dot files. Not a `Require`: a share's password rule
/// comes after it, and an app's own address would be refused too.
pub fn apache(re: &str) -> String {
    format!("  # PHP source is never sent as a file.\n  RewriteEngine On\n  RewriteCond %{{REQUEST_URI}} \"(?i){re}\"\n  RewriteCond %{{DOCUMENT_ROOT}}%{{REQUEST_URI}} -f\n  RewriteRule ^ - [R=404,L]")
}

/// Caddy and FrankenPHP: `respond` runs before `php_fastcgi`, `php_server`, `reverse_proxy` and
/// `file_server`.
pub fn caddy(re: &str) -> [String; 2] {
    [format!("@envkit_php_source {{\n\t\tpath_regexp `(?i){re}`\n\t\tfile\n\t}}"), "respond @envkit_php_source 404".into()]
}

/// FrankenPHP on a share: `/index.php.` and `/index.php%20` are `index.php` for its PHP handler on
/// Windows but no file for [`caddy`]'s `file`, and PHP then answers with an error that names the
/// local folder. So the file is looked up without the dots and spaces. `vars_regexp`, since a
/// `path_regexp` doesn't get to see them; a `route`, as in `dot_paths`: the name has to be read first.
pub fn frankenphp_odd_names() -> [String; 2] {
    [
        r"@envkit_php_odd vars_regexp envkit_php_odd {http.request.uri.path} `(?is)^(.*\.php)[.\x20]+$`".into(),
        "route @envkit_php_odd {\n\t\t@envkit_php_odd_exists file {\n\t\t\ttry_files {re.envkit_php_odd.1}\n\t\t}\n\t\trespond @envkit_php_odd_exists 404\n\t}".into(),
    ]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn site(files: &[&str]) -> (tempfile::TempDir, Site) {
        let t = tempfile::tempdir().unwrap();
        for f in files {
            let p = t.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        let s = Site { name: "shop".into(), root: t.path().into(), framework: Some("generic".into()), ..Default::default() };
        (t, s)
    }

    fn refuses(re: &str, path: &str) -> bool {
        regex::Regex::new(&format!("(?i){re}")).unwrap().is_match(path)
    }

    #[test]
    fn which_names_are_source() {
        let (_t, php) = site(&["index.php"]);
        let (beside, every) = (with_php(Some(&php)), without_php());
        for p in ["/a.phtml", "/A.PHTML", "/a.pht", "/a.php3", "/a.php5", "/a.php8", "/a.phps", "/a.php~", "/a.php.bak", "/a.php.swp", "/a.php.old", "/a.php.OLD", "/a.php.tmp", "/a.php.dist", "/a.php_", "/a.php.1", "/a.php.12", "/a.phtml.", "/a.php. .", "/x/a.php "] {
            assert!(refuses(&beside, p) && refuses(&every, p), "{p}");
        }
        assert!(!refuses(&beside, "/a.php") && !refuses(&beside, "/A.PHP") && refuses(&every, "/A.PHP"), "PHP runs these, where there is PHP");
        for p in ["/tool.phar", "/a.php.txt", "/a.php.1x", "/a.php_x", "/a.php.html", "/php", "/a.phpx", "/a.php/b", "/aphtml", "/a.html", "/a.bak"] {
            assert!(!refuses(&beside, p) && !refuses(&every, p), "{p}");
        }
    }

    #[test]
    fn include_files_are_source_only_next_to_php() {
        let inc = |files: &[&str]| {
            let (_t, s) = site(files);
            refuses(&with_php(Some(&s)), "/db.inc")
        };
        assert!(inc(&["index.php"]) && inc(&["composer.json"]) && inc(&["MAIN.PHP"]) && inc(&["artisan"]));
        assert!(!inc(&["index.html", "macros.inc"]));
        let (t, s) = site(&[]);
        drop(t);
        assert!(refuses(&with_php(Some(&s)), "/db.inc"), "a folder that can't be read");
        assert!(!refuses(&without_php(), "/db.inc"));

        let (_t, other) = site(&["index.php"]);
        let (_t2, drupal) = site(&["index.php", "core/lib/Drupal.php"]);
        for p in ["/modules/shop/shop.module", "/shop.install", "/shop.theme"] {
            assert!(refuses(&with_php(Some(&drupal)), p) && !refuses(&with_php(Some(&other)), p), "{p}");
        }
    }
}
