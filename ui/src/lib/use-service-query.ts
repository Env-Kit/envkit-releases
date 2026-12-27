import { useSyncExternalStore } from 'react';

/**
 * The Services search text, shared by the side list (ServicesNav) and the
 * overview grid so one box filters both: on wide panes the list's box drives
 * the grid too, and narrow panes (list hidden) show the same query in the
 * grid's toolbar. Session-only — a fresh launch starts unfiltered.
 */
let query = '';
const listeners = new Set<() => void>();

export function setServiceQuery(next: string): void {
  if (next === query) return;
  query = next;
  for (const l of listeners) l();
}

export function subscribeServiceQuery(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export const getServiceQuery = () => query;

export function useServiceQuery(): [string, (next: string) => void] {
  return [useSyncExternalStore(subscribeServiceQuery, getServiceQuery, getServiceQuery), setServiceQuery];
}
