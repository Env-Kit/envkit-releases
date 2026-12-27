export interface GitFile {
  path: string;
  index: string; // staged status char (' ' = none)
  worktree: string; // worktree status char (' ' = none)
  staged: boolean;
  kind: string; // modified | added | deleted | renamed | copied | untracked | conflict
}

export interface GitDetail {
  isRepo: boolean;
  branch: string;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  files: GitFile[];
  clean: boolean;
}

export interface GitCommit {
  hash: string;
  shortHash: string;
  subject: string;
  author: string;
  relDate: string;
}

/**
 * One row of the Git tab's branch picker: a local branch (with its upstream and
 * ahead/behind), or a remote-tracking branch nobody checked out locally yet.
 */
export interface GitBranchInfo {
  /** What to hand to checkout: the local name, or `<remote>/<branch>` for a remote-only branch. */
  ref: string;
  /** Branch name without the remote (`feature/login`). */
  name: string;
  /** True for refs/heads; false for a remote branch with no local branch tracking it. */
  local: boolean;
  /** Checked out in THIS worktree. */
  current: boolean;
  /** Remote it lives on (remote-only) or tracks (local); null for a local branch with no remote upstream. */
  remote: string | null;
  /** Short upstream name (`origin/main`), local branches only. */
  upstream: string | null;
  /** The upstream is configured but no longer exists on the remote (deleted + pruned). */
  upstreamGone: boolean;
  ahead: number;
  behind: number;
  /** Checked out in ANOTHER worktree (git refuses to check it out here). */
  worktreePath: string | null;
  /** Tip commit time (unix seconds), for recent-first ordering. */
  committedAt: number;
}

export interface GitBranchList {
  /** The current branch ('' when detached / unborn). */
  current: string;
  /** Local branch names (the shape older callers and MCP clients rely on). */
  all: string[];
  /** Local + remote-only branches, deduplicated, current first. */
  list: GitBranchInfo[];
  /** Configured remote names. */
  remotes: string[];
  /** When this worktree last fetched (FETCH_HEAD mtime, ms), or null when it never did. */
  lastFetchedAt: number | null;
}

export interface BranchDeleteResult {
  branch: string;
  deleted: boolean;
  /** `git branch -d` refused because the branch has commits that aren't merged. */
  unmerged: boolean;
  /** Commits on the branch that `base` doesn't have (best effort; null when not counted). */
  unmergedCount: number | null;
  /** What `unmergedCount` was counted against (`origin/main`, `main`, …). */
  base: string | null;
  /** git's output, or the refusal reason. */
  output: string;
}
