// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): the Sites list carries a
// site's real internet names and its "Use on this computer" switch (#448), so the Sites page can
// show the "Real domain" badge. 1.0.12-test.1: uiSite() dropped both, so the badge never showed.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type UiSite = { name: string; publicHosts?: boolean; publicNames?: string[] };
type Api = { sites: () => Promise<UiSite[]>; status: () => Promise<{ sites?: UiSite[] }> };

function loadBridge() {
  const status = {
    dataDir: 'C:\envkit',
    services: [],
    sites: [
      { name: 'shop', root: 'C:\sites\shop', framework: 'laravel', publicHosts: true, publicNames: ['shop.example.com'] },
      { name: 'blog', root: 'C:\sites\blog', framework: 'wordpress', publicHosts: false, publicNames: ['blog.example.com'] },
      { name: 'local', root: 'C:\sites\local', framework: 'generic' },
    ],
  };
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: { invoke: async (cmd: string, args: { name: string }) => (cmd === 'envkit_op' && args.name === 'status' ? status : cmd === 'envkit_op' ? {} : null) },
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

describe('Sites list: real domain', () => {
  it('passes publicHosts and publicNames through to the Sites page', async () => {
    const sites = await loadBridge().sites();
    const by = (n: string) => sites.find((s) => s.name === n)!;
    expect(by('shop').publicHosts).toBe(true);
    expect(by('shop').publicNames).toEqual(['shop.example.com']);
    expect(by('blog').publicHosts).toBe(false);
    expect(by('blog').publicNames).toEqual(['blog.example.com']);
    expect(by('local').publicHosts).toBe(false);
    expect(by('local').publicNames).toEqual([]);
  });
});
