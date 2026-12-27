import { describe, expect, it } from 'vitest';
import en from '../locales/en';
import { shareBenefits } from '../share-benefits';

function english(key: string): unknown {
  return key.split('.').reduce<unknown>((node, part) => (node as Record<string, unknown>)?.[part], en.translation);
}

describe('shareBenefits', () => {
  it('says anyone with the link can open an unprotected share', () => {
    const keys = shareBenefits(false).map((b) => b.key);
    expect(keys).toContain('siteDetail.share.benefitLink');
    expect(keys).not.toContain('siteDetail.share.benefitLinkProtected');
  });

  it('asks for the password too when "Require a password" is on', () => {
    const lines = shareBenefits(true).map((b) => english(b.key));
    expect(lines).toContain('Only people with the link and the password can access your site.');
    expect(lines).not.toContain(english('siteDetail.share.benefitLink'));
  });

  it('points every line at an existing string', () => {
    for (const requirePassword of [false, true]) {
      for (const b of shareBenefits(requirePassword)) expect(typeof english(b.key)).toBe('string');
    }
  });
});
