// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): Sites → Link a folder with
// the name left empty names the site after the folder, as classic does. The bridge turned every
// `.` and `_` into `-` and lowercased it.
// "Hi, I’ve linked an existing Laravel project, but when doing so, I just went with all the default
// settings. I expected it to use the same name as the folder, but that’s not what happened—it added
// hyphens instead. It didn’t use to do this; has there been a change?"
// (folder C:\projects\apps.shop20.webadmin became apps-shop20-webadmin.test).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Added = Promise<{ added?: string }>;
type Api = { sitesActions: { linkExisting: (folder: string, name?: string) => Added; cloneGit: (url: string) => Added } };

function loadBridge() {
  const added: Array<{ name: string; root: string }> = [];
  const status = { dataDir: 'C:\\envkit', services: [], sites: [] };
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params?: { name: string; root: string } }) => {
            if (cmd !== 'envkit_op') return null;
            if (args.name === 'status') return status;
            if (args.name === 'sites.add' && args.params) {
              added.push(args.params);
              return { name: args.params.name };
            }
            if (args.name === 'sites.cloneGit') return { site: 'cloned' };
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
  return { api: (ctx.window as { __raw: Api }).__raw, added };
}

async function linkedName(folder: string, name?: string): Promise<string> {
  const { api, added } = loadBridge();
  await api.sitesActions.linkExisting(folder, name);
  return added[0].name;
}

describe('Link a folder: default site name', () => {
  it('keeps the folder name, dots included', async () => {
    expect(await linkedName('C:\\projects\\apps.shop20.webadmin')).toBe('apps.shop20.webadmin');
  });

  it('keeps case and underscores, and drops only characters classic drops', async () => {
    expect(await linkedName('C:\\projects\\My_App')).toBe('My_App');
    expect(await linkedName('/home/u/sites/My App!/')).toBe('MyApp');
  });

  it('trims what envkitd refuses in a site name, else falls back to site', async () => {
    expect(await linkedName('C:\\projects\\_private.')).toBe('private');
    expect(await linkedName('C:\\projects\\' + 'a'.repeat(62) + '.b')).toBe('a'.repeat(62));
    expect(await linkedName('C:\\projects\\!!!')).toBe('site');
  });

  it('uses the name the user typed', async () => {
    expect(await linkedName('C:\\projects\\apps.shop20.webadmin', 'webadmin')).toBe('webadmin');
  });
});

// Auto-park can add another site meanwhile, so the new one is not simply an unknown name in the list.
describe('Link and Clone say which site they added', () => {
  it('gives its name', async () => {
    const { api } = loadBridge();
    expect((await api.sitesActions.linkExisting('C:\\projects\\shop')).added).toBe('shop');
    expect((await api.sitesActions.cloneGit('https://example.com/a.git')).added).toBe('cloned');
  });
});
