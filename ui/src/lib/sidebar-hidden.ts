import { useSyncExternalStore } from 'react';
import { extensions } from '@extensions';

/** Where the sidebar entries the user hid are remembered (a JSON list of routes). */
export const HIDDEN_NAV_KEY = 'envkit.sidebar.hiddenItems';

/**
 * The optional entries Settings → Appearance can hide (routes stay reachable by URL). AI is not one
 * of them: an "/ai" saved by an older build is dropped by parseHiddenNav.
 */
export const HIDEABLE_NAV: { to: string; labelKey: string }[] = extensions.nav.filter((i) => i.hideable).map((i) => ({ to: i.to, labelKey: i.key }));

const EVENT = 'envkit:sidebar-hidden';

/** The hidden routes saved in `raw`; anything unreadable or unknown is "none hidden". */
export function parseHiddenNav(raw: string | null): string[] {
  if (!raw) return [];
  try {
    const v: unknown = JSON.parse(raw);
    const known = new Set<string>(HIDEABLE_NAV.map((i) => i.to));
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && known.has(x)) : [];
  } catch {
    return [];
  }
}

/** `hidden` with `to` hidden or shown again (a new list). */
export function toggleHiddenNav(hidden: string[], to: string): string[] {
  return hidden.includes(to) ? hidden.filter((x) => x !== to) : [...hidden, to];
}

function read(): string {
  try {
    return localStorage.getItem(HIDDEN_NAV_KEY) ?? '';
  } catch {
    return '';
  }
}

export function setHiddenNav(next: string[]): void {
  try {
    if (next.length) localStorage.setItem(HIDDEN_NAV_KEY, JSON.stringify(next));
    else localStorage.removeItem(HIDDEN_NAV_KEY);
  } catch {
    /* storage off: nothing to remember */
  }
  window.dispatchEvent(new Event(EVENT));
}

function subscribe(cb: () => void): () => void {
  window.addEventListener(EVENT, cb);
  window.addEventListener('storage', cb);
  return () => {
    window.removeEventListener(EVENT, cb);
    window.removeEventListener('storage', cb);
  };
}

/** The hidden routes, live: Settings changes show in the sidebar at once. */
export function useHiddenNav(): string[] {
  const raw = useSyncExternalStore(subscribe, read, () => '');
  return parseHiddenNav(raw || null);
}
