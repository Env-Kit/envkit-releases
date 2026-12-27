/**
 * Validation for the subdomain a user claims under the share domain
 * (`<name>.envkit.net`). Deliberately duplicated on the broker — the server is
 * authoritative, this copy exists so the input field can say "no" instantly
 * without a round-trip. Keep the two in sync: the reserved list and the regex
 * here mirror the broker's own. Lives in shared/ because the
 * renderer validates the input field with it too.
 */
/** The apex domain the share broker issues subdomains under. */
export const SHARE_DOMAIN = 'envkit.net';

/**
 * Names nobody may claim. Three groups:
 *  - infrastructure hostnames that would break mail/DNS for the zone,
 *  - product surfaces we serve (or will serve) ourselves,
 *  - anything that lets a share impersonate EnvKit itself.
 */
export const RESERVED_SUBDOMAINS: readonly string[] = [
  // infrastructure
  'www', 'api', 'mail', 'smtp', 'imap', 'pop', 'mx', 'ns', 'ns1', 'ns2', 'ns3',
  'dns', 'cdn', 'static', 'assets', 'autodiscover', 'autoconfig', 'webmail',
  'ftp', 'sftp', 'vpn', 'proxy', 'gateway', 'localhost', 'test', 'dmarc',
  // product surfaces
  // Deliberately NOT reserved: blog, shop, store, news, panel. Those are far more
  // likely to be someone's project name than something we would ever host, and
  // blocking them costs real users more than it protects the domain.
  'app', 'admin', 'share', 'shares', 'tunnel', 'tunnels', 'dashboard',
  'login', 'signin', 'signup', 'auth', 'account', 'accounts', 'billing', 'pay',
  'payment', 'payments', 'checkout', 'support', 'help', 'docs', 'doc',
  'status', 'download', 'downloads', 'release', 'releases', 'update',
  'updates', 'mirror', 'pro', 'license', 'licenses',
  // impersonation
  'envkit', 'official', 'security', 'secure', 'verify', 'verification', 'team',
  'staff', 'root', 'system',
];

const RESERVED = new Set(RESERVED_SUBDOMAINS);

/** A DNS label: lowercase alphanumerics and inner hyphens, 3–63 chars. */
const LABEL_RE = /^[a-z0-9]([a-z0-9-]{1,61}[a-z0-9])?$/;

export const SUBDOMAIN_MIN = 3;
export const SUBDOMAIN_MAX = 63;

export type SubdomainError =
  | 'empty'
  | 'too-short'
  | 'too-long'
  | 'charset'
  | 'hyphen-edge'
  | 'punycode'
  | 'rfc5891'
  | 'reserved';

export interface SubdomainCheck {
  ok: boolean;
  /** The normalized (trimmed + lowercased) label, even when invalid. */
  value: string;
  reason?: SubdomainError;
}

/** Trim, lowercase, and drop a trailing `.envkit.net` the user may have pasted in. */
export function normalizeSubdomain(input: string): string {
  let v = (input ?? '').trim().toLowerCase();
  const suffix = `.${SHARE_DOMAIN}`;
  if (v.endsWith(suffix)) v = v.slice(0, -suffix.length);
  return v;
}

/**
 * Check a claimed subdomain. Rejects, in order: length, charset/hyphen shape,
 * punycode (`xn--` opens homograph attacks — a claim that renders as a lookalike
 * of a real brand), the RFC 5891 "hyphens in positions 3 and 4" reservation, and
 * the reserved list.
 */
export function checkSubdomain(input: string): SubdomainCheck {
  const value = normalizeSubdomain(input);
  if (!value) return { ok: false, value, reason: 'empty' };
  if (value.length < SUBDOMAIN_MIN) return { ok: false, value, reason: 'too-short' };
  if (value.length > SUBDOMAIN_MAX) return { ok: false, value, reason: 'too-long' };
  if (value.startsWith('-') || value.endsWith('-')) {
    return { ok: false, value, reason: 'hyphen-edge' };
  }
  if (!LABEL_RE.test(value)) return { ok: false, value, reason: 'charset' };
  if (value.startsWith('xn--')) return { ok: false, value, reason: 'punycode' };
  // RFC 5891 §4.2.3.1 reserves labels with `--` in the third and fourth position
  // for tagged encodings; `xn--` above is just the one we care about most.
  if (value.slice(2, 4) === '--') return { ok: false, value, reason: 'rfc5891' };
  if (RESERVED.has(value)) return { ok: false, value, reason: 'reserved' };
  return { ok: true, value };
}

export function isValidSubdomain(input: string): boolean {
  return checkSubdomain(input).ok;
}

/** `myapp` → `myapp.envkit.net`. */
export function shareHostname(subdomain: string): string {
  return `${normalizeSubdomain(subdomain)}.${SHARE_DOMAIN}`;
}

/** `myapp` → `https://myapp.envkit.net`. */
export function shareUrl(subdomain: string): string {
  return `https://${shareHostname(subdomain)}`;
}

/**
 * Derive a starting suggestion from a site name, so the field is pre-filled with
 * something usually valid. Not authoritative — the user can type anything and the
 * broker decides.
 */
export function suggestSubdomain(siteName: string): string {
  const base = (siteName ?? '')
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, '-')
    .replace(/-+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, SUBDOMAIN_MAX);
  if (checkSubdomain(base).ok) return base;
  // Too short, reserved, or empty — a suffix makes it claimable without surprising
  // the user with an unrelated name.
  const padded = `${base || 'site'}-app`.slice(0, SUBDOMAIN_MAX);
  return checkSubdomain(padded).ok ? padded : '';
}
