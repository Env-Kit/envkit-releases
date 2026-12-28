//! An engine for unit tests, on a temp folder of its own.

use std::path::Path;
use std::sync::Arc;

use crate::engine::Engine;
use crate::DataDir;

/// An engine on `<tmp>/data` with `<tmp>/projects`, no hosts file, no DNS, no installed service.
pub(crate) fn engine(tmp: &Path) -> Arc<Engine> {
    let data = DataDir::new(tmp.join("data"));
    data.ensure().unwrap();
    let projects = tmp.join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(data.config_file(), format!("[general]\ntld = \"test\"\nmanage_hosts = false\ndns_resolver = \"off\"\nprojects_dir = '{}'\n", projects.display())).unwrap();
    // A stand-in that is a real program (Node) can take longer than a user's 15 s on a busy CI computer.
    let tuning = crate::services::supervisor::Tuning { ready_timeout: std::time::Duration::from_secs(90), ..Default::default() };
    Engine::open(data, envkit_platform::shared(), tuning).unwrap()
}

/// An empty file that counts as a program: macOS and Linux ask for the x bit.
pub(crate) fn program_file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// PHP `version` as empty programs, where EnvKit's download for this system has them. Returns its
/// folder. (Linux runs the distribution's PHP whatever is here.)
pub(crate) fn install_php(data: &DataDir, version: &str) -> std::path::PathBuf {
    let dir = crate::services::installer::install_dir(data, "php", version);
    for rel in if cfg!(windows) { ["php.exe", "php-cgi.exe"] } else { ["bin/php", "bin/php-fpm"] } {
        program_file(&dir.join(rel));
    }
    dir
}

/// Puts a program that listens and does nothing else in the place of the service `id`, stopped.
pub(crate) async fn stand_in(e: &Engine, tmp: &Path, id: &str) {
    stand_in_after(e, tmp, id, 0).await
}

/// [`stand_in`] that listens only `ms` after its start.
pub(crate) async fn stand_in_after(e: &Engine, tmp: &Path, id: &str, ms: u32) {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (unit, dir) = (id.to_string(), tmp.to_path_buf());
    let _ = e.supervisor.remove(id).await;
    let prepare = move || {
        Ok(crate::settings::manifest::LaunchSpec {
            id: unit.clone(),
            program: std::env::current_exe().unwrap(),
            args: crate::services::supervisor::fake::args(&format!("slow:{port}:{ms}")),
            env: Default::default(),
            ready_port: port,
            ports: vec![port],
            stop_signal: envkit_platform::Signal::Kill,
            stop_timeout: std::time::Duration::from_secs(5),
            log_file: dir.join(format!("{unit}.log")),
            pid_file: dir.join(format!("{unit}.pid")),
            cwd: None,
            signal_args: Default::default(),
            restricted: false,
            ready_postgres: false,
            ready_wait: Default::default(),
            restart: Default::default(),
            web_lan_access: None,
        })
    };
    assert!(e.supervisor.add(id, Arc::new(prepare)), "{id}");
}

/// The php-cgi a test runs: the one ENVKIT_TEST_PHP_CGI names (a wrong name is an error, not a
/// skip), else the one in ENVKIT_TEST_SERVERS, else the one on PATH.
#[track_caller]
pub(crate) fn php_cgi() -> Option<std::path::PathBuf> {
    if let Some(named) = std::env::var_os("ENVKIT_TEST_PHP_CGI").filter(|v| !v.is_empty()).map(std::path::PathBuf::from) {
        assert!(named.is_file(), "ENVKIT_TEST_PHP_CGI: no file at {}", named.display());
        return Some(named);
    }
    let exe = if cfg!(windows) { "php-cgi.exe" } else { "php-cgi" };
    let on_path = || std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|f| f.is_file()));
    let found = crate::test_tools::program("php", "php-cgi").or_else(on_path);
    if found.is_none() {
        crate::test_tools::skip("no php-cgi (set ENVKIT_TEST_PHP_CGI or ENVKIT_TEST_SERVERS)");
    }
    found
}

#[test]
fn only_a_real_value_makes_a_missing_program_a_failure() {
    for (value, set) in [(None, false), (Some(""), false), (Some("0"), false), (Some("1"), true)] {
        assert_eq!(crate::test_tools::is_set(value.map(Into::into)), set, "{value:?}");
    }
}

/// The ops need the daemon's stack (envkitd's RUNTIME_STACK), not a test thread's 2 MB.
pub(crate) fn deep<F: std::future::Future<Output = ()>>(f: impl FnOnce() -> F + Send + 'static) {
    let run = move || tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(16 << 20).enable_all().build().unwrap().block_on(f());
    std::thread::Builder::new().stack_size(16 << 20).spawn(run).unwrap().join().unwrap();
}
