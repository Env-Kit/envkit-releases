import { useEffect, useRef, useState } from 'react';
import { useAction } from '@/lib/action';
import { cn } from '@/lib/utils';

/**
 * Thin top progress bar shown whenever ANY action is running. Indeterminate
 * (we don't know real percent for most ops), so it eases toward ~90% while busy
 * then completes and fades out — giving every action immediate visible feedback.
 *
 * The easing is a single long CSS transition on `transform: scaleX()` — a
 * compositor-only property — not a JS interval: the old 120ms timer committed
 * ~8 React renders/sec and animated `width` (layout + paint) for the whole
 * duration of every action.
 */
export function GlobalProgressBar() {
  const { anyBusy } = useAction();
  const [visible, setVisible] = useState(false);
  const [scale, setScale] = useState(0);
  // Short transition for the jump-in / snap-to-complete, long for the creep.
  const [creeping, setCreeping] = useState(false);
  const hideTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (anyBusy) {
      if (hideTimer.current) clearTimeout(hideTimer.current);
      // An action that finishes within 120 ms (open a folder, copy a URL) never
      // shows the bar: it would only flash.
      let raf = 0;
      const show = setTimeout(() => {
        setVisible(true);
        setCreeping(false);
        setScale((s) => (s < 0.08 ? 0.08 : s));
        // Next frame (after the 8% snap commits), hand the ease-toward-90% to a
        // single long compositor transition.
        raf = requestAnimationFrame(() => {
          setCreeping(true);
          setScale(0.9);
        });
      }, 120);
      return () => {
        clearTimeout(show);
        cancelAnimationFrame(raf);
      };
    }
    // Finished: snap to 100, then fade out and reset (nothing to do if it never showed).
    setCreeping(false);
    setScale((s) => (s > 0 ? 1 : 0));
    hideTimer.current = setTimeout(() => {
      setVisible(false);
      setScale(0);
    }, 280);
    return () => {
      if (hideTimer.current) clearTimeout(hideTimer.current);
    };
  }, [anyBusy]);

  return (
    <div
      aria-hidden
      className={cn(
        'pointer-events-none fixed inset-x-0 top-0 z-[var(--z-sticky)] h-0.5 transition-opacity duration-200',
        visible ? 'opacity-100' : 'opacity-0',
      )}
    >
      <div
        className="h-full origin-left bg-primary rtl:origin-right"
        style={{
          transform: `scaleX(${scale})`,
          // Fast-start/slow-end curve mimics the old "ease toward 90%" creep.
          transition: creeping
            ? 'transform 8s cubic-bezier(0.05, 0.7, 0.1, 1)'
            : 'transform 150ms ease-out',
        }}
      />
    </div>
  );
}
