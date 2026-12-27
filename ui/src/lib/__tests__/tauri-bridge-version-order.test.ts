// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js): the version pickers list
// what envkitd offers newest first by number, as the classic app does. The catalog's order is not
// version order (its last entry is the default: MariaDB 11.8.x listed after 13.0.2), so the
// list is sorted, and the default is what latestVersion preselects.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';

type Svc = { id: string; versions?: { version: string }[]; latestVersion?: string; hasUpdate?: boolean };
type Api = {
  status: () => Promise<{ bundledServices: Svc[] }>;
  services: { catalog: () => Promise<Svc[]> };
};

const MYSQL = ['5.7.44', '8.0.40', '8.4.3', '9.7.2', '10.11.20', '11.4.14', '12.3.4', '13.0.2', '11.8.10'];
const STATUS: { dataDir: string; sites: unknown[]; services: Record<string, unknown>[] } = {
  dataDir: 'C:\\envkit',
  sites: [],
  services: [
    { id: 'mariadb', label: 'MariaDB', installed: false, installable: '11.8.10', installableVersions: MYSQL, state: 'stopped', ports: [] },
    { id: 'mailpit', label: 'Mailpit', installed: false, installable: '1.21.8', installableVersions: ['1.30.3', '1.21.8'], state: 'stopped', ports: [] },
    { id: 'minio', label: 'MinIO', installed: false, installable: 'latest', installableVersions: ['latest'], state: 'stopped', ports: [] },
    { id: 'postgres', label: 'PostgreSQL', installed: false, installable: '17.2-2', installableVersions: ['latest', '17.2-1', '16.4', '17.2-2', '17.2', 'nightly'], state: 'stopped', ports: [] },
  ],
};

function loadBridge(status = STATUS) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string }) => {
            if (cmd !== 'envkit_op') return null;
            if (args.name === 'status') return status;
            return null;
          },
        },
        event: { listen: async () => () => {} },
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
  return (ctx.window as { __raw: Api }).__raw;
}

const NEWEST_FIRST = ['13.0.2', '12.3.4', '11.8.10', '11.4.14', '10.11.20', '9.7.2', '8.4.3', '8.0.40', '5.7.44'];

describe('tauri bridge: version picker order', () => {
  it('lists the offered versions newest first by number, with the default preselected', async () => {
    const st = await loadBridge().status();
    const mysql = st.bundledServices.find((s) => s.id === 'mysql')!;
    expect(mysql.versions!.map((v) => v.version)).toEqual(NEWEST_FIRST);
    expect(mysql.latestVersion).toBe('11.8.10');
    const mailpit = st.bundledServices.find((s) => s.id === 'mailpit')!;
    expect(mailpit.versions!.map((v) => v.version)).toEqual(['1.30.3', '1.21.8']);
    expect(mailpit.latestVersion).toBe('1.21.8');
    expect(st.bundledServices.find((s) => s.id === 'minio')!.versions!.map((v) => v.version)).toEqual(['latest']);
  });

  it('orders the onboarding catalog the same way', async () => {
    const cat = await loadBridge().services.catalog();
    expect(cat.find((s) => s.id === 'mysql')!.versions!.map((v) => v.version)).toEqual(NEWEST_FIRST);
  });

  it('is a total order: versions first, a release before its prerelease, equal numbers by the full string', async () => {
    const st = await loadBridge().status();
    expect(st.bundledServices.find((s) => s.id === 'postgres')!.versions!.map((v) => v.version)).toEqual(['17.2', '17.2-2', '17.2-1', '16.4', 'latest', 'nightly']);
  });

  it('shows a MySQL update only for a newer patch of the active line, and preselects it', async () => {
    const mysql = (patchUpdate: string | null, active: string) => ({
      ...STATUS,
      services: [{ id: 'mariadb', label: 'MariaDB', installed: true, version: active, activeVersion: active, installable: '11.8.10', installableVersions: MYSQL, patchUpdate, state: 'running', ports: [3306] }],
    });
    let svc = (await loadBridge(mysql('11.8.10', '11.8.9')).status()).bundledServices.find((s) => s.id === 'mysql')!;
    expect([svc.hasUpdate, svc.latestVersion]).toEqual([true, '11.8.10']);
    // 10.11.20 active: 11.8.10 is the catalog default but another line, so no dot.
    svc = (await loadBridge(mysql(null, '10.11.20')).status()).bundledServices.find((s) => s.id === 'mysql')!;
    expect([svc.hasUpdate, svc.latestVersion]).toEqual([false, '11.8.10']);
  });
});
