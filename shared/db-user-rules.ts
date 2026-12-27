/**
 * Rules for the database users EnvKit lets people manage (Stack → Databases).
 * Shared so the engine's guards and the Databases page always agree on which
 * accounts are off limits and which names are accepted.
 */

export type DbUserEngine = 'mysql' | 'postgres';

/** What a user may do in one database. */
export type DbUserAccess = 'full' | 'read';

/**
 * The accounts a "local" MySQL/MariaDB user gets. EnvKit's servers run with
 * skip-name-resolve, so `localhost` only matches a socket login and a TCP login
 * arrives as 127.0.0.1 or ::1 (the same set EnvKit grants root). `%` is no
 * shortcut: MariaDB's anonymous ''@localhost is more specific and would win.
 */
export const LOCAL_MYSQL_HOSTS: readonly string[] = ['localhost', '127.0.0.1', '::1'];

/**
 * EnvKit connects to MySQL/MariaDB as root and to PostgreSQL as postgres, so those
 * are its own accounts as well as the servers'. `mysql` is the invalid-password
 * account MariaDB's setup creates; the PostgreSQL extras are names the server
 * reserves (CREATE ROLE refuses them with a less helpful message).
 */
const PROTECTED_NAMES: Record<DbUserEngine, ReadonlySet<string>> = {
  mysql: new Set(['root', 'mysql', 'public']),
  postgres: new Set(['postgres', 'public', 'none', 'current_user', 'current_role', 'session_user', 'system_user']),
};

const PROTECTED_PREFIXES: Record<DbUserEngine, readonly string[]> = {
  // mysql.sys, mysql.session, mysql.infoschema, mariadb.sys
  mysql: ['mysql.', 'mariadb.'],
  postgres: ['pg_'],
};

/**
 * An account this feature must never create, change or delete. Case-insensitive
 * on purpose: `Root` is technically another account, but nobody means that.
 */
export function isProtectedDbUser(engine: DbUserEngine, name: string): boolean {
  const lower = name.toLowerCase();
  if (!lower) return true;
  return PROTECTED_NAMES[engine].has(lower) || PROTECTED_PREFIXES[engine].some((p) => lower.startsWith(p));
}

/** A name for a NEW user. 32 is MySQL's limit; PostgreSQL allows more but one rule is simpler. */
export function isValidDbUserName(name: string): boolean {
  return /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,31}$/.test(name);
}

/** A MySQL/MariaDB account host: a name, an IP (v4/v6) or a `%` / `_` pattern. */
export function isValidMysqlHost(host: string): boolean {
  return /^[A-Za-z0-9_.%:-]{1,60}$/.test(host);
}

/** Control characters are refused: nobody means them, and clients treat them inconsistently. */
export function isValidDbUserPassword(password: string): boolean {
  // eslint-disable-next-line no-control-regex
  return password.length > 0 && password.length <= 128 && !/[\u0000-\u001f\u007f]/.test(password);
}
