// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): a call made while the shell
// is still on the launch's first connection to envkitd waits for it. The shell answers such a call
// `{code: DISCONNECTED, connecting: true}`; before, the page's first status/sites/config calls
// failed and the Dashboard showed "EnvKit failed to start" for good (an update's relaunch, with the
// previous daemon still stopping its services).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = { silo: { info: () => Promise<unknown> } };
type Refusal = { code: string; message: string; connecting?: boolean };

function loadBridge(answer: (name: string, attempt: number) => unknown) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const attempts = new Map<string, number>();
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string }) => {
            if (cmd !== 'envkit_op') throw new Error(`unexpected command ${cmd}`);
            const n = (attempts.get(args.name) ?? 0) + 1;
            attempts.set(args.name, n);
            return answer(args.name, n);
          },
        },
      },
    },
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem() { return null; } },
    console,
    // Real timers, shortened: the bridge asks again every 250 ms.
    setTimeout: (fn: () => void) => setTimeout(fn, 1),
    clearTimeout,
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
  };
  vm.createContext(ctx);
  vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
  return { api: (ctx.window as { __raw: Api }).__raw, attempts };
}

const refusal = (connecting?: boolean): Refusal => ({
  code: 'DISCONNECTED',
  message: 'EnvKit engine (envkitd) is not connected',
  ...(connecting === undefined ? {} : { connecting }),
});
const most = (attempts: Map<string, number>) => Math.max(...attempts.values());

describe('tauri bridge: calls during the first connection', () => {
  it('asks again until the engine is connected', async () => {
    const { api, attempts } = loadBridge((_name, attempt) => {
      if (attempt <= 3) throw refusal(true);
      return { installed: false };
    });
    await expect(api.silo.info()).resolves.toBeDefined();
    expect(most(attempts)).toBe(4);
  });

  it('fails at once when the launch is over and the engine is not connected', async () => {
    const { api, attempts } = loadBridge(() => {
      throw refusal(false);
    });
    await expect(api.silo.info()).rejects.toThrow('EnvKit engine (envkitd) is not connected');
    expect(most(attempts)).toBe(1);
  });

  it('gives up when the shell reports the failed start', async () => {
    const { api, attempts } = loadBridge((_name, attempt) => {
      throw refusal(attempt < 3);
    });
    await expect(api.silo.info()).rejects.toThrow('is not connected');
    expect(most(attempts)).toBe(3);
  });

  it('never repeats a call that the engine itself dropped', async () => {
    const { api, attempts } = loadBridge(() => {
      throw { code: 'DISCONNECTED', message: 'envkitd closed the connection' };
    });
    await expect(api.silo.info()).rejects.toThrow('envkitd closed the connection');
    expect(most(attempts)).toBe(1);
  });
});
