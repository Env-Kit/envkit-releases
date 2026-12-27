import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';
import type { QuickField } from '../constants';
import { buildQuickSettingsPatch } from '../quick-settings';

// The phpMyAdmin rows that matter here (constants.ts reads `window`, so not imported).
const FIELDS: QuickField[] = [
  { key: 'mysql_port', label: 'MySQL port', type: 'number' },
  { key: 'allow_no_password', label: 'Allow empty MySQL password', type: 'checkbox' },
  { key: 'mysql_user', label: 'MySQL user (config auth)' },
  { key: 'mysql_password', label: 'MySQL password (config auth)', allowEmpty: true },
];

describe('buildQuickSettingsPatch', () => {
  // phpMyAdmin could not log in with an empty password, because
  // clearing the field kept the old one.
  it('saves an emptied password field as an empty string', () => {
    const patch = buildQuickSettingsPatch(FIELDS, {
      allow_no_password: true,
      mysql_user: 'root',
      mysql_password: '',
    });
    expect(patch).toMatchObject({ allow_no_password: true, mysql_user: 'root' });
    expect(patch).toHaveProperty('mysql_password', '');
  });

  it('still skips other emptied text fields', () => {
    const patch = buildQuickSettingsPatch(FIELDS, { mysql_user: '', mysql_port: '' });
    expect(patch).not.toHaveProperty('mysql_user');
    expect(patch).not.toHaveProperty('mysql_port');
  });

  it('converts numbers and checkboxes', () => {
    const patch = buildQuickSettingsPatch(FIELDS, { mysql_port: '3307', allow_no_password: false });
    expect(patch.mysql_port).toBe(3307);
    expect(patch.allow_no_password).toBe(false);
  });

  it('marks the phpMyAdmin config-auth password as allowEmpty', () => {
    const src = fs.readFileSync(path.join(__dirname, '..', 'constants.ts'), 'utf8');
    expect(src).toMatch(/key: 'mysql_password'[^}]*allowEmpty: true/);
  });
});
