import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type FocusEvent,
  type PointerEvent,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';

/** First hover: long enough that sweeping the cursor across a toolbar stays quiet. */
const HOVER_DELAY_MS = 150;
/**
 * Once a tooltip has been seen, moving to the next control within this window
 * shows its tooltip at once (native toolbar "warm" behaviour) instead of
 * making the user wait out the delay on every icon in a row.
 */
const WARM_WINDOW_MS = 600;
let lastClosedAt = 0;
let anyOpen = false;
const GAP = 6;
const MARGIN = 6;

/**
 * Beside the trigger, vertically centred on it: on the inline-end side (right in
 * LTR, left in RTL), on the other side when there is no room, clamped to the window.
 */
export function placeBeside(
  anchor: { top: number; left: number; right: number; height: number },
  tip: { width: number; height: number },
  viewport: { width: number; height: number },
  rtl: boolean,
): { top: number; left: number; side: 'left' | 'right' } {
  const rightLeft = anchor.right + GAP;
  const leftLeft = anchor.left - GAP - tip.width;
  const rightFits = rightLeft + tip.width + MARGIN <= viewport.width;
  const leftFits = leftLeft >= MARGIN;
  const side = rtl ? (leftFits || !rightFits ? 'left' : 'right') : rightFits || !leftFits ? 'right' : 'left';
  const left = Math.min(viewport.width - tip.width - MARGIN, Math.max(MARGIN, side === 'right' ? rightLeft : leftLeft));
  const top = Math.min(
    viewport.height - tip.height - MARGIN,
    Math.max(MARGIN, anchor.top + anchor.height / 2 - tip.height / 2),
  );
  return { top, left, side };
}

/** Below the trigger, centred on it, flipped above when there is no room, clamped to the window. */
export function placeBelow(
  anchor: { top: number; bottom: number; left: number; width: number },
  tip: { width: number; height: number },
  viewport: { width: number; height: number },
): { top: number; left: number; flip: boolean } {
  const below = anchor.bottom + GAP;
  const flip = below + tip.height + MARGIN > viewport.height;
  const top = flip ? anchor.top - GAP - tip.height : below;
  const left = Math.min(viewport.width - tip.width - MARGIN, Math.max(MARGIN, anchor.left + anchor.width / 2 - tip.width / 2));
  return { top, left, flip };
}

/**
 * What the open tooltip is measured against: its text. A label that changes while open (a
 * language switch under the tray's Quit tooltip) changes its width, so it is placed again;
 * the old position ran 18 px past the popover's edge. A non-text label keeps one key, so a
 * new element each render doesn't re-place it in a loop.
 */
export function tooltipMeasureKey(label: ReactNode | undefined): string {
  return typeof label === 'string' || typeof label === 'number' ? String(label) : '';
}

/**
 * Tooltip for an icon-only control. Returns props to spread on the trigger and
 * the portal node to render next to it — no wrapper element, so the trigger
 * stays the flex item (a wrapping span would swallow `ms-auto` & co.).
 *
 * Shows on hover (after a short delay) AND on keyboard focus, hides on leave,
 * blur, pointer down and Escape. The trigger keeps its own `aria-label`; the
 * tooltip is only the visual copy of it, so it carries no extra ARIA wiring.
 * Rendered through a portal at `--z-tooltip`, below the trigger, flipped above
 * when there is no room, and clamped inside the window. `placement: 'side'` puts
 * it beside the trigger instead, for a vertical stack of icons where a tooltip
 * below one would cover the next.
 */
export function useTooltip(label: ReactNode | undefined, { placement = 'below' }: { placement?: 'below' | 'side' } = {}) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<{ top: number; left: number; origin: string; dx: string; dy: string } | null>(null);
  // A "warm" open (moving between neighbouring controls) swaps instantly, like
  // native toolbars; only a cold open animates.
  const [instant, setInstant] = useState(false);
  const anchorRef = useRef<HTMLElement | null>(null);
  const tipRef = useRef<HTMLDivElement>(null);
  const measureKey = tooltipMeasureKey(label);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const id = useId();

  const show = (el: HTMLElement, delay: number) => {
    anchorRef.current = el;
    clearTimeout(timer.current);
    const warm = anyOpen || Date.now() - lastClosedAt < WARM_WINDOW_MS;
    setInstant(warm);
    if (delay === 0 || warm) setOpen(true);
    else timer.current = setTimeout(() => setOpen(true), delay);
  };
  const hide = () => {
    clearTimeout(timer.current);
    setOpen(false);
  };

  useEffect(() => {
    if (!open) return;
    anyOpen = true;
    return () => {
      anyOpen = false;
      lastClosedAt = Date.now();
    };
  }, [open]);

  useEffect(() => () => clearTimeout(timer.current), []);

  const enabled = label !== undefined && label !== null && label !== '';

  // A label taken away while open (the sidebar expanding under a keyboard user)
  // must not come back open later, anchored to a trigger that may be gone.
  useEffect(() => {
    if (!enabled) hide();
  }, [enabled]);

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const anchor = anchorRef.current;
    const tip = tipRef.current;
    if (!anchor || !tip) return;
    const r = anchor.getBoundingClientRect();
    const w = tip.offsetWidth;
    const h = tip.offsetHeight;
    if (placement === 'side') {
      const rtl = getComputedStyle(anchor).direction === 'rtl';
      const { top, left, side } = placeBeside(r, { width: w, height: h }, { width: window.innerWidth, height: window.innerHeight }, rtl);
      // Grow out of the trigger, sideways.
      setPos({
        top,
        left,
        origin: `${side === 'right' ? '0' : '100%'} 50%`,
        dx: side === 'right' ? '-3px' : '3px',
        dy: '0px',
      });
      return;
    }
    const { top, left, flip } = placeBelow(r, { width: w, height: h }, { width: window.innerWidth, height: window.innerHeight });
    // Grow out of the trigger: origin at the trigger's centre, on the near edge.
    setPos({
      top,
      left,
      origin: `${r.left + r.width / 2 - left}px ${flip ? '100%' : '0'}`,
      dx: '0px',
      dy: flip ? '3px' : '-3px',
    });
  }, [open, placement, measureKey]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') hide();
    };
    document.addEventListener('keydown', onKey);
    window.addEventListener('scroll', hide, true);
    return () => {
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('scroll', hide, true);
    };
  }, [open]);

  const triggerProps = enabled
    ? {
        onPointerEnter: (e: PointerEvent<HTMLElement>) => {
          if (e.pointerType !== 'touch') show(e.currentTarget, HOVER_DELAY_MS);
        },
        onPointerLeave: hide,
        onPointerDown: hide,
        onFocus: (e: FocusEvent<HTMLElement>) => {
          // Keyboard focus only — a mouse click focuses too, and the hover
          // path already covers that case.
          if (e.currentTarget.matches(':focus-visible')) show(e.currentTarget, 0);
        },
        onBlur: hide,
      }
    : {};

  const style: CSSProperties = pos
    ? ({
        top: pos.top,
        left: pos.left,
        transformOrigin: pos.origin,
        ['--tip-dx' as string]: pos.dx,
        ['--tip-dy' as string]: pos.dy,
      } as CSSProperties)
    : { top: 0, left: 0, visibility: 'hidden' };

  const tooltip =
    enabled && open
      ? createPortal(
          <div
            ref={tipRef}
            id={id}
            role="tooltip"
            style={style}
            // The entrance runs only once placed (pos set) — animating from
            // mount played it while still hidden and measured, so it popped.
            className={`pointer-events-none fixed z-[var(--z-tooltip)] max-w-xs rounded-md bg-foreground px-2 py-1 text-xs font-medium text-background shadow-lg ${pos && !instant ? 'tooltip-in' : ''}`}
          >
            {label}
          </div>,
          document.body,
        )
      : null;

  return { triggerProps, tooltip };
}
