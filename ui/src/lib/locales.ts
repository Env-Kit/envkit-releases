/**
 * Bundled translation resources — one module per language under ./locales/.
 * English is the source/fallback and the only bundle in the eager chunk; the
 * other languages are code-split and registered on demand via ensureLanguage()
 * in i18n.tsx (each locale is ~90 KB, and both renderer entries load this
 * module at startup). Add a language by creating ./locales/<code>.ts, adding a
 * loader below and an entry to LANGUAGES in i18n.tsx — missing keys fall back
 * to English, and key parity is enforced by lib/__tests__/i18n.test.ts.
 *
 * An extension's texts (extensions/slots.ts) are merged into each language here, so the rest of
 * the app, the tests and the template for community languages see one bundle per language.
 */
import { extensionLocales } from '@extensions/locales';
import builtInEn from './locales/en';

type Texts = Record<string, unknown>;
type LocaleModule = { default: { translation: Texts } };

const isGroup = (v: unknown): v is Texts => typeof v === 'object' && v !== null;

/** `extra` over `base`, group by group; neither is changed. */
function mergeTexts<T extends Texts>(base: T, extra: Texts): T {
  const out: Texts = { ...base };
  for (const [k, v] of Object.entries(extra)) {
    const have = out[k];
    out[k] = isGroup(v) && isGroup(have) ? mergeTexts(have, v) : v;
  }
  return out as T;
}

const en = { translation: mergeTexts(builtInEn.translation, extensionLocales.en.translation) };

export const resources = { en } as const;

/** A built-in language with the extension's texts for it; both load together. */
function withExtension(code: string, load: () => Promise<unknown>): () => Promise<LocaleModule> {
  const more = extensionLocales.loaders[code];
  if (!more) return load as () => Promise<LocaleModule>;
  return async () => {
    const [mod, extra] = await Promise.all([load() as Promise<LocaleModule>, more()]);
    return { default: { translation: mergeTexts(mod.default.translation, extra.default.translation) } };
  };
}

/** Dynamic importers for the non-English bundles (kept out of the eager chunk). */
export const localeLoaders: Record<string, () => Promise<LocaleModule>> = {
  ar: withExtension('ar', () => import('./locales/ar')),
  de: withExtension('de', () => import('./locales/de')),
  fa: withExtension('fa', () => import('./locales/fa')),
  es: withExtension('es', () => import('./locales/es')),
  id: withExtension('id', () => import('./locales/id')),
  ru: withExtension('ru', () => import('./locales/ru')),
};
