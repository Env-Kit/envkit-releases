//! Settings → Startup → "Auto-restart PHP" (`general.php_auto_restart`, Electron's
//! markPhpAutoRestart / maintainPhpFpm). The supervisor already restarts a PHP that exits, with
//! backoff, but after repeated crashes it gives up (Failed) and leaves it down. With this on, a
//! PHP that was running and ended up Failed is started again: on the Failed event, and by a 15 s
//! check (Electron's PHP_SUPERVISOR_MS) as the safety net. The default PHP and the on-demand
//! Xdebug twin (which serves the same sites' triggered requests) are both watched.
//!
//! A stop by the user ends it, as in Electron: Stopped disarms until PHP runs again. A start
//! that never got PHP running (a broken php.ini) is not retried. Tries are a whole check apart,
//! and three in a row that do not keep PHP up stop the retries until PHP runs again (Electron's
//! give-up after three failures): a PHP that starts and crashes again within a minute still
//! counts, so a PHP that cannot stay up is not started every 15 s for ever.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::settings::config::Config;
use crate::engine::Engine;
use crate::services::supervisor::{Event, State};

/// Electron's PHP_SUPERVISOR_MS.
pub const CHECK: Duration = Duration::from_secs(15);
/// Tries in a row that do not keep PHP up before it waits for PHP to run again.
pub const MAX_FAILURES: u32 = 3;
/// Running this long counts as recovered: the try count starts over.
pub const STABLE: Duration = Duration::from_secs(60);

/// The default PHP's unit and the Xdebug twin's.
const UNITS: [&str; 2] = ["php", crate::engine::XDEBUG_UNIT];

pub fn enabled(cfg: &Config) -> bool {
    cfg.general.get("php_auto_restart") == Some(&Value::Bool(true))
}

/// What the states seen for one unit mean for the watcher.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Watch {
    /// The unit ran since the last user stop.
    pub armed: bool,
    /// Tries since the unit last stayed up for STABLE.
    pub failures: u32,
    /// The last try. A failed try sends its own Failed event; the next waits a whole CHECK.
    pub last_try: Option<Instant>,
    /// Since when it runs (None while it doesn't).
    pub running_since: Option<Instant>,
}

impl Watch {
    /// Takes in a state seen at `now`; true when a restart is due (and recorded as a try).
    pub fn see(&mut self, state: State, on: bool, now: Instant) -> bool {
        match state {
            State::Running => {
                self.armed = true;
                self.running_since.get_or_insert(now);
                // Up long enough: a recovery, the count starts over.
                if self.running_since.is_some_and(|t| now.saturating_duration_since(t) >= STABLE) {
                    self.failures = 0;
                    self.last_try = None;
                }
                false
            }
            State::Stopped => {
                *self = Watch::default();
                false
            }
            State::Failed => {
                if self.running_since.take().is_some_and(|t| now.saturating_duration_since(t) >= STABLE) {
                    self.failures = 0;
                    self.last_try = None;
                }
                let waited = self.last_try.is_none_or(|t| now.saturating_duration_since(t) >= CHECK);
                let due = on && self.armed && self.failures < MAX_FAILURES && waited;
                if due {
                    self.failures += 1;
                    self.last_try = Some(now);
                }
                due
            }
            State::Starting | State::Stopping | State::Backoff => {
                // Down again before STABLE: the run does not count as a recovery.
                if !matches!(state, State::Starting) {
                    self.running_since = None;
                }
                false
            }
        }
    }
}

impl Engine {
    /// The watcher, for the daemon's lifetime; it does nothing while the setting is off.
    pub fn spawn_php_auto_restart(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let mut rx = self.subscribe();
        tokio::spawn(async move {
            let mut watches: HashMap<&'static str, Watch> = UNITS.iter().map(|u| (*u, Watch::default())).collect();
            let mut tick = tokio::time::interval(CHECK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                // The units whose state to look at now.
                let seen: Vec<(&'static str, State)> = tokio::select! {
                    ev = rx.recv() => match ev {
                        Ok(Event::Service(s)) => UNITS.iter().find(|u| **u == s.id).map(|u| vec![(*u, s.state)]).unwrap_or_default(),
                        Ok(_) => vec![],
                        // Events were missed: look at the units themselves.
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let Some(engine) = weak.upgrade() else { break };
                            UNITS.iter().filter_map(|u| engine.supervisor.status(u).map(|s| (*u, s.state))).collect()
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    },
                    _ = tick.tick() => {
                        let Some(engine) = weak.upgrade() else { break };
                        UNITS.iter().filter_map(|u| engine.supervisor.status(u).map(|s| (*u, s.state))).collect()
                    }
                };
                for (unit, state) in seen {
                    let Some(engine) = weak.upgrade() else { return };
                    let cfg = engine.config.get();
                    // The twin only while on-demand Xdebug is on (it is stopped on purpose otherwise).
                    let on = enabled(&cfg) && (unit == "php" || cfg.general.get("xdebug").and_then(Value::as_bool) == Some(true));
                    let Some(watch) = watches.get_mut(unit) else { continue };
                    if !watch.see(state, on, Instant::now()) {
                        continue;
                    }
                    let tries = watch.failures;
                    match engine.supervisor.start(unit).await.and_then(|s| s.started()) {
                        Ok(_) => tracing::warn!("{unit}: restarted (it had stopped; Settings → Startup → auto-restart PHP)"),
                        Err(e) if tries >= MAX_FAILURES => tracing::warn!("{unit}: auto-restart failed {MAX_FAILURES} times, waiting for PHP to be started again: {e}"),
                        Err(e) => tracing::warn!("{unit}: auto-restart failed: {e}"),
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarts_only_a_php_that_ran_failed_and_was_not_stopped_by_the_user() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut w = Watch::default();
        assert!(!w.see(State::Failed, true, at(0)), "a start that never ran is not retried");
        assert!(!w.see(State::Running, true, at(0)));
        assert!(!w.see(State::Backoff, true, at(1)), "the supervisor's own backoff restarts it");
        assert!(!w.see(State::Failed, false, at(2)), "setting off");
        assert!(w.see(State::Failed, true, at(2)), "gave up after crashes: restart");
        // The failed try's own Failed event: the next try waits a whole check.
        assert!(!w.see(State::Failed, true, at(3)));
        assert!(w.see(State::Failed, true, at(17)));
        assert_eq!(w.failures, 2);
        assert!(!w.see(State::Stopped, true, at(20)));
        assert_eq!(w, Watch::default(), "a user stop disarms and forgets");
        assert!(!w.see(State::Failed, true, at(90)));
    }

    #[test]
    fn a_php_that_starts_and_crashes_again_counts_toward_giving_up() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut w = Watch::default();
        assert!(!w.see(State::Running, true, at(0)));
        let mut t = 100;
        for _ in 0..MAX_FAILURES {
            assert!(w.see(State::Failed, true, at(t)), "try at {t}");
            // The try brings it up for a few seconds, then it crashes to Failed again.
            assert!(!w.see(State::Running, true, at(t + 1)));
            assert!(!w.see(State::Backoff, true, at(t + 5)));
            t += 20;
        }
        assert!(!w.see(State::Failed, true, at(t)), "three short runs: it waits");
        // A run that lasts counts as recovered.
        assert!(!w.see(State::Running, true, at(t + 1)));
        assert!(!w.see(State::Running, true, at(t + 70)));
        assert_eq!(w.failures, 0);
        assert!(w.see(State::Failed, true, at(t + 80)));
    }
}
