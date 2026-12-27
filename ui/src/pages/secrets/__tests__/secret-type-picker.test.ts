import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { SecretTypePicker } from '../SecretTypePicker';
import { SECRET_TYPE_ICON, SECRET_TYPES } from '@/lib/secrets';

function render(value: (typeof SECRET_TYPES)[number]): string {
  return renderToStaticMarkup(createElement(SecretTypePicker, { value, onChange: () => undefined, label: 'Type' }));
}

describe('SecretTypePicker', () => {
  it('is one radio group with a tile per type, in order', () => {
    const html = render('kv');
    expect(html).toContain('role="radiogroup"');
    expect(html).toContain('aria-label="Type"');
    expect([...html.matchAll(/data-type="(\w+)"/g)].map((m) => m[1])).toEqual(SECRET_TYPES);
  });

  it('checks only the chosen type, and only it is in the tab order (roving focus)', () => {
    const html = render('db');
    const radios = [...html.matchAll(/<button[^>]*>/g)].map((m) => m[0]);
    expect(radios).toHaveLength(4);
    for (const r of radios) {
      const isDb = r.includes('data-type="db"');
      expect(r.includes('aria-checked="true"')).toBe(isDb);
      expect(r.includes('tabindex="0"')).toBe(isDb);
    }
  });

  it('marks the selection with the brand ring only on the chosen tile', () => {
    const html = render('token');
    const tiles = html.split('role="radio"').slice(1);
    expect(tiles.filter((t) => t.includes('ring-primary'))).toHaveLength(1);
    expect(tiles[SECRET_TYPES.indexOf('token')]).toContain('ring-primary');
  });

  it('gives every type an icon', () => {
    for (const type of SECRET_TYPES) expect(SECRET_TYPE_ICON[type]).toBeTruthy();
    expect(new Set(Object.values(SECRET_TYPE_ICON)).size).toBe(SECRET_TYPES.length);
  });
});
