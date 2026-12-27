import { describe, expect, it } from 'vitest';
import {
  DEFAULT_SHARE_PROVIDER,
  SHARE_PROVIDERS,
  SHARE_PROVIDER_TRAITS,
  assertShareRequestSupported,
  parseShareProvider,
  shareStartRequestFromArgs,
} from '../share-providers';

describe('parseShareProvider', () => {
  it('defaults to EnvKit Share when nothing is asked for', () => {
    expect(DEFAULT_SHARE_PROVIDER).toBe('envkit');
    expect(parseShareProvider(undefined)).toBe('envkit');
    expect(parseShareProvider('')).toBe('envkit');
    expect(parseShareProvider(null)).toBe('envkit');
  });

  it('accepts the known ids, case-insensitively', () => {
    expect(parseShareProvider('cloudflare')).toBe('cloudflare');
    expect(parseShareProvider(' Cloudflare ')).toBe('cloudflare');
    expect(parseShareProvider('envkit')).toBe('envkit');
  });

  it('refuses an unknown provider instead of silently sharing through another', () => {
    expect(() => parseShareProvider('ngrok')).toThrow('Unknown share provider "ngrok"');
    expect(() => parseShareProvider(42)).toThrow(/Unknown share provider/);
  });

  it('describes every listed provider', () => {
    for (const p of SHARE_PROVIDERS) expect(SHARE_PROVIDER_TRAITS[p]).toBeDefined();
    expect(SHARE_PROVIDER_TRAITS.cloudflare).toMatchObject({ stableUrl: false, supportsPassword: false });
    expect(SHARE_PROVIDER_TRAITS.envkit).toMatchObject({ stableUrl: true, supportsPassword: true });
  });
});

describe('assertShareRequestSupported', () => {
  it('refuses a password on a quick tunnel — it would be claimed and not enforced', () => {
    expect(() => assertShareRequestSupported('cloudflare', { auth: { enabled: true } })).toThrow(
      "Cloudflare quick tunnels can't be password-protected",
    );
  });

  it('lets "no password" through for a quick tunnel', () => {
    expect(() => assertShareRequestSupported('cloudflare', { auth: { enabled: false } })).not.toThrow();
    expect(() => assertShareRequestSupported('cloudflare', {})).not.toThrow();
  });

  it('refuses a chosen subdomain on a quick tunnel', () => {
    expect(() => assertShareRequestSupported('cloudflare', { subdomain: 'shop' })).toThrow(/random trycloudflare\.com/);
  });

  it('leaves EnvKit Share requests alone', () => {
    expect(() =>
      assertShareRequestSupported('envkit', { subdomain: 'shop', auth: { enabled: true, password: 'x' } }),
    ).not.toThrow();
  });
});

describe('shareStartRequestFromArgs (MCP share_site)', () => {
  it('keeps the old argument shape working: no provider = EnvKit Share', () => {
    expect(shareStartRequestFromArgs({ subdomain: 'shop', require_password: true, password: 'Tr0ub4dor&3' })).toEqual({
      provider: 'envkit',
      subdomain: 'shop',
      auth: { enabled: true, user: undefined, password: 'Tr0ub4dor&3' },
    });
    expect(shareStartRequestFromArgs({})).toEqual({ provider: 'envkit', subdomain: undefined, auth: undefined });
  });

  it('starts a quick tunnel with provider "cloudflare"', () => {
    expect(shareStartRequestFromArgs({ provider: 'cloudflare' })).toEqual({
      provider: 'cloudflare',
      subdomain: undefined,
      auth: undefined,
    });
  });

  it('refuses password arguments with the cloudflare provider', () => {
    expect(() => shareStartRequestFromArgs({ provider: 'cloudflare', password: 'Tr0ub4dor&3' })).toThrow(
      /can't be password-protected/,
    );
  });

  it('refuses a subdomain with the cloudflare provider, and an unknown provider', () => {
    expect(() => shareStartRequestFromArgs({ provider: 'cloudflare', subdomain: 'shop' })).toThrow(/chosen subdomain/);
    expect(() => shareStartRequestFromArgs({ provider: 'ngrok' })).toThrow(/Unknown share provider/);
  });
});
