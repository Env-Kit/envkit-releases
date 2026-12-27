/**
 * Theme preference → resolved theme, DOM-free so it can be unit-tested and
 * shared by every window (main, tray popover, pop-out log).
 *
 * The user picks a PREFERENCE (light / dark / system); what the CSS keys on is
 * the resolved THEME (light / dark). "system" follows the OS appearance
 * (envkit-releases #163: macOS auto light/dark by time of day).
 */

/** What the user chose in the title bar. */
export type ThemePreference = 'light' | 'dark' | 'system';

/** What the window actually paints (the `dark` class on <html>). */
export type Theme = 'light' | 'dark';

/** localStorage key for the persisted preference (shared across all app windows). */
export const STORAGE_KEY = 'envkit-theme';

/** Default when nothing (valid) is stored — the app has always started dark. */
export const DEFAULT_PREFERENCE: ThemePreference = 'dark';

export const THEME_PREFERENCES: readonly ThemePreference[] = ['light', 'dark', 'system'];

export function isThemePreference(v: unknown): v is ThemePreference {
  return v === 'light' || v === 'dark' || v === 'system';
}

/** Parse a stored value; anything unknown (or an older build's junk) → default. */
export function parseThemePreference(stored: unknown): ThemePreference {
  return isThemePreference(stored) ? stored : DEFAULT_PREFERENCE;
}

/** Resolve a preference against the OS appearance. */
export function resolveTheme(pref: ThemePreference, systemDark: boolean): Theme {
  if (pref === 'system') return systemDark ? 'dark' : 'light';
  return pref;
}
