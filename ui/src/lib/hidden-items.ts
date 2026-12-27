/**
 * Hidden sites and services. Hiding only takes an item
 * out of the lists — Sites, Services, the Dashboard lists and the tray popover;
 * it never stops, removes or changes the site or service, and counts that
 * describe the stack still count it.
 *
 * Stored in config.toml `[general] hidden_sites = [names]` and
 * `hidden_services = [bundled ids]` through settings.save in both engines; an
 * empty list removes the key, so a config that never hid anything stays as it was.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

export type HiddenKind = 'sites' | 'services';

export const HIDDEN_KEYS: Record<HiddenKind, 'hidden_sites' | 'hidden_services'> = {
  sites: 'hidden_sites',
  services: 'hidden_services',
};

interface GeneralLike {
  hidden_sites?: unknown;
  hidden_services?: unknown;
}

/** The stored list as a clean, de-duplicated string list (anything else reads as empty). */
export function readHiddenList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  const out: string[] = [];
  for (const v of value) {
    if (typeof v !== 'string') continue;
    const s = v.trim();
    if (s && !out.includes(s)) out.push(s);
  }
  return out;
}

export function hiddenSet(general: GeneralLike | undefined | null, kind: HiddenKind): ReadonlySet<string> {
  return new Set(readHiddenList(general?.[HIDDEN_KEYS[kind]]));
}

/** `list` with `id` added (hide) or taken out (unhide); order kept, no duplicates. */
export function toggleHidden(list: readonly string[], id: string, hide: boolean): string[] {
  const rest = list.filter((x) => x !== id);
  return hide ? [...rest, id] : rest;
}

/** The items a list shows: everything when `showHidden`, else the ones not hidden. */
export function visibleItems<T>(items: readonly T[], key: (item: T) => string, hidden: ReadonlySet<string>, showHidden: boolean): T[] {
  if (showHidden || hidden.size === 0) return [...items];
  return items.filter((item) => !hidden.has(key(item)));
}

/** How many of `items` are hidden (names that no longer exist don't count). */
export function hiddenCount<T>(items: readonly T[], key: (item: T) => string, hidden: ReadonlySet<string>): number {
  if (hidden.size === 0) return 0;
  return items.reduce((n, item) => n + (hidden.has(key(item)) ? 1 : 0), 0);
}

/**
 * The hidden lists from the config plus hide/unhide. Saves through settings.save and
 * then `refresh()`; two quick clicks build on each other (the last saved list is
 * remembered until the config catches up), so neither undoes the other.
 */
export function useHiddenItems(
  general: GeneralLike | undefined | null,
  save: (patch: { general: Record<string, string[]> }) => Promise<unknown>,
  refresh: () => Promise<unknown>,
) {
  const sites = useMemo(() => hiddenSet(general, 'sites'), [general]);
  const services = useMemo(() => hiddenSet(general, 'services'), [general]);
  const pending = useRef<Partial<Record<HiddenKind, string[]>>>({});
  useEffect(() => {
    pending.current = {};
  }, [general]);
  const setHidden = useCallback(
    async (kind: HiddenKind, id: string, hide: boolean) => {
      const current = pending.current[kind] ?? readHiddenList(general?.[HIDDEN_KEYS[kind]]);
      const next = toggleHidden(current, id, hide);
      pending.current[kind] = next;
      await save({ general: { [HIDDEN_KEYS[kind]]: next } });
      await refresh();
    },
    [general, save, refresh],
  );
  return { sites, services, setHidden };
}

/** "Hidden (N)" on Sites/Services: per app session (kept across page visits, never saved). */
const showHiddenSession: Record<HiddenKind, boolean> = { sites: false, services: false };
export function useShowHidden(kind: HiddenKind, count: number): [boolean, (on: boolean) => void] {
  const [on, setOn] = useState(showHiddenSession[kind]);
  const set = useCallback(
    (next: boolean) => {
      showHiddenSession[kind] = next;
      setOn(next);
    },
    [kind],
  );
  // With nothing hidden the toggle is gone, so it is off: the next Hide takes the item
  // out of the list instead of leaving it there dimmed.
  useEffect(() => {
    if (count === 0 && on) set(false);
  }, [count, on, set]);
  return [on, set];
}
