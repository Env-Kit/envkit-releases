import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it, vi } from 'vitest';

vi.mock('@/lib/envkit', () => ({ envkit: { share: {} } }));
vi.mock('@/lib/toast', () => ({ toast: { success: vi.fn(), error: vi.fn() }, useToast: () => vi.fn() }));
(globalThis as unknown as { document: unknown }).document = { documentElement: {} };
(globalThis as unknown as { window: unknown }).window = { envkit: {}, addEventListener: () => {}, removeEventListener: () => {} };

// In Arabic and Persian the row was mirrored and the suffix read "envkit.net.".
it('the address reads left to right in every language', async () => {
  const { SubdomainRow } = await import('../ShareCard');
  const html = renderToStaticMarkup(createElement(SubdomainRow, { invalid: false, children: createElement('input') }));
  expect(html).toMatch(/^<div dir="ltr"[^>]*><input\/><span[^>]*>\.envkit\.net<\/span><\/div>$/);
});
