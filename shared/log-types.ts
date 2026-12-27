import type { LogFormat, ParsedEntry } from './log-parse';

/**
 * A continuity event in a followed log (#143), so the viewer can say what
 * happened instead of silently showing a seam. `file` is the base name.
 */
export type LogFollowEvent =
  /** A logical source moved to a newer file (e.g. the next daily log). */
  | { kind: 'switched'; file: string }
  /** The file was replaced (rename-over rotation); reading the new one from the top. */
  | { kind: 'rotated'; file: string }
  /** The file shrank in place (truncated/emptied); reading from the top. */
  | { kind: 'truncated'; file: string }
  /** The file disappeared; the follow resumes when it comes back. */
  | { kind: 'missing'; file: string }
  /** More was written than one catch-up read takes; `skippedBytes` were not shown. */
  | { kind: 'gap'; file: string; skippedBytes: number };

/** `readTail` result: the lines plus whether older history was cut off. */
export interface LogTail extends TailWindow {
  /** Base name of the file the lines came from (the resolved one for a logical source). */
  file: string;
}

export interface LogListEntry {
  id: string;
  label: string;
  path: string;
  kind: LogSource['kind'];
  /** null = the file doesn't exist yet (a site that never wrote a PHP error). */
  size: number | null;
  /** Logical source: follows the newest file of a daily-rotated channel. */
  logical?: boolean;
  /** Custom sources (#143): the site, the pattern that matched it and where it was declared. */
  site?: string;
  pattern?: string;
  origin?: 'site' | 'project';
  /** A custom glob's expansion hit a limit (more files may match). */
  truncated?: boolean;
  /** Last modified (epoch ms), when the file exists. */
  mtime?: number;
}

/** A window of a log parsed into entries (Logs viewer v2). */
export interface LogEntriesWindow {
  file: string;
  /** File size when it was read. */
  size: number;
  mtime: number | null;
  /** Byte range the entries cover; `start > 0` means older history isn't loaded. */
  start: number;
  end: number;
  format: LogFormat;
  entries: ParsedEntry[];
  /** Time spent parsing, ms (reading excluded). */
  parseMs: number;
}

/** A window of a log around a byte offset (a search hit), split into lines with their offsets. */
export interface LogRange {
  file: string;
  size: number;
  /** Byte offset of the first returned line. */
  start: number;
  /** Byte offset just past the last returned line. */
  end: number;
  lines: { offset: number; text: string }[];
}

export interface LogSource {
  id: string;
  label: string;
  path: string;
  kind:
    | 'apache'
    | 'nginx'
    | 'caddy'
    | 'frankenphp'
    | 'php'
    | 'mysql'
    | 'postgres'
    | 'redis'
    | 'memcached'
    | 'meilisearch'
    | 'minio'
    | 'mercure'
    | 'valkey'
    | 'typesense'
    | 'rustfs'
    | 'silo'
    | 'mongodb'
    | 'mailpit'
    | 'site'
    | 'laravel'
    | 'app'
    | 'dev'
    | 'custom';
  /**
   * Logical source (#143): which file it reads is decided at read time — the
   * newest file of a daily-rotated channel. `path` is the file it resolved to
   * when the list was built. Engine-side only; never serialized.
   */
  resolve?: () => string;
  /** Custom sources (#143): the site they belong to. */
  site?: string;
  /** Custom sources: the pattern that matched, and where it was declared. */
  pattern?: string;
  origin?: 'site' | 'project';
  /**
   * Custom glob sources: the folder a logical source's newest match may come
   * from (the site root). The allowlist accepts files under it — every match
   * was already checked to stay inside it by its real path.
   */
  scopeRoot?: string;
  /** Custom sources: a limit cut the pattern's expansion short. */
  truncated?: boolean;
}

export interface TailWindow {
  lines: string[];
  /**
   * Whether older content exists that isn't in `lines` (#143):
   * - 'none'  — `lines` starts at the top of the file;
   * - 'lines' — the requested line count was reached, older lines exist;
   * - 'bytes' — fewer lines than requested: the byte budget ran out first
   *             (very long records), the rest of the file wasn't read.
   */
  truncated: 'none' | 'lines' | 'bytes';
  /** File size in bytes (0 when the file doesn't exist). */
  size: number;
  /** Bytes the returned lines came from. */
  bytesRead: number;
}

export interface LogSearchHit {
  id: string;
  /** Byte offset of the entry's first line in the file. */
  offset: number;
  /** Bytes the entry spans (through its last line's newline). */
  length: number;
  /** 1-based line number of the entry's first line. */
  line: number;
  /** The entry's text (lines joined with \n), cut at `maxHitChars`. */
  text: string;
  /** The text was cut (a long entry or an over-long line). */
  clipped?: boolean;
}

export interface LogSearchFileSummary {
  id: string;
  size: number;
  scanned: number;
  error?: string;
}

export interface LogSearchResult {
  hits: LogSearchHit[];
  files: LogSearchFileSummary[];
  /** Stopped at maxResults — more matches may exist. */
  truncated: boolean;
  cancelled: boolean;
  scannedBytes: number;
  totalBytes: number;
}
