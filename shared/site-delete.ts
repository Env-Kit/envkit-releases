/** Shared shapes for "delete site completely" (#116) — engine + renderer + MCP. */
import type { WorktreeOwnDatabase } from './worktree';

export type SiteDeleteDbEngine = 'mysql' | 'postgres';

export interface SiteDeleteDatabase {
  engine: SiteDeleteDbEngine;
  name: string;
}

/** `in-use`: another site's files are in the folder (`rootUsedBy`). */
export type SiteRootBlocker = 'empty' | 'filesystem-root' | 'home' | 'system' | 'protected' | 'in-use';

export interface SiteDeletePlan {
  name: string;
  root: string;
  rootExists: boolean;
  /** Null when the folder may be deleted; otherwise why it is refused. */
  rootBlocker: SiteRootBlocker | null;
  /** The other site whose files are in the folder, with `rootBlocker: 'in-use'`. */
  rootUsedBy?: { name: string; root: string };
  databases: SiteDeleteDatabase[];
  /**
   * A worktree site (Branch as subdomain) with a database EnvKit created for
   * it: the only database dropped with the site, on the server recorded here.
   */
  ownDatabase?: WorktreeOwnDatabase;
  /**
   * A worktree site without its own database: its .env names the PARENT's
   * database, so nothing is dropped with it.
   */
  sharesParentDatabase?: boolean;
  /**
   * "Use my own MySQL": another MySQL holds EnvKit's MySQL port (this one), so the site's MySQL
   * database lives on the user's server and is kept on delete.
   */
  ownMysqlPort?: number;
}

/** The databases a delete would really drop: a MySQL one on the user's own server is kept. */
export function droppableDatabases(plan: Pick<SiteDeletePlan, 'databases' | 'ownMysqlPort'> | null | undefined): SiteDeleteDatabase[] {
  const all = plan?.databases ?? [];
  return plan?.ownMysqlPort ? all.filter((db) => db.engine !== 'mysql') : all;
}

/** Something a delete could not do, as a code with params (EnvKit's Rust engine). */
export type SiteDeleteProblem =
  /** Only the empty folder stayed, open in `programs` (none = not known); EnvKit removes it later. */
  | { code: 'emptyFolder'; params: { path: string; programs: string[] }; message: string }
  | { code: 'emptyFolderRefused' | 'filesKept'; params: { path: string }; message: string }
  /** Files stayed in the folder, open in `programs` (none = not known why). */
  | { code: 'filesHeld'; params: { path: string; programs: string[] }; message: string }
  /** Files are out of the folder but can't be deleted yet; EnvKit tries again by itself. */
  | { code: 'filesAside'; params: { name: string; path: string; programs: string[] }; message: string }
  /** Another site uses the folder by now. */
  | { code: 'folderUsed'; params: { path: string; site: string }; message: string }
  | { code: 'dbOtherPort'; params: { database: string; port: string }; message: string }
  /** It is on an extra MySQL version EnvKit runs (`server`: "MySQL 5.7.44"), not on the main server. */
  | { code: 'dbOtherVersion'; params: { database: string; server: string }; message: string }
  | { code: 'dbOwnMysql'; params: { database: string; port: number }; message: string }
  | { code: 'dbShared'; params: { database: string; site: string }; message: string }
  | { code: 'dbFailed'; params: { database: string; reason: string }; message: string };

export interface SiteDeleteResult {
  name: string;
  /** The folder, once it and its files are really gone. */
  deletedRoot: string | null;
  /** The files are out of the folder and still being deleted in the background. */
  deleting?: boolean;
  /** What `errors` says, for a sentence in the user's language. Absent from the classic app. */
  problems?: SiteDeleteProblem[];
  /** `snapshotId`: the copy that was kept. */
  droppedDatabases: (SiteDeleteDatabase & { snapshotId?: string | null })[];
  /** Non-fatal problems (a database that could not be dropped, files left behind). */
  errors: string[];
}
