/**
 * Pure derivations behind the Dashboard: the one-line stack health verdict, the
 * compact service rows, and which sites the home page shows. Kept free of the
 * store / IPC so it can be unit-tested; Dashboard.tsx feeds it the live snapshot.
 */

import { minioStartLocked } from './silo';
import { isWebServerId } from '../../../shared/web-server';

export type ServiceState = 'running' | 'starting' | 'error' | 'stopped' | 'notSetUp';

/** Live state of one installed service, most urgent signal first. */
export function serviceState(input: {
  runtimeState: string | undefined;
  starting: boolean;
  /** A start error the UI captured (store rowErrors). */
  rowError: boolean;
}): ServiceState {
  if (input.starting) return 'starting';
  const rt = input.runtimeState;
  if (rt === 'running') return 'running';
  if (input.rowError || rt === 'error') return 'error';
  if (rt === 'not_configured') return 'notSetUp';
  return 'stopped';
}

export interface HealthInput {
  /** Names of services in the error state. */
  failing: string[];
  /** The selected web server (undefined when none is installed). */
  web?: { name: string; state: ServiceState };
  /** PHP as a separate stage (undefined when not installed or built into the web server). */
  php?: { state: ServiceState };
  running: number;
  installed: number;
  /** Names of installed runtimes that aren't services (Node.js, Go, Rust…). */
  runtimes?: string[];
}

export type HealthTone = 'ok' | 'warn' | 'error' | 'idle';

export interface Health {
  tone: HealthTone;
  /** i18n key under `dashboard.health`. */
  key: 'attention' | 'noWebServer' | 'nothingInstalled' | 'runtimesOnly' | 'stopped' | 'webStopped' | 'phpStopped' | 'allRunning' | 'someRunning';
  params?: Record<string, string | number>;
}

/**
 * One honest sentence, most urgent first: a failure, then a break in the
 * request path (sites can't load), then the plain running count.
 */
export function stackHealth(h: HealthInput): Health {
  if (h.failing.length > 0) return { tone: 'error', key: 'attention', params: { names: h.failing.join(', ') } };
  if (h.installed === 0) {
    // Node, Go, Rust… aren't services, but they are not "nothing" either.
    const names = h.runtimes ?? [];
    return names.length > 0
      ? { tone: 'idle', key: 'runtimesOnly', params: { names: names.join(', ') } }
      : { tone: 'idle', key: 'nothingInstalled' };
  }
  if (!h.web) return { tone: 'warn', key: 'noWebServer' };
  if (h.running === 0) return { tone: 'idle', key: 'stopped' };
  if (h.web.state !== 'running') return { tone: 'warn', key: 'webStopped', params: { name: h.web.name } };
  if (h.php && h.php.state !== 'running') return { tone: 'warn', key: 'phpStopped' };
  if (h.running === h.installed) return { tone: 'ok', key: 'allRunning' };
  return { tone: 'ok', key: 'someRunning', params: { running: h.running, installed: h.installed } };
}

/**
 * Services list order: failures first (they need the click), then running, then
 * the rest — stable inside each bucket so the catalog order still reads.
 */
export function sortServiceRows<T extends { state: ServiceState }>(rows: T[]): T[] {
  const rank = (s: ServiceState) => (s === 'error' ? 0 : s === 'starting' ? 1 : s === 'running' ? 2 : 3);
  return rows
    .map((row, i) => ({ row, i }))
    .sort((a, b) => rank(a.row.state) - rank(b.row.state) || a.i - b.i)
    .map((x) => x.row);
}

/**
 * Sites for the home page: favorites first, then the ones worked on last, then registry order
 * (the registry already sorts favorites first, then by name — re-asserted here
 * so the home page never depends on that). Disabled sites go last.
 */
export function pickHomeSites<T extends { name: string; favorite?: boolean; enabled?: boolean }>(
  sites: readonly T[] | undefined,
  limit: number,
  recent: readonly string[] = [],
): { shown: T[]; total: number } {
  const list = sites ?? [];
  const rank = (s: T) => (s.enabled === false ? 2 : s.favorite ? 0 : 1);
  const last = (s: T) => {
    const at = recent.indexOf(s.name);
    return at < 0 ? recent.length : at;
  };
  const shown = list
    .map((site, i) => ({ site, i }))
    .sort((a, b) => rank(a.site) - rank(b.site) || last(a.site) - last(b.site) || a.i - b.i)
    .slice(0, Math.max(0, limit))
    .map((x) => x.site);
  return { shown, total: list.length };
}

/** One installed, counted service as the Dashboard lists it. */
export interface ServiceRowModel {
  id: string;
  runtime: string;
  logoId: string;
  name: string;
  version?: string;
  /** Display port (":3306", "80 · SSL 443"); null when the engine reports none. */
  port: string | null;
  state: ServiceState;
  /** Why it failed — a captured start error, or the engine's own message. */
  reason?: string;
  /** The reason came from a UI-captured start error (dismissible). */
  dismissible: boolean;
}

/** A catalog row joined with its live snapshot (already looked up by the caller). */
export interface ServiceRowInput {
  id: string;
  runtime: string;
  installed: boolean;
  isWebServer: boolean;
  logoId: string;
  name: string;
  version?: string;
  runtimeState?: string;
  port: string | null;
  /** Engine runtime message (already translated). */
  message?: string;
}

/**
 * The rows the Dashboard counts and lists. Not-installed services only add to
 * `available`. Only the SELECTED web server is a service here — the others are
 * options of the header's switch, and counting them as "stopped" would make
 * "N of M running" and "All services running" lie whenever two are installed.
 * Likewise a stopped MinIO while SILO stands in for it ("Switch to SILO"): it
 * can't start until the user switches back, and its Start only threw.
 */
/**
 * A web server that is neither the selected one nor turned on as an extra one: the Services
 * page shows it "Inactive" with no Start. Dashboard and tray leave it out of the list and the
 * "N of M running" count alike (the tray counted it, "2/14" next to the Dashboard's "13").
 */
export function isInactiveWebServer(
  id: string,
  webId: string,
  extraWeb: readonly { id: string }[] | undefined,
  running = false,
): boolean {
  // One that runs anyway (left over from a switch) stays, so it can be seen and stopped.
  return isWebServerId(id) && id !== webId && !running && !(extraWeb ?? []).some((e) => e.id === id);
}

export function buildServiceRows(
  inputs: readonly ServiceRowInput[],
  ctx: {
    webId: string;
    starting: ReadonlySet<string>;
    rowErrors: ReadonlyMap<string, string>;
    replacesMinio?: boolean;
    /** Web servers turned on next to the selected one (status.extraWebServers). */
    extraWeb?: readonly { id: string }[];
  },
): { rows: ServiceRowModel[]; available: number } {
  const rows: ServiceRowModel[] = [];
  let available = 0;
  for (const input of inputs) {
    if (!input.installed) {
      available += 1;
      continue;
    }
    if (input.isWebServer && isInactiveWebServer(input.id, ctx.webId, ctx.extraWeb, input.runtimeState === 'running')) continue;
    if (minioStartLocked(input.id, ctx.replacesMinio === true, input.runtimeState === 'running')) continue;
    const rowError = ctx.rowErrors.get(input.id);
    const state = serviceState({
      runtimeState: input.runtimeState,
      starting: ctx.starting.has(input.id),
      rowError: Boolean(rowError),
    });
    const failed = state === 'error';
    rows.push({
      id: input.id,
      runtime: input.runtime,
      logoId: input.logoId,
      name: input.name,
      version: input.version,
      port: input.port,
      state,
      reason: failed ? rowError ?? (input.message || undefined) : undefined,
      dismissible: failed && Boolean(rowError),
    });
  }
  return { rows, available };
}

/** Which runtime answers a site's requests behind the web server. */
export type RuntimeKind = 'php' | 'node' | 'python' | 'static' | 'proxy';

/** Lane order on the routing board. */
export const RUNTIME_ORDER: readonly RuntimeKind[] = ['php', 'node', 'python', 'static', 'proxy'];

const PHP_FRAMEWORKS = new Set(['laravel', 'wordpress', 'php', 'symfony', 'hyde']);
// Laravel for Rust / Go apps are served by their `laravel dev` process like a Node dev server,
// even before Prepare has turned that process on (a linked app read as "Static files").
const NODE_SITE_FRAMEWORKS = new Set(['nextjs', 'nuxtjs', 'vite', 'angular', 'node', 'react', 'laravel-rust', 'laravel-go']);
const PYTHON_FRAMEWORKS = new Set(['python', 'django']);

export interface RuntimeSiteInput {
  framework: string;
  stack?: { id: string };
  php_version?: string;
  dev_server?: { enabled?: boolean };
}

/**
 * The runtime behind a site. PHP wins over a dev server (a Laravel app running
 * Vite is still served by PHP); a generic site is PHP only when its folder
 * names a PHP stack, otherwise the web server serves it as files.
 */
export function siteRuntime(site: RuntimeSiteInput): RuntimeKind {
  if (site.framework === 'proxy') return 'proxy';
  if (PYTHON_FRAMEWORKS.has(site.framework)) return 'python';
  if (site.php_version || PHP_FRAMEWORKS.has(site.framework)) return 'php';
  if (NODE_SITE_FRAMEWORKS.has(site.framework) || site.dev_server?.enabled) return 'node';
  if (site.framework === 'generic' && site.stack && site.stack.id !== 'static') return 'php';
  return 'static';
}

export interface RuntimeLane<T> {
  kind: RuntimeKind;
  sites: T[];
  /** Sites in the lane whose background processes are asleep. */
  asleep: number;
}

/**
 * One lane per runtime the sites use, in RUNTIME_ORDER. PHP also gets a lane
 * with no sites when it is installed — PHP-FPM is a supervised service, and
 * hiding it would hide its state.
 */
export function runtimeLanes<T extends RuntimeSiteInput & { asleep?: boolean }>(
  sites: readonly T[] | undefined,
  opts: { phpInstalled: boolean },
): RuntimeLane<T>[] {
  const byKind = new Map<RuntimeKind, T[]>();
  for (const site of sites ?? []) {
    const kind = siteRuntime(site);
    byKind.set(kind, [...(byKind.get(kind) ?? []), site]);
  }
  if (opts.phpInstalled && !byKind.has('php')) byKind.set('php', []);
  return RUNTIME_ORDER.filter((kind) => byKind.has(kind)).map((kind) => {
    const list = byKind.get(kind) ?? [];
    return { kind, sites: list, asleep: list.filter((s) => s.asleep).length };
  });
}

/** Count sites per label (e.g. "Laravel" × 9), most used first, stable on ties. */
export function countBy<T>(items: readonly T[], key: (item: T) => string): Array<{ key: string; count: number; first: T }> {
  const out = new Map<string, { key: string; count: number; first: T }>();
  for (const item of items) {
    const k = key(item);
    const hit = out.get(k);
    if (hit) hit.count += 1;
    else out.set(k, { key: k, count: 1, first: item });
  }
  return [...out.values()].sort((a, b) => b.count - a.count);
}

/** The runtimes `services.badges()` finds outside the bundled catalog. */
export interface MachineRuntimes {
  python: string | null;
  nodejs: string | null;
}

/**
 * The system Python and the nvm-managed Node (nvm-windows / nvm4w) count as
 * installed, exactly as the Services cards read them — otherwise the Dashboard
 * offers "Install Node.js" next to a Node.js card that says Ready (#146).
 */
export function machineRuntimes(badges: {
  python?: { installed: boolean; version: string | null } | null;
  nvm?: { installed: boolean; current: string | null } | null;
}): MachineRuntimes {
  const python = badges.python?.installed ? badges.python.version || null : null;
  const nodejs = badges.nvm?.installed && badges.nvm.current ? badges.nvm.current.replace(/^v/, '') || null : null;
  return { python, nodejs };
}
