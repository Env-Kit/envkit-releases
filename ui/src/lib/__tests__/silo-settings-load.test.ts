import { describe, expect, it, vi } from 'vitest';
import { loadSiloSettings } from '../silo';

describe('loadSiloSettings', () => {
  it('does not ask for settings while SILO is only on disk (not installed)', async () => {
    // "Error invoking remote method 'envkit:silo:settings': Error: SILO is not installed."
    const getSettings = vi.fn(async () => {
      throw new Error('SILO is not installed.');
    });
    const r = await loadSiloSettings({ info: async () => ({ installed: false }), getSettings });
    expect(r).toEqual({ info: { installed: false }, settings: null });
    expect(getSettings).not.toHaveBeenCalled();
  });

  it('loads the settings once SILO is installed', async () => {
    const r = await loadSiloSettings({
      info: async () => ({ installed: true }),
      getSettings: async () => ({ port: 9500 }),
    });
    expect(r.settings).toEqual({ port: 9500 });
  });

  it('still tries the settings when the info call itself fails', async () => {
    const getSettings = vi.fn(async () => ({ port: 9510 }));
    const r = await loadSiloSettings({ info: async () => Promise.reject(new Error('x')), getSettings });
    expect(r).toEqual({ info: null, settings: { port: 9510 } });
  });
});
