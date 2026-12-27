import { describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/envkit', () => ({ envkit: {} }));

import { NO_RUN, PrepareRuns } from '../prepare-runs';

function setup() {
  const subs = new Set<(p: { name: string; message: string }) => void>();
  const runs = new PrepareRuns((cb) => {
    subs.add(cb);
    return () => subs.delete(cb);
  });
  let finish!: () => void;
  let fail!: (e: unknown) => void;
  const work = vi.fn(
    () =>
      new Promise<void>((res, rej) => {
        finish = res;
        fail = rej;
      }),
  );
  return { runs, subs, say: (message: string, name = 'shop') => subs.forEach((s) => s({ name, message })), work, finish: () => finish(), fail: (e: unknown) => fail(e) };
}

// "esp if you go to another tab when it's being prepared it
// starts all over again."
describe('PrepareRuns', () => {
  it('keeps the run, its steps and its output while no component shows it', async () => {
    const s = setup();
    const leave = s.runs.subscribe(() => {});
    const p = s.runs.start('go:shop', ['go', 'build'], s.work);
    s.say('one');
    // The user opens another tab: the component goes, the run goes on.
    leave();
    s.runs.dismiss('go:shop');
    s.say('two');
    expect(s.runs.get('go:shop')).toEqual({ phase: 'running', steps: ['go', 'build'], lines: ['one', 'two'], error: null });
    s.finish();
    await p;
    expect(s.runs.get('go:shop').phase).toBe('done');
    expect(s.subs.size).toBe(0);
  });

  it("keeps another site's lines out of the run", async () => {
    const s = setup();
    const p = s.runs.start('go:shop', ['go', 'build'], s.work);
    s.say('[step:build] of the blog', 'blog');
    s.say('mine');
    expect(s.runs.get('go:shop').lines).toEqual(['mine']);
    s.finish();
    await p;
  });

  it('does not start a second run for a site that is being prepared', async () => {
    const s = setup();
    const p = s.runs.start('go:shop', ['go'], s.work);
    await s.runs.start('go:shop', ['go'], s.work);
    expect(s.work).toHaveBeenCalledTimes(1);
    expect(s.runs.get('go:other')).toBe(NO_RUN);
    s.finish();
    await p;
  });

  it('keeps the reason of a failed run until it is dismissed, and retries the same work', async () => {
    const s = setup();
    const p = s.runs.start('go:shop', ['go'], s.work);
    s.fail(new Error('go build failed'));
    await p;
    expect(s.runs.get('go:shop')).toMatchObject({ phase: 'failed', error: 'go build failed' });
    const again = s.runs.retry('go:shop');
    expect(s.work).toHaveBeenCalledTimes(2);
    expect(s.runs.get('go:shop')).toMatchObject({ phase: 'running', steps: ['go'], error: null, lines: [] });
    s.finish();
    await again;
    s.runs.dismiss('go:shop');
    expect(s.runs.get('go:shop')).toBe(NO_RUN);
  });

  it('forgets the runs of a removed site: a new site of that name starts with none', async () => {
    const s = setup();
    const p = s.runs.start('go:shop', ['go'], s.work);
    s.fail(new Error('go build failed'));
    await p;
    s.runs.forgetSite('sho');
    expect(s.runs.get('go:shop').phase).toBe('failed');
    s.runs.forgetSite('shop');
    expect(s.runs.get('go:shop')).toBe(NO_RUN);
    // Removed while it runs: its end does not bring it back.
    const running = s.runs.start('go:shop', ['go'], s.work);
    s.runs.forgetSite('shop');
    s.say('late');
    s.fail(new Error('the folder is gone'));
    await running;
    expect(s.runs.get('go:shop')).toBe(NO_RUN);
  });
});
