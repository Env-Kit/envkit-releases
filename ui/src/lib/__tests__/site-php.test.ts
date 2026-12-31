import { describe, expect, it } from 'vitest';
import type { TFunction } from 'i18next';
import { phpFileDiffers, phpFileNotice, runningPhp, sitePhpLabel, sitePhpOptions, sitesOnPhp, wizardPhp } from '../site-php';

const t = ((key: string, o?: { version?: string }) => (o?.version ? `${key} ${o.version}` : key)) as unknown as TFunction;

describe('the PHP version of a site', () => {
  const missing = { php_version: '8.4.28', php_missing: true };

  it('says that the version it is set to is not installed', () => {
    expect(sitePhpLabel(missing, t)).toBe('PHP 8.4.28 · serviceDetail.suffixMissing');
    expect(sitePhpOptions(missing, ['8.5.13'], t).map((o) => o.value)).toEqual(['', '8.4.28', '8.5.13']);
    expect(runningPhp(missing, '8.5.13')).toBe('8.5.13');
  });

  it('adds nothing for an installed version or none', () => {
    expect(sitePhpLabel({ php_version: '8.4.28' }, t)).toBe('PHP 8.4.28');
    expect(sitePhpLabel({}, t)).toBe('siteDetail.phpDefault');
    expect(sitePhpOptions({ php_version: '8.4.28' }, ['8.5.13', '8.4.28'], t).map((o) => o.value)).toEqual(['', '8.5.13', '8.4.28']);
    expect(runningPhp({ php_version: '8.4.28' }, '8.5.13')).toBe('8.4.28');
  });
});

// The same list as engine_site_php_tests.rs `the_sites_of_a_php_pool`.
it('counts the sites a PHP version serves, not the Node ones', () => {
  const sites = [
    { name: 'lara', framework: 'laravel' },
    { name: 'plain', framework: 'generic', php_version: '8.5.1' },
    { name: 'gone', framework: 'generic', php_version: '7.4.33', php_missing: true },
    { name: 'old', framework: 'wordpress', php_version: '8.3.20' },
    { name: 'nodeapp', framework: 'node' },
    { name: 'nodepin', framework: 'nextjs', php_version: '8.3.20' },
    { name: 'app', framework: 'proxy', proxy_port: 3000 },
    { name: 'off', framework: 'laravel', enabled: false },
  ];
  expect(sitesOnPhp(sites, '8.5.1', true).map((s) => s.name)).toEqual(['lara', 'plain', 'gone']);
  expect(sitesOnPhp(sites, '8.3.20', false).map((s) => s.name)).toEqual(['old']);
});

describe("a site's .php-version", () => {
  const said = ((key: string, o?: object) => `${key} ${JSON.stringify(o)}`) as unknown as TFunction;
  const other = { asks: '8.4', version: '8.4.28', runs: '8.5.13', same: false };

  it('is mentioned only where the site runs something else', () => {
    expect(phpFileDiffers(null, said)).toBeNull();
    expect(phpFileDiffers({ ...other, runs: '8.4.28', same: true }, said)).toBeNull();
    expect(phpFileDiffers(other, said)).toBe('siteDetail.phpFile.asks {"asks":"8.4","runs":"8.5.13"}');
    expect(phpFileDiffers({ ...other, version: null }, said)).toBe('siteDetail.phpFile.asksMissing {"asks":"8.4","runs":"8.5.13"}');
  });

  it('wins over the version the wizard filled in, not over the one the user chose', () => {
    const followed = { ...other, runs: '8.4.28', same: true };
    expect(wizardPhp('8.4.30', false, followed)).toBeNull();
    expect(wizardPhp('8.4.30', true, followed)).toBe('8.4.30');
    expect(wizardPhp('8.4.30', false, other)).toBe('8.4.30');
    expect(wizardPhp('8.4.30', false, null)).toBe('8.4.30');
    expect(wizardPhp(undefined, true, null)).toBeNull();
  });

  it('is named when a site was added with it', () => {
    expect(phpFileNotice({ ...other, runs: '8.4.28', same: true }, 'shop', said)).toBe('siteDetail.phpFile.used {"site":"shop","version":"8.4.28"}');
    expect(phpFileNotice(other, 'shop', said)).toBe(phpFileDiffers(other, said));
    expect(phpFileNotice(null, 'shop', said)).toBeNull();
  });
});
