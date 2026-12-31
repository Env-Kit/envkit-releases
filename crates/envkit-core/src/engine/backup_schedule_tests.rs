use std::sync::atomic::AtomicI64;

use super::*;

const DAY: i64 = 24 * 60 * 60;

/// UTC, whatever zone the computer is in.
fn utc(t: i64) -> Tm {
    let t = time::OffsetDateTime::from_unix_timestamp(t).unwrap();
    Tm { year: t.year(), second: t.second() as u32, minute: t.minute() as u32, hour: t.hour() as u32, dom: t.day() as u32, month: u8::from(t.month()) as u32, dow: t.weekday().number_days_from_sunday() as u32 }
}

struct Fixture {
    e: Arc<Engine>,
    now: Arc<AtomicI64>,
    clock: Clock,
    tmp: tempfile::TempDir,
}

impl Fixture {
    /// The sites `names`, each with one file, and a clock that stands still.
    fn new(names: &[&str]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let e = crate::test_engine::engine(tmp.path());
        let sites: Vec<Site> = names
            .iter()
            .map(|name| {
                let root = tmp.path().join("projects").join(name);
                std::fs::create_dir_all(&root).unwrap();
                std::fs::write(root.join("index.html"), "one").unwrap();
                Site { name: name.to_string(), root, framework: Some("generic".into()), ..Default::default() }
            })
            .collect();
        e.config
            .update(|c| {
                c.sites = sites.clone();
                Ok(())
            })
            .unwrap();
        let now = Arc::new(AtomicI64::new(unix_now()));
        let n = now.clone();
        Self { e, now, clock: Clock { now: Box::new(move || n.load(Ordering::SeqCst)), local: utc }, tmp }
    }

    async fn after(&self, secs: i64) {
        self.now.fetch_add(secs, Ordering::SeqCst);
        self.e.backup_tick(&self.clock).await;
    }

    async fn set(&self, name: &str, patch: Value) -> Value {
        self.e.set_backup_schedule(name, &patch).await.unwrap()
    }

    async fn list(&self, name: &str) -> Vec<Value> {
        self.e.list_site_backups(name).await.unwrap()["backups"].as_array().unwrap().clone()
    }

    async fn last(&self, name: &str) -> Value {
        self.e.backup_schedule(name, true).await.unwrap()["last"].clone()
    }

    fn drive(&self) -> PathBuf {
        let d = self.tmp.path().join("drive");
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}

fn leftovers(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.ends_with(".zip")).collect()
}

/// The whole way: turned on, made at its time, listed as automatic, restored like any other.
#[tokio::test(flavor = "multi_thread")]
async fn an_automatic_backup_is_made_and_restores() {
    let f = Fixture::new(&["shop"]);
    let index = f.tmp.path().join("projects").join("shop").join("index.html");
    let off = f.e.backup_schedule("shop", true).await.unwrap();
    assert_eq!((off["enabled"].clone(), off["keep"].clone(), off["every"].clone(), off["last"].clone()), (json!(false), json!(7), json!("daily"), Value::Null));
    f.after(2 * DAY).await;
    assert!(f.list("shop").await.is_empty(), "off by default");

    let on = f.set("shop", json!({ "enabled": true, "time": "03:00", "keep": 2 })).await;
    assert_eq!((on["enabled"].clone(), on["time"].clone(), on["next"].is_string()), (json!(true), json!("03:00"), true), "{on}");
    let by_hand = f.e.backup_site("shop", None).await.unwrap();
    f.after(DAY).await;
    let last = f.last("shop").await;
    assert_eq!(last["status"], "ok", "{last}");
    let zip = last["path"].as_str().unwrap().to_string();
    let all = f.list("shop").await;
    assert_eq!(all.iter().map(|b| (b["automatic"].clone(), b["path"].clone())).collect::<Vec<_>>(), [(json!(true), json!(zip)), (json!(false), by_hand["path"].clone())]);
    assert_eq!(last["size"], all[0]["size"]);

    std::fs::write(&index, "two").unwrap();
    f.e.restore_site_backup("shop", &zip, true, true).await.unwrap();
    assert_eq!(std::fs::read_to_string(&index).unwrap(), "one");

    // Many days: the newest two of the schedule stay, and the one made by hand.
    for _ in 0..4 {
        f.after(DAY).await;
    }
    let all = f.list("shop").await;
    assert_eq!(all.iter().filter(|b| b["automatic"] == true).count(), 2, "{all:?}");
    assert!(all.iter().any(|b| b["path"] == by_hand["path"]) && !Path::new(&zip).exists());
    assert_eq!(leftovers(&site_backup::dir(f.e.data.root(), "shop")), Vec::<String>::new());
}

/// The drive is unplugged: nothing is written elsewhere, nothing deleted, one notice; and it works
/// again once the drive is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_missing_folder_fails_the_backup_and_keeps_the_old_ones() {
    let f = Fixture::new(&["shop"]);
    let drive = f.drive();
    let set = f.set("shop", json!({ "enabled": true, "keep": 1, "folder": drive })).await;
    let folder = drive.join("shop");
    assert_eq!((set["folder"].clone(), set["folderOk"].clone()), (json!(folder), json!(true)));
    f.after(DAY).await;
    let old = f.last("shop").await["path"].clone();
    assert_eq!(f.list("shop").await[0]["path"], old, "listed from the drive");

    f.e.windows_listening.fetch_add(1, Ordering::SeqCst);
    let mut events = f.e.subscribe();
    let unplugged = f.tmp.path().join("unplugged");
    std::fs::rename(&drive, &unplugged).unwrap();
    f.after(DAY).await;
    let last = f.last("shop").await;
    assert_eq!((last["status"].clone(), last["error"]["code"].clone(), last["error"]["folder"].clone()), (json!("failed"), json!("folderMissing"), json!(folder)));
    assert!(!drive.exists() && !site_backup::dir(f.e.data.root(), "shop").exists());
    // The tries in between say nothing new.
    for _ in 0..5 {
        f.after(20 * 60).await;
    }
    f.after(DAY).await;
    let mut notices = vec![];
    while let Ok(ev) = events.try_recv() {
        if let Event::Warning(w) = ev {
            notices.push(w);
        }
    }
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!((notices[0]["source"].clone(), notices[0]["route"].clone()), (json!("backup"), json!("/sites/shop?tab=backups")));

    std::fs::rename(&unplugged, &drive).unwrap();
    assert!(Path::new(old.as_str().unwrap()).exists());
    f.after(60).await;
    assert_eq!(f.last("shop").await["status"], "failed", "not before its next try");
    f.after(20 * 60).await;
    assert_eq!(f.last("shop").await["status"], "ok");
    assert_eq!(f.list("shop").await.len(), 1);
}

/// A backup that fails while it is made (a file that can't be read back into it) leaves the old one.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_backup_keeps_the_old_ones() {
    let f = Fixture::new(&["shop"]);
    f.set("shop", json!({ "enabled": true, "keep": 1 })).await;
    f.after(DAY).await;
    let old = f.last("shop").await["path"].clone();
    let root = f.tmp.path().join("projects").join("shop");
    std::fs::rename(&root, root.with_file_name("moved")).unwrap();
    f.after(DAY).await;
    let last = f.last("shop").await;
    assert_eq!((last["status"].clone(), last["error"]["code"].clone()), (json!("failed"), json!("other")), "{last}");
    assert_eq!(f.list("shop").await.iter().map(|b| b["path"].clone()).collect::<Vec<_>>(), [old]);
    assert_eq!(leftovers(&site_backup::dir(f.e.data.root(), "shop")), Vec::<String>::new());
}

/// A `DATABASE_URL` database EnvKit doesn't have is left out, as by hand; but that is not a
/// complete backup, and it takes no complete one's place.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_without_its_database_is_not_called_complete() {
    let f = Fixture::new(&["shop"]);
    f.set("shop", json!({ "enabled": true, "keep": 1 })).await;
    f.after(DAY).await;
    let complete = f.last("shop").await["path"].clone();
    std::fs::write(f.tmp.path().join("projects").join("shop").join(".env"), "DATABASE_URL=postgresql://app:pw@127.0.0.1:5432/app\n").unwrap();
    f.after(DAY).await;
    f.after(DAY).await;
    let last = f.last("shop").await;
    assert_eq!(last["status"], "incomplete", "{last}");
    assert!(last["reason"].as_str().unwrap().contains("PostgreSQL"), "{last}");
    let all = f.list("shop").await;
    assert_eq!(all.iter().map(|b| (b["path"].clone(), b["incomplete"].clone())).collect::<Vec<_>>(), [(last["path"].clone(), json!(true)), (complete, json!(false))]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_site_leaves_no_schedule_and_keeps_its_backups() {
    let f = Fixture::new(&["shop", "blog"]);
    for name in ["shop", "blog"] {
        f.set(name, json!({ "enabled": true })).await;
    }
    f.after(DAY).await;
    let zip = f.last("shop").await["path"].as_str().unwrap().to_string();
    let states = || bs::load_states(&f.e.backup_states_file()).unwrap().len();
    assert_eq!(states(), 2);
    f.e.config.remove_site("shop").unwrap();
    f.after(DAY).await;
    assert_eq!(states(), 1);
    assert!(Path::new(&zip).exists());
    assert_eq!(leftovers(Path::new(&zip).parent().unwrap()).len(), 0);
    assert!(!std::fs::read_to_string(f.e.config.files()[1]).unwrap().contains("\"shop\""));
}

/// Two at once would write the same archive, or read a folder that a restore is replacing.
#[tokio::test(flavor = "multi_thread")]
async fn one_backup_of_a_site_at_a_time() {
    let f = Fixture::new(&["shop"]);
    f.set("shop", json!({ "enabled": true })).await;
    let busy = f.e.backups.enter("shop").unwrap();
    let e = f.e.backup_site("shop", None).await.unwrap_err();
    assert_eq!(e, "A backup or restore of shop is running. Try again when it is done.");
    f.after(DAY).await;
    assert!(f.last("shop").await.is_null(), "it waits, and that is no failure");
    drop(busy);
    f.after(60).await;
    assert_eq!(f.last("shop").await["status"], "ok");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_schedules_settings_are_checked() {
    let f = Fixture::new(&["shop", "blog"]);
    let set = |p: Value| f.e.set_backup_schedule("shop", Box::leak(Box::new(p)));
    for bad in [json!({ "every": "hourly" }), json!({ "time": "25:00" }), json!({ "keep": 0 }), json!({ "keep": 101 }), json!({ "every": "weekly", "weekday": 7 }), json!({ "folder": "backups" }), json!({ "folder": f.tmp.path().join("nowhere") })] {
        assert!(set(bad.clone()).await.is_err(), "{bad}");
    }
    let projects = f.tmp.path().join("projects");
    std::fs::create_dir_all(projects.join("blog").join("files")).unwrap();
    for inside in [projects.join("shop"), projects.join("blog").join("files"), projects.clone()] {
        let e = set(json!({ "folder": inside })).await.unwrap_err();
        assert!(e.contains("outside of your sites"), "{e}");
    }
    assert!(f.e.config.get().sites.iter().all(|s| s.backup_schedule.is_none()));

    // Another folder: the backups in the first one are still listed.
    let (one, two) = (f.drive(), f.tmp.path().join("two"));
    std::fs::create_dir_all(&two).unwrap();
    set(json!({ "enabled": true, "every": "weekly", "weekday": 1, "folder": one })).await.unwrap();
    f.after(7 * DAY).await;
    let v = set(json!({ "folder": two })).await.unwrap();
    assert_eq!((v["weekday"].clone(), v["every"].clone(), v["folder"].clone()), (json!(1), json!("weekly"), json!(two.join("shop"))));
    assert_eq!(f.list("shop").await.len(), 1);
    // It can be turned off while the drive is away, not on.
    std::fs::remove_dir_all(&two).unwrap();
    assert_eq!(set(json!({ "enabled": false })).await.unwrap()["folderOk"], false);
    assert!(set(json!({ "enabled": true })).await.is_err());
}

/// The same due time would be backed up again every minute, and each new one would push out an
/// older one.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_made_while_the_state_cannot_be_kept() {
    let f = Fixture::new(&["shop"]);
    f.set("shop", json!({ "enabled": true, "keep": 1 })).await;
    let id = schedule_id(&f.e.config.get().sites[0]).unwrap().to_string();
    let file = f.e.backup_states_file();
    f.e.windows_listening.fetch_add(1, Ordering::SeqCst);
    let mut events = f.e.subscribe();
    // A folder in its place can't be read or written.
    std::fs::create_dir_all(&file).unwrap();
    f.after(DAY).await;
    f.after(60).await;
    let last = f.last("shop").await;
    assert_eq!(last["status"], "failed", "{last}");
    assert!(last["error"]["message"].as_str().unwrap().contains("couldn't note it"), "{last}");
    assert!(f.list("shop").await.is_empty());
    let mut notices = 0;
    while let Ok(ev) = events.try_recv() {
        notices += usize::from(matches!(ev, Event::Warning(_)));
    }
    assert_eq!(notices, 1);

    // Known but not writable: a try is counted once, not every minute.
    f.e.backups.states.guard().unsaved.insert(id.clone(), State::default());
    for _ in 0..3 {
        f.after(60).await;
    }
    let tries = f.e.backups.states.guard().unsaved[&id].tries;
    assert_eq!((tries, f.list("shop").await.len()), (1, 0));

    std::fs::remove_dir(&file).unwrap();
    f.after(20 * 60).await;
    assert_eq!(f.last("shop").await["status"], "ok");
    assert_eq!(f.list("shop").await.len(), 1);
    assert!(file.is_file() && f.e.backups.states.guard().unsaved.is_empty());

    // The result of one that was made is not lost, so it is not made twice.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(&file).unwrap();
    let begun = State { due: 5, tries: 1, ..Default::default() };
    f.e.change_backup_state(&id, Some(begun), |s| s.made(1, json!({ "status": "ok" }), false)).await.unwrap_err();
    assert_eq!(f.e.shown_backup_state(&id).await.handled, 5);
}

/// Also once there is a backup whose size says how much room the next one needs.
#[tokio::test(flavor = "multi_thread")]
async fn a_site_folder_that_does_not_answer_fails_only_its_own_backup() {
    let f = Fixture::new(&["shop", "blog"]);
    for name in ["shop", "blog"] {
        f.set(name, json!({ "enabled": true })).await;
    }
    f.after(DAY).await;
    let root = f.tmp.path().join("projects").join("shop");
    f.e.backups.silent.guard().insert(root.clone());
    f.after(DAY).await;
    let last = f.last("shop").await;
    assert_eq!((last["error"]["code"].clone(), last["error"]["folder"].clone()), (json!("siteSilent"), json!(root)), "{last}");
    assert_eq!((f.list("shop").await.len(), f.list("blog").await.len()), (1, 2));
}

/// The save that waits for its folder doesn't put the other one's settings back.
#[tokio::test(flavor = "multi_thread")]
async fn saves_at_the_same_time_keep_each_other() {
    let f = Fixture::new(&["shop"]);
    let (folder, time) = (json!({ "enabled": true, "folder": f.drive() }), json!({ "time": "04:15", "keep": 3 }));
    let (a, b) = tokio::join!(f.e.set_backup_schedule("shop", &folder), f.e.set_backup_schedule("shop", &time));
    a.unwrap();
    b.unwrap();
    let s = f.e.backup_schedule("shop", false).await.unwrap();
    assert_eq!((s["enabled"].clone(), s["folder"].clone(), s["time"].clone(), s["keep"].clone()), (json!(true), json!(f.drive().join("shop")), json!("04:15"), json!(3)));
}
