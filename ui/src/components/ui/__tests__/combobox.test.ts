import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { Combobox } from '../Combobox';

describe('Combobox', () => {
  it('is a free-typing field that announces its list', () => {
    const html = renderToStaticMarkup(createElement(Combobox, { value: 'my-region', onChange: () => {}, options: [{ value: 'us-east-1' }] }));
    expect(html).toMatch(/<input[^>]*role="combobox"/);
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain('aria-autocomplete="list"');
    expect(html).toContain('value="my-region"');
    // Autofill would open the system's own popup over the list.
    expect(html).toMatch(/autocomplete="off"/i);
  });

  it('is a plain field when there is nothing to suggest', () => {
    expect(renderToStaticMarkup(createElement(Combobox, { value: '', onChange: () => {}, options: [] }))).not.toContain('<button');
  });
});

it('no picker in the app shows the popup the system draws (<datalist>, <select>)', () => {
  const root = join(__dirname, '../../..');
  const native = readdirSync(root, { recursive: true, encoding: 'utf8' })
    .filter((f) => f.endsWith('.tsx'))
    .filter((f) => {
      const code = readFileSync(join(root, f), 'utf8').replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, '');
      return /<(datalist|select)[\s>]/.test(code);
    });
  expect(native).toEqual([]);
});
