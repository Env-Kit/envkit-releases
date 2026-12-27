import { describe, expect, it } from 'vitest';
import { phpSecurity, type PhpSecurityData } from '../php-security';
import { PHP_SECURITY_DATA } from '../php-security-data.generated';

const data: PhpSecurityData = {
  generatedAt: '2026-10-20',
  branches: {
    '8.4': { securityEnd: '2028-12-31', activeEnd: '2026-12-31', latest: '8.4.24' },
    '8.1': { securityEnd: '2025-12-31', activeEnd: '2023-11-25', latest: '8.1.34' },
    '7.4': { securityEnd: '2022-11-28', activeEnd: '2021-11-28', latest: '7.4.33' },
  },
  cves: [
    ['CVE-2026-0003', '8.4.24', 'IPv6 ACL bypass in FastCGI listen.allowed_clients'],
    ['CVE-2026-0002', '8.4.23', 'heap overflow in mb_convert_encoding'],
    ['CVE-2026-0001', '8.4.21', 'already fixed in the installed build'],
    ['CVE-2025-0009', '8.1.34', 'last 8.1 fix'],
  ],
};
const now = new Date('2026-10-23T12:00:00Z');

// #153: tell users which installed PHP versions are insecure, and why.
describe('phpSecurity', () => {
  it('lists the CVEs fixed in later releases of the same branch, newest first', () => {
    const s = phpSecurity('8.4.21', data, now)!;
    expect(s.branch).toBe('8.4');
    expect(s.eol).toBe(false);
    expect(s.latest).toBe('8.4.24');
    expect(s.cves.map((c) => [c.id, c.fixedIn])).toEqual([
      ['CVE-2026-0003', '8.4.24'],
      ['CVE-2026-0002', '8.4.23'],
    ]);
  });

  it('nothing to report on the latest release of a supported branch', () => {
    const s = phpSecurity('8.4.24', data, now)!;
    expect(s.cves).toEqual([]);
    expect(s.eol).toBe(false);
    expect(s.insecure).toBe(false);
  });

  it('an end-of-life branch is insecure even on its last release', () => {
    const s = phpSecurity('8.1.34', data, now)!;
    expect(s.eol).toBe(true);
    expect(s.securityEnd).toBe('2025-12-31');
    expect(s.cves).toEqual([]);
    expect(s.insecure).toBe(true);
  });

  it('ignores a branch suffix and unknown versions', () => {
    expect(phpSecurity('8.4.21-nts', data, now)!.cves).toHaveLength(2);
    expect(phpSecurity('9.0.0', data, now)).toBeNull();
    expect(phpSecurity('custom', data, now)).toBeNull();
  });

  it('names the newest installable fix: the best catalog version on the branch', () => {
    const s = phpSecurity('8.4.21', data, now, ['8.4.21', '8.4.22', '8.5.7'])!;
    expect(s.installable).toBe('8.4.22');
    expect(s.installableFixes).toBe(0);
    const t = phpSecurity('8.4.21', data, now, ['8.4.23'])!;
    expect(t.installable).toBe('8.4.23');
    expect(t.installableFixes).toBe(1);
    expect(phpSecurity('8.4.21', data, now, ['8.4.20'])!.installable).toBeUndefined();
  });

  it('names an installed fix when nothing newer is in the catalog', () => {
    // the fixing version is installed and is the newest offered: nothing to install
    const s = phpSecurity('8.4.21', data, now, ['8.4.24'], ['8.4.21', '8.4.24'])!;
    expect(s.installedFix).toBe('8.4.24');
    expect(s.installedFixes).toBe(2);
    // an installed version not in the catalog (added by hand) counts too
    expect(phpSecurity('8.4.21', data, now, [], ['8.4.23'])!.installedFix).toBe('8.4.23');
    // the catalog has a newer fix than the installed one: keep offering the update
    const t = phpSecurity('8.4.21', data, now, ['8.4.24'], ['8.4.23'])!;
    expect(t.installedFix).toBeUndefined();
    expect(t.installable).toBe('8.4.24');
    // only later versions of the same branch count
    expect(phpSecurity('8.4.21', data, now, [], ['8.4.20', '8.5.7'])!.installedFix).toBeUndefined();
  });

  it('the bundled php.net data parses: branches with dates and real CVE ids', () => {
    expect(PHP_SECURITY_DATA.branches['7.4'].securityEnd).toBe('2022-11-28');
    expect(PHP_SECURITY_DATA.cves.length).toBeGreaterThan(100);
    expect(PHP_SECURITY_DATA.cves.every(([id, v]) => /^CVE-\d{4}-\d{4,}$/.test(id) && /^\d+\.\d+\.\d+$/.test(v))).toBe(true);
    expect(phpSecurity('7.4.33', PHP_SECURITY_DATA, now)!.eol).toBe(true);
  });
});
