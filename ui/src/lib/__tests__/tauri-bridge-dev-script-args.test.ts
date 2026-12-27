// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): Site → Run → Dev server's
// script field keeps arguments after ` -- `. envkitd saves `dev -- --host ::` as the command line
// `npm run dev -- --host ::` (it once refused it); reading only
// `dev` back would drop the arguments on the next save.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { site: { detail: (name: string) => Promise<{ devServer?: { script?: string; port?: number } | null }> } };

function loadBridge(command: string) {
  const status = {
    dataDir: 'C:\envkit',
    services: [],
    sites: [{ name: 'app', root: 'C:\sites\app', framework: 'vite', proxyPort: 5171, command }],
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

  it('reads a plain script command as its name, and anything else as dev', async () => {
    expect((await loadBridge('npm run start').site.detail('app')).devServer?.script).toBe('start');
    expect((await loadBridge('pnpm run dev --silent').site.detail('app')).devServer?.script).toBe('dev');
    expect((await loadBridge('./serve.sh').site.detail('app')).devServer?.script).toBe('dev');
  });
});
