// The Tauri build's window.envkit.secrets (desktop/bridge/envkit-bridge.js): each call maps to
// its window-only secrets.* op with only its known params, files come from the OS dialogs, and a
// cancelled dialog sends nothing.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import type { SecretsAPI } from '@shared/secrets';

function loadBridge(answer: (name: string, params: Record<string, unknown>) => unknown, dialogs: { save?: () => unknown; open?: () => unknown } = {}) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ops: { name: string; params: Record<string, unknown> }[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: Record<string, unknown>) => {
            if (cmd === 'envkit_op') {
              ops.push({ name: args.name as string, params: args.params as Record<string, unknown> });
              return answer(args.name as string, args.params as Record<string, unknown>);
            }
            if (cmd === 'plugin:dialog|save') return dialogs.save ? dialogs.save() : null;
            if (cmd === 'plugin:dialog|open') return dialogs.open ? dialogs.open() : null;
            return null;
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
  return { api: (ctx.window as { __raw: { secrets: SecretsAPI } }).__raw.secrets, ops };
}

describe('tauri bridge: secrets', () => {
  it('maps calls to the secrets.* ops with only their params', async () => {
    const b = loadBridge(() => ({ ok: true }));
    await b.api.status();
    await b.api.list();
    await b.api.list('shop');
    await b.api.get('abc');
    await b.api.set({ name: 'K', project: 'shop', environment: 'local', type: 'token', extra: 'x' } as never, 'v');
    await b.api.set({ id: 'abc', name: 'K', project: 'shop', environment: 'local', type: 'bogus' as never });
    await b.api.delete('abc');
    await b.api.importEnv('shop', 'local', '/p/.env', false, true);
    await b.api.exportEnv('shop', 'production', '/p/.env.production', 'replace');
    await b.api.restore('/b.ekx', 'a long passphrase', 'replace');
    expect(b.ops).toEqual([
      { name: 'secrets.status', params: {} },
      { name: 'secrets.list', params: {} },
      { name: 'secrets.list', params: { project: 'shop' } },
      { name: 'secrets.get', params: { id: 'abc' } },
      { name: 'secrets.set', params: { item: { name: 'K', project: 'shop', environment: 'local', type: 'token' }, value: 'v' } },
      // An edit without a value keeps the saved one; an unknown type is kv.
      { name: 'secrets.set', params: { item: { id: 'abc', name: 'K', project: 'shop', environment: 'local', type: 'kv' } } },
      { name: 'secrets.delete', params: { id: 'abc' } },
      { name: 'secrets.importEnv', params: { project: 'shop', environment: 'local', path: '/p/.env', apply: true, overwrite: false, onlySecrets: true } },
      { name: 'secrets.exportEnv', params: { project: 'shop', environment: 'production', path: '/p/.env.production', mode: 'replace', apply: true } },
      { name: 'secrets.restore', params: { path: '/b.ekx', passphrase: 'a long passphrase', onConflict: 'replace' } },
    ]);
  });

  it('previews through the OS dialogs and sends nothing when one is cancelled', async () => {
    const cancelled = loadBridge(() => ({}));
    expect((await cancelled.api.previewImportEnv('shop', 'local')).canceled).toBe(true);
    expect((await cancelled.api.previewExportEnv('shop', 'local')).canceled).toBe(true);
    expect((await cancelled.api.backup('a long passphrase')).ok).toBe(false);
    expect(await cancelled.api.pickBackup()).toBeNull();
    expect(cancelled.ops).toEqual([]);

    const b = loadBridge((name) => (name === 'secrets.importEnv' ? { entries: [], skippedLines: [] } : { ok: true }), { open: () => 'C:\\site\\.env', save: () => 'C:\\site\\.env' });
    const pre = await b.api.previewImportEnv('shop', 'local');
    expect(pre.path).toBe('C:\\site\\.env');
    await b.api.previewExportEnv('shop', 'local');
    await b.api.backup('a long passphrase');
    expect(b.ops).toEqual([
      // A preview never applies.
      { name: 'secrets.importEnv', params: { project: 'shop', environment: 'local', path: 'C:\\site\\.env' } },
      { name: 'secrets.exportEnv', params: { project: 'shop', environment: 'local', path: 'C:\\site\\.env' } },
      { name: 'secrets.backup', params: { path: 'C:\\site\\.env', passphrase: 'a long passphrase' } },
    ]);
  });
});
