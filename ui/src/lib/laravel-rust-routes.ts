/**
 * Laravel for Rust's `route:list --json` (the engine's `routes` action) read for the site page's
 * route table: each route's methods, URI, optional domain, handler and middleware.
 */
export interface RustRoute {
  methods: string[];
  uri: string;
  domain: string | null;
  handler: string;
  middleware: string[];
}

const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []);

/** The routes, or null when `raw` isn't the JSON list (an older framework: show the text). */
export function parseRustRoutes(raw: unknown): RustRoute[] | null {
  if (!Array.isArray(raw)) return null;
  const out: RustRoute[] = [];
  for (const r of raw) {
    if (!r || typeof r !== 'object') continue;
    const o = r as Record<string, unknown>;
    if (typeof o.uri !== 'string') continue;
    out.push({
      methods: strings(o.methods).map((m) => m.toUpperCase()),
      uri: o.uri,
      domain: typeof o.domain === 'string' && o.domain !== '' ? o.domain : null,
      handler: typeof o.handler === 'string' ? o.handler : '',
      middleware: strings(o.middleware),
    });
  }
  return out;
}

/** The methods a row shows: HEAD rides along with GET, so it is left out beside it. A route with
 *  none listed answers every method (Laravel for Go's fallback and storage routes): `ANY`. */
export function shownMethods(methods: string[]): string[] {
  if (methods.length === 0) return ['ANY'];
  const has = (m: string) => methods.includes(m);
  return methods.filter((m) => !(m === 'HEAD' && has('GET')));
}

export type MethodTone = 'accent' | 'success' | 'warning' | 'danger' | 'neutral';

/** The badge tone of a method: reads stay blue, writes green, changes amber, deletes red. */
export function methodTone(method: string): MethodTone {
  switch (method) {
    case 'GET':
    case 'HEAD':
    case 'OPTIONS':
      return 'accent';
    case 'POST':
      return 'success';
    case 'PUT':
    case 'PATCH':
      return 'warning';
    case 'DELETE':
      return 'danger';
    default:
      return 'neutral';
  }
}

/** Routes whose URI, handler, domain or method contains `q` (case-insensitive). */
export function filterRoutes(routes: RustRoute[], q: string): RustRoute[] {
  const needle = q.trim().toLowerCase();
  if (!needle) return routes;
  return routes.filter((r) => [r.uri, r.handler, r.domain ?? '', ...r.methods].some((f) => f.toLowerCase().includes(needle)));
}
