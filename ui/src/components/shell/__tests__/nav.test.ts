import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { NAV_GROUPS, SETTINGS_ITEM, SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX, isNavActive, sitesBadge } from '../nav';
import { extensions } from '@extensions';
import { resources } from '../../../lib/locales';

const navTargets = [...NAV_GROUPS.flatMap((g) => g.items.map((i) => i.to)), SETTINGS_ITEM.to];

/**
 * Top-level routes declared in App.tsx and by an extension. Detail routes like /sites/:name are
 * excluded; an optional trailing param (/databases/:view?) counts as its page.
 */
function appRoutes(): string[] {
  const app = readFileSync(join(__dirname, '../../../App.tsx'), 'utf8');
  return [
    ...new Set(
      [...app.matchAll(/<Route path="([^"]+)"/g)]
        .map((m) => m[1])
        .concat(extensions.pages.flatMap((p) => p.routes.map((r) => r.path)).filter((r) => r.split('/').length === 2 || r.includes('?')))
        .map((r) => r.replace(/\/:[^/]+\?$/, ''))
        // '*' is the catch-all that sends an unknown route to the Dashboard, not a page.
        .filter((p) => !p.includes(':') && p !== '*'),
    ),
  ];
}

function lookup(key: string): unknown {
  return key.split('.').reduce<unknown>((o, k) => (o as Record<string, unknown>)?.[k], resources.en.translation);
}

describe('sidebar nav groups', () => {
  it('links every top-level route exactly once', () => {
    expect([...navTargets].sort()).toEqual([...appRoutes()].sort());
    expect(new Set(navTargets).size).toBe(navTargets.length);
  });

  it('keeps Settings out of the groups', () => {
    expect(NAV_GROUPS.flatMap((g) => g.items).some((i) => i.to === SETTINGS_ITEM.to)).toBe(false);
  });

  it('has a label for every group but the home group, and every key resolves', () => {
    expect(NAV_GROUPS[0].labelKey).toBeUndefined();
    for (const g of NAV_GROUPS.slice(1)) expect(typeof lookup(g.labelKey!)).toBe('string');
    for (const item of [...NAV_GROUPS.flatMap((g) => g.items), SETTINGS_ITEM]) {
      expect(typeof lookup(item.key)).toBe('string');
      if (item.badge) expect(typeof lookup(item.badge)).toBe('string');
    }
  });
});

describe('sitesBadge', () => {
  it('flags a boot error regardless of the count', () => {
    expect(sitesBadge(3, true)).toEqual({ text: '!', tone: 'danger' });
    expect(sitesBadge(null, true)).toEqual({ text: '!', tone: 'danger' });
  });

  it('shows nothing while loading or with no sites', () => {
    expect(sitesBadge(null, false)).toBeNull();
    expect(sitesBadge(0, false)).toBeNull();
  });

  it('shows the count, capped for very large numbers', () => {
    expect(sitesBadge(7, false)).toEqual({ text: '7', tone: 'neutral' });
    expect(sitesBadge(1200, false)).toEqual({ text: '999+', tone: 'neutral' });
  });
});

describe('isNavActive', () => {
  it('matches the dashboard exactly and other items by prefix', () => {
    expect(isNavActive('/', '/')).toBe(true);
    expect(isNavActive('/', '/sites')).toBe(false);
    expect(isNavActive('/sites', '/sites/blog')).toBe(true);
    expect(isNavActive('/sites', '/sitesx')).toBe(false);
  });
});

describe('sidebar width', () => {
  const sidebar = readFileSync(join(__dirname, '..', 'Sidebar.tsx'), 'utf8');
  const footer = readFileSync(join(__dirname, '..', 'SupportCard.tsx'), 'utf8');

  it('draws the rail at SIDEBAR_WIDTH_PX (the title bar reads the same number)', () => {
    expect(SIDEBAR_WIDTH_PX).toBeGreaterThanOrEqual(208);
    expect(SIDEBAR_WIDTH_PX).toBeLessThanOrEqual(216);
    expect(sidebar).toContain(`'w-[${SIDEBAR_WIDTH_PX / 16}rem]'`);
    expect(sidebar).toContain("collapsed ? 'w-16'");
    expect(SIDEBAR_COLLAPSED_PX).toBe(64);
  });

  it('keeps every row and footer button 30 px tall (the touch-target floor), labels 13 px', () => {
    expect(sidebar).toMatch(/'relative flex h-\[30px\] w-full cursor-pointer[^']*text-\[0\.8125rem\]/);
    expect(footer).toMatch(/'group relative flex h-\[30px\] shrink-0 cursor-pointer/);
    expect(footer).toContain("collapsed ? 'w-full' : 'w-7'");
  });
});

describe('foldable section groups', () => {
  it('reads only known, labelled group ids and survives junk', async () => {
    const { parseFoldedGroups } = await import('../nav');
    expect([...parseFoldedGroups(null)]).toEqual([]);
    expect([...parseFoldedGroups('not json')]).toEqual([]);
    expect([...parseFoldedGroups('{"a":1}')]).toEqual([]);
    // 'home' has no label (never foldable); 'gone' is not a group; 'live' is part of 'more' now.
    expect([...parseFoldedGroups('["debug","home","gone",3,"live"]')].sort()).toEqual(['debug', 'more']);
  });

  it('toggles without mutating the old set', async () => {
    const { toggleFoldedGroup } = await import('../nav');
    const a = new Set(['debug']);
    const b = toggleFoldedGroup(a, 'live');
    expect([...a]).toEqual(['debug']);
    expect([...b].sort()).toEqual(['debug', 'live']);
    expect([...toggleFoldedGroup(b, 'debug')]).toEqual(['live']);
  });

  it('a folded group keeps showing the page you are on', async () => {
    const { shownGroupItems } = await import('../nav');
    const debug = NAV_GROUPS.find((g) => g.id === 'debug')!.items;
    expect(shownGroupItems(debug, false, '/logs')).toEqual(debug);
    expect(shownGroupItems(debug, true, '/')).toEqual([]);
    expect(shownGroupItems(debug, true, '/logs/nginx').map((i) => i.to)).toEqual(['/logs']);
  });
});
