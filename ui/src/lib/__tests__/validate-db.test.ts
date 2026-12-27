import { describe, expect, it } from 'vitest';
import { isInputRefusal, validateDbName } from '../validate';
import { sanitizeDbName } from '../../../../shared/wordpress';

describe('database name rule (matches the engine)', () => {
  it('the suggestion for a dashed folder is a name the engine accepts', () => {
    expect(sanitizeDbName('uitest-wp7')).toBe('uitest_wp7');
    expect(validateDbName(sanitizeDbName('uitest-wp7'))).toBeNull();
    expect(validateDbName(sanitizeDbName('9-lives'))).toBeNull();
  });
  it('refuses a typed name the engine would refuse', () => {
    for (const n of ['uitest-wp7', 'a$b', '1abc', 'a b']) expect(validateDbName(n)).not.toBeNull();
    expect(validateDbName('')).toBeNull();
    expect(validateDbName('shop_2')).toBeNull();
  });
  it('treats engine input refusals as inline errors, other failures not', () => {
    expect(isInputRefusal('Invalid database name "a-b" — use letters, digits and _')).toBe(true);
    expect(isInputRefusal('A folder named "x" already exists in your projects directory.')).toBe(true);
    expect(isInputRefusal('download failed: ECONNRESET')).toBe(false);
  });
});
