//! `envkit php|composer|artisan`: run the PHP (or Composer, or artisan) of the registered site
//! that holds the current folder, else the default PHP, with this terminal's stdio
//! (src/cli/php-proxy.ts). The daemon resolves the PHP (`cli.phpEnv`); the tool runs here, so
//! it is this terminal's child and Ctrl+C reaches it.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::cmds::{call, quiet};
use super::conn::OP_TIMEOUT;
use super::Ctx;

struct Resolved {
    php: PathBuf,
    ini: Option<PathBuf>,
    site: Option<(String, PathBuf, PathBuf)>,
    composer_phar: Option<PathBuf>,
}

async fn resolve(ctx: &Ctx) -> Result<Resolved, String> {
    let client = quiet(ctx).await?;
    let v = call(&client, "cli.phpEnv", json!({ "path": ctx.cwd.display().to_string() }), OP_TIMEOUT).await?;
    let path = |k: &str| v[k].as_str().map(PathBuf::from);
    let site = v["site"].as_object().and_then(|s| Some((s.get("name")?.as_str()?.to_string(), PathBuf::from(s.get("root")?.as_str()?), PathBuf::from(s.get("appDir")?.as_str()?))));
    Ok(Resolved { php: path("php").ok_or("PHP binary not found")?, ini: path("ini"), site, composer_phar: path("composerPhar") })
}

fn debug(ctx: &mut Ctx, r: &Resolved) {
    if std::env::var("ENVKIT_DEBUG").as_deref() != Ok("1") {
        return;
    }
    let label = match &r.site {
        Some((name, root, _)) => format!("{name} ({})", root.display()),
        None => "(no site — default PHP)".to_string(),
    };
    ctx.io.error(&format!("[envkit] site: {label}"));
    ctx.io.error(&format!("[envkit] php: {}", r.php.display()));
}

/// Runs `php <args>` with that version's php.ini through PHPRC (Electron's phpCliEnv), so a PHP
/// the tool starts itself (composer's `@php artisan …`) gets the same ini; `-c` would reach
/// only this one process. Inherited stdio; Ctrl+C is the child's, not ours.
async fn spawn_inherit(r: &Resolved, args: &[String], cwd: &Path) -> Result<i32, String> {
    let mut cmd = envkit_core::base::process::command(&r.php);
    if let Some(ini) = &r.ini {
        cmd.env("PHPRC", ini);
    }
    cmd.args(args).current_dir(cwd).env("PHP_INI_SCAN_DIR", "");
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", r.php.display()))?;
    loop {
        tokio::select! {
            status = child.wait() => {
                let status = status.map_err(|e| e.to_string())?;
                return Ok(status.code().unwrap_or(1));
            }
            // The terminal sent SIGINT to the whole foreground group, the child included.
            _ = tokio::signal::ctrl_c() => {}
        }
    }
}

pub async fn run(ctx: &mut Ctx, tool: &str, args: &[String]) -> i32 {
    // A one-line error (no stack) when PHP or Composer cannot be resolved.
    let go = async {
        let r = resolve(ctx).await?;
        match tool {
            "php" => {
                debug(ctx, &r);
                spawn_inherit(&r, args, &ctx.cwd).await.map(|c| Some((c, r.php.clone())))
            }
            "composer" => {
                let Some(phar) = r.composer_phar.clone() else {
                    return Ok(None);
                };
                debug(ctx, &r);
                let mut a = vec![phar.display().to_string()];
                a.extend(args.iter().cloned());
                spawn_inherit(&r, &a, &ctx.cwd).await.map(|c| Some((c, r.php.clone())))
            }
            _ => {
                let mut candidates = vec![ctx.cwd.join("artisan")];
                if let Some((_, _, app)) = &r.site {
                    candidates.push(app.join("artisan"));
                }
                let Some(artisan) = candidates.into_iter().find(|p| p.exists()) else {
                    return Ok(None);
                };
                debug(ctx, &r);
                let workdir = artisan.parent().map(Path::to_path_buf).unwrap_or_default();
                let mut a = vec![artisan.display().to_string()];
                a.extend(args.iter().cloned());
                spawn_inherit(&r, &a, &workdir).await.map(|c| Some((c, r.php.clone())))
            }
        }
    };
    match go.await {
        Ok(Some((code, php))) => {
            // A PHP that couldn't load the Visual C++ runtime exits with a status code and no
            // output: say why instead of failing silently.
            if let Some(why) = runtime_note(&php, code) {
                ctx.io.error(&why);
            }
            code
        }
        Ok(None) => {
            ctx.io.error(if tool == "composer" { "Composer is not installed. Install it from Tools in EnvKit." } else { "artisan not found in the current directory or site root." });
            1
        }
        Err(message) => {
            ctx.io.error(&message);
            1
        }
    }
}

/// The Visual C++ runtime explanation for `php` exiting with `code`
/// (envkit_core::services::php_runs::runtime_failure), the version read from its folder
/// (`services/php/<version>/php.exe`).
fn runtime_note(php: &Path, code: i32) -> Option<String> {
    let version = php
        .ancestors()
        .filter_map(|p| p.file_name()?.to_str())
        .find(|n| n.split('.').count() >= 2 && n.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
        .unwrap_or("");
    let version = if version.is_empty() { "(unknown version)" } else { version };
    envkit_core::services::php_runs::runtime_failure(version, "", Some(code))
}

#[allow(dead_code)]
fn _unused(_: Value) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_php_that_can_not_load_its_runtime_is_explained() {
        let php = Path::new("C:/ProgramData/envkit/services/php/8.6.0/php.exe");
        let m = runtime_note(php, -1073741515).expect("STATUS_DLL_NOT_FOUND");
        assert!(m.starts_with("PHP 8.6.0 can't start on this PC") && m.contains("14.50 or newer") && m.contains("aka.ms/vc14"), "{m}");
        assert!(runtime_note(Path::new("C:/x/services/php/8.4.28/php.exe"), 0xC000_007B_u32 as i32).is_some_and(|m| m.contains("PHP 8.4.28") && !m.contains("14.50")));
        assert_eq!(runtime_note(php, 1), None, "a script's own exit code stays silent");
        assert_eq!(runtime_note(php, 0), None);
    }
}
