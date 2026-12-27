import { describe, expect, it } from 'vitest';
import { uninstallDataCase, uninstallOptions } from '@/lib/uninstall-plan';

const base = {
  version: '11.4.2',
  dataService: true,
  dataFolder: 'C:/envkit/services/mysql/11.4.2/data',
  holdsData: true,
  keepUnder: 'C:/envkit/services/mysql',
  outsideDataFolder: null,
};

describe('Uninstall confirm: the data line', () => {
  it('a data folder that holds something: kept by default, path and destination shown', () => {
    const c = uninstallDataCase(base, '/');
    expect(c).toEqual({ kind: 'data', folder: base.dataFolder, movedTo: 'C:/envkit/services/mysql/.data-11.4.2-…', outside: null, inside: [] });
    expect(uninstallOptions(c, false)).toEqual({});
    expect(uninstallOptions(c, true)).toEqual({ deleteData: true });
  });
  it('an empty data folder or a service without data never sends deleteData', () => {
    const empty = uninstallDataCase({ ...base, holdsData: false }, '/');
    expect(empty.kind).toBe('empty');
    expect(uninstallOptions(empty, true)).toEqual({});
    const php = uninstallDataCase({ ...base, dataService: false, dataFolder: null, keepUnder: null }, '/');
    expect(php).toEqual({ kind: 'none' });
    expect(uninstallOptions(php, true)).toEqual({});
    expect(uninstallDataCase(null, '/')).toEqual({ kind: 'none' });
  });
  it('a data folder my.ini moved elsewhere is named as untouched', () => {
    const c = uninstallDataCase({ ...base, outsideDataFolder: 'D:/db' }, '/');
    expect(c.kind === 'data' && c.outside).toBe('D:/db');
  });
  it('other folders that may hold databases are named, with an empty data folder too', () => {
    const old = 'C:/envkit/services/mysql/11.4.2/data.old';
    const c = uninstallDataCase({ ...base, keepsInside: [old] }, '/');
    expect(c.kind === 'data' && c.inside).toEqual([old]);
    const empty = uninstallDataCase({ ...base, holdsData: false, keepsInside: [old] }, '/');
    expect(empty).toEqual({ kind: 'empty', outside: null, inside: [old] });
    expect(uninstallOptions(empty, true)).toEqual({});
  });
});
