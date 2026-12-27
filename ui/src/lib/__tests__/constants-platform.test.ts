import { afterEach, describe, expect, it, vi } from 'vitest';

async function load(platform: string) {
  vi.resetModules();
  vi.doMock('@/lib/envkit', () => ({ envkit: { platform }, isNewApp: () => true }));
  return import('../constants');
}

afterEach(() => {
  vi.doUnmock('@/lib/envkit');
  vi.resetModules();
});

describe('runtime rows per platform', () => {
  // Without a runtime row a service page has no Start or Stop button.
  it.each(['win32', 'darwin', 'linux'])('memcached can be started on %s', async (platform) => {
    const c = await load(platform);
    expect(c.BUNDLED_RUNTIME.memcached).toBe('memcached');
    expect(c.SETTINGS_SERVICES.some((s) => s.key === 'memcached')).toBe(true);
  });

  it('is not suggested off Windows, and Apache stays Windows only', async () => {
    const mac = await load('darwin');
    expect(mac.QUIET_UNTIL_INSTALLED.has('memcached')).toBe(true);
    expect(mac.BUNDLED_RUNTIME.apache).toBeUndefined();
    const win = await load('win32');
    expect(win.QUIET_UNTIL_INSTALLED.has('memcached')).toBe(false);
  });

  // envkit-releases#275: "When EnvKit is started/restarted; Mariadb does not automatically start;
  // other services such as valkey, Redis, Typesense, nginx e.t.c start automatically." The switch
  // that decides it was labelled "MySQL" only.
  it.each(['win32', 'darwin', 'linux'])('the MySQL switch in Settings names MariaDB on %s', async (platform) => {
    const c = await load(platform);
    expect(c.SETTINGS_SERVICES.find((s) => s.key === 'mysql')?.label).toBe('MySQL / MariaDB');
  });
});
