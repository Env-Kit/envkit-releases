import { describe, expect, it } from 'vitest';
import { validateTablePrefix } from '../validate';

// Issue #262: "Add table prefix option when creating WordPress project".
describe('validateTablePrefix', () => {
  it('accepts blank (WordPress default wp_) and WordPress-valid prefixes', () => {
    for (const ok of ['', '  ', 'wp_', 'shop_', 'Shop_2', 'a'.repeat(32)]) expect(validateTablePrefix(ok)).toBeNull();
  });
  it('refuses what WordPress or the engine would refuse', () => {
    for (const bad of ['wp-', 'a b', "x';", 'é_', 'a'.repeat(33)]) expect(validateTablePrefix(bad)).toMatch(/Table prefix/);
  });
});
