/**
 * envkit.json — per-project EnvKit requirements, committed to the repo.
 *
 * The file declares what a site needs; EnvKit shows the difference on the site
 * page and applies it only on an explicit click (never on register/auto-park).
 * Nothing under the project root other than `envkit.json` is ever written.
 *
 * JSON-schema-like description (all keys optional except `schema`; UNKNOWN keys at ANY level are errors):
 * {
 *   "$schema":  string        // ignored (editor tooling)
 *   "schema":   1 | 2 | 3     // required integer, must be <= PROJECT_CONFIG_SCHEMA; 2 is needed for the object form of "php",
 *                             // 3 for "tasks" / "hooks"
 *   "name":     string        // informational, 1..64 chars
 *   "php":      "8.3" | "8.3.30"          // major.minor (newest installed patch wins) or full version; no "v" prefix
 *            |  { "version"?: "8.3",      // (schema 2) the same version spec
 *                 "extensions"?: string[],               // REQUIRED extensions, e.g. ["intl", "pdo_pgsql"] (/^[a-z0-9_]{1,64}$/)
 *                 "ini"?: Record<string, string|number|boolean> }  // php.ini values, e.g. {"memory_limit": "512M"};
 *                                                         // true/false are written as On/Off
 *       Extensions and ini values live in the PHP version's own php.ini and ext/
 *       folder, so they are SHARED by every site on that version: the plan names
 *       the other sites, and such changes are not part of the default Apply.
 *       Keys EnvKit manages itself (extension, zend_extension, extension_dir,
 *       auto_prepend_file, auto_append_file, opcache.file_cache*, opcache.cache_id,
 *       curl.cainfo, openssl.cafile/capath, error_log, session.save_path,
 *       upload_tmp_dir, sys_temp_dir, xdebug.*) are planned as blocked, never written.
 *       With FrankenPHP as the web server, web requests use FrankenPHP's embedded
 *       PHP and its own settings — the plan says so; these apply to the CLI,
 *       Composer, Artisan and workers.
 *   "node":     "22" | "22.11" | "22.11.0" // CHECKED only (installed?), never applied — EnvKit resolves Node per site from .nvmrc
 *   "web_server": "nginx" | "apache" | "caddy" | "frankenphp"   // GLOBAL preference, shown as such
 *   "domain":   hostname                  // primary .test host (strict, no wildcard)
 *   "aliases":  hostname[]                // extra server_names; a single leading "*." label is allowed
 *   "databases": [{ "engine": "mysql"|"postgres"|"mongodb", "name": string /^[A-Za-z0-9_$-]{1,64}$/ }]
 *   "scheduler": boolean                  // Laravel `schedule:work`
 *   "queue_workers": [{ "label": string(1..64), "enabled"?: boolean, "mode"?: "work"|"listen",
 *                       "connection"?: string, "queue"?: string, "tries"?: int>=0, "timeout"?: int>=0, "sleep"?: int>=0, "memory"?: int>=0, "maxJobs"?: int>=0,
 *                       "processes"?: int 1..10, "extraArgs"?: string }]     // Laravel only
 *   "processes": [{ "label": string(1..40), "command": string(1..1000, no newline), "enabled"?: boolean,
 *                   "cwd"?: string (relative, stays inside root), "restart"?: "always"|"on-failure"|"never",
 *                   "env"?: Record<string,string> }]
 *   "tasks":    (schema 3) Record<name, string | string[] | {
 *                 "description"?: string(1..200),
 *                 "commands": string | string[],     // 1..20 shell command lines, run in order (1..1000 chars, no newline)
 *                 "cwd"?: string (relative, stays inside root),
 *                 "timeout"?: int 1..86400 }>       // seconds PER COMMAND, default 600
 *               // name: /^[a-z0-9][a-z0-9_-]{0,39}$/, at most 30 tasks
 *   "hooks":    (schema 3) { "post-setup"?: string[] }   // task names suggested after Apply
 * }
 *
 * The file is ADDITIVE by default: aliases, workers and processes it names are
 * added or updated (workers/processes matched by label); anything the site
 * already has that the file does not mention is kept.
 *
 * Ownership (#144): EnvKit records on the site (RegisteredSite.project_config_managed)
 * the workers, processes and aliases that an Apply CREATED from the file (and
 * the ones the user chose to "track"). When the effective file (envkit.json +
 * envkit.local.json) no longer lists one of those, the plan shows a `remove`
 * row; it is never part of the default Apply and is removed only when selected.
 * Anything made by hand — or by an EnvKit from before ownership tracking — is
 * never offered for removal: a resource the file names but EnvKit has no
 * record of creating gets an `adopt` row instead (also opt-in). Removing a
 * database declaration never drops the database.
 *
 * Tasks are named one-shot commands. EnvKit never runs them on its own (a
 * cloned repo's envkit.json is untrusted input): only on an explicit Run in
 * the site page, `envkit task <name>` or the MCP tool, after showing the exact
 * commands. They run in order in the site root (or `cwd`) with the site's PHP
 * and Node first on PATH, stdin closed; the first failing command stops the
 * task (the rest are skipped), a command over its timeout is killed with its
 * process tree, and Cancel kills the running one. `hooks.post-setup` only
 * SUGGESTS tasks after an Apply; it never runs them. Other lifecycle hooks
 * (pre-start, post-database-import) are not supported yet and are reported
 * as errors so a file never silently relies on them.
 *
 * envkit.local.json (optional, next to envkit.json, NOT committed — add it to
 * .gitignore; EnvKit never creates it) holds one developer's overrides in the
 * same format, `schema` optional. It is merged over envkit.json
 * ({@link mergeProjectConfigs}): scalars (php version, node, web_server,
 * domain, scheduler, name) — local wins; aliases and php.extensions — union;
 * databases — union by engine+name; queue_workers/processes — matched by label
 * (case-insensitive), the local entry's fields win, new labels are added;
 * php.ini — merged key by key, local wins; tasks — by name, the local task
 * replaces the shared one whole; hooks — per hook, the local list replaces the
 * shared one. The local file cannot delete a shared entry; ownership rows
 * (remove/adopt) are computed from the merged result. Plan items the local
 * file shaped are marked `origin: "local"`. Export writes the SITE's current setup and
 * never reads either file, so a value applied from envkit.local.json shows up
 * in a later export — review the exported file before committing it.
 *
 * Export writes process `env` variable NAMES with empty values, never the
 * values (they are often tokens, and the file is meant to be committed). On
 * apply, an empty value keeps the value the process already has; each
 * teammate fills in their own in the site's Processes section. Worker
 * `extraArgs` are written as configured — review the file before committing.
 *
 * This module is shared by the renderer, the engine and main, so it has no fs
 * and no engine imports.
 */

import { PROCESS_LABEL_RE } from './site-process-labels';
import { LogPathError, logPathProblemMessage, normalizeLogPaths } from './log-paths';
export const PROJECT_CONFIG_FILE = 'envkit.json';
/** Per-developer overrides merged over envkit.json; never written by EnvKit. */
export const PROJECT_CONFIG_LOCAL_FILE = 'envkit.local.json';
export const PROJECT_CONFIG_SCHEMA = 3;
/** The first schema that accepts `php` as an object (extensions / ini). */
const PHP_OBJECT_SCHEMA = 2;
/** The first schema that accepts `tasks` and `hooks`. */
const TASKS_SCHEMA = 3;
/** Default per-command timeout of a task, in seconds. */
export const PROJECT_TASK_DEFAULT_TIMEOUT = 600;
/** Lifecycle hooks a file may name. */
export const PROJECT_CONFIG_HOOKS = ['post-setup'] as const;
export type ProjectConfigHook = (typeof PROJECT_CONFIG_HOOKS)[number];

export type ProjectConfigWebServer = 'nginx' | 'apache' | 'caddy' | 'frankenphp';
export type ProjectConfigDbEngine = 'mysql' | 'postgres' | 'mongodb';
export interface ProjectConfigDatabase {
  engine: ProjectConfigDbEngine;
  name: string;
}
export interface ProjectConfigQueueWorker {
  label: string;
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
  extraArgs?: string;
}
export interface ProjectConfigProcess {
  label: string;
  command: string;
  enabled?: boolean;
  cwd?: string;
  restart?: 'always' | 'on-failure' | 'never';
  env?: Record<string, string>;
}
/** A named one-shot task (`tasks.<name>`), normalized to the object form. */
export interface ProjectConfigTask {
  name: string;
  description?: string;
  commands: string[];
  /** Relative to the project root (validated to stay inside it). */
  cwd?: string;
  /** Seconds per command; absent = {@link PROJECT_TASK_DEFAULT_TIMEOUT}. */
  timeout?: number;
}
export interface ProjectConfig {
  schema: number;
  name?: string;
  /** The PHP version spec (the string form of "php", or "php.version"). */
  php?: string;
  /** "php.extensions" — required extensions, lowercase, de-duplicated. */
  php_extensions?: string[];
  /** "php.ini" — php.ini values as strings (booleans already On/Off). */
  php_ini?: Record<string, string>;
  node?: string;
  web_server?: ProjectConfigWebServer;
  domain?: string;
  aliases?: string[];
  databases?: ProjectConfigDatabase[];
  scheduler?: boolean;
  queue_workers?: ProjectConfigQueueWorker[];
  processes?: ProjectConfigProcess[];
  /** "tasks", in file order. */
  tasks?: ProjectConfigTask[];
  /** "hooks": task names per lifecycle hook (suggested only, never run automatically). */
  hooks?: Partial<Record<ProjectConfigHook, string[]>>;
  /**
   * Custom log files / globs relative to the project root (#143), e.g.
   * "var/log/*.log". Read by the Logs views directly (nothing to apply), on
   * top of the site's own list. Rules: shared/log-paths.ts.
   */
  logs?: string[];
}

/**
 * What EnvKit recorded as created from (or tracked by) envkit.json on a site:
 * stored on the site record, never in the project, never exported. Workers and
 * processes are matched by id AND label — a hand rename or a delete-and-recreate
 * makes the resource unmanaged again, so it is never removed.
 */
export interface ProjectConfigManagedEntry {
  id: string;
  label: string;
  /** 'local' when it came from envkit.local.json. */
  origin?: 'local';
}
export interface ProjectConfigManagedAlias {
  host: string;
  origin?: 'local';
}
export interface ProjectConfigManaged {
  queue_workers?: ProjectConfigManagedEntry[];
  processes?: ProjectConfigManagedEntry[];
  aliases?: ProjectConfigManagedAlias[];
}
export type ProjectConfigParseResult =
  | { ok: true; config: ProjectConfig }
  | { ok: false; errors: string[] };

/** What the panel shows. `key` is stable per item and is what apply({items}) selects. */
export type ProjectConfigItemKind =
  | 'php'
  | 'node'
  | 'web_server'
  | 'domain'
  | 'aliases'
  | 'service'
  | 'database'
  | 'scheduler'
  | 'queue_worker'
  | 'process'
  | 'php_extension'
  | 'php_ini'
  /** One alias host — only for `remove` / `adopt` rows (additions use `aliases`). */
  | 'alias';
/**
 * `remove`: EnvKit created this worker/process/alias from the file, and the
 * file no longer lists it. `adopt`: the file lists it, but EnvKit has no record
 * of creating it (made by hand, or by an EnvKit before ownership tracking) —
 * adopting lets a later removal from the file offer to remove it. Neither is
 * ever part of the default Apply. `differs`: a service that is here with
 * another version or port; the reason says where to change it, Apply never does.
 */
export type ProjectConfigItemState = 'same' | 'change' | 'blocked' | 'differs' | 'remove' | 'adopt';
/**
 * Why an item is blocked, or a note on a change. The renderer translates it as
 * `siteDetail.projectConfig.reason.<code>` with `reasonParams`; `reason` keeps
 * the English text for the MCP tool and logs.
 */
export const PROJECT_CONFIG_REASON_CODES = [
  'notPhpSite',
  'phpNotInstalled',
  'phpFrankenphp',
  'phpFrankenphpUnknown',
  'nodeNotInstalled',
  'webServerUnavailable',
  'hostnameTaken',
  'publicDomain',
  'reservedDomain',
  'dbWillStart',
  'dbNotInstalled',
  'dbForeignPort',
  'serviceNotOnOs',
  'serviceNotOnOsClosest',
  'serviceSystemPackage',
  'serviceVersionNotOffered',
  'serviceInstallBeside',
  'serviceInstallPort',
  'serviceOtherPort',
  'serviceOtherActive',
  'serviceOtherVersion',
  'serviceNoneActive',
  'serviceKeyIgnored',
  'laravelOnlyScheduler',
  'laravelOnlyWorkers',
  'proxyNoProcesses',
  'phpRuntimeMissing',
  'phpExtensionUnavailable',
  'phpExtensionUnknown',
  'phpExtensionFrankenphp',
  'phpIniManaged',
  'phpIniUnreadable',
  'phpIniFrankenphp',
  'removedFromFile',
  'notTracked',
] as const;
export type ProjectConfigReasonCode = (typeof PROJECT_CONFIG_REASON_CODES)[number];
export interface ProjectConfigReason {
  code: ProjectConfigReasonCode;
  params?: Record<string, string>;
}
export interface ProjectConfigPlanItem {
  kind: ProjectConfigItemKind;
  /** e.g. "php", "database:mysql:shop", "queue_worker:emails" */
  key: string;
  current: string | null;
  wanted: string;
  state: ProjectConfigItemState;
  /** English reason (engine wording, like other engine errors) — why it is blocked, or a note on a change. */
  reason?: string;
  /** The same reason as a translatable code (see {@link ProjectConfigReasonCode}). */
  reasonCode?: ProjectConfigReasonCode;
  reasonParams?: Record<string, string>;
  /**
   * true for web_server — changes the whole stack, not just this site. Never
   * part of the default Apply selection: it is applied only when named.
   */
  global?: boolean;
  /**
   * php_extension / php_ini: the PHP version the item was checked against and
   * that apply writes to (the version the site is on after the plan's `php`).
   */
  phpVersion?: string;
  /**
   * php_extension / php_ini changes: the OTHER sites on the same PHP version.
   * php.ini and ext/ belong to the version, so the change reaches them too —
   * like `global`, such an item is applied only when named.
   */
  sharedWith?: string[];
  /** 'local' when envkit.local.json set or changed this item. */
  origin?: 'local';
  /**
   * domain / aliases: the real internet names (shop.com) the change adds. Never part of the
   * default Apply selection; applied, they are saved but not used on this computer until the
   * user turns on Use on this computer (Site → Configuration).
   */
  publicNames?: string[];
  /**
   * process add/change that leaves it enabled: the command it would start, from the project file
   * (envkit-releases#265). Never part of the default Apply; applied only with this exact command
   * passed back in `commands` after the user confirmed it.
   */
  command?: string;
  /** With `command`: the folder it runs in (relative to the site root; absent = the root). */
  cwd?: string;
  /** With `command`: its environment variables ("(current value)" = kept from the site). */
  env?: Record<string, string>;
  /**
   * With `command`: the text to pass back in `commands` to confirm it — the command plus a
   * `cwd: …` line and one `env: K=V` line per variable. A changed folder or variable gives a new
   * text, so an older confirm no longer matches.
   */
  confirm?: string;
  /**
   * service: the version Apply installs. Services are shared by every site, so it is never part of
   * the default Apply; installing never changes a version or port in use.
   */
  install?: string;
}
/** A task as the plan lists it (the UI shows the exact commands before any run). */
export interface ProjectConfigTaskInfo {
  name: string;
  description?: string;
  commands: string[];
  cwd?: string;
  /** Seconds per command (default applied). */
  timeout: number;
  /** Hooks that suggest this task, e.g. ['post-setup']. */
  hooks: ProjectConfigHook[];
  origin?: 'local';
}
export interface ProjectConfigPlan {
  site: string;
  path: string;
  present: boolean;
  /** Path of envkit.local.json (whether or not it exists). */
  localPath?: string;
  /** true when envkit.local.json exists and was merged over envkit.json. */
  localPresent?: boolean;
  /** schema/parse errors (present && errors.length>0 → items is empty). */
  errors: string[];
  items: ProjectConfigPlanItem[];
  /** Keys inside `services` this EnvKit does not know: ignored, not errors. */
  notes?: { text: string; code: ProjectConfigReasonCode; params: Record<string, string> }[];
  changes: number;
  blocked: number;
  /** `remove` rows (opt-in, never part of the default Apply). */
  removals?: number;
  /** The file's tasks, in file order. Never run by planning or applying. */
  tasks?: ProjectConfigTaskInfo[];
}
export interface ProjectConfigApplyResult {
  site: string;
  /** item keys */
  applied: string[];
  skipped: string[];
  errors: string[];
  /** Tasks `hooks.post-setup` suggests running next — never run by Apply. */
  suggestedTasks?: string[];
}
/** One command of a task run. */
export interface ProjectTaskStep {
  command: string;
  status: 'ok' | 'failed' | 'timeout' | 'cancelled' | 'skipped';
  exitCode: number | null;
}
export interface ProjectTaskResult {
  site: string;
  task: string;
  cwd: string;
  ok: boolean;
  cancelled: boolean;
  steps: ProjectTaskStep[];
  /** The tail of the combined output (capped). */
  output: string;
}
export interface ProjectConfigExportResult {
  path: string;
}

// ── validation ───────────────────────────────────────────────────────────────

// Local copies of the hostname rules in src/engine/site-config.ts (LABEL /
// HOSTNAME_RE / WILDCARD_HOSTNAME_RE). Shared code cannot import the engine;
// the engine re-validates through mergeSitePatch at apply time, so a drift here
// can only produce an earlier, clearer error — never a bad write.
const HOST_LABEL = '[a-z0-9]([a-z0-9-]*[a-z0-9])?';
const HOSTNAME_RE = new RegExp(`^${HOST_LABEL}(\\.${HOST_LABEL})*$`);
const WILDCARD_HOSTNAME_RE = new RegExp(`^\\*\\.${HOST_LABEL}(\\.${HOST_LABEL})*$`);
const MAX_HOSTNAME = 253;

/** "8", "8.3", "8.3.30" — no "v" prefix, no wildcards. */
export const VERSION_SPEC_RE = /^\d+(\.\d+){0,2}$/;
const DB_NAME_RE = /^[A-Za-z0-9_$-]{1,64}$/;
// Same label rules the engine enforces on save (engine/queue-workers.ts and
// engine/site-processes/custom.ts), so an exported file always parses back.
const WORKER_LABEL_RE = /^[a-zA-Z0-9][a-zA-Z0-9 _.-]{0,63}$/;
const MAX_EXTRA_ARGS = 500;
const MAX_COMMAND = 1000;
const MAX_WORKER_PROCESSES = 10;

const WEB_SERVERS: readonly ProjectConfigWebServer[] = ['nginx', 'apache', 'caddy', 'frankenphp'];
const DB_ENGINES: readonly ProjectConfigDbEngine[] = ['mysql', 'postgres', 'mongodb'];
const RESTARTS = ['always', 'on-failure', 'never'] as const;
const WORKER_MODES = ['work', 'listen'] as const;

const TOP_KEYS = [
  '$schema',
  'schema',
  'name',
  'php',
  'node',
  'web_server',
  'domain',
  'aliases',
  'databases',
  'scheduler',
  'queue_workers',
  'processes',
  'tasks',
  'hooks',
  'logs',
] as const;
const DATABASE_KEYS = ['engine', 'name'] as const;
const WORKER_KEYS = [
  'label',
  'enabled',
  'mode',
  'connection',
  'queue',
  'tries',
  'timeout',
  'sleep',
  'memory',
  'maxJobs',
  'processes',
  'extraArgs',
] as const;
const WORKER_COUNT_KEYS = ['tries', 'timeout', 'sleep', 'memory', 'maxJobs'] as const;
const PROCESS_KEYS = ['label', 'command', 'enabled', 'cwd', 'restart', 'env'] as const;
const PHP_KEYS = ['version', 'extensions', 'ini'] as const;
const TASK_KEYS = ['description', 'commands', 'cwd', 'timeout'] as const;
/** Lowercase so `envkit task <name>` is easy to type; no dots/colons (plan keys use them). */
export const TASK_NAME_RE = /^[a-z0-9][a-z0-9_-]{0,39}$/;
const MAX_TASKS = 30;
const MAX_TASK_COMMANDS = 20;
const MAX_TASK_DESCRIPTION = 200;
const MAX_TASK_TIMEOUT = 86_400;
/** Lifecycle names other tools use that EnvKit does not support (yet): a clearer error than "unknown field". */
const UNSUPPORTED_HOOKS = ['pre-start', 'post-start', 'pre-setup', 'post-database-import', 'post-import-db', 'post-apply'];
const EXTENSION_RE = /^[a-z0-9_]{1,64}$/;
/** php.ini directive names: `memory_limit`, `date.timezone`, `opcache.jit-buffer-size`… */
const INI_KEY_RE = /^[A-Za-z_][A-Za-z0-9_.-]{0,99}$/;
const MAX_INI_VALUE = 500;

/**
 * php.ini keys EnvKit writes itself (prepend shared by live-reload and Dumps,
 * the OPcache file cache, the CA bundle, logs, temp dirs, Xdebug, the
 * extension lines). A project file may not set them: the planner marks them
 * blocked and apply never writes them.
 */
const MANAGED_INI_KEYS = new Set([
  'extension',
  'zend_extension',
  'extension_dir',
  'auto_prepend_file',
  'auto_append_file',
  'opcache.file_cache',
  'opcache.file_cache_fallback',
  'opcache.file_cache_only',
  'opcache.cache_id',
  'curl.cainfo',
  'openssl.cafile',
  'openssl.capath',
  'error_log',
  'session.save_path',
  'upload_tmp_dir',
  'sys_temp_dir',
]);

/** True for a php.ini key EnvKit manages (see {@link MANAGED_INI_KEYS}); compared case-insensitively. */
export function isManagedPhpIniKey(key: string): boolean {
  const k = key.trim().toLowerCase();
  return MANAGED_INI_KEYS.has(k) || k.startsWith('xdebug.');
}

type Obj = Record<string, unknown>;

function isObject(v: unknown): v is Obj {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function describe(v: unknown): string {
  if (v === null) return 'null';
  if (Array.isArray(v)) return 'an array';
  if (typeof v === 'string') return JSON.stringify(v);
  if (typeof v === 'object') return 'an object';
  return String(v);
}

function quotedList(values: readonly string[]): string {
  return values.map((v) => `"${v}"`).join(' | ');
}

/** Collects `path: message` errors while the validator walks the document. */
class Collector {
  readonly errors: string[] = [];
  add(path: string, message: string): void {
    this.errors.push(`${path}: ${message}`);
  }
  unknownKeys(value: Obj, allowed: readonly string[], path: string): void {
    for (const key of Object.keys(value)) {
      if (!allowed.includes(key)) this.add(path ? `${path}.${key}` : key, 'unknown field');
    }
  }
  string(v: unknown, path: string, opts: { min?: number; max?: number } = {}): string | undefined {
    if (typeof v !== 'string') {
      this.add(path, `expected a string, got ${describe(v)}`);
      return undefined;
    }
    const s = v.trim();
    const min = opts.min ?? 0;
    if (s.length < min) {
      this.add(path, min === 1 ? 'must not be empty' : `must be at least ${min} characters`);
      return undefined;
    }
    if (opts.max !== undefined && s.length > opts.max) {
      this.add(path, `must be at most ${opts.max} characters`);
      return undefined;
    }
    return s;
  }
  boolean(v: unknown, path: string): boolean | undefined {
    if (typeof v !== 'boolean') {
      this.add(path, `expected true or false, got ${describe(v)}`);
      return undefined;
    }
    return v;
  }
  integer(v: unknown, path: string, min: number, max?: number): number | undefined {
    if (typeof v !== 'number' || !Number.isInteger(v)) {
      this.add(path, `expected an integer, got ${describe(v)}`);
      return undefined;
    }
    if (v < min || (max !== undefined && v > max)) {
      this.add(path, max === undefined ? `must be ${min} or more` : `must be between ${min} and ${max}`);
      return undefined;
    }
    return v;
  }
  oneOf<T extends string>(v: unknown, allowed: readonly T[], path: string): T | undefined {
    if (typeof v !== 'string' || !(allowed as readonly string[]).includes(v)) {
      this.add(path, `expected ${quotedList(allowed)}, got ${describe(v)}`);
      return undefined;
    }
    return v as T;
  }
  array(v: unknown, path: string): unknown[] | undefined {
    if (!Array.isArray(v)) {
      this.add(path, `expected an array, got ${describe(v)}`);
      return undefined;
    }
    return v;
  }
  object(v: unknown, path: string): Obj | undefined {
    if (!isObject(v)) {
      this.add(path, `expected an object, got ${describe(v)}`);
      return undefined;
    }
    return v;
  }
}

function versionSpec(c: Collector, v: unknown, path: string): string | undefined {
  const s = c.string(v, path, { min: 1 });
  if (s === undefined) return undefined;
  if (!VERSION_SPEC_RE.test(s)) {
    c.add(path, `expected a version like "8.3" or "8.3.30", got ${JSON.stringify(s)}`);
    return undefined;
  }
  return s;
}

function hostname(c: Collector, v: unknown, path: string, allowWildcard: boolean): string | undefined {
  const s = c.string(v, path, { min: 1 });
  if (s === undefined) return undefined;
  const h = s.toLowerCase();
  const ok =
    h.length <= MAX_HOSTNAME &&
    (HOSTNAME_RE.test(h) || (allowWildcard && WILDCARD_HOSTNAME_RE.test(h)));
  if (!ok) {
    c.add(path, `invalid hostname ${JSON.stringify(s)}`);
    return undefined;
  }
  return h;
}

/** Mirrors engine/site-processes/custom.ts assertCwdStaysInsideSite (pure, structural only). */
function relativeCwd(c: Collector, v: unknown, path: string): string | undefined {
  const s = c.string(v, path);
  if (s === undefined) return undefined;
  if (!s || s === '.' || s === './') return undefined;
  const norm = s.replace(/\\/g, '/');
  if (norm.startsWith('/') || /^[A-Za-z]:/.test(norm)) {
    c.add(path, 'must be relative to the project root');
    return undefined;
  }
  let depth = 0;
  for (const part of norm.split('/')) {
    if (!part || part === '.') continue;
    depth += part === '..' ? -1 : 1;
    if (depth < 0) {
      c.add(path, 'must stay inside the project root');
      return undefined;
    }
  }
  return norm;
}

function validateDatabases(c: Collector, raw: unknown): ProjectConfigDatabase[] | undefined {
  const list = c.array(raw, 'databases');
  if (!list) return undefined;
  const out: ProjectConfigDatabase[] = [];
  const seen = new Set<string>();
  list.forEach((entry, i) => {
    const path = `databases[${i}]`;
    const obj = c.object(entry, path);
    if (!obj) return;
    c.unknownKeys(obj, DATABASE_KEYS, path);
    const engine = c.oneOf(obj.engine, DB_ENGINES, `${path}.engine`);
    const name = c.string(obj.name, `${path}.name`, { min: 1 });
    if (name !== undefined && !DB_NAME_RE.test(name)) {
      c.add(`${path}.name`, `invalid database name ${JSON.stringify(name)} (letters, digits, _ $ -; at most 64)`);
      return;
    }
    if (!engine || name === undefined) return;
    const key = `${engine}:${name}`;
    if (seen.has(key)) {
      c.add(path, `duplicate database ${JSON.stringify(name)} for ${engine}`);
      return;
    }
    seen.add(key);
    out.push({ engine, name });
  });
  return out;
}

function checkLabel(
  c: Collector,
  v: unknown,
  path: string,
  re: RegExp,
  max: number,
  seen: Set<string>,
  noun: string,
  hint = 'use letters, digits, spaces, dots, dashes, underscores',
): string | undefined {
  const label = c.string(v, path, { min: 1, max });
  if (label === undefined) return undefined;
  if (!re.test(label)) {
    c.add(path, `invalid label ${JSON.stringify(label)} — ${hint}`);
    return undefined;
  }
  const key = label.toLowerCase();
  if (seen.has(key)) {
    c.add(path, `duplicate ${noun} label ${JSON.stringify(label)}`);
    return undefined;
  }
  seen.add(key);
  return label;
}

function validateQueueWorkers(c: Collector, raw: unknown): ProjectConfigQueueWorker[] | undefined {
  const list = c.array(raw, 'queue_workers');
  if (!list) return undefined;
  const out: ProjectConfigQueueWorker[] = [];
  const labels = new Set<string>();
  list.forEach((entry, i) => {
    const path = `queue_workers[${i}]`;
    const obj = c.object(entry, path);
    if (!obj) return;
    c.unknownKeys(obj, WORKER_KEYS, path);
    const before = c.errors.length;
    const label = checkLabel(c, obj.label, `${path}.label`, WORKER_LABEL_RE, 64, labels, 'queue worker');
    const worker: ProjectConfigQueueWorker = { label: label ?? '' };
    if (obj.enabled !== undefined) worker.enabled = c.boolean(obj.enabled, `${path}.enabled`);
    if (obj.mode !== undefined) worker.mode = c.oneOf(obj.mode, WORKER_MODES, `${path}.mode`);
    if (obj.connection !== undefined) worker.connection = c.string(obj.connection, `${path}.connection`);
    if (obj.queue !== undefined) worker.queue = c.string(obj.queue, `${path}.queue`);
    for (const key of WORKER_COUNT_KEYS) {
      if (obj[key] !== undefined) worker[key] = c.integer(obj[key], `${path}.${key}`, 0);
    }
    if (obj.processes !== undefined) {
      worker.processes = c.integer(obj.processes, `${path}.processes`, 1, MAX_WORKER_PROCESSES);
    }
    if (obj.extraArgs !== undefined) {
      const args = c.string(obj.extraArgs, `${path}.extraArgs`, { max: MAX_EXTRA_ARGS });
      if (args !== undefined && /[\r\n]/.test(args)) c.add(`${path}.extraArgs`, 'must not contain newlines');
      else worker.extraArgs = args;
    }
    if (c.errors.length === before) out.push(dropUndefined(worker));
  });
  return out;
}

function validateEnv(c: Collector, raw: unknown, path: string): Record<string, string> | undefined {
  const obj = c.object(raw, path);
  if (!obj) return undefined;
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(obj)) {
    if (!key.trim()) {
      c.add(path, 'variable names must not be empty');
      continue;
    }
    if (typeof value !== 'string') {
      c.add(`${path}.${key}`, `expected a string, got ${describe(value)}`);
      continue;
    }
    if (/[\r\n\0]/.test(value)) {
      c.add(`${path}.${key}`, 'must not contain newlines');
      continue;
    }
    out[key.trim()] = value;
  }
  return out;
}

function validateProcesses(c: Collector, raw: unknown): ProjectConfigProcess[] | undefined {
  const list = c.array(raw, 'processes');
  if (!list) return undefined;
  const out: ProjectConfigProcess[] = [];
  const labels = new Set<string>();
  list.forEach((entry, i) => {
    const path = `processes[${i}]`;
    const obj = c.object(entry, path);
    if (!obj) return;
    c.unknownKeys(obj, PROCESS_KEYS, path);
    const before = c.errors.length;
    const label = checkLabel(
      c,
      obj.label,
      `${path}.label`,
      PROCESS_LABEL_RE,
      40,
      labels,
      'process',
      'start with a letter or digit, and don\'t use : " < > \\ | or line breaks',
    );
    const command = c.string(obj.command, `${path}.command`, { min: 1, max: MAX_COMMAND });
    if (command !== undefined && /[\r\n]/.test(command)) {
      c.add(`${path}.command`, 'must not contain newlines');
    }
    const proc: ProjectConfigProcess = { label: label ?? '', command: command ?? '' };
    if (obj.enabled !== undefined) proc.enabled = c.boolean(obj.enabled, `${path}.enabled`);
    if (obj.cwd !== undefined) proc.cwd = relativeCwd(c, obj.cwd, `${path}.cwd`);
    if (obj.restart !== undefined) proc.restart = c.oneOf(obj.restart, RESTARTS, `${path}.restart`);
    if (obj.env !== undefined) proc.env = validateEnv(c, obj.env, `${path}.env`);
    if (c.errors.length === before) out.push(dropUndefined(proc));
  });
  return out;
}

function validatePhpExtensions(c: Collector, raw: unknown): string[] | undefined {
  const list = c.array(raw, 'php.extensions');
  if (!list) return undefined;
  const out: string[] = [];
  list.forEach((entry, i) => {
    const path = `php.extensions[${i}]`;
    const name = c.string(entry, path, { min: 1 });
    if (name === undefined) return;
    const lower = name.toLowerCase();
    if (!EXTENSION_RE.test(lower)) {
      c.add(path, `invalid extension name ${JSON.stringify(name)} (letters, digits and _, as in "pdo_mysql")`);
      return;
    }
    if (!out.includes(lower)) out.push(lower);
  });
  return out;
}

function validatePhpIni(c: Collector, raw: unknown): Record<string, string> | undefined {
  const obj = c.object(raw, 'php.ini');
  if (!obj) return undefined;
  const out: Record<string, string> = {};
  for (const [rawKey, value] of Object.entries(obj)) {
    const key = rawKey.trim();
    const path = `php.ini.${rawKey}`;
    if (!INI_KEY_RE.test(key)) {
      c.add(path, `invalid php.ini setting name ${JSON.stringify(rawKey)}`);
      continue;
    }
    let text: string;
    if (typeof value === 'boolean') text = value ? 'On' : 'Off';
    else if (typeof value === 'number' && Number.isFinite(value)) text = String(value);
    else if (typeof value === 'string') text = value.trim();
    else {
      c.add(path, `expected a string, number or true/false, got ${describe(value)}`);
      continue;
    }
    if (!text) {
      c.add(path, 'must not be empty');
      continue;
    }
    if (text.length > MAX_INI_VALUE) {
      c.add(path, `must be at most ${MAX_INI_VALUE} characters`);
      continue;
    }
    if (/[\r\n\0]/.test(text)) {
      c.add(path, 'must not contain newlines');
      continue;
    }
    if (Object.keys(out).some((k) => k.toLowerCase() === key.toLowerCase())) {
      c.add(path, `duplicate php.ini setting ${JSON.stringify(key)}`);
      continue;
    }
    out[key] = text;
  }
  return out;
}

function taskCommand(c: Collector, v: unknown, path: string): string | undefined {
  const command = c.string(v, path, { min: 1, max: MAX_COMMAND });
  if (command !== undefined && /[\r\n\0]/.test(command)) {
    c.add(path, 'must not contain newlines (list each command separately)');
    return undefined;
  }
  return command;
}

function taskCommands(c: Collector, raw: unknown, path: string): string[] | undefined {
  if (typeof raw === 'string') {
    const one = taskCommand(c, raw, path);
    return one === undefined ? undefined : [one];
  }
  if (!Array.isArray(raw)) {
    c.add(path, `expected a command string or an array of them, got ${describe(raw)}`);
    return undefined;
  }
  if (raw.length === 0) {
    c.add(path, 'must list at least one command');
    return undefined;
  }
  if (raw.length > MAX_TASK_COMMANDS) {
    c.add(path, `at most ${MAX_TASK_COMMANDS} commands`);
    return undefined;
  }
  const out: string[] = [];
  raw.forEach((entry, i) => {
    const command = taskCommand(c, entry, `${path}[${i}]`);
    if (command !== undefined) out.push(command);
  });
  return out.length === raw.length ? out : undefined;
}

/** "tasks": { name: "cmd" | ["cmd", …] | { description, commands, cwd, timeout } }. */
function validateTasks(c: Collector, raw: unknown): ProjectConfigTask[] | undefined {
  const obj = c.object(raw, 'tasks');
  if (!obj) return undefined;
  const entries = Object.entries(obj);
  if (entries.length > MAX_TASKS) {
    c.add('tasks', `at most ${MAX_TASKS} tasks`);
    return undefined;
  }
  const out: ProjectConfigTask[] = [];
  for (const [name, value] of entries) {
    const path = `tasks.${name}`;
    if (!TASK_NAME_RE.test(name)) {
      c.add(path, `invalid task name ${JSON.stringify(name)} — use lowercase letters, digits, - and _ (at most 40)`);
      continue;
    }
    const before = c.errors.length;
    if (!isObject(value)) {
      const commands = taskCommands(c, value, path);
      if (commands && c.errors.length === before) out.push({ name, commands });
      continue;
    }
    c.unknownKeys(value, TASK_KEYS, path);
    const task: ProjectConfigTask = { name, commands: [] };
    if (value.commands === undefined) c.add(`${path}.commands`, 'required');
    else task.commands = taskCommands(c, value.commands, `${path}.commands`) ?? [];
    if (value.description !== undefined) {
      task.description = c.string(value.description, `${path}.description`, { min: 1, max: MAX_TASK_DESCRIPTION });
    }
    if (value.cwd !== undefined) task.cwd = relativeCwd(c, value.cwd, `${path}.cwd`);
    if (value.timeout !== undefined) task.timeout = c.integer(value.timeout, `${path}.timeout`, 1, MAX_TASK_TIMEOUT);
    if (c.errors.length === before) out.push(dropUndefined(task));
  }
  return out;
}

/** "hooks": { "post-setup": ["task", …] } — names are checked against tasks by {@link projectConfigReferenceErrors}. */
function validateHooks(c: Collector, raw: unknown): ProjectConfig['hooks'] {
  const obj = c.object(raw, 'hooks');
  if (!obj) return undefined;
  const out: NonNullable<ProjectConfig['hooks']> = {};
  for (const [hook, value] of Object.entries(obj)) {
    const path = `hooks.${hook}`;
    if (!(PROJECT_CONFIG_HOOKS as readonly string[]).includes(hook)) {
      c.add(
        path,
        UNSUPPORTED_HOOKS.includes(hook)
          ? `not supported yet (supported: ${quotedList(PROJECT_CONFIG_HOOKS)}) — run the task by hand instead`
          : `unknown hook (supported: ${quotedList(PROJECT_CONFIG_HOOKS)})`,
      );
      continue;
    }
    const list = c.array(value, path);
    if (!list) continue;
    const names: string[] = [];
    list.forEach((entry, i) => {
      const name = c.string(entry, `${path}[${i}]`, { min: 1 });
      if (name === undefined) return;
      if (!TASK_NAME_RE.test(name)) c.add(`${path}[${i}]`, `invalid task name ${JSON.stringify(name)}`);
      else if (!names.includes(name)) names.push(name);
    });
    out[hook as ProjectConfigHook] = names;
  }
  return out;
}

/**
 * Cross-field checks: every hook names a task the (effective) file defines.
 * Run on envkit.json alone and again on the merged config when an
 * envkit.local.json exists (a local hook may name a shared task).
 */
export function projectConfigReferenceErrors(config: ProjectConfig): string[] {
  const errors: string[] = [];
  const names = new Set((config.tasks ?? []).map((t) => t.name));
  for (const hook of PROJECT_CONFIG_HOOKS) {
    (config.hooks?.[hook] ?? []).forEach((name, i) => {
      if (!names.has(name)) errors.push(`hooks.${hook}[${i}]: no task named ${JSON.stringify(name)} in "tasks"`);
    });
  }
  return errors;
}

/** "php": a version string (schema 1+) or { version, extensions, ini } (schema 2+). */
function validatePhp(c: Collector, raw: unknown, schema: number, config: ProjectConfig): void {
  if (!isObject(raw)) {
    config.php = versionSpec(c, raw, 'php');
    return;
  }
  if (schema < PHP_OBJECT_SCHEMA) {
    c.add('php', `the object form (version, extensions, ini) needs "schema": ${PHP_OBJECT_SCHEMA}`);
    return;
  }
  c.unknownKeys(raw, PHP_KEYS, 'php');
  if (raw.version !== undefined) config.php = versionSpec(c, raw.version, 'php.version');
  if (raw.extensions !== undefined) config.php_extensions = validatePhpExtensions(c, raw.extensions);
  if (raw.ini !== undefined) config.php_ini = validatePhpIni(c, raw.ini);
}

function dropUndefined<T extends object>(value: T): T {
  const out = { ...value } as Record<string, unknown>;
  for (const key of Object.keys(out)) if (out[key] === undefined) delete out[key];
  return out as T;
}

/**
 * Object-level validation (the half of {@link parseProjectConfig} that runs
 * after JSON.parse). Collects EVERY problem with a path prefix rather than
 * stopping at the first, so the user can fix the file in one pass.
 */
export function validateProjectConfig(
  value: unknown,
  opts: { local?: boolean } = {},
): ProjectConfigParseResult {
  const c = new Collector();
  const fileName = opts.local ? PROJECT_CONFIG_LOCAL_FILE : PROJECT_CONFIG_FILE;
  if (!isObject(value)) {
    return { ok: false, errors: [`${fileName}: expected an object, got ${describe(value)}`] };
  }

  // envkit.local.json may leave `schema` out: it is a scratch file next to an
  // envkit.json that already states it.
  let schema: number | undefined;
  if (value.schema === undefined) {
    if (opts.local) schema = PROJECT_CONFIG_SCHEMA;
    // Suggest 1: a plain file stays readable by builds that only know schema 1.
    else c.add('schema', `required (use 1, or ${PHP_OBJECT_SCHEMA} when "php" lists extensions or ini)`);
  } else schema = c.integer(value.schema, 'schema', 1);
  if (schema !== undefined && schema > PROJECT_CONFIG_SCHEMA) {
    // A newer file may use keys this build does not know — reporting each of
    // them as "unknown" would only bury the one real problem.
    return { ok: false, errors: [`schema: this file needs a newer EnvKit (schema ${schema})`] };
  }

  c.unknownKeys(value, TOP_KEYS, '');
  const config: ProjectConfig = { schema: schema ?? PROJECT_CONFIG_SCHEMA };
  if (value.name !== undefined) config.name = c.string(value.name, 'name', { min: 1, max: 64 });
  if (value.php !== undefined) validatePhp(c, value.php, schema ?? 1, config);
  if (value.node !== undefined) config.node = versionSpec(c, value.node, 'node');
  if (value.web_server !== undefined) {
    config.web_server = c.oneOf(value.web_server, WEB_SERVERS, 'web_server');
  }
  if (value.domain !== undefined) config.domain = hostname(c, value.domain, 'domain', false);
  if (value.aliases !== undefined) {
    const list = c.array(value.aliases, 'aliases');
    if (list) {
      config.aliases = list
        .map((a, i) => hostname(c, a, `aliases[${i}]`, true))
        .filter((a): a is string => a !== undefined);
    }
  }
  if (value.databases !== undefined) config.databases = validateDatabases(c, value.databases);
  if (value.scheduler !== undefined) config.scheduler = c.boolean(value.scheduler, 'scheduler');
  if (value.queue_workers !== undefined) {
    config.queue_workers = validateQueueWorkers(c, value.queue_workers);
  }
  if (value.processes !== undefined) config.processes = validateProcesses(c, value.processes);
  for (const key of ['tasks', 'hooks'] as const) {
    if (value[key] === undefined) continue;
    if ((schema ?? 1) < TASKS_SCHEMA) {
      c.add(key, `needs "schema": ${TASKS_SCHEMA}`);
      continue;
    }
    if (key === 'tasks') config.tasks = validateTasks(c, value.tasks);
    else config.hooks = validateHooks(c, value.hooks);
  }
  // "logs" (#143) arrived with the same schema bump: an older EnvKit then reports
  // an unsupported schema instead of an unknown field.
  if (value.logs !== undefined) {
    if ((schema ?? 1) < TASKS_SCHEMA) {
      c.add('logs', `needs "schema": ${TASKS_SCHEMA}`);
    } else {
      try {
        config.logs = normalizeLogPaths(value.logs);
      } catch (err) {
        if (err instanceof LogPathError) c.add(err.index >= 0 ? `logs[${err.index}]` : 'logs', logPathProblemMessage(err.problem));
        else throw err;
      }
    }
  }

  if (c.errors.length > 0) return { ok: false, errors: c.errors };
  // A local file's hooks may name a shared task: checked after the merge instead.
  if (!opts.local) {
    const refs = projectConfigReferenceErrors(config);
    if (refs.length > 0) return { ok: false, errors: refs };
  }
  return { ok: true, config: dropUndefined(config) };
}

/**
 * Parse the text of an envkit.json (or, with `local`, an envkit.local.json).
 * Invalid JSON is one error; otherwise see {@link validateProjectConfig}.
 */
export function parseProjectConfig(text: string, opts: { local?: boolean } = {}): ProjectConfigParseResult {
  let value: unknown;
  try {
    value = JSON.parse(text.replace(/^﻿/, ''));
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    const fileName = opts.local ? PROJECT_CONFIG_LOCAL_FILE : PROJECT_CONFIG_FILE;
    return { ok: false, errors: [`${fileName} is not valid JSON: ${msg}`] };
  }
  return validateProjectConfig(value, opts);
}

// ── local overlay ────────────────────────────────────────────────────────────

const sameLabelKey = (label: string) => label.trim().toLowerCase();

/** Entries matched by label: the local entry's fields on top of the shared one; new labels appended. */
function mergeByLabel<T extends { label: string; env?: Record<string, string> }>(
  base: T[] | undefined,
  local: T[] | undefined,
  keyPrefix: string,
  localKeys: Set<string>,
): T[] | undefined {
  if (!local?.length) return base;
  const out = [...(base ?? [])];
  for (const entry of local) {
    const idx = out.findIndex((b) => sameLabelKey(b.label) === sameLabelKey(entry.label));
    if (idx >= 0) {
      const merged: T = { ...out[idx], ...entry, label: out[idx].label };
      if (out[idx].env || entry.env) merged.env = { ...out[idx].env, ...entry.env };
      out[idx] = merged;
      localKeys.add(`${keyPrefix}:${out[idx].label}`);
    } else {
      out.push(entry);
      localKeys.add(`${keyPrefix}:${entry.label}`);
    }
  }
  return out;
}

/**
 * envkit.local.json merged over envkit.json (both already validated). Returns
 * the effective config and the plan item keys the local file decided, so the
 * plan can mark them `origin: "local"`. Precedence is documented at the top of
 * this file.
 */
export function mergeProjectConfigs(
  base: ProjectConfig,
  local: ProjectConfig,
): { config: ProjectConfig; localKeys: Set<string> } {
  const localKeys = new Set<string>();
  const config: ProjectConfig = { ...base, schema: Math.max(base.schema, local.schema) };

  if (local.name !== undefined) config.name = local.name;
  const scalars = ['php', 'node', 'web_server', 'domain', 'scheduler'] as const;
  for (const key of scalars) {
    if (local[key] === undefined) continue;
    (config as unknown as Record<string, unknown>)[key] = local[key];
    localKeys.add(key);
  }

  if (local.aliases?.length) {
    const have = new Set(base.aliases ?? []);
    const added = local.aliases.filter((a) => !have.has(a));
    if (added.length) {
      config.aliases = [...(base.aliases ?? []), ...added];
      localKeys.add('aliases');
      for (const host of added) localKeys.add(`alias:${host}`);
    }
  }

  if (local.databases?.length) {
    const seen = new Set((base.databases ?? []).map((d) => `${d.engine}:${d.name}`));
    const dbs = [...(base.databases ?? [])];
    for (const db of local.databases) {
      const key = `${db.engine}:${db.name}`;
      if (seen.has(key)) continue;
      seen.add(key);
      dbs.push(db);
      localKeys.add(`database:${key}`);
    }
    config.databases = dbs;
  }

  if (local.logs?.length) {
    const logs = [...(base.logs ?? [])];
    for (const p of local.logs) if (!logs.includes(p)) logs.push(p);
    config.logs = logs;
  }

  config.queue_workers = mergeByLabel(base.queue_workers, local.queue_workers, 'queue_worker', localKeys);
  config.processes = mergeByLabel(base.processes, local.processes, 'process', localKeys);

  if (local.php_extensions?.length) {
    const exts = [...(base.php_extensions ?? [])];
    for (const ext of local.php_extensions) {
      if (exts.includes(ext)) continue;
      exts.push(ext);
      localKeys.add(`php_extension:${ext}`);
    }
    config.php_extensions = exts;
  }

  if (local.php_ini && Object.keys(local.php_ini).length) {
    const ini: Record<string, string> = { ...base.php_ini };
    for (const [key, value] of Object.entries(local.php_ini)) {
      // ini keys are case-insensitive to PHP: a local "Memory_Limit" replaces the shared "memory_limit".
      const existing = Object.keys(ini).find((k) => k.toLowerCase() === key.toLowerCase());
      if (existing !== undefined) delete ini[existing];
      ini[existing ?? key] = value;
      localKeys.add(`php_ini:${existing ?? key}`);
    }
    config.php_ini = ini;
  }

  if (local.tasks?.length) {
    const tasks = [...(base.tasks ?? [])];
    for (const task of local.tasks) {
      const idx = tasks.findIndex((t) => t.name === task.name);
      if (idx >= 0) tasks[idx] = task;
      else tasks.push(task);
      localKeys.add(`task:${task.name}`);
    }
    config.tasks = tasks;
  }
  if (local.hooks) {
    const hooks = { ...base.hooks };
    for (const hook of PROJECT_CONFIG_HOOKS) {
      if (local.hooks[hook] === undefined) continue;
      hooks[hook] = local.hooks[hook];
      localKeys.add(`hook:${hook}`);
    }
    config.hooks = hooks;
  }

  return { config: dropUndefined(config), localKeys };
}

// ── serialization ────────────────────────────────────────────────────────────

function ordered<T extends object>(value: T, keys: readonly string[]): Record<string, unknown> {
  const src = value as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  for (const key of keys) {
    const v = src[key];
    if (v === undefined) continue;
    if (Array.isArray(v) && v.length === 0) continue;
    if (isObject(v) && Object.keys(v).length === 0) continue;
    out[key] = v;
  }
  return out;
}

/**
 * Stable text for an envkit.json: fixed key order at every level, 2-space
 * indent, trailing newline, empty arrays/objects and undefined omitted — so an
 * export diffs cleanly in git.
 */
export function serializeProjectConfig(config: ProjectConfig): string {
  const { php_extensions, php_ini, tasks, hooks, ...rest } = config;
  // Extensions / ini need the object form, which needs schema 2. A plain
  // version stays a string so the file still opens in schema-1 builds.
  const phpObject = Boolean(php_extensions?.length || (php_ini && Object.keys(php_ini).length));
  const php = phpObject
    ? ordered({ version: config.php, extensions: php_extensions, ini: php_ini }, PHP_KEYS)
    : config.php;
  const hasTasks = Boolean(tasks?.length || (hooks && Object.values(hooks).some((h) => h?.length)));
  let schema = phpObject ? Math.max(config.schema, PHP_OBJECT_SCHEMA) : config.schema;
  // "logs" (#143) also needs schema 3, or the written file would fail to parse.
  if (hasTasks || config.logs?.length) schema = Math.max(schema, TASKS_SCHEMA);
  const doc = ordered(
    {
      ...rest,
      schema,
      php,
      tasks: tasks?.length
        ? Object.fromEntries(tasks.map((t) => [t.name, ordered(t, TASK_KEYS)]))
        : undefined,
      hooks: hooks ? ordered(hooks, PROJECT_CONFIG_HOOKS) : undefined,
      databases: config.databases?.map((d) => ordered(d, DATABASE_KEYS)),
      queue_workers: config.queue_workers?.map((w) => ordered(w, WORKER_KEYS)),
      processes: config.processes?.map((p) => ordered(p, PROCESS_KEYS)),
    },
    TOP_KEYS.filter((k) => k !== '$schema'),
  );
  return `${JSON.stringify(doc, null, 2)}\n`;
}
