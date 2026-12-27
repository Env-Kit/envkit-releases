/**
 * What a site's name is to the hosts file and the certificates: the same rule as envkit-core
 * `hosts_file::classify_host` (built on envkit-helper's validate_hostname_for, reserved_domain and
 * validate_site_domain). `host-classification-cases.json` holds the cases both sides run, and the
 * reserved list in it must equal {@link RESERVED_DOMAINS} and the helper's RESERVED_DOMAINS.
 */
export type HostKind = 'local' | 'public' | 'reserved' | 'invalid';

/** TLDs the helper maps as plain names (envkit-helper ALLOWED_TLDS). */
export const LOCAL_TLDS = ['test', 'localhost', 'local', 'internal', 'home.arpa'] as const;

/** Public TLDs a configured TLD can never be (envkit-helper PUBLIC_TLDS; every 2-letter one too). */
const PUBLIC_TLDS = ['com', 'net', 'org', 'edu', 'gov', 'mil', 'int', 'info', 'biz', 'arpa'];

/**
 * Domains EnvKit itself depends on, each with every name under it (envkit-helper
 * RESERVED_DOMAINS): never a site's domain, never in the hosts file, never in a certificate.
 */
export const RESERVED_DOMAINS = [
  'envkit.net',
  'github.com',
  'githubusercontent.com',
  'githubassets.com',
  'github.io',
  'nodejs.org',
  'php.net',
  'mariadb.org',
  'mysql.com',
  'go.dev',
  'golang.org',
  'rust-lang.org',
  'getcomposer.org',
  'packagist.org',
  'pythonhosted.org',
  'pypi.org',
  'apache.org',
  'apachelounge.com',
  'nginx.org',
  'phpmyadmin.net',
  'wordpress.org',
  'letsencrypt.org',
  'cloudflare.com',
  'trycloudflare.com',
  'lemonsqueezy.com',
] as const;

function validLabel(l: string): boolean {
  return l.length > 0 && l.length <= 63 && /^[a-z0-9_-]+$/.test(l) && !l.startsWith('-') && !l.endsWith('-');
}

/** envkit-helper validate_custom_tld. */
function customTldOk(tld: string): boolean {
  return validLabel(tld) && !tld.includes('_') && tld.length > 2 && !/^[0-9]+$/.test(tld) && !PUBLIC_TLDS.includes(tld);
}

/** The configured TLD when the helper takes it as a custom one (`dev`, `lan`). */
function customTld(tld: string): string | null {
  const t = tld.trim().replace(/^\.+|\.+$/g, '').toLowerCase();
  return !(LOCAL_TLDS as readonly string[]).includes(t) && customTldOk(t) ? t : null;
}

function labelsOk(name: string): string[] | null {
  if (name.length === 0 || name.length > 253) return null;
  const labels = name.split('.');
  return labels.length >= 2 && labels.every(validLabel) ? labels : null;
}

/** The {@link RESERVED_DOMAINS} entry `name` is or lies under (case, a trailing dot and `*.` ignored). */
export function reservedDomain(name: string): string | null {
  let n = name.trim().replace(/\.+$/, '').toLowerCase();
  if (n.startsWith('*.')) n = n.slice(2);
  return RESERVED_DOMAINS.find((d) => n === d || n.endsWith(`.${d}`)) ?? null;
}

/** {@link HostKind} of `name` with `tld` the configured site TLD; a `*.` wildcard is judged by the name under it. */
export function classifyHost(name: string, tld: string): HostKind {
  let n = name.trim().replace(/\.+$/, '').toLowerCase();
  if (n.startsWith('*.')) n = n.slice(2);
  if (!n) return 'invalid';
  const labels = labelsOk(n);
  const custom = customTld(tld);
  if (labels && [...LOCAL_TLDS, ...(custom ? [custom] : [])].some((t) => n.endsWith(`.${t}`))) return 'local';
  if (reservedDomain(n)) return 'reserved';
  if (!labels) return 'invalid';
  const last = labels[labels.length - 1];
  return last.length >= 2 && /^[a-z]+$/.test(last) ? 'public' : 'invalid';
}
