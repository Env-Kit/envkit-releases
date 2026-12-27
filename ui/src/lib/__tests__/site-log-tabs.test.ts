import { describe, expect, it } from 'vitest';
import { pickLogCategory, pickLogSource, siteLogCategories, siteRunsPhp } from '../site-log-tabs';

// What envkit.logs.list returns for one site, as kinds.
const PHP_SITE = ['site', 'site', 'php', 'laravel'];
const NEXT_SITE = ['site', 'site', 'php', 'dev'];

describe('siteRunsPhp', () => {
  it('is false for Node dev-server and proxy sites, true for PHP ones and unknown', () => {
    for (const f of ['nextjs', 'nuxtjs', 'vite', 'angular', 'node', 'proxy']) expect(siteRunsPhp(f)).toBe(false);
    for (const f of ['laravel', 'wordpress', 'generic', undefined]) expect(siteRunsPhp(f)).toBe(true);
  });
});

describe('siteLogCategories', () => {
  it('keeps a PHP site exactly as before: PHP-FPM tab, App Logs first', () => {
    const cats = siteLogCategories(PHP_SITE, { framework: 'laravel', combinable: true });
    expect(cats).toEqual(['appLogs', 'phpFpm', 'server', 'combined']);
    expect(pickLogCategory(cats, '')).toBe('appLogs');
  });

  it('a Next.js site has no PHP-FPM tab and opens on its dev server', () => {
    const cats = siteLogCategories(NEXT_SITE, { framework: 'nextjs', combinable: true });
    expect(cats).toEqual(['vite', 'server', 'combined']);
    expect(pickLogCategory(cats, '')).toBe('vite');
  });

  it('a proxy site opens on Server', () => {
    const cats = siteLogCategories(['site', 'site', 'php'], { framework: 'proxy', combinable: false });
    expect(cats).toEqual(['server']);
    expect(pickLogCategory(cats, '')).toBe('server');
  });

  it('leaves the PHP-FPM tab in while the framework is not known yet', () => {
    expect(siteLogCategories(NEXT_SITE, { combinable: false })).toContain('phpFpm');
  });
});

describe('pickLogCategory', () => {
  it('keeps the open tab while shown, otherwise falls back to the first', () => {
    expect(pickLogCategory(['vite', 'server'], 'server')).toBe('server');
    expect(pickLogCategory(['vite', 'server'], 'phpFpm')).toBe('vite');
    expect(pickLogCategory([], 'vite')).toBe('');
  });
});

describe('pickLogSource', () => {
  // envkit-releases#260: "After clearing logs of a laravel project, logs are showing in `Combined`
  // tab but not in `App Logs` tab". App Logs opened on Laravel Boost's empty browser.log, the
  // first id in the new app's sorted list, not on laravel.log.
  const APP_LOGS = [
    { id: 'laravel:my-shop-erp:browser.log', label: 'my-shop-erp.test browser.log', size: 0, mtime: 2_000 },
    { id: 'laravel:my-shop-erp:latest:laravel', label: 'my-shop-erp.test laravel.log (newest file)', logical: true, size: 9_000, mtime: 1_000 },
    { id: 'laravel:my-shop-erp:laravel.log', label: 'my-shop-erp.test laravel.log', size: 9_000, mtime: 1_000 },
  ];

  it('opens App Logs on the newest-file source, not the first id', () => {
    expect(pickLogSource(APP_LOGS, '')).toBe('laravel:my-shop-erp:latest:laravel');
  });

  it('keeps the source the user picked while it is listed', () => {
    expect(pickLogSource(APP_LOGS, 'laravel:my-shop-erp:browser.log')).toBe('laravel:my-shop-erp:browser.log');
  });

  it('without a newest-file source, opens the most recently written file', () => {
    const files = APP_LOGS.filter((s) => !s.logical).map((s) => ({ ...s, mtime: s.id.endsWith('laravel.log') ? 3_000 : 2_000 }));
    expect(pickLogSource(files, 'gone')).toBe('laravel:my-shop-erp:laravel.log');
    expect(pickLogSource([], 'gone')).toBe('');
  });
});
