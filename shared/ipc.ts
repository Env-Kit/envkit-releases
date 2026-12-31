import type { LanAccessBlocker } from './lan-access';
import type { SupporterVerifyResult } from './supporter';
import type { SshAPI } from './ssh';
import type { SiteCloneAPI } from './site-clone';
import type { SecretsAPI } from './secrets';
import type { FilesAPI } from './files';
/**
 * Shared IPC contract for the renderer <-> main API bridge.
 *
 * `src/main/preload.ts` exposes `window[BRAND.windowApi]`. Keep this file free
 * of Electron imports so both Node and the browser can reference it.
 */

// Type-only import (erased at compile) — keeps the renderer free of engine code.
import type { DbEngine, DatabasesOverview, DbEngineDetails } from './databases-types';
import type { DbUserPatch, DbUsersChange, DbUsersOverview, NewDbUser } from './db-user-types';
import type { DataBrowserResult, MongoBrowserStatus } from './data-browser';
import type { RedisInfo, RedisKeyDetails, RedisScanPage, RedisWriteValue } from './redis-types';
import type { DbSnapshotAllResult, DbSnapshotDatabase, DbSnapshotInfo, DbSnapshotRestoreResult } from './db-snapshots';
import type { DebugEvent } from './debug-types';
import type { SiteNodeInfo } from './node-version-types';
import type { AiOpsAPI } from './ai-ops';
import type { CollectorStatus } from './debug-collector-types';
import type { SiteFramework, SiteSslConfig } from './config-types';
import type { WordPressCreateOptions, WordPressCreateResult, WordPressVersions } from './wordpress';
import type { CodeIgniterCreateResult, CodeIgniterPrepareResult } from './codeigniter';
import type { BedrockCreateResult, BedrockPrepareResult } from './bedrock';
import type { SiteUsageReport } from './site-usage-types';
import type { EndProcessResult, ProcessMonitorReport, ServiceUsedBy } from './process-monitor-types';
import type { RendererEventName, RendererEventProps } from './analytics-events';
import type { SupportConfig } from './support';
import type { TabDragAPI } from './tab-drag';
import type { ShareAuthCredentials, ShareAuthRequest } from './share-auth';
import type { ShareProvider, ShareStartRequest } from './share-providers';
import type {
  ProjectConfigApplyResult,
  ProjectConfigExportResult,
  ProjectConfigPlan,
  ProjectTaskResult,
} from './project-config';
export type {
  ProjectConfigApplyResult,
  ProjectConfigExportResult,
  ProjectConfigPlan,
  ProjectConfigPlanItem,
  ProjectConfigTaskInfo,
  ProjectTaskResult,
} from './project-config';

/** Live output of a running envkit.json task (`projectConfig.onTaskOutput`). */
export interface ProjectTaskOutputEvent {
  site: string;
  task: string;
  chunk: string;
}
import type {
  Blueprint,
  BlueprintCreateOptions,
  BlueprintCreateResult,
  BlueprintInspectResult,
  BlueprintKind,
} from './blueprints';
import type { SiteGitStatus } from './git-status-types';
import type { AddBoostGuidelineResult, BoostGuidelineStatus } from './boost-types';
import type { PgvectorStatus } from './pgvector';
export type { PgvectorStatus };
import type { BuildStatus as SiteBuildStatus } from './site-build-types';
import type { SiteScriptsInfo } from './site-script-types';
import type { ScriptRunInfo } from './script-run-types';
import type { SiteDevInfo } from './site-dev-control';
import type { PackageManagersStatus } from './package-manager-types';
import type { GitDetail, GitCommit, GitBranchList, BranchDeleteResult as GitBranchDeleteResult } from './git-types';
import type { LogEntriesWindow, LogFollowEvent, LogListEntry, LogRange, LogTail } from './log-types';
import type { LogSearchResult, LogSearchHit } from './log-types';
import type { WorktreeDbMode, WorktreeOwnDatabase } from './worktree';

export type { LogFollowEvent, LogTail, LogRange, LogSearchResult, LogSearchHit, LogListEntry, LogEntriesWindow };
/** Progress of a running whole-file log search (#143). */
export interface LogSearchProgressPayload {
  searchId: string;
  scannedBytes: number;
  totalBytes: number;
  hits: number;
}
/** One `logs.onAppend` delivery: new text, or a continuity event (#143). */
export interface LogAppendPayload {
  id: string;
  chunk: string;
  event?: LogFollowEvent;
  /** Byte offset of `chunk` in the file (absent on events). */
  offset?: number;
}

export type { SiteGitStatus } from './git-status-types';
export type { SiteFramework, SiteSslConfig } from './config-types';
export type { BuildStatus as SiteBuildStatus } from './site-build-types';
export type { SiteScriptsInfo } from './site-script-types';
export type { ScriptRunInfo, ScriptRunState } from './script-run-types';
export type { SiteDevInfo, SiteDevStatus, SiteDevState, SiteDevKind } from './site-dev-control';
export type {
  GitDetail,
  GitCommit,
  GitFile,
  GitBranchInfo,
  GitBranchList,
  BranchDeleteResult as GitBranchDeleteResult,
} from './git-types';

/** One-call snapshot powering the per-site Git panel. */
export interface SiteGitOverview {
  detail: GitDetail;
  /** `all` = local names; `list` = local + remote-only branches for the picker. */
  branches: GitBranchList;
  log: GitCommit[];
}
export type { DbEngine, DatabasesOverview, DbEngineDetails } from './databases-types';
export type { DbUserGrant, DbUserPatch, DbUsersChange, DbUsersOverview, ManagedDbUser, NewDbUser } from './db-user-types';
export type { DataBrowserErrorCode, DataBrowserResult, MongoBrowserStatus } from './data-browser';
export type {
  RedisInfo,
  RedisKeyDetails,
  RedisKeyType,
  RedisScanPage,
  RedisStreamEntry,
  RedisWritableType,
  RedisWriteValue,
} from './redis-types';
export type { DbSnapshotAllResult, DbSnapshotDatabase, DbSnapshotInfo, DbSnapshotRestoreResult } from './db-snapshots';
export type { DebugEvent, DebugEventType, DebugFlag } from './debug-types';
export type { CollectorStatus } from './debug-collector-types';

/** Snapshot of a site's debug toggles + collector state + current git branch. */
export interface DebugStatus {
  enabled: boolean;
  passthrough: boolean;
  slowMs: number;
  captureWorkers: boolean;
  collector: CollectorStatus;
  branch: string;
}

/** Dumps page: what is capturing dump()/dd() right now. */
export interface DumpsStatus {
  /** Capture from every PHP site (general.dumps). */
  global: boolean;
  /** PHP sites and whether each one is capturing (global OR its own flag). */
  sites: {
    name: string;
    enabled: boolean;
    /**
     * Set when the site cannot capture (its vhost is user-owned). `enabled` still
     * reports the switch, which then may only be turned off.
     */
    unavailable?: 'custom_config';
  }[];
  /** False when the local debug-ingest server has no address yet. */
  ingestReady: boolean;
}

/**
 * What a project creation resolves to when the user cancelled it: whatever it
 * had made is rolled back; `cleanupErrors` names anything that could not be.
 */
export interface CreateCancelledResult {
  cancelled: true;
  cleanupErrors: string[];
  status: unknown;
}

/** One step of enabling a database admin UI (`envkit:adminui:progress`). */
export interface AdminUiProgress {
  kind: 'pgadmin' | 'mongoExpress';
  message: string;
}

/** envkitd's answer to a PostgreSQL update/upgrade (services.pgUpdateMinor / pgUpgradeMajor). */
export interface PgMoveResult {
  from: string;
  to: string;
  kind: 'minor' | 'major';
  /** Major only: how the data moved. */
  method: 'pg_upgrade' | 'dump' | null;
  /** The old version's cluster, kept as it was. */
  oldDataDir: string;
  dataDir: string;
  version: string;
  warnings: string[];
}

export interface InstallProgressPayload {
  serviceId: string;
  version: string;
  phase: string;
  percent: number;
  message: string;
}

export type BootstrapPhase =
  | 'config'
  | 'listed'
  | { kind: 'starting'; service: string }
  | { kind: 'started'; service: string }
  | 'finishing'
  | 'ready';

/** An error captured in the renderer and forwarded to the main-process log file. */
export interface RendererErrorReport {
  /** Where it came from: a thrown error, a rejected promise, console.error, or React. */
  source: 'window.onerror' | 'unhandledrejection' | 'console.error' | 'react';
  message: string;
  stack?: string;
  /** Originating URL/route (window.location.hash) for context. */
  url?: string;
  /** React component stack, when source === 'react'. */
  componentStack?: string;
}

/** Lifecycle of the active public share (see engine/share/tunnel.ts). */
export type ShareStatus = 'starting' | 'live' | 'reconnecting' | 'stopped' | 'expired';

/** A subdomain this installation has reserved. */
export interface ReservedName {
  subdomain: string;
  hostname: string;
  claimedAt: string | null;
  lastUsedAt: string | null;
  /** True while it is serving a share; releasing it is refused until stopped. */
  inUse: boolean;
}

export interface ReservedNames {
  names: ReservedName[];
  /** How many this install may hold, so the UI can show "3 of 5". */
  max: number;
}

import type { OwnDomainPending, OwnDomainStatus, OwnDomainZone } from './own-domain';

/** One active public share. Several sites can be shared at once. */
export interface ShareState {
  /** Site name this share belongs to. */
  site: string;
  /** EnvKit Share (`envkit`), a Cloudflare quick tunnel (`cloudflare`) or the user's domain (`own-domain`). */
  provider: ShareProvider;
  /** The envkit.net subdomain; empty for a quick tunnel. */
  subdomain: string;
  /** Public hostname; empty while a quick tunnel has not printed its URL yet. */
  hostname: string;
  url: string;
  status: ShareStatus;
  startedAt: string;
  /** When the EnvKit Share lease runs out; empty for a quick tunnel. */
  expiresAt: string;
  /** Last failure while the tunnel is reconnecting; cleared once it recovers. */
  error?: string;
  /** Login for a password-protected share; absent when the link is open. */
  auth?: ShareAuthCredentials;
  /** What a visitor may still see, as at the start: the ids of ShareCheck.warnings (Rust app). */
  warnings?: string[];
  /** The file a warning is about, by the warning's id. */
  warningFiles?: Record<string, string>;
  /** The only email addresses the share lets in; absent when it lets in everybody (Rust app). */
  allowedMail?: string[];
  /** `share_needs_build`: stopped because Vite was started and there are no built files. */
  errorCode?: string;
}

/** What a share of a site hides from its visitors, and what stays open (Rust app). */
export interface ShareCheck {
  /** Developer tools: those found in the project first. `allowed`: visitors may open it. */
  tools: { id: string; label: string; path: string; found: boolean; allowed: boolean }[];
  /** null: no Vite. `builtAt` (unix ms) null: no built files. `buildCommand` null: no build script. */
  vite: { running: boolean; builtAt: number | null; buildCommand: string | null } | null;
  /**
   * config_cached_debug, process_debug, errors_visible, symfony_cache, custom_config, dev_server,
   * project_unreadable, tool_path, address_rule, address_rule_extra, folder_password.
   */
  warnings: string[];
  /** The file a warning is about, by the warning's id. */
  warningFiles?: Record<string, string>;
  /** The saved list of email addresses a share lets in; empty when it lets in everybody. */
  allowedMail?: string[];
  /** The saved choices that are no tool: full error pages, and Vite's dev server. */
  debugAllowed?: boolean;
  viteAllowed?: boolean;
}

/** A share EnvKit tried to bring back after an update and could not (Rust app, in memory only). */
export interface ShareResumeNotice {
  site: string;
  provider: ShareProvider;
  /** `retrying` while tries are left, `failed` once it gave up. */
  status: 'retrying' | 'failed';
  /** Plain words from the engine; the window words the Cloudflare case itself. */
  reason: string;
  /** Your own domain: the Cloudflare token is missing or was refused, so connect it again. */
  reconnect: boolean;
  tries: number;
  /** The saved settings: pass them to `share.start` to start again. */
  request: ShareStartRequest;
}

export type { ShareAuthCredentials, ShareAuthRequest, ShareProvider, ShareStartRequest };
export type { OwnDomainPending, OwnDomainStatus, OwnDomainZone };
export type { LanAccessBlocker };

/** Payload for the "Share on local network" helper (issue #81). */
export interface LanShareInfo {
  addresses: Array<{ address: string; interface: string }>;
  hostnames: string[];
  /** Hosts lines for the preferred (first) LAN address. */
  hostsLines: string;
  caCertPath: string;
  /** SHA-256 of the CA DER, colon-separated uppercase hex (empty when missing). */
  caFingerprint: string;
  webPorts: { http: number; https: number };
  /** False when the web servers are bound to loopback (general.lan_access). */
  lanAccess: boolean;
  /** What stops the LAN access switch from flipping; null when it can. */
  lanAccessBlocker: LanAccessBlocker | null;
}

/** Progress event for site backup / restore. */
export interface DbImportResult {
  database: string;
  /** True when the database did not exist and was created for the import. */
  created: boolean;
  bytes: number;
  safetySnapshot: DbSnapshotInfo | null;
}

export interface DbImportProgressEvent {
  engine: DbEngine;
  instance?: string;
  database: string;
  /** Bytes of the file read so far (compressed bytes for a .sql.gz). */
  bytes: number;
  total: number;
  percent: number;
}

export interface BackupProgressEvent {
  site: string;
  phase: string;
  percent?: number;
  message?: string;
}

export interface SiteBackupListItem {
  path: string;
  fileName: string;
  createdAt: string;
  size: number;
  databases: { engine: 'mysql' | 'postgres'; name: string }[];
  /** Made by the site's schedule, not by hand. */
  automatic?: boolean;
  /** An automatic one that had to go without the site's database. */
  incomplete?: boolean;
}

/** Why an automatic backup failed. `message` is English; the code has a text of its own in every language. */
export interface SiteBackupProblem {
  code: 'folderMissing' | 'folderSilent' | 'siteSilent' | 'diskFull' | 'diskFilled' | 'tooLong' | 'other';
  message: string;
  folder?: string;
  /** Bytes. */
  free?: number;
  need?: number;
  hours?: number;
}

/** A site's automatic backup: its settings and how the last one went. */
export interface SiteBackupSchedule {
  enabled: boolean;
  every: 'daily' | 'weekly';
  /** 0 = Sunday; null for a daily one. */
  weekday: number | null;
  /** "HH:MM", local time. */
  time: string;
  /** How many of its own backups stay. */
  keep: number;
  /** null: `defaultFolder`. */
  folder: string | null;
  defaultFolder: string;
  /** With `check`: the chosen folder is there now. */
  folderOk?: boolean;
  next: string | null;
  /** After a failure: when it is tried again. */
  nextTry: string | null;
  running: boolean;
  last: {
    status: 'ok' | 'incomplete' | 'failed';
    at: string;
    path?: string;
    size?: number;
    /** incomplete: why the database is missing. */
    reason?: string | null;
    /** Links to folders and unreadable folders that are not in it. */
    leftOut?: string[];
    /** Why older backups that should have gone are still there. */
    oldKept?: string | null;
    error?: SiteBackupProblem;
  } | null;
}

/** What backup.setSchedule changes; a key left out stays. `folder` null = the default one. */
export type SiteBackupSchedulePatch = Partial<Pick<SiteBackupSchedule, 'enabled' | 'every' | 'time' | 'keep' | 'folder'>> & {
  weekday?: number;
};

export interface SiteBackupCreateResult {
  path: string;
  skipped: string[];
  /**
   * What could not be archived: links to folders (not followed), unreadable folders, and a
   * DATABASE_URL database EnvKit doesn't have (also in `databasesLeftOut`).
   */
  leftOut?: string[];
  /** A DATABASE_URL database left out of the backup, with the reason (EnvKit 1.0). */
  databasesLeftOut?: string[];
  databases: { engine: 'mysql' | 'postgres'; name: string }[];
}

/** A database a site backup can include (engine as the backup manifest names it). */
export interface SiteBackupDatabaseRef {
  engine: 'mysql' | 'postgres';
  name: string;
}

/**
 * Site → Backups' "Database to include". `detected` is the one the project's config names
 * (`source`: ".env", ".env.local" or "wp-config.php"; `url` when only a DATABASE_URL names it);
 * `chosen` is the database saved for the site, `chosenNone` that "None (files only)" was saved;
 * `effective` is what the next backup includes (a database the config names by key wins; a saved
 * choice wins over a DATABASE_URL one). `available` lists the databases of the running
 * MySQL/MariaDB and PostgreSQL servers.
 */
export interface SiteBackupDatabaseInfo {
  detected: (SiteBackupDatabaseRef & { source: string; url?: boolean }) | null;
  chosen: SiteBackupDatabaseRef | null;
  chosenNone?: boolean;
  effective: (SiteBackupDatabaseRef & { from: 'detected' | 'chosen' }) | null;
  available: SiteBackupDatabaseRef[];
  running: { mysql: boolean; postgres: boolean };
}

/** What Site → Backups saves: a database, "none (files only)", or null to clear the choice. */
export type SiteBackupDatabaseChoice = SiteBackupDatabaseRef | 'none' | null;

export interface SiteBackupRestoreResult {
  files: boolean;
  databases: string[];
  preRestorePath: string | null;
  /** PostgreSQL databases the backup's replaced: a dump of each from before (`listed`: shown in Databases). */
  databaseCopies?: { database: string; path: string; listed: boolean }[];
}

/** One `name=command` line of Cmder's user_aliases.cmd. */
export interface CmderAliasInfo {
  name: string;
  command: string;
  /** EnvKit's projects alias — its name is set in Settings, not here. */
  managed: boolean;
}

/** Cmder (Clink) install status (auto-installed into the data dir). */
export interface CmderInfo {
  installed: boolean;
  dir: string;
  initBat: string;
  /** Cmder.exe path, or null when the standalone terminal isn't available. */
  exePath: string | null;
  /** True when `dir` is the user's own Cmder (Tools → Terminal → Use an existing Cmder). */
  linked?: boolean;
  /** EnvKit's own copy (<data>/tools/cmder). */
  ownDir?: string;
  /** With a linked Cmder: EnvKit keeps its PATH files in that Cmder's config/profile.d. */
  ownLaunch?: boolean;
}

/** A service start-failure diagnosis (EnvKit self-heal). */
export interface ServiceDiagnosisInfo {
  service: string;
  running: boolean;
  port: number | null;
  issues: {
    kind: 'port-conflict' | 'missing-config' | 'missing-datadir' | 'stale-pid' | 'missing-binary' | 'log-error' | 'port-unchecked';
    message: string;
    fixable: boolean;
    port?: number;
    conflictPid?: number;
    conflictProcess?: string;
  }[];
  logTail: string;
}

/** What EnvKit detected about a Laragon install (for the onboarding wizard). */
export interface LaragonDetected {
  root: string;
  found: boolean;
  projectsRoots: string[];
  php: string[];
  node: string | null;
  db: LaragonDetectedDb;
}

/** A detected source database server (Laragon's, XAMPP's, one of WampServer's). */
export interface LaragonDetectedDb {
  version: string | null;
  family: 'mariadb' | 'mysql' | 'unknown';
  dataDir: string | null;
  binDir: string | null;
  mysqld: string | null;
  mysqldump: string | null;
  client: string | null;
  databases: string[];
}

/** What EnvKit detected about a Laravel Herd install (Valet config). */
export interface HerdDetected {
  configDir: string;
  tld: string;
  paths: string[];
  sites: { name: string; root: string; isolatedPhp?: string }[];
  phpVersions: string[];
}

/** Result of importing sites from Laravel Herd. */
export interface HerdMigrateResult {
  imported: string[];
  skipped: { name: string; reason: string }[];
  missingPhp: string[];
  notes: string[];
}

/** What EnvKit detected about an XAMPP install (Windows). */
export interface XamppDetected {
  root: string;
  found: boolean;
  htdocs: string | null;
  /** Project folder names under htdocs (XAMPP's own pages excluded). */
  projects: string[];
  /** What an import registers: httpd-vhosts.conf vhosts, then uncovered htdocs projects. */
  sites: { name: string; root: string; hostname?: string; aliases: string[] }[];
  php: { version: string | null; ini: string | null; extensions: string[] };
  db: LaragonDetected['db'];
}

/** Result of importing an XAMPP install. */
export interface XamppMigrateResult {
  added: string[];
  skipped: string[];
  phpExtensions: string[];
  databases: string[];
  installedVersions: string[];
  dbNote?: string;
}

/** One WampServer database engine (MySQL and MariaDB can both be active). */
export interface WampDetectedDb extends LaragonDetectedDb {
  engine: 'mysql' | 'mariadb';
  port: number;
  /** WampServer's default DBMS (the one on 3306 unless the user swapped them). */
  isDefault: boolean;
  myIni: string | null;
  serviceGroup: string | null;
  /** Left out: the default engine has a database with the same name. */
  duplicates: string[];
  /**
   * Set when WampServer holds this engine's port right now: `live` = it lets
   * root in and the import reads it as it runs; `locked` = it doesn't, so the
   * import skips this engine until WampServer is stopped.
   */
  /** 'port': running on the port EnvKit's MySQL uses, so it must be stopped first. */
  held?: 'live' | 'locked' | 'port';
}

/** What EnvKit detected about a WampServer install (Windows). */
export interface WampDetected {
  root: string;
  found: boolean;
  www: string | null;
  version: string | null;
  installDir: string | null;
  /** Project folder names under www (WampServer's own folders excluded). */
  projects: string[];
  /** What an import registers: httpd-vhosts.conf vhosts, then uncovered www projects. */
  sites: { name: string; root: string; hostname?: string; aliases: string[]; phpVersion?: string }[];
  php: { version: string | null; ini: string | null; extensions: string[] };
  apache: { version: string | null; port: number };
  /** Active engines with a data dir, the default DBMS first. */
  dbs: WampDetectedDb[];
  /** WampServer ports its own processes hold now (web and database; see `dbs[].held`). */
  heldPorts: number[];
}

/** Result of importing a WampServer install. */
export interface WampMigrateResult extends XamppMigrateResult {
  /** Not about databases: e.g. a vhost's PHP version EnvKit doesn't have installed. */
  note?: string;
}

/** Git for Windows (PortableGit) install status (bundled or auto-detected on PATH). */
/** A Git profile (Tools → Git profiles, #212). No secret: the SSH key is a path. */
export interface GitProfile {
  id: string;
  label: string;
  userName: string;
  userEmail: string;
  sshKey?: string | null;
  signingKey?: string | null;
  pattern?: string | null;
}

export interface GitProfileInfo extends GitProfile {
  sshKeyExists: boolean;
  /** The `.pub` line next to the key, to add on GitHub/GitLab/Gitea. */
  publicKey: string | null;
  /** Sites the profile is applied to. */
  sites: string[];
  isDefault: boolean;
}

export interface GitProfileList {
  profiles: GitProfileInfo[];
  defaultProfile: string | null;
  sshDir: string;
}

/** One git config key a change touches. */
export interface GitConfigChange {
  key: string;
  before: string | null;
  after: string | null;
}

export interface GitDefaultResult {
  applied: boolean;
  configPath: string;
  changes: GitConfigChange[];
}

/** The identity a site's repository commits with (Site → Git → Identity). */
export interface SiteGitIdentity {
  repo: boolean;
  site: string;
  userName?: string | null;
  userEmail?: string | null;
  /** Where git reads the email/name from: local, global, system, … */
  source?: string | null;
  local?: { userName: string | null; userEmail: string | null; sshCommand: string | null; signingKey: string | null };
  applied?: { id: string; label: string | null } | null;
  defaultProfile?: { id: string; label: string } | null;
  remote?: string | null;
  /** A profile whose pattern matches the remote, offered (never applied on its own). */
  suggestion?: { id: string; label: string; pattern: string | null } | null;
  profiles: { id: string; label: string; userEmail: string }[];
}

export interface GitInfo {
  installed: boolean;
  dir: string;
  gitExe: string;
  bashExe: string;
  source: 'bundled' | 'system' | null;
  version: string | null;
  bundledVersion: string;
  updateAvailable: boolean;
}

/** Local MCP control-server status (AI access to EnvKit). */
/** One tool call of a connected MCP agent: name, time and outcome only (never arguments). */
export interface McpAgentCall {
  tool: string;
  /** Epoch ms. */
  at: number;
  /** Null while it runs. */
  durationMs: number | null;
  /** Null while it runs (or when the client went away mid-call). */
  ok: boolean | null;
  error: string | null;
}

/** An AI client connected to EnvKit over MCP (`mcp.agents`). */
export interface McpAgentSession {
  id: string;
  /** From initialize.clientInfo; "Unknown client" when it sent none. */
  client: string;
  version: string;
  transport: 'stdio' | 'http';
  status: 'connected' | 'idle' | 'disconnected';
  connectedAt: number;
  lastActivity: number;
  disconnectedAt: number | null;
  running: number;
  totalCalls: number;
  /** Newest first, at most 50. */
  calls: McpAgentCall[];
}

export interface McpAgents {
  now: number;
  sessions: McpAgentSession[];
}

export interface McpStatus {
  enabled: boolean;
  running: boolean;
  port: number | null;
  /** Stable HTTP MCP endpoint, e.g. http://127.0.0.1:47600/mcp. */
  url: string | null;
  /** Bearer token for the endpoint. */
  token: string | null;
  configPath: string;
  /** Path to the stdio MCP sidecar entry (fallback transport). */
  scriptPath: string;
  /**
   * The stdio `mcpServers` entry that launches the sidecar with EnvKit's own
   * binary in Node mode — what Claude Desktop needs (it can't take a local
   * http URL, #129). Null when the sidecar can't be located.
   */
  stdio: { command: string; args: string[]; env: Record<string, string> } | null;
  /** AI clients EnvKit can auto-register, with whether each was detected here
   * (and, for clients that report it, whether EnvKit is already registered). */
  clients: { id: string; label: string; detected: boolean; registered?: boolean }[];
}

/** GitHub CLI (gh) install status (bundled or auto-detected on PATH). */
export interface GhInfo {
  installed: boolean;
  dir: string;
  ghExe: string;
  source: 'bundled' | 'system' | null;
  /** The new app only: this gh's version, the one EnvKit installs, and whether EnvKit's copy is older. */
  version?: string | null;
  bundledVersion?: string;
  updateAvailable?: boolean;
}

/** Composer — EnvKit's own download, or one the user installed (Composer-Setup, Homebrew). */
export interface ComposerToolStatus {
  installed: boolean;
  dir: string;
  pharPath: string;
  launcher: string;
  source: 'envkit' | 'system' | null;
}

/** Laravel installer (`laravel new`) status — a Composer global package. */
export interface LaravelInstallerInfo {
  installed: boolean;
  /** Composer global bin dir to add to PATH so `laravel` resolves everywhere. */
  dir: string;
  exePath: string;
}

/** A Composer-global CLI tool (Tools → Global CLI tools). */
export type ComposerGlobalToolId = 'laravel' | 'statamic' | 'wp';

export interface ComposerGlobalToolInfo {
  id: ComposerGlobalToolId;
  /** Composer package, e.g. `statamic/cli`. */
  package: string;
  /** The command it provides, e.g. `statamic`. */
  command: string;
  installed: boolean;
  /** Installed version without a leading `v`, or null. */
  version: string | null;
  /** Composer global vendor bin (the PATH entry). */
  dir: string;
  exePath: string;
}

export interface ComposerGlobalToolLatestInfo {
  id: ComposerGlobalToolId;
  /** Newest stable version on Packagist, or null when it couldn't be checked. */
  latest: string | null;
  updateAvailable: boolean;
  error?: string;
}

/** Editable listen ports for each service (Settings → Services → Ports). */
export interface ElevationStatus {
  /** Windows only — elsewhere the app never elevates. */
  supported: boolean;
  elevated: boolean;
  /** ENVKIT_NO_ADMIN=1 is set (wins over the preference). */
  envOptOut: boolean;
  /** The per-user "run as current user" preference is on. */
  runAsUser: boolean;
  /**
   * UAC elevated under a DIFFERENT account than the one that launched EnvKit —
   * sites, editors and browsers then resolve in the admin's profile (#140).
   */
  accountMismatch: boolean;
  launchedBy: string | null;
  runningAs: string;
}

/** `projects.inspect`: what a project folder needs before it can run. */
/** Whether a site's own address answers with a page (`sites.check`). */
export interface SiteCheck {
  /** `empty`: it answers, but has no page at `/`. */
  state: 'ok' | 'empty' | 'error';
  /** 0 = no answer at all. */
  status: number;
  reason: 'database' | 'packages' | null;
  /** The project's own words. */
  error: string | null;
  /** `empty` in a plain folder: the subfolder that does have a page. */
  pageIn?: string | null;
  /** `empty` in a plain folder: a start page can be written (there is no index file). */
  canAddPage?: boolean;
}

export interface ProjectInspection {
  path: string;
  framework: string;
  /** What the folder is, as a site card names it: `generic` alone covers plain PHP and plain HTML. */
  stack?: import('./php-stack').PhpStackInfo;
  needs: {
    /** A wizard tool id (php, composer, mysql, postgres, redis, nodejs, python, go, rust). */
    id: string;
    /** The project file that asks for it. */
    from: string | null;
    /** The version to install; null = the default fits. */
    version: string | null;
    /** PHP only: an installed version fits the project. */
    installed?: boolean | null;
    port: number | null;
    /** A program already listens on `port` (the user's own server). */
    running: boolean;
  }[];
  composerInstall: boolean;
  npmInstall: boolean;
  empty: boolean;
  /** A known project, or a folder with a first page: safe to open without asking again. */
  page?: boolean;
}

export interface PortHolder {
  port: number;
  holders: { pid: number; exe: string }[];
  closable: boolean;
  keep?: 'system' | 'envkit' | 'docker' | 'service' | 'admin' | 'database' | 'other';
}

export interface ServicePorts {
  nginxHttp: number;
  nginxSsl: number;
  apacheHttp: number;
  apacheSsl: number;
  caddyHttp: number;
  caddySsl: number;
  /** FrankenPHP is Caddy-based: its own HTTP/HTTPS listen ports. */
  frankenphpHttp: number;
  frankenphpSsl: number;
  mysql: number;
  postgres: number;
  redis: number;
  memcached: number;
  valkey: number;
  typesense: number;
  /** Typesense's cluster port, on 127.0.0.1 too (the new EnvKit's engine only). */
  typesensePeering: number;
  /** RustFS S3 API and web console. */
  rustfs: number;
  rustfsConsole: number;
  mailpitSmtp: number;
  mailpitUi: number;
  mongodb: number;
  /** Mercure hub (plain HTTP on 127.0.0.1). */
  mercure: number;
  /** OpenSearch HTTP API and its transport port (Windows, #106). */
  opensearch: number;
  opensearchTransport: number;
  /** RabbitMQ AMQP and management UI (Windows, #106); AMQP + 20000 is its inter-node port. */
  rabbitmq: number;
  rabbitmqManagement: number;
  /** Tomcat's HTTP connector (127.0.0.1 only). */
  tomcat: number;
  /** FastCGI port of the shared PHP instance (#138). */
  php: number;
}

/** A macOS `/etc/resolver/<domain>` file claiming a TLD EnvKit serves. */
export interface DnsResolverConflict {
  /** Absolute path of the resolver file, e.g. /etc/resolver/test */
  path: string;
  /** The domain it governs — the file name. */
  domain: string;
  nameservers: { address: string; port: number; responding: boolean }[];
  /** True when no nameserver in the file answered a probe. */
  dead: boolean;
  /** EnvKit's own file, left by a resolver that no longer runs (the Rust build lists it only when dead). */
  ours?: boolean;
}

/** State of EnvKit's own loopback DNS resolver (wildcard `*.<tld>` support). */
export interface DnsResolverStatus {
  mode: 'auto' | 'on' | 'off';
  enabled: boolean;
  listening: boolean;
  port: number;
  tld: string;
  osConfigured: boolean;
  error:
    | 'port-taken'
    | 'bind-failed'
    | 'helper-unsupported'
    | 'helper-failed'
    | 'foreign-resolver'
    | 'needs-elevation'
    | 'unsupported-platform'
    | 'not-available'
    | 'policy-nrpt'
    | null;
  detail?: string;
  /** Windows: an EnvKit NRPT rule (the classic app's too) is left while the resolver is off. */
  leftover?: boolean;
}

/** Local `.<tld>` name resolution: the hosts file always, plus the optional loopback resolver. */
export interface DnsStatus {
  platform: string;
  tld: string;
  resolverDir: string;
  conflicts: DnsResolverConflict[];
  resolver: DnsResolverStatus;
}

export interface MercureSettingsSnapshot {
  port: number;
  /** Server-side hub URL (MERCURE_URL). */
  url: string;
  /** Browser-side hub URL (MERCURE_PUBLIC_URL) — https://mercure.test when the proxy is on. */
  publicUrl: string;
  jwtSecret: string;
  subscriberJwtSecret: string;
  /** `iss` that Mercure 1.0-style access tokens must carry. */
  issuer: string;
  /** `.test` host proxied to the hub ('' when off or claimed by a site). */
  hostname: string;
  defaultHostname: string;
  debuggerUrl: string;
}

export interface ValkeySettingsSnapshot {
  host: string;
  port: number;
}

export interface TypesenseSettingsSnapshot {
  host: string;
  port: number;
  peeringPort: number;
  /** Local admin API key (TYPESENSE_API_KEY). */
  apiKey: string;
}

export interface RustfsSettingsSnapshot {
  port: number;
  consolePort: number;
  /** S3 API base URL (AWS_ENDPOINT). */
  endpoint: string;
  consoleUrl: string;
  accessKey: string;
  secretKey: string;
  region: string;
  bucket: string;
  /** Laravel s3-disk `.env` lines. */
  env: string;
}

/** Services → OpenSearch → Settings (Windows, #106). */
export interface OpensearchSettingsSnapshot {
  port: number;
  transportPort: number;
  /** JVM heap in MB (256–16384). */
  heapMb: number;
  /** The service's own "reachable from other devices" switch. */
  lan: boolean;
  /** Settings → Ports → LAN access (general.lan_access). */
  lanAccess: boolean;
  /** Both switches on: HTTP listens on every interface. */
  listensOnNetwork: boolean;
  url: string;
  /** `.env` lines. */
  env: string;
}

/** Services → Tomcat → Settings. */
export interface TomcatSettingsSnapshot {
  /** The preferred HTTP port (config). */
  port: number;
  /** The port a running Tomcat listens on: differs from `port` when that was in use at start. */
  runningPort: number | null;
  /** JVM heap in MB (128–16384). */
  heapMb: number;
  /** The Java version Tomcat is pinned to; '' = the active Java. */
  java: string;
  /** Installed Java versions, lowest first. */
  javaVersions: string[];
  javaActive: string | null;
  /** The Java the next start uses; null = none installed (a start is refused). */
  javaRunsOn: string | null;
  url: string;
  /** CATALINA_BASE and its webapps folder (a WAR dropped there is deployed). */
  base: string;
  webapps: string;
  /** `.env` lines. */
  env: string;
}

/** Services → RabbitMQ → Settings (Windows, #106). */
export interface RabbitmqSettingsSnapshot {
  port: number;
  managementPort: number;
  lanAccess: boolean;
  user: string;
  password: string;
  vhost: string;
  managementUrl: string;
  amqpUrl: string;
  /** `.env` lines. */
  env: string;
}

/** SILO availability + which server owns MinIO's endpoint (Services → SILO / MinIO). */
/** php-cgi workers for one PHP version (#187, Windows; macOS runs php-fpm). */
export interface PhpCgiWorkersInfo {
  version: string;
  /** Workers this version's pool runs with (the saved value or the default). */
  workers: number;
  /** True when the user saved a value for this version. */
  custom: boolean;
  default: number;
  min: number;
  max: number;
  /** The default PHP version (the shared pool) vs an isolated per-version pool. */
  isDefault: boolean;
  /** False on macOS: php-fpm ignores the setting. */
  applies: boolean;
  /** Enabled PHP sites served by this version's pool. */
  sites: string[];
}

export interface SiloInfo {
  /** False on macOS below 13 (SILO's minimum) or a non-arm64 Mac. */
  supported: boolean;
  unsupportedReason?: 'macos-too-old' | 'arch';
  /** Lowest macOS major SILO runs on ("13"). */
  minMacos: string;
  installed: boolean;
  installedVersion?: string;
  /** The version "Switch to SILO" installs when SILO isn't installed yet. */
  offeredVersion: string;
  /** SILO serves MinIO's ports + data dir (after "Switch to SILO"). */
  replacesMinio: boolean;
  minioInstalled: boolean;
}

export interface SiloSettingsSnapshot {
  port: number;
  consolePort: number;
  accessKey: string;
  secretKey: string;
  publicBuckets: string[];
  replacesMinio: boolean;
}

/** Outcome of Switch to SILO / Switch back to MinIO (engine/silo.ts switchS3Server). */
export interface S3SwitchOutcome {
  ok: boolean;
  from: 'minio' | 'silo';
  to: 'minio' | 'silo';
  before: string[];
  after?: string[];
  failedAt?: string;
  error?: string;
  rolledBack?: boolean;
  rollbackError?: string;
  steps: string[];
}

export interface MemcachedStatsSnapshot {
  uptimeSeconds: number;
  version: string;
  currItems: number;
  totalItems: number;
  bytes: number;
  limitBytes: number;
  currConnections: number;
  totalConnections: number;
  getHits: number;
  getMisses: number;
  hitRatio: number | null;
  evictions: number;
}

export interface XdebugStatus {
  /** Default PHP version ('' when no PHP is installed). */
  phpVersion: string;
  /** xdebug extension file present for that PHP. */
  available: boolean;
  /** EnvKit can download it (Windows PECL). */
  canInstall: boolean;
}

export interface RuntimeToolInfoSnapshot {
  id: 'go' | 'bun' | 'deno' | 'rust' | 'java';
  installed: boolean;
  binary: string;
  installDir: string;
  version: string;
  pathCandidateId: string;
  onPath: boolean;
  /** 'xcode-clt': Rust on macOS without the Xcode Command Line Tools (no linker). */
  missing?: 'xcode-clt';
  /** Java: the JDK folder EnvKit's site terminals export as JAVA_HOME. */
  javaHome?: string;
}

export interface CmdAutoRunStatus {
  supported: boolean;
  noisy: boolean;
  probeOutput: string;
  values: Array<{ hive: 'HKCU' | 'HKLM'; key: string; type: string; value: string }>;
  changes: Array<{ hive: 'HKCU' | 'HKLM'; key: string; before: string; after: string | null }>;
}

/** One poll item as the stats backend sends it (main validates every field). */
export interface PollItem {
  id: string;
  title: string;
  body: string | null;
  createdAt: string;
  up: number;
  down: number;
  /** The user's own vote: 1 up, -1 down, 0 none (always 0 from the public list). */
  myVote: -1 | 0 | 1;
}
export type PollVoteValue = -1 | 0 | 1;
/** `canVote` is false when telemetry is off: the server can't tell who votes. */
export type PollsListResult =
  | { ok: true; polls: PollItem[]; canVote: boolean }
  | { ok: false; reason: 'network' | 'telemetry_off' };
/** A poll an install proposed; `pending` until the EnvKit team reviews it (only its own install sees it). */
export interface PollSuggestion {
  id: string;
  title: string;
  body: string | null;
  /** `done`: what it asks for already shipped (no poll); shown as "Already in EnvKit". */
  status: 'pending' | 'approved' | 'rejected' | 'done';
  createdAt: string;
}
export type PollSuggestResult =
  | { ok: true; suggestion: PollSuggestion }
  | { ok: false; reason: 'telemetry_off' | 'invalid' | 'too_many' | 'network' };
export type PollSuggestionsResult =
  | { ok: true; suggestions: PollSuggestion[] }
  | { ok: false; reason: 'telemetry_off' | 'network' };
export type PollVoteResult =
  | { ok: true; poll: PollItem }
  | { ok: false; reason: 'telemetry_off' | 'not_found' | 'network' };

/** The native tray menu's texts (tray.setLabels), in the app's language. */
export interface TrayLabels {
  open: string;
  startAll: string;
  stopAll: string;
  settings: string;
  quit: string;
  noServices: string;
  runningOf: string;
  failedCount: string;
  disconnected: string;
  connecting: string;
  /** Asked on closing the window where the desktop has no tray (Linux). */
  noTray: string;
  /** Said when WebView2 does not start and no window can open (Windows). At most 200 characters. */
  noWindow: string;
  cancel: string;
  /** The desktop notice for an automatic backup that failed or lacks its database; the body keeps `{{site}}`. */
  backupTitle: string;
  backupBody: string;
}


/** Rate EnvKit's persisted state (envkit-core feedback.rs); the newer fields are 0/false on the classic app. */
export interface FeedbackState {
  given: boolean;
  prompted: boolean;
  lastSentMs: number;
  firstSeenMs?: number;
  activeDays?: number;
  hadSuccess?: boolean;
  snoozeUntilMs?: number;
  snoozeCount?: number;
  /**
   * Whether a send can go out: "on"; "off" = Settings → General → About usage data is off;
   * "env" = ENVKIT_NO_TELEMETRY=1; "build" = a dev/test build that never sends. The new app only.
   */
  telemetry?: 'on' | 'off' | 'env' | 'build';
  /**
   * How the one-time "Star EnvKit on GitHub" card ended; null/missing = never shown. Any value
   * means it never shows again. The new app only.
   */
  starPrompt?: StarPromptOutcome | null;
}

/** The star card's outcome (envkit-core feedback.rs STAR_PROMPT_OUTCOMES). */
export type StarPromptOutcome = 'shown' | 'dismissed' | 'clicked' | 'starred';

/** `gh.star`: starred through the GitHub CLI, or why not (the renderer then opens the repo page). */
export type GithubStarResult = { starred: true } | { starred: false; reason: 'no-gh' | 'not-logged-in' | 'failed' };

/** A step of the Visual C++ runtime install (`app.runtimeProgress`); `percent` only while downloading. */
export interface RuntimeProgress {
  phase: 'check' | 'download' | 'install' | 'done' | 'failed';
  message: string;
  percent?: number | null;
}

/** What EnvKit's Visual C++ runtime install on the user's click came to; `note` says it in a sentence. */
export interface VcRedistResult {
  outcome: 'installed' | 'restart' | 'alreadyCurrent' | 'declined' | 'failed';
  note: string;
}

/** The admin account a new forum is installed with (#233). */
export interface ForumAdmin {
  title?: string;
  user: string;
  password: string;
  email: string;
}

/** sites.createHyde / sites.prepareHyde's `hyde` part. */
export interface HydeResult {
  name: string;
  url: string;
  php: string;
}

/** sites.createFlarum / sites.createPhpbb's `forum` part. */
export interface ForumCreateResult {
  kind: 'flarum' | 'phpbb';
  name: string;
  url: string;
  adminUrl: string;
  dbName: string;
  php: string;
  adminUser: string;
  version?: string;
}

/** The built-in FTP server (new app only): Services → FTP → Settings. */
export interface FtpSettings {
  enabled: boolean;
  port: number;
  passiveStart: number;
  passiveEnd: number;
  /** Empty: the projects folder. */
  root: string;
  ftps: boolean;
  /** "Allow connections from other devices": binds every interface, only while LAN access is on too. Off by default. */
  allowLan: boolean;
}
export interface FtpUser {
  name: string;
  /** A folder under the FTP folder the user is kept to; empty = all of it. */
  home: string;
}
export interface FtpInfo {
  settings: FtpSettings;
  rootResolved: string;
  projectsDir: string;
  lanAccess: boolean;
  /** Other devices can connect: allowLan and LAN access are both on. */
  lanOpen: boolean;
  users: FtpUser[];
  /** Set when users.json can't be read: user changes are refused until it is fixed. */
  usersError: string | null;
  /** Addresses a client can connect to (127.0.0.1, plus the LAN addresses when lanOpen). */
  hosts: string[];
  status: { state: string; reason: string | null; port: number | null; bind: string | null; ftps: boolean };
}
export interface FtpAPI {
  getSettings: () => Promise<FtpInfo>;
  saveSettings: (patch: Partial<FtpSettings>) => Promise<FtpInfo>;
  addUser: (name: string, password: string, home?: string) => Promise<FtpUser[]>;
  setPassword: (name: string, password: string) => Promise<FtpUser[]>;
  setHome: (name: string, home: string) => Promise<FtpUser[]>;
  removeUser: (name: string) => Promise<FtpUser[]>;
}

export interface EnvKitAPI {
  /** Host platform, exposed synchronously so the UI can branch (e.g. hide Windows-only steps). */
  platform: 'win32' | 'darwin' | 'linux' | string;
  status: () => Promise<unknown>;
  statusLive: () => Promise<{
    services: unknown[];
    bundledServices: unknown[];
  }>;
  config: () => Promise<unknown>;
  sites: () => Promise<unknown>;
  apply: () => Promise<unknown>;
  setWebServer: (server: 'nginx' | 'apache' | 'caddy' | 'frankenphp') => Promise<unknown>;
  /** #234: also run a non-active web server on its own HTTP/HTTPS ports (false stops it). The
   *  Rust app only: classic has no such op. */
  setExtraWebServer?: (
    server: 'nginx' | 'apache' | 'caddy' | 'frankenphp',
    enabled: boolean,
  ) => Promise<{ server: string; enabled: boolean; state?: string | null; http: number; https: number }>;
  setTld: (tld: string) => Promise<unknown>;
  reloadAll: () => Promise<unknown>;
  hosts: {
    /** `extra`: names still in EnvKit's hosts block that nothing wants any more. */
    status: () => Promise<{ hostnames: string[]; complete: boolean; missing: string[]; extra: string[] }>;
    sync: () => Promise<{
      updated: boolean;
      skipped: boolean;
      missing: string[];
      extra: string[];
      status: unknown;
    }>;
  };
  /**
   * Local `.test` name resolution. EnvKit resolves through the hosts file and
   * runs no DNS server; `conflicts` reports macOS `/etc/resolver/<tld>` files
   * left by other dev tools that claim the TLD (see engine/dns-resolver.ts).
   */
  dns: {
    status: () => Promise<DnsStatus>;
    flush: () => Promise<{ flushed: boolean }>;
    /** Settings → Local DNS → Remove: the leftover NRPT rule goes (one UAC prompt, Windows). */
    cleanLeftover: () => Promise<DnsResolverStatus | null>;
  };
  start: () => Promise<unknown>;
  stop: () => Promise<unknown>;
  park: (directory: string) => Promise<unknown>;
  sitesRemove: (name: string) => Promise<unknown>;
  dialog: {
    pickDirectory: (defaultPath?: string) => Promise<string | null>;
    pickFile: (opts?: { name?: string; extensions?: string[] }) => Promise<string | null>;
    /** The on-disk path of a dropped File (webUtils.getPathForFile); null when it has none. */
    pathForFile: (file: object) => string | null;
  };
  service: {
    start: (name: string) => Promise<unknown>;
    stop: (name: string) => Promise<unknown>;
    /** A running web server checks its config first and keeps running when that is refused. */
    restart: (name: string) => Promise<unknown>;
    /** The sites a service serves, asked before it is stopped. */
    usedBy?: (name: string) => Promise<ServiceUsedBy>;
    diagnose: (name: string) => Promise<ServiceDiagnosisInfo>;
    /** "Explain with AI" for a failed start: the error + the engine's diagnosis, answered by the connected agent. */
    explain: (name: string, errorText: string) => Promise<{ agent: string; text: string }>;
    repair: (
      name: string,
      killConflicting?: boolean,
    ) => Promise<{
      result: {
        applied: string[];
        started: boolean;
        error?: string;
        diagnosis: ServiceDiagnosisInfo;
        /** Without the kill: true when the port's holder is an EnvKit leftover it may stop. */
        conflictKillable?: boolean;
        /** Why the holder was (or would be) left alone: not EnvKit's, a data server, unseen. */
        conflictNotStopped?: string;
      };
      status: unknown;
    }>;
    /**
     * cmd.exe's AutoRun values (Windows; shown locally, never sent anywhere),
     * whether cmd prints something because of them, and the change "Fix" would
     * make. EnvKit's own broken Clink entry is repaired by this call.
     */
    cmdAutoRunStatus: () => Promise<CmdAutoRunStatus>;
    /** Apply that change — only after the user confirmed it; `expect` = the values shown. */
    fixCmdAutoRun: (
      expect: Array<{ hive: 'HKCU' | 'HKLM'; before: string }>,
    ) => Promise<{ ok: boolean; changed: string[]; backupFile?: string; stillNoisy: boolean; error?: string }>;
  };
  php: {
    versions: () => Promise<string[]>;
    defaultVersion: () => Promise<string>;
    /** New app only: true when the default PHP cannot be changed (Linux distribution PHP). */
    defaultFixed?: () => Promise<boolean>;
    setDefault: (version: string) => Promise<unknown>;
    getSettings: (version?: string) => Promise<unknown>;
    saveSettings: (patch: Record<string, string>, version?: string) => Promise<unknown>;
    openIni: (version?: string) => Promise<void>;
    extensions: (version?: string) => Promise<unknown>;
    setExtension: (name: string, enabled: boolean, version?: string) => Promise<unknown>;
    enableRecommended: (version?: string) => Promise<unknown>;
    /** macOS: re-download this version's build and swap bin/ + ext/ in place (adds the loadable add-ons to an older install). */
    refreshBuild: (version?: string) => Promise<unknown>;
    peclInstallable: (version?: string) => Promise<unknown>;
    installPecl: (peclName: string, version?: string) => Promise<unknown>;
    restart: () => Promise<unknown>;
    /** Start/stop ONE PHP version (#44). The default version maps to whole-PHP start/stop. */
    startVersion: (version: string) => Promise<unknown>;
    stopVersion: (version: string) => Promise<unknown>;
    /** Windows php-cgi workers for one version (#187); default version when omitted. */
    cgiWorkers: (version?: string) => Promise<PhpCgiWorkersInfo>;
    /** Save it (null = back to the default) and restart only that version's pool if it runs. */
    setCgiWorkers: (version: string, workers: number | null) => Promise<PhpCgiWorkersInfo>;
  };
  /**
   * FrankenPHP embedded-PHP extensions. `available` are the loadable ones
   * (Windows `ext/php_*.dll`; empty on the macOS static build), `builtin` the
   * ones compiled into the binary — always on, and on macOS that is the whole
   * set (77 modules on 1.12.7, `redis` among them).
   */
  frankenphp: {
    extensions: () => Promise<{
      available: string[];
      enabled: string[];
      builtin: string[];
      usingDefaults: boolean;
    }>;
    /** Pass `null` to restore recommended defaults. */
    setExtensions: (names: string[] | null) => Promise<{
      available: string[];
      enabled: string[];
      builtin: string[];
      usingDefaults: boolean;
    }>;
    /**
     * PECL packages installable into FrankenPHP's OWN embedded PHP (Windows
     * only; `build` is null elsewhere or when the binary can't be read). The
     * FrankenPHP zip ships no redis, so this is how phpredis gets there.
     */
    pecl: () => Promise<{
      build: { version: string; variantKey: string; zendModuleApi: string } | null;
      packages: {
        peclName: string;
        label: string;
        iniName: string;
        dllPresent: boolean;
        enabled: boolean;
        /** What the DLL needs from the machine itself (Oracle client, ODBC driver). */
        requires?: string;
      }[];
    }>;
    /** Download, verify and enable a PECL extension for FrankenPHP. */
    installPecl: (peclName: string) => Promise<{
      available: string[];
      enabled: string[];
      builtin: string[];
      usingDefaults: boolean;
    }>;
  };
  mysql: {
    getSettings: (version?: string) => Promise<unknown>;
    saveSettings: (
      patch: Record<string, string | number | boolean>,
      version?: string,
    ) => Promise<unknown>;
    openIni: (version?: string) => Promise<void>;
    /** Restart the main server, or `version`'s extra instance when it isn't the active one. */
    restart: (version?: string) => Promise<unknown>;
    /** Start one version: the active one is the main server, any other an extra instance (#105). */
    startVersion: (version: string) => Promise<unknown>;
    stopVersion: (version: string) => Promise<unknown>;
    /**
     * May the main server's data folder be re-initialized? Only when MySQL is
     * stopped and the folder has no user schema (a fresh install that never came
     * up). `guide` is the manual recovery text when it may NOT.
     */
    freshRepairCheck: () => Promise<{
      dataDir: string;
      running: boolean;
      userData: string[] | null;
      eligible: boolean;
      lastError?: string;
      guide?: string;
      /**
       * The server's own programs can't run (a missing file, a DLL that doesn't load): never
       * `eligible`, a new data folder can't help. `reinstall`: `reinstallFiles` can.
       */
      program?: { message: string; version: string | null; reinstall: boolean };
    }>;
    /**
     * Bring back the active version's program files (its data folder and my.ini stay), then
     * start it. `version` names it for the install progress. The Rust engine only.
     */
    reinstallFiles?: (version: string) => Promise<{ version: string; started: boolean; error?: string }>;
    /** Move the (schema-less) data folder aside and initialize a new one; re-checks first. */
    reinitFreshDataDir: () => Promise<{ movedTo?: string; started: boolean; error?: string }>;
  };
  phpmyadmin: {
    getSettings: (version?: string) => Promise<unknown>;
    saveSettings: (
      patch: Record<string, string | number | boolean>,
      version?: string,
    ) => Promise<unknown>;
    openConfig: (version?: string) => Promise<void>;
  };
  nginx: {
    getSettings: (version?: string) => Promise<unknown>;
    saveSettings: (
      patch: Record<string, string | number | boolean>,
      version?: string,
    ) => Promise<unknown>;
    openConf: (version?: string) => Promise<void>;
    restart: () => Promise<unknown>;
  };
  ports: {
    get: () => Promise<ServicePorts>;
    set: (patch: Partial<ServicePorts>) => Promise<unknown>;
    /** The next free port for a database or cache (new app only). `port` is null when none is free. */
    suggest?: (key: keyof ServicePorts) => Promise<{ key: string; current: number; port: number | null }>;
    /** The same for a web server's HTTP/HTTPS pair; `patch` (for `set`) moves only what is taken, null when nothing can. */
    suggestWeb?: (id: 'nginx' | 'apache' | 'caddy' | 'frankenphp') => Promise<{ key: string; current?: number[]; http: number; https: number; patch: Partial<ServicePorts> | null }>;
    /** The program outside EnvKit on a port; `keep` is why it can't be closed (new app only). */
    holder?: (port: number) => Promise<PortHolder>;
    /** Close that program (`exe` and `pid` as `holder` gave them); rejects with the reason when it stays. */
    close?: (port: number, exe: string, pid?: number) => Promise<{ closed: { pid: number; exe: string }[] }>;
    /** Stop the foreign process holding the web ports (dashboard "Stop it" button). */
    stopConflict: () => Promise<{ stopped: boolean; process?: string; pid?: number; error?: string }>;
  };
  /** Actions for the tray popover window. */
  tray: {
    open: (route: string) => Promise<void>;
    hide: () => Promise<void>;
    quit: () => Promise<void>;
    /**
     * The tray menu's texts in the app's language (Tauri shell; envkit-releases #223). `runningOf`
     * keeps `{{running}}`/`{{total}}`, `failedCount` `{{n}}`. Electron's menu stays English.
     */
    setLabels: (labels: TrayLabels) => Promise<void>;
  };
  /** Database admin UIs: pgAdmin (PostgreSQL) and mongo-express (MongoDB). */
  adminUi: {
    status: () => Promise<{
      pgadmin: { enabled: boolean; installed: boolean; hostname: string; port: number; state: string };
      mongoExpress: {
        enabled: boolean;
        installed: boolean;
        hostname: string;
        port: number;
        state: string;
      };
    }>;
    setPgAdmin: (enabled: boolean) => Promise<unknown>;
    setMongoExpress: (enabled: boolean) => Promise<unknown>;
    /** phpMyAdmin is served by the web server; enabling re-resolves its docroot (#115). */
    setPhpMyAdmin: (enabled: boolean) => Promise<{ enabled: boolean; hostname: string; url: string }>;
    /** Steps of a running setPgAdmin/setMongoExpress enable (English engine text; see tEngine). */
    onProgress: (callback: (p: AdminUiProgress) => void) => () => void;
  };
  /**
   * Monitor page: every process EnvKit started (services, site processes, the
   * app's own Electron processes) with memory + CPU, grouped, plus totals.
   * One OS process listing per call (PowerShell on Windows): poll gently.
   */
  monitor: {
    processes: () => Promise<ProcessMonitorReport>;
    /** End one listed process and what it started; `started` as the report gave it. */
    endProcess?: (pid: number, started: string) => Promise<EndProcessResult>;
  };
  /** Scheduled tasks (cron jobs) managed by EnvKit's in-app scheduler. */
  cron: {
    list: () => Promise<CronJobView[]>;
    save: (job: CronJobInput) => Promise<CronJobView>;
    remove: (id: string) => Promise<void>;
    setEnabled: (id: string, enabled: boolean) => Promise<void>;
    run: (id: string) => Promise<void>;
    tailLog: (id: string, lines?: number) => Promise<string>;
    /** Empty a cron job's captured output log. */
    clearLog: (id: string) => Promise<void>;
  };
  /** Project blueprints — create a site from a user-kept zip in one step. */
  blueprints: {
    list: () => Promise<Blueprint[]>;
    add: (input: {
      name: string;
      zipPath: string;
      kind?: BlueprintKind;
      createDatabase?: boolean;
      dbNameTemplate?: string;
      postCreate?: string;
      id?: string;
    }) => Promise<Blueprint>;
    update: (input: {
      id: string;
      name: string;
      zipPath: string;
      kind?: BlueprintKind;
      createDatabase?: boolean;
      dbNameTemplate?: string;
      postCreate?: string;
    }) => Promise<Blueprint>;
    remove: (id: string) => Promise<void>;
    inspect: (zipPath: string) => Promise<BlueprintInspectResult>;
    /** `opId` lets sitesActions.cancelCreate stop it. */
    createSite: (
      blueprintId: string,
      options: BlueprintCreateOptions,
      opId?: string,
    ) => Promise<
      | { cancelled?: undefined; sites: unknown; status: unknown; blueprint: BlueprintCreateResult }
      | CreateCancelledResult
    >;
  };
  databases: {
    /** Connection details for installed DB engines + a ready-to-paste .env block. */
    connections: () => Promise<{
      mysql: { installed: boolean; host: string; port: number; username: string; password: string } | null;
      postgres: { installed: boolean; host: string; port: number; username: string; password: string } | null;
      mongodb: { installed: boolean; host: string; port: number; uri: string } | null;
      redis: { installed: boolean; host: string; port: number; password: string } | null;
      env: string;
    }>;
    /** Fast metadata-only snapshot (no SHOW DATABASES / psql / mongo probes). */
    shell: () => Promise<DatabasesOverview>;
    /** Live database/user lists for one engine (progressive Databases page load). */
    engineDetails: (engine: DbEngine, instance?: string) => Promise<DbEngineDetails>;
    /** Full overview (all engines) — prefer shell + engineDetails for the UI. */
    overview: () => Promise<DatabasesOverview>;
    /** Save (or clear with '') the root password EnvKit's MySQL/MariaDB tools send (MYSQL_PWD). */
    setMysqlRootPassword: (password: string) => Promise<{ saved: boolean }>;
    /** Whether a MySQL/MariaDB root password is saved. */
    hasMysqlRootPassword: () => Promise<boolean>;
    /** Create a database on the given engine; returns refreshed lists for that engine. */
    create: (engine: DbEngine, name: string, instance?: string) => Promise<DbEngineDetails>;
    /**
     * Drop a database on the given engine; returns refreshed lists for that engine. With `snapshotFirst`
     * (MySQL/MariaDB, PostgreSQL) a snapshot is written before (`snapshotId`), and nothing is dropped
     * when that fails.
     */
    drop: (engine: DbEngine, name: string, instance?: string, snapshotFirst?: boolean) => Promise<DbEngineDetails & { snapshotId?: string | null }>;
    /** Dedicated users of a MySQL/MariaDB or PostgreSQL server. */
    users: (engine: DbEngine, instance?: string) => Promise<DbUsersOverview>;
    /** Create a user with access to the chosen databases. */
    createUser: (engine: DbEngine, input: NewDbUser, instance?: string) => Promise<DbUsersChange>;
    /** Change a user's password and/or which databases it can access. */
    updateUser: (engine: DbEngine, name: string, patch: DbUserPatch, instance?: string) => Promise<DbUsersChange>;
    /** Delete a user (system accounts are refused). */
    deleteUser: (engine: DbEngine, name: string, instance?: string) => Promise<DbUsersChange>;
    /** Desktop DB clients (HeidiSQL / TablePlus) detected on this machine. */
    listClients: () => Promise<
      {
        id: 'heidisql' | 'tableplus' | 'tablepro';
        name: string;
        available: boolean;
        installable: boolean;
        engines: DbEngine[];
        /** Opens straight into one database (TablePlus). */
        opensDatabase: boolean;
      }[]
    >;
    /** Launch a desktop DB client connected to the engine's local server (on `database` when given). */
    openClient: (engine: DbEngine, clientId: 'heidisql' | 'tableplus' | 'tablepro', database?: string, instance?: string) => Promise<void>;
    /** Download + install a bundleable client (HeidiSQL); returns the refreshed list. */
    installClient: (clientId: 'heidisql' | 'tableplus' | 'tablepro') => Promise<
      {
        id: 'heidisql' | 'tableplus' | 'tablepro';
        name: string;
        available: boolean;
        installable: boolean;
        engines: DbEngine[];
        opensDatabase: boolean;
      }[]
    >;
  };
  /**
   * The Databases page's Redis browser (EnvKit's own server on 127.0.0.1). Every
   * call answers with a result envelope; db is 0–15.
   */
  redisBrowser: {
    /** Key count, memory and hit ratio + the dbs that hold keys. */
    info: () => Promise<DataBrowserResult<RedisInfo>>;
    /** One page of keys (SCAN; plain text → `*text*`, `*` used as-is). */
    scan: (db: number, query: string, cursor?: string) => Promise<DataBrowserResult<RedisScanPage>>;
    /** A key's type, TTL and (capped) value. */
    get: (db: number, key: string) => Promise<DataBrowserResult<RedisKeyDetails>>;
    /** Write a key's whole value; `create` refuses an existing key, `replace` keeps its TTL. */
    set: (db: number, key: string, value: RedisWriteValue, mode: 'create' | 'replace') => Promise<DataBrowserResult<null>>;
    delete: (db: number, key: string) => Promise<DataBrowserResult<null>>;
    /** Seconds until expiry, or null to remove it. */
    expire: (db: number, key: string, seconds: number | null) => Promise<DataBrowserResult<null>>;
    flushDb: (db: number) => Promise<DataBrowserResult<null>>;
  };
  /**
   * The Databases page's MongoDB browser (EnvKit's own server on 127.0.0.1),
   * run by a worker that loads the downloaded driver module. Documents come back
   * as relaxed EJSON values, and as canonical EJSON text for the editor; they go in as EJSON text.
   */
  mongoBrowser: {
    status: () => Promise<MongoBrowserStatus>;
    /** Download + install the driver module; progress on onInstallProgress. */
    install: () => Promise<null>;
    onInstallProgress: (callback: (p: InstallProgressPayload) => void) => () => void;
    /** Databases, MongoDB's own (admin/config/local) hidden. */
    listDatabases: () => Promise<DataBrowserResult<string[]>>;
    listCollections: (db: string) => Promise<DataBrowserResult<string[]>>;
    /**
     * 50 documents from `skip`; filter is EJSON text ('' = all). `canonical` has the same
     * documents as canonical EJSON text, which keeps every type (relaxed turns 5.0 into 5).
     */
    find: (db: string, coll: string, filter: string, skip?: number) => Promise<DataBrowserResult<{ docs: Record<string, unknown>[]; canonical?: string[] }>>;
    count: (db: string, coll: string, filter: string) => Promise<DataBrowserResult<number>>;
    /** Resolves to the new `_id` (relaxed EJSON). */
    insert: (db: string, coll: string, doc: string) => Promise<DataBrowserResult<unknown>>;
    /** `id` is the `_id` as EJSON text. */
    replace: (db: string, coll: string, id: string, doc: string) => Promise<DataBrowserResult<null>>;
    /** Only these top-level fields: `set` is an EJSON object, `unset` the names that go away. */
    update: (db: string, coll: string, id: string, set: string, unset: string[]) => Promise<DataBrowserResult<null>>;
    delete: (db: string, coll: string, id: string) => Promise<DataBrowserResult<null>>;
  };
  postgres: {
    /** The active PostgreSQL's postgresql.conf (in its data folder) in the user's editor. */
    openConf: () => Promise<void>;
    /** pgvector files in this Postgres install (never touches databases). */
    pgvectorStatus: (version: string) => Promise<PgvectorStatus>;
    /**
     * Download + copy pgvector into this install; CREATE EXTENSION stays the user's choice.
     * Linux (new EnvKit): the distro package; `addRepository` only after the user agreed to
     * the `needsRepository` answer (adds apt.postgresql.org first).
     */
    installPgvector: (version: string, opts?: { addRepository?: boolean }) => Promise<PgvectorStatus>;
  };
  redis: {
    getSettings: () => Promise<{
      port: number;
      password: string;
      maxmemory: string;
      maxmemoryPolicy: string;
      appendonly: boolean;
      configPath: string;
      aclSupported: boolean;
    }>;
    saveSettings: (patch: {
      port?: number;
      password?: string;
      maxmemory?: string;
      maxmemoryPolicy?: string;
      appendonly?: boolean;
    }) => Promise<unknown>;
    openConf: () => Promise<void>;
    restart: () => Promise<unknown>;
  };
  memcached: {
    getSettings: () => Promise<{
      port: number;
      memoryMb: number;
      maxConnections: number;
    }>;
    saveSettings: (patch: {
      port?: number;
      memoryMb?: number;
      maxConnections?: number;
    }) => Promise<unknown>;
    /** Live `stats` from the running server; rejects when it is not reachable. */
    stats: () => Promise<MemcachedStatsSnapshot>;
    /** `flush_all` — invalidates every cached item. */
    flush: () => Promise<void>;
  };
  /** PATH-only runtimes: Go, Bun, Deno. */
  runtimeTool: {
    info: (id: string) => Promise<RuntimeToolInfoSnapshot>;
    /** First line of `<binary> version` / `--version`. */
    probe: (id: string) => Promise<string>;
    setOnPath: (id: string, onPath: boolean) => Promise<RuntimeToolInfoSnapshot>;
  };
  valkey: {
    getSettings: () => Promise<ValkeySettingsSnapshot>;
    /** Saves, and restarts Valkey if it was running. */
    saveSettings: (patch: { port?: number }) => Promise<ValkeySettingsSnapshot>;
  };
  typesense: {
    getSettings: () => Promise<TypesenseSettingsSnapshot>;
    /** Saves, and restarts Typesense if it was running. */
    saveSettings: (patch: {
      port?: number;
      peeringPort?: number;
      /** Replace the admin API key (projects must update TYPESENSE_API_KEY). */
      regenerateApiKey?: boolean;
    }) => Promise<TypesenseSettingsSnapshot>;
  };
  rustfs: {
    /** Endpoint, keys and the Laravel .env block. Generates the keys on first read. */
    getSettings: () => Promise<RustfsSettingsSnapshot>;
    /** New ports (restarts a running server) and/or the AWS_BUCKET it creates. */
    saveSettings: (patch: { port?: number; consolePort?: number; bucket?: string }) => Promise<RustfsSettingsSnapshot>;
  };
  opensearch: {
    getSettings: () => Promise<OpensearchSettingsSnapshot>;
    /** Ports, heap and the network switch; a running OpenSearch restarts. */
    saveSettings: (patch: { port?: number; transportPort?: number; heapMb?: number; lan?: boolean }) => Promise<OpensearchSettingsSnapshot>;
  };
  rabbitmq: {
    getSettings: () => Promise<RabbitmqSettingsSnapshot>;
    /** AMQP and management ports; a running RabbitMQ restarts. */
    saveSettings: (patch: { port?: number; managementPort?: number }) => Promise<RabbitmqSettingsSnapshot>;
  };
  tomcat: {
    getSettings: () => Promise<TomcatSettingsSnapshot>;
    /** Port, heap and Java version ('' = the active Java); a running Tomcat restarts. */
    saveSettings: (patch: { port?: number; heapMb?: number; java?: string }) => Promise<TomcatSettingsSnapshot>;
  };
  minio: {
    getSettings: () => Promise<{
      port: number;
      consolePort: number;
      accessKey: string;
      secretKey: string;
      publicBuckets: string[];
    }>;
    saveSettings: (patch: { publicBuckets: string[] }) => Promise<{
      publicBuckets: string[];
      applied: { bucket: string; outcome: string; error?: string }[];
    }>;
  };
  silo: {
    info: () => Promise<SiloInfo>;
    getSettings: () => Promise<SiloSettingsSnapshot>;
    saveSettings: (patch: { publicBuckets: string[] }) => Promise<{
      publicBuckets: string[];
      applied: { bucket: string; outcome: string; error?: string }[];
    }>;
    /** Stop MinIO, (install +) start SILO on MinIO's ports/data, verify buckets; rolls back on failure. */
    switchToSilo: () => Promise<S3SwitchOutcome>;
    /** The reverse, with the same verification and rollback. */
    switchToMinio: () => Promise<S3SwitchOutcome>;
  };
  mercure: {
    /** Values an app needs (MERCURE_URL / MERCURE_PUBLIC_URL / MERCURE_JWT_SECRET). Generates the secret on first read. */
    getSettings: () => Promise<MercureSettingsSnapshot>;
    /** New port (re-renders the mercure.test proxy) and/or a fresh JWT secret; restarts a running hub. */
    saveSettings: (patch: { port?: number; regenerateSecret?: boolean }) => Promise<MercureSettingsSnapshot>;
  };
  services: {
    catalog: () => Promise<unknown>;
    /** Rust app only: bytes to download per item id; null when the server doesn't say. */
    downloadSizes?: (items: { id: string; version?: string }[]) => Promise<Record<string, number | null>>;
    refresh: () => Promise<unknown>;
    pageExtras: () => Promise<{
      adminUi: {
        pgadmin: { enabled: boolean; installed: boolean; hostname: string; port: number; state: string };
        mongoExpress: {
          enabled: boolean;
          installed: boolean;
          hostname: string;
          port: number;
          state: string;
        };
      };
      connections: {
        mysql: { installed: boolean; host: string; port: number; username: string; password: string } | null;
        postgres: { installed: boolean; host: string; port: number; username: string; password: string } | null;
        mongodb: { installed: boolean; host: string; port: number; uri: string } | null;
        redis: { installed: boolean; host: string; port: number; password: string } | null;
        env: string;
      };
    }>;
    badges: () => Promise<{
      python: { installed: boolean; version: string | null };
      nvm: { installed: boolean; current: string | null } | null;
    }>;
    killCompeting: () => Promise<{ name: string; pid: number; path: string }[]>;
    cancelInstall: (serviceId: string) => Promise<boolean>;
    install: (serviceId: string, version: string) => Promise<unknown>;
    update: (serviceId: string, version: string) => Promise<unknown>;
    /** `version` removes just that version; omitted removes the active one. `opts.deleteData`
     *  deletes that version's own data folder instead of moving it aside (data services only). */
    uninstall: (serviceId: string, version?: string, opts?: { deleteData?: boolean }) => Promise<unknown>;
    /** What uninstalling a version does with its data, for the confirm (new app only). */
    uninstallPlan?: (serviceId: string, version?: string) => Promise<ServiceUninstallPlan>;
    installedVersions: (serviceId: string) => Promise<string[]>;
    versionInfo: (serviceId: string, version: string) => Promise<unknown>;
    setActive: (serviceId: string, version: string) => Promise<unknown>;
    /** Install a newer patch of an installed PHP branch, carry its settings, move its sites (#153). */
    updatePhpPatch: (
      from: string,
      to: string,
    ) => Promise<{ to: string; sitesMoved: number; carried: { ini: boolean; extensions: string[] } }>;
    /**
     * MySQL/MariaDB: make `to` the active server WITH the active `from`'s databases (an update
     * on the same line, or a newer line of the same family): `from`'s data folder is copied
     * (the old one stays as the backup), my.ini carried, mariadb-upgrade run; rolls back to
     * `from` on any failure. envkitd's services.carryMysqlData.
     */
    carryMysqlData?: (
      from: string,
      to: string,
    ) => Promise<{
      from: string;
      to: string;
      kind: 'patch' | 'line';
      backup: string;
      bytes: number;
      upgrade: string;
      /** my.ini lines the new server refused, commented out. */
      droppedOptions: string[];
      /** e.g. the accounts MySQL 8.4/9.x won't log in (mysql_native_password). */
      warnings: string[];
    }>;
    /** PostgreSQL: before an update/upgrade, the cluster's size and the free space, or why it is refused. envkitd only. */
    pgUpgradeCheck?: (from: string, to: string) => Promise<{ bytes?: number; files?: number; need?: number; free?: number | null; dataDir?: string; refused?: string }>;
    /** PostgreSQL update of the same major (18.4 → 18.7): the cluster copied, `to` active; rolls back on failure. envkitd only. */
    pgUpdateMinor?: (from: string, to: string) => Promise<PgMoveResult>;
    /** PostgreSQL major upgrade (18 → 19) with pg_upgrade (copy mode) or a dump; the old data is kept. envkitd only. */
    pgUpgradeMajor?: (from: string, to: string) => Promise<PgMoveResult>;
    /** The move's refusal (rejects) or its size and the free space (`free` null when unknown). */
    /** Discards an unfinished data move: the copy set aside, the target's own data put back, the record deleted. */
    discardMysqlCarry?: () => Promise<{ discarded: boolean; finished?: boolean; done?: string[]; notDone?: string[]; warnings?: string[]; kept?: string | null; keptUnsure?: boolean; note?: string }>;
    /** Stops the private upgrade server an unfinished data move left running on its copy. */
    stopMysqlCarryServer?: () => Promise<{ stopped: number }>;
    /** The move's size and the free space, or why it is refused (`blocking`: no switch to that version either). */
    carryMysqlCheck?: (
      from: string,
      to: string,
    ) => Promise<{ bytes?: number; files?: number; need?: number; free?: number | null; refused?: string; blocking?: boolean }>;
    /** Move the sites pinned to PHP `from` to the already-installed PHP `to` (#153). */
    movePhpSites: (from: string, to: string) => Promise<{ sitesMoved: number }>;
    onInstallProgress: (callback: (p: InstallProgressPayload) => void) => () => void;
  };
  sitesActions: {
    /** `starterKit` = optional Packagist package (e.g. laravel/react-starter-kit). */
    createLaravel: (
      name: string,
      starterKit?: string,
      targetDir?: string,
      opId?: string,
      /** Caller context for the site.create event (e.g. `{ source: 'onboarding' }`). */
      meta?: import('./analytics-events').SiteCreateMeta,
    ) => Promise<{ cancelled?: undefined; sites: unknown; status: unknown } | CreateCancelledResult>;
    /** Rust app only: what the one-click New Laravel project dialog needs (shared/laravel-setup.ts). */
    laravelCreatePlan?: () => Promise<import('./laravel-setup').LaravelCreatePlan>;
    /**
     * Rust app only: one-click Laravel — PHP/Composer/database (and Node for a kit) installed and
     * started when missing, create-project, .env, database, key:generate, migrate, frontend
     * build, served over HTTPS. A failure rolls back what it made and rejects.
     */
    createLaravelApp?: (
      name: string,
      options: import('./laravel-setup').LaravelCreateOptions,
      targetDir?: string,
      opId?: string,
    ) => Promise<
      | { cancelled?: undefined; sites: unknown; status: unknown; laravel: import('./laravel-setup').LaravelCreateResult }
      | CreateCancelledResult
    >;
    /** Rust app only: what the New Laravel (Rust) dialog needs (shared/laravel-rust.ts). */
    laravelRustCreatePlan?: () => Promise<import('./laravel-rust').LaravelRustCreatePlan>;
    /**
     * Rust app only: Laravel for Rust (beta) — the toolchain, Node, Git, the Laravel CLI and the
     * database made ready, `laravel new --rust`, .env, the first build, migrate, served by
     * `laravel dev`. A failure rolls back what it made and rejects.
     */
    createLaravelRust?: (
      name: string,
      options: { database: import('./laravel-setup').LaravelDb },
      targetDir?: string,
      opId?: string,
    ) => Promise<
      | { cancelled?: undefined; sites: unknown; status: unknown; laravelRust: import('./laravel-rust').LaravelRustCreateResult }
      | CreateCancelledResult
    >;
    /** Rust app only: what Prepare (Laravel for Rust) would do on an existing site. */
    laravelRustPreparePlan?: (name: string) => Promise<import('./laravel-rust').LaravelRustPreparePlan>;
    /** Rust app only: Prepare a Laravel for Rust site; .env changes only with `setEnv`, migrate only with `migrate`. */
    laravelRustPrepare?: (
      name: string,
      answers: { setEnv: boolean; migrate: boolean },
    ) => Promise<import('./laravel-rust').LaravelRustPrepareResult>;
    /** Rust app only: a Laravel for Rust site's migrate, route:list or release build. */
    laravelRustRun?: (
      name: string,
      action: import('./laravel-rust').LaravelRustAction,
    ) => Promise<import('./laravel-rust').LaravelRustRunResult>;
    /** Rust app only: what the New Laravel (Go) dialog needs (shared/laravel-go.ts). */
    laravelGoCreatePlan?: () => Promise<import('./laravel-go').LaravelGoCreatePlan>;
    /**
     * Rust app only: Laravel for Go (beta) — Go, Node, Git, the Laravel CLI and the database made
     * ready, `laravel new --go`, .env, go mod tidy, the first build, migrate, served by
     * `laravel dev`. A failure rolls back what it made and rejects.
     */
    createLaravelGo?: (
      name: string,
      options: { database: import('./laravel-setup').LaravelDb },
      targetDir?: string,
      opId?: string,
    ) => Promise<
      | { cancelled?: undefined; sites: unknown; status: unknown; laravelGo: import('./laravel-go').LaravelGoCreateResult }
      | CreateCancelledResult
    >;
    /** Rust app only: what Prepare (Laravel for Go) would do on an existing site. */
    laravelGoPreparePlan?: (name: string) => Promise<import('./laravel-go').LaravelGoPreparePlan>;
    /** Rust app only: Prepare a Laravel for Go site; .env changes only with `setEnv`, migrate only with `migrate`. */
    laravelGoPrepare?: (
      name: string,
      answers: { setEnv: boolean; migrate: boolean },
    ) => Promise<import('./laravel-go').LaravelGoPrepareResult>;
    /** Rust app only: a Laravel for Go site's migrate, route:list or release build. */
    laravelGoRun?: (
      name: string,
      action: import('./laravel-rust').LaravelRustAction,
    ) => Promise<import('./laravel-rust').LaravelRustRunResult>;
    /** Rust app only: what Prepare Laravel would do on an existing site. */
    laravelPreparePlan?: (name: string) => Promise<import('./laravel-setup').LaravelPreparePlan | import('./laravel-setup').LaravelPrepareNotLaravel>;
    /** Rust app only: Prepare Laravel; an existing .env changes only with `setEnv`, migrate only with `migrate`. */
    laravelPrepare?: (
      name: string,
      answers: { setEnv: boolean; migrate: boolean },
    ) => Promise<import('./laravel-setup').LaravelPrepareResult>;
    /** One-click WordPress: download + database + wp-config.php, optional auto-install (shared/wordpress.ts). */
    createWordPress: (
      name: string,
      options?: WordPressCreateOptions,
      targetDir?: string,
      opId?: string,
      meta?: import('./analytics-events').SiteCreateMeta,
    ) => Promise<
      | { cancelled?: undefined; sites: unknown; status: unknown; wordpress: WordPressCreateResult }
      | CreateCancelledResult
    >;
    /**
     * Rust app only: the WordPress releases New project → WordPress → Version offers. Never
     * rejects for being offline: `latest` is null and `versions` empty (the pinned one only).
     */
    wordpressVersions?: () => Promise<WordPressVersions>;
    /** New CodeIgniter 4 site (composer create-project codeigniter4/appstarter), then prepareCodeIgniter. */
    createCodeIgniter: (
      name: string,
      targetDir?: string,
      opId?: string,
    ) => Promise<
      | { cancelled?: undefined; sites: unknown; status: unknown; codeigniter: CodeIgniterCreateResult }
      | CreateCancelledResult
    >;
    /** Explicit "Prepare CodeIgniter": .env (base URL, MySQL, Mailpit SMTP) + the site's database. */
    prepareCodeIgniter: (name: string) => Promise<CodeIgniterPrepareResult>;
    /** New Roots Bedrock site (composer create-project roots/bedrock), then prepareBedrock. */
    createBedrock: (
      name: string,
      targetDir?: string,
      opId?: string,
    ) => Promise<
      | { cancelled?: undefined; sites: unknown; status: unknown; bedrock: BedrockCreateResult }
      | CreateCancelledResult
    >;
    /**
     * Rust app only (#269): a HydePHP static site (composer create-project hyde/hyde) shown live
     * through `php hyde serve`. No database. A failure rolls back.
     */
    createHyde?: (
      name: string,
      targetDir?: string,
      opId?: string,
    ) => Promise<{ cancelled?: undefined; sites: unknown; status: unknown; hyde: HydeResult } | CreateCancelledResult>;
    /** Overview → Prepare on a linked Hyde project: PHP, composer install when needed, live preview on. */
    prepareHyde?: (name: string) => Promise<{ sites: unknown; hyde: HydeResult }>;
    /**
     * Rust app only: packages installed when node_modules is missing, then the dev server on
     * (a Laravel app with Vite and no built assets: its build instead).
     */
    /** Rust app only: ask the site for its first page, waiting for a dev server that is starting. */
    check?: (name: string) => Promise<SiteCheck>;
    /** Writes the starter index.html into a site folder that has no start page. */
    addStartPage?: (name: string) => Promise<{ path: string }>;
    prepareNode?: (name: string) => Promise<{ sites: unknown; installed: boolean; built: boolean; serving: boolean }>;
    /**
     * Rust app only (#233): a Flarum forum / phpBB board in one click. PHP (a version the forum
     * supports), MariaDB, the web server (and Composer for Flarum) installed and started when
     * missing, the forum's PHP extensions turned on, its database created and its own installer
     * run with this admin account (password 8+ characters). A failure rolls back.
     */
    createFlarum?: (
      name: string,
      admin: ForumAdmin,
      targetDir?: string,
      opId?: string,
    ) => Promise<{ cancelled?: undefined; sites: unknown; status: unknown; forum: ForumCreateResult } | CreateCancelledResult>;
    createPhpbb?: (
      name: string,
      admin: ForumAdmin,
      targetDir?: string,
      opId?: string,
    ) => Promise<{ cancelled?: undefined; sites: unknown; status: unknown; forum: ForumCreateResult } | CreateCancelledResult>;
    /** Explicit "Prepare Bedrock": writes a missing .env (never edits an existing one) + creates the database. */
    prepareBedrock: (name: string) => Promise<BedrockPrepareResult>;
    /**
     * New empty project with a branded starter page: `starter` 'html' (default,
     * index.html) or 'php' (index.php that prints the PHP version).
     */
    createEmpty: (
      name: string,
      options?: import('./analytics-events').SiteCreateMeta & { starter?: 'html' | 'php' },
    ) => Promise<{ sites: unknown; status: unknown }>;
    /** Reverse-proxy site: hostname → 127.0.0.1:<port>, no project folder, no managed process. */
    createProxy: (name: string, port: number, domain?: string) => Promise<unknown>;
    /** Change a proxy site's target port. */
    setProxyPort: (name: string, port: number) => Promise<unknown>;
    /**
     * For other devices, over plain HTTP: the site's LAN ports (#190; the whole list, [] turns them
     * off), and whether it is the one site this computer's IP address opens. What is left out stays.
     */
    setLanPort: (name: string, change: { ports?: number[]; ip?: boolean }) => Promise<unknown>;
    /** Replace a site's proxy routes (path prefix → 127.0.0.1:<port>); [] removes them. */
    setProxyRoutes: (name: string, routes: import('./proxy-routes').ProxyRoute[]) => Promise<unknown>;
    /** Replace a site's custom log paths/globs (#143; [] removes them). Returns the site's custom sources now listed. */
    setLogPaths: (name: string, paths: string[]) => Promise<LogListEntry[]>;
    /** Pick a log file in a dialog; returns it relative to the site root (null when cancelled). */
    pickLogFile: (name: string) => Promise<string | null>;
    /** Scaffold a new Node/React/Next.js project (uses official scaffolders). */
    createNode: (
      name: string,
      framework: 'nextjs' | 'nuxtjs' | 'vite' | 'angular' | 'node',
      targetDir?: string,
      opId?: string,
      meta?: import('./analytics-events').SiteCreateMeta,
    ) => Promise<{ cancelled?: undefined; sites: unknown; status: unknown } | CreateCancelledResult>;
    /**
     * Cancel a create started with this `opId` (Laravel / WordPress / Node /
     * blueprint). False when it already finished — the create then resolves normally.
     */
    cancelCreate: (opId: string) => Promise<boolean>;
    linkExisting: (
      sourcePath: string,
      projectName?: string,
      meta?: import('./analytics-events').SiteCreateMeta,
    ) => Promise<{ sites: unknown; status: unknown }>;
    /**
     * Re-run the post-registration steps (apply, hosts + cert, dev servers) for an
     * already-registered site — the retry for a create/link that failed after
     * registering. Creates and registers nothing.
     */
    reprovision: (name: string) => Promise<{ sites: unknown; status: unknown }>;
    remove: (name: string) => Promise<unknown>;
    /** What "delete completely" would remove (folder + databases named by its config), #116. */
    deletePlan: (name: string) => Promise<import('./site-delete').SiteDeletePlan>;
    /** Remove the site and, on request, its folder and detected database(s). */
    deleteCompletely: (
      name: string,
      opts: { deleteFiles?: boolean; dropDatabases?: boolean },
    ) => Promise<import('./site-delete').SiteDeleteResult>;
    cloneGit: (url: string, name?: string, targetDir?: string) => Promise<unknown>;
    /** Default Laragon projects (www) folder if installed (else ''). */
    laragonDir: () => Promise<string>;
    /** Default Laragon install root if installed (else ''). */
    laragonRoot: () => Promise<string>;
    /** Detect a Laragon install (projects, PHP, Node, DB) for the onboarding wizard. */
    /** What a project folder needs to run, read from its files (new app only). */
    inspectProject?: (path: string) => Promise<ProjectInspection>;
    laragonDetect: (rootPath?: string) => Promise<LaragonDetected>;
    /** Bulk-import each subfolder of projectsDir as a site; rootPath = Laragon install root for PHP config. */
    migrateLaragon: (
      projectsDir: string,
      rootPath?: string,
      stopServices?: boolean,
    ) => Promise<{
      added: string[];
      skipped: string[];
      phpExtensions: string[];
      databases: string[];
      installedVersions: string[];
      dbNote?: string;
    }>;
    /** Detect a Laravel Herd install (parked sites + PHP builds), or null if not found. */
    herdDetect: () => Promise<HerdDetected | null>;
    /** Import parked/linked Herd sites; reuses migrateProgress events. */
    migrateHerd: () => Promise<HerdMigrateResult>;
    /** Detect an XAMPP install; rootPath = a picked folder, else the drives are searched. */
    xamppDetect: (rootPath?: string) => Promise<XamppDetected>;
    /** Import htdocs projects, PHP extensions and (optionally) databases from XAMPP; reuses migrateProgress events. */
    migrateXampp: (rootPath?: string, importDatabases?: boolean) => Promise<XamppMigrateResult>;
    /** Detect a WampServer install; rootPath = a picked folder, else every drive's \\wamp64 / \\wamp. */
    wampDetect: (rootPath?: string) => Promise<WampDetected>;
    /** Import vhosts/www projects, PHP extensions and (optionally) both engines' databases; reuses migrateProgress events. */
    migrateWamp: (rootPath?: string, importDatabases?: boolean) => Promise<WampMigrateResult>;
    /** Subscribe to migration progress messages; returns an unsubscribe fn. */
    onMigrateProgress: (callback: (message: string) => void) => () => void;
    setEnabled: (name: string, enabled: boolean) => Promise<unknown>;
    setFavorite: (name: string, favorite: boolean) => Promise<unknown>;
    /** File a site under a group title; null/empty = ungrouped. */
    setGroup: (name: string, group: string | null) => Promise<unknown>;
    /** Set the site's free-text notes (#154); null/empty clears them. */
    setNotes: (name: string, notes: string | null) => Promise<unknown>;
    /** Site Sleep: pause the site's background processes (rejects with the engine's reason). */
    sleep: (name: string) => Promise<unknown>;
    /** Wake a sleeping site; `minutes` (only 60) = back to sleep after an hour without visits. */
    wake: (name: string, minutes?: number) => Promise<unknown>;
    /** false = never suggest sleeping this site; true = suggest again (the default). */
    setSleepSuggest: (name: string, enabled: boolean) => Promise<unknown>;
    /** Rename a group for every site in it; `to = null` dissolves it. */
    renameGroup: (from: string, to: string | null) => Promise<unknown>;
    /**
     * Serve a git worktree of the site as its own site at `<branch>.<site host>`.
     * `ownDatabase` clone/empty creates `<parentDb>_<branch>` on the parent's
     * server and points the worktree's copied .env at it (default: shared).
     * `warnings`: `shared_redis_prefix` = the branch brought its own .env (never edited), and its
     * Redis keys are the parent's.
     */
    createWorktree: (
      name: string,
      branch: string,
      opts?: { ownDatabase?: WorktreeDbMode; replaceDatabase?: boolean },
    ) => Promise<{ site: string; hostname: string; ownDatabase?: WorktreeOwnDatabase; replacedSnapshot?: string; warnings?: string[] }>;
    /**
     * `allowPublic`: true = the user confirmed that the real internet names among them (shop.com)
     * open this site on this computer; false = save them without that. Left out, a real internet
     * name new to the site fails with code `PUBLIC_DOMAIN_NEEDS_CONFIRM`.
     */
    setDomain: (name: string, domain: string | null, aliases: string[], allowPublic?: boolean) => Promise<unknown>;
    /** Site → Configuration → Use on this computer: the site's real internet names open it here or not. */
    setPublicHosts: (name: string, enabled: boolean) => Promise<unknown>;
    setDocRoot: (name: string, docRoot: string | null) => Promise<unknown>;
    /** Move the site to another project folder (#170). */
    setRoot: (name: string, root: string) => Promise<unknown>;
    setRewrite: (
      name: string,
      patch: { rewrite?: 'laravel' | 'wordpress' | 'static' | 'spa' | 'thinkphp' | 'phpbb'; nginx_extra?: string; force_https?: boolean | null },
    ) => Promise<unknown>;
    /** Toggle user-owned (not regenerated) vhost for a site. */
    setCustomConfig: (name: string, enabled: boolean) => Promise<unknown>;
    openWebConfig: (name: string) => Promise<{ path: string }>;
    setPhpVersion: (name: string, version: string | null) => Promise<unknown>;
    /** Override a site's framework; null = back to disk auto-detection. */
    setFramework: (name: string, framework: SiteFramework | null) => Promise<unknown>;
    setReverb: (
      name: string,
      patch: { enabled?: boolean; port?: number | null },
    ) => Promise<unknown>;
    /** Laravel Octane: enable/disable, port, server (frankenphp | swoole | roadrunner), workers. */
    setOctane: (
      name: string,
      patch: {
        enabled?: boolean;
        port?: number | null;
        server?: 'frankenphp' | 'swoole' | 'roadrunner' | null;
        workers?: number | null;
      },
    ) => Promise<unknown>;
    setQueueWorkers: (
      name: string,
      workers: {
        id?: string;
        label?: string;
        enabled?: boolean;
        mode?: 'work' | 'listen';
        connection?: string;
        queue?: string;
        tries?: number;
        timeout?: number;
        sleep?: number;
        memory?: number;
        maxJobs?: number;
        processes?: number;
      }[],
    ) => Promise<unknown>;
    setScheduler: (name: string, patch: { enabled?: boolean }) => Promise<unknown>;
    /** Browser auto-refresh on file save (PHP sites, #128); `database` also reloads after dashboard writes, `skipAdmin` leaves the WordPress dashboard alone. */
    setLiveReload: (name: string, patch: { enabled?: boolean; database?: boolean; skipAdmin?: boolean }) => Promise<unknown>;
    /** FrankenPHP worker mode (non-Laravel PHP sites); null clears file/num. */
    setFrankenphpWorker: (
      name: string,
      patch: { enabled?: boolean; file?: string | null; num?: number | null },
    ) => Promise<unknown>;
    /** Laravel dev (`composer dev` inside EnvKit): the site's queue-listen worker + Vite process state. */
    laravelDev: (name: string) => Promise<LaravelDevStatus>;
    setLaravelDev: (name: string, enabled: boolean) => Promise<{ state: LaravelDevStatus }>;
    setProcesses: (
      name: string,
      processes: {
        id?: string;
        label?: string;
        enabled?: boolean;
        command?: string;
        cwd?: string;
        restart?: 'always' | 'on-failure' | 'never';
        env?: Record<string, string>;
      }[],
    ) => Promise<unknown>;
    /**
     * Replace the environment variables every command EnvKit starts for the site gets (never web
     * requests served by PHP). Running workers, processes and the dev server start again; when one
     * does not, the variables are saved all the same and the error names it.
     */
    setCommandEnv: (name: string, env: Record<string, string>) => Promise<Record<string, string>>;
    /** Configure a Node site's dev server (enable, port, npm script). */
    setDevServer: (
      name: string,
      patch: {
        enabled?: boolean;
        runtime?: 'node' | 'bun' | 'deno';
        port?: number | null;
        script?: string;
        mode?: 'dev' | 'prod';
        build_script?: string;
        start_script?: string;
        output_dir?: string;
        prod_port?: number | null;
      },
    ) => Promise<unknown>;
    /** Switch a single site between development and production serving. */
    setServeMode: (name: string, mode: 'dev' | 'prod') => Promise<unknown>;
    /** Switch ALL sites (and the global default) between dev and production. */
    setAllServeMode: (mode: 'dev' | 'prod') => Promise<{ buildFailed?: { site: string; error: string; log: string }[] }>;
    /** Run a site's production build (npm run build); returns the build status. */
    build: (name: string) => Promise<SiteBuildStatus>;
    /** Purge the site's server-side cache and rebuild it (prod). */
    clearCache: (name: string) => Promise<unknown>;
    /** Patch a site's TLS settings (local self-signed vs Let's Encrypt). */
    setSsl: (name: string, patch: Partial<SiteSslConfig>) => Promise<unknown>;
    /** Issue/renew a Let's Encrypt cert for a site's real domain. */
    issueLetsEncrypt: (
      name: string,
      opts: {
        challenge: 'http-01' | 'dns-01';
        email?: string;
        dnsProvider?: 'cloudflare' | 'manual';
        cloudflareToken?: string;
        staging?: boolean;
      },
    ) => Promise<unknown>;
    /** Subscribe to Let's Encrypt issuance progress (e.g. the manual TXT record). */
    onLeProgress: (callback: (payload: { name: string; message: string }) => void) => () => void;
  };
  site: {
    detail: (name: string) => Promise<unknown>;
    /**
     * Site Sleep: live process usage + last visit for EVERY registered site
     * (rssBytes 0 / no groups when nothing runs; lastVisit ISO or null).
     */
    usage: () => Promise<Record<string, SiteUsageReport>>;
    /** The site's own icon as a data URL: a favicon in the project, else its GitHub owner's avatar, else null. */
    icon: (name: string) => Promise<{ src: string | null; kind: 'favicon' | 'github' | null }>;
    openInExplorer: (name: string) => Promise<void>;
    openInEditor: (name: string) => Promise<void>;
    artisan: (name: string, args: string[]) => Promise<string>;
    /** Laravel Boost: state of `.ai/guidelines/envkit.md` (read-only). */
    boostGuidelineStatus: (name: string) => Promise<BoostGuidelineStatus>;
    /** Write `.ai/guidelines/envkit.md` and run `php artisan boost:update` (user-initiated only). */
    addBoostGuideline: (name: string) => Promise<AddBoostGuidelineResult>;
    resolveLog: (name: string) => Promise<string | null>;
    reverbStatus: (name: string) => Promise<unknown>;
    octaneStatus: (name: string) => Promise<unknown>;
    restartOctane: (name: string) => Promise<unknown>;
    stopOctane: (name: string) => Promise<unknown>;
    installOctane: (name: string, server?: string) => Promise<{ detail: unknown }>;
    onOctaneProgress: (callback: (message: string) => void) => () => void;
    /** The variables of `sitesActions.setCommandEnv`; not part of `detail`, they can be secrets. */
    commandEnv: (name: string) => Promise<Record<string, string>>;
    workersStatus: (name: string) => Promise<unknown>;
    restartQueueWorker: (name: string, workerId: string) => Promise<unknown>;
    restartScheduler: (name: string) => Promise<unknown>;
    restartProcess: (name: string, processId: string) => Promise<unknown>;
    stopProcess: (name: string, processId: string) => Promise<unknown>;
    startProcess: (name: string, processId: string) => Promise<unknown>;
    applyReverbEnv: (name: string) => Promise<unknown>;
    restartReverb: (name: string) => Promise<unknown>;
    installReverb: (name: string) => Promise<{ detail: unknown }>;
    onReverbProgress: (callback: (message: string) => void) => () => void;
    devServerStatus: (name: string) => Promise<unknown>;
    restartDevServer: (name: string) => Promise<unknown>;
    stopDevServer: (name: string) => Promise<unknown>;
    tinker: (name: string) => Promise<void>;
    tinkerEval: (name: string, code: string) => Promise<string>;
    envList: (name: string) => Promise<string[]>;
    envRead: (name: string, file: string) => Promise<string>;
    envWrite: (
      name: string,
      file: string,
      content: string,
    ) => Promise<{ path: string; backup: string | null }>;
    /** Filesystem-only git/GitHub status for a site (cheap; safe to poll live). */
    gitStatus: (name: string) => Promise<SiteGitStatus>;
    /** `git pull --ff-only` in the project folder; returns the git output. */
    gitPull: (name: string) => Promise<{ output: string }>;
    /** Full Git panel snapshot: status, branches, recent log. */
    gitOverview: (name: string) => Promise<SiteGitOverview>;
    /** Run a Git action (pull/push/fetch/stage/unstage/discardFile/commit/checkout/createBranch). */
    gitRun: (
      name: string,
      action:
        | 'pull'
        | 'push'
        | 'fetch'
        /** `fetch`, but resolves with git's output instead of throwing (silent refresh). */
        | 'fetchQuiet'
        /** `fetch`, never throwing, with `ok` set (the branch picker's throttled fetch). */
        | 'fetchTry'
        | 'stageAll'
        | 'stage'
        | 'unstage'
        | 'discardFile'
        | 'ignore'
        | 'commit'
        | 'checkout'
        | 'createBranch'
        /** `git branch -d` local branches whose upstream is gone (payload.branches, or all deletable ones). */
        | 'deleteGoneBranches'
        /** `git branch -D` ONE gone-upstream branch with unmerged commits (payload.branch), after a confirm. */
        | 'forceDeleteGoneBranch',
      payload?: { file?: string; message?: string; all?: boolean; branch?: string; branches?: string[] },
    ) => Promise<{ output: string; ok?: boolean; results?: GitBranchDeleteResult[] }>;
    /** The unified diff for one changed file (staged vs index, else working tree). */
    gitDiff: (name: string, file: string, staged: boolean) => Promise<string>;
    /** Draft a commit message from the changes with the AI agent connected on the AI page (no tools, no MCP). */
    generateCommitMessage: (name: string) => Promise<string>;
    /** "Explain with AI" for log lines from one of the site's logs (`source` names the log). */
    explainLogs: (name: string, source: string, lines: string) => Promise<{ agent: string; text: string }>;
    /** Current production-build status (idle/building/built/failed). */
    buildStatus: (name: string) => Promise<SiteBuildStatus>;
    /** Current per-site TLS/SSL config + Let's Encrypt status. */
    sslStatus: (name: string) => Promise<SiteSslConfig | undefined>;
    terminal: (name: string) => Promise<void>;
    devTerminal: (name: string) => Promise<void>;
    /** package.json scripts + the package manager the Scripts section runs them with. */
    scripts: (name: string) => Promise<SiteScriptsInfo>;
    /** Open a terminal at the site running one package.json script. */
    runScript: (name: string, script: string) => Promise<{ command: string }>;
    /** Run one package.json script inside the app; output via scriptRunOutput. */
    startScriptRun: (name: string, script: string) => Promise<ScriptRunInfo>;
    stopScriptRun: (name: string, script: string) => Promise<boolean>;
    /** The site's in-app script runs, newest first. */
    scriptRuns: (name: string) => Promise<ScriptRunInfo[]>;
    /**
     * Sites list dev control, keyed by site name (sites without package.json are
     * absent): Node dev server or the PHP site's `dev` script run, plus whether
     * the Scripts page has anything to run. In-memory + cached reads; cheap to poll.
     */
    devStatus: () => Promise<Record<string, SiteDevInfo>>;
    scriptRunOutput: (name: string, script: string) => Promise<{ info: ScriptRunInfo; text: string } | null>;
    /** Forget a finished run and its output. */
    clearScriptRun: (name: string, script: string) => Promise<void>;
    /** Open a terminal at the site running `<pm> install`. */
    installDeps: (name: string) => Promise<{ command: string }>;

    onCreateProgress: (
      callback: (payload: { name: string; message: string }) => void,
    ) => () => void;
  };
  /** Installed browsers EnvKit can open links in (Tauri app only). */
  browsers?: { list: () => Promise<{ id: string; name: string }[]> };
  /** macOS: installed terminal apps Site → Terminal can open (Tauri app only). */
  terminalApps?: { list: () => Promise<{ id: string; name: string }[]> };
  editors: {
    /** Installed code editors (only `available` ones are offered in Settings). */
    detect: () => Promise<{ id: string; name: string; available: boolean }[]>;
  };
  node: {
    nvmStatus: () => Promise<{
      installed: boolean;
      version: string | null;
      home: string | null;
      symlink: string | null;
      current: string | null;
      installedVersions: string[];
    }>;
    nvmInstallSelf: () => Promise<{ ok: boolean; output: string }>;
    nvmAvailable: () => Promise<{ version: string; lts: boolean }[]>;
    nvmInstall: (version: string) => Promise<{ ok: boolean; output: string }>;
    nvmUse: (version: string) => Promise<{ ok: boolean; output: string }>;
    nvmUninstall: (version: string) => Promise<{ ok: boolean; output: string }>;
    onNvmProgress: (callback: (line: string) => void) => () => void;
    /** npm / pnpm / yarn / bun availability for the active Node. */
    pmStatus: () => Promise<PackageManagersStatus>;
    /** Put the active Node's folder (where global pnpm / yarn live) on PATH; returns the new status. */
    pmAddToPath: () => Promise<PackageManagersStatus>;
    /** Install or update pnpm / yarn globally into the active Node (npm install --global). */
    pmInstall: (pm: 'pnpm' | 'yarn') => Promise<{ ok: boolean; output: string }>;
    onPmProgress: (callback: (line: string) => void) => () => void;
    /** A site's Node pin, what it resolves to, and the versions the picker offers. */
    siteInfo: (name: string) => Promise<SiteNodeInfo>;
    /**
     * Pin a site's Node version by writing its `.nvmrc` (null removes a bare-version
     * `.nvmrc`; a hand-written one or `.node-version` is left alone and it throws).
     */
    setSiteVersion: (name: string, version: string | null) => Promise<SiteNodeInfo>;
  };
  /** Mailpit inbox via its REST API (proxied through main). */
  mailpit: {
    list: (opts: { query?: string; start?: number; limit?: number }) => Promise<import('./mailpit-types').MailpitList>;
    /** null when Mailpit no longer has the message (deleted or lost since the list was fetched). */
    get: (id: string) => Promise<import('./mailpit-types').MailpitMessage | null>;
    headers: (id: string) => Promise<Record<string, string[]>>;
    /** Empty `ids` = every message. */
    markRead: (ids: string[]) => Promise<unknown>;
    /** Empty `ids` = the whole inbox. */
    delete: (ids: string[]) => Promise<unknown>;
    ports: () => Promise<{ ui: number; smtp: number }>;
    /** Desktop notification for new mail (default on). */
    getNotify: () => Promise<boolean>;
    setNotify: (on: boolean) => Promise<void>;
    /** Last unread count seen on Mailpit's event socket. */
    unread: () => Promise<number>;
    onNew: (callback: (p: { id: string; from: string; subject: string }) => void) => () => void;
    onStats: (callback: (p: { unread: number; total: number }) => void) => () => void;
    /** A notification was clicked — open this message. */
    onOpen: (callback: (p: { id: string }) => void) => () => void;
  };
  logs: {
    /** `size` is null when the file doesn't exist yet. */
    /** `logical` sources follow the newest file of a daily-rotated channel. */
    list: () => Promise<
      {
        id: string;
        label: string;
        kind: string;
        size?: number | null;
        path?: string;
        logical?: boolean;
        /** Custom sources (#143): owning site, matching pattern, where it was declared. */
        site?: string;
        pattern?: string;
        origin?: 'site' | 'project';
        truncated?: boolean;
        /** Last modified, epoch ms. */
        mtime?: number;
      }[]
    >;
    /** The last lines plus whether older history was cut off (`truncated`). */
    tail: (id: string, lines?: number) => Promise<LogTail>;
    resolveForService: (bundledId: string) => Promise<string | null>;
    open: (id: string, label: string, theme?: 'light' | 'dark') => Promise<void>;
    /** `fromOffset`: start from this byte (the end of a window read with `entries`). */
    follow: (id: string, fromOffset?: number) => Promise<void>;
    /** A window of the log parsed into entries (the last `maxBytes`, or around `anchor`). */
    entries: (id: string, opts?: { maxBytes?: number; anchor?: number }) => Promise<LogEntriesWindow>;
    /** Show the file in Finder / Explorer. */
    reveal: (id: string) => Promise<void>;
    /** Save a copy of the file; resolves with where it went, null when cancelled. */
    saveAs: (id: string) => Promise<string | null>;
    unfollow: (id: string) => Promise<void>;
    /** Truncate the log file to empty. */
    clear: (id: string) => Promise<void>;
    /** Clear every log (all services + all project logs). Skips logs locked by a
     * running service. Returns how many were cleared vs skipped. */
    clearAll: () => Promise<{ cleared: number; skipped: number }>;
    /** Delete the log file (it is recreated when its service/site next writes). */
    delete: (id: string) => Promise<void>;
    /**
     * Search the whole file(s) on disk (#143), on a worker thread. Matches are
     * whole entries with byte offsets; a new search with the same id replaces
     * the old one. Resolves with what was found when cancelled.
     */
    search: (
      searchId: string,
      ids: string[],
      request: { query: string; regex?: boolean; caseSensitive?: boolean; maxResults?: number },
    ) => Promise<LogSearchResult>;
    cancelSearch: (searchId: string) => Promise<boolean>;
    /** Whole lines around a byte offset (≤ 256 KB). */
    readRange: (id: string, offset: number, before: number, after: number) => Promise<LogRange>;
    onSearchProgress: (callback: (payload: LogSearchProgressPayload) => void) => () => void;
    onAppend: (callback: (payload: LogAppendPayload) => void) => () => void;
  };
  /** Windows elevation mode (#140): elevated by default, or run as the current user. */
  elevation: {
    status: () => Promise<ElevationStatus>;
    /** Persist (or clear) "run as current user"; takes effect on the next launch. */
    /**
     * `dataDirAccess` (Windows, elevated): whether the launching account was
     * granted Modify on the data dir, which an elevated session created (#140).
     */
    setRunAsUser: (
      on: boolean,
    ) => Promise<{ runAsUser: boolean; dataDirAccess?: 'granted' | 'failed' | 'unchanged' }>;
    /** Quit and start again in the chosen mode (un-elevated via the desktop shell when needed). */
    restartAsUser: () => Promise<void>;
  };
  window: {
    minimize: () => void;
    maximize: () => void;
    close: () => void;
    /** Reload this window from main (a renderer location.reload() is blocked as a navigation). */
    reload: () => void;
    relaunch: () => Promise<void>;
    /**
     * Tell main the app theme preference so the macOS vibrant-window material
     * follows it (nativeTheme.themeSource). 'system' hands the choice back to the
     * OS, which is also what lets the renderer's `prefers-color-scheme` follow
     * it. No-op off macOS (and on an opaque Windows window).
     */
    setTheme: (theme: 'light' | 'dark' | 'system') => void;
    /** Whether the main window is currently vibrant (macOS; always false elsewhere). */
    getVibrancy: () => Promise<boolean>;
    /**
     * Apply/remove the macOS vibrant material live. Returns the EFFECTIVE state
     * (the OS "Reduce transparency" preference can keep it off). Persist the
     * choice separately via settings.save({ general: { vibrancy } }).
     */
    setVibrancy: (on: boolean) => Promise<boolean>;
    /** Whether this machine can show the glass window at all (Windows needs 11 22H2+). */
    getGlassSupport: () => Promise<{
      available: boolean;
      reason?: 'platform' | 'windows-version' | 'reduced-transparency';
      windowsBuild?: number;
    }>;
    onVibrancy: (callback: (on: boolean) => void) => () => void;
    onMaximized: (callback: (maximized: boolean) => void) => () => void;
    /** Windows glass window only: minimized / hidden to the tray (true) or shown again (false). */
    onHidden: (callback: (hidden: boolean) => void) => () => void;
    /** Tray shortcuts navigate the renderer to a route. */
    onNavigate: (callback: (route: string) => void) => () => void;
    /**
     * macOS menu bar commands whose work is in the page (Edit → Find, Paste and Match Style;
     * View → Refresh, Back, Forward): desktop/src/app_menu.rs. Tauri shell only.
     */
    onCommand?: (callback: (command: 'find' | 'pastePlain' | 'refresh' | 'back' | 'forward') => void) => () => void;
  };
  bootstrap: {
    onPhase: (callback: (phase: BootstrapPhase) => void) => () => void;
    onDone: (callback: (payload?: { error?: string }) => void) => () => void;
  };
  /**
   * Subscribe to "engine state changed outside the UI" pushes (e.g. an AI client
   * added a site over MCP); returns an unsubscribe fn. The renderer re-pulls
   * status + sites so changes appear without an app restart.
   */
  onExternalChange: (callback: () => void) => () => void;
  env: {
    info: () => Promise<{
      candidates: { id: string; label: string; path: string; service: string }[];
      selected: string[];
      paths: string[];
      /** Which PATH EnvKit writes: per-user or system-wide (Machine). */
      scope: 'user' | 'machine';
    }>;
    sync: () => Promise<{ ok: boolean; enabled: boolean; paths: string[]; message: string }>;
    /** Tick these Environment Path candidates and resync. Only adds; returns the ids now on PATH. */
    addToPath: (ids: string[]) => Promise<{ onPath: string[] }>;
    restart: (openTerminal?: boolean) => Promise<{
      ok: boolean;
      enabled: boolean;
      paths: string[];
      message: string;
      broadcast: boolean;
      openedNewTerminal: boolean;
    }>;
    /**
     * Windows: the classic EnvKit's own folders still in the SYSTEM Path (read before the user
     * Path, so they win over the versions picked in the app). `entry` is the line as written.
     */
    machinePath: () => Promise<{ supported: boolean; entries: { entry: string; path: string; exists: boolean }[] }>;
    /** Remove exactly these System Path lines through the elevated helper (one UAC prompt). */
    cleanMachinePath: (entries: string[]) => Promise<{
      supported: boolean;
      removed: string[];
      entries: { entry: string; path: string; exists: boolean }[];
    }>;
  };
  runtime: {
    /** Download + launch the All-in-One Runtimes installer (elevated). Windows-only. */
    installAioRuntimes: () => Promise<boolean>;
    /**
     * EnvKit's own install of the Microsoft Visual C++ runtime on the user's click (Windows):
     * `min` is the runtime the failure names ("14.50"). Its steps arrive on `onProgress`.
     * New app only.
     */
    installVcRedist?: (min?: string) => Promise<VcRedistResult>;
    /**
     * Steps of EnvKit's own install of the Microsoft Visual C++ runtime (Windows), which runs
     * when PHP or a database fails to start for lack of it. New app only.
     */
    onProgress?: (callback: (p: RuntimeProgress) => void) => () => void;
  };
  shell: {
    openExternal: (url: string) => Promise<void>;
    /** The clipboard's text through the shell (the webview may not read it). New app only. */
    readClipboard?: () => Promise<string>;
    /** A clipboard image saved as a local PNG; its path, or null when the clipboard has no image. New app only. */
    saveClipboardImage?: () => Promise<string | null>;
  };
  locales: {
    /** Publish the locales folder (README + template) and return user `<code>.json` bundles. */
    setup: (
      enTranslation: Record<string, unknown>,
    ) => Promise<
      Array<{ code: string; label: string; dir: 'ltr' | 'rtl'; translation: Record<string, unknown> }>
    >;
    /** Open the user locales folder in the OS file manager. */
    openFolder: () => Promise<void>;
  };
  diagnostics: {
    /** Forward a renderer-side error to the main-process app.log file. */
    report: (error: RendererErrorReport) => void;
    /** Reveal the app.log error file in the OS file manager. */
    openLog: () => Promise<void>;
    /** Absolute path to the app.log file (null if it can't be resolved). */
    logPath: () => Promise<string | null>;
  };
  composer: {
    status: () => Promise<ComposerToolStatus>;
    install: () => Promise<ComposerToolStatus>;
  };
  /** PIE — the modern PHP extension installer (php/pie), launched via the active PHP. */
  pie: {
    status: () => Promise<{ installed: boolean; dir: string; pharPath: string }>;
    install: () => Promise<{ installed: boolean; dir: string; pharPath: string }>;
  };
  /** On-demand Xdebug: is it present for the default PHP; fetch it (Windows). */
  xdebug: {
    status: () => Promise<XdebugStatus>;
    install: () => Promise<XdebugStatus>;
  };
  share: {
    /**
     * Start sharing this site through `request.provider` (default EnvKit Share).
     * Other shared sites are unaffected; this site's current share, if any, is
     * stopped first. `auth` omitted keeps the site's stored password setting;
     * `{ enabled: false }` removes it. A quick tunnel refuses a password or a
     * subdomain.
     */
    start: (name: string, request?: ShareStartRequest) => Promise<ShareState>;
    /** Rust app only: what a share of the site hides and what stays open. Absent in the classic app. */
    check?: (name: string) => Promise<ShareCheck>;
    /** The site's stored share login (to prefill the dialog), or null when it has none. */
    getAuth: (name: string) => Promise<ShareAuthCredentials | null>;
    /** Stop one site's share, or every share when no name is given. */
    stop: (name?: string) => Promise<void>;
    state: () => Promise<ShareState[]>;
    /** Rust app only: shares that did not come back after an update. Absent in the classic app. */
    resumeNotices?: () => Promise<ShareResumeNotice[]>;
    resumeDismiss?: (name: string) => Promise<void>;
    /** Your own domain: the user's Cloudflare connection. The token only ever goes in. */
    ownDomain: {
      status: () => Promise<OwnDomainStatus>;
      /** Check a token and store it encrypted. Returns the domains it can see. */
      connect: (token: string) => Promise<OwnDomainZone[]>;
      /** Forget the token here. It stays valid at Cloudflare until the user deletes it. */
      disconnect: () => Promise<void>;
      zones: () => Promise<OwnDomainZone[]>;
      /** Try again to remove what earlier shares left. Returns what is still left. */
      retry: () => Promise<OwnDomainPending[]>;
    };
    /** Reserve a subdomain without starting a tunnel. */
    claimName: (subdomain: string) => Promise<{ subdomain: string; hostname: string }>;
    /** Subdomains this installation holds, so the user can see and free them. */
    listNames: () => Promise<ReservedNames>;
    releaseName: (subdomain: string) => Promise<void>;
    /** Pushed on every state change, so no page needs to poll for it. */
    onChanged: (callback: (states: ShareState[]) => void) => () => void;
  };
  /**
   * Reach `.test` sites from other devices on the LAN (hosts entries + local CA).
   * Read-only apart from exporting the CA certificate.
   */
  lan: {
    info: (siteName?: string) => Promise<LanShareInfo>;
    /** Copy the local CA to a path (save dialog when omitted). */
    exportCa: (targetPath?: string) => Promise<{
      ok: boolean;
      path?: string;
      canceled?: boolean;
      error?: string;
    }>;
  };

  /** Per-site file + database backup / restore (local zip archives). */
  backup: {
    create: (
      name: string,
      opts?: { destDir?: string },
    ) => Promise<SiteBackupCreateResult>;
    list: (name: string) => Promise<SiteBackupListItem[]>;
    restore: (
      name: string,
      zipPath: string,
      opts: { files: boolean; databases: boolean },
    ) => Promise<SiteBackupRestoreResult>;
    remove: (zipPath: string) => Promise<void>;
    openFolder: (name: string) => Promise<void>;
    /** The database a backup of the site includes, and the ones that can be chosen. */
    database: (name: string) => Promise<SiteBackupDatabaseInfo>;
    /**
     * Saves the database to include when the project's config names none or only a
     * DATABASE_URL: a database, 'none' (files only), or null to clear the saved choice.
     */
    setDatabase: (name: string, choice: SiteBackupDatabaseChoice) => Promise<SiteBackupDatabaseInfo>;
    onProgress: (callback: (event: BackupProgressEvent) => void) => () => void;
    /** The site's automatic backup; `check` also looks whether its folder is there (takes up to 5 s). */
    schedule: (name: string, opts?: { check?: boolean }) => Promise<SiteBackupSchedule>;
    /** A picked folder gets a folder with the site's name for the backups. */
    setSchedule: (name: string, patch: SiteBackupSchedulePatch) => Promise<SiteBackupSchedule>;
    /** An automatic backup started or ended, or its settings changed. Without a site: the window was reconnected and may have missed some. */
    onScheduleChanged: (callback: (event: { site?: string }) => void) => () => void;
  };

  /**
   * Per-database snapshots (MySQL/MariaDB + PostgreSQL): a logical dump kept at
   * `<dataDir>/snapshots/<engine>/<database>/`. `instance` is an extra MySQL/MariaDB
   * version (#105); omit it for the main server. Restore drops and replaces the
   * database on that server.
   */
  dbSnapshots: {
    /** Every database this server has snapshots of, also dropped ones. Absent from the classic app. */
    databases?: (engine: DbEngine, instance?: string) => Promise<DbSnapshotDatabase[]>;
    list: (engine: DbEngine, database: string, instance?: string) => Promise<DbSnapshotInfo[]>;
    create: (engine: DbEngine, database: string, instance?: string) => Promise<DbSnapshotInfo>;
    /** Every database of a server (`envkit snapshot`); `keep`: how many of these copies stay. Absent from the classic app. */
    createAll?: (engine: DbEngine, opts?: { instance?: string; keep?: number }) => Promise<DbSnapshotAllResult>;
    restore: (
      engine: DbEngine,
      database: string,
      id: string,
      opts: { instance?: string; safetySnapshot: boolean },
    ) => Promise<DbSnapshotRestoreResult & { details: DbEngineDetails }>;
    remove: (engine: DbEngine, database: string, id: string, instance?: string) => Promise<void>;
    openFolder: (engine: DbEngine, database: string) => Promise<void>;
  };
  /**
   * Export one database (MySQL/MariaDB + PostgreSQL) to a `.sql` file: asks
   * where to save it, then dumps from the server named by `instance` (omit for
   * the main server). `canceled` when the user closed the save dialog.
   */
  dbExport: {
    run: (
      engine: DbEngine,
      database: string,
      instance?: string,
    ) => Promise<{ canceled: true } | { canceled: false; path: string; size: number }>;
  };
  /**
   * Databases → ⋯ → ER diagram (MySQL/MariaDB + PostgreSQL): the structure of one
   * database, no data, from EnvKit's running server (`mysqldump --no-data` / `pg_dump
   * --schema-only`). `dialect` is the bundled diagram tool's own name for it. The Rust app
   * only: absent in the classic (Electron) app, so the UI offers it only where it exists.
   */
  dbSchema?: {
    get: (engine: DbEngine, database: string, instance?: string) => Promise<{ sql: string; dialect: 'mysql' | 'postgres' }>;
    /**
     * ER diagram → Open in browser: reads the structure the same way and registers it with the
     * daemon's local diagram server (127.0.0.1); returns a one-time link for `shell.openExternal`.
     * The schema stays in the server, not the link.
     */
    openUrl?: (engine: DbEngine, database: string, theme: 'dark' | 'light', instance?: string) => Promise<{ url: string }>;
  };
  /**
   * Import a `.sql` / `.sql.gz` file into one database (MySQL/MariaDB +
   * PostgreSQL) on the server named by `instance` (omit for the main server).
   * A missing database is created; an existing one gets a safety snapshot
   * first unless `safetySnapshot` is false.
   */
  dbImport: {
    run: (
      engine: DbEngine,
      database: string,
      filePath: string,
      opts: { instance?: string; safetySnapshot: boolean },
    ) => Promise<DbImportResult & { details: DbEngineDetails }>;
    onProgress: (callback: (event: DbImportProgressEvent) => void) => () => void;
  };
  /**
   * The project's committed envkit.json: what it asks for vs the site's current
   * setup, applying it on an explicit request, and exporting the setup to it.
   */
  projectConfig: {
    plan: (name: string) => Promise<ProjectConfigPlan>;
    /**
     * Apply the selected plan item keys (default: every item in state "change" except global,
     * shared, public-domain and command items). A process item with a `command` applies only when
     * its exact `confirm` text (command + cwd/env) is in `commands`, which the user confirmed.
     */
    apply: (name: string, opts?: { items?: string[]; commands?: string[] }) => Promise<ProjectConfigApplyResult>;
    /** The steps of a running apply that installs services ("Redis: Downloading… 3 MB / 8 MB"). */
    onApplyProgress?: (callback: (event: { site: string; message: string }) => void) => () => void;
    /** Write <root>/envkit.json; refuses to replace an existing file unless `overwrite`. */
    export: (name: string, opts?: { overwrite?: boolean }) => Promise<ProjectConfigExportResult>;
    /** Open <root>/envkit.json in the preferred editor. */
    openFile: (name: string) => Promise<void>;
    /**
     * Run one envkit.json task after the user saw its commands. `commands` are
     * the ones shown: a file edited since then is refused. Resolves when the
     * task ends; output streams through `onTaskOutput`.
     */
    runTask: (name: string, task: string, commands: string[]) => Promise<ProjectTaskResult>;
    /** Cancel a running task (kills the running command's process tree). */
    cancelTask: (name: string, task: string) => Promise<boolean>;
    onTaskOutput: (callback: (event: ProjectTaskOutputEvent) => void) => () => void;
  };
  cmder: {
    status: () => Promise<CmderInfo>;
    install: () => Promise<CmderInfo>;
    open: () => Promise<void>;
    relink: () => Promise<{ ok: boolean; linked: boolean }>;
    /** Use an existing Cmder folder (with Cmder.exe and vendor\init.bat) instead of EnvKit's copy. */
    link: (path: string) => Promise<CmderInfo>;
    /** Back to EnvKit's own copy; the linked folder is left as it is. */
    unlink: () => Promise<CmderInfo>;
    /** "Also use EnvKit's tools when I open Cmder myself": adds/removes EnvKit's profile.d files in the linked Cmder. */
    setOwnLaunch: (on: boolean) => Promise<CmderInfo>;
    onProgress: (callback: (message: string) => void) => () => void;
    /** Whether Windows Terminal is installed (enables the WT profile button). */
    wtStatus: () => Promise<{ installed: boolean; settingsPaths: string[] }>;
    /** Add the "Cmder (EnvKit)" profile to Windows Terminal's settings.json. */
    addToWindowsTerminal: () => Promise<{ ok: boolean; updated: number; message?: string }>;
    /** The user's aliases from user_aliases.cmd (requires Cmder to be installed). */
    listAliases: () => Promise<CmderAliasInfo[]>;
    /** Add or rewrite an alias; returns the updated list. New Cmder tabs pick it up. */
    saveAlias: (name: string, command: string) => Promise<CmderAliasInfo[]>;
    removeAlias: (name: string) => Promise<CmderAliasInfo[]>;
  };
  python: {
    status: () => Promise<{
      installed: boolean;
      exe: string | null;
      version: string | null;
      source: 'system' | null;
    }>;
  };
  /** Rust app only (#212); the classic Electron app has no Git profiles. */
  gitProfiles?: {
    list: () => Promise<GitProfileList>;
    save: (profile: GitProfile) => Promise<GitProfileList>;
    remove: (id: string) => Promise<GitProfileList>;
    /** A new ed25519 key in ~/.ssh (never overwriting a file). */
    generateKey: (label: string, comment?: string) => Promise<{ path: string; publicKey: string }>;
    siteIdentity: (name: string) => Promise<SiteGitIdentity>;
    applyToSite: (name: string, id: string) => Promise<SiteGitIdentity>;
    revertSite: (name: string) => Promise<{ keys: { key: string; restored: boolean; value: string | null }[]; identity: SiteGitIdentity }>;
    /** Without confirm: only the before/after of ~/.gitconfig. */
    setDefault: (id: string, confirm?: boolean) => Promise<GitDefaultResult>;
    clearDefault: (confirm?: boolean) => Promise<GitDefaultResult>;
  };
  git: {
    status: () => Promise<GitInfo>;
    install: () => Promise<GitInfo>;
    onProgress: (callback: (message: string) => void) => () => void;
    /** Whether "Git Bash Here" is registered in the Explorer right-click menu. */
    contextMenuStatus: () => Promise<boolean>;
    /** Add/remove the "Git Bash Here" context-menu entry; returns the new state. */
    setContextMenu: (enable: boolean) => Promise<boolean>;
  };
  /** Debug window: stream dump()/dd(), queries, mail, views, events, jobs, HTTP. */
  /** AI Ops bots: Detective, Doctor, Packer (src/engine/ai-ops). */
  aiops: AiOpsAPI;
  debug: {
    status: (name: string) => Promise<DebugStatus>;
    setEnabled: (name: string, on: boolean) => Promise<void>;
    setPassthrough: (name: string, on: boolean) => Promise<void>;
    setSlowMs: (name: string, ms: number) => Promise<void>;
    setCaptureWorkers: (name: string, on: boolean) => Promise<void>;
    installCollector: (name: string) => Promise<CollectorStatus>;
    removeCollector: (name: string) => Promise<CollectorStatus>;
    tail: (
      name: string,
      query?: { branch?: string; type?: DebugEvent['type']; limit?: number },
    ) => Promise<DebugEvent[]>;
    branches: (name: string) => Promise<string[]>;
    clear: (name: string, branch?: string) => Promise<void>;
    onEvent: (callback: (event: DebugEvent) => void) => () => void;
  };
  /**
   * Dumps page: dump()/dd() from any PHP site, captured through a php.ini
   * auto_prepend_file (no project code). Live rows arrive on `debug.onEvent`
   * with `type === 'dump'`.
   */
  dumps: {
    status: () => Promise<DumpsStatus>;
    setGlobal: (on: boolean) => Promise<void>;
    setSite: (name: string, on: boolean) => Promise<unknown>;
    tail: (query?: { site?: string; limit?: number }) => Promise<DebugEvent[]>;
    clear: (site?: string) => Promise<void>;
  };
  /** Remote config of the "support EnvKit" card (switched on from the releases repo). */
  /** EnvKit Supporter (main/supporter.ts): Ko-fi unlock by email, checked offline. */
  supporter: {
    /** Whether the stored supporter token verifies. */
    status: () => Promise<{ unlocked: boolean }>;
    /** Ask the backend for this Ko-fi email's token; stores it when it verifies. The email is not kept. */
    verify: (email: string) => Promise<SupporterVerifyResult>;
  };
  app: {
    /** Apply (and store) the app icon; a supporter icon needs the unlock. Returns the icon now shown. */
    setIcon: (id: string) => Promise<string>;
  };
  support: {
    get: () => Promise<SupportConfig>;
    /** Fires when main's fetch changes the config; returns an unsubscribe. */
    onChanged: (callback: (config: SupportConfig) => void) => () => void;
  };
  /** The EnvKit team's items users vote on (the side panel); see main/polls.ts. */
  polls: {
    list: () => Promise<PollsListResult>;
    vote: (id: string, value: PollVoteValue) => Promise<PollVoteResult>;
    /** Propose a poll for the EnvKit team to review. */
    suggest: (input: { title: string; body?: string }) => Promise<PollSuggestResult>;
    /** This install's own suggestions with their review status. */
    mySuggestions: () => Promise<PollSuggestionsResult>;
  };
  /** Sites → Duplicate (the new app's envkitd only; the classic app has none). */
  siteClone?: SiteCloneAPI;
  /** The built-in FTP server (new app only; the classic app has none). */
  ftp?: FtpAPI;
  /** Servers → SSH: sessions, terminal tabs and SFTP (the new app's envkitd only). */
  ssh?: SshAPI;
  /** Files: the two-pane file manager (this machine | a server over SFTP; the new app's envkitd only). */
  files?: FilesAPI;
  /** Tab drags between windows: the ghost, the drop marker, what a moving tab carries (the new app only). */
  tabDrag?: TabDragAPI;
  /** Secrets: the vault of API keys, tokens and passwords per project (the new app's envkitd only). */
  secrets?: SecretsAPI;
  /** User rating + feedback → analytics. */
  feedback: {
    send: (input: { rating: number; message?: string }) => Promise<{ ok: boolean; error?: string }>;
    /** Persisted feedback state (registry on Windows, file elsewhere). */
    state: () => Promise<FeedbackState>;
    /** Never show the rating prompt on its own again. */
    markPrompted: () => Promise<void>;
    /**
     * The window loaded (`active: false`) or is in use (`active: true`): the engine records the
     * first-seen time and the active days. Returns the state plus `freshVersion` (first session
     * on this app version). The new app only; missing = never ask on its own.
     */
    touch?: (active: boolean) => Promise<FeedbackState & { freshVersion: boolean }>;
    /** The user had a real success (a site or a running service). The new app only. */
    markSuccess?: () => Promise<void>;
    /** "Later": ask again no sooner than `days` from now. The new app only. */
    snooze?: (days: number) => Promise<void>;
    /** Send a feature request (a `feedback` event with kind `feature`). */
    requestFeature: (input: { title: string; details?: string }) => Promise<{ ok: boolean; error?: string }>;
    /** Record how the one-time star card ended (one flag for both triggers). The new app only. */
    markStarPrompt?: (outcome: StarPromptOutcome) => Promise<void>;
  };
  /**
   * Usage events. Main forwards only the
   * allow-listed renderer events with on-list prop values and drops the rest.
   */
  analytics: {
    track: <N extends RendererEventName>(name: N, props: RendererEventProps[N]) => void;
    /** The i18n language the UI runs in (sent to the backend when it changes). */
    setUiLanguage: (code: string) => void;
  };
  /** Server-side announcements delivered via analytics heartbeats. */
  announcements: {
    onChange: (
      callback: (
        list: Array<{
          id: string;
          title: string;
          body: string;
          bodyMarkdown?: string;
          severity: string;
          linkUrl?: string;
          linkLabel?: string;
        }>,
      ) => void,
    ) => () => void;
    markSeen: (id: string) => Promise<void>;
  };
  portable: {
    /** Export the stack to a user-chosen .envkit.json (save dialog). */
    export: () => Promise<{ ok: boolean; path?: string; canceled?: boolean; error?: string }>;
    /** Import a stack from a user-chosen .envkit.json (open dialog) and replay it. */
    import: () => Promise<{
      ok: boolean;
      canceled?: boolean;
      error?: string;
      result?: {
        installedServices: string[];
        alreadyInstalled: string[];
        addedSites: string[];
        skippedSites: string[];
        addedCron: string[];
        /** What was on in the file and arrived switched off ("Nightly", "shop: dev server"). */
        switchedOff?: string[];
        /** Sites whose dev server lost its command and production settings on the way in. */
        devServerReset?: string[];
        errors: string[];
      };
    }>;
    onImportProgress: (callback: (message: string) => void) => () => void;
  };
  /**
   * Rust app only: Tools → Build tools, the C toolchain Rust needs (Windows: EnvKit's MinGW-w64,
   * macOS: Apple's Command Line Tools, Linux: gcc/cc). Laravel (Rust) installs it itself.
   */
  buildTools?: {
    status: () => Promise<import('./laravel-rust').BuildToolsStatus>;
    install: () => Promise<import('./laravel-rust').BuildToolsStatus>;
    onProgress: (callback: (message: string) => void) => () => void;
  };
  gh: {
    status: () => Promise<GhInfo>;
    install: () => Promise<GhInfo>;
    /**
     * On the user's click only: star Env-Kit/envkit-releases through the GitHub CLI when it is
     * installed and signed in (engine op `github.star`). The new app only.
     */
    star?: () => Promise<GithubStarResult>;
    onProgress: (callback: (message: string) => void) => () => void;
  };
  laravel: {
    status: () => Promise<LaravelInstallerInfo>;
    install: () => Promise<LaravelInstallerInfo>;
    onProgress: (callback: (message: string) => void) => () => void;
  };
  /** Composer-global CLI tools (Laravel installer, Statamic CLI). */
  composerGlobal: {
    list: () => Promise<ComposerGlobalToolInfo[]>;
    /** Packagist lookup; cached 30 min in the main process unless `force`. */
    latest: (force?: boolean) => Promise<ComposerGlobalToolLatestInfo[]>;
    run: (id: ComposerGlobalToolId, action: 'install' | 'update' | 'remove') => Promise<ComposerGlobalToolInfo>;
    onProgress: (callback: (event: { id: ComposerGlobalToolId; message: string }) => void) => () => void;
  };
  /** Batched install flags for the Tools → Git & CLI tab (one async IPC). */
  cli: {
    panelStatus: () => Promise<{
      git: Pick<GitInfo, 'installed' | 'version' | 'bundledVersion' | 'updateAvailable' | 'source'>;
      gh: boolean;
      /** The same gh in full (the new app only). */
      ghInfo?: GhInfo;
      laravel: boolean;
      gitContextMenu: boolean | null;
    }>;
  };
  mcp: {
    status: () => Promise<McpStatus>;
    clients: () => Promise<McpStatus['clients']>;
    /** The AI agents connected over MCP and their recent tool calls (AI → Connected agents). */
    agents?: () => Promise<McpAgents>;
    setEnabled: (enabled: boolean) => Promise<McpStatus>;
    installClaudeCode: () => Promise<{ ok: boolean; output: string }>;
    installSkill: () => Promise<{ ok: boolean }>;
    setupClients: () => Promise<{
      report: {
        configured: string[];
        failed: { client: string; error: string }[];
        skillInstalled: boolean;
      };
      status: McpStatus;
    }>;
  };
  ssl: {
    status: () => Promise<{ trusted: boolean; caCertPath: string }>;
    trust: () => Promise<{ ok: boolean; message: string }>;
    /** Takes the local CA out of the OS store (and Firefox/Chrome's on Linux). `message` is empty when ok. */
    untrust: () => Promise<{ ok: boolean; message: string }>;
  };
  settings: {
    paths: () => Promise<{
      dataDir: string;
      configPath: string;
      projectsDir: string;
      logsDir: string;
      hostsPath: string;
    }>;
    save: (patch: {
      general?: {
        path_in_env?: boolean;
        path_env_selected?: string[];
        path_scope?: 'user' | 'machine';
        start_minimized?: boolean;
        close_to_tray?: boolean;
        show_dock_icon?: boolean;
        autostart?: boolean;
        launch_on_login?: boolean;
        xdebug?: boolean;
        xdebug_breakpoints?: boolean;
        php_auto_restart?: boolean;
        enhanced_terminal?: boolean;
        terminal_app?: string;
        browser?: string;
        hardware_acceleration?: boolean;
        free_hidden_window?: boolean;
        tray_icon?: 'color' | 'mono';
        update_notices?: 'all' | 'weekly' | 'required';
        reduce_effects?: boolean;
        supporter?: boolean;
        supporter_token?: string | null;
        supporter_theme?: string | null;
        app_icon?: string | null;
        lan_access?: boolean;
        telemetry?: boolean;
        vibrancy?: boolean;
        sleep_suggest_days?: number;
        hidden_sites?: string[] | null;
        hidden_services?: string[] | null;
        sites_sort?: string | null;
        sites_order?: string[] | null;
        default_site?: string;
        preferred_editor?: string;
        preferred_editor_overrides?: Record<string, string>;
        cmder_alias?: string;
        proxy_url?: string;
        ca_cert_path?: string;
        dns_resolver?: 'auto' | 'on' | 'off';
        dns_resolver_port?: number;
        /** Settings → Startup → Auto-register projects folder (off for new installs). */
        auto_park?: boolean;
      };
      services?: Record<string, { enabled?: boolean }>;
    }) => Promise<unknown>;
    openPath: (targetPath: string) => Promise<void>;
    relocateDataDir: (
      newDir: string,
    ) => Promise<{
      ok: boolean;
      message: string;
      path: string;
      /** Folders that stayed because the user's things are in them too; `message` names them. */
      stayed?: string[];
    }>;
    /** Point EnvKit at an existing data folder from a previous install (no move). */
    useExistingDataDir: (
      dir: string,
    ) => Promise<{ ok: boolean; message: string; path: string }>;
    setProjectsDir: (dir: string | null) => Promise<unknown>;
    /** Primary + extra parked project roots. */
    listProjectRoots: () => Promise<{ primary: string; extra: string[] }>;
    /** Add an extra parked root (folder picker result). */
    addProjectRoot: (dir: string) => Promise<unknown>;
    /** Remove an extra parked root (sites under it stay registered). */
    removeProjectRoot: (dir: string) => Promise<unknown>;
  };
  update: {
    /** Current app version + last known update status (supported=false in dev). */
    current: () => Promise<{ version: string; status: UpdateStatus; supported: boolean }>;
    /** Ask GitHub whether a newer release exists. */
    check: () => Promise<UpdateStatus>;
    /** Download the available update (installer + blockmap delta). */
    download: () => Promise<UpdateStatus>;
    /** Quit and install a downloaded update, then relaunch. */
    install: () => void;
    /** Subscribe to update status pushes; returns an unsubscribe fn. */
    onStatus: (callback: (status: UpdateStatus) => void) => () => void;
    /**
     * The Rust app only: "Download the latest version" while the engine is not connected. The
     * window finds the newest release of this app for this OS itself (no engine needed) and
     * opens its installer, or the releases page when offline. Absent in the classic app.
     */
    openLatestDownload?: () => Promise<{ url: string; version: string | null; direct: boolean }>;
    /**
     * The Rust app only: "Switch back to classic EnvKit". Absent in the
     * classic (Electron) app, so the UI shows it only where it exists.
     */
    switchBack?: {
      /** `available`: a classic EnvKit exists for this OS; `showNotice`: the one-time "You're on the new EnvKit" notice is due. */
      status: () => Promise<{ available: boolean; showNotice: boolean }>;
      /** The notice was shown. */
      noticeShown: () => Promise<void>;
      /** Stop the services, download and verify the newest classic EnvKit, hand the install back and run it. Resolves once the installer started; rejects with the reason otherwise. */
      run: () => Promise<void>;
    };
  };
}

/** Input for creating/updating a scheduled task. */
export interface CronJobInput {
  id?: string;
  name: string;
  schedule: string;
  command: string;
  cwd?: string;
  /**
   * The site this job belongs to. Omit to leave the link as it is, null to
   * unlink. A linked job is skipped while its site is disabled or asleep.
   */
  site?: string | null;
  enabled: boolean;
}

/** A scheduled task plus its computed next-run time, returned to the renderer. */
export interface CronJobView extends Omit<CronJobInput, 'site'> {
  id: string;
  site?: string;
  enabled: boolean;
  lastRunAt?: string;
  lastExitCode?: number | null;
  lastStatus?: 'ok' | 'fail' | 'running' | 'skipped';
  nextRunAt: string | null;
  valid: boolean;
  /**
   * State of the linked site (absent when unlinked). Anything but 'active'
   * pauses scheduled runs: 'missing' = the site was removed.
   */
  siteState?: 'active' | 'disabled' | 'asleep' | 'missing';
}

/**
 * Why an update failed (main/update-failure.ts) — the renderer turns it into an
 * explanation and a next step.
 *   'signature'        this PC does not trust the self-signed EnvKit certificate,
 *                      so the downloaded installer was rejected — one manual
 *                      install fixes it for good (retrying cannot).
 *   'verify-failed'    PowerShell could not run the signature check at all.
 *   'install-blocked'  the downloaded installer could not be started (antivirus, declined UAC).
 *   'checksum'         the download arrived corrupted.
 *   'network'          GitHub unreachable: offline, DNS, proxy, firewall, TLS interception.
 *   'rate-limit'       GitHub is throttling this network.
 *   'feed-missing'     no release / update manifest found.
 *   'read-only-volume' macOS: running from the disk image or a read-only location.
 *   'unknown'          none of the above — the UI shows the raw message.
 */
export type UpdateErrorReason =
  | 'signature'
  | 'verify-failed'
  | 'install-blocked'
  | 'checksum'
  | 'network'
  | 'rate-limit'
  | 'feed-missing'
  | 'read-only-volume'
  | 'file-locked'
  | 'unknown';

/** Where to get the installer by hand (the offered version's release, or the latest release page). */
export interface ManualDownload {
  version?: string;
  releaseUrl: string;
  /** Direct link to this platform's installer asset; absent when unknown. */
  installerUrl?: string;
}

/** Auto-update lifecycle status pushed from the main process. */
export type UpdateStatus =
  | { state: 'idle' }
  | { state: 'checking' }
  /** `required`: the release is marked mandatory (main/update-policy.ts) — no dismiss, auto-download, restart countdown. */
  | { state: 'available'; version: string; notes?: string; required?: boolean }
  | { state: 'not-available'; version: string }
  | {
      state: 'downloading';
      percent: number;
      transferred: number;
      total: number;
      bytesPerSecond: number;
      required?: boolean;
    }
  | { state: 'downloaded'; version: string; required?: boolean }
  | {
      state: 'error';
      message: string;
      required?: boolean;
      reason?: UpdateErrorReason;
      manual?: ManualDownload;
      /** The Rust app only: the engine (envkitd) is not connected, so nothing could be checked. */
      engineDown?: boolean;
    };

/** Laravel dev preset state (engine/site-processes/laravel-dev.ts). */
export interface LaravelDevStatus {
  enabled: boolean;
  queue: 'on' | 'off' | 'unavailable';
  vite: 'on' | 'off' | 'unavailable';
  viteCommand: string;
}

/** services.uninstallPlan: what an uninstall does with the version's data. */
export interface ServiceUninstallPlan {
  version: string;
  /** MySQL/MariaDB, PostgreSQL, MongoDB, Redis: data inside the version's folder. */
  dataService: boolean;
  /** The version's own data folder (inside its install folder), or null. */
  dataFolder: string | null;
  /** The data folder holds anything. */
  holdsData: boolean;
  /** Where a kept copy goes (`<this>/.data-<version>-<time>`). */
  keepUnder: string | null;
  /** A data folder its my.ini moved outside the version: never touched by an uninstall. */
  outsideDataFolder: string | null;
  /** Other folders in the version's folder that hold databases or may: moved out and kept. */
  keepsInside?: string[];
}
