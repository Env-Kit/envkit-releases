import { useEffect, useState } from 'react';

/** The `<html>` class Settings → Performance → Reduce visual effects sets (App.tsx). */
export const REDUCE_EFFECTS_CLASS = 'reduce-effects';

/** The OS "reduce motion" setting or EnvKit's own Reduce visual effects, right now. */
export function readReducedMotion(): boolean {
  if (typeof window === 'undefined' || typeof document === 'undefined') return false;
  try {
    return !!window.matchMedia?.('(prefers-reduced-motion: reduce)').matches || !!document.documentElement?.classList.contains(REDUCE_EFFECTS_CLASS);
  } catch {
    return false;
  }
}

/**
 * The OS "reduce motion" setting, or EnvKit's own Reduce visual effects. Read on the first render:
 * starting at false and correcting it after mount switched a dialog's motion mid-open (a side
 * drawer slid in from off-screen, then lost its `x` target and stayed there under the scrim).
 */
export function usePrefersReducedMotion(): boolean {
  const [reduced, setReduced] = useState(readReducedMotion);

  useEffect(() => {
    const mq = window.matchMedia('(prefers-reduced-motion: reduce)');
    const root = document.documentElement;
    const update = () => setReduced(mq.matches || root.classList.contains(REDUCE_EFFECTS_CLASS));
    update();
    mq.addEventListener('change', update);
    const observer = new MutationObserver(update);
    observer.observe(root, { attributes: true, attributeFilter: ['class'] });
    return () => {
      mq.removeEventListener('change', update);
      observer.disconnect();
    };
  }, []);

  return reduced;
}
