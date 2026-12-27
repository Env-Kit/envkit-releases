import { describe, expect, it } from 'vitest';
import { isValidDbUserPassword } from '../db-user-rules';
import { generateSharePassword, SHARE_PASSWORD_ALPHABET } from '../share-auth';

// Databases → Users → Generate uses the share-password generator at 20 characters.
describe('generated database user password', () => {
  it('is always a valid database user password, with nothing that needs escaping', () => {
    for (let i = 0; i < 200; i++) {
      const pw = generateSharePassword(20);
      expect(pw).toHaveLength(20);
      expect(isValidDbUserPassword(pw)).toBe(true);
      expect(pw).toMatch(/^[A-Za-z0-9]+$/);
      for (const ch of pw) expect(SHARE_PASSWORD_ALPHABET).toContain(ch);
    }
  });

  it('differs between clicks', () => {
    const seen = new Set(Array.from({ length: 50 }, () => generateSharePassword(20)));
    expect(seen.size).toBe(50);
  });
});
