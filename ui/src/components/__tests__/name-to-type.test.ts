// The name a delete dialog asks for could not be selected or copied:
// #root turns selection off, and the sentence sat in a <label>, which moves the focus away.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { expect, it, vi } from 'vitest';

vi.mock('@/lib/toast', () => ({ useToast: () => ({}) }));
import { NameToType } from '../ui/NameToType';

it('shows the name selectable, with a copy button', () => {
  const html = renderToStaticMarkup(createElement(NameToType, { id: 'x', name: 'my-shop', text: (slot: string) => `Type ${slot} to confirm` }));
  expect(html).toMatch(/Type <bdi[^>]*class="[^"]*select-text[^"]*">my-shop<\/bdi> to confirm/);
  expect(html).toContain('<button');
  expect(html).not.toContain('<label');
});

it('the dialogs that ask for a name use it, outside a label', () => {
  const read = (f: string) => readFileSync(resolve(__dirname, '../..', f), 'utf8');
  expect(read('components/RemoveSiteModal.tsx')).toMatch(/<NameToType id="remove-site-name"/);
  expect(read('components/RemoveSiteModal.tsx')).not.toMatch(/<label[^>]*>\s*<NameToType/);
  expect(read('pages/files/Commander.tsx')).toMatch(/<NameToType id="delete-server-name"/);
});
