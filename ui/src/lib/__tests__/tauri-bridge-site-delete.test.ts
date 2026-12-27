// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): "Delete the project folder"
// asks envkitd to answer once the folder is out of the way (the dialog waited for the whole
// delete), and passes on what is left as codes for the toast.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { sitesActions: { deleteCompletely: (name: string, opts: object) => Promise<Record<string, unknown>> } };

describe('tauri bridge: delete a site with its folder', () => {
  it('does not wait for the files and keeps the problem codes', async () => {
    const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
    const problems = [{ code: 'emptyFolder', params: { path: 'C:/s/shop', programs: ['node.exe'] }, message: 'left' }];
    const calls: { name: string; params: unknown }[] = [];
    const win: Record<string, unknown> = {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: unknown }) => {
            if (cmd !== 'envkit_op') return null;
            calls.push({ name: args.name, params: args.params });
            if (args.name === 'sites.delete') return { name: 'shop', deletedRoot: null, problems, errors: ['left'], droppedDatabases: [], sites: [] };
            return { services: [], sites: [{ name: 'stale', root: '/s/stale' }] };
          },
        },
        event: { listen: async () => () => {} },
      },
      dispatchEvent: () => true,
    };
    const ctx: Record<string, unknown> = {
      window: win,
      navigator: { userAgent: 'node' },
      localStorage: { setItem() {}, getItem() { return null; } },
      console,
      setTimeout: () => 0,
      clearTimeout: () => {},
      TextEncoder,
      TextDecoder,
      URL,
      Promise,
    };
    vm.createContext(ctx);
    vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
    const out = await (win as { __raw: Api }).__raw.sitesActions.deleteCompletely('shop', { deleteFiles: true });
    const sent = calls.find((c) => c.name === 'sites.delete');
    expect(sent?.params).toEqual({ name: 'shop', deleteFiles: true, dropDatabases: false, background: true });
    expect(out.problems).toEqual(problems);
    expect(out.sites).toEqual([]);
  });
});
