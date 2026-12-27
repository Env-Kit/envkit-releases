export type AdminerEngine = 'mysql' | 'postgres';

/**
 * Build an Adminer URL for an engine, optionally selecting a database.
 * `authority` is the host, with the HTTPS port when it isn't 443 (`httpsAuthority`).
 */
export function adminerUrl(
  authority: string,
  engine: AdminerEngine,
  port: number,
  database?: string,
): string {
  const connection = `127.0.0.1:${port}`;
  const query = engine === 'mysql'
    ? `server=${connection}&username=root`
    : `pgsql=${connection}&username=postgres`;
  const db = database === undefined ? '' : `&db=${encodeURIComponent(database)}`;
  return `https://${authority}/?${query}${db}`;
}

/** Add Adminer's database selector to an engine-level Adminer URL. */
export function adminerDatabaseUrl(engineUrl: string, database: string): string {
  return `${engineUrl}&db=${encodeURIComponent(database)}`;
}
