import { describe, expect, it } from 'vitest';
import { httpsAuthority, httpsUrl } from '../site-url';

describe('site links', () => {
  it('stay exactly as they were on 443', () => {
    expect(httpsUrl('shop.test', 443)).toBe('https://shop.test');
    expect(httpsAuthority('shop.test', 443)).toBe('shop.test');
  });

  it('carry any other HTTPS port', () => {
    expect(httpsUrl('shop.test', 18443)).toBe('https://shop.test:18443');
    expect(httpsAuthority('shop.test', 18443)).toBe('shop.test:18443');
  });
});
