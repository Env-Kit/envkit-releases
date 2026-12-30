// How often the update notice comes by itself (general.update_notices), with the notice itself:
// what it writes down, and what a restart of the window finds.
import { act, createElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { elementsIn, installMiniDom, MiniElement, propsOf } from '@/lib/__tests__/mini-dom';

const h = vi.hoisted(() => ({
  update: {} as Record<string, unknown>,
  choice: undefined as string | undefined,
  windowHidden: false,
  stored: new Map<string, string>(),
  events: new Map<string, () => void>(),
}));

installMiniDom();
vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en' } }) }));
vi.mock('motion/react', async () => {
  const { createElement: el } = await import('react');
  return {
    AnimatePresence: ({ children }: { children?: unknown }) => children ?? null,
    motion: { section: (p: { children?: never }) => el('section', null, p.children), div: () => null },
  };
});
vi.mock('@/lib/envkit', () => ({ envkit: { update: {}, shell: {} } }));
vi.mock('@/lib/analytics', () => ({ track: () => {} }));
vi.mock('@/components/DownloadLatestButton', () => ({ canDownloadLatest: () => false, openLatestDownload: async () => {} }));
vi.mock('@/lib/store', () => ({ useStore: () => ({ config: { general: { update_notices: h.choice } } }) }));
vi.mock('@/lib/use-document-hidden', () => ({ useDocumentHidden: () => h.windowHidden }));
vi.mock('@/lib/use-update-status', () => ({
  setUpdateEngaged: () => {},
  useUpdateStatus: () => ({ current: '1.0.17', supported: true, engaged: false, status: h.update }),
}));

const { createRoot } = await import('react-dom/client');
const { OPEN_UPDATE_EVENT, UpdateNotice } = await import('../UpdateNotice');

const DAY = 24 * 60 * 60 * 1000;
let page: MiniElement;
let root: ReturnType<typeof createRoot> | null = null;
const draw = () => act(async () => root!.render(createElement(UpdateNotice, { key: 'notice' })));
const status = async (next: Record<string, unknown>) => {
  h.update = next;
  // The status hook is mocked, so a new element is what draws the notice again.
  await draw();
};
const offer = (version: string, more: object = {}) => status({ state: 'available', version, ...more });
const shown = () => elementsIn(page).some((e) => e.tagName === 'SECTION');
const later = () =>
  act(async () => {
    const button = elementsIn(page).find((e) => e.tagName === 'BUTTON' && e.textContent.includes('update.later'))!;
    (propsOf(button).onClick as () => void)();
  });
const close = async () => {
  await act(async () => root?.unmount());
  root = null;
};
const restart = async () => {
  await close();
  h.update = { state: 'idle' };
  page = new MiniElement('div');
  root = createRoot(page as unknown as HTMLElement);
  await draw();
};

beforeEach(async () => {
  vi.useFakeTimers({ now: Date.UTC(2026, 11, 30, 12) });
  Object.assign(h, { choice: 'weekly', windowHidden: false });
  h.stored.clear();
  vi.stubGlobal('localStorage', {
    getItem: (k: string) => h.stored.get(k) ?? null,
    setItem: (k: string, v: string) => void h.stored.set(k, v),
    removeItem: (k: string) => void h.stored.delete(k),
  });
  Object.assign(window, {
    addEventListener: (type: string, fn: () => void) => void h.events.set(type, fn),
    removeEventListener: (type: string) => void h.events.delete(type),
  });
  await restart();
});
afterEach(async () => {
  await close();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
const pass = (ms: number) => vi.setSystemTime(Date.now() + ms);

it('once a week: after Later the next versions wait, over a restart, then the newest one shows', async () => {
  await offer('1.0.18');
  expect(shown()).toBe(true);
  pass(DAY);
  await later();
  expect(shown()).toBe(false);
  await offer('1.0.19');
  expect(shown()).toBe(false);
  pass(6 * DAY);
  await restart();
  await offer('1.0.19');
  expect(shown()).toBe(false); // seven days after it came up, six after Later
  pass(DAY);
  await restart();
  await offer('1.0.20');
  expect(shown()).toBe(true);
});

it('once a week: the notice stays up through the hourly check, and is not back after a restart', async () => {
  await offer('1.0.18');
  pass(DAY / 24);
  await status({ state: 'checking' });
  await offer('1.0.18');
  expect(shown()).toBe(true);
  await restart();
  await offer('1.0.18');
  expect(shown()).toBe(false);
});

it('once a week: a week without a restart is over too', async () => {
  await offer('1.0.18');
  await later();
  pass(7 * DAY);
  await status({ state: 'checking' });
  await offer('1.0.19');
  expect(shown()).toBe(true);
});

it('once a week: a clock set back does not keep the notice away', async () => {
  await offer('1.0.18');
  await later();
  pass(-30 * DAY);
  await restart();
  await offer('1.0.18');
  expect(shown()).toBe(true);
});

it('once a week: a notice nobody could see does not count', async () => {
  h.windowHidden = true;
  await offer('1.0.18');
  expect(h.stored.size).toBe(0);
  h.windowHidden = false;
  await draw();
  expect(shown()).toBe(true);
  expect(h.stored.size).toBe(1);
});

it('only required updates: the chip and a download the user starts still open it, until Later', async () => {
  h.choice = 'required';
  await offer('1.0.18');
  expect(shown()).toBe(false);
  await act(async () => h.events.get(OPEN_UPDATE_EVENT)!());
  expect(shown()).toBe(true);
  await later();
  await offer('1.0.19');
  expect(shown()).toBe(false);
  await status({ state: 'downloading', percent: 1, transferred: 1, total: 100, bytesPerSecond: 1 });
  await status({ state: 'downloaded', version: '1.0.19' });
  expect(shown()).toBe(true);
});

it('a download the user started is ready to install after the window was loaded again, until Later', async () => {
  for (const choice of ['weekly', 'required']) {
    h.choice = choice;
    await restart();
    await status({ state: 'downloading', percent: 1, transferred: 1, total: 100, bytesPerSecond: 1 });
    await restart();
    await status({ state: 'downloaded', version: '1.0.18' });
    expect(shown()).toBe(true);
    await later();
    await restart();
    await status({ state: 'downloaded', version: '1.0.18' });
    expect(shown()).toBe(false);
  }
});

it('an offer that went away takes its notice along: the next version follows the choice', async () => {
  await offer('1.0.18');
  await status({ state: 'not-available' });
  await offer('1.0.19');
  expect(shown()).toBe(false);
  h.choice = 'required';
  await act(async () => h.events.get(OPEN_UPDATE_EVENT)!());
  expect(shown()).toBe(true);
  await status({ state: 'not-available' });
  await offer('1.0.20');
  expect(shown()).toBe(false);
});

it('every update: Later hides that version until a restart, the next one shows at once', async () => {
  h.choice = undefined;
  await offer('1.0.18');
  await later();
  expect(shown()).toBe(false);
  await offer('1.0.19');
  expect(shown()).toBe(true);
  await later();
  await restart();
  await offer('1.0.19');
  expect(shown()).toBe(true);
});

it('a required update shows at once in every choice, right after another was put off', async () => {
  for (const choice of ['all', 'weekly', 'required']) {
    h.choice = 'all';
    await restart();
    await offer('1.0.18');
    await later();
    h.choice = choice;
    await offer('1.0.19', { required: true });
    expect(shown()).toBe(true);
    await status({ state: 'downloaded', version: '1.0.19', required: true });
    expect(shown()).toBe(true);
  }
});
