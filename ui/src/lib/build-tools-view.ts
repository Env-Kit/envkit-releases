import type { BuildToolsStatus, LaravelRustCreatePlan } from '@shared/laravel-rust';

/** The system gave no answer: the check failed (null) or ended without one (`installed: null`). */
export function buildToolsUnanswered(status: BuildToolsStatus | null): boolean {
  return (status?.installed ?? null) === null;
}

/** The build tools the create form names: only when they are needed and their state is known. */
export function shownBuildTools(plan: LaravelRustCreatePlan['buildTools']): BuildToolsStatus | null {
  return plan.needed && !buildToolsUnanswered(plan.status) ? plan.status : null;
}
