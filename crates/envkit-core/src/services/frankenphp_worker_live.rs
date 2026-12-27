//! FrankenPHP with worker mode: one app that can't boot never takes the other sites down.

use std::path::Path;

use crate::settings::config::Site;
use crate::engine::Engine;
use crate::services::supervisor::State;
use crate::test_live as live;

const LOOP: &str = "<?php $n = 0; while (frankenphp_handle_request(function () use (&$n) { $n++; echo \"worker $n\"; })) {}";
const THROWS: &str = "<?php throw new RuntimeException('no \"key\" here');";

fn site(tmp: &Path, name: &str, worker: Option<&str>) -> Site {
    let root = tmp.join("projects").join(name);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("index.php"), "<?php echo 'classic';").unwrap();
    if let Some(w) = worker {
        std::fs::write(root.join("worker.php"), w).unwrap();
    }
    let mode = worker.map(|_| serde_json::json!({ "enabled": true, "file": "worker.php" }));
    Site { name: name.into(), root, frankenphp_worker: mode, ..Default::default() }
}

fn page(port: u16, name: &str) -> String {
    let answer = live::get(port, &format!("{name}.test"), "/");
    let body = live::body(&answer).split(' ').next().unwrap_or_default().to_string();
    format!("{name} {} {body}", answer.split(' ').nth(1).unwrap_or("no answer"))
}

fn pages<const N: usize>(port: u16, names: [&str; N]) -> [String; N] {
    names.map(|n| page(port, n))
}

fn error(e: &Engine, name: &str) -> String {
    let d = crate::sites::site_detail::detail_extra(e, name).unwrap();
    assert_eq!(d["frankenphpWorkerActive"], d["frankenphpWorkerError"].is_null(), "{d}");
    d["frankenphpWorkerError"].as_str().unwrap_or_default().to_string()
}

fn engine(tmp: &Path, sites: Vec<Site>) -> Option<(std::sync::Arc<Engine>, u16)> {
    let [program] = crate::test_tools::servers(["frankenphp"])?;
    let e = crate::test_engine::engine(tmp);
    live::install(&e, "frankenphp", "1.13.0", &program);
    let port = live::use_server(&e, "frankenphp", |c| c.sites.extend(sites));
    Some((e, port))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_does_not_boot_leaves_the_other_sites_running() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let sites = vec![site(t, "good", Some(LOOP)), site(t, "plain", None), site(t, "bad", Some(THROWS)), site(t, "noloop", Some("<?php echo 'hello';"))];
    let bad = sites[2].root.join("worker.php");
    let Some((e, port)) = engine(t, sites) else { return };
    let all = ["good", "plain", "bad", "noloop"];

    // Start: both are out, with their reasons.
    e.supervisor.start_up("frankenphp").await.unwrap();
    assert_eq!(pages(port, all), ["good 200 worker", "plain 200 classic", "bad 200 classic", "noloop 200 classic"]);
    let why = error(&e, "bad");
    assert!(why.contains("Uncaught RuntimeException: no \"key\" here in ") && why.contains("restart FrankenPHP"), "{why}");
    let why = error(&e, "noloop");
    assert!(why.contains("worker.php ended without calling frankenphp_handle_request()") && !why.contains("RuntimeException"), "{why}");
    assert_eq!(error(&e, "good"), "");

    // Restart tries it again.
    std::fs::write(&bad, LOOP).unwrap();
    e.supervisor.restart_up("frankenphp").await.unwrap();
    assert_eq!(pages(port, all), ["good 200 worker", "plain 200 classic", "bad 200 worker", "noloop 200 classic"]);
    assert_eq!(error(&e, "bad"), "");

    // Broken while it runs, then any change that reloads. It is told once.
    std::fs::write(&bad, THROWS).unwrap();
    let mut events = e.supervisor.subscribe();
    e.config.update(|c| { c.sites.push(site(t, "new", None)); Ok(()) }).unwrap();
    e.apply_and_reload(|| {}).await.unwrap();
    assert_eq!(pages(port, ["good", "plain", "bad", "new"]), ["good 200 worker", "plain 200 classic", "bad 200 classic", "new 200 classic"]);
    assert!(error(&e, "bad").contains("RuntimeException"));
    assert_eq!(warnings(&mut events), 1);

    // Saving its worker settings tries it again, and says why it isn't on.
    let save = |num: f64| crate::services::frankenphp_worker::Patch { enabled: Some(true), file: None, num: Some(Some(num)) };
    let refused = e.set_site_frankenphp_worker("bad", save(3.0)).await.unwrap_err();
    assert!(refused.contains("RuntimeException"), "{refused}");
    assert_eq!(pages(port, ["good", "bad"]), ["good 200 worker", "bad 200 classic"]);
    std::fs::write(&bad, LOOP).unwrap();
    e.set_site_frankenphp_worker("bad", save(4.0)).await.unwrap();
    assert_eq!(pages(port, ["good", "bad"]), ["good 200 worker", "bad 200 worker"]);
    assert_eq!(error(&e, "bad"), "");
    live::stop(&e, &["frankenphp"]).await;
}

/// How many times the user was told since `events` was taken.
fn warnings(events: &mut tokio::sync::broadcast::Receiver<crate::services::supervisor::Event>) -> usize {
    std::iter::from_fn(|| events.try_recv().ok()).filter(|ev| matches!(ev, crate::services::supervisor::Event::Warning(w) if w["source"] == "frankenphp-worker")).count()
}

/// It ran, ended, and runs again.
fn started_again(e: &Engine) -> bool {
    let st = e.supervisor.status("frankenphp").unwrap();
    st.restarts > 0 && st.state == State::Running
}

/// An app that needs seconds to fail (a database that doesn't answer). FrankenPHP either answers
/// first and gives up long after its start was called good, or answers only when it is out.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_fails_late_is_taken_out_too() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let slow = "<?php sleep(40); throw new RuntimeException('no database');";
    let Some((e, port)) = engine(t, vec![site(t, "slow", Some(slow)), site(t, "plain", None)]) else { return };
    let mut events = e.supervisor.subscribe();
    e.supervisor.start_up("frankenphp").await.unwrap();
    let later = u32::from(error(&e, "slow").is_empty());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while later == 1 && !started_again(&e) {
        assert!(std::time::Instant::now() < until, "{:?}", e.supervisor.status("frankenphp"));
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert_eq!(pages(port, ["slow", "plain"]), ["slow 200 classic", "plain 200 classic"]);
    assert!(error(&e, "slow").contains("no database"));
    assert_eq!((warnings(&mut events), e.supervisor.status("frankenphp").unwrap().restarts), (1, later), "the first exit was enough");
    live::stop(&e, &["frankenphp"]).await;
}

/// The same at a reload, whose program gives up waiting before the worker does.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_fails_late_at_a_reload_leaves_the_other_sites_running() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let Some((e, port)) = engine(t, vec![site(t, "slow", Some(LOOP)), site(t, "plain", None)]) else { return };
    e.supervisor.start_up("frankenphp").await.unwrap();
    assert_eq!(pages(port, ["slow", "plain"]), ["slow 200 worker", "plain 200 classic"]);
    std::fs::write(t.join("projects/slow/worker.php"), "<?php sleep(40); throw new RuntimeException('no database');").unwrap();
    e.config.update(|c| { c.sites.push(site(t, "new", None)); Ok(()) }).unwrap();
    e.apply_and_reload(|| {}).await.unwrap();
    // It is told when the sites are back, not while FrankenPHP tries the same worker once more.
    assert_eq!(pages(port, ["slow", "plain", "new"]), ["slow 200 classic", "plain 200 classic", "new 200 classic"]);
    assert!(error(&e, "slow").contains("no database"));
    assert_eq!(e.supervisor.status("frankenphp").unwrap().restarts, 0, "it never crashed");
    live::stop(&e, &["frankenphp"]).await;
}

/// A worker that needs longer than the reload's program waits, but boots: nothing is restarted.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_boots_late_at_a_reload_is_waited_for() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let Some((e, port)) = engine(t, vec![site(t, "slow", Some(LOOP))]) else { return };
    e.supervisor.start_up("frankenphp").await.unwrap();
    let pid = e.supervisor.status("frankenphp").unwrap().pid;
    std::fs::write(t.join("projects/slow/worker.php"), LOOP.replace("<?php", "<?php sleep(35);")).unwrap();
    e.config.update(|c| { c.sites.push(site(t, "new", None)); Ok(()) }).unwrap();
    e.apply_and_reload(|| {}).await.unwrap();
    assert_eq!(pages(port, ["slow", "new"]), ["slow 200 worker", "new 200 classic"]);
    assert_eq!(e.supervisor.status("frankenphp").unwrap().pid, pid, "the same FrankenPHP");
    assert_eq!(error(&e, "slow"), "");
    live::stop(&e, &["frankenphp"]).await;
}

/// Stopped by the user while a reload waits for a slow worker, or while FrankenPHP starts again
/// after that wait (110 s): it stays stopped, and a rollback doesn't bring it back either.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_during_a_slow_reload_is_kept() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    for after in [5, 35, 110] {
        let Some((e, _)) = engine(&t.join(after.to_string()), vec![site(t, "slow", Some(LOOP))]) else { return };
        e.supervisor.start_up("frankenphp").await.unwrap();
        std::fs::write(t.join("projects/slow/worker.php"), "<?php sleep(300);").unwrap();
        e.config.update(|c| { c.sites.push(site(t, "new", None)); Ok(()) }).unwrap();
        let stop = async {
            tokio::time::sleep(std::time::Duration::from_secs(after)).await;
            let state = e.supervisor.status("frankenphp").unwrap().state;
            assert_eq!(state, if after < 100 { State::Running } else { State::Starting }, "after {after} s");
            e.supervisor.stop("frankenphp").await.unwrap();
        };
        let (told, ()) = tokio::join!(e.apply_and_reload(|| {}), stop);
        assert_eq!((told, e.supervisor.status("frankenphp").unwrap().state), (Ok(()), State::Stopped), "after {after} s");
        e.restore_web_servers(&["frankenphp"]).await;
        assert_eq!(e.supervisor.status("frankenphp").unwrap().state, State::Stopped, "after {after} s and a rollback");
    }
}

/// Restarted by the user while a reload waits for a slow worker: that start has the new files
/// already, so the reload leaves it alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_during_a_slow_reload_is_left_alone() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let Some((e, port)) = engine(t, vec![site(t, "slow", Some(LOOP))]) else { return };
    e.supervisor.start_up("frankenphp").await.unwrap();
    std::fs::write(t.join("projects/slow/worker.php"), LOOP.replace("<?php", "<?php sleep(45);")).unwrap();
    e.config.update(|c| { c.sites.push(site(t, "new", None)); Ok(()) }).unwrap();
    let restart = async {
        tokio::time::sleep(std::time::Duration::from_secs(35)).await;
        e.supervisor.restart("frankenphp").await.unwrap()
    };
    let (told, restarted) = tokio::join!(e.apply_and_reload(|| {}), restart);
    assert_eq!((told, restarted.state, restarted.reason), (Ok(()), State::Running, None));
    assert_eq!(e.supervisor.status("frankenphp").unwrap().pid, restarted.pid, "started once");
    // FrankenPHP may answer 503 while the worker still boots.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while page(port, "slow").contains(" 503 ") && std::time::Instant::now() < until {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert_eq!(pages(port, ["slow", "new"]), ["slow 200 worker", "new 200 classic"]);
    live::stop(&e, &["frankenphp"]).await;
}

/// A worker in a Custom config vhost is the user's own file: EnvKit takes nothing out for it, but
/// a server that lost its config must not be called running.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_answers_only_500_is_never_called_running() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let Some((e, port)) = engine(t, vec![site(t, "good", Some(LOOP)), site(t, "plain", None)]) else { return };
    let own = t.join("own.php");
    std::fs::write(&own, LOOP).unwrap();
    let custom = crate::services::caddy::custom_dir(&e.data, crate::services::caddy::Engine::FrankenPhp);
    std::fs::create_dir_all(&custom).unwrap();
    let file = own.to_string_lossy().replace('\\', "/");
    let block = format!("http://own.test:{port} {{\n\tphp_server {{\n\t\tworker {{\n\t\t\tfile \"{file}\"\n\t\t\tnum 1\n\t\t\tmatch *\n\t\t}}\n\t}}\n}}\n");
    std::fs::write(custom.join("own.caddy"), block).unwrap();
    e.supervisor.start_up("frankenphp").await.unwrap();
    assert_eq!(pages(port, ["good", "plain", "own"]), ["good 200 worker", "plain 200 classic", "own 200 worker"]);

    std::fs::write(&own, THROWS).unwrap();
    let why = e.apply_and_reload(|| {}).await.unwrap_err();
    let st = e.supervisor.status("frankenphp").unwrap();
    assert_eq!(st.state, State::Failed, "{st:?}: {why}");
    assert!(st.reason.as_ref().is_some_and(|r| r.contains("own.php")), "{st:?}");
    assert_eq!(error(&e, "good"), "", "not the site's fault");

    std::fs::write(&own, LOOP).unwrap();
    e.supervisor.start_up("frankenphp").await.unwrap();
    assert_eq!(pages(port, ["good", "own"]), ["good 200 worker", "own 200 worker"]);
    live::stop(&e, &["frankenphp"]).await;
}

/// A stand-in for symfony/var-dumper, all of it in the file EnvKit's prepend loads.
const DUMPER: &str = r#"<?php
namespace Symfony\Component\VarDumper { class VarDumper {
    private static $handler;
    static function dump($v, $l = null) { return self::$handler ? (self::$handler)($v, $l) : print('STOCK'); }
    static function setHandler($h) { if (!isset($_SERVER['VAR_DUMPER_FORMAT'])) self::$handler = $h; }
} }
namespace Symfony\Component\VarDumper\Cloner { class VarCloner { function cloneVar($v) { return $v; } } }
namespace Symfony\Component\VarDumper\Dumper {
    class CliDumper { function __construct($a = null, $b = null, $c = 0) {} function setColors($c) {} function dump($d, $r) { return json_encode($d); } }
    class HtmlDumper { function setDisplayOptions($o) {} function dump($d, $r) { return json_encode($d); } }
}
namespace { function dump($v) { \Symfony\Component\VarDumper\VarDumper::dump($v); } }
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_dump_in_a_worker_arrives_with_its_request() {
    let _one = live::ONE_AT_A_TIME.lock().await;
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path();
    let app = "<?php require_once __DIR__ . '/vendor/symfony/var-dumper/VarDumper.php'; while (frankenphp_handle_request(function () { \
        echo 'before '; dump('one'); dump('two'); if ($_SERVER['REQUEST_URI'] === '/dd') exit; echo 'after'; })) {}";
    let mut app = site(t, "app", Some(app));
    app.frankenphp_worker = Some(serde_json::json!({ "enabled": true, "file": "worker.php", "num": 1 }));
    app.dumps = true;
    let dumper = app.root.join("vendor/symfony/var-dumper/VarDumper.php");
    std::fs::create_dir_all(dumper.parent().unwrap()).unwrap();
    std::fs::write(dumper, DUMPER).unwrap();
    let Some((e, port)) = engine(t, vec![app]) else { return };
    let mut events = e.supervisor.subscribe();
    e.supervisor.start_up("frankenphp").await.unwrap();
    // The dumps of one request, as (text, request, request id).
    let mut ask = async |target: &str, page: &str| {
        assert_eq!(live::body(&live::get(port, "app.test", target)), page, "{target}");
        let mut got = vec![];
        while got.len() < 2 {
            let ev = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv()).await.unwrap_or_else(|_| panic!("{target}: only {got:?}")).unwrap();
            if let crate::services::supervisor::Event::DebugEvent(d) = ev {
                got.push([&d["data"]["text"], &d["request"], &d["requestId"]].map(|v| v.as_str().unwrap_or_default().to_string()));
            }
        }
        let id = got[0][2].clone();
        let row = |text: &str| [text.to_string(), format!("GET {target}"), id.clone()];
        assert_eq!(got, [row("\"one\""), row("\"two\"")]);
        id
    };
    let ids = [ask("/a", "before after").await, ask("/a", "before after").await, ask("/dd", "before ").await, ask("/b?x=1", "before after").await];
    let mut different = ids.to_vec();
    different.sort();
    different.dedup();
    assert_eq!(different.len(), 4, "{ids:?}");
    live::stop(&e, &["frankenphp"]).await;
}
