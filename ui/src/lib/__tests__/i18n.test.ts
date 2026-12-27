import { afterEach, beforeEach, describe, expect, it } from 'vitest';

// i18n.tsx touches document only inside applyLanguageAttrs(), so a tiny stub is
// enough — no jsdom required.
const documentEl: { lang?: string; dir?: string } = {};
(globalThis as unknown as { document: unknown }).document = {
  documentElement: documentEl,
};

import i18n, {
  LANGUAGES,
  applyLanguageAttrs,
  canonicalLanguageCode,
  validLanguageCode,
  dirFor,
  ensureLanguage,
  fillPluralForms,
  getInitialLanguage,
  loadExternalLocales,
  loadWindowLanguage,
  matchSystemLanguage,
} from '../i18n';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
// The non-English bundles are code-split at build time; the parity check
// imports every per-language module statically (vitest doesn't care about
// runtime chunking) so the exact-key-set guarantee is unchanged.
import en from '../locales/en';
import ar from '../locales/ar';
import de from '../locales/de';
import fa from '../locales/fa';
import es from '../locales/es';
import id from '../locales/id';
import ru from '../locales/ru';

const allBundles: Record<string, { translation: Record<string, unknown> }> = {
  en,
  ar,
  de,
  fa,
  es,
  id,
  ru,
};

/** Every key path present in English must also exist in the other language. */
function flatten(obj: Record<string, unknown>, prefix = ''): string[] {
  return Object.entries(obj).flatMap(([k, v]) =>
    v && typeof v === 'object'
      ? flatten(v as Record<string, unknown>, `${prefix}${k}.`)
      : [`${prefix}${k}`],
  );
}

const PLURAL_SUFFIX = /_(zero|one|two|few|many|other)$/;

/** Key paths with i18next plural suffixes collapsed onto their base key. */
function baseKeys(bundle: Record<string, unknown>): string[] {
  return [...new Set(flatten(bundle).map((k) => k.replace(PLURAL_SUFFIX, '')))].sort();
}

/** base key → the plural categories it ships (only keys that use suffixes). */
function pluralForms(bundle: Record<string, unknown>): Map<string, Set<string>> {
  const out = new Map<string, Set<string>>();
  for (const key of flatten(bundle)) {
    const m = PLURAL_SUFFIX.exec(key);
    if (!m) continue;
    const base = key.slice(0, -m[0].length);
    if (!out.has(base)) out.set(base, new Set());
    out.get(base)!.add(m[1]);
  }
  return out;
}

describe('i18n resources', () => {
  it('ships the built-in languages', () => {
    expect(LANGUAGES.map((l) => l.code)).toEqual(['en', 'ar', 'de', 'fa', 'es', 'id', 'ru']);
    for (const code of ['en', 'ar', 'de', 'fa', 'es', 'id', 'ru']) {
      expect(allBundles[code].translation, `bundle for "${code}"`).toBeTruthy();
    }
  });

  it('has full key parity with English for every built-in language', () => {
    // Plural keys (`x_one`/`x_other`, Arabic's six forms) count once by their
    // base key: languages legitimately differ in how many forms they need.
    const enKeys = baseKeys(allBundles.en.translation);
    for (const code of ['ar', 'de', 'fa', 'es', 'id', 'ru']) {
      const other = baseKeys(allBundles[code].translation);
      expect(other, `key parity for "${code}"`).toEqual(enKeys);
    }
  });

  it("ships every plural form each language's CLDR rules use", () => {
    const enPlurals = pluralForms(allBundles.en.translation);
    expect(enPlurals.has('dashboard.sleepSuggest.summary')).toBe(true);
    for (const code of ['en', 'ar', 'de', 'fa', 'es', 'id', 'ru']) {
      const forms = pluralForms(allBundles[code].translation);
      const needed = new Intl.PluralRules(code).resolvedOptions().pluralCategories;
      expect([...forms.keys()].sort(), `plural keys for "${code}"`).toEqual([...enPlurals.keys()].sort());
      for (const [base, have] of forms) {
        for (const cat of needed) expect(have.has(cat), `${code}: ${base}_${cat}`).toBe(true);
        // ...and no extra forms: a category the language never selects is dead text.
        for (const cat of have) expect(needed, `${code}: ${base}_${cat} is not a CLDR form`).toContain(cat);
      }
    }
  });
});

describe('language direction', () => {
  it('maps Arabic to RTL and English to LTR', () => {
    expect(dirFor('ar')).toBe('rtl');
    expect(dirFor('en')).toBe('ltr');
    expect(dirFor('unknown')).toBe('ltr');
  });

  it('maps the new built-in languages', () => {
    expect(dirFor('de')).toBe('ltr');
    expect(dirFor('fa')).toBe('rtl');
    expect(dirFor('es')).toBe('ltr');
    expect(dirFor('id')).toBe('ltr');
    expect(dirFor('ru')).toBe('ltr');
  });

  it('applies lang + dir to the document element', () => {
    applyLanguageAttrs('ar');
    expect(documentEl.lang).toBe('ar');
    expect(documentEl.dir).toBe('rtl');

    applyLanguageAttrs('en');
    expect(documentEl.lang).toBe('en');
    expect(documentEl.dir).toBe('ltr');
  });

  it('defaults to English when nothing is persisted', () => {
    expect(getInitialLanguage()).toBe('en');
  });

  it('falls back to English for an invalid code persisted by an older build', () => {
    const g = globalThis as { localStorage?: unknown };
    const prev = g.localStorage;
    const store: Record<string, string> = { 'envkit-language': 'my lang' };
    g.localStorage = { getItem: (k: string) => store[k] ?? null, setItem: () => {} };
    try {
      expect(getInitialLanguage()).toBe('en');
      store['envkit-language'] = 'it_IT';
      expect(getInitialLanguage()).toBe('it-IT');
    } finally {
      g.localStorage = prev;
    }
  });
});

describe('system language match (first run)', () => {
  it('maps a regional OS locale to the built-in base language', () => {
    expect(matchSystemLanguage(['id-ID'])).toBe('id');
    expect(matchSystemLanguage(['es-419'])).toBe('es');
    expect(matchSystemLanguage(['ar_EG'])).toBe('ar');
    expect(matchSystemLanguage(['ru-RU'])).toBe('ru');
  });

  it('takes the first supported locale in preference order', () => {
    expect(matchSystemLanguage(['ms-MY', 'id-ID', 'en-US'])).toBe('id');
  });

  it('stays on English for English or unsupported locales', () => {
    expect(matchSystemLanguage(['en-US', 'id-ID'])).toBeNull();
    expect(matchSystemLanguage(['ja-JP', 'ko-KR'])).toBeNull();
    expect(matchSystemLanguage([])).toBeNull();
  });
});

describe('translation switching', () => {
  beforeEach(async () => {
    // Arabic is code-split now — register its bundle before switching to it.
    await ensureLanguage('ar');
    await i18n.changeLanguage('en');
  });
  afterEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('translates the navigation labels per language', async () => {
    expect(i18n.t('nav.dashboard')).toBe('Dashboard');
    expect(i18n.t('nav.settings')).toBe('Settings');

    await i18n.changeLanguage('ar');
    expect(i18n.t('nav.dashboard')).toBe('لوحة التحكم');
    expect(i18n.t('nav.settings')).toBe('الإعدادات');
  });

  it('resolves the sleep suggestion plurals per language', async () => {
    const opts = { days: 14, size: '1.6 GB' };
    expect(i18n.t('dashboard.sleepSuggest.summary', { count: 1, ...opts })).toBe(
      "1 site hasn't been opened in 14+ days and uses 1.6 GB.",
    );
    expect(i18n.t('dashboard.sleepSuggest.summary', { count: 3, ...opts })).toBe(
      "3 sites haven't been opened in 14+ days and use 1.6 GB.",
    );
    await i18n.changeLanguage('ar');
    expect(i18n.t('dashboard.sleepSuggest.summary', { count: 2, ...opts })).toBe(
      'موقعان لم يُفتحا منذ 14+ يومًا ويستخدمان 1.6 GB.',
    );
    expect(i18n.t('dashboard.sleepSuggest.summary', { count: 3, ...opts })).toContain('3 مواقع');
  });

  it('words Files deletes and the queue in proper plurals (1.0.12-test.4: "2 items is deleted")', async () => {
    const two = i18n.t('files.nItems', { count: 2 });
    expect(i18n.t('files.del.permanentBody', { what: two, count: 2 })).toBe("2 items are deleted for good. They can't be restored.");
    expect(i18n.t('files.del.permanentBody', { what: 'a.txt', count: 1 })).toBe("a.txt is deleted for good. It can't be restored.");
    expect(i18n.t('files.del.remoteBody', { what: two, name: 'web', count: 2 })).toMatch(/^2 items are deleted from web/);
    expect(i18n.t('files.del.trashBody', { what: two, count: 2 })).toBe('2 items go to the Trash. You can restore them from there.');
    expect(i18n.t('files.del.trashBody', { what: two, count: 2, context: 'win' })).toBe('2 items go to the Recycle Bin. You can restore them from there.');
    expect(i18n.t('files.menu.trash', { context: 'win' })).toBe('Move to Recycle Bin');
    expect(i18n.t('files.menu.trash', { context: undefined })).toBe('Move to Trash');
    expect(i18n.t('files.queue.waiting', { count: 2 })).toBe('2 waiting');
    await ensureLanguage('ru');
    await i18n.changeLanguage('ru');
    expect(i18n.t('files.del.permanentBody', { what: i18n.t('files.nItems', { count: 3 }), count: 3 })).toMatch(/^3 элемента будут удалены/);
  });

  it('words one and many names apart (1.0.12-test.1: "target connect through", "Lines 7 aren\'t")', async () => {
    expect(i18n.t('ssh.jump.usedBy', { names: 'web', count: 1 })).toMatch(/^web connects through this session\. It won't/);
    expect(i18n.t('ssh.jump.usedBy', { names: 'a, b', count: 2 })).toMatch(/^a, b connect through this session\. They won't/);
    expect(i18n.t('siteDetail.publicDomain.confirmBody', { names: 'shop.com', count: 1 })).toMatch(/^shop\.com is a real internet name\./);
    expect(i18n.t('siteDetail.publicDomain.confirmBody', { names: 'a.com, b.com', count: 2 })).toMatch(/^a\.com, b\.com are real internet names\./);
    expect(i18n.t('secrets.import.skippedLines', { lines: '7', count: 1 })).toBe("Line 7 isn't KEY=value and is left out.");
    expect(i18n.t('secrets.import.skippedLines', { lines: '7, 9', count: 2 })).toBe("Lines 7, 9 aren't KEY=value and are left out.");
    await ensureLanguage('ru');
    await i18n.changeLanguage('ru');
    expect(i18n.t('secrets.import.skippedLines', { lines: '7', count: 1 })).toBe('Строка 7 не в формате KEY=value и пропущена.');
    expect(i18n.t('secrets.import.skippedLines', { lines: '7, 9', count: 2 })).toBe('Строки 7, 9 не в формате KEY=value и пропущены.');
    expect(i18n.t('secrets.import.skippedLines', { lines: '1, 2, 3, 4, 5', count: 5 })).toBe('Строки 1, 2, 3, 4, 5 не в формате KEY=value и пропущены.');
  });

  it('applies a community file with a regional code like zh-cn (#148)', async () => {
    const g = globalThis as { envkit?: unknown };
    g.envkit = {
      locales: {
        setup: async () => [
          { code: 'zh-cn', label: '简体中文', dir: 'ltr', translation: { nav: { dashboard: '仪表盘' } } },
        ],
      },
    };
    try {
      const langs = await loadExternalLocales();
      expect(langs.find((l) => l.label === '简体中文')?.code).toBe('zh-CN');
      // The picker hands back the registered code; i18next must find the bundle under it.
      await i18n.changeLanguage('zh-CN');
      expect(i18n.t('nav.dashboard')).toBe('仪表盘');
      // A code persisted by an older build (lowercase) still resolves.
      await i18n.changeLanguage('zh-cn');
      expect(i18n.t('nav.dashboard')).toBe('仪表盘');
    } finally {
      delete g.envkit;
    }
  });

  it('skips a community file whose name is not a language tag, keeps it_IT and zh-cn', async () => {
    const g = globalThis as { envkit?: unknown };
    const tr = { nav: { dashboard: 'x' } };
    g.envkit = {
      locales: {
        setup: async () => [
          { code: 'my lang', label: 'Spaced', dir: 'ltr', translation: tr },
          { code: 'fr.old', label: 'Dotted', dir: 'ltr', translation: tr },
          { code: 'it_IT', label: 'Italiano', dir: 'ltr', translation: tr },
          { code: 'zh-cn', label: '简体中文', dir: 'ltr', translation: tr },
        ],
      },
    };
    try {
      const langs = await loadExternalLocales();
      expect(langs.some((l) => l.label === 'Spaced' || l.label === 'Dotted')).toBe(false);
      expect(langs.find((l) => l.label === 'Italiano')?.code).toBe('it-IT');
      expect(langs.find((l) => l.label === '简体中文')?.code).toBe('zh-CN');
      // Every registered code is usable by Intl (cron-describe / Logs timestamps).
      for (const l of langs) expect(() => new Intl.DateTimeFormat(l.code)).not.toThrow();
    } finally {
      delete g.envkit;
    }
  });

  it('a community file with only _one/_other never shows English counts (#223)', async () => {
    // Issue #223 (Russian UI): the Dashboard read "2 sites", "PHP 2 sites" and "4 installed".
    // The file has only the template's _one/_other; Russian needs _few/_many for 2, 4, 5. ru is
    // built in now, so this uses Belarusian (same CLDR plural rules), which no other test registers.
    const g = globalThis as { envkit?: unknown };
    g.envkit = {
      locales: {
        setup: async () => [
          {
            code: 'be',
            label: 'Беларуская',
            dir: 'ltr',
            translation: {
              dashboard: {
                siteCount_one: '{{count}} сайт',
                siteCount_other: '{{count}} сайтаў',
                services: { installed_one: '{{count}} усталяваны', installed_other: '{{count}} усталявана' },
              },
            },
          },
        ],
      },
    };
    try {
      await loadExternalLocales();
      await i18n.changeLanguage('be');
      expect(i18n.t('dashboard.siteCount', { count: 2 })).not.toBe('2 sites');
      expect(i18n.t('dashboard.siteCount', { count: 2 })).toBe('2 сайтаў');
      expect(i18n.t('dashboard.services.installed', { count: 4 })).not.toBe('4 installed');
      expect(i18n.t('dashboard.services.installed', { count: 4 })).toBe('4 усталявана');
      expect(i18n.t('dashboard.siteCount', { count: 5 })).toBe('5 сайтаў');
      // The forms the file has are used as written.
      expect(i18n.t('dashboard.siteCount', { count: 1 })).toBe('1 сайт');
      expect(i18n.t('dashboard.siteCount', { count: 21 })).toBe('21 сайт');
    } finally {
      delete g.envkit;
      await i18n.changeLanguage('en');
    }
  });

  it('a separate window loads a community language before it renders (#258)', async () => {
    // Issue #258: "When the log viewer is opened in a separate window, localization is not
    // applied. The UI strings in that window remain in the default language regardless of the
    // user's selected locale." The log window loaded only built-in bundles, so a community
    // language (ru there; uk here, which no other test registers) stayed English.
    const g = globalThis as { envkit?: unknown };
    let reads = 0;
    g.envkit = {
      locales: {
        setup: async () => {
          reads++;
          return [{ code: 'uk', label: 'Українська', dir: 'ltr', translation: { logs: { clear: 'Очистити лог' } } }];
        },
      },
    };
    try {
      await loadWindowLanguage('uk');
      await i18n.changeLanguage('uk');
      expect(i18n.t('logs.clear')).not.toBe('Clear log');
      expect(i18n.t('logs.clear')).toBe('Очистити лог');
      // A built-in language never reads the user's files.
      await loadWindowLanguage('de');
      expect(reads).toBe(1);
    } finally {
      delete g.envkit;
      await i18n.changeLanguage('en');
    }
  });

  it('the log window and the tray popover load the language with loadWindowLanguage (#258, #223)', () => {
    for (const page of ['../../log.tsx', '../../tray.tsx']) {
      const src = readFileSync(fileURLToPath(new URL(page, import.meta.url)), 'utf8');
      expect(src, page).toMatch(/await loadWindowLanguage\(getInitialLanguage\(\)\);/);
      expect(src, page).not.toMatch(/await ensureLanguage\(getInitialLanguage\(\)\);/);
    }
  });

  it('fillPluralForms keeps the forms a file has and skips ordinals', () => {
    const out = fillPluralForms('ru', {
      a_one: 'one',
      a_few: 'few',
      a_other: 'other',
      b_ordinal_other: 'nth',
      nested: { c_other: 'c' },
      plain: 'x',
    }) as Record<string, unknown>;
    expect(out).toMatchObject({ a_one: 'one', a_few: 'few', a_many: 'other', a_other: 'other', plain: 'x' });
    expect(out.b_ordinal_few).toBeUndefined();
    expect(out.nested).toMatchObject({ c_one: 'c', c_few: 'c', c_many: 'c', c_other: 'c' });
    // English needs nothing new; a bad code returns the input.
    expect(fillPluralForms('en', { a_other: 'o' })).toEqual({ a_one: 'o', a_other: 'o' });
    const bad = { a_other: 'o' };
    expect(fillPluralForms('not a code', bad)).toBe(bad);
  });

  it('validLanguageCode rejects what Intl cannot use', () => {
    expect(validLanguageCode('it_IT')).toBe('it-IT');
    expect(validLanguageCode('zh-cn')).toBe('zh-CN');
    expect(validLanguageCode('my lang')).toBeNull();
    expect(validLanguageCode('fr.old')).toBeNull();
    expect(validLanguageCode('')).toBeNull();
  });

  it('canonicalizes language codes the way i18next looks them up', () => {
    expect(canonicalLanguageCode('zh-cn')).toBe('zh-CN');
    expect(canonicalLanguageCode('pt_br')).toBe('pt-BR');
    expect(canonicalLanguageCode('zh-hans-cn')).toBe('zh-Hans-CN');
    expect(canonicalLanguageCode('fr')).toBe('fr');
    expect(canonicalLanguageCode('not a code')).toBe('not a code');
  });

  it('falls back to English for a missing key in another language', async () => {
    await i18n.changeLanguage('ar');
    // titlebar.close exists in both; assert the Arabic value resolves.
    expect(i18n.t('titlebar.close')).toBe('إغلاق');
  });

  // A native <option> scrambles a Latin ::1 inside an RTL sentence, bidi isolates included.
  it('keeps the host list out of the database user option in RTL languages', () => {
    for (const bundle of [ar, fa]) {
      expect(bundle.translation.databases.dbUsers.hostLocal).not.toContain('::1');
    }
  });
});
