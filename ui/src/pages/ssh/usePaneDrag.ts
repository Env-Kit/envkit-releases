/**
 * Servers → SSH drag to split: press a strip tab or a split pane's header
 * and drag it onto a pane. The pane under the pointer shows five zones (lib/ssh-drag.ts): an edge
 * splits there, the middle swaps. A pane's header dropped on the tab strip becomes a tab of its own.
 * Escape cancels.
 *
 * Tear-off (§3, T2): a strip tab dragged past the window's edge (lib/ssh-drag OUT_MARGIN) is out;
 * let go there, the page asks the shell what is under the pointer (another window: it joins that
 * one; nothing: a new window there). A split's strip tab drags its whole split, and only out.
 * Coming back in, or Escape, cancels. Out of the window the shell's ghost follows the pointer
 * (lib/tab-drag.ts, over the desktop and other windows); the page's chip shows only where there is
 * none.
 *
 * Pointer events with pointer capture, not HTML5 drag-and-drop: Tauri's file-drop handler takes
 * those in the window (as in useSessionDrag.ts). Targets are found with elementFromPoint on
 * `[data-pane-drop]` (a pane's slot) and `[data-strip-drop]` (the tab strip).
 */
import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react';
import type { Edge } from '@/lib/ssh-layout';
import { isDrag, isOutside, screenZone, treeEdge, zoneBox, type ScreenRect } from '@/lib/ssh-drag';
import { ghostDrag, tabDragApi, type GhostDrag } from '@/lib/tab-drag';
import type { TabDragStart } from '@shared/tab-drag';

export interface DragSource {
  /** A strip tab (its group's only pane) or a pane's header. */
  kind: 'tab' | 'pane';
  tab: string;
  label: string;
  /** A strip tab with a split behind it: the whole split moves, only out of the window. */
  whole?: boolean;
}

export type DragTarget =
  /** `zone` as seen on screen (the preview), `edge` in the tree (right to left mirrored). */
  | { kind: 'pane'; tab: string; zone: Edge; edge: Edge; box: ScreenRect }
  | { kind: 'strip' }
  /** Past the window's edge: another window or a new one (tear-off). */
  | { kind: 'out' };

export interface PaneDrag {
  source: DragSource;
  x: number;
  y: number;
  target: DragTarget | null;
  /** No shell ghost follows the pointer out of the window (none here, or it failed): the page draws its chip. */
  pageGhost: boolean;
}

export interface PaneDragOptions {
  /** What the source may do on that pane (lib/ssh-layout canDropTab). */
  allowed: (source: DragSource, target: string) => { edges: boolean; swap: boolean };
  onDrop: (source: DragSource, target: DragTarget) => void;
  /** Whether `source` may leave the window (strip tabs, where the shell knows the pointer's screen spot). */
  canLeave?: (source: DragSource) => boolean;
  /** The first time a drag starts (the feature's NewDot). */
  onStart?: () => void;
  /** The shell's ghost for a source that may leave (its name and hints). */
  ghost?: (source: DragSource) => TabDragStart;
}

const rtl = () => document.documentElement.dir === 'rtl';

/** What is under (x, y) for `source`, or null (nothing it can be dropped on). */
export function dragTargetAt(
  x: number,
  y: number,
  source: DragSource,
  allowed: PaneDragOptions['allowed'],
  canLeave?: PaneDragOptions['canLeave'],
): DragTarget | null {
  if (source.kind === 'tab' && canLeave?.(source) && isOutside(x, y, window.innerWidth, window.innerHeight)) return { kind: 'out' };
  if (source.whole) return null;
  const el = document.elementFromPoint(x, y) as HTMLElement | null;
  if (!el) return null;
  if (source.kind === 'pane' && el.closest('[data-strip-drop]')) return { kind: 'strip' };
  const slot = el.closest<HTMLElement>('[data-pane-drop]');
  const tab = slot?.dataset.paneDrop;
  if (!slot || !tab || tab === source.tab) return null;
  const ok = allowed(source, tab);
  const r = slot.getBoundingClientRect();
  const box: ScreenRect = { left: r.left, top: r.top, width: r.width, height: r.height };
  const zone = screenZone(box, x, y);
  if (!zone) return null;
  if (zone === 'swap' ? !ok.swap : !ok.edges) return null;
  return { kind: 'pane', tab, zone, edge: treeEdge(zone, rtl()), box: zoneBox(box, zone) };
}

export function usePaneDrag(opts: PaneDragOptions) {
  const [drag, setDrag] = useState<PaneDrag | null>(null);
  // The handlers outlive a render: they read the newest options from here.
  const live = useRef(opts);
  live.current = opts;
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);

  const start = (e: ReactPointerEvent<HTMLElement>, source: DragSource) => {
    if (e.button !== 0 || stop.current) return;
    // Its buttons keep their own clicks.
    if ((e.target as HTMLElement).closest('button, a, input, [role="button"], [role="menu"]')) return;
    const el = e.currentTarget;
    const id = e.pointerId;
    const from = { x: e.clientX, y: e.clientY };
    let active = false;
    let target: DragTarget | null = null;
    let at = from;
    const leaves = source.kind === 'tab' && !!live.current.canLeave?.(source) && !!live.current.ghost;
    const ghost: GhostDrag = ghostDrag(leaves ? tabDragApi() : null, () => live.current.ghost!(source), () => {
      if (active) setDrag({ source, x: at.x, y: at.y, target, pageGhost: ghost.pageGhost });
    });
    const onMove = (ev: PointerEvent) => {
      if (ev.pointerId !== id) return;
      at = { x: ev.clientX, y: ev.clientY };
      if (!active) {
        if (!isDrag(from, at)) return;
        active = true;
        try {
          el.setPointerCapture(id);
        } catch {
          /* the pointer is gone already */
        }
        window.getSelection()?.removeAllRanges();
        document.body.classList.add('ssh-dragging');
        live.current.onStart?.();
      }
      target = dragTargetAt(at.x, at.y, source, live.current.allowed, live.current.canLeave);
      ghost.setOut(target?.kind === 'out');
      setDrag({ source, x: at.x, y: at.y, target, pageGhost: ghost.pageGhost });
    };
    const finish = (commit: boolean) => {
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onCancel);
      window.removeEventListener('keydown', onKey, true);
      try {
        if (el.hasPointerCapture(id)) el.releasePointerCapture(id);
      } catch {
        /* released with the pointer */
      }
      document.body.classList.remove('ssh-dragging');
      ghost.end();
      stop.current = null;
      setDrag(null);
      if (!active) return;
      // The release after a drag is not a click on the tab it started from.
      const eat = (c: MouseEvent) => {
        c.stopPropagation();
        c.preventDefault();
      };
      window.addEventListener('click', eat, { capture: true, once: true });
      window.setTimeout(() => window.removeEventListener('click', eat, true), 0);
      if (commit && target) live.current.onDrop(source, target);
    };
    const onUp = (ev: PointerEvent) => ev.pointerId === id && finish(true);
    const onCancel = (ev: PointerEvent) => ev.pointerId === id && finish(false);
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key !== 'Escape' || !active) return;
      ev.preventDefault();
      ev.stopPropagation();
      finish(false);
    };
    stop.current = () => finish(false);
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', onUp);
    window.addEventListener('pointercancel', onCancel);
    window.addEventListener('keydown', onKey, true);
  };

  return { drag, start };
}
