// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): Settings → HTTPS → Remove trust.
// `ca.untrust` answers per store (system, the user's keychain on macOS, NSS databases on Linux).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { ssl: { untrust: () => Promise<{ ok: boolean; message: string }> } };

function untrust(answer: unknown) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: { invoke: async (_cmd: string, args?: { name?: string }) => (args?.name === 'ca.untrust' ? answer : {}) },
        event: { listen: async () => () => {} },
      },
    },
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem: () => null },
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
  return (ctx.window as { __raw: Api }).__raw.ssl.untrust();
}

describe('removing the trust in the local certificate', () => {
  it('is done when every store that had it let it go', async () => {
    expect(await untrust({ system: { ok: true, removed: true, error: null }, user: null, thumbprint: 'AB' })).toEqual({ ok: true, message: '' });
  });

  it('is not done when one store refused, and says why', async () => {
    expect(await untrust({ system: { ok: false, error: 'the prompt was declined' }, user: { ok: true, error: null } })).toEqual({
      ok: false,
      message: 'the prompt was declined',
    });
    expect((await untrust({ system: { ok: true }, nss: [{ ok: true }, { ok: false, error: 'locked' }] })).message).toBe('locked');
  });
});
