import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it, vi } from 'vitest';

vi.mock('../envkit', () => ({ envkit: {} }));
const { SUPPORTER_THEMES, THEME_SKINS, THEME_SWATCHES } = await import('../supporter');
const { terminalTheme, ANSI_NAMES } = await import('../terminal-theme');

const read = (rel: string) => readFileSync(fileURLToPath(new URL(rel, import.meta.url)), 'utf8');
const THEMES_CSS = read('../../styles/supporter-themes.css');
const GLOBALS_CSS = read('../../globals.css');

/** The custom properties of the first rule whose selector is exactly `selector`. */
function block(css: string, selector: string): Record<string, string> {
  const at = css.indexOf(`${selector} {`);
  if (at < 0) throw new Error(`no rule ${selector}`);
  const body = css.slice(css.indexOf('{', at) + 1, css.indexOf('}', at));
  const out: Record<string, string> = {};
  for (const m of body.matchAll(/--([a-z0-9-]+):\s*([^;]+);/g)) out[m[1]] = m[2].trim();
  return out;
}

function tokens(id: string, mode: 'light' | 'dark'): Record<string, string> {
  if (id === 'default') return block(GLOBALS_CSS, mode === 'light' ? ':root' : '.dark');
  return block(THEMES_CSS, `html${mode === 'dark' ? '.dark' : ''}[data-supporter-theme='${id}']`);
}

function rgba(c: string): [number, number, number, number] {
  const hex = /^#([0-9a-f]{6})$/i.exec(c);
  if (hex) return [0, 2, 4].map((i) => parseInt(hex[1].slice(i, i + 2), 16)).concat(1) as [number, number, number, number];
  const m = /^rgba\(([\d.]+),\s*([\d.]+),\s*([\d.]+),\s*([\d.]+)\)$/.exec(c);
  if (!m) throw new Error(`not a colour: ${c}`);
  return [+m[1], +m[2], +m[3], +m[4]];
}
/** A translucent colour laid over an opaque one, as #rrggbb. */
function over(top: string, bottom: string): string {
  const t = rgba(top);
  const b = rgba(bottom);
  return `#${[0, 1, 2].map((i) => Math.round(t[i] * t[3] + b[i] * (1 - t[3])).toString(16).padStart(2, '0')).join('')}`;
}

function luminance(hex: string): number {
  const n = hex.replace('#', '');
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(n.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

// [text, on] pairs every supporter theme must keep at WCAG AA (4.5:1) in both modes.
const PAIRS: Array<[string, string]> = [
  ['foreground', 'background'],
  ['muted-foreground', 'background'],
  ['text-muted', 'surface-raised'],
  ['text-secondary', 'surface-raised'],
  ['text-muted', 'card'],
  ['primary', 'background'],
  ['primary', 'card'],
  ['primary', 'surface-raised'],
  ['primary-foreground', 'primary'],
  ['accent', 'background'],
  ['accent', 'card'],
  ['accent-foreground', 'accent'],
  ['success', 'background'],
  ['success', 'card'],
  ['warning', 'background'],
  ['warning', 'card'],
  ['danger', 'background'],
  ['danger', 'card'],
];

const SUPPORTER_ONLY = SUPPORTER_THEMES.filter((id) => id !== 'default');

describe('supporter themes', () => {
  it.each(SUPPORTER_ONLY)('%s sets the same tokens in light and dark (the light block also wins in dark mode)', (id) => {
    const light = tokens(id, 'light');
    const dark = tokens(id, 'dark');
    expect(Object.keys(dark).sort()).toEqual(Object.keys(light).sort());
    for (const key of ['background', 'card', 'primary', 'primary-foreground', 'accent', 'accent-foreground', 'surface-raised', 'brand-mark', 'success', 'warning', 'danger', 'radius', 'skin-wash-a', 'skin-wash-b', 'skin-glow', 'skin-selection', 'chart-1', 'chart-5', 'chart-line', 'term-bg', 'term-fg', 'term-cursor', ...ANSI_NAMES.flatMap((n) => [`term-${n}`, `term-bright-${n}`])]) {
      expect(light[key], `${id} ${key}`).toBeTruthy();
    }
    expect(THEMES_CSS).toContain(`html.vibrancy[data-supporter-theme='${id}']`);
    expect(THEMES_CSS).toContain(`html.vibrancy.dark[data-supporter-theme='${id}']`);
  });

  for (const id of SUPPORTER_ONLY) {
    for (const mode of ['light', 'dark'] as const) {
      it(`${id} ${mode} keeps WCAG AA contrast`, () => {
        const t = tokens(id, mode);
        for (const [fg, bg] of PAIRS) {
          expect(contrast(t[fg], t[bg]), `${id} ${mode}: --${fg} on --${bg}`).toBeGreaterThanOrEqual(4.5);
        }
        // Toggle switch (Toggle in ui/primitives): the OFF outline + knob are --text-muted, the ON track --primary
        // with a --primary-foreground knob; each part is >= 3:1 (non-text) against what it sits on.
        expect(contrast(t['text-muted'], t.background), `${id} ${mode}: switch outline on the page`).toBeGreaterThanOrEqual(3);
        expect(contrast(t['text-muted'], t['surface-raised']), `${id} ${mode}: off knob on the off track`).toBeGreaterThanOrEqual(3);
        expect(contrast(t['primary-foreground'], t.primary), `${id} ${mode}: on knob on the on track`).toBeGreaterThanOrEqual(3);
        expect(contrast(t.primary, t.background), `${id} ${mode}: on track on the page`).toBeGreaterThanOrEqual(3);
        // Page text stays AA where the signature light is strongest.
        for (const wash of [t['skin-wash-a'], t['skin-wash-b']]) {
          for (const fg of ['foreground', 'text-muted', 'primary']) {
            expect(contrast(t[fg], over(wash, t.background)), `${id} ${mode}: --${fg} on the wash`).toBeGreaterThanOrEqual(4.5);
          }
        }
      });

      it(`${id} ${mode} has a readable terminal`, () => {
        const t = tokens(id, mode);
        expect(contrast(t['term-fg'], t['term-bg'])).toBeGreaterThanOrEqual(7);
        for (const n of ANSI_NAMES.filter((x) => x !== 'black')) {
          expect(contrast(t[`term-${n}`], t['term-bg']), `${id} ${mode} ${n}`).toBeGreaterThanOrEqual(3.5);
        }
        for (const n of ANSI_NAMES) expect(contrast(t[`term-bright-${n}`], t['term-bg']), `${id} ${mode} bright ${n}`).toBeGreaterThanOrEqual(2.5);
      });
    }
  }

  it('is visibly its own theme: no two themes share a primary or a page colour', () => {
    for (const mode of ['light', 'dark'] as const) {
      const primaries = SUPPORTER_THEMES.map((id) => tokens(id, mode).primary.toLowerCase());
      const pages = SUPPORTER_THEMES.map((id) => tokens(id, mode).background.toLowerCase());
      expect(new Set(primaries).size).toBe(primaries.length);
      expect(new Set(pages).size).toBe(pages.length);
    }
  });

  it('is a whole skin: its own light on the window, radius and heading voice', () => {
    for (const id of SUPPORTER_ONLY) {
      const at = THEMES_CSS.indexOf(`html[data-supporter-theme='${id}']:not(.vibrancy) .app-shell {`);
      expect(at, `${id} .app-shell rule`).toBeGreaterThan(0);
      const rule = THEMES_CSS.slice(THEMES_CSS.indexOf('{', at) + 1, THEMES_CSS.indexOf('}', at));
      expect(rule).toContain('background-image');
      expect(rule.includes('var(--skin-grain)'), `${id} grain`).toBe(THEME_SKINS[id].grain);
      const voice = block(THEMES_CSS, `html[data-supporter-theme='${id}']`);
      expect(parseFloat(voice.radius) * 16, `${id} radius`).toBe(THEME_SKINS[id].radius);
      const head = /--skin-h-weight:\s*(\d+)/.exec(THEMES_CSS.slice(THEMES_CSS.indexOf(`html[data-supporter-theme='${id}'] {\n  --skin-h-weight`)));
      expect(Number(head?.[1]), `${id} heading weight`).toBe(THEME_SKINS[id].headingWeight);
    }
    // The skin goes flat with Reduce visual effects, and stays off a vibrant (glass) window.
    expect(THEMES_CSS).toMatch(/html\.reduce-effects\[data-supporter-theme\] \.app-shell \{\s*background-image: none !important;/);
    // Nothing in a skin animates (idle CPU).
    expect(THEMES_CSS).not.toMatch(/animation|@keyframes|transition/);
  });

  for (const id of SUPPORTER_THEMES) {
    for (const mode of ['light', 'dark'] as const) {
      it(`the ${id} ${mode} preview swatch matches the CSS and the real terminal theme`, () => {
        const t = tokens(id, mode);
        const s = THEME_SWATCHES[id][mode];
        const term = terminalTheme(mode === 'dark', (name) => t[name.replace(/^--/, '')] ?? '') as Record<string, string>;
        expect(s).toEqual({
          bg: t.background,
          rail: t['surface-raised'],
          card: t.card,
          line: t['text-muted'],
          text: t.foreground,
          accent: t.primary,
          onAccent: t['primary-foreground'],
          second: t.accent,
          border: t.border,
          run: t.success,
          washA: t['skin-wash-a'] ?? 'rgba(0, 0, 0, 0)',
          washB: t['skin-wash-b'] ?? 'rgba(0, 0, 0, 0)',
          chart: [1, 2, 3, 4, 5].map((i) => t[`chart-${i}`]),
          term: { bg: term.background, fg: term.foreground, ansi: ANSI_NAMES.map((n) => term[n]) },
        });
      });
    }
  }
});
