/**
 * Sites "Custom" order: moving a card, and the one-time move of an order that an earlier
 * build kept in localStorage into config.toml (`[general] sites_sort = "custom"` and
 * `sites_order = [names]`, engine/view-prefs.ts and envkit-core view_prefs.rs). The order itself
 * is applied by lib/site-sort.ts (mode "custom").
 */

/** Where early test builds kept the order and the Custom choice (read once, then removed). */
export const LEGACY_ORDER_KEY = 'envkit.sites.order';
export const LEGACY_CUSTOM_KEY = 'envkit.sites.customSort';

export interface LegacyOrder {
  order: string[];
  custom: boolean;
}

/** The order an earlier build kept in localStorage, or null when there is none. */
export function readLegacyOrder(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): LegacyOrder | null {
  try {
    const raw = storage?.getItem(LEGACY_ORDER_KEY) ?? null;
    const custom = storage?.getItem(LEGACY_CUSTOM_KEY) === '1';
    if (raw === null && !custom) return null;
    const v: unknown = raw ? JSON.parse(raw) : [];
    const order = Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && x.trim() !== '') : [];
    return { order, custom };
  } catch {
    return { order: [], custom: false };
  }
}

export function clearLegacyOrder(storage: Pick<Storage, 'removeItem'> | undefined = globalThis.localStorage): void {
  try {
    storage?.removeItem(LEGACY_ORDER_KEY);
    storage?.removeItem(LEGACY_CUSTOM_KEY);
  } catch {
    /* nothing to clear */
  }
}

/**
 * The settings patch that carries a legacy order into config, or null when there is nothing to
 * carry (empty) or config already has its own order (config wins; the old copy is just dropped).
 */
export function legacyOrderPatch(legacy: LegacyOrder | null, configOrder: readonly string[]): { sites_order?: string[]; sites_sort?: 'custom' } | null {
  if (!legacy || configOrder.length > 0) return null;
  const patch: { sites_order?: string[]; sites_sort?: 'custom' } = {};
  if (legacy.order.length > 0) patch.sites_order = legacy.order;
  if (legacy.custom && legacy.order.length > 0) patch.sites_sort = 'custom';
  return Object.keys(patch).length > 0 ? patch : null;
}

/** `list` with the item at `from` moved to `to`. */
export function moveItem<T>(list: readonly T[], from: number, to: number): T[] {
  const next = [...list];
  if (from < 0 || from >= next.length || to < 0 || to >= next.length) return next;
  const [item] = next.splice(from, 1);
  next.splice(to, 0, item);
  return next;
}

/** Whether every favorite comes before every other item (favorites stay on top in Custom too). */
export function favoritesFirst<T>(list: readonly T[], isFavorite: (item: T) => boolean): boolean {
  let seenOther = false;
  for (const item of list) {
    if (!isFavorite(item)) seenOther = true;
    else if (seenOther) return false;
  }
  return true;
}

/**
 * The new saved order after one grid (a group band) was rearranged: `shown` is every listed
 * site in display order, `grid` that band's names in their new order (a subsequence of `shown`
 * rearranged). Names in the old order that aren't shown (hidden sites, a search) keep their
 * place after.
 */
export function reorderWithin(shown: readonly string[], grid: readonly string[], previous: readonly string[]): string[] {
  const inGrid = new Set(grid);
  let k = 0;
  const merged = shown.map((n) => (inGrid.has(n) ? grid[k++] : n));
  const seen = new Set(merged);
  return [...merged, ...previous.filter((n) => !seen.has(n))];
}
