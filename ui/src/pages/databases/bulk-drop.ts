import { isSystemDatabase } from '@shared/system-databases';

type Engine = string;

/** Redis has numbered databases, no drop; every other engine protects its own system databases. */
export function canBulkDrop(engine: Engine): boolean {
  return engine === 'mysql' || engine === 'postgres' || engine === 'mongodb';
}

/** A database that may be ticked: never an engine system database, never on an engine without drop. */
export function isSelectable(engine: Engine, name: string): boolean {
  return canBulkDrop(engine) && !isSystemDatabase(engine as 'mysql' | 'postgres' | 'mongodb', name);
}

/** The ticked names that are still selectable and still listed, in list order. */
export function effectiveSelection(engine: Engine, all: readonly string[], selected: ReadonlySet<string>): string[] {
  return all.filter((n) => selected.has(n) && isSelectable(engine, n));
}

export type SelectAllState = 'none' | 'some' | 'all';

/** State of the select-all box over the visible (filtered) list. */
export function selectAllState(engine: Engine, visible: readonly string[], selected: ReadonlySet<string>): SelectAllState {
  const sel = visible.filter((n) => isSelectable(engine, n));
  if (sel.length === 0) return 'none';
  const ticked = sel.filter((n) => selected.has(n)).length;
  return ticked === 0 ? 'none' : ticked === sel.length ? 'all' : 'some';
}

/** Select-all: ticks every selectable visible name, or clears them when all were ticked. Others stay as they were. */
export function toggleAllVisible(engine: Engine, visible: readonly string[], selected: ReadonlySet<string>): Set<string> {
  const next = new Set(selected);
  const sel = visible.filter((n) => isSelectable(engine, n));
  if (selectAllState(engine, visible, selected) === 'all') for (const n of sel) next.delete(n);
  else for (const n of sel) next.add(n);
  return next;
}

export function toggleOne(engine: Engine, name: string, selected: ReadonlySet<string>): Set<string> {
  const next = new Set(selected);
  if (!isSelectable(engine, name)) return next;
  if (next.has(name)) next.delete(name);
  else next.add(name);
  return next;
}

/** The word to type to confirm a bulk drop. */
export const BULK_DROP_PHRASE = 'DROP';

export function confirmationMatches(typed: string): boolean {
  return typed.trim() === BULK_DROP_PHRASE;
}

export interface BulkDropResult {
  name: string;
  ok: boolean;
  error?: string;
}

/** How the engine starts the error of a drop it did not do because the copy before it failed (db_server.rs). */
const SNAPSHOT_FAILED = 'The snapshot failed, so nothing was dropped: ';

/** Why the copy failed, when that is what kept the database; null for any other error. */
export function snapshotFailed(error: string | undefined): string | null {
  const at = error?.indexOf(SNAPSHOT_FAILED) ?? -1;
  return error === undefined || at < 0 ? null : error.slice(at + SNAPSHOT_FAILED.length);
}

/** Drops one at a time, keeps going past a failure, and reports each outcome. System names are refused. */
export async function runBulkDrop(
  engine: Engine,
  names: readonly string[],
  dropOne: (name: string) => Promise<unknown>,
  onProgress?: (result: BulkDropResult) => void,
): Promise<BulkDropResult[]> {
  const results: BulkDropResult[] = [];
  for (const name of names) {
    let result: BulkDropResult;
    if (!isSelectable(engine, name)) {
      result = { name, ok: false, error: 'system database' };
    } else {
      try {
        await dropOne(name);
        result = { name, ok: true };
      } catch (e) {
        result = { name, ok: false, error: e instanceof Error ? e.message : String(e) };
      }
    }
    results.push(result);
    onProgress?.(result);
  }
  return results;
}
