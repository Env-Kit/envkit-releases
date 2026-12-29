// The Dev server page showed "failed to start, open View output" while only the engine knew why
// (the script listens on a port of its own), and "failed" stayed through the next start.
import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (k: string) => k }) }));
vi.mock('@/lib/engine-i18n', () => ({ tEngine: (s: string) => s }));
vi.mock('@/components/ui/primitives', () => ({
  Callout: ({ title, children }: { title?: ReactNode; children?: ReactNode }) => createElement('div', { role: 'alert' }, title, children),
}));

const { DevServerFailure, devRestartKey, devSaveKey, devServerStarting, devServerState, devServerTone, freeDevSaveKey } = await import('../DevServerStatus');
const { portBoxValid } = await import('@/lib/port-text');

const failed = {
  name: 'site-shop',
  state: 'error',
  message: 'site-shop did not accept connections on port 5170 within 2 minutes. It started on port 43123 instead, so its script sets its own port: set Port to 43123 in Site → Run → Dev server, or take the port out of the script.',
};
const html = (status: typeof failed | undefined, state: string) => renderToStaticMarkup(createElement(DevServerFailure, { status, state }));

describe('Site → Run → Dev server', () => {
  it('says why the dev server failed', () => {
    expect(html(failed, 'error')).toContain('siteDetail.devServerFailed');
    expect(html(failed, 'error')).toContain('set Port to 43123');
    expect(html({ ...failed, message: '' }, 'error')).toContain('siteDetail.devServerFailed');
    expect(html({ ...failed, state: 'running' }, 'running')).toBe('');
  });

  it('is starting, not failed, while the next start runs', () => {
    const state = devServerState(failed, true);
    expect([state, devServerTone(state), html(failed, state)]).toEqual(['starting', 'starting', '']);
    expect(devServerState(failed, false)).toBe('error');
    expect(devServerState(undefined, false)).toBe('stopped');
    expect(devServerTone('stopped')).toBe('stopped');
  });

  it('is starting during a restart and a save that starts it, not during one that only stores', () => {
    const during = (key: string) => devServerStarting('shop', (k) => k === key);
    expect(during(devRestartKey('shop'))).toBe(true);
    expect(during(devSaveKey('shop', true))).toBe(true);
    expect(during(devSaveKey('shop', false))).toBe(false);
    expect(during(devSaveKey('other', true))).toBe(false);
  });

  it('lets one more save through while a start is under way, and none beside a save that only stores', () => {
    const busy = new Set<string>();
    const free = (starts: boolean) => freeDevSaveKey('shop', starts, (k) => busy.has(k));
    const first = free(true)!;
    busy.add(first);
    const second = free(true)!;
    expect(second).not.toBe(first);
    expect(free(false)).toBe(devSaveKey('shop', false));
    busy.add(second);
    expect(free(true)).toBe(null);
    busy.delete(first);
    expect([free(true), devServerStarting('shop', (k) => busy.has(k))]).toEqual([first, true]);
    expect([freeDevSaveKey('shop', true, (k) => k === devSaveKey('shop', false)), freeDevSaveKey('shop', false, (k) => k === devSaveKey('shop', false))]).toEqual([null, null]);
  });

  it('keeps the saves of two sites apart whose names differ by what a key adds', () => {
    const keys = (site: string) => {
      const busy = new Set<string>();
      for (let key = freeDevSaveKey(site, true, (k) => busy.has(k)); key; key = freeDevSaveKey(site, true, (k) => busy.has(k))) busy.add(key);
      return [...busy, devSaveKey(site, false)];
    };
    expect(keys('shop')).toHaveLength(3);
    for (const other of ['shop-next', 'start-shop']) {
      expect(keys('shop').filter((key) => keys(other).includes(key)), other).toEqual([]);
      expect(devServerStarting('shop', (k) => keys(other).includes(k)), other).toBe(false);
    }
  });

  it('takes the port the engine tells the user to set', () => {
    for (const port of ['1024', '3000', '43123', '65535']) expect(portBoxValid(port, 1024), port).toBe(true);
    for (const port of ['80', '1023', '65536', '3000x']) expect(portBoxValid(port, 1024), port).toBe(false);
    expect(portBoxValid('80')).toBe(true);
  });
});
