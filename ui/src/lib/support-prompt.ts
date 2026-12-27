/**
 * The one-time "EnvKit is free — a small monthly support keeps it going" card.
 *
 * Trigger: the device has been ACTIVE on at least RECURRING_MIN_ACTIVE_DAYS
 * distinct local calendar days. A day counts when the main window is shown
 * (mount or becoming visible) — recorded locally in localStorage, so it works
 * with telemetry off and measures real use rather than install age (an app
 * left in the tray for a month never qualifies by itself). Counting starts with
 * the release that ships this; nothing is backfilled.
 *
 * Once the card is dismissed or its link clicked it never shows again
 * (`RECURRING_DONE_KEY`). Pure functions over an injected storage.
 */
import type { SupportConfig } from '@shared/support';

export const ACTIVE_DAYS_KEY = 'envkit.activeDays';
export const RECURRING_DONE_KEY = 'envkit.supportPrompt.done';
export const RECURRING_MIN_ACTIVE_DAYS = 14;

type KV = Pick<Storage, 'getItem' | 'setItem'>;

/** Local calendar day, `YYYY-MM-DD`. */
export function dayKey(now: Date): string {
  const p = (n: number) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}`;
}

export function readActiveDays(storage: KV): string[] {
  try {
    const parsed: unknown = JSON.parse(storage.getItem(ACTIVE_DAYS_KEY) || '[]');
    if (!Array.isArray(parsed)) return [];
    return [...new Set(parsed.filter((d): d is string => typeof d === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(d)))];
  } catch {
    return [];
  }
}

/**
 * Record today. The list stops growing at the threshold (only "reached it?"
 * matters), so storage stays tiny. Returns the distinct-day count.
 */
export function recordActiveDay(storage: KV, now: Date): number {
  const days = readActiveDays(storage);
  const today = dayKey(now);
  if (days.includes(today) || days.length >= RECURRING_MIN_ACTIVE_DAYS) return days.length;
  const next = [...days, today];
  try {
    storage.setItem(ACTIVE_DAYS_KEY, JSON.stringify(next));
  } catch {
    // ignore: the card just takes longer to qualify
  }
  return next.length;
}

export function recurringSupportDone(storage: KV): boolean {
  try {
    return storage.getItem(RECURRING_DONE_KEY) === '1';
  } catch {
    return true; // storage unavailable → never show (can't remember a dismiss)
  }
}

export function markRecurringSupportDone(storage: KV): void {
  try {
    storage.setItem(RECURRING_DONE_KEY, '1');
  } catch {
    // ignore
  }
}

export interface RecurringSupportInput {
  config: SupportConfig;
  onboarded: boolean;
  activeDays: number;
  done: boolean;
  /** No failing service / error banner on the page: never ask for money mid-breakage. */
  healthy: boolean;
}

export function shouldShowRecurringSupport(input: RecurringSupportInput): boolean {
  const { config, onboarded, activeDays, done, healthy } = input;
  if (done || !onboarded || !healthy) return false;
  if (!config.enabled || !config.url) return false;
  return activeDays >= RECURRING_MIN_ACTIVE_DAYS;
}
