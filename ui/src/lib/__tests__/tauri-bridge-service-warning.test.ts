// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): a warning on envkitd's
// answer to an uninstall or a version switch (phpMyAdmin: the files changed but the web server
// did not reload), or to a site restore that left files out, is raised as 'envkit:warning',
// which ToastProvider shows as a warning toast.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { backup: { restore: (name: string, zip: string) => Promise<unknown> }; services: { uninstall: (id: string, v?: string) => Promise<unknown>; setActive: (id: string, v: string) => Promise<unknown> } };

function loadBridge(answer: (name: string) => unknown) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const warnings: string[] = [];
  const details: { message: string; key?: string; params?: unknown }[] = [];
  const win: Record<string, unknown> = {
    __TAURI__: { core: { invoke: async (_cmd: string, args: { name: string }) => answer(args.name) } },
    dispatchEvent: (e: { type: string; detail: { message: string } }) => {
      if (e.type === 'envkit:warning') {
        warnings.push(e.detail.message);
        details.push(e.detail);
      }
      return true;
    },
  };
  class CustomEvent {
    type: string;
    detail: unknown;
    constructor(type: string, init: { detail: unknown }) {
      this.type = type;
      this.detail = init.detail;
    }
  }
  const ctx: Record<string, unknown> = {
    window: win,
    CustomEvent,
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
  return { api: (win as { __raw: Api }).__raw, warnings, details };
}

describe('tauri bridge service warnings', () => {
  const status = { services: [{ id: 'phpmyadmin', runtimeId: 'phpmyadmin' }], sites: [] };
  it('raises the warning on an uninstall answer', async () => {
    const w = 'nginx: [emerg] unknown directive "x"';
    const { api, warnings } = loadBridge((name) => (name === 'services.uninstall' ? { ...status, warning: w } : status));
    await api.services.uninstall('phpmyadmin', '5.2.2');
    expect(warnings).toEqual([w]);
  });

  it('raises what a site restore left out', async () => {
    const { api, warnings } = loadBridge((name) => (name === 'backup.restore' ? { files: true, databases: [], preRestorePath: null, warning: 'left out' } : status));
    await expect(api.backup.restore('shop', 'C:/b.zip')).resolves.toMatchObject({ files: true });
    expect(warnings).toEqual(['left out']);
  });

  it('raises each part of a restore warning, with its key, values and tone', async () => {
    const never = { message: 'never had .env', key: 'siteDetail.backups.neverInBackup', params: { list: ['.env'], path: 'C:/s/shop.pre-restore-1' }, tone: 'info' };
    const answer = { files: true, databases: [], preRestorePath: null, warning: 'left out\n\nnever had .env', warnings: [{ message: 'left out' }, never] };
    const { api, warnings, details } = loadBridge((name) => (name === 'backup.restore' ? answer : status));
    await api.backup.restore('shop', 'C:/b.zip');
    expect(warnings).toEqual(['left out', 'never had .env']);
    expect(details[1]).toMatchObject(never);
  });

  it('raises nothing when the answer has no warning', async () => {
    const { api, warnings } = loadBridge(() => status);
    await api.services.setActive('phpmyadmin', '5.2.2');
    expect(warnings).toEqual([]);
  });
});
