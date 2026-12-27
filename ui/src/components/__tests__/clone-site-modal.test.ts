import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { SiteClonePlan } from '@shared/site-clone';

vi.mock('@/components/ui/Modal', () => ({
  Modal: ({ open, title, children }: { open: boolean; title: string; children: ReactNode }) =>
    open ? createElement('div', { 'data-title': title }, children) : null,
}));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
vi.mock('@/lib/envkit', () => ({ envkit: { siteClone: { plan: () => new Promise(() => {}), clone: async () => ({}), onProgress: () => () => {} } } }));

const { CloneSiteModal } = await import('../CloneSiteModal');
const { cloneFormView } = await import('@/lib/site-clone-view');

const plan = (over: Partial<SiteClonePlan> = {}): SiteClonePlan => ({
  name: 'shop',
  kind: 'wordpress',
  root: 'C:/p/shop',
  newName: 'shop-copy',
  targetDir: 'C:/p',
  targetRoot: 'C:/p/shop-copy',
  oldUrl: 'https://shop.test',
  newUrl: 'https://shop-copy.test',
  size: 1000,
  files: 10,
  uploadsSize: 400,
  database: { engine: 'mysql', source: 'shop', target: 'shop_copy' },
  databaseNote: null,
  searchReplace: true,
  php: '8.4',
  blockers: [],
  ...over,
});

describe('CloneSiteModal', () => {
  it('stays closed without a site and asks the engine first when open', () => {
    expect(renderToStaticMarkup(createElement(CloneSiteModal, { site: null, onClose: () => {} }))).toBe('');
    const html = renderToStaticMarkup(createElement(CloneSiteModal, { site: { name: 'shop' }, onClose: () => {} }));
    expect(html).toContain('sites.cloneDialog.title');
    expect(html).toContain('sites.cloneDialog.loading');
    // Nothing to submit before the plan is in.
    expect(html).toMatch(/<button[^>]*disabled=""[^>]*>[^<]*(<[^>]+>)*[^<]*sites\.cloneDialog\.submit/);
  });
});

describe('cloneFormView', () => {
  const form = { newName: 'shop-copy', dbName: 'shop_copy', skipUploads: false };

  it('allows the copy the plan answered for', () => {
    expect(cloneFormView(plan(), form)).toEqual({ current: true, isWordPress: true, showSkipUploads: true, copySize: 1000, canSubmit: true });
  });

  it('waits for a new plan while the typed name differs', () => {
    const v = cloneFormView(plan(), { ...form, newName: 'shop-other' });
    expect(v.current).toBe(false);
    expect(v.canSubmit).toBe(false);
  });

  it('refuses with a blocker, an empty name or an empty database name', () => {
    expect(cloneFormView(plan({ blockers: ['This is a WordPress multisite'] }), form).canSubmit).toBe(false);
    expect(cloneFormView(plan({ newName: '' }), { ...form, newName: '  ' }).canSubmit).toBe(false);
    expect(cloneFormView(plan(), { ...form, dbName: ' ' }).canSubmit).toBe(false);
    // No database to copy: no database name needed.
    expect(cloneFormView(plan({ kind: 'generic', database: null }), { ...form, dbName: '' }).canSubmit).toBe(true);
  });

  it('offers Skip uploads for WordPress with uploads only, and counts it in the size', () => {
    expect(cloneFormView(plan(), { ...form, skipUploads: true }).copySize).toBe(600);
    expect(cloneFormView(plan({ kind: 'bedrock' }), form).showSkipUploads).toBe(true);
    expect(cloneFormView(plan({ uploadsSize: 0 }), form).showSkipUploads).toBe(false);
    const generic = cloneFormView(plan({ kind: 'generic', uploadsSize: 400 }), { ...form, skipUploads: true });
    expect(generic.showSkipUploads).toBe(false);
    expect(generic.copySize).toBe(1000);
  });

  it('has nothing to allow without a plan', () => {
    expect(cloneFormView(null, form)).toEqual({ current: false, isWordPress: false, showSkipUploads: false, copySize: 0, canSubmit: false });
  });
});
