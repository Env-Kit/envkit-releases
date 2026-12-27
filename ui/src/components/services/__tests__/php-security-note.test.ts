import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeAll, describe, expect, it } from 'vitest';
import type { PhpSecurityData } from '@shared/php-security';

(globalThis as unknown as { document: unknown }).document = { documentElement: {} };
(globalThis as unknown as { window: unknown }).window = { envkit: {} };

let mod: typeof import('../PhpSecurityNote');
let t: (k: string, o?: Record<string, unknown>) => string;

beforeAll(async () => {
  const { default: i18n } = await import('@/lib/i18n');
  await i18n.changeLanguage('en');
  t = i18n.t.bind(i18n) as typeof t;
  mod = await import('../PhpSecurityNote');
});

const data: PhpSecurityData = {
  generatedAt: '2026-10-23',
  branches: {
    '8.4': { securityEnd: '2028-12-31', latest: '8.4.27' },
    '7.4': { securityEnd: '2022-11-28', latest: '7.4.33' },
  },
  cves: [
    ['CVE-2026-91768', '8.4.25', 'IPv6 ACL bypass in FastCGI listen.allowed_clients'],
    ['CVE-2025-14181', '8.4.23', 'Integer overflow to buffer overflow in SOAP HTTP parsing'],
  ],
};
const now = new Date('2026-10-23');
const render = (version: string, catalog: string[] = []) =>
  renderToStaticMarkup(createElement(mod.PhpSecurityNote, { version, catalog, data, now }));

// #153: show which installed PHP versions are insecure, with their CVEs.
describe('PhpSecurityNote', () => {
  it('lists the CVEs and says the fix is not offered yet', () => {
    const html = render('8.4.22', ['8.4.21', '8.4.22']);
    expect(html).toContain('2 known vulnerabilities (CVEs) were fixed in later PHP 8.4 releases (latest: 8.4.27).');
    expect(html).toContain('CVE-2026-91768');
    expect(html).toContain('fixed in 8.4.25');
    expect(html).toContain('doesn&#x27;t offer a release with these fixes yet (php.net has 8.4.27)');
  });

  it('points at an installable newer release when the catalog has one', () => {
    expect(render('8.4.22', ['8.4.24'])).toContain('Install PHP 8.4.24 from the version list to get 1 of these fixes.');
  });

  it('offers a one-click update to the installable patch when the page provides one', () => {
    const html = renderToStaticMarkup(
      createElement(mod.PhpSecurityNote, { version: '8.4.22', catalog: ['8.4.27'], data, now, onUpdate: () => {} }),
    );
    expect(html).toContain('PHP 8.4.27 fixes 2 of them.');
    expect(html).toContain('>Update to PHP 8.4.27<');
    // no button when nothing newer is installable
    expect(
      renderToStaticMarkup(createElement(mod.PhpSecurityNote, { version: '8.4.22', catalog: [], data, now, onUpdate: () => {} })),
    ).not.toContain('Update to PHP');
  });

  it('says the fix is installed and offers the next step instead of an update', () => {
    const note = (props: Record<string, unknown>) =>
      renderToStaticMarkup(
        createElement(mod.PhpSecurityNote, {
          version: '8.4.22',
          catalog: ['8.4.27'],
          installed: ['8.4.22', '8.4.27'],
          data,
          now,
          onUpdate: () => {},
          onMoveSites: () => {},
          onRemove: () => {},
          onMakeDefault: () => {},
          ...props,
        }),
      );
    // still installed, still vulnerable: the warning stays
    const unused = note({ sites: 0 });
    expect(unused).toContain('2 known vulnerabilities (CVEs)');
    expect(unused).toContain('PHP 8.4.27 is installed and fixes 2 of them.');
    expect(unused).toContain('>Remove PHP 8.4.22<');
    expect(unused).not.toContain('Update to PHP');
    // sites still use it: move them
    const used = note({ sites: 3 });
    expect(used).toContain('>Move 3 site(s) to PHP 8.4.27<');
    expect(used).not.toContain('Remove PHP');
    // the default version serves every unpinned site: never offer to remove it
    const def = note({ sites: 0, isDefault: true });
    expect(def).toContain('>Make PHP 8.4.27 the default<');
    expect(def).not.toContain('Remove PHP');
    // a newer fix that is not installed yet still gets the update
    expect(note({ installed: ['8.4.22', '8.4.25'] })).toContain('>Update to PHP 8.4.27<');
  });

  it('warns about an end-of-life branch, and stays silent on a current release', () => {
    expect(render('7.4.33')).toContain('PHP 7.4 reached end of life on 2022-11-28');
    expect(render('8.4.27')).toBe('');
  });

  it('marks version options', () => {
    expect(mod.phpSecuritySuffix('7.4.33', t, data, now)).toBe(' · end of life');
    expect(mod.phpSecuritySuffix('8.4.22', t, data, now)).toBe(' · 2 CVEs');
    expect(mod.phpSecuritySuffix('8.4.27', t, data, now)).toBe('');
  });
});
