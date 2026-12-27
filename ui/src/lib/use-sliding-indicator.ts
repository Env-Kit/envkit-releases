import { useLayoutEffect, useState, type CSSProperties, type DependencyList, type RefObject } from 'react';

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/**
 * Position for a highlight that glides to the selected item instead of
 * jumping: measures `[aria-current="page"]` / `[aria-selected="true"]` inside
 * `container` (which must be `position: relative` so it is the offsetParent)
 * and returns a transform-based style. The first placement doesn't animate —
 * only moves do — and offsets are physical, so RTL needs nothing extra.
 */
export function useSlidingIndicator(
  container: RefObject<HTMLElement | null>,
  selector: string,
  deps: DependencyList,
): CSSProperties | null {
  const [box, setBox] = useState<Box | null>(null);
  const [placed, setPlaced] = useState(false);

  useLayoutEffect(() => {
    const root = container.current;
    if (!root) return;
    const measure = () => {
      const el = root.querySelector<HTMLElement>(selector);
      if (!el) {
        setBox(null);
        return;
      }
      setBox((prev) => {
        const next = { x: el.offsetLeft, y: el.offsetTop, w: el.offsetWidth, h: el.offsetHeight };
        return prev && prev.x === next.x && prev.y === next.y && prev.w === next.w && prev.h === next.h ? prev : next;
      });
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(root);
    return () => ro.disconnect();
  }, deps);

  useLayoutEffect(() => {
    if (!box || placed) return;
    const id = requestAnimationFrame(() => setPlaced(true));
    return () => cancelAnimationFrame(id);
  }, [box, placed]);

  if (!box) return null;
  return {
    position: 'absolute',
    // Under the list's text, not over it: an absolute box paints above every
    // non-positioned sibling, so while it glided it covered the group labels it
    // passed ("Web servers" went dark on Overview → Nginx). The container must be
    // `isolate` so -1 stays inside it and above its parent's background.
    zIndex: -1,
    left: 0,
    top: 0,
    width: box.w,
    height: box.h,
    transform: `translate(${box.x}px, ${box.y}px)`,
    transition: placed
      ? 'transform 320ms cubic-bezier(0.16, 1, 0.3, 1), width 320ms cubic-bezier(0.16, 1, 0.3, 1), height 320ms cubic-bezier(0.16, 1, 0.3, 1)'
      : 'none',
  };
}
