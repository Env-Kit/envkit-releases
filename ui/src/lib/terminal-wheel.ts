/**
 * Servers → SSH terminal: the mouse wheel / trackpad on the alternate screen (nano, less, man, vim
 * without `set mouse`). That screen has no scrollback, so a wheel there scrolls nothing unless the
 * program asked for mouse reports. Terminal.app and iTerm2 ("scroll alternate screen") then send
 * Up/Down arrow keys instead; this does the same. The normal screen is left to xterm (the
 * scrollback), and so is a program that tracks the mouse (xterm reports the wheel to it).
 * Pure, so it is unit-tested (lib/__tests__/terminal-wheel.test.ts); TerminalPane wires it.
 */

export interface WheelLike {
  deltaY: number;
  deltaX?: number;
  /** WheelEvent.deltaMode: 0 pixels, 1 lines, 2 pages. */
  deltaMode: number;
  shiftKey: boolean;
}

export interface WheelTermState {
  /** The active buffer is the alternate screen. */
  alternate: boolean;
  /** The program asked for mouse reports (xterm's mouseTrackingMode is not 'none'). */
  mouseTracking: boolean;
  /** DECCKM: arrows are ESC O A / ESC O B instead of ESC [ A / ESC [ B. */
  appCursor: boolean;
  rows: number;
  /** Cell height in CSS pixels (trackpad deltas are pixels). */
  cellHeight: number;
}

/** Lines per wheel notch, as Terminal.app / iTerm2 scroll. */
export const WHEEL_LINES_PER_NOTCH = 3;
/** A pixel delta this large is a mouse wheel notch (100-120 px in WebKit/Chromium); smaller is a trackpad. */
const NOTCH_MIN_PIXELS = 50;
const NOTCH_PIXELS = 100;

/**
 * The arrow keys a wheel event sends on the alternate screen, and the fraction of a line kept for
 * the next event (a trackpad sends many small deltas). null: not ours, xterm handles the wheel.
 * Shift+wheel: macOS turns it into a horizontal scroll (deltaY 0, deltaX set), so deltaX counts
 * when Shift is down; on the alternate screen there is no scrollback for Shift to scroll instead.
 */
export function altScreenWheel(e: WheelLike, s: WheelTermState, carry: number): { data: string; carry: number } | null {
  if (!s.alternate || s.mouseTracking) return null;
  let delta = e.deltaY;
  if (delta === 0 && e.shiftKey) delta = e.deltaX ?? 0;
  if (delta === 0) return { data: '', carry };
  let lines: number;
  if (e.deltaMode === 1) lines = delta;
  else if (e.deltaMode === 2) lines = delta * Math.max(1, s.rows);
  else if (Math.abs(delta) >= NOTCH_MIN_PIXELS) {
    // A wheel notch: at least one notch's worth, rounded to whole lines.
    lines = Math.sign(delta) * Math.max(WHEEL_LINES_PER_NOTCH, Math.round((Math.abs(delta) * WHEEL_LINES_PER_NOTCH) / NOTCH_PIXELS));
    carry = 0;
  } else lines = delta / Math.max(1, s.cellHeight);
  // A change of direction drops what was left of the other one.
  if (carry !== 0 && Math.sign(carry) !== Math.sign(lines)) carry = 0;
  const total = carry + lines;
  const n = Math.trunc(total);
  const rest = total - n;
  if (n === 0) return { data: '', carry: rest };
  const seq = '\x1b' + (s.appCursor ? 'O' : '[') + (n < 0 ? 'A' : 'B');
  return { data: seq.repeat(Math.abs(n)), carry: rest };
}
