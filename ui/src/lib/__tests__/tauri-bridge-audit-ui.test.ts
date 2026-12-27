// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): config() carries the database ports, MySQL instances and SILO's switch; a
// service has an update when the catalog is above the installed record; reprovision really
// re-applies; devServerStatus answers; the dev log id survives an emptied status cache.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

/* eslint-disable @typescript-eslint/no-explicit-any */
type Answer = (name: string, params: any) => unknown;

function loadBridge(answer: Answer) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: string[] = [];
  let shellEvent: ((msg: { payload: unknown }) => void) | null = null;
  const win: Record<string, unknown> = {
    __TAURI__: {
      core: {
        invoke: async (cmd: string, args: { name: string; params: unknown }) => {
          if (cmd !== 'envkit_op') return null;
          calls.push(args.name);
          return answer(args.name, args.params);
        },
      },
      event: {
        listen: (name: string, cb: (msg: { payload: unknown }) => void) => {
          if (name === 'envkit://event') shellEvent = cb;
        },
      },
    },
    dispatchEvent: () => true,
  };
  class CustomEvent {
    constructor(
      public type: string,
      public init: unknown,
    ) {}
  }
  const ctx: Record<string, unknown> = {
    window: win,
    CustomEvent,
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem: () => null },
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
  return { api: (win as any).__raw, calls, emit: (payload: unknown) => shellEvent?.({ payload }) };
}

const svc = (id: string, extra: Record<string, unknown> = {}) => ({ id, label: id, kind: 'service', installed: true, state: 'stopped', ports: [], ...extra });
const site = (name: string, extra: Record<string, unknown> = {}) => ({ name, root: `/p/${name}`, hostname: `${name}.test`, ...extra });
const baseStatus = (over: Record<string, unknown> = {}) => ({
  dataDir: '/data',
  tld: 'test',
  ports: { http: 80, https: 443, mysql: 3307, postgres: 5433, mailpit_smtp: 1025, mailpit_http: 8025, caddy_http: 80, caddy_https: 443 },
  servicesOff: [],
  adminUis: {},
  services: [],
  sites: [],
  ...over,
});

describe('tauri bridge: config()', () => {
  it('carries the MySQL port and instances, the PostgreSQL port and SILO replaces_minio', async () => {
    const st = baseStatus({
      services: [svc('mariadb', { instances: { '8.4.3': { port: 3310, autostart: true } } }), svc('minio'), svc('silo', { replacesMinio: true })],
    });
    const { api } = loadBridge((name) => (name === 'settings.general' ? {} : st));
    const cfg = await api.config();
    expect(cfg.services.mysql.port).toBe(3307);
    expect(cfg.services.mysql.instances).toEqual({ '8.4.3': { port: 3310, autostart: true } });
    expect(cfg.services.postgres.port).toBe(5433);
    expect(cfg.services.silo.replaces_minio).toBe(true);
  });

  it('has no services.silo before SILO exists (an existing MinIO user sees no change)', async () => {
    const { api } = loadBridge((name) => (name === 'settings.general' ? {} : baseStatus({ services: [svc('mariadb'), svc('minio')] })));
    const cfg = await api.config();
    expect('silo' in cfg.services).toBe(false);
    expect(cfg.services.mysql.instances).toEqual({});
  });
});

describe('tauri bridge: installed version and updates', () => {
  const bundled = async (row: Record<string, unknown>) => {
    const { api } = loadBridge(() => baseStatus({ services: [svc('redis', row)] }));
    return (await api.statusLive()).bundledServices[0];
  };

  it('names the installed record, not the binary probe', async () => {
    expect((await bundled({ version: '8.4.3-probe', activeVersion: '8.4.3' })).installedVersion).toBe('8.4.3');
    // A binary EnvKit did not install has only the probe.
    expect((await bundled({ version: '7.2.4' })).installedVersion).toBe('7.2.4');
  });

  it('offers an update only when the catalog is above the installed record', async () => {
    expect((await bundled({ activeVersion: '8.4.9', installable: '8.4.10' })).hasUpdate).toBe(true);
    expect((await bundled({ activeVersion: '8.4.10', installable: '8.4.10' })).hasUpdate).toBe(false);
    expect((await bundled({ activeVersion: '8.5.0', installable: '8.4.10' })).hasUpdate).toBe(false);
    expect((await bundled({ activeVersion: '8.5.0-rc1', installable: '8.5.0' })).hasUpdate).toBe(true);
    // No record (a distro binary), nothing to install, not installed, or not a version: never.
    expect((await bundled({ version: '7.0.0', installable: '8.0.0' })).hasUpdate).toBe(false);
    expect((await bundled({ activeVersion: '7.0.0', installable: null })).hasUpdate).toBe(false);
    expect((await bundled({ installed: false, activeVersion: '7.0.0', installable: '8.0.0' })).hasUpdate).toBe(false);
    expect((await bundled({ activeVersion: 'RELEASE.2025-09-07', installable: 'RELEASE.2026-10-18' })).hasUpdate).toBe(false);
  });

  // "Error occurred in handler for
  // 'envkit:services:uninstall': Error: PHP-FPM comes from the system's packages, not a download".
  // envkitd flags such a service; the window hides Update/Uninstall on the flag.
  it("carries envkitd's systemPackages flag", async () => {
    expect((await bundled({ version: '8.3.6', installable: null, systemPackages: true })).systemPackages).toBe(true);
    expect((await bundled({ activeVersion: '8.4.10', installable: '8.4.10', systemPackages: false })).systemPackages).toBe(false);
    // An older envkitd without the field: offered as before.
    expect((await bundled({ activeVersion: '8.4.10' })).systemPackages).toBe(false);
  });
});

describe('tauri bridge: sitesActions.reprovision', () => {
  it('re-applies and syncs the hosts names', async () => {
    const { api, calls } = loadBridge((name) => (name === 'hosts.sync' ? { ok: true } : baseStatus({ sites: [site('shop')] })));
    const res = await api.sitesActions.reprovision('shop');
    expect(calls.filter((c) => c === 'apply' || c === 'hosts.sync')).toEqual(['apply', 'hosts.sync']);
    expect(res.sites.map((s: { name: string }) => s.name)).toEqual(['shop']);
  });

  it('fails when the hosts names could not be written, and for an unknown site', async () => {
    const failing = loadBridge((name) => (name === 'hosts.sync' ? { ok: false, error: 'admin prompt declined' } : baseStatus({ sites: [site('shop')] })));
    await expect(failing.api.sitesActions.reprovision('shop')).rejects.toThrow('admin prompt declined');
    const unknown = loadBridge(() => baseStatus());
    await expect(unknown.api.sitesActions.reprovision('nope')).rejects.toThrow('Site not found: nope');
    expect(unknown.calls).not.toContain('apply');
  });
});

describe('tauri bridge: dev server', () => {
  const st = baseStatus({ sites: [site('app', { command: 'npm run dev', proxyPort: 5173, devServer: { state: 'running', port: 5173 } })] });

  it('devServerStatus answers the status (it was always null)', async () => {
    const { api } = loadBridge((name) => (name === 'sites.detailExtra' ? {} : st));
    expect(await api.site.devServerStatus('app')).toBeTruthy();
  });

  it('logs.list names the dev log by its Electron id when the status cache was emptied meanwhile', async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => (release = r));
    const { api } = loadBridge(async (name) => {
      if (name === 'logs.list') {
        await gate;
        return [{ name: 'site-app.log', size: 1, modified: 1 }];
      }
      return name === 'sites.restartScheduler' ? null : st;
    });
    const listing = api.logs.list();
    // Any change elsewhere empties the cache while the list is still on its way.
    await api.site.restartScheduler('app');
    release();
    expect((await listing).map((l: { id: string }) => l.id)).toEqual(['dev:app']);
  });

  it('an append to a followed dev log keeps its Electron id with an empty status cache', async () => {
    const { api, emit } = loadBridge((name) => (name === 'status' ? st : null));
    const seen: string[] = [];
    api.logs.onAppend((e: { id: string }) => seen.push(e.id));
    await api.logs.follow('dev:app'); // no status was ever fetched
    emit({ type: 'logs.append', data: { id: 'site-app.log', text: 'ready\n' } });
    emit({ type: 'logs.append', data: { id: 'nginx-error.log', text: 'x\n' } });
    expect(seen).toEqual(['dev:app', 'nginx-error.log']);
  });
});
