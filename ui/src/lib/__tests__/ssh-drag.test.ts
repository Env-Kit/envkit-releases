import { describe, expect, it } from 'vitest';
import type { SshLayoutDoc, SshLayoutNode } from '@shared/ssh';
import { screenZone, treeEdge, zoneBox, isDrag } from '../ssh-drag';
import { MAX_PANES, canDropTab, detachTab, dropTab, emptyLayout, groupsFor, panes, swapNext } from '../ssh-layout';

const P = (pane: string): SshLayoutNode => ({ pane });
const row = (a: SshLayoutNode, b: SshLayoutNode): SshLayoutNode => ({ dir: 'row', ratio: 0.5, a, b });
const col = (a: SshLayoutNode, b: SshLayoutNode): SshLayoutNode => ({ dir: 'col', ratio: 0.5, a, b });
const doc = (tree: SshLayoutNode, focus = panes(tree)[0], extra: Partial<SshLayoutDoc> = {}): SshLayoutDoc => ({ ...emptyLayout(), groups: [{ id: 'G', tree, focus }], ...extra });
const R = { left: 100, top: 50, width: 400, height: 200 };

describe('screenZone', () => {
  it('the middle swaps, the rest goes to the nearest edge', () => {
    expect(screenZone(R, 300, 150)).toBe('swap');
    expect(screenZone(R, 110, 150)).toBe('left');
    expect(screenZone(R, 490, 150)).toBe('right');
    expect(screenZone(R, 300, 55)).toBe('up');
    expect(screenZone(R, 300, 245)).toBe('down');
    // Near a corner: the nearer edge (relative to the pane's size).
    expect(screenZone(R, 105, 60)).toBe('left');
    expect(screenZone(R, 160, 52)).toBe('up');
  });
  it('outside the pane or an empty box: nothing', () => {
    expect(screenZone(R, 99, 150)).toBeNull();
    expect(screenZone(R, 300, 251)).toBeNull();
    expect(screenZone({ ...R, width: 0 }, 100, 60)).toBeNull();
  });
});

describe('treeEdge / zoneBox', () => {
  it('right to left swaps left and right only', () => {
    expect(treeEdge('left', true)).toBe('right');
    expect(treeEdge('right', true)).toBe('left');
    expect(treeEdge('up', true)).toBe('up');
    expect(treeEdge('swap', true)).toBe('swap');
    expect(treeEdge('left', false)).toBe('left');
  });
  it('the preview is the half the new pane takes', () => {
    expect(zoneBox(R, 'left')).toEqual({ left: 100, top: 50, width: 200, height: 200 });
    expect(zoneBox(R, 'right')).toEqual({ left: 300, top: 50, width: 200, height: 200 });
    expect(zoneBox(R, 'up')).toEqual({ left: 100, top: 50, width: 400, height: 100 });
    expect(zoneBox(R, 'down')).toEqual({ left: 100, top: 150, width: 400, height: 100 });
    expect(zoneBox(R, 'swap')).toEqual(R);
  });
  it('a drag starts after 5 px', () => {
    expect(isDrag({ x: 0, y: 0 }, { x: 3, y: 3 })).toBe(false);
    expect(isDrag({ x: 0, y: 0 }, { x: 4, y: 3 })).toBe(true);
  });
});

describe('dropTab', () => {
  it('a pane of the same group moves to the edge of another one', () => {
    const d = doc(row(P('a'), col(P('b'), P('c'))));
    const next = dropTab(d, ['a', 'b', 'c'], 'a', 'c', 'down')!;
    expect(next.groups[0].tree).toEqual(col(P('b'), col(P('c'), P('a'))));
    expect(next.groups[0].focus).toBe('a');
  });
  it('the middle swaps two panes of a group', () => {
    const d = doc(row(P('a'), P('b')));
    expect(dropTab(d, ['a', 'b'], 'a', 'b', 'swap')!.groups[0].tree).toEqual(row(P('b'), P('a')));
  });
  it('a strip tab of its own joins the group, its solo group goes', () => {
    const d = doc(row(P('a'), P('b')));
    const next = dropTab(d, ['a', 'b', 'x'], 'x', 'b', 'left')!;
    expect(next.groups).toHaveLength(1);
    expect(next.groups[0].tree).toEqual(row(P('a'), row(P('x'), P('b'))));
    expect(groupsFor(next, ['a', 'b', 'x'])).toHaveLength(1);
  });
  it('a strip tab joins a lone tab: the two become a split', () => {
    const next = dropTab(emptyLayout(), ['a', 'x'], 'x', 'a', 'right')!;
    expect(groupsFor(next, ['a', 'x']).map((g) => g.tree)).toEqual([row(P('a'), P('x'))]);
  });
  it('a swap across groups: the dragged tab takes the pane, the other gets its own strip tab', () => {
    const d = doc(row(P('a'), P('b')));
    const next = dropTab(d, ['a', 'b', 'x'], 'x', 'b', 'swap')!;
    const gs = groupsFor(next, ['a', 'b', 'x']);
    expect(gs[0].tree).toEqual(row(P('a'), P('x')));
    expect(gs.map((g) => panes(g.tree))).toContainEqual(['b']);
  });
  it('a placed one-pane group (held by a window) leaves the windows map too', () => {
    const d: SshLayoutDoc = { ...emptyLayout(), groups: [{ id: 'gx', tree: P('x'), focus: 'x' }], windows: { 'ssh-1': ['gx'] } };
    const next = dropTab(d, ['a', 'x'], 'x', 'a', 'right')!;
    expect(next.windows).toEqual({});
  });
  it('refuses: itself, a split group from the strip, a full group', () => {
    const d = doc(row(P('a'), P('b')));
    expect(dropTab(d, ['a', 'b'], 'a', 'a', 'left')).toBeNull();
    const two: SshLayoutDoc = { ...emptyLayout(), groups: [{ id: 'G', tree: row(P('a'), P('b')), focus: 'a' }, { id: 'H', tree: row(P('c'), P('d')), focus: 'c' }] };
    expect(canDropTab(two, ['a', 'b', 'c', 'd'], 'c', 'a')).toEqual({ edges: false, swap: false });
    let tree: SshLayoutNode = P('p0');
    for (let i = 1; i < MAX_PANES; i++) tree = row(tree, P(`p${i}`));
    const full = doc(tree);
    const order = [...panes(tree), 'x'];
    expect(canDropTab(full, order, 'x', 'p0')).toEqual({ edges: false, swap: true });
    expect(dropTab(full, order, 'x', 'p0', 'left')).toBeNull();
    expect(dropTab(full, order, 'x', 'p0', 'swap')).not.toBeNull();
  });
});

describe('detachTab / swapNext', () => {
  it('a pane leaves its split for a strip tab of its own, keeping its name', () => {
    const d = doc(row(P('a'), col(P('b'), P('c'))), 'b', { titles: { b: 'logs' } });
    const next = detachTab(d, ['a', 'b', 'c'], 'b')!;
    expect(next.groups[0].tree).toEqual(row(P('a'), P('c')));
    expect(next.titles.b).toBe('logs');
    expect(groupsFor(next, ['a', 'b', 'c']).map((g) => panes(g.tree))).toEqual([['a', 'c'], ['b']]);
  });
  it('a lone tab stays as it is', () => {
    expect(detachTab(emptyLayout(), ['a'], 'a')).toBeNull();
  });
  it('swapNext trades with the next pane, wrapping', () => {
    const d = doc(row(P('a'), col(P('b'), P('c'))));
    expect(swapNext(d, ['a', 'b', 'c'], 'c')!.groups[0].tree).toEqual(row(P('c'), col(P('b'), P('a'))));
    expect(swapNext(emptyLayout(), ['a'], 'a')).toBeNull();
  });
});
