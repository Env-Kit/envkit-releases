import { isLiteMode } from '@/lib/gpu';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';

const EASE_OUT = [0.16, 1, 0.3, 1] as const; // exponential ease-out

/**
 * One open/close motion for every dialog (Modal, Feedback, Feature request).
 *
 * Lite Mode (hardware acceleration off, the default) composites on the CPU. What
 * made opening a dialog stutter was the full-viewport `backdrop-filter: blur()`
 * rasterized every frame; scrims are flat tints now, and a short opacity +
 * transform tween on the panel is cheap even there — so Lite Mode keeps it, just
 * shorter. Reduced motion gets a plain fade.
 */
export function useDialogMotion(side = false) {
  const reducedMotion = usePrefersReducedMotion();
  const lite = isLiteMode();
  if (side && !reducedMotion) {
    // A side panel slides in from the inline end (the right, the left in RTL) and back out.
    const off = typeof document !== 'undefined' && document.documentElement.dir === 'rtl' ? '-100%' : '100%';
    return {
      overlay: {
        initial: { opacity: 0 },
        animate: { opacity: 1 },
        exit: { opacity: 0, transition: { duration: 0.18, ease: 'easeIn' as const } },
        transition: { duration: lite ? 0.16 : 0.2, ease: 'easeOut' as const },
      },
      panel: {
        initial: { x: off },
        animate: { x: 0 },
        exit: { x: off, transition: { duration: lite ? 0.16 : 0.2, ease: [0.4, 0, 1, 1] as const } },
        transition: { duration: lite ? 0.22 : 0.28, ease: EASE_OUT },
      },
    };
  }
  return {
    overlay: {
      initial: { opacity: 0 },
      animate: { opacity: 1 },
      exit: { opacity: 0 },
      transition: { duration: lite ? 0.12 : 0.15, ease: 'easeOut' as const },
    },
    panel: {
      initial: reducedMotion ? { opacity: 0 } : { opacity: 0, y: 10, scale: 0.97 },
      // A side panel always ends on screen (x: 0), whatever ran before this render.
      animate: side ? { opacity: 1, x: 0 } : { opacity: 1, y: 0, scale: 1 },
      exit: reducedMotion
        ? { opacity: 0, transition: { duration: 0.1 } }
        : { opacity: 0, y: 6, scale: 0.98, transition: { duration: 0.12, ease: 'easeIn' as const } },
      transition: { duration: reducedMotion ? 0.12 : lite ? 0.16 : 0.2, ease: EASE_OUT },
    },
  };
}
