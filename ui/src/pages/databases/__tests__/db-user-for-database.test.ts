import { describe, expect, it } from 'vitest';
import { envLinesForDatabase, userNameForDatabase } from '../db-user-for-database';
import { generateSharePassword } from '@shared/share-auth';
import { isValidDbUserPassword } from '@shared/db-user-rules';

describe('userNameForDatabase', () => {
  it('uses the database name when it is a valid user name', () => {
    expect(userNameForDatabase('mysql', 'shop')).toBe('shop');
    expect(userNameForDatabase('postgres', 'api_v2')).toBe('api_v2');
  });

  it('never picks a protected account', () => {
    expect(userNameForDatabase('mysql', 'mysql')).toBe('mysql_user');
    expect(userNameForDatabase('mysql', 'root')).toBe('root_user');
    expect(userNameForDatabase('postgres', 'postgres')).toBe('postgres_user');
  });

  it('cleans names a user name cannot have', () => {
    expect(userNameForDatabase('mysql', 'my shop$db')).toBe('my_shop_db');
    expect(userNameForDatabase('mysql', 'a'.repeat(40))).toBe('a'.repeat(32));
    expect(userNameForDatabase('postgres', '-lead')).toBe('lead');
    expect(userNameForDatabase('mysql', '---')).toBe('app_user');
  });
});

describe('envLinesForDatabase', () => {
  it('writes Laravel .env lines for the engine', () => {
    expect(envLinesForDatabase('mysql', '3306', 'shop', 'shop', 'Ab3xYz')).toBe(
      'DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3306\nDB_DATABASE=shop\nDB_USERNAME=shop\nDB_PASSWORD=Ab3xYz',
    );
    expect(envLinesForDatabase('postgres', '19432', 'shop', 'shop', 'p').split('\n').slice(0, 3)).toEqual([
      'DB_CONNECTION=pgsql',
      'DB_HOST=127.0.0.1',
      'DB_PORT=19432',
    ]);
  });

  it('quotes values .env would read differently', () => {
    expect(envLinesForDatabase('mysql', '3306', 'my db', 'u', 'a#b"c')).toContain('DB_DATABASE="my db"');
    expect(envLinesForDatabase('mysql', '3306', 'd', 'u', 'a#b"c')).toContain('DB_PASSWORD="a#b\\"c"');
  });

  it('generated passwords need no quoting and pass the user rules', () => {
    for (let i = 0; i < 50; i++) {
      const p = generateSharePassword(20);
      expect(isValidDbUserPassword(p)).toBe(true);
      expect(envLinesForDatabase('mysql', '3306', 'd', 'u', p)).toContain(`DB_PASSWORD=${p}`);
    }
  });
});
