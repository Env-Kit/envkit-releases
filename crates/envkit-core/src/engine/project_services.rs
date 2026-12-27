//! What this machine has of the services an envkit.json can name (`project_services`), read from the
//! engine's config, installs and running units.

use serde_json::Value;

use super::Engine;
use crate::sites::project_services::{self as services, Fact, Server};

impl Engine {
    /// What this machine has of these `project_services` ids. Reads folders and config only.
    pub(crate) fn project_service_facts(&self, ids: &[&str]) -> Vec<Fact> {
        let cfg = self.config.get();
        let running = |unit: &str| self.supervisor.status(unit).is_some_and(|s| s.state == crate::services::supervisor::State::Running);
        let default = |cat: &str| crate::services::installer::find(cat).map(|a| a.version);
        let own: Vec<Value> = self.s3_statuses().into_iter().chain(self.extra_statuses()).collect();
        let mut out = vec![];
        for k in services::KNOWN.iter().filter(|k| ids.contains(&k.id)) {
            let mut fact = Fact { id: k.id, ..Default::default() };
            let manifest = self.manifests.iter().find(|m| m.id == k.unit);
            if k.unit == "mariadb" {
                let Some(m) = manifest else {
                    out.push(fact);
                    continue;
                };
                let ours = |v: &String| crate::databases::mysql_instances::is_mariadb_at(&crate::services::installer::install_dir(&self.data, "mysql", v), v) == (k.id == "mariadb");
                fact.system = m.install.is_none();
                if let Some(cat) = &m.install {
                    fact.offered = crate::services::installer::offered_versions(cat).into_iter().filter(|v| crate::databases::mysql_instances::is_mariadb(v) == (k.id == "mariadb")).collect();
                    fact.default = default(cat);
                }
                fact.port = Some(cfg.ports.mysql);
                let active = self.active_mysql_version();
                let mut installed = self.installed_mysql_versions();
                // The active one may run from the folder classic EnvKit recorded.
                installed.extend(active.iter().filter(|v| !installed.contains(v)).cloned().collect::<Vec<_>>());
                fact.installed = installed.into_iter().filter(|v| ours(v)).collect();
                match &active {
                    Some(v) if ours(v) => fact.servers.push(Server { version: v.clone(), port: cfg.ports.mysql, running: running("mariadb") }),
                    Some(v) => fact.beside = Some(format!("{} {v}", crate::databases::mysql_instances::engine_label(v))),
                    None => {}
                }
                for (v, i) in cfg.mysql_instances.iter().filter(|(v, _)| active.as_ref() != Some(*v) && fact.installed.contains(v)) {
                    fact.servers.push(Server { version: v.clone(), port: i.port, running: running(&crate::databases::mysql_instances::unit(v)) });
                }
            } else if let Some(st) = own.iter().find(|s| s["id"] == k.id) {
                fact.offered = crate::services::installer::offered_versions(k.id);
                fact.default = default(k.id);
                fact.port = st["ports"][0].as_u64().and_then(|p| u16::try_from(p).ok());
                fact.replaced = k.id == "minio" && own.iter().any(|s| s["replacesMinio"] == true);
                if st["installed"] == true {
                    let active = st["version"].as_str().unwrap_or_default().to_string();
                    fact.installed = crate::services::installer::installed_versions(&self.data, k.id);
                    if !fact.installed.contains(&active) {
                        fact.installed.push(active.clone());
                    }
                    fact.servers = fact.port.map(|port| Server { version: active, port, running: running(k.id) }).into_iter().collect();
                }
            } else if let Some(m) = manifest {
                fact.port = match k.id {
                    "postgres" => Some(cfg.ports.postgres),
                    "mongodb" => Some(cfg.ports.mongodb),
                    "redis" => Some(cfg.ports.redis),
                    "memcached" => Some(cfg.ports.memcached),
                    "mailpit" => Some(cfg.ports.mailpit_smtp),
                    _ => None,
                };
                fact.system = m.install.is_none();
                if let Some(cat) = &m.install {
                    fact.offered = crate::services::installer::offered_versions(cat);
                    fact.default = default(cat);
                    fact.installed = crate::services::installer::installed_versions(&self.data, cat);
                }
                let bin = m.resolve_binary(&self.data);
                if bin.is_some() {
                    let version = m.install.as_ref().and_then(|cat| crate::services::installer::active_version(&self.data, cat)).or_else(|| self.version_of(m, &bin)).unwrap_or_default();
                    if !fact.installed.contains(&version) {
                        fact.installed.push(version.clone());
                    }
                    fact.servers = fact.port.map(|port| Server { version, port, running: running(k.unit) }).into_iter().collect();
                }
            } else if k.id == "silo" && self.silo_info()["supported"] == true {
                // Listed only once it has a section: before that it can still be installed.
                fact.offered = crate::services::installer::offered_versions("silo");
                fact.default = default("silo");
            }
            out.push(fact);
        }
        out
    }
}
