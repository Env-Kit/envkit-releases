import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (k: string) => k }) }));
vi.mock('@/lib/theme', () => ({ useTheme: () => ({ theme: 'dark' }) }));
vi.mock('@/lib/envkit', () => ({ envkit: {} }));
const { ThemePicker, ThemePreview } = await import('../ThemePicker');
const { SUPPORTER_THEMES, THEME_SKINS, THEME_SWATCHES } = await import('@/lib/supporter');

const render = (locked: boolean, value = 'default' as const) =>
  renderToStaticMarkup(createElement(ThemePicker, { value, locked, onPick: () => {} }));

describe('ThemePicker', () => {
  it('unlocked: one radio per theme, the current one checked, no preview panel', () => {
    const html = render(false);
    expect(html.match(/role="radio"/g)?.length).toBe(SUPPORTER_THEMES.length);
    expect(html).toContain('aria-checked="true" aria-label="supporter.theme.default"');
    expect(html).not.toContain('data-supporter-theme-large');
    expect(html).not.toContain('supporter.previewLocked');
  });

  it('locked: preview buttons (no radios) with a lock on every supporter theme, and a larger preview', () => {
    const html = render(true);
    expect(html).not.toContain('role="radio"');
    for (const id of SUPPORTER_THEMES) expect(html).toContain(`data-supporter-theme-preview="${id}"`);
    expect(html.match(/supporter\.locked/g)?.length).toBe(SUPPORTER_THEMES.length - 1);
    // The first supporter theme is previewed from the start, in light AND dark, with its note.
    expect(html).toContain('data-supporter-theme-large="midnight"');
    expect(html).toContain('supporter.themeNote.midnight');
    expect(html).toContain('supporter.previewLocked');
    expect(html).toContain(THEME_SWATCHES.midnight.light.bg);
    expect(html).toContain(THEME_SWATCHES.midnight.dark.bg);
  });

  it('draws each tile from its own theme colours (the current mode)', () => {
    const html = render(true);
    for (const id of SUPPORTER_THEMES) {
      expect(html).toContain(`fill="${THEME_SWATCHES[id].dark.bg}"`);
      expect(html).toContain(`fill="${THEME_SWATCHES[id].dark.accent}"`);
    }
  });

  it('draws each skin: its signature light, grain for the warm themes, its chart palette', () => {
    const html = render(true);
    for (const id of SUPPORTER_THEMES) {
      const s = THEME_SWATCHES[id].dark;
      for (const c of s.chart) expect(html, `${id} chart`).toContain(`fill="${c}"`);
      if (THEME_SKINS[id].light !== 'none') expect(html, `${id} wash`).toContain(s.washA);
    }
    expect(html.match(/<feTurbulence/g)?.length).toBe(SUPPORTER_THEMES.filter((id) => THEME_SKINS[id].grain).length);
  });

  it('the large preview shows the terminal palette in light and dark', () => {
    const html = renderToStaticMarkup(createElement(ThemePreview, { id: 'rose' }));
    for (const mode of ['light', 'dark'] as const) {
      const t = THEME_SWATCHES.rose[mode].term;
      expect(html).toContain(`fill="${t.bg}"`);
      for (const c of t.ansi) expect(html).toContain(`fill="${c}"`);
    }
    expect(html).toContain('supporter.previewLocked');
    expect(renderToStaticMarkup(createElement(ThemePreview, { id: 'rose', unlockNote: false }))).not.toContain('supporter.previewLocked');
  });
});
