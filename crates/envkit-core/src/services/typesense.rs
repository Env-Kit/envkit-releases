//! Typesense (typesense/typesense, GPL-3.0), a search engine with an HTTP API (macOS and Linux:
//! upstream has no native Windows build). As the classic app ran it: API and peering ports on
//! loopback, indexes in the version folder's `data/`, its log on stdout. The admin API key goes in
//! the environment, not the arguments: every user of the machine can read a process's arguments.

use std::path::Path;

use serde_json::{Map, Value};

use crate::settings::extra_settings::{usable_port, TYPESENSE_DEFAULT_PEERING_PORT, TYPESENSE_DEFAULT_PORT};

/// (API port, peering port). Typesense binds the peering port even as a single node.
pub fn ports(s: &Map<String, Value>) -> (u16, u16) {
    (usable_port(s.get("port")).unwrap_or(TYPESENSE_DEFAULT_PORT), usable_port(s.get("peering_port")).unwrap_or(TYPESENSE_DEFAULT_PEERING_PORT))
}

pub fn args(dir: &Path, port: u16, peering: u16) -> Vec<String> {
    let (port, peering, dir) = (port.to_string(), peering.to_string(), dir.to_string_lossy());
    ["--data-dir", &dir, "--api-address", "127.0.0.1", "--api-port", &port, "--peering-address", "127.0.0.1", "--peering-port", &peering, "--enable-cors"].iter().map(|s| s.to_string()).collect()
}

pub fn spawn_env(s: &Map<String, Value>) -> Vec<(String, String)> {
    vec![("TYPESENSE_API_KEY".into(), s.get("api_key").and_then(Value::as_str).unwrap_or("").to_string())]
}

/// Why typesense-server can't run on this kernel. Its brpc library reads `/proc/self/io` while the
/// program loads and crashes when the file is missing (typesense/typesense#3090: segmentation
/// fault, even for `--version`, nothing in the log), as on WSL's 6.18 kernels.
pub fn kernel_problem(proc_self: &Path) -> Option<String> {
    (proc_self.is_dir() && !proc_self.join("io").exists()).then(|| {
        "Typesense can't run on this Linux kernel: it was built without process I/O accounting (/proc/self/io is missing), and Typesense crashes without it. Recent WSL kernels have this problem.".into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn binds_loopback_and_keeps_the_key_out_of_the_arguments() {
        let s = json!({ "port": 8200, "api_key": "s3cret" }).as_object().cloned().unwrap();
        assert_eq!((ports(&Map::new()), ports(&s)), ((8108, 8107), (8200, 8107)));
        let a = args(Path::new("/d/data dir"), 8200, 8107).join("|");
        assert_eq!(a, "--data-dir|/d/data dir|--api-address|127.0.0.1|--api-port|8200|--peering-address|127.0.0.1|--peering-port|8107|--enable-cors");
        assert_eq!(spawn_env(&s), [("TYPESENSE_API_KEY".to_string(), "s3cret".to_string())]);
    }

    #[test]
    fn a_kernel_without_io_accounting_is_named() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(kernel_problem(&d.path().join("no-proc")), None, "macOS has no /proc");
        assert!(kernel_problem(d.path()).unwrap().contains("/proc/self/io is missing"));
        std::fs::write(d.path().join("io"), "rchar: 0\n").unwrap();
        assert_eq!(kernel_problem(d.path()), None);
    }
}
