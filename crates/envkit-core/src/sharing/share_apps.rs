//! The apps in a site's folder, found by their files alone. What a share hides hangs on them, so
//! the framework setting (which an assistant can change) can only add an app, never take one away.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::settings::config::Site;

#[derive(Debug, Default, PartialEq)]
pub struct Apps {
    /// Folders of Laravel apps, the site's own first.
    pub laravel: Vec<PathBuf>,
    pub symfony: bool,
    pub wordpress: bool,
    /// The site's own pages come from an app of these three, not only an address below it.
    pub main: bool,
}

/// Where Laravel's `public` or Symfony's and Bedrock's served folder usually is.
const SERVED: &[&str] = &["public", "public_html", "web"];

fn add(list: &mut Vec<PathBuf>, dir: PathBuf) {
    if !list.contains(&dir) {
        list.push(dir);
    }
}

/// The folders the site's own pages can come from: the root, the served folder, the folder above
/// it, and the app that an `index.php` in one of the served ones boots.
fn own_dirs(site: &Site) -> Vec<PathBuf> {
    let served = site.served_dir();
    let mut fronts = vec![];
    for d in [site.root.clone(), served.clone()].into_iter().chain(SERVED.iter().map(|n| site.root.join(n))) {
        add(&mut fronts, d);
    }
    let mut out = vec![site.root.clone(), site.app_dir()];
    out.extend(fronts.iter().filter_map(|d| crate::sites::framework::laravel_base_from_index(d)));
    out.extend(served.parent().filter(|_| served != site.root).map(Path::to_path_buf));
    out.push(served);
    let mut unique = vec![];
    out.into_iter().for_each(|d| add(&mut unique, d));
    unique
}

fn is_file(path: &Path) -> Result<bool, PathBuf> {
    match std::fs::metadata(path) {
        Ok(m) => Ok(m.is_file()),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(false),
        Err(_) => Err(path.to_path_buf()),
    }
}

/// The site's apps, or the file or folder that can't be read. A folder next to the site's own that
/// nobody may look into is left out: it is no app of this site.
pub fn find(site: &Site) -> Result<Apps, PathBuf> {
    let entries = std::fs::read_dir(&site.root).map_err(|_| site.root.clone())?;
    let framework = site.framework();
    let mut apps = Apps::default();
    for dir in own_dirs(site) {
        // The framework says Laravel: also while its artisan file is missing.
        if is_file(&dir.join("artisan"))? || (framework == "laravel" && dir == site.app_dir()) {
            add(&mut apps.laravel, dir.clone());
        }
        apps.symfony |= framework != "laravel" && (dir.join("bin").join("console").exists() || dir.join("config").join("bundles.php").exists());
        apps.wordpress |= dir.join("wp-config.php").exists();
    }
    apps.wordpress |= framework == "wordpress" || site.root.join("web").join("wp-config.php").exists() || site.root.join("public").join("wp-config.php").exists();
    apps.main = apps.wordpress || apps.symfony || !apps.laravel.is_empty();
    // An app in a folder of its own: `/blog/public/…`.
    for e in entries.flatten().filter(|e| e.file_type().is_ok_and(|t| !t.is_file())) {
        if e.path().join("artisan").is_file() {
            add(&mut apps.laravel, e.path());
        }
    }
    Ok(apps)
}
