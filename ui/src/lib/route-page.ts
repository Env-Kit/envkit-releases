import type { ComponentType } from 'react';

/**
 * A component in a chunk of its own, remembered once that chunk has loaded. One whose component is
 * known renders at once instead of through React.lazy: lazy suspends on its first render even when
 * the chunk is already in memory, and React then holds the reveal back (its Suspense fallback
 * throttle), so every first visit of a page sat ~300-400 ms behind the click (perf-nav plan, Linux)
 * however early its chunk was warmed.
 */
export interface LoadedPart<P = object> {
  load: () => Promise<ComponentType<P>>;
  loaded: () => ComponentType<P> | undefined;
}

/** A route's page (route-modules.ts). */
export type RoutePage = LoadedPart;

export function page<P = object>(importer: () => Promise<ComponentType<P>>): LoadedPart<P> {
  let component: ComponentType<P> | undefined;
  let pending: Promise<ComponentType<P>> | undefined;
  return {
    load: () => {
      if (!pending) {
        pending = importer().then((c) => {
          component = c;
          return c;
        });
        // A failed load (a stale chunk after an update) may be tried again.
        pending.catch(() => {
          pending = undefined;
        });
      }
      return pending;
    },
    loaded: () => component,
  };
}

/** Loads the parts a page draws with the page itself. One that fails doesn't stop the page. */
export function loadParts(parts: readonly { load: () => Promise<unknown> }[]): Promise<unknown> {
  return Promise.all(parts.map((p) => p.load().catch(() => undefined)));
}
