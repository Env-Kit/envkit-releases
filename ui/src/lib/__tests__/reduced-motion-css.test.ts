// Reduced motion (the OS setting and Settings → Performance → Reduce visual effects) switches
// transitions off. It must not force a near-zero `transition-duration` on every element: with the
// default `transition: all 0s` that makes every style change a real transition, and WebKit (the
// macOS window) paints its start value for a frame — dialogs flashed twice on open and close, and
// the Community menu lost its labels.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

const css = readFileSync(resolve(__dirname, '../../globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');

/** The declarations of the first rule (at or after `from`) with exactly this selector list. */
function ruleBody(selector: string, from = 0): string {
  const at = css.indexOf(`${selector} {`, from);
  expect(at, `rule ${selector}`).toBeGreaterThan(-1);
  return css.slice(at, css.indexOf('}', at));
}

describe('reduced motion rules', () => {
  it('never forces a transition duration', () => {
    expect(css).not.toMatch(/transition-duration:\s*[\d.]+m?s\s*!important/);
  });

  it('switches transitions off under Reduce visual effects', () => {
    expect(ruleBody('.reduce-effects *,\n.reduce-effects *::before,\n.reduce-effects *::after')).toContain(
      'transition-property: none !important',
    );
  });

  it('switches transitions off under the OS reduced-motion setting', () => {
    const media = css.indexOf('@media (prefers-reduced-motion: reduce) {\n  *,');
    expect(media).toBeGreaterThan(-1);
    expect(ruleBody('*,\n  *::before,\n  *::after', media)).toContain('transition-property: none !important');
  });

  // A loader that stands still looks like a frozen app.
  it('never stops a spinner or a progress bar', () => {
    for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g))
      if (/\.animate-(spin|progress-indeterminate)/.test(m[1])) expect(m[2], m[1]).not.toMatch(/animation:\s*none/);
    expect(ruleBody('.reduce-effects .animate-spin')).toContain('spin 700ms linear infinite !important');
  });
});
