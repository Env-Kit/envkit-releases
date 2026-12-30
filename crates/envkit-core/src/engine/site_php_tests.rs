//! A site's PHP version means the same for everything EnvKit runs for the site (site_php.rs).

use super::*;
use crate::test_engine::install_php;

/// An engine on a data folder with PHP 8.3.12, 8.3.20 and 8.5.1 (the default) installed as empty
/// stand-ins, and one Laravel site `shop` stored with PHP `pin`. None where the system's own PHP
/// is used instead (Linux with a php-fpm).
pub(super) fn engine_with(tmp: &Path, pin: &str) -> Option<Arc<Engine>> {
    let data = DataDir::new(tmp.join("data"));
    data.ensure().unwrap();
    for v in ["8.3.12", "8.3.20", "8.5.1"] {
        install_php(&data, v);
    }
    crate::services::installer::set_active(&data, "php", "8.5.1").unwrap();
    let root = tmp.join("projects").join("shop");
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::write(root.join("artisan"), "").unwrap();
    std::fs::create_dir_all(root.join("vendor").join("laravel").join("reverb")).unwrap();
    std::fs::write(data.config_file(), format!("[general]\ntld = \"test\"\nmanage_hosts = false\ndns_resolver = \"off\"\nprojects_dir = '{}'\n", tmp.join("projects").display())).unwrap();
    let site = json!([{
        "name": "shop", "root": root, "doc_root": "public", "framework": "laravel", "php_version": pin, "enabled": true,
        "scheduler": { "enabled": true },
        "queue_workers": [{ "id": "w1", "enabled": true, "processes": 1 }],
        "reverb": { "enabled": true, "port": 8080 },
        "processes": [{ "id": "p1", "label": "Vite", "command": "php -v", "enabled": true }],
    }]);
    std::fs::write(data.config_file().with_file_name("sites.json"), site.to_string()).unwrap();
    let e = Engine::open(data, envkit_platform::shared(), Default::default()).unwrap();
    if !e.php_versions_all().iter().any(|(v, _)| v == "8.3.20") {
        crate::test_tools::note("this system's own PHP is used");
        return None;
    }
    Some(e)
}

pub(super) fn shop(e: &Engine) -> crate::settings::config::Site {
    e.config.get().sites.iter().find(|s| s.name == "shop").cloned().unwrap()
}

/// The sites named under PHP → Settings are those counted under Versions (site-php.test.ts has the
/// same list): a Node site without a running server was named, though it uses no PHP.
#[tokio::test(flavor = "multi_thread")]
async fn the_sites_of_a_php_pool() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    let base = shop(&e);
    let site = |name: &str, framework: &str, php: Option<&str>| crate::settings::config::Site { name: name.into(), framework: Some(framework.into()), php: php.map(Into::into), ..base.clone() };
    e.config
        .update(|c| {
            c.sites = vec![
                site("lara", "laravel", None),
                site("plain", "generic", Some("8.5.1")),
                site("gone", "generic", Some("7.4.33")),
                site("old", "wordpress", Some("8.3.20")),
                site("nodeapp", "node", None),
                site("nodepin", "nextjs", Some("8.3.20")),
                crate::settings::config::Site { proxy_port: Some(3000), ..site("app", "proxy", None) },
                crate::settings::config::Site { disabled: true, ..site("off", "laravel", None) },
            ];
            Ok(())
        })
        .unwrap();
    assert_eq!(e.php_cgi_workers(None)["sites"], json!(["gone", "lara", "plain"]));
    assert_eq!(e.php_cgi_workers(Some("8.3.20"))["sites"], json!(["old"]));
    assert_eq!(e.php_cgi_workers(Some("8.3.12"))["sites"], json!([]));
}

/// The installed PHP version a text (a path, a PATH) names first.
pub(super) fn version_in(text: &str) -> String {
    ["8.3.12", "8.3.20", "8.5.1"].into_iter().filter_map(|v| text.find(v).map(|at| (at, v))).min().map(|(_, v)| v.to_string()).unwrap_or_else(|| "none".into())
}

/// Every way EnvKit runs PHP for a site that goes on without the version it is set to.
fn runs_on(e: &Engine) -> Vec<(&'static str, String)> {
    let site = shop(e);
    let path = |env: &std::collections::BTreeMap<String, String>| version_in(env.get("PATH").map_or("", String::as_str));
    let mut out = vec![];
    for (unit, _, spec) in e.wanted_workers(&site).unwrap() {
        let what = if unit.starts_with("scheduler-") { "scheduler" } else { "queue worker" };
        out.push((what, version_in(&format!("{} {}", spec.program.display(), spec.args.join(" ")))));
    }
    let spec = e.wanted_reverb(&site).unwrap().unwrap().2().unwrap();
    out.push(("Reverb", version_in(&spec.program.to_string_lossy())));
    let (_, _, prepare) = e.wanted_processes(&site).remove(0);
    out.push(("process", path(&prepare().unwrap().env)));
    let (dirs, _, _) = e.site_terminal_context(&site, vec![]);
    out.push(("terminal", version_in(&std::env::join_paths(dirs).unwrap().to_string_lossy())));
    out.push(("cron", path(&e.cron_env(Some(&site)))));
    let task: std::collections::BTreeMap<String, String> = e.tool_path_env(site.php.as_deref(), &site.root).into_iter().collect();
    out.push(("project task", path(&task)));
    // The web server: the FastCGI port in nginx's file, by the version that listens there.
    let conf = std::fs::read_to_string(e.data.conf("nginx").join("nginx.conf")).unwrap();
    let cfg = e.config.get();
    let port = cfg.php_ports.iter().find(|(_, p)| conf.contains(&format!("127.0.0.1:{p};"))).map(|(v, _)| v.clone());
    out.push(("pages", port.unwrap_or_else(|| "8.5.1".into())));
    out
}

/// Every command that changes the project or its data: the version, or why it is refused.
fn commands(e: &Engine) -> Vec<(&'static str, Result<String, String>)> {
    let site = shop(e);
    vec![
        ("artisan", e.site_php_cli(&site).map(|(exe, _)| version_in(&exe.to_string_lossy()))),
        ("envkit artisan, composer, php", e.cli_php_env(&site.root.to_string_lossy()).map(|v| version_in(v["php"].as_str().unwrap_or_default()))),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn one_php_version_for_everything_a_site_runs() {
    // (the version the site is set to, what it runs on, whether commands on its data go ahead)
    let table = [
        ("8.3", "8.3.20", true),
        ("8.3.12", "8.3.12", true),
        ("8.5", "8.5.1", true),
        ("8.2", "8.5.1", false),
        ("8.2.30", "8.5.1", false),
        ("8.3.2", "8.5.1", false),
    ];
    let mut wrong = vec![];
    for (pin, on, commands_run) in table {
        let tmp = tempfile::tempdir().unwrap();
        let Some(e) = engine_with(tmp.path(), pin) else { return };
        apply_files(&e.config.get(), &e.data).unwrap();
        wrong.extend(runs_on(&e).into_iter().filter(|(_, v)| v != on).map(|(what, v)| format!("{pin}: {what} runs on {v}, not {on}")));
        for (what, r) in commands(&e) {
            match r {
                Ok(v) if commands_run && v == on => {}
                Err(why) if !commands_run && why.contains(&format!("PHP {pin} is not installed")) && why.contains("shop") => {}
                other => wrong.push(format!("{pin}: {what}: {other:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn tinker_does_not_run_on_another_php_version() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.2.30") else { return };
    let why = e.site_tinker_eval("shop", "User::query()->delete()").await.unwrap_err();
    assert!(why.starts_with("PHP 8.2.30 is not installed, and shop is set to it."), "{why}");
}

/// A site that goes on without its version says so where the user looks, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_missing_version_is_named_once_in_the_log() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.2.30") else { return };
    for _ in 0..3 {
        e.wanted_workers(&shop(&e)).unwrap();
        e.wanted_processes(&shop(&e));
        e.wanted_reverb(&shop(&e)).unwrap();
    }
    let logs = e.data.logs().join("sites").join("shop");
    for file in ["reverb.log", "queue-w1.log", "scheduler.log", "process-p1.log"] {
        let text = std::fs::read_to_string(logs.join(file)).unwrap_or_default();
        assert_eq!(text.matches("PHP 8.2.30 is not installed").count(), 1, "{file}: {text}");
        assert!(text.contains("PHP 8.5.1"), "{file}: {text}");
    }
    let (_, _, banner) = e.site_terminal_context(&shop(&e), vec![]);
    assert!(banner.contains("PHP 8.5.1 (the site is set to 8.2.30, which is not installed)"), "{banner}");
}

/// A short version that comes in later (an imported settings file, an edit by hand) is stored as
/// the installed one with the next apply, and its pool is there.
#[tokio::test(flavor = "multi_thread")]
async fn a_short_version_is_stored_as_the_installed_one() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    *e.nginx_test_stand_in.guard() = Some(Arc::new(|| Ok(())));
    e.config.update_site("shop", |s| {
        s.php = Some("8.3".into());
        Ok(())
    }).unwrap();
    e.apply_all().await.unwrap();
    assert_eq!(shop(&e).php.as_deref(), Some("8.3.20"));
    assert_eq!(site_php_units(&e.config.get()), [php_unit("8.3.20")]);
    // One that isn't installed stays as it is, for when it is.
    e.config.update_site("shop", |s| {
        s.php = Some("8.2".into());
        Ok(())
    }).unwrap();
    e.apply_all().await.unwrap();
    assert_eq!(shop(&e).php.as_deref(), Some("8.2"));
}

/// The `php` a terminal, an editor or a script finds on PATH, run for real in the site's folder:
/// the same version as everything else, and a missing one is said, on stderr only (what a script
/// reads from PHP must not change).
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test(flavor = "multi_thread")]
async fn the_php_launcher_follows_the_site_and_says_when_it_cannot() {
    let table = [("8.3", "8.3.20", false), ("8.3.12", "8.3.12", false), ("8.5", "8.5.1", false), ("8.2", "8.5.1", true), ("8.3.2", "8.5.1", true)];
    // The default's php.ini is conf/php/php.ini, without a version.
    let ran = |out: &std::process::Output| Some(version_in(&String::from_utf8_lossy(&out.stdout))).filter(|v| v != "none").unwrap_or_else(|| "8.5.1".into());
    let mut wrong = vec![];
    for (pin, on, said) in table {
        let tmp = tempfile::tempdir().unwrap();
        let e = engine_with(tmp.path(), pin).unwrap();
        for (v, _) in e.php_versions_all() {
            let (exe, _) = e.php_cli(Some(&v)).unwrap();
            stand_in_for_php(&exe);
        }
        e.refresh_php_shims();
        let bin = e.data.root().join("bin");
        let inside = shop(&e).root.join("public");
        for (launcher, run) in launchers(&bin, "php") {
            let out = run(&inside, false);
            let (printed, err) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
            if ran(&out) != on || printed.trim().lines().count() != 1 {
                wrong.push(format!("{pin}: {launcher} runs on {}, not {on}: {printed:?} {err:?}", ran(&out)));
            }
            let note = format!("PHP {pin} is not installed, and shop is set to it, so this runs on the default PHP 8.5.1.");
            if said != err.contains(&note) || (!said && !err.trim().is_empty()) {
                wrong.push(format!("{pin}: {launcher} says {err:?}"));
            }
            if run(&inside, true).status.code() != Some(3) {
                wrong.push(format!("{pin}: {launcher} loses PHP's exit code"));
            }
            let outside = run(tmp.path(), false);
            if !outside.stderr.is_empty() || ran(&outside) != "8.5.1" {
                wrong.push(format!("{pin}: {launcher} outside the site: {outside:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An uninstall names the sites that are set to the version, before and after, and those sites say
/// that it is missing.
#[tokio::test]
async fn an_uninstalled_version_names_the_sites_set_to_it() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.3.12") else { return };
    let missing = |e: &Engine| e.sites_json(&e.config.get())[0]["phpMissing"].clone();
    assert_eq!(e.uninstall_plan("php", Some("8.3.12")).unwrap()["sites"], json!(["shop"]));
    assert_eq!(e.uninstall_plan("php", Some("8.3.20")).unwrap()["sites"], json!([]));
    assert_eq!(missing(&e), false);
    let other = e.uninstall_service_with("php", Some("8.3.20"), false).await.unwrap();
    assert_eq!((other["sitesWithoutPhp"].clone(), other["warning"].clone()), (Value::Null, Value::Null));
    let done = e.uninstall_service_with("php", Some("8.3.12"), false).await.unwrap();
    assert_eq!(done["sitesWithoutPhp"], json!(["shop"]));
    assert_eq!(done["warning"], "shop is set to PHP 8.3.12, which is no longer installed, so it runs on the default PHP 8.5.1. Pick another version on the site's page, or install PHP 8.3.12 again.");
    assert_eq!((shop(&e).php.as_deref(), missing(&e)), (Some("8.3.12"), json!(true)));
}

#[cfg(any(windows, target_os = "macos"))]
pub(super) type Run = Box<dyn Fn(&Path, bool) -> std::process::Output>;

/// cmd.exe in PHP's place: `/c set PHPRC` prints the version's php.ini.
#[cfg(windows)]
pub(super) fn stand_in_for_php(exe: &Path) {
    std::fs::copy(std::env::var_os("ComSpec").unwrap(), exe).unwrap();
}

#[cfg(windows)]
pub(super) fn launchers(bin: &Path, name: &'static str) -> Vec<(&'static str, Run)> {
    let asked = |fails: bool| if fails { ["exit", "3"] } else { ["set", "PHPRC"] };
    let bat = bin.join(format!("{name}.bat"));
    let mut out: Vec<(&'static str, Run)> = vec![("cmd", Box::new(move |cwd, fails| crate::base::process::std_command(&bat).arg("/c").args(asked(fails)).current_dir(cwd).output().unwrap()))];
    let bash = PathBuf::from(r"C:\Program Files\Git\bin\bash.exe");
    if bash.is_file() {
        // `//c`: Git Bash makes a path of a `/c`.
        let sh = bin.join(name);
        out.push(("Git Bash", Box::new(move |cwd, fails| crate::base::process::std_command(&bash).arg(&sh).arg("//c").args(asked(fails)).current_dir(cwd).output().unwrap())));
    }
    out
}

#[cfg(target_os = "macos")]
pub(super) fn stand_in_for_php(exe: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(exe, "#!/bin/sh\n[ -z \"$1\" ] || exit 3\necho \"$0\"\n").unwrap();
    std::fs::set_permissions(exe, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(target_os = "macos")]
pub(super) fn launchers(bin: &Path, name: &'static str) -> Vec<(&'static str, Run)> {
    let sh = bin.join(name);
    vec![("sh", Box::new(move |cwd, fails| crate::base::process::std_command(&sh).args(fails.then_some("x")).current_dir(cwd).env("PWD", cwd).output().unwrap()))]
}
