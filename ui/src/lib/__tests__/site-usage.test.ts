import { describe, expect, it, vi } from 'vitest';
import {
  createMinuteTicker,
  MINUTE_TICK_MS,
  createUsagePoller,
  usagePollMs,
  durationSince,
  formatBytes,
  formatCpu,
  relativeFrom,
  stabilizeUsage,
  usagePillState,
  usageTone,
  USAGE_POLL_MS,
  type SitesUsage,
} from '../site-usage';

const KB = 1024;
const MB = 1024 * KB;
const GB = 1024 * MB;

describe('formatBytes', () => {
  it('formats zero', () => {
    expect(formatBytes(0)).toBe('0 KB');
  });
  it('uses KB below 1 MB with no decimals', () => {
    expect(formatBytes(512 * KB)).toBe('512 KB');
    expect(formatBytes(1)).toBe('1 KB');
  });
  it('uses MB below 1 GB with no decimals', () => {
    expect(formatBytes(1 * MB)).toBe('1 MB');
    expect(formatBytes(104 * MB)).toBe('104 MB');
    expect(formatBytes(104.4 * MB)).toBe('104 MB');
  });
  it('uses GB with one decimal from 1 GB up', () => {
    expect(formatBytes(1 * GB)).toBe('1.0 GB');
    expect(formatBytes(1.1 * GB)).toBe('1.1 GB');
  });
  it('never shows "1024 MB": a value rounding up crosses into GB', () => {
    expect(formatBytes(GB - 1)).toBe('1.0 GB');
  });
  it('treats bad input as zero', () => {
    expect(formatBytes(Number.NaN)).toBe('0 KB');
    expect(formatBytes(-5)).toBe('0 KB');
  });
});

describe('formatCpu', () => {
  it('uses one decimal', () => {
    expect(formatCpu(0.8)).toBe('0.8%');
    expect(formatCpu(0)).toBe('0.0%');
    expect(formatCpu(12.345)).toBe('12.3%');
  });
  it('treats bad input as zero', () => {
    expect(formatCpu(Number.NaN)).toBe('0.0%');
  });
});

describe('usagePillState', () => {
  it('shows memory whenever there is a reading', () => {
    expect(usagePillState({ rssBytes: 10 * MB, running: 2 })).toBe('measured');
  });
  it('shows the process count when processes run but the OS listing failed', () => {
    expect(usagePillState({ rssBytes: 0, running: 2 })).toBe('unmeasured');
  });
  it('shows "no background processes" for a site with nothing running (a plain linked site)', () => {
    expect(usagePillState({ rssBytes: 0, running: 0 })).toBe('idle');
  });
});

describe('usageTone', () => {
  it('is normal below 500 MB', () => {
    expect(usageTone(499 * MB)).toBe('normal');
    expect(usageTone(0)).toBe('normal');
  });
  it('is high at 500 MB and above', () => {
    expect(usageTone(500 * MB)).toBe('high');
    expect(usageTone(2 * GB)).toBe('high');
  });
});

describe('relativeFrom / durationSince', () => {
  const now = new Date('2026-10-10T12:00:00Z');
  it('says "19 days ago" in English', () => {
    expect(relativeFrom('2026-09-21T12:00:00Z', now, 'en')).toBe('19 days ago');
  });
  it('uses minutes and hours for recent times', () => {
    expect(relativeFrom('2026-10-10T11:55:00Z', now, 'en')).toBe('5 minutes ago');
    expect(relativeFrom('2026-10-10T09:00:00Z', now, 'en')).toBe('3 hours ago');
  });
  it('returns null for an unparseable timestamp', () => {
    expect(relativeFrom('nope', now, 'en')).toBeNull();
    expect(durationSince('nope', now, 'en')).toBeNull();
  });
  it('gives a bare duration for the asleep badge', () => {
    expect(durationSince('2026-10-07T12:00:00Z', now, 'en')).toBe('3 days');
    expect(durationSince('2026-10-10T10:00:00Z', now, 'en')).toBe('2 hours');
  });
  it('has no duration for a site just put to sleep', () => {
    expect(durationSince('2026-10-10T11:59:55Z', now, 'en')).toBeNull();
    expect(durationSince('2026-10-10T11:59:00Z', now, 'en')).toBe('1 minute');
  });
});

describe('stabilizeUsage', () => {
  const a = { rssBytes: 10, cpuPercent: 1, groups: [], lastVisit: null, running: 1 };
  it('keeps the previous object for an unchanged site and swaps a changed one', () => {
    const prev = { a, b: { ...a, rssBytes: 5 } };
    const next = { a: { ...a }, b: { ...a, rssBytes: 6 } };
    const out = stabilizeUsage(prev, next);
    expect(out.a).toBe(a);
    expect(out.b).toBe(next.b);
  });
  it('passes the first reading through', () => {
    const next = { a };
    expect(stabilizeUsage(null, next)).toBe(next);
  });
});

/** A fake environment for the poller: manual timers + a controllable `hidden` flag. */
function fakeEnv(hidden = false) {
  const state = { hidden };
  const timers = new Map<number, () => void>();
  let nextId = 1;
  let visibilityHandler: (() => void) | null = null;
  const env = {
    isHidden: () => state.hidden,
    setInterval: vi.fn((fn: () => void, _ms: number) => {
      const id = nextId++;
      timers.set(id, fn);
      return id;
    }),
    clearInterval: vi.fn((id: number) => {
      timers.delete(id);
    }),
    onVisibilityChange: (fn: () => void) => {
      visibilityHandler = fn;
      return () => {
        visibilityHandler = null;
      };
    },
  };
  return {
    env,
    state,
    tick: () => [...timers.values()].forEach((fn) => fn()),
    activeTimers: () => timers.size,
    setHidden: (h: boolean) => {
      state.hidden = h;
      visibilityHandler?.();
    },
    hasVisibilityHandler: () => visibilityHandler !== null,
  };
}

describe('createUsagePoller', () => {
  it('fetches immediately and then every 10 s while visible', () => {
    const f = fakeEnv(false);
    const fetch = vi.fn(async () => ({}));
    const stop = createUsagePoller({ ...f.env, fetch, onData: () => {} });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(f.env.setInterval).toHaveBeenCalledWith(expect.any(Function), USAGE_POLL_MS);
    expect(USAGE_POLL_MS).toBe(10_000);
    f.tick();
    f.tick();
    expect(fetch).toHaveBeenCalledTimes(3);
    stop();
  });

  it('skips the fetch entirely while the document is hidden', () => {
    const f = fakeEnv(true);
    const fetch = vi.fn(async () => ({}));
    const stop = createUsagePoller({ ...f.env, fetch, onData: () => {} });
    expect(fetch).not.toHaveBeenCalled();
    expect(f.activeTimers()).toBe(0);
    f.tick();
    expect(fetch).not.toHaveBeenCalled();
    stop();
  });

  it('stops on hidden and refreshes once on becoming visible', () => {
    const f = fakeEnv(false);
    const fetch = vi.fn(async () => ({}));
    const stop = createUsagePoller({ ...f.env, fetch, onData: () => {} });
    expect(fetch).toHaveBeenCalledTimes(1);
    f.setHidden(true);
    expect(f.activeTimers()).toBe(0);
    f.tick();
    expect(fetch).toHaveBeenCalledTimes(1);
    f.setHidden(false);
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(f.activeTimers()).toBe(1);
    stop();
  });

  it('a timer tick that lands while hidden does not fetch', () => {
    const f = fakeEnv(false);
    const fetch = vi.fn(async () => ({}));
    const stop = createUsagePoller({ ...f.env, fetch, onData: () => {} });
    f.state.hidden = true; // hidden without the event having fired yet
    f.tick();
    expect(fetch).toHaveBeenCalledTimes(1);
    stop();
  });

  it('delivers data, ignores failures, and drops results after stop', async () => {
    const f = fakeEnv(false);
    const entry = { rssBytes: 1, cpuPercent: 0, groups: [], lastVisit: null, running: 1 };
    let resolveLate: (v: SitesUsage) => void = () => {};
    const fetch = vi
      .fn<() => Promise<SitesUsage>>()
      .mockResolvedValueOnce({ a: entry })
      .mockRejectedValueOnce(new Error('ipc down'))
      .mockImplementationOnce(() => new Promise((r) => (resolveLate = r)));
    const onData = vi.fn();
    const stop = createUsagePoller({ ...f.env, fetch, onData });
    await Promise.resolve();
    await Promise.resolve();
    expect(onData).toHaveBeenCalledWith({ a: entry });
    f.tick();
    await Promise.resolve();
    await Promise.resolve();
    expect(onData).toHaveBeenCalledTimes(1);
    f.tick();
    stop();
    resolveLate({});
    await Promise.resolve();
    expect(onData).toHaveBeenCalledTimes(1);
    expect(f.activeTimers()).toBe(0);
    expect(f.hasVisibilityHandler()).toBe(false);
  });
});

describe('usage poll interval', () => {
  it('is 30 s on Windows (each probe spawns PowerShell) and 10 s elsewhere', () => {
    expect(usagePollMs('win32')).toBe(30_000);
    expect(usagePollMs('darwin')).toBe(10_000);
    expect(usagePollMs('linux')).toBe(10_000);
    expect(usagePollMs(undefined)).toBe(10_000);
  });

  it('createUsagePoller schedules at the given interval', () => {
    const f = fakeEnv(false);
    const stop = createUsagePoller({ ...f.env, fetch: vi.fn(async () => ({})), onData: () => {}, intervalMs: 30_000 });
    expect(f.env.setInterval).toHaveBeenCalledWith(expect.any(Function), 30_000);
    stop();
  });
});

describe('createMinuteTicker (one shared clock for relative times)', () => {
  it('ticks once a minute while visible', () => {
    const f = fakeEnv(false);
    const onTick = vi.fn();
    const stop = createMinuteTicker({ ...f.env, onTick });
    expect(f.env.setInterval).toHaveBeenCalledWith(expect.any(Function), MINUTE_TICK_MS);
    expect(MINUTE_TICK_MS).toBe(60_000);
    expect(onTick).not.toHaveBeenCalled();
    f.tick();
    f.tick();
    expect(onTick).toHaveBeenCalledTimes(2);
    stop();
    expect(f.activeTimers()).toBe(0);
  });

  it('runs no timer while hidden and catches up once on becoming visible', () => {
    const f = fakeEnv(true);
    const onTick = vi.fn();
    const stop = createMinuteTicker({ ...f.env, onTick });
    expect(f.activeTimers()).toBe(0);
    f.setHidden(false);
    expect(onTick).toHaveBeenCalledTimes(1);
    expect(f.activeTimers()).toBe(1);
    f.setHidden(true);
    expect(f.activeTimers()).toBe(0);
    f.tick();
    expect(onTick).toHaveBeenCalledTimes(1);
    stop();
  });

  it('a tick that lands while hidden does nothing, and stop() unsubscribes', () => {
    const f = fakeEnv(false);
    const onTick = vi.fn();
    const stop = createMinuteTicker({ ...f.env, onTick });
    f.state.hidden = true; // hidden without the event yet
    f.tick();
    expect(onTick).not.toHaveBeenCalled();
    stop();
    f.setHidden(false);
    expect(onTick).not.toHaveBeenCalled();
    expect(f.activeTimers()).toBe(0);
  });
});
