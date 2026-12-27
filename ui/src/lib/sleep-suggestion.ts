/**
 * Site Sleep — the Dashboard suggestion: which sites to suggest sleeping, and
 * the 7-day "Not now" snooze. Pure (clock and storage are parameters) so it is
 * unit-tested without a DOM; the card lives in components/dashboard/SleepSuggestion.tsx.
 */
import {
  clampSleepSuggestDays,
  hasBackgroundProcesses,
  qualifiesForSuggestion,
  type SleepRuleSite,
} from '../../../shared/site-sleep-rules';
import type { SitesUsage } from './site-usage';

/** localStorage key holding the ISO time the suggestion stays hidden until. */
export const SNOOZE_KEY = 'envkit.sleepSuggest.snoozedUntil';

/** "Not now" hides the suggestion for a week. */
export const SNOOZE_DAYS = 7;

const DAY_MS = 24 * 60 * 60 * 1000;

export type SuggestionSite = SleepRuleSite;

/** The slice of `Storage` the snooze needs (localStorage in the app, a map in tests). */
export interface SnoozeStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface Suggestions {
  /** Qualifying site names, heaviest first. */
  sites: string[];
  /** Sum of their background-process memory. */
  totalBytes: number;
}

function isSnoozed(snoozedUntil: string | null | undefined, now: Date): boolean {
  if (!snoozedUntil) return false;
  const until = Date.parse(snoozedUntil);
  return !Number.isNaN(until) && until > now.getTime();
}

/**
 * The sites to suggest sleeping: each must pass the shared
 * {@link qualifiesForSuggestion} rule against its live usage (`rssBytes`,
 * `lastVisit`). Nothing while snoozed. A site without a usage reading yet is
 * skipped (unknown is never suggested).
 */
export function pickSuggestions(
  sites: readonly SuggestionSite[],
  usage: SitesUsage,
  now: Date,
  days: number,
  snoozedUntil?: string | null,
): Suggestions {
  if (isSnoozed(snoozedUntil, now)) return { sites: [], totalBytes: 0 };
  const picked: { name: string; bytes: number }[] = [];
  for (const site of sites) {
    const report = usage[site.name];
    if (!report) continue;
    const lastVisit = report.lastVisit ? new Date(report.lastVisit) : null;
    if (qualifiesForSuggestion(site, lastVisit, report.rssBytes, now, days)) {
      picked.push({ name: site.name, bytes: report.rssBytes });
    }
  }
  picked.sort((a, b) => b.bytes - a.bytes || a.name.localeCompare(b.name));
  return {
    sites: picked.map((p) => p.name),
    totalBytes: picked.reduce((sum, p) => sum + p.bytes, 0),
  };
}

/**
 * Cheap gate for the Dashboard's usage poller (no IPC, no process probe): poll
 * only while not snoozed and when at least one site could ever qualify (awake,
 * not opted out, not custom_config, with an enabled background process).
 */
export function shouldPollForSuggestion(
  sites: readonly SuggestionSite[] | null | undefined,
  snoozedUntil: string | null | undefined,
  now: Date,
): boolean {
  if (!sites || isSnoozed(snoozedUntil, now)) return false;
  return sites.some(
    (s) => s.asleep !== true && s.sleep_suggest !== false && s.custom_config !== true && hasBackgroundProcesses(s),
  );
}

/** The stored snooze deadline (ISO) or null; a blocked storage reads as "not snoozed". */
export function readSnooze(storage: SnoozeStorage): string | null {
  try {
    return storage.getItem(SNOOZE_KEY);
  } catch {
    return null;
  }
}

/** Snooze for {@link SNOOZE_DAYS} from `now`; returns the ISO deadline (also when storage fails). */
export function snooze(now: Date, storage: SnoozeStorage): string {
  const until = new Date(now.getTime() + SNOOZE_DAYS * DAY_MS).toISOString();
  try {
    storage.setItem(SNOOZE_KEY, until);
  } catch {
    // Storage blocked: the card still hides for this session (the caller keeps state).
  }
  return until;
}

/**
 * The suggestion card (and its review dialog) stays mounted while the dialog
 * is open or a sleep run is in progress, whatever the poll gate says: sleeping
 * the last qualifying site flips the gate mid-run, which would otherwise
 * unmount the dialog under the user and drop the run's progress and toast.
 */
export function keepSuggestionMounted(gateOpen: boolean, reviewOpen: boolean): boolean {
  return gateOpen || reviewOpen;
}

/**
 * Settings' "days unvisited" field on commit: only a plain whole number is
 * accepted (`12abc`, `1e2`, `3.5` revert to the saved value rather than being
 * half-read by parseInt), clamped to 1-365. `save` is the value to persist, or
 * null when nothing changes.
 */
export function commitSleepSuggestDaysDraft(draft: string, saved: number): { draft: string; save: number | null } {
  const text = draft.trim();
  if (!/^\d+$/.test(text)) return { draft: String(saved), save: null };
  const days = clampSleepSuggestDays(Number(text)) ?? saved;
  return { draft: String(days), save: days === saved ? null : days };
}

/** The steps after a sleep run's loop (see {@link finishSleepRun}). */
export interface SleepRunFinish {
  /** Re-reads the usage poller. */
  onSlept: () => void;
  /** Refreshes status/config; may reject. */
  refresh: () => Promise<unknown>;
  /** The "slept N sites" toast; skipped when an earlier step threw. */
  announce: () => void;
  /** Clears progress and selection and closes the dialog (which releases the gate freeze). */
  release: () => void;
}

/**
 * The review dialog's post-loop sequence. `release` runs in a finally: a
 * rejecting refresh would otherwise leave the progress set, so Cancel stays
 * disabled, close() returns early and the frozen gate never reopens. The
 * error still propagates to the caller.
 */
export async function finishSleepRun(steps: SleepRunFinish): Promise<void> {
  try {
    steps.onSlept();
    await steps.refresh();
    steps.announce();
  } finally {
    steps.release();
  }
}

/**
 * Settings' days field saver: one save at a time. A commit that arrives while
 * a save is in flight is queued (latest value wins) instead of being handed to
 * runAction, whose same-key dedupe resolves `undefined` and would read as a
 * failure. `onFailed` (reset the draft) runs only when the LAST save of a
 * burst fails (false or a rejection), never for a superseded or queued one.
 */
export function createSerialDaysSaver(
  save: (days: number) => Promise<boolean>,
  onFailed: () => void,
): (days: number) => Promise<void> {
  let inFlight = false;
  let pending: number | null = null;
  return async (days: number) => {
    if (inFlight) {
      pending = days;
      return;
    }
    inFlight = true;
    let next: number | null = days;
    let ok = true;
    try {
      while (next !== null) {
        const current = next;
        pending = null;
        try {
          ok = (await save(current)) === true;
        } catch {
          ok = false;
        }
        next = pending;
      }
    } finally {
      inFlight = false;
    }
    if (!ok) onFailed();
  };
}
