import { describe, expect, it } from 'vitest';
import { appName, isNewApp, NOT_IN_NEW_APP, settingAvailable } from '../shell';

describe('shell detection', () => {
  it('tells the Tauri window from Electron by the global Tauri API', () => {
    expect(isNewApp({ __TAURI__: {} })).toBe(true);
    expect(isNewApp({ envkit: {} })).toBe(false);
    expect(isNewApp(undefined)).toBe(false);
  });

  it('takes the build\'s own name from the shell, and nothing when it does not say', async () => {
    expect(await appName({ __TAURI__: { app: { getName: async () => 'EnvKit Dev' } } })).toBe('EnvKit Dev');
    expect(await appName({ __TAURI__: { app: { getName: () => Promise.reject(new Error('denied')) } } })).toBeNull();
    expect(await appName({ envkit: {} })).toBeNull();
  });

  // These saved and did nothing in the new app.
  it('hides the settings the new app does not act on, there only', () => {
    for (const s of NOT_IN_NEW_APP) {
      expect(settingAvailable(s, true)).toBe(false);
      expect(settingAvailable(s, false)).toBe(true);
    }
    expect([...NOT_IN_NEW_APP].sort()).toEqual(
      ['custom_version', 'hardware_acceleration'],
    );
  });

  // The new app drew the Custom version field, and a
  // typed version always failed with "Error occurred in handler for 'envkit:services:install':
  // Error: PHP 8.5.13 is not offered in this build (available: 7.4.33, 8.0.30, 8.1.34, 8.2.35,
  // 8.3.36, 8.4.27, 8.5.12)". The daemon installs catalog versions only, so the field is classic's.
  it('keeps the Custom version field out of the new app', () => {
    expect(settingAvailable('custom_version', true)).toBe(false);
    expect(settingAvailable('custom_version', false)).toBe(true);
  });
});
