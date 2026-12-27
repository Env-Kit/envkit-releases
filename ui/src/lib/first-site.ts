/**
 * Pure logic behind the onboarding "Your first site" step (App.tsx →
 * FirstRunOnboarding): which starters the chosen goals offer, a free site name,
 * the plain-language class of a creation error, and where Done lands. No React,
 * no IPC — the wizard calls the existing site-creation IPC with what these decide.
 */
import type { OnboardingGoal, OnboardingPath, SiteCreateFailReason } from '@shared/analytics-events';

/**
 * A starter the wizard can create through an EXISTING engine path:
 * - `php`     → createEmpty with the index.php starter (no download, seconds)
 * - `html`    → createEmpty with the index.html starter (no download, seconds)
 * - `node`    → createNode 'node' (npm init + a tiny http server, no packages)
 * - `vite`    → createNode 'vite' (React + TypeScript, downloads packages)
 * - `laravel` → createLaravel (composer create-project, downloads packages)
 * - `wordpress` → createWordPress (downloads WordPress, makes its database)
 */
export type FirstSiteStarter = 'php' | 'html' | 'node' | 'vite' | 'laravel' | 'wordpress';

export interface FirstSiteOption {
  id: FirstSiteStarter;
  /** The default pick (the first option). */
  recommended: boolean;
  /** Downloads packages — the card says it takes longer. */
  slow: boolean;
}

/** What the install step left installed (only these tools gate a starter). */
export interface FirstSiteTools {
  php: boolean;
  composer: boolean;
  mysql: boolean;
  node: boolean;
}

const SLOW: ReadonlySet<FirstSiteStarter> = new Set<FirstSiteStarter>(['vite', 'laravel', 'wordpress']);

/**
 * The starters to offer for the chosen onboarding goals, in the goals' order; the
 * first one is the default, and it is what the goal says (Laravel gives Laravel). A starter whose runtime is missing is left out (it
 * would only fail). When a goal with starters was chosen but none of them can
 * run, the plain HTML page is offered so the user still ends with a site.
 * Python alone, or no goal at all, offers none — only "link a folder".
 */
export function firstSiteOptions(
  goals: Iterable<OnboardingGoal>,
  tools: FirstSiteTools,
): FirstSiteOption[] {
  const chosen = new Set(goals);
  const ids: FirstSiteStarter[] = [];
  const add = (id: FirstSiteStarter) => {
    if (!ids.includes(id)) ids.push(id);
  };
  if (chosen.has('laravel') && tools.php) {
    // What was picked, first; the one-file page is the quick way to see that PHP works.
    if (tools.composer) add('laravel');
    add('php');
  }
  if (chosen.has('wordpress') && tools.php && tools.mysql) add('wordpress');
  if (chosen.has('node') && tools.node) {
    add('node');
    add('vite');
  }
  const hasStarters = chosen.has('laravel') || chosen.has('wordpress') || chosen.has('node');
  if (ids.length === 0 && hasStarters) add('html');
  return ids.map((id, i) => ({ id, recommended: i === 0, slow: SLOW.has(id) }));
}

/** Folder/site name a starter is created under (before de-duplication). */
export function firstSiteBaseName(starter: FirstSiteStarter): string {
  if (starter === 'laravel') return 'hello-laravel';
  if (starter === 'wordpress') return 'hello-wordpress';
  if (starter === 'vite') return 'hello-vite';
  if (starter === 'node') return 'hello-node';
  return 'hello';
}

/**
 * `base` if no site/folder uses it, else `base-2`, `base-3`, … (case-insensitive,
 * because hostnames and Windows folders are).
 */
export function pickFreeSiteName(base: string, taken: Iterable<string>): string {
  const used = new Set([...taken].map((n) => n.toLowerCase()));
  if (!used.has(base.toLowerCase())) return base;
  for (let i = 2; ; i += 1) {
    const candidate = `${base}-${i}`;
    if (!used.has(candidate.toLowerCase())) return candidate;
  }
}

/**
 * Site name for a linked folder, sanitized like the engine does
 * (safe_site_name in config.rs): the last path segment, letters/digits/`_.-` only, and never
 * starting with `-`, `.` or `_` or ending with `-` or `.` (`متجر-be` is `be`).
 */
export function siteNameFromFolder(folder: string): string {
  const last = folder.replace(/[\\/]+$/, '').split(/[\\/]/).pop() ?? '';
  return last.replace(/[^\w.-]/g, '').replace(/^[-._]+|[-.]+$/g, '') || 'my-site';
}

/** One first-site creation the wizard can run (and Retry re-runs). */
export type FirstSiteAttempt = { kind: 'starter'; starter: FirstSiteStarter } | { kind: 'link'; folder: string };

/** The part of a registered site the first-site decisions read. */
export interface FirstSiteSiteRef {
  name: string;
  root: string;
}

/** A site name a failed attempt tried last (it may have been registered before the failure). */
export interface FirstSiteFailure {
  attempt: FirstSiteAttempt;
  name: string;
  /** The site was finished; getting its project running is what failed. */
  preparing?: boolean;
}

/**
 * What an attempt should do, decided from a FRESH site list:
 * - `existing` — the site is already registered: finish with it, after
 *   re-running the post-registration steps when `reprovision` (the failed
 *   attempt registered it, then apply/hosts/cert failed).
 * - `create`   — make a new site from `base`; `autoRename` lets a name clash
 *   move on to `base-2`, `base-3`… (starters only — a linked folder never gets
 *   a second, renamed registration).
 */
export type FirstSitePlan =
  | { action: 'existing'; name: string; reprovision: boolean }
  | { action: 'create'; base: string; autoRename: boolean };

/** Same folder, ignoring separators style, trailing slashes and (optionally) case. */
export function sameFolder(a: string, b: string, caseInsensitive: boolean): boolean {
  const norm = (p: string) => {
    let s = p.trim().replace(/\\/g, '/').replace(/\/{2,}/g, '/');
    if (s.length > 1) s = s.replace(/\/+$/, '');
    return caseInsensitive ? s.toLowerCase() : s;
  };
  return norm(a) === norm(b);
}

function sameAttempt(a: FirstSiteAttempt, b: FirstSiteAttempt, caseInsensitive: boolean): boolean {
  if (a.kind === 'starter' && b.kind === 'starter') return a.starter === b.starter;
  if (a.kind === 'link' && b.kind === 'link') return sameFolder(a.folder, b.folder, caseInsensitive);
  return false;
}

export function planFirstSiteAttempt(
  attempt: FirstSiteAttempt,
  sites: readonly FirstSiteSiteRef[],
  opts: { failed: FirstSiteFailure | null; caseInsensitivePaths: boolean },
): FirstSitePlan {
  const ci = opts.caseInsensitivePaths;
  const failed = opts.failed && sameAttempt(opts.failed.attempt, attempt, ci) ? opts.failed : null;
  if (attempt.kind === 'link') {
    const linked = sites.find((s) => sameFolder(s.root, attempt.folder, ci));
    if (linked) return { action: 'existing', name: linked.name, reprovision: failed !== null && !failed.preparing };
    return { action: 'create', base: siteNameFromFolder(attempt.folder), autoRename: false };
  }
  if (failed) {
    const failedName = failed.name.toLowerCase();
    const leftover = sites.find((s) => s.name.toLowerCase() === failedName);
    if (leftover) return { action: 'existing', name: leftover.name, reprovision: true };
  }
  return { action: 'create', base: firstSiteBaseName(attempt.starter), autoRename: true };
}

/** Max names a fresh starter tries (base, base-2 … base-9) before giving up. */
export const FIRST_SITE_MAX_RENAMES = 8;

/**
 * Whether a failed create should move on to the next free name: only an
 * `exists` clash, only for a plan that allows renaming, within the cap. Any
 * other failure (port, cert, web server…) can come AFTER the site was
 * registered, so renaming then would leave an orphan behind.
 */
export function shouldRenameAfterError(plan: FirstSitePlan, kind: FirstSiteErrorKind, tries: number): boolean {
  return plan.action === 'create' && plan.autoRename && kind === 'exists' && tries < FIRST_SITE_MAX_RENAMES;
}

/**
 * The plain-language class of a failed first-site creation, each with its own
 * next step in the wizard. `exists` on a starter is handled silently (retry
 * under the next free name); on a linked folder it is shown.
 */
export type FirstSiteErrorKind =
  | 'exists'
  | 'runtime'
  | 'port'
  | 'cert'
  | 'webserver'
  | 'network'
  | 'unknown';

export function classifyFirstSiteError(message: string): FirstSiteErrorKind {
  const m = message || '';
  if (/already exists|already registered|already used by site/i.test(m)) return 'exists';
  if (/PHP is not installed|Composer is not installed|MySQL\/MariaDB is not installed|No Node\.js runtime|npm(?:\.cmd)?: (?:command )?not found|ENOENT.*\b(?:npm|npx|php|composer)\b/i.test(m)) {
    return 'runtime';
  }
  if (/EADDRINUSE|address already in use|port (?:80|443)\b|:(?:80|443)\b|ports? .*(?:in use|busy|taken)/i.test(m)) {
    return 'port';
  }
  if (/certificate|\bCA\b|\bmkcert\b|not trusted|self[- ]signed|\bTLS\b|\bSSL\b/i.test(m)) return 'cert';
  if (/web server|nginx|apache|caddy|frankenphp|httpd|not running|failed to start/i.test(m)) {
    return 'webserver';
  }
  // The Rust engine's wording too (reqwest / std::io): "error sending request for url",
  // "dns error", "tcp connect error", "connection refused (os error 61/111/10061)".
  if (/ENOTFOUND|ETIMEDOUT|ECONNRESET|ECONNREFUSED|EAI_AGAIN|getaddrinfo|fetch failed|network|registry|offline|timed out|error sending request|dns error|tcp connect error|connection (?:refused|reset)|os error (?:61|111|10061|10060|10054)|failed to lookup address/i.test(m)) {
    return 'network';
  }
  return 'unknown';
}

/**
 * Where the wizard's Done lands. A fresh start that made a site opens that
 * site's page; one that made no site opens the Dashboard (Rust, Go or just the
 * tools have no use for an empty Sites list), or Sites when it can still make one.
 * A backup or a Laragon/Herd/XAMPP import brings its own sites: the Sites list.
 */
export function onboardingDoneRoute(
  path: OnboardingPath,
  siteName: string | null,
  canCreateSite = true,
): string {
  if (path !== 'fresh') return '/sites';
  if (siteName) return `/sites/${encodeURIComponent(siteName)}`;
  return canCreateSite ? '/sites' : '/';
}

/**
 * A finer, message-free code for the `site.create_failed` event: what failed, so a report of an
 * "unknown" first-site failure says where to look ("unknown" alone says
 * nothing). Never a path, name or the message itself.
 */
export function firstSiteFailCode(message: string): SiteCreateFailReason {
  const kind = classifyFirstSiteError(message);
  if (kind !== 'unknown') return kind;
  const m = message || '';
  const codes: [RegExp, SiteCreateFailReason | 'os_error'][] = [
    [/access is denied|permission denied|os error (?:5|13)\b|EACCES|EPERM/i, 'permission'],
    [/composer/i, 'composer'],
    [/\bgit\b/i, 'git'],
    [/\bnpm\b|\bnpx\b|node_modules/i, 'npm'],
    [/\bphp\b|php-cgi|php\.exe/i, 'php'],
    [/mysql|mariadb|database/i, 'database'],
    [/wordpress|wp-cli/i, 'wordpress'],
    [/download|sha256|checksum|digest|archive|unzip|extract/i, 'download'],
    [/hosts file|\/etc\/hosts|drivers\\etc\\hosts|hosts/i, 'hosts'],
    [/os error (\d+)/i, 'os_error'],
    [/exit(?:ed)? (?:with )?(?:code|status)?:? ?-?\d+/i, 'exit'],
    [/invalid site name|site name/i, 'name'],
    [/no such file|not found|cannot find|does not exist/i, 'missing'],
  ];
  for (const [re, code] of codes) {
    const hit = re.exec(m);
    if (hit) return code === 'os_error' ? (`os_error_${Number(hit[1])}` as const) : code;
  }
  return 'unknown';
}

/**
 * Why no web server came up, from what Start all returned (the Rust engine's list of
 * `{ id, state, reason }`; anything else says nothing). Null when one runs. Read from Start's own
 * answer, not a later status: the supervisor retries and shows the server as "starting" by then.
 */
export function webServerStartFailure(started: unknown, webServers: readonly string[]): string | null {
  if (!Array.isArray(started)) return null;
  const web = (started as { id?: string; state?: string; reason?: string | null }[]).filter((s) => webServers.includes(s?.id ?? ''));
  if (web.some((s) => s.state === 'running')) return null;
  const down = web.find((s) => s.state === 'failed');
  return down ? down.reason || `${down.id} failed to start` : null;
}
