// Servers → SSH → the server status row: number formats, warning tones, which chips fit, and the poller (never two
// asks at once, stops on "not supported" and after three failures, nothing asked once stopped / while hidden).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SshServerStats } from '@shared/ssh';

const api: Record<string, unknown> = {};
vi.mock('@/lib/envkit', () => ({ envkit: { ssh: api } }));

const m = await import('../ssh-stats');

describe('formats', () => {
  it('bytes, used/total in one unit, rates and percentages', () => {
    expect(m.formatBytes(0)).toBe('0 B');
    expect(m.formatBytes(1536)).toBe('1.50 KB');
    expect(m.formatBytes(4.38 * 1024 ** 3)).toBe('4.38 GB');
    expect(m.formatBytes(null)).toBe('–');
    expect(m.formatUsedTotal(4.38 * 1024 ** 3, 9.71 * 1024 ** 3)).toBe('4.38 / 9.71 GB');
    expect(m.formatUsedTotal(512 * 1024 ** 2, 15.5 * 1024 ** 3)).toBe('0.50 / 15.5 GB');
    expect(m.formatUsedTotal(1, 0)).toBe('–');
    expect(m.formatRate(0)).toBe('0 B/s');
    expect(m.formatRate(12 * 1024)).toBe('12.0 KB/s');
    expect(m.formatRate(250 * 1024 ** 2)).toBe('250 MB/s');
    expect(m.formatRate(undefined)).toBe('–');
    expect(m.formatPct(33.4)).toBe('33%');
    expect(m.formatPct(101)).toBe('100%');
    expect(m.formatPct(null)).toBe('–');
  });

  it('uptime picks the largest unit for the chip', () => {
    expect(m.uptimeParts(27 * 86400 + 4 * 3600 + 120)).toEqual({ d: 27, h: 4, m: 2, unit: 'd' });
    expect(m.uptimeParts(5 * 3600 + 60)).toMatchObject({ unit: 'h', h: 5 });
    expect(m.uptimeParts(59)).toMatchObject({ unit: 'm', m: 0 });
    expect(m.uptimeParts(null)).toBeNull();
  });

  it('the sparkline is empty below two samples and stays inside its box', () => {
    expect(m.sparklinePoints([50], 48, 14)).toBe('');
    const pts = m.sparklinePoints([0, 100, 50], 48, 14).split(' ').map((p) => p.split(',').map(Number));
    expect(pts).toHaveLength(3);
    expect(pts[2][0]).toBeCloseTo(48);
    for (const [x, y] of pts) {
      expect(x).toBeGreaterThanOrEqual(0);
      expect(y).toBeGreaterThanOrEqual(0);
      expect(y).toBeLessThanOrEqual(14);
    }
  });
});

describe('tones', () => {
  it('warning from 85 %, danger from 95 %', () => {
    expect(m.toneFor(84.9)).toBe('normal');
    expect(m.toneFor(85)).toBe('warn');
    expect(m.toneFor(95)).toBe('danger');
    expect(m.toneFor(null)).toBe('normal');
  });

  it('CPU is high only when it stays high', () => {
    // One spike after quiet samples: still normal.
    expect(m.cpuTone(99, [5, 6, 4, 5, 99])).toBe('normal');
    expect(m.cpuTone(97, [96, 97, 98, 95, 97])).toBe('danger');
    expect(m.cpuTone(90, [88, 86, 90, 87, 90])).toBe('warn');
    // No history yet: the current value.
    expect(m.cpuTone(96, [])).toBe('danger');
  });
});

describe('which chips fit', () => {
  const specs = m.chipSpecs({ host: 'IH8KagO7uzXv', user: 'root', disks: [1, 2, 3, 4, 5].map((i) => ({ mount: i === 1 ? '/' : `/mnt/d${i}`, usedPct: 10, usedKb: 1, sizeKb: 10 })) });
  it('a wide row draws everything but the disks past the third', () => {
    const r = m.fitChips(specs, 4000);
    expect(r.shown).toEqual(['host', 'cpu', 'ram', 'up', 'down', 'uptime', 'user', 'disk:/', 'disk:/mnt/d2', 'disk:/mnt/d3']);
    expect(r.more).toEqual(['disk:/mnt/d4', 'disk:/mnt/d5']);
  });
  it('a narrow row drops disks, then user, uptime, network; then the host name truncates, then host, RAM go', () => {
    const narrow = m.fitChips(specs, 400);
    expect(narrow.shown).toEqual(['host', 'cpu', 'ram']);
    expect(narrow.more).toEqual(['up', 'down', 'uptime', 'user', 'disk:/', 'disk:/mnt/d2', 'disk:/mnt/d3', 'disk:/mnt/d4', 'disk:/mnt/d5']);
    // A ~220 px pane: CPU and "+N" only (RAM ran under the button here, 1.0.12-test.3).
    expect(m.fitChips(specs, 200).shown).toEqual(['cpu']);
    expect(m.fitChips(specs, 320).shown).toEqual(['cpu', 'ram']);
    const mid = m.fitChips(specs, 900);
    expect(mid.shown.slice(0, 5)).toEqual(['host', 'cpu', 'ram', 'up', 'down']);
    expect(mid.more).toContain('disk:/mnt/d3');
    // The widths are per kind, never per value: the same row fits the same chips whatever the numbers.
    expect(m.fitChips(specs, 900)).toEqual(mid);
  });
  it('the cut moves only with the width', () => {
    let last = -1;
    for (let w = 200; w <= 2000; w += 40) {
      const n = m.fitChips(specs, w).shown.length;
      expect(n).toBeGreaterThanOrEqual(last);
      last = n;
    }
  });
});

describe('when to ask', () => {
  const base = { connected: true, hidden: false, capable: true, globalOn: true as boolean | null, unsupported: false, gaveUp: false };
  it('only a connected, visible tab with the switch on asks', () => {
    expect(m.shouldPoll(base)).toBe(true);
    expect(m.shouldPoll({ ...base, hidden: true })).toBe(false);
    expect(m.shouldPoll({ ...base, connected: false })).toBe(false);
    expect(m.shouldPoll({ ...base, globalOn: false })).toBe(false);
    expect(m.shouldPoll({ ...base, globalOn: null })).toBe(false);
    expect(m.shouldPoll({ ...base, capable: false })).toBe(false);
    expect(m.shouldPoll({ ...base, unsupported: true })).toBe(false);
    expect(m.shouldPoll({ ...base, gaveUp: true })).toBe(false);
  });
  it('answers: numbers are drawn, a running sample keeps the last ones, anything unsupported hides the row', () => {
    expect(m.classifyAnswer({ supported: false, reason: 'notLinux', os: 'Darwin' })).toBe('hide');
    expect(m.classifyAnswer({ supported: false, reason: 'off' })).toBe('hide');
    expect(m.classifyAnswer({ supported: true, pending: true })).toBe('keep');
  });
});

const sample = (cpu: number): SshServerStats => ({ supported: true, os: 'Linux', host: 'h', user: 'root', cpu, cpuHistory: [cpu], load1: 0.1, mem: { used: 1, total: 2 }, swap: null, net: { rx: 1, tx: 2 }, uptimeS: 60, disks: null, at: Date.now() });

describe('the poller', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  const flush = () => vi.advanceTimersByTimeAsync(0);

  it('asks at once, then every 3 s, and nothing after stop', async () => {
    const ask = vi.fn(async () => sample(10));
    const onAnswer = vi.fn();
    const stop = m.startStatsPoller({ ask, onAnswer, onGiveUp: () => {}, onStale: () => {} });
    await flush();
    expect(ask).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(9000);
    expect(ask).toHaveBeenCalledTimes(4);
    expect(onAnswer).toHaveBeenCalledTimes(4);
    stop();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(ask).toHaveBeenCalledTimes(4);
  });

  it('never asks twice at once', async () => {
    let release: (v: SshServerStats) => void = () => {};
    const ask = vi.fn(() => new Promise<SshServerStats>((r) => (release = r)));
    const stop = m.startStatsPoller({ ask, onAnswer: () => {}, onGiveUp: () => {}, onStale: () => {} });
    await vi.advanceTimersByTimeAsync(7000);
    expect(ask).toHaveBeenCalledTimes(1);
    release(sample(1));
    await vi.advanceTimersByTimeAsync(3000);
    expect(ask).toHaveBeenCalledTimes(2);
    stop();
  });

  it('stops on "not supported"', async () => {
    const ask = vi.fn(async (): Promise<SshServerStats> => ({ supported: false, reason: 'noExec' }));
    const onAnswer = vi.fn();
    m.startStatsPoller({ ask, onAnswer, onGiveUp: () => {}, onStale: () => {} });
    await vi.advanceTimersByTimeAsync(12_000);
    expect(ask).toHaveBeenCalledTimes(1);
    expect(onAnswer).toHaveBeenCalledWith({ supported: false, reason: 'noExec' });
  });

  it('gives up after three failures in a row', async () => {
    const ask = vi.fn(async (): Promise<SshServerStats> => {
      throw new Error('unknown op');
    });
    const onGiveUp = vi.fn();
    m.startStatsPoller({ ask, onAnswer: () => {}, onGiveUp, onStale: () => {} });
    await vi.advanceTimersByTimeAsync(20_000);
    expect(ask).toHaveBeenCalledTimes(3);
    expect(onGiveUp).toHaveBeenCalledTimes(1);
  });

  it('says stale when no numbers came for 10 s', async () => {
    const ask = vi.fn(async (): Promise<SshServerStats> => ({ supported: true, pending: true }));
    const onStale = vi.fn();
    const stop = m.startStatsPoller({ ask, onAnswer: () => {}, onGiveUp: () => {}, onStale });
    await vi.advanceTimersByTimeAsync(9000);
    expect(onStale).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(3000);
    expect(onStale).toHaveBeenCalled();
    stop();
  });
});

describe('the global switch', () => {
  beforeEach(() => {
    m.resetServerStatsPrefForTests();
    for (const k of Object.keys(api)) delete api[k];
  });

  it('an envkitd without ssh.stats reads as off, without asking', async () => {
    const prefs = vi.fn();
    Object.assign(api, { prefs, caps: () => ({ snippets: true }) });
    await m.loadServerStatsPref();
    expect(prefs).not.toHaveBeenCalled();
  });

  it('setting it sends ssh.setPrefs and rolls back on a failure', async () => {
    const setPrefs = vi.fn(async (p: { serverStats: boolean }) => ({ serverStats: p.serverStats }));
    Object.assign(api, { prefs: async () => ({ serverStats: true }), setPrefs, caps: () => ({ snippets: true, stats: true }) });
    await m.loadServerStatsPref();
    await m.setServerStatsPref(false);
    expect(setPrefs).toHaveBeenCalledWith({ serverStats: false });
    setPrefs.mockRejectedValueOnce(new Error('nope'));
    await expect(m.setServerStatsPref(true)).rejects.toThrow('nope');
  });
});

describe('chips never overlap in a narrow pane (1.0.12-test.3)', () => {
  const hosts = ['IH8KagO7uzXv', 'a', 'a-very-long-host-name.example.internal', null];
  for (const host of hosts) {
    it(`what is drawn plus "+N" fits every width from 160 to 400 px (host ${host ?? 'none'})`, () => {
      const specs = m.chipSpecs({ host, user: 'root', disks: [{ mount: '/', usedPct: 10, usedKb: 1, sizeKb: 10 }] });
      for (let w = 160; w <= 400; w += 4) {
        const { shown, more } = m.fitChips(specs, w);
        const used = specs
          .filter((c) => shown.includes(c.id))
          // The host name truncates (CSS), down to HOST_MIN_WIDTH; nothing else gives way.
          .reduce((a, c) => a + (c.id === 'host' ? Math.min(c.width, m.HOST_MIN_WIDTH) : c.width), 0);
        expect(used + (more.length ? m.MORE_WIDTH : 0), `width ${w}: ${shown.join(',')}`).toBeLessThanOrEqual(w);
      }
    });
  }
  it('a wider measured chip moves the cut (the estimates are a floor)', () => {
    const specs = m.chipSpecs({ host: 'web', user: null, disks: [] });
    const wide = specs.map((c) => (c.id === 'ram' ? { ...c, width: c.width + 60 } : c));
    expect(m.fitChips(specs, 330).shown).toContain('ram');
    expect(m.fitChips(wide, 330).shown).not.toContain('ram');
  });
});
