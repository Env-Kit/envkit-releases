// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): the Share dialog asks what a
// share of the site hides through envkitd's share.check, which only reads.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { share: { check: (name: string) => Promise<unknown> } };
type Call = { name: string; params: Record<string, unknown> };

const answer = { tools: [], vite: null, warnings: ['errors_visible'] };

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
            return args.name === 'share.check' ? answer : {};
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
  return { api: (ctx.window as { __raw: Api }).__raw, calls, source: src };
}

describe('tauri bridge: share.check', () => {
  it('asks for one site and changes nothing', async () => {
    const { api, calls, source } = loadBridge();
    expect(await api.share.check('shop')).toEqual(answer);
    expect(calls).toEqual([{ name: 'share.check', params: { name: 'shop' } }]);
    expect(source).not.toContain("mutate('share.check'");
  });
});
