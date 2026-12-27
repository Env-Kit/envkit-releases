// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js) in a window opened later (a torn-off Servers
// window, a reload): it never sees the launch's `connected` event, so its op list (caps) must come at startup, or every
// SSH feature check reads "off" (no stats row, no Snippets, fewer file actions; 1.0.12-test.3). And a session saved in
// another window reaches this one's list (servers.sshSessions).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Answer = (name: string) => unknown;

function loadBridge(answer: Answer) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: string[] = [];
  let shellEvent: ((msg: { payload: unknown }) => void) | null = null;
  const win: Record<string, unknown> = {
    __TAURI__: {
      core: {
        invoke: async (cmd: string, args: { name: string }) => {
          if (cmd !== 'envkit_op') return null;
          calls.push(args.name);
          return answer(args.name);
        },
      },
      event: {
        listen: (name: string, cb: (msg: { payload: unknown }) => void) => {
          if (name === 'envkit://event') shellEvent = cb;
        },
      },
    },
    dispatchEvent: () => true,
  };
  const ctx: Record<string, unknown> = {
    window: win,
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem: () => null },
    console,
    setTimeout: (fn: () => void, ms?: number) => setTimeout(fn, Math.min(ms ?? 0, 5)),
    clearTimeout,
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
  };
  vm.createContext(ctx);
  vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
  return { api: (win as any).__raw, calls, emit: (payload: unknown) => shellEvent?.({ payload }) };
}

const OPS = ['ops.list', 'ssh.sessions', 'ssh.snippets', 'ssh.saveEnv', 'ssh.moveSessions', 'ssh.stats', 'ssh.setLayout', 'sftp.chmod', 'sftp.archive'].map((name) => ({ name }));
const tick = () => new Promise((r) => setTimeout(r, 20));

describe('tauri bridge: a window opened after the launch', () => {
  it('asks for the op list on the first feature check, without a connected event', async () => {
    const { api, calls } = loadBridge((name) => (name === 'ops.list' ? OPS : null));
    await api.ssh.capsReady();
    expect(calls).toContain('ops.list');
    expect(api.ssh.capsKnown()).toBe(true);
    expect(api.ssh.caps()).toMatchObject({ snippets: true, envs: true, move: true, stats: true, layout: true });
    expect(api.ssh.sftp.caps()).toMatchObject({ chmod: true, archive: true });
  });

  it('tells a subscriber when the list arrives', async () => {
    let release: (v: unknown) => void = () => {};
    const { api } = loadBridge((name) => (name === 'ops.list' ? new Promise((r) => (release = r)) : null));
    let told = 0;
    api.ssh.onCaps(() => (told += 1));
    // The first check asks; a second one while it is on the way does not ask again.
    expect(api.ssh.caps().stats).toBe(false);
    expect(api.ssh.capsKnown()).toBe(false);
    await tick();
    release(OPS);
    await tick();
    expect(told).toBe(1);
    expect(api.ssh.caps().snippets).toBe(true);
  });

  it('an unreadable list leaves the features off and never blocks the page', async () => {
    const { api } = loadBridge(() => {
      throw { code: 'DISCONNECTED', message: 'not connected' };
    });
    await api.ssh.capsReady();
    expect(api.ssh.capsKnown()).toBe(false);
    expect(api.ssh.caps().snippets).toBe(false);
    // Something that isn't envkitd's list (no ops.list in it) is not taken as one.
    const other = loadBridge(() => [{ name: 'x' }]);
    await other.api.ssh.capsReady();
    expect(other.api.ssh.capsKnown()).toBe(false);
  });

  it('a session saved in another window reaches this window', async () => {
    const { api, emit } = loadBridge((name) => (name === 'ops.list' ? OPS : null));
    let n = 0;
    const off = api.ssh.onSessions(() => (n += 1));
    emit({ type: 'servers.sshSessions', data: { op: 'ssh.saveSession' } });
    expect(n).toBe(1);
    off();
    emit({ type: 'servers.sshSessions', data: { op: 'ssh.deleteSession' } });
    expect(n).toBe(1);
  });
});
