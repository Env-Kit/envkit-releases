//! Valkey (valkey-io/valkey, BSD-3-Clause), the open-source Redis fork, as its own service next to
//! Redis (macOS and Linux: upstream has no Windows build). As the classic app ran it: no config
//! file, everything in the arguments, loopback only, its data in the version folder's `data/`.
//! Redis keeps 6379; Valkey's own default is 6380, so both run side by side.

use std::path::Path;

use serde_json::{Map, Value};

pub fn port(s: &Map<String, Value>) -> u16 {
    crate::settings::extra_settings::usable_port(s.get("port")).unwrap_or(crate::settings::extra_settings::VALKEY_DEFAULT_PORT)
}

/// valkey-server's arguments (classic's valkeyArgs). The append-only file is on, so a crash or a
/// forced stop loses about a second of writes at most.
pub fn args(dir: &Path, port: u16) -> Vec<String> {
    let mut v: Vec<String> = ["--port", &port.to_string(), "--bind", "127.0.0.1", "--protected-mode", "yes", "--daemonize", "no", "--appendonly", "yes", "--dir"].iter().map(|s| s.to_string()).collect();
    v.push(dir.to_string_lossy().into_owned());
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn runs_on_loopback_next_to_redis() {
        let map = |v: Value| v.as_object().cloned().unwrap_or_default();
        assert_eq!(port(&Map::new()), 6380);
        assert_eq!(port(&map(json!({ "port": 6390 }))), 6390);
        assert_eq!(port(&map(json!({ "port": 0 }))), 6380);
        let a = args(Path::new("/d/data dir"), 6390);
        assert_eq!(a.join("|"), "--port|6390|--bind|127.0.0.1|--protected-mode|yes|--daemonize|no|--appendonly|yes|--dir|/d/data dir");
    }
}
