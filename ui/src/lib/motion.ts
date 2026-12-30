/**
 * The motion layer's hooks: what styles/motion.css can't do alone. Same contract as the CSS:
 * compositor-friendly, nothing runs while the window is hidden, and reduced motion (the OS
 * setting or Settings → Performance → Reduce visual effects) gets the end value at once.
 */
import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';

/** ease-out-quint, the app's one entrance curve (styles/motion.css --m-ease-out). */
export const EASE_OUT_QUINT = [0.22, 1, 0.36, 1] as const;
/** Durations in seconds for motion/react, matching the CSS tokens. */
export const DUR = { fast: 0.12, base: 0.16, page: 0.22, slow: 0.32 } as const;
/** Stagger cap: the 6th item and later land together. */
export const STAGGER_CAP = 6;

/** `style` for an item of a staggered group that isn't a direct child (`--i`, capped). */
export function staggerStyle(i: number): CSSProperties {
  return { '--i': Math.min(Math.max(0, i), STAGGER_CAP) } as CSSProperties;
}

/** The `<html>` class while the window is hidden (styles/motion.css pauses every loop under it). */
export const DOC_HIDDEN_CLASS = 'doc-hidden';

/** Keeps `html.doc-hidden` in step with `document.hidden`. Mounted once per window, by its root. */
export function useDocumentHiddenClass(): void {
  useEffect(() => {
    const root = document.documentElement;
    const sync = () => root.classList.toggle(DOC_HIDDEN_CLASS, document.hidden);
    sync();
    document.addEventListener('visibilitychange', sync);
    return () => {
      document.removeEventListener('visibilitychange', sync);
      root.classList.remove(DOC_HIDDEN_CLASS);
    };
  }, []);
}

const firstShown = new Set<string>();

/**
 * True only the first time something keyed `key` mounts in this app session: an intro (a page
 * title coming into focus) plays once, not on every return to the page or when a loading view
 * hands over to the loaded one.
 */
export function useFirstShow(key: string): boolean {
  const [first] = useState(() => !firstShown.has(key));
  useEffect(() => {
    firstShown.add(key);
  }, [key]);
  return first;
}

/** `style` for `.m-focus-up` with a start delay in ms (title 0, subtitle 70, actions 140). */
export function focusDelay(ms: number): CSSProperties {
  return { '--m-delay': `${ms}ms` } as CSSProperties;
}

const easeOutQuint = (x: number) => 1 - (1 - x) ** 5;

/**
 * A number that glides to `target` (a progress %, a count) instead of jumping. The first value
 * shows as is; later changes tween over `duration` ms. Reduced motion or a hidden window: the
 * new value at once. Rounded to `decimals`.
 */
export function useTween(target: number, { duration = 420, decimals = 0 }: { duration?: number; decimals?: number } = {}): number {
  const reduced = usePrefersReducedMotion();
  const [value, setValue] = useState(target);
  const shown = useRef(target);
  useEffect(() => {
    const from = shown.current;
    const round = (n: number) => {
      const f = 10 ** decimals;
      return Math.round(n * f) / f;
    };
    if (reduced || document.hidden || from === target || !Number.isFinite(from) || !Number.isFinite(target)) {
      shown.current = target;
      setValue(target);
      return;
    }
    const start = performance.now();
    let raf = 0;
    const step = (now: number) => {
      const p = Math.min(1, (now - start) / duration);
      const v = from + (target - from) * easeOutQuint(p);
      shown.current = v;
      setValue(round(v));
      if (p < 1 && !document.hidden) raf = requestAnimationFrame(step);
      else {
        shown.current = target;
        setValue(target);
      }
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  }, [target, duration, decimals, reduced]);
  return value;
}
