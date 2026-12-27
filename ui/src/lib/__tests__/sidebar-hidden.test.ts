import { describe, expect, it, vi } from 'vitest';

// The entries that can be hidden come from an extension: a made-up one.
vi.mock('@extensions', () => ({ extensions: { nav: [{ to: '/extra', key: 'nav.extra', icon: 'server', hideable: true }, { to: '/fixed', key: 'nav.fixed', icon: 'server' }] } }));

import { parseHiddenNav, toggleHiddenNav } from '../sidebar-hidden';

describe('sidebar hidden entries', () => {
  it('reads only known routes and survives bad input', () => {
    expect(parseHiddenNav(null)).toEqual([]);
    expect(parseHiddenNav('nope')).toEqual([]);
    expect(parseHiddenNav('["/extra","/sites","/fixed",3]')).toEqual(['/extra']);
  });
  it('no longer hides AI, even when an older build saved it', () => {
    expect(parseHiddenNav('["/ai","/extra"]')).toEqual(['/extra']);
  });
  it('toggles a route', () => {
    expect(toggleHiddenNav([], '/ai')).toEqual(['/ai']);
    expect(toggleHiddenNav(['/ai', '/extra'], '/ai')).toEqual(['/extra']);
  });
});
