// Wake is answered only once the site's dev server is up or given up on (minutes). Until then the
// page kept saying "Asleep" and "stopped", without a Stop button.
import { act, createElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { elementsIn, installMiniDom, MiniElement, propsOf } from '@/lib/__tests__/mini-dom';

const h = vi.hoisted(() => ({
  busy: new Set<string>(),
  site: {} as Record<string, unknown>,
  reads: 0,
  wake: { ok: () => {}, fail: () => {} },
  stop: [] as string[],
}));

installMiniDom();
Object.assign(MiniElement.prototype, { closest: () => null });
vi.mock('react-i18next', async (original) => {
  const api = { t: (key: string) => key, i18n: { language: 'en', dir: () => 'ltr' } };
  return { ...(await original<object>()), useTranslation: () => api, Trans: () => null };
});
vi.mock('@/lib/envkit', () => {
  // What this test is not about has no answer, and sends no event.
  const other = (key: string | symbol) => (/^on[A-Z]/.test(String(key)) ? () => () => {} : () => new Promise(() => {}));
  const rest = (known: object) => new Proxy(known, { get: (o, key) => (Reflect.has(o, key) ? Reflect.get(o, key) : other(key)) });
  const known: Record<string, unknown> = {
    platform: 'win32',
    site: rest({
      detail: async () => (h.reads++, structuredClone(h.site)),
      stopDevServer: async (name: string) => void h.stop.push(name),
    }),
    sitesActions: rest({ wake: () => new Promise<void>((ok, no) => (h.wake = { ok, fail: () => no(new Error('refused')) })) }),
  };
  return { envkit: new Proxy(known, { get: (o, key) => (Reflect.has(o, key) ? Reflect.get(o, key) : rest({})) }) };
});
vi.mock('@/lib/action', () => ({
  useAction: () => ({
    runAction: async (o: { key: string; run: () => Promise<unknown> }) => {
      h.busy.add(o.key);
      await o.run().catch(() => {});
      h.busy.delete(o.key);
    },
    isBusy: (key: string) => h.busy.has(key),
  }),
}));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {}, info: () => {} }) }));
vi.mock('@/lib/store', async (original) => ({
  ...(await original<object>()),
  useStore: () => ({ status: null, config: null, refresh: async () => {}, starting: new Set(), rowErrors: new Map(), installProgress: {} }),
}));

const { createRoot } = await import('react-dom/client');
const { MemoryRouter, Route, Routes } = await import('react-router-dom');
const { SiteDetail } = await import('@/pages/SiteDetail');

let page: MiniElement;
let root: ReturnType<typeof createRoot>;
const draw = () =>
  act(async () =>
    root.render(
      createElement(MemoryRouter, { initialEntries: ['/sites/shop'] }, createElement(Routes, null, createElement(Route, { path: '/sites/:name', element: createElement(SiteDetail) }))),
    ),
  );
const button = (label: string) => elementsIn(page).find((e) => e.tagName === 'BUTTON' && e.textContent.includes(label));
const click = (label: string) => act(async () => void (propsOf(button(label)!).onClick as () => void)());
/** Two seconds of the page's clock; the busy keys are plain data here, so it is drawn again. */
const seconds = async () => {
  await draw();
  await act(async () => void (await vi.advanceTimersByTimeAsync(2100)));
};
const asleep = {
  name: 'shop', url: 'https://shop.test', root: 'C:/p/shop', framework: 'node', isNode: true, enabled: true, asleep: true,
  devServer: { enabled: true, port: 3000, script: 'dev', runtime: 'node' }, devServerStatus: { name: 'site-shop', state: 'stopped' },
};

beforeEach(async () => {
  vi.useFakeTimers();
  Object.assign(h, { busy: new Set(), site: asleep, reads: 0, stop: [] });
  page = new MiniElement('div');
  root = createRoot(page as unknown as HTMLElement);
  await draw();
  await click('siteDetail.nav.backgroundNode');
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.useRealTimers();
});

it('shows the start and its Stop while the wake still waits for it', async () => {
  expect([!!button('sites.sleep.wake'), !!button('siteDetail.stop')]).toEqual([true, false]);
  await click('sites.sleep.wake');
  h.site = { ...asleep, asleep: false, devServerStatus: { name: 'site-shop', state: 'starting' } };
  await seconds();
  expect([!!button('sites.sleep.wake'), !!button('siteDetail.stop')]).toEqual([false, true]);
  await click('siteDetail.stop');
  expect(h.stop).toEqual(['shop']);
});

it('says asleep again when the wake is refused after all, and then stops asking', async () => {
  await click('sites.sleep.wake');
  h.site = { ...asleep, asleep: false };
  await seconds();
  expect(!!button('sites.sleep.wake')).toBe(false);
  h.site = asleep;
  await act(async () => h.wake.fail());
  await draw();
  expect(!!button('sites.sleep.wake')).toBe(true);
  const { reads } = h;
  await seconds();
  await seconds();
  expect(h.reads).toBe(reads);
});
