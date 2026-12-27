/**
 * Credentials for a password-protected public share (`<name>.envkit.net`).
 *
 * The share host is gated with HTTP basic auth by the web server itself (nginx /
 * Apache read an htpasswd file, Caddy/FrankenPHP take a bcrypt hash inline); the
 * `.test` host stays open. This module is the ONE definition of what a valid
 * username/password is, used by the renderer (instant feedback in the Share
 * dialog) and by the engine (the authority, before anything is hashed).
 *
 * Pure: no Node imports, so it runs in the renderer too.
 */

/** The username + password a visitor types at the share's login prompt. */
export interface ShareAuthCredentials {
  user: string;
  password: string;
}

/**
 * What the caller wants for a share's protection. `enabled: false` removes it;
 * `enabled: true` with no user/password reuses the site's stored credentials (or
 * generates a password when there are none). Passing no request at all keeps
 * whatever the site had.
 */
export interface ShareAuthRequest {
  enabled: boolean;
  user?: string;
  password?: string;
}

/** Username used when the user turns protection on without typing one. */
export const SHARE_AUTH_DEFAULT_USER = 'guest';

export const SHARE_USER_MAX = 64;
export const SHARE_PASSWORD_MIN = 8;
/** bcrypt ignores everything past 72 bytes; refuse rather than silently truncate. */
export const SHARE_PASSWORD_MAX = 72;

/**
 * Letters, digits, `.`, `_`, `-`. No `:` (the htpasswd field separator) and no
 * whitespace (Caddyfile tokens are whitespace-separated).
 */
export const SHARE_USER_RE = /^[A-Za-z0-9._-]+$/;

/** Printable ASCII only — the same bytes on every web server's hash routine. */
const PRINTABLE_ASCII_RE = /^[\x20-\x7e]+$/;

export type ShareUserError = 'empty' | 'too-long' | 'charset';
export type SharePasswordError = 'too-short' | 'too-long' | 'charset' | 'edge-space';

export type ShareAuthCheck<E> = { ok: true; value: string } | { ok: false; reason: E };

export function checkShareUser(raw: string): ShareAuthCheck<ShareUserError> {
  const value = raw.trim();
  if (!value) return { ok: false, reason: 'empty' };
  if (value.length > SHARE_USER_MAX) return { ok: false, reason: 'too-long' };
  if (!SHARE_USER_RE.test(value)) return { ok: false, reason: 'charset' };
  return { ok: true, value };
}

/** The password is taken verbatim — never trimmed — so what the user copies is what works. */
export function checkSharePassword(raw: string): ShareAuthCheck<SharePasswordError> {
  if (raw.length < SHARE_PASSWORD_MIN) return { ok: false, reason: 'too-short' };
  if (raw.length > SHARE_PASSWORD_MAX) return { ok: false, reason: 'too-long' };
  if (!PRINTABLE_ASCII_RE.test(raw)) return { ok: false, reason: 'charset' };
  if (raw !== raw.trim()) return { ok: false, reason: 'edge-space' };
  return { ok: true, value: raw };
}

/** No 0/O, 1/l/I — the password is read off a screen and typed on a phone. */
export const SHARE_PASSWORD_ALPHABET = 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789';

/**
 * A random password from {@link SHARE_PASSWORD_ALPHABET}. Uses the Web Crypto
 * global, present in Chromium and in Node ≥ 19. Rejection sampling keeps every
 * character equally likely (a plain modulo would bias the first few).
 */
export function generateSharePassword(length = 16): string {
  const alphabet = SHARE_PASSWORD_ALPHABET;
  const limit = 256 - (256 % alphabet.length);
  const out: string[] = [];
  const buf = new Uint8Array(length * 2);
  while (out.length < length) {
    globalThis.crypto.getRandomValues(buf);
    for (const byte of buf) {
      if (byte >= limit) continue;
      out.push(alphabet[byte % alphabet.length]);
      if (out.length === length) break;
    }
  }
  return out.join('');
}

/**
 * Turn the MCP `share_site` arguments into a request. `undefined` = the caller
 * said nothing about protection, so the site's stored setting is kept. A
 * password implies protection unless `require_password: false` says otherwise.
 */
export function shareAuthRequestFromArgs(args: {
  require_password?: unknown;
  username?: unknown;
  password?: unknown;
}): ShareAuthRequest | undefined {
  const { require_password, username, password } = args;
  if (require_password === undefined && username === undefined && password === undefined) {
    return undefined;
  }
  const user = typeof username === 'string' && username !== '' ? username : undefined;
  const pass = typeof password === 'string' && password !== '' ? password : undefined;
  const enabled = require_password === undefined ? true : require_password === true;
  return { enabled, user, password: pass };
}
