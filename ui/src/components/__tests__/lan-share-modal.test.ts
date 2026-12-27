import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

const hookCalls = vi.hoisted(() => [] as unknown[][]);

vi.mock('@/lib/use-backdrop-dismiss', () => ({
  useBackdropDismiss: (...args: unknown[]) => {
    hookCalls.push(args);
    return { backdropProps: {}, panelProps: {}, confirmingDiscard: false };
  },
}));
vi.mock('@/lib/use-dialog-motion', () => ({ useDialogMotion: () => ({ overlay: {}, panel: {} }) }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
vi.mock('@/lib/envkit', () => ({ envkit: {} }));
vi.mock('@/lib/store', () => ({ useStore: () => ({ config: null, refresh: () => {} }) }));
vi.mock('@/lib/analytics', () => ({ trackSettingChange: () => {} }));

const { LanShareButton, LanShareModal } = await import('../LanShareModal');

// #185: this panel is informational. Its address picker must not arm "Discard changes?".
describe('LanShareModal', () => {
  it('tells its dialog there is nothing to lose', () => {
    // Closed: Modal reads `document` when open, and this suite has no DOM.
    renderToStaticMarkup(createElement(LanShareModal, { open: false, onClose: () => {} }));
    expect(hookCalls.at(-1)?.[2]).toEqual({ guardChanges: false });
  });
});

// #186: the toolbar button on Sites moved to Settings → Ports.
describe('LanShareButton', () => {
  it('offers the dialog and keeps it closed until asked', () => {
    const html = renderToStaticMarkup(createElement(LanShareButton));
    expect(html).toContain('lanShare.openDialog');
    expect(html).not.toContain('lanShare.title');
  });
});
