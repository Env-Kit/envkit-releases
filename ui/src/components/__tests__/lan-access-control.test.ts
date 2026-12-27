import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/action', () => ({ useAction: () => ({ runAction: () => {} }) }));
vi.mock('@/lib/envkit', () => ({ envkit: {} }));
vi.mock('@/lib/store', () => ({ useStore: () => ({ config: null, refresh: () => {} }) }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
vi.mock('@/lib/analytics', () => ({ trackSettingChange: () => {} }));

const { LanAccessControl } = await import('../LanAccessControl');

// Settings → Ports mounts the switch after the ports load, when opening the tab has
// already marked it seen. No localStorage here, so the feature reads as seen.
describe('LanAccessControl new-feature dot', () => {
  const dot = 'role="img"';

  it('shows on a first look its parent recorded before the seen mark', () => {
    expect(renderToStaticMarkup(createElement(LanAccessControl, { firstLook: true }))).toContain(dot);
  });

  it('stays away once the feature was seen', () => {
    expect(renderToStaticMarkup(createElement(LanAccessControl))).not.toContain(dot);
  });
});
