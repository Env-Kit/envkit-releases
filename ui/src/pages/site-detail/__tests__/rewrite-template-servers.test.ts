// Apache's config follows the site's rewrite template, but the page kept the list and its Save
// button off on Apache and sent people to nginx, so ThinkPHP could not be picked there.
import { act, createElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { elementsIn, installMiniDom, MiniElement, propsOf } from '@/lib/__tests__/mini-dom';

type List = { ariaLabel?: string; disabled?: boolean; options: { value: string }[]; onChange: (value: string) => void };
const h = vi.hoisted(() => ({
  server: 'apache',
  site: {} as Record<string, unknown>,
  lists: new Map<string, unknown>(),
  saved: [] as unknown[],
}));

installMiniDom();
Object.assign(MiniElement.prototype, { closest: () => null });
vi.mock('react-i18next', async (original) => {
  const api = { t: (key: string) => key, i18n: { language: 'en', dir: () => 'ltr' } };
  return { ...(await original<object>()), useTranslation: () => api, Trans: () => null };
});
vi.mock('@/components/ui/Dropdown', async (original) => ({
  ...(await original<object>()),
  Dropdown: (props: List) => (h.lists.set(props.ariaLabel ?? '', props), null),
}));
vi.mock('@/lib/envkit', () => {
  // What this test is not about has no answer, and sends no event.
  const other = (key: string | symbol) => (/^on[A-Z]/.test(String(key)) ? () => () => {} : () => new Promise(() => {}));
  const rest = (known: object) => new Proxy(known, { get: (o, key) => (Reflect.has(o, key) ? Reflect.get(o, key) : other(key)) });
  const known: Record<string, unknown> = {
    platform: 'win32',
    site: rest({ detail: async () => structuredClone(h.site) }),
    sitesActions: rest({ setRewrite: async (name: string, patch: object) => void h.saved.push([name, patch]) }),
  };
  return { envkit: new Proxy(known, { get: (o, key) => (Reflect.has(o, key) ? Reflect.get(o, key) : rest({})) }) };
});
vi.mock('@/lib/action', () => ({
  useAction: () => ({ runAction: async (o: { run: () => Promise<unknown> }) => void (await o.run()), isBusy: () => false }),
}));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {}, info: () => {} }) }));
vi.mock('@/lib/store', async (original) => ({
  ...(await original<object>()),
  useStore: () => ({
    status: null, config: { general: { web_server: h.server } }, refresh: async () => {}, starting: new Set(), rowErrors: new Map(), installProgress: {},
  }),
}));

const { createRoot } = await import('react-dom/client');
const { MemoryRouter, Route, Routes } = await import('react-router-dom');
const { SiteDetail } = await import('@/pages/SiteDetail');
const { hasUnsavedEdits } = await import('@/lib/dirty-guard');

let page: MiniElement;
let root: ReturnType<typeof createRoot>;
const button = (label: string) => elementsIn(page).find((e) => e.tagName === 'BUTTON' && e.textContent.includes(label))!;
const click = (label: string) => act(async () => void (propsOf(button(label)).onClick as () => void)());
const templates = () => h.lists.get('siteDetail.rewriteTemplateAria') as List;
const draw = async (server: string, site: object = {}) => {
  Object.assign(h, { server, site: { name: 'shop', hostname: 'shop.test', aliases: [], url: 'https://shop.test', root: 'C:/p/shop', framework: 'generic', enabled: true, ...site } });
  await act(async () =>
    root.render(
      createElement(MemoryRouter, { initialEntries: ['/sites/shop'] }, createElement(Routes, null, createElement(Route, { path: '/sites/:name', element: createElement(SiteDetail) }))),
    ),
  );
};
const open = async (server: string, site: object = {}) => {
  await draw(server, site);
  await click('siteDetail.tabRewrites');
};

beforeEach(() => {
  h.lists.clear();
  h.saved = [];
  page = new MiniElement('div');
  root = createRoot(page as unknown as HTMLElement);
});
afterEach(() => act(async () => root.unmount()));

// The directives box is off outside nginx. The engine checks what it is sent, so a stored line it
// refuses would keep the template from being saved, with no way to edit that line there.
const EXTRA = 'location = /x { return 200; }';
it.each([
  ['nginx', { rewrite: 'thinkphp', nginx_extra: EXTRA }],
  ['apache', { rewrite: 'thinkphp' }],
  ['caddy', { rewrite: 'thinkphp' }],
  ['frankenphp', { rewrite: 'thinkphp' }],
])('saves the ThinkPHP template on %s', async (server, patch) => {
  await open(server, { nginx_extra: EXTRA });
  expect(templates().disabled).toBe(false);
  expect(templates().options.map((o) => o.value)).toContain('thinkphp');
  await act(async () => templates().onChange('thinkphp'));
  expect(propsOf(button('siteDetail.saveAndApply')).disabled).toBeFalsy();
  await click('siteDetail.saveAndApply');
  expect(h.saved).toEqual([['shop', patch]]);
});

it('keeps the template off on Apache while the site has its own config file', async () => {
  await open('apache', { custom_config: true });
  expect(templates().disabled).toBe(true);
  expect(propsOf(button('siteDetail.saveAndApply')).disabled).toBe(true);
});

it('still counts directives as unsaved when the server changed before the save', async () => {
  await open('nginx');
  const box = elementsIn(page).find((e) => e.tagName === 'TEXTAREA')!;
  await act(async () => void (propsOf(box).onChange as (e: unknown) => void)({ target: { value: 'add_header X-Test 1;' } }));
  await draw('caddy');
  await click('siteDetail.saveAndApply');
  expect(h.saved).toEqual([['shop', { rewrite: 'laravel' }]]);
  expect(hasUnsavedEdits()).toBe(true);
  await draw('nginx');
  await click('siteDetail.saveAndApply');
  expect(hasUnsavedEdits()).toBe(false);
});
