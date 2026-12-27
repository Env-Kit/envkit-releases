// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): the Sites card's dev control.
// A site switched from Vite to Laravel or static keeps its dev server settings, and the card still
// offered to start that server. envkitd refused it:
// "Error occurred in handler for 'envkit:sites:setDevServerPatch': Error: A dev server is only available for Node/React/Next.js sites"
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Info = { hasScripts: boolean; dev: { kind: string; state: string } | null };
type Api = { site: { devStatus: () => Promise<Record<string, Info>> } };

function devStatus(site: Record<string, unknown>, scripts = ['dev']) {
  const status = { dataDir: '/data', services: [], sites: [{ name: 'app', root: '/sites/app', ...site }] };
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string }) => {
            if (cmd !== 'envkit_op') return null;
            if (args.name === 'status') return status;
            if (args.name === 'sites.scripts') {
              return { hasPackageJson: true, valid: true, scripts: scripts.map((name) => ({ name, runnable: true })) };
            }
            if (args.name === 'sites.scriptRuns') return [];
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
  return (ctx.window as { __raw: Api }).__raw.site.devStatus();
}

const kept = { proxyPort: 5171, command: 'npm run dev', classicDev: { enabled: true, port: 5171, script: 'dev' } };

describe('Sites card dev control', () => {
  it('runs the dev script, not the kept dev server, on a site switched away from Node', async () => {
    for (const framework of ['laravel', 'static', 'wordpress']) {
      const out = await devStatus({ ...kept, framework, devServerActive: false });
      expect(out.app, framework).toEqual({ hasScripts: true, dev: { kind: 'script', state: 'stopped' } });
    }
  });

  it('offers nothing there without a dev script', async () => {
    const out = await devStatus({ ...kept, framework: 'laravel', devServerActive: false }, ['build']);
    expect(out.app).toEqual({ hasScripts: true, dev: null });
  });

  it('keeps the dev server on Node sites, Laravel for Rust/Go, and a command of this build', async () => {
    for (const framework of ['vite', 'nextjs', 'node', 'laravel-rust', 'laravel-go']) {
      const out = await devStatus({ ...kept, framework, devServerActive: true });
      expect(out.app.dev?.kind, framework).toBe('devServer');
    }
    const own = await devStatus({ proxyPort: 5171, command: './serve.sh', framework: 'laravel', devServerActive: true });
    expect(own.app.dev?.kind).toBe('devServer');
  });

  it('still leaves out a reverse-proxy site', async () => {
    expect(await devStatus({ proxyPort: 3000, framework: 'proxy' })).toEqual({});
  });
});
