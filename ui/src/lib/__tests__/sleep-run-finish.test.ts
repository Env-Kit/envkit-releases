import { describe, expect, it, vi } from 'vitest';
import { createSerialDaysSaver, finishSleepRun } from '../sleep-suggestion';

describe('finishSleepRun (the review dialog is always released after a sleep run)', () => {
  function steps(refresh: () => Promise<unknown>) {
    const calls: string[] = [];
    return {
      calls,
      s: {
        onSlept: () => calls.push('slept'),
        refresh: async () => {
          calls.push('refresh');
          return refresh();
        },
        announce: () => calls.push('announce'),
        release: () => calls.push('release'),
      },
    };
  }

  it('runs slept → refresh → announce → release in order', async () => {
    const { calls, s } = steps(async () => undefined);
    await finishSleepRun(s);
    expect(calls).toEqual(['slept', 'refresh', 'announce', 'release']);
  });

  it('still releases the dialog (progress, selection, gate freeze) when refresh rejects', async () => {
    const { calls, s } = steps(async () => {
      throw new Error('status failed');
    });
    await expect(finishSleepRun(s)).rejects.toThrow('status failed');
    expect(calls).toEqual(['slept', 'refresh', 'release']);
  });

  it('still releases the dialog when onSlept throws', async () => {
    const release = vi.fn();
    await expect(
      finishSleepRun({
        onSlept: () => {
          throw new Error('boom');
        },
        refresh: async () => undefined,
        announce: () => undefined,
        release,
      }),
    ).rejects.toThrow('boom');
    expect(release).toHaveBeenCalledTimes(1);
  });
});

describe('createSerialDaysSaver (Settings: overlapping days saves)', () => {
  function deferred() {
    let resolve!: (ok: boolean) => void;
    const promise = new Promise<boolean>((r) => {
      resolve = r;
    });
    return { promise, resolve };
  }

  it('saves a single commit and does not report a failure on success', async () => {
    const save = vi.fn(async (_days: number) => true);
    const onFailed = vi.fn();
    const commit = createSerialDaysSaver(save, onFailed);
    await commit(30);
    expect(save).toHaveBeenCalledWith(30);
    expect(onFailed).not.toHaveBeenCalled();
  });

  it('reports a real failure so the draft resets', async () => {
    const onFailed = vi.fn();
    const commit = createSerialDaysSaver(async () => false, onFailed);
    await commit(30);
    expect(onFailed).toHaveBeenCalledTimes(1);
  });

  it('treats a rejecting save as a failure', async () => {
    const onFailed = vi.fn();
    const commit = createSerialDaysSaver(async () => {
      throw new Error('ipc');
    }, onFailed);
    await commit(30);
    expect(onFailed).toHaveBeenCalledTimes(1);
  });

  it('a commit while one is in flight neither resets the draft nor starts an overlapping save; the latest value is saved next', async () => {
    const first = deferred();
    const save = vi.fn((days: number) => (days === 20 ? first.promise : Promise.resolve(true)));
    const onFailed = vi.fn();
    const commit = createSerialDaysSaver(save, onFailed);
    const running = commit(20);
    await commit(25);
    await commit(30);
    // Only the first save is running; the overlapping commits are queued, not failed.
    expect(save).toHaveBeenCalledTimes(1);
    expect(onFailed).not.toHaveBeenCalled();
    first.resolve(true);
    await running;
    expect(save.mock.calls.map((c) => c[0])).toEqual([20, 30]);
    expect(onFailed).not.toHaveBeenCalled();
  });

  it('a failed first save that was superseded does not reset the draft; a failed last save does', async () => {
    const first = deferred();
    const results: Record<number, boolean> = { 30: false };
    const onFailed = vi.fn();
    const commit = createSerialDaysSaver(
      (days) => (days === 20 ? first.promise : Promise.resolve(results[days] ?? true)),
      onFailed,
    );
    const running = commit(20);
    await commit(30);
    first.resolve(false);
    await running;
    expect(onFailed).toHaveBeenCalledTimes(1);
  });

  it('accepts a new commit once the previous one finished', async () => {
    const save = vi.fn(async (_days: number) => true);
    const commit = createSerialDaysSaver(save, () => undefined);
    await commit(10);
    await commit(11);
    expect(save.mock.calls.map((c) => c[0])).toEqual([10, 11]);
  });
});
