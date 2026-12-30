/**
 * Files (the two-pane file manager): pure logic, unit-tested in lib/__tests__/files.test.ts.
 * - paths of either style: this machine's (`C:\Users\a`, `/home/a`) and a server's (POSIX);
 * - sorting (folders first, then the column), the commander's state (two panes, the active one);
 * - the key map (F5 copy, F6 move, F2 rename, F7 new folder, Del / Shift+Del, Tab, ...);
 * - the conflict dialog's steps (one file at a time, or one answer for all the rest).
 */
import { eventKey } from './key-event';
import type { FilesConnId, FilesConnView, FilesEntry, FilesListing, XferConflict, XferJob, XferPolicy } from '@shared/files';
import { EMPTY_SELECTION, type KeyLike, type Selection } from '@/lib/sftp';
import type { ColumnSort, ColumnSortKey } from '@/lib/file-columns';

export const LOCAL = 'local';

/** Whether a path is a Windows one (`C:\…` or `\\server\share`). */
export function isWinPath(p: string): boolean {
  return /^[a-zA-Z]:([\\/]|$)/.test(p) || p.startsWith('\\\\');
}

/** `name` inside `dir`, in the folder's own style. */
export function joinAny(dir: string, name: string): string {
  if (isWinPath(dir)) return `${dir.replace(/[\\/]+$/, '')}\\${name}`;
  return `${dir.replace(/\/+$/, '')}/${name}`.replace(/^\/\//, '/') || '/';
}

/** The folder a path is in (null at a root). */
export function parentAny(p: string): string | null {
  if (isWinPath(p)) {
    const n = p.replace(/[\\/]+$/, '');
    if (/^[a-zA-Z]:$/.test(n)) return null;
    const i = Math.max(n.lastIndexOf('\\'), n.lastIndexOf('/'));
    if (i < 0) return null;
    const up = n.slice(0, i);
    return /^[a-zA-Z]:$/.test(up) ? `${up}\\` : up || null;
  }
  const n = p.replace(/\/+$/, '');
  if (!n || n === '/') return null;
  const i = n.lastIndexOf('/');
  return i <= 0 ? '/' : n.slice(0, i);
}

/** The last part of a path (either style). */
export function baseAny(p: string): string {
  const n = p.replace(/[\\/]+$/, '');
  const i = Math.max(n.lastIndexOf('/'), n.lastIndexOf('\\'));
  return i < 0 ? n : n.slice(i + 1);
}

/** The path bar's parts: each folder from the root (`C:` / `/`) down. */
export function crumbsAny(p: string): { name: string; path: string }[] {
  if (isWinPath(p)) {
    const parts = p.split(/[\\/]+/).filter(Boolean);
    const out: { name: string; path: string }[] = [];
    let acc = '';
    parts.forEach((part, i) => {
      acc = i === 0 ? `${part}\\` : `${acc.replace(/\\$/, '')}\\${part}`;
      out.push({ name: part, path: acc });
    });
    return out;
  }
  const parts = p.split('/').filter(Boolean);
  const out = [{ name: '/', path: '/' }];
  let acc = '';
  for (const part of parts) {
    acc += `/${part}`;
    out.push({ name: part, path: acc });
  }
  return out;
}

/** Whether `inner` is `outer` or inside it (either style). */
export function isWithin(outer: string, inner: string): boolean {
  const n = (s: string) => s.replace(/\\/g, '/').replace(/\/+$/, '');
  const o = n(outer);
  const i = n(inner);
  return i === o || i.startsWith(`${o}/`);
}

export type SortKey = ColumnSortKey;
export type Sort = ColumnSort;
export const DEFAULT_SORT: Sort = { key: 'name', desc: false };

const isDir = (e: FilesEntry) => e.kind === 'dir' || (e.kind === 'link' && e.targetDir === true);

/** A file's extension, lower case ('' for a folder or none): the Type column. */
export function extOf(e: Pick<FilesEntry, 'name' | 'kind'> & { targetDir?: boolean | null }): string {
  if (isDir(e as FilesEntry)) return '';
  const dot = e.name.lastIndexOf('.');
  return dot > 0 ? e.name.slice(dot + 1).toLowerCase() : '';
}

/** `owner:group` (names, else ids): the Owner column. */
export function ownerOf(e: Pick<FilesEntry, 'owner' | 'group' | 'uid' | 'gid'>): string {
  const who = e.owner ?? (typeof e.uid === 'number' ? String(e.uid) : '');
  const grp = e.group ?? (typeof e.gid === 'number' ? String(e.gid) : '');
  return who && grp ? `${who}:${grp}` : who || grp;
}

/** Folders first (always), then by the column; names break ties. Dotfiles hidden unless asked. */
export function sortFiles(entries: readonly FilesEntry[], sort: Sort, showHidden: boolean): FilesEntry[] {
  const byName = (a: FilesEntry, b: FilesEntry) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true });
  const dir = sort.desc ? -1 : 1;
  return entries
    .filter((e) => showHidden || !e.name.startsWith('.'))
    .slice()
    .sort((a, b) => {
      const d = Number(isDir(b)) - Number(isDir(a));
      if (d) return d;
      let c = 0;
      if (sort.key === 'size') c = (a.size ?? 0) - (b.size ?? 0);
      else if (sort.key === 'mtime') c = (a.mtime ?? 0) - (b.mtime ?? 0);
      else if (sort.key === 'kind') c = extOf(a).localeCompare(extOf(b));
      else if (sort.key === 'perm') c = (a.perm ?? -1) - (b.perm ?? -1);
      else if (sort.key === 'owner') c = ownerOf(a).localeCompare(ownerOf(b), undefined, { sensitivity: 'base' });
      return (c || byName(a, b)) * dir;
    });
}

/** The next sort after a click on a column: the same column flips, another starts ascending (dates newest first). */
export function nextSort(cur: Sort, key: SortKey): Sort {
  if (cur.key === key) return { key, desc: !cur.desc };
  return { key, desc: key === 'mtime' };
}

/** The rows in view: sorted, filtered by the folder filter. */
export function visibleFiles(listing: FilesListing | null, sort: Sort, showHidden: boolean, filter: string | null): FilesEntry[] {
  const all = listing ? sortFiles(listing.entries, sort, showHidden) : [];
  const q = (filter ?? '').trim().toLocaleLowerCase();
  return q ? all.filter((e) => e.name.toLocaleLowerCase().includes(q)) : all;
}

// ── The commander's state ─────────────────────────────────────────────────────────────────

export type Side = 0 | 1;

export interface PaneState {
  conn: FilesConnId | null;
  /** The folder asked for (null: the connection's home). */
  path: string | null;
  listing: FilesListing | null;
  loading: boolean;
  error: string | null;
  sel: Selection;
  sort: Sort;
  filter: string | null;
  showHidden: boolean;
  /** Bumped by every navigation, so a late listing of an older one is dropped. */
  seq: number;
}

export interface CommanderState {
  panes: [PaneState, PaneState];
  active: Side;
}

/** Where a commander's load counter starts: the panes' own seq, so a pane kept from an earlier visit
 * (files-memo.ts) does not drop every new listing as stale. */
export function paneSeqs(st: CommanderState): [number, number] {
  return [st.panes[0].seq, st.panes[1].seq];
}

/** An S3 connection's top level lists buckets: a new "folder" there is a bucket. */
export function isBucketList(conn: FilesConnId | null, path: string | null | undefined): boolean {
  return !!conn?.startsWith('s3:') && (!path || path === '/');
}

export function emptyPane(conn: FilesConnId | null, path: string | null = null): PaneState {
  return { conn, path, listing: null, loading: false, error: null, sel: EMPTY_SELECTION, sort: DEFAULT_SORT, filter: null, showHidden: false, seq: 0 };
}

export type CommanderAction =
  | { type: 'activate'; side: Side }
  | { type: 'conn'; side: Side; conn: FilesConnId | null; path?: string | null }
  | { type: 'navigate'; side: Side; path: string | null }
  | { type: 'loaded'; side: Side; seq: number; listing: FilesListing; keep?: boolean }
  | { type: 'failed'; side: Side; seq: number; error: string }
  | { type: 'select'; side: Side; sel: Selection }
  | { type: 'sort'; side: Side; key: SortKey }
  | { type: 'filter'; side: Side; filter: string | null }
  | { type: 'hidden'; side: Side; show: boolean };

function patch(s: CommanderState, side: Side, p: Partial<PaneState>): CommanderState {
  const panes: [PaneState, PaneState] = [s.panes[0], s.panes[1]];
  panes[side] = { ...panes[side], ...p };
  return { ...s, panes };
}

export function commanderReducer(s: CommanderState, a: CommanderAction): CommanderState {
  const pane = 'side' in a ? s.panes[a.side] : null;
  switch (a.type) {
    case 'activate':
      return s.active === a.side ? s : { ...s, active: a.side };
    case 'conn':
      return patch(s, a.side, { ...emptyPane(a.conn, a.path ?? null), sort: pane!.sort, showHidden: pane!.showHidden, loading: !!a.conn, seq: pane!.seq + 1 });
    case 'navigate':
      // A new folder starts with no selection and no filter; the old rows stay until it loads.
      return patch(s, a.side, { path: a.path, loading: true, error: null, sel: a.path === pane!.path ? pane!.sel : EMPTY_SELECTION, filter: a.path === pane!.path ? pane!.filter : null, seq: pane!.seq + 1 });
    case 'loaded': {
      if (a.seq !== pane!.seq) return s;
      const names = new Set(a.listing.entries.map((e) => e.name));
      const items = new Set([...pane!.sel.items].filter((n) => names.has(n)));
      const sel: Selection = a.keep ? { items, anchor: pane!.sel.anchor && names.has(pane!.sel.anchor) ? pane!.sel.anchor : null, focus: pane!.sel.focus && names.has(pane!.sel.focus) ? pane!.sel.focus : null } : EMPTY_SELECTION;
      return patch(s, a.side, { listing: a.listing, path: a.listing.path, loading: false, error: null, sel });
    }
    case 'failed':
      if (a.seq !== pane!.seq) return s;
      return patch(s, a.side, { loading: false, error: a.error });
    case 'select':
      return patch(s, a.side, { sel: a.sel });
    case 'sort':
      return patch(s, a.side, { sort: nextSort(pane!.sort, a.key) });
    case 'filter':
      return patch(s, a.side, { filter: a.filter });
    case 'hidden':
      return patch(s, a.side, { showHidden: a.show });
  }
}

/** The other side. */
export const other = (side: Side): Side => (side === 0 ? 1 : 0);

/** The full paths of the selected rows (or of the focused row when nothing is selected). */
export function selectedPaths(p: PaneState): string[] {
  const here = p.listing?.path;
  if (!here) return [];
  const names = p.sel.items.size ? [...p.sel.items] : p.sel.focus ? [p.sel.focus] : [];
  return names.map((n) => joinAny(here, n));
}

// ── Keys ──────────────────────────────────────────────────────────────────────────────────

export type FilesCommand =
  | 'open'
  | 'parent'
  | 'copy'
  | 'move'
  | 'rename'
  | 'newFolder'
  | 'delete'
  | 'deletePermanent'
  | 'edit'
  | 'switchPane'
  | 'path'
  | 'refresh'
  | 'filter'
  | 'search'
  | 'hidden'
  | 'bookmark'
  | 'bookmarks'
  | 'properties'
  | 'copyPath'
  | 'selectAll'
  | 'clear';

/**
 * The commander's keys (WinSCP / Total Commander): F5 copy to the other side, F6 move, F2 rename,
 * F7 new folder (⌘⇧N), Del or F8 delete (⌘⌫; Shift: permanently, this machine), F4 edit, Tab
 * the other pane, Ctrl/⌘L the path, Ctrl/⌘R refresh, Ctrl/⌘F filter, Ctrl/⌘⇧F search below, Ctrl+H / ⌘⇧. hidden files,
 * Ctrl/⌘D bookmark this folder, Ctrl/⌘B bookmarks, Alt+Enter / ⌘I properties.
 */
export function filesCommandFor(e: KeyLike, mac: boolean): FilesCommand | null {
  const mod = mac ? !!e.metaKey && !e.ctrlKey : !!e.ctrlKey && !e.metaKey;
  const plain = !e.ctrlKey && !e.metaKey && !e.altKey;
  const key = eventKey(e);
  const latin = key.length === 1 && /[a-z.]/i.test(key);
  const k = latin ? key.toLowerCase() : e.code && /^Key[A-Z]$/.test(e.code) && !plain ? e.code.slice(3).toLowerCase() : key;
  if (plain) {
    if (e.shiftKey) {
      // Shift+Tab stays the browser's: back to the pane's toolbar.
      if (k === 'Delete' || k === 'F8') return 'deletePermanent';
      return null;
    }
    switch (k) {
      case 'Enter':
        return 'open';
      case 'Backspace':
        return 'parent';
      case 'F2':
        return 'rename';
      case 'F4':
        return 'edit';
      case 'F5':
        return 'copy';
      case 'F6':
        return 'move';
      case 'F7':
        return 'newFolder';
      case 'F8':
      case 'Delete':
        return 'delete';
      case 'Tab':
        return 'switchPane';
      case 'Escape':
        return 'clear';
    }
    return null;
  }
  if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
    if (k === 'ArrowUp') return 'parent';
    if (k === 'Enter') return 'properties';
    return null;
  }
  if (!mod || e.altKey) return null;
  if (e.shiftKey) {
    if (k === 'n') return 'newFolder';
    if (k === 'c') return 'copyPath';
    if (k === 'f') return 'search';
    if (mac && (k === '.' || e.code === 'Period')) return 'hidden';
    if (mac && k === 'Backspace') return 'deletePermanent';
    return null;
  }
  switch (k) {
    case 'l':
      return 'path';
    case 'r':
      return 'refresh';
    case 'f':
      return 'filter';
    case 'h':
      return mac ? null : 'hidden';
    case 'd':
      return 'bookmark';
    case 'b':
      return 'bookmarks';
    case 'a':
      return 'selectAll';
    case 'i':
      return mac ? 'properties' : null;
    case 'Backspace':
      return mac ? 'delete' : null;
    case 'ArrowUp':
      return mac ? 'parent' : null;
    case 'ArrowDown':
      return mac ? 'open' : null;
  }
  return null;
}

/** A command's shortcut as the menus show it. */
export function filesShortcut(cmd: FilesCommand, mac: boolean): string {
  const m = mac ? '⌘' : 'Ctrl+';
  const map: Partial<Record<FilesCommand, string>> = {
    copy: 'F5',
    move: 'F6',
    rename: 'F2',
    newFolder: mac ? '⌘⇧N' : 'F7',
    delete: mac ? '⌘⌫' : 'Del',
    deletePermanent: mac ? '⌘⇧⌫' : 'Shift+Del',
    edit: 'F4',
    path: `${m}L`,
    refresh: `${m}R`,
    filter: `${m}F`,
    search: mac ? '⌘⇧F' : 'Ctrl+Shift+F',
    hidden: mac ? '⌘⇧.' : 'Ctrl+H',
    bookmark: `${m}D`,
    bookmarks: `${m}B`,
    properties: mac ? '⌘I' : 'Alt+Enter',
    copyPath: mac ? '⌘⇧C' : 'Ctrl+Shift+C',
    selectAll: `${m}A`,
  };
  return map[cmd] ?? '';
}

// ── Conflicts ─────────────────────────────────────────────────────────────────────────────

export type ConflictChoice = Exclude<XferPolicy, 'ask'>;

export interface ConflictState {
  list: XferConflict[];
  /** The one asked about now. */
  index: number;
  perItem: Record<string, ConflictChoice>;
  /** The answer for every one not decided on its own (Apply to all). */
  all: ConflictChoice | null;
}

export function startConflicts(list: XferConflict[]): ConflictState {
  return { list, index: 0, perItem: {}, all: null };
}

/** The user answered the current file (and maybe every remaining one). */
export function answerConflict(s: ConflictState, choice: ConflictChoice, applyAll: boolean): ConflictState {
  const cur = s.list[s.index];
  if (!cur) return s;
  if (applyAll) return { ...s, all: choice, index: s.list.length };
  return { ...s, perItem: { ...s.perItem, [cur.dst]: choice }, index: s.index + 1 };
}

export function conflictsDone(s: ConflictState): boolean {
  return s.index >= s.list.length;
}

/** The copy's policy and per-file answers once every conflict is settled (an undecided one is skipped). */
export function conflictPolicy(s: ConflictState): { policy: ConflictChoice; perItem: Record<string, ConflictChoice> } {
  return { policy: s.all ?? 'skip', perItem: s.perItem };
}

/** Which side is newer: 'src', 'dst', or null (same time, or not known). */
export function newerSide(c: Pick<XferConflict, 'srcMtime' | 'dstMtime'>): 'src' | 'dst' | null {
  if (typeof c.srcMtime !== 'number' || typeof c.dstMtime !== 'number' || c.srcMtime === c.dstMtime) return null;
  return c.srcMtime > c.dstMtime ? 'src' : 'dst';
}

// ── The queue ─────────────────────────────────────────────────────────────────────────────

export const activeJob = (j: Pick<XferJob, 'state'>) => j.state === 'queued' || j.state === 'running';

/**
 * What a queue row shows on its right: the speed while bytes move, "Reconnecting…" while a running
 * job waits to retry after a dropped connection (the engine's note ends the retry when the next
 * run starts), else its state. Never a stale rate on a retrying, failed or paused job.
 */
export function jobStatus(j: Pick<XferJob, 'state' | 'speed' | 'error' | 'attempts'>): { kind: 'speed'; speed: number } | { kind: 'reconnecting' } | { kind: 'state' } {
  if (j.state !== 'running') return { kind: 'state' };
  if (j.error && j.attempts > 0) return { kind: 'reconnecting' };
  return j.speed > 0 ? { kind: 'speed', speed: j.speed } : { kind: 'state' };
}

export interface QueueSummary {
  /** Running and waiting together (what Pause all reaches). */
  active: number;
  running: number;
  /** Queued: waiting for a free slot. */
  waiting: number;
  paused: number;
  failed: number;
  done: number;
  /** Bytes done and total of the unfinished ones (0-1 progress; null when there are none). */
  progress: number | null;
}

export function queueSummary(jobs: readonly XferJob[]): QueueSummary {
  let active = 0;
  let running = 0;
  let waiting = 0;
  let paused = 0;
  let failed = 0;
  let done = 0;
  let total = 0;
  let got = 0;
  for (const j of jobs) {
    if (activeJob(j)) {
      active++;
      if (j.state === 'running') running++;
      else waiting++;
    } else if (j.state === 'paused') paused++;
    else if (j.state === 'failed') failed++;
    else if (j.state === 'done') done++;
    if (activeJob(j) || j.state === 'paused') {
      total += j.size;
      got += Math.min(j.done, j.size);
    }
  }
  return { active, running, waiting, paused, failed, done, progress: total > 0 ? got / total : active + paused > 0 ? 0 : null };
}

/** The queue bar's words: running and waiting each counted ("1 running · 2 waiting"), else the paused, failed or done. */
export function queueSummaryParts(sum: QueueSummary): { key: string; count: number }[] {
  if (sum.active > 0) {
    const parts: { key: string; count: number }[] = [];
    if (sum.running > 0) parts.push({ key: 'files.queue.running', count: sum.running });
    if (sum.waiting > 0) parts.push({ key: 'files.queue.waiting', count: sum.waiting });
    return parts;
  }
  if (sum.paused > 0) return [{ key: 'files.queue.paused', count: sum.paused }];
  if (sum.failed > 0) return [{ key: 'files.queue.failed', count: sum.failed }];
  return [{ key: 'files.queue.done', count: sum.done }];
}

/** The i18n context of "the Trash" on this OS: Windows calls it the Recycle Bin. */
export function binContext(platform: string | undefined): 'win' | undefined {
  return platform === 'win32' ? 'win' : undefined;
}

/** The saved sessions a job's server side(s) belong to (`ssh:<id>` connections). */
export function jobSessions(j: Pick<XferJob, 'src' | 'dst'>): string[] {
  const out: string[] = [];
  for (const end of [j.src, j.dst]) {
    // A server's tab key is its session id; a storage connection's is its conn id (ftp:<id>).
    const id = end.conn.startsWith('ssh:') ? end.conn.slice(4) : /^(ftp|s3):./.test(end.conn) ? end.conn : '';
    if (id && !out.includes(id)) out.push(id);
  }
  return out;
}

/** A job that stopped because its server needs the user to sign in (a password, a host key). */
export function needsSignIn(j: Pick<XferJob, 'state' | 'errorCode'>): boolean {
  return j.state === 'failed' && j.errorCode === 'AUTH';
}

/**
 * The jobs to retry now: ones the user asked to continue (`pending`) that stopped for a sign-in,
 * once every server of theirs is connected.
 */
export function retryAfterSignIn(pending: ReadonlySet<string>, jobs: readonly XferJob[], conns: readonly FilesConnView[]): string[] {
  const up = new Set(conns.filter((c) => c.state.phase === 'connected').map((c) => c.conn));
  return jobs.filter((j) => pending.has(j.id) && needsSignIn(j) && [j.src.conn, j.dst.conn].every((c) => c === LOCAL || up.has(c))).map((j) => j.id);
}

/** The folders whose listing a finished job changed (its destination's parent, per connection). */
export function touchedFolders(jobs: readonly XferJob[]): { conn: FilesConnId; dir: string }[] {
  const seen = new Set<string>();
  const out: { conn: FilesConnId; dir: string }[] = [];
  for (const j of jobs) {
    for (const end of [j.dst, j.src]) {
      const dir = parentAny(end.path);
      if (!dir) continue;
      const k = `${end.conn}\n${dir}`;
      if (!seen.has(k)) {
        seen.add(k);
        out.push({ conn: end.conn, dir });
      }
    }
  }
  return out;
}

// ── Bookmarks and recents (this window's localStorage) ────────────────────────────────────

export interface Bookmark {
  /** `local` or the session id. */
  where: string;
  path: string;
}

export function addBookmark(list: readonly Bookmark[], b: Bookmark): Bookmark[] {
  return [b, ...list.filter((x) => !(x.where === b.where && x.path === b.path))].slice(0, 50);
}

export function removeBookmark(list: readonly Bookmark[], b: Bookmark): Bookmark[] {
  return list.filter((x) => !(x.where === b.where && x.path === b.path));
}

/** The most recently opened sessions first (at most `n`). */
export function pushRecent(list: readonly string[], id: string, n = 6): string[] {
  return [id, ...list.filter((x) => x !== id)].slice(0, n);
}
