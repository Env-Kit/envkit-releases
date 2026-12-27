// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): New project → WordPress →
// Version (issue #196). The picker's list comes from envkitd's wordpress.versions, and the chosen
// version reaches sites.createWordPress; the pinned release sends no version at all.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = {
  sitesActions: {
    wordpressVersions: () => Promise<unknown>;
    createWordPress: (name: string, options?: Record<string, unknown>, targetDir?: string, opId?: string) => Promise<unknown>;
  };
};
type Call = { name: string; params: Record<string, unknown> };

const LIST = { pinned: '7.1.4', latest: '7.1.5', versions: ['7.1.5', '7.0.9'] };

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: Call[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: Record<string, unknown> }) => {
            if (cmd !== 'envkit_op') return null;
            calls.push({ name: args.name, params: args.params });
            if (args.name === 'wordpress.versions') return LIST;
            if (args.name === 'sites.createWordPress') return { wordpress: { outcome: 'wizard' } };
            throw new Error(`not mocked: ${args.name}`);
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
  return { api: (ctx.window as { __raw: Api }).__raw, calls };
}

describe('tauri bridge: WordPress version picker', () => {
  it('reads the list from wordpress.versions', async () => {
    const { api, calls } = loadBridge();
    expect(await api.sitesActions.wordpressVersions()).toEqual(LIST);
    expect(calls.map((c) => c.name)).toEqual(['wordpress.versions']);
  });

  it('sends the chosen version with sites.createWordPress, and none for the pinned release', async () => {
    const { api, calls } = loadBridge();
    // The site list read after the create is not mocked; only the create's params matter here.
    await api.sitesActions.createWordPress('blog', { version: '6.9.12' }).catch(() => {});
    await api.sitesActions.createWordPress('news', { version: 'latest' }).catch(() => {});
    await api.sitesActions.createWordPress('shop', {}).catch(() => {});
    const sent = calls.filter((c) => c.name === 'sites.createWordPress').map((c) => [c.params.name, c.params.version]);
    expect(sent).toEqual([
      ['blog', '6.9.12'],
      ['news', 'latest'],
      ['shop', undefined],
    ]);
  });
});
