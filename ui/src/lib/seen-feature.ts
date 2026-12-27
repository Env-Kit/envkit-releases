import { useCallback, useEffect, useMemo, useState } from 'react';

/**
 * "New feature" awareness: a small green dot shows until the user opens the
 * feature once, then it's marked seen (persisted in localStorage) and never shown
 * again. Bump the `id` when a feature changes enough to re-surface it.
 */
const KEY = (id: string) => `envkit.seen.${id}`;

/** Rust runtime (new in 0.33.0-beta.55): its Services card dot, cleared on Services → Rust. */
export const RUST_FEATURE_ID = 'feat-runtime-rust';

/** Apache on macOS (new app only; Windows had it already, so no dot there). Cleared on Services → Apache. */
export const APACHE_MAC_FEATURE_ID = 'feat-service-apache-macos';

/** What was already there when EnvKit was first opened here (lib/fresh-install.ts): nothing of it is "new". */
export const SEEN_BASELINE_KEY = 'envkit.seen.baseline';

/** Whether the feature was already seen (storage unavailable counts as seen: never nag). */
export function isFeatureSeen(id: string): boolean {
  try {
    return localStorage.getItem(KEY(id)) === '1' || (localStorage.getItem(SEEN_BASELINE_KEY) ?? '').includes(JSON.stringify(id));
  } catch {
    return true; // storage unavailable → don't nag
  }
}

/** Persist "seen" without touching any React state. */
export function recordFeatureSeen(id: string): void {
  try {
    localStorage.setItem(KEY(id), '1');
  } catch {
    /* best-effort */
  }
}

export function useSeenFeature(id: string): { seen: boolean; markSeen: () => void } {
  const [seen, setSeen] = useState<boolean>(() => isFeatureSeen(id));

  // Sync if another mount marked it seen during this session.
  useEffect(() => {
    setSeen(isFeatureSeen(id));
  }, [id]);

  const markSeen = useCallback(() => {
    if (isFeatureSeen(id)) return;
    recordFeatureSeen(id);
    setSeen(true);
  }, [id]);

  return { seen, markSeen };
}

/** {@link useSeenFeature} for a list of ids: the ones seen so far. */
export function useSeenFeatures(ids: readonly string[]): { seen: string[]; markSeen: (id: string) => void } {
  const [seen, setSeen] = useState<string[]>(() => ids.filter(isFeatureSeen));
  const markSeen = useCallback((id: string) => {
    if (isFeatureSeen(id)) return;
    recordFeatureSeen(id);
    setSeen((cur) => [...cur, id]);
  }, []);
  return { seen, markSeen };
}

/**
 * Tracks one mount of a dot and records it as seen once the component has
 * really unmounted after showing it. The record is deferred so React
 * StrictMode's dev-only unmount/remount doesn't count as a visit.
 */
export function createVisitRecorder(
  record: () => void,
  defer: (fn: () => void) => void = (fn) => void setTimeout(fn, 0),
): { mount: () => void; show: () => void; unmount: () => void } {
  let mounted = false;
  let shown = false;
  let recorded = false;
  return {
    mount: () => {
      mounted = true;
    },
    show: () => {
      shown = true;
    },
    unmount: () => {
      mounted = false;
      defer(() => {
        if (mounted || !shown || recorded) return;
        recorded = true;
        record();
      });
    },
  };
}

/**
 * {@link useSeenFeature} for a dot that sits on the feature itself — a control,
 * card or button that is visible without opening anything (a tab label uses
 * plain `useSeenFeature` + `markSeen()` on open). The dot shows for the whole
 * first visit and is recorded as seen when the component unmounts after it was
 * shown, so it is gone next time even if the user never touched the feature;
 * `markSeen()` still hides it at once on use. `shown` = the dot is rendered now
 * (e.g. false while there is nothing to put it on).
 */
export function useSeenAfterVisit(id: string, shown = true): { seen: boolean; markSeen: () => void } {
  const state = useSeenFeature(id);
  const recorder = useMemo(() => createVisitRecorder(() => recordFeatureSeen(id)), [id]);

  useEffect(() => {
    if (shown && !state.seen) recorder.show();
  }, [recorder, shown, state.seen]);

  useEffect(() => {
    recorder.mount();
    return () => recorder.unmount();
  }, [recorder]);

  return state;
}
