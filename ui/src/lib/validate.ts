/** Input validation shared by the site forms. Returns an error string or null. */
import { DB_NAME_RE, WP_ADMIN_PASSWORD_MIN } from '../../../shared/wordpress';
import { classifyHost, type HostKind } from '../../../shared/host-names';

export function validateSiteName(name: string): string | null {
  const v = name.trim();
  if (!v) return 'Name is required.';
  if (!/^[a-zA-Z0-9._-]+$/.test(v)) {
    return 'Use only letters, numbers, dot, dash or underscore (no spaces).';
  }
  if (v.length > 60) return 'Name is too long (max 60 characters).';
  return null;
}

/**
 * A typed starter-kit package for `composer create-project`: `vendor/package`,
 * optional `:version` constraint. Mirrors the engine-side parseStarterKitPackage
 * (site-actions.ts) so bad input fails inline instead of mid-scaffold.
 */
export function validateStarterKit(pkg: string): string | null {
  const v = pkg.trim();
  if (!v) return 'Enter a starter kit package, e.g. vendor/package.';
  if (v.length > 100) return 'Package name is too long.';
  if (!/^[a-z0-9][a-z0-9._-]*\/[a-z0-9][a-z0-9._-]*(?::[a-z0-9^~><=*.@ -]+)?$/i.test(v)) {
    return 'Use a Packagist name like vendor/package (optionally vendor/package:^1.0).';
  }
  return null;
}

export function validateGitUrl(url: string): string | null {
  const v = url.trim();
  if (!v) return 'Repository URL is required.';
  if (!/^(https?:\/\/|git@)/i.test(v)) {
    return 'Enter an http(s):// or git@ repository URL.';
  }
  return null;
}

/**
 * The first of these typed names that is an IP address (`192.168.1.10`, with a port or scheme, or
 * IPv6), else null. A site answers to a name; its LAN port is what serves it by address. Loopback
 * is left to envkitd, which says it always means this computer.
 */
export function typedIpAddress(names: readonly string[]): string | null {
  for (const raw of names) {
    const v = raw.trim().replace(/^https?:\/\//i, '').replace(/\/+$/, '');
    const v4 = /^(\d{1,3})(?:\.\d{1,3}){3}(?::\d+)?$/.exec(v);
    if (v4 && v4[1] !== '127') return raw.trim();
    const v6 = v.replace(/^\[|\](:\d+)?$/g, '');
    if (v6 !== '::1' && /^[0-9a-f]*(:[0-9a-f]*){2,}(%\w+)?$/i.test(v6)) return raw.trim();
  }
  return null;
}

/** Empty is allowed (falls back to the default hostname). */
export function validateDomain(domain: string): string | null {
  const v = domain.trim();
  if (!v) return null;
  if (v.length > 253) return 'Domain is too long.';
  if (!/^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$/i.test(v)) {
    return 'Enter a valid hostname, e.g. my-app.test';
  }
  return null;
}

export function validateAliases(raw: string): string | null {
  const parts = raw
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
  for (const p of parts) {
    // An alias may be a single-level wildcard (*.site.localhost) for multi-tenant
    // subdomains — validate the part after `*.` as a normal hostname.
    const core = p.startsWith('*.') ? p.slice(2) : p;
    if (!core || validateDomain(core)) return `Invalid alias: "${p}"`;
  }
  return null;
}

/** MySQL schema name for the WordPress dialog — optional; empty = derived from the folder name. */
/**
 * WordPress `$table_prefix` (issue #262): blank = WordPress's `wp_`; else letters, digits and
 * `_`, at most 32 (the Rust engine's `valid_table_prefix`).
 */
export function validateTablePrefix(prefix: string): string | null {
  const v = prefix.trim();
  if (!v) return null;
  if (!/^[A-Za-z0-9_]{1,32}$/.test(v)) return 'Table prefix: letters, digits and _ only (max 32 characters), e.g. wp_ or shop_.';
  return null;
}

export function validateDbName(name: string): string | null {
  const v = name.trim();
  if (!v) return null;
  if (!DB_NAME_RE.test(v)) return 'Database name: letters, digits and _ only, not starting with a digit (max 63 characters).';
  return null;
}

/**
 * Admin details for the WordPress auto-install. WordPress usernames allow
 * letters, numbers, spaces and _ . - @; it accepts weaker passwords itself
 * (flagged), so the minimum here is EnvKit's, not WordPress's.
 */
export function validateWordPressAdmin(admin: {
  title: string;
  user: string;
  password: string;
  email: string;
}): string | null {
  if (!admin.title.trim()) return 'Enter a site title.';
  if (!/^[a-zA-Z0-9 _.\-@]{1,60}$/.test(admin.user.trim())) {
    return 'Admin username: letters, numbers, spaces, _ . - @ (max 60 characters).';
  }
  if (admin.password.length < WP_ADMIN_PASSWORD_MIN) {
    return `Admin password must be at least ${WP_ADMIN_PASSWORD_MIN} characters.`;
  }
  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(admin.email.trim())) return 'Enter a valid admin email address.';
  return null;
}

/**
 * A site's Primary domain and aliases that are real internet names (`shop.com`), wildcards
 * left out: once the user confirms them, EnvKit maps them to this computer, so the real website
 * stops opening here (envkit-releases#256). The same rule as envkitd (`classifyHost`): names
 * under a local TLD or the configured one are local, and a domain EnvKit itself needs
 * ({@link reservedSiteNames}) is never one of them.
 */
export function publicSiteNames(hostname: string, aliases: readonly string[], tld: string): string[] {
  return siteNamesOfKind(hostname, aliases, tld, 'public');
}

/** The names among them under a domain EnvKit itself needs (github.com): refused by envkitd. */
export function reservedSiteNames(hostname: string, aliases: readonly string[], tld: string): string[] {
  return siteNamesOfKind(hostname, aliases, tld, 'reserved', true);
}

function siteNamesOfKind(hostname: string, aliases: readonly string[], tld: string, kind: HostKind, withWildcards = false): string[] {
  const out: string[] = [];
  for (const raw of [hostname, ...aliases]) {
    const h = raw.trim().replace(/\.+$/, '').toLowerCase();
    if (!h || (!withWildcards && h.startsWith('*.')) || out.includes(h)) continue;
    if (classifyHost(h, tld) === kind) out.push(h);
  }
  return out;
}

/**
 * An engine error that is the user's input being refused (a bad database name or table
 * prefix, a folder already in use, a missing field): shown inline in the dialog.
 */
export function isInputRefusal(message: string): boolean {
  return /^(Invalid (database name|table prefix)|A folder named|Project name is required|Table prefix)/i.test(message.trim());
}
