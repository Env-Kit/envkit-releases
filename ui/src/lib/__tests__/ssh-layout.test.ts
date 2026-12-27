import { describe, expect, it } from 'vitest';
import type { SshLayoutDoc, SshLayoutNode } from '@shared/ssh';
import {
  fitTree,
  MIN_PANE_H,
  MIN_PANE_W,
  MAX_PANES,
  canSplit,
  clampRatio,
  close,
  compact,
  emptyLayout,
  focusNeighbor,
  focusTab,
  groupsFor,
  mirrorSide,
  move,
  neighbor,
  normalize,
  panes,
  pathOf,
  prune,
  rects,
  removeTab,
  replacePane,
  replaceTab,
  resize,
  resizeBy,
  resizeGroup,
  resizeTab,
  setTitle,
  soloId,
  split,
  splitTab,
  swap,
  toggleZoom,
} from '../ssh-layout';

const P = (pane: string): SshLayoutNode => ({ pane });
const row = (a: SshLayoutNode, b: SshLayoutNode, ratio = 0.5): SshLayoutNode => ({ dir: 'row', ratio, a, b });
const col = (a: SshLayoutNode, b: SshLayoutNode, ratio = 0.5): SshLayoutNode => ({ dir: 'col', ratio, a, b });
// t1 | (t2 / t3)
const three = row(P('t1'), col(P('t2'), P('t3')));
// (t1 / t3) | (t2 / t4)
const four = row(col(P('t1'), P('t3')), col(P('t2'), P('t4')));

describe('ssh layout: one tree', () => {
  it('splits right and down, before or after, and refuses past the cap', () => {
    expect(split(P('t1'), 't1', 'row', 't2')).toEqual(row(P('t1'), P('t2')));
    expect(split(P('t1'), 't1', 'col', 't2', true)).toEqual(col(P('t2'), P('t1')));
    expect(split(row(P('t1'), P('t2')), 't2', 'col', 't3')).toEqual(three);
    expect(split(three, 't9', 'row', 't4')).toBeNull();
    expect(split(three, 't1', 'row', 't2')).toBeNull();
    let tree: SshLayoutNode = P('t0');
    for (let i = 1; i < MAX_PANES; i++) tree = split(tree, `t${i - 1}`, 'row', `t${i}`)!;
    expect(panes(tree)).toHaveLength(MAX_PANES);
    expect(split(tree, 't0', 'col', 'tx')).toBeNull();
  });

  it('closes a pane and collapses its split; nothing left is null', () => {
    expect(close(three, 't2')).toEqual(row(P('t1'), P('t3')));
    expect(close(three, 't1')).toEqual(col(P('t2'), P('t3')));
    expect(close(close(close(three, 't1')!, 't2')!, 't3')).toBeNull();
    expect(close(three, 'nope')).toBe(three);
    expect(prune(four, (t) => t === 't4')).toEqual(P('t4'));
  });

  it('swaps and moves panes', () => {
    expect(swap(three, 't1', 't3')).toEqual(row(P('t3'), col(P('t2'), P('t1'))));
    expect(swap(three, 't1', 't9')).toBe(three);
    // t1 dropped on t3's bottom edge: t2 over (t3 over t1).
    expect(move(three, 't1', 't3', 'down')).toEqual(col(P('t2'), col(P('t3'), P('t1'))));
    expect(move(three, 't3', 't1', 'left')).toEqual(row(row(P('t3'), P('t1')), P('t2')));
    expect(move(three, 't2', 't1', 'swap')).toEqual(row(P('t2'), col(P('t1'), P('t3'))));
    expect(move(three, 't1', 't1', 'up')).toBeNull();
    expect(move(P('t1'), 't1', 't2', 'up')).toBeNull();
  });

  it('resizes within 0.1–0.9 and normalizes foreign ratios', () => {
    expect(resize(three, [], 0.95)).toEqual(row(P('t1'), col(P('t2'), P('t3')), 0.9));
    expect(resize(three, ['b'], 0.02)).toEqual(row(P('t1'), col(P('t2'), P('t3'), 0.1)));
    expect(resize(three, ['a'], 0.3)).toBe(three);
    expect(clampRatio(Number.NaN)).toBe(0.5);
    expect(
      normalize({
        dir: 'diag' as never,
        ratio: Infinity,
        a: P('t1'),
        b: P('t2'),
      }),
    ).toEqual(row(P('t1'), P('t2')));
  });

  it('finds panes by geometry', () => {
    expect(pathOf(three, 't3')).toEqual(['b', 'b']);
    expect(rects(three).t3).toEqual({ x: 0.5, y: 0.5, w: 0.5, h: 0.5 });
    expect(neighbor(three, 't1', 'right')).toBe('t2'); // both touch; the top one wins the tie
    expect(neighbor(three, 't3', 'left')).toBe('t1');
    expect(neighbor(three, 't3', 'up')).toBe('t2');
    expect(neighbor(three, 't2', 'down')).toBe('t3');
    expect(neighbor(three, 't1', 'left')).toBeNull();
    expect(neighbor(four, 't3', 'right')).toBe('t4');
    expect(neighbor(four, 't4', 'up')).toBe('t2');
    // t1 | (t2 over t3), t2 only 30% high: t1's right neighbour is the one it shares most of its edge with.
    expect(neighbor(row(P('t1'), col(P('t2'), P('t3'), 0.3)), 't1', 'right')).toBe('t3');
  });

  it('moves the nearest divider on that axis with the keyboard', () => {
    expect(resizeBy(three, 't3', 'left')).toEqual(row(P('t1'), col(P('t2'), P('t3')), 0.45));
    expect(resizeBy(three, 't3', 'down')).toEqual(row(P('t1'), col(P('t2'), P('t3'), 0.55)));
    expect(resizeBy(three, 't1', 'up')).toBe(three);
    expect(resizeBy(three, 't9', 'up')).toBe(three);
  });

  it('mirrors left and right for right-to-left windows', () => {
    expect(mirrorSide('left', true)).toBe('right');
    expect(mirrorSide('right', true)).toBe('left');
    expect(mirrorSide('up', true)).toBe('up');
    expect(mirrorSide('left', false)).toBe('left');
  });
});

describe('ssh layout: groups in the doc', () => {
  const doc = (groups: SshLayoutDoc['groups'], extra: Partial<SshLayoutDoc> = {}): SshLayoutDoc => ({ ...emptyLayout(), rev: 4, groups, ...extra });

  it('makes a group of every tab in none, in strip order', () => {
    const d = doc([{ id: 'g1', tree: row(P('t3'), P('t1')), focus: 't1' }]);
    const g = groupsFor(d, ['t1', 't2', 't3', 't4']);
    expect(g.map((x) => x.id)).toEqual(['g1', soloId('t2'), soloId('t4')]);
    // A closed tab is pruned; a group of only closed tabs goes.
    expect(groupsFor(d, ['t3'])).toEqual([{ id: 'g1', tree: P('t3'), focus: 't3', zoom: null }]);
    expect(groupsFor(d, ['t9'])).toEqual([{ id: soloId('t9'), tree: P('t9'), focus: 't9' }]);
  });

  it('splits a lone tab into a group, then closes back to nothing stored', () => {
    const order = ['t1', 't2'];
    const d1 = splitTab(emptyLayout(), order, 't1', 'row', 't5')!;
    expect(d1.groups).toEqual([
      {
        id: soloId('t1'),
        tree: row(P('t1'), P('t5')),
        focus: 't5',
        zoom: null,
      },
    ]);
    expect(canSplit(d1, [...order, 't5'], 't5')).toBe(true);
    const d2 = removeTab(setTitle(d1, 't5', 'logs'), [...order, 't5'], 't5');
    expect(d2.groups).toEqual([]);
    expect(d2.titles).toEqual({});
  });

  it('focus, zoom and resize go through the group', () => {
    const order = ['t1', 't2', 't3'];
    const d = doc([{ id: 'g1', tree: three, focus: 't1' }]);
    expect(focusTab(d, order, 't3')!.groups[0].focus).toBe('t3');
    expect(focusTab(d, order, 't1')).toBeNull();
    const z = toggleZoom(d, order, 't2')!;
    expect(z.groups[0]).toMatchObject({ focus: 't2', zoom: 't2' });
    expect(toggleZoom(z, order, 't2')!.groups[0].zoom).toBeNull();
    expect(toggleZoom(doc([]), ['t1'], 't1')).toBeNull();
    // No neighbour moves while zoomed.
    expect(focusNeighbor(z, order, 't2', 'down')).toBeNull();
    expect(focusNeighbor(d, order, 't1', 'right')).toEqual({
      doc: expect.objectContaining({
        groups: [expect.objectContaining({ focus: 't2' })],
      }),
      tab: 't2',
    });
    expect(resizeGroup(d, 'g1', [], 0.7)!.groups[0].tree).toEqual(row(P('t1'), col(P('t2'), P('t3')), 0.7));
    expect(resizeGroup(d, 'nope', [], 0.7)).toBeNull();
    expect(resizeTab(d, order, 't1', 'right')!.groups[0].tree).toEqual(row(P('t1'), col(P('t2'), P('t3')), 0.55));
    expect(resizeTab(d, order, 't1', 'up')).toBeNull();
  });

  it('keeps one-pane groups only when a window holds them', () => {
    const d = doc(
      [
        { id: 'g1', tree: P('t1'), focus: 't1' },
        { id: 'g2', tree: P('t2'), focus: 't2' },
      ],
      { windows: { 'ssh-2': ['g2'] } },
    );
    expect(compact(d).groups.map((g) => g.id)).toEqual(['g2']);
  });

  it('opens another session in a pane’s place', () => {
    const order = ['t1', 't2', 't3'];
    const d = doc([{ id: 'g1', tree: three, focus: 't1', zoom: 't2' }], { titles: { t2: 'old' } });
    const r = replaceTab(d, order, 't2', 't9')!;
    expect(r.groups[0]).toMatchObject({ tree: row(P('t1'), col(P('t9'), P('t3'))), focus: 't9', zoom: 't9' });
    expect(r.titles).toEqual({});
    expect(replacePane(three, 't2', 't3')).toBe(three);
    expect(replacePane(three, 'nope', 't9')).toBe(three);
  });

  it('names tabs, and an empty name is the session name again', () => {
    expect(setTitle(emptyLayout(), 't1', '  api ').titles).toEqual({
      t1: 'api',
    });
    expect(setTitle({ ...emptyLayout(), titles: { t1: 'api' } }, 't1', ' ').titles).toEqual({});
  });
});

describe('a pane never gets too small to draw (1.0.12-test.4: a 40 px pane spilled into the next)', () => {
  const tree: SshLayoutNode = { dir: 'row', ratio: 0.5, a: { pane: 'a' }, b: { dir: 'row', ratio: 0.1, a: { pane: 'b' }, b: { pane: 'c' } } };
  const px = (t: SshLayoutNode, w: number, h: number) => {
    const r = rects(fitTree(t, w, h));
    return Object.fromEntries(Object.entries(r).map(([k, v]) => [k, { w: v.w * w, h: v.h * h }]));
  };
  it('moves a ratio just enough to keep the minimum width', () => {
    const r = px(tree, 800, 400);
    expect(r.b.w).toBeGreaterThanOrEqual(MIN_PANE_W - 0.001);
    expect(r.a.w).toBe(400);
    expect(r.c.w).toBeCloseTo(400 - MIN_PANE_W);
    // Room enough: the user's ratio stays.
    expect(px(tree, 4000, 400).b.w).toBeCloseTo(200);
  });
  it('clamps again when the window gets smaller', () => {
    const r = px(tree, 500, 400);
    for (const k of ['a', 'b', 'c']) expect(r[k].w, k).toBeGreaterThanOrEqual(MIN_PANE_W - 0.001);
  });
  it('shares a box too small for everyone by the minimums', () => {
    const r = px(tree, 300, 400);
    expect(r.a.w).toBeCloseTo(100);
    expect(r.b.w).toBeCloseTo(100);
  });
  it('keeps the minimum height of stacked panes', () => {
    const col: SshLayoutNode = { dir: 'col', ratio: 0.9, a: { pane: 'a' }, b: { pane: 'b' } };
    expect(px(col, 600, 400).b.h).toBeCloseTo(MIN_PANE_H);
    expect(fitTree({ pane: 'x' }, 10, 10)).toEqual({ pane: 'x' });
  });
});
