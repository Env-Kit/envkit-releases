//! Uploads and downloads of the SFTP panel, on the transfer queue (vfs/transfer.rs): three at
//! a time across tabs, progress as `transfer` events to the tab's window. A file is written to
//! `<file>.part` and renamed when complete. Pause keeps the partial file and Resume continues
//! it; a dropped connection is retried 3 times, then Retry (after a reconnect) continues it; a
//! cancelled transfer leaves no partial file behind, here or on the server. Local paths come
//! only from the window's OS dialogs and drops.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use serde_json::{json, Value};

use super::manager::Tab;
use super::rpath;
use crate::base::sync::Lock;
use crate::remote::vfs::sftp::SftpVfs;
use crate::remote::vfs::transfer::{Action, Connector, Endpoint, Engine, Job as XJob, LOCAL};
use crate::remote::vfs::{Vfs, VfsError};

/// A tab's connection id in the queue.
fn conn_of(tab: &str) -> String {
    format!("tab:{tab}")
}

/// The tab's SFTP session, opened again after a reconnect.
struct TabConnector(Weak<Tab>);

#[async_trait]
impl Connector for TabConnector {
    async fn open(&self) -> Result<Arc<dyn Vfs>, VfsError> {
        let tab = self.0.upgrade().ok_or_else(|| VfsError::Other("The tab was closed.".into()))?;
        // Not connected (yet) is worth another try: the tab may be reconnecting.
        let sftp = tab.sftp().await.map_err(VfsError::Network)?;
        Ok(Arc::new(SftpVfs::with_handle(sftp, tab.handle())))
    }
}

/// The panel's view of a queue job: {id, tab, direction, name, remote, local, size, done,
/// state, error, errorCode, speed, attempts}.
pub fn view(j: &XJob) -> Value {
    let up = j.src.conn == LOCAL;
    let (remote, local) = if up { (&j.dst.path, &j.src.path) } else { (&j.src.path, &j.dst.path) };
    json!({
        "id": j.id, "tab": j.tag, "direction": if up { "up" } else { "down" }, "name": j.name,
        "remote": remote, "local": local, "size": j.size(), "done": j.done(),
        "state": j.state(), "error": j.error(), "errorCode": j.error_code(), "speed": j.speed(), "attempts": j.attempts(),
    })
}

pub struct Transfers {
    engine: Engine,
    tabs: Arc<Mutex<HashMap<String, Weak<Tab>>>>,
}

impl Default for Transfers {
    fn default() -> Self {
        let engine = Engine::default();
        let tabs: Arc<Mutex<HashMap<String, Weak<Tab>>>> = Arc::default();
        let t = tabs.clone();
        engine.set_listener(move |j| {
            let tab = t.guard().get(&j.tag).and_then(Weak::upgrade);
            if let Some(tab) = tab {
                tab.event(json!({ "type": "transfer", "transfer": view(j) }));
            }
        });
        Self { engine, tabs }
    }
}

/// One file to move: local path, remote path, size.
pub struct Job {
    pub local: PathBuf,
    pub remote: String,
    pub size: u64,
}

impl Transfers {
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn list(&self) -> Vec<Value> {
        self.engine.jobs().iter().map(|j| view(j)).collect()
    }

    pub fn cancel(&self, id: &str) -> bool {
        self.engine.cancel(id)
    }

    pub fn pause(&self, id: &str) -> bool {
        self.engine.pause(id)
    }

    pub fn resume(&self, id: &str) -> bool {
        self.engine.resume(id)
    }

    pub fn retry(&self, id: &str) -> bool {
        self.engine.retry(id)
    }

    pub fn cancel_tab(&self, tab: &str) {
        self.engine.cancel_tag(tab);
        // The connector stays (a Weak): a cancel still deletes the partial upload if it can.
        self.tabs.guard().remove(tab);
    }

    /// Drops the finished ones from the list.
    pub fn clear_finished(&self) {
        self.engine.clear_finished();
    }

    /// Queues the jobs (each replaces what is at its destination, as the panel asked first) and
    /// starts them as slots free up; returns their ids.
    pub fn start(&self, tab: Arc<Tab>, upload: bool, jobs: Vec<Job>) -> Vec<String> {
        let conn = conn_of(&tab.id);
        self.tabs.guard().insert(tab.id.clone(), Arc::downgrade(&tab));
        self.engine.register(&conn, Arc::new(TabConnector(Arc::downgrade(&tab))));
        jobs.into_iter()
            .map(|j| {
                let local = Endpoint::new(LOCAL, j.local.to_string_lossy());
                let remote = Endpoint::new(conn.clone(), j.remote);
                let (src, dst) = if upload { (local, remote) } else { (remote, local) };
                self.engine.add(&tab.id, src, dst, j.size, Action::Overwrite)
            })
            .collect()
    }
}

#[cfg(test)]
fn part_path(local: &std::path::Path) -> PathBuf {
    PathBuf::from(crate::remote::vfs::transfer::part_path(&local.to_string_lossy()))
}

/// The files of a local selection to upload into `remote_dir`: a folder brings its tree (its
/// folders are created first, in `mkdirs`). Links aren't followed.
pub fn plan_upload(locals: &[PathBuf], remote_dir: &str) -> (Vec<String>, Vec<Job>) {
    let mut mkdirs = Vec::new();
    let mut jobs = Vec::new();
    for l in locals {
        let Ok(md) = std::fs::symlink_metadata(l) else { continue };
        let Some(name) = l.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        let remote = rpath::join(remote_dir, &name);
        if md.is_file() {
            jobs.push(Job { local: l.clone(), remote, size: md.len() });
        } else if md.is_dir() {
            let mut stack = vec![(l.clone(), remote)];
            while let Some((dir, rdir)) = stack.pop() {
                mkdirs.push(rdir.clone());
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                let mut items: Vec<_> = rd.flatten().collect();
                items.sort_by_key(|e| e.file_name());
                for e in items {
                    let Ok(m) = e.metadata() else { continue };
                    let n = e.file_name().to_string_lossy().to_string();
                    if m.is_dir() && !e.file_type().is_ok_and(|t| t.is_symlink()) {
                        stack.push((e.path(), rpath::join(&rdir, &n)));
                    } else if m.is_file() {
                        jobs.push(Job { local: e.path(), remote: rpath::join(&rdir, &n), size: m.len() });
                    }
                }
            }
        }
    }
    (mkdirs, jobs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn upload_plan_walks_folders() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "aa").unwrap();
        std::fs::create_dir_all(d.path().join("site/css")).unwrap();
        std::fs::write(d.path().join("site/index.html"), "<p>").unwrap();
        std::fs::write(d.path().join("site/css/app.css"), "x{}").unwrap();
        let (mkdirs, jobs) = plan_upload(&[d.path().join("a.txt"), d.path().join("site"), d.path().join("missing")], "/srv/www/");
        assert_eq!(mkdirs, vec!["/srv/www/site", "/srv/www/site/css"]);
        let remotes: Vec<_> = jobs.iter().map(|j| (j.remote.as_str(), j.size)).collect();
        assert_eq!(remotes, vec![("/srv/www/a.txt", 2), ("/srv/www/site/index.html", 3), ("/srv/www/site/css/app.css", 3)]);
    }

    #[test]
    fn part_file_name() {
        assert_eq!(part_path(Path::new("C:/Users/x/Downloads/a.tar.gz")), PathBuf::from("C:/Users/x/Downloads/a.tar.gz.part"));
    }
}
