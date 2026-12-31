// The strip's highlight is a box placed over the measured front tab. envkitd's list came back in
// another order with the same tab in front and as many tabs, and the box stayed over the wrong one.
import { act, createElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { SshTabView } from '@shared/ssh';
import { elementsIn, installMiniDom, MiniElement, propsOf } from '@/lib/__tests__/mini-dom';

installMiniDom();
// Every character of a tab is 10 px wide, and the tabs stand side by side.
const width = (el: MiniElement) => el.textContent.length * 10;
Object.assign(MiniElement.prototype, {
  closest: () => null,
  querySelector(this: MiniElement, selector: string) {
    return selector === '[aria-selected="true"]' ? (elementsIn(this).find((e) => e.getAttribute('aria-selected') === 'true') ?? null) : null;
  },
});
Object.defineProperties(MiniElement.prototype, {
  offsetTop: { get: () => 0 },
  offsetHeight: { get: () => 40 },
  offsetWidth: { get(this: MiniElement) { return width(this); } },
  offsetLeft: {
    get(this: MiniElement) {
      const all = (this.parentNode?.childNodes ?? []) as MiniElement[];
      return all.slice(0, all.indexOf(this)).reduce((x, el) => x + width(el), 0);
    },
  },
});

vi.mock('react-i18next', async (original) => {
  const api = { t: (key: string) => key, i18n: { language: 'en', dir: () => 'ltr' } };
  return { ...(await original<object>()), useTranslation: () => api };
});
vi.mock('@/lib/envkit', () => {
  const ssh = new Proxy({} as Record<string, unknown>, {
    get: (_o, key) => (key === 'window' ? undefined : /^on[A-Z]/.test(String(key)) ? () => () => {} : () => new Promise(() => {})),
  });
  return { envkit: { platform: 'win32', ssh } };
});
vi.mock('@/lib/ssh-caps', () => ({ useSshCapsReady: () => true }));
vi.mock('@/lib/server-sources', async (original) => ({ ...(await original<object>()), loadReadySessions: async () => [] }));
vi.mock('@/lib/toast', () => {
  const toast = { error: () => {}, success: () => {}, info: () => {} };
  return { useToast: () => toast };
});
vi.mock('../TabView', () => ({ TabView: () => null }));
vi.mock('../SessionsHome', () => ({ SessionsHome: () => null, linkedView: () => null }));
vi.mock('../term-cache', () => ({ disposeKeptTerminal: () => {} }));

const { createRoot } = await import('react-dom/client');
const { MemoryRouter } = await import('react-router-dom');
const { pendingTab, sshTabs } = await import('@/lib/ssh');
const { SshSection } = await import('../SshSection');

const tab = (id: string, name: string, phase: string): SshTabView =>
  ({ ...pendingTab(id, { name, host: '127.0.0.1', port: 22, user: 'tester', auth: 'password' }), state: { phase } }) as SshTabView;
const failed = tab('a', 'failed-server', 'failed');
const connected = tab('b', 'shop', 'connected');

let page: MiniElement;
let root: ReturnType<typeof createRoot>;
const box = () => propsOf(elementsIn(page).find((e) => String(propsOf(e).className) === 'ssh-tab-glide')!).style as { transform: string; width: number };
const front = () => elementsIn(page).find((e) => e.getAttribute('aria-selected') === 'true') as unknown as { offsetLeft: number; offsetWidth: number; textContent: string };
const onTheFrontTab = () => {
  expect(front().textContent).toContain('shop');
  expect(box()).toMatchObject({ transform: `translate(${front().offsetLeft}px, 0px)`, width: front().offsetWidth });
};

beforeEach(async () => {
  page = new MiniElement('div');
  root = createRoot(page as unknown as HTMLElement);
  sshTabs.replace([failed, connected]);
  sshTabs.front('b');
  await act(async () => root.render(createElement(MemoryRouter, null, createElement(SshSection))));
});
afterEach(async () => {
  await act(async () => root.unmount());
});

it('follows the front tab when the order of the tabs changes', async () => {
  onTheFrontTab();
  await act(async () => sshTabs.replace([connected, failed]));
  onTheFrontTab();
});

it('follows the front tab when the name of a tab before it changes', async () => {
  await act(async () => sshTabs.setTitles({ a: 'old' }));
  onTheFrontTab();
});
