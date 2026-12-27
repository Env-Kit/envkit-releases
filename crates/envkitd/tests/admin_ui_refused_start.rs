//! A web UI start the supervisor refuses reaches the toggle that asked for it.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use envkit_core::DataDir;

#[allow(dead_code)]
#[path = "../../envkit-core/src/test_tools.rs"]
mod test_tools;

/// "pgAdmin failed to start: stopped": a refused start
/// was only logged, and the unit's status has no reason. mongo-express goes the same way and needs
/// no program that runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_start_is_returned_with_its_reason() {
    let tmp = tempfile::tempdir().unwrap();
    let data = DataDir::new(tmp.path().join("data"));
    data.ensure().unwrap();
    std::fs::write(data.root().join("config.toml"), "[general]\ntld = \"test\"\nmanage_hosts = false\n\n[services.mongoExpress]\nenabled = true\nport = 18291\nhostname = \"mongo.test\"\n").unwrap();
    let dir = envkit_core::services::admin_ui::mongo_express_dir(&data);
    std::fs::create_dir_all(dir.join("node_modules/mongodb")).unwrap();
    std::fs::create_dir_all(dir.join("build/css")).unwrap();
    std::fs::write(dir.join("app.js"), "").unwrap();
    std::fs::write(dir.join("build/css/bootstrap.min.css"), "").unwrap();
    if envkit_core::services::node_runtime::bin_dir(&data).is_none() {
        test_tools::skip("no Node on PATH");
        return;
    }
    let engine = envkit_core::Engine::open(data, envkit_platform::shared(), Default::default()).unwrap();
    engine.supervisor.shutdown(Duration::from_secs(5)).await;
    let refused = engine.sync_admin_uis().await;
    assert_eq!(refused, [("mongo-express", "mongo-express was not started: EnvKit is quitting.".to_string())]);
}
