import { isProtectedDbUser, isValidDbUserName, type DbUserEngine } from '@shared/db-user-rules';

/**
 * The user name "Create a user with a random password" gives a new database's user: the
 * database's own name when it is a valid, unprotected user name, else that name with every
 * other character as `_` (cut to 32), else `app_user`.
 */
export function userNameForDatabase(engine: DbUserEngine, database: string): string {
  const valid = (n: string) => isValidDbUserName(n) && !isProtectedDbUser(engine, n);
  if (valid(database)) return database;
  const cleaned = database.replace(/[^A-Za-z0-9_.-]/g, '_').replace(/^[.-]+/, '').slice(0, 32);
  if (!cleaned) return 'app_user';
  if (valid(cleaned)) return cleaned;
  const suffixed = `${cleaned.slice(0, 27)}_user`;
  return valid(suffixed) ? suffixed : 'app_user';
}

/**
 * Lines for a Laravel-style `.env`, complete: without DB_HOST / DB_PORT a project keeps the
 * default port, which is another server as soon as EnvKit's runs on its own port.
 */
export function envLinesForDatabase(engine: DbUserEngine, port: string | undefined, database: string, user: string, password: string): string {
  // A value with spaces, `#`, quotes or `$` must be quoted; the generated passwords have none,
  // but a database name might.
  const q = (v: string) => (/^[A-Za-z0-9_.\-@%+=:,/]*$/.test(v) ? v : `"${v.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`);
  return [
    `DB_CONNECTION=${engine === 'postgres' ? 'pgsql' : 'mysql'}`,
    'DB_HOST=127.0.0.1',
    ...(port ? [`DB_PORT=${port}`] : []),
    `DB_DATABASE=${q(database)}`,
    `DB_USERNAME=${q(user)}`,
    `DB_PASSWORD=${q(password)}`,
  ].join('\n');
}
