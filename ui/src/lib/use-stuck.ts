import { useLayoutEffect, useRef, useState, type RefObject } from 'react';

/**
 * A sticky bar has pinned once its border top has reached the scrollport's
 * top. One pixel of slack covers subpixel rounding; at rest this toolbar sits
 * a padding-width below that edge, so the slack cannot mark it stuck early.
 */
export function isStuckAtScrollport(elementTop: number, scrollportTop: number): boolean {
  return elementTop <= scrollportTop + 1;
}

/**
 * Whether a `position: sticky` toolbar inside the scrolling pane (`<main>`)
 * is pinned, for the `[data-stuck]` fill on `.app-sticky`.
 *
 * The bar's negative `top` equals the pane padding, so it stays in normal
 * flow until that padding has scrolled away and only then sits flush with the
 * pane. `scrollTop > 0` is true for that whole travel, while the band is still
 * just the toolbar's own row. A 1px sentinel placed before the bar leaves
 * `<main>` later: the bar's negative margin holds its border above the
 * sentinel, so the sentinel is still on screen after cards have started
 * sliding under the buttons. The pane's scroll listener compares the two
 * border tops, which is the moment the bar is actually pinned.
 *
 * `<main>` keeps its scrollTop across routes, so a page can mount already
 * scrolled (scroll down Sites, open Services, come back). It mounts inside
 * `.page-in`, whose translateY(10px) start frame shifts the bar's rect 10px
 * below the pane top, so the first measurement reads "not pinned" and, with no
 * scroll or resize to follow, the bar stayed transparent over the cards. The
 * pane's `animationend` (it bubbles up from the page and tab panels) measures
 * again once the enter animation has settled.
 */
export function useStuck<T extends HTMLElement>(): readonly [RefObject<T | null>, boolean] {
  const ref = useRef<T>(null);
  const [stuck, setStuck] = useState(false);

  useLayoutEffect(() => {
    const el = ref.current;
    const root = el?.closest('main');
    if (!el || !root) return;

    const update = () => {
      const next = isStuckAtScrollport(el.getBoundingClientRect().top, root.getBoundingClientRect().top);
      setStuck((prev) => (prev === next ? prev : next));
    };

    update();
    root.addEventListener('scroll', update, { passive: true });
    root.addEventListener('animationend', update);
    const observer = new ResizeObserver(update);
    observer.observe(root);
    observer.observe(el);
    return () => {
      root.removeEventListener('scroll', update);
      root.removeEventListener('animationend', update);
      observer.disconnect();
    };
  }, []);

  return [ref, stuck] as const;
}
