/**
 * EnvKit Supporter: the cosmetic extras (colour themes, app icons) a Ko-fi supporter unlocks.
 * Shared by main (token check, icon) and the renderer (pickers). Nothing that works today is
 * ever locked: the default theme and icon are always free.
 *
 * Unlock: the app POSTs `{ email, installId }` to `<stats url>/public/supporter/verify` and gets
 * back `{ supporter: true, token }`, `{ supporter: false, reason: 'device_limit', limit: 3 }` (the
 * email already unlocked 3 other installs) or `{ supporter: false }` (400 bad input, 429 rate
 * limited, 503 check unavailable). `installId` is `<dataDir>/supporter-install-id`, shared with
 * the Rust daemon so one machine counts once. The token is
 *   base64url(payload JSON bytes) "." base64url(Ed25519 signature over exactly those bytes)
 * with payload `{ v: 1, kind: "supporter", emailHash: "<hex>", issuedAt: "<ISO>" }`. It is
 * checked OFFLINE against SUPPORTER_PUBLIC_KEYS and stored as `[general] supporter_token`;
 * the email itself is never stored. The Rust daemon (envkit-core supporter.rs) checks the same
 * token with the same keys.
 */

/** Theme ids. `default` (the mint Control Room) sets no attribute and is always free. */
export const SUPPORTER_THEMES = ['default', 'midnight', 'gold', 'aurora', 'mono', 'rose', 'forest'] as const;
export type SupporterThemeId = (typeof SUPPORTER_THEMES)[number];

/** App icon ids. `default` is the shipped brand icon and is always free. */
export const SUPPORTER_ICONS = ['default', 'gold', 'midnight', 'mono', 'outline'] as const;
export type SupporterIconId = (typeof SUPPORTER_ICONS)[number];

/**
 * The ONLY keys the shipped app trusts: raw Ed25519 public keys (base64url, 32 bytes), newest
 * first. Production key (SPKI PEM below; a test pins that both forms match):
 *   -----BEGIN PUBLIC KEY-----
 *   MCowBQYDK2VwAyEAlt9rXOl5gcLYwcK1to9ihNoX3F6edvs2N+bBCX/KD/I=
 *   -----END PUBLIC KEY-----
 * When rotating, put the new key first and keep the old one second so issued tokens keep
 * working. Tests add their own key through ENVKIT_SUPPORTER_TEST_PUBKEY (main/supporter.ts,
 * read only when NODE_ENV=test), never through this list.
 */
export const SUPPORTER_PUBLIC_KEYS: readonly string[] = ['lt9rXOl5gcLYwcK1to9ihNoX3F6edvs2N-bBCX_KD_I'];

/** Old theme ids still found in config.toml / localStorage, and what they are called now. */
export const LEGACY_THEME_IDS: Readonly<Record<string, SupporterThemeId>> = { ember: 'gold' };

export function supporterThemeId(v: unknown): SupporterThemeId {
  if (typeof v !== 'string') return 'default';
  const id = LEGACY_THEME_IDS[v] ?? v;
  return (SUPPORTER_THEMES as readonly string[]).includes(id) ? (id as SupporterThemeId) : 'default';
}

export function supporterIconId(v: unknown): SupporterIconId {
  return typeof v === 'string' && (SUPPORTER_ICONS as readonly string[]).includes(v) ? (v as SupporterIconId) : 'default';
}

/** The unlock request's result, as main / the daemon report it. */
export type SupporterVerifyResult =
  | { state: 'unlocked' }
  | { state: 'not_found' }
  | { state: 'device_limit' }
  | { state: 'offline'; detail?: string }
  | { state: 'rate_limited' }
  | { state: 'unavailable' }
  | { state: 'invalid'; detail?: string };
