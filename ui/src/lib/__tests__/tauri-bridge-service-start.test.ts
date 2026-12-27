// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): service.start rejects with
// envkitd's reason when the service fails to start, as Electron's envkit:service:start does, so the
// Dashboard keeps it as the row's dismissible error (Retry, Dismiss error). service.restart does
// the same: a restart that left the service down used to resolve as if it had come back.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { service: { start: (runtime: string) => Promise<unknown>; restart: (runtime: string) => Promise<unknown> } };

function loadBridge(answer: (name: string, params: Record<string, unknown>) => unknown) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: string[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: Record<string, unknown> }) => {
            if (cmd !== 'envkit_op') throw new Error(`unexpected command ${cmd}`);
            calls.push(args.name);
            return answer(args.name, args.params);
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
  };
  vm.createContext(ctx);
  vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
  return { api: (ctx.window as { __raw: Api }).__raw, calls };
}

describe('tauri bridge service.start', () => {
  it('rejects with the reason when envkitd reports the start failed', async () => {
    const reason = 'port 46380 is in use by pid 4242 (C:\\hold\\powershell.exe)';
    const { api, calls } = loadBridge((name) => (name === 'services.start' ? { id: 'redis', state: 'failed', reason } : {}));
    await expect(api.service.start('redis')).rejects.toThrow(reason);
    expect(calls).toContain('services.start');
  });

  it('resolves with the status when the service runs', async () => {
    const { api } = loadBridge((name) => (name === 'services.start' ? { id: 'redis', state: 'running', pid: 7 } : {}));
    await expect(api.service.start('redis')).resolves.toMatchObject({ state: 'running' });
  });

  it('names the service when a failed status carries no reason', async () => {
    const { api } = loadBridge((name) => (name === 'services.start' ? { id: 'redis', state: 'failed' } : {}));
    await expect(api.service.start('redis')).rejects.toThrow('redis did not start.');
  });
});

describe('tauri bridge service.restart', () => {
  it('rejects with the reason when the service did not come back', async () => {
    const reason = 'redis exited while starting (exit code: 1)';
    const { api, calls } = loadBridge((name) => (name === 'services.restart' ? { id: 'redis', state: 'failed', reason } : {}));
    await expect(api.service.restart('redis')).rejects.toThrow(reason);
    expect(calls).toContain('services.restart');
  });

  it('names the service when a failed status carries no reason', async () => {
    const { api } = loadBridge((name) => (name === 'services.restart' ? { id: 'redis', state: 'failed' } : {}));
    await expect(api.service.restart('redis')).rejects.toThrow('redis did not start again.');
  });

  it('resolves with the status when the service runs again', async () => {
    const { api } = loadBridge((name) => (name === 'services.restart' ? { id: 'redis', state: 'running', pid: 9 } : {}));
    await expect(api.service.restart('redis')).resolves.toMatchObject({ state: 'running', pid: 9 });
  });
});

describe('tauri bridge ports.suggest', () => {
  it("passes envkitd's answer through", async () => {
    const answer = { key: 'mysql', current: 3306, port: 3307 };
    const { api, calls } = loadBridge((name, params) => (name === 'ports.suggest' && params.key === 'mysql' ? answer : {}));
    await expect((api as unknown as { ports: { suggest: (k: string) => Promise<unknown> } }).ports.suggest('mysql')).resolves.toEqual(answer);
    expect(calls).toContain('ports.suggest');
  });
});
