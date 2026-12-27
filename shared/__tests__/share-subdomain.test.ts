import { describe, expect, it } from 'vitest';
import {
  RESERVED_SUBDOMAINS,
  SHARE_DOMAIN,
  checkSubdomain,
  isValidSubdomain,
  normalizeSubdomain,
  shareHostname,
  shareUrl,
  suggestSubdomain,
} from '../share-subdomain';

describe('normalizeSubdomain', () => {
  it('trims and lowercases', () => {
    expect(normalizeSubdomain('  MyApp  ')).toBe('myapp');
  });

  it('strips a pasted full hostname', () => {
    // Users paste the whole thing they were shown; treating that as a label would
    // produce myapp.envkit.net.envkit.net.
    expect(normalizeSubdomain('myapp.envkit.net')).toBe('myapp');
    expect(normalizeSubdomain('MyApp.EnvKit.Net')).toBe('myapp');
  });
});

describe('checkSubdomain', () => {
  it('accepts ordinary labels', () => {
    for (const name of ['myapp', 'my-app', 'a1b2c3', 'shop-2026', 'abc']) {
      expect(checkSubdomain(name), name).toMatchObject({ ok: true, value: name });
    }
  });

  it('rejects by length', () => {
    expect(checkSubdomain('')).toMatchObject({ ok: false, reason: 'empty' });
    expect(checkSubdomain('ab')).toMatchObject({ ok: false, reason: 'too-short' });
    expect(checkSubdomain('a'.repeat(64))).toMatchObject({ ok: false, reason: 'too-long' });
    expect(checkSubdomain('a'.repeat(63)).ok).toBe(true);
  });

  it('rejects hyphens at the edges before the charset rule', () => {
    expect(checkSubdomain('-app')).toMatchObject({ ok: false, reason: 'hyphen-edge' });
    expect(checkSubdomain('app-')).toMatchObject({ ok: false, reason: 'hyphen-edge' });
  });

  it('rejects characters that are not valid in a DNS label', () => {
    for (const name of ['my_app', 'my app', 'my.app', 'app!', 'ünicode']) {
      expect(checkSubdomain(name), name).toMatchObject({ ok: false, reason: 'charset' });
    }
  });

  it('rejects punycode, which is how a lookalike name would get through', () => {
    // xn--pple-43d renders as "аpple" with a Cyrillic а — a phishing name on our
    // own domain is exactly what the reserved/validation rules exist to stop.
    expect(checkSubdomain('xn--pple-43d')).toMatchObject({ ok: false, reason: 'punycode' });
  });

  it('rejects the RFC 5891 tagged-label shape', () => {
    expect(checkSubdomain('ab--cd')).toMatchObject({ ok: false, reason: 'rfc5891' });
    // Hyphens elsewhere are fine.
    expect(checkSubdomain('abc--de').ok).toBe(true);
  });

  it('rejects reserved names', () => {
    for (const name of ['www', 'api', 'admin', 'envkit', 'security', 'mail']) {
      expect(checkSubdomain(name), name).toMatchObject({ ok: false, reason: 'reserved' });
    }
  });

  it('keeps api reserved — the broker itself lives there', () => {
    expect(RESERVED_SUBDOMAINS).toContain('api');
  });

  it('every reserved entry is otherwise a legal label', () => {
    // A reserved entry that could never be typed anyway is dead weight and hides
    // a typo; each one should be rejected specifically for being reserved.
    for (const name of RESERVED_SUBDOMAINS) {
      if (name.length < 3) continue; // too short to claim regardless
      expect(checkSubdomain(name), name).toMatchObject({ reason: 'reserved' });
    }
  });

  it('normalizes before validating', () => {
    expect(checkSubdomain('  MyApp.envkit.net ')).toMatchObject({ ok: true, value: 'myapp' });
  });
});

describe('hostname helpers', () => {
  it('builds the hostname and URL', () => {
    expect(shareHostname('myapp')).toBe(`myapp.${SHARE_DOMAIN}`);
    expect(shareUrl('myapp')).toBe(`https://myapp.${SHARE_DOMAIN}`);
  });

  it('is stable when given a full hostname', () => {
    expect(shareHostname('myapp.envkit.net')).toBe('myapp.envkit.net');
  });
});

describe('suggestSubdomain', () => {
  it('derives a valid label from a site name', () => {
    expect(suggestSubdomain('My Shop')).toBe('my-shop');
    expect(suggestSubdomain('blog')).toBe('blog');
  });

  it('pads names that would be too short or reserved', () => {
    expect(isValidSubdomain(suggestSubdomain('hi'))).toBe(true);
    expect(isValidSubdomain(suggestSubdomain('api'))).toBe(true);
    expect(suggestSubdomain('api')).toBe('api-app');
  });

  it('never returns something the validator would reject', () => {
    for (const name of ['', '   ', '...', 'www', 'a', 'A_B', 'Ünïcödé']) {
      const suggestion = suggestSubdomain(name);
      if (suggestion) expect(isValidSubdomain(suggestion), `${name} -> ${suggestion}`).toBe(true);
    }
  });
});
