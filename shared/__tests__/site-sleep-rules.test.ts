import { describe, expect, it } from 'vitest';
import type { Site } from '../config-types';
import {
  assertCanSleep,
  enablesNewProcess,
  hasBackgroundProcesses,
  isExpectedSleepRefusal,
  qualifiesForSuggestion,
  resleepDecision,
  sleepBlocker,
} from '../site-sleep-rules';

const DAY = 24 * 60 * 60 * 1000;
const MIN = 60 * 1000;
const GB = 1024 * 1024 * 1024;

function plain(extra: Partial<Site> = {}): Site {
  return {
    name: 'blog',
    hostname: 'blog.test',
    root: '/sites/blog',
    doc_root: '/sites/blog/public',
    framework: 'laravel',
    ...extra,
  };
}

const withWorker = (extra: Partial<Site> = {}): Site =>
  plain({ queue_workers: [{ id: 'w1', label: 'default', enabled: true }], ...extra });

describe('hasBackgroundProcesses', () => {
  it('is false for a plain site', () => {
    expect(hasBackgroundProcesses(plain())).toBe(false);
  });

  it('is false for empty lists and disabled flags', () => {
    expect(
      hasBackgroundProcesses(
        plain({
          queue_workers: [],
          processes: [],
          scheduler: { enabled: false },
          reverb: { enabled: false },
          octane: { enabled: false },
          dev_server: { enabled: false },
        }),
      ),
    ).toBe(false);
  });

  it.each<[string, Partial<Site>]>([
    ['queue_workers', { queue_workers: [{ id: 'w1', label: 'default', enabled: true }] }],
    ['scheduler', { scheduler: { enabled: true } }],
    ['reverb', { reverb: { enabled: true } }],
    ['octane', { octane: { enabled: true } }],
    ['dev_server', { dev_server: { enabled: true } }],
    ['processes', { processes: [{ id: 'p1', label: 'vite', command: 'npm run dev', enabled: true }] }],
  ])('is true with %s', (_label, extra) => {
    expect(hasBackgroundProcesses(plain(extra))).toBe(true);
  });

  it('is false when the only queue worker is disabled', () => {
    expect(
      hasBackgroundProcesses(plain({ queue_workers: [{ id: 'w1', label: 'default', enabled: false }] })),
    ).toBe(false);
  });

  it('is false when the only custom process is disabled', () => {
    expect(
      hasBackgroundProcesses(
        plain({ processes: [{ id: 'p1', label: 'vite', command: 'npm run dev', enabled: false }] }),
      ),
    ).toBe(false);
  });

  // The managers start a queue worker only when `enabled` is truthy and a
  // custom process only when `enabled === true`: a missing flag is NOT running.
  it('a queue worker with no enabled key does not count', () => {
    expect(hasBackgroundProcesses(plain({ queue_workers: [{ id: 'w1', label: 'default' }] }))).toBe(false);
  });

  it('a custom process with no enabled key does not count', () => {
    expect(
      hasBackgroundProcesses(plain({ processes: [{ id: 'p1', label: 'vite', command: 'npm run dev' }] })),
    ).toBe(false);
  });

  it('is true when one of several queue workers is enabled', () => {
    expect(
      hasBackgroundProcesses(
        plain({
          queue_workers: [
            { id: 'w1', label: 'a', enabled: false },
            { id: 'w2', label: 'b', enabled: true },
          ],
        }),
      ),
    ).toBe(true);
  });
});

describe('assertCanSleep', () => {
  it('lets a site with no background processes sleep (linked / imported sites included)', () => {
    expect(() => assertCanSleep(plain())).not.toThrow();
  });

  it('does not throw when the site has a background process', () => {
    expect(() => assertCanSleep(withWorker())).not.toThrow();
  });

  it('refuses a custom_config site even with background processes (its vhost is user-owned)', () => {
    expect(() => assertCanSleep(withWorker({ custom_config: true }))).toThrow(
      "blog uses a custom vhost, so it can't show the sleep page",
    );
  });

  it('refuses a disabled site (it has no vhost to show the sleep page on)', () => {
    expect(() => assertCanSleep(withWorker({ enabled: false }))).toThrow(
      "blog is disabled, so it can't show the sleep page",
    );
  });
});

describe('sleepBlocker', () => {
  it.each([
    ['a plain site', plain(), null],
    ['a site with workers', withWorker(), null],
    ['an explicitly enabled site', plain({ enabled: true }), null],
    ['a custom vhost', plain({ custom_config: true }), 'custom-vhost'],
    ['a disabled site', plain({ enabled: false }), 'disabled'],
    ['a disabled custom vhost (custom vhost wins)', plain({ enabled: false, custom_config: true }), 'custom-vhost'],
  ] as const)('%s → %s', (_label, site, expected) => {
    expect(sleepBlocker(site)).toBe(expected);
  });
});

describe('qualifiesForSuggestion', () => {
  const now = new Date('2026-10-10T12:00:00Z');
  const ago = (ms: number) => new Date(now.getTime() - ms);

  it('is true at 15 days unvisited with 1 GB running', () => {
    expect(qualifiesForSuggestion(withWorker(), ago(15 * DAY), GB, now, 14)).toBe(true);
  });

  it('is true at exactly 14 days unvisited (inclusive boundary)', () => {
    expect(qualifiesForSuggestion(withWorker(), ago(14 * DAY), GB, now, 14)).toBe(true);
  });

  it('is false one millisecond short of 14 days', () => {
    expect(qualifiesForSuggestion(withWorker(), ago(14 * DAY - 1), GB, now, 14)).toBe(false);
  });

  it('is false at 13 days', () => {
    expect(qualifiesForSuggestion(withWorker(), ago(13 * DAY), GB, now, 14)).toBe(false);
  });

  it('is false when nothing is running', () => {
    expect(qualifiesForSuggestion(withWorker(), ago(15 * DAY), 0, now, 14)).toBe(false);
  });

  it('is false for a custom_config site', () => {
    expect(qualifiesForSuggestion(withWorker({ custom_config: true }), ago(15 * DAY), GB, now, 14)).toBe(false);
  });

  it('is false for a disabled site', () => {
    expect(qualifiesForSuggestion(withWorker({ enabled: false }), ago(15 * DAY), GB, now, 14)).toBe(false);
  });

  it('is false when already asleep', () => {
    expect(
      qualifiesForSuggestion(withWorker({ asleep: true }), ago(15 * DAY), GB, now, 14),
    ).toBe(false);
  });

  it('is false when suggestions are turned off for the site', () => {
    expect(
      qualifiesForSuggestion(withWorker({ sleep_suggest: false }), ago(15 * DAY), GB, now, 14),
    ).toBe(false);
  });

  it('is false when the last visit is unknown', () => {
    expect(qualifiesForSuggestion(withWorker(), null, GB, now, 14)).toBe(false);
  });

  it('is false for a site with no background processes', () => {
    expect(qualifiesForSuggestion(plain(), ago(15 * DAY), GB, now, 14)).toBe(false);
  });
});

describe('resleepDecision', () => {
  const now = new Date('2026-10-10T12:00:00Z');
  const ago = (ms: number) => new Date(now.getTime() - ms);

  it("is 'none' without wake_until", () => {
    expect(resleepDecision(withWorker(), ago(60 * MIN), now)).toBe('none');
  });

  it("is 'none' before the deadline", () => {
    const site = withWorker({ wake_until: new Date(now.getTime() + 5 * MIN).toISOString() });
    expect(resleepDecision(site, ago(60 * MIN), now)).toBe('none');
  });

  it("is 'sleep' after the deadline when the last visit was 11 min ago", () => {
    const site = withWorker({ wake_until: ago(1 * MIN).toISOString() });
    expect(resleepDecision(site, ago(11 * MIN), now)).toBe('sleep');
  });

  it("is 'sleep' when the last visit was exactly 10 min ago (grace is exclusive)", () => {
    const site = withWorker({ wake_until: ago(1 * MIN).toISOString() });
    expect(resleepDecision(site, ago(10 * MIN), now)).toBe('sleep');
  });

  it("is 'extend' one millisecond inside the 10 min grace", () => {
    const site = withWorker({ wake_until: ago(1 * MIN).toISOString() });
    expect(resleepDecision(site, ago(10 * MIN - 1), now)).toBe('extend');
  });

  it("is 'sleep' exactly at the deadline with no visit", () => {
    const site = withWorker({ wake_until: now.toISOString() });
    expect(resleepDecision(site, null, now)).toBe('sleep');
  });

  it("is 'sleep' after the deadline when there was never a visit", () => {
    const site = withWorker({ wake_until: ago(1 * MIN).toISOString() });
    expect(resleepDecision(site, null, now)).toBe('sleep');
  });

  it("is 'extend' after the deadline when the last visit was 5 min ago", () => {
    const site = withWorker({ wake_until: ago(1 * MIN).toISOString() });
    expect(resleepDecision(site, ago(5 * MIN), now)).toBe('extend');
  });

  it("is 'none' for an unparseable wake_until", () => {
    const site = withWorker({ wake_until: 'not-a-date' });
    expect(resleepDecision(site, ago(11 * MIN), now)).toBe('none');
  });
});

describe('enablesNewProcess', () => {
  it('is true when a new enabled entry appears', () => {
    expect(enablesNewProcess([], [{ id: 'a', enabled: true }])).toBe(true);
  });

  it('is true when an existing entry is switched on', () => {
    expect(enablesNewProcess([{ id: 'a', enabled: false }], [{ id: 'a', enabled: true }])).toBe(true);
  });

  it('is false when entries are only turned off or left as they were', () => {
    expect(
      enablesNewProcess(
        [{ id: 'a', enabled: true }, { id: 'b', enabled: true }],
        [{ id: 'a', enabled: true }, { id: 'b', enabled: false }],
      ),
    ).toBe(false);
  });

  it('is false for a new disabled entry and for an empty list', () => {
    expect(enablesNewProcess(undefined, [{ id: 'a', enabled: false }])).toBe(false);
    expect(enablesNewProcess([{ id: 'a', enabled: true }], [])).toBe(false);
  });
});

describe('isExpectedSleepRefusal', () => {
  it('matches both assertCanSleep refusals, bare and through IPC', () => {
    for (const site of [
      { name: 'shop', custom_config: true },
      { name: 'fitness-saas', enabled: false },
    ]) {
      let msg = '';
      try {
        assertCanSleep(site);
      } catch (err) {
        msg = (err as Error).message;
      }
      expect(msg).not.toBe('');
      expect(isExpectedSleepRefusal(msg)).toBe(true);
      expect(isExpectedSleepRefusal(`Error invoking remote method 'envkit:sites:sleep': Error: ${msg}`)).toBe(true);
    }
  });

  it('does not match other sleep/wake failures', () => {
    expect(isExpectedSleepRefusal('Wake duration must be 60 minutes')).toBe(false);
    expect(isExpectedSleepRefusal("Couldn't stop the queue worker for shop before sleep")).toBe(false);
    expect(isExpectedSleepRefusal('')).toBe(false);
  });
});
