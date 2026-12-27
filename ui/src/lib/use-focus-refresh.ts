import { useEffect, useRef } from 'react';

/** The shortest gap between two focus refreshes. */
export const FOCUS_REFRESH_MIN_MS = 15_000;

/**
 * Runs `fn` when the window regains focus, for lists that can change outside
 * EnvKit (a database client or an AI agent installed in a terminal).
 *
 * A focus probe can start programs (where.exe, reg.exe, `--version` checks).
 * If one of those ever shows a window, it takes the focus and gives it back,
 * which fires `focus` again: that was a loop of console windows on Windows 11
 * (Databases). So a refresh never overlaps the previous one,
 * runs at most once per `minMs`, and never while the window is hidden.
 */
export function useFocusRefresh(fn: () => unknown, minMs = FOCUS_REFRESH_MIN_MS): void {
  const fnRef = useRef(fn);
  fnRef.current = fn;

  useEffect(() => {
    let running = false;
    let last = Date.now();
    const onFocus = () => {
      if (running || document.hidden || Date.now() - last < minMs) return;
      running = true;
      last = Date.now();
      void Promise.resolve()
        .then(() => fnRef.current())
        .catch(() => {})
        .finally(() => {
          running = false;
          last = Date.now();
        });
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [minMs]);
}
