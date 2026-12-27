/**
 * The Dashboard's "make your first site" prompt (analytics 2026-12-05: about a third of new
 * installs never create a site).
 *
 * Rules (all local, in localStorage; nothing here is telemetry):
 * - only while the install has no site, and only in its first month: someone who has used
 *   EnvKit for weeks without a site (databases only, the CLI) chose that;
 * - at most two showings, one per stage: `day1` once the install is a day old, `day3` once it is
 *   three days old and a day after the first showing. An install first opened later than that
 *   gets only the newest stage that is due, never a backlog;
 * - stops forever once any site exists (also after the site is removed again) or once the user
 *   dismisses it.
 *
 * Pure functions over an injected storage so they run under the node test env.
 */
import type { FirstSiteNudgeStage } from '@shared/analytics-events';

export const FIRST_SITE_NUDGE_KEY = 'envkit.firstSiteNudge';
export const DAY_MS = 86_400_000;
/** No prompt for an install older than this. */
export const FIRST_SITE_NUDGE_MAX_AGE_DAYS = 30;
/** Newest first: the first one that is due wins. */
const STAGES: ReadonlyArray<{ stage: FirstSiteNudgeStage; afterDays: number }> = [
  { stage: 'day3', afterDays: 3 },
  { stage: 'day1', afterDays: 1 },
];
/** At least this long between the two showings. */
const MIN_GAP_MS = DAY_MS;

export interface FirstSiteNudgeState {
  /** Stages already shown. */
  shown: FirstSiteNudgeStage[];
  /** When the last stage was shown (0 = never). */
  lastShownMs: number;
  /** A site existed or the user dismissed the prompt: never again. */
  done: boolean;
}

type KV = Pick<Storage, 'getItem' | 'setItem'>;

const EMPTY: FirstSiteNudgeState = { shown: [], lastShownMs: 0, done: false };

export function readFirstSiteNudge(storage: KV): FirstSiteNudgeState {
  try {
    const raw = storage.getItem(FIRST_SITE_NUDGE_KEY);
    if (!raw) return { ...EMPTY, shown: [] };
    const o = JSON.parse(raw) as Record<string, unknown>;
    if (!o || typeof o !== 'object') return { ...EMPTY, shown: [] };
    const shown = Array.isArray(o.shown)
      ? o.shown.filter((s): s is FirstSiteNudgeStage => s === 'day1' || s === 'day3')
      : [];
    const last = Number(o.lastShownMs);
    return { shown, lastShownMs: Number.isFinite(last) && last > 0 ? last : 0, done: o.done === true };
  } catch {
    return { ...EMPTY, shown: [] };
  }
}

function write(storage: KV, state: FirstSiteNudgeState): void {
  try {
    storage.setItem(FIRST_SITE_NUDGE_KEY, JSON.stringify(state));
  } catch {
    // storage full / unavailable: the prompt just won't be remembered
  }
}

export interface FirstSiteNudgeInput {
  nowMs: number;
  /** When this install was first seen (the engine's feedback state; 0 = unknown). */
  firstSeenMs: number;
  /** Sites the engine reports now; null while the status hasn't loaded. */
  siteCount: number | null;
  state: FirstSiteNudgeState;
}

/** The stage to show now, or null. */
export function firstSiteNudgeStage(s: FirstSiteNudgeInput): FirstSiteNudgeStage | null {
  if (s.state.done || s.siteCount === null || s.siteCount > 0) return null;
  if (!(s.firstSeenMs > 0) || s.nowMs < s.firstSeenMs) return null;
  const age = s.nowMs - s.firstSeenMs;
  if (age > FIRST_SITE_NUDGE_MAX_AGE_DAYS * DAY_MS) return null;
  if (s.state.lastShownMs > 0 && s.nowMs - s.state.lastShownMs < MIN_GAP_MS) return null;
  const due = STAGES.find((st) => age >= st.afterDays * DAY_MS);
  if (!due || s.state.shown.includes(due.stage)) return null;
  return due.stage;
}

export function noteFirstSiteNudgeShown(storage: KV, stage: FirstSiteNudgeStage, nowMs: number): void {
  const state = readFirstSiteNudge(storage);
  if (!state.shown.includes(stage)) state.shown = [...state.shown, stage];
  state.lastShownMs = nowMs;
  write(storage, state);
}

/** A site exists, or the user dismissed the prompt: it never shows again. */
export function retireFirstSiteNudge(storage: KV): void {
  const state = readFirstSiteNudge(storage);
  if (state.done) return;
  write(storage, { ...state, done: true });
}
