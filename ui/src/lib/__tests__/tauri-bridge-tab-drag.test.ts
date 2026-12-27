// The Tauri bridge's tab-drag calls (desktop/bridge/envkit-bridge.js → desktop/src/tab_drag.rs):
// what reaches the shell is checked here, a window hears only the drop marker meant for it, and a
// new window starts with the carries the shell wrote into its first script.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import type { TabDragAPI } from '@shared/tab-drag';

function loadBridge(answer: unknown) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const cmds: { cmd: string; args: Record<string, unknown> }[] = [];
  let push: ((m: { payload: unknown }) => void) | null = null;
  const ctx: Record<string, unknown> = {
    window: {
      __envkitCarry: { 'files:s1': { v: 1 } },
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: Record<string, unknown>) => {
            if (cmd === 'envkit_op') return {};
            cmds.push({ cmd, args });
            return cmd === 'tab_drag_start' ? answer : null;
          },
        },
        event: {
          listen: (name: string, cb: (m: { payload: unknown }) => void) => {
            if (name === 'envkit://event') push = cb;
            return Promise.resolve(() => {});
          },
        },
        window: { getCurrentWindow: () => ({ label: 'files-2' }) },
      },
    },
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem() { return null; } },
    console,
    setTimeout: () => 0,
    clearTimeout: () => {},
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
    Date,
  };
  vm.createContext(ctx);
  vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
  const api = (ctx.window as { __raw: { tabDrag: TabDragAPI } }).__raw.tabDrag;
  return { api, cmds, push: (type: string, data: unknown) => push?.({ payload: { type, data } }) };
}

describe('bridge: tab drags', () => {
  it('starts the ghost with clean arguments and returns its id (null where there is none)', async () => {
    const b = loadBridge(4);
    expect(await b.api.start({ kind: 'ssh', name: 'x'.repeat(500), hintNew: 'n', hintMove: 'm', theme: 'light', rtl: true })).toBe(4);
    const a = b.cmds[0].args;
    expect(b.cmds[0].cmd).toBe('tab_drag_start');
    expect(a).toMatchObject({ kind: 'ssh', hintNew: 'n', hintMove: 'm', theme: 'light', rtl: true });
    expect(String(a.name).length).toBe(200);
    expect(await loadBridge(null).api.start({ kind: 'files', name: 'a', hintNew: '', hintMove: '', theme: 'dark', rtl: false })).toBeNull();
    expect(await loadBridge('9').api.start({ kind: 'files', name: 'a', hintNew: '', hintMove: '', theme: 'dark', rtl: false })).toBeNull();
  });

  it('out and end name the drag; a bad id sends nothing', async () => {
    const b = loadBridge(1);
    await b.api.out(3, true);
    await b.api.end(3);
    await b.api.end(0);
    await b.api.out(-1, true);
    expect(b.cmds).toEqual([
      { cmd: 'tab_drag_out', args: { id: 3, out: true } },
      { cmd: 'tab_drag_end', args: { id: 3 } },
    ]);
  });

  it('a window hears only its own drop marker', async () => {
    const b = loadBridge(1);
    await new Promise((r) => setImmediate(r));
    const seen: unknown[] = [];
    b.api.onOver((o) => seen.push(o));
    b.push('app.tabDragOver', { to: 'main', over: { kind: 'files', x: 1, y: 2 } });
    b.push('app.tabDragOver', { to: 'files-2', over: { kind: 'files', x: 10, y: 20 } });
    b.push('app.tabDragOver', { to: 'files-2', over: { kind: 'files', x: 'a', y: 20 } });
    b.push('app.tabDragOver', { to: 'files-2', over: null });
    expect(seen).toEqual([{ kind: 'files', x: 10, y: 20 }, null, null]);
  });

  it('carries: sent to the shell, heard from it, and the first script\'s', async () => {
    const b = loadBridge(1);
    await new Promise((r) => setImmediate(r));
    expect(b.api.carried()).toEqual({ 'files:s1': { v: 1 } });
    await b.api.carry('ssh:t1', { v: 1 });
    expect(b.cmds.at(-1)).toEqual({ cmd: 'tab_carry', args: { key: 'ssh:t1', value: { v: 1 } } });
    const got: unknown[] = [];
    b.api.onCarry((k, v) => got.push([k, v]));
    b.push('app.tabCarry', { key: 'files:s2', value: 3 });
    expect(got).toEqual([['files:s2', 3]]);
  });
});
