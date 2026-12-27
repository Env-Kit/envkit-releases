/**
 * One-click Laravel (Rust app): the shapes of sites.laravelCreatePlan / createLaravelApp /
 * laravelPreparePlan / laravelPrepare, and the `[step:<id>] text` progress lines the engine
 * sends (crates/envkit-core/src/sites/laravel_setup.rs, `step`).
 */

export type LaravelDb = 'mysql' | 'pgsql' | 'sqlite';

export type LaravelStepId =
  | 'php'
  | 'composer'
  | 'database'
  | 'node'
  | 'create'
  | 'install'
  | 'env'
  | 'key'
  | 'migrate'
  | 'assets'
  | 'storage'
  | 'site';

export interface LaravelCreatePlan {
  php: { installed: string[]; suggested: string | null; willInstall: boolean };
  composer: boolean;
  databases: Record<LaravelDb, { installed: boolean; running: boolean }>;
  /** A MySQL that isn't EnvKit's already listening on the MySQL port (DBngin, Laragon, a service). */
  externalMysql?: { port: number; program: string | null; path: string | null } | null;
  mailpit: boolean;
  node: boolean;
  webServer: string;
}

export interface LaravelCreateOptions {
  starterKit?: string;
  database: LaravelDb;
  php?: string;
  /** With `mysql`: the user's own server. Nothing is installed; EnvKit logs in and makes the
   *  database there when it can (`database`, else a name from the project name). */
  externalDb?: { host?: string; port: number; user?: string; password?: string; database?: string };
}

export interface LaravelCreateResult {
  name: string;
  hostname: string;
  url: string;
  root: string;
  php: string;
  database: LaravelDb;
  dbName: string | null;
  warnings: string[];
}

export interface LaravelEnvChange {
  key: string;
  current: string | null;
  value: string;
}

export interface LaravelPreparePlan {
  laravel?: true;
  appDir: string;
  docRoot: string;
  composerInstall: boolean;
  envExists: boolean;
  envExampleExists: boolean;
  envChanges: LaravelEnvChange[];
  keyGenerate: boolean;
  database: {
    connection: string;
    name: string | null;
    service: 'mariadb' | 'postgres' | null;
    installed: boolean | null;
    running: boolean;
    exists: boolean | null;
  };
  storageLink: boolean;
  php: { constraint: string | null; current: string | null; suggested: string | null };
}

/**
 * The plan for a site Prepare Laravel can't handle: the Site page calls a project with an
 * `artisan` file Laravel, but Prepare also needs laravel/framework in composer.json.
 */
export interface LaravelPrepareNotLaravel {
  laravel: false;
}

export function isNotLaravelPlan(plan: LaravelPreparePlan | LaravelPrepareNotLaravel): plan is LaravelPrepareNotLaravel {
  return plan.laravel === false;
}

export interface LaravelPrepareResult {
  done: LaravelStepId[];
  url: string;
}

/** One progress line: its step and text (`[step:migrate] php artisan migrate…`). */
export function parseStepLine(line: string): { step: LaravelStepId | null; text: string } {
  const m = /^\[step:([a-z]+)\]\s?(.*)$/s.exec(line);
  if (!m) return { step: null, text: line };
  return { step: m[1] as LaravelStepId, text: m[2] ?? '' };
}

/** The steps a new project goes through, in order (what the dialog's checklist shows). */
export function createSteps(o: { starterKit?: boolean }): LaravelStepId[] {
  const steps: LaravelStepId[] = ['php', 'composer', 'database'];
  if (o.starterKit) steps.push('node');
  steps.push('create', 'env', 'key', 'migrate', 'assets', 'site');
  return steps;
}

/** The steps Prepare Laravel will run for a plan and the user's answers. */
export function prepareSteps(
  plan: LaravelPreparePlan,
  answers: { setEnv: boolean; migrate: boolean },
): LaravelStepId[] {
  const steps: LaravelStepId[] = [];
  if (plan.composerInstall) steps.push('install');
  if (!plan.envExists || (answers.setEnv && plan.envChanges.length > 0)) steps.push('env');
  if (plan.keyGenerate) steps.push('key');
  if (plan.database.service && plan.database.exists !== true) steps.push('database');
  if (answers.migrate) steps.push('migrate');
  if (plan.storageLink) steps.push('storage');
  return steps;
}

export type StepState = 'pending' | 'active' | 'done' | 'failed';

/**
 * Each step's state from the lines seen so far: a step is done once a later one has started;
 * the last one seen is active (failed when `failed`); a run that finished marks all done.
 */
export function stepStates<S extends string = LaravelStepId>(
  steps: S[],
  lines: string[],
  end: 'running' | 'done' | 'failed',
): Record<string, StepState> {
  // Lines of steps outside this checklist (a sub-step) leave the active one as it is.
  const seen = lines
    .map((l) => parseStepLine(l).step as string | null)
    .filter((s): s is S => !!s && (steps as string[]).includes(s));
  const last = seen.length > 0 ? seen[seen.length - 1] : undefined;
  const lastIdx = last ? steps.indexOf(last) : -1;
  const out: Record<string, StepState> = {};
  steps.forEach((s, i) => {
    if (end === 'done') out[s] = 'done';
    else if (i < lastIdx) out[s] = 'done';
    else if (i === lastIdx) out[s] = end === 'failed' ? 'failed' : 'active';
    else out[s] = 'pending';
  });
  if (end === 'failed' && lastIdx < 0 && steps[0]) out[steps[0]] = 'failed';
  return out;
}

/**
 * The database line under the form. With "Use my own MySQL" unticked while another program
 * holds the MySQL port, EnvKit's MariaDB can't start there: say so (it read "is stopped.
 * EnvKit starts it."). Null when nothing needs saying.
 */
export function laravelDbHint(o: {
  db: LaravelDb;
  state: { installed: boolean; running: boolean } | undefined;
  ownMysql: boolean;
  externalMysql: { port: number } | null | undefined;
}): 'dbPortTaken' | 'dbWillInstall' | 'dbWillStart' | null {
  if (!o.state || o.db === 'sqlite') return null;
  // "Use my own MySQL / MariaDB server": EnvKit's server is neither installed nor started.
  if (o.db === 'mysql' && o.ownMysql) return null;
  if (o.db === 'mysql' && o.externalMysql && !o.state.running) return 'dbPortTaken';
  if (!o.state.installed) return 'dbWillInstall';
  if (!o.state.running) return 'dbWillStart';
  return null;
}

/** The dialog's "Use my own MySQL / MariaDB server" fields. */
export interface OwnDbForm {
  host: string;
  port: string;
  user: string;
  password: string;
  database: string;
}

/**
 * The `externalDb` to send for the own-server fields, or the locale key of what is wrong:
 * host 127.0.0.1 and user root when left empty; the database name, when given, must be one
 * the engine takes (letters, digits and _, not starting with a digit, at most 63).
 */
export function ownDbParams(
  f: OwnDbForm,
): { ok: true; value: NonNullable<LaravelCreateOptions['externalDb']> } | { ok: false; error: 'badPort' | 'badHost' | 'badDatabase' } {
  const port = Number(f.port.trim());
  if (!(Number.isInteger(port) && port >= 1 && port <= 65535)) return { ok: false, error: 'badPort' };
  const host = f.host.trim() || '127.0.0.1';
  if (/[\s"#]/.test(host)) return { ok: false, error: 'badHost' };
  const database = f.database.trim();
  if (database && !/^[A-Za-z_][A-Za-z0-9_]{0,62}$/.test(database)) return { ok: false, error: 'badDatabase' };
  return {
    ok: true,
    value: { host, port, user: f.user.trim() || 'root', password: f.password, ...(database ? { database } : {}) },
  };
}
