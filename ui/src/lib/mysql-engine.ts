/**
 * The `mysql` service ships two engines under one id: MariaDB (10.x/11.x) and
 * Oracle MySQL (8.x/9.x). Labels/logos must follow the INSTALLED version, not
 * the service-level catalog name ("MariaDB") — a MySQL 8 install showing a
 * MariaDB name+icon was reported as a bug (#98). Same major-version rule the
 * ServiceDetail version pickers use.
 */
import { isMariaDbVersion, mysqlServiceName } from '../../../shared/mysql-engines';

// One definition of the rule for engine and UI — the engine's copy once drifted
// to `major === 8`, which would have called MySQL 5.7 / 9.x "MariaDB".
export { isMariaDbVersion };

export function mysqlEngineName(version?: string): 'MariaDB' | 'MySQL' {
  return mysqlServiceName(version);
}

/** ServiceLogo id for the mysql service — picks the right brand mark. */
export function mysqlLogoId(version?: string): 'mysql' | 'mysql-oracle' {
  return version && !isMariaDbVersion(version) ? 'mysql-oracle' : 'mysql';
}

/**
 * Logo for a Databases card. An extra server passes its version as `instance`.
 * The main card puts it in the label ("MySQL 8.4.10 · :3306" / "MariaDB 11.4 · :3306").
 * "MySQL / MariaDB" has no version and stays the MariaDB mark.
 */
export function mysqlLogoIdFromServer(instance: string | undefined, label: string): 'mysql' | 'mysql-oracle' {
  const version = instance ?? label.match(/^(?:MySQL|MariaDB) (\d[\w.]*)/)?.[1];
  return mysqlLogoId(version);
}

/**
 * Name + logo for a service row. The `mysql` service is named after its
 * INSTALLED engine (Oracle MySQL 8.4 → "MySQL", MariaDB 11 → "MariaDB");
 * every other service keeps its fallback name/logo. Without a known version
 * the fallbacks stand.
 */
export function serviceDisplay(
  id: string,
  fallbackName: string,
  fallbackLogoId: string,
  mysqlVersion?: string | null,
): { name: string; logoId: string } {
  if (id === 'mysql' && mysqlVersion) {
    return { name: mysqlEngineName(mysqlVersion), logoId: mysqlLogoId(mysqlVersion) };
  }
  return { name: fallbackName, logoId: fallbackLogoId };
}
