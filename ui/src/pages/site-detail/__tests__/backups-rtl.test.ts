// In Arabic and Persian the page showed "AM 5:07:00 ,12/31/2026" and "KB 4.9": a date or a size
// written left to right has to be isolated from the text around it.
import { act, createElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createInstance, type Resource } from 'i18next';
import { elementsIn, installMiniDom, MiniElement, propsOf } from '@/lib/__tests__/mini-dom';
import { formatWhen } from '@/lib/format';
import { localeLoaders, resources } from '@/lib/locales';

const AT = '2026-12-31T05:07:00.000Z';
const NEXT = '2026-12-31T05:25:00.000Z';
const h = vi.hoisted(() => ({ last: {} as Record<string, unknown>, nextTry: null as string | null }));

installMiniDom();
vi.mock('@/lib/envkit', () => ({
  envkit: {
    platform: 'win32',
    backup: {
      list: async () => [{ path: 'C:\\b\\shop.zip', fileName: 'shop.zip', createdAt: AT, size: 5018, databases: [{ engine: 'mysql', name: 'shop' }], automatic: true }],
      database: async () => ({ detected: { engine: 'mysql', name: 'shop', source: '.env' }, chosen: null, effective: null, available: [], running: { mysql: true, postgres: true } }),
      schedule: async () => ({ enabled: true, every: 'daily', weekday: null, time: '05:10', keep: 3, folder: null, defaultFolder: 'C:\\b', next: NEXT, nextTry: h.nextTry, running: false, last: h.last }),
      onProgress: () => () => {},
      onScheduleChanged: () => () => {},
    },
  },
}));
vi.mock('@/lib/action', () => ({ useAction: () => ({ runAction: async () => {}, isBusy: () => false }) }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {}, warning: () => {} }) }));
vi.mock('@/lib/store', async (original) => ({ ...(await original<object>()), useStore: () => ({ status: null }) }));
vi.mock('@/components/ui/ActionBar', () => ({ ActionBar: () => null }));
vi.mock('@/components/ui/Modal', () => ({ Modal: () => null }));
vi.mock('@/components/ConfirmModal', () => ({ ConfirmModal: (p: { message: string }) => createElement('output', null, p.message) }));

const { createRoot } = await import('react-dom/client');
const { I18nextProvider } = await import('react-i18next');
const { BackupsSection } = await import('../BackupsSection');

let page: MiniElement;
let root: ReturnType<typeof createRoot>;
async function show(lng: 'en' | 'ar' | 'fa') {
  Object.assign(document.documentElement, { dir: lng === 'en' ? 'ltr' : 'rtl' });
  const more = lng === 'en' ? {} : { [lng]: (await localeLoaders[lng]!()).default };
  const i18n = createInstance();
  await i18n.init({ lng, fallbackLng: 'en', resources: { ...resources, ...more } as Resource, interpolation: { escapeValue: false } });
  await act(async () => root.render(createElement(I18nextProvider, { i18n }, createElement(BackupsSection, { name: 'shop' }))));
}
const bdi = (text: string) => elementsIn(page).find((e) => e.tagName === 'BDI' && e.textContent === text);
const isolated = (iso: string) => `\u2068${formatWhen(iso)}\u2069`;

beforeEach(() => {
  h.last = { status: 'ok', at: AT, size: 5018 };
  h.nextTry = null;
  page = new MiniElement('div');
  root = createRoot(page as unknown as HTMLElement);
});
afterEach(async () => {
  await act(async () => root.unmount());
  Object.assign(document.documentElement, { dir: 'ltr' });
});

describe.each(['ar', 'fa'] as const)('Site → Backups in %s', (lng) => {
  it('isolates the date, the size and the names of a backup', async () => {
    await show(lng);
    expect(bdi(formatWhen(AT))).toBeTruthy();
    expect(propsOf(bdi('4.9 KB')!).dir).toBe('ltr');
    expect(propsOf(bdi('.env')!).dir).toBe('ltr');
    expect(page.textContent).toContain('\u2066shop\u2069');
  });

  it('isolates the last and the next date', async () => {
    await show(lng);
    expect(page.textContent).toContain(`${isolated(AT)} (\u20664.9 KB\u2069)`);
    expect(page.textContent).toContain(isolated(NEXT));
  });

  it.each(['failed', 'incomplete'])('isolates the dates of a backup that is %s', async (status) => {
    h.last = { status, at: AT, reason: 'The server is stopped.' };
    h.nextTry = NEXT;
    await show(lng);
    expect(page.textContent).toContain(`(${isolated(AT)})`);
    expect(page.textContent).toContain(isolated(NEXT));
  });

  it('isolates the date in the question before a backup is deleted', async () => {
    await show(lng);
    const remove = elementsIn(page).filter((e) => e.tagName === 'BUTTON').at(-1)!;
    await act(async () => void (propsOf(remove).onClick as () => void)());
    expect(elementsIn(page).find((e) => e.tagName === 'OUTPUT')!.textContent).toContain(isolated(AT));
  });
});

it('adds nothing in English', async () => {
  await show('en');
  expect(page.textContent).toContain(`Last automatic backup: ${formatWhen(AT)} (4.9 KB).`);
  expect(page.textContent).toContain('4.9 KB · DB: shop');
  expect(page.textContent).not.toMatch(/[\u2066-\u2069]/);
});
