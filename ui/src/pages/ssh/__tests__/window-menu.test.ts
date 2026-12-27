import { describe, expect, it } from 'vitest';
import type { SshLayoutDoc, SshLayoutNode, SshTabView } from '@shared/ssh';
import { closePlan, moveTargets, windowNumber } from '../window-menu';
import { dropWindow, emptyLayout, groupsFor, groupsInWindow, MAIN_WINDOW, panes, placeGroup, pruneWindows, windowOf } from '@/lib/ssh-layout';
import { hasUnsavedFile, setUnsavedFile } from '@/lib/ssh-unsaved';

const P = (pane: string): SshLayoutNode => ({ pane });
const live = (...l: string[]) => new Set(l);
const ids = (gs: { tree: SshLayoutNode }[]) => gs.map((g) => panes(g.tree));

describe('moving a strip tab to a window', () => {
  it('main: a new window and every open one', () => {
    expect(moveTargets(MAIN_WINDOW, ['ssh-3', 'ssh-2'], 4)).toEqual([{ to: 'new' }, { to: 'window', label: 'ssh-2', n: 2 }, { to: 'window', label: 'ssh-3', n: 3 }]);
    expect(moveTargets(MAIN_WINDOW, [], 1)).toEqual([{ to: 'new' }]);
  });
  it('a torn-off window: the others, and back to main; no new window for its only tab', () => {
    expect(moveTargets('ssh-2', ['ssh-2', 'ssh-3'], 1)).toEqual([{ to: 'window', label: 'ssh-3', n: 3 }, { to: 'main' }]);
    expect(moveTargets('ssh-2', ['ssh-2'], 2)).toEqual([{ to: 'new' }, { to: 'main' }]);
    expect(windowNumber('ssh-12')).toBe(12);
    expect(windowNumber('main')).toBe(1);
  });
});

describe('closing a torn-off window', () => {
  const v = (tab: string, phase: SshTabView['state']['phase']) => ({ tab, state: { phase } }) as Pick<SshTabView, 'tab' | 'state'>;
  it('asks when a session is connected (or on its way)', () => {
    expect(closePlan([v('a', 'connected'), v('b', 'closed')])).toEqual({ ask: true, connected: ['a'], all: ['a', 'b'] });
    expect(closePlan([v('a', 'hostKey')]).ask).toBe(true);
  });
  it('closes at once with only dead tabs, and they go with it', () => {
    expect(closePlan([v('a', 'failed'), v('b', 'closed')])).toEqual({ ask: false, connected: [], all: ['a', 'b'] });
  });
});

describe('a tab with an unsaved file stays', () => {
  it('is refused while the editor (or its draft) has changes', () => {
    setUnsavedFile('t1', '/etc/hosts', true);
    expect(hasUnsavedFile(['t2', 't1'])).toBe(true);
    expect(hasUnsavedFile(['t2'])).toBe(false);
    setUnsavedFile('t1', '/etc/hosts', false);
    expect(hasUnsavedFile(['t1'])).toBe(false);
  });
});

describe('window placement', () => {
  const order = ['a', 'b', 'c'];
  it('a lone tab moves to a window and back', () => {
    const d = placeGroup(emptyLayout(), order, 'b', 'ssh-2')!;
    expect(d.windows).toEqual({ 'ssh-2': ['gb'] });
    const gs = groupsFor(d, order);
    expect(ids(groupsInWindow(d, gs, 'ssh-2', live('ssh-2')))).toEqual([['b']]);
    expect(ids(groupsInWindow(d, gs, MAIN_WINDOW, live('ssh-2')))).toEqual([['a'], ['c']]);
    expect(windowOf(d, gs, 'b', live('ssh-2'))).toBe('ssh-2');
    const back = placeGroup(d, order, 'b', MAIN_WINDOW)!;
    expect(back).toMatchObject({ windows: {}, groups: [] });
    expect(placeGroup(back, order, 'b', MAIN_WINDOW)).toBeNull();
  });
  it('a split group moves whole, to another window', () => {
    const doc: SshLayoutDoc = { ...emptyLayout(), groups: [{ id: 'G', tree: { dir: 'row', ratio: 0.5, a: P('a'), b: P('c') }, focus: 'a' }], windows: { 'ssh-2': ['G'] } };
    const d = placeGroup(doc, order, 'c', 'ssh-3')!;
    expect(d.windows).toEqual({ 'ssh-3': ['G'] });
  });
  it('a window that is not open shows nothing in main’s place; main takes its groups', () => {
    const d = placeGroup(emptyLayout(), order, 'b', 'ssh-2')!;
    const gs = groupsFor(d, order);
    expect(ids(groupsInWindow(d, gs, MAIN_WINDOW, live()))).toEqual([['a'], ['b'], ['c']]);
    expect(pruneWindows(d, [])).toMatchObject({ windows: {}, groups: [] });
    expect(pruneWindows(d, ['ssh-2'])).toBeNull();
    expect(dropWindow(d, 'ssh-2')).toMatchObject({ windows: {} });
    expect(dropWindow(d, 'ssh-9')).toBeNull();
  });
});
