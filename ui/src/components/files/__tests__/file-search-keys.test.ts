// The search mounted for real: its Stop button, and keys an input method uses.
import { act, createElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { elementsIn, installMiniDom, propsOf, type MiniElement } from '@/lib/__tests__/mini-dom';

installMiniDom();
vi.mock('react-i18next', async (original) => ({ ...(await original<object>()), useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'en', dir: () => 'ltr' } }) }));

const { createRoot } = await import('react-dom/client');
const { FileSearch } = await import('../FileSearch');

const stop = vi.fn();
const onClose = vi.fn();
let page: MiniElement;
let root: ReturnType<typeof createRoot>;

beforeEach(async () => {
  page = document.createElement('div') as unknown as MiniElement;
  root = createRoot(page as unknown as HTMLElement);
  const search = { text: 'erp', setText() {}, state: { root: '/www', query: 'erp', hits: [], folders: 3, unreadable: 0, end: null, error: null }, run() {}, stop };
  await act(async () => root.render(createElement(FileSearch, { search, here: '/www', onGo() {}, onClose })));
  stop.mockClear();
  onClose.mockClear();
});
afterEach(async () => act(async () => root.unmount()));

const props = (match: (p: Record<string, unknown>) => boolean) => elementsIn(page).map((e) => propsOf(e) as Record<string, unknown>).find((p) => p && match(p))!;

describe('FileSearch, mounted', () => {
  it('Stop does not submit the form, whose submit button it becomes', () => {
    const preventDefault = vi.fn();
    (props((p) => p.type === 'button' && !p['aria-label']).onClick as (e: object) => void)({ preventDefault });
    expect(stop).toHaveBeenCalledTimes(1);
    expect(preventDefault).toHaveBeenCalledTimes(1);
  });

  it('leaves the keys of an input method alone', () => {
    const key = props((p) => p.role === 'search').onKeyDown as (e: object) => void;
    const e = (isComposing: boolean) => ({ key: 'Escape', nativeEvent: { isComposing }, preventDefault() {}, stopPropagation() {} });
    key(e(true));
    expect(onClose).not.toHaveBeenCalled();
    key(e(false));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
