import { describe, expect, it } from 'vitest';
import { localeLoaders } from '../locales';
import en from '../locales/en';
import { SAME_EVERYWHERE, SAME_IN, sameAsEnglish } from './equal-to-english';

describe('texts left in English', () => {
  it.each(Object.keys(localeLoaders))('%s has none that nobody decided on', async (code) => {
    // The app's own bundle; an extension has its own list for its own texts.
    const { default: own } = (await import(`../locales/${code}.ts`)) as { default: { translation: object } };
    const same = sameAsEnglish(en.translation, own.translation);
    const allowed = new Set([...SAME_EVERYWHERE, ...(SAME_IN[code] ?? [])]);
    expect(same.filter(([, text]) => !allowed.has(text)).map(([key, text]) => `${key}: ${text}`)).toEqual([]);
    // And the list holds no word that is translated by now.
    const used = new Set(same.map(([, text]) => text));
    expect((SAME_IN[code] ?? []).filter((text) => !used.has(text))).toEqual([]);
  });
});
