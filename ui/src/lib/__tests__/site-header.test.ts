import { describe, expect, it } from 'vitest';
import { headerOffersEnable } from '../site-header';

// #219: "We should able to enable/start disabled website from website show page itself."
describe('headerOffersEnable', () => {
  it('offers Enable in the header for a disabled site', () => {
    expect(headerOffersEnable({ enabled: false })).toBe(true);
  });
  it('does not for an enabled site or one without the flag (enabled by default)', () => {
    expect(headerOffersEnable({ enabled: true })).toBe(false);
    expect(headerOffersEnable({})).toBe(false);
    expect(headerOffersEnable(null)).toBe(false);
  });
});
