use super::*;

const HOUR: i64 = 3600;

fn tm(t: i64) -> Tm {
    let t = time::OffsetDateTime::from_unix_timestamp(t).unwrap();
    Tm { year: t.year(), second: t.second() as u32, minute: t.minute() as u32, hour: t.hour() as u32, dom: t.day() as u32, month: u8::from(t.month()) as u32, dow: t.weekday().number_days_from_sunday() as u32 }
}

/// Berlin in 2026: summer time from 29 March to 25 October, both at 01:00 UTC.
fn berlin(t: i64) -> Tm {
    tm(t + if (utc("2026-03-29 01:00")..utc("2026-10-25 01:00")).contains(&t) { 2 * HOUR } else { HOUR })
}

fn utc(s: &str) -> i64 {
    let n = |r: std::ops::Range<usize>| s[r].parse::<u8>().unwrap();
    let date = time::Date::from_calendar_date(s[0..4].parse().unwrap(), time::Month::try_from(n(5..7)).unwrap(), n(8..10)).unwrap();
    date.with_hms(n(11..13), n(14..16), 0).unwrap().assume_utc().unix_timestamp()
}

fn daily(time: &str) -> Schedule {
    let (hour, minute) = parse_time(time).unwrap();
    Schedule { id: "s1".into(), enabled: true, hour, minute, ..Schedule::new() }
}

/// Runs what is due at `now`, with success. Returns whether something was.
fn ran(state: &mut State, s: &Schedule, now: i64) -> bool {
    let Some(due) = state.due_now(s, now, &tm) else { return false };
    state.begin(due, now);
    state.made(1, json!({ "status": "ok" }), false);
    true
}

#[test]
fn a_daily_backup_is_due_once_from_its_time_on() {
    let s = Schedule { since: utc("2026-05-04 12:00"), ..daily("02:30") };
    let mut state = State::default();
    assert_eq!(s.next(utc("2026-05-04 12:00"), &tm), Some(utc("2026-05-05 02:30")));
    assert!(!ran(&mut state, &s, utc("2026-05-04 23:00")), "the time that passed before it was turned on is not made up for");
    assert!(!ran(&mut state, &s, utc("2026-05-05 02:29")));
    assert!(ran(&mut state, &s, utc("2026-05-05 02:30")));
    assert!(!ran(&mut state, &s, utc("2026-05-05 02:31")));
    assert!(!ran(&mut state, &s, utc("2026-05-06 02:29")));
    assert!(ran(&mut state, &s, utc("2026-05-06 02:30")));
    assert!(!ran(&mut State::default(), &Schedule { enabled: false, ..s }, utc("2026-05-06 02:30")));
}

#[test]
fn days_the_computer_was_off_make_one_backup() {
    let s = Schedule { since: utc("2026-05-04 12:00"), ..daily("02:30") };
    let mut state = State::default();
    assert!(ran(&mut state, &s, utc("2026-05-05 02:30")));
    assert!(ran(&mut state, &s, utc("2026-05-12 09:17")), "back after a week");
    assert!(!ran(&mut state, &s, utc("2026-05-12 09:18")));
    assert!(ran(&mut state, &s, utc("2026-05-13 02:30")), "and then at the usual time");
}

#[test]
fn a_weekly_backup_keeps_its_day() {
    // 2026-05-08 is a Friday.
    let s = Schedule { weekday: Some(5), since: utc("2026-05-04 12:00"), ..daily("18:00") };
    let mut state = State::default();
    assert_eq!(s.next(utc("2026-05-04 12:00"), &tm), Some(utc("2026-05-08 18:00")));
    assert!(!ran(&mut state, &s, utc("2026-05-08 17:59")));
    assert!(ran(&mut state, &s, utc("2026-05-08 18:00")));
    assert_eq!(s.next(utc("2026-05-08 18:00"), &tm), Some(utc("2026-05-15 18:00")));
    assert!(!ran(&mut state, &s, utc("2026-05-15 17:59")));
    assert!(ran(&mut state, &s, utc("2026-05-18 08:00")), "missed on Friday, made up for on Monday");
    assert!(!ran(&mut state, &s, utc("2026-05-22 17:59")));
    assert!(ran(&mut state, &s, utc("2026-05-22 18:00")), "Friday again");
}

#[test]
fn a_clock_change_neither_skips_nor_doubles_a_backup() {
    // 02:30 doesn't exist on 29 March: made at 03:00 summer time, the first minute after the gap.
    let s = daily("02:30");
    assert_eq!(s.next(utc("2026-03-28 12:00"), &berlin), Some(utc("2026-03-29 01:00")));
    assert_eq!(s.next(utc("2026-03-29 01:00"), &berlin), Some(utc("2026-03-30 00:30")));
    assert_eq!(s.previous(utc("2026-03-29 00:59"), &berlin), Some(utc("2026-03-28 01:30")));
    // It comes twice on 25 October: only the first counts.
    assert_eq!(s.next(utc("2026-10-24 12:00"), &berlin), Some(utc("2026-10-25 00:30")));
    assert_eq!(s.next(utc("2026-10-25 00:30"), &berlin), Some(utc("2026-10-26 01:30")));
    assert_eq!(s.previous(utc("2026-10-25 23:59"), &berlin), Some(utc("2026-10-25 00:30")));
    // Just after midnight on the day after a 23-hour day, and around midnight.
    let sunday = Schedule { weekday: Some(0), ..daily("12:00") };
    assert_eq!(sunday.previous(utc("2026-03-29 22:30"), &berlin), Some(utc("2026-03-29 10:00")));
    assert_eq!(daily("00:00").next(utc("2026-10-25 12:00"), &berlin), Some(utc("2026-10-25 23:00")));
    assert_eq!(daily("23:59").previous(utc("2026-03-29 22:10"), &berlin), Some(utc("2026-03-29 21:59")));
}

#[test]
fn a_failed_backup_is_tried_again_ever_more_rarely_until_the_next_is_due() {
    let s = Schedule { weekday: Some(5), since: utc("2026-05-04 12:00"), ..daily("18:00") };
    let (mut state, mut tries) = (State::default(), vec![]);
    let from = utc("2026-05-08 18:00");
    for minute in 0..7 * 24 * 60 {
        let now = from + minute * 60;
        if let Some(due) = state.due_now(&s, now, &tm) {
            assert_eq!(due, from);
            state.begin(due, now);
            state.failed(json!({ "status": "failed" }), now);
            tries.push(minute);
        }
    }
    assert_eq!(tries[..5], [0, 15, 75, 315, 315 + 24 * 60]);
    assert_eq!(tries.len(), 10);
    // The next Friday starts over.
    let now = from + 7 * DAY;
    let due = state.due_now(&s, now, &tm).unwrap();
    assert_eq!(due, now);
    state.begin(due, now);
    assert_eq!((state.tries, state.next_try), (1, now + 15 * 60));
}

#[test]
fn a_try_that_was_cut_off_waits_like_a_failed_one() {
    let s = Schedule { since: utc("2026-05-04 12:00"), ..daily("02:30") };
    let mut state = State::default();
    let now = utc("2026-05-05 02:30");
    let due = state.due_now(&s, now, &tm).unwrap();
    state.begin(due, now);
    let mut read = State::from_value(&state.to_value());
    assert_eq!(read, state);
    assert_eq!(read.due_now(&s, now + 60, &tm), None);
    assert_eq!(read.due_now(&s, now + 15 * 60, &tm), Some(due));
    read.try_again();
    assert_eq!(read.due_now(&s, now + 60, &tm), Some(due), "after the settings were changed");
}

#[test]
fn a_clock_that_was_ahead_does_not_stop_the_backups() {
    let s = Schedule { since: utc("2030-01-01 00:00"), ..daily("02:30") };
    let mut state = State { handled: utc("2030-01-02 02:30"), ..Default::default() };
    assert!(!ran(&mut state, &s, utc("2026-05-05 12:00")));
    assert!(ran(&mut state, &s, utc("2026-05-06 02:30")));
    let mut fresh = State::default();
    assert!(!ran(&mut fresh, &s, utc("2026-05-05 12:00")));
    assert!(ran(&mut fresh, &s, utc("2026-05-06 02:30")));
}

#[test]
fn trouble_is_told_once_and_again_after_a_week() {
    let now = utc("2026-05-05 02:30");
    let mut state = State::default();
    assert_eq!(state.untold(now), None);
    state.failed(json!({ "status": "failed" }), now);
    assert_eq!(state.untold(now).as_deref(), Some("failed"));
    state.told = Some(("failed".into(), now));
    state.failed(json!({ "status": "failed" }), now + HOUR);
    assert_eq!(state.untold(now + HOUR), None);
    assert_eq!(state.untold(now + 7 * DAY).as_deref(), Some("failed"));
    state.made(1, json!({ "status": "incomplete" }), true);
    assert_eq!(state.untold(now + HOUR).as_deref(), Some("incomplete"));
    state.made(1, json!({ "status": "ok" }), false);
    assert_eq!((state.untold(now + HOUR), state.told.clone()), (None, None));
}

#[test]
fn a_schedule_is_stored_and_read_back() {
    let abs = |p: &str| std::env::temp_dir().join(p);
    let mut s = Schedule { weekday: Some(3), keep: 4, since: 5, ..daily("07:05") };
    s.move_to(Some(abs("a")));
    s.move_to(Some(abs("b")));
    s.move_to(None);
    s.move_to(Some(abs("a")));
    assert_eq!((s.folder.clone(), s.earlier_folders.clone()), (Some(abs("a")), vec![abs("b")]));
    let v = s.to_value(Some(&json!({ "newer": 1, "id": "old" })));
    assert_eq!((v["newer"].clone(), v["every"].clone(), v["time"].clone(), v["weekday"].clone()), (json!(1), json!("weekly"), json!("07:05"), json!(3)));
    assert_eq!(Schedule::from_value(&v), Some(s));
    // What can't be read runs never, and never into another folder.
    for (key, bad) in [("time", json!("7:5")), ("time", json!("24:00")), ("every", json!("hourly")), ("weekday", json!(7)), ("folder", json!("relative")), ("folder", json!(1)), ("id", json!(""))] {
        let mut v = v.clone();
        v[key] = bad;
        assert_eq!(Schedule::from_value(&v), None, "{v}");
    }
}

#[test]
fn states_of_schedules_that_are_gone_are_dropped() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("backup-schedules.json");
    let ids = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let state = State { handled: 9, ..Default::default() };
    save_state(&file, "a", &state, &ids(&["a", "b"])).unwrap();
    save_state(&file, "b", &state, &ids(&["a", "b"])).unwrap();
    forget_others(&file, &ids(&["b"])).unwrap();
    let all = load_states(&file).unwrap();
    assert_eq!((all.keys().cloned().collect::<Vec<_>>(), state_of(&all, "b"), state_of(&all, "a")), (ids(&["b"]), state, State::default()));
    std::fs::write(&file, "{ broken").unwrap();
    assert!(load_states(&file).unwrap().is_empty());
}

/// An archive as a backup leaves it; `auto`: (schedule, incomplete).
fn archive(folder: &Path, name: &str, created: &str, auto: Option<(&str, bool)>) -> PathBuf {
    use std::io::Write;
    let path = folder.join(name);
    let mut m = json!({ "version": 1, "site": { "name": "shop" }, "createdAt": created, "databases": [] });
    if let Some((id, incomplete)) = auto {
        m["automatic"] = json!({ "schedule": id });
        if incomplete {
            m["automatic"]["incomplete"] = json!(true);
        }
    }
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    zip.start_file("manifest.json", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(m.to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
    path
}

fn names(folder: &Path) -> Vec<String> {
    let mut n: Vec<String> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    n.sort();
    n
}

fn folder(path: &Path) -> Folder {
    Folder { path: path.to_path_buf(), site: "shop".into(), ours: false, free: |_| None }
}

#[test]
fn only_the_schedules_own_old_backups_are_deleted() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path();
    let auto = |day: u32, id: &str, incomplete: bool| archive(f, &format!("shop-202605{day:02}-020000-auto.zip"), &format!("2026-05-{day:02}T02:00:00.000Z"), Some((id, incomplete)));
    for day in 1..=4 {
        auto(day, "s1", false);
    }
    auto(5, "s1", true);
    let new = auto(6, "s1", false);
    let kept = [
        archive(f, "shop-20260101-020000.zip", "2026-01-01T02:00:00.000Z", None),
        // By hand under a schedule's name, another schedule's, one the user renamed or copied.
        archive(f, "shop-20260102-020000-auto.zip", "2026-01-02T02:00:00.000Z", None),
        archive(f, "shop-20260103-020000-auto.zip", "2026-01-03T02:00:00.000Z", Some(("s2", false))),
        archive(f, "before the relaunch.zip", "2026-01-04T02:00:00.000Z", Some(("s1", false))),
        archive(f, "shop-20260105-020000-auto (1).zip", "2026-01-05T02:00:00.000Z", Some(("s1", false))),
        archive(f, "shop-old-20260105-020000-auto.zip", "2026-01-05T02:00:00.000Z", Some(("s1", false))),
    ];
    std::fs::write(f.join("shop-20260106-020000-auto.zip"), "not an archive").unwrap();
    std::fs::write(f.join("notes.txt"), "mine").unwrap();
    std::fs::create_dir(f.join("shop-20260107-020000-auto.zip")).unwrap();

    let (gone, not_deleted) = prune(&folder(f), "s1", 3, &new).unwrap();
    assert_eq!(not_deleted, None);
    assert_eq!(gone.len(), 2, "{gone:?}");
    let left = names(f);
    for p in &kept {
        assert!(p.exists(), "{}", p.display());
    }
    for n in ["notes.txt", "shop-20260106-020000-auto.zip", "shop-20260107-020000-auto.zip", "shop-20260503-020000-auto.zip", "shop-20260504-020000-auto.zip", "shop-20260505-020000-auto.zip", "shop-20260506-020000-auto.zip"] {
        assert!(left.contains(&n.to_string()), "{n}: {left:?}");
    }

    // One without its database replaces no complete one.
    let new = auto(7, "s1", true);
    assert_eq!(prune(&folder(f), "s1", 1, &new).unwrap().0, [f.join("shop-20260505-020000-auto.zip")]);
    // The new one is gone (the drive was pulled out): nothing is deleted.
    std::fs::remove_file(&new).unwrap();
    assert!(prune(&folder(f), "s1", 1, &new).is_err());
    assert!(f.join("shop-20260503-020000-auto.zip").exists());
}

#[test]
fn a_folder_is_checked_before_a_backup() {
    let d = tempfile::tempdir().unwrap();
    let gone = d.path().join("drive").join("shop");
    assert_eq!(folder(&gone).prepare(0), Err(Problem::FolderMissing(gone.clone())));
    assert!(!gone.exists(), "a missing drive's folder is not made");
    let ours = Folder { ours: true, ..folder(&gone) };
    assert_eq!(ours.prepare(0), Ok(gone.clone()));
    let tight = Folder { free: |_| Some(RESERVE + 10), ..folder(&gone) };
    assert_eq!(tight.prepare(10), Ok(gone.clone()));
    assert_eq!(tight.prepare(11), Err(Problem::DiskFull { folder: gone, free: RESERVE + 10, need: RESERVE + 11 }));
}

/// An old backup that can't be deleted is said, and doesn't keep the others.
#[test]
fn an_old_backup_that_stays_is_reported() {
    struct Held(Vec<site_backup::Made>);
    impl Destination for Held {
        fn prepare(&self, _: u64) -> Result<PathBuf, Problem> {
            Ok(PathBuf::new())
        }
        fn keep(&self, built: PathBuf) -> Result<PathBuf, Problem> {
            Ok(built)
        }
        fn made(&self, _: &str) -> Result<Vec<site_backup::Made>, String> {
            Ok(self.0.clone())
        }
        fn remove(&self, b: &site_backup::Made) -> Result<(), String> {
            if b.path == Path::new("b") { Err("b is in use".into()) } else { Ok(()) }
        }
    }
    let made = |p: &str, day: u32| site_backup::Made { path: p.into(), created: format!("2026-05-0{day}T02:00:00Z"), incomplete: false };
    let held = Held(vec![made("a", 1), made("b", 2), made("c", 3)]);
    assert_eq!(prune(&held, "s1", 1, Path::new("c")).unwrap(), (vec![PathBuf::from("a")], Some("b is in use".into())));
}

/// Settings saved while a backup runs clear its tries; when it then fails, it still waits.
#[test]
fn a_backup_that_fails_after_the_settings_were_saved_waits() {
    let mut state = State::default();
    state.begin(100, 100);
    state.try_again();
    state.failed(json!({ "status": "failed" }), 200);
    assert_eq!((state.tries, state.next_try), (1, 200 + WAITS[0]));
}
