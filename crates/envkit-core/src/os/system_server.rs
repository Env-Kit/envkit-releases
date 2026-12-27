//! Linux: the distribution's web server on a port EnvKit wants. It runs as root, so its listening
//! socket has no visible pid; its process name and its systemd unit can be read by anyone.

use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct SystemServer {
    pub name: String,
    unit: String,
}

const WEB_SERVERS: &[&str] = &["nginx", "apache2", "httpd", "caddy", "lighttpd", "haproxy", "traefik"];
/// Publishes a container's port, as root too.
const CONTAINER_PROXIES: &[&str] = &["docker-proxy", "rootlessport"];

impl SystemServer {
    pub fn stop_command(&self) -> String {
        format!("sudo systemctl disable --now {}", self.unit)
    }

    pub fn held_reason(&self, port: u16) -> String {
        format!("port {port} is in use by another program. It is {}, a system service: stop it with `{}`, or pick another port in Settings → Ports.", self.name, self.stop_command())
    }
}

/// `apache2` of a line like `0::/system.slice/apache2.service` in /proc/<pid>/cgroup.
fn system_unit(cgroup: &str) -> Option<&str> {
    let path = cgroup.lines().filter_map(|l| l.rsplit(':').next()).find(|p| p.starts_with("/system.slice/"))?;
    let unit = path.rsplit('/').find_map(|s| s.strip_suffix(".service"))?;
    unit.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@".contains(c)).then_some(unit)
}

/// The one web server that runs as a system service. None with two of them, or with a container
/// proxy beside it: then nothing says which one has the port.
fn find(proc: &Path) -> Option<SystemServer> {
    let mut found: Option<SystemServer> = None;
    for dir in std::fs::read_dir(proc).ok()?.flatten().filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())) {
        let Ok(comm) = std::fs::read_to_string(dir.path().join("comm")) else { continue };
        let comm = comm.trim();
        if CONTAINER_PROXIES.contains(&comm) {
            return None;
        }
        if !WEB_SERVERS.contains(&comm) {
            continue;
        }
        let cgroup = std::fs::read_to_string(dir.path().join("cgroup")).unwrap_or_default();
        let Some(unit) = system_unit(&cgroup) else { continue };
        let server = SystemServer { name: comm.to_string(), unit: unit.to_string() };
        if found.as_ref().is_some_and(|f| *f != server) {
            return None;
        }
        found = Some(server);
    }
    found
}

/// The system's web server that holds `port`, a web port whose listener has no visible pid.
pub fn on_port(port: u16) -> Option<SystemServer> {
    (cfg!(target_os = "linux") && matches!(port, 80 | 443)).then(|| find(Path::new("/proc"))).flatten()
}

/// Why a web server can't start on the low port `ports` names, when the system's own is on it.
pub fn low_port_held(ports: &[u16]) -> Option<String> {
    ports.iter().find_map(|port| {
        let server = on_port(*port)?;
        let at = std::net::SocketAddr::from(([127, 0, 0, 1], *port));
        std::net::TcpStream::connect_timeout(&at, std::time::Duration::from_millis(300)).ok()?;
        Some(server.held_reason(*port))
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_distributions_server_is_named_with_the_command_that_stops_it() {
        let d = tempfile::tempdir().unwrap();
        let process = |pid: u32, comm: &str, cgroup: &str| {
            let dir = d.path().join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(dir.join("cgroup"), format!("{cgroup}\n")).unwrap();
        };
        process(1, "systemd", "0::/init.scope");
        process(900, "nginx", "0::/user.slice/user-1000.slice/user@1000.service/app.slice/envkit.scope");
        assert_eq!(find(d.path()), None, "EnvKit's own nginx is no system service");
        process(700, "apache2", "0::/system.slice/apache2.service");
        process(701, "apache2", "0::/system.slice/apache2.service");
        let server = find(d.path()).unwrap();
        assert_eq!(server.stop_command(), "sudo systemctl disable --now apache2");
        let said = server.held_reason(80);
        assert_eq!(said, "port 80 is in use by another program. It is apache2, a system service: stop it with `sudo systemctl disable --now apache2`, or pick another port in Settings → Ports.");
        assert!(crate::app::error_report::is_benign(&said));
        process(702, "nginx", "12:pids:/system.slice/nginx.service\n1:name=systemd:/system.slice/nginx.service");
        assert_eq!(find(d.path()), None, "either could have the port");
        std::fs::remove_dir_all(d.path().join("700")).unwrap();
        std::fs::remove_dir_all(d.path().join("701")).unwrap();
        assert_eq!(find(d.path()).unwrap().stop_command(), "sudo systemctl disable --now nginx");
        process(703, "docker-proxy", "0::/system.slice/docker.service");
        assert_eq!(find(d.path()), None, "a container has the port, perhaps");
    }
}
