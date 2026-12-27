import { describe, expect, it } from 'vitest';
import { isSystemDatabase } from '../system-databases';

describe('isSystemDatabase', () => {
  it.each([
    ['mysql', 'mysql'],
    ['mysql', 'Information_Schema'],
    ['mysql', 'performance_schema'],
    ['mysql', 'sys'],
    ['postgres', 'postgres'],
    ['postgres', 'template1'],
    ['mongodb', 'admin'],
  ] as const)('%s: %j is a system database', (engine, name) => {
    expect(isSystemDatabase(engine, name)).toBe(true);
  });

  it.each([
    ['mysql', 'app_db'],
    ['mysql', 'postgres'],
    ['postgres', 'sys'],
    ['postgres', 'shop'],
  ] as const)('%s: %j is a user database', (engine, name) => {
    expect(isSystemDatabase(engine, name)).toBe(false);
  });
});
