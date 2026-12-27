/**
 * Pure state for the Logs viewer v2 table: filtering (whole-entry text or
 * regex + level chips), ordering, pagination, level chips, live appends and
 * the per-source preferences. Kept free of React so it is unit-tested and
 * timed (100k entries) on its own.
 */
import {
  ERROR_LEVELS,
  LOG_LEVELS,
  parseLogEntries,
  utf8Length,
  type EntryLevel,
  type LevelCounts,
  type LogFormat,
  type ParsedEntry,
} from '@shared/log-parse';

export type SortOrder = 'newest' | 'oldest';

export interface EntryQuery {
  text: string;
  regex: boolean;
  hidden: ReadonlySet<EntryLevel>;
  order: SortOrder;
}

export type Matcher = ((text: string, lower: string) => boolean) | null;

/**
 * Compile the search box: a case-insensitive substring, or a regex
 * (case-insensitive). `error` is set for an invalid regex; the filter then
 * matches nothing rather than everything, so the user sees it is wrong.
 */
export function compileMatcher(text: string, regex: boolean): { match: Matcher; error: string | null } {
  const q = text.trim();
  if (!q) return { match: null, error: null };
  if (regex) {
    try {
      const re = new RegExp(q, 'i');
      return { match: (t) => re.test(t), error: null };
    } catch (err) {
      return { match: () => false, error: err instanceof Error ? err.message : String(err) };
    }
  }
  const lower = q.toLowerCase();
  return { match: (_t, l) => l.includes(lower), error: null };
}

/** Lower-cased entry texts, computed once per entry (entries are immutable). */
const lowered = new WeakMap<ParsedEntry, string>();
function lowerOf(e: ParsedEntry): string {
  let l = lowered.get(e);
  if (l === undefined) {
    l = e.text.toLowerCase();
    lowered.set(e, l);
  }
  return l;
}

/**
 * Indices (into `entries`, which is in file order) of the entries to show, in
 * display order. A query matches anywhere in the whole entry (stack frames and
 * context included), as the line view's filter did.
 */
export function filterEntries(entries: readonly ParsedEntry[], q: EntryQuery): { indices: number[]; error: string | null } {
  const { match, error } = compileMatcher(q.text, q.regex);
  const hidden = q.hidden;
  const out: number[] = [];
  const n = entries.length;
  if (q.order === 'newest') {
    for (let i = n - 1; i >= 0; i--) {
      const e = entries[i]!;
      if (hidden.size && hidden.has(e.level)) continue;
      if (match && !match(e.text, lowerOf(e))) continue;
      out.push(i);
    }
  } else {
    for (let i = 0; i < n; i++) {
      const e = entries[i]!;
      if (hidden.size && hidden.has(e.level)) continue;
      if (match && !match(e.text, lowerOf(e))) continue;
      out.push(i);
    }
  }
  return { indices: out, error };
}

export const PAGE_SIZES = [25, 50, 100, 250] as const;

export interface PageInfo {
  page: number;
  pages: number;
  /** Slice [start, end) of the filtered list. */
  start: number;
  end: number;
}

/** Clamp `page` (0-based) to the list and return its slice. */
export function pageOf(total: number, page: number, size: number): PageInfo {
  const pages = Math.max(1, Math.ceil(total / size));
  const p = Math.min(Math.max(0, Math.floor(page)), pages - 1);
  return { page: p, pages, start: p * size, end: Math.min(total, (p + 1) * size) };
}

/** The page (0-based) a filtered position falls on. */
export function pageContaining(position: number, size: number): number {
  return position < 0 ? 0 : Math.floor(position / size);
}

export interface LevelChip {
  level: EntryLevel;
  count: number;
  /** Folded behind "+N more" until expanded. */
  rare: boolean;
}

/** Most chips shown before the rarest fold away. */
export const MAX_VISIBLE_CHIPS = 5;

/**
 * Chips for the levels present in the file, most severe first. With more than
 * {@link MAX_VISIBLE_CHIPS} levels the rarest fold away — never an error-class
 * level, and never one the user has hidden (it must stay visible to undo).
 */
export function levelChips(counts: LevelCounts, hidden: ReadonlySet<EntryLevel>): LevelChip[] {
  const present = LOG_LEVELS.filter((l) => counts[l] > 0 || hidden.has(l));
  const chips = present.map((level) => ({ level, count: counts[level], rare: false }));
  if (chips.length <= MAX_VISIBLE_CHIPS) return chips;
  const foldable = chips
    .filter((c) => !ERROR_LEVELS.has(c.level) && !hidden.has(c.level))
    .sort((a, b) => a.count - b.count || LOG_LEVELS.indexOf(b.level) - LOG_LEVELS.indexOf(a.level));
  const excess = chips.length - MAX_VISIBLE_CHIPS;
  for (const c of foldable.slice(0, excess)) c.rare = true;
  return chips;
}

// ---------------------------------------------------------------- live appends

/** Entries kept in memory while following; the oldest drop off past this. */
export const MAX_LIVE_ENTRIES = 200_000;

export interface LiveState {
  format: LogFormat;
  entries: ParsedEntry[];
  /** Entries dropped from the front (keeps the index column stable). */
  dropped: number;
  /** File offset of the first byte not yet parsed (start of `carry`). */
  next: number;
  /** A trailing partial line waiting for its newline. */
  carry: string;
}

/** Drop the first `bytes` UTF-8 bytes of `s` (an overlapping chunk). */
function skipBytes(s: string, bytes: number): string {
  let n = 0;
  let i = 0;
  while (i < s.length && n < bytes) {
    n += utf8Length(s, i, i + 1 + (s.charCodeAt(i) >= 0xd800 && s.charCodeAt(i) <= 0xdbff ? 1 : 0));
    i += s.charCodeAt(i) >= 0xd800 && s.charCodeAt(i) <= 0xdbff ? 2 : 1;
  }
  return s.slice(i);
}

/**
 * Add a followed chunk (`offset` = its first byte in the file, when the engine
 * says). Returns the same state object when nothing changed. Only whole lines
 * are parsed; a partial last line waits in `carry`. A chunk that starts after
 * `next` (bytes we never saw) restarts from it; an overlapping one is trimmed.
 */
export function appendChunk(state: LiveState, chunk: string, offset?: number): { state: LiveState; added: number } {
  let carry = state.carry;
  let next = state.next;
  let text = chunk;
  if (typeof offset === 'number') {
    const expected = next + utf8Length(carry);
    if (offset > expected) {
      carry = '';
      next = offset;
    } else if (offset < expected) {
      text = skipBytes(text, expected - offset);
    }
  }
  const all = carry + text;
  const nl = all.lastIndexOf('\n');
  if (nl === -1) return { state: { ...state, carry: all, next }, added: 0 };
  const complete = all.slice(0, nl + 1);
  const rest = all.slice(nl + 1);
  const last = state.entries[state.entries.length - 1] ?? null;
  // Only continue the last entry when the new text follows it directly.
  const prev = last && last.offset + last.length === next ? last : null;
  const parsed = parseLogEntries(complete, { format: state.format, baseOffset: next, prev });
  let entries = state.entries;
  if (parsed.updatedPrev || parsed.entries.length) {
    entries = entries.slice();
    if (parsed.updatedPrev) entries[entries.length - 1] = parsed.updatedPrev;
    for (const e of parsed.entries) entries.push(e);
  }
  let dropped = state.dropped;
  if (entries.length > MAX_LIVE_ENTRIES) {
    const cut = entries.length - MAX_LIVE_ENTRIES;
    entries = entries.slice(cut);
    dropped += cut;
  }
  return {
    state: { ...state, entries, dropped, next: next + utf8Length(complete), carry: rest },
    added: parsed.entries.length,
  };
}

/** Index of the entry that starts at — or contains — byte `offset`, or -1. */
export function findEntryAt(entries: readonly ParsedEntry[], offset: number): number {
  let lo = 0;
  let hi = entries.length - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const e = entries[mid]!;
    if (offset < e.offset) hi = mid - 1;
    else if (offset >= e.offset + Math.max(1, e.length)) lo = mid + 1;
    else return mid;
  }
  return -1;
}

// ---------------------------------------------------------------- preferences

const HIDDEN_KEY = (source: string) => `envkit.logs.v2.hidden.${source}`;
const ORDER_KEY = 'envkit.logs.v2.order';
const PAGE_SIZE_KEY = 'envkit.logs.v2.pageSize';

/** Level chips the user turned off for this source (remembered per source). */
export function loadHiddenLevels(source: string): Set<EntryLevel> {
  try {
    const raw = localStorage.getItem(HIDDEN_KEY(source));
    const list = raw ? (JSON.parse(raw) as unknown) : [];
    return new Set(Array.isArray(list) ? list.filter((l): l is EntryLevel => (LOG_LEVELS as readonly string[]).includes(l)) : []);
  } catch {
    return new Set();
  }
}

export function saveHiddenLevels(source: string, hidden: ReadonlySet<EntryLevel>): void {
  try {
    if (hidden.size) localStorage.setItem(HIDDEN_KEY(source), JSON.stringify([...hidden]));
    else localStorage.removeItem(HIDDEN_KEY(source));
  } catch {
    // storage unavailable — the choice just isn't remembered
  }
}

export function loadOrder(): SortOrder {
  try {
    return localStorage.getItem(ORDER_KEY) === 'oldest' ? 'oldest' : 'newest';
  } catch {
    return 'newest';
  }
}

export function saveOrder(order: SortOrder): void {
  try {
    localStorage.setItem(ORDER_KEY, order);
  } catch {
    // ignore
  }
}

export function loadPageSize(): number {
  try {
    const n = Number(localStorage.getItem(PAGE_SIZE_KEY));
    return (PAGE_SIZES as readonly number[]).includes(n) ? n : 50;
  } catch {
    return 50;
  }
}

export function savePageSize(size: number): void {
  try {
    localStorage.setItem(PAGE_SIZE_KEY, String(size));
  } catch {
    // ignore
  }
}

/**
 * Which log files may be deleted from the viewer. Truncating (Clear) is always
 * safe; deleting is not for a file a running service keeps open — on macOS the
 * service keeps writing into the unlinked inode and its log silently vanishes
 * until it restarts; on Windows the delete fails. So Delete is offered only
 * for logs written per request (Laravel / app logs, the user's own custom
 * files) and for rotated/dated files no process writes any more.
 */
export function canDeleteLog(src: { kind: string; label: string; path?: string; logical?: boolean }): boolean {
  if (src.logical) return false;
  if (src.kind === 'laravel' || src.kind === 'app' || src.kind === 'custom') return true;
  const file = (src.path ?? src.label).split(/[\\/ ]/).pop() ?? '';
  return /(?:[-_.]\d{4}-?\d{2}-?\d{2}|\.\d+|\.gz|\.old|\.bak)(?:\.log)?$/i.test(file);
}
