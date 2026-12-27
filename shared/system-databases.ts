/**
 * The databases every engine creates for itself. They are never dropped, and
 * snapshots are not offered for them: a restore drops the database first, which
 * is refused for these — so it could only ever fail after taking a stray safety
 * snapshot. Shared so the engine's guards and the Databases page agree.
 */
const SYSTEM_DATABASES: Record<'mysql' | 'postgres' | 'mongodb', readonly string[]> = {
  mysql: ['mysql', 'information_schema', 'performance_schema', 'sys'],
  postgres: ['postgres', 'template0', 'template1'],
  mongodb: ['admin', 'local', 'config'],
};

export function isSystemDatabase(engine: 'mysql' | 'postgres' | 'mongodb', name: string): boolean {
  return SYSTEM_DATABASES[engine].includes(name.toLowerCase());
}
