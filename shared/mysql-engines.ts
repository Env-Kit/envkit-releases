function majorOf(version: string): number {
  return Number(version.split('.')[0]);
}

/** The `mysql` service ships MariaDB (10.x/11.x) and Oracle MySQL (5.7/8.x/9.x). */
export function isMariaDbVersion(version: string): boolean {
  return majorOf(version) >= 10;
}

/**
 * The `mysql` service's display name: its installed engine, or "MariaDB" (the
 * catalog name) when no version is known. Shared by the UI (mysqlEngineName)
 * and `envkit doctor`, so both name the service the same way.
 */
export function mysqlServiceName(version?: string | null): 'MySQL' | 'MariaDB' {
  return !version || isMariaDbVersion(version) ? 'MariaDB' : 'MySQL';
}
