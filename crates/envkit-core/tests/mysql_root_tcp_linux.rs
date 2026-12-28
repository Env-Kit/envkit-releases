//! A MariaDB data folder without root@127.0.0.1 on Linux, where EnvKit's own login goes through the
//! socket and works while an app's (TCP) is refused with ERROR 1130. With the distribution's real
//! server; without one installed the test says so and does nothing.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::{Child, Command, Stdio};

use envkit_core::base::process::{output_within, SetupError};
use envkit_core::databases::root_tcp;
use envkit_core::settings::config::Ports;
use envkit_core::DataDir;

const LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run(program: &str, arg: &str) -> Result<std::process::Output, SetupError> {
    let mut cmd = Command::new(program);
    cmd.arg(arg);
    output_within(cmd, LIMIT)
}

fn client(args: &[&str], password: Option<&str>, sql: &str) -> Result<String, String> {
    let mut cmd = Command::new("mariadb");
    cmd.args(["--no-defaults", "-u", "root", "-N", "-B"]).args(args).args(["-e", sql]).env_remove("MYSQL_PWD");
    if let Some(pw) = password {
        cmd.env("MYSQL_PWD", pw);
    }
    let out = output_within(cmd, LIMIT).unwrap();
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()) } else { Err(String::from_utf8_lossy(&out.stderr).into_owned()) }
}

fn server(dir: &Path, socket: &Path, port: u16) -> Server {
    let user = String::from_utf8(run("id", "-un").unwrap().stdout).unwrap();
    let own = [format!("--user={}", user.trim()), format!("--datadir={}", dir.display())];
    let mut install = Command::new("mariadb-install-db");
    install.arg("--no-defaults").args(&own).args(["--auth-root-authentication-method=normal", "--skip-test-db", "--skip-name-resolve"]);
    let made = output_within(install, LIMIT).unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let child = Command::new("mariadbd")
        .arg("--no-defaults")
        .args(&own)
        .args([format!("--socket={}", socket.display()), format!("--port={port}"), "--bind-address=127.0.0.1".into(), "--skip-name-resolve".into()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Server(child)
}

#[test]
fn the_account_an_app_logs_in_with_is_added_through_the_socket() {
    if ["mariadbd", "mariadb-install-db", "mariadb"].iter().any(|p| match run(p, "--version") {
        Err(SetupError::Spawn(e)) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => panic!("{p} --version: {e:?}"),
        Ok(_) => false,
    }) {
        eprintln!("skipped: no MariaDB on this system");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let data = DataDir::new(tmp.path());
    std::fs::create_dir_all(data.run()).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let ports = Ports { mysql: port, ..Ports::default() };
    let socket = data.run().join("mysqld.sock");
    let _server = server(&tmp.path().join("db"), &socket, port);
    let (by_socket, port) = (format!("--socket={}", socket.display()), port.to_string());
    let tcp = ["--protocol=TCP", "-h", "127.0.0.1", "-P", port.as_str()];
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while client(&[&by_socket], None, "SELECT 1").is_err() {
        assert!(std::time::Instant::now() < until, "MariaDB did not start");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let drop_tcp = "DROP USER 'root'@'127.0.0.1', 'root'@'::1'";

    // A login that works is left alone.
    root_tcp::ensure(&data, &ports).unwrap();

    client(&[&by_socket], None, drop_tcp).unwrap();
    assert!(client(&tcp, None, "SELECT 1").unwrap_err().contains("1130"));
    root_tcp::ensure(&data, &ports).unwrap();
    assert_eq!(client(&tcp, None, "SELECT CURRENT_USER()").unwrap(), "root@127.0.0.1");
    client(&tcp, None, "CREATE DATABASE made_by_an_app").unwrap();

    // A right root@localhost doesn't have is not given to the copy.
    client(&[&by_socket], None, &format!("{drop_tcp}; REVOKE FILE ON *.* FROM 'root'@'localhost'")).unwrap();
    root_tcp::ensure(&data, &ports).unwrap();
    let rights = "SELECT PRIVILEGE_TYPE FROM information_schema.USER_PRIVILEGES WHERE GRANTEE LIKE '%root%@%127.0.0.1%' AND PRIVILEGE_TYPE IN ('FILE', 'DROP')";
    assert_eq!(client(&tcp, None, rights).unwrap(), "DROP");

    // A restricted root@localhost gets no unrestricted copy.
    client(&[&by_socket], None, &format!("{drop_tcp}; ALTER USER 'root'@'localhost' WITH MAX_QUERIES_PER_HOUR 100000")).unwrap();
    root_tcp::ensure(&data, &ports).unwrap_err();
    assert!(client(&tcp, None, "SELECT 1").unwrap_err().contains("1130"), "no account");
    client(&[&by_socket], None, "ALTER USER 'root'@'localhost' WITH MAX_QUERIES_PER_HOUR 0").unwrap();
    client(&[&by_socket], None, "SET GLOBAL default_password_lifetime = 90").unwrap();
    root_tcp::ensure(&data, &ports).unwrap_err();
    client(&[&by_socket], None, "SET GLOBAL default_password_lifetime = 0").unwrap();
    root_tcp::ensure(&data, &ports).unwrap();

    // Root without full rights on localhost: nothing is added, and the user gets the steps.
    client(&[&by_socket], None, &format!("{drop_tcp}; REVOKE GRANT OPTION ON *.* FROM 'root'@'localhost'")).unwrap();
    let e = root_tcp::ensure(&data, &ports).unwrap_err();
    assert!(e.contains("CREATE USER 'root'@'127.0.0.1'") && e.contains("1130"), "{e}");
    assert!(client(&tcp, None, "SELECT 1").unwrap_err().contains("1130"), "still no account");
}
