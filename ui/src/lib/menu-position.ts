/**
 * Placement for a fixed-position popover menu anchored to a trigger.
 *
 * Pure (no DOM access) so it can be unit-tested: the caller measures the
 * trigger's rect and the rendered menu's natural size and applies the result.
 *
 * Rules:
 * - Prefer opening BELOW the trigger; flip ABOVE when the menu doesn't fit
 *   below but does fit above (#135 — a menu near the bottom edge was clipped
 *   by the window frame because it always opened downward).
 * - When it fits on neither side, take the side with more room and cap the
 *   height (`maxHeight`) so the caller can scroll the list.
 * - Horizontally align to the trigger's END edge (right edge in LTR, left edge
 *   in RTL), then clamp inside the viewport with `margin` on both sides.
 */

export interface AnchorRect {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

export interface MenuPositionInput {
  anchorRect: AnchorRect;
  /** The menu's natural (uncapped) size. */
  menuSize: { width: number; height: number };
  viewport: { width: number; height: number };
  dir: 'ltr' | 'rtl';
  /** Space between the trigger and the menu. */
  gap?: number;
  /** Minimum distance kept from every viewport edge. */
  margin?: number;
}

export interface MenuPosition {
  top: number;
  left: number;
  placement: 'below' | 'above';
  /** Set only when the menu doesn't fit on either side: the height to cap it at. */
  maxHeight?: number;
}

export const MENU_GAP = 6;
export const MENU_MARGIN = 8;

export function computeMenuPosition({
  anchorRect,
  menuSize,
  viewport,
  dir,
  gap = MENU_GAP,
  margin = MENU_MARGIN,
}: MenuPositionInput): MenuPosition {
  // Room on each side, measured only over the visible part of the viewport so a
  // trigger that is partly off-screen can't produce a cap taller than the window.
  const spaceBelow = viewport.height - margin - Math.max(anchorRect.bottom + gap, margin);
  const spaceAbove = Math.min(anchorRect.top - gap, viewport.height - margin) - margin;
  const height = menuSize.height;

  let placement: MenuPosition['placement'];
  let top: number;
  let maxHeight: number | undefined;

  if (height <= spaceBelow) {
    placement = 'below';
    top = anchorRect.bottom + gap;
  } else if (height <= spaceAbove) {
    placement = 'above';
    top = anchorRect.top - gap - height;
  } else if (spaceAbove > spaceBelow) {
    placement = 'above';
    maxHeight = Math.max(0, spaceAbove);
    top = Math.min(anchorRect.top - gap, viewport.height - margin) - maxHeight;
  } else {
    placement = 'below';
    maxHeight = Math.max(0, spaceBelow);
    top = Math.max(anchorRect.bottom + gap, margin);
  }

  // Vertical clamp — covers a trigger that is itself partly outside the
  // viewport (scrolled under the title bar, window shrunk).
  const effectiveHeight = maxHeight ?? height;
  top = clamp(top, margin, viewport.height - margin - effectiveHeight);

  // End-edge alignment, RTL-aware, then keep the whole menu on screen.
  const preferredLeft = dir === 'rtl' ? anchorRect.left : anchorRect.right - menuSize.width;
  const left = clamp(preferredLeft, margin, viewport.width - margin - menuSize.width);

  return maxHeight === undefined ? { top, left, placement } : { top, left, placement, maxHeight };
}

/** Clamp to [min, max]; when the range is inverted (too small a viewport) `min` wins. */
function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(value, max));
}
