// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js) must hand back the SAME
// object for a namespace on every read. A new proxy per read made `envkit.ssh` a "changed"
// React dependency on every render, so an effect that
// loads from it re-ran forever (over 10,000 requests in minutes, once).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: { __TAURI__: { core: { invoke: async () => ({ ok: true }) } } },
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem() { return null; } },
    console,
    setTimeout,
    clearTimeout,
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
  };
  vm.createContext(ctx);
  vm.runInContext(src, ctx);
  return (ctx.window as { envkit: Record<string, Record<string, unknown>> }).envkit;
}

describe('window.envkit keeps one identity per namespace', () => {
  it('envkit.ssh is the same object on every read, and so are its functions', () => {
    const envkit = loadBridge();
    expect(envkit.ssh).toBe(envkit.ssh);
    expect(envkit.ssh.sessions).toBe(envkit.ssh.sessions);
    expect(envkit.services).toBe(envkit.services);
  });
});
