import { describe, expect, it } from 'vitest';
import { mysqlLogoIdFromServer, serviceDisplay } from '../mysql-engine';

describe('serviceDisplay', () => {
  it('names and brands an Oracle MySQL install as MySQL', () => {
    expect(serviceDisplay('mysql', 'MariaDB', 'mysql', '8.4.10')).toEqual({ name: 'MySQL', logoId: 'mysql-oracle' });
  });

  it('keeps MariaDB name and mark for a MariaDB install', () => {
    expect(serviceDisplay('mysql', 'MySQL', 'mysql', '11.8.2')).toEqual({ name: 'MariaDB', logoId: 'mysql' });
  });

  it('falls back when the version is unknown or the service is not mysql', () => {
    expect(serviceDisplay('mysql', 'MySQL', 'mysql', null)).toEqual({ name: 'MySQL', logoId: 'mysql' });
    expect(serviceDisplay('php-fpm', 'PHP', 'php', '8.4.10')).toEqual({ name: 'PHP', logoId: 'php' });
  });
});

describe('mysqlLogoIdFromServer', () => {
  it('uses the instance version, then a version in the label, else the MariaDB mark', () => {
    expect(mysqlLogoIdFromServer('8.4.10', 'MySQL / MariaDB')).toBe('mysql-oracle');
    expect(mysqlLogoIdFromServer('11.4.2', 'MySQL / MariaDB')).toBe('mysql');
    expect(mysqlLogoIdFromServer(undefined, 'MySQL 8.4.10 · :3306')).toBe('mysql-oracle');
    expect(mysqlLogoIdFromServer(undefined, 'MariaDB 11.4.2 · :3306')).toBe('mysql');
    expect(mysqlLogoIdFromServer(undefined, 'MySQL / MariaDB')).toBe('mysql');
  });
});
