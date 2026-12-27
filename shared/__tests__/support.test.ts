import { describe, expect, it } from 'vitest';
import { DISABLED_SUPPORT, validateSupportConfig } from '../support';

const good = {
  enabled: true,
  url: 'https://github.com/sponsors/Env-Kit',
  goal: 400,
  raised: 140,
  currency: 'USD',
};

describe('validateSupportConfig', () => {
  it('accepts a well-formed config', () => {
    expect(validateSupportConfig(good)).toEqual(good);
  });

  it('keeps period "month" only; anything else is dropped', () => {
    expect(validateSupportConfig({ ...good, period: 'month' })).toEqual({ ...good, period: 'month' });
    expect(validateSupportConfig({ ...good, period: 'week' })).toEqual(good);
  });

  it('accepts the Env-Kit org URL and defaults a missing currency to USD', () => {
    const { currency: _c, ...rest } = good;
    const out = validateSupportConfig({ ...rest, url: 'https://github.com/Env-Kit' });
    expect(out).toMatchObject({ enabled: true, url: 'https://github.com/Env-Kit', currency: 'USD' });
  });

  it('caps raised at the goal for display', () => {
    expect(validateSupportConfig({ ...good, raised: 999 }).raised).toBe(400);
  });

  it('keeps goal 0 valid (no progress bar) without capping raised', () => {
    expect(validateSupportConfig({ ...good, goal: 0, raised: 50 })).toMatchObject({
      enabled: true,
      goal: 0,
      raised: 50,
    });
  });

  it('turns off when enabled is false or not literally true', () => {
    expect(validateSupportConfig({ ...good, enabled: false })).toEqual(DISABLED_SUPPORT);
    expect(validateSupportConfig({ ...good, enabled: 'true' })).toEqual(DISABLED_SUPPORT);
  });

  it.each([
    'https://github.com/sponsors/Env-Kit',
    'https://ko-fi.com/envkit',
    'https://www.buymeacoffee.com/envkit',
    'https://buymeacoffee.com/envkit',
    'https://www.patreon.com/envkit',
    'https://polar.sh/envkit',
    'https://opencollective.com/envkit',
    'https://liberapay.com/envkit',
    'https://www.paypal.com/donate/?hosted_button_id=X',
    'https://paypal.me/envkit',
    'https://www.payoneer.com/envkit',
    'https://envkit.lemonsqueezy.com/buy/abc',
  ])('accepts donation url %s', (url) => {
    expect(validateSupportConfig({ ...good, url })).toMatchObject({ enabled: true, url });
  });

  it.each([
    'http://github.com/sponsors/Env-Kit',
    'http://ko-fi.com/envkit',
    'https://ko-fi.com.evil.com/envkit',
    'https://evil-ko-fi.com/envkit',
    'https://ko-fi.com@evil.com/envkit',
    'https://paypal.me.evil.com/x',
    'https://lemonsqueezy.com.evil.com/x',
    'https://notlemonsqueezy.com/x',
    'https://shop.ko-fi.com/envkit',
    'https://gofundme.com/envkit',
    'javascript:alert(1)',
    'https://github.com.evil.com/sponsors/Env-Kit',
    'https://evil.com/github.com/sponsors/Env-Kit',
    'https://github.com/Env-Kitten',
    'https://github.com/sponsors/',
    'https://github.com/someone-else',
    'https://user:pw@github.com/sponsors/Env-Kit',
    'https://github.com:8443/sponsors/Env-Kit',
    'not a url',
  ])('rejects url %s', (url) => {
    expect(validateSupportConfig({ ...good, url })).toEqual(DISABLED_SUPPORT);
  });

  it.each([
    ['negative raised', { raised: -1 }],
    ['NaN goal', { goal: Number.NaN }],
    ['Infinity raised', { raised: Number.POSITIVE_INFINITY }],
    ['string goal', { goal: '400' }],
    ['missing raised', { raised: undefined }],
    ['lowercase currency', { currency: 'usd' }],
    ['numeric currency', { currency: 840 }],
  ])('rejects %s', (_label, patch) => {
    expect(validateSupportConfig({ ...good, ...patch })).toEqual(DISABLED_SUPPORT);
  });

  it.each([null, undefined, 'x', 42, [good]])('rejects non-object input %j', (input) => {
    expect(validateSupportConfig(input)).toEqual(DISABLED_SUPPORT);
  });
});
