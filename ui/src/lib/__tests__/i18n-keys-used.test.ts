import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import en from '../locales/en';

// Every literal t('a.b') key the renderer uses must exist in the English bundle (plain, or as an
// i18next plural _one/_other/_zero). A missing key renders as its raw name in the UI: the Site
// detail dev-server Stop button showed "siteDetail.stop" because only `restart` had been added.
// An extension's sources use its own texts too and have this test in their own folder; what the app
// uses must be in the app's own bundle, or a build without the extension shows raw names.
const root = path.resolve(__dirname, '../..');

function sources(dir: string, out: string[] = []): string[] {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) {
      if (e.name !== '__tests__' && e.name !== 'locales' && e.name !== 'extensions-private') sources(p, out);
    } else if (/\.tsx?$/.test(e.name)) out.push(p);
  }
  return out;
}

function has(key: string): boolean {
  const bundle = en as { translation?: unknown };
  let v: unknown = bundle.translation ?? bundle;
  for (const part of key.split('.')) {
    if (v && typeof v === 'object' && part in v) v = (v as Record<string, unknown>)[part];
    else return false;
  }
  return true;
}

describe('i18n keys used by the renderer', () => {
  it('all exist in en', () => {
    const missing: string[] = [];
    for (const file of sources(root)) {
      const text = fs.readFileSync(file, 'utf8');
      for (const m of text.matchAll(/\bt\(\s*'([a-zA-Z0-9_.]+)'/g)) {
        const key = m[1];
        if (!key.includes('.')) continue;
        if (has(key) || ['_one', '_other', '_zero'].some((s) => has(key + s))) continue;
        missing.push(`${path.relative(root, file)}: ${key}`);
      }
    }
    expect([...new Set(missing)]).toEqual([]);
  });
});
