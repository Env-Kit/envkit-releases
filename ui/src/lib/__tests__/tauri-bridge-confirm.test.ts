// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): envkitd's ops refuse the Git
// actions that lose work, and a config export outside the home folder, unless the call says the
// user confirmed. The window asks first (the Discard dialog, the Clean up branches modal, the Save
// dialog), so its calls carry `confirm`; the other Git actions go out as they are.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = {
  site: { gitRun: (name: string, action: string, payload?: Record<string, unknown>) => Promise<unknown> };
  portable: { export: () => Promise<unknown> };
  projectConfig: { apply: (name: string, opts?: { items?: string[]; commands?: string[] }) => Promise<unknown> };
};
type Call = { name: string; params: Record<string, unknown> };

function loadBridge(savePath: string | null) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: Call[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: Record<string, unknown>; options?: unknown }) => {
            if (cmd === 'plugin:dialog|save') return savePath;
            if (cmd !== 'envkit_op') throw new Error(`unexpected command ${cmd}`);
            calls.push({ name: args.name, params: args.params });
            return args.name === 'portable.export' ? { ok: true, path: args.params.path } : { output: '' };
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

describe('tauri bridge: confirmed calls', () => {
  it('sends payload.confirm with the Git actions the window asks about first', async () => {
    const { api, calls } = loadBridge(null);
    await api.site.gitRun('blog', 'discardFile', { file: 'a.php' });
    await api.site.gitRun('blog', 'deleteGoneBranches', { branches: ['done'] });
    await api.site.gitRun('blog', 'forceDeleteGoneBranch', { branch: 'wip' });
    const git = calls.filter((c) => c.name === 'sites.gitRun').map((c) => c.params);
    expect(git).toEqual([
      { name: 'blog', action: 'discardFile', payload: { file: 'a.php', confirm: true } },
      { name: 'blog', action: 'deleteGoneBranches', payload: { branches: ['done'], confirm: true } },
      { name: 'blog', action: 'forceDeleteGoneBranch', payload: { branch: 'wip', confirm: true } },
    ]);
  });

  it('leaves the other Git actions as they are', async () => {
    const { api, calls } = loadBridge(null);
    await api.site.gitRun('blog', 'stage', { file: 'a.php' });
    await api.site.gitRun('blog', 'fetch');
    const git = calls.filter((c) => c.name === 'sites.gitRun').map((c) => c.params);
    expect(git).toEqual([
      { name: 'blog', action: 'stage', payload: { file: 'a.php' } },
      { name: 'blog', action: 'fetch', payload: {} },
    ]);
  });

  it('sends the chosen envkit.json items and the process commands the user confirmed', async () => {
    const { api, calls } = loadBridge(null);
    await api.projectConfig.apply('blog', { items: ['service:redis'] });
    await api.projectConfig.apply('blog', { items: ['process:Vite'], commands: ['npm run dev'] });
    await api.projectConfig.apply('blog');
    const sent = calls.filter((c) => c.name === 'projectConfig.apply').map(({ params }) => ({ ...params, opId: undefined }));
    expect(sent).toEqual([
      { name: 'blog', items: ['service:redis'] },
      { name: 'blog', items: ['process:Vite'], commands: ['npm run dev'] },
      { name: 'blog' },
    ]);
  });

  it('exports the config to the path of the Save dialog, confirmed', async () => {
    const { api, calls } = loadBridge('D:\\backups\\envkit-config.envkit.json');
    await expect(api.portable.export()).resolves.toMatchObject({ ok: true });
    expect(calls.filter((c) => c.name === 'portable.export').map((c) => c.params)).toEqual([{ path: 'D:\\backups\\envkit-config.envkit.json', confirm: true }]);
  });

  it('exports nothing when the Save dialog is cancelled', async () => {
    const { api, calls } = loadBridge(null);
    await expect(api.portable.export()).resolves.toEqual({ ok: false, canceled: true });
    expect(calls.some((c) => c.name === 'portable.export')).toBe(false);
  });
});
