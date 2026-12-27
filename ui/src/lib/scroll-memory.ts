import { useLayoutEffect, useRef, type RefObject } from 'react';

/** The part of the scrolling pane (`<main>`) the memory reads and writes. */
export interface ScrollPane {
  scrollTop: number;
  addEventListener(type: 'scroll', fn: () => void, opts?: AddEventListenerOptions): void;
  removeEventListener(type: 'scroll', fn: () => void): void;
}

/** Per-page scroll positions for this window's session (not persisted). */
const positions = new Map<string, number>();

/**
 * Put the pane back where the page left it (when `restore` is set and a
 * position was saved), then save every scroll while attached. Detach before
 * the page's content leaves the pane: the next page is usually shorter, and
 * the clamped scroll that follows must not overwrite the saved position.
 */
export function attachScrollMemory(
  pane: ScrollPane,
  key: string,
  restore: boolean,
  store: Map<string, number> = positions,
): () => void {
  const saved = store.get(key);
  if (restore && saved !== undefined) pane.scrollTop = saved;
  const save = () => {
    store.set(key, pane.scrollTop);
  };
  pane.addEventListener('scroll', save, { passive: true });
  return () => pane.removeEventListener('scroll', save);
}

/**
 * Remembers how far `<main>` was scrolled on this page and restores it when
 * the page mounts again (open a site, come back to Sites: #195). `<main>`
 * keeps one scrollTop across routes, so without this a page comes back at
 * whatever position the page in between left, usually the top.
 *
 * `ready` waits for the content the position was measured against (the site
 * list); the restore happens once per mount. Layout effect so the cleanup
 * runs in the same commit that swaps the page out, before the pane clamps.
 */
export function useScrollMemory<T extends HTMLElement>(key: string, ready: boolean): RefObject<T | null> {
  const ref = useRef<T>(null);
  const restored = useRef(false);

  useLayoutEffect(() => {
    if (!ready) return;
    const pane = ref.current?.closest('main');
    if (!pane) return;
    const detach = attachScrollMemory(pane, key, !restored.current);
    restored.current = true;
    return detach;
  }, [key, ready]);

  return ref;
}
