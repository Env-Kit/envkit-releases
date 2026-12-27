import { describe, expect, it } from 'vitest';
import { hiddenCount, hiddenSet, readHiddenList, toggleHidden, visibleItems } from '../hidden-items';
import { DEFAULT_SITE_SORT, readSiteSort, sortSites } from '../site-sort';

describe('hidden items', () => {
  it('reads only clean string lists', () => {
    expect(readHiddenList(undefined)).toEqual([]);
    expect(readHiddenList('blog')).toEqual([]);
    expect(readHiddenList(['blog', ' blog ', 3, '', 'shop'])).toEqual(['blog', 'shop']);
    expect([...hiddenSet({ hidden_sites: ['a'], hidden_services: ['redis'] }, 'services')]).toEqual(['redis']);
    expect(hiddenSet(null, 'sites').size).toBe(0);
  });

  it('hides and unhides without duplicates, keeping order', () => {
    expect(toggleHidden(['a'], 'b', true)).toEqual(['a', 'b']);
    expect(toggleHidden(['a', 'b'], 'a', true)).toEqual(['b', 'a']);
    expect(toggleHidden(['a', 'b'], 'a', false)).toEqual(['b']);
    expect(toggleHidden([], 'a', false)).toEqual([]);
  });

  it('leaves hidden items out unless they are shown', () => {
    const items = [{ id: 'nginx' }, { id: 'redis' }, { id: 'mysql' }];
    const hidden = new Set(['redis', 'gone']);
    expect(visibleItems(items, (i) => i.id, hidden, false).map((i) => i.id)).toEqual(['nginx', 'mysql']);
    expect(visibleItems(items, (i) => i.id, hidden, true).map((i) => i.id)).toEqual(['nginx', 'redis', 'mysql']);
    // A name that no longer exists is not counted.
    expect(hiddenCount(items, (i) => i.id, hidden)).toBe(1);
  });
});

describe('site sort', () => {
  const sites = [
    { name: 'shop', framework: 'laravel', added_at: '2026-11-01T10:00:00Z' },
    { name: 'Blog', framework: 'wordpress', added_at: '2026-11-03T10:00:00Z' },
    { name: 'api', framework: 'node' },
    { name: 'docs', framework: 'static', favorite: true, added_at: '2026-10-01T10:00:00Z' },
    { name: 'old', framework: 'laravel', enabled: false },
    { name: 'nap', framework: 'laravel', asleep: true },
  ];
  const names = (list: { name: string }[]) => list.map((s) => s.name);

  it('reads the stored choice, falling back to name', () => {
    expect(readSiteSort('recent')).toBe('recent');
    expect(readSiteSort('bogus')).toBe(DEFAULT_SITE_SORT);
    expect(readSiteSort(undefined)).toBe('name');
  });

  it('name: favorites first, then A-Z ignoring case', () => {
    expect(names(sortSites(sites, 'name'))).toEqual(['docs', 'api', 'Blog', 'nap', 'old', 'shop']);
  });

  it('recently opened: newest visit first, never-opened last by name', () => {
    const visits: Record<string, string> = { shop: '2026-11-10T09:00:00Z', api: '2026-11-11T09:00:00Z' };
    expect(names(sortSites(sites, 'recent', { lastVisit: (n) => visits[n] ?? null }))).toEqual([
      'docs',
      'api',
      'shop',
      'Blog',
      'nap',
      'old',
    ]);
  });

  it('recently added: newest first, sites without a stamp last', () => {
    expect(names(sortSites(sites, 'added'))).toEqual(['docs', 'Blog', 'shop', 'api', 'nap', 'old']);
  });

  it('running first: running, idle, asleep, disabled', () => {
    const running = new Set(['shop']);
    expect(names(sortSites(sites, 'running', { running: (n) => running.has(n) }))).toEqual([
      'docs',
      'shop',
      'api',
      'Blog',
      'nap',
      'old',
    ]);
  });

  it('framework: by label, then name', () => {
    const label = (s: { name: string }) => sites.find((x) => x.name === s.name)?.framework ?? '';
    expect(names(sortSites(sites, 'framework', { framework: label }))).toEqual([
      'docs',
      'nap',
      'old',
      'shop',
      'api',
      'Blog',
    ]);
  });

  it('leaves the input alone', () => {
    const copy = [...sites];
    sortSites(sites, 'added');
    expect(sites).toEqual(copy);
  });
});
