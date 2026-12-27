import { describe, expect, it } from 'vitest';
import { createUsagePoller } from '../site-usage';

describe('createUsagePoller onError', () => {
  it('reports a rejected read and keeps polling', async () => {
    const errors: unknown[] = [];
    const data: number[] = [];
    let n = 0;
    const ticks: Array<() => void> = [];
    const stop = createUsagePoller<number>({
      fetch: () => (n++ === 0 ? Promise.reject(new Error('daemon restarting')) : Promise.resolve(7)),
      onData: (d) => data.push(d),
      onError: (e) => errors.push(e),
      isHidden: () => false,
      setInterval: (fn) => {
        ticks.push(fn);
        return 1;
      },
      clearInterval: () => undefined,
      onVisibilityChange: () => () => undefined,
      intervalMs: 1000,
    });
    await Promise.resolve();
    await Promise.resolve();
    expect(errors).toHaveLength(1);
    expect((errors[0] as Error).message).toBe('daemon restarting');
    expect(data).toEqual([]);
    ticks[0]?.();
    await Promise.resolve();
    await Promise.resolve();
    expect(data).toEqual([7]);
    stop();
  });
});
