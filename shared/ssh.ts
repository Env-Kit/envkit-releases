/**
 * Servers → SSH (the Rust app's SSH client, envkit-core ssh/). Types of window.envkit.ssh as the
 * Tauri bridge exposes it (desktop/bridge/envkit-bridge.js); the Electron build has none.
 */

export type SshAuthKind = 'envkit' | 'keyFile' | 'password' | 'agent';

export interface SshSession {
  id: string;
  name: string;
  host: string;
  port: number;
  user: string;
  auth: SshAuthKind;
  keyPath?: string;
  group?: string;
  color?: string;
  favorite: boolean;
  startupDir?: string;
  followCwd: boolean;
  shellIntegration: boolean;
  /** The server status row may sample this server (default on; older envkitd: absent). */
  serverStats?: boolean;
  hasPassword: boolean;
  hasPassphrase: boolean;
  /** Unix seconds. */
  lastConnected?: number;
  /** `servers` (brought over from the old Servers page) or `ssh-config` (imported). */
  origin?: string;
  /** "Let AI tools use this server": MCP's ssh_* tools may reach it (envkit-core ssh/ai.rs). */
  aiAllowed: boolean;
  /** Its environment tag (Servers → session → Environment): a built-in id or a custom tag's id. */
  env?: string;
  /** Connect through this other saved session first (a jump host, `ssh -J`). */
  jumpId?: string;
  /** The jump host session is gone (ssh.sessions; connecting fails until another is picked). */
  jumpMissing?: boolean;
  /** The sessions connecting through this one, by name (ssh.sessions). */
  usedAsJumpBy?: string[];
  /** Its place in its group once sessions there were dragged (lower first); none: after the placed ones, favourites first, by name. */
  order?: number;
  /** Its port forwards (Servers → session → Port forwarding; older envkitd: absent). */
  tunnels?: SshTunnel[];
}

/** local = ssh -L (listen here, go to target from the server), remote = ssh -R (the server
 * listens, comes back to target here), dynamic = ssh -D (a SOCKS proxy here). */
export type SshTunnelKind = 'local' | 'remote' | 'dynamic';

/** A saved port forward (envkit-core ssh/tunnels.rs); no secret in it. */
export interface SshTunnel {
  id: string;
  kind: SshTunnelKind;
  name?: string;
  /** Where it listens: this computer for local/dynamic, the server for remote. 127.0.0.1 by default. */
  bindHost: string;
  bindPort: number;
  /** Where its connections go (not for dynamic). */
  targetHost?: string;
  targetPort?: number;
}

export type SshTunnelInput = Omit<SshTunnel, 'id' | 'bindHost'> & { id?: string; bindHost?: string };

/** A running tunnel (ssh.tunnels). */
export interface SshTunnelRun {
  sessionId: string;
  tunnelId: string;
  /** waiting = for its server's sign-in. */
  phase: 'waiting' | 'starting' | 'listening' | 'failed';
  error: string | null;
  /** Why the last connection through it failed (it keeps listening). */
  lastError: string | null;
  clients: number;
  served: number;
}

export interface SshTunnelsState {
  runs: SshTunnelRun[];
  /** Each session's tunnel connection (its sign-in: host key, password, failure). */
  conns: { sessionId: string; state: SshTabState }[];
}

/** The built-in environment tags (names from i18n, colors from the theme). */
export type SshBuiltinEnv = 'local' | 'testing' | 'dev' | 'staging' | 'production';

/** An environment tag as stored (custom ones; envkit-core ssh/store.rs). */
export interface SshEnvTagInput {
  id?: string;
  name: string;
  /** A color token or `#rrggbb`. */
  color: string;
  /** Its tabs are marked as dangerous and a snippet asks before it runs there. */
  warn: boolean;
}

/** An environment tag as the window shows it (built-ins resolved, lib/ssh-env.ts). */
export interface SshEnvTag {
  id: string;
  name: string;
  color: string;
  warn: boolean;
  builtin: boolean;
}

/** AI tools over MCP on the servers (Settings: EnvKit → AI; per server in the session editor). */
export interface SshAiSettings {
  /** "Let AI tools use SSH servers". */
  enabled: boolean;
  /** EnvKit → AI "Allow AI apps to control EnvKit" (MCP); the SSH switch needs it too. */
  mcpEnabled: boolean;
}

/** One AI tool call on a server (Servers → SSH → ⋯ → AI activity). */
export interface SshAiActivityEntry {
  at: string;
  tool: 'ssh_list_servers' | 'ssh_run' | 'ssh_read_file' | 'ssh_write_file' | 'ssh_list_dir';
  /** A session id, or `<source>:<id>` for a ready server. */
  server: string | null;
  name: string | null;
  /** The command (and its folder) or the path. */
  detail: string;
  ok: boolean;
  durationMs: number;
  exitCode?: number | null;
  timedOut?: boolean;
  /** A refusal or failure. */
  code?: string;
  error?: string;
}

/** The window's notice when an AI tool ran a command or wrote a file (rate-limited per server). */
export interface SshAiNotice {
  server: string;
  name: string | null;
  tool: string;
  detail: string;
}

/** What the session editor sends (secrets go separately, never in here). */
export type SshSessionInput = Partial<Omit<SshSession, 'hasPassword' | 'hasPassphrase' | 'lastConnected' | 'origin' | 'jumpMissing' | 'usedAsJumpBy'>> & { host: string };

export interface SshSessionsList {
  sessions: SshSession[];
  groups: string[];
  /** Custom environment tags (older envkitd: missing). */
  envs?: Required<SshEnvTagInput>[];
}

export type SshPhase = 'connecting' | 'hostKey' | 'authenticating' | 'connected' | 'closed' | 'failed';

export interface SshHostKeyAsk {
  kind: string;
  fingerprint: string;
  changed?: boolean;
  /** The fingerprints trusted before (a changed key). */
  old?: string[];
  removeHint?: string | null;
}

export interface SshTabState {
  phase: SshPhase;
  reason?: string;
  /** failed: hostKey | badPassword | needPassword | needPassphrase | auth | unreachable | key | tunnel | jumpMissing | jumpLoop | jumpDepth | failed */
  code?: string;
  /** Through jump hosts: the hop this state is about (0 = the outermost jump host), its name and how many hops there are. */
  hop?: number;
  hopName?: string;
  hopCount?: number;
  /** hostKey on a jump chain: the address of the hop asked about. */
  host?: string;
  port?: number;
  retry?: boolean;
  hostKey?: SshHostKeyAsk | null;
  exit?: number | null;
}

export interface SshTabView {
  tab: string;
  sessionId: string | null;
  name: string;
  host: string;
  port: number;
  user: string;
  auth: SshAuthKind;
  follow: boolean;
  integration: boolean;
  state: SshTabState;
  cwd: string | null;
  hostKey: { kind: string; fingerprint: string } | null;
  cols: number;
  rows: number;
  home: string | null;
  /** The jump hosts it connects through, outermost first (older envkitd: missing). */
  via?: string[];
}

export interface SshTransfer {
  id: string;
  tab: string;
  direction: 'up' | 'down';
  name: string;
  remote: string;
  local: string;
  size: number;
  done: number;
  state: 'queued' | 'running' | 'paused' | 'done' | 'failed' | 'canceled' | 'skipped';
  error: string | null;
  /** The error's kind (NETWORK, DENIED, …; older envkitd: missing): NETWORK is worded by the window. */
  errorCode?: string | null;
  /** Bytes per second. */
  speed: number;
  /** Automatic retries after a dropped connection so far. */
  attempts?: number;
}

/** What the attach stream's event channel carries. */
export type SshStreamEvent =
  | { type: 'tab'; tab: SshTabView }
  | { type: 'state'; state: SshTabState }
  | { type: 'cwd'; path: string }
  | { type: 'transfer'; transfer: SshTransfer }
  | { type: 'detached' };

export interface SftpEntry {
  name: string;
  kind: 'dir' | 'file' | 'link';
  size: number;
  mtime: number | null;
  perm: number | null;
  owner?: string | null;
  group?: string | null;
  uid?: number | null;
  gid?: number | null;
  target?: string;
  targetDir?: boolean;
}

export interface SftpListing {
  path: string;
  entries: SftpEntry[];
  truncated: boolean;
  home: string | null;
}

export interface SftpStat {
  path: string;
  size: number;
  mtime: number | null;
  perm: number | null;
}

export interface SftpFile extends SftpStat {
  text?: string;
  /** image reads: the bytes, base64. */
  b64?: string;
  binary?: boolean;
  tooLarge?: boolean;
}

export interface SftpCaps {
  chmod: boolean;
  owners: boolean;
  copy: boolean;
  downloadTo: boolean;
  /** sftp.readRange (the viewer's media, PDF, font and hex views). */
  readRange?: boolean;
  /** sftp.archive / sftp.extract. */
  archive?: boolean;
}

/** A part of a file's bytes (sftp.readRange). */
export interface SftpRange extends SftpStat {
  offset: number;
  b64: string;
  eof: boolean;
}

export interface SftpArchive {
  kind: 'zip' | 'tar' | 'gzip';
  entries: { name: string; size: number | null; dir: boolean }[];
  truncated: boolean;
}

/** The Permissions dialog's change: `mode` for the picked items; with `recursive`, `fileMode` / `dirMode` for what is inside the picked folders; owner/group as numeric ids. */
export interface SftpPermChange {
  mode?: number;
  recursive?: boolean;
  fileMode?: number;
  dirMode?: number;
  uid?: number;
  gid?: number;
}

export interface SftpBatchResult {
  changed: number;
  skipped: number;
  failed: { path: string; error: string }[];
  failedCount: number;
  truncated: boolean;
}

export interface SftpOwners {
  uid: number | null;
  root: boolean;
  users: { name: string; id: number }[];
  groups: { name: string; id: number }[];
}

/** Where a snippet is offered: every tab, one session group's tabs, or one session's tabs. */
export type SshSnippetScope = { kind: 'global' } | { kind: 'group'; group: string } | { kind: 'session'; sessionId: string };

/** A saved command snippet (envkit-core ssh/snippets.rs, `<data>/ssh/snippets.json`). The body's
 * `{{name}}` / `{{name:default}}` variables are filled in by the window (lib/ssh-snippets.ts). */
export interface SshSnippet {
  id: string;
  name: string;
  body: string;
  description?: string;
  scope: SshSnippetScope;
  /** Press Enter after inserting. */
  run: boolean;
  /** Unix seconds of the last save. */
  updated: number;
}

export type SshSnippetInput = Omit<SshSnippet, 'id' | 'updated'> & { id?: string };

/** Which of the newer ssh.* ops this envkitd answers. */
export interface SshCaps {
  snippets: boolean;
  /** Custom environment tags (ssh.saveEnv / ssh.deleteEnv). */
  envs?: boolean;
  /** Drag-and-drop and Move to group (ssh.moveSessions). */
  move?: boolean;
  /** The server status row (ssh.stats, ssh.prefs, ssh.setPrefs). */
  stats?: boolean;
  /** Split panes: the tab layout kept in envkitd (ssh.layout, ssh.setLayout). */
  layout?: boolean;
  /** Port forwards (ssh.tunnels, ssh.saveTunnel, ssh.startTunnel, …). */
  tunnels?: boolean;
  /** Torn-off windows (Move to new window): the shell can open `ssh-*` windows. */
  windows?: boolean;
}

/** The torn-off windows (`ssh-2`, …) and the one that just closed. */
export interface SshWindowsEvent {
  windows: string[];
  closed?: string | null;
}

/** Servers windows: the main window and the torn-off ones. */
/** Where a tab dragged out of a window was let go (SshWindowAPI.dropAt). */
export interface SshDropAt {
  window: string | null;
  x: number;
  y: number;
}

export interface SshWindowAPI {
  /** This window's label: `main`, or `ssh-<n>` in a torn-off window. */
  label: () => string;
  /** The torn-off windows open now. */
  list: () => Promise<string[]>;
  /**
   * Opens a torn-off window (the size of this one, a little offset); its label. `at`: a tab was
   * dragged out and let go there (screen pixels from dropAt): the window opens under the pointer.
   */
  open: (theme: 'light' | 'dark', at?: { x: number; y: number }) => Promise<string>;
  /**
   * A tab dragged out of this window was let go: the EnvKit window under the pointer (`main` or a
   * torn-off one, brought to the front), or none and the pointer's screen spot. null where the
   * pointer's screen position is unknown (Wayland): there a tab moves through its menu only.
   */
  dropAt: () => Promise<SshDropAt | null>;
  /** A torn-off window's answer to its close: a dialog is up (`asking`), or close it now. */
  close: (mode: 'asking' | 'close') => Promise<void>;
  /** Torn-off windows opened or closed (every window hears it). */
  onWindows: (cb: (ev: SshWindowsEvent) => void) => () => void;
  /** In a torn-off window: the user closes it (the page answers with close()). */
  onCloseRequested: (cb: () => void) => () => void;
}

/** A split tree: one tab, or two sides (row = side by side, col = above each other) sharing the space by `ratio` (a's part). */
export type SshLayoutNode = { pane: string } | { dir: 'row' | 'col'; ratio: number; a: SshLayoutNode; b: SshLayoutNode };

/** Tabs shown together in one strip tab. */
export interface SshLayoutGroup {
  id: string;
  tree: SshLayoutNode;
  /** The pane whose files panel, editor and status rows show, and that gets the keys. */
  focus: string;
  /** One pane filling the group (the others stay connected). */
  zoom?: string | null;
}

/** ssh.layout: how the open tabs are arranged, the same for every window. A tab in no group is a group of its own. */
export interface SshLayoutDoc {
  rev: number;
  groups: SshLayoutGroup[];
  /** A torn-off window's label → its groups (main shows every other group). */
  windows: Record<string, string[]>;
  /** Names the user gave tabs. */
  titles: Record<string, string>;
}

/** The section's switches (ssh.prefs), shared by every window. */
export interface SshPrefs {
  /** The server status row under each terminal (each session can turn it off for itself). */
  serverStats: boolean;
}

/** Why a tab shows no server status row: another OS, no extra channel allowed, three failed samples, switched off. */
export type SshStatsOffReason = 'notLinux' | 'noExec' | 'failed' | 'off';

export interface SshDiskStat {
  mount: string;
  usedPct: number;
  usedKb: number;
  sizeKb: number;
}

/**
 * The server status row's numbers (ssh.stats). Memory in bytes, network in bytes per second. Null until known: CPU and
 * network need two samples, disks come every 10th sample (null when df timed out on this connection).
 */
export type SshServerStats =
  | { supported: false; reason: SshStatsOffReason; os?: string }
  /** A sample is already running and none came back yet. */
  | { supported: true; pending: true }
  | {
      supported: true;
      pending?: undefined;
      os: string | null;
      host: string | null;
      user: string | null;
      /** Busy %, one decimal. */
      cpu: number | null;
      /** The last 60 CPU values, oldest first. */
      cpuHistory: number[];
      load1: number | null;
      mem: { used: number; total: number } | null;
      swap: { used: number; total: number } | null;
      net: { rx: number; tx: number } | null;
      uptimeS: number | null;
      disks: SshDiskStat[] | null;
      /** Unix ms. */
      at: number;
    };

/** A server that isn't a saved session. */
export interface SshQuickTarget {
  host: string;
  port?: number;
  user?: string;
  auth?: SshAuthKind;
  keyPath?: string;
  name?: string;
}

export interface SshConnectInput {
  sessionId?: string;
  quick?: SshQuickTarget;
  password?: string;
  passphrase?: string;
  save?: boolean;
  /** Which hop of a jump chain the password/passphrase is for (0 = the outermost jump host); none: the server. */
  hop?: number;
  cols?: number;
  rows?: number;
}

export interface SshAttachment {
  /** Resolves once the stream is attached (the scrollback follows as data). */
  ready: Promise<void>;
  detach: () => void;
}

export interface SshExportOptions {
  /** 10 characters or more; the file is encrypted with it (argon2id + XChaCha20-Poly1305). */
  passphrase?: string;
  includeSecrets?: boolean;
  includeKeys?: boolean;
}

/** What an import does with a session already here (same host, port and user). */
export type SshImportConflict = 'skip' | 'replace' | 'copy';

export interface SshImportResult {
  added: number;
  skipped: number;
  replaced?: number;
  canceled?: boolean;
  path?: string;
  needsChoice?: boolean;
  conflicts?: number;
  secretsSaved?: number;
  secretsNotSaved?: number;
  snippetsAdded?: number;
  snippetsSkipped?: number;
  jumpsLinked?: number;
  jumpsDropped?: number;
}

export interface SshAPI {
  sessions: () => Promise<SshSessionsList>;
  saveSession: (session: SshSessionInput, secrets?: { password?: string | null; passphrase?: string | null }) => Promise<SshSession>;
  deleteSession: (id: string) => Promise<{ removed: boolean }>;
  importConfig: () => Promise<{ added: number; skipped: number; jumpsLinked?: number; unsupportedProxy?: number }>;
  /** Save dialog, then the file: plain JSON without a passphrase; with one, encrypted (.ekx) and, when asked, with the saved passwords/passphrases and the private key files (withoutSecret: sessions whose secret couldn't be read). */
  exportSessions: (opts?: SshExportOptions) => Promise<{ ok: boolean; path?: string; encrypted?: boolean; withoutSecret?: number }>;
  /**
   * Adds the sessions (and snippets, counted when the file has them) of a file exportSessions wrote. Without `path` the Open
   * dialog picks it (canceled: nothing picked); the result (and a thrown error) carries the path for the next call. An
   * encrypted file without a passphrase throws code NEEDS_PASSPHRASE, a wrong one BAD_PASSPHRASE. Without onConflict and with
   * sessions already here nothing is added: needsChoice + conflicts.
   */
  importSessions: (opts?: { path?: string; passphrase?: string; onConflict?: SshImportConflict }) => Promise<SshImportResult>;
  connect: (input: SshConnectInput) => Promise<{ tab: string }>;
  reconnect: (tab: string, secrets?: { password?: string; passphrase?: string; save?: boolean; hop?: number }) => Promise<{ ok: boolean }>;
  tabs: () => Promise<SshTabView[]>;
  close: (tab: string) => Promise<{ closed: boolean }>;
  answerHostKey: (tab: string, trust: boolean, replace?: boolean) => Promise<{ ok: boolean }>;
  ping: (tab: string) => Promise<{ ms: number | null }>;
  cd: (tab: string, path: string) => Promise<{ ok: boolean }>;
  attach: (tab: string, onData: (bytes: Uint8Array) => void, onEvent: (ev: SshStreamEvent) => void) => SshAttachment;
  input: (tab: string, data: string) => void;
  resize: (tab: string, cols: number, rows: number) => void;
  ack: (tab: string, bytes: number) => void;
  pickKeyFile: () => Promise<string | null>;
  /** EnvKit's own key, the line for a server's authorized_keys (made the first time). None on an older envkitd. */
  publicKey?: () => Promise<{ publicKey: string }>;
  aiSettings: () => Promise<SshAiSettings>;
  setAiAccess: (enabled: boolean) => Promise<SshAiSettings>;
  /** Newest first; one server's with its id (a session id or `<source>:<id>`). */
  aiActivity: (server?: string, limit?: number) => Promise<{ entries: SshAiActivityEntry[] }>;
  onAiActivity: (cb: (n: SshAiNotice) => void) => () => void;
  /** Which of the newer ops this envkitd answers (older builds: none). */
  caps?: () => SshCaps;
  /** Whether caps() has the op list yet (a window opened later asks for it at startup). */
  capsKnown?: () => boolean;
  /** Resolves once the op list is in, or could not be read, or after a few seconds. */
  capsReady?: () => Promise<void>;
  /** The op list arrived or changed. */
  onCaps?: (cb: () => void) => () => void;
  /** The saved sessions (or their groups, environment tags, snippets) changed, in any window. */
  onSessions?: (cb: () => void) => () => void;
  snippets?: () => Promise<{ snippets: SshSnippet[] }>;
  saveSnippet?: (snippet: SshSnippetInput) => Promise<SshSnippet>;
  deleteSnippet?: (id: string) => Promise<{ removed: boolean }>;
  saveEnv?: (env: SshEnvTagInput) => Promise<Required<SshEnvTagInput>>;
  deleteEnv?: (id: string) => Promise<{ removed: boolean }>;
  /** Moves sessions into `group` (null: ungrouped) just before `beforeId` there (at the end without it); `shown` = the group's ids as the list draws them. */
  moveSessions?: (ids: string[], group: string | null, opts?: { beforeId?: string | null; shown?: string[] }) => Promise<{ moved: number }>;
  /** The server status row's numbers for a connected tab (ask every few seconds while it is visible). */
  stats?: (tab: string) => Promise<SshServerStats>;
  prefs?: () => Promise<SshPrefs>;
  setPrefs?: (prefs: Partial<SshPrefs>) => Promise<SshPrefs>;
  /** The tab layout (split panes, tab names); kept in envkitd while it runs. */
  layout?: () => Promise<SshLayoutDoc>;
  /** Stores a changed layout made on `doc.rev`; rejects with code CONFLICT when another window changed it first. */
  setLayout?: (doc: SshLayoutDoc) => Promise<SshLayoutDoc>;
  /** The layout changed (any window, or a closed tab pruned from it). */
  onLayout?: (cb: (doc: SshLayoutDoc) => void) => () => void;
  /** Torn-off windows (the Tauri shell only). */
  window?: SshWindowAPI;
  /** Port forwards (an envkitd with ssh.tunnels). */
  tunnels?: () => Promise<SshTunnelsState>;
  /** allowNonLoopback: the user confirmed listening on 0.0.0.0 / :: (refused without it). */
  saveTunnel?: (sessionId: string, tunnel: SshTunnelInput, opts?: { allowNonLoopback?: boolean }) => Promise<SshTunnel>;
  deleteTunnel?: (sessionId: string, tunnelId: string) => Promise<{ removed: boolean }>;
  startTunnel?: (sessionId: string, tunnelId: string, secrets?: { password?: string; passphrase?: string; save?: boolean; hop?: number }) => Promise<{ ok: boolean }>;
  stopTunnel?: (sessionId: string, tunnelId: string) => Promise<{ ok: boolean }>;
  tunnelHostKey?: (sessionId: string, trust: boolean, replace?: boolean) => Promise<{ ok: boolean }>;
  sftp: {
    list: (tab: string, path?: string) => Promise<SftpListing>;
    mkdir: (tab: string, dir: string, name: string) => Promise<{ path: string }>;
    rename: (tab: string, from: string, to: string) => Promise<{ path: string }>;
    remove: (tab: string, path: string, typed?: string) => Promise<{ removed: number }>;
    /** Local paths from a drop (dialog.pathForFile) or pickUpload. */
    upload: (tab: string, paths: string[], dir: string, overwrite?: boolean) => Promise<{ conflicts: string[]; ids: string[] }>;
    pickUpload: () => Promise<string[]>;
    /** Asks where to save (the OS Save dialog), then downloads; null when cancelled. */
    download: (tab: string, path: string, name: string) => Promise<{ ids: string[] } | null>;
    /** A file for the editor: text up to 5 MB, or (image) base64 bytes up to 15 MB. */
    read: (tab: string, path: string, image?: boolean) => Promise<SftpFile>;
    /** Saves over the file (temp + rename, permissions kept). Rejects with code CONFLICT when the
     * file changed since {mtime, size} unless force. */
    write: (tab: string, path: string, text: string, opts?: { mtime?: number | null; size?: number; isNew?: boolean; force?: boolean }) => Promise<SftpStat>;
    newFile: (tab: string, dir: string, name: string) => Promise<{ path: string }>;
    duplicate: (tab: string, path: string) => Promise<{ path: string }>;
    /** Which of the newer ops this envkitd answers (older builds: none). */
    caps?: () => SftpCaps;
    chmod?: (tab: string, paths: string[], change: SftpPermChange) => Promise<SftpBatchResult>;
    owners?: (tab: string) => Promise<SftpOwners>;
    /** Copies into `dir` on the same server (an existing name gets `name copy`). */
    copy?: (tab: string, paths: string[], dir: string) => Promise<SftpBatchResult & { paths: string[] }>;
    /** Asks for a local folder once, then downloads each path (files and folders) into it; null when cancelled. */
    downloadTo?: (tab: string, paths: string[]) => Promise<{ ids: string[]; failed: { path: string; error: string }[]; dir: string } | null>;
    /** Bytes from offset (at most 4 MB per call), base64. */
    readRange?: (tab: string, path: string, offset: number, length: number) => Promise<SftpRange>;
    /** An archive's entries, listed on the server (read-only). */
    archive?: (tab: string, path: string) => Promise<SftpArchive>;
    /** Extracts an archive into its own folder on the server, never over an existing file. */
    extract?: (tab: string, path: string) => Promise<{ dir: string; ok: boolean; output: string }>;
    transfers: () => Promise<SshTransfer[]>;
    cancel: (id: string) => Promise<{ ok: boolean }>;
    /** Pauses a queued or running transfer; its partial file stays. */
    pause?: (id: string) => Promise<{ ok: boolean }>;
    /** Continues a paused transfer where it stopped. */
    resume?: (id: string) => Promise<{ ok: boolean }>;
    /** Tries a failed or cancelled transfer again (continuing a partial file where it can). */
    retry?: (id: string) => Promise<{ ok: boolean }>;
    clearTransfers: () => Promise<{ ok: boolean }>;
  };
}
