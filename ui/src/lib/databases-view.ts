import type { DatabasesOverview, DbEngine } from '@shared/ipc';

type DbEngineOverview = DatabasesOverview['engines'][number];
import type { AppConfig, Status } from './types';

/** What the Databases page shows: the Overview or one engine's own page. */
export type DbView = 'overview' | DbEngine;

/** Switcher order — the same order the engines load in (fast ones first). */
export const DB_VIEWS: readonly DbView[] = ['overview', 'mysql', 'postgres', 'mongodb', 'redis'];

/** localStorage: the last view, and the chosen MySQL/MariaDB server (#105). */
export const DB_VIEW_STORAGE_KEY = 'envkit.databases.view';
export const DB_SERVER_STORAGE_KEY = 'envkit.databases.mysqlServer';

const DEFAULT_PORTS: Record<DbEngine, number> = { mysql: 3306, postgres: 5432, mongodb: 27017, redis: 6379 };

export function parseDbView(raw: string | null | undefined): DbView | null {
  return (DB_VIEWS as readonly string[]).includes(raw ?? '') ? (raw as DbView) : null;
}

/** The URL wins (deep link), then the remembered view, then the Overview. */
export function resolveDbView(param: string | undefined, stored: string | null): DbView {
  return parseDbView(param) ?? parseDbView(stored) ?? 'overview';
}

/** Route for a view (+ an extra MySQL/MariaDB server for the MySQL page). `snapshotsOf`: with the
 *  snapshots of that database open, also one that was dropped. */
export function dbViewPath(view: DbView, server?: string, snapshotsOf?: string): string {
  if (view === 'overview') return '/databases';
  const query = [server && `server=${encodeURIComponent(server)}`, snapshotsOf && `snapshots=${encodeURIComponent(snapshotsOf)}`].filter(Boolean);
  return `/databases/${view}${query.length ? `?${query.join('&')}` : ''}`;
}

/** Whether a server lists `name`. MySQL and MariaDB on Windows and macOS list it in lower case. */
export function hasDatabase(engine: DbEngine, databases: readonly string[], name: string): boolean {
  return databases.includes(name) || (engine === 'mysql' && databases.some((db) => db.toLowerCase() === name.toLowerCase()));
}

/**
 * The server a page shows: the requested extra instance while it is running,
 * otherwise the engine's main server. A stopped instance falls back silently.
 */
export function pickServer(
  servers: readonly DbEngineOverview[],
  requested: string | null | undefined,
): DbEngineOverview | undefined {
  if (requested) {
    const hit = servers.find((s) => s.instance === requested);
    if (hit) return hit;
  }
  return servers.find((s) => !s.instance) ?? servers[0];
}

export interface DbServerMeta {
  version?: string;
  port?: string;
}

/** Version and port of one server, from the shared store (no IPC). */
export function dbServerMeta(
  status: Status | null,
  config: AppConfig | null,
  server: Pick<DbEngineOverview, 'engine' | 'instance' | 'installed'>,
): DbServerMeta {
  if (server.instance) {
    const svc = status?.services?.find(
      (s) => s.kind === 'mysql-instance' && s.version === server.instance,
    );
    return { version: server.instance, port: svc?.port ? String(svc.port) : undefined };
  }
  if (!server.installed) return {};
  // Inlined store lookups (runtimeStatus / bundledById) keep this module pure.
  const live = status?.services?.find((s) => s.name === server.engine)?.port;
  const configured = config?.services?.[server.engine]?.port;
  return {
    version: status?.bundledServices?.find((s) => s.id === server.engine)?.installedVersion,
    port: String(live || configured || DEFAULT_PORTS[server.engine]),
  };
}
