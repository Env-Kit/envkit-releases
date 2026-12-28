//! A site's framework (Electron's sites.ts detectFramework), where a Laravel app lives
//! (laravel-app-dir.ts, incl. the shared-hosting `public_html/` → `../core/` layout) and the
//! `tinker --execute` wrapper (tinker-wrap.ts).

use std::path::{Path, PathBuf};

/// Electron's SiteFramework values.
pub const FRAMEWORKS: &[&str] = &["laravel", "wordpress", "generic", "nextjs", "nuxtjs", "vite", "angular", "node", "laravel-rust", "laravel-go", "hyde", "proxy"];
/// The SiteFramework value for a name a caller gives: itself, or `generic` for "static", which is
/// what the window calls it (an AI agent asked for "static").
pub fn named(name: &str) -> Option<&'static str> {
    let name = if name.eq_ignore_ascii_case("static") { "generic" } else { name };
    FRAMEWORKS.iter().find(|f| **f == name).copied()
}

/// Served by proxying a long-running dev server: Node's, or `laravel dev` of a Laravel for Rust
/// app (its Rust server next to Vite), or HydePHP's `php hyde serve`.
pub const NODE_FRAMEWORKS: &[&str] = &["nextjs", "nuxtjs", "vite", "angular", "node", "laravel-rust", "laravel-go", "hyde"];

/// The site runs on PHP: every framework but the dev-server ones and a plain proxy. HydePHP is
/// both, a PHP project behind a server of its own.
pub fn uses_php(framework: &str) -> bool {
    framework == "hyde" || !(NODE_FRAMEWORKS.contains(&framework) || framework == "proxy")
}

fn has(dir: &Path, rel: &[&str]) -> bool {
    rel.iter().fold(dir.to_path_buf(), |p, r| p.join(r)).exists()
}

fn any(dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|n| dir.join(n).exists())
}

fn looks_like_app(dir: &Path) -> bool {
    has(dir, &["artisan"]) || has(dir, &["bootstrap", "app.php"])
}

/// isBedrockProject: composer says roots/bedrock (or requires roots/wordpress*) and the layout fits.
pub fn is_bedrock_project(root: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(root.join("composer.json")) else { return false };
    let Ok(c) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    let requires = c.get("require").and_then(|r| r.as_object()).is_some_and(|r| {
        r.keys().any(|k| k.strip_prefix("roots/wordpress").is_some_and(|rest| rest.is_empty() || rest.starts_with('-')))
    });
    if c.get("name").and_then(|n| n.as_str()) != Some("roots/bedrock") && !requires {
        return false;
    }
    has(root, &["config", "application.php"]) || has(root, &["web", "wp-config.php"])
}

/// laravelBaseFromIndex: the app dir `<docroot>/index.php` boots, from its
/// `__DIR__.'/../core/bootstrap/app.php'` (or `dirname(__DIR__).'/…'`) require.
pub fn laravel_base_from_index(docroot: &Path) -> Option<PathBuf> {
    let src = std::fs::read_to_string(docroot.join("index.php")).ok()?;
    // The `__DIR__ . '…'` form first, like Electron's two regexes.
    for (dirname, from) in [(false, docroot), (true, docroot.parent().unwrap_or(docroot))] {
        if let Some(rel) = required_dir(&src, dirname) {
            let rel = rel.replace('\\', "/");
            let rel = rel.trim_start_matches('/');
            let mut out = from.to_path_buf();
            for part in rel.split('/').filter(|p| !p.is_empty() && *p != ".") {
                if part == ".." {
                    out = out.parent().map(Path::to_path_buf).unwrap_or(out);
                } else {
                    out.push(part);
                }
            }
            return Some(out);
        }
    }
    None
}

/// The quoted folder before `/bootstrap/app.php` or `/vendor/autoload.php` in
/// `__DIR__ . '<dir>/…'` (or `dirname(__DIR__) . '<dir>/…'` when `dirname` is set).
fn required_dir(src: &str, dirname: bool) -> Option<String> {
    let mut rest = src;
    while let Some(at) = rest.find("__DIR__") {
        let before = rest[..at].trim_end();
        let is_dirname = before.ends_with("dirname(") || before.strip_suffix('(').is_some_and(|b| b.trim_end().ends_with("dirname"));
        let mut after = &rest[at + "__DIR__".len()..];
        if dirname {
            after = after.trim_start();
            let Some(a) = after.strip_prefix(')') else {
                rest = &rest[at + 7..];
                continue;
            };
            after = a;
        }
        if dirname == is_dirname {
            let a = after.trim_start();
            if let Some(a) = a.strip_prefix('.') {
                let a = a.trim_start();
                if let Some(q) = a.chars().next().filter(|c| *c == '\'' || *c == '"') {
                    if let Some(end) = a[1..].find(q) {
                        let lit = &a[1..1 + end];
                        for tail in ["bootstrap/app.php", "vendor/autoload.php", "bootstrap\\app.php", "vendor\\autoload.php"] {
                            if let Some(dir) = lit.strip_suffix(tail).and_then(|d| d.strip_suffix(['/', '\\'])) {
                                return Some(dir.to_string());
                            }
                            if lit == format!("/{tail}") || lit == format!("\\{tail}") {
                                return Some(String::new());
                            }
                        }
                    }
                }
            }
        }
        rest = &rest[at + 7..];
    }
    None
}

const SKIP_DIRS: &[&str] = &["vendor", "node_modules", "public", "public_html", "storage"];

/// laravelAppBase: the root when it is the app; else what the doc root's index.php boots; else
/// the one direct subfolder with artisan + bootstrap/app.php; else the doc root's parent when
/// that is the app; else the root.
pub fn laravel_app_base(root: &Path, doc_root: Option<&Path>) -> PathBuf {
    if looks_like_app(root) {
        return root.to_path_buf();
    }
    if let Some(d) = doc_root {
        if let Some(app) = laravel_base_from_index(d).filter(|a| looks_like_app(a)) {
            return app;
        }
    }
    let apps: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    !n.starts_with('.') && !SKIP_DIRS.contains(&n.as_str())
                })
                .map(|e| e.path())
                .filter(|d| has(d, &["artisan"]) && has(d, &["bootstrap", "app.php"]))
                .collect()
        })
        .unwrap_or_default();
    if apps.len() == 1 {
        return apps[0].clone();
    }
    if let Some(parent) = doc_root.and_then(Path::parent) {
        if parent != root && looks_like_app(parent) {
            return parent.to_path_buf();
        }
    }
    root.to_path_buf()
}

/// subfolderLaravelDocroot: for a root that is not itself the app, the doc root whose
/// index.php boots a Laravel app in another folder (`public_html/` → `../core/`).
pub fn subfolder_laravel_docroot(root: &Path) -> Option<PathBuf> {
    ["public_html", "public"].iter().map(|n| root.join(n)).find(|docroot| {
        docroot.join("index.php").exists()
            && laravel_base_from_index(docroot).is_some_and(|app| !same(&app, root) && looks_like_app(&app))
    })
}

fn same(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// detectFramework.
pub fn detect(root: &Path) -> &'static str {
    // Laravel for Rust: Cargo.toml depends on laravel-rust (its package.json + vite.config.ts
    // would otherwise read as a Vite app).
    if crate::sites::laravel_rust::is_project(root) {
        return "laravel-rust";
    }
    // Laravel for Go: go.mod requires go.laravel.com (same front end as the Rust one).
    if crate::sites::laravel_go::is_project(root) {
        return "laravel-go";
    }
    // HydePHP: a `hyde` console file and hyde/framework (its package.json + vite.config.js would
    // read as a Vite app).
    if crate::sites::hyde::is_project(root) {
        return "hyde";
    }
    if root.join("artisan").exists() {
        return "laravel";
    }
    if root.join("wp-config.php").exists() || is_bedrock_project(root) {
        return "wordpress";
    }
    if subfolder_laravel_docroot(root).is_some() {
        return "laravel";
    }
    if root.join("spark").exists() && root.join("public").join("index.php").exists() {
        return "generic";
    }
    if root.join("package.json").exists() {
        if any(root, &["next.config.js", "next.config.ts", "next.config.mjs"]) {
            return "nextjs";
        }
        if any(root, &["nuxt.config.js", "nuxt.config.ts", "nuxt.config.mjs"]) {
            return "nuxtjs";
        }
        if root.join("angular.json").exists() {
            return "angular";
        }
        if any(root, &["vite.config.js", "vite.config.ts", "vite.config.mjs"]) {
            return "vite";
        }
        if any(root, &["composer.json", "index.php"]) || root.join("public").join("index.php").exists() {
            return "generic";
        }
        return "node";
    }
    "generic"
}

/// siteLaravelAppDir: a Laravel site's app folder (core/ layouts); any other site's root.
pub fn site_app_dir(framework: &str, root: &Path, doc_root: Option<&Path>) -> PathBuf {
    if framework != "laravel" {
        return root.to_path_buf();
    }
    laravel_app_base(root, doc_root)
}

fn word_at(s: &str, i: usize, w: &str) -> bool {
    let b = s.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    s[i..].starts_with(w) && (i == 0 || !ident(b[i - 1])) && b.get(i + w.len()).is_none_or(|c| !ident(*c))
}

fn has_word(s: &str, words: &[&str]) -> bool {
    words.iter().any(|w| s.match_indices(w).any(|(i, _)| word_at(s, i, w)))
}

fn has_call(s: &str, names: &[&str]) -> bool {
    names.iter().any(|w| s.match_indices(w).any(|(i, _)| word_at(s, i, w) && s[i + w.len()..].trim_start().starts_with('(')))
}

/// wrapTinkerExecuteCode: `tinker --execute` prints nothing for a bare expression, so the last
/// statement is wrapped in dump((…)) unless the snippet already prints, halts or is a block.
pub fn wrap_tinker(code: &str) -> String {
    let trimmed = code.trim();
    if trimmed.is_empty()
        || has_call(trimmed, &["dd", "dump", "var_dump", "print_r", "var_export"])
        || has_word(trimmed, &["echo", "print"])
        || trimmed.contains(['{', '}'])
        || has_word(trimmed, &["foreach", "for", "while", "do", "if", "elseif", "else", "switch", "function", "class", "trait", "interface", "enum", "try", "catch", "finally", "match"])
    {
        return trimmed.to_string();
    }
    let mut lines: Vec<String> = trimmed.split('\n').map(str::to_string).collect();
    let Some(idx) = lines.iter().rposition(|l| {
        let t = l.trim();
        !(t.is_empty() || t == "<?php" || t.starts_with("//") || t.starts_with('#') || t.starts_with("/*"))
    }) else {
        return trimmed.to_string();
    };
    let t = lines[idx].trim();
    let stmt = t.strip_suffix(';').unwrap_or(t).trim().to_string();
    let starts = |w: &str| word_at(&stmt, 0, w);
    if stmt.is_empty()
        || stmt.starts_with("dump(")
        || matches!(stmt.as_str(), "]" | "}" | "];" | "};")
        || ["echo", "print", "return", "throw", "unset", "declare", "use", "namespace", "require", "include", "break", "continue"].iter().any(|w| starts(w))
    {
        return trimmed.to_string();
    }
    lines[idx] = format!("dump(({stmt}));");
    lines.join("\n")
}

/// `env`: the site's variables (`command_env`); what this sets itself wins.
fn php_command(php: &Path, ini: Option<&Path>, cwd: &Path, env: &crate::sites::command_env::Vars) -> std::process::Command {
    let mut cmd = crate::base::process::std_command(php);
    if let Some(ini) = ini {
        cmd.arg("-c").arg(ini);
    }
    cmd.current_dir(cwd).envs(env).env("PHP_INI_SCAN_DIR", "").env("CI", "1").stdin(std::process::Stdio::null());
    cmd
}

/// Logs in to a MySQL server EnvKit doesn't run with PHP's PDO (the same driver Laravel
/// uses) and, with `create`, makes that database when missing. The password goes through the
/// environment, never the command line. Ok(false) when this PHP has no pdo_mysql (nothing
/// checked); Err carries the server's own message (e.g. "Access denied for user …").
#[allow(clippy::too_many_arguments)]
pub fn mysql_login_check(php: &Path, ini: Option<&Path>, cwd: &Path, host: &str, port: u16, user: &str, password: &str, create: Option<&str>) -> Result<bool, String> {
    const SCRIPT: &str = r#"if(!extension_loaded('pdo_mysql')){exit(3);}try{$c=new PDO('mysql:host='.getenv('EK_DB_HOST').';port='.(int)getenv('EK_DB_PORT'),(string)getenv('EK_DB_USER'),(string)getenv('EK_DB_PASS'),[PDO::ATTR_ERRMODE=>PDO::ERRMODE_EXCEPTION,PDO::ATTR_TIMEOUT=>5]);$d=(string)getenv('EK_DB_NAME');if($d!==''){$c->exec('CREATE DATABASE IF NOT EXISTS `'.str_replace('`','``',$d).'`');}echo 'OK';}catch(Throwable $e){fwrite(STDERR,$e->getMessage());exit(2);}"#;
    let out = php_command(php, ini, cwd, &Default::default())
        .arg("-r")
        .arg(SCRIPT)
        .env("EK_DB_HOST", host)
        .env("EK_DB_PORT", port.to_string())
        .env("EK_DB_USER", user)
        .env("EK_DB_PASS", password)
        .env("EK_DB_NAME", create.unwrap_or(""))
        .output()
        .map_err(|e| format!("{}: {e}", php.display()))?;
    match out.status.code() {
        Some(0) if String::from_utf8_lossy(&out.stdout).trim_end().ends_with("OK") => Ok(true),
        Some(3) => Ok(false),
        _ => {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if msg.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { msg };
            Err(if msg.is_empty() { "PHP could not log in to the server (no output).".into() } else { msg })
        }
    }
}

/// runArtisanOnce: stdout and stderr (each trimmed) joined; a failure carries the output.
pub fn artisan_once(php: &Path, ini: Option<&Path>, app: &Path, args: &[String], env: &crate::sites::command_env::Vars) -> Result<String, String> {
    let out = php_command(php, ini, app, env).arg("artisan").args(args).output().map_err(|e| format!("{}: {e}", php.display()))?;
    let combined = [String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).trim().to_string()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let cmd = format!("artisan {}", args.join(" ")).trim().to_string();
    if !out.status.success() {
        let code = out.status.code().map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
        return Err(if combined.is_empty() { format!("{cmd} exited with code {code} (no output — try Open terminal to debug).") } else { combined });
    }
    Ok(if combined.is_empty() { format!("{cmd} completed (no output).") } else { combined })
}

/// The app has no `optimize:clear` (it arrived in Laravel 5.7).
pub fn is_missing_optimize_clear(msg: &str) -> bool {
    let m = msg.to_lowercase();
    m.contains("there are no commands defined in the \"optimize\" namespace") || m.contains("command \"optimize:clear\" is not defined")
}

fn is_unknown_command(msg: &str) -> bool {
    let m = msg.to_lowercase();
    (m.contains("command \"") && m.contains("\" is not defined")) || (m.contains("there are no commands defined in the \"") && m.contains("\" namespace"))
}

/// clearLaravelCachesOneByOne: what optimize:clear runs, one by one; a clear the app doesn't
/// have either is skipped, any other failure stops.
pub fn clear_caches_one_by_one(run: &dyn Fn(&[String]) -> Result<String, String>) -> Result<String, String> {
    let mut lines = vec!["This Laravel version has no optimize:clear, so EnvKit cleared each cache instead.".to_string()];
    for cmd in ["cache:clear", "config:clear", "route:clear", "view:clear"] {
        match run(&[cmd.to_string()]) {
            Ok(out) => lines.push(out),
            Err(e) if is_unknown_command(&e) => lines.push(format!("artisan {cmd}: skipped (this Laravel version doesn't have it).")),
            Err(e) => return Err(format!("artisan {cmd}: {e}")),
        }
    }
    Ok(lines.join("\n"))
}

/// The tinker half of runSiteTinkerEval: output as printed; a failure with no output says so.
pub fn tinker_once(php: &Path, ini: Option<&Path>, app: &Path, code: &str, env: &crate::sites::command_env::Vars) -> Result<String, String> {
    let out = php_command(php, ini, app, env)
        .args(["artisan", "tinker", "--execute", code])
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .output()
        .map_err(|e| format!("{}: {e}", php.display()))?;
    let combined = [String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string();
    if !out.status.success() && combined.is_empty() {
        return Ok(format!("tinker exited with code {} (no output).", out.status.code().map(|c| c.to_string()).unwrap_or_else(|| "unknown".into())));
    }
    Ok(if combined.is_empty() { "(no output)".into() } else { combined })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Real run: ENVKIT_TEST_PHP=<php.exe> ENVKIT_TEST_MYSQL_PORT=<port of a MySQL whose root has
    /// no password> cargo test -p envkit-core --lib mysql_login_check -- --ignored
    #[test]
    #[ignore]
    fn mysql_login_check_against_a_real_server() {
        let php = std::path::PathBuf::from(std::env::var("ENVKIT_TEST_PHP").expect("ENVKIT_TEST_PHP"));
        let port: u16 = std::env::var("ENVKIT_TEST_MYSQL_PORT").expect("ENVKIT_TEST_MYSQL_PORT").parse().unwrap();
        let cwd = std::env::temp_dir();
        let ini_path = php.with_file_name("php.ini");
        let ini = ini_path.is_file().then_some(ini_path.as_path());
        assert_eq!(mysql_login_check(&php, ini, &cwd, "127.0.0.1", port, "root", "", None), Ok(true));
        let e = mysql_login_check(&php, ini, &cwd, "127.0.0.1", port, "nobody_envkit", "wrong pw", None).unwrap_err();
        assert!(e.contains("1045") || e.to_lowercase().contains("access denied"), "{e}");
        let e = mysql_login_check(&php, ini, &cwd, "127.0.0.1", 1, "root", "", None).unwrap_err();
        assert!(!e.is_empty());
        assert_eq!(mysql_login_check(&php, ini, &cwd, "127.0.0.1", port, "root", "", Some("envkit_login_check_t`x")), Ok(true));
    }

    #[test]
    fn detects_like_electron() {
        let t = tempfile::tempdir().unwrap();
        let d = |n: &str| t.path().join(n);
        touch(&d("lara/artisan"), "");
        touch(&d("wp/wp-config.php"), "");
        touch(&d("bedrock/composer.json"), r#"{"name":"roots/bedrock"}"#);
        touch(&d("bedrock/config/application.php"), "");
        touch(&d("ci/spark"), "");
        touch(&d("ci/public/index.php"), "");
        for (n, f) in [("next", "next.config.mjs"), ("nuxt", "nuxt.config.ts"), ("ng", "angular.json"), ("vt", "vite.config.js")] {
            touch(&d(&format!("{n}/package.json")), "{}");
            touch(&d(&format!("{n}/{f}")), "");
        }
        touch(&d("mixed/package.json"), "{}");
        touch(&d("mixed/composer.json"), "{}");
        touch(&d("express/package.json"), "{}");
        touch(&d("core-site/core/artisan"), "");
        touch(&d("core-site/core/bootstrap/app.php"), "");
        touch(&d("core-site/public_html/index.php"), "<?php require __DIR__.'/../core/vendor/autoload.php';\n$app = require_once __DIR__.'/../core/bootstrap/app.php';");
        std::fs::create_dir_all(d("plain")).unwrap();
        let got: Vec<&str> = ["lara", "wp", "bedrock", "ci", "next", "nuxt", "ng", "vt", "mixed", "express", "core-site", "plain"].iter().map(|n| detect(&d(n))).collect();
        assert_eq!(got, ["laravel", "wordpress", "wordpress", "generic", "nextjs", "nuxtjs", "angular", "vite", "generic", "node", "laravel", "generic"]);
        assert_eq!(subfolder_laravel_docroot(&d("core-site")), Some(d("core-site/public_html")));
        assert_eq!(site_app_dir("laravel", &d("core-site"), Some(&d("core-site/public_html"))), d("core-site/core"));
        assert_eq!(site_app_dir("laravel", &d("core-site"), None), d("core-site/core"), "the one subfolder with artisan + bootstrap/app.php");
        assert_eq!(site_app_dir("laravel", &d("lara"), None), d("lara"));
        assert_eq!(site_app_dir("wordpress", &d("core-site"), None), d("core-site"));
    }

    #[test]
    fn index_requires_are_read_both_ways() {
        let t = tempfile::tempdir().unwrap();
        let doc = t.path().join("site/public");
        touch(&doc.join("index.php"), "<?php require dirname(__DIR__) . '/app/vendor/autoload.php';");
        assert_eq!(laravel_base_from_index(&doc), Some(t.path().join("site/app")));
        touch(&doc.join("index.php"), "<?php require __DIR__.'/../vendor/autoload.php';");
        assert_eq!(laravel_base_from_index(&doc), Some(t.path().join("site")));
        touch(&doc.join("index.php"), "<?php echo 'hi';");
        assert_eq!(laravel_base_from_index(&doc), None);
    }

    #[test]
    fn tinker_wrap_matches_electron() {
        assert_eq!(wrap_tinker("$user = User::find(1);"), "dump(($user = User::find(1)));");
        assert_eq!(wrap_tinker("User::find(1);"), "dump((User::find(1)));");
        assert_eq!(wrap_tinker("$a = 1;\n$user = User::find(1);"), "$a = 1;\ndump(($user = User::find(1)));");
        let fe = "$users = User::all();\nforeach ($users as $user) {\n  echo $user->id . '\\n';\n};";
        assert_eq!(wrap_tinker(fe), fe);
        let fa = "foreach ($users as $user) {\n  $ids[] = $user->id;\n}";
        assert_eq!(wrap_tinker(fa), fa);
        for same in ["dump(User::find(1));", "$u = User::find(1);\ndump($u->email);", "echo $user->name;", "var_dump($x);", "dd($user);"] {
            assert_eq!(wrap_tinker(same), same);
        }
        assert_eq!(wrap_tinker(""), "");
        assert_eq!(wrap_tinker("   "), "");
        assert_eq!(wrap_tinker("return 5;"), "return 5;");
        assert_eq!(wrap_tinker("$printer = 1"), "dump(($printer = 1));", "print is a whole word");
    }
}
