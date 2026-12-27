/**
 * "Access denied for user 'root'": the server's root has a password EnvKit doesn't
 * know. Not the bare 1045 code: a foreign MySQL 8 refusing the MariaDB client's
 * caching_sha2_password plugin is also 1045, and a password can't fix that.
 */
export function isMysqlRootAccessDenied(error: string | undefined | null): boolean {
  return /access denied for user 'root'/i.test(error ?? '');
}
