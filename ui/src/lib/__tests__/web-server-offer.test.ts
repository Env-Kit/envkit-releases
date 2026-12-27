import { describe, expect, it } from 'vitest';
import { webServerOffered } from '../web-server-offer';

describe('webServerOffered', () => {
  it('offers Apache on macOS in the new app (.htaccess sites on a Mac)', () => {
    expect(webServerOffered('apache', 'darwin', true)).toBe(true);
    expect(webServerOffered('apache', 'win32', true)).toBe(true);
    expect(webServerOffered('apache', 'linux', true)).toBe(false);
  });

  it('keeps the classic rule in the classic app: Apache on Windows only', () => {
    expect(webServerOffered('apache', 'darwin', false)).toBe(false);
    expect(webServerOffered('apache', 'win32', false)).toBe(true);
    expect(webServerOffered('nginx', 'darwin', false)).toBe(true);
  });
});
