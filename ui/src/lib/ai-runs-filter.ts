import type { BotId, RunRecord } from '@shared/ai-ops';

/**
 * AI → Runs: filtering, sorting, day grouping and "can this be deleted" for the run list.
 * Pure (time comes in as `now`), so it is unit-tested without a clock.
 */

export type RunRange = 'today' | 'week' | 'month' | 'all';
export type RunSort = 'newest' | 'oldest';

export interface RunFilter {
  /** Site name ('' = every site). */
  site: string;
  /** Bot id ('' = every bot). */
  bot: BotId | '';
  range: RunRange;
  sort: RunSort;
}

export const DEFAULT_RUN_FILTER: RunFilter = { site: '', bot: '', range: 'all', sort: 'newest' };

/**
 * Local midnight of the day `t` falls on, built from the date's components. On a day whose
 * midnight doesn't exist (DST starting at 00:00, e.g. Africa/Cairo) this is the day's first
 * real instant (01:00), and every call for that day gives the same value.
 */
export function startOfDay(t: number): number {
  const d = new Date(t);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/**
 * Start of the day `days` calendar days before the day of `t`. Built from y/m/d so each day
 * gets its own midnight: shifting one Date with setDate would carry a DST-shifted 01:00 of
 * the start day over to the target day.
 */
function daysBefore(t: number, days: number): number {
  const d = new Date(t);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() - days).getTime();
}

/** First instant a range keeps (null = no lower bound). "Last 7 days" = today and the 6 days before. */
export function rangeStart(range: RunRange, now: number): number | null {
  switch (range) {
    case 'today':
      return startOfDay(now);
    case 'week':
      return daysBefore(now, 6);
    case 'month':
      return daysBefore(now, 29);
    default:
      return null;
  }
}

export function isFilterActive(f: RunFilter): boolean {
  return f.site !== '' || f.bot !== '' || f.range !== 'all';
}

export function filterRuns(runs: RunRecord[], f: RunFilter, now: number): RunRecord[] {
  const from = rangeStart(f.range, now);
  const out = runs.filter((r) => (!f.site || r.site === f.site) && (!f.bot || r.bot === f.bot) && (from === null || r.createdAt >= from));
  out.sort((a, b) => (f.sort === 'oldest' ? a.createdAt - b.createdAt : b.createdAt - a.createdAt));
  return out;
}

export type DayKind = 'today' | 'yesterday' | 'date';

export interface RunDayGroup {
  /** Local midnight of the day. */
  day: number;
  kind: DayKind;
  runs: RunRecord[];
}

/** Consecutive runs of the same local day, in the order given (so sorting decides the group order). */
export function groupRunsByDay(runs: RunRecord[], now: number): RunDayGroup[] {
  const today = startOfDay(now);
  const yesterday = daysBefore(now, 1);
  const groups: RunDayGroup[] = [];
  for (const run of runs) {
    const day = startOfDay(run.createdAt);
    const last = groups[groups.length - 1];
    if (last && last.day === day) {
      last.runs.push(run);
      continue;
    }
    groups.push({ day, kind: day === today ? 'today' : day === yesterday ? 'yesterday' : 'date', runs: [run] });
  }
  return groups;
}

/**
 * Why a run can't be deleted yet, or null when it can. Mirrors the engine's own check
 * (aiops.rs `delete_refusal`): the engine refuses these too.
 */
export function deleteBlocker(run: RunRecord): 'running' | 'sandbox' | null {
  if (run.status === 'running') return 'running';
  if (run.worktree && !run.resolution) return 'sandbox';
  return null;
}

/** The sites and bots that appear in `runs`, for the filter pickers (sorted by label). */
export function runFacets(runs: RunRecord[]): { sites: { name: string; hostname: string }[]; bots: BotId[] } {
  const sites = new Map<string, string>();
  const bots = new Set<BotId>();
  for (const r of runs) {
    if (!sites.has(r.site)) sites.set(r.site, r.hostname || r.site);
    bots.add(r.bot);
  }
  return {
    sites: [...sites].map(([name, hostname]) => ({ name, hostname })).sort((a, b) => a.hostname.localeCompare(b.hostname)),
    bots: [...bots].sort(),
  };
}
