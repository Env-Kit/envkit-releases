import { afterEach, describe, expect, it, vi } from 'vitest';
import { dragTargetAt, type DragSource } from '../usePaneDrag';

/** A fake page: one pane slot at (100, 50, 400 × 200) for tab `t2`, the strip above it. */
function page(dir: 'ltr' | 'rtl' = 'ltr') {
  const slot = { dataset: { paneDrop: 't2' }, getBoundingClientRect: () => ({ left: 100, top: 50, width: 400, height: 200 }) };
  const inPane = { closest: (sel: string) => (sel === '[data-pane-drop]' ? slot : null) };
  const inStrip = { closest: (sel: string) => (sel === '[data-strip-drop]' ? {} : null) };
  vi.stubGlobal('document', {
    documentElement: { dir },
    elementFromPoint: (_x: number, y: number) => (y < 50 ? inStrip : inPane),
  });
  vi.stubGlobal('window', { innerWidth: 800, innerHeight: 600 });
}

const pane: DragSource = { kind: 'pane', tab: 't1', label: 'web' };
const strip: DragSource = { kind: 'tab', tab: 'x', label: 'db' };
const all = () => ({ edges: true, swap: true });

afterEach(() => vi.unstubAllGlobals());

describe('dragTargetAt', () => {
  it('an edge of a pane splits there, its middle swaps', () => {
    page();
    expect(dragTargetAt(110, 150, pane, all)).toMatchObject({ kind: 'pane', tab: 't2', zone: 'left', edge: 'left', box: { left: 100, width: 200 } });
    expect(dragTargetAt(300, 150, pane, all)).toMatchObject({ kind: 'pane', zone: 'swap', edge: 'swap' });
  });
  it('right to left: the left edge on screen is the tree’s right', () => {
    page('rtl');
    expect(dragTargetAt(110, 150, pane, all)).toMatchObject({ zone: 'left', edge: 'right' });
  });
  it('a pane header over the strip: its own tab; a strip tab there: nothing', () => {
    page();
    expect(dragTargetAt(300, 20, pane, all)).toEqual({ kind: 'strip' });
    expect(dragTargetAt(300, 20, strip, all)).toBeNull();
  });
  it('what the layout refuses shows no zone', () => {
    page();
    const swapOnly = () => ({ edges: false, swap: true });
    expect(dragTargetAt(110, 150, strip, swapOnly)).toBeNull();
    expect(dragTargetAt(300, 150, strip, swapOnly)).toMatchObject({ zone: 'swap' });
    expect(dragTargetAt(300, 150, { ...pane, tab: 't2' }, all)).toBeNull();
  });
  it('a strip tab past the window edge (by more than 24 px) is out, where the shell can tell', () => {
    page();
    const leave = () => true;
    expect(dragTargetAt(300, -30, strip, all, leave)).toEqual({ kind: 'out' });
    expect(dragTargetAt(830, 150, strip, all, leave)).toEqual({ kind: 'out' });
    // Just past the edge, or coming back in: not out.
    expect(dragTargetAt(810, 150, strip, all, leave)).toBeNull();
    expect(dragTargetAt(300, 150, strip, all, leave)).toMatchObject({ kind: 'pane' });
    // Panes never leave; without the shell's help (Wayland) nothing does.
    expect(dragTargetAt(300, -30, pane, all, leave)).not.toEqual({ kind: 'out' });
    expect(dragTargetAt(300, -30, strip, all, () => false)).not.toEqual({ kind: 'out' });
  });
  it('a split dragged by its strip tab goes only out', () => {
    page();
    const whole: DragSource = { ...strip, whole: true };
    expect(dragTargetAt(300, 150, whole, all, () => true)).toBeNull();
    expect(dragTargetAt(300, 700, whole, all, () => true)).toEqual({ kind: 'out' });
  });
});
