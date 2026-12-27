//! "Rate EnvKit" (Electron's main/feedback.ts + the parts of main/analytics.ts it uses): the
//! feedback state in machine-state.json, and a send as one `feedback` event to the analytics
//! backend's /v1/events, registering first (challenge + proof-of-work, identity in
//! `<data>/analytics.json`) when this install has no identity.
//!
//! The gate, the backend and the client are telemetry.rs (initAnalytics's).

use std::path::Path;

use serde_json::{json, Value};

use crate::base::machine_state as state;
pub use crate::app::telemetry::{identity_file, telemetry_enabled};
use crate::app::telemetry::post_event;

/// getFeedbackState, plus what the "should we ask now" rule reads (the rule itself is the
/// renderer's lib/feedback-ask.ts): when this install was first seen, on how many different days
/// the window was used, whether the user has had a real success (a site or a running service),
/// and the "Later" snooze. All local (machine-state.json), never sent anywhere.
pub fn state(data: &Path) -> Value {
    let num = |k: &str| state::read(data, k).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0) as u64;
    json!({
        "given": state::read(data, "FeedbackGiven").as_deref() == Some("1"),
        "prompted": state::read(data, "FeedbackPrompted").as_deref() == Some("1"),
        "lastSentMs": num("FeedbackLastSent"),
        "firstSeenMs": num(FIRST_SEEN),
        "activeDays": num(ACTIVE_DAYS),
        "hadSuccess": state::read(data, SUCCESS).as_deref() == Some("1"),
        "snoozeUntilMs": num(SNOOZE_UNTIL),
        "snoozeCount": num(SNOOZE_COUNT),
        "starPrompt": star_prompt(data),
    })
}

/// The state plus `telemetry` ([`crate::app::telemetry::telemetry_status`]): whether a send can go out
/// now, so the card never asks when it can't send and says why when opened by hand.
pub fn with_telemetry(mut state: Value) -> Value {
    state["telemetry"] = json!(crate::app::telemetry::telemetry_status());
    state
}

const FIRST_SEEN: &str = "FeedbackFirstSeen";
const ACTIVE_DAYS: &str = "FeedbackActiveDays";
const LAST_DAY: &str = "FeedbackLastDay";
const SEEN_VERSION: &str = "FeedbackSeenVersion";
const SUCCESS: &str = "FeedbackSuccess";
const SNOOZE_UNTIL: &str = "FeedbackSnoozeUntil";
const SNOOZE_COUNT: &str = "FeedbackSnoozeCount";
const STAR_PROMPT: &str = "StarPrompt";
const DAY_MS: u64 = 86_400_000;

/// How the one-time "Star EnvKit on GitHub" card ended: shown (not answered yet), dismissed ("Not
/// now"), clicked (opened the repo page) or starred (through the GitHub CLI).
pub const STAR_PROMPT_OUTCOMES: &[&str] = &["shown", "dismissed", "clicked", "starred"];

/// The star card's outcome, or null when it was never shown. Any value means "never again".
fn star_prompt(data: &Path) -> Value {
    state::read(data, STAR_PROMPT).filter(|v| STAR_PROMPT_OUTCOMES.contains(&v.as_str())).map(Value::from).unwrap_or(Value::Null)
}

/// Records the star card's outcome (one flag for both of its triggers). A later outcome replaces
/// "shown"; an answer is never replaced by "shown" again. False for an unknown outcome.
pub fn mark_star_prompt(data: &Path, outcome: &str) -> bool {
    if !STAR_PROMPT_OUTCOMES.contains(&outcome) {
        return false;
    }
    let answered = state::read(data, STAR_PROMPT).is_some_and(|v| v != "shown" && STAR_PROMPT_OUTCOMES.contains(&v.as_str()));
    if !(outcome == "shown" && answered) {
        state::write(data, STAR_PROMPT, outcome);
    }
    true
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The window loaded (`active: false`) or was looked at (`active: true`). Records the first-seen
/// time once (an install that predates it takes its InstalledAt marker), counts a new (UTC) day
/// as one more active day when `active`, and reports `freshVersion: true` when this app version
/// had not been seen before: the first session after an install or an update. The state, plus
/// `freshVersion`.
pub fn touch(data: &Path, active: bool, version: &str, now: u64) -> Value {
    if state::read(data, FIRST_SEEN).is_none() {
        let installed = state::read(data, "InstalledAt")
            .and_then(|s| crate::base::iso_time::parse_iso_ms(&s))
            .filter(|ms| *ms > 0 && (*ms as u64) <= now)
            .map(|ms| ms as u64);
        state::write(data, FIRST_SEEN, &installed.unwrap_or(now).to_string());
    }
    if active {
        let day = now / DAY_MS;
        let last = state::read(data, LAST_DAY).and_then(|v| v.parse::<u64>().ok());
        if last != Some(day) {
            let days = state::read(data, ACTIVE_DAYS).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            state::write(data, ACTIVE_DAYS, &(days + 1).to_string());
            state::write(data, LAST_DAY, &day.to_string());
        }
    }
    let fresh = state::read(data, SEEN_VERSION).as_deref() != Some(version);
    if fresh {
        state::write(data, SEEN_VERSION, version);
    }
    let mut out = state(data);
    out["freshVersion"] = json!(fresh);
    out
}

/// The user had a real success (a site exists or a service ran). Sticky.
pub fn mark_success(data: &Path) {
    if state::read(data, SUCCESS).as_deref() != Some("1") {
        state::write(data, SUCCESS, "1");
    }
}

/// "Later": ask again no sooner than `days` from now; counts the snoozes.
pub fn snooze(data: &Path, days: u64, now: u64) {
    let count = state::read(data, SNOOZE_COUNT).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    state::write(data, SNOOZE_UNTIL, &(now + days.clamp(1, 365) * DAY_MS).to_string());
    state::write(data, SNOOZE_COUNT, &(count + 1).to_string());
}

/// markFeedbackPrompted: never ask on its own again (Electron's marker, kept as is).
pub fn mark_prompted(data: &Path) {
    state::write(data, "FeedbackPrompted", "1");
}

/// sendFeedback: `{ok}` or `{ok: false, error}`; never an op error.
pub fn send(data: &Path, input: &Value) -> Value {
    let raw = input.get("rating").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())));
    let Some(raw) = raw.filter(|r| r.is_finite() && (1.0..=5.0).contains(r)) else {
        return json!({ "ok": false, "error": "Pick a rating first." });
    };
    if !telemetry_enabled() {
        return json!({ "ok": false, "error": "Telemetry is disabled." });
    }
    let rating = raw.round().clamp(1.0, 5.0) as u8;
    let message: String = input.get("message").and_then(Value::as_str).unwrap_or_default().chars().take(1800).collect::<String>().trim().to_string();
    if post_event(data, "feedback", json!({ "rating": rating, "message": message })) {
        state::write(data, "FeedbackGiven", "1");
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        state::write(data, "FeedbackLastSent", &ms.to_string());
        json!({ "ok": true })
    } else {
        json!({ "ok": false, "error": "Could not send feedback. Try again later." })
    }
}

/// sendFeatureRequest: the same event, `kind: 'feature'`, no rating.
pub fn request_feature(data: &Path, input: &Value) -> Value {
    if !telemetry_enabled() {
        return json!({ "ok": false, "error": "Telemetry is disabled." });
    }
    let title: String = input.get("title").and_then(Value::as_str).unwrap_or_default().chars().take(140).collect::<String>().trim().to_string();
    if title.is_empty() {
        return json!({ "ok": false, "error": "Describe the feature first." });
    }
    let details: String = input.get("details").and_then(Value::as_str).unwrap_or_default().chars().take(1600).collect::<String>().trim().to_string();
    let message = if details.is_empty() { title } else { format!("{title}\n\n{details}") };
    if post_event(data, "feedback", json!({ "kind": "feature", "rating": 0, "message": message })) {
        json!({ "ok": true })
    } else {
        json!({ "ok": false, "error": "Could not send the request. Try again later." })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_status_names_the_reason() {
        use crate::app::telemetry::{gate, status_of};
        for env_off in [false, true] {
            for user_off in [false, true] {
                for sends in [false, true] {
                    let st = status_of(env_off, user_off, sends);
                    assert_eq!(st == "on", gate(env_off, user_off, sends, false), "{env_off} {user_off} {sends}");
                }
            }
        }
        assert_eq!(status_of(true, true, true), "env");
        assert_eq!(status_of(false, true, false), "build");
        assert_eq!(status_of(false, true, true), "off");
        assert_eq!(with_telemetry(json!({"given": false}))["telemetry"].as_str().map(|s| ["on", "off", "env", "build"].contains(&s)), Some(true));
    }

    #[test]
    fn state_reads_electrons_markers() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            state(d.path()),
            json!({"given": false, "prompted": false, "lastSentMs": 0, "firstSeenMs": 0, "activeDays": 0, "hadSuccess": false, "snoozeUntilMs": 0, "snoozeCount": 0, "starPrompt": null})
        );
        mark_prompted(d.path());
        state::write(d.path(), "FeedbackLastSent", "1700000000000");
        let s = state(d.path());
        assert_eq!((s["prompted"].clone(), s["lastSentMs"].clone()), (json!(true), json!(1700000000000u64)));
    }

    #[test]
    fn touch_counts_days_versions_and_takes_the_install_time() {
        let d = tempfile::tempdir().unwrap();
        let day0 = 20_000 * DAY_MS;
        state::write(d.path(), "InstalledAt", &crate::services::installer::iso_ms(day0 - 5 * DAY_MS));
        // Launched hidden (login item): first seen from InstalledAt, no active day, a fresh version.
        let s = touch(d.path(), false, "1.0.3", day0);
        assert_eq!((s["firstSeenMs"].as_u64(), s["activeDays"].as_u64(), s["freshVersion"].as_bool()), (Some(day0 - 5 * DAY_MS), Some(0), Some(true)));
        // Same version again: not fresh; two looks on one day count once.
        let s = touch(d.path(), true, "1.0.3", day0 + 1000);
        assert_eq!((s["activeDays"].as_u64(), s["freshVersion"].as_bool()), (Some(1), Some(false)));
        assert_eq!(touch(d.path(), true, "1.0.3", day0 + 2000)["activeDays"].as_u64(), Some(1));
        assert_eq!(touch(d.path(), true, "1.0.3", day0 + DAY_MS)["activeDays"].as_u64(), Some(2));
        // An update is fresh once.
        assert_eq!(touch(d.path(), true, "1.0.4", day0 + DAY_MS)["freshVersion"].as_bool(), Some(true));
        assert_eq!(touch(d.path(), true, "1.0.4", day0 + DAY_MS)["freshVersion"].as_bool(), Some(false));
    }

    #[test]
    fn first_seen_is_now_without_an_install_marker_and_never_moves() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(touch(d.path(), true, "1", 5 * DAY_MS)["firstSeenMs"].as_u64(), Some(5 * DAY_MS));
        assert_eq!(touch(d.path(), true, "1", 9 * DAY_MS)["firstSeenMs"].as_u64(), Some(5 * DAY_MS));
    }

    #[test]
    fn success_and_snooze_persist() {
        let d = tempfile::tempdir().unwrap();
        mark_success(d.path());
        snooze(d.path(), 14, 1000);
        let s = state(d.path());
        assert_eq!((s["hadSuccess"].as_bool(), s["snoozeUntilMs"].as_u64(), s["snoozeCount"].as_u64()), (Some(true), Some(1000 + 14 * DAY_MS), Some(1)));
        snooze(d.path(), 14, 2000);
        assert_eq!(state(d.path())["snoozeCount"].as_u64(), Some(2));
    }

    #[test]
    fn the_star_prompt_is_one_flag_that_keeps_the_answer() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(state(d.path())["starPrompt"], Value::Null);
        assert!(!mark_star_prompt(d.path(), "maybe"));
        assert_eq!(state(d.path())["starPrompt"], Value::Null);
        assert!(mark_star_prompt(d.path(), "shown"));
        assert_eq!(state(d.path())["starPrompt"], json!("shown"));
        assert!(mark_star_prompt(d.path(), "dismissed"));
        assert_eq!(state(d.path())["starPrompt"], json!("dismissed"));
        // Shown again (a second trigger in a race) never forgets the answer.
        assert!(mark_star_prompt(d.path(), "shown"));
        assert_eq!(state(d.path())["starPrompt"], json!("dismissed"));
        assert!(mark_star_prompt(d.path(), "starred"));
        assert_eq!(state(d.path())["starPrompt"], json!("starred"));
        // A hand-edited value reads as never shown.
        state::write(d.path(), STAR_PROMPT, "odd");
        assert_eq!(state(d.path())["starPrompt"], Value::Null);
    }

    #[test]
    fn rating_is_checked_first() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(send(d.path(), &json!({"rating": 0})), json!({"ok": false, "error": "Pick a rating first."}));
        assert_eq!(send(d.path(), &json!({})), json!({"ok": false, "error": "Pick a rating first."}));
    }
}
