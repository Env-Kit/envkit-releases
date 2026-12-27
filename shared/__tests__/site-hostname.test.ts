import { describe, expect, it } from 'vitest';
import { normalizeSiteTld, siteHostSlug, siteHostnameFor } from '../site-hostname';

// The engine's server-name rule (src/engine/site-config.ts HOSTNAME_RE).
const LABEL = '[a-z0-9]([a-z0-9-]*[a-z0-9])?';
const HOSTNAME_RE = new RegExp(`^${LABEL}(\\.${LABEL})*$`);

/** The slug as shipped up to 0.33.0-beta.53, kept to pin compatibility. */
function legacySlug(dirName: string): string {
  const slug = dirName
    .toLowerCase()
    .trim()
    .replace(/\s+/g, '-')
    .replace(/[^a-z0-9.-]/g, '')
    .replace(/-+/g, '-')
    .replace(/^-+|-+$/g, '');
  return slug || 'site';
}

describe('site hostname rules', () => {
  it('slugs like the engine: lowercase, spaces → hyphens, `_` and symbols dropped', () => {
    expect(siteHostSlug('My App')).toBe('my-app');
    expect(siteHostSlug('Hello_World')).toBe('helloworld');
    expect(siteHostSlug('__')).toBe('site');
  });

  it('never yields an empty label: dropped symbols between dots collapse (telemetry a8739922)', () => {
    expect(siteHostSlug('repo.hsi._.id')).toBe('repo.hsi.id');
    expect(siteHostSlug('repo.hsi.ش.id')).toBe('repo.hsi.id');
    expect(siteHostSlug('a..b')).toBe('a.b');
    expect(siteHostSlug('.hidden.')).toBe('hidden');
    expect(siteHostSlug('._.')).toBe('site');
  });

  it('trims hyphens at the edge of every label, not just the whole slug', () => {
    expect(siteHostSlug('shop-.api')).toBe('shop.api');
    expect(siteHostSlug('my -app.-v2- ')).toBe('my-app.v2');
    expect(siteHostSlug('--.--')).toBe('site');
  });

  it('a non-Latin-only name still gets a valid name (the same `site` as before)', () => {
    expect(siteHostSlug('مشروع')).toBe('site');
    expect(HOSTNAME_RE.test(siteHostnameFor('مشروع', 'test'))).toBe(true);
  });

  it('always produces a valid server name', () => {
    const corpus = ['repo.hsi._.id', 'a.-.b', '-x-', 'x_-_y', ' . ', 'Ü.ber', 'a.b.ش', '___', 'v1.2.3', 'my app (copy)'];
    for (const name of corpus) {
      expect(HOSTNAME_RE.test(siteHostnameFor(name, 'test')), name).toBe(true);
    }
  });

  it('keeps every slug that was already valid byte-identical (hostnames are derived, never stored)', () => {
    const corpus = [
      'My App', 'shop', 'Hello_World', 'laravel-11', 'api.v2', 'v1.2.3', 'my--app', '-lead', 'trail-',
      'Mixed CASE.Name', 'a_b.c_d', 'site', 'wp 6.5', 'مشروع', 'repo.ش', 'x.y.z', '_x_', 'a - b',
    ];
    let compared = 0;
    for (const name of corpus) {
      const old = legacySlug(name);
      if (!HOSTNAME_RE.test(old)) continue;
      compared += 1;
      expect(siteHostSlug(name), name).toBe(old);
    }
    expect(compared).toBeGreaterThan(10);
  });

  it('uses the configured TLD, normalized', () => {
    expect(siteHostnameFor('hello-2', 'localhost')).toBe('hello-2.localhost');
    expect(siteHostnameFor('Shop', '.DEV')).toBe('shop.dev');
    expect(normalizeSiteTld('')).toBe('test');
    expect(normalizeSiteTld(undefined)).toBe('test');
  });
});
