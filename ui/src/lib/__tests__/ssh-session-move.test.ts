// Servers → sessions: the order the list draws, and what a drop or Alt+Up/Down asks the server for
// (envkit-core ssh/store.rs move_sessions numbers the target group in that order).
import { describe, expect, it } from 'vitest';
import type { SshSession } from '@shared/ssh';
import { canReorder, compareSessions, dropPlan, groupSessions, keyboardMovePlan, shownIds } from '../ssh';

const sess = (p: Partial<SshSession>): SshSession => ({ id: p.name ?? 'x', name: 'x', host: 'h', port: 22, user: 'root', auth: 'envkit', favorite: false, followCwd: true, shellIntegration: true, hasPassword: false, hasPassphrase: false, aiAllowed: false, ...p });

const all = [
  sess({ id: 'a', name: 'alpha', group: 'Work' }),
  sess({ id: 'b', name: 'bravo', group: 'Work', favorite: true }),
  sess({ id: 'c', name: 'charlie', group: 'Work' }),
  sess({ id: 'd', name: 'delta', group: 'Home' }),
  sess({ id: 'e', name: 'echo' }),
];
const groups = groupSessions(all, { kind: 'all' }, '');
const ids = (g: string | null) => groups.find((x) => x.group === g)?.sessions.map((s) => s.id);

describe('session order', () => {
  it('keeps the old order until a group is dragged: favourites first, then by name', () => {
    expect(ids('Work')).toEqual(['b', 'a', 'c']);
    expect(groups.map((g) => g.group)).toEqual(['Home', 'Work', null]);
  });

  it('puts placed sessions first by their place, then the rest as before', () => {
    const placed = [sess({ id: 'a', name: 'alpha', order: 1 }), sess({ id: 'c', name: 'charlie', order: 0 }), sess({ id: 'z', name: 'aaa', favorite: true }), sess({ id: 'b', name: 'bravo' })];
    expect([...placed].sort(compareSessions).map((s) => s.id)).toEqual(['c', 'a', 'z', 'b']);
    expect(shownIds([...placed.map((s) => ({ ...s, group: 'Work' })), sess({ id: 'x', group: 'Home' })], 'Work')).toEqual(['c', 'a', 'z', 'b']);
  });

  it('drags only where whole groups are shown', () => {
    expect(canReorder({ kind: 'all' }, '')).toBe(true);
    expect(canReorder({ kind: 'group', group: 'Work' }, '  ')).toBe(true);
    expect(canReorder({ kind: 'all' }, 'prod')).toBe(false);
    expect(canReorder({ kind: 'favorites' }, '')).toBe(false);
    expect(canReorder({ kind: 'env', env: 'production' }, '')).toBe(false);
  });
});

describe('drop plan', () => {
  it('a row: before it on its upper half, before the next one on its lower half', () => {
    expect(dropPlan(groups, ['c'], { kind: 'row', id: 'b', after: false })).toEqual({ group: 'Work', beforeId: 'b' });
    expect(dropPlan(groups, ['b'], { kind: 'row', id: 'a', after: true })).toEqual({ group: 'Work', beforeId: 'c' });
    expect(dropPlan(groups, ['b'], { kind: 'row', id: 'c', after: true })).toEqual({ group: 'Work', beforeId: null });
  });

  it('a row in another group moves it there', () => {
    expect(dropPlan(groups, ['e'], { kind: 'row', id: 'd', after: false })).toEqual({ group: 'Home', beforeId: 'd' });
    expect(dropPlan(groups, ['a'], { kind: 'row', id: 'e', after: true })).toEqual({ group: null, beforeId: null });
  });

  it('a group (list header or the Groups rail): the end of it, Ungrouped too', () => {
    expect(dropPlan(groups, ['a'], { kind: 'group', group: 'Home' })).toEqual({ group: 'Home', beforeId: null });
    expect(dropPlan(groups, ['d'], { kind: 'group', group: null })).toEqual({ group: null, beforeId: null });
  });

  it('nothing when it would land where it is', () => {
    expect(dropPlan(groups, ['a'], { kind: 'row', id: 'a', after: false })).toBeNull();
    expect(dropPlan(groups, ['a'], { kind: 'row', id: 'c', after: false })).toBeNull();
    expect(dropPlan(groups, ['a'], { kind: 'row', id: 'b', after: true })).toBeNull();
    expect(dropPlan(groups, ['c'], { kind: 'group', group: 'Work' })).toBeNull();
    expect(dropPlan(groups, [], { kind: 'group', group: 'Work' })).toBeNull();
    expect(dropPlan(groups, ['a'], { kind: 'row', id: 'gone', after: false })).toBeNull();
  });
});

describe('keyboard moves (Alt+Up / Alt+Down)', () => {
  it('one place up or down within the group', () => {
    expect(keyboardMovePlan(groups, 'a', 'up')).toEqual({ group: 'Work', beforeId: 'b' });
    expect(keyboardMovePlan(groups, 'b', 'down')).toEqual({ group: 'Work', beforeId: 'c' });
    expect(keyboardMovePlan(groups, 'a', 'down')).toEqual({ group: 'Work', beforeId: null });
  });

  it('nothing at the edge of a group (it never jumps to another)', () => {
    expect(keyboardMovePlan(groups, 'b', 'up')).toBeNull();
    expect(keyboardMovePlan(groups, 'c', 'down')).toBeNull();
    expect(keyboardMovePlan(groups, 'e', 'up')).toBeNull();
    expect(keyboardMovePlan(groups, 'gone', 'up')).toBeNull();
  });
});
