import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeAll, describe, expect, it, vi } from 'vitest';

// i18n.tsx touches document only in applyLanguageAttrs(); RedisBrowser imports the
// preload bridge, which must exist at import time. Neither is called here.
(globalThis as unknown as { document: unknown }).document = { documentElement: {} };
(globalThis as unknown as { window: unknown }).window = { envkit: {} };

let BrowserState: typeof import('../BrowserState').BrowserState;
let SearchPatternHint: typeof import('../RedisBrowser').SearchPatternHint;

beforeAll(async () => {
  const { default: i18n } = await import('@/lib/i18n');
  await i18n.changeLanguage('en');
  ({ BrowserState } = await import('../BrowserState'));
  ({ SearchPatternHint } = await import('../RedisBrowser'));
});

describe('BrowserState', () => {
  it('renders one line and one button', () => {
    const html = renderToStaticMarkup(
      createElement(BrowserState, {
        message: 'Redis is stopped.',
        action: { label: 'Start', icon: 'play', primary: true, onClick: vi.fn() },
      }),
    );
    expect(html).toContain('Redis is stopped.');
    expect(html.match(/<button/g)).toHaveLength(1);
    expect(html).toContain('>Start<');
    expect(html).toContain('role="status"');
  });

  it('marks an error as an alert in the danger tone, with its message as text', () => {
    const html = renderToStaticMarkup(
      createElement(BrowserState, {
        tone: 'danger',
        message: 'Redis didn’t answer in time.',
        action: { label: 'Retry', onClick: vi.fn() },
      }),
    );
    expect(html).toContain('role="alert"');
    expect(html).toContain('text-danger');
    expect(html).toContain('Redis didn’t answer in time.');
  });

  it('renders without a button when there is no action', () => {
    expect(renderToStaticMarkup(createElement(BrowserState, { message: 'x' }))).not.toContain('<button');
  });
});

describe('SearchPatternHint', () => {
  const hint = (query: string) => renderToStaticMarkup(createElement(SearchPatternHint, { id: 'h', query }));

  it('explains search when the field is empty', () => {
    expect(hint('')).toContain('use * for a pattern');
  });

  it('shows plain text as *text*', () => {
    expect(hint('user')).toContain('<code class="font-mono text-foreground" dir="ltr">*user*</code>');
  });

  it('shows a query with * as-is', () => {
    expect(hint('user:*:session')).toContain('>user:*:session</code>');
  });
});
