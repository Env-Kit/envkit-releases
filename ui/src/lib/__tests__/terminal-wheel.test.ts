import { describe, expect, it } from 'vitest';
import { altScreenWheel, type WheelTermState } from '../terminal-wheel';

const alt: WheelTermState = { alternate: true, mouseTracking: false, appCursor: false, rows: 24, cellHeight: 16 };
const wheel = (deltaY: number, extra: Partial<{ deltaX: number; deltaMode: number; shiftKey: boolean }> = {}) => ({ deltaY, deltaMode: 0, shiftKey: false, ...extra });

describe('altScreenWheel', () => {
  it('leaves the normal screen and mouse-tracking programs to xterm', () => {
    expect(altScreenWheel(wheel(100), { ...alt, alternate: false }, 0)).toBeNull();
    expect(altScreenWheel(wheel(100), { ...alt, mouseTracking: true }, 0)).toBeNull();
  });

  it('a wheel notch is three arrow keys, up for a negative delta', () => {
    expect(altScreenWheel(wheel(100), alt, 0)).toEqual({ data: '\x1b[B'.repeat(3), carry: 0 });
    expect(altScreenWheel(wheel(-120), alt, 0)).toEqual({ data: '\x1b[A'.repeat(4), carry: 0 });
    expect(altScreenWheel(wheel(-60), alt, 0)?.data).toBe('\x1b[A'.repeat(3));
  });

  it('application cursor mode sends ESC O A / ESC O B', () => {
    expect(altScreenWheel(wheel(100), { ...alt, appCursor: true }, 0)?.data).toBe('\x1bOB'.repeat(3));
    expect(altScreenWheel(wheel(-100), { ...alt, appCursor: true }, 0)?.data).toBe('\x1bOA'.repeat(3));
  });

  it('line and page deltas', () => {
    expect(altScreenWheel(wheel(3, { deltaMode: 1 }), alt, 0)?.data).toBe('\x1b[B'.repeat(3));
    expect(altScreenWheel(wheel(-1, { deltaMode: 2 }), { ...alt, rows: 5 }, 0)?.data).toBe('\x1b[A'.repeat(5));
  });

  it('a trackpad adds small pixel deltas up to whole lines', () => {
    let r = altScreenWheel(wheel(10), alt, 0)!;
    expect(r.data).toBe('');
    r = altScreenWheel(wheel(10), alt, r.carry)!;
    expect(r.data).toBe('\x1b[B');
    expect(r.carry).toBeCloseTo(0.25);
    // Turning around drops the leftover of the other direction.
    r = altScreenWheel(wheel(-8), alt, r.carry)!;
    expect(r.data).toBe('');
    expect(r.carry).toBeCloseTo(-0.5);
  });

  it('Shift+wheel (a horizontal delta on macOS) scrolls the alternate screen too', () => {
    expect(altScreenWheel(wheel(0, { deltaX: 100, shiftKey: true }), alt, 0)?.data).toBe('\x1b[B'.repeat(3));
    expect(altScreenWheel(wheel(0, { deltaX: 100 }), alt, 0)).toEqual({ data: '', carry: 0 });
  });
});
