//! A share and the Vite of its site, on a whole engine: `core/` layouts, a Vite that starts
//! without built files, a re-share that fails, two sites on one folder, files held open.

use super::tests::{engine_with_shop, hot_files, share_again, shared_shop, until, vite_running};
use super::*;
use std::path::Path;

const HOST: &str = "shop-demo.envkit.net";
const MANIFEST: &str = r#"{"resources/js/app.js":{"file":"assets/app-1.js"}}"#;

fn put(root: &Path, file: &str, text: &str) {
    let f = root.join(file);
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(f, text).unwrap();
}

fn shop(engine: &Engine) -> crate::settings::config::Site {
    engine.config.get().sites.into_iter().find(|s| s.name == "shop").unwrap()
}

fn change(engine: &Engine, f: impl Fn(&mut crate::settings::config::Site)) {
    engine.config.update_site("shop", |s| {
        f(s);
        Ok(())
    }).unwrap();
}

/// An app in `core/` next to the served root: the same as one in the root, whatever the framework
/// setting says.
#[tokio::test(flavor = "multi_thread")]
async fn share_vite_of_an_app_in_core_is_handled_like_one_in_the_root() {
    let (_vite, at) = vite_running();
    for framework in [None, Some("laravel"), Some("generic")] {
        for index in ["index.php", "public/index.php"] {
            let t = tempfile::tempdir().unwrap();
            let (engine, root) = engine_with_shop(t.path());
            let core = root.join("core");
            std::fs::remove_file(root.join("artisan")).unwrap();
            put(&core, "artisan", "");
            put(&core, "bootstrap/app.php", "<?php");
            put(&core, "public/hot", &at);
            put(&root, index, &format!("<?php require __DIR__.'/{}core/bootstrap/app.php';", if index == "index.php" { "" } else { "../" }));
            change(&engine, |s| s.framework = framework.map(str::to_string));
            let case = format!("{framework:?} {index}");
            // Vite runs without built files: refused, and the file stays.
            let req = json!({ "provider": "envkit", "subdomain": "shop-demo" });
            let e = start(&engine, "shop", &req).await.unwrap_err();
            assert_eq!(e.code, "share_needs_build", "{case}: {e}");
            assert_eq!(hot_files(&core), (Some(at.clone()), None), "{case}");
            let check = call(&engine, "share.check", json!({ "name": "shop" })).await.unwrap();
            assert_eq!((&check["vite"]["running"], &check["vite"]["builtAt"]), (&json!(true), &Value::Null), "{case}");
            // Built: parked for the share, also when Vite starts again, and back at the end.
            put(&core, "public/build/manifest.json", MANIFEST);
            assert!(call(&engine, "share.check", json!({ "name": "shop" })).await.unwrap()["vite"]["builtAt"].is_i64(), "{case}");
            share_again(&engine);
            assert_eq!(hot_files(&core), (None, Some(at.clone())), "{case}");
            put(&core, "public/hot", &at);
            until("the second Vite is parked", || hot_files(&core) == (None, Some(at.clone()))).await;
            stop(&engine, Some("shop")).await;
            assert_eq!(hot_files(&core), (Some(at.clone()), None), "{case}");
            // Killed: the next launch hands it back.
            share_again(&engine);
            drop(engine);
            let engine = Engine::open(crate::DataDir::new(t.path().join("data")), envkit_platform::shared(), Default::default()).unwrap();
            assert_eq!(hot_files(&core), (None, Some(at.clone())), "{case}");
            heal_stale_vite_hot(&engine).await;
            assert_eq!(hot_files(&core), (Some(at.clone()), None), "{case}");
            // Visitors may use Vite: the share answers for it.
            change(&engine, |s| {
                s.share_allow = vec!["vite".into()];
                s.share_subdomain = Some("shop-demo".into());
            });
            engine.shares.test_live("shop", "envkit", HOST);
            assert_eq!(engine.vite_enter(&shop(&engine), HOST), Ok(crate::sharing::share_vite::Entered::Pointed), "{case}");
            let port = at.rsplit(':').next().unwrap();
            let cfg = engine.config.get();
            for out in [crate::services::render::nginx_main(&cfg, &engine.data).unwrap(), crate::services::caddy::render_for(&cfg, &engine.data, crate::services::caddy::Engine::Caddy)] {
                assert!(out.contains(port), "{case}: {out}");
            }
            engine.vite_leave(&[shop(&engine)]).await;
            assert_eq!(hot_files(&core), (Some(at.clone()), None), "{case}");
        }
    }
}

/// Vite started during a share that has no built files: parked, every page would be an error for
/// visitors and developer alike. The developer keeps Vite, the share ends and says why.
#[tokio::test(flavor = "multi_thread")]
async fn share_vite_started_without_a_build_ends_the_share() {
    let (_vite, at) = vite_running();
    let t = tempfile::tempdir().unwrap();
    let (engine, root) = engine_with_shop(t.path());
    change(&engine, |s| s.share_subdomain = Some("shop-demo".into()));
    let live = || {
        engine.shares.test_live("shop", "envkit", HOST);
        assert_eq!(engine.vite_enter(&shop(&engine), HOST), Ok(crate::sharing::share_vite::Entered::NoVite));
        resume::remember(engine.data.root(), resume::Entry::of("shop", "envkit", &json!({ "subdomain": "shop-demo" }), &json!({}), None));
    };
    live();
    put(&root, "public/hot", &at);
    until("the share ends", || !engine.shares.is_sharing("shop")).await;
    assert_eq!(hot_files(&root), (Some(at.clone()), None), "the developer's page keeps its Vite");
    let st = engine.shares.state("shop").unwrap();
    let said = st["error"].as_str().unwrap();
    assert_eq!((st["status"].as_str(), said), (Some("stopped"), "The share was stopped. Vite is running, but its files are not public. Build them first: npm run build"));
    assert_eq!(st["errorCode"], "share_needs_build", "the window offers to build them");
    assert!(crate::app::error_report::is_benign(said));
    until("it doesn't come back at the next launch", || resume::read(engine.data.root()).is_empty()).await;
    until("nothing is watched any more", || engine.vite_watched(|_| true).is_empty()).await;
    // A Vite that is gone again at once, and a build that finishes in that moment, end nothing.
    std::fs::remove_file(root.join("public/hot")).unwrap();
    live();
    put(&root, "public/hot", &at);
    tokio::time::sleep(Duration::from_millis(300)).await;
    std::fs::remove_file(root.join("public/hot")).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(engine.shares.is_sharing("shop"));
    put(&root, "public/hot", &at);
    tokio::time::sleep(Duration::from_millis(300)).await;
    put(&root, "public/build/manifest.json", MANIFEST);
    until("Vite is parked", || hot_files(&root) == (None, Some(at.clone()))).await;
    assert!(engine.shares.is_sharing("shop"));
}

/// The new lists are saved before the start can fail: the share that goes on follows them.
#[tokio::test(flavor = "multi_thread")]
async fn a_re_share_that_fails_leaves_vite_as_the_saved_list_says() {
    let (_vite, at) = vite_running();
    let t = tempfile::tempdir().unwrap();
    let (engine, root) = shared_shop(t.path(), &at);
    let again = |allow: Value| {
        let engine = engine.clone();
        async move { start(&engine, "shop", &json!({ "provider": "envkit", "subdomain": "-", "allow": allow })).await.unwrap_err().message }
    };
    let pointed = (Some(format!("https://{HOST}")), Some(at.clone()));
    assert!(again(json!(["vite"])).await.contains("subdomain"));
    assert!(engine.shares.is_sharing("shop"), "the running share goes on");
    assert_eq!(hot_files(&root), pointed, "visitors may use Vite now");
    again(json!([])).await;
    assert_eq!(hot_files(&root), (None, Some(at.clone())), "nothing forwards to Vite any more");
    // The same without built files: the share can't go on.
    again(json!(["vite"])).await;
    std::fs::remove_dir_all(root.join("public/build")).unwrap();
    change(&engine, |s| s.share_allow = vec![]);
    after_failed_start(&engine, "shop", &engine.shares.start_token("shop"), false).await;
    assert_eq!((engine.shares.is_sharing("shop"), hot_files(&root)), (false, (Some(at), None)));
}

/// One folder, two shared sites: it goes back to Vite with the second share, not with the first.
#[tokio::test(flavor = "multi_thread")]
async fn share_vite_waits_for_the_last_share_of_a_folder() {
    let (_vite, at) = vite_running();
    let t = tempfile::tempdir().unwrap();
    let (engine, root) = shared_shop(t.path(), &at);
    let twin = crate::settings::config::Site { name: "twin".into(), ..shop(&engine) };
    let added = twin.clone();
    engine.config.update(|c| {
        c.sites.push(added);
        Ok(())
    }).unwrap();
    engine.shares.test_live("twin", "cloudflare", "a-b.trycloudflare.com");
    engine.vite_enter(&twin, "a-b.trycloudflare.com").unwrap();
    stop(&engine, Some("shop")).await;
    assert_eq!(hot_files(&root), (None, Some(at.clone())), "the twin's visitors keep the built files");
    // The first one had it on its own address: that one is dead for the second.
    change(&engine, |s| s.share_allow = vec!["vite".into()]);
    engine.shares.test_live("shop", "envkit", HOST);
    assert_eq!(engine.vite_enter(&shop(&engine), HOST), Ok(crate::sharing::share_vite::Entered::Pointed));
    stop(&engine, Some("shop")).await;
    assert_eq!(hot_files(&root), (None, Some(at.clone())));
    stop(&engine, Some("twin")).await;
    assert_eq!(hot_files(&root), (Some(at), None));
}

/// Another program (a virus scanner) has the file open for a moment.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn share_vite_waits_for_a_file_that_is_held() {
    use std::os::windows::fs::OpenOptionsExt;
    let open = |f: std::path::PathBuf| std::fs::OpenOptions::new().read(true).share_mode(0).open(f).unwrap();
    let hold = |f: std::path::PathBuf, ms: u64| {
        let held = open(f);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            drop(held);
        })
    };
    let (_vite, at) = vite_running();
    let t = tempfile::tempdir().unwrap();
    let (engine, root) = shared_shop(t.path(), &at);
    // At the end of the share, for longer than its tries: handed back a little later.
    let h = hold(root.join("public").join(crate::sharing::share_vite::PARKED), 2600);
    stop(&engine, Some("shop")).await;
    until("Vite's address is back", || hot_files(&root) == (Some(at.clone()), None)).await;
    h.join().unwrap();
    // At its start.
    let h = hold(root.join("public/hot"), 100);
    share_again(&engine);
    assert_eq!(hot_files(&root), (None, Some(at.clone())));
    h.join().unwrap();
    stop(&engine, Some("shop")).await;
    // For good: said in words, and nothing changed.
    let held = open(root.join("public/hot"));
    let e = engine.vite_enter(&shop(&engine), HOST).unwrap_err().to_string();
    assert!(e.starts_with("EnvKit couldn't change ") && e.contains("no other program holds the file") && crate::app::error_report::is_benign(&e), "{e}");
    drop(held);
    assert_eq!(hot_files(&root), (Some(at), None));
}

/// Shared again while the old tunnel is dying: the old one gives up after the new start has
/// taken Vite over. The new start keeps it, and what the old share leaves is cleaned up only if
/// that start fails.
#[tokio::test(flavor = "multi_thread")]
async fn a_tunnel_that_gives_up_during_a_re_share_leaves_vite_to_the_new_start() {
    let (_vite, at) = vite_running();
    let t = tempfile::tempdir().unwrap();
    let (engine, root) = shared_shop(t.path(), &at);
    let entry = || resume::Entry::of("shop", "envkit", &json!({ "subdomain": "shop-demo" }), &json!({}), None);
    resume::remember(engine.data.root(), entry());
    let token = engine.shares.start_token("shop");
    let starting = engine.shares.starting("shop");
    engine.vite_enter(&shop(&engine), HOST).unwrap();
    engine.shares.test_set_status("shop", "stopped");
    on_ended_job(&engine, "shop", None)().await;
    assert_eq!(hot_files(&root), (None, Some(at.clone())), "the new start's visitors get no Vite address");
    assert_eq!(resume::read(engine.data.root()).len(), 1);
    // The new start is watching still.
    put(&root, "public/hot", &at);
    until("a Vite started again is parked", || hot_files(&root) == (None, Some(at.clone()))).await;
    // It fails: nothing is shared any more.
    drop(starting);
    after_failed_start(&engine, "shop", &token, false).await;
    assert_eq!(hot_files(&root), (Some(at.clone()), None));
    // Without a start in flight the end cleans up itself.
    share_again(&engine);
    engine.shares.test_set_status("shop", "stopped");
    on_ended_job(&engine, "shop", None)().await;
    assert_eq!(hot_files(&root), (Some(at), None));
    assert!(resume::read(engine.data.root()).is_empty());
}

/// "Build and share" with the app in `core/`: the button runs the command it shows, where that
/// package.json is, and the share is not refused again.
#[tokio::test(flavor = "multi_thread")]
async fn share_vite_of_an_app_in_core_is_built_there() {
    if !crate::base::process::std_command(if cfg!(windows) { "npm.cmd" } else { "npm" }).arg("-v").output().is_ok_and(|o| o.status.success()) {
        crate::test_tools::skip("no npm on PATH");
        return;
    }
    let (_vite, at) = vite_running();
    let t = tempfile::tempdir().unwrap();
    let (engine, root) = engine_with_shop(t.path());
    let core = root.join("core");
    std::fs::remove_file(root.join("artisan")).unwrap();
    put(&core, "artisan", "");
    put(&core, "bootstrap/app.php", "<?php");
    put(&core, "public/hot", &at);
    put(&root, "index.php", "<?php require __DIR__.'/core/bootstrap/app.php';");
    // Tools at the root only: no build script there.
    put(&root, "package.json", r#"{"scripts":{"lint":"node -v"}}"#);
    put(&root, "node_modules/.keep", "");
    put(&core, "package.json", r#"{"scripts":{"build":"node build.js"}}"#);
    put(&core, "node_modules/.keep", "");
    put(&core, "build.js", &format!("const fs = require('fs'); fs.mkdirSync('public/build', {{ recursive: true }}); fs.writeFileSync('public/build/manifest.json', '{MANIFEST}');"));
    let refused = || crate::sharing::share_vite::needs_build(&shop(&engine)).is_some();
    let check = call(&engine, "share.check", json!({ "name": "shop" })).await.unwrap();
    assert_eq!((refused(), &check["vite"]["buildCommand"]), (true, &json!("npm run build")));
    let built = engine.build_site("shop").await.unwrap();
    assert_eq!(built["state"], "built", "{built}");
    assert!(core.join("public/build/manifest.json").is_file(), "it says built and built nothing");
    assert!(!refused());
}
