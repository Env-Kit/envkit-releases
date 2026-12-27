import { describe, expect, it } from 'vitest';
import { trayIconHintKey, trayIconStyle } from '../tray-icon-setting';
import en from '../locales/en';
import ar from '../locales/ar';
import de from '../locales/de';
import fa from '../locales/fa';
import es from '../locales/es';
import id from '../locales/id';

describe('Settings → General → Tray icon', () => {
  it('keeps each OS look when unset (as tray_icon.rs Style::parse)', () => {
    expect(trayIconStyle(undefined, 'win32')).toBe('color');
    expect(trayIconStyle(undefined, 'linux')).toBe('color');
    expect(trayIconStyle(undefined, 'darwin')).toBe('mono');
    expect(trayIconStyle('rainbow', 'win32')).toBe('color');
    expect(trayIconStyle(1, 'darwin')).toBe('mono');
  });

  it('a saved value wins on every OS', () => {
    for (const p of ['win32', 'darwin', 'linux']) {
      expect(trayIconStyle('mono', p)).toBe('mono');
      expect(trayIconStyle('color', p)).toBe('color');
    }
  });

  it('every shipped language has the labels and the hint for each OS', () => {
    for (const [code, bundle] of Object.entries({ en, ar, de, fa, es, id })) {
      const s = bundle.translation.settings.trayIcon as Record<string, string>;
      for (const p of ['win32', 'darwin', 'linux']) {
        const key = trayIconHintKey(p).split('.').pop() as string;
        expect(s[key], `${code} ${p}`).toBeTruthy();
      }
      for (const k of ['title', 'color', 'mono']) expect(s[k], `${code} ${k}`).toBeTruthy();
    }
  });
});
