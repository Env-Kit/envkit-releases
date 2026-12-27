import { afterEach, describe, expect, it, vi } from 'vitest';
import { createInstance, type Resource } from 'i18next';
import { localeLoaders, resources } from '../locales';
import { isolateDotNames, ltr, ltrList } from '../bidi';
import { warningText, warningTone } from '../toast';

const dir = (d: string) => vi.stubGlobal('document', { documentElement: { dir: d } });
afterEach(() => void vi.unstubAllGlobals());

describe('file names in right-to-left text', () => {
  it('keeps a leading dot at the start of the name', () => {
    dir('rtl');
    expect(ltr('.env')).toBe('\u2066.env\u2069');
    expect(ltrList(['vendor', '.git'])).toBe('\u2066vendor\u2069, \u2066.git\u2069');
  });

  it('adds nothing in left-to-right text, so a copied path is clean', () => {
    dir('ltr');
    expect(ltrList(['vendor', '.git'])).toBe('vendor, .git');
    vi.unstubAllGlobals();
    expect(ltr('.env')).toBe('.env');
  });
});

describe('dot-names written in a translation', () => {
  it('are isolated once in right-to-left text', () => {
    dir('rtl');
    expect(isolateDotNames('اضبط ملف .env الخاص')).toBe('اضبط ملف \u2066.env\u2069 الخاص');
    expect(isolateDotNames('node_modules و.git و\u2066.env\u2069')).toBe('node_modules و\u2066.git\u2069 و\u2066.env\u2069');
    expect(isolateDotNames('النطاقات (*.app.test) و*.test')).toBe('النطاقات (\u2066*.app.test\u2069) و\u2066*.test\u2069');
    expect(isolateDotNames('تحويل http:// إلى https:// في')).toBe('تحويل \u2066http://\u2069 إلى \u2066https://\u2069 في');
    expect(isolateDotNames('مخرجات dump()/dd() أو ?XDEBUG_TRIGGER=1.')).toBe('مخرجات \u2066dump()/dd()\u2069 أو \u2066?XDEBUG_TRIGGER=1\u2069.');
    expect(isolateDotNames('افتح http://127.0.0.1/. أو <u>https://*.test</u>')).toBe('افتح \u2066http://127.0.0.1/\u2069. أو <u>\u2066https://*.test\u2069</u>');
    expect(isolateDotNames('(.idea/workspace.xml)')).toBe('(\u2066.idea/workspace.xml\u2069)');
    expect(isolateDotNames('المجلدات vendor/ وstorage/.')).toBe('المجلدات \u2066vendor/\u2069 و\u2066storage/\u2069.');
    expect(isolateDotNames('نسخ _id. وخيار --watch في (@nestjs/schedule)')).toBe('نسخ \u2066_id\u2069. وخيار \u2066--watch\u2069 في (\u2066@nestjs/schedule\u2069)');
    for (const same of ['شغّل git push --force', '<code>--allow-*</code>', 'client_id']) expect(isolateDotNames(same)).toBe(same);
    for (const same of ['shop.test', 'C:\\s\\.env', 'انتظر... ثم', 'تم. EnvKit', 'v1.0']) expect(isolateDotNames(same)).toBe(same);
  });

  it('are left alone in left-to-right text', () => {
    dir('ltr');
    expect(isolateDotNames('Edit .env')).toBe('Edit .env');
  });
});

describe('the restore note about what the backup never had', () => {
  const note = {
    message: "The backup never had these, so the restored site doesn't either: .env, vendor. They are in the site's previous folder, C:\\s\\shop.pre-restore-1.",
    key: 'siteDetail.backups.neverInBackup',
    params: { list: ['.env', 'vendor'], path: 'C:\\s\\shop.pre-restore-1' },
  };
  const t = async (lng: string) => {
    const i = createInstance();
    const ar = lng === 'ar' ? { ar: (await localeLoaders.ar!()).default } : {};
    await i.init({ lng, fallbackLng: 'en', resources: { ...resources, ...ar } as Resource, interpolation: { escapeValue: false } });
    return i.t.bind(i) as never;
  };

  it('is said in the window’s language, with the names readable', async () => {
    dir('rtl');
    const text = warningText(note, await t('ar'));
    expect(text).toMatch(/[\u0600-\u06ff]/);
    expect(text).not.toContain('never had these');
    expect(text).toContain('\u2066.env\u2069, \u2066vendor\u2069');
    expect(text).toContain('\u2066C:\\s\\shop.pre-restore-1\u2069');
  });

  it('counts the names it leaves out', async () => {
    dir('ltr');
    const more = { ...note, key: 'siteDetail.backups.neverInBackupMore', params: { ...note.params, more: 7 } };
    expect(warningText(more, await t('en'))).toBe(
      "The backup never had these, so the restored site doesn't either: .env, vendor and 7 more. They are in the site's previous folder, C:\\s\\shop.pre-restore-1.",
    );
    expect(warningText(note, await t('en'))).toBe(note.message);
  });

  it('shows a warning without a key as it came', async () => {
    expect(warningText({ message: 'plain' }, await t('ar'))).toBe('plain');
    expect(warningText({}, await t('ar'))).toBeNull();
  });

  it('is a warning unless the engine calls it news', () => {
    expect(warningTone({ message: 'plain' })).toBe('warn');
    expect(warningTone({ message: 'shop now uses the folder shop-v2.', tone: 'info' })).toBe('info');
    expect(warningTone({ message: 'plain', tone: 'err' })).toBe('warn');
  });
});
