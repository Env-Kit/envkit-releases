/**
 * Servers → SSH drag to split: where on a pane a drop lands. Pure, so the
 * zones are unit-tested (lib/__tests__/ssh-drag.test.ts); usePaneDrag.ts does the pointer work.
 *
 * A pane has five zones: the middle (swap) and the four edges (split there). The middle is the
 * inner box of `CENTER` of each side; outside it the nearest edge wins. Zones are worked out on
 * screen (what the user sees) and turned into the tree's sides for a right-to-left window.
 */
import { mirrorSide, type Edge, type Side } from './ssh-layout';

/** The middle zone's share of each side (0.3: from 35 % to 65 %). */
export const CENTER = 0.3;
/** Pixels the pointer moves before a press becomes a drag. */
export const DRAG_THRESHOLD = 5;
/** Pixels past the window's edge before a dragged tab is out of it (a new window, or another one). */
export const OUT_MARGIN = 24;

/** (x, y) in window pixels is past a `width` x `height` window's edge by more than OUT_MARGIN. */
export function isOutside(x: number, y: number, width: number, height: number): boolean {
  return x < -OUT_MARGIN || y < -OUT_MARGIN || x > width + OUT_MARGIN || y > height + OUT_MARGIN;
}

export interface ScreenRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** The zone under (x, y) as seen on screen; null outside the rect. */
export function screenZone(r: ScreenRect, x: number, y: number): Edge | null {
  if (r.width <= 0 || r.height <= 0) return null;
  const u = (x - r.left) / r.width;
  const v = (y - r.top) / r.height;
  if (u < 0 || u > 1 || v < 0 || v > 1) return null;
  const lo = 0.5 - CENTER / 2;
  const hi = 0.5 + CENTER / 2;
  if (u >= lo && u <= hi && v >= lo && v <= hi) return 'swap';
  const d: [Side, number][] = [
    ['left', u],
    ['right', 1 - u],
    ['up', v],
    ['down', 1 - v],
  ];
  return d.reduce((best, cur) => (cur[1] < best[1] ? cur : best))[0];
}

/** The tree's side for a zone seen on screen (left and right swap places right to left). */
export function treeEdge(screen: Edge, rtl: boolean): Edge {
  return screen === 'swap' ? 'swap' : mirrorSide(screen, rtl);
}

/** The part of the pane a drop on `zone` (on screen) fills: the preview drawn while dragging. */
export function zoneBox(r: ScreenRect, zone: Edge): ScreenRect {
  const { left, top, width: w, height: h } = r;
  switch (zone) {
    case 'left':
      return { left, top, width: w / 2, height: h };
    case 'right':
      return { left: left + w / 2, top, width: w / 2, height: h };
    case 'up':
      return { left, top, width: w, height: h / 2 };
    case 'down':
      return { left, top: top + h / 2, width: w, height: h / 2 };
    default:
      return r;
  }
}

/** Whether a press moved far enough to be a drag. */
export const isDrag = (from: { x: number; y: number }, to: { x: number; y: number }) => Math.hypot(to.x - from.x, to.y - from.y) >= DRAG_THRESHOLD;

