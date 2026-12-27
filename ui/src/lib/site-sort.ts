/**
 * Sites page order. Stored in config.toml
 * `[general] sites_sort`; the default ("name") is never written, so a config
 * that never changed it stays as it was. Favorites stay on top in every order
 * (today's list: favorites first, then name), and ties fall back to the name.
 *
 * Custom is the user's dragged order, `[general] sites_order` (site names). A site the list
 * doesn't name yet (added since) follows the named ones, oldest added first, so a new site lands
 * at the end; a removed one is dropped from the list by the engine. Favorites stay on top here too.
 */

export const SITE_SORTS = ['name', 'recent', 'added', 'running', 'framework', 'custom'] as const;
export type SiteSort = (typeof SITE_SORTS)[number];
export const DEFAULT_SITE_SORT: SiteSort = 'name';

export function readSiteSort(value: unknown): SiteSort {
  return typeof value === 'string' && (SITE_SORTS as readonly string[]).includes(value)
    ? (value as SiteSort)
    : DEFAULT_SITE_SORT;
}

export interface SortableSite {
  name: string;
  favorite?: boolean;
  enabled?: boolean;
  asleep?: boolean;
  /** ISO time the site was added to EnvKit (sites.json `added_at`); absent on older sites. */
  added_at?: string;
}

export interface SiteSortFacts {
  /** ISO time the site was last opened (Site Sleep's usage), or null. */
  lastVisit?: (name: string) => string | null | undefined;
  /** Whether something of the site runs now (background processes or its dev process). */
  running?: (name: string) => boolean;
  /** The framework/stack label the page shows. */
  framework?: (site: SortableSite) => string;
  /** The Custom order (site names). */
  order?: readonly string[];
}

/** `[general] sites_order` as a clean name list (anything else reads as empty). */
export function readSiteOrder(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const out: string[] = [];
  for (const v of value) {
    if (typeof v !== 'string') continue;
    const s = v.trim();
    if (s && !out.includes(s)) out.push(s);
  }
  return out;
}

function time(iso: string | null | undefined): number | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  return Number.isFinite(t) ? t : null;
}

/** Newest first; a missing time goes last. */
function byTimeDesc(a: number | null, b: number | null): number {
  if (a === b) return 0;
  if (a === null) return 1;
  if (b === null) return -1;
  return b - a;
}

/** Oldest first; a missing time goes first (sites from before added_at existed). */
function byTimeAsc(a: number | null, b: number | null): number {
  if (a === b) return 0;
  if (a === null) return -1;
  if (b === null) return 1;
  return a - b;
}

/** Running, then idle, then asleep, then disabled. */
function activity(site: SortableSite, running: boolean): number {
  if (site.enabled === false) return 3;
  if (running) return 0;
  if (site.asleep) return 2;
  return 1;
}

const byName = (a: SortableSite, b: SortableSite) =>
  a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true }) || a.name.localeCompare(b.name);

/** A new array in the chosen order (the input is left alone). */
export function sortSites<T extends SortableSite>(sites: readonly T[], mode: SiteSort, facts: SiteSortFacts = {}): T[] {
  // One comparison per mode, on values read once per site.
  const rankOf = new Map((mode === 'custom' ? facts.order ?? [] : []).map((n, i) => [n, i]));
  const read = (site: T) => ({
    site,
    when:
      mode === 'recent' ? time(facts.lastVisit?.(site.name)) : mode === 'added' || mode === 'custom' ? time(site.added_at) : null,
    rank:
      mode === 'running'
        ? activity(site, facts.running?.(site.name) === true)
        : mode === 'custom'
          ? (rankOf.get(site.name) ?? Number.MAX_SAFE_INTEGER)
          : 0,
    label: mode === 'framework' ? (facts.framework?.(site) ?? '').toLocaleLowerCase() : '',
  });
  return sites
    .map(read)
    .sort((a, b) => {
      const fav = Number(b.site.favorite === true) - Number(a.site.favorite === true);
      if (fav) return fav;
      const c =
        mode === 'recent' || mode === 'added'
          ? byTimeDesc(a.when, b.when)
          : mode === 'running'
            ? a.rank - b.rank
            : mode === 'framework'
              ? a.label.localeCompare(b.label)
              : mode === 'custom'
                ? a.rank - b.rank || byTimeAsc(a.when, b.when)
                : 0;
      return c || byName(a.site, b.site);
    })
    .map((r) => r.site);
}
