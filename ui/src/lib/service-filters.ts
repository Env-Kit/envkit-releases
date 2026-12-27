import { SERVICE_CATEGORIES, serviceCategoryOf, type ServiceCategory } from '../../../shared/service-categories';

/** Status filter on the Services page. */
export const SERVICE_STATUS_FILTERS = ['all', 'installed', 'running', 'notInstalled'] as const;
export type ServiceStatusFilter = (typeof SERVICE_STATUS_FILTERS)[number];
export type ServiceCategoryFilter = 'all' | ServiceCategory;

export interface ServiceFilters {
  status: ServiceStatusFilter;
  category: ServiceCategoryFilter;
}

export const DEFAULT_SERVICE_FILTERS: ServiceFilters = { status: 'all', category: 'all' };

/** localStorage key for the last filter choice (a viewing preference, not config). */
export const SERVICE_FILTERS_KEY = 'envkit.services.filters';

/** The facts a filter needs about one card. */
export interface FilterableService {
  id: string;
  installed: boolean;
  running: boolean;
}

export function isFiltering(f: ServiceFilters): boolean {
  return f.status !== 'all' || f.category !== 'all';
}

export function matchesStatus(s: FilterableService, status: ServiceStatusFilter): boolean {
  switch (status) {
    case 'installed':
      return s.installed;
    case 'running':
      return s.installed && s.running;
    case 'notInstalled':
      return !s.installed;
    default:
      return true;
  }
}

export function matchesCategory(s: FilterableService, category: ServiceCategoryFilter): boolean {
  return category === 'all' || serviceCategoryOf(s.id) === category;
}

/**
 * Filtered cards in a STABLE order: category, then catalog order. Never by
 * state — a card must not jump away from the pointer when it starts or stops.
 */
export function filterServices<T extends FilterableService>(cards: readonly T[], f: ServiceFilters): T[] {
  const rank = (id: string) => SERVICE_CATEGORIES.indexOf(serviceCategoryOf(id));
  return cards
    .map((card, index) => ({ card, index }))
    .filter(({ card }) => matchesStatus(card, f.status) && matchesCategory(card, f.category))
    .sort((a, b) => rank(a.card.id) - rank(b.card.id) || a.index - b.index)
    .map(({ card }) => card);
}

/** Per-option counts, each within the OTHER filter, so a count says what picking it shows. */
export function filterCounts(cards: readonly FilterableService[], f: ServiceFilters) {
  const status = Object.fromEntries(
    SERVICE_STATUS_FILTERS.map((s) => [
      s,
      cards.filter((c) => matchesStatus(c, s) && matchesCategory(c, f.category)).length,
    ]),
  ) as Record<ServiceStatusFilter, number>;
  const category = Object.fromEntries(
    (['all', ...SERVICE_CATEGORIES] as const).map((c) => [
      c,
      cards.filter((card) => matchesCategory(card, c) && matchesStatus(card, f.status)).length,
    ]),
  ) as Record<ServiceCategoryFilter, number>;
  return { status, category };
}

/** Parse a stored choice; anything unknown or malformed falls back to All. */
export function parseServiceFilters(raw: string | null): ServiceFilters {
  if (!raw) return DEFAULT_SERVICE_FILTERS;
  try {
    const v = JSON.parse(raw) as Partial<Record<keyof ServiceFilters, unknown>>;
    const status = (SERVICE_STATUS_FILTERS as readonly unknown[]).includes(v?.status)
      ? (v.status as ServiceStatusFilter)
      : 'all';
    const category = (SERVICE_CATEGORIES as readonly unknown[]).includes(v?.category)
      ? (v.category as ServiceCategory)
      : 'all';
    return { status, category };
  } catch {
    return DEFAULT_SERVICE_FILTERS;
  }
}

export function loadServiceFilters(): ServiceFilters {
  try {
    return parseServiceFilters(localStorage.getItem(SERVICE_FILTERS_KEY));
  } catch {
    return DEFAULT_SERVICE_FILTERS;
  }
}

export function saveServiceFilters(f: ServiceFilters): void {
  try {
    if (isFiltering(f)) localStorage.setItem(SERVICE_FILTERS_KEY, JSON.stringify(f));
    else localStorage.removeItem(SERVICE_FILTERS_KEY);
  } catch {
    // storage unavailable — the choice just isn't remembered
  }
}

/**
 * Companion admin tools that are not catalog services (or that users look up
 * by the tool's name). Searching one of these finds the parent service, so
 * the card grid and the side list stay in agreement. The admin-UI cards keep
 * matching on their own titles.
 */
export const SERVICE_SEARCH_ALIASES: Readonly<Record<string, readonly string[]>> = {
  mysql: ['phpmyadmin', 'adminer'],
  postgres: ['pgadmin'],
  mongodb: ['mongo-express', 'mongo express'],
};

/**
 * Free-text search over a service's visible facts (name, id, description).
 * Case-insensitive substring match on every field; a blank query matches all.
 * Pass `serviceId` where a catalog service is matched so its admin-tool
 * aliases count; callers that match something else omit it.
 */
export function matchesServiceQuery(
  fields: readonly (string | null | undefined)[],
  query: string,
  serviceId?: string,
): boolean {
  const q = query.trim().toLocaleLowerCase();
  if (!q) return true;
  const aliases = serviceId ? SERVICE_SEARCH_ALIASES[serviceId] : undefined;
  const haystack = aliases ? [...fields, ...aliases] : fields;
  return haystack.some((f) => Boolean(f) && f!.toLocaleLowerCase().includes(q));
}

/** Running port as shown on a card: a bare number gets a colon (":80"), lists stay as-is. */
export function formatServicePort(port: string | undefined): string | null {
  const p = port?.trim();
  if (!p) return null;
  return /^\d+$/.test(p) ? `:${p}` : p;
}

/**
 * A service the system's package manager owns (the new app on Linux: the distro's nginx,
 * PHP-FPM, MariaDB…) that is not on this machine yet. EnvKit has nothing to download for it,
 * so the page says to install it with the distribution's package manager instead of showing an
 * empty version list and an Install button (envkit-releases#241).
 */
export function needsSystemPackage(svc: { systemPackages?: boolean } | null | undefined, installed: boolean): boolean {
  return svc?.systemPackages === true && !installed;
}
