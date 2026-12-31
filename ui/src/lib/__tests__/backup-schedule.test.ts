import i18next from 'i18next';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it, vi } from 'vitest';
import type { SiteBackupProblem, SiteBackupSchedule } from '@shared/ipc';
import { backupProblemText, backupTrouble } from '../backup-schedule';
import { resources } from '../locales';

const problems: SiteBackupProblem[] = [
  { code: 'folderMissing', message: '', folder: 'E:\\Backups\\shop' },
  { code: 'folderSilent', message: '', folder: '\\\\nas\\backups\\shop' },
  { code: 'diskFull', message: '', folder: '/mnt/usb/shop', free: 1_200_000_000, need: 4_600_000_000 },
  { code: 'diskFilled', message: '', folder: '/mnt/usb/shop' },
  { code: 'tooLong', message: '', hours: 6 },
  { code: 'other', message: 'Failed to dump database "shop"' },
  { code: 'siteSilent', message: '', folder: '/mnt/work/shop' },
];

describe('an automatic backup', () => {
  it('has a text for every reason it can fail for, with every value filled in', async () => {
    const i = i18next.createInstance();
    await i.init({ resources, lng: 'en', fallbackLng: false, interpolation: { escapeValue: false } });
    const texts = problems.map((p) => {
      const { key, params } = backupProblemText(p);
      expect(i.exists(key)).toBe(true);
      return i.t(key, params);
    });
    for (const text of texts) expect(text).not.toMatch(/\{\{/);
    expect(texts[1]).toContain('\\\\nas\\backups\\shop');
    expect(texts[2]).toContain('1.2 GB free, about 4.6 GB needed');
    expect(texts[5]).toBe('Failed to dump database "shop"');
  });

  it('needs attention while it is on and the last one is not complete', () => {
    const s = (enabled: boolean, status: 'ok' | 'incomplete' | 'failed' | null) => ({ enabled, last: status && { status, at: '' } }) as SiteBackupSchedule;
    expect([s(true, 'ok'), s(true, null), s(false, 'failed'), null].map(backupTrouble)).toEqual([false, false, false, false]);
    expect([s(true, 'failed'), s(true, 'incomplete')].map(backupTrouble)).toEqual([true, true]);
  });

  it('goes through the bridge: read, saved, and told about', async () => {
    const calls: { name: string; params: unknown }[] = [];
    let push: (e: { payload: unknown }) => void = () => {};
    const win: Record<string, unknown> = {
      __TAURI__: {
        core: {
          invoke: async (_cmd: string, args: { name: string; params: unknown }) => {
            calls.push({ name: args.name, params: args.params });
            return { enabled: true };
          },
        },
        event: { listen: async (_name: string, cb: typeof push) => ((push = cb), () => {}) },
      },
      dispatchEvent: () => true,
    };
    const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
    const ctx = { window: win, navigator: { userAgent: 'node' }, localStorage: { setItem() {}, getItem: () => null }, console, setTimeout: () => 0, clearTimeout() {}, TextEncoder, TextDecoder, URL, Promise };
    vm.createContext(ctx);
    vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
    const api = (win as { __raw: Pick<Window['envkit'], 'backup'> }).__raw;
    await api.backup.schedule('shop', { check: true });
    await api.backup.setSchedule('shop', { folder: null });
    const mine = calls.filter((c) => c.name.startsWith('backup.'));
    expect(JSON.parse(JSON.stringify(mine))).toEqual([
      { name: 'backup.schedule', params: { name: 'shop', check: true } },
      { name: 'backup.setSchedule', params: { name: 'shop', folder: null } },
    ]);
    const heard = vi.fn();
    const off = api.backup.onScheduleChanged(heard);
    push({ payload: { type: 'backup.changed', data: { site: 'shop' } } });
    push({ payload: { type: 'connected' } });
    expect(heard).toHaveBeenLastCalledWith({});
    expect(heard).toHaveBeenCalledWith({ site: 'shop' });
    off();
    push({ payload: { type: 'backup.changed', data: { site: 'shop' } } });
    expect(heard).toHaveBeenCalledTimes(2);
  });
});
