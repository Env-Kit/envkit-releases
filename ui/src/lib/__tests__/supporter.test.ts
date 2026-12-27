import { beforeEach, describe, expect, it, vi } from 'vitest';

const attrs = new Map<string, string>();
(globalThis as unknown as { document: unknown }).document = {
  documentElement: {
    setAttribute: (k: string, v: string) => attrs.set(k, v),
    removeAttribute: (k: string) => attrs.delete(k),
  },
};

const api = {
  status: vi.fn(async () => ({ unlocked: false })),
  verify: vi.fn(async (_email: string) => ({ state: 'not_found' }) as { state: string; detail?: string }),
  save: vi.fn(async (_patch: unknown) => ({})),
  setIcon: vi.fn(async (id: string) => id),
};
vi.mock('../envkit', () => ({
  envkit: {
    supporter: { status: () => api.status(), verify: (e: string) => api.verify(e) },
    settings: { save: (p: unknown) => api.save(p) },
    app: { setIcon: (id: string) => api.setIcon(id) },
  },
}));

import {
  chooseSupporterIcon,
  chooseSupporterTheme,
  getSupporterState,
  loadSupporter,
  openSupporterPanel,
  setSupporterActivateOpen,
  closeSupporterPanel,
  resetSupporterForTests,
  verifySupporterEmail,
} from '../supporter';

describe('lib/supporter', () => {
  beforeEach(() => {
    resetSupporterForTests();
    vi.clearAllMocks();
    api.status.mockResolvedValue({ unlocked: false });
  });

  it('a locked config paints the default theme whatever is stored', async () => {
    await loadSupporter({ supporter_theme: 'gold', app_icon: 'gold' });
    expect(getSupporterState()).toMatchObject({ unlocked: false, theme: 'default', icon: 'default' });
    expect(attrs.has('data-supporter-theme')).toBe(false);
    await chooseSupporterTheme('mono');
    expect(api.save).not.toHaveBeenCalled();
    expect(await chooseSupporterIcon('gold')).toBe('default');
    expect(api.setIcon).not.toHaveBeenCalled();
  });

  it('unlocked: the stored theme paints; an unknown id falls back to default', async () => {
    api.status.mockResolvedValue({ unlocked: true });
    await loadSupporter({ supporter_theme: 'aurora' });
    expect(attrs.get('data-supporter-theme')).toBe('aurora');
    await loadSupporter({ supporter_theme: 'neon' });
    expect(getSupporterState().theme).toBe('default');
    expect(attrs.has('data-supporter-theme')).toBe(false);
  });

  it('unlock by email, then pick a theme and an icon (persisted)', async () => {
    api.verify.mockResolvedValueOnce({ state: 'unlocked' });
    expect(await verifySupporterEmail(' fan@example.com ')).toEqual({ state: 'unlocked' });
    expect(api.verify).toHaveBeenCalledWith('fan@example.com');
    expect(getSupporterState().unlocked).toBe(true);
    await chooseSupporterTheme('midnight');
    expect(attrs.get('data-supporter-theme')).toBe('midnight');
    expect(api.save).toHaveBeenLastCalledWith({ general: { supporter_theme: 'midnight' } });
    await chooseSupporterTheme('default');
    expect(api.save).toHaveBeenLastCalledWith({ general: { supporter_theme: null } });
    expect(await chooseSupporterIcon('outline')).toBe('outline');
    expect(getSupporterState().icon).toBe('outline');
  });

  it('a failed save puts the previous theme back; a thrown verify is offline', async () => {
    api.status.mockResolvedValue({ unlocked: true });
    await loadSupporter({ supporter_theme: 'gold' });
    api.save.mockRejectedValueOnce(new Error('disk full'));
    await expect(chooseSupporterTheme('mono')).rejects.toThrow('disk full');
    expect(attrs.get('data-supporter-theme')).toBe('gold');
    api.verify.mockRejectedValueOnce(new Error('ipc gone'));
    expect((await verifySupporterEmail('a@b.c')).state).toBe('offline');
  });

  it('the 3-device limit comes back as its own state and leaves the extras locked', async () => {
    api.verify.mockResolvedValueOnce({ state: 'device_limit' });
    expect(await verifySupporterEmail('full@example.com')).toEqual({ state: 'device_limit' });
    expect(getSupporterState().unlocked).toBe(false);
  });

  it('a stored ember theme (the old id) loads as gold', async () => {
    api.status.mockResolvedValue({ unlocked: true });
    await loadSupporter({ supporter_theme: 'ember' });
    expect(getSupporterState().theme).toBe('gold');
    expect(attrs.get('data-supporter-theme')).toBe('gold');
  });

  it('openSupporterPanel opens the one-screen panel with the activation folded', () => {
    openSupporterPanel();
    expect(getSupporterState()).toMatchObject({ panelOpen: true, panelActivate: false });
  });

  it('openSupporterPanel({ activate: true }) opens with the Ko-fi email expanded; closing folds it', () => {
    openSupporterPanel({ activate: true });
    expect(getSupporterState().panelActivate).toBe(true);
    setSupporterActivateOpen(false);
    expect(getSupporterState().panelActivate).toBe(false);
    setSupporterActivateOpen(true);
    closeSupporterPanel();
    expect(getSupporterState()).toMatchObject({ panelOpen: false, panelActivate: false });
  });
});
