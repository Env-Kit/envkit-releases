//! The Debug window's in-project collector (Electron's engine/debug/collector-install.ts): a
//! Laravel service provider or a Symfony subscriber, copied into the project's own autoloaded
//! `App\EnvKit` (app/EnvKit or src/EnvKit) with the shared transport. Laravel's provider is
//! registered in bootstrap/providers.php (L11+) or config/app.php; Symfony's autoconfiguration
//! picks the subscriber up. Removing undoes both. The PHP is the same as
//! `resources/php/collector`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const CLIENT_PHP: &str = include_str!("debug_collector/Client.php");
const LARAVEL_PHP: &str = include_str!("debug_collector/EnvKitDebugServiceProvider.php");
const SYMFONY_PHP: &str = include_str!("debug_collector/EnvKitDebugSubscriber.php");
const PROVIDER_FQN: &str = r"App\EnvKit\EnvKitDebugServiceProvider";

/// SHA-256 (line ends as LF) of the Laravel provider earlier versions installed.
const EARLIER_LARAVEL_PHP: &[&str] = &["8176f140107fbef2672b7084789a84b64b3bb080fd1813a2366fe27e2147f311"];

/// detectFramework: `laravel` (artisan), `symfony` (bin/console or config/bundles.php), or none.
pub fn detect_framework(root: &Path) -> Option<&'static str> {
    if root.join("artisan").exists() {
        return Some("laravel");
    }
    (root.join("bin").join("console").exists() || root.join("config").join("bundles.php").exists()).then_some("symfony")
}

fn target_dir(root: &Path, framework: &str) -> PathBuf {
    if framework == "laravel" {
        root.join("app").join("EnvKit")
    } else {
        root.join("src").join("EnvKit")
    }
}

fn marker(framework: &str) -> &'static str {
    if framework == "laravel" {
        "EnvKitDebugServiceProvider.php"
    } else {
        "EnvKitDebugSubscriber.php"
    }
}

/// collectorStatus: `{ framework, installed }`.
pub fn status(root: &Path) -> Value {
    match detect_framework(root) {
        None => json!({ "framework": null, "installed": false }),
        Some(f) => json!({ "framework": f, "installed": target_dir(root, f).join(marker(f)).exists() }),
    }
}

fn write(p: &Path, body: &str) -> Result<(), String> {
    std::fs::write(p, body).map_err(|e| format!("{}: {e}", p.display()))
}

/// installCollector.
pub fn install(root: &Path) -> Result<Value, String> {
    let framework = detect_framework(root).ok_or("Not a Laravel or Symfony project (no artisan / bin/console).")?;
    let dir = target_dir(root, framework);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    write(&dir.join("Client.php"), CLIENT_PHP)?;
    if framework == "laravel" {
        write(&dir.join(marker(framework)), LARAVEL_PHP)?;
        register_laravel_provider(root)?;
    } else {
        write(&dir.join(marker(framework)), SYMFONY_PHP)?;
    }
    Ok(json!({ "framework": framework, "installed": true }))
}

/// Brings an installed Laravel provider up to date. A file somebody changed stays as it is.
pub fn refresh(root: &Path) {
    if detect_framework(root) != Some("laravel") {
        return;
    }
    let file = target_dir(root, "laravel").join(marker("laravel"));
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let digest = Sha256::digest(text.replace("\r\n", "\n").as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>();
    if EARLIER_LARAVEL_PHP.contains(&digest.as_str()) {
        let _ = write(&file, LARAVEL_PHP);
    }
}

/// removeCollector: the folder goes, Laravel's registration too.
pub fn remove(root: &Path) -> Result<Value, String> {
    let Some(framework) = detect_framework(root) else { return Ok(json!({ "framework": null, "installed": false })) };
    let dir = target_dir(root, framework);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    if framework == "laravel" {
        unregister_laravel_provider(root)?;
    }
    Ok(json!({ "framework": framework, "installed": false }))
}

fn re(p: &str) -> Result<regex::Regex, String> {
    regex::Regex::new(p).map_err(|e| e.to_string())
}

/// bootstrap/providers.php (inserted before the array's closing `];`), else config/app.php's
/// providers array.
fn register_laravel_provider(root: &Path) -> Result<(), String> {
    let bootstrap = root.join("bootstrap").join("providers.php");
    if bootstrap.exists() {
        let txt = std::fs::read_to_string(&bootstrap).map_err(|e| format!("{}: {e}", bootstrap.display()))?;
        if txt.contains(PROVIDER_FQN) {
            return Ok(());
        }
        let updated = re(r"\]\s*;\s*$")?.replace(&txt, regex::NoExpand(&format!("    {PROVIDER_FQN}::class,\n];\n"))).into_owned();
        if updated != txt {
            return write(&bootstrap, &updated);
        }
    }
    let app = root.join("config").join("app.php");
    if app.exists() {
        let txt = std::fs::read_to_string(&app).map_err(|e| format!("{}: {e}", app.display()))?;
        if txt.contains(PROVIDER_FQN) {
            return Ok(());
        }
        let open = re(r"('providers'\s*=>\s*(?:ServiceProvider::defaultProviders\(\)->merge\()?\[)")?;
        let updated = open.replace(&txt, |c: &regex::Captures| format!("{}\n        {PROVIDER_FQN}::class,", &c[1])).into_owned();
        if updated != txt {
            write(&app, &updated)?;
        }
    }
    Ok(())
}

fn unregister_laravel_provider(root: &Path) -> Result<(), String> {
    let line = re(&format!(r"\s*{}::class,?", regex::escape(PROVIDER_FQN)))?;
    let blank = re(r"\n{3,}")?;
    for file in [root.join("bootstrap").join("providers.php"), root.join("config").join("app.php")] {
        let Ok(txt) = std::fs::read_to_string(&file) else { continue };
        if !txt.contains(PROVIDER_FQN) {
            continue;
        }
        let updated = line.replace_all(&txt, "");
        let updated = blank.replace_all(&updated, "\n\n");
        write(&file, &updated)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn laravel_events_are_named_the_way_laravel_dispatches_them() {
        assert!(!LARAVEL_PHP.contains(r"'\\Illuminate"), "an event name must not begin with a backslash");
        for event in ["Mail\\\\Events\\\\MessageSending", "Cache\\\\Events\\\\CacheHit", "Http\\\\Client\\\\Events\\\\ResponseReceived"] {
            assert!(LARAVEL_PHP.contains(&format!("'Illuminate\\\\{event}'")), "{event}");
        }
    }

    #[test]
    fn an_earlier_provider_is_replaced_and_a_changed_one_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("app/EnvKit/EnvKitDebugServiceProvider.php");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(tmp.path().join("artisan"), "").unwrap();
        refresh(tmp.path());
        assert!(!file.exists(), "nothing is installed by a refresh");
        let earlier = include_str!("debug_collector/testdata/provider-1.0.15.php").replace("\r\n", "\n");
        std::fs::write(&file, format!("{earlier}\n// mine\n")).unwrap();
        refresh(tmp.path());
        assert!(std::fs::read_to_string(&file).unwrap().ends_with("// mine\n"));
        std::fs::write(&file, earlier.replace('\n', "\r\n")).unwrap();
        refresh(tmp.path());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), LARAVEL_PHP);
    }

    #[test]
    fn laravel_install_registers_and_remove_undoes_it() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        assert_eq!(status(root), json!({ "framework": null, "installed": false }));
        assert_eq!(install(root).unwrap_err(), "Not a Laravel or Symfony project (no artisan / bin/console).");
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::create_dir_all(root.join("bootstrap")).unwrap();
        let providers = "<?php\n\nreturn [\n    App\\Providers\\AppServiceProvider::class,\n];\n";
        std::fs::write(root.join("bootstrap/providers.php"), providers).unwrap();
        assert_eq!(install(root).unwrap(), json!({ "framework": "laravel", "installed": true }));
        assert_eq!(status(root)["installed"], true);
        assert_eq!(std::fs::read_to_string(root.join("app/EnvKit/Client.php")).unwrap(), CLIENT_PHP);
        let reg = std::fs::read_to_string(root.join("bootstrap/providers.php")).unwrap();
        assert_eq!(reg, "<?php\n\nreturn [\n    App\\Providers\\AppServiceProvider::class,\n    App\\EnvKit\\EnvKitDebugServiceProvider::class,\n];\n");
        install(root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("bootstrap/providers.php")).unwrap(), reg, "registered once");
        assert_eq!(remove(root).unwrap(), json!({ "framework": "laravel", "installed": false }));
        assert!(!root.join("app/EnvKit").exists());
        assert_eq!(std::fs::read_to_string(root.join("bootstrap/providers.php")).unwrap(), providers);
    }

    #[test]
    fn laravel_10_config_app_and_symfony() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        std::fs::write(root.join("artisan"), "").unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::write(root.join("config/app.php"), "<?php\nreturn [\n    'providers' => ServiceProvider::defaultProviders()->merge([\n        App\\Providers\\AppServiceProvider::class,\n    ])->toArray(),\n];\n").unwrap();
        install(root).unwrap();
        let txt = std::fs::read_to_string(root.join("config/app.php")).unwrap();
        assert!(txt.contains("merge([\n        App\\EnvKit\\EnvKitDebugServiceProvider::class,\n        App\\Providers"), "{txt}");
        remove(root).unwrap();
        assert!(!std::fs::read_to_string(root.join("config/app.php")).unwrap().contains("EnvKit"));

        let s = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(s.path().join("config")).unwrap();
        std::fs::write(s.path().join("config/bundles.php"), "<?php return [];").unwrap();
        assert_eq!(install(s.path()).unwrap(), json!({ "framework": "symfony", "installed": true }));
        assert_eq!(std::fs::read_to_string(s.path().join("src/EnvKit/EnvKitDebugSubscriber.php")).unwrap(), SYMFONY_PHP);
        assert_eq!(remove(s.path()).unwrap(), json!({ "framework": "symfony", "installed": false }));
    }
}
