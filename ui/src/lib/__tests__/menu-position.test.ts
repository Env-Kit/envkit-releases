import { describe, expect, it } from 'vitest';
import { computeMenuPosition } from '../menu-position';

const viewport = { width: 1200, height: 800 };
const menuSize = { width: 200, height: 120 };
// A 32×32 "⋯" trigger; `at(top, left)` builds its rect.
const at = (top: number, left: number) => ({ top, bottom: top + 32, left, right: left + 32 });

describe('computeMenuPosition', () => {
  it('opens below the trigger when there is room below', () => {
    const pos = computeMenuPosition({ anchorRect: at(100, 600), menuSize, viewport, dir: 'ltr' });
    expect(pos).toEqual({ placement: 'below', top: 100 + 32 + 6, left: 632 - 200 });
  });

  it('flips above the trigger near the bottom edge when it fits above (#135)', () => {
    const pos = computeMenuPosition({ anchorRect: at(740, 600), menuSize, viewport, dir: 'ltr' });
    expect(pos.placement).toBe('above');
    expect(pos.top).toBe(740 - 6 - 120);
    expect(pos.maxHeight).toBeUndefined();
    // The whole menu sits above the trigger, inside the viewport.
    expect(pos.top + menuSize.height).toBeLessThanOrEqual(740);
    expect(pos.top).toBeGreaterThanOrEqual(8);
  });

  it('keeps below when exactly fitting (boundary)', () => {
    // bottom 132 + gap 6 + 120 = 258 → viewport 266 leaves exactly the 8px margin.
    const pos = computeMenuPosition({
      anchorRect: at(100, 600),
      menuSize,
      viewport: { width: 1200, height: 266 },
      dir: 'ltr',
    });
    expect(pos.placement).toBe('below');
    expect(pos.maxHeight).toBeUndefined();
  });

  it('aligns to the trigger start (left) edge in RTL', () => {
    const pos = computeMenuPosition({ anchorRect: at(100, 600), menuSize, viewport, dir: 'rtl' });
    expect(pos.left).toBe(600);
  });

  it('flips above in RTL too, keeping RTL alignment', () => {
    const pos = computeMenuPosition({ anchorRect: at(740, 600), menuSize, viewport, dir: 'rtl' });
    expect(pos).toEqual({ placement: 'above', top: 740 - 6 - 120, left: 600 });
  });

  it('clamps horizontally inside the viewport margin', () => {
    // LTR trigger at the far left: end-aligned left would be negative.
    expect(computeMenuPosition({ anchorRect: at(100, 20), menuSize, viewport, dir: 'ltr' }).left).toBe(8);
    // RTL trigger at the far right: start-aligned menu would overflow the right edge.
    expect(computeMenuPosition({ anchorRect: at(100, 1180), menuSize, viewport, dir: 'rtl' }).left).toBe(
      1200 - 8 - 200,
    );
  });

  it('caps the height on the roomier side when it fits on neither', () => {
    const tall = { width: 200, height: 500 };
    const small = { width: 1200, height: 600 };
    // Trigger low in the window: more room above (top 400 → 386) than below (600-8-438 = 154).
    const up = computeMenuPosition({ anchorRect: at(400, 600), menuSize: tall, viewport: small, dir: 'ltr' });
    expect(up.placement).toBe('above');
    expect(up.maxHeight).toBe(400 - 6 - 8);
    expect(up.top).toBe(8);
    // Trigger high in the window: more room below.
    const down = computeMenuPosition({ anchorRect: at(100, 600), menuSize: tall, viewport: small, dir: 'ltr' });
    expect(down.placement).toBe('below');
    expect(down.top).toBe(138);
    expect(down.maxHeight).toBe(600 - 8 - 138);
    expect(down.top + (down.maxHeight ?? 0)).toBeLessThanOrEqual(600 - 8);
  });

  it('never returns a negative cap for a trigger outside the viewport', () => {
    const pos = computeMenuPosition({ anchorRect: at(900, 600), menuSize: { width: 200, height: 2000 }, viewport, dir: 'ltr' });
    expect(pos.maxHeight).toBeGreaterThanOrEqual(0);
    expect(pos.top).toBeGreaterThanOrEqual(8);
    expect(pos.top + (pos.maxHeight ?? 0)).toBeLessThanOrEqual(800 - 8);
  });
});
