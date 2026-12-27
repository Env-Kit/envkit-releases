//! What the `envkit php|composer|artisan` proxies need from the engine: the PHP CLI (and its
//! php.ini) for the registered site that holds a folder, else the default PHP.

use std::path::Path;

use serde_json::{json, Value};

use crate::engine::Engine;

/// The registered site whose root is `path` or an ancestor of it; the longest root wins
/// (nested sites). Case-insensitive on Windows (Electron's findSiteForPath).
pub fn site_holding<'a>(sites: &'a [crate::settings::config::Site], path: &Path) -> Option<&'a crate::settings::config::Site> {
    let key = |p: &Path| if cfg!(windows) { p.to_string_lossy().to_lowercase() } else { p.to_string_lossy().into_owned() };
    let target = key(path);
    sites
        .iter()
        .filter(|s| {
            let root = key(&s.root);
            target == root || target.starts_with(&format!("{}{}", root.trim_end_matches(['/', '\\']), std::path::MAIN_SEPARATOR))
        })
        .max_by_key(|s| s.root.as_os_str().len())
}

impl Engine {
    /// `{ site: {name, root, appDir} | null, php, ini, composerPhar }` for the folder `path`.
    pub fn cli_php_env(&self, path: &str) -> Result<Value, String> {
        let cfg = self.config.get();
        let site = site_holding(&cfg.sites, Path::new(path));
        let (php, ini) = match site {
            Some(s) => self.site_php_cli(s)?,
            None => self.php_cli(None)?,
        };
        let phar = crate::services::composer::phar(&self.data);
        Ok(json!({
            "site": site.map(|s| json!({ "name": s.name, "root": s.root, "appDir": s.app_dir() })),
            "php": php,
            "ini": ini,
            "composerPhar": phar.is_file().then_some(phar),
        }))
    }
}
