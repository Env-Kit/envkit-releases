//! HydePHP (hydephp.com), a static site generator on Laravel Zero: Sites → New project → HydePHP
//! (`composer create-project hyde/hyde`, Env-Kit/envkit-releases#269) and linked Hyde projects.
//! `<name>.test` shows the project live: `php hyde serve` (Hyde's realtime compiler, which
//! compiles each page as it is opened) runs like a site's dev server and the web server proxies
//! it. Built site mode serves the `_site/` folder `php hyde build` writes. The pure parts live
//! here; Engine::create_hyde / hyde_prepare (engine_hyde.rs) run them.

use std::path::{Path, PathBuf};

use crate::base::paths::DataDir;

pub const PACKAGE: &str = "hyde/hyde";
/// hyde/hyde 2 requires PHP ^8.2; its packages installed and ran on 8.5 and 8.6.
pub const PHP: &str = ">=8.2";
/// What the framework and its Laravel packages need; off in some php.ini files.
pub const EXTENSIONS: &[&str] = &["curl", "fileinfo", "mbstring", "openssl", "zip"];
/// The dev server's command as stored: [`serve_command`] adds the address at start.
pub const SERVE: &str = "php hyde serve";
/// Where `php hyde build` writes (config/hyde.php `output_directory`; another folder is the
/// site's own `output_dir`).
pub const OUTPUT_DIR: &str = "_site";

/// A Hyde project: its `hyde` console file, and hyde/framework in composer.json.
pub fn is_project(root: &Path) -> bool {
    if !root.join("hyde").is_file() {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(root.join("composer.json")) else { return false };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { return false };
    ["require", "require-dev"].iter().any(|k| json[k].get("hyde/framework").is_some())
}

/// Composer's packages are there: without them `php hyde` can't run.
pub fn installed(root: &Path) -> bool {
    root.join("vendor").join("autoload.php").is_file()
}

/// The live preview's server package (hyde/realtime-compiler, a dev dependency).
fn server_script(root: &Path) -> PathBuf {
    root.join("vendor").join("hyde").join("realtime-compiler").join("bin").join("server.php")
}

/// Why `php hyde serve` can't start in this folder, in words the Site page shows.
pub fn serve_problem(root: &Path) -> Option<String> {
    if !installed(root) {
        return Some("The project's Composer packages are not installed. Open the site in EnvKit and press Prepare on Overview (it runs composer install).".into());
    }
    if !server_script(root).is_file() {
        return Some("The live preview needs the hyde/realtime-compiler package, which this project doesn't have. Run `composer require --dev hyde/realtime-compiler` in the site's terminal, or serve the built site instead.".into());
    }
    None
}

/// `php hyde serve` with EnvKit's address last (Symfony Console keeps an option's last value), so
/// a `--port` of the user's own can't move the server away from where the web server looks. A
/// command that is not `hyde serve` is kept as it is.
pub fn serve_command(command: &str, port: u16) -> String {
    let c = command.trim();
    match c.strip_prefix(SERVE) {
        Some(rest) if rest.is_empty() || rest.starts_with(' ') => format!("{c} --host=127.0.0.1 --port={port} --no-ansi"),
        _ => c.to_string(),
    }
}

/// Loaded by the realtime compiler in place of vendor/autoload.php (its HYDE_AUTOLOAD_PATH).
///
/// The preview sits behind EnvKit's web server on this PC, which its own code can't know:
/// - it links pages and assets as `http://` unless PHP says HTTPS;
/// - its dashboard and live editor let `127.0.0.1` change the project's files, and behind a proxy
///   every visitor is 127.0.0.1, also one on the network or on a public share link. The visitor's
///   real address goes back into REMOTE_ADDR, and both are off for anyone who isn't on this PC.
///
/// On PHP 8.5 with pdo_mysql on, Laravel Zero's config prints "Deprecated: Constant
/// PDO::MYSQL_ATTR_SSL_CA…" before Hyde answers: it showed on top of every page and turned each
/// error status into 200 (the headers were sent). Deprecations of the packages are not shown, and
/// output waits for the answer.
const AUTOLOAD: &str = r#"<?php
// Written by EnvKit. HydePHP's live preview (php hyde serve) loads it instead of vendor/autoload.php.
ob_start();
error_reporting(E_ALL & ~E_DEPRECATED & ~E_USER_DEPRECATED);
(static function (): void {
    if (strtolower(trim(explode(',', (string) ($_SERVER['HTTP_X_FORWARDED_PROTO'] ?? ''))[0])) === 'https') {
        $_SERVER['HTTPS'] = 'on';
    }
    // The last address is the one EnvKit's web server saw; the ones before it came with the request.
    $forwarded = array_map('trim', explode(',', (string) ($_SERVER['HTTP_X_FORWARDED_FOR'] ?? '')));
    $visitor = (string) end($forwarded);
    // Through a Cloudflare tunnel (a public share link) the web server only sees the tunnel.
    if (isset($_SERVER['HTTP_CF_RAY']) || isset($_SERVER['HTTP_CF_CONNECTING_IP'])) {
        $visitor = '0.0.0.0';
    }
    if ($visitor !== '') {
        $_SERVER['REMOTE_ADDR'] = $visitor;
    }
    if (! in_array($_SERVER['REMOTE_ADDR'] ?? '', ['127.0.0.1', '::1'], true)) {
        foreach (['HYDE_SERVER_DASHBOARD' => 'disabled', 'SERVER_DASHBOARD' => 'false', 'SERVER_LIVE_EDIT' => 'false'] as $key => $value) {
            putenv("$key=$value");
            $_ENV[$key] = $value;
            $_SERVER[$key] = $value;
        }
    }
})();

return require BASE_PATH . '/vendor/autoload.php';
"#;

pub fn autoload_path(data: &DataDir) -> PathBuf {
    data.root().join("generated").join("hyde").join("autoload.php")
}

/// The environment `php hyde serve` runs with, besides PORT and PATH (engine.rs
/// dev_server_prepare). A realtime compiler too old for HYDE_AUTOLOAD_PATH (before 3.4) can't
/// tell its visitors apart, so its dashboard and editor stay off.
pub fn serve_env(data: &DataDir, root: &Path) -> Result<Vec<(String, String)>, String> {
    let hooked = std::fs::read_to_string(server_script(root)).is_ok_and(|t| t.contains("HYDE_AUTOLOAD_PATH"));
    if !hooked {
        return Ok([("HYDE_SERVER_DASHBOARD", "disabled"), ("SERVER_DASHBOARD", "false"), ("SERVER_LIVE_EDIT", "false")].map(|(k, v)| (k.to_string(), v.to_string())).into());
    }
    let file = autoload_path(data);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(AUTOLOAD) {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        crate::base::atomic::write_atomic(&file, AUTOLOAD.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(vec![("HYDE_AUTOLOAD_PATH".to_string(), file.to_string_lossy().into_owned())])
}

/// `php hyde build`'s arguments: with the project's node packages installed the styles are built
/// too (`--vite`), else the ones already in `_media/` are used.
pub fn build_args(root: &Path) -> Vec<String> {
    let mut args = vec!["hyde".to_string(), "build".into(), "--no-interaction".into(), "--no-ansi".into()];
    if root.join("node_modules").join("vite").is_dir() && crate::sites::prod_serve::has_script(root, "build") {
        args.push("--vite".into());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn project(root: &Path) {
        std::fs::write(root.join("hyde"), "#!/usr/bin/env php").unwrap();
        std::fs::write(root.join("composer.json"), r#"{"name":"hyde/hyde","require":{"php":"^8.2","hyde/framework":"^2.0"}}"#).unwrap();
        // What the real skeleton also has, and what it was taken for before.
        std::fs::write(root.join("package.json"), r#"{"scripts":{"dev":"vite","build":"vite build"}}"#).unwrap();
        std::fs::write(root.join("vite.config.js"), "").unwrap();
    }

    #[test]
    fn a_hyde_project_is_detected_as_hyde() {
        let d = tempfile::tempdir().unwrap();
        project(d.path());
        assert!(is_project(d.path()));
        assert_eq!(crate::sites::framework::detect(d.path()), "hyde", "not Vite");
        // Without the framework package, or without the console file, it is something else.
        std::fs::write(d.path().join("composer.json"), r#"{"require":{"laravel/framework":"^12"}}"#).unwrap();
        assert!(!is_project(d.path()));
        project(d.path());
        std::fs::remove_file(d.path().join("hyde")).unwrap();
        assert_eq!(crate::sites::framework::detect(d.path()), "vite");
    }

    #[test]
    fn serve_runs_on_the_sites_port() {
        assert_eq!(serve_command("php hyde serve", 5180), "php hyde serve --host=127.0.0.1 --port=5180 --no-ansi");
        assert_eq!(serve_command(" php hyde serve --vite --port=8080 ", 5180), "php hyde serve --vite --port=8080 --host=127.0.0.1 --port=5180 --no-ansi");
        assert_eq!(serve_command("npm run dev", 5180), "npm run dev");
        assert_eq!(serve_command("php hyde server", 1), "php hyde server");
    }

    #[test]
    fn an_old_realtime_compiler_runs_without_its_editor() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path().join("data"));
        let root = d.path().join("site");
        project_dir(&root);
        assert!(serve_problem(&root).unwrap().contains("Prepare"));
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        std::fs::write(root.join("vendor/autoload.php"), "").unwrap();
        assert!(serve_problem(&root).unwrap().contains("hyde/realtime-compiler"));
        let server = server_script(&root);
        std::fs::create_dir_all(server.parent().unwrap()).unwrap();
        std::fs::write(&server, "<?php require BASE_PATH.'/vendor/autoload.php';").unwrap();
        assert_eq!(serve_problem(&root), None);
        let env = serve_env(&data, &root).unwrap();
        assert!(env.contains(&("SERVER_LIVE_EDIT".into(), "false".into())) && !autoload_path(&data).exists(), "{env:?}");

        std::fs::write(&server, "<?php require getenv('HYDE_AUTOLOAD_PATH') ?: BASE_PATH.'/vendor/autoload.php';").unwrap();
        let env = serve_env(&data, &root).unwrap();
        assert_eq!(env, [("HYDE_AUTOLOAD_PATH".to_string(), autoload_path(&data).to_string_lossy().into_owned())]);
        assert!(std::fs::read_to_string(autoload_path(&data)).unwrap().contains("HTTP_CF_RAY"));
    }

    fn project_dir(root: &Path) {
        std::fs::create_dir_all(root).unwrap();
        project(root);
    }

    #[test]
    fn styles_are_built_only_with_node_packages() {
        let d = tempfile::tempdir().unwrap();
        project(d.path());
        assert_eq!(build_args(d.path()), ["hyde", "build", "--no-interaction", "--no-ansi"]);
        std::fs::create_dir_all(d.path().join("node_modules/vite")).unwrap();
        assert_eq!(build_args(d.path()).last().unwrap(), "--vite");
    }

    /// The global Dev/Production default never hides the preview behind an unbuilt `_site/`.
    #[test]
    fn only_the_sites_own_choice_serves_the_built_site() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("hyde"), "<?php").unwrap();
        std::fs::write(d.path().join("composer.json"), r#"{"require":{"hyde/framework":"^2.0"}}"#).unwrap();
        let mut site = crate::settings::config::Site { name: "docs".into(), root: d.path().into(), ..Default::default() };
        assert_eq!(crate::sites::prod_serve::mode(&site, Some("prod")), "dev");
        site.serve_mode = Some("prod".into());
        assert_eq!(crate::sites::prod_serve::mode(&site, None), "prod");
        assert!(matches!(crate::sites::prod_serve::kind(&site), crate::sites::prod_serve::Kind::Static(_)));
    }
}
