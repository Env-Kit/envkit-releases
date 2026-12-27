import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeAll, describe, expect, it, vi } from 'vitest';
import type { ShareCheck } from '@shared/ipc';
import { buildLogEnd, filesReady, needsBuild, refusedCommand, savedAllow, shownWarnings } from '@/lib/share-visitors';

vi.mock('@/lib/envkit', () => ({ envkit: { share: {} } }));
vi.mock('@/lib/toast', () => ({ toast: { success: vi.fn(), error: vi.fn() }, useToast: () => vi.fn() }));
(globalThis as unknown as { document: unknown }).document = { documentElement: {} };
(globalThis as unknown as { window: unknown }).window = { envkit: {}, addEventListener: () => {}, removeEventListener: () => {} };

let mod: typeof import('../ShareVisitors');

beforeAll(async () => {
  const { default: i18n } = await import('@/lib/i18n');
  await i18n.changeLanguage('en');
  mod = await import('../ShareVisitors');
});

const check: ShareCheck = {
  tools: [
    { id: 'dusk', label: 'Laravel Dusk', path: '/_dusk', found: false, allowed: false },
    { id: 'telescope', label: 'Telescope', path: '/telescope', found: true, allowed: false },
  ],
  vite: { running: true, builtAt: Date.UTC(2026, 11, 20, 9), buildCommand: 'npm run build' },
  warnings: ['config_cached_debug'],
};
const noBuild = { running: true, builtAt: null, buildCommand: 'npm run build' };
const noop = () => {};
const tools = (c: ShareCheck, allow: string[], open = true) =>
  renderToStaticMarkup(createElement(mod.VisitorTools, { check: c, allow, onChange: noop, open, onToggle: noop }));
const vite = (v: ShareCheck['vite'], more = {}) =>
  renderToStaticMarkup(createElement(mod.ViteNotice, { vite: v, allowed: false, busy: false, onBuild: noop, onDevServer: noop, onCancel: noop, ...more }));
const warnings = (ids: string[], files?: Record<string, string>) => renderToStaticMarkup(createElement(mod.ShareWarnings, { ids, files, onClearConfig: noop }));
const live = (ids: string[], more: object = {}) =>
  renderToStaticMarkup(createElement(mod.LiveVisitors, { check: { ...check, warnings: ids }, failed: false, extras: [], warnings: [], locked: false, onRecheck: noop, onClearConfig: noop, clearing: false, ...more }));
const CALM = 'Developer tools, database dumps and backup files are hidden from visitors';

describe('what visitors can open', () => {
  it('lists found tools first, all off', () => {
    const html = tools({ ...check, warnings: [] }, []);
    expect(html.indexOf('Telescope')).toBeLessThan(html.indexOf('Also hidden, not found in this project'));
    expect(html.indexOf('Also hidden, not found in this project')).toBeLessThan(html.indexOf('Laravel Dusk'));
    expect(html).not.toContain('checked=""');
    expect(html).toContain('aria-expanded="true"');
    expect(html).toContain('Developer tools, database dumps and backup files are hidden from visitors');
  });

  it('says what is open while the row is closed', () => {
    const html = tools(check, ['telescope', 'debug'], false);
    expect(html).toContain('aria-expanded="false"');
    expect(html).toContain('Visitors can open: Telescope and full error pages');
  });

  it('keeps what was opened before in sight, so it can be closed again', () => {
    const later = { ...check, vite: null, warnings: ['errors_visible'] };
    expect(tools(later, [])).not.toMatch(/Show full error pages|Vite/);
    const html = tools(later, ['debug', 'vite']);
    expect(html.match(/checked=""/g)).toHaveLength(2);
    expect(html).toContain('Show full error pages');
  });

  it('says what a ticked Dusk hands out', () => {
    expect(tools(check, [])).not.toContain('sign in as any user');
    expect(tools(check, ['dusk'])).toContain('Anyone with the link can sign in as any user.');
  });

  it('never claims a site is closed when a tool cannot be hidden', () => {
    expect(tools({ ...check, warnings: ['tool_path'] }, [])).not.toContain(CALM);
  });

  it('is not calm next to a warning that says otherwise', () => {
    for (const id of ['config_cached_debug', 'process_debug', 'errors_visible', 'custom_config', 'dev_server', 'project_unreadable', 'tool_path', 'address_rule', 'address_rule_extra', 'brand_new']) {
      for (const html of [tools({ ...check, warnings: [id] }, []), live([id])]) {
        expect(html, id).not.toContain(CALM);
        expect(html, id).toContain('text-warning');
      }
    }
    for (const html of [tools({ ...check, warnings: ['symfony_cache'] }, []), live(['symfony_cache'])]) {
      expect(html).toContain(CALM);
      expect(html).not.toContain('text-warning');
    }
    // Shown on purpose: the row says so itself.
    expect(live(['errors_visible'], { extras: ['debug'] })).toContain('Visitors can open now');
  });

  it('claims nothing about a project it could not check', () => {
    const html = renderToStaticMarkup(createElement(mod.VisitorsPending, { failed: true, onRetry: noop }));
    expect(html).toContain('couldn’t check this project in time');
    expect(html).not.toMatch(/stay hidden|tools are hidden/);
    expect(html).toContain('text-warning');
    expect(renderToStaticMarkup(createElement(mod.VisitorsPending, { failed: false, onRetry: noop }))).not.toContain('text-warning');
  });

  it('names the file whose rule lets visitors in', () => {
    const text = (id: string, files?: Record<string, string>) => warnings([id], files).replace(/<[^>]*>/g, '');
    expect(text('address_rule', { address_rule: 'admin/.htaccess' })).toContain('admin/.htaccess');
    expect(text('address_rule')).toContain('.htaccess');
    expect(text('address_rule_extra')).toContain('Extra nginx directives');
    expect(text('folder_password', { folder_password: 'office/.htaccess' })).toContain('office/.htaccess');
    for (const id of ['address_rule', 'address_rule_extra', 'folder_password']) expect(text(id), id).not.toMatch(/siteDetail|\{\{|no text for/);
  });

  it('speaks of a folder login only while the share asks for one itself', () => {
    const c = { ...check, warnings: ['folder_password'] };
    expect(tools(c, [])).toContain(CALM);
    expect(live(['folder_password'])).toContain(CALM);
    expect(live(['folder_password'], { locked: true })).toContain('.htaccess');
  });

  it('says which build visitors see, or offers the ways on', () => {
    expect(vite(check.vite)).toContain('2026');
    const html = vite(noBuild);
    for (const text of ['Build the assets first', 'npm run build', 'Build and share', 'Share the dev server instead', 'Cancel']) expect(html).toContain(text);
    expect(vite({ ...noBuild, buildCommand: null })).not.toContain('Build and share');
    expect(vite(null)).toBe('');
    expect(vite(noBuild, { allowed: true })).toBe('');
  });

  it('knows when a share stopped by a missing build can go on', () => {
    expect(refusedCommand('The share was stopped. Vite is running, but its files are not public. Build them first: pnpm run build')).toBe('pnpm run build');
    expect(filesReady(null)).toBe(false);
    expect(filesReady({ ...check, vite: noBuild })).toBe(false);
    expect(filesReady(check)).toBe(true);
    expect(filesReady({ ...check, vite: null })).toBe(true);
    expect(filesReady({ ...check, vite: null, warnings: ['project_unreadable'] })).toBe(false);
  });

  it('says that names may be left on the domain, and why', async () => {
    const { OwnDomainListError } = await import('@/components/OwnDomainListError');
    const html = renderToStaticMarkup(createElement(OwnDomainListError, { error: 'own-domain.json: expected value' }));
    expect(html).toContain('a tunnel or DNS record may still be in your Cloudflare account.');
    expect(html).toContain('own-domain.json: expected value');
  });

  it('says why a build failed', () => {
    const html = vite(noBuild, { failure: { text: 'exit 1', output: 'vite: not found' } });
    expect(html).toContain('role="alert"');
    expect(html).toContain('The build failed. Nothing was shared.');
    expect(html).toContain('vite: not found');
  });

  it('names every warning, and an id it does not know', () => {
    const all = ['config_cached_debug', 'process_debug', 'errors_visible', 'symfony_cache', 'custom_config', 'dev_server', 'project_unreadable', 'tool_path'];
    const text = (id: string) => warnings([id]).replace(/<[^>]*>/g, '');
    for (const id of all) {
      expect(text(id).length, id).toBeGreaterThan(40);
      expect(text(id), id).not.toMatch(/siteDetail|\{\{/);
    }
    expect(text('brand_new')).toContain('brand_new');
    expect(warnings(['config_cached_debug'])).toContain('Clear the config cache');
    expect(warnings([])).toBe('');
  });
});

describe('share.check, read for the dialog', () => {
  it('asks for a build only when visitors would miss it', () => {
    const c = { ...check, vite: noBuild };
    expect(needsBuild(c, [])).toBe(true);
    expect(needsBuild(c, ['vite'])).toBe(false);
    expect(needsBuild(check, [])).toBe(false);
    expect(needsBuild({ ...c, warnings: ['dev_server'] }, [])).toBe(false);
    expect(needsBuild(null, [])).toBe(false);
  });

  it('keeps the tools opened before and drops warnings about pages shown on purpose', () => {
    expect(savedAllow({ ...check, tools: check.tools.map((x) => ({ ...x, allowed: x.found })) })).toEqual(['telescope']);
    expect(savedAllow(null)).toEqual([]);
    expect(savedAllow({ ...check, debugAllowed: true, viteAllowed: false })).toEqual(['debug']);
    expect(needsBuild({ ...check, vite: noBuild, viteAllowed: true }, savedAllow({ ...check, viteAllowed: true }))).toBe(false);
    expect(shownWarnings(['errors_visible', 'dev_server', 'dev_server'], ['debug'])).toEqual(['dev_server']);
    expect(shownWarnings(['errors_visible'], [])).toEqual(['errors_visible']);
    expect(shownWarnings(['folder_password', 'address_rule'], [])).toEqual(['address_rule']);
    expect(shownWarnings(['folder_password'], [], true)).toEqual(['folder_password']);
  });

  it('reads the command of a refused start and the end of the last build', () => {
    expect(refusedCommand('Vite is running, but its files are not public. Build them first: npm run build')).toBe('npm run build');
    expect(refusedCommand('something else')).toBeNull();
    expect(buildLogEnd(['--- build (1): a ---', 'old', '--- build (2): a ---', '\u001b[31mbad\u001b[0m', ''])).toBe('bad');
  });
});

describe('the link of a running share', () => {
  it('has a QR code of exactly that link, and never of the login', async () => {
    const { ShareLink } = await import('../ShareLink');
    const link = (locked: boolean) => renderToStaticMarkup(createElement(ShareLink, { url: 'https://x.trycloudflare.com', locked }));
    const html = link(false);
    expect(html).toContain('role="img"');
    expect(html).toContain('aria-label="Scan to open on a phone"');
    expect(html).toContain('data-qr="https://x.trycloudflare.com"');
    expect(html).not.toContain('asks for the username');
    expect(link(true)).toContain('asks for the username');
  });
});
