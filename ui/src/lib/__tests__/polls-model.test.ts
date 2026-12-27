import { describe, expect, it } from 'vitest';
import type { PollItem } from '@shared/ipc';
import {
  applyVote,
  diffPolls,
  hasPollChanges,
  NARROW_WINDOW_PX,
  POLLS_COLLAPSED_KEY,
  POLLS_SEEN_KEY,
  readPollsCollapsed,
  readPollsSeen,
  snapshotOf,
  withPollSeen,
  writePollsSeen,
} from '../polls-model';

const poll = (id: string, up = 0, down = 0, myVote: -1 | 0 | 1 = 0): PollItem => ({
  id,
  title: `Poll ${id}`,
  body: null,
  createdAt: '2026-11-06T10:00:00.000Z',
  up,
  down,
  myVote,
});

const memStorage = (init: Record<string, string> = {}) => {
  const data = { ...init };
  return {
    data,
    getItem: (k: string) => (k in data ? data[k] : null),
    setItem: (k: string, v: string) => {
      data[k] = v;
    },
  };
};

describe('diffPolls', () => {
  it('first run: every poll is new', () => {
    expect(diffPolls({}, [poll('a'), poll('b')])).toEqual({ newIds: ['a', 'b'], changedIds: [] });
  });

  it('flags moved counts as changed and ignores unchanged and removed polls', () => {
    const seen = { a: { up: 1, down: 0 }, b: { up: 2, down: 2 }, gone: { up: 9, down: 9 } };
    const diff = diffPolls(seen, [poll('a', 1, 0), poll('b', 2, 3), poll('c')]);
    expect(diff).toEqual({ newIds: ['c'], changedIds: ['b'] });
    expect(hasPollChanges(diff)).toBe(true);
  });

  it('the user\'s own vote is not a change once recorded', () => {
    const before = poll('a', 1, 0);
    const voted = applyVote(before, 1);
    const seen = withPollSeen(snapshotOf([before]), voted);
    expect(hasPollChanges(diffPolls(seen, [voted]))).toBe(false);
  });
});

describe('snapshot storage', () => {
  it('round-trips and drops removed polls', () => {
    const s = memStorage();
    writePollsSeen(snapshotOf([poll('a', 3, 1)]), s);
    expect(readPollsSeen(s)).toEqual({ a: { up: 3, down: 1 } });
  });

  it('a corrupt or throwing storage reads as empty', () => {
    expect(readPollsSeen(memStorage({ [POLLS_SEEN_KEY]: '{not json' }))).toEqual({});
    expect(readPollsSeen(memStorage({ [POLLS_SEEN_KEY]: '{"a":{"up":"x"}}' }))).toEqual({});
    const throwing = { getItem: () => { throw new Error('denied'); } };
    expect(readPollsSeen(throwing)).toEqual({});
    expect(() => writePollsSeen({}, { setItem: () => { throw new Error('quota'); } })).not.toThrow();
  });
});

describe('readPollsCollapsed', () => {
  it('the stored choice wins', () => {
    expect(readPollsCollapsed(memStorage({ [POLLS_COLLAPSED_KEY]: '1' }), 2000)).toBe(true);
    expect(readPollsCollapsed(memStorage({ [POLLS_COLLAPSED_KEY]: '0' }), 600)).toBe(false);
  });

  it('no choice: open, unless the window is narrow', () => {
    expect(readPollsCollapsed(memStorage(), NARROW_WINDOW_PX)).toBe(false);
    expect(readPollsCollapsed(memStorage(), NARROW_WINDOW_PX - 1)).toBe(true);
  });
});

describe('applyVote', () => {
  it('votes, switches and clears', () => {
    const up = applyVote(poll('a', 2, 1), 1);
    expect(up).toMatchObject({ up: 3, down: 1, myVote: 1 });
    const switched = applyVote(up, -1);
    expect(switched).toMatchObject({ up: 2, down: 2, myVote: -1 });
    expect(applyVote(switched, -1)).toMatchObject({ up: 2, down: 1, myVote: 0 });
  });

  it('never goes below zero on stale counts', () => {
    expect(applyVote(poll('a', 0, 0, 1), 1)).toMatchObject({ up: 0, myVote: 0 });
  });
});
