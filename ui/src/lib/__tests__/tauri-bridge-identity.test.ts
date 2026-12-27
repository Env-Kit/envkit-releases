// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js) is a Proxy over the api.
// Pages keep its namespaces in hook dependencies (`const api = envkit.ssh`, then
// useCallback(..., [api]) and useEffect(..., [load])), so each read must return the same object.
// A new proxy per read re-ran a wizard's load on every render.
// "\"Add a server i already have\" setup in new envkit keeps flickering"
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

function loadEnvkit(): Record<string, unknown> {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const window: Record<string, unknown> = {
    __TAURI__: { core: { invoke: async () => ({ ok: true }) } },
  };
  const ctx: Record<string, unknown> = {
    window,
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
  vm.runInContext(src, ctx);
  return window.envkit as Record<string, unknown>;
}

describe('tauri bridge: stable identities', () => {
  it('returns the same namespace object on every read', () => {
    const envkit = loadEnvkit();
    expect(envkit.ssh).toBeTruthy();
    expect(envkit.ssh).toBe(envkit.ssh);
    expect(envkit.sites).toBe(envkit.sites);
    const ssh = envkit.ssh as Record<string, unknown>;
    expect(ssh.sessions).toBe(ssh.sessions);
  });

  it('returns the same stand-in for a namespace this build lacks', () => {
    const envkit = loadEnvkit();
    const a = envkit.noSuchNamespace as Record<string, unknown>;
    expect(a).toBe(envkit.noSuchNamespace);
    expect(a.deeper).toBe(a.deeper);
  });

  it('keeps a hook depending on envkit.ssh from re-running on every render', () => {
    const envkit = loadEnvkit();
    // What a dialog does per render: `const api = envkit.ssh!` feeds useCallback deps.
    const deps = Array.from({ length: 5 }, () => envkit.ssh);
    expect(new Set(deps).size).toBe(1);
  });
});
