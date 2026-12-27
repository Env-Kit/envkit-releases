/**
 * Errors that come with a next step: the engine's message stays as it is (the CLI and MCP get
 * the same text), and the window turns a few of them into one click. Pure matchers on the RAW
 * message, so they can be tested without React; `runAction` (lib/action.tsx) uses them.
 */

/** Where Services → FTP → Settings → Users opens with the add-user form focused (FtpSettings). */
export const FTP_USERS_HASH = '#/services/ftp?focus=users';

/** ftp::NO_USERS_MESSAGE: Start on FTP before any user exists. */
export function isFtpNoUsers(raw: string): boolean {
  return /Add an FTP user first: Services → FTP → (?:Settings → )?Users\./.test(raw);
}

/**
 * A failure that installing the Microsoft Visual C++ runtime can fix: something "can't start on
 * this PC" because of it (php_runs, the web server config check), or EnvKit's own install of it
 * was declined or failed (vcredist::note). `min` is the runtime the message names ("14.50").
 * Null when installing again can't help: Windows has to restart first, the runtime was installed
 * and didn't fix it, or this PC already has a new enough one.
 */
export function vcRedistFix(raw: string): { min?: string } | null {
  const named =
    /can't start on this PC:[^\n]*Visual C\+\+/i.test(raw) ||
    /Microsoft Visual C\+\+ Redistributable for you/.test(raw);
  if (!named) return null;
  if (/Windows has to restart|EnvKit installed the Microsoft Visual C\+\+|already has a new enough Microsoft Visual C\+\+/.test(raw)) {
    return null;
  }
  const min = /\b(\d+\.\d+) or newer\b/.exec(raw)?.[1];
  return min ? { min } : {};
}

/** The PHP version a runtime failure says to make the default again ("then make PHP 8.5.13 the default again"). */
export function vcFixDefaultVersion(raw: string): string | null {
  return /make PHP (\d+(?:\.\d+)*) the default again/.exec(raw)?.[1] ?? null;
}

/** engine.rs php_no_default: Start with no default PHP. */
export function isPhpNoDefault(raw: string): boolean {
  return /No PHP is the default right now: none of the installed versions \(/.test(raw);
}

function compareVersions(a: string, b: string): number {
  const pa = a.split('.').map((p) => Number.parseInt(p, 10) || 0);
  const pb = b.split('.').map((p) => Number.parseInt(p, 10) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d !== 0) return d;
  }
  return 0;
}

/**
 * No default PHP with several versions installed: the newest, for "Make PHP x default". Null for
 * any other message, and with one version (Start already made that one the default, or tried).
 */
export function phpNoDefaultPick(raw: string): string | null {
  const list = /No PHP is the default right now: none of the installed versions \(([^)\n]*)\)/.exec(raw)?.[1];
  if (!list) return null;
  const versions = list
    .split(',')
    .map((v) => v.trim())
    .filter((v) => /^\d+(?:\.\d+)*$/.test(v));
  if (versions.length < 2) return null;
  const sorted = [...versions].sort(compareVersions);
  return sorted[sorted.length - 1] ?? null;
}
