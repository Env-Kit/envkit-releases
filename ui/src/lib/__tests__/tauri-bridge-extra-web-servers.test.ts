// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): #234 "Also run on its own
// ports" goes to envkitd's services.setExtraWebServer, and the engine's per-site URLs through
// the extra web servers reach the window.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { setExtraWebServer: (id: string, enabled: boolean) => Promise<unknown>; sites: () => Promise<Array<Record<string, unknown>>> };
const STATUS = {
  services: [],
  sites: [{ name: 'shop', hostname: 'shop.test', url: 'https://shop.test', root: 'C:/Sites/shop', extraUrls: [{ server: 'apache', label: 'Apache', url: 'https://shop.test:8443', httpUrl: 'http://shop.test:8080' }] }],
  extraWebServers: [{ id: 'apache', label: 'Apache', http: 8080, https: 8443 }],
  ports: {},
};
type Call = { name: string; params: Record<string, unknown> };

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: Call[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: Record<string, unknown> }) => {
            if (cmd !== 'envkit_op') throw new Error(`unexpected command ${cmd}`);
            calls.push({ name: args.name, params: args.params });
            if (args.name === 'status') return STATUS;
            return args.name === 'services.setExtraWebServer' ? { server: 'apache', enabled: true, state: 'running', http: 8080, https: 8443 } : { ok: true };
          },
        },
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
  return { api: (ctx.window as { __raw: Api }).__raw, calls };
}

describe('tauri bridge: extra web servers (#234)', () => {
  it('turns one on and off through services.setExtraWebServer', async () => {
    const { api, calls } = loadBridge();
    const r = await api.setExtraWebServer('apache', true);
    expect(r).toEqual({ server: 'apache', enabled: true, state: 'running', http: 8080, https: 8443 });
    await api.setExtraWebServer('caddy', false);
    const sent = calls.filter((c) => c.name === 'services.setExtraWebServer');
    expect(sent).toEqual([
      { name: 'services.setExtraWebServer', params: { server: 'apache', enabled: true } },
      { name: 'services.setExtraWebServer', params: { server: 'caddy', enabled: false } },
    ]);
  });
});
