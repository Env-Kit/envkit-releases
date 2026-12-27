import { describe, expect, it } from 'vitest';
import { laravelDbHint, ownDbParams } from '@shared/laravel-setup';

const stopped = { installed: true, running: false };
const foreign = { port: 3306 };

describe('New Laravel project: the database line', () => {
  it('another program on the MySQL port: says so instead of "EnvKit starts it"', () => {
    expect(laravelDbHint({ db: 'mysql', state: stopped, ownMysql: false, externalMysql: foreign })).toBe('dbPortTaken');
    expect(laravelDbHint({ db: 'mysql', state: { installed: false, running: false }, ownMysql: false, externalMysql: foreign })).toBe('dbPortTaken');
  });
  it('"Use my own MySQL" ticked: nothing about EnvKit\'s server', () => {
    expect(laravelDbHint({ db: 'mysql', state: stopped, ownMysql: true, externalMysql: foreign })).toBeNull();
  });
  it('a free port keeps the install/start lines', () => {
    expect(laravelDbHint({ db: 'mysql', state: stopped, ownMysql: false, externalMysql: null })).toBe('dbWillStart');
    expect(laravelDbHint({ db: 'pgsql', state: { installed: false, running: false }, ownMysql: false, externalMysql: foreign })).toBe('dbWillInstall');
    expect(laravelDbHint({ db: 'sqlite', state: stopped, ownMysql: false, externalMysql: foreign })).toBeNull();
    expect(laravelDbHint({ db: 'mysql', state: { installed: true, running: true }, ownMysql: false, externalMysql: null })).toBeNull();
  });
});

describe('New Laravel project: "Use my own MySQL / MariaDB server"', () => {
  const form = { host: '', port: '3306', user: '', password: '', database: '' };
  it("offered without a detected server: nothing about EnvKit's server", () => {
    expect(laravelDbHint({ db: 'mysql', state: { installed: false, running: false }, ownMysql: true, externalMysql: null })).toBeNull();
  });
  it('defaults: 127.0.0.1, root, no database name (the engine makes one from the project name)', () => {
    expect(ownDbParams(form)).toEqual({ ok: true, value: { host: '127.0.0.1', port: 3306, user: 'root', password: '' } });
    expect(ownDbParams({ ...form, host: ' db.lan ', port: '3307', user: 'app', password: 'p w', database: 'shop_1' })).toEqual({
      ok: true,
      value: { host: 'db.lan', port: 3307, user: 'app', password: 'p w', database: 'shop_1' },
    });
  });
  it('refuses a bad port, host or database name', () => {
    expect(ownDbParams({ ...form, port: '0' })).toEqual({ ok: false, error: 'badPort' });
    expect(ownDbParams({ ...form, port: 'x' })).toEqual({ ok: false, error: 'badPort' });
    expect(ownDbParams({ ...form, host: 'a b' })).toEqual({ ok: false, error: 'badHost' });
    expect(ownDbParams({ ...form, database: '1shop' })).toEqual({ ok: false, error: 'badDatabase' });
    expect(ownDbParams({ ...form, database: 'x; drop' })).toEqual({ ok: false, error: 'badDatabase' });
  });
});
