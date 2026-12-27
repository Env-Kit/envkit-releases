/**
 * "Your own domain" share provider: what the engine and the Share dialog both
 * need to know. Pure, so the dialog can check a name as it is typed and the
 * engine applies the same rules to what actually arrives.
 */
import { SHARE_DOMAIN } from './share-subdomain';

/** The apex Cloudflare hands quick tunnels out under. Kept here to avoid an import cycle. */
const QUICK_APEX = 'trycloudflare.com';

/** A connected account's domain. Only active zones are offered. */
export interface OwnDomainZone {
  id: string;
  name: string;
  accountId: string;
}

/** Why a leftover could not be cleaned up yet. */
export type OwnDomainPendingReason = 'no-token' | 'failed' | 'record-changed';

export interface OwnDomainPending {
  hostname: string;
  site: string;
  reason: OwnDomainPendingReason;
}

/** What the Share dialog and Tools > Sharing show. Never carries the token. */
export interface OwnDomainStatus {
  /** A token is stored. */
  connected: boolean;
  /** This machine can encrypt a token at rest. Without it, connecting is refused. */
  canStore: boolean;
  /**
   * The new EnvKit (0.34): no vault yet, but Connect works and the token is kept until EnvKit
   * quits. Absent from the classic engine, which refuses to connect without storage.
   */
  sessionOnly?: boolean;
  /**
   * How the new EnvKit keeps the token (#220): sealed with DPAPI on Windows, a private file
   * elsewhere (only the user can read it, not encrypted). Absent from the classic engine, which
   * encrypts it with Electron's safeStorage on every OS.
   */
  tokenStorage?: 'encrypted' | 'private-file';
  /** Names EnvKit still has to remove from the account. */
  pending: OwnDomainPending[];
  /** EnvKit can't read its own list of those names, so `pending` may miss some: why. */
  error?: string;
}

/**
 * Whether the Connect button can be pressed: the engine must be able to keep the token. Both
 * engines report canStore (the new one keeps it in the data folder, #220). sessionOnly comes only
 * from new-engine builds before #220, which kept the token in memory until they quit (#218:
 * Connect was then disabled for everyone).
 */
export function canConnectOwnDomain(status: Pick<OwnDomainStatus, 'canStore' | 'sessionOnly'>): boolean {
  return status.canStore || status.sessionOnly === true;
}

/** The Share dialog's hint under the token field: says what really happens to the token here. */
export function ownDomainTokenHintKey(status: Pick<OwnDomainStatus, 'canStore' | 'sessionOnly' | 'tokenStorage'>): string {
  if (status.canStore) {
    return status.tokenStorage === 'private-file'
      ? 'siteDetail.share.provider.ownDomainTokenHintPrivateFile'
      : 'siteDetail.share.provider.ownDomainTokenHint';
  }
  return status.sessionOnly ? 'siteDetail.share.provider.ownDomainSessionOnly' : 'siteDetail.share.provider.ownDomainNoStorage';
}

const LABEL_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

export type OwnDomainLabelCheck = { ok: true; value: string } | { ok: false; reason: 'empty' | 'dot' | 'charset' };

/**
 * The one label in front of the chosen domain, from what was typed or pasted: a
 * whole URL or hostname under that domain is cut down to its label. Only one
 * level is accepted: Cloudflare's free certificate covers `*.example.com` and
 * nothing deeper, and a two-level name failed its TLS handshake in testing.
 */
export function checkOwnDomainLabel(input: string, zoneName = ''): OwnDomainLabelCheck {
  let text = input.trim().toLowerCase();
  if (!text) return { ok: false, reason: 'empty' };
  text = text.replace(/^[a-z][a-z0-9+.-]*:\/\//, '').replace(/[/?#:].*$/, '');
  const zone = zoneName.toLowerCase();
  if (zone && text.endsWith(`.${zone}`)) text = text.slice(0, -zone.length - 1);
  if (!text) return { ok: false, reason: 'empty' };
  if (text.includes('.')) return { ok: false, reason: 'dot' };
  // Internationalised labels become their punycode form, which is what DNS holds.
  let ascii = text;
  try {
    ascii = new URL(`https://${text}.invalid`).hostname.slice(0, -'.invalid'.length);
  } catch {
    return { ok: false, reason: 'charset' };
  }
  return LABEL_RE.test(ascii) ? { ok: true, value: ascii } : { ok: false, reason: 'charset' };
}

/** True for a name EnvKit's other providers own. Their fallback pages answer for these. */
export function isReservedShareHost(hostname: string): boolean {
  const host = hostname.toLowerCase();
  return [SHARE_DOMAIN, QUICK_APEX].some((apex) => host === apex || host.endsWith(`.${apex}`));
}
