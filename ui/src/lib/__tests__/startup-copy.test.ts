import { describe, expect, it } from 'vitest';
import en from '../locales/en';
import { startupCopyKeys } from '../startup-copy';

const startup = en.translation.settings.startup;

describe('startupCopyKeys (#166)', () => {
  it('names macOS on a Mac — never "Windows login"', () => {
    const keys = startupCopyKeys('darwin');
    expect(keys.launchOnLogin).toBe('settings.startup.launchOnLoginMac');
    expect(keys.hint).toBe('settings.startup.hintMac');
    expect(startup.launchOnLoginMac).toBe('Launch EnvKit at macOS login');
    expect(startup.launchOnLoginMac).not.toContain('Windows');
    expect(startup.hintMac).not.toContain('Windows');
    expect(startup.hintMac).toContain('macOS');
  });

  it('keeps the Windows wording on Windows', () => {
    const keys = startupCopyKeys('win32');
    expect(keys.launchOnLogin).toBe('settings.startup.launchOnLogin');
    expect(keys.hint).toBe('settings.startup.hint');
    expect(startup.launchOnLogin).toBe('Launch EnvKit at Windows login');
  });
});
