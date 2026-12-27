import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (key: string) => key }) }));

const { Splash } = await import('../Splash');
const html = (loading: boolean, message = '') => renderToStaticMarkup(createElement(Splash, { loading, message }));

describe('Splash', () => {
  it('covers the window while the app loads, with the live message', () => {
    const shown = html(true, 'Starting nginx…');
    expect(shown).toContain('data-splash="loading"');
    expect(shown).toContain('Starting nginx…');
    expect(shown).not.toContain('boot.starting');
  });

  it('has a message of its own before the engine sends one', () => {
    expect(html(true)).toContain('boot.starting');
  });

  it('never shows in a window that starts with a status', () => {
    expect(html(false)).toBe('');
  });

  it('tells a screen reader the message and no made-up percentage', () => {
    expect(html(true)).toContain('role="status"');
    expect(html(true)).not.toContain('aria-valuenow');
  });
});
