// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): Site → Run → Dev server's
// script field keeps arguments after ` -- `. envkitd saves `dev -- --host ::` as the command line
// `npm run dev -- --host ::` (it once refused it); reading only
// `dev` back would drop the arguments on the next save.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { site: { detail: (name: string) => Promise<{ devServer?: { enabled?: boolean; script?: string; command?: string; port?: number } | null }> } };

function loadBridge(command: string, dev: object = { proxyPort: 5171, command }) {
  const status = {
    dataDir: 'C:\envkit',
    services: [],
    sites: [{ name: 'app', root: 'C:\sites\app', framework: 'vite', ...dev }],
  };
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string }) => {
            if (cmd !== 'envkit_op') return null;
            if (args.name === 'status') return status;
            return {};
          },
        },
        event: { listen: async () => () => {} },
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
  return (ctx.window as { __raw: Api }).__raw;
}

describe('dev server script field', () => {
  it('keeps the arguments of a command line envkitd saved from it', async () => {
    const d = await loadBridge('npm run dev -- --host :: --port 5171 --strictPort').site.detail('app');
    expect(d.devServer?.script).toBe('dev -- --host :: --port 5171 --strictPort');
    expect(d.devServer?.port).toBe(5171);
  });

  it('reads a plain script command as its name, and anything else as the command itself', async () => {
    expect((await loadBridge('npm run start').site.detail('app')).devServer?.script).toBe('start');
    // Shown as `dev`, the next save of the port would replace the command.
    for (const own of ['laravel dev', './serve.sh', 'pnpm run dev --silent']) {
      const ds = (await loadBridge(own).site.detail('app')).devServer;
      expect(ds).toMatchObject({ enabled: true, port: 5171, command: own });
      expect(ds?.script).toBeUndefined();
    }
  });

  it('shows what is kept of a dev server that is off', async () => {
    const kept = async (command: string) => (await loadBridge('', { savedDev: { port: 4000, command } }).site.detail('app')).devServer;
    expect(await kept('npm run dev -- --host ::')).toMatchObject({ enabled: false, port: 4000, script: 'dev -- --host ::' });
    // No script name stands for it: saving one would replace the command.
    const own = await kept('./serve.sh');
    expect(own).toMatchObject({ enabled: false, port: 4000, command: './serve.sh' });
    expect(own?.script).toBeUndefined();
  });
});
