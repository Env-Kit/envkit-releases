/**
 * Laravel for Go (beta, Rust app): the shapes of sites.laravelGoCreatePlan / createLaravelGo /
 * laravelGoPreparePlan / laravelGoPrepare / laravelGoRun, and the step checklists. Progress lines
 * are `[step:<id>] text` as in Laravel for Rust (crates/envkit-core/src/sites/laravel_go.rs).
 * Go needs no C compiler, so there is no build tools step. Migrate / Route list / Build release
 * share Laravel for Rust's action and result shapes.
 */

import type { LaravelDb } from './laravel-setup';
import type { LaravelRustPreparePlan } from './laravel-rust';

export type { LaravelRustAction as LaravelGoAction, LaravelRustRunResult as LaravelGoRunResult } from './laravel-rust';

export type LaravelGoStepId =
  | 'go'
  | 'node'
  | 'git'
  | 'cli'
  | 'database'
  | 'create'
  | 'features'
  | 'modules'
  | 'env'
  | 'npm'
  | 'build'
  | 'migrate'
  | 'site';

export interface LaravelGoCreatePlan {
  go: { found: boolean; version: string | null; source: 'envkit' | 'system' | null; min: string };
  cli: { found: boolean; version: string };
  node: boolean;
  git: boolean;
  databases: Record<LaravelDb, { installed: boolean; running: boolean }>;
}

export interface LaravelGoCreateResult {
  name: string;
  hostname: string;
  url: string;
  root: string;
  port: number;
  database: LaravelDb;
  dbName: string | null;
  go: string;
  createSeconds: number;
  buildSeconds: number;
  notes?: string[];
}

/** Laravel for Rust's Prepare plan with Go in place of the Rust toolchain. */
export type LaravelGoPreparePlan = Omit<LaravelRustPreparePlan, 'rust'> & {
  go: { found: boolean; version: string | null; min?: string };
};

export interface LaravelGoPrepareResult {
  done: LaravelGoStepId[];
  url: string;
}

/** The steps a new app goes through, in order (the dialog's checklist). */
export function goCreateSteps(): LaravelGoStepId[] {
  return ['go', 'node', 'git', 'cli', 'database', 'create', 'features', 'modules', 'env', 'build', 'migrate', 'site'];
}

/** The steps Prepare runs for a plan and the user's answers. */
export function goPrepareSteps(plan: LaravelGoPreparePlan, answers: { setEnv: boolean; migrate: boolean }): LaravelGoStepId[] {
  const steps: LaravelGoStepId[] = ['go'];
  if (plan.npmInstall) steps.push('npm');
  if (!plan.envExists || (answers.setEnv && plan.envChanges.length > 0) || plan.keyGenerate) steps.push('env');
  if (plan.database.service && plan.database.exists !== true) steps.push('database');
  steps.push('build');
  if (answers.migrate) steps.push('migrate');
  steps.push('site');
  return steps;
}

/** Something still to do before the app runs (the Overview card asks for Prepare only then). */
export function goPrepareNeeded(plan: LaravelGoPreparePlan): boolean {
  return (
    !plan.go.found ||
    plan.npmInstall ||
    !plan.envExists ||
    plan.keyGenerate ||
    !plan.built ||
    !plan.devServer ||
    (!!plan.database.service && plan.database.exists === false)
  );
}
