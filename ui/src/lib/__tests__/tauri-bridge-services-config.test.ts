// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): what the pages read about
// the services: ports of every web server, MySQL/MariaDB by version, and when an update is offered.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import { configHttpsPort } from '../site-url';
import type { AppConfig } from '../types';

type Row = { id: string; name: string; hasUpdate: boolean; latestVersion?: string; versions?: { version: string; label: string }[] };
type Api = { status: () => Promise<{ bundledServices: Row[] }>; config: () => Promise<AppConfig> };

function loadBridge(services: Record<string, unknown>[], webServer = 'nginx') {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const status = {
    services: services.map((s) => ({ kind: 'service', state: 'stopped', installed: true, ports: [], ...s })),
    sites: [],
    ports: { http: 80, https: 443, apache_http: 18080, apache_https: 18443, caddy_http: 28080, caddy_https: 28443, frankenphp_http: 38080, frankenphp_https: 38443 },
  };
  const invoke = async (_cmd: string, args: { name: string }) => {
    if (args.name === 'status') return status;
    if (args.name === 'settings.general') return { web_server: webServer };
    return {};
  };
  const ctx: Record<string, unknown> = {
    window: { __TAURI__: { core: { invoke } } },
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
  return (ctx.window as { __raw: Api }).__raw;
}

const row = async (s: Record<string, unknown>) => (await loadBridge([s]).status()).bundledServices[0];

describe('tauri bridge: services', () => {
  it("gives every web server's HTTPS port", async () => {
    for (const [server, port] of [['nginx', 443], ['apache', 18443], ['caddy', 28443], ['frankenphp', 38443]] as const) {
      expect([server, configHttpsPort(await loadBridge([], server).config())]).toEqual([server, port]);
    }
  });

  it('names MySQL and MariaDB by their version', async () => {
    const installableVersions = ['13.0.2', '8.4.3', '5.7.44'];
    const mysql = await row({ id: 'mariadb', label: 'MariaDB', activeVersion: '8.4.3', installableVersions });
    expect(mysql.name).toBe('MySQL');
    expect(mysql.versions?.map((v) => v.label)).toEqual(['MariaDB 13.0.2', 'MySQL 8.4.3', 'MySQL 5.7.44']);
    expect((await row({ id: 'mariadb', label: 'MariaDB', activeVersion: '13.0.2', installableVersions })).name).toBe('MariaDB');
  });

  it("offers PHP an update only within the default's line", async () => {
    const php = { id: 'php', label: 'PHP', activeVersion: '8.4.28', installable: '8.5.13' };
    expect(await row({ ...php, patchUpdate: null })).toMatchObject({ hasUpdate: false, latestVersion: '8.5.13' });
    expect(await row({ ...php, patchUpdate: '8.4.29' })).toMatchObject({ hasUpdate: true, latestVersion: '8.4.29' });
    expect(await row({ id: 'nginx', label: 'nginx', activeVersion: '1.28.0', installable: '1.29.0' })).toMatchObject({ hasUpdate: true, latestVersion: '1.29.0' });
  });
});
