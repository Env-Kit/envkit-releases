/**
 * Servers → SSH split panes: a group's panes laid out from its tree (lib/ssh-layout.ts), with the
 * dividers between them. Every pane is absolutely placed from its share of the box and keyed by
 * its tab, so splitting, closing, swapping or zooming never remounts a terminal (no reattach, no
 * lost WebGL context). A divider drag only changes the boxes (CSS); each terminal refits on its
 * own observer, one fit per frame, and tells the server its size once the drag settles.
 *
 * Each slot carries `data-pane-drop` (its tab): the drop target of a dragged tab (usePaneDrag.ts).
 *
 * No pane is drawn smaller than MIN_PANE_W × MIN_PANE_H: the box's size (an observer, so a window
 * resize counts too) moves a ratio just enough for the drawing (`fitTree`); a drag or a key keeps
 * the ratio as drawn.
 *
 * Right-to-left: panes are placed with inset-inline-start, so the tree's first side is on the
 * right; the divider's arrow keys and pointer follow what the user sees.
 */
import { memo, useEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { SshLayoutNode } from '@shared/ssh';
import { clampRatio, fitTree, nodeAt, panes, rects, resize, RESIZE_STEP, type NodePath, type Rect } from '@/lib/ssh-layout';
import { cn } from '@/lib/utils';

interface Divider {
  path: NodePath;
  dir: 'row' | 'col';
  ratio: number;
  /** The split's own box. */
  box: Rect;
}

function dividers(n: SshLayoutNode, box: Rect, path: NodePath = [], out: Divider[] = []): Divider[] {
  if ('pane' in n) return out;
  out.push({ path, dir: n.dir, ratio: n.ratio, box });
  if (n.dir === 'row') {
    const w = box.w * n.ratio;
    dividers(n.a, { ...box, w }, [...path, 'a'], out);
    dividers(n.b, { ...box, x: box.x + w, w: box.w - w }, [...path, 'b'], out);
  } else {
    const h = box.h * n.ratio;
    dividers(n.a, { ...box, h }, [...path, 'a'], out);
    dividers(n.b, { ...box, y: box.y + h, h: box.h - h }, [...path, 'b'], out);
  }
  return out;
}

const pct = (v: number) => `${(v * 100).toFixed(4)}%`;
const FULL: Rect = { x: 0, y: 0, w: 1, h: 1 };

export const SplitLayout = memo(function SplitLayout({
  tree,
  zoom,
  rtl,
  renderPane,
  onResize,
}: {
  tree: SshLayoutNode;
  zoom: string | null;
  rtl: boolean;
  renderPane: (tab: string) => ReactNode;
  /** A divider was let go (or moved with the keyboard): the split at `path` keeps `ratio`. */
  onResize: (path: NodePath, ratio: number) => void;
}) {
  const { t } = useTranslation();
  const boxRef = useRef<HTMLDivElement>(null);
  // While a divider is dragged: its ratio here only (the doc is written on release).
  const [drag, setDrag] = useState<{ path: NodePath; ratio: number } | null>(null);
  const [size, setSize] = useState<{ w: number; h: number } | null>(null);
  useEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    const measure = () => setSize((s) => (s && s.w === el.clientWidth && s.h === el.clientHeight ? s : { w: el.clientWidth, h: el.clientHeight }));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  /** The tree as drawn: no pane under the minimum size. */
  const fit = (n: SshLayoutNode) => (size ? fitTree(n, size.w, size.h) : n);
  /** The ratio a split at `path` gets drawn with when asked for `ratio`. */
  const drawn = (path: NodePath, ratio: number) => {
    const n = nodeAt(fit(resize(tree, path, ratio)), path);
    return n && 'ratio' in n ? n.ratio : ratio;
  };
  const shown = fit(drag ? resize(tree, drag.path, drag.ratio) : tree);
  const boxes = useMemo(() => rects(shown), [shown]);
  const lines = useMemo(() => (zoom ? [] : dividers(shown, FULL)), [shown, zoom]);
  // Stable DOM order (by tab), so a change of the tree moves boxes, never terminals.
  const order = useMemo(() => [...panes(tree)].sort(), [tree]);

  const ratioAt = (d: Divider, clientX: number, clientY: number): number => {
    const el = boxRef.current;
    if (!el) return d.ratio;
    const r = el.getBoundingClientRect();
    if (d.dir === 'row') {
      const startPx = rtl ? r.right - d.box.x * r.width : r.left + d.box.x * r.width;
      const along = rtl ? startPx - clientX : clientX - startPx;
      return clampRatio(along / (d.box.w * r.width));
    }
    return clampRatio((clientY - (r.top + d.box.y * r.height)) / (d.box.h * r.height));
  };

  const startDrag = (d: Divider) => (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    let last = d.ratio;
    setDrag({ path: d.path, ratio: last });
    const move = (m: globalThis.PointerEvent) => {
      last = ratioAt(d, m.clientX, m.clientY);
      setDrag({ path: d.path, ratio: last });
    };
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      setDrag(null);
      const kept = drawn(d.path, last);
      if (Math.abs(kept - d.ratio) > 0.001) onResize(d.path, kept);
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  };

  const onKey = (d: Divider) => (e: KeyboardEvent<HTMLDivElement>) => {
    let delta = 0;
    if (d.dir === 'row' && (e.key === 'ArrowLeft' || e.key === 'ArrowRight')) delta = (e.key === 'ArrowRight') !== rtl ? RESIZE_STEP : -RESIZE_STEP;
    else if (d.dir === 'col' && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) delta = e.key === 'ArrowDown' ? RESIZE_STEP : -RESIZE_STEP;
    else if (e.key === 'Home') delta = -1;
    else if (e.key === 'End') delta = 1;
    if (!delta) return;
    e.preventDefault();
    e.stopPropagation();
    onResize(d.path, drawn(d.path, clampRatio(d.ratio + delta)));
  };

  return (
    <div ref={boxRef} className={cn('ssh-panes', drag && 'is-dragging')}>
      {order.map((tab) => {
        const r = zoom ? (zoom === tab ? FULL : null) : boxes[tab];
        const style: CSSProperties = r ? { insetInlineStart: pct(r.x), top: pct(r.y), width: pct(r.w), height: pct(r.h) } : { display: 'none' };
        return (
          <div key={tab} className="ssh-pane-slot" style={style} data-pane-drop={tab}>
            {renderPane(tab)}
          </div>
        );
      })}
      {lines.map((d) => {
        const row = d.dir === 'row';
        const style: CSSProperties = row
          ? { insetInlineStart: pct(d.box.x + d.box.w * d.ratio), top: pct(d.box.y), height: pct(d.box.h) }
          : { insetInlineStart: pct(d.box.x), top: pct(d.box.y + d.box.h * d.ratio), width: pct(d.box.w) };
        const dragging = drag && drag.path.join('') === d.path.join('');
        return (
          <div
            key={`d-${d.path.join('')}`}
            role="separator"
            tabIndex={0}
            aria-orientation={row ? 'vertical' : 'horizontal'}
            aria-label={t('ssh.split.resize')}
            aria-valuemin={10}
            aria-valuemax={90}
            aria-valuenow={Math.round(d.ratio * 100)}
            className={cn('ssh-divider', row ? 'is-v' : 'is-h', dragging && 'is-drag')}
            style={style}
            onPointerDown={startDrag(d)}
            onKeyDown={onKey(d)}
            onDoubleClick={() => onResize(d.path, drawn(d.path, 0.5))}
            title={t('ssh.split.resizeHint')}
          />
        );
      })}
    </div>
  );
});
