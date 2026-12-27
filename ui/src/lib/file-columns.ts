/**
 * The file list's columns (components/files/FileList.tsx), shared by Files and the Servers SFTP
 * panel: which show, in what order, how wide, and the sort. Pure rules here plus a small hook;
 * each surface keeps its own copy in localStorage (`envkit.files.columns`, `envkit.ssh.columns`).
 *
 * Name is the column that fills the row: its width is a minimum (`minmax(w, 1fr)`), every other
 * column has a fixed width. So the edge between two headers moves like this: left of Name the
 * column before the edge grows (Name gives the room); right of Name the two neighbours trade
 * width (Name keeps its share). Either way the edge follows the pointer.
 */
import { useCallback, useEffect, useState } from 'react';

export type ColumnId = 'name' | 'size' | 'mtime' | 'kind' | 'perm' | 'owner';
export type ColumnSurface = 'files' | 'servers';
export type ColumnSortKey = ColumnId;

export interface ColumnSort {
  key: ColumnSortKey;
  desc: boolean;
}

export interface ColumnPrefs {
  /** Every column, in the order shown (hidden ones keep their place). */
  order: ColumnId[];
  hidden: ColumnId[];
  /** Widths in px set by the user (else the default). Name's is its minimum. */
  widths: Partial<Record<ColumnId, number>>;
  sort: ColumnSort;
  /** Whose prefs these are (its default widths: the Servers panel is narrow). Default: files. */
  surface?: ColumnSurface;
}

export const ALL_COLUMNS: readonly ColumnId[] = ['name', 'size', 'mtime', 'kind', 'perm', 'owner'];

export interface ColumnDef {
  min: number;
  width: number;
  max: number;
  /** Numbers and dates line up at the end. */
  end: boolean;
}

export const COLUMN_DEFS: Record<ColumnId, ColumnDef> = {
  name: { min: 140, width: 220, max: 900, end: false },
  size: { min: 56, width: 88, max: 240, end: true },
  mtime: { min: 72, width: 132, max: 320, end: true },
  kind: { min: 56, width: 104, max: 320, end: false },
  perm: { min: 76, width: 96, max: 240, end: false },
  owner: { min: 56, width: 112, max: 320, end: false },
};

/** Default widths of the Servers SFTP panel (a side panel next to the terminal). */
const SERVERS_WIDTHS: Record<ColumnId, number> = { name: 140, size: 72, mtime: 96, kind: 72, perm: 84, owner: 96 };

/** The gap between cells and the row's side padding (ssh.css .ssh-frow), for the row's minimum width. */
export const COLUMN_GAP = 8;
export const ROW_PAD = 12;
/** One keyboard step (Alt+arrow on a header). */
export const RESIZE_STEP = 16;

export const DEFAULT_COLUMN_SORT: ColumnSort = { key: 'name', desc: false };

const STORE_KEY: Record<ColumnSurface, string> = { files: 'envkit.files.columns', servers: 'envkit.ssh.columns' };
/** The Servers panel's Permissions switch before columns existed. */
const LEGACY_PERM_KEY = 'envkit.ssh.permCol';
const CHANGED = 'envkit:file-columns';

export function defaultColumns(surface: ColumnSurface = 'files'): ColumnPrefs {
  return { order: [...ALL_COLUMNS], hidden: ['kind', 'perm', 'owner'], widths: {}, sort: DEFAULT_COLUMN_SORT, ...(surface === 'servers' ? { surface } : {}) };
}

const isColumn = (x: unknown): x is ColumnId => typeof x === 'string' && (ALL_COLUMNS as readonly string[]).includes(x);
const clamp = (id: ColumnId, w: number) => Math.round(Math.min(COLUMN_DEFS[id].max, Math.max(COLUMN_DEFS[id].min, w)));

/** Anything read back from storage made whole: known ids only, each once, Name always shown. */
export function normalizeColumns(raw: unknown, surface: ColumnSurface = 'files'): ColumnPrefs {
  const d = defaultColumns(surface);
  if (!raw || typeof raw !== 'object') return d;
  const r = raw as Partial<Record<keyof ColumnPrefs, unknown>>;
  const order: ColumnId[] = [];
  for (const id of Array.isArray(r.order) ? r.order : []) if (isColumn(id) && !order.includes(id)) order.push(id);
  for (const id of ALL_COLUMNS) if (!order.includes(id)) order.push(id);
  const hidden = Array.isArray(r.hidden) ? [...new Set(r.hidden.filter(isColumn))].filter((id) => id !== 'name') : d.hidden;
  const widths: Partial<Record<ColumnId, number>> = {};
  if (r.widths && typeof r.widths === 'object') {
    for (const [k, v] of Object.entries(r.widths as Record<string, unknown>)) if (isColumn(k) && typeof v === 'number' && Number.isFinite(v)) widths[k] = clamp(k, v);
  }
  const s = r.sort as Partial<ColumnSort> | undefined;
  const sort = s && isColumn(s.key) ? { key: s.key, desc: s.desc === true } : d.sort;
  return { ...d, order, hidden, widths, sort };
}

export function visibleColumns(p: ColumnPrefs): ColumnId[] {
  return p.order.filter((id) => !p.hidden.includes(id));
}

export function columnWidth(p: ColumnPrefs, id: ColumnId): number {
  return p.widths[id] ?? (p.surface === 'servers' ? SERVERS_WIDTHS[id] : COLUMN_DEFS[id].width);
}

/** The CSS grid template of the header and every row. */
export function gridTemplate(p: ColumnPrefs): string {
  return visibleColumns(p)
    .map((id) => (id === 'name' ? `minmax(${columnWidth(p, id)}px, 1fr)` : `${columnWidth(p, id)}px`))
    .join(' ');
}

/** The narrowest a row gets before the list scrolls sideways. */
export function minRowWidth(p: ColumnPrefs): number {
  const vis = visibleColumns(p);
  return vis.reduce((n, id) => n + columnWidth(p, id), 0) + COLUMN_GAP * Math.max(0, vis.length - 1) + ROW_PAD * 2;
}

export function toggleColumn(p: ColumnPrefs, id: ColumnId): ColumnPrefs {
  if (id === 'name') return p;
  const hidden = p.hidden.includes(id) ? p.hidden.filter((x) => x !== id) : [...p.hidden, id];
  // A hidden column can't stay the sort (nothing would show why the rows are in that order).
  const sort = hidden.includes(p.sort.key) ? DEFAULT_COLUMN_SORT : p.sort;
  return { ...p, hidden, sort };
}

/** Order, shown columns and widths back to the defaults; the sort stays. */
export function resetColumns(p: ColumnPrefs): ColumnPrefs {
  const d = defaultColumns(p.surface);
  return { ...d, sort: d.hidden.includes(p.sort.key) ? DEFAULT_COLUMN_SORT : p.sort };
}

/** `id` moved to stand before `before` (null: last). */
export function moveColumn(p: ColumnPrefs, id: ColumnId, before: ColumnId | null): ColumnPrefs {
  if (id === before) return p;
  const rest = p.order.filter((x) => x !== id);
  const at = before === null ? rest.length : rest.indexOf(before);
  if (at < 0) return p;
  const order = [...rest.slice(0, at), id, ...rest.slice(at)];
  return order.every((x, i) => x === p.order[i]) ? p : { ...p, order };
}

/** `id` one place earlier (-1) or later (+1) among the shown columns (Alt+Shift+arrow). */
export function moveColumnBy(p: ColumnPrefs, id: ColumnId, step: -1 | 1): ColumnPrefs {
  const vis = visibleColumns(p);
  const i = vis.indexOf(id);
  const j = i + step;
  if (i < 0 || j < 0 || j >= vis.length) return p;
  return moveColumn(p, id, step < 0 ? vis[j] : (vis[j + 1] ?? null));
}

export function setColumnWidth(p: ColumnPrefs, id: ColumnId, width: number): ColumnPrefs {
  const w = clamp(id, width);
  return w === columnWidth(p, id) ? p : { ...p, widths: { ...p.widths, [id]: w } };
}

/** The focused header made wider (+) or narrower (−) from the keyboard: Name gives or takes the room. */
export function resizeColumnBy(p: ColumnPrefs, id: ColumnId, delta: number): ColumnPrefs {
  return setColumnWidth(p, id, columnWidth(p, id) + delta);
}

/**
 * The edge after column `id` dragged by `delta` px toward the row's end (negative: toward its
 * start; the caller flips the pointer's x in RTL). `start` is the prefs when the drag began, so
 * the widths follow the pointer without drift. See the header comment for the two cases.
 */
export function resizeEdge(start: ColumnPrefs, id: ColumnId, delta: number): ColumnPrefs {
  const vis = visibleColumns(start);
  const i = vis.indexOf(id);
  if (i < 0) return start;
  const flex = vis.indexOf('name');
  const a = vis[i];
  const b = vis[i + 1] as ColumnId | undefined;
  const wa = columnWidth(start, a);
  if (i < flex) return setColumnWidth(start, a, wa + delta);
  if (!b) return a === 'name' ? setColumnWidth(start, a, wa + delta) : start;
  const wb = columnWidth(start, b);
  let d = delta;
  // Neither neighbour below its minimum or above its maximum.
  d = Math.min(d, wb - COLUMN_DEFS[b].min);
  d = Math.max(d, wb - COLUMN_DEFS[b].max);
  if (a !== 'name') {
    d = Math.max(d, COLUMN_DEFS[a].min - wa);
    d = Math.min(d, COLUMN_DEFS[a].max - wa);
  }
  let next = setColumnWidth(start, b, wb - d);
  if (a !== 'name') next = setColumnWidth(next, a, wa + d);
  return next;
}

/** Double-click on an edge: the column as wide as its widest cell (`contents`, px) plus padding. */
export function autoFitWidth(id: ColumnId, contents: number[]): number {
  return clamp(id, Math.max(0, ...contents) + 12);
}

/**
 * Where a dragged header lands: before the first shown column whose middle is past the pointer
 * (in reading order; RTL reads right to left). Returns the column it goes before, or null (last).
 */
export function dropBefore(cells: { id: ColumnId; left: number; right: number }[], x: number, rtl: boolean): ColumnId | null {
  for (const c of cells) {
    const mid = (c.left + c.right) / 2;
    if (rtl ? x > mid : x < mid) return c.id;
  }
  return null;
}

/** The next sort after a click on a header: the same column flips; another starts ascending (dates newest first). */
export function nextColumnSort(cur: ColumnSort, key: ColumnSortKey): ColumnSort {
  if (cur.key === key) return { key, desc: !cur.desc };
  return { key, desc: key === 'mtime' };
}

export function loadColumns(surface: ColumnSurface): ColumnPrefs {
  try {
    const raw = localStorage.getItem(STORE_KEY[surface]);
    if (raw) return normalizeColumns(JSON.parse(raw), surface);
    const d = defaultColumns(surface);
    if (surface === 'servers' && localStorage.getItem(LEGACY_PERM_KEY) === '1') return { ...d, hidden: d.hidden.filter((x) => x !== 'perm') };
    return d;
  } catch {
    return defaultColumns(surface);
  }
}

export function saveColumns(surface: ColumnSurface, p: ColumnPrefs): void {
  try {
    localStorage.setItem(STORE_KEY[surface], JSON.stringify(p));
  } catch {
    /* private mode / full: the change still holds for this window */
  }
  if (typeof window !== 'undefined') window.dispatchEvent(new CustomEvent(CHANGED, { detail: surface }));
}

/**
 * A surface's columns, saved on every change and kept in step between the lists that show it
 * (several SFTP panels in a split, a torn-off Servers window).
 */
export function useColumnPrefs(surface: ColumnSurface): [ColumnPrefs, (next: ColumnPrefs | ((p: ColumnPrefs) => ColumnPrefs)) => void] {
  const [prefs, setPrefs] = useState<ColumnPrefs>(() => loadColumns(surface));
  useEffect(() => {
    const reload = (e: Event) => {
      if (e instanceof StorageEvent ? e.key === STORE_KEY[surface] : (e as CustomEvent).detail === surface) setPrefs(loadColumns(surface));
    };
    window.addEventListener(CHANGED, reload);
    window.addEventListener('storage', reload);
    return () => {
      window.removeEventListener(CHANGED, reload);
      window.removeEventListener('storage', reload);
    };
  }, [surface]);
  const update = useCallback(
    (next: ColumnPrefs | ((p: ColumnPrefs) => ColumnPrefs)) => {
      setPrefs((cur) => {
        const v = typeof next === 'function' ? next(cur) : next;
        if (v !== cur) queueMicrotask(() => saveColumns(surface, v));
        return v;
      });
    },
    [surface],
  );
  return [prefs, update];
}
