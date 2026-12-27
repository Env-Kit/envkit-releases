import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { MemoryRouter } from 'react-router-dom';
import { beforeAll, describe, expect, it } from 'vitest';

(globalThis as unknown as { document: unknown }).document = { documentElement: {} };
// Just enough of a browser for motion's dialog animation to mount server-side.
const noop = () => undefined;
(globalThis as unknown as { window: unknown }).window = {
  envkit: {},
  addEventListener: noop,
  removeEventListener: noop,
  matchMedia: () => ({ matches: false, addEventListener: noop, removeEventListener: noop }),
};

let explainText: typeof import('../LogEntryTable').explainText;
let modal: typeof import('../../AiAnswerModal');
let ToastProvider: typeof import('@/lib/toast').ToastProvider;

beforeAll(async () => {
  const { default: i18n } = await import('@/lib/i18n');
  await i18n.changeLanguage('en');
  ({ explainText } = await import('../LogEntryTable'));
  modal = await import('../../AiAnswerModal');
  ({ ToastProvider } = await import('@/lib/toast'));
});

const entries = [
  { offset: 0, text: '[x] ERROR first\n  #0 trace' },
  { offset: 30, text: '[x] WARNING second' },
  { offset: 60, text: '[x] INFO third' },
];

describe('explainText (Logs → Explain with AI)', () => {
  it('sends the expanded entry when one is open', () => {
    expect(explainText(entries, [0, 1, 2], 30)).toBe('[x] WARNING second');
  });

  it('else the entries on the page, in display order', () => {
    expect(explainText(entries, [2, 0], null)).toBe('[x] INFO third\n[x] ERROR first\n  #0 trace');
  });

  it('stops before the cap instead of cutting an entry in half, but never sends nothing', () => {
    const big = Array.from({ length: 10 }, (_, i) => ({ offset: i, text: `${i}`.repeat(5000) }));
    const out = explainText(big, big.map((_, i) => i), null);
    expect(out.split('\n')).toHaveLength(2);
    const huge = [{ offset: 0, text: 'y'.repeat(50_000) }];
    expect(explainText(huge, [0], null)).toHaveLength(12_000);
  });
});

describe('AiAnswerModal', () => {
  const render = (state: Parameters<typeof modal.AiAnswerModal>[0]['state']) =>
    renderToStaticMarkup(
      createElement(MemoryRouter, null, createElement(ToastProvider, null, createElement(modal.AiAnswerModal, { state, onClose: () => undefined }))),
    );

  it('shows Markdown in the answer; HTML in it is escaped, never rendered', () => {
    const html = render({ status: 'done', agent: 'Codex', text: '<img src=x onerror="alert(1)"> **Fix** the port, see `php.ini`' });
    expect(html).toContain('Explained by Codex');
    expect(html).toContain('&lt;img src=x onerror=&quot;alert(1)&quot;&gt; <strong>Fix</strong> the port, see <code dir="ltr">php.ini</code>');
    expect(html).not.toContain('<img');
  });

  it('offers the AI page when no agent is connected', () => {
    const html = render({ status: 'failed', message: 'No AI agent is connected. Install Claude Code, Codex or OpenCode, then pick it on the AI page (AI → Connect).' });
    expect(html).toContain('Open AI page');
    expect(render({ status: 'failed', message: 'Site not found: x' })).not.toContain('Open AI page');
  });
});
