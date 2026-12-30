/**
 * Laravel for Rust (beta, Rust app): the shapes of sites.laravelRustCreatePlan /
 * createLaravelRust / laravelRustPreparePlan / laravelRustPrepare / laravelRustRun, and the step
 * checklists. Progress lines are `[step:<id>] text` as in one-click Laravel
 * (crates/envkit-core/src/sites/laravel_rust.rs, `step`).
 */

import type { LaravelDb, LaravelEnvChange } from './laravel-setup';

export type LaravelRustStepId =
  | 'tools'
  | 'rust'
  | 'node'
  | 'git'
  | 'cli'
  | 'database'
  | 'create'
  | 'features'
  | 'env'
  | 'npm'
  | 'build'
  | 'migrate'
  | 'site';

export interface LaravelRustCreatePlan {
  rust: {
    found: boolean;
    version: string | null;
    source: 'envkit' | 'system' | null;
    min: string;
    windows: boolean;
  };
  /** The C build tools Rust needs; `needed` = nothing here builds the app yet. `status` is null when the check itself failed. */
  buildTools: { needed: boolean; status: BuildToolsStatus | null };
  cli: { found: boolean; version: string };
  node: boolean;
  git: boolean;
  databases: Record<LaravelDb, { installed: boolean; running: boolean }>;
}

/** Tools → Build tools (buildTools.status, crates/envkit-core/src/services/build_tools.rs). */
export interface BuildToolsStatus {
  kind: 'mingw' | 'xcode' | 'cc';
  /** null: the system didn't answer, so neither installed nor missing. */
  installed: boolean | null;
  installable: boolean;
  label: string;
  version?: string;
  downloadMb?: number;
  diskMb?: number;
  license?: string;
  source?: string;
  hint?: string;
}

export interface LaravelRustCreateResult {
  name: string;
  hostname: string;
  url: string;
  root: string;
  port: number;
  database: LaravelDb;
  dbName: string | null;
  rust: string;
  createSeconds: number;
  buildSeconds: number;
  notes: string[];
}

export interface LaravelRustPreparePlan {
  root: string;
  rust: { found: boolean; version: string | null };
  cli: boolean;
  npmInstall: boolean;
  envExists: boolean;
  envExampleExists: boolean;
  envChanges: LaravelEnvChange[];
  keyGenerate: boolean;
  database: {
    kind: LaravelDb | 'postgres' | 'mariadb' | null;
    name: string | null;
    service: 'mariadb' | 'postgres' | null;
    installed: boolean | null;
    running: boolean;
    exists: boolean | null;
  };
  built: boolean;
  devServer: boolean;
  port: number | null;
}

export interface LaravelRustPrepareResult {
  done: LaravelRustStepId[];
  url: string;
}

export type LaravelRustAction = 'migrate' | 'routes' | 'build';

export interface LaravelRustRunResult {
  output: string;
  /** `build`: the release binary cargo made. */
  binary?: string | null;
  /** `routes`: `route:list --json` as the app printed it (null when it printed no JSON list). */
  routes?: unknown;
}

/** The steps a new app goes through, in order (the dialog's checklist). */
export function rustCreateSteps(): LaravelRustStepId[] {
  return ['tools', 'rust', 'node', 'git', 'cli', 'database', 'create', 'features', 'env', 'build', 'migrate', 'site'];
}

/** The steps Prepare runs for a plan and the user's answers. */
export function rustPrepareSteps(
  plan: LaravelRustPreparePlan,
  answers: { setEnv: boolean; migrate: boolean },
): LaravelRustStepId[] {
  const steps: LaravelRustStepId[] = ['tools', 'rust'];
  if (plan.npmInstall) steps.push('npm');
  if (!plan.envExists || (answers.setEnv && plan.envChanges.length > 0) || plan.keyGenerate) steps.push('env');
  if (plan.database.service && plan.database.exists !== true) steps.push('database');
  steps.push('build');
  if (answers.migrate) steps.push('migrate');
  steps.push('site');
  return steps;
}

/** Something still to do before the app runs (the Overview card shows only then). */
export function rustPrepareNeeded(plan: LaravelRustPreparePlan): boolean {
  return (
    !plan.rust.found ||
    plan.npmInstall ||
    !plan.envExists ||
    plan.keyGenerate ||
    !plan.built ||
    !plan.devServer ||
    (!!plan.database.service && plan.database.exists === false)
  );
}

/** The section's Prepare button (Rust and Go). A site that is ready says "again": a plain "Prepare" there read as not prepared yet. */
export function prepareButton(needed: boolean): { label: string; icon: 'tools' | 'refresh' } {
  return needed ? { label: 'laravelRust.prepareOpen', icon: 'tools' } : { label: 'laravelRust.prepareAgain', icon: 'refresh' };
}
