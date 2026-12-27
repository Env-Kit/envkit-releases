/**
 * Per-site proxy routes: path prefixes a site's vhost forwards to other local
 * ports before its own catch-all (PHP, a dev server, a proxy port or static
 * files) sees the request. One `.test` hostname can then front several backends,
 * e.g. api.shop.test/users → :4001 and /orders → :4002.
 *
 * Shared by the engine (validation in mergeSitePatch, the three renderers) and
 * the renderer UI (the same messages before anything is sent).
 */
export interface ProxyRoute {
  /** URL path prefix, normalized: leading '/', no trailing '/', never just '/'. */
  path: string;
  /** Loopback port the prefix is forwarded to (127.0.0.1:<port>). */
  port: number;
  /** Forward without the prefix: /users/42 reaches the upstream as /42. */
  strip_prefix?: boolean;
}

/** Most routes a site can carry; a guard against a runaway patch, not a product limit. */
export const MAX_PROXY_ROUTES = 50;

/**
 * Characters a route path may use. The path is written verbatim into nginx,
 * Apache and Caddy config, so anything with syntax meaning in any of them
 * (whitespace, quotes, braces, `;`, `$`, `#`, `\`, `*`, `?`, `%`-escapes, which
 * nginx would compare against the DECODED path) is out — letters, digits and
 * `-._~/@:+` only. Renderers that use regexes escape `.` and `+` themselves.
 */
const PATH_RE = /^\/[A-Za-z0-9\-._~/@:+]*$/;

export type ProxyRouteProblem =
  | 'pathRequired'
  | 'pathSlash'
  | 'pathRoot'
  | 'pathChars'
  | 'pathDots'
  | 'pathDuplicate'
  | 'port'
  | 'tooMany';

const MESSAGES: Record<ProxyRouteProblem, string> = {
  pathRequired: 'Enter a path for every route.',
  pathSlash: 'A route path must start with "/".',
  pathRoot: 'A route cannot be "/" alone — that is the whole site.',
  pathChars: 'A route path can use letters, digits and - . _ ~ / @ : + only (no spaces, quotes or braces).',
  pathDots: 'A route path cannot contain "//", "." or ".." segments.',
  pathDuplicate: 'Each route path can only be used once.',
  port: 'Enter a port between 1 and 65535.',
  tooMany: `A site can have at most ${MAX_PROXY_ROUTES} proxy routes.`,
};

export class ProxyRouteError extends Error {
  constructor(
    readonly problem: ProxyRouteProblem,
    /** 0-based index of the offending row (−1 for list-level problems). */
    readonly index: number,
    readonly path?: string,
  ) {
    const where = index >= 0 ? `Proxy route ${index + 1}${path ? ` (${path})` : ''}: ` : 'Proxy routes: ';
    super(where + MESSAGES[problem]);
    this.name = 'ProxyRouteError';
  }
}

/** Trim and drop trailing slashes: ` /users/ ` → `/users`. `/` stays `/`. */
export function normalizeProxyRoutePath(raw: string): string {
  const p = String(raw ?? '').trim();
  const stripped = p.replace(/\/+$/, '');
  return stripped === '' && p.startsWith('/') ? '/' : stripped;
}

/** Why one path is invalid (after normalization), or null. */
export function proxyRoutePathProblem(raw: string): ProxyRouteProblem | null {
  const p = normalizeProxyRoutePath(raw);
  if (!p) return 'pathRequired';
  if (!p.startsWith('/')) return 'pathSlash';
  if (p === '/') return 'pathRoot';
  if (!PATH_RE.test(p)) return 'pathChars';
  if (p.slice(1).split('/').some((seg) => seg === '' || seg === '.' || seg === '..')) return 'pathDots';
  return null;
}

/** Whether `raw` is a usable port number. */
export function isValidProxyRoutePort(raw: unknown): boolean {
  const n = typeof raw === 'string' && raw.trim() !== '' ? Number(raw) : raw;
  return typeof n === 'number' && Number.isInteger(n) && n >= 1 && n <= 65535;
}

/**
 * Validate and normalize a route list (the user's order is kept). Throws a
 * {@link ProxyRouteError} naming the first bad row.
 */
export function normalizeProxyRoutes(input: unknown): ProxyRoute[] {
  if (input === null || input === undefined) return [];
  if (!Array.isArray(input)) throw new ProxyRouteError('pathRequired', -1);
  if (input.length > MAX_PROXY_ROUTES) throw new ProxyRouteError('tooMany', -1);
  const out: ProxyRoute[] = [];
  const seen = new Set<string>();
  input.forEach((row: unknown, i) => {
    const r = (row ?? {}) as { path?: unknown; port?: unknown; strip_prefix?: unknown };
    const rawPath = typeof r.path === 'string' ? r.path : '';
    const problem = proxyRoutePathProblem(rawPath);
    if (problem) throw new ProxyRouteError(problem, i, rawPath.trim() || undefined);
    const p = normalizeProxyRoutePath(rawPath);
    if (seen.has(p)) throw new ProxyRouteError('pathDuplicate', i, p);
    seen.add(p);
    if (!isValidProxyRoutePort(r.port)) throw new ProxyRouteError('port', i, p);
    const route: ProxyRoute = { path: p, port: Number(r.port) };
    if (r.strip_prefix === true) route.strip_prefix = true;
    out.push(route);
  });
  return out;
}

/**
 * Routes in render order: longest path first, so `/api/users` is tried before
 * `/api` by servers that match in file order (Apache's rewrite rules, Caddy's
 * named-matcher handles). Tolerant: anything invalid in a hand-edited registry
 * is dropped rather than rendered into a config that could take the server down.
 */
export function proxyRoutesForRender(routes: readonly ProxyRoute[] | undefined): ProxyRoute[] {
  if (!routes?.length) return [];
  const seen = new Set<string>();
  const valid: ProxyRoute[] = [];
  for (const r of routes) {
    if (!r || typeof r.path !== 'string' || proxyRoutePathProblem(r.path)) continue;
    if (!isValidProxyRoutePort(r.port)) continue;
    const p = normalizeProxyRoutePath(r.path);
    if (seen.has(p)) continue;
    seen.add(p);
    valid.push({ path: p, port: Number(r.port), ...(r.strip_prefix === true ? { strip_prefix: true } : {}) });
  }
  return valid.sort((a, b) => b.path.length - a.path.length || (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
}
