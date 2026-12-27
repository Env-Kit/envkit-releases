//! Test helper (not packaged): a TCP listener with scriptable behaviour.
//!   envkit-testsvc <port> [--crash-after-ms N] [--exit-now] [--ignore-term] [--no-listen]
//! Named `nvm` (nvm.exe), it is a fake nvm-windows instead (see `fake_nvm`).
//! Named `cloudflared`, a fake tunnel client (see `fake_cloudflared`).
//! Named `caddy` or `frankenphp`, a fake Caddy that refuses marked Caddyfiles (see `fake_caddy`).
//!   envkit-testsvc sign-update <seed> <file> <version>  prints {"pubkey", "signature"}: a test
//!   release signed as `tauri signer sign --app-version` does (envkit_core::app::updates::test_signer),
//!   for the UI plans' fake update feeds.
//! With a `testsvc-mode` file next to it, it stands in for a service's own binary, started with
//! that service's arguments (see `planted`).
//! Started with `/UPDATE` among its arguments (as tauri-plugin-updater starts an NSIS installer:
//! `/P /R /UPDATE /ARGS …`), it plays that installer for the real-install test: it appends
//! its arguments to the file named by ENVKIT_FAKE_INSTALLER_MARK and exits.
#![allow(clippy::unwrap_used, clippy::expect_used)] // test code: a panic is a failed test

use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

/// Copied to `<NVM_HOME>/nvm.exe` it plays nvm-windows: versions are `v<x.y.z>` folders with a
/// node.exe under NVM_HOME, `use` points the NVM_SYMLINK link (a junction on Windows) at one.
/// A `keep` file in a version folder makes `uninstall` exit 0 without removing it.
fn fake_nvm(args: &[String]) -> ! {
    let home = std::path::PathBuf::from(std::env::var("NVM_HOME").expect("NVM_HOME"));
    let v = args.get(1).map(|v| v.trim_start_matches('v').to_string()).unwrap_or_default();
    let dir = home.join(format!("v{v}"));
    match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
        (Some("list"), Some("available")) => {
            println!("|   CURRENT    |     LTS      |  OLD STABLE  | OLD UNSTABLE |");
            println!("|--------------|--------------|--------------|--------------|");
            println!("|    25.1.0    |   24.11.1    |   0.12.18    |   0.11.16    |");
            println!("|    25.0.0    |   22.21.1    |   0.12.17    |   0.11.15    |");
        }
        (Some("install"), Some(_)) if v.split('.').count() == 3 => {
            println!("Downloading node.js version {v} (64-bit)...");
            eprintln!("Extracting node and npm...");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("node.exe"), "").unwrap();
            println!("Installation complete. If you want to use this version, type\n\nnvm use {v}");
        }
        (Some("install"), _) => {
            eprintln!("Version {v} is not available.");
            std::process::exit(1);
        }
        (Some("use"), Some(_)) if dir.join("node.exe").exists() => {
            let link = std::path::PathBuf::from(std::env::var("NVM_SYMLINK").expect("NVM_SYMLINK"));
            let _ = std::fs::remove_dir(&link).or_else(|_| std::fs::remove_file(&link));
            #[cfg(unix)]
            std::os::unix::fs::symlink(&dir, &link).unwrap();
            #[cfg(windows)]
            {
                let ok = envkit_core::base::process::std_command("cmd").args(["/d", "/c", "mklink", "/J"]).arg(&link).arg(&dir).output().unwrap().status.success();
                assert!(ok, "mklink /J failed");
            }
            println!("Now using node v{v} (64-bit)");
        }
        (Some("use"), _) => println!("node v{v} (64-bit) is not installed."),
        (Some("uninstall"), Some(_)) => {
            println!("Uninstalling node v{v}...");
            if !dir.join("keep").exists() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            println!(" done");
        }
        _ => {
            eprintln!("fake nvm: unknown command {args:?}");
            std::process::exit(2);
        }
    }
    let _ = std::io::stdout().flush();
    std::process::exit(0)
}

/// Named go / rustc / cargo / bun / deno: prints a version line like the real tool.
fn fake_version(tool: &str, args: &[String]) -> ! {
    match (tool, args.first().map(String::as_str)) {
        ("go", Some("version")) => println!("go version go1.27.1 {}/{}", std::env::consts::OS, std::env::consts::ARCH),
        (_, Some("--version")) => println!("{tool} 1.91.0 (fake)"),
        _ => {
            eprintln!("fake {tool}: unknown command {args:?}");
            std::process::exit(2);
        }
    }
    std::process::exit(0)
}

/// Named php: a PHP CLI that runs (`-v`, the can-it-start check) and says which folder it is in
/// and what PHPRC it got, so a test can tell which version a `php` launcher ran. With a `ran` file
/// next to the version folders, each run is noted there too (`<version> <args>`), for the runs
/// whose output nobody reads, and `php-cgi -b <address>` next to it listens there.
fn fake_php(args: &[String]) -> ! {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.display().to_string())).unwrap_or_default();
    println!("fake php in {dir}");
    println!("PHPRC={}", std::env::var("PHPRC").unwrap_or_default());
    println!("args={}", args.join(" "));
    if let Some((version, ran)) = php_ran_file() {
        let mut f = std::fs::OpenOptions::new().append(true).open(ran).unwrap();
        writeln!(f, "{version} {}", args.join(" ")).unwrap();
    }
    std::process::exit(0)
}

/// The version of the PHP folder this program is in, and the `ran` file next to that folder.
fn php_ran_file() -> Option<(String, std::path::PathBuf)> {
    let me = std::env::current_exe().ok()?;
    let dir = me.parent()?;
    Some((dir.file_name()?.to_string_lossy().into_owned(), dir.with_file_name("ran"))).filter(|(_, ran)| ran.is_file())
}

fn fake_php_cgi(address: &str) -> ! {
    let _listener = TcpListener::bind(address).expect("bind");
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Named composer: `global require <pkg> …` / `global remove <pkg> …` against COMPOSER_HOME,
/// writing the launcher into vendor/bin and the version into vendor/composer/installed.json.
/// A `fail-next` file in COMPOSER_HOME makes one run fail; `hang-next` one that prints a line and
/// then nothing for an hour (a stalled download). PATH is kept in `last-path.txt`.
fn fake_composer(args: &[String]) -> ! {
    let home = std::path::PathBuf::from(std::env::var("COMPOSER_HOME").expect("COMPOSER_HOME"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("last-path.txt"), std::env::var("PATH").unwrap_or_default()).unwrap();
    if home.join("hang-next").exists() {
        std::fs::remove_file(home.join("hang-next")).unwrap();
        println!("./composer.json has been updated");
        std::fs::write(home.join("hang-pid.txt"), std::process::id().to_string()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3600));
        std::process::exit(0);
    }
    if home.join("fail-next").exists() {
        std::fs::remove_file(home.join("fail-next")).unwrap();
        println!("./composer.json has been updated");
        eprintln!("Your requirements could not be resolved to an installable set of packages.");
        std::process::exit(2);
    }
    let (action, pkg) = match (args.first().map(String::as_str), args.get(1).map(String::as_str), args.get(2)) {
        (Some("global"), Some(a @ ("require" | "remove")), Some(p)) => (a, p.as_str()),
        _ => {
            eprintln!("fake composer: unknown command {args:?}");
            std::process::exit(2);
        }
    };
    let (bin, versions): (&str, &[(&str, &str)]) = match pkg {
        "laravel/installer" => ("laravel", &[("laravel/installer", "v5.12.0")]),
        "statamic/cli" => ("statamic", &[("statamic/cli", "v3.7.1")]),
        "wp-cli/wp-cli-bundle" => ("wp", &[("wp-cli/wp-cli-bundle", "v2.11.0"), ("wp-cli/wp-cli", "v2.12.0")]),
        _ => {
            eprintln!("Could not find package {pkg}.");
            std::process::exit(1);
        }
    };
    let bin_dir = home.join("vendor").join("bin");
    let launcher = bin_dir.join(if cfg!(windows) { format!("{bin}.bat") } else { bin.to_string() });
    let installed = home.join("vendor").join("composer").join("installed.json");
    let mut packages: Vec<serde_json::Value> = std::fs::read_to_string(&installed).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v["packages"].as_array().cloned()).unwrap_or_default();
    packages.retain(|p| !versions.iter().any(|(n, _)| p["name"] == *n));
    if action == "require" {
        println!("Using version ^{} for {pkg}", versions[0].1.trim_start_matches('v'));
        std::fs::create_dir_all(&bin_dir).unwrap();
        std::fs::write(&launcher, "fake").unwrap();
        packages.extend(versions.iter().map(|(n, v)| serde_json::json!({ "name": n, "version": v })));
        eprintln!("Package operations: {} installs, 0 updates, 0 removals", versions.len());
    } else {
        println!("Removing {pkg}");
        let _ = std::fs::remove_file(&launcher);
    }
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    std::fs::write(&installed, serde_json::json!({ "packages": packages }).to_string()).unwrap();
    std::process::exit(0)
}

/// Named node (with a fake `npm-cli.js` next to it): `--version`, `<npm-cli> prefix --global`
/// and `<npm-cli> install --global <pm>@latest …`, which writes the package into the global
/// node_modules. An `eexist-once` file next to it makes one install without --force fail the
/// way npm does over a leftover corepack shim. PATH is kept in `last-path.txt` next to it.
fn fake_node(args: &[String]) -> ! {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().to_path_buf();
    let prefix = if cfg!(windows) { dir.clone() } else { dir.parent().unwrap().to_path_buf() };
    std::fs::write(dir.join("last-path.txt"), std::env::var("PATH").unwrap_or_default()).unwrap();
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    match args.first().map(String::as_str) {
        Some("--version") => println!("v22.11.0"),
        Some(cli) if cli.ends_with("npm-cli.js") && rest == ["prefix", "--global"] => println!("{}", prefix.display()),
        Some(cli) if cli.ends_with("npm-cli.js") && rest.first() == Some(&"install") => {
            let pm = rest.get(2).and_then(|p| p.strip_suffix("@latest")).unwrap_or_default();
            let marker = dir.join("eexist-once");
            if marker.exists() && !rest.contains(&"--force") {
                std::fs::remove_file(&marker).unwrap();
                eprintln!("npm error code EEXIST");
                eprintln!("npm error File exists: {}", dir.join(pm).display());
                std::process::exit(1);
            }
            let modules = if cfg!(windows) { prefix.join("node_modules") } else { prefix.join("lib").join("node_modules") };
            let (entry, version) = match pm {
                "pnpm" => ("pnpm.cjs", "10.20.0"),
                "yarn" => ("yarn.js", "1.22.22"),
                _ => {
                    eprintln!("npm error 404 Not Found - {pm}");
                    std::process::exit(1);
                }
            };
            let pkg = modules.join(pm);
            std::fs::create_dir_all(pkg.join("bin")).unwrap();
            std::fs::write(pkg.join("bin").join(entry), "").unwrap();
            std::fs::write(pkg.join("package.json"), format!("{{\"version\":\"{version}\"}}")).unwrap();
            println!("added 1 package in 1s");
        }
        _ => {
            eprintln!("fake node: unknown command {args:?}");
            std::process::exit(2);
        }
    }
    std::process::exit(0)
}

/// Copied to `<data>/tools/cloudflared/cloudflared(.exe)` it plays the share tunnel: each run
/// appends `<pid> <argv…>` to `runs.txt` next to it (plus ` env:TUNNEL_TOKEN=<t>` and
/// ` env:<name>` for any other `TUNNEL_*` variable it inherited) and stays up until it is
/// stopped. A `crash` file there makes it exit 1 at once (the supervisor's restart path). It
/// never connects anywhere.
///
/// With `--url` it plays a Cloudflare quick tunnel: it prints its random
/// `https://<words>.trycloudflare.com` inside the ASCII box real cloudflared draws, then
/// "Registered tunnel connection" (a `no-connect` file holds that line back; a `rate-limit` file
/// makes it print the 429 that trycloudflare answers and exit 1). Its URL is also written to
/// `url-<pid>.txt`, the addresses of `allowed-mail:` in its `--config` to `mail-<pid>.txt`. With such a list it says, as the real one does, that the tunnel is
/// protected (an `ignore-mail` file makes it take the list and say nothing). `--version` answers
/// with the version in a `<its name>.version` file there, else 2026.12.2, and is not recorded. Every run prints "Registered tunnel connection" once it is up.
fn fake_cloudflared(args: &[String]) -> ! {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).expect("exe dir");
    if args == ["--version"] {
        let name = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().replace(".exe", ""))).unwrap_or_default();
        let v = std::fs::read_to_string(dir.join(format!("{name}.version"))).unwrap_or_else(|_| "2026.12.2".into());
        println!("cloudflared version {} (built fake)", v.trim());
        std::process::exit(0);
    }
    let pid = std::process::id();
    let mut line = format!("{pid} {}", args.join(" "));
    let mut env: Vec<(String, String)> = std::env::vars().filter(|(k, _)| k.to_uppercase().starts_with("TUNNEL_")).collect();
    env.sort();
    for (k, v) in env {
        if k == "TUNNEL_TOKEN" {
            line.push_str(&format!(" env:TUNNEL_TOKEN={v}"));
        } else {
            line.push_str(&format!(" env:{k}"));
        }
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("runs.txt")).expect("runs.txt");
    writeln!(f, "{line}").expect("record");
    drop(f);
    eprintln!("INF Starting tunnel (fake cloudflared)");
    if dir.join("crash").exists() {
        eprintln!("ERR fake cloudflared: crashing on purpose");
        std::process::exit(1);
    }
    if args.iter().any(|a| a == "--url") {
        eprintln!("INF Requesting new quick Tunnel on trycloudflare.com...");
        if dir.join("rate-limit").exists() {
            eprintln!("ERR Error unmarshaling QuickTunnel response: error=\"invalid character 'e' looking for beginning of value\" status_code=\"429 Too Many Requests\"");
            eprintln!("failed to unmarshal quick Tunnel: invalid character 'e' looking for beginning of value");
            std::process::exit(1);
        }
        let url = format!("https://fake-words-{pid}.trycloudflare.com");
        std::fs::write(dir.join(format!("url-{pid}.txt")), &url).expect("url file");
        eprintln!("INF +--------------------------------------------------------------------------------------------+");
        let config = args.iter().position(|a| a == "--config").and_then(|i| std::fs::read_to_string(args.get(i + 1)?).ok()).unwrap_or_default();
        let mail: Vec<&str> = config.split_once("\nallowed-mail:\n").map(|(_, list)| list.lines().filter_map(|l| l.strip_prefix("  - \"")?.strip_suffix('"')).collect()).unwrap_or_default();
        std::fs::write(dir.join(format!("mail-{pid}.txt")), mail.join(",")).expect("mail file");
        let protected = !mail.is_empty() && !dir.join("ignore-mail").exists();
        let what = if protected { "protected quick" } else { "quick" };
        eprintln!("INF |  Your {what} Tunnel has been created! Visit it at (it may take some time to be reachable):  |");
        eprintln!("INF |  {url}  |");
        eprintln!("INF +--------------------------------------------------------------------------------------------+");
    }
    if !dir.join("no-connect").exists() {
        std::thread::sleep(Duration::from_millis(300));
        eprintln!("INF Registered tunnel connection connIndex=0 connection=fake event=0 ip=127.0.0.1 location=fake protocol=quic");
    }
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// Planted as a service's binary (`<install>/mercure(.exe)`, `redis-server.exe`) with a
/// `testsvc-mode` file next to it, it is started with that service's own arguments:
/// `hang` stays up and never listens (a service that is still starting), `exit` prints a line
/// and ends with 3 (a service that cannot start). A version question is answered either way.
fn planted(mode: &str, args: &[String]) -> ! {
    if let [only] = args {
        if matches!(only.as_str(), "-v" | "-V" | "--version" | "version") {
            println!("testsvc 1.0.0");
            std::process::exit(0);
        }
    }
    if mode == "hang" {
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    // Memcached's `-p N`, Mailpit's `--listen 127.0.0.1:N` and `--smtp 127.0.0.1:N`, and the
    // `port=N` of MariaDB's `--defaults-file=my.ini`. `serve-then-exit`: up for 2 s, then gone.
    if mode == "serve" || mode == "serve-then-exit" {
        let ini = args.iter().find_map(|a| a.strip_prefix("--defaults-file=")).map(|f| std::fs::read_to_string(f).expect("my.ini"));
        let ini_port = ini.as_deref().and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("port="))).map(str::to_string);
        let ports = args.windows(2).filter(|w| matches!(w[0].as_str(), "-p" | "--listen" | "--smtp")).map(|w| w[1].clone()).chain(ini_port);
        let held: Vec<TcpListener> = ports.map(|p| TcpListener::bind(("127.0.0.1", p.rsplit(':').next().unwrap().parse().unwrap())).expect("bind")).collect();
        assert!(!held.is_empty(), "no port in {args:?}");
        if mode == "serve-then-exit" {
            std::thread::sleep(Duration::from_secs(2));
            eprintln!("testsvc: fatal: planted to die");
            std::process::exit(3);
        }
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    eprintln!("testsvc: fatal: planted to fail");
    std::process::exit(3)
}

/// Named caddy it plays Caddy for the apply/rollback test (sites_apply_e2e): `version`;
/// `run --config F` listens on the Caddyfile's `http_port`; `validate --config F` refuses a
/// Caddyfile that names `validate-refused.test`, `reload --config F` one that names
/// `reload-refused.test`, both the way Caddy does (JSON log lines, then `Error: …`, exit 1).
/// With a `fail-run` file next to the binary, `run` ends at once with an error.
/// Every reload is noted in `fake-caddy.log` next to the Caddyfile (`reload ok` / `reload refused`).
fn fake_caddy(args: &[String]) -> ! {
    let file = args.iter().position(|a| a == "--config").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    let note = |line: &str| {
        if let Some(dir) = file.as_ref().and_then(|f| f.parent()) {
            let mut log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("fake-caddy.log")).unwrap();
            writeln!(log, "{line}").unwrap();
        }
    };
    let refuse = |why: &str| -> ! {
        eprintln!("{{\"level\":\"info\",\"msg\":\"using config from file\"}}");
        eprintln!("Error: {why}");
        std::process::exit(1)
    };
    match args.first().map(String::as_str) {
        Some("version") => println!("v9.9.9 h1:fake"),
        Some("validate") if text.contains("validate-refused.test") => refuse("adapting config using caddyfile: ambiguous site definition: https://validate-refused.test"),
        Some("validate") => eprintln!("Valid configuration"),
        Some("reload") if text.contains("reload-refused.test") => {
            note("reload refused");
            refuse("sending configuration to instance: caddy responded with error: HTTP 400: {\"error\":\"loading new config: ambiguous site definition\"}")
        }
        Some("reload") => note("reload ok"),
        Some("run") if std::env::current_exe().is_ok_and(|p| p.with_file_name("fail-run").exists()) => {
            // As Caddy on a taken port: its verdict, then a clean shutdown's info lines.
            eprintln!("{{\"level\":\"info\",\"msg\":\"using config from file\"}}");
            eprintln!("Error: planted to fail");
            for i in 0..6 {
                eprintln!("{{\"level\":\"info\",\"msg\":\"shutting down {i}\"}}");
            }
            std::process::exit(1)
        }
        Some("run") => {
            let port: u16 = text.lines().find_map(|l| l.trim().strip_prefix("http_port ")).and_then(|p| p.trim().parse().ok()).expect("http_port in the Caddyfile");
            let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind");
            for conn in listener.incoming() {
                drop(conn);
            }
        }
        other => {
            eprintln!("fake caddy: unknown command {other:?}");
            std::process::exit(2);
        }
    }
    std::process::exit(0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(mode) = std::env::current_exe().ok().and_then(|p| std::fs::read_to_string(p.with_file_name("testsvc-mode")).ok()) {
        planted(mode.trim(), &args);
    }
    let me = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()));
    match me.as_deref() {
        Some("nvm") => fake_nvm(&args),
        Some("composer") => fake_composer(&args),
        Some("node") => fake_node(&args),
        Some(n) if n == "cloudflared" || n.starts_with("cloudflared-") => fake_cloudflared(&args),
        Some("caddy" | "frankenphp") => fake_caddy(&args),
        Some("php") => fake_php(&args),
        Some("php-cgi") if php_ran_file().is_some() => {
            if let Some(address) = args.iter().position(|a| a == "-b").and_then(|i| args.get(i + 1)) {
                fake_php_cgi(address);
            }
        }
        Some(tool @ ("go" | "rustc" | "cargo" | "bun" | "deno")) => fake_version(tool, &args),
        _ => {}
    }
    if args.iter().any(|a| a == "/UPDATE") {
        let mark = std::env::var_os("ENVKIT_FAKE_INSTALLER_MARK").expect("ENVKIT_FAKE_INSTALLER_MARK");
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(mark).unwrap();
        writeln!(f, "installer ran: {}", args.join(" ")).unwrap();
        std::process::exit(0);
    }
    if let (Some("sign-update"), [seed, file, version]) = (args.first().map(String::as_str), &args[1.min(args.len())..]) {
        use envkit_core::app::updates::test_signer;
        let bytes = std::fs::read(file).expect("the file to sign");
        let name = std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let out = serde_json::json!({ "pubkey": test_signer::public_key(seed).unwrap(), "signature": test_signer::sign(seed, &bytes, &name, version).unwrap() });
        println!("{out}");
        std::process::exit(0);
    }
    let port: u16 = args.first().and_then(|p| p.parse().ok()).expect("port");
    let flag = |f: &str| args.iter().any(|a| a == f);
    let crash_after = args
        .iter()
        .position(|a| a == "--crash-after-ms")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u64>().ok());
    println!("testsvc pid {} port {port}", std::process::id());
    let _ = std::io::stdout().flush();
    if flag("--exit-now") {
        eprintln!("testsvc: fatal: config broken");
        std::process::exit(3);
    }
    #[cfg(unix)]
    if flag("--ignore-term") {
        unsafe {
            nix::libc::signal(nix::libc::SIGTERM, nix::libc::SIG_IGN);
            nix::libc::signal(nix::libc::SIGQUIT, nix::libc::SIG_IGN);
        }
    }
    let _listener = if flag("--no-listen") { None } else { Some(TcpListener::bind(("127.0.0.1", port)).expect("bind")) };
    if let Some(ms) = crash_after {
        std::thread::sleep(Duration::from_millis(ms));
        eprintln!("testsvc: crashing on purpose");
        std::process::exit(9);
    }
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}
