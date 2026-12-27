import { describe, expect, it } from 'vitest';
import {
  DEFAULT_PREFERENCE,
  THEME_PREFERENCES,
  isThemePreference,
  parseThemePreference,
  resolveTheme,
} from '../theme-resolve';

// envkit-releases #163: "I cannot tell EK to follow the system theme."
describe('theme preference → resolved theme', () => {
  it('"system" follows the OS appearance', () => {
    expect(resolveTheme('system', true)).toBe('dark');
    expect(resolveTheme('system', false)).toBe('light');
  });

  it('an explicit choice ignores the OS', () => {
    expect(resolveTheme('dark', false)).toBe('dark');
    expect(resolveTheme('light', true)).toBe('light');
  });

  it('parses what older builds stored and rejects junk', () => {
    expect(parseThemePreference('light')).toBe('light');
    expect(parseThemePreference('dark')).toBe('dark');
    expect(parseThemePreference('system')).toBe('system');
    expect(parseThemePreference(null)).toBe(DEFAULT_PREFERENCE);
    expect(parseThemePreference('auto')).toBe(DEFAULT_PREFERENCE);
    expect(parseThemePreference(42)).toBe(DEFAULT_PREFERENCE);
  });

  it('the app still defaults to dark when nothing is stored', () => {
    expect(resolveTheme(parseThemePreference(null), false)).toBe('dark');
  });

  it('the menu lists every preference once', () => {
    expect([...THEME_PREFERENCES].sort()).toEqual(['dark', 'light', 'system']);
    for (const p of THEME_PREFERENCES) expect(isThemePreference(p)).toBe(true);
    expect(isThemePreference('')).toBe(false);
  });
});
