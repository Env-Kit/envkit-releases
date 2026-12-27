import { describe, expect, it } from 'vitest';
import { typedIpAddress } from '../validate';

// Saving an intranet server's IP as a site's domain or alias fails.
describe('typedIpAddress', () => {
  it('finds an address typed as a domain or alias, with or without scheme and port', () => {
    for (const ip of ['192.168.1.10', ' 10.0.0.5:8080 ', 'http://172.16.0.2/', 'fe80::1', '[fd00::2]:81']) {
      expect(typedIpAddress(['shop.test', ip]), ip).toBe(ip.trim());
    }
  });

  it('leaves names and loopback alone', () => {
    expect(typedIpAddress(['', 'shop.test', '*.shop.test', '10.shop.test', '127.0.0.1', '::1'])).toBeNull();
  });
});
