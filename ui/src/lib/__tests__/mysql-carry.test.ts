import { describe, expect, it } from 'vitest';
import { mysqlCarryKind } from '../mysql-carry';

describe('mysqlCarryKind (envkitd mysql_upgrade::plan)', () => {
  it('is a patch on the same line and a line move to a newer line of the same family', () => {
    expect(mysqlCarryKind('11.8.9', '11.8.10')).toBe('patch');
    expect(mysqlCarryKind('10.11.19', '10.11.20')).toBe('patch');
    expect(mysqlCarryKind('11.8.10', '12.3.4')).toBe('line');
    expect(mysqlCarryKind('11.4.13', '11.8.10')).toBe('line');
    expect(mysqlCarryKind('8.0.40', '8.4.3')).toBe('line');
  });

  it('never offers a downgrade, another family, MySQL 5.7 → 8, or a non-version', () => {
    expect(mysqlCarryKind('11.8.10', '11.8.9')).toBeNull();
    expect(mysqlCarryKind('12.3.4', '11.8.10')).toBeNull();
    expect(mysqlCarryKind('11.8.10', '11.8.10')).toBeNull();
    expect(mysqlCarryKind('8.4.3', '11.8.10')).toBeNull();
    expect(mysqlCarryKind('11.8.10', '9.7.2')).toBeNull();
    expect(mysqlCarryKind('5.7.44', '8.0.40')).toBeNull();
    expect(mysqlCarryKind(null, '11.8.10')).toBeNull();
    expect(mysqlCarryKind('11.8', '11.8.10')).toBeNull();
  });
});
