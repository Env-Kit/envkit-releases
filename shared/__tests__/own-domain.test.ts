import { describe, expect, it } from 'vitest';
import { canConnectOwnDomain, checkOwnDomainLabel, isReservedShareHost, ownDomainTokenHintKey } from '../own-domain';
import { assertShareRequestSupported, shareDurationChoices, shareLifetimeMs, shareStartRequestFromArgs } from '../share-providers';

describe('canConnectOwnDomain', () => {
  it('lets the new app connect without a vault, as its engine keeps the token for the session (#218)', () => {
    // "This computer has no secure storage" and Connect stayed disabled.
    expect(canConnectOwnDomain({ canStore: false, sessionOnly: true })).toBe(true);
    expect(canConnectOwnDomain({ canStore: true, sessionOnly: false })).toBe(true);
  });
  it('keeps refusing on the classic engine, which needs secure storage (no sessionOnly)', () => {
    expect(canConnectOwnDomain({ canStore: false })).toBe(false);
    expect(canConnectOwnDomain({ canStore: true })).toBe(true);
  });
});

describe('ownDomainTokenHintKey', () => {
  it('only says encrypted where the token is encrypted (#220)', () => {
    const p = 'siteDetail.share.provider.';
    // New engine: DPAPI on Windows, a private file on macOS/Linux.
    expect(ownDomainTokenHintKey({ canStore: true, tokenStorage: 'encrypted' })).toBe(`${p}ownDomainTokenHint`);
    expect(ownDomainTokenHintKey({ canStore: true, tokenStorage: 'private-file' })).toBe(`${p}ownDomainTokenHintPrivateFile`);
    // Classic engine (safeStorage on every OS): no tokenStorage.
    expect(ownDomainTokenHintKey({ canStore: true })).toBe(`${p}ownDomainTokenHint`);
    expect(ownDomainTokenHintKey({ canStore: false, sessionOnly: true })).toBe(`${p}ownDomainSessionOnly`);
    expect(ownDomainTokenHintKey({ canStore: false })).toBe(`${p}ownDomainNoStorage`);
  });
});

describe('checkOwnDomainLabel', () => {
  it('accepts one label and cuts a pasted address down to it', () => {
    expect(checkOwnDomainLabel('demo', 'example.com')).toEqual({ ok: true, value: 'demo' });
    expect(checkOwnDomainLabel('  DEMO ', 'example.com')).toEqual({ ok: true, value: 'demo' });
    expect(checkOwnDomainLabel('https://demo.example.com/path?x=1', 'example.com')).toEqual({ ok: true, value: 'demo' });
    expect(checkOwnDomainLabel('demo.example.com:8443', 'example.com')).toEqual({ ok: true, value: 'demo' });
  });

  it('converts an internationalised label to punycode', () => {
    const result = checkOwnDomainLabel('تجربة', 'example.com');
    expect(result.ok && result.value.startsWith('xn--')).toBe(true);
  });

  it('refuses empty, deeper and invalid names', () => {
    expect(checkOwnDomainLabel('  ', 'example.com')).toEqual({ ok: false, reason: 'empty' });
    expect(checkOwnDomainLabel('example.com', 'example.com')).toEqual({ ok: false, reason: 'dot' });
    expect(checkOwnDomainLabel('a.b', 'example.com')).toEqual({ ok: false, reason: 'dot' });
    expect(checkOwnDomainLabel('-x', 'example.com')).toEqual({ ok: false, reason: 'charset' });
    expect(checkOwnDomainLabel('*', 'example.com')).toEqual({ ok: false, reason: 'charset' });
  });
});

describe('isReservedShareHost', () => {
  it('covers the other providers\' domains only', () => {
    expect(isReservedShareHost('x.envkit.net')).toBe(true);
    expect(isReservedShareHost('x.trycloudflare.com')).toBe(true);
    expect(isReservedShareHost('envkit.net.example.com')).toBe(false);
  });
});

describe('own-domain requests', () => {
  it('takes a hostname and a password, and no envkit.net subdomain', () => {
    expect(() => assertShareRequestSupported('own-domain', { hostname: 'a.b.com', auth: { enabled: true } })).not.toThrow();
    expect(() => assertShareRequestSupported('own-domain', { subdomain: 'x' })).toThrow(/hostname/);
  });

  it('other providers refuse a hostname', () => {
    expect(() => assertShareRequestSupported('envkit', { hostname: 'a.b.com' })).toThrow(/Only Your own domain/);
    expect(() => assertShareRequestSupported('cloudflare', { hostname: 'a.b.com' })).toThrow(/Only Your own domain/);
  });

  it('MCP can start one by hostname, and only for this provider', () => {
    expect(shareStartRequestFromArgs({ provider: 'own-domain', hostname: 'demo.example.com' })).toMatchObject({
      provider: 'own-domain',
      hostname: 'demo.example.com',
    });
    expect(() => shareStartRequestFromArgs({ provider: 'cloudflare', hostname: 'demo.example.com' })).toThrow(/only for provider/);
  });
});

describe('share duration', () => {
  it('offers no end only where the provider can run without one', () => {
    expect(shareDurationChoices('own-domain')).toEqual([1, 6, 24, 0]);
    expect(shareDurationChoices('cloudflare')).toEqual([1, 6, 24, 0]);
    expect(shareDurationChoices('envkit')).toEqual([1, 6, 24]);
  });

  it('keeps time only when something has to', () => {
    expect(shareLifetimeMs('own-domain', 6)).toBe(6 * 3600_000);
    expect(shareLifetimeMs('own-domain', undefined)).toBe(24 * 3600_000);
    expect(shareLifetimeMs('own-domain', 0)).toBeNull();
    // A quick tunnel keeps today's behaviour when nothing is chosen.
    expect(shareLifetimeMs('cloudflare', undefined)).toBeNull();
    // The broker's lease already ends EnvKit Share at 24 hours.
    expect(shareLifetimeMs('envkit', 24)).toBeNull();
    expect(shareLifetimeMs('envkit', undefined)).toBeNull();
    expect(shareLifetimeMs('envkit', 1)).toBe(3600_000);
  });

  it('refuses a duration the provider can not honour', () => {
    expect(() => assertShareRequestSupported('envkit', { durationHours: 0 })).toThrow(/no end/);
    expect(() => assertShareRequestSupported('own-domain', { durationHours: 5 })).toThrow(/1, 6 or 24/);
    expect(shareStartRequestFromArgs({ provider: 'cloudflare', duration_hours: 6 }).durationHours).toBe(6);
    expect(() => shareStartRequestFromArgs({ provider: 'cloudflare', duration_hours: 'soon' })).toThrow(/1, 6 or 24/);
  });
});
