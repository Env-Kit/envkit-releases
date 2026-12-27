import { describe, expect, it } from 'vitest';
import {
  keepSuggestionMounted,
  SNOOZE_DAYS,
  SNOOZE_KEY,
  pickSuggestions,
  shouldPollForSuggestion,
  readSnooze,
  snooze,
  type SuggestionSite,
} from '../sleep-suggestion';
import type { SitesUsage } from '../site-usage';

const DAY = 24 * 60 * 60 * 1000;
const NOW = new Date('2026-10-10T12:00:00.000Z');
const MB = 1024 * 1024;

const ago = (days: number) => new Date(NOW.getTime() - days * DAY).toISOString();

function site(name: string, over: Partial<SuggestionSite> = {}): SuggestionSite {
  return { name, scheduler: { enabled: true }, ...over };
}

function report(rssBytes: number, lastVisit: string | null) {
  return { rssBytes, cpuPercent: 0, groups: [], lastVisit, running: rssBytes > 0 ? 1 : 0 };
}

class MemoryStorage {
  private data = new Map<string, string>();
  getItem(key: string): string | null {
    return this.data.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.data.set(key, value);
  }
}

describe('pickSuggestions', () => {
  it('returns the qualifying sites and totals their bytes', () => {
    const sites = [site('shop'), site('blog'), site('api')];
    const usage: SitesUsage = {
      shop: report(300 * MB, ago(20)),
      blog: report(100 * MB, ago(30)),
      api: report(50 * MB, ago(2)),
    };
    const out = pickSuggestions(sites, usage, NOW, 14);
    expect([...out.sites].sort()).toEqual(['blog', 'shop']);
    expect(out.totalBytes).toBe(400 * MB);
  });

  it('lists the heaviest site first', () => {
    const sites = [site('small'), site('big')];
    const usage: SitesUsage = { small: report(10 * MB, ago(20)), big: report(900 * MB, ago(20)) };
    expect(pickSuggestions(sites, usage, NOW, 14).sites).toEqual(['big', 'small']);
  });

  it('excludes opted-out, asleep, custom_config, zero-usage, unknown-visit and unmeasured sites', () => {
    const sites = [
      site('optout', { sleep_suggest: false }),
      site('asleep', { asleep: true }),
      site('custom', { custom_config: true }),
      site('idle'),
      site('never'),
      site('nousage'),
      site('noprocs', { scheduler: null }),
      site('ok'),
    ];
    const usage: SitesUsage = {
      optout: report(100 * MB, ago(30)),
      asleep: report(100 * MB, ago(30)),
      custom: report(100 * MB, ago(30)),
      idle: report(0, ago(30)),
      never: report(100 * MB, null),
      noprocs: report(100 * MB, ago(30)),
      ok: report(100 * MB, ago(30)),
    };
    const out = pickSuggestions(sites, usage, NOW, 14);
    expect(out.sites).toEqual(['ok']);
    expect(out.totalBytes).toBe(100 * MB);
  });

  it('uses the days threshold (13 vs 14 vs 15 days unvisited)', () => {
    const sites = [site('d13'), site('d14'), site('d15')];
    const usage: SitesUsage = {
      d13: report(MB, ago(13)),
      d14: report(MB, ago(14)),
      d15: report(MB, ago(15)),
    };
    expect([...pickSuggestions(sites, usage, NOW, 14).sites].sort()).toEqual(['d14', 'd15']);
    expect(pickSuggestions(sites, usage, NOW, 15).sites).toEqual(['d15']);
    expect(pickSuggestions(sites, usage, NOW, 16).sites).toEqual([]);
  });

  it('returns nothing while snoozed, and everything once the snooze has passed', () => {
    const sites = [site('shop')];
    const usage: SitesUsage = { shop: report(MB, ago(20)) };
    const later = new Date(NOW.getTime() + DAY).toISOString();
    const earlier = new Date(NOW.getTime() - DAY).toISOString();
    expect(pickSuggestions(sites, usage, NOW, 14, later)).toEqual({ sites: [], totalBytes: 0 });
    expect(pickSuggestions(sites, usage, NOW, 14, earlier).sites).toEqual(['shop']);
    expect(pickSuggestions(sites, usage, NOW, 14, 'garbage').sites).toEqual(['shop']);
    expect(pickSuggestions(sites, usage, NOW, 14, null).sites).toEqual(['shop']);
  });
});

describe('snooze', () => {
  it('stores an ISO timestamp 7 days ahead under the snooze key', () => {
    const store = new MemoryStorage();
    expect(readSnooze(store)).toBeNull();
    const until = snooze(NOW, store);
    expect(SNOOZE_DAYS).toBe(7);
    expect(store.getItem(SNOOZE_KEY)).toBe(until);
    expect(SNOOZE_KEY).toBe('envkit.sleepSuggest.snoozedUntil');
    expect(Date.parse(until) - NOW.getTime()).toBe(7 * DAY);
    expect(readSnooze(store)).toBe(until);
  });

  it('expires after 7 days', () => {
    const store = new MemoryStorage();
    snooze(NOW, store);
    const sites = [site('shop')];
    const usage: SitesUsage = { shop: report(MB, ago(20)) };
    const at = (days: number) => new Date(NOW.getTime() + days * DAY);
    // shop stays qualifying as time moves on (its last visit only gets older).
    expect(pickSuggestions(sites, usage, at(6), 14, readSnooze(store)).sites).toEqual([]);
    expect(pickSuggestions(sites, usage, at(7), 14, readSnooze(store)).sites).toEqual(['shop']);
  });

  it('survives a throwing storage', () => {
    const broken = {
      getItem: () => {
        throw new Error('denied');
      },
      setItem: () => {
        throw new Error('denied');
      },
    };
    expect(readSnooze(broken)).toBeNull();
    expect(() => snooze(NOW, broken)).not.toThrow();
  });
});

describe('shouldPollForSuggestion', () => {
  it('is true when some awake, suggestible site has an enabled background process', () => {
    expect(shouldPollForSuggestion([site('shop')], null, NOW)).toBe(true);
  });

  it('is false while snoozed, and true again once the snooze has passed', () => {
    const until = new Date(NOW.getTime() + DAY).toISOString();
    expect(shouldPollForSuggestion([site('shop')], until, NOW)).toBe(false);
    expect(shouldPollForSuggestion([site('shop')], ago(1), NOW)).toBe(true);
  });

  it('is false when no site could ever qualify', () => {
    const sites = [
      site('none', { scheduler: null }),
      site('off', { scheduler: { enabled: false }, processes: [{ enabled: false }] }),
      site('asleep', { asleep: true }),
      site('optout', { sleep_suggest: false }),
      site('custom', { custom_config: true }),
    ];
    expect(shouldPollForSuggestion(sites, null, NOW)).toBe(false);
    expect(shouldPollForSuggestion([], null, NOW)).toBe(false);
    expect(shouldPollForSuggestion(undefined, null, NOW)).toBe(false);
  });
});

describe('keepSuggestionMounted (the review dialog never unmounts mid-run)', () => {
  it('follows the poll gate while nothing is open', () => {
    expect(keepSuggestionMounted(true, false)).toBe(true);
    expect(keepSuggestionMounted(false, false)).toBe(false);
  });

  it('stays mounted while the review dialog is open or a sleep run is in progress, even when the gate closes', () => {
    // Sleeping the last qualifying site flips the gate to false mid-run.
    expect(keepSuggestionMounted(false, true)).toBe(true);
    expect(keepSuggestionMounted(true, true)).toBe(true);
  });
});
