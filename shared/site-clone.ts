/** Sites → Duplicate (envkit-core site_clone.rs, ops sites.clonePlan / sites.clone). */

export type SiteCloneKind = 'wordpress' | 'bedrock' | 'generic';

export interface SiteClonePlan {
  name: string;
  kind: SiteCloneKind;
  root: string;
  /** The name asked for, or the suggested `<name>-copy`. */
  newName: string;
  targetDir: string;
  targetRoot: string;
  oldUrl: string;
  newUrl: string;
  /** Bytes the copy takes (.git, .worktrees and WordPress's cache left out). */
  size: number;
  files: number;
  /** Of `size`, the uploads folder's: what "Skip uploads" saves. */
  uploadsSize: number;
  database: { engine: 'mysql' | 'postgres'; source: string; target: string } | null;
  /** A database the copy keeps sharing (named by DATABASE_URL or config.php). */
  databaseNote: string | null;
  /** WordPress: the old URL and folder are replaced in the copied database. */
  searchReplace: boolean;
  php: string | null;
  /** Empty when the copy can be made. */
  blockers: string[];
}

export interface SiteCloneRequest {
  name: string;
  newName: string;
  dbName?: string;
  targetDir?: string;
  skipUploads?: boolean;
}

export interface SiteCloneResult {
  name: string;
  url: string;
  root: string;
  database: { engine: 'mysql' | 'postgres'; name: string } | null;
  databaseNote: string | null;
  searchReplace: { tables: number; rows: number; cells: number; skipped: number; home: string | null } | null;
  /** Links in the site that could not be made again in the copy. */
  leftOut: string[];
}

export interface SiteCloneProgress {
  site: string;
  message: string;
  percent?: number;
}

export interface SiteCloneAPI {
  plan: (name: string, opts?: { newName?: string; dbName?: string; targetDir?: string }) => Promise<SiteClonePlan>;
  clone: (req: SiteCloneRequest) => Promise<SiteCloneResult>;
  onProgress: (cb: (p: SiteCloneProgress) => void) => () => void;
}
