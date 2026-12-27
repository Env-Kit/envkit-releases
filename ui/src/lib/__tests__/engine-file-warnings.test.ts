import { afterAll, describe, expect, it } from 'vitest';
import i18n, { ensureLanguage } from '../i18n';
import { tEngine } from '../engine-i18n';

// The engine's own words (rust side_files.rs and atomic.rs).
const UTF16 = 'it is saved as UTF-16, so EnvKit left it alone. Save it as UTF-8 in your editor';
const INI = 'C:\\ProgramData\\envkit\\conf\\php-8.3.12\\php.ini';
const WARNINGS: [string, string[]][] = [
  [`PHP 8.3.12 won't start until EnvKit can use its php.ini. The other services, sites and PHP versions go on. ${INI}: ${UTF16}`, ['PHP 8.3.12', INI]],
  [`EnvKit couldn't update phpMyAdmin's settings, so they stay as they are. Everything else goes on. ${INI}: ${UTF16}`, [INI]],
  [`The php.ini in this PHP's own folder was left as it is, so php.exe there may use other settings than your sites. ${INI}: ${UTF16}`, [INI]],
  [`${INI} was damaged, so EnvKit went on without what was in it. The damaged file is kept: ${INI}.corrupt-17`, [INI, `${INI}.corrupt-17`]],
];

describe('warnings about one file', () => {
  afterAll(() => i18n.changeLanguage('en'));

  it('reads as the engine wrote it in English', async () => {
    await i18n.changeLanguage('en');
    for (const [text] of WARNINGS) expect(tEngine(text)).toBe(text);
  });

  it.each(['ar', 'de', 'es', 'fa', 'id', 'ru'])('is translated to %s, with the path in it', async (lang) => {
    await ensureLanguage(lang);
    await i18n.changeLanguage(lang);
    for (const [text, kept] of WARNINGS) {
      const shown = tEngine(text);
      expect(shown).not.toMatch(/EnvKit (left|went)|goes? on\.|left as it is/);
      for (const part of kept) expect(shown).toContain(part);
    }
    // A failed start says only the path and the reason.
    expect(tEngine(`${INI}: ${UTF16}`)).toBe(`${INI}: ${i18n.t('engine.warn.utf16')}`);
  });

  it('leaves other text alone', () => {
    expect(tEngine('nginx: [emerg] something')).toBe('nginx: [emerg] something');
  });
});
