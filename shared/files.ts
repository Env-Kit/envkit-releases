/**
 * Files (the Rust app's two-pane file manager, envkit-core vfs/ops.rs). Types of window.envkit.files
 * as the Tauri bridge exposes it (desktop/bridge/envkit-bridge.js); the Electron build has none.
 * Every op answers only on the window's own envkitd connection, like ssh.*.
 */
import type { SftpEntry, SftpListing, SshTabState } from './ssh';

/** `local`, `ssh:<session id>` for a saved SSH session opened in Files, or `ftp:<id>` / `s3:<id>` for a storage connection. */
export type FilesConnId = string;

export const LOCAL_CONN: FilesConnId = 'local';

/** An open server connection (no terminal), its state as a tab's (host-key question, password). */
export interface FilesConnView {
  conn: FilesConnId;
  /** The SSH session's id; a storage connection's own conn id (`ftp:<id>`). */
  sessionId: string;
  /** Storage connections only. */
  kind?: StorageKind;
  name: string;
  host: string;
  port: number;
  user: string;
  state: SshTabState;
  via: string[];
  home: string | null;
}

export type StorageKind = 'ftp' | 's3';
/** FTPS explicit (AUTH TLS, port 21), implicit (TLS from the start, port 990), or plain FTP. */
export type FtpTls = 'explicit' | 'implicit' | 'none';

/** A saved storage connection (Files → Storage); the password is only in the system keyring. */
export interface StorageConn {
  id: string;
  /** `ftp:<id>` / `s3:<id>`. */
  conn: FilesConnId;
  name: string;
  kind: StorageKind;
  host: string;
  /** 0: the default. */
  port: number;
  /** FTP user (empty: anonymous) or the S3 access key id. */
  user: string;
  /** The folder it opens in (FTP), or `bucket[/prefix]` (S3). */
  root: string;
  tls: FtpTls;
  passive: boolean;
  preset?: string;
  region?: string;
  pathStyle?: boolean;
  insecureHttp?: boolean;
  hasSecret: boolean;
}

/** What Commander shows on the right: a saved SSH session or a storage connection. */
export interface FilesSource {
  /** The tab / bookmark key: the session id, or the storage conn id. */
  key: string;
  conn: FilesConnId;
  name: string;
  /** user@host:port, shown under the name. */
  sub: string;
  ssh: boolean;
  icon: 'server' | 'network' | 'box';
  /** Plain FTP: nothing is encrypted. */
  insecure?: boolean;
  /** A connection "Browse buckets" made: EnvKit's own MinIO / SILO, which can be started from Files. */
  localService?: 'minio' | 'silo';
}

export type FilesEntry = SftpEntry;
export type FilesListing = SftpListing;

export interface FilesRoots {
  home: string;
  roots: { name: string; path: string }[];
  sep: string;
}

export type XferState = 'queued' | 'running' | 'paused' | 'done' | 'failed' | 'canceled' | 'skipped';

export interface XferJob {
  id: string;
  tag: string;
  name: string;
  src: { conn: FilesConnId; path: string };
  dst: { conn: FilesConnId; path: string };
  size: number;
  done: number;
  state: XferState;
  error: string | null;
  errorCode: string | null;
  attempts: number;
  /** Bytes per second. */
  speed: number;
}

/** What to do when a file exists at the destination. */
export type XferPolicy = 'ask' | 'overwrite' | 'skip' | 'rename' | 'ifNewer';

export interface XferConflict {
  name: string;
  src: string;
  dst: string;
  srcSize: number;
  srcMtime: number | null;
  dstSize: number | null;
  dstMtime: number | null;
}

export interface XferCopyRequest {
  from: FilesConnId;
  paths: string[];
  to: FilesConnId;
  dir: string;
  policy?: XferPolicy;
  /** A policy per destination path (wins over `policy`). */
  perItem?: Record<string, XferPolicy>;
  move?: boolean;
}

export interface XferCopyResult {
  ids: string[];
  /** Existing names at the destination (policy `ask`): nothing started. */
  conflicts?: XferConflict[];
  files?: number;
  skipped?: number;
  links?: number;
  /** A move on one side (a rename). */
  moved?: number;
  failed?: { path: string; error: string }[];
}

/** A Files tab as it moves between windows: the server and where its two panes were. */
export interface FilesTabRef {
  sessionId: string;
  path: string | null;
  localPath: string | null;
}

/** Files windows (desktop files_win.rs): a tab dragged out of the strip, or moved by its menu. */
export interface FilesWindowAPI {
  /** This window's label: `main`, or `files-<n>`. */
  label: () => string;
  /** Opens a Files window with `tab` in it (under the pointer at `at`, screen pixels from dropAt); its label. */
  open: (theme: 'light' | 'dark', at: { x: number; y: number } | null, tab: FilesTabRef) => Promise<string>;
  /** A tab dragged out was let go: the other Files window under the pointer (brought to the front), or none and the pointer's screen spot. null: unknown (Wayland). */
  dropAt: () => Promise<{ window: string | null; x: number; y: number } | null>;
  /** Hands a tab to window `to` (`main` or `files-<n>`), which opens it. */
  sendTab: (to: string, tab: FilesTabRef) => Promise<void>;
  /** Closes this Files window (its last tab went). */
  close: () => Promise<void>;
  /** A tab sent to this window. */
  onTabArrived: (cb: (tab: FilesTabRef) => void) => () => void;
}

/** Where a search by name runs: a Files connection (`local` too), or a Servers tab. */
export type FilesSearchWhere = { conn: FilesConnId } | { tab: string };

export interface FilesSearchHit {
  name: string;
  path: string;
  /** The path below the folder searched. */
  rel: string;
  kind: 'dir' | 'file' | 'link';
  /** A folder, or a link to one. */
  targetDir: boolean;
}

/** `complete`: every folder was looked at; `results`, `folders` and `time` are limits. */
export type FilesSearchEnd = 'complete' | 'results' | 'folders' | 'time' | 'canceled' | 'failed';

export interface FilesSearchResults {
  hits: FilesSearchHit[];
  /** Folders looked at so far, and those that could not be read. */
  folders: number;
  unreadable: number;
  /** null: still searching, or more results to fetch. */
  end: FilesSearchEnd | null;
  error: string | null;
}

export interface FilesAPI {
  /** Files windows; absent in a shell without them. */
  window?: FilesWindowAPI;
  prefs: () => Promise<{ concurrency: number; max: number }>;
  setPrefs: (p: { concurrency: number }) => Promise<{ concurrency: number }>;
  conns: () => Promise<FilesConnView[]>;
  connect: (sessionId: string, secrets?: { password?: string; passphrase?: string; save?: boolean; hop?: number }) => Promise<{ conn: FilesConnId }>;
  answerHostKey: (conn: FilesConnId, trust: boolean, replace?: boolean) => Promise<{ ok: boolean }>;
  disconnect: (conn: FilesConnId) => Promise<{ ok: boolean }>;
  /** Resolves when the queue or a connection changed after `since` (or after ~25 s). */
  watch: (since: number) => Promise<{ seq: number }>;
  roots: () => Promise<FilesRoots>;
  list: (conn: FilesConnId, path?: string | null) => Promise<FilesListing>;
  /** Search by name in every folder below `path`. It ends by itself when nobody asks for its results for a while. */
  search: (where: FilesSearchWhere, path: string, query: string) => Promise<{ id: string }>;
  /** The results from the `after`th on; waits up to 2 s for new ones. */
  searchResults: (id: string, after: number) => Promise<FilesSearchResults>;
  searchCancel: (id: string) => Promise<{ ok: boolean }>;
  mkdir: (conn: FilesConnId, dir: string, name: string) => Promise<{ path: string }>;
  rename: (conn: FilesConnId, from: string, to: string) => Promise<{ path: string }>;
  remove: (conn: FilesConnId, paths: string[], opts?: { permanent?: boolean; typed?: string }) => Promise<{ removed: number; failed: { path: string; error: string }[] }>;
  jobs: () => Promise<XferJob[]>;
  copy: (r: XferCopyRequest) => Promise<XferCopyResult>;
  pause: (id: string) => Promise<{ ok: boolean }>;
  resume: (id: string) => Promise<{ ok: boolean }>;
  retry: (id: string) => Promise<{ ok: boolean }>;
  cancel: (id: string) => Promise<{ ok: boolean }>;
  pauseAll: () => Promise<{ count: number }>;
  resumeAll: () => Promise<{ count: number }>;
  clear: () => Promise<{ ok: boolean }>;
  storage: {
    list: () => Promise<{ connections: StorageConn[] }>;
    /** A new connection (empty id) or a change; password: a new one to keep; forgetPassword: drop the kept one. */
    save: (conn: Partial<StorageConn> & { name: string; kind: StorageKind; host: string }, opts?: { password?: string; forgetPassword?: boolean }) => Promise<StorageConn>;
    remove: (id: string) => Promise<{ ok: boolean }>;
    duplicate: (id: string) => Promise<StorageConn>;
    /** A connection to EnvKit's own MinIO or SILO (made once, then kept up to date). */
    local: (service: 'minio' | 'silo') => Promise<StorageConn>;
  };
  /** Opens a file of this machine in its default app (a folder in the file manager); reveal: shows it there. */
  open: (path: string, reveal?: boolean) => Promise<{ ok: boolean }>;
}
