import type { DatabasesOverview } from '@shared/ipc';
import type { AppConfig, Status } from './types';
import { bundledById, runtimeStatus } from './store';
import { mysqlEngineName } from './mysql-engine';
import { adminerUrl } from '../../../shared/adminer-links';
import { httpsAuthority } from '@shared/site-url';
import { configHttpsPort } from './site-url';
import { pgAdminAvailable } from './platform-offers';

type SvcCfg = { hostname?: string; enabled?: boolean; path?: string; port?: number };

function svcCfg(config: AppConfig | null, id: string): SvcCfg {
  return (config?.services as Record<string, SvcCfg> | undefined)?.[id] ?? {};
}

/** Instant Databases page shell from the shared store — no IPC, no DB probes. */
export function buildDatabasesShell(
  status: Status | null,
  config: AppConfig | null,
): DatabasesOverview {
  const installed = (id: string) => Boolean(bundledById(status, id)?.installed);
  const running = (runtime: string) => runtimeStatus(status, runtime).state === 'running';
  const pma = svcCfg(config, 'phpmyadmin');
  const pg = svcCfg(config, 'pgadmin');
  const mongo = svcCfg(config, 'mongoExpress');
  const adminer = svcCfg(config, 'adminer');
  const adminerInstalled = Boolean(adminer.path);
  const adminerEnabled = adminer.enabled !== false;
  const adminerHost = httpsAuthority(adminer.hostname || 'adminer.test', configHttpsPort(config));
  const mysqlAdminUi = {
    kind: 'phpmyadmin' as const,
    label: 'phpMyAdmin',
    hostname: pma.hostname || 'phpmyadmin.test',
    enabled: pma.enabled === true,
    installed: Boolean(pma.path),
  };
  const pgAdminUi = {
    kind: 'pgadmin' as const,
    label: 'pgAdmin',
    hostname: pg.hostname || 'pgadmin.test',
    enabled: pg.enabled === true,
  };
  const mongoAdminUi = {
    kind: 'mongo-express' as const,
    label: 'mongo-express',
    hostname: mongo.hostname || 'mongo.test',
    enabled: mongo.enabled === true,
  };

  // Extra MySQL/MariaDB versions running next to the active one (#105) — one card
  // each after the main server. Same shape as the engine's getDatabasesOverviewShell.
  const extraMysql: DatabasesOverview['engines'] = (status?.services ?? [])
    .filter((s) => s.kind === 'mysql-instance' && s.version && s.state === 'running')
    .map((s) => {
      const version = s.version as string;
      const port = Number(s.port) || 0;
      const adminerUi = {
        kind: 'adminer' as const,
        id: 'adminer' as const,
        label: 'Adminer' as const,
        url: adminerUrl(adminerHost, 'mysql', port),
        installed: adminerInstalled && adminerEnabled,
        enabled: adminerInstalled && adminerEnabled,
      };
      return {
        engine: 'mysql' as const,
        instance: version,
        label: `${mysqlEngineName(version)} ${version} · :${port}`,
        installed: true,
        running: true,
        databases: [],
        users: [],
        adminUi: adminerUi,
        adminUis: adminerInstalled && adminerEnabled ? [adminerUi] : [],
      };
    })
    .sort((a, b) => a.instance.localeCompare(b.instance, undefined, { numeric: true }));

  // With several servers up, "MySQL / MariaDB" no longer says which one the main
  // card is — name its version and port like the extra cards.
  const activeMysql = bundledById(status, 'mysql')?.installedVersion;
  const mysqlLabel =
    extraMysql.length > 0 && activeMysql
      ? `${mysqlEngineName(activeMysql)} ${activeMysql} · :${svcCfg(config, 'mysql').port ?? 3306}`
      : 'MySQL / MariaDB';

  return {
    engines: [
      {
        engine: 'mysql',
        label: mysqlLabel,
        installed: installed('mysql'),
        running: running('mysql'),
        databases: [],
        users: [],
        adminUi: mysqlAdminUi,
        adminUis: [
          mysqlAdminUi,
          ...(adminerInstalled && adminerEnabled ? [{
            kind: 'adminer' as const,
            id: 'adminer' as const,
            label: 'Adminer' as const,
            url: adminerUrl(adminerHost, 'mysql', svcCfg(config, 'mysql').port ?? 3306),
            installed: true,
            enabled: true,
          }] : []),
        ],
      },
      ...extraMysql,
      {
        engine: 'postgres',
        label: 'PostgreSQL',
        installed: installed('postgres'),
        running: running('postgres'),
        databases: [],
        users: [],
        adminUi: pgAdminAvailable() ? pgAdminUi : undefined,
        adminUis: [
          ...(pgAdminAvailable() ? [pgAdminUi] : []),
          ...(adminerInstalled && adminerEnabled ? [{
            kind: 'adminer' as const,
            id: 'adminer' as const,
            label: 'Adminer' as const,
            url: adminerUrl(adminerHost, 'postgres', svcCfg(config, 'postgres').port ?? 5432),
            installed: true,
            enabled: true,
          }] : []),
        ],
      },
      {
        engine: 'mongodb',
        label: 'MongoDB',
        installed: installed('mongodb'),
        running: running('mongodb'),
        databases: [],
        users: [],
        adminUi: mongoAdminUi,
        adminUis: [mongoAdminUi],
      },
      {
        // No databases/users and no web admin UI: its page is the data browser.
        engine: 'redis',
        label: 'Redis',
        installed: installed('redis'),
        running: running('redis'),
        databases: [],
        users: [],
        adminUis: [],
      },
    ],
  };
}

/**
 * "Open pgAdmin/mongo-express" must (re)enable it first: off, or on but not
 * running (stopped/failed). Judged on the engine's live status, never on the
 * store's config flag (it went stale after a Services toggle).
 */
export function needsAdminUiEnable(cur: { enabled: boolean; state: string }): boolean {
  return !cur.enabled || cur.state === 'stopped' || cur.state === 'error';
}
