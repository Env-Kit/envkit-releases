import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';
import en from '../locales/en';

/**
 * #217: "Ok. I found it in title bar. 😄 but still you can make it part of setting
 * page as well." The renderer suite has no DOM, so this pins the wiring: Settings → General
 * renders a theme picker on the same preference as the title-bar ThemeMenu, with a NewDot.
 */
const read = (rel: string) => fs.readFileSync(path.join(__dirname, '..', '..', rel), 'utf8');

describe('Settings → General: theme picker (#217)', () => {
  const src = read('pages/Settings.tsx');
  const general = src.slice(src.indexOf('function GeneralSection()'));
  const block = src.slice(src.indexOf('function AppearanceBlock()'), src.indexOf('function GeneralSection()'));

  it('General renders the Appearance block', () => {
    expect(general).toContain('<AppearanceBlock />');
  });

  it('uses the shared theme preference (same as the title bar) with all three choices', () => {
    expect(block).toContain('useTheme()');
    expect(block).toContain('setPreference(p)');
    expect(block).toContain('THEME_PREFERENCES.map');
  });

  it('carries a NewDot that clears once used', () => {
    expect(block).toContain("useSeenFeature('feat-settings-general-theme')");
    expect(block).toContain('<NewDot');
    expect(block).toMatch(/onChange=\{\(p\) => \{\s*markSeen\(\);/);
  });

  it('has its copy', () => {
    expect(en.translation.settings.appearance.title).toBe('Appearance');
    expect(en.translation.settings.appearance.hint.length).toBeGreaterThan(0);
  });
});
