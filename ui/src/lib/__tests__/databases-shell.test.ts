import { describe, expect, it, vi } from 'vitest';

vi.mock('../store', () => ({
  bundledById: () => null,
  runtimeStatus: () => ({ state: 'stopped' }),
}));

import { buildDatabasesShell } from '../databases-shell';
import type { AppConfig, RuntimeService, Status } from '../types';

type ServiceConfig = NonNullable<AppConfig['services']>[string];

function config(adminer: ServiceConfig): AppConfig {
  return {
    services: {
      mysql: { port: 3307 },
      postgres: { port: 5433 },
      phpmyadmin: { enabled: true, hostname: 'pma.test' },
      pgadmin: { enabled: true, hostname: 'pgadmin.test' },
      adminer,
    },
  };
}

describe('buildDatabasesShell admin UIs', () => {
  it('keeps each legacy primary first and adds installed, enabled Adminer links', () => {
    const overview = buildDatabasesShell(null, config({
      path: '/opt/adminer/adminer.php',
      hostname: 'adminer.test',
    }));
    const [mysql, postgres, mongodb] = overview.engines;

    expect(mysql.adminUi).toBe(mysql.adminUis[0]);
    expect(mysql.adminUis.map((ui) => ui.kind)).toEqual(['phpmyadmin', 'adminer']);
    expect(mysql.adminUis[1]).toMatchObject({
      url: 'https://adminer.test/?server=127.0.0.1:3307&username=root',
      installed: true,
      enabled: true,
    });
    expect(postgres.adminUi).toBe(postgres.adminUis[0]);
    expect(postgres.adminUis[1]).toMatchObject({
      kind: 'adminer',
      url: 'https://adminer.test/?pgsql=127.0.0.1:5433&username=postgres',
    });
    expect(mongodb.adminUis).toEqual([mongodb.adminUi]);
  });

  it('lists Redis last, with no web admin UI (its page is the data browser)', () => {
    const redis = buildDatabasesShell(null, config({ path: '/opt/adminer/adminer.php' })).engines.at(-1)!;
    expect(redis).toMatchObject({ engine: 'redis', label: 'Redis', adminUis: [], databases: [] });
    expect(redis.adminUi).toBeUndefined();
  });

  it.each([
    ['not installed', { enabled: true }],
    ['disabled', { path: '/opt/adminer/adminer.php', enabled: false }],
  ])('does not list Adminer when it is %s', (_label, adminer) => {
    const overview = buildDatabasesShell(null, config(adminer));
    expect(overview.engines.every((engine) =>
      engine.adminUis.every((ui) => ui.kind !== 'adminer'),
    )).toBe(true);
  });
});

describe('buildDatabasesShell extra MySQL/MariaDB servers (#105)', () => {
  // Typed entries so a misspelled field or kind fails to compile instead of
  // silently making the filter skip the row.
  const statusWith = (services: RuntimeService[]) => ({ services }) as unknown as Status;
  const extra57: RuntimeService = {
    name: 'mysql-5.7.44',
    state: 'running',
    kind: 'mysql-instance',
    version: '5.7.44',
    port: '3308',
  };

  it('adds a card per RUNNING extra instance, with Adminer pointed at its port', () => {
    const status = statusWith([
      extra57,
      { name: 'mysql-9.7.2', state: 'stopped', kind: 'mysql-instance', version: '9.7.2', port: '3309' },
      { name: 'php-fpm-8.1.34', state: 'running', kind: 'php-isolated', version: '8.1.34' },
    ]);
    const overview = buildDatabasesShell(status, config({
      path: '/opt/adminer/adminer.php',
      hostname: 'adminer.test',
    }));

    expect(overview.engines.map((e) => e.instance ?? e.engine)).toEqual([
      'mysql',
      '5.7.44',
      'postgres',
      'mongodb',
      'redis',
    ]);
    const extra = overview.engines[1];
    expect(extra).toMatchObject({ engine: 'mysql', label: 'MySQL 5.7.44 · :3308', running: true });
    expect(extra.adminUis).toEqual([
      expect.objectContaining({ kind: 'adminer', url: 'https://adminer.test/?server=127.0.0.1:3308&username=root' }),
    ]);
  });

  it('offers no admin UI on an extra card when Adminer is not available', () => {
    const extra = buildDatabasesShell(statusWith([extra57]), config({ enabled: true })).engines[1];
    expect(extra.instance).toBe('5.7.44');
    expect(extra.adminUis).toEqual([]);
  });
});

describe('needsAdminUiEnable', () => {
  it('enables when off, stopped or failed; not while running or starting', async () => {
    const { needsAdminUiEnable } = await import('../databases-shell');
    expect(needsAdminUiEnable({ enabled: false, state: 'stopped' })).toBe(true);
    expect(needsAdminUiEnable({ enabled: true, state: 'stopped' })).toBe(true);
    expect(needsAdminUiEnable({ enabled: true, state: 'error' })).toBe(true);
    expect(needsAdminUiEnable({ enabled: true, state: 'running' })).toBe(false);
    expect(needsAdminUiEnable({ enabled: true, state: 'starting' })).toBe(false);
  });
});
