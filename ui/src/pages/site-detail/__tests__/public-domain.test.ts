import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

// Modal portals into `document`; this suite has no DOM, so render its children in place.
vi.mock('@/components/ui/Modal', () => ({
  Modal: ({ open, title, children }: { open: boolean; title: string; children: ReactNode }) =>
    open ? createElement('div', { 'data-title': title }, children) : null,
}));
vi.mock('@/lib/envkit', () => ({ envkit: { sitesActions: {} } }));

const { PublicDomainConfirmModal, newPublicNames, needsPublicConfirm } = await import('../PublicDomainControls');
const { publicSiteNames } = await import('@/lib/validate');

describe('public domain consent', () => {
  it('asks only for real internet names the site did not have', () => {
    const before = publicSiteNames('shop.com', ['shop.test'], 'test');
    const after = publicSiteNames('shop.com', ['www.shop.com', '*.shop.com', 'admin.shop.test'], 'test');
    expect(newPublicNames(before, after)).toEqual(['www.shop.com']);
    expect(newPublicNames(['shop.com'], ['SHOP.com'])).toEqual([]);
    expect(newPublicNames([], publicSiteNames('shop.test', ['a.localhost'], 'test'))).toEqual([]);
  });

  it('reads envkitd refusal as a question, not an error', () => {
    expect(needsPublicConfirm(Object.assign(new Error('x'), { code: 'PUBLIC_DOMAIN_NEEDS_CONFIRM' }))).toBe(true);
    expect(needsPublicConfirm(Object.assign(new Error('x'), { code: 'FAILED' }))).toBe(false);
    expect(needsPublicConfirm('PUBLIC_DOMAIN_NEEDS_CONFIRM')).toBe(false);
  });

  it('the modal names the domains and warns about secure DNS', () => {
    const html = renderToStaticMarkup(
      createElement(PublicDomainConfirmModal, { open: true, names: ['github.com', 'www.github.com'], onClose: () => {}, onConfirm: () => {} }),
    );
    expect(html).toContain('siteDetail.publicDomain.confirmTitle');
    expect(html).toContain('siteDetail.publicDomain.confirmBody');
    expect(html).toContain('siteDetail.publicDomain.dohNote');
    expect(html).toContain('siteDetail.publicDomain.confirmButton');
    expect(
      renderToStaticMarkup(createElement(PublicDomainConfirmModal, { open: false, names: ['github.com'], onClose: () => {}, onConfirm: () => {} })),
    ).toBe('');
  });
});
