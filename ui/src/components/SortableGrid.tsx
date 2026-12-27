import { useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { usePrefersReducedMotion } from '@/lib/use-prefers-reduced-motion';
import { cn } from '@/lib/utils';

/**
 * A card grid whose items can be dragged into a new order (Sites custom order). Each item is
 * an `<li data-sort-name>` with a `[data-drag-handle]` button inside (the card draws it).
 *
 * Pointer: press the handle and drag. The card lifts (scale + shadow) and follows the pointer, the
 * others slide out of its way (transforms only, so layout never runs per move), a dashed slot shows
 * where it lands, and the page scrolls near its top and bottom edges. Keyboard: Space or Enter on
 * the handle picks the card up, the arrow keys move it (Left/Right follow the reading direction),
 * Space or Enter drops it, Escape puts it back; each step is announced. Reduced motion: no slides.
 * Listens on window (no pointer capture needed), so a synthetic drag in a UI plan works too.
 */
export function SortableGrid({
  names,
  enabled,
  onMove,
  className,
  children,
}: {
  /** The items' names in display order. */
  names: readonly string[];
  enabled: boolean;
  /** Commit: the item at `from` goes to `to`. `false` = refused (the page says why); it stays. */
  onMove: (from: number, to: number) => boolean | void;
  className?: string;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const reduced = usePrefersReducedMotion();
  const listRef = useRef<HTMLUListElement>(null);
  const [slot, setSlot] = useState<{ x: number; y: number; w: number; h: number } | null>(null);
  const [announce, setAnnounce] = useState('');
  // Keyboard pick-up: the lifted item's name and where it started.
  const [lifted, setLifted] = useState<{ name: string; start: number } | null>(null);
  const dragging = useRef(false);
  const ease = reduced ? 'none' : 'transform 200ms cubic-bezier(0.2, 0.8, 0.2, 1), box-shadow 200ms ease-out';

  const items = () => [...(listRef.current?.querySelectorAll<HTMLLIElement>(':scope > li[data-sort-name]') ?? [])];
  const labelOf = (name: string) => name;

  // Focus follows the lifted card through each re-render of the new order.
  useLayoutEffect(() => {
    if (!lifted) return;
    const handle = listRef.current?.querySelector<HTMLElement>(`[data-drag-handle="${CSS.escape(lifted.name)}"]`);
    if (handle && document.activeElement !== handle) handle.focus({ preventScroll: true });
  });

  const onPointerDown = (e: ReactPointerEvent<HTMLUListElement>) => {
    if (!enabled || e.button !== 0) return;
    const handle = (e.target as HTMLElement).closest<HTMLElement>('[data-drag-handle]');
    const list = listRef.current;
    if (!handle || !list || !list.contains(handle)) return;
    const all = items();
    const from = all.findIndex((li) => li.contains(handle));
    if (from < 0 || all.length < 2) return;
    e.preventDefault();
    try {
      handle.setPointerCapture(e.pointerId);
    } catch {
      /* a synthetic event has no active pointer */
    }
    dragging.current = true;
    const base = list.getBoundingClientRect();
    const rects = all.map((li) => {
      const r = li.getBoundingClientRect();
      return { x: r.left - base.left, y: r.top - base.top, w: r.width, h: r.height };
    });
    const dragged = all[from];
    const scroller = list.closest('main');
    const startScroll = scroller?.scrollTop ?? 0;
    const start = { x: e.clientX, y: e.clientY };
    let pointer = { ...start };
    let to = from;
    dragged.dataset.dragging = '';
    dragged.style.transition = 'box-shadow 200ms ease-out';
    dragged.style.zIndex = '20';
    for (const li of all) if (li !== dragged) li.style.transition = ease;
    setSlot(rects[from]);
    setAnnounce(t('sites.order.pickedUp', { name: labelOf(names[from] ?? ''), position: from + 1, count: all.length }));

    const layout = () => {
      const dy = pointer.y - start.y + ((scroller?.scrollTop ?? 0) - startScroll);
      const dx = pointer.x - start.x;
      dragged.style.transform = `translate(${dx}px, ${dy}px) scale(${reduced ? 1 : 1.02})`;
      const cx = rects[from].x + rects[from].w / 2 + dx;
      const cy = rects[from].y + rects[from].h / 2 + dy;
      let best = from;
      let bestD = Infinity;
      rects.forEach((r, i) => {
        const d = (r.x + r.w / 2 - cx) ** 2 + (r.y + r.h / 2 - cy) ** 2;
        if (d < bestD) {
          bestD = d;
          best = i;
        }
      });
      if (best === to) return;
      to = best;
      all.forEach((li, i) => {
        if (i === from) return;
        let target = i;
        if (from < to && i > from && i <= to) target = i - 1;
        else if (to < from && i >= to && i < from) target = i + 1;
        li.style.transform = target === i ? '' : `translate(${rects[target].x - rects[i].x}px, ${rects[target].y - rects[i].y}px)`;
      });
      setSlot(rects[to]);
    };
    const onMovePointer = (ev: PointerEvent) => {
      pointer = { x: ev.clientX, y: ev.clientY };
      layout();
    };
    // Scroll the page while the pointer sits near its top or bottom edge.
    const tick = window.setInterval(() => {
      if (!scroller) return;
      const r = scroller.getBoundingClientRect();
      const edge = 56;
      const step = pointer.y < r.top + edge ? -12 : pointer.y > r.bottom - edge ? 12 : 0;
      if (step === 0) return;
      const before = scroller.scrollTop;
      scroller.scrollTop += step;
      if (scroller.scrollTop !== before) layout();
    }, 16);
    const finish = (commit: boolean) => {
      window.clearInterval(tick);
      window.removeEventListener('pointermove', onMovePointer);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onCancel);
      window.removeEventListener('keydown', onKey, true);
      const land = commit ? to : from;
      // Settle into the slot, then hand the new order to React with every transform cleared:
      // the items are then exactly where the new DOM order puts them.
      dragged.style.transition = ease;
      dragged.style.transform = `translate(${rects[land].x - rects[from].x}px, ${rects[land].y - rects[from].y}px)`;
      if (!commit) for (const li of all) if (li !== dragged) li.style.transform = '';
      window.setTimeout(
        () => {
          for (const li of all) {
            li.style.transition = 'none';
            li.style.transform = '';
            li.style.zIndex = '';
            delete li.dataset.dragging;
          }
          setSlot(null);
          dragging.current = false;
          if (commit && to !== from && onMove(from, to) !== false) {
            setAnnounce(t('sites.order.dropped', { name: labelOf(names[from] ?? ''), position: to + 1, count: all.length }));
          } else setAnnounce(t('sites.order.cancelled', { name: labelOf(names[from] ?? '') }));
          // Transitions back on after the new order has rendered.
          window.setTimeout(() => {
            for (const li of all) li.style.transition = '';
          }, 50);
        },
        reduced ? 0 : 200,
      );
    };
    const onUp = () => finish(true);
    const onCancel = () => finish(false);
    const onKey = (ev: globalThis.KeyboardEvent) => {
      if (ev.key !== 'Escape') return;
      ev.stopPropagation();
      finish(false);
    };
    window.addEventListener('pointermove', onMovePointer);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onCancel);
    window.addEventListener('keydown', onKey, true);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLUListElement>) => {
    const handle = (e.target as HTMLElement).closest<HTMLElement>('[data-drag-handle]');
    if (!enabled || !handle || dragging.current) return;
    const name = handle.dataset.dragHandle ?? '';
    const index = names.indexOf(name);
    if (index < 0) return;
    const count = names.length;
    if (e.key === ' ' || e.key === 'Enter') {
      e.preventDefault();
      if (lifted) {
        setLifted(null);
        setAnnounce(t('sites.order.dropped', { name, position: index + 1, count }));
      } else {
        setLifted({ name, start: index });
        setAnnounce(t('sites.order.pickedUp', { name, position: index + 1, count }));
      }
      return;
    }
    if (!lifted) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (index !== lifted.start) onMove(index, lifted.start);
      setLifted(null);
      setAnnounce(t('sites.order.cancelled', { name }));
      return;
    }
    const rtl = getComputedStyle(handle).direction === 'rtl';
    const back = e.key === 'ArrowUp' || e.key === (rtl ? 'ArrowRight' : 'ArrowLeft');
    const fwd = e.key === 'ArrowDown' || e.key === (rtl ? 'ArrowLeft' : 'ArrowRight');
    if (!back && !fwd) return;
    e.preventDefault();
    const to = back ? index - 1 : index + 1;
    if (to < 0 || to >= count) return;
    if (onMove(index, to) === false) return;
    setAnnounce(t('sites.order.moved', { name, position: to + 1, count }));
  };

  const slotStyle: CSSProperties | undefined = slot
    ? { position: 'absolute', left: slot.x, top: slot.y, width: slot.w, height: slot.h, pointerEvents: 'none' }
    : undefined;

  return (
    <>
      <ul
        ref={listRef}
        onPointerDown={onPointerDown}
        onKeyDown={onKeyDown}
        onBlur={() => {
          // Leaving the lifted grip drops the card where it is. Checked a task later: the
          // reorder itself blurs the grip as React moves its node, and focus is put back then.
          if (!lifted) return;
          window.setTimeout(() => {
            const active = document.activeElement as HTMLElement | null;
            if (active?.dataset.dragHandle !== lifted.name) setLifted(null);
          }, 0);
        }}
        data-sorting={slot || lifted ? '' : undefined}
        data-lifted={lifted?.name}
        className={cn('relative', className)}
      >
        {slotStyle && <li aria-hidden style={slotStyle} className="rounded-xl border-2 border-dashed border-primary/45 bg-primary/[0.04]" />}
        {children}
      </ul>
      <span className="sr-only" aria-live="assertive" aria-atomic="true">
        {announce}
      </span>
    </>
  );
}
