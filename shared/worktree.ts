/**
 * Worktree-as-subdomain naming, shared by the engine (git-ops) and the
 * renderer (the Git tab previews the URL before anything is created).
 */

/** Folder (inside the project) that holds EnvKit-created worktrees. */
export const WORKTREES_DIR = '.worktrees';

/**
 * A DNS-label-safe slug for a branch: `feature/Login_v2` → `feature-login-v2`.
 * Capped at 40 chars so `<slug>.<site>.test` stays a valid hostname.
 */
export function worktreeSlug(branch: string): string {
  const slug = branch
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40)
    .replace(/-+$/, '');
  if (!slug) throw new Error(`Can't make a site name from branch "${branch}"`);
  return slug;
}

/**
 * Which database a worktree site uses: the parent's (`shared`, the default and
 * the behaviour before APP-6), a copy of it (`clone`), or a new empty one.
 */
export const WORKTREE_DB_MODES = ['shared', 'clone', 'empty'] as const;
export type WorktreeDbMode = (typeof WORKTREE_DB_MODES)[number];

export function isWorktreeDbMode(v: unknown): v is WorktreeDbMode {
  return typeof v === 'string' && (WORKTREE_DB_MODES as readonly string[]).includes(v);
}

/**
 * A database EnvKit created for a worktree site, recorded on the site's
 * registry entry. Only a recorded database is ever dropped with the site.
 */
export interface WorktreeOwnDatabase {
  engine: 'mysql' | 'postgres';
  /** The server it lives on (main MySQL, an extra instance, or PostgreSQL). */
  port: number;
  name: string;
}

/** The subdomain a worktree of `parentHostname` is served on, or '' for an unusable branch. */
export function worktreeHostname(parentHostname: string, branch: string): string {
  try {
    return `${worktreeSlug(branch)}.${parentHostname}`;
  } catch {
    return '';
  }
}
