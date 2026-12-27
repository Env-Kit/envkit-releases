import { describe, expect, it } from 'vitest';
import { dbExportKey } from '../db-export';

// It should be easier to see that a database export is running,
// above all when several run at once.

describe('dbExportKey', () => {
  it('keeps the key the export already used (main server)', () => {
    expect(dbExportKey('mysql', undefined, 'shop')).toBe('db-export-mysql@main-shop');
  });

  it('gives every running export its own key, so several exports each show on their row', () => {
    const running = new Set([dbExportKey('mysql', undefined, 'shop'), dbExportKey('mysql', undefined, 'blog')]);
    const isBusy = (key: string) => running.has(key);
    expect(['shop', 'blog', 'crm'].filter((db) => isBusy(dbExportKey('mysql', undefined, db)))).toEqual(['shop', 'blog']);
    // The same name on another server or engine is a different export.
    expect(isBusy(dbExportKey('mysql', 'mariadb-10.11', 'shop'))).toBe(false);
    expect(isBusy(dbExportKey('postgres', undefined, 'shop'))).toBe(false);
  });
});
