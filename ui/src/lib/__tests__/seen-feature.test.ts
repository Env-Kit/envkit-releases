import { afterEach, describe, expect, it, vi } from 'vitest';
import { createVisitRecorder, isFeatureSeen, recordFeatureSeen } from '../seen-feature';

/** A manual defer queue: run() flushes what unmount() scheduled. */
function queue() {
  const fns: (() => void)[] = [];
  return {
    defer: (fn: () => void) => void fns.push(fn),
    run: () => fns.splice(0).forEach((fn) => fn()),
  };
}

describe('createVisitRecorder', () => {
  it('records once the dot was shown and the component really unmounted', () => {
    const record = vi.fn();
    const q = queue();
    const r = createVisitRecorder(record, q.defer);
    r.mount();
    r.show();
    r.unmount();
    expect(record).not.toHaveBeenCalled();
    q.run();
    expect(record).toHaveBeenCalledTimes(1);
  });

  it('does not record when the dot never showed', () => {
    const record = vi.fn();
    const q = queue();
    const r = createVisitRecorder(record, q.defer);
    r.mount();
    r.unmount();
    q.run();
    expect(record).not.toHaveBeenCalled();
  });

  it("ignores StrictMode's immediate unmount/remount, then records the real unmount once", () => {
    const record = vi.fn();
    const q = queue();
    const r = createVisitRecorder(record, q.defer);
    r.mount();
    r.show();
    r.unmount();
    r.mount();
    q.run();
    expect(record).not.toHaveBeenCalled();
    r.unmount();
    r.unmount();
    q.run();
    expect(record).toHaveBeenCalledTimes(1);
  });
});

describe('isFeatureSeen / recordFeatureSeen', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('round-trips through localStorage', () => {
    const store = new Map<string, string>();
    vi.stubGlobal('localStorage', {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
    });
    expect(isFeatureSeen('feat-x')).toBe(false);
    recordFeatureSeen('feat-x');
    expect(isFeatureSeen('feat-x')).toBe(true);
    expect(store.get('envkit.seen.feat-x')).toBe('1');
  });

  it('counts as seen when storage is unavailable, so the dot never nags', () => {
    vi.stubGlobal('localStorage', {
      getItem: () => {
        throw new Error('denied');
      },
      setItem: () => {
        throw new Error('denied');
      },
    });
    expect(isFeatureSeen('feat-y')).toBe(true);
    expect(() => recordFeatureSeen('feat-y')).not.toThrow();
  });
});
