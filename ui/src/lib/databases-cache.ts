import type { DbEngine, DbEngineDetails } from '@shared/ipc';
import { bundledById, runtimeStatus } from '@/lib/store';
import type { Status } from '@/lib/types';
import { envkit } from '@/lib/envkit';

/** Fast engines first — Mongo needs the Node driver and is slowest. */
export const DB_ENGINE_LOAD_ORDER: readonly DbEngine[] = ['mysql', 'postgres', 'mongodb'];

/**
 * One database server on the Databases page: an engine's main server, or an extra
 * MySQL/MariaDB version running next to the active one (`instance`, #105).
 */
export interface DbTarget {
  engine: DbEngine;
  instance?: string;
}

/** Stable cache/React key: `mysql`, or `mysql@5.7.44` for an extra instance. */
export function dbTargetKey(target: DbTarget): string {
  return target.instance ? `${target.engine}@${target.instance}` : target.engine;
}

const cache = new Map<string, DbEngineDetails>();
const inFlight = new Map<string, Promise<DbEngineDetails>>();

export function getDbEngineDetailsCached(target: DbTarget): DbEngineDetails | undefined {
  return cache.get(dbTargetKey(target));
}

export function setDbEngineDetailsCached(details: DbEngineDetails): void {
  cache.set(dbTargetKey(details), details);
}

export function clearDbEngineDetailsCached(key?: string): void {
  if (key) cache.delete(key);
  else cache.clear();
}

export function snapshotDbEngineDetailsCache(): Record<string, DbEngineDetails> {
  return Object.fromEntries(cache);
}

/** Running servers in load order: each engine's main server, then its extra instances. */
export function runningDbTargets(status: Status | null): DbTarget[] {
  if (!status) return [];
  const out: DbTarget[] = [];
  for (const engine of DB_ENGINE_LOAD_ORDER) {
    if (bundledById(status, engine)?.installed && runtimeStatus(status, engine).state === 'running') {
      out.push({ engine });
    }
    if (engine === 'mysql') {
      for (const s of status.services ?? []) {
        if (s.kind === 'mysql-instance' && s.version && s.state === 'running') {
          out.push({ engine, instance: s.version });
        }
      }
    }
  }
  return out;
}

/**
 * `cache`: the cached list when there is one. `fresh`: never the cached list (a site create or
 * remove may have changed the databases since), but a load already in flight is joined (it
 * started after the page was asked for, e.g. the sidebar hover prefetch). `force`: a new load.
 */
export type DbLoadMode = 'cache' | 'fresh' | 'force';

async function fetchEngineDetails(target: DbTarget, mode: DbLoadMode = 'cache'): Promise<DbEngineDetails> {
  const key = dbTargetKey(target);
  if (mode === 'cache') {
    const cached = cache.get(key);
    if (cached) return cached;
  }
  if (mode !== 'force') {
    const pending = inFlight.get(key);
    if (pending) return pending;
  }

  const job = envkit.databases
    .engineDetails(target.engine, target.instance)
    .then((data) => {
      cache.set(key, data);
      return data;
    })
    .finally(() => {
      inFlight.delete(key);
    });
  inFlight.set(key, job);
  return job;
}

/** Load running servers one at a time so MySQL lists appear before Mongo probes. */
export async function loadDbEngineDetailsSequential(
  targets: readonly DbTarget[],
  opts?: { force?: boolean; fresh?: boolean; onEngine?: (details: DbEngineDetails) => void },
): Promise<void> {
  const mode: DbLoadMode = opts?.force ? 'force' : opts?.fresh ? 'fresh' : 'cache';
  for (const target of targets) {
    const data = await fetchEngineDetails(target, mode);
    opts?.onEngine?.(data);
  }
}

/** Warm cache on sidebar hover — same sequential order, fire-and-forget. */
export function prefetchDatabasesDetails(status: Status | null): void {
  const targets = runningDbTargets(status);
  if (targets.length === 0) return;
  void loadDbEngineDetailsSequential(targets);
}

export async function reloadDbEngineDetails(target: DbTarget): Promise<DbEngineDetails> {
  cache.delete(dbTargetKey(target));
  return fetchEngineDetails(target, 'force');
}
