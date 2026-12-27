/**
 * Windows application control (Smart App Control, or an App Control for Business / WDAC
 * policy) refusing one of EnvKit's programs. EnvKit can't and won't get around it, so the
 * error offers the one place the user can act on it: Windows Security → App & browser control.
 */

/** Windows Security's "App & browser control" page (where Smart App Control is switched). */
export const APP_CONTROL_SETTINGS_URL = 'windowsdefender://appbrowser';

/**
 * True for the engine's "Windows blocked <program> (Smart App Control or an application control
 * policy)" messages (php.exe, the database setup programs) and Windows' own text for the
 * refusal (os error 4551, error 0xC0E90002).
 */
export function isAppControlBlock(message: string): boolean {
  const m = String(message ?? '');
  return (
    /Smart App Control or an application control policy/i.test(m) ||
    /An Application Control policy has blocked this file/i.test(m) ||
    /\(os error 4551\)/.test(m) ||
    /0xC0E90002/i.test(m)
  );
}
