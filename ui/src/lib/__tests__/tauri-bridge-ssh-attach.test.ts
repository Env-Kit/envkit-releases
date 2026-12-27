// The Tauri bridge's terminal stream (desktop/bridge/envkit-bridge.js): every attach gets an id
// from the shell (ssh.rs), and input, resize, ack and detach name it. A view that unmounts after its
// tab moved to another window detaches its own attach only; what is typed before the attach
// answered waits for its id. Plus the torn-off window calls (ssh_open_window, ssh_drop_at and friends).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import type { SshAPI } from '@shared/ssh';

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const cmds: { cmd: string; args: Record<string, unknown> }[] = [];
  let nextId = 0;
  let release: (() => void) | null = null;
  let dropAt: unknown = null;
  class Channel {
    onmessage: ((m: unknown) => void) | null = null;
  }
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          Channel,
          invoke: async (cmd: string, args: Record<string, unknown>) => {
            if (cmd === 'envkit_op') return {};
            cmds.push({ cmd, args });
            if (cmd === 'ssh_attach') {
              const id = ++nextId;
              // The first attach answers only when the test lets it.
              if (id === 1) await new Promise<void>((r) => (release = r));
              return id;
            }
            if (cmd === 'ssh_open_window') return 'ssh-2';
            if (cmd === 'ssh_windows') return ['ssh-2'];
            if (cmd === 'ssh_drop_at') return dropAt;
            return null;
          },
        },
        window: { getCurrentWindow: () => ({ label: 'ssh-2' }) },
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
  return { api: (ctx.window as { __raw: { ssh: SshAPI } }).__raw.ssh, cmds, release: () => release?.(), setDropAt: (v: unknown) => (dropAt = v) };
}

const flush = () => new Promise((r) => setImmediate(r));
const of = (b: ReturnType<typeof loadBridge>, cmd: string) => b.cmds.filter((c) => c.cmd === cmd).map((c) => c.args);

describe('tauri bridge: attach ids', () => {
  it('typing and acks before the attach answered wait for its id', async () => {
    const b = loadBridge();
    const att = b.api.attach('t1', () => {}, () => {});
    b.api.input('t1', 'l');
    b.api.ack('t1', 100);
    b.api.resize('t1', 80, 24);
    await flush();
    expect(of(b, 'ssh_input')).toEqual([]);
    b.release();
    await att.ready;
    await flush();
    expect(of(b, 'ssh_input')).toEqual([{ tab: 't1', attach: 1, data: 'l' }]);
    expect(of(b, 'ssh_ack')).toEqual([{ tab: 't1', attach: 1, bytes: 100 }]);
    expect(of(b, 'ssh_resize')).toEqual([{ tab: 't1', attach: 1, cols: 80, rows: 24 }]);
  });

  it('a view that detaches after a newer attach of the tab names its own id', async () => {
    const b = loadBridge();
    const first = b.api.attach('t1', () => {}, () => {});
    b.release();
    await first.ready;
    const second = b.api.attach('t1', () => {}, () => {});
    await second.ready;
    first.detach();
    await flush();
    expect(of(b, 'ssh_detach')).toEqual([{ tab: 't1', attach: 1 }]);
    // Input now goes on the newer attach.
    b.api.input('t1', 'x');
    await flush();
    expect(of(b, 'ssh_input').at(-1)).toEqual({ tab: 't1', attach: 2, data: 'x' });
    second.detach();
    await flush();
    expect(of(b, 'ssh_detach').at(-1)).toEqual({ tab: 't1', attach: 2 });
  });

  it('torn-off windows: label, list, open with the theme, close modes', async () => {
    const b = loadBridge();
    const w = b.api.window!;
    expect(w.label()).toBe('ssh-2');
    expect(await w.list()).toEqual(['ssh-2']);
    expect(await w.open('light')).toBe('ssh-2');
    await w.open('dark', { x: 1200.5, y: -40 });
    await w.open('dark', { x: Number.NaN, y: 3 });
    await w.close('close');
    await w.close('anything' as never);
    expect(of(b, 'ssh_open_window')).toEqual([
      { theme: 'light', at: null },
      { theme: 'dark', at: [1200.5, -40] },
      { theme: 'dark', at: null },
    ]);
    expect(of(b, 'ssh_window_close')).toEqual([{ mode: 'close' }, { mode: 'asking' }]);
  });

  it('dropAt: the window under the pointer or the spot for a new one; null where unknown (Wayland)', async () => {
    const b = loadBridge();
    const w = b.api.window!;
    expect(await w.dropAt()).toBeNull();
    b.setDropAt({ window: 'main', x: 10, y: 20 });
    expect(await w.dropAt()).toEqual({ window: 'main', x: 10, y: 20 });
    b.setDropAt({ window: null, x: -5, y: 7 });
    expect(await w.dropAt()).toEqual({ window: null, x: -5, y: 7 });
  });
});
