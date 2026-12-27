//! Share online for WordPress (Electron's wordpress-share.ts, #194): EnvKit's
//! mu-plugin `envkit-share.php`, written when a WordPress site is shared. The share host's block
//! passes ENVKIT_SHARE_URL (the public origin) to PHP, and the plugin swaps only the scheme and
//! host of `home`/`siteurl` for it, so Bedrock's `/wp` and a subfolder install keep their path.
//! Without the variable it does nothing, so it is safe to commit; it stays when the share stops.
//! Share itself is not ported yet: nothing calls `ensure_mu_plugin` until it is.

use std::path::{Path, PathBuf};

pub const MU_PLUGIN: &str = "envkit-share.php";
const MARKER: &str = "EnvKit share host (envkit-share.php)";

/// The plugin, byte for byte as Electron writes it.
pub const MU_PLUGIN_SOURCE: &str = r##"<?php
/**
 * Plugin Name: EnvKit share host (envkit-share.php)
 * Description: Added by EnvKit. While the site is shared online, WordPress builds its links from the public share address. Does nothing otherwise; delete it to opt out.
 */

if (!defined('ABSPATH')) {
    exit;
}

$envkit_share_url = $_SERVER['ENVKIT_SHARE_URL'] ?? getenv('ENVKIT_SHARE_URL');
if (!is_string($envkit_share_url) || !preg_match('~^https://[A-Za-z0-9.-]+(?::\d+)?$~', $envkit_share_url)) {
    return;
}
if (($_SERVER['ENVKIT_SHARE_DEBUG'] ?? getenv('ENVKIT_SHARE_DEBUG')) === '0') { @ini_set('display_errors', '0'); }

$GLOBALS['envkit_share_url'] = $envkit_share_url;

/** Swap only the scheme and host: Bedrock's siteurl is https://x.test/wp, a subfolder install's home has a path. */
function envkit_share_home_option($value) {
    if (!is_string($value) || !preg_match('~^https?://[^/?#]+~i', $value)) {
        return $GLOBALS['envkit_share_url'];
    }
    return preg_replace('~^https?://[^/?#]+~i', $GLOBALS['envkit_share_url'], $value);
}
add_filter('option_home', 'envkit_share_home_option', 99);
add_filter('option_siteurl', 'envkit_share_home_option', 99);

/** A URL on the site's own local origin, moved to the public one. */
function envkit_share_rebase($url) {
    if (!is_string($url) || $url === '') {
        return $url;
    }
    remove_filter('option_home', 'envkit_share_home_option', 99);
    $local = untrailingslashit((string) get_option('home'));
    add_filter('option_home', 'envkit_share_home_option', 99);
    $host = wp_parse_url($local, PHP_URL_HOST);
    if (!$host || strcasecmp((string) wp_parse_url($url, PHP_URL_HOST), $host) !== 0) {
        return $url;
    }
    return preg_replace('~^https?://[^/?#]+~i', $GLOBALS['envkit_share_url'], $url);
}
add_filter('content_url', 'envkit_share_rebase', 99);
add_filter('plugins_url', 'envkit_share_rebase', 99);
add_filter('upload_dir', function ($dirs) {
    $dirs['url'] = envkit_share_rebase($dirs['url']);
    $dirs['baseurl'] = envkit_share_rebase($dirs['baseurl']);
    return $dirs;
}, 99);
"##;

/// wordpressContentRoot: Bedrock's web/app, wp-content under a docroot subfolder (public/,
/// web/) when it exists there, else the site root's.
pub fn content_root(root: &Path, doc_root: &str) -> PathBuf {
    if root.join("web").join("wp-config.php").exists() && root.join("web").join("app").exists() {
        return root.join("web").join("app");
    }
    let doc = doc_root.trim();
    if !doc.is_empty() {
        let in_doc = root.join(doc).join("wp-content");
        if root.join(doc) != root && in_doc.exists() {
            return in_doc;
        }
    }
    root.join("wp-content")
}

/// ensureWordPressShareMuPlugin: writes (or refreshes) the plugin. A short note on what changed
/// or why not, None when it was already current. Never replaces a same-named file EnvKit
/// didn't write.
pub fn ensure_mu_plugin(root: &Path, doc_root: &str) -> Option<String> {
    let content = content_root(root, doc_root);
    if !content.exists() {
        return Some(format!("WordPress share: no wp-content folder at {}, links may still point at the local address", content.display()));
    }
    let dir = content.join("mu-plugins");
    let file = dir.join(MU_PLUGIN);
    if let Ok(current) = std::fs::read_to_string(&file) {
        if current == MU_PLUGIN_SOURCE {
            return None;
        }
        if !current.contains(MARKER) {
            return Some(format!("WordPress share: {} exists and isn't EnvKit's, left as it is", file.display()));
        }
    }
    let written = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, MU_PLUGIN_SOURCE));
    Some(match written {
        Ok(()) => format!("WordPress share: wrote {}", file.display()),
        Err(e) => format!("WordPress share: couldn't write the mu-plugin ({e})"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_root_follows_bedrock_and_the_docroot() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(content_root(root, ""), root.join("wp-content"));
        std::fs::create_dir_all(root.join("public").join("wp-content")).unwrap();
        assert_eq!(content_root(root, "public"), root.join("public").join("wp-content"));
        std::fs::create_dir_all(root.join("web").join("app")).unwrap();
        std::fs::write(root.join("web").join("wp-config.php"), "<?php\n").unwrap();
        assert_eq!(content_root(root, "web"), root.join("web").join("app"));
    }

    #[test]
    fn writes_refreshes_and_never_replaces_a_foreign_file() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(ensure_mu_plugin(root, "").unwrap().contains("no wp-content"));
        assert!(!root.join("wp-content").exists());
        std::fs::create_dir(root.join("wp-content")).unwrap();
        let file = root.join("wp-content").join("mu-plugins").join(MU_PLUGIN);
        assert!(ensure_mu_plugin(root, "").unwrap().contains("wrote"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), MU_PLUGIN_SOURCE);
        assert_eq!(ensure_mu_plugin(root, ""), None);
        std::fs::write(&file, "<?php\n/* Plugin Name: EnvKit share host (envkit-share.php) */\n").unwrap();
        assert!(ensure_mu_plugin(root, "").unwrap().contains("wrote"));
        std::fs::write(&file, "<?php // mine\n").unwrap();
        assert!(ensure_mu_plugin(root, "").unwrap().contains("isn't EnvKit's"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "<?php // mine\n");
        assert!(MU_PLUGIN_SOURCE.contains("$_SERVER['ENVKIT_SHARE_URL'] ?? getenv('ENVKIT_SHARE_URL')"));
        // Visitors see no PHP error, unless the user lets them (share_render::debug_off_env).
        assert!(MU_PLUGIN_SOURCE.contains("if (($_SERVER['ENVKIT_SHARE_DEBUG'] ?? getenv('ENVKIT_SHARE_DEBUG')) === '0') { @ini_set('display_errors', '0'); }"));
        assert!(MU_PLUGIN_SOURCE.contains(r"preg_match('~^https://[A-Za-z0-9.-]+(?::\d+)?$~'"));
    }
}
