//! The user's own PHP commands and `.php-version` through the engine, and the launchers it writes
//! run for real, with a stand-in for PHP.

use super::site_php_tests::{engine_with, shop};
use super::*;

const FILE: &str = crate::services::php_version_file::FILE;

fn files_of(e: &Engine, name: &str) -> Vec<PathBuf> {
    let bin = e.data.root().join("bin");
    if cfg!(windows) { vec![bin.join(format!("{name}.bat")), bin.join(name)] } else { vec![bin.join(name)] }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_is_saved_moved_by_an_update_and_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    let list = e.add_php_command(" php-legacy ", "8.3.12").await.unwrap();
    assert_eq!(list["commands"], json!([{ "name": "php-legacy", "version": "8.3.12", "installed": true, "foreign": null }]));
    let written = |v: &str| files_of(&e, "php-legacy").iter().all(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains(v)));
    assert!(written("8.3.12"));
    assert!(e.add_php_command("PHP-Legacy", "8.5.1").await.unwrap_err().contains("already a command php-legacy"));
    assert!(e.add_php_command("other", "8.4.1").await.unwrap_err().starts_with("PHP 8.4.1 is not installed."));
    assert!(e.add_php_command("php84", "8.5.1").await.is_err());
    // The site keeps to its own setting whatever the commands are.
    assert_eq!(shop(&e).php.as_deref(), Some("8.5.1"));

    // Another branch is not an update of this one.
    e.move_php_commands("8.3.12", "8.5.1").unwrap();
    assert_eq!(e.php_commands()["commands"][0]["version"], "8.3.12");
    e.move_php_commands("8.3.12", "8.3.20").unwrap();
    e.refresh_php_shims();
    assert!(written("8.3.20") && !written("8.3.12"));

    // Without its version the command stays, and says so.
    e.uninstall_service_with("php", Some("8.3.20"), false).await.unwrap();
    e.refresh_php_shims();
    assert_eq!(e.php_commands()["commands"][0]["installed"], false);
    assert!(written("PHP 8.3.20, which is not installed"));
    e.set_php_command("php-legacy", "8.5.1").await.unwrap();
    assert!(!written("which is not installed"));

    assert_eq!(e.remove_php_command("php-legacy").await.unwrap()["commands"], json!([]));
    assert!(files_of(&e, "php-legacy").iter().all(|f| !f.exists()));
    assert!(e.remove_php_command("php-legacy").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_of_the_user_is_not_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    e.refresh_php_shims();
    let theirs = e.data.root().join("bin").join("mytool");
    std::fs::write(&theirs, "theirs").unwrap();
    let why = e.add_php_command("MyTool", "8.5.1").await.unwrap_err();
    assert!(why.contains("mytool is already there and is not EnvKit's"), "{why}");
    assert_eq!(e.php_commands()["commands"], json!([]));
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");
}

/// The file decides for a site added without a version, and never for one that has a setting.
#[tokio::test(flavor = "multi_thread")]
async fn a_site_is_added_with_the_php_its_file_asks_for() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.3.12") else { return };
    *e.nginx_test_stand_in.guard() = Some(Arc::new(|| Ok(())));
    let php = |name: &str| e.site_record(name).unwrap().php;
    for (name, text, pin, file) in [
        ("exact", "8.3.12\n", Some("8.3.12"), json!({ "asks": "8.3.12", "version": "8.3.12", "runs": "8.3.12", "same": true })),
        ("branch", "php-8.3", Some("8.3.20"), json!({ "asks": "8.3", "version": "8.3.20", "runs": "8.3.20", "same": true })),
        ("default", "8.5", None, json!({ "asks": "8.5", "version": "8.5.1", "runs": "8.5.1", "same": true })),
        ("absent", "8.1", None, json!({ "asks": "8.1", "version": null, "runs": "8.5.1", "same": false })),
        ("junk", "8.3 && calc", None, Value::Null),
    ] {
        let root = tmp.path().join("projects").join(name);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(FILE), text).unwrap();
        let added = e.add_site(name, &root.to_string_lossy(), "").await.unwrap();
        assert_eq!((php(name).as_deref(), &added["php"]), (pin, &json!(pin)), "{name}");
        assert_eq!(e.site_php_file(name).await.unwrap(), file, "{name}");
        assert_eq!(std::fs::read_to_string(root.join(FILE)).unwrap(), text, "the file is never written");
    }
    // A site that is there keeps its setting; the page can offer the file's.
    std::fs::write(shop(&e).root.join(FILE), "8.5").unwrap();
    e.apply_all().await.unwrap();
    assert_eq!(shop(&e).php.as_deref(), Some("8.3.12"));
    assert_eq!(e.site_php_file("shop").await.unwrap(), json!({ "asks": "8.5", "version": "8.5.1", "runs": "8.3.12", "same": false }));
    assert!(!e.site_follows_php_file("shop").await);
}

/// A folder found by the scan is a new site like any other, and the launchers know it at once.
#[tokio::test(flavor = "multi_thread")]
async fn the_scan_of_the_projects_folder_reads_the_file_too() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.3.12") else { return };
    *e.nginx_test_stand_in.guard() = Some(Arc::new(|| Ok(())));
    e.config.update(|c| {
        c.general.insert("auto_park".into(), Value::Bool(true));
        Ok(())
    }).unwrap();
    let dir = e.project_roots().0;
    let root = dir.join("found");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "").unwrap();
    std::fs::write(root.join(FILE), "8.3").unwrap();
    let mut events = e.subscribe();
    e.scan_and_park(&dir).await;
    assert_eq!(e.site_record("found").unwrap().php.as_deref(), Some("8.3.20"));
    let launcher = std::fs::read_to_string(&files_of(&e, "php")[0]).unwrap();
    assert!(launcher.contains("found"), "{launcher}");
    // No PHP can start here, and that is said.
    let mut said = vec![];
    while let Ok(ev) = events.try_recv() {
        if let Event::Warning(w) = ev {
            said.push(w);
        }
    }
    let failed = said.iter().find(|w| w["key"] == "siteDetail.phpFile.failed").unwrap_or_else(|| panic!("{said:?}"));
    assert_eq!((&failed["params"]["site"], &failed["params"]["version"]), (&json!("found"), &json!("8.3.20")));
}

/// A refresh reads the commands only once no other one is writing: with an older list it would
/// delete the launcher of a command that was added meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_that_waited_knows_the_new_command() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    e.refresh_php_shims();
    let (tell, at_the_lock) = std::sync::mpsc::channel();
    let turn = crate::services::php_shims::lock_for_test();
    let other = {
        let e = e.clone();
        std::thread::spawn(move || {
            crate::services::php_shims::BEFORE_LOCK.set(Some(tell));
            e.refresh_php_shims()
        })
    };
    at_the_lock.recv_timeout(std::time::Duration::from_secs(60)).unwrap();
    let section = json!({ "php-legacy": "8.3.12" });
    e.config.set_raw_section(&crate::services::php_commands::SECTION, section.as_object()).unwrap();
    drop(turn);
    other.join().unwrap();
    assert!(files_of(&e, "php-legacy").iter().all(|f| f.exists()));
}

/// A PHP the user chose while the file was being read stays.
#[tokio::test(flavor = "multi_thread")]
async fn the_file_does_not_replace_a_choice_made_meanwhile() {
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.3.12") else { return };
    std::fs::write(shop(&e).root.join(FILE), "8.3.20").unwrap();
    e.take_php_from_file("shop").await;
    assert_eq!(shop(&e).php.as_deref(), Some("8.3.12"));
}

/// A launcher another program keeps to itself can't be deleted: the command stays, and that is said.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_launcher_that_cannot_be_read_is_not_called_removed() {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let Some(e) = engine_with(tmp.path(), "8.5.1") else { return };
    e.add_php_command("php-legacy", "8.3.12").await.unwrap();
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&files_of(&e, "php-legacy")[0]).unwrap();
    let why = e.remove_php_command("php-legacy").await.unwrap_err();
    assert!(why.contains("could not be deleted, so nothing was changed"), "{why}");
    assert_eq!(e.php_commands()["commands"][0]["name"], "php-legacy");
    drop(held);
    e.remove_php_command("php-legacy").await.unwrap();
    assert!(files_of(&e, "php-legacy").iter().all(|f| !f.exists()));
}

#[cfg(any(windows, target_os = "macos"))]
mod for_real {
    use super::super::site_php_tests::{launchers, stand_in_for_php, version_in};
    use super::*;

    const NOTE: &str = "asks for a PHP version that is not installed, so this runs on the default PHP 8.5.1.";

    fn ready(tmp: &Path) -> Option<(Arc<Engine>, PathBuf)> {
        let e = engine_with(tmp, "8.3.12")?;
        for (v, _) in e.php_versions_all() {
            stand_in_for_php(&e.php_cli(Some(&v)).unwrap().0);
        }
        let bin = e.data.root().join("bin");
        Some((e, bin))
    }

    /// The default's php.ini is conf/php/php.ini, without a version.
    fn ran(out: &std::process::Output) -> String {
        Some(version_in(&String::from_utf8_lossy(&out.stdout))).filter(|v| v != "none").unwrap_or_else(|| "8.5.1".into())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn php_follows_the_file_outside_the_sites_only() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((e, bin)) = ready(tmp.path()) else { return };
        let add = |name: &str, folder: &str, php: Option<&str>| {
            let root = tmp.path().join("projects").join(folder);
            std::fs::create_dir_all(&root).unwrap();
            e.config.add_site(Site { name: name.into(), root: root.clone(), php: php.map(Into::into), ..Default::default() }).unwrap();
            root
        };
        let shop = shop(&e).root;
        let on_default = add("plain", "plain", None);
        let odd = add("odd", "مشروع 100% & co!", None);
        let nested = add("nested", "shop/nested", None);
        e.refresh_php_shims();

        let loose = tmp.path().join("a b & c%PATH%!x! é ملف").join("deep").join("er");
        std::fs::create_dir_all(&loose).unwrap();
        let top = tmp.path().join("a b & c%PATH%!x! é ملف");
        let mut wrong = vec![];
        let mut check = |what: &str, cwd: &Path, on: &str, noted: bool| {
            for (shell, run) in launchers(&bin, "php") {
                let out = run(cwd, false);
                let err = String::from_utf8_lossy(&out.stderr).into_owned();
                if ran(&out) != on || String::from_utf8_lossy(&out.stdout).trim().lines().count() != 1 || err.contains(NOTE) != noted || (!noted && !err.trim().is_empty()) {
                    wrong.push(format!("{what}, {shell}: not {on} (note {noted}): {out:?}"));
                }
                if run(cwd, true).status.code() != Some(3) {
                    wrong.push(format!("{what}, {shell}: PHP's exit code is lost"));
                }
            }
        };
        check("no file", &loose, "8.5.1", false);
        // In a site the setting is the rule, whatever file is there.
        for root in [&shop, &on_default, &odd, &nested] {
            std::fs::write(root.join(FILE), "8.3.20").unwrap();
        }
        check("a site with a version", &shop, "8.3.12", false);
        check("a site on the default", &on_default, "8.5.1", false);
        check("a site cmd can't compare", &odd, "8.5.1", false);
        check("a site on the default in another site", &nested, "8.5.1", false);
        for (text, on, noted) in [
            ("8.3.12", "8.3.12", false),
            ("8.3", "8.3.20", false),
            ("8.3.99\r\n", "8.3.20", false),
            ("php-8.3\n", "8.3.20", false),
            (" \t8.3.12 \r\n\r\n", "8.3.12", false),
            ("\u{feff}8.3.12\r\n", "8.3.12", false),
            ("\u{feff}php-8.3", "8.3.20", false),
            ("8.1", "8.5.1", true),
            ("7.4.33\r\n", "8.5.1", true),
            ("", "8.5.1", false),
            ("system", "8.5.1", false),
            ("8.3\n8.5", "8.5.1", false),
            ("8.3 8.5", "8.5.1", false),
            ("8.3.", "8.5.1", false),
            (concat!("8.3.12", ".1"), "8.5.1", false),
            ("8.3&echo HACKED", "8.5.1", false),
            ("8.3\"&echo HACKED&\"", "8.5.1", false),
            ("\"|echo HACKED", "8.5.1", false),
            ("%PATH%", "8.5.1", false),
            ("!PATH!", "8.5.1", false),
            ("$(echo HACKED)", "8.5.1", false),
            ("`echo HACKED`", "8.5.1", false),
            ("8.3';echo HACKED;'", "8.5.1", false),
            ("8.3) & echo HACKED", "8.5.1", false),
            ("8.3>hacked", "8.5.1", false),
            ("8.*", "8.5.1", false),
            ("*", "8.5.1", false),
            ("..\\..\\8.3", "8.5.1", false),
            (";8.3", "8.5.1", false),
            ("-n", "8.5.1", false),
            ("8.3\0junk", "8.5.1", false),
            (&format!("8.3{}", "\n".repeat(61)), "8.3.20", false),
            (&format!("8.3{}", "\n".repeat(62)), "8.5.1", false),
        ] {
            std::fs::write(top.join(FILE), text).unwrap();
            check(&format!("{text:?}"), &loose, on, noted);
        }
        std::fs::write(top.join(FILE), format!("8.3{}", " ".repeat(5000))).unwrap();
        check("a long file", &loose, "8.5.1", false);
        std::fs::write(top.join(FILE), "8.3\n8.3\n".repeat(200_000)).unwrap();
        check("a big file", &loose, "8.5.1", false);
        // Next to the site `odd`, a name as long as its own but in plain letters is no site.
        let beside = tmp.path().join("projects").join("mshro 100% & co!");
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::write(beside.join(FILE), "8.3.20").unwrap();
        check("a folder as long as a site's", &beside, "8.3.20", false);
        // More folders deep than the first round looks at.
        let deep = (0..45).fold(top.clone(), |d, _| d.join("a"));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(top.join(FILE), "8.3.20").unwrap();
        check("45 folders deep", &deep, "8.3.20", false);
        // The nearest one counts, also when it is no use.
        std::fs::write(top.join(FILE), "8.3.12").unwrap();
        std::fs::write(loose.join(FILE), "8.3.20").unwrap();
        check("the nearest", &loose, "8.3.20", false);
        std::fs::remove_file(loose.join(FILE)).unwrap();
        std::fs::create_dir(loose.join(FILE)).unwrap();
        check("a folder with that name", &loose, "8.5.1", false);
        let made: Vec<String> = std::fs::read_dir(&loose).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(made, [FILE], "nothing in the file made a file");
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// A command runs its version in every folder, and fails without it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_never_runs_another_php() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((e, bin)) = ready(tmp.path()) else { return };
        e.add_php_command("php-legacy", "8.3.20").await.unwrap();
        let root = shop(&e).root;
        std::fs::write(tmp.path().join(FILE), "8.3.12").unwrap();
        for cwd in [&root, &tmp.path().to_path_buf()] {
            for (shell, run) in launchers(&bin, "php-legacy") {
                assert_eq!(ran(&run(cwd, false)), "8.3.20", "{shell} in {}", cwd.display());
                assert_eq!(run(cwd, true).status.code(), Some(3), "{shell}");
            }
        }
        e.uninstall_service_with("php", Some("8.3.20"), false).await.unwrap();
        e.refresh_php_shims();
        for (shell, run) in launchers(&bin, "php-legacy") {
            let out = run(&root, false);
            assert_eq!((out.status.code(), out.stdout.as_slice()), (Some(1), &b""[..]), "{shell}");
            assert!(String::from_utf8_lossy(&out.stderr).starts_with("php-legacy runs PHP 8.3.20, which is not installed."), "{shell}: {out:?}");
        }
    }
}
