// Secrets page logic that needs no React: grouping, filtering, the export preview per mode, the
// backup passphrase rule and the clipboard's 30-second clear.
import { SECRET_ENVIRONMENTS, type EnvChange, type EnvImportPreview, type SecretItem, type SecretType } from '@shared/secrets';

import type { IconName } from '@/components/Icon';

export const SECRET_TYPES: SecretType[] = ['kv', 'token', 'db', 'note'];
/** Each type's icon: the type picker's tiles and the list's type badge. */
export const SECRET_TYPE_ICON: Record<SecretType, IconName> = { kv: 'key', token: 'ticket', db: 'navDatabases', note: 'stickyNote' };
/** The shortest backup passphrase (the engine's ekx::MIN_PASSPHRASE). */
export const MIN_PASSPHRASE = 10;
/** How long a copied value stays on the clipboard. */
export const CLIPBOARD_CLEAR_MS = 30_000;
/** How long a revealed value stays shown. */
export const REVEAL_MS = 30_000;
/** The project of a secret that belongs to no project (the "Shared" bucket). */
export const SHARED_PROJECT = '';

/** An environment's colour: Local the brand mint, Staging amber, Production red, custom neutral. */
export type EnvTone = 'primary' | 'warning' | 'danger' | 'neutral';
export function envTone(env: string): EnvTone {
  if (env === 'local') return 'primary';
  if (env === 'staging') return 'warning';
  if (env === 'production') return 'danger';
  return 'neutral';
}

export interface ProjectBucket {
  /** SHARED_PROJECT for the Shared bucket. */
  project: string;
  count: number;
}

/** The Projects column: named projects A–Z with their counts, then Shared (always there). */
export function projectBuckets(items: SecretItem[]): ProjectBucket[] {
  const counts = new Map<string, number>();
  for (const it of items) counts.set(it.project, (counts.get(it.project) ?? 0) + 1);
  const shared = counts.get(SHARED_PROJECT) ?? 0;
  counts.delete(SHARED_PROJECT);
  return [
    ...[...counts.entries()].sort(([a], [b]) => a.localeCompare(b, undefined, { sensitivity: 'base' })).map(([project, count]) => ({ project, count })),
    { project: SHARED_PROJECT, count: shared },
  ];
}

/** The environment pills for a project (all projects when undefined): the built-in three always, then custom ones in use. */
export function environmentCounts(items: SecretItem[], project?: string): { environment: string; count: number }[] {
  const counts = new Map<string, number>(SECRET_ENVIRONMENTS.map((e) => [e, 0]));
  for (const it of items) {
    if (project !== undefined && it.project !== project) continue;
    counts.set(it.environment, (counts.get(it.environment) ?? 0) + 1);
  }
  return [...counts.entries()].sort(([a], [b]) => envOrder(a, b)).map(([environment, count]) => ({ environment, count }));
}

/** The secrets a selection shows: one project (undefined: all), one environment (null: all), the search. */
export function filterSecrets(items: SecretItem[], sel: { project?: string; environment?: string | null; query?: string }): SecretItem[] {
  return items.filter((it) => (sel.project === undefined || it.project === sel.project) && (!sel.environment || it.environment === sel.environment) && matchesSearch(it, sel.query ?? ''));
}

/**
 * A .env name that looks like a secret (KEY, SECRET, TOKEN, PASSWORD …). The engine applies the
 * same rule on import with onlySecrets (vault.rs looks_like_secret): keep them in step.
 */
export function looksLikeSecret(name: string): boolean {
  const n = name.toUpperCase();
  return ['KEY', 'SECRET', 'TOKEN', 'PASS', 'PWD', 'CREDENTIAL', 'PRIVATE'].some((w) => n.includes(w));
}

export type ImportRow = { name: string; status: EnvImportPreview['entries'][number]['status'] };

/** The import preview with "Only keys that look like secrets": the others marked skipped, listed last. */
export function importView(entries: EnvImportPreview['entries'], onlySecrets: boolean): ImportRow[] {
  if (!onlySecrets) return entries.map((e) => ({ ...e }));
  const kept = entries.filter((e) => looksLikeSecret(e.name)).map((e) => ({ ...e }));
  const skipped = entries.filter((e) => !looksLikeSecret(e.name)).map((e) => ({ name: e.name, status: 'skipped' as const }));
  return [...kept, ...skipped];
}

/** How many secrets an import saves: the new ones, and the changed ones when they replace. */
export function importCount(rows: ImportRow[], overwrite: boolean): number {
  return rows.filter((r) => r.status === 'new' || (overwrite && r.status === 'changed')).length;
}

export interface SecretGroup {
  project: string;
  environments: { environment: string; items: SecretItem[] }[];
  count: number;
}

/** local, staging, production first (in that order), then custom names A–Z. */
export function envOrder(a: string, b: string): number {
  const ia = (SECRET_ENVIRONMENTS as readonly string[]).indexOf(a);
  const ib = (SECRET_ENVIRONMENTS as readonly string[]).indexOf(b);
  if (ia >= 0 || ib >= 0) return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
  return a.localeCompare(b);
}

/** Matches the search text against the name, project, environment and type (never a value). */
export function matchesSearch(item: SecretItem, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return [item.name, item.project, item.environment, item.type].some((s) => s.toLowerCase().includes(q));
}

/** Project → environment → items, projects A–Z, environments in envOrder, names A–Z. */
export function groupSecrets(items: SecretItem[], query = ''): SecretGroup[] {
  const byProject = new Map<string, Map<string, SecretItem[]>>();
  for (const it of items) {
    if (!matchesSearch(it, query)) continue;
    const envs = byProject.get(it.project) ?? new Map<string, SecretItem[]>();
    const list = envs.get(it.environment) ?? [];
    list.push(it);
    envs.set(it.environment, list);
    byProject.set(it.project, envs);
  }
  return [...byProject.entries()]
    .sort(([a], [b]) => a.localeCompare(b, undefined, { sensitivity: 'base' }))
    .map(([project, envs]) => {
      const environments = [...envs.entries()]
        .sort(([a], [b]) => envOrder(a, b))
        .map(([environment, list]) => ({ environment, items: [...list].sort((x, y) => x.name.localeCompare(y.name, undefined, { sensitivity: 'base' })) }));
      return { project, environments, count: environments.reduce((n, e) => n + e.items.length, 0) };
    });
}

/** The projects to offer: the sites' names and the projects already in the vault, A–Z. */
export function projectChoices(siteNames: string[], items: SecretItem[]): string[] {
  return [...new Set([...siteNames, ...items.map((i) => i.project)].filter(Boolean))].sort((a, b) => a.localeCompare(b, undefined, { sensitivity: 'base' }));
}

/** One row of the project picker (Secrets → Add secret / Import / Export → Project). */
export type ProjectPickerRow =
  | { kind: 'shared'; value: typeof SHARED_PROJECT }
  | { kind: 'project'; value: string }
  /** The typed name is not in the list: offered as-is (any name is a project). */
  | { kind: 'custom'; value: string };

/**
 * The picker's rows for what is typed: Shared first, then the projects (`projectChoices` order)
 * whose name or site domain contains the text, those that start with it first, then the typed
 * name itself when it matches no project exactly. Without text (or `showAll`, the list just
 * opened on the saved value) every row is offered.
 */
export function projectPickerRows(
  projects: string[],
  query: string,
  opts: { sharedLabel: string; hostOf?: (project: string) => string | undefined; showAll?: boolean },
): ProjectPickerRow[] {
  const typed = query.trim();
  const q = opts.showAll ? '' : typed.toLowerCase();
  const rows: ProjectPickerRow[] = [];
  if (!q || opts.sharedLabel.toLowerCase().includes(q)) rows.push({ kind: 'shared', value: SHARED_PROJECT });
  const hits = projects
    .map((p, i) => {
      const name = p.toLowerCase();
      const host = opts.hostOf?.(p)?.toLowerCase() ?? '';
      const rank = !q ? 0 : name.startsWith(q) || host.startsWith(q) ? 0 : name.includes(q) || host.includes(q) ? 1 : -1;
      return { p, i, rank };
    })
    .filter((h) => h.rank >= 0)
    .sort((a, b) => a.rank - b.rank || a.i - b.i);
  rows.push(...hits.map((h) => ({ kind: 'project' as const, value: h.p })));
  if (!opts.showAll && typed && !projects.includes(typed)) rows.push({ kind: 'custom', value: typed });
  return rows;
}

/** The environments to offer: the built-in three, then custom ones already used. */
export function environmentChoices(items: SecretItem[]): string[] {
  const custom = [...new Set(items.map((i) => i.environment))].filter((e) => !(SECRET_ENVIRONMENTS as readonly string[]).includes(e));
  return [...SECRET_ENVIRONMENTS, ...custom.sort((a, b) => a.localeCompare(b))];
}

/** A name a .env file can hold (the engine's vault::valid_key). */
export function isEnvKey(name: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_.-]*$/.test(name);
}

/**
 * The export preview for a mode: the engine previews a merge; a replace leaves out the lines that
 * are only in the file.
 */
export function exportView(changes: { name: string; change: EnvChange }[], mode: 'merge' | 'replace'): { name: string; change: EnvChange }[] {
  return changes.map((c) => (c.change === 'keep' || c.change === 'remove' ? { ...c, change: mode === 'merge' ? 'keep' : 'remove' } : c));
}

/** Counts per change, for the preview's summary line. */
export function changeCounts(changes: { change: EnvChange }[]): Record<EnvChange, number> {
  const out: Record<EnvChange, number> = { add: 0, change: 0, same: 0, keep: 0, remove: 0 };
  for (const c of changes) out[c.change] += 1;
  return out;
}

/** Why a backup passphrase can't be used yet (null: it can). */
export function passphraseProblem(pass: string, again: string): 'short' | 'mismatch' | null {
  if ([...pass].length < MIN_PASSPHRASE) return 'short';
  if (pass !== again) return 'mismatch';
  return null;
}

export interface ClipboardLike {
  writeText: (text: string) => Promise<void>;
  readText?: () => Promise<string>;
}

/**
 * Clears the clipboard after `ms`, unless something else was copied since (when the clipboard can
 * be read). Returns a cancel function. A newer copy of a secret cancels the older timer.
 */
export function scheduleClipboardClear(value: string, clipboard: ClipboardLike, ms = CLIPBOARD_CLEAR_MS, timers?: { set: typeof setTimeout; clear: typeof clearTimeout }): () => void {
  // Never call the browser's timers as methods of another object: WebView2/WebKit brand-check
  // `this` and throw "Illegal invocation", so the clear never ran (1.0.12-test.1).
  const set = timers ? timers.set.bind(timers) : (fn: () => void, delay: number) => globalThis.setTimeout(fn, delay);
  const clear = timers ? timers.clear.bind(timers) : (handle: ReturnType<typeof setTimeout>) => globalThis.clearTimeout(handle);
  const id = set(() => {
    void (async () => {
      try {
        if (clipboard.readText) {
          const now = await clipboard.readText().catch(() => value);
          if (now !== value) return;
        }
        await clipboard.writeText('');
      } catch {
        // A refused clipboard (unfocused window): nothing more to do.
      }
    })();
  }, ms);
  return () => clear(id);
}
