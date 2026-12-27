import { describe, expect, it } from 'vitest';
import {
  offersWordPressSetup,
  readWordPressAdminForm,
  wordPressOutcomeToast,
} from '../blueprint-setup';

describe('offersWordPressSetup', () => {
  const wp = { kind: 'wordpress' as const, createDatabase: true };

  it('offers the fields for a WordPress blueprint that creates a DB and ships no dump', () => {
    expect(offersWordPressSetup(wp, { hasSqlDump: false })).toBe(true);
  });

  it('hides them when a dump exists or the inspect is unknown', () => {
    expect(offersWordPressSetup(wp, { hasSqlDump: true })).toBe(false);
    expect(offersWordPressSetup(wp, null)).toBe(false);
    expect(offersWordPressSetup(wp, undefined)).toBe(false);
  });

  it('hides them for other kinds, without a DB, or without a blueprint', () => {
    expect(offersWordPressSetup({ ...wp, kind: 'laravel' }, { hasSqlDump: false })).toBe(false);
    expect(offersWordPressSetup({ ...wp, createDatabase: false }, { hasSqlDump: false })).toBe(false);
    expect(offersWordPressSetup(undefined, { hasSqlDump: false })).toBe(false);
  });
});

describe('readWordPressAdminForm', () => {
  it('reads the four fields and trims all but the password', () => {
    const data = new FormData();
    data.set('title', '  My Blog ');
    data.set('adminUser', ' admin ');
    data.set('adminPassword', ' s3cret pass ');
    data.set('adminEmail', ' me@example.com ');
    expect(readWordPressAdminForm(data)).toEqual({
      title: 'My Blog',
      user: 'admin',
      password: ' s3cret pass ',
      email: 'me@example.com',
    });
  });

  it('returns empty strings for missing fields', () => {
    expect(readWordPressAdminForm(new FormData())).toEqual({
      title: '',
      user: '',
      password: '',
      email: '',
    });
  });
});

describe('wordPressOutcomeToast', () => {
  const urls = {
    adminUrl: 'https://blog.test/wp-admin/',
    installUrl: 'https://blog.test/wp-admin/install.php',
  };

  it('points a finished install at the dashboard', () => {
    expect(wordPressOutcomeToast({ ...urls, outcome: 'installed' })).toEqual({
      tone: 'success',
      key: 'sites.wpReady',
      url: urls.adminUrl,
    });
    expect(wordPressOutcomeToast({ ...urls, outcome: 'already-installed' }).url).toBe(urls.adminUrl);
  });

  it('points an unfinished install at the setup wizard', () => {
    expect(wordPressOutcomeToast({ ...urls, outcome: 'install-failed' })).toEqual({
      tone: 'error',
      key: 'sites.wpInstallFailedHint',
      url: urls.installUrl,
    });
    expect(wordPressOutcomeToast({ ...urls, outcome: 'wizard' })).toEqual({
      tone: 'success',
      key: 'sites.wpWizard',
      url: urls.installUrl,
    });
  });
});
