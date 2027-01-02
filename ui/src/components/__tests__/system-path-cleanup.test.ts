// The dialog and the list on the Tools page show the same old System Path lines. The list kept the
// ones the dialog had removed, and cleaning them up again was refused.
import { act, createElement, Fragment, type ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { elementsIn, installMiniDom, propsOf, type MiniElement } from '@/lib/__tests__/mini-dom';

installMiniDom();
const env = vi.hoisted(() => ({ machinePath: vi.fn(), cleanMachinePath: vi.fn() }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock('react-i18next', async (original) => ({ ...(await original<object>()), useTranslation: () => ({ t: (key: string) => key }) }));
vi.mock('@/lib/envkit', () => ({ envkit: { platform: 'win32', env } }));
vi.mock('@/lib/toast', () => ({ useToast: () => toast }));
vi.mock('@/lib/seen-feature', () => ({ useSeenFeature: () => ({ seen: true, markSeen() {} }) }));
vi.mock('@/components/ui/Modal', () => ({
  Modal: ({ open, children }: { open: boolean; children: ReactNode }) => (open ? createElement('section', { 'data-dialog': true }, children) : null),
}));

const { createRoot } = await import('react-dom/client');
const { SystemPathCleanupDialog, SystemPathCleanupSection, requestSystemPathCheck } = await import('../SystemPathCleanup');

const line = (version: string) => ({ entry: `C:\\envkit\\services\\php\\${version}`, path: `C:\\envkit\\services\\php\\${version}`, exists: true });
const [old, older] = [line('8.3.37'), line('8.2.1')];
let events: EventTarget;
let page: MiniElement;
let root: ReturnType<typeof createRoot>;

const lists = (within: MiniElement) => elementsIn(within).filter((e) => propsOf(e)?.['aria-label'] === 'settings.environment.systemPath.listLabel');
const lines = (list: MiniElement) => elementsIn(list).filter((e) => propsOf(e)?.dir === 'ltr').map((e) => propsOf(e)!.children);
const dialog = () => elementsIn(page).find((e) => propsOf(e)?.['data-dialog']);
const cleanUp = async (within: MiniElement) => {
  const button = elementsIn(within).map((e) => propsOf(e)).find((p) => p && typeof p.onClick === 'function')!;
  await act(async () => (button.onClick as () => void)());
};

beforeEach(async () => {
  vi.clearAllMocks();
  events = new EventTarget();
  for (const name of ['addEventListener', 'removeEventListener', 'dispatchEvent'] as const) {
    vi.stubGlobal(name, events[name].bind(events));
  }
  env.machinePath.mockResolvedValue({ supported: true, entries: [old, older] });
  page = document.createElement('div') as unknown as MiniElement;
  root = createRoot(page as unknown as HTMLElement);
  await act(async () => root.render(createElement(Fragment, null, createElement(SystemPathCleanupSection), createElement(SystemPathCleanupDialog))));
  await act(async () => requestSystemPathCheck());
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

describe('the old System Path lines', () => {
  it('leave the list on the Tools page when the dialog removed them, without a second read', async () => {
    expect(lists(page).map(lines)).toEqual([[old.entry, older.entry], [old.entry, older.entry]]);
    env.machinePath.mockRejectedValue(new Error('not connected'));
    env.cleanMachinePath.mockResolvedValue({ supported: true, entries: [older], removed: [old.entry] });
    await cleanUp(dialog()!);
    expect(lists(page).map(lines)).toEqual([[older.entry], [older.entry]]);
    expect(toast.success).toHaveBeenCalledTimes(1);
  });

  it('that were gone already leave both lists, and nothing says they were removed', async () => {
    env.cleanMachinePath.mockResolvedValue({ supported: true, entries: [], removed: [] });
    await cleanUp(dialog()!);
    expect(lists(page)).toEqual([]);
    expect(dialog()).toBeUndefined();
    expect(toast.success).not.toHaveBeenCalled();
    expect(toast.error).not.toHaveBeenCalled();
  });
});
