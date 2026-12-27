import { describe, expect, it } from 'vitest';

(globalThis as unknown as { document: unknown }).document ??= { documentElement: {} };
(globalThis as unknown as { window: unknown }).window ??= { envkit: {} };

const { leavesPage } = await import('../LeaveGuard');

describe('leaving a page with unsaved edits', () => {
  it('is another path, not another query or tab of the same page', () => {
    expect(leavesPage('/sites', '#/files')).toBe(true);
    expect(leavesPage({ pathname: '/sites/shop' }, '#/sites')).toBe(true);
    expect(leavesPage('/', '#/files?tab=2')).toBe(true);
    expect(leavesPage('/files?tab=2', '#/files')).toBe(false);
    expect(leavesPage({ search: '?tab=2' }, '#/files')).toBe(false);
    expect(leavesPage('/', '')).toBe(false);
  });
});
