// PasswordInput's show/hide eye is the only one: WebView2 adds a native reveal eye (::-ms-reveal)
// to every password field, so Restore secrets showed two (1.0.12-test.1).
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (k: string) => k }) }));
const { PasswordInput } = await import('../PasswordInput');

describe('PasswordInput', () => {
  it("hides the browser's own reveal eye", () => {
    const html = renderToStaticMarkup(createElement(PasswordInput, { value: 'x', onChange: () => {} }));
    expect(html).toMatch(/<input[^>]*class="[^"]*\bek-password-input\b/);
    const css = readFileSync(resolve(__dirname, '../../../globals.css'), 'utf8');
    expect(css).toMatch(/\.ek-password-input::-ms-reveal[\s\S]*?\{\s*display:\s*none/);
  });
});
