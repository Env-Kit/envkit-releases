import type { DbEngine } from '@shared/ipc';

/**
 * The useAction key of one database's .sql export. The row reads it back with isBusy() to show
 * "Exporting…" while that export runs, so each database (and each server: an extra
 * MySQL/MariaDB version is its own instance) gets its own key and several exports show at once.
 */
export function dbExportKey(engine: DbEngine, instance: string | undefined, database: string): string {
  return `db-export-${engine}@${instance ?? 'main'}-${database}`;
}
