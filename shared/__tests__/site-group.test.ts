import { describe, expect, it } from 'vitest';
import { SITE_GROUP_MAX_LENGTH, isValidSiteGroup, normalizeSiteGroup } from '../site-group';

describe('normalizeSiteGroup', () => {
  it('trims and collapses inner whitespace', () => {
    expect(normalizeSiteGroup('  Client   work \n')).toBe('Client work');
  });
  it('treats empty / whitespace / null / undefined as "no group"', () => {
    expect(normalizeSiteGroup('')).toBeNull();
    expect(normalizeSiteGroup('   ')).toBeNull();
    expect(normalizeSiteGroup(null)).toBeNull();
    expect(normalizeSiteGroup(undefined)).toBeNull();
  });
  it('rejects non-strings and over-long titles', () => {
    expect(() => normalizeSiteGroup(42)).toThrow(/text/);
    expect(() => normalizeSiteGroup('x'.repeat(SITE_GROUP_MAX_LENGTH + 1))).toThrow(/characters/);
    expect(normalizeSiteGroup('x'.repeat(SITE_GROUP_MAX_LENGTH))).toHaveLength(SITE_GROUP_MAX_LENGTH);
  });
  it('isValidSiteGroup mirrors the normalizer without throwing', () => {
    expect(isValidSiteGroup('Work')).toBe(true);
    expect(isValidSiteGroup('   ')).toBe(false);
    expect(isValidSiteGroup('x'.repeat(SITE_GROUP_MAX_LENGTH + 1))).toBe(false);
  });
});
