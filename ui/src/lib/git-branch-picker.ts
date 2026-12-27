import type { GitBranchInfo } from '@shared/ipc';

/** Show the search field once the list is long enough to need it. */
export const BRANCH_SEARCH_MIN = 8;
/** The picker refetches on open at most this often (the tab already fetched when it opened). */
export const BRANCH_FETCH_THROTTLE_MS = 2 * 60_000;

export interface BranchGroups {
  local: GitBranchInfo[];
  remote: GitBranchInfo[];
}

/**
 * Filter by a case-insensitive substring of the branch name or its remote ref,
 * keeping the engine's order (current first, then most recent). Several words
 * must all match (`login fix` finds `fix/login-form`).
 */
export function filterBranches(list: GitBranchInfo[], query: string): BranchGroups {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const hit = (b: GitBranchInfo) => {
    const hay = `${b.ref} ${b.name}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  };
  const shown = words.length ? list.filter(hit) : list;
  return { local: shown.filter((b) => b.local), remote: shown.filter((b) => !b.local) };
}

/** A remote-only branch's label: `origin/x` when there are several remotes, else just `x`. */
export function branchLabel(b: GitBranchInfo, remoteCount: number): string {
  return !b.local && remoteCount > 1 ? b.ref : b.name;
}

/** Whether opening the picker should fetch first (throttled; never without a remote). */
export function shouldFetchOnOpen(opts: {
  remotes: number;
  lastFetchedAt: number | null;
  lastAttemptAt: number | null;
  now: number;
}): boolean {
  if (opts.remotes === 0) return false;
  const last = Math.max(opts.lastFetchedAt ?? 0, opts.lastAttemptAt ?? 0);
  return opts.now - last >= BRANCH_FETCH_THROTTLE_MS;
}

/** A row of the "Clean up" dialog: a local branch whose remote upstream was deleted. */
export interface GoneBranchRow {
  branch: GitBranchInfo;
  /** Never deletable from here: the current branch, or one open in another worktree. */
  protectedReason: 'current' | 'worktree' | null;
}

/**
 * Local branches whose remote upstream is gone (the engine's rule, mirrored for
 * the picker's count). Protected ones are listed so the user sees why they stay.
 */
export function goneBranchRows(list: GitBranchInfo[]): GoneBranchRow[] {
  return list
    .filter((b) => b.local && b.upstreamGone && !!b.remote && !!b.upstream)
    .map((b) => ({
      branch: b,
      protectedReason: b.current ? ('current' as const) : b.worktreePath ? ('worktree' as const) : null,
    }));
}

/** Checked by default: every gone branch that isn't protected. */
export function defaultCleanupSelection(rows: GoneBranchRow[]): string[] {
  return rows.filter((r) => !r.protectedReason).map((r) => r.branch.name);
}

/** The remote(s) the branches were deleted on, for "N branches were deleted on origin". */
export function goneRemotes(rows: GoneBranchRow[]): string {
  return [...new Set(rows.map((r) => r.branch.remote).filter(Boolean))].join(', ');
}
