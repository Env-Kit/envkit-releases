/**
 * The "support EnvKit" card's remote config — fetched by the main process from
 * the public releases repo so the card can be switched on, off, or have its
 * progress updated without a release. Imported by the renderer too, so this
 * module stays free of Node APIs.
 */

export const SUPPORT_CONFIG_URL =
  'https://raw.githubusercontent.com/Env-Kit/envkit-releases/main/support.json';

export interface SupportConfig {
  enabled: boolean;
  /** An https link on an allow-listed donation host (isAllowedSupportUrl). */
  url: string;
  /** Funding goal; 0 means "no goal" (no progress bar). */
  goal: number;
  /** Raised so far, already capped at `goal` when a goal is set. */
  raised: number;
  /** ISO 4217 code, e.g. "USD". */
  currency: string;
  /**
   * "month" when `raised` counts only the current calendar month (the backend's
   * SUPPORT_PERIOD=month). Absent: a running total, never called monthly.
   */
  period?: 'month';
}

export const DISABLED_SUPPORT: SupportConfig = Object.freeze({
  enabled: false,
  url: '',
  goal: 0,
  raised: 0,
  currency: 'USD',
});

/**
 * Donation platforms the card may link to (exact host, or its `www.` form).
 * github.com is handled separately because only some paths qualify.
 */
const DONATION_HOSTS = [
  'ko-fi.com',
  'buymeacoffee.com',
  'patreon.com',
  'polar.sh',
  'opencollective.com',
  'liberapay.com',
  'paypal.com',
  'paypal.me',
  'payoneer.com',
  'lemonsqueezy.com',
];
/** Hosts whose store subdomains are also fine (e.g. envkit.lemonsqueezy.com). */
const DONATION_SUBDOMAIN_HOSTS = ['lemonsqueezy.com'];

function isDonationHost(host: string): boolean {
  const bare = host.startsWith('www.') ? host.slice(4) : host;
  if (DONATION_HOSTS.includes(bare)) return true;
  return DONATION_SUBDOMAIN_HOSTS.some((d) => host.endsWith(`.${d}`));
}

/**
 * https only, no credentials or explicit port, on an allow-listed donation
 * host. On github.com only Sponsors pages and the Env-Kit org qualify.
 */
export function isAllowedSupportUrl(raw: string): boolean {
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    return false;
  }
  if (u.protocol !== 'https:' || u.port !== '') return false;
  if (u.username || u.password) return false;
  const host = u.hostname.toLowerCase();
  if (host === 'github.com') {
    const p = u.pathname.toLowerCase();
    if (p.startsWith('/sponsors/') && p.length > '/sponsors/'.length) return true;
    return p === '/env-kit' || p.startsWith('/env-kit/');
  }
  return isDonationHost(host);
}

function isAmount(v: unknown): v is number {
  return typeof v === 'number' && Number.isFinite(v) && v >= 0;
}

/**
 * Strictly validate a parsed support.json. Anything malformed — wrong types, a
 * non-GitHub URL, negative or non-finite numbers, an odd currency — turns the
 * card off rather than showing something half-right. `currency` defaults to
 * USD when absent.
 */
export function validateSupportConfig(input: unknown): SupportConfig {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return DISABLED_SUPPORT;
  const o = input as Record<string, unknown>;
  if (o.enabled !== true) return DISABLED_SUPPORT;
  if (typeof o.url !== 'string' || !isAllowedSupportUrl(o.url)) return DISABLED_SUPPORT;
  if (!isAmount(o.goal) || !isAmount(o.raised)) return DISABLED_SUPPORT;
  const currency = o.currency === undefined ? 'USD' : o.currency;
  if (typeof currency !== 'string' || !/^[A-Z]{3}$/.test(currency)) return DISABLED_SUPPORT;
  const raised = o.goal > 0 ? Math.min(o.raised, o.goal) : o.raised;
  const out: SupportConfig = { enabled: true, url: o.url, goal: o.goal, raised, currency };
  if (o.period === 'month') out.period = 'month';
  return out;
}
