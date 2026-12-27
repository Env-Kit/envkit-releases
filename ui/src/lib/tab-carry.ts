/**
 * What a tab moving to another window carries (desktop/src/tab_drag.rs `tab_carry`): its
 * listing, selection, scroll and panel state, so the window it lands in shows it at once and then
 * refreshes it in the background instead of starting empty. Keys: `files:<session id>` (a Files
 * tab), `ssh:<tab id>` (a Servers tab, one per pane of its split).
 *
 * The sender carries before it hands the tab over (the shell sends carries in order, so the carry is
 * here before the tab); a window opened for the tab gets them in its first script. A carry is used
 * within CARRY_MS, or dropped (the tab then loads as it always did).
 */
import { tabDragApi } from './tab-drag';

export const CARRY_MS = 60_000;

const kept = new Map<string, { value: unknown; at: number }>();
const listeners = new Set<(key: string, value: unknown) => void>();

/** A carry came in (from the shell, or the window's first script). */
export function acceptCarry(key: string, value: unknown, now = Date.now()) {
  kept.set(key, { value, at: now });
  for (const cb of listeners) cb(key, value);
}

/** The carry for `key` if it is fresh; it stays (several parts of a page read it). */
export function peekCarry<T = unknown>(key: string, now = Date.now()): T | undefined {
  const c = kept.get(key);
  if (!c) return undefined;
  if (now - c.at > CARRY_MS) {
    kept.delete(key);
    return undefined;
  }
  return c.value as T;
}

/** The carry for `key`, used up. */
export function takeCarry<T = unknown>(key: string, now = Date.now()): T | undefined {
  const v = peekCarry<T>(key, now);
  kept.delete(key);
  return v;
}

/** The fresh carries whose key starts with `prefix`. */
export function carriesWith(prefix: string, now = Date.now()): [string, unknown][] {
  return [...kept.keys()].filter((k) => k.startsWith(prefix)).flatMap((k) => {
    const v = peekCarry(k, now);
    return v === undefined ? [] : [[k, v] as [string, unknown]];
  });
}

/** Hears every carry that comes in after this. */
export function onCarry(cb: (key: string, value: unknown) => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** Sends `value` along with a tab that leaves this window. Never throws: a failed carry only means a fresh load. */
export async function carry(key: string, value: unknown): Promise<void> {
  try {
    await tabDragApi()?.carry?.(key, value);
  } catch {
    /* too large, or an older shell: the tab loads as before */
  }
}

/** Test seam. */
export function resetCarries() {
  kept.clear();
  listeners.clear();
}

// The window's first carries, then the live ones.
try {
  const api = tabDragApi();
  const first = api?.carried?.();
  if (first && typeof first === 'object') for (const [k, v] of Object.entries(first)) acceptCarry(k, v);
  api?.onCarry?.((k, v) => acceptCarry(k, v));
} catch {
  /* no shell (tests, the classic app) */
}
