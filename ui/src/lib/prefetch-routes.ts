/** Warm lazy route chunks before navigation so page switches feel instant. */
import { extensions } from '@extensions';
import { ROUTE_PAGES } from './route-modules';

const P = ROUTE_PAGES;
const PREFETCH: Partial<Record<string, () => Promise<unknown>>> = {
  '/': () => P.Dashboard.load(),
  '/sites': () => P.Sites.load(),
  '/services': () => Promise.all([P.ServicesLayout.load(), P.Services.load()]),
  '/databases': () => P.Databases.load(),
  '/tools': () => P.Tools.load(),
  '/settings': () => P.Settings.load(),
  '/ai': () => Promise.all([P.Ai.load(), import('@/pages/ai/SetupPanel')]),
  '/dumps': () => P.Dumps.load(),
  '/monitor': () => P.Monitor.load(),
  '/logs': () => P.Logs.load(),
  '/mailpit': () => P.Mailpit.load(),
  '/cron': () => P.Cron.load(),
  '/servers': () => P.Ssh.load(),
  // Every page under an extension's address: one whose component isn't known yet renders
  // through React.lazy and opens ~300-400 ms behind the click even with the chunk in memory.
  ...Object.fromEntries(extensions.pages.map((p) => [p.base, () => Promise.all(p.routes.map((r) => r.page.load()))])),
};

const warmed = new Set<string>();

export function prefetchRoute(path: string): Promise<unknown> {
  const load = PREFETCH[path];
  if (!load || warmed.has(path)) return Promise.resolve();
  warmed.add(path);
  return load().catch(() => undefined);
}

/**
 * The order the idle warm-up loads route chunks in: the busiest pages first. Every
 * sidebar page is in it, so a first visit never waits for its chunk (perf-nav plan,
 * Linux: a first visit took 400-1100 ms against 30-400 ms for a repeat one). A warmed
 * page then renders without suspending (route-modules.ts).
 */
export const IDLE_PREFETCH_ORDER = [
  '/services',
  '/sites',
  '/databases',
  '/ai',
  '/settings',
  '/tools',
  '/logs',
  '/monitor',
  '/dumps',
  '/mailpit',
  '/cron',
  '/servers',
  ...extensions.nav.map((i) => i.to),
  '/',
];

export function prefetchRoutesIdle(): void {
  // One chunk per idle slot, so the warm-up never holds a frame the user is waiting for.
  // NOTE: no envkit.status() here — the store's scheduled full refresh is the
  // single owner of the (expensive) full status call and feeds
  // prefetchDatabasesDetails itself; a second racing call doubled the
  // port-conflict netstat + catalog build at startup.
  const queue = [...IDLE_PREFETCH_ORDER];
  const idle = (fn: () => void) => {
    if (typeof requestIdleCallback === 'function') requestIdleCallback(fn, { timeout: 8000 });
    else window.setTimeout(fn, 300);
  };
  const next = () => {
    const path = queue.shift();
    if (!path) return;
    void prefetchRoute(path).then(() => idle(next));
  };
  if (typeof requestIdleCallback === 'function') idle(next);
  else window.setTimeout(next, 2000);
}

/** Route chunks a navigation needs, awaited before a page transition starts. */
const ROUTE_CHUNKS: Array<[RegExp, () => Promise<unknown>]> = [
  [/^\/services\/.+/, () => Promise.all([P.ServicesLayout.load(), P.ServiceDetail.load()])],
  [/^\/services$/, () => Promise.all([P.ServicesLayout.load(), P.Services.load()])],
  [/^\/sites\/.+/, () => P.SiteDetail.load()],
  [/^\/logs/, () => P.Logs.load()],
  [/^\/mailpit/, () => P.Mailpit.load()],
  [/^\/cron/, () => P.Cron.load()],
];

export function loadRoute(path: string): Promise<unknown> {
  const hit = ROUTE_CHUNKS.find(([re]) => re.test(path));
  if (hit) return hit[1]();
  const base = `/${path.split('/')[1] ?? ''}`;
  return PREFETCH[base]?.() ?? Promise.resolve();
}
