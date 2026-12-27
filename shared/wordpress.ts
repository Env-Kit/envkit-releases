/**
 * WordPress one-click site — the constants and types shared by the engine
 * (download/unpack/configure/install) and the renderer (dialog + toasts).
 */

/**
 * The bundled WordPress release. Bumping it = download the new zip once, verify
 * it against wordpress.org's published .sha1, upload it to the `services`
 * prerelease of Env-Kit/envkit-releases (so an install never depends on one address),
 * and update BOTH constants below. WordPress updates itself in place after the
 * first login, so users are never stuck on this version.
 */
export const WORDPRESS_VERSION = '7.1.4';
export const WORDPRESS_ZIP = `wordpress-${WORDPRESS_VERSION}.zip`;
/** sha256 of the zip above — verified against wordpress.org's .sha1 on 2026-11-08. */
export const WORDPRESS_SHA256 = 'a147146c159362778ecbbbfb07bb20ddf4e85b130f971c824e656a8f938c5f87';

/** MySQL/MariaDB schema name — the same rule databases.ts enforces. */
export const DB_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]{0,62}$/;

/** Minimum admin password length we ask for (WordPress itself accepts weaker, flagged). */
export const WP_ADMIN_PASSWORD_MIN = 8;

/**
 * Derive a database name from a project folder name: lower-case, every character but a letter,
 * digit or `_` (so `-` too) becomes `_`, runs collapse, a leading digit gets `db_`, 63-char
 * cap. Never empty — a name that sanitizes to nothing (e.g. "***") becomes `wordpress`.
 * Mirrors the Rust engine's `sanitize_db_name` and always passes `DB_NAME_RE`.
 */
export function sanitizeDbName(siteName: string): string {
  const cleaned = siteName
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_]+/g, '_')
    .replace(/^_+|_+$/g, '');
  if (!cleaned) return 'wordpress';
  const named = /^[0-9]/.test(cleaned) ? `db_${cleaned}` : cleaned;
  return named.slice(0, 63).replace(/_+$/g, '');
}

export interface WordPressAdmin {
  /** Blog title shown in the dashboard and the default theme header. */
  title: string;
  user: string;
  password: string;
  email: string;
}

/**
 * Build the auto-install admin from loose form/tool fields. Username, password
 * and email are all required (null otherwise → the browser wizard); the title
 * falls back to `fallbackTitle` (the site name). The password is kept verbatim.
 */
export function wordPressAdminFromFields(
  fields: { title?: string; user?: string; password?: string; email?: string },
  fallbackTitle: string,
): WordPressAdmin | null {
  const user = fields.user?.trim() ?? '';
  const password = fields.password ?? '';
  const email = fields.email?.trim() ?? '';
  if (!user || !password || !email) return null;
  return { title: fields.title?.trim() || fallbackTitle, user, password, email };
}

export interface WordPressCreateOptions {
  /** Defaults to sanitizeDbName(<folder name>). */
  dbName?: string;
  /**
   * When set, EnvKit finishes WordPress's own install step over loopback so the
   * site opens straight to a working dashboard. Omit/null → the files and the
   * database are prepared and the user completes the wizard in the browser.
   */
  admin?: WordPressAdmin | null;
  /**
   * Rust app only (issue #196). Omit = the pinned WORDPRESS_VERSION from EnvKit's mirror
   * (sha256). `'latest'` or a release number downloads from wordpress.org, checked against
   * the .sha1 wordpress.org publishes for that zip.
   */
  version?: string;
  /**
   * Rust app only (issue #262): the `$table_prefix` written to wp-config.php. Omit / blank =
   * WordPress's `wp_`. Letters, digits and `_` (max 32).
   */
  tablePrefix?: string;
}

/** The releases New project → WordPress → Version offers (Rust app: op `wordpress.versions`). */
export interface WordPressVersions {
  /** The pinned, mirrored, sha256-checked release (the default). */
  pinned: string;
  /** wordpress.org's newest release; null when wordpress.org could not be reached. */
  latest: string | null;
  /** Each supported branch's newest release, newest first (empty offline). */
  versions: string[];
  /** Why the list could not be read (offline, proxy, ...). */
  error?: string;
}

export type WordPressOutcome =
  /** Admin user created; /wp-admin logs in. */
  | 'installed'
  /** Files + database are in place; the browser wizard finishes the setup. */
  | 'wizard'
  /** The database already held a WordPress install (reused a DB) — nothing was overwritten. */
  | 'already-installed'
  /** Auto-install was requested but could not complete; the wizard URL still works. */
  | 'install-failed';

/**
 * WHERE the automatic install stopped, as a fixed, non-identifying code.
 *
 * `detail` carries the real message for the user, but it can quote the site's
 * own paths and hostnames, so it never leaves the machine. This does: it is the
 * only thing analytics learns beyond `outcome`, and without it an
 * `install-failed` report says nothing about what to fix. Keep the set small
 * and keep every member free of user data.
 */
export type WordPressFailureReason =
  /** The web server or PHP would not start, so nothing was ever requested. */
  | 'server-start'
  /** No HTTP response at all — connection refused/reset, host unreachable. */
  | 'unreachable'
  /** The request timed out. */
  | 'timeout'
  /** The setup page answered a non-200 status (see `status`). */
  | 'probe-status'
  /** 200, but the body was not WordPress's setup form. */
  | 'probe-not-setup'
  /** The install POST answered a non-200 status (see `status`). */
  | 'install-status'
  /** WordPress echoed a validation error instead of installing. */
  | 'install-rejected'
  /** 200 from the install POST, but no success marker in the body. */
  | 'install-unconfirmed'
  /** Something else threw; the shape did not match any case above. */
  | 'unknown';

export interface WordPressCreateResult {
  name: string;
  hostname: string;
  /** https://<hostname>/ */
  url: string;
  /** https://<hostname>/wp-admin/ */
  adminUrl: string;
  /** The wizard URL, useful when outcome is 'wizard' or 'install-failed'. */
  installUrl: string;
  dbName: string;
  version: string;
  outcome: WordPressOutcome;
  /** Why the automatic install did not complete (outcome 'install-failed'). */
  detail?: string;
  /** Where it stopped (outcome 'install-failed') — safe to report. */
  reason?: WordPressFailureReason;
  /** The HTTP status behind a 'probe-status' / 'install-status' reason. */
  status?: number;
}

/** What the loopback auto-install step reports — shared by every entry point that runs it. */
export type WordPressInstallResult = Pick<WordPressCreateResult, 'outcome' | 'detail' | 'reason' | 'status'>;
