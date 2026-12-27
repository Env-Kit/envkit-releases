import { describe, expect, it } from 'vitest';
import { globalToolShowsUpdate } from '../global-tool-update';

describe('globalToolShowsUpdate', () => {
  const installed = { installed: true, version: '5.32.0' };

  it('offers Update only when a newer release was found', () => {
    expect(globalToolShowsUpdate(installed, { latest: '5.33.0', updateAvailable: true })).toBe(true);
  });

  // #172: every installed row carried Update, current or not.
  it('hides Update for a current tool', () => {
    expect(globalToolShowsUpdate(installed, { latest: '5.32.0', updateAvailable: false })).toBe(false);
  });

  it('hides Update while the latest version is unknown (not checked yet, offline, Packagist error)', () => {
    expect(globalToolShowsUpdate(installed, undefined)).toBe(false);
    expect(globalToolShowsUpdate(installed, { latest: null, updateAvailable: false })).toBe(false);
    expect(globalToolShowsUpdate(installed, { latest: null, updateAvailable: true })).toBe(false);
  });

  it('hides Update for a tool that is not installed or whose version is unknown', () => {
    const info = { latest: '5.33.0', updateAvailable: true };
    expect(globalToolShowsUpdate({ installed: false, version: null }, info)).toBe(false);
    expect(globalToolShowsUpdate({ installed: true, version: null }, info)).toBe(false);
  });
});
