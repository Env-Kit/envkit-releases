//! Puts a site woken "for 1 hour" back to sleep once its time is over.
//!
//! "Wake for 1 hour" writes `resleep` beside `wake_until`; only the two together are a deadline
//! (before 1.0.16 `wake_until` was written alone and nothing ever acted on it: those sites must
//! not all fall asleep after the update). A site somebody still uses, one that is shared, and one
//! whose access log gives no clear answer get ten more minutes each time. So does one with a page
//! of its dev server open. A queue worker in the middle of a job is not seen.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use envkit_platform::Platform;

use crate::settings::config::Site;
use crate::engine::{dev_unit, Engine};

/// A page opened in this time means the site is in use; also how much longer it then stays awake.
pub const GRACE_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, PartialEq)]
pub enum Decision {
    NotDue,
    /// Awake until this time (unix ms), then asked again.
    Extend(i64),
    /// It can't show the sleep page (a custom vhost, disabled): the deadline goes.
    Clear,
    Sleep,
}

pub struct Facts {
    pub now_ms: i64,
    pub deadline_ms: Option<i64>,
    pub last_visit_ms: Option<i64>,
    /// The access logs don't say whether somebody was there.
    pub visit_unknown: bool,
    pub sharing: bool,
    pub can_sleep: bool,
}

pub fn decide(f: &Facts) -> Decision {
    if f.deadline_ms.is_none_or(|d| f.now_ms < d) {
        return Decision::NotDue;
    }
    if !f.can_sleep {
        return Decision::Clear;
    }
    let visited = f.last_visit_ms.is_some_and(|v| f.now_ms.saturating_sub(v) < GRACE_MS);
    if f.sharing || f.visit_unknown || visited {
        return Decision::Extend(f.now_ms + GRACE_MS);
    }
    Decision::Sleep
}

/// When an awake site goes back to sleep (unix ms); None without `resleep`.
pub fn deadline(site: &Site) -> Option<i64> {
    site.wake_until.as_deref().filter(|_| site.resleep && !site.asleep).and_then(crate::base::iso_time::parse_iso_ms)
}

/// The site's last page view, and whether the logs leave it open: there is none, one can't be
/// read, or one was written to in the last ten minutes and has no page view in the part that is
/// read (just rotated, or images only).
pub fn visits(logs: &Path, site: &str, now_ms: i64) -> (Option<i64>, bool) {
    let looks = crate::sites::last_visit::look(logs, site);
    let last = looks.iter().flatten().filter_map(|l| l.visit).max();
    let fresh = looks.iter().flatten().any(|l| now_ms.saturating_sub(l.changed_ms) < GRACE_MS);
    (last, looks.is_empty() || looks.iter().any(Result::is_err) || (last.is_none() && fresh))
}

/// Whether anything but the dev server itself (`own` and what it started) is connected to `port`.
/// A computer that doesn't answer is not "nobody".
fn page_open(platform: &dyn Platform, port: u16, own: Option<u32>) -> bool {
    let Ok(all) = platform.connections() else { return true };
    let clients = envkit_platform::clients_of(port, &all);
    if clients.is_empty() {
        return false;
    }
    let mut tree: Vec<u32> = own.into_iter().collect();
    let mut i = 0;
    while let Some(pid) = tree.get(i).copied() {
        tree.extend(platform.children(pid).into_iter().filter(|c| !tree.contains(c)).collect::<Vec<_>>());
        i += 1;
    }
    clients.iter().any(|c| c.is_none_or(|p| !tree.contains(&p)))
}

/// Clears `resleep_busy` when the round ends, also when it is dropped half way.
struct Round(Arc<Engine>);

impl Drop for Round {
    fn drop(&mut self) {
        self.0.resleep_busy.store(false, Ordering::SeqCst);
    }
}

impl Engine {
    /// One round, every minute from the cron ticker; one at a time.
    pub(crate) async fn resleep_tick(self: &Arc<Self>, now_ms: i64) {
        let due: Vec<Site> = self.config.get().sites.iter().filter(|s| deadline(s).is_some_and(|d| d <= now_ms)).cloned().collect();
        if due.is_empty() || self.resleep_busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let _round = Round(self.clone());
        for site in due {
            self.resleep_site(&site, now_ms).await;
        }
    }

    async fn resleep_site(self: &Arc<Self>, site: &Site, now_ms: i64) {
        let (logs, name) = (self.data.logs(), site.name.clone());
        // A look that failed is not "nobody was there".
        let (last_visit_ms, visit_unknown) = tokio::task::spawn_blocking(move || visits(&logs, &name, now_ms)).await.unwrap_or((None, true));
        let decision = decide(&Facts {
            now_ms,
            deadline_ms: deadline(site),
            last_visit_ms,
            visit_unknown,
            sharing: self.shares.is_sharing(&site.name),
            can_sleep: crate::services::sleep_page::can_sleep(site).is_ok(),
        });
        // Asked last, so a quiet minute costs nothing.
        let decision = if decision == Decision::Sleep && self.dev_page_open(site).await { Decision::Extend(now_ms + GRACE_MS) } else { decision };
        match decision {
            Decision::NotDue => {}
            Decision::Extend(until) => self.move_deadline(site, Some(until)),
            Decision::Clear => self.move_deadline(site, None),
            Decision::Sleep => {
                // Asked again under the lock: the user may have woken it for good, or shared it.
                let still = |now: &Site| deadline(now) == deadline(site) && !self.shares.is_sharing(&now.name);
                match self.sleep_site_if(&site.name, still).await {
                    Ok(_) => {
                        tracing::info!("{}: its hour is over and nobody used it, asleep again", site.name);
                        self.notify_sites();
                    }
                    Err(e) => {
                        tracing::warn!("{} could not go back to sleep: {e}", site.name);
                        self.move_deadline(site, Some(now_ms + GRACE_MS));
                    }
                }
            }
        }
    }

    /// A page of the site's dev server is open: Vite and Next.js keep a WebSocket to it, which the
    /// access log shows only once it closes.
    async fn dev_page_open(&self, site: &Site) -> bool {
        let Some(port) = site.dev_server_port() else { return false };
        let own = self.supervisor.status(&dev_unit(&site.name)).and_then(|s| s.pid);
        let platform = self.platform.clone();
        tokio::task::spawn_blocking(move || page_open(&*platform, port, own)).await.unwrap_or(true)
    }

    /// Writes a new deadline (or none), unless the site got another one since `judged` was read.
    fn move_deadline(&self, judged: &Site, until: Option<i64>) {
        let moved = self.config.update_site(&judged.name, |s| {
            if deadline(s) == deadline(judged) {
                s.wake_until = until.map(crate::sites::last_visit::iso);
                s.resleep = until.is_some();
            }
            Ok(())
        });
        match moved {
            Ok(_) => self.notify_sites(),
            Err(e) => tracing::warn!("{}: its wake time could not be changed: {e}", judged.name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sites::last_visit::iso;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn a_passed_wake_deadline_puts_the_site_to_sleep() {
        let now = NOW;
        let m = |x: i64| x * 60_000;
        let f = |deadline, visit, unknown, sharing, can| decide(&Facts { now_ms: now, deadline_ms: deadline, last_visit_ms: visit, visit_unknown: unknown, sharing, can_sleep: can });
        assert_eq!(f(None, None, false, false, true), Decision::NotDue);
        assert_eq!(f(Some(now + 1), None, false, false, true), Decision::NotDue);
        assert_eq!(f(Some(now - m(1)), Some(now - m(11)), false, false, true), Decision::Sleep);
        assert_eq!(f(Some(now - m(26 * 60)), None, false, false, true), Decision::Sleep, "the computer was off");
        assert_eq!(f(Some(now - m(1)), Some(now - m(5)), false, false, true), Decision::Extend(now + GRACE_MS));
        assert_eq!(f(Some(now - m(1)), None, true, false, true), Decision::Extend(now + GRACE_MS));
        assert_eq!(f(Some(now - m(1)), None, false, true, true), Decision::Extend(now + GRACE_MS));
        assert_eq!(f(Some(now - m(1)), None, false, false, false), Decision::Clear);
    }

    #[test]
    fn an_old_wake_until_is_ignored() {
        let old = iso(NOW - 21 * 24 * 3_600_000);
        let site = Site { name: "blog".into(), wake_until: Some(old), ..Default::default() };
        assert_eq!(deadline(&site), None);
        let site = Site { resleep: true, ..site };
        assert_eq!(deadline(&site), Some(NOW - 21 * 24 * 3_600_000));
        assert_eq!(deadline(&Site { asleep: true, ..site.clone() }), None);
        assert_eq!(deadline(&Site { wake_until: None, ..site.clone() }), None);
        assert_eq!(deadline(&Site { wake_until: Some("soon".into()), ..site }), None);
    }

    fn log(logs: &Path, file: &str, lines: &[(i64, &str)], changed_ms: i64) {
        let dir = logs.join("sites/shop");
        std::fs::create_dir_all(&dir).unwrap();
        let text: String = lines.iter().map(|(ms, uri)| format!("{{\"ts\":{},\"status\":200,\"request\":{{\"uri\":\"{uri}\"}}}}\n", ms / 1000)).collect();
        std::fs::write(dir.join(file), text).unwrap();
        let f = std::fs::File::options().write(true).open(dir.join(file)).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(changed_ms as u64)).unwrap();
    }

    #[test]
    fn a_log_that_says_nothing_is_not_an_empty_one() {
        let hour = 3_600_000;
        let see = |set: &dyn Fn(&Path)| {
            let t = tempfile::tempdir().unwrap();
            set(t.path());
            visits(t.path(), "shop", NOW)
        };
        assert_eq!(see(&|_| {}), (None, true), "no log at all");
        assert_eq!(see(&|l| std::fs::create_dir_all(l.join("sites/shop/access.log")).unwrap()), (None, true), "can't be opened as a file");
        assert_eq!(see(&|l| log(l, "access.log", &[(NOW - hour, "/")], NOW - hour)), (Some(NOW - hour), false), "one of the two names is enough");
        assert_eq!(see(&|l| log(l, "access.log", &[(NOW - 1000, "/a.png")], NOW - 1000)), (None, true), "only images, just now");
        assert_eq!(see(&|l| log(l, "access.log", &[(NOW - hour, "/a.png")], NOW - hour)), (None, false), "only images, an hour ago");
        let rotated = |l: &Path| {
            log(l, "access.log", &[], NOW - 1000);
            log(l, "access.log.1", &[(NOW - 60_000, "/cart")], NOW - 1000);
        };
        assert_eq!(see(&rotated), (Some(NOW - 60_000), false), "the file that was just put aside counts");
    }

    fn state(e: &Engine) -> (bool, bool, Option<String>) {
        let c = e.config.get();
        (c.sites[0].asleep, c.sites[0].resleep, c.sites[0].wake_until.clone())
    }

    fn set(e: &Engine, f: impl Fn(&mut Site)) {
        e.config
            .update_site("shop", |s| {
                f(s);
                Ok(())
            })
            .unwrap();
    }

    #[tokio::test]
    async fn woken_for_an_hour_then_asleep_again() {
        let t = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(t.path());
        let root = t.path().join("projects/shop");
        std::fs::create_dir_all(&root).unwrap();
        e.config.add_site(Site { name: "shop".into(), root, ..Default::default() }).unwrap();
        e.sleep_site("shop").await.unwrap();
        e.wake_site("shop", None).await.unwrap();
        assert_eq!(state(&e), (false, false, None), "woken for good");
        e.sleep_site("shop").await.unwrap();
        e.wake_site("shop", Some(60)).await.unwrap();
        let until = deadline(&e.config.get().sites[0]).unwrap();
        e.wake_site("shop", None).await.unwrap();
        assert_eq!(state(&e), (false, false, None), "Keep awake takes the deadline away");

        // Left over from before the update: awake, whatever the time.
        set(&e, |s| s.wake_until = Some(iso(until)));
        e.resleep_tick(until + 24 * 3_600_000).await;
        assert_eq!(state(&e), (false, false, Some(iso(until))));

        set(&e, |s| s.resleep = true);
        e.resleep_tick(until - 1).await;
        assert_eq!(state(&e), (false, true, Some(iso(until))), "not yet");
        // A real nginx (Linux) makes an empty access log when it checks the config on wake.
        let _ = std::fs::remove_dir_all(e.data.logs().join("sites/shop"));
        e.resleep_tick(until).await;
        assert_eq!(state(&e), (false, true, Some(iso(until + GRACE_MS))), "no access log: not sure");
        let later = until + GRACE_MS;
        log(&e.data.logs(), "access.log", &[(later - 60_000, "/")], later - 60_000);
        e.resleep_tick(later).await;
        assert_eq!(state(&e), (false, true, Some(iso(later + GRACE_MS))), "somebody was there a minute ago");
        let last = later + GRACE_MS;
        e.resleep_busy.store(true, Ordering::SeqCst);
        e.resleep_tick(last).await;
        assert!(!state(&e).0, "one round at a time");
        e.resleep_busy.store(false, Ordering::SeqCst);
        e.resleep_tick(last).await;
        assert_eq!(state(&e), (true, false, None));
        assert!(!e.resleep_busy.load(Ordering::SeqCst));

        // A site that can't show the sleep page loses the deadline and stays.
        set(&e, |s| (s.asleep, s.disabled, s.resleep, s.wake_until) = (false, true, true, Some(iso(last))));
        e.resleep_tick(last).await;
        assert_eq!(state(&e), (false, false, None));
    }

    /// A site `shop` whose hour ends at the returned time, last visited an hour before that.
    fn due(e: &Engine, tmp: &Path, site: Site) -> i64 {
        let root = tmp.join("projects/shop");
        std::fs::create_dir_all(&root).unwrap();
        let until = NOW;
        e.config.add_site(Site { name: "shop".into(), root, wake_until: Some(iso(until)), resleep: true, ..site }).unwrap();
        log(&e.data.logs(), "access.log", &[(until - 3_600_000, "/")], until - 3_600_000);
        until
    }

    async fn runs(e: &Engine, unit: &str) -> bool {
        let up = || e.supervisor.status(unit).is_some_and(|s| s.state == crate::services::supervisor::State::Running);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !up() && std::time::Instant::now() < until {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        up()
    }

    /// The web server refuses the config (any other site's own file is enough): the site stays
    /// awake, so what it runs has to run as well.
    #[tokio::test]
    async fn a_sleep_that_fails_starts_the_sites_processes_again() {
        let t = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(t.path());
        let wait = if cfg!(windows) { "ping -n 600 127.0.0.1" } else { "sleep 600" };
        let until = due(&e, t.path(), Site { processes: vec![serde_json::json!({ "id": "tick", "enabled": true, "command": wait, "restart": "never" })], ..Default::default() });
        e.sync_workers("shop").await;
        assert!(runs(&e, "process-shop-tick").await, "before");
        // The sleep page can't be written there.
        std::fs::create_dir_all(e.data.root().join("generated/sleep/shop/local.html")).unwrap();
        e.resleep_tick(until).await;
        assert_eq!(state(&e), (false, true, Some(iso(until + GRACE_MS))), "asked again later");
        let up = runs(&e, "process-shop-tick").await;
        e.supervisor.remove("process-shop-tick").await.unwrap();
        assert!(up, "an awake site runs its processes");
    }

    /// Vite and Next.js keep the page's connection open and log nothing while somebody edits.
    #[tokio::test]
    async fn an_open_page_keeps_a_dev_site_awake() {
        let t = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(t.path());
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let until = due(&e, t.path(), Site { command: Some("npm run dev".into()), proxy_port: Some(port), ..Default::default() });
        let page = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let held = server.accept().unwrap();
        e.resleep_tick(until).await;
        assert_eq!(state(&e), (false, true, Some(iso(until + GRACE_MS))), "a page is open");
        drop((page, held));
        e.resleep_tick(until + GRACE_MS).await;
        assert_eq!(state(&e), (true, false, None), "closed");
    }

    /// Its visitors are elsewhere, and the tunnel is no page of this computer: nothing here shows
    /// that somebody needs the site.
    #[tokio::test]
    async fn a_shared_site_is_not_put_to_sleep() {
        let t = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(t.path());
        let until = due(&e, t.path(), Site::default());
        e.shares.test_live("shop", "envkit", "shop-demo.envkit.net");
        e.resleep_tick(until).await;
        assert_eq!(state(&e), (false, true, Some(iso(until + GRACE_MS))), "shared");
        e.shares.test_set_status("shop", "stopped");
        e.resleep_tick(until + GRACE_MS).await;
        assert_eq!(state(&e), (true, false, None), "the share ended");
    }
}
