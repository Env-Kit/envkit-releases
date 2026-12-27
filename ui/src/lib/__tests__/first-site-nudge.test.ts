import { describe, expect, it } from 'vitest';
import {
  DAY_MS,
  FIRST_SITE_NUDGE_KEY,
  firstSiteNudgeStage,
  noteFirstSiteNudgeShown,
  readFirstSiteNudge,
  retireFirstSiteNudge,
  type FirstSiteNudgeState,
} from '../first-site-nudge';

function memory(initial?: string) {
  const map = new Map<string, string>();
  if (initial !== undefined) map.set(FIRST_SITE_NUDGE_KEY, initial);
  return {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => void map.set(k, v),
  };
}

const T0 = 1_760_000_000_000;
const fresh = (): FirstSiteNudgeState => ({ shown: [], lastShownMs: 0, done: false });
const at = (days: number, state = fresh(), siteCount: number | null = 0) =>
  firstSiteNudgeStage({ nowMs: T0 + days * DAY_MS, firstSeenMs: T0, siteCount, state });

describe('first-site nudge', () => {
  it('waits a day, then shows day1, then day3', () => {
    expect(at(0.5)).toBeNull();
    expect(at(1)).toBe('day1');
    expect(at(2.9, { shown: ['day1'], lastShownMs: T0 + DAY_MS, done: false })).toBeNull();
    expect(at(3, { shown: ['day1'], lastShownMs: T0 + DAY_MS, done: false })).toBe('day3');
    expect(at(5, { shown: ['day1', 'day3'], lastShownMs: T0 + 3 * DAY_MS, done: false })).toBeNull();
  });

  it('keeps a day between the two showings', () => {
    const state: FirstSiteNudgeState = { shown: ['day1'], lastShownMs: T0 + 2.8 * DAY_MS, done: false };
    expect(at(3, state)).toBeNull();
    expect(at(3.9, state)).toBe('day3');
  });

  it('shows only the newest due stage to an install first opened late', () => {
    expect(at(4)).toBe('day3');
    expect(at(6, { shown: ['day3'], lastShownMs: T0 + 4 * DAY_MS, done: false })).toBeNull();
  });

  it('never shows with a site, before the status loads, without a first-seen time, or for an old install', () => {
    expect(at(1, fresh(), 1)).toBeNull();
    expect(at(1, fresh(), null)).toBeNull();
    expect(firstSiteNudgeStage({ nowMs: T0, firstSeenMs: 0, siteCount: 0, state: fresh() })).toBeNull();
    expect(at(31)).toBeNull();
  });

  it('stops forever once retired (a site existed or the user dismissed it)', () => {
    const s = memory();
    noteFirstSiteNudgeShown(s, 'day1', T0 + DAY_MS);
    expect(readFirstSiteNudge(s)).toEqual({ shown: ['day1'], lastShownMs: T0 + DAY_MS, done: false });
    retireFirstSiteNudge(s);
    expect(readFirstSiteNudge(s).done).toBe(true);
    expect(at(4, readFirstSiteNudge(s))).toBeNull();
  });

  it('reads damaged storage as fresh', () => {
    expect(readFirstSiteNudge(memory('{not json'))).toEqual(fresh());
    expect(readFirstSiteNudge(memory('{"shown":["day9",3],"lastShownMs":"x","done":"yes"}'))).toEqual(fresh());
  });
});
