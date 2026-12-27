/**
 * Services whose data folder lives inside each version's install dir
 * (`services/<id>/<version>/data`): the ACTIVE version decides which data the
 * user sees. Installing another version next to an active one keeps the active
 * one; switching is an explicit action (`setActiveBundledVersion`, the Versions
 * tab's "Switch to …", `envkit activate`, MCP set_active_version).
 *
 * Listed: MySQL/MariaDB and PostgreSQL (installing MariaDB 12.3.3 next to
 * 13.0.2 would switch the server and every 13.0.2 database would vanish from
 * view), and the other services with data per version.
 *
 * Not listed: Redis (a cache; switching versions has always switched); SILO
 * (one offered version, and while it stands in for MinIO it runs on MinIO's
 * data folder, so a version switch hides nothing; see sync-config); and
 * everything without per-version data (web servers, Go, Bun, tools), which
 * switches and restarts on the new version. PHP, Node.js, Python and Java keep
 * their default when another line is installed (installer.rs, install_activates).
 *
 * Shared by the engine (installer) and the renderer (ServiceDetail), so the
 * wording in the app always matches what the install does.
 */
export const KEEP_ACTIVE_ON_INSTALL_IDS = [
  'mysql',
  'postgres',
  'mongodb',
  'meilisearch',
  'minio',
  'valkey',
  'typesense',
  'rustfs',
] as const;

const KEEP_ACTIVE = new Set<string>(KEEP_ACTIVE_ON_INSTALL_IDS);

/** True when installing another version of `id` leaves the active one in place. */
export function keepsActiveOnInstall(id: string): boolean {
  return KEEP_ACTIVE.has(id);
}

/** Database engines among them (the app talks about "databases" for these). */
export function isDatabaseEngine(id: string): boolean {
  return id === 'mysql' || id === 'postgres' || id === 'mongodb';
}
