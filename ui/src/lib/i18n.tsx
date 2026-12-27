import i18n from 'i18next';
import { initReactI18next } from 'react-i18next';
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from 'react';
import { isolateDotNames } from './bidi';
import { localeLoaders, resources } from './locales';

export interface LanguageDef {
  code: string;
  label: string;
  dir: 'ltr' | 'rtl';
}

/** Languages shipped in the bundle. Community languages load from files at runtime. */
export const LANGUAGES: LanguageDef[] = [
  { code: 'en', label: 'English', dir: 'ltr' },
  { code: 'ar', label: 'العربية', dir: 'rtl' },
  { code: 'de', label: 'Deutsch', dir: 'ltr' },
  { code: 'fa', label: 'فارسی', dir: 'rtl' },
  { code: 'es', label: 'Español (México)', dir: 'ltr' },
  { code: 'id', label: 'Bahasa Indonesia', dir: 'ltr' },
  { code: 'ru', label: 'Русский', dir: 'ltr' },
];

/** All registered languages = built-in + external `<code>.json` files at runtime. */
let registeredLanguages: LanguageDef[] = [...LANGUAGES];
export function allLanguages(): LanguageDef[] {
  return registeredLanguages;
}

/** Codes are open-ended now — community files can register any code. */
export type LangCode = string;

const STORAGE_KEY = 'envkit-language';
/** Same key as App.tsx / support.ts: set once the first-run wizard is finished. */
const ONBOARDED_KEY = 'envkit-onboarded';

/**
 * The built-in language matching the OS/browser locale list (`navigator.languages`),
 * by base code (`id-ID` → `id`, `es-419` → `es`). English and unknown locales → null.
 */
export function matchSystemLanguage(locales: readonly string[]): LangCode | null {
  for (const raw of locales) {
    const base = String(raw).toLowerCase().split(/[-_]/)[0];
    if (base === 'en') return null;
    if (LANGUAGES.some((l) => l.code === base)) return base;
  }
  return null;
}

/**
 * The form i18next stores a language under. i18next rewrites a regional code on
 * lookup (`zh-cn` → `zh-CN`), so a bundle registered under the file name's
 * lowercase code was never found and the language fell back to English (#148).
 * `_` is accepted as a separator (`pt_br.json`). Invalid tags are returned as-is.
 */
export function canonicalLanguageCode(code: string): string {
  const raw = String(code).trim().replace(/_/g, '-');
  try {
    return Intl.getCanonicalLocales(raw)[0] ?? raw;
  } catch {
    return raw;
  }
}

/**
 * The canonical code, or null when it isn't a valid BCP-47 tag even after `_` →
 * `-` (a file named `my lang.json` or `fr.old.json`). Such a code must never be
 * registered or made the active language: every `Intl.DateTimeFormat(lang)`
 * (cron descriptions, Logs timestamps) then throws a RangeError.
 */
export function validLanguageCode(code: string): string | null {
  const raw = String(code).trim().replace(/_/g, '-');
  if (!raw) return null;
  try {
    return Intl.getCanonicalLocales(raw)[0] ?? null;
  } catch {
    return null;
  }
}

/**
 * Read the persisted language (default: English). Safe to call before render.
 * A FIRST run (nothing stored, onboarding not finished) follows the system locale
 * when it is a built-in language, and persists it so it sticks. Existing installs
 * that never picked a language stay on English — an update must not switch them.
 */
export function getInitialLanguage(): LangCode {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    // Accept any stored code — an external language may not be registered yet at
    // first paint; i18next falls back to English until it loads.
    // An invalid code persisted by an older build (from a badly named file) → English.
    if (stored) return validLanguageCode(stored) ?? 'en';
    if (localStorage.getItem(ONBOARDED_KEY) !== '1' && typeof navigator !== 'undefined') {
      const list = navigator.languages?.length ? navigator.languages : [navigator.language];
      const detected = matchSystemLanguage(list.filter(Boolean));
      if (detected) {
        localStorage.setItem(STORAGE_KEY, detected);
        return detected;
      }
    }
  } catch {
    // localStorage unavailable — fall through
  }
  return 'en';
}

/** Text direction for a language code (consults built-in + external languages). */
export function dirFor(code: string): 'ltr' | 'rtl' {
  return registeredLanguages.find((l) => l.code === code)?.dir ?? 'ltr';
}

/** Apply lang + dir to <html> (used before first paint and on every change). */
export function applyLanguageAttrs(code: string): void {
  const el = document.documentElement;
  el.lang = code;
  el.dir = dirFor(code);
}

i18n.use({ type: 'postProcessor', name: 'dotNames', process: (value: string) => (typeof value === 'string' ? isolateDotNames(value) : value) });
i18n.use(initReactI18next).init({
  postProcess: ['dotNames'],
  // Only English ships in the eager bundle; the other built-in languages are
  // code-split and registered by ensureLanguage() below.
  resources,
  lng: getInitialLanguage(),
  fallbackLng: 'en',
  interpolation: { escapeValue: false },
});

const loadedBundles = new Set(['en']);

/**
 * Make a built-in language's bundle available to i18next, dynamically importing
 * its chunk on first use. Entry points await this for the persisted language
 * BEFORE first render so non-English users never see an English flash.
 * deep-merge without overwrite: a community `<code>.json` override registered
 * by loadExternalLocales keeps winning over the bundled strings.
 * No-op for unknown codes (external-only languages) — English fallback applies
 * until their file loads.
 */
export async function ensureLanguage(code: LangCode): Promise<void> {
  if (loadedBundles.has(code)) return;
  const loader = localeLoaders[code];
  if (!loader) return;
  loadedBundles.add(code); // mark first — a failed import falls back to English
  try {
    const mod = await loader();
    i18n.addResourceBundle(code, 'translation', mod.default.translation, true, false);
  } catch {
    loadedBundles.delete(code);
  }
}

const PLURAL_SUFFIX = /^(.*)_(zero|one|two|few|many|other)$/;

/**
 * A community file starts from `_template.json`, which carries English's plural keys only
 * (`_one`, `_other`). Languages with more forms (Russian: one/few/many/other) look up
 * `key_few` / `key_many` for most counts, miss them, and fall back to ENGLISH, so a Russian
 * UI showed "2 sites" and "4 installed" (#223). Every plural form the language uses that the
 * file lacks gets the file's own `_other` text: the language's words, if not always the exact
 * grammatical form. Forms the file has are never touched; ordinal keys are left alone.
 * Returns a copy; an invalid code or a non-object returns the input unchanged.
 */
export function fillPluralForms(code: string, translation: unknown): unknown {
  let categories: string[];
  try {
    categories = new Intl.PluralRules(code).resolvedOptions().pluralCategories;
  } catch {
    return translation;
  }
  const walk = (node: unknown): unknown => {
    if (!node || typeof node !== 'object' || Array.isArray(node)) return node;
    const src = node as Record<string, unknown>;
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(src)) out[k] = walk(v);
    for (const [k, v] of Object.entries(src)) {
      const m = PLURAL_SUFFIX.exec(k);
      if (!m || m[2] !== 'other' || typeof v !== 'string' || m[1].endsWith('_ordinal')) continue;
      for (const cat of categories) {
        const key = `${m[1]}_${cat}`;
        if (!(key in out)) out[key] = v;
      }
    }
    return out;
  };
  return walk(translation);
}

/**
 * Publish the locales folder and load any user `<code>.json` files into i18next.
 * A file with a built-in code overrides that language; new codes are added. Returns
 * the full language list. Best-effort — the built-in languages work if this fails.
 */
export async function loadExternalLocales(): Promise<LanguageDef[]> {
  try {
    // Access the preload API lazily off window so this module doesn't pull the
    // envkit client (and its @shared imports) into unit tests / non-renderer contexts.
    const api = (globalThis as { envkit?: typeof window.envkit }).envkit;
    if (!api?.locales?.setup) return registeredLanguages;
    const enTranslation = resources.en.translation as unknown as Record<string, unknown>;
    const bundles = await api.locales.setup(enTranslation);
    for (const b of bundles) {
      if (!b?.code || !b.translation) continue;
      const code = validLanguageCode(b.code);
      if (!code) continue; // not a language tag (e.g. a space or a dot in the file name)
      // A built-in language's own bundle already has every plural form; a user override
      // of it must not replace those with its `_other` text.
      const builtIn = code === 'en' || code in localeLoaders;
      const translation = builtIn ? b.translation : fillPluralForms(code, b.translation);
      i18n.addResourceBundle(code, 'translation', translation, true, true);
      const def: LanguageDef = {
        code,
        label: b.label || code,
        dir: b.dir === 'rtl' ? 'rtl' : 'ltr',
      };
      const idx = registeredLanguages.findIndex((l) => l.code === code);
      if (idx >= 0) registeredLanguages[idx] = def;
      else registeredLanguages = [...registeredLanguages, def];
    }
  } catch {
    // ignore — the app still runs on the built-in languages
  }
  return registeredLanguages;
}

/**
 * Before a separate window's first render (tray popover, pop-out log): the built-in bundle, or
 * for a community language (`<data>/locales/<code>.json`, e.g. ru) the user's files. Those
 * windows have no LanguageProvider, so loading only the built-in bundles left them in English
 * in a Russian UI (envkit-releases #223 for the popover, #258 for the log window). The files are
 * read only when the language is not built in.
 */
export async function loadWindowLanguage(lang: LangCode): Promise<void> {
  await ensureLanguage(lang);
  if (LANGUAGES.some((l) => l.code === lang) || i18n.hasResourceBundle(lang, 'translation')) return;
  await loadExternalLocales();
}

interface LanguageApi {
  language: LangCode;
  setLanguage: (code: LangCode) => void;
  /** Built-in + external languages, updated once the community files load. */
  languages: LanguageDef[];
}

const LanguageContext = createContext<LanguageApi | null>(null);

export function LanguageProvider({ children }: { children: ReactNode }) {
  const [language, setLanguageState] = useState<LangCode>(getInitialLanguage);
  const [languages, setLanguages] = useState<LanguageDef[]>(registeredLanguages);

  // Load community language files once. Re-apply dir afterward in case the active
  // language is an external RTL one that wasn't registered at first paint.
  // Idle-gated: locales.setup does real main-process filesystem work (publishes
  // the template + reads user files) — don't pay for it during first paint.
  useEffect(() => {
    let alive = true;
    let idleId: number | undefined;
    const load = () => {
      void loadExternalLocales().then((langs) => {
        if (!alive) return;
        setLanguages([...langs]);
        applyLanguageAttrs(i18n.language || 'en');
      });
    };
    if (typeof requestIdleCallback === 'function') {
      idleId = requestIdleCallback(load, { timeout: 4000 });
    } else {
      const t = setTimeout(load, 1500);
      return () => {
        alive = false;
        clearTimeout(t);
      };
    }
    return () => {
      alive = false;
      if (idleId !== undefined) cancelIdleCallback(idleId);
    };
  }, []);

  const setLanguage = useCallback((code: LangCode) => {
    setLanguageState(code);
    // Load the (code-split) bundle first so the switch never flashes English.
    void ensureLanguage(code).then(() => i18n.changeLanguage(code));
    applyLanguageAttrs(code);
    try {
      localStorage.setItem(STORAGE_KEY, code);
    } catch {
      // ignore persistence failure
    }
  }, []);

  const api = useMemo<LanguageApi>(
    () => ({ language, setLanguage, languages }),
    [language, setLanguage, languages],
  );
  return <LanguageContext.Provider value={api}>{children}</LanguageContext.Provider>;
}

export function useLanguage(): LanguageApi {
  const ctx = useContext(LanguageContext);
  if (!ctx) throw new Error('useLanguage must be used within LanguageProvider');
  return ctx;
}

export default i18n;
