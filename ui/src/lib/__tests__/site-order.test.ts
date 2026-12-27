import { describe, expect, it } from 'vitest';
import { favoritesFirst, legacyOrderPatch, moveItem, readLegacyOrder, reorderWithin } from '../site-order';
import { readSiteOrder, sortSites } from '../site-sort';

const names = (list: { name: string }[]) => list.map((s) => s.name);

describe('Sites custom order', () => {
  it('follows the saved order, favorites first; sites it does not name follow, oldest added first', () => {
    const sites = [
      { name: 'b', added_at: '2026-11-01T00:00:00.000Z' },
      { name: 'new2', added_at: '2026-11-12T10:00:00.000Z' },
      { name: 'a', added_at: '2026-11-02T00:00:00.000Z' },
      { name: 'fav', favorite: true, added_at: '2026-11-03T00:00:00.000Z' },
      { name: 'new1', added_at: '2026-11-12T09:00:00.000Z' },
      { name: 'c', added_at: '2026-11-02T00:00:00.000Z' },
    ];
    expect(names(sortSites(sites, 'custom', { order: ['c', 'a', 'fav', 'b'] }))).toEqual(['fav', 'c', 'a', 'b', 'new1', 'new2']);
    // No order yet: by when they were added.
    expect(names(sortSites(sites, 'custom', {}))).toEqual(['fav', 'b', 'a', 'c', 'new1', 'new2']);
  });

  it('keeps a renamed folder in its slot (the order is by site name) and skips removed names', () => {
    const sites = [{ name: 'shop' }, { name: 'blog' }];
    expect(names(sortSites(sites, 'custom', { order: ['gone', 'shop', 'blog'] }))).toEqual(['shop', 'blog']);
  });

  it('reads the config list cleanly', () => {
    expect(readSiteOrder(['a', ' a', '', 3, 'b'])).toEqual(['a', 'b']);
    expect(readSiteOrder('a')).toEqual([]);
  });

  it('moves one item', () => {
    expect(moveItem(['a', 'b', 'c', 'd'], 0, 2)).toEqual(['b', 'c', 'a', 'd']);
    expect(moveItem(['a', 'b', 'c', 'd'], 3, 1)).toEqual(['a', 'd', 'b', 'c']);
    expect(moveItem(['a', 'b'], 0, 5)).toEqual(['a', 'b']);
  });

  it('refuses an order that puts a site above a favorite', () => {
    const fav = (n: string) => n.startsWith('f');
    expect(favoritesFirst(['f1', 'f2', 'a', 'b'], fav)).toBe(true);
    expect(favoritesFirst(['f1', 'a', 'f2'], fav)).toBe(false);
    expect(favoritesFirst(['a', 'b'], fav)).toBe(true);
  });

  it('merges a rearranged band into the whole order and keeps names not shown', () => {
    expect(reorderWithin(['x', 'a', 'y', 'b'], ['b', 'a'], ['hidden', 'x'])).toEqual(['x', 'b', 'y', 'a', 'hidden']);
  });

  it('carries an order from localStorage into config once; config wins when it has one', () => {
    const store = new Map<string, string>([['envkit.sites.order', '["b","a"]'], ['envkit.sites.customSort', '1']]);
    const legacy = readLegacyOrder({ getItem: (k: string) => store.get(k) ?? null });
    expect(legacy).toEqual({ order: ['b', 'a'], custom: true });
    expect(legacyOrderPatch(legacy, [])).toEqual({ sites_order: ['b', 'a'], sites_sort: 'custom' });
    expect(legacyOrderPatch(legacy, ['a'])).toBeNull();
    expect(legacyOrderPatch(null, [])).toBeNull();
    expect(readLegacyOrder({ getItem: () => null })).toBeNull();
    expect(legacyOrderPatch({ order: [], custom: true }, [])).toBeNull();
  });
});
