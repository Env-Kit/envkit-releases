import { normalizeSiteGroup } from '../../../shared/site-group';

/**
 * Grouping for the Sites page. A group is implicit — the set of sites sharing a
 * `group` title (see shared/site-group.ts) — so this is a pure projection over
 * the site list: no state, safe to memoize on the array identity.
 */
export interface SiteGroupSection<T> {
  title: string;
  sites: T[];
}

interface Groupable {
  name: string;
  group?: string;
}

export interface GroupedSites<T> {
  /** Named groups, sorted by title (case-insensitive, locale-aware). */
  groups: SiteGroupSection<T>[];
  /** Sites without a group, in their incoming (registry) order. */
  ungrouped: T[];
}

const byTitle = (a: string, b: string) =>
  a.localeCompare(b, undefined, { sensitivity: 'base' }) || a.localeCompare(b);

/**
 * Partition sites into named groups + the ungrouped rest. Incoming order is
 * preserved INSIDE each bucket (the registry already sorts favorites first,
 * then by name), so a favorite stays at the top of its group.
 */
export function groupSites<T extends Groupable>(sites: readonly T[]): GroupedSites<T> {
  const buckets = new Map<string, T[]>();
  const ungrouped: T[] = [];
  for (const site of sites) {
    let title: string | null = null;
    try {
      title = normalizeSiteGroup(site.group);
    } catch {
      title = null; // an over-long/legacy title on disk still shows the site
    }
    if (title === null) {
      ungrouped.push(site);
      continue;
    }
    const list = buckets.get(title);
    if (list) list.push(site);
    else buckets.set(title, [site]);
  }
  const groups = [...buckets.entries()]
    .sort(([a], [b]) => byTitle(a, b))
    .map(([title, list]) => ({ title, sites: list }));
  return { groups, ungrouped };
}

/** Distinct group titles across the sites, sorted like `groupSites`. */
export function groupTitles<T extends Groupable>(sites: readonly T[]): string[] {
  return groupSites(sites).groups.map((g) => g.title);
}

// ---- Collapsed-state persistence (renderer-local, per machine) ----
// Collapse is a viewing preference, not site data, so it lives in localStorage
// rather than the sites registry: it never syncs through IPC or the MCP surface.
const COLLAPSED_KEY = 'envkit.sites.collapsedGroups';

export function readCollapsedGroups(): Set<string> {
  try {
    const raw = localStorage.getItem(COLLAPSED_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.filter((x) => typeof x === 'string') : []);
  } catch {
    return new Set();
  }
}

export function writeCollapsedGroups(collapsed: ReadonlySet<string>): void {
  try {
    localStorage.setItem(COLLAPSED_KEY, JSON.stringify([...collapsed]));
  } catch {
    /* best-effort */
  }
}
