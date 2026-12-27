// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): the Databases page's MongoDB
// engine lists, creates and drops its databases through envkitd's db.* ops with engine "mongodb".
// A real message:
// "Error occurred in handler for 'envkit:db:create': Error: unknown database engine \"mongodb\""
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Details = { engine: string; databases: string[]; users: unknown[]; error?: string };
type Api = { databases: { create: (engine: string, name: string) => Promise<Details>; engineDetails: (engine: string) => Promise<Details> } };
type Call = { name: string; params: Record<string, unknown> };

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: Call[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: Record<string, unknown> }) => {
            if (cmd !== 'envkit_op') throw new Error(`unexpected command ${cmd}`);
            calls.push({ name: args.name, params: args.params });
            return args.name === 'db.list' ? ['blog', 'shop'] : { ok: true };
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

describe('tauri bridge: MongoDB databases', () => {
  it('creates with engine mongodb and lists the databases afterwards', async () => {
    const { api, calls } = loadBridge();
    const details = await api.databases.create('mongodb', 'blog');
    expect(calls).toEqual([
      { name: 'db.create', params: { engine: 'mongodb', name: 'blog' } },
      { name: 'db.list', params: { engine: 'mongodb' } },
    ]);
    expect(details).toEqual({ engine: 'mongodb', databases: ['blog', 'shop'], users: [] });
  });
});
