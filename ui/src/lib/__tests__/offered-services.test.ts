import { readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/envkit', () => ({ envkit: { platform: 'win32' }, isNewApp: () => true }));

import { SERVICE_META } from '../../../../shared/service-categories';
import { SETTINGS_SERVICES } from '../constants';

// The interface knows more services than this build can install (Meilisearch). Naming one of those
// as the thing to use sends people looking for something that isn't there.
const catalog = readFileSync(resolve(__dirname, '../../../../crates/envkit-core/catalog.toml'), 'utf8');
const installable = new Set([...catalog.matchAll(/^id = "([^"]+)"/gm)].map((m) => m[1]));
// Built in, or downloaded without a catalog entry.
installable.add('adminer');

/** Every text of a language by its key, without the descriptions of the services themselves. */
function texts(node: unknown, key = ''): [string, string][] {
  if (typeof node === 'string') return [[key, node]];
  if (!node || typeof node !== 'object') return [];
  return Object.entries(node).flatMap(([k, v]) => texts(v, key ? `${key}.${k}` : k)).filter(([k]) => !k.startsWith('translation.engine.desc.'));
}

describe('services the interface offers', () => {
  const missing = SERVICE_META.filter((s) => !installable.has(s.id));

  it.each(readdirSync(resolve(__dirname, '../locales')).map((f) => f.replace(/\.ts$/, '')))('%s names only services that can be installed', async (lang) => {
    const all = texts((await import(`../locales/${lang}.ts`)).default);
    expect(all.length).toBeGreaterThan(1000);
    expect(all.filter(([, text]) => missing.some((s) => text.includes(s.name))).map(([key]) => key)).toEqual([]);
  });

  it('Settings → Services has a switch only for those', () => {
    expect(SETTINGS_SERVICES.map((s) => s.key as string).filter((key) => !installable.has(key))).toEqual([]);
  });
});
