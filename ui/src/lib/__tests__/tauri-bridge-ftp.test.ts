// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): Services → FTP (the engine's
// built-in FTP server, envkit-releases#71) reaches envkitd's ftp.* ops, and its start/stop go
// through the generic services.start / services.stop with id "ftp".
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Api = {
  ftp: {
    getSettings: () => Promise<unknown>;
    saveSettings: (p: Record<string, unknown>) => Promise<unknown>;
    addUser: (name: string, password: string, home?: string) => Promise<unknown>;
    setPassword: (name: string, password: string) => Promise<unknown>;
    setHome: (name: string, home: string) => Promise<unknown>;
    removeUser: (name: string) => Promise<unknown>;
  };
  service: { start: (runtime: string) => Promise<unknown>; stop: (runtime: string) => Promise<unknown> };
};
type Call = { name: string; params: Record<string, unknown> };

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: Call[] = [];
  const status = {
    services: [{ id: 'ftp', label: 'FTP', kind: 'ftp', installed: true, state: 'stopped', ports: [2121], installableVersions: [] }],
    sites: [],
    ports: {},
    dataDir: 'C:/data',
  };
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: Record<string, unknown> }) => {
            if (cmd !== 'envkit_op') return null;
            calls.push({ name: args.name, params: args.params });
            return args.name === 'status' ? status : { state: 'running' };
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

describe('tauri bridge: FTP service', () => {
  it('maps the Settings tab to the ftp.* ops', async () => {
    const { api, calls } = loadBridge();
    await api.ftp.getSettings();
    await api.ftp.saveSettings({ port: 2222, enabled: true, allowLan: true });
    await api.ftp.addUser('alice', 'pw-123456');
    await api.ftp.setPassword('alice', 'pw-654321');
    await api.ftp.setHome('alice', 'site-a');
    await api.ftp.removeUser('alice');
    expect(calls.filter((c) => c.name.startsWith('ftp.'))).toEqual([
      { name: 'ftp.settings', params: {} },
      { name: 'ftp.saveSettings', params: { patch: { port: 2222, enabled: true, allowLan: true } } },
      { name: 'ftp.addUser', params: { name: 'alice', password: 'pw-123456', home: '' } },
      { name: 'ftp.setPassword', params: { name: 'alice', password: 'pw-654321' } },
      { name: 'ftp.setHome', params: { name: 'alice', home: 'site-a' } },
      { name: 'ftp.removeUser', params: { name: 'alice' } },
    ]);
  });

  it('starts and stops it as service id ftp', async () => {
    const { api, calls } = loadBridge();
    await api.service.start('ftp');
    await api.service.stop('ftp');
    const ops = calls.filter((c) => c.name === 'services.start' || c.name === 'services.stop');
    expect(ops.map((c) => [c.name, c.params.id])).toEqual([
      ['services.start', 'ftp'],
      ['services.stop', 'ftp'],
    ]);
  });
});
