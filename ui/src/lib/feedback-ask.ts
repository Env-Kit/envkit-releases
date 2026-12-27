/**
 * When "Rate EnvKit" may ask on its own (decided 2026-12): never right after an install,
 * only once someone has really used the app. The engine keeps the inputs (envkit-core
 * feedback.rs, machine-state.json, local only); this is the rule.
 */

export const DAY_MS = 86_400_000;
/** Days since this install was first seen. */
export const MIN_DAYS_SINCE_FIRST_SEEN = 3;
/** Different days the window was used on. */
export const MIN_ACTIVE_DAYS = 3;
/** "Later" waits this long. */
export const SNOOZE_DAYS = 14;
/** "Later" can be pressed this many times; the next Later ends the auto-asks. */
export const MAX_SNOOZES = 1;

export interface FeedbackAskInput {
  nowMs: number;
  /** When this install was first seen (0 = unknown). */
  firstSeenMs: number;
  activeDays: number;
  /** A site exists or a service ran. */
  hadSuccess: boolean;
  /** Feedback was sent before. */
  given: boolean;
  /** "Don't ask again", or the old one-time prompt was already shown. */
  prompted: boolean;
  snoozeUntilMs: number;
  snoozeCount: number;
  /** The first session after an install or an update. */
  freshSession: boolean;
  /** A send can go out now (the engine's `telemetry` is "on"): never ask for what can't be sent. */
  canSend: boolean;
}

export function shouldAskFeedback(s: FeedbackAskInput): boolean {
  if (!s.canSend || s.given || s.prompted || s.freshSession || !s.hadSuccess) return false;
  if (!(s.firstSeenMs > 0) || s.nowMs - s.firstSeenMs < MIN_DAYS_SINCE_FIRST_SEEN * DAY_MS) return false;
  if (s.activeDays < MIN_ACTIVE_DAYS) return false;
  if (s.snoozeCount > MAX_SNOOZES) return false;
  return s.nowMs >= s.snoozeUntilMs;
}

/** What "Later" does: wait {@link SNOOZE_DAYS} once, after that stop asking. */
export function laterAction(snoozeCount: number): 'snooze' | 'stop' {
  return snoozeCount < MAX_SNOOZES ? 'snooze' : 'stop';
}

/** The engine's `telemetry` field (feedback.state/touch): why a send can or can't go out. */
export type FeedbackTelemetry = 'on' | 'off' | 'env' | 'build';

/**
 * Whether feedback can be sent. A missing field (an older engine) counts as "on": that engine's
 * send still answers for itself.
 */
export function canSendFeedback(telemetry: FeedbackTelemetry | undefined): boolean {
  return telemetry === undefined || telemetry === 'on';
}
