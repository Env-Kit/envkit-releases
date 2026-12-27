import { describe, expect, it, vi } from 'vitest';

// The renderer suite has no `@/` alias or DOM; Modal's UI imports aren't under test.
vi.mock('@/components/ui/DiscardChangesPrompt', () => ({ DiscardChangesPrompt: () => null }));
vi.mock('@/lib/gpu', () => ({ isLiteMode: () => true }));
vi.mock('@/lib/use-backdrop-dismiss', () => ({ useBackdropDismiss: () => ({}) }));
vi.mock('@/lib/use-dialog-motion', () => ({ useDialogMotion: () => ({ overlay: {}, panel: {} }) }));
vi.mock('@/lib/utils', () => ({ cn: () => '' }));
vi.mock('@/components/Icon', () => ({ Icon: () => null }));

const { trapTabIndex } = await import('../Modal');

describe('trapTabIndex', () => {
  it('wraps Tab from the last item to the first, and Shift+Tab from the first to the last', () => {
    expect(trapTabIndex(3, 2, false)).toBe(0);
    expect(trapTabIndex(3, 0, true)).toBe(2);
  });

  it('lets the browser move focus between items in the middle', () => {
    expect(trapTabIndex(3, 1, false)).toBeNull();
    expect(trapTabIndex(3, 1, true)).toBeNull();
    expect(trapTabIndex(3, 0, false)).toBeNull();
  });

  it('pulls focus back in when it is on the panel itself or outside the dialog', () => {
    expect(trapTabIndex(3, -1, false)).toBe(0);
    expect(trapTabIndex(3, -1, true)).toBe(2);
  });

  it('keeps focus on the panel when nothing inside is focusable', () => {
    expect(trapTabIndex(0, -1, false)).toBe(0);
  });
});
