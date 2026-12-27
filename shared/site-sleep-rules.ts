/**
 * Site Sleep rules — pure, shared by the engine (orchestrator, IPC, MCP, CLI)
 * and the renderer (Sites page, sleep page). No I/O, no clock: callers pass
 * `now` so the rules stay deterministic and testable.
 *
 * Any enabled site whose vhost EnvKit renders can sleep: sleeping pauses its
 * background processes (queue workers, scheduler, Reverb, Octane, dev server,
 * custom processes) and puts the site behind its wake page. With no background
 * processes, only the wake page changes. Where a site came from (created in
 * EnvKit, linked, auto-parked, imported) never matters: they are all the same
 * registry record.
 */
import type { Site } from './config-types';

/**
 * The fields the rules read. Structural and loose on purpose so both the engine
 * `Site` and the renderer's narrower `Site` (nullable sub-configs, some fields
 * absent) satisfy it.
 */
export interface SleepRuleSite {
  name: Site['name'];
  asleep?: Site['asleep'];
  wake_until?: Site['wake_until'];
  sleep_suggest?: Site['sleep_suggest'];
  custom_config?: Site['custom_config'];
  enabled?: Site['enabled'];
  queue_workers?: readonly { enabled?: boolean }[] | null;
  processes?: readonly { enabled?: boolean }[] | null;
  scheduler?: { enabled?: boolean } | null;
  reverb?: { enabled?: boolean } | null;
  octane?: { enabled?: boolean } | null;
  dev_server?: { enabled?: boolean } | null;
}

/** The only wake duration offered ("Wake for 1 hour"): every surface (sleep page, MCP, CLI, UI) uses it. */
export const WAKE_MINUTES = 60;

/** No visit within this window at the "Wake for 1 hour" deadline → back to sleep. */
export const RESLEEP_GRACE_MS = 10 * 60 * 1000;

const DAY_MS = 24 * 60 * 60 * 1000;

/** Default for `general.sleep_suggest_days`: suggest a site after two weeks unvisited. */
export const SLEEP_SUGGEST_DAYS_DEFAULT = 14;
export const SLEEP_SUGGEST_DAYS_MIN = 1;
export const SLEEP_SUGGEST_DAYS_MAX = 365;

/**
 * Normalize a `sleep_suggest_days` value: an integer is clamped to 1–365,
 * anything else (a string, a fraction, NaN, null) is rejected with `null` so
 * the caller keeps the previous value.
 */
export function clampSleepSuggestDays(value: unknown): number | null {
  if (typeof value !== 'number' || !Number.isInteger(value)) return null;
  return Math.min(SLEEP_SUGGEST_DAYS_MAX, Math.max(SLEEP_SUGGEST_DAYS_MIN, value));
}

/**
 * True when the site has at least one ENABLED background process to pause,
 * matching how the managers actually start entries: a queue worker runs when
 * `enabled` is truthy (worker-manager), a custom process only when
 * `enabled === true` (custom.ts). A missing flag means NOT running.
 */
export function hasBackgroundProcesses(site: SleepRuleSite): boolean {
  return (
    (Array.isArray(site.queue_workers) && site.queue_workers.some((w) => Boolean(w.enabled))) ||
    site.scheduler?.enabled === true ||
    site.reverb?.enabled === true ||
    site.octane?.enabled === true ||
    site.dev_server?.enabled === true ||
    (Array.isArray(site.processes) && site.processes.some((p) => p.enabled === true))
  );
}

/**
 * True when `next` enables a process (queue worker / custom process, matched by
 * id) that is not already enabled in `prev`. Saving such a list is an explicit
 * start and wakes an asleep site; a save that only edits or turns things off
 * must not.
 */
export function enablesNewProcess(
  prev: readonly { id: string; enabled?: boolean }[] | null | undefined,
  next: readonly { id: string; enabled?: boolean }[] | null | undefined,
): boolean {
  const wasOn = new Set((prev ?? []).filter((p) => p.enabled === true).map((p) => p.id));
  return (next ?? []).some((p) => p.enabled === true && !wasOn.has(p.id));
}

/**
 * Why a site can't sleep, or null when it can. Both blockers mean the sleep
 * page would never be served:
 * - `custom-vhost`: the vhost is user-owned (custom_config), EnvKit can't swap
 *   in the sleep page, so "asleep" would leave the app served without its workers;
 * - `disabled`: a disabled site has no vhost at all.
 * Having no background processes is deliberately NOT a blocker.
 */
export type SleepBlocker = 'custom-vhost' | 'disabled';

export function sleepBlocker(site: SleepRuleSite): SleepBlocker | null {
  if (site.custom_config === true) return 'custom-vhost';
  if (site.enabled === false) return 'disabled';
  return null;
}

/**
 * Regex sources matching the {@link assertCanSleep} refusals. They are
 * expected user conditions (already shown to the user), so error telemetry's
 * BENIGN_RE includes them and the error toast drops "our team has been
 * notified". One list, so the two can't drift from the thrown wording.
 */
export const SLEEP_REFUSAL_PATTERNS: readonly string[] = [
  "uses a custom vhost, so it can't show the sleep page",
  "is disabled, so it can't show the sleep page",
];

const SLEEP_REFUSAL_RE = new RegExp(SLEEP_REFUSAL_PATTERNS.join('|'));

/** True for an {@link assertCanSleep} refusal, bare or wrapped by Electron's IPC prefix. */
export function isExpectedSleepRefusal(message: string): boolean {
  return SLEEP_REFUSAL_RE.test(message);
}

/** Throws the user-facing refusal every entry point (UI, IPC, MCP, CLI) shares. */
export function assertCanSleep(site: SleepRuleSite): void {
  switch (sleepBlocker(site)) {
    case 'custom-vhost':
      throw new Error(`${site.name} uses a custom vhost, so it can't show the sleep page`);
    case 'disabled':
      throw new Error(`${site.name} is disabled, so it can't show the sleep page`);
    case null:
      return;
  }
}

/**
 * Should the sleep page suggest this site? Only an awake site with background
 * processes, actually using memory (`runningBytes > 0`), not opted out, and
 * with a KNOWN last visit at least `days` old — an unknown visit is never
 * suggested.
 */
export function qualifiesForSuggestion(
  site: SleepRuleSite,
  lastVisit: Date | null,
  runningBytes: number,
  now: Date,
  days: number,
): boolean {
  if (site.asleep === true) return false;
  if (site.sleep_suggest === false) return false;
  if (sleepBlocker(site) !== null) return false;
  // Suggestions are about memory: a site with nothing to pause isn't suggested.
  if (!hasBackgroundProcesses(site)) return false;
  if (!(runningBytes > 0)) return false;
  if (lastVisit === null || Number.isNaN(lastVisit.getTime())) return false;
  return now.getTime() - lastVisit.getTime() >= days * DAY_MS;
}

/**
 * At/after a "Wake for 1 hour" deadline: `'sleep'` when there was no visit in
 * the last {@link RESLEEP_GRACE_MS}, `'extend'` when it is still in use. Before
 * the deadline, or with no (or an unparseable) `wake_until`: `'none'`.
 */
export function resleepDecision(
  site: SleepRuleSite,
  lastVisit: Date | null,
  now: Date,
): 'sleep' | 'extend' | 'none' {
  if (!site.wake_until) return 'none';
  const deadline = Date.parse(site.wake_until);
  if (Number.isNaN(deadline)) return 'none';
  if (now.getTime() < deadline) return 'none';
  if (lastVisit !== null && !Number.isNaN(lastVisit.getTime())) {
    if (now.getTime() - lastVisit.getTime() < RESLEEP_GRACE_MS) return 'extend';
  }
  return 'sleep';
}
