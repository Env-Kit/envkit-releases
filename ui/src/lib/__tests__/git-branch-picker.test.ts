import { describe, expect, it } from 'vitest';
import type { GitBranchInfo } from '@shared/ipc';
import {
  BRANCH_FETCH_THROTTLE_MS,
  branchLabel,
  defaultCleanupSelection,
  filterBranches,
  goneBranchRows,
  goneRemotes,
  shouldFetchOnOpen,
} from '../git-branch-picker';

const b = (ref: string, o: Partial<GitBranchInfo> = {}): GitBranchInfo => ({
  ref,
  name: ref,
  local: true,
  current: false,
  remote: null,
  upstream: null,
  upstreamGone: false,
  ahead: 0,
  behind: 0,
  worktreePath: null,
  committedAt: 0,
  ...o,
});

const list = [
  b('main', { current: true }),
  b('fix/login-form'),
  b('origin/feature/Login', { name: 'feature/Login', local: false, remote: 'origin' }),
  b('upstream/release', { name: 'release', local: false, remote: 'upstream' }),
];

describe('filterBranches', () => {
  it('splits local and remote-only, keeping order', () => {
    const g = filterBranches(list, '');
    expect(g.local.map((x) => x.ref)).toEqual(['main', 'fix/login-form']);
    expect(g.remote.map((x) => x.ref)).toEqual(['origin/feature/Login', 'upstream/release']);
  });

  it('matches case-insensitively on every word, including the remote name', () => {
    expect(filterBranches(list, 'LOGIN').local.map((x) => x.ref)).toEqual(['fix/login-form']);
    expect(filterBranches(list, 'login fix').remote).toEqual([]);
    expect(filterBranches(list, 'upstream').remote.map((x) => x.ref)).toEqual(['upstream/release']);
  });
});

describe('branchLabel', () => {
  it('names the remote only when there are several', () => {
    expect(branchLabel(list[2], 1)).toBe('feature/Login');
    expect(branchLabel(list[2], 2)).toBe('origin/feature/Login');
    expect(branchLabel(list[0], 2)).toBe('main');
  });
});

describe('shouldFetchOnOpen', () => {
  const now = 10 * BRANCH_FETCH_THROTTLE_MS;
  it('fetches when stale, never without a remote, and not right after an attempt', () => {
    expect(shouldFetchOnOpen({ remotes: 1, lastFetchedAt: null, lastAttemptAt: null, now })).toBe(true);
    expect(shouldFetchOnOpen({ remotes: 0, lastFetchedAt: null, lastAttemptAt: null, now })).toBe(false);
    expect(shouldFetchOnOpen({ remotes: 1, lastFetchedAt: now - 1000, lastAttemptAt: null, now })).toBe(false);
    expect(shouldFetchOnOpen({ remotes: 1, lastFetchedAt: null, lastAttemptAt: now - 1000, now })).toBe(false);
    expect(shouldFetchOnOpen({ remotes: 1, lastFetchedAt: now - BRANCH_FETCH_THROTTLE_MS, lastAttemptAt: null, now })).toBe(true);
  });
});

describe('gone-upstream cleanup rows', () => {
  const gone = (name: string, o: Partial<GitBranchInfo> = {}) =>
    b(name, { upstreamGone: true, remote: 'origin', upstream: `origin/${name}`, ...o });
  const branches = [
    gone('here', { current: true }),
    gone('merged'),
    gone('elsewhere', { worktreePath: '/p/wt' }),
    gone('fork-gone', { remote: 'upstream', upstream: 'upstream/fork-gone' }),
    b('live', { remote: 'origin', upstream: 'origin/live' }),
    b('local-gone', { upstreamGone: true, upstream: 'main' }), // tracked a LOCAL branch
    b('origin/x', { name: 'x', local: false, remote: 'origin' }),
  ];

  it('lists only local branches whose remote upstream is gone, marking protected ones', () => {
    const rows = goneBranchRows(branches);
    expect(rows.map((r) => [r.branch.name, r.protectedReason])).toEqual([
      ['here', 'current'],
      ['merged', null],
      ['elsewhere', 'worktree'],
      ['fork-gone', null],
    ]);
  });

  it('ticks everything except the current and worktree branches', () => {
    expect(defaultCleanupSelection(goneBranchRows(branches))).toEqual(['merged', 'fork-gone']);
  });

  it('names the remote(s) once each', () => {
    expect(goneRemotes(goneBranchRows(branches))).toBe('origin, upstream');
    expect(goneRemotes(goneBranchRows(branches.slice(0, 2)))).toBe('origin');
  });
});
