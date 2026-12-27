import { describe, expect, it } from 'vitest';
import type { DatabasesOverview } from '@shared/ipc';
import { dbServerMeta, dbViewPath, hasDatabase, pickServer, resolveDbView } from '../databases-view';
import type { AppConfig, Status } from '../types';

function server(instance?: string): DatabasesOverview['engines'][number] {
  const adminUi = { kind: 'phpmyadmin' as const, label: 'phpMyAdmin', hostname: 'pma.test', enabled: true };
  return {
    engine: 'mysql',
    instance,
    label: instance ?? 'MySQL / MariaDB',
    installed: true,
    running: true,
    databases: [],
    users: [],
    adminUi,
    adminUis: [adminUi],
  };
}

describe('resolveDbView', () => {
  it('prefers the deep link, then the remembered view, then the Overview', () => {
    expect(resolveDbView('postgres', 'mongodb')).toBe('postgres');
    expect(resolveDbView(undefined, 'mongodb')).toBe('mongodb');
    expect(resolveDbView('redis', 'mongodb')).toBe('redis');
    expect(resolveDbView('sqlite', 'nope')).toBe('overview');
  });
});

describe('dbViewPath', () => {
  it('builds Overview, engine and extra-server routes', () => {
    expect(dbViewPath('overview')).toBe('/databases');
    expect(dbViewPath('mysql')).toBe('/databases/mysql');
    expect(dbViewPath('mysql', '5.7.44')).toBe('/databases/mysql?server=5.7.44');
  });

  it('opens the snapshots of one database, also one that is gone', () => {
    expect(dbViewPath('postgres', undefined, 'shop')).toBe('/databases/postgres?snapshots=shop');
    expect(dbViewPath('mysql', '5.7.44', 'a_b')).toBe('/databases/mysql?server=5.7.44&snapshots=a_b');
    expect([hasDatabase('mysql', ['shop'], 'Shop'), hasDatabase('postgres', ['shop'], 'Shop')]).toEqual([true, false]);
  });
});

describe('pickServer', () => {
  const servers = [server(), server('5.7.44')];

  it('returns the requested extra server while it runs', () => {
    expect(pickServer(servers, '5.7.44')?.instance).toBe('5.7.44');
  });

  it('falls back to the main server when the requested one is gone', () => {
    expect(pickServer(servers, '8.0.1')?.instance).toBeUndefined();
    expect(pickServer(servers, null)?.instance).toBeUndefined();
  });
});

describe('dbServerMeta', () => {
  const status = {
    services: [
      { name: 'postgres', state: 'running', port: '5433' },
      { name: 'mysql-5.7.44', state: 'running', port: '3310', kind: 'mysql-instance', version: '5.7.44' },
    ],
    bundledServices: [
      { id: 'postgres', name: 'PostgreSQL', description: '', installed: true, installedVersion: '17.2', versions: [] },
      { id: 'mysql', name: 'MySQL', description: '', installed: true, installedVersion: '11.4.2', versions: [] },
    ],
    sites: [],
  } as Status;
  const config: AppConfig = { services: { mysql: { port: 3307 } } };

  it('reads the live port, then the configured one, then the default', () => {
    expect(dbServerMeta(status, config, { engine: 'postgres', installed: true })).toEqual({
      version: '17.2',
      port: '5433',
    });
    expect(dbServerMeta(status, config, { engine: 'mysql', installed: true })).toEqual({
      version: '11.4.2',
      port: '3307',
    });
    expect(dbServerMeta(status, null, { engine: 'mongodb', installed: true }).port).toBe('27017');
  });

  it('describes an extra MySQL/MariaDB server by its own version and port', () => {
    expect(dbServerMeta(status, config, { engine: 'mysql', instance: '5.7.44', installed: true })).toEqual({
      version: '5.7.44',
      port: '3310',
    });
  });

  it('has nothing to say about an engine that is not installed', () => {
    expect(dbServerMeta(status, config, { engine: 'mongodb', installed: false })).toEqual({});
  });
});
