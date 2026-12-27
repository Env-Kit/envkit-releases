import { useLayoutEffect, useRef, useState, type RefObject } from 'react';

/**
 * A list whose first row is the newest. Stay at the top while the reader is
 * there, so a live line appears above. Once they scroll down to read, keep
 * that place: the row that was first is found again and the viewport shifts
 * by how far that row moved, which is the height prepended above it.
 *
 * `anchorAttr` is on each row. The first one in the scroller is the anchor.
 */
export function useNewestPin(
  ref: RefObject<HTMLElement | null>,
  version: unknown,
  enabled: boolean,
  resetKey: unknown = 0,
  anchorAttr = 'data-pin-anchor',
) {
  const pin = useRef(true);
  const reset = useRef(resetKey);
  const anchor = useRef<{ id: string; top: number } | null>(null);
  const [pinned, setPinned] = useState(true);

  const readAnchor = (el: HTMLElement) => {
    const node = el.querySelector<HTMLElement>(`[${anchorAttr}]`);
    const id = node?.getAttribute(anchorAttr);
    return node && id ? { id, top: node.offsetTop } : null;
  };

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || !enabled) return;
    if (reset.current !== resetKey) {
      reset.current = resetKey;
      pin.current = true;
      setPinned(true);
      el.scrollTop = 0;
      anchor.current = readAnchor(el);
      return;
    }
    if (pin.current) el.scrollTop = 0;
    else if (anchor.current) {
      const node = el.querySelector<HTMLElement>(`[${anchorAttr}="${CSS.escape(anchor.current.id)}"]`);
      if (node) el.scrollTop += node.offsetTop - anchor.current.top;
    }
    anchor.current = readAnchor(el);
  }, [ref, version, enabled, resetKey, anchorAttr]);

  const onScroll = (el: HTMLElement) => {
    if (!enabled) return;
    const atTop = el.scrollTop < 40;
    if (pin.current === atTop) return;
    pin.current = atTop;
    setPinned(atTop);
  };

  const stick = () => {
    pin.current = true;
    setPinned(true);
    const el = ref.current;
    if (el) el.scrollTop = 0;
  };

  return { pinned, onScroll, stick };
}
