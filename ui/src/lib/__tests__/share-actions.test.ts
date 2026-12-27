import { describe, expect, it, vi } from 'vitest';
import { createShareActions, type ShareBusy } from '../share-actions';

function deferred<T = void>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function harness() {
  const state: { busy: ShareBusy; error: string | null } = { busy: null, error: null };
  const pendingStart = deferred<unknown>();
  const deps = {
    start: vi.fn(() => pendingStart.promise),
    stop: vi.fn(async () => {}),
    setBusy: (b: ShareBusy) => {
      state.busy = b;
    },
    setError: (e: string | null) => {
      state.error = e;
    },
    describeError: (err: unknown) => (err instanceof Error ? err.message : String(err)),
    onStopError: vi.fn(),
  };
  const actions = createShareActions(() => deps);
  return { state, deps, actions, pendingStart };
}

describe('share start / stop sequencing', () => {
  it('Stop works while a start is still pending (it used to be a no-op)', async () => {
    const { state, deps, actions } = harness();
    void actions.run({ provider: 'cloudflare' });
    expect(state.busy).toBe('start');

    const stopping = actions.stop();
    expect(deps.stop).toHaveBeenCalledTimes(1);
    expect(state.busy).toBe('stop');
    await stopping;
    expect(state.busy).toBeNull();
  });

  it('a cancelled start that rejects later does not flip the card to an error', async () => {
    const { state, actions, pendingStart } = harness();
    const running = actions.run({ provider: 'cloudflare' });
    await actions.stop();
    pendingStart.reject(new Error('The share was stopped before it came up.'));
    await running;
    expect(state.error).toBeNull();
    expect(state.busy).toBeNull();
  });

  it('a cancelled start that resolves later does not bring back its busy state', async () => {
    const { state, actions, pendingStart } = harness();
    const running = actions.run({ provider: 'cloudflare' });
    const stopping = actions.stop();
    pendingStart.resolve({});
    await running;
    await stopping;
    expect(state.busy).toBeNull();
    expect(state.error).toBeNull();
  });

  it('a start that is NOT cancelled still reports its error', async () => {
    const { state, actions, pendingStart } = harness();
    const running = actions.run({ provider: 'cloudflare' });
    pendingStart.reject(new Error('Cloudflare is limiting new quick tunnels'));
    await running;
    expect(state.error).toBe('Cloudflare is limiting new quick tunnels');
    expect(state.busy).toBeNull();
  });

  it('ignores a second start while one is running, and a second stop while stopping', async () => {
    const { deps, actions } = harness();
    void actions.run({ provider: 'cloudflare' });
    void actions.run({ provider: 'envkit' });
    expect(deps.start).toHaveBeenCalledTimes(1);
    const first = actions.stop();
    void actions.stop();
    expect(deps.stop).toHaveBeenCalledTimes(1);
    await first;
  });

  it('a failed stop is reported and releases the card', async () => {
    const { state, deps, actions } = harness();
    deps.stop.mockRejectedValueOnce(new Error('boom'));
    await actions.stop();
    expect(deps.onStopError).toHaveBeenCalledWith('boom');
    expect(state.busy).toBeNull();
  });
});
