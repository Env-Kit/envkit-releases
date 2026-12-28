import i18n from 'i18next';
import { afterEach, expect, it, vi } from 'vitest';
import { prettifyError } from '../pretty-error';
import { localeLoaders, resources } from '../locales';

/** What the engine says (db_server.rs, db_snapshots.rs, atomic.rs, project_config.rs, site_php.rs, installer.rs), and what the window must keep of it. */
const REFUSALS: [key: string, said: string, keeps: string[]][] = [
  ['ux.error.snapshotFailed', 'The snapshot failed, so nothing was dropped: mariadb-dump.exe: Got error: 1356: "View \'shop.v\' references invalid table(s)" when using LOCK TABLES', ["View 'shop.v' references invalid table(s)"]],
  ['ux.error.snapshotFailed', 'The snapshot failed, so nothing was dropped: D:\\x: Access is denied. (os error 5)', ['Access is denied']],
  ['ux.error.snapshotCutOff', 'Snapshot 20261224-101500 of "shop" can\'t be restored: the dump ends before the database does (its last line is missing). Nothing was changed. What it has can still be imported from C:\\x\\20261224-101500.sql', ['shop', 'C:\\x\\20261224-101500.sql']],
  ['ux.error.restoreLeftEmpty', 'Failed to restore "shop" from 20261224-101500: ERROR 1064 (42000) at line 3: You have an error\nnear \'x\'\nat line 1 The database was emptied for the restore and no copy of it was kept, so it is now empty or incomplete.', ['shop', 'ERROR 1064 (42000) at line 3']],
  ['ux.error.dbVersionNotSetUp', 'MySQL 9.9 is not set up in EnvKit.', ['MySQL 9.9']],
  ['ux.error.savedAsUtf16', 'C:\\data\\php.ini: it is saved as UTF-16, so EnvKit left it alone. Save it as UTF-8 in your editor', ['C:\\data\\php.ini', 'UTF-8']],
  ['ux.error.writeDenied', "Couldn't write C:\\sites\\my shop\\envkit.json: Access is denied. (os error 5)", ['C:\\sites\\my shop\\envkit.json']],
  ['ux.error.writeDenied', "Couldn't write /home/me/shop/envkit.json: Permission denied (os error 13)", ['/home/me/shop/envkit.json']],
  ['ux.error.phpVersionMissing', 'PHP 8.2.30 is not installed, and shop is set to it. Install it from Services → PHP, or pick another PHP version for the site.', ['PHP 8.2.30', 'shop']],
  ['ux.error.uninstallDataBeside', "Couldn't uninstall mysql 8.4.3: its databases are in C:\\m\\data, next to the program files, so EnvKit won't delete them. Uninstall without deleting the data instead. Nothing was removed.", ['MySQL 8.4.3', 'C:\\m\\data']],
  ['ux.error.uninstallDataBeside', "Couldn't uninstall mysql 11.4.2: its data folder C:\\m\\data is not a plain folder inside the version's folder, so EnvKit won't delete it. Uninstall without deleting the data instead. Nothing was removed.", ['MariaDB 11.4.2', 'C:\\m\\data']],
  ['ux.error.uninstallInUse', "Couldn't uninstall mysql 8.4.3: the data folder C:\\m\\data could not be moved aside (Access is denied. (os error 5)). Stop the server and close anything using its files, then try again. Nothing was removed.", ['MySQL 8.4.3', 'C:\\m\\data', 'Access is denied. (os error 5)']],
  ['ux.error.uninstallUnreadable', "Couldn't uninstall postgres 17.2: C:\\p can't be read (Access is denied. (os error 5)), so databases in there could be lost. Nothing was removed.", ['PostgreSQL 17.2', 'C:\\p']],
  ['ux.error.uninstallUnreadable', "Couldn't uninstall mysql 8.4.3: its data folder C:\\m\\data can't be read (gone). Nothing was removed.", ['MySQL 8.4.3', 'C:\\m\\data']],
  ['ux.error.buildFailed', 'Build failed for "shop" (exit 1). The build log says why: C:\\d\\logs\\sites\\shop\\build.log', ['shop', '1', 'C:\\d\\logs\\sites\\shop\\build.log']],
];

const LANGUAGES = ['en', ...Object.keys(localeLoaders)];

afterEach(async () => {
  vi.unstubAllGlobals();
  await i18n.changeLanguage('en');
});

it.each(LANGUAGES)('%s: a refusal of the engine is said in the language of the window', async (lng) => {
  if (!i18n.isInitialized) await i18n.init({ resources, lng: 'en', fallbackLng: false, interpolation: { escapeValue: false } });
  if (localeLoaders[lng]) i18n.addResourceBundle(lng, 'translation', (await localeLoaders[lng]()).default.translation);
  await i18n.changeLanguage(lng);
  for (const [key, said, keeps] of REFUSALS) {
    const shown = prettifyError(new Error(said));
    const template = i18n.getResource(lng, 'translation', key) as string | undefined;
    expect(template, `${lng}: ${key}`).toBeTruthy();
    // The words around the first value are the translation's own.
    const start = template!.split('{{')[0];
    expect(shown.startsWith(start) && !shown.includes('{{'), `${key}: ${shown}`).toBe(true);
    for (const k of keeps) expect(shown, key).toContain(k);
    if (lng !== 'en') expect(shown, key).not.toMatch(/Nothing was|is not set up|is set to it|so EnvKit|was emptied|Build failed for/);
  }
});

it.each(['ar', 'fa'])('%s: the path of a refused write keeps its order in right-to-left text', async (lng) => {
  if (!i18n.isInitialized) await i18n.init({ resources, lng: 'en', fallbackLng: false, interpolation: { escapeValue: false } });
  i18n.addResourceBundle(lng, 'translation', (await localeLoaders[lng]()).default.translation);
  await i18n.changeLanguage(lng);
  vi.stubGlobal('document', { documentElement: { dir: 'rtl' } });
  const file = '/home/me/shop/envkit.json';
  expect(prettifyError(new Error(`Couldn't write ${file}: Permission denied (os error 13)`))).toContain(`\u2066${file}\u2069`);
});
