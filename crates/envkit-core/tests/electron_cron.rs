#![allow(clippy::unwrap_used, clippy::expect_used)]
//! The Electron app's cron.json, read and written by the Rust engine. The fixture was written
//! by the Electron registry itself : upsertCronJob, patchCronJob for a recorded run,
//! and an extra key. With ENVKIT_PARITY_OUT set, what these tests write is copied there, to be read
//! with Electron's parseCronFile.

use std::path::{Path, PathBuf};

use envkit_core::sites::cron::{self, Job};
use serde_json::{json, Value};

fn fixture() -> PathBuf {
    std::env::var_os("ENVKIT_CORE_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"))
        .join("electron-cron/cron.json")
}

fn copy() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("cron.json");
    std::fs::copy(fixture(), &p).unwrap();
    (d, p)
}

fn stored(p: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

#[test]
fn reads_electron_jobs() {
    let jobs = cron::load(&fixture()).unwrap();
    assert_eq!(jobs.len(), 3);
    assert_eq!((jobs[0].name.as_str(), jobs[0].site.as_deref(), jobs[0].enabled), ("Backup", Some("shop"), true));
    assert_eq!(jobs[0].extra["lastStatus"], json!("ok"));
    assert_eq!((jobs[1].cwd.as_deref(), jobs[1].enabled), (Some("/srv/tools"), false));
    assert_eq!(jobs[1].extra["notes"], json!("kept by a newer build"));
    assert_eq!(jobs[2].id, "legacy-job");
    // Ids Electron makes (UUIDs) pass the engine's own check, so these jobs can be edited.
    for j in &jobs {
        cron::validate(j).unwrap();
    }
}

#[test]
fn a_save_without_changes_writes_nothing() {
    let (_d, p) = copy();
    let before = std::fs::read(&p).unwrap();
    let jobs = cron::load(&p).unwrap();
    cron::save(&p, &jobs).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), before, "cron.json must stay byte-identical");
}

#[test]
fn editing_a_job_keeps_its_recorded_run_and_unknown_keys() {
    let (_d, p) = copy();
    let mut jobs = cron::load(&p).unwrap();
    jobs[1].enabled = true;
    jobs[1].schedule = "*/10 * * * *".into();
    cron::save(&p, &jobs).unwrap();
    let v = stored(&p);
    let ping = &v["jobs"][1];
    assert_eq!(ping["schedule"], json!("*/10 * * * *"));
    assert_eq!(ping["enabled"], json!(true));
    assert_eq!(ping["lastRunAt"], json!("2026-11-06T02:55:00.010Z"));
    assert_eq!(ping["lastExitCode"], json!(7));
    assert_eq!(ping["notes"], json!("kept by a newer build"));
    assert_eq!(ping["cwd"], json!("/srv/tools"));
    // The key order of the entry is the one Electron wrote.
    let keys: Vec<&String> = ping.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["id", "name", "schedule", "command", "cwd", "enabled", "lastRunAt", "lastStatus", "lastExitCode", "notes"]);
    // The other jobs are untouched.
    let orig = serde_json::from_str::<Value>(&std::fs::read_to_string(fixture()).unwrap()).unwrap();
    assert_eq!(v["jobs"][0], orig["jobs"][0]);
    assert_eq!(v["jobs"][2], orig["jobs"][2]);
}

#[test]
fn unlinking_and_clearing_cwd_remove_the_keys() {
    let (_d, p) = copy();
    let mut jobs = cron::load(&p).unwrap();
    jobs[0].site = None;
    jobs[1].cwd = None;
    cron::save(&p, &jobs).unwrap();
    let v = stored(&p);
    assert!(v["jobs"][0].get("site").is_none());
    assert!(v["jobs"][1].get("cwd").is_none());
}

#[test]
fn a_recorded_run_is_patched_onto_the_job() {
    let (_d, p) = copy();
    cron::patch(&p, "legacy-job", &[("lastRunAt", json!("2026-11-07T10:00:00.000Z")), ("lastStatus", json!("running"))]).unwrap();
    cron::patch(&p, "legacy-job", &[("lastExitCode", json!(0)), ("lastStatus", json!("ok"))]).unwrap();
    cron::patch(&p, "no-such-job", &[("lastStatus", json!("ok"))]).unwrap();
    let job = &stored(&p)["jobs"][2];
    assert_eq!((job["lastRunAt"].clone(), job["lastStatus"].clone(), job["lastExitCode"].clone()), (json!("2026-11-07T10:00:00.000Z"), json!("ok"), json!(0)));
    assert_eq!(stored(&p)["jobs"].as_array().unwrap().len(), 3);
    if let Ok(out) = std::env::var("ENVKIT_PARITY_OUT") {
        let to = Path::new(&out).join("cron");
        std::fs::create_dir_all(&to).unwrap();
        std::fs::copy(&p, to.join("cron.json")).unwrap();
    }
}

#[test]
fn older_and_odd_files_read_like_electron() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("cron.json");
    // A bare array (older builds), a non-boolean enabled, a blank site, an entry without an id.
    std::fs::write(&p, r#"[{"id":"a","schedule":"@hourly","command":"x","enabled":"yes","site":"  "},{"name":"no id"}]"#).unwrap();
    let jobs = cron::load(&p).unwrap();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].enabled && jobs[0].site.is_none() && jobs[0].name.is_empty());
    // A BOM and an empty file.
    std::fs::write(&p, "\u{feff}{\"jobs\":[]}").unwrap();
    assert!(cron::load(&p).unwrap().is_empty());
    std::fs::write(&p, "  \n").unwrap();
    assert!(cron::load(&p).unwrap().is_empty());
}

#[test]
fn a_corrupt_file_is_set_aside_not_overwritten() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("cron.json");
    std::fs::write(&p, "{ jobs: [").unwrap();
    assert!(cron::load(&p).unwrap().is_empty());
    assert!(!p.exists());
    let aside: Vec<String> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(aside.iter().any(|n| n.starts_with("cron.json.corrupt-")), "{aside:?}");
}

#[test]
fn working_folder_follows_electron() {
    let d = tempfile::tempdir().unwrap();
    let own = d.path().join("own");
    let site = d.path().join("site");
    let fallback = d.path().join("projects");
    for p in [&own, &site, &fallback] {
        std::fs::create_dir(p).unwrap();
    }
    let job = |cwd: Option<&Path>, linked: bool| Job {
        id: "j".into(),
        name: String::new(),
        schedule: "@daily".into(),
        command: "x".into(),
        cwd: cwd.map(|p| p.to_string_lossy().into_owned()),
        site: linked.then(|| "shop".to_string()),
        enabled: true,
        extra: Default::default(),
    };
    let gone = d.path().join("gone");
    assert_eq!(cron::resolve_cwd(&job(Some(&own), true), Some(&site), &fallback), Some(own.clone()));
    assert_eq!(cron::resolve_cwd(&job(Some(&gone), true), Some(&site), &fallback), Some(site.clone()));
    assert_eq!(cron::resolve_cwd(&job(None, false), None, &fallback), Some(fallback.clone()));
    // A linked job whose site is gone never runs elsewhere.
    assert_eq!(cron::resolve_cwd(&job(None, true), Some(&gone), &fallback), None);
    assert_eq!(cron::resolve_cwd(&job(None, true), None, &fallback), None);
}
