// Tear-off windows in the layout doc: which window shows which group, moving a group between
// windows, and closed windows giving their groups back to main.
import { describe, expect, it } from 'vitest';
import type { SshLayoutDoc } from '@shared/ssh';
import { MAIN_WINDOW, dropWindow, emptyLayout, groupsFor, groupsInWindow, placeGroup, pruneWindows, soloId, windowOf } from '../ssh-layout';

const order = ['t1', 't2', 't3'];
const pair: SshLayoutDoc = {
  ...emptyLayout(),
  groups: [{ id: 'g1', tree: { dir: 'row', ratio: 0.5, a: { pane: 't1' }, b: { pane: 't2' } }, focus: 't1' }],
};
const ids = (doc: SshLayoutDoc, label: string, live: string[]) =>
  groupsInWindow(doc, groupsFor(doc, order), label, new Set(live)).map((g) => g.id);

describe('ssh layout: windows', () => {
  it('a lone tab moves to a window: its group is written into the doc and leaves main', () => {
    const d = placeGroup(pair, order, 't3', 'ssh-2')!;
    expect(d.windows).toEqual({ 'ssh-2': [soloId('t3')] });
    expect(d.groups.map((g) => g.id)).toEqual(['g1', soloId('t3')]);
    expect(ids(d, 'ssh-2', ['ssh-2'])).toEqual([soloId('t3')]);
    expect(ids(d, MAIN_WINDOW, ['ssh-2'])).toEqual(['g1']);
    expect(windowOf(d, groupsFor(d, order), 't3', new Set(['ssh-2']))).toBe('ssh-2');
    // Placing it where it is already changes nothing.
    expect(placeGroup(d, order, 't3', 'ssh-2')).toBeNull();
    expect(placeGroup(pair, order, 't1', MAIN_WINDOW)).toBeNull();
  });

  it('a split moves as a whole, and back to main drops the window entry and the lone group', () => {
    const d = placeGroup(pair, order, 't2', 'ssh-2')!;
    expect(d.windows).toEqual({ 'ssh-2': ['g1'] });
    const moved = placeGroup(d, order, 't3', 'ssh-2')!;
    expect(moved.windows).toEqual({ 'ssh-2': ['g1', soloId('t3')] });
    const back = placeGroup(moved, order, 't3', MAIN_WINDOW)!;
    expect(back.windows).toEqual({ 'ssh-2': ['g1'] });
    expect(back.groups.map((g) => g.id)).toEqual(['g1']);
    // Another window takes it from the first.
    const other = placeGroup(moved, order, 't1', 'ssh-3')!;
    expect(other.windows).toEqual({ 'ssh-2': [soloId('t3')], 'ssh-3': ['g1'] });
  });

  it('a window that is not open shows nothing in main; pruning and dropping give groups back', () => {
    const d = placeGroup(placeGroup(pair, order, 't3', 'ssh-2')!, order, 't1', 'ssh-3')!;
    // ssh-3 crashed: main shows its group, windowOf says main.
    expect(ids(d, MAIN_WINDOW, ['ssh-2'])).toEqual(['g1']);
    expect(windowOf(d, groupsFor(d, order), 't1', new Set(['ssh-2']))).toBe(MAIN_WINDOW);
    const pruned = pruneWindows(d, ['ssh-2'])!;
    expect(pruned.windows).toEqual({ 'ssh-2': [soloId('t3')] });
    expect(pruneWindows(pruned, ['ssh-2'])).toBeNull();
    const dropped = dropWindow(pruned, 'ssh-2')!;
    expect(dropped.windows).toEqual({});
    expect(dropped.groups.map((g) => g.id)).toEqual(['g1']);
    expect(dropWindow(dropped, 'ssh-2')).toBeNull();
  });
});

describe('ssh layout: a window strip keeps the order tabs arrived in', () => {
  it('a tab moved into a window goes after the tabs already there, even one opened earlier', () => {
    // t3 went to the window first, then t1 (opened before t3) joins it: t1 is last, not first.
    const lone = { ...emptyLayout() };
    const first = placeGroup(lone, order, 't3', 'ssh-2')!;
    const second = placeGroup(first, order, 't1', 'ssh-2')!;
    expect(second.windows['ssh-2']).toEqual([soloId('t3'), soloId('t1')]);
    expect(ids(second, 'ssh-2', ['ssh-2'])).toEqual([soloId('t3'), soloId('t1')]);
  });
});
