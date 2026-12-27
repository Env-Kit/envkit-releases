import { describe, expect, it } from 'vitest';
import { isMysqlRootAccessDenied } from '../mysql-root-access';

describe('isMysqlRootAccessDenied', () => {
  it('matches a root login refused for its password', () => {
    expect(
      isMysqlRootAccessDenied("ERROR 1045 (28000): Access denied for user 'root'@'127.0.0.1' (using password: NO)"),
    ).toBe(true);
  });

  it('does not match a foreign MySQL 8 caching_sha2_password failure (also 1045)', () => {
    expect(
      isMysqlRootAccessDenied('ERROR 1045 (28000): Plugin caching_sha2_password could not be loaded'),
    ).toBe(false);
    expect(isMysqlRootAccessDenied(undefined)).toBe(false);
  });
});
