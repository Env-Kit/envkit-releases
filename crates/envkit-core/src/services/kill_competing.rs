//! Electron's kill-competing.ts: end the stateless web/PHP servers of OTHER local stacks
//! (Laragon, XAMPP, WAMP, MAMP, Herd, …) so they free the ports EnvKit needs. Scoped by the
//! executable's PATH, never by name alone: a process is a target only when its image sits
//! inside one of those stacks' folders.
//!
//! Database and data servers (mysqld, mariadbd, postgres, mongod, redis-server) are NEVER
//! targets: a forced kill skips their clean shutdown and corrupts data
//! (XAMPP's MariaDB lost its Aria log). EnvKit's own processes (under the data
//! dir), registered Windows services, system installs and anything outside a stack folder
//! are left alone.

use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

/// Stateless web/PHP images that are safe to reclaim (Windows).
const IMAGES_WINDOWS: &[&str] = &["nginx.exe", "caddy.exe", "frankenphp.exe", "httpd.exe", "apache.exe", "php-cgi.exe", "memcached.exe"];
/// The same servers' unix names.
const IMAGES_UNIX: &[&str] = &["nginx", "caddy", "frankenphp", "httpd", "apache2", "php-fpm", "memcached"];

/// Whether `program` is one of the stateless web/PHP servers: ending it loses no data.
pub(crate) fn is_stateless_image(program: &Path) -> bool {
    let name = program.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    IMAGES_WINDOWS.contains(&name.as_str()) || IMAGES_UNIX.contains(&name.as_str()) || name.starts_with("php-fpm") || name == "php-cgi"
}

/// Competing local web-stack folders, matched as a whole path segment.
const FOREIGN_STACK_MARKERS: &[&str] =
    &["laragon", "xampp", "wamp", "wamp64", "mamp", "appserv", "easyphp", "winnmp", "usbwebserver", "herd", "devkinsta"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proc {
    pub name: String,
    pub pid: u32,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Skip {
    /// A registered service or a system/package-manager install: its supervisor would restart it.
    System,
    /// Same name, but outside any known stack folder (the user's own, another EnvKit instance).
    NotAStack,
}

/// isForeignStackPath: a path with a Laragon/XAMPP/… folder as one of its segments.
pub fn is_foreign_stack_path(p: &str) -> bool {
    p.to_lowercase().split(['/', '\\']).any(|seg| FOREIGN_STACK_MARKERS.contains(&seg))
}

fn norm(p: &str, windows: bool) -> String {
    let s = p.to_lowercase();
    if windows {
        s.replace('/', "\\")
    } else {
        s
    }
}

fn is_system_install_path(p: &str, windows: bool, program_roots: &[String]) -> bool {
    let n = norm(p, windows);
    if windows {
        return program_roots.iter().filter(|r| !r.is_empty()).any(|r| {
            let r = norm(r, true);
            n.starts_with(&format!("{}\\", r.trim_end_matches('\\')))
        });
    }
    n.starts_with("/opt/homebrew/") || n.starts_with("/usr/local/") || n.starts_with("/usr/")
}

/// selectCompetingTargets: which processes to end and which same-named ones were left (and why).
pub fn select_targets(procs: &[Proc], data_dir: &str, service_pids: &HashSet<u32>, self_pid: u32, windows: bool, program_roots: &[String]) -> (Vec<Proc>, Vec<(Proc, Skip)>) {
    let images = if windows { IMAGES_WINDOWS } else { IMAGES_UNIX };
    let data = norm(data_dir, windows);
    let (mut targets, mut skipped) = (vec![], vec![]);
    let mut seen = HashSet::new();
    for p in procs {
        if !images.contains(&p.name.to_lowercase().as_str()) || p.path.is_empty() || p.pid == 0 || p.pid == self_pid || seen.contains(&p.pid) {
            continue;
        }
        if !data.is_empty() && norm(&p.path, windows).starts_with(&data) {
            continue;
        }
        if service_pids.contains(&p.pid) || is_system_install_path(&p.path, windows, program_roots) {
            skipped.push((p.clone(), Skip::System));
            continue;
        }
        if !is_foreign_stack_path(&p.path) {
            skipped.push((p.clone(), Skip::NotAStack));
            continue;
        }
        seen.insert(p.pid);
        targets.push(p.clone());
    }
    (targets, skipped)
}

/// Every process whose image path can be read.
pub fn list_processes(platform: &dyn envkit_platform::Platform) -> Vec<Proc> {
    platform
        .all_pids()
        .into_iter()
        .filter_map(|pid| {
            let exe = platform.process_exe(pid).ok().flatten()?;
            let name = exe.file_name()?.to_string_lossy().into_owned();
            Some(Proc { name, pid, path: exe.to_string_lossy().into_owned() })
        })
        .collect()
}

/// PIDs owned by a registered Windows service; None when the query failed (then nothing is
/// ended: without the list a stack's Apache service can't be told apart). Empty elsewhere.
#[cfg(not(windows))]
pub fn service_pids() -> Option<HashSet<u32>> {
    Some(HashSet::new())
}

/// PIDs owned by a registered Windows service; None when the query failed (then nothing is
/// ended: without the list a stack's Apache service can't be told apart). Asked of the service
/// manager itself: through PowerShell and WMI it took a second and failed on a busy machine.
#[cfg(windows)]
pub fn service_pids() -> Option<HashSet<u32>> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_MORE_DATA};
    use windows_sys::Win32::System::Services::{
        CloseServiceHandle, EnumServicesStatusExW, OpenSCManagerW, ENUM_SERVICE_STATUS_PROCESSW, SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_ACTIVE, SERVICE_WIN32,
    };
    struct Manager(SC_HANDLE);
    impl Drop for Manager {
        fn drop(&mut self) {
            // SAFETY: a handle OpenSCManagerW gave, closed once.
            unsafe { CloseServiceHandle(self.0) };
        }
    }
    /// The most the call takes, in bytes.
    const SIZE: u32 = 256 * 1024;
    // SAFETY: null names mean this computer and its active database.
    let manager = Manager(unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_ENUMERATE_SERVICE) });
    if manager.0.is_null() {
        return None;
    }
    let (mut pids, mut resume) = (HashSet::new(), 0);
    // u64: aligned as the rows in it need.
    let mut buf = vec![0u64; SIZE as usize / 8];
    loop {
        let (mut needed, mut count) = (0, 0);
        // SAFETY: `buf` is SIZE bytes long and the out pointers live through the call.
        let (ok, error) = unsafe {
            let ok = EnumServicesStatusExW(manager.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_ACTIVE, buf.as_mut_ptr().cast(), SIZE, &mut needed, &mut count, &mut resume, std::ptr::null());
            (ok != 0, GetLastError())
        };
        let more = !ok && error == ERROR_MORE_DATA;
        if !ok && !(more && count > 0) {
            return None;
        }
        // SAFETY: the call wrote `count` rows at the start of `buf`.
        let rows = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) };
        pids.extend(rows.iter().map(|r| r.ServiceStatusProcess.dwProcessId).filter(|p| *p > 0));
        if !more {
            return Some(pids);
        }
    }
}

/// killCompetingServices. `only_under` limits targets to one folder (tests: never a real
/// stack on the machine running them).
pub fn kill_competing(platform: &dyn envkit_platform::Platform, data_dir: &Path, only_under: Option<&Path>) -> Vec<Proc> {
    let Some(services) = service_pids() else {
        tracing::warn!("kill-competing: could not list Windows services; left every process running");
        return vec![];
    };
    let roots: Vec<String> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"].iter().filter_map(|k| std::env::var(k).ok()).collect();
    let windows = cfg!(windows);
    // Process images are real paths (macOS: /private/var/…), so compare with the real folders.
    let real = |p: &Path| std::fs::canonicalize(p).map(|r| strip_verbatim(&r)).unwrap_or_else(|_| p.to_string_lossy().into_owned());
    let (targets, skipped) = select_targets(&list_processes(platform), &real(data_dir), &services, std::process::id(), windows, &roots);
    for (p, why) in &skipped {
        if *why == Skip::System {
            tracing::warn!("kill-competing: left system-managed {} (pid {}, {}) running", p.name, p.pid, p.path);
        }
    }
    let under = only_under.map(|d| norm(&real(d), windows));
    let mut killed = vec![];
    for t in targets {
        if under.as_ref().is_some_and(|u| !norm(&t.path, windows).starts_with(u.as_str())) {
            continue;
        }
        kill_tree(platform, t.pid);
        killed.push(t);
    }
    killed
}

/// `canonicalize` on Windows gives `\\?\C:\…`; process images read `C:\…`.
fn strip_verbatim(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or_else(|| s.into_owned())
}

/// `kill -TERM` on unix; on Windows the whole tree is terminated (taskkill /T /F).
pub(crate) fn kill_tree(platform: &dyn envkit_platform::Platform, pid: u32) {
    use envkit_platform::Signal;
    if cfg!(windows) {
        let mut all = vec![pid];
        let mut i = 0;
        while i < all.len() {
            for c in platform.children(all[i]) {
                if !all.contains(&c) {
                    all.push(c);
                }
            }
            i += 1;
        }
        for p in all.into_iter().rev() {
            let _ = platform.signal(p, Signal::Kill);
        }
    } else {
        let _ = platform.signal(pid, Signal::Term);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, pid: u32, path: &str) -> Proc {
        Proc { name: name.into(), pid, path: path.into() }
    }

    #[test]
    fn portable_stack_binaries_only_on_macos() {
        let data = "/Users/me/Library/Application Support/envkit";
        let procs = [
            p("nginx", 10, "/Applications/MAMP/Library/bin/nginx"),
            p("nginx", 11, "/Users/me/Library/Application Support/Herd/bin/nginx"),
            p("nginx", 12, "/Users/me/scratch/data/services/nginx/1.27.3/nginx"),
            p("mysqld", 13, "/Applications/MAMP/Library/bin/mysqld"),
            p("redis-server", 17, "/Users/me/Library/Application Support/Herd/bin/redis-server"),
            p("postgres", 18, "/Applications/MAMP/Library/bin/postgres"),
            p("mongod", 19, "/Applications/MAMP/Library/bin/mongod"),
            p("nginx", 21, "/Users/me/src/nginx/sbin/nginx"),
            p("nginx", 14, &format!("{data}/services/nginx/1.27.3/nginx")),
            p("php-fpm", 15, "/opt/homebrew/Cellar/php/8.4.1/sbin/php-fpm"),
            p("node", 16, "/Applications/MAMP/bin/node"),
        ];
        let (t, s) = select_targets(&procs, data, &HashSet::new(), 1, false, &[]);
        assert_eq!(t.iter().map(|x| x.pid).collect::<Vec<_>>(), [10, 11]);
        assert_eq!(s.iter().map(|(x, w)| (x.pid, *w)).collect::<Vec<_>>(), [(12, Skip::NotAStack), (21, Skip::NotAStack), (15, Skip::System)]);
    }

    #[test]
    fn web_and_php_of_laragon_xampp_wamp_never_their_databases() {
        let procs = [
            p("nginx.exe", 20, r"C:\laragon\bin\nginx\nginx-1.27\nginx.exe"),
            p("mysqld.exe", 21, r"C:\xampp\mysql\bin\mysqld.exe"),
            p("mariadbd.exe", 25, r"C:\xampp\mysql\bin\mariadbd.exe"),
            p("httpd.exe", 22, r"C:\wamp64\bin\apache\apache2.4\bin\httpd.exe"),
            p("php-cgi.exe", 26, r"C:\xampp\php\php-cgi.exe"),
            p("redis-server.exe", 27, r"C:\laragon\bin\redis\redis-server.exe"),
            p("postgres.exe", 28, r"C:\laragon\bin\postgresql\bin\postgres.exe"),
            p("mongod.exe", 29, r"C:\xampp\mongodb\bin\mongod.exe"),
            p("memcached.exe", 30, r"C:\xampp\memcached\memcached.exe"),
            p("nginx.exe", 23, r"D:\tools\nginx\nginx.exe"),
            p("nginx.exe", 24, r"C:\laragon\bin\nginx\nginx.exe"),
            p("nginx.exe", 31, r"C:\Program Files\xampp\nginx.exe"),
            p("nginx.exe", 32, r"C:\ProgramData\envkit\services\nginx\nginx.exe"),
        ];
        let (t, s) = select_targets(&procs, r"C:\ProgramData\envkit", &HashSet::from([24]), 1, true, &[r"C:\Program Files".into()]);
        assert_eq!(t.iter().map(|x| x.pid).collect::<Vec<_>>(), [20, 22, 26, 30]);
        assert_eq!(s.iter().map(|(x, w)| (x.pid, *w)).collect::<Vec<_>>(), [(23, Skip::NotAStack), (24, Skip::System), (31, Skip::System)]);
    }

    /// Asked of Windows itself. Through PowerShell and WMI the question could fail on a busy
    /// machine, and then nothing was ended. Run again without a PATH, where no PowerShell is found.
    #[cfg(windows)]
    #[test]
    fn services_are_listed_without_another_program() {
        const AGAIN: &str = "ENVKIT_TEST_SERVICES_AGAIN";
        if std::env::var_os(AGAIN).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "services::kill_competing::tests::services_are_listed_without_another_program", "--nocapture"])
                .env(AGAIN, "1")
                .env("PATH", "")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && text.contains("1 passed"), "{text}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        let services = service_pids().expect("a list");
        assert!(services.len() > 5 && !services.contains(&0) && !services.contains(&std::process::id()), "{services:?}");
    }

    #[test]
    fn stack_folders_are_whole_segments() {
        assert!(is_foreign_stack_path(r"C:\Laragon\bin\php"));
        assert!(is_foreign_stack_path("/Applications/MAMP/bin"));
        assert!(!is_foreign_stack_path("/Users/me/xampp-notes/nginx"));
        assert!(!is_foreign_stack_path("/Users/herdsman/nginx"));
    }
}
