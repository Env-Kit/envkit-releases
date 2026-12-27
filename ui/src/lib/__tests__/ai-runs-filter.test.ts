import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import type { RunRecord } from '@shared/ai-ops';
import {
  DEFAULT_RUN_FILTER,
  deleteBlocker,
  filterRuns,
  groupRunsByDay,
  isFilterActive,
  rangeStart,
  runFacets,
  startOfDay,
} from '../ai-runs-filter';

// Local time, so the day boundaries match whatever TZ the test runs in.
const at = (y: number, m: number, d: number, h = 12) => new Date(y, m - 1, d, h).getTime();
const NOW = at(2026, 12, 4, 15);

const run = (id: string, createdAt: number, extra: Partial<RunRecord> = {}): RunRecord => ({
  id,
  bot: 'doctor',
  site: 'shop',
  hostname: 'shop.test',
  pack: 'laravel',
  status: 'done',
  steps: [],
  findings: [],
  evidence: [],
  actions: [],
  activity: [],
  createdAt,
  ...extra,
});

const runs = [
  run('today-late', at(2026, 12, 4, 14)),
  run('today-early', at(2026, 12, 4, 0), { bot: 'packer' }),
  run('yesterday', at(2026, 12, 3, 23), { site: 'blog', hostname: 'blog.test' }),
  run('six-days', at(2026, 11, 28, 1)),
  run('seven-days', at(2026, 11, 27, 23)),
  run('old', at(2026, 10, 1)),
];

describe('ai-runs-filter', () => {
  it('ranges start at local midnight, counting today', () => {
    expect(rangeStart('all', NOW)).toBeNull();
    expect(rangeStart('today', NOW)).toBe(at(2026, 12, 4, 0));
    expect(rangeStart('week', NOW)).toBe(at(2026, 11, 28, 0));
    expect(rangeStart('month', NOW)).toBe(at(2026, 11, 5, 0));
    expect(startOfDay(at(2026, 12, 4, 23))).toBe(at(2026, 12, 4, 0));
  });

  it('filters by date range, site and bot', () => {
    const ids = (f: Partial<typeof DEFAULT_RUN_FILTER>) => filterRuns(runs, { ...DEFAULT_RUN_FILTER, ...f }, NOW).map((r) => r.id);
    expect(ids({})).toHaveLength(6);
    expect(ids({ range: 'today' })).toEqual(['today-late', 'today-early']);
    expect(ids({ range: 'week' })).toEqual(['today-late', 'today-early', 'yesterday', 'six-days']);
    expect(ids({ range: 'month' })).not.toContain('old');
    expect(ids({ site: 'blog' })).toEqual(['yesterday']);
    expect(ids({ bot: 'packer' })).toEqual(['today-early']);
    expect(ids({ site: 'shop', bot: 'packer', range: 'today' })).toEqual(['today-early']);
    expect(ids({ site: 'nope' })).toEqual([]);
  });

  it('sorts newest or oldest first without changing the input', () => {
    const before = runs.map((r) => r.id);
    expect(filterRuns(runs, { ...DEFAULT_RUN_FILTER, sort: 'oldest' }, NOW).map((r) => r.id)[0]).toBe('old');
    expect(filterRuns(runs, DEFAULT_RUN_FILTER, NOW)[0].id).toBe('today-late');
    expect(runs.map((r) => r.id)).toEqual(before);
  });

  it('groups consecutive runs by local day, naming today and yesterday', () => {
    const groups = groupRunsByDay(filterRuns(runs, DEFAULT_RUN_FILTER, NOW), NOW);
    expect(groups.map((g) => [g.kind, g.runs.map((r) => r.id)])).toEqual([
      ['today', ['today-late', 'today-early']],
      ['yesterday', ['yesterday']],
      ['date', ['six-days']],
      ['date', ['seven-days']],
      ['date', ['old']],
    ]);
    expect(groups[2].day).toBe(at(2026, 11, 28, 0));
    const oldest = groupRunsByDay(filterRuns(runs, { ...DEFAULT_RUN_FILTER, sort: 'oldest' }, NOW), NOW);
    expect(oldest[oldest.length - 1].kind).toBe('today');
    expect(groupRunsByDay([], NOW)).toEqual([]);
  });

  it('knows which runs the engine will refuse to delete', () => {
    expect(deleteBlocker(run('a', 1))).toBeNull();
    expect(deleteBlocker(run('a', 1, { status: 'running' }))).toBe('running');
    expect(deleteBlocker(run('a', 1, { worktree: 'C:/wt' }))).toBe('sandbox');
    expect(deleteBlocker(run('a', 1, { worktree: 'C:/wt', resolution: 'merged' }))).toBeNull();
    expect(deleteBlocker(run('a', 1, { status: 'cancelled' }))).toBeNull();
  });

  it('lists the sites and bots present, and whether a filter is on', () => {
    expect(runFacets(runs)).toEqual({
      sites: [
        { name: 'blog', hostname: 'blog.test' },
        { name: 'shop', hostname: 'shop.test' },
      ],
      bots: ['doctor', 'packer'],
    });
    expect(isFilterActive(DEFAULT_RUN_FILTER)).toBe(false);
    expect(isFilterActive({ ...DEFAULT_RUN_FILTER, sort: 'oldest' })).toBe(false);
    expect(isFilterActive({ ...DEFAULT_RUN_FILTER, range: 'week' })).toBe(true);
  });
});

// Africa/Cairo starts DST at local midnight: 2026-04-24 00:00 jumps to 01:00 (checked with Intl),
// so that day's midnight doesn't exist. Node re-reads process.env.TZ when it is assigned.
describe('ai-runs-filter on a day without a midnight (Africa/Cairo DST start)', () => {
  let prevTz: string | undefined;
  beforeAll(() => {
    prevTz = process.env.TZ;
    process.env.TZ = 'Africa/Cairo';
  });
  afterAll(() => {
    if (prevTz === undefined) delete process.env.TZ;
    else process.env.TZ = prevTz;
  });

  it('the TZ switch took effect (the gap day starts at 01:00)', () => {
    expect(new Date(new Date(2026, 3, 24).getTime()).getHours()).toBe(1);
  });

  it('on the DST day, yesterday groups as yesterday and the cutoffs are real midnights', () => {
    const now = new Date(2026, 3, 24, 15).getTime();
    const runs = [run('t', new Date(2026, 3, 24, 10).getTime()), run('y', new Date(2026, 3, 23, 12).getTime())];
    expect(groupRunsByDay(runs, now).map((g) => g.kind)).toEqual(['today', 'yesterday']);
    expect(rangeStart('today', now)).toBe(new Date(2026, 3, 24, 1).getTime());
    expect(rangeStart('week', now)).toBe(new Date(2026, 3, 18, 0).getTime());
    expect(rangeStart('month', now)).toBe(new Date(2026, 2, 26, 0).getTime());
    const early = run('e', new Date(2026, 3, 18, 0, 30).getTime());
    expect(filterRuns([early], { ...DEFAULT_RUN_FILTER, range: 'week' }, now).map((r) => r.id)).toEqual(['e']);
  });

  it('the day after the DST day sees the DST day as yesterday', () => {
    const now = new Date(2026, 3, 25, 9).getTime();
    const runs = [run('y', new Date(2026, 3, 24, 1, 30).getTime())];
    expect(groupRunsByDay(runs, now)[0].kind).toBe('yesterday');
    expect(groupRunsByDay(runs, now)[0].day).toBe(startOfDay(new Date(2026, 3, 24, 23).getTime()));
  });
});
