import { useEffect, useRef } from 'react';

/**
 * Run `fn` every `ms` — but ONLY while the document is visible.
 *
 * Idle CPU is the metric an always-on tray app's users feel (fans,
 * battery). This pauses the timer ENTIRELY when the window/popover is
 * hidden — no wakeups at all, not just an early-return — and fires `fn` once
 * immediately on becoming visible again so the first post-return frame is never
 * stale. `setInterval` is never throttled by Chromium the way `requestAnimationFrame`
 * is for hidden windows, so this explicit stop/start is the only thing that
 * actually idles a recurring poll.
 *
 * `fn` is read through a ref, so passing a fresh closure each render does NOT
 * tear down and recreate the timer; only a changed `ms` does.
 */
export function useVisibilityPausedInterval(fn: () => void, ms: number): void {
  const fnRef = useRef(fn);
  fnRef.current = fn;

  useEffect(() => {
    let timer: number | null = null;
    const stop = () => {
      if (timer !== null) {
        window.clearInterval(timer);
        timer = null;
      }
    };
    const start = () => {
      if (timer === null) timer = window.setInterval(() => fnRef.current(), ms);
    };
    const onVisibility = () => {
      if (document.hidden) {
        stop();
      } else {
        fnRef.current(); // refresh once on return so the snapshot isn't stale
        start();
      }
    };
    document.addEventListener('visibilitychange', onVisibility);
    if (!document.hidden) start();
    return () => {
      document.removeEventListener('visibilitychange', onVisibility);
      stop();
    };
  }, [ms]);
}
